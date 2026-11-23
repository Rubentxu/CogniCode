#!/usr/bin/env python3
"""Synchronize the master catalog with the runtime's own report.

`product/tools.json` is the hand-authored master: every tool the product
publishes, including the fields no generator owns. Three of its blocks are
mirrors of what the runtime publishes:

* `runtime_metadata` is the mirror of `_meta.cognicode` — including
  `tool_version`, which the runtime injects from `CARGO_PKG_VERSION` on every
  response (`interface/mcp/rmcp_adapter.rs`);
* `input_schema` is the mirror of the `inputSchema` the runtime advertises,
  which the runtime derives from the struct that reads the arguments
  (`interface/mcp/input_contracts.rs`);
* `output_schema` is the mirror of the output contract the runtime derives
  from the type that serialises the answer
  (`cognicode-mcp::output_contracts`). It is the only one of the three that
  does not come from the capture: the capture carries a copy of it, and a
  copy of a derived contract is the one that rots (see "THE THIRD MIRROR"
  below).

A mirror that is written once and never revisited drifts. The master's
`tool_version` froze at the version of the runtime that was current when each
entry was authored: 73 of the 78 entries still read `0.99.2`, the version of
the workspace at `ebdb62fe`, while the runtime reports `0.101.31`. The
published document then says of its runtime a version that is not the runtime's,
and `cognicode capabilities --json` publishes that block verbatim. The
argument schema drifted the same way, and further: four tools accepted an
argument the published schema never named, so a client that builds its call
from the schema could not pass them.

This script owns two rules, and they are the same rule:

    every key the runtime publishes in `_meta.cognicode` is present in the
    master's `runtime_metadata` with the runtime's own value, and the
    master's `input_schema` is the `inputSchema` the runtime advertises

It is a merge, never a replacement. The master may carry curated keys the
runtime does not publish — `check_architecture` carries `gate_authority` and
`produces_observations_only` — and the merge keeps them, with their values.
Nothing else in the document is touched: the nine fields no generator owns
(`limitations`, `required_args`, `prerequisites`, `follow_ups`, `intent_tags`,
`language_scope`, `feature`, `impact_direction_floor`, `precision_floor`) and
the tool set itself stay exactly as authored. Regenerating the document is a
different operation and a different script (`generate_tool_catalog.py`), which
drops all nine.

THE THIRD MIRROR: THE OUTPUT CONTRACT
-------------------------------------

The output contract is derived from the Rust type that serialises the answer,
so the derivation lives in the code and not in a document. A copy of it
written by hand is a second description of a shape: it can lose a field the
type still carries, and nothing forces it to follow. That is not a
hypothesis — commit `61fa1314` added `has_more` and `next_continuation_token`
to `GraphQueryOutput`, `graph_query_filtered` flattens that type, and the
hand-written copy of the *filtered* contract was never updated, so the
published document promised less than the product delivered.

The contract is therefore mirrored from the derivation, not from the capture:

    cargo run -p cognicode-mcp --bin dump_output_contracts > contracts.json
    python3 scripts/product/sync_tool_catalog_with_the_capture.py \\
        --output-contracts contracts.json

The dump carries the contracts the runtime derives in the build that wrote
it; the merge mirrors them into the master's `output_schema` and into the
capture's own `outputSchema`, so the capture stops carrying a hand-written
copy of what the wire publishes. The contract that watches the result is
`crates/cognicode-mcp/tests/it/b2_w3_output_schema_contract.rs`: it compares
the published contract with the derived one, so a type that changes turns the
gate red until the catalogue is refreshed. That comparison is against the
code, not against another copy, which is why it does not rot.

Use it after a capture is refreshed, or with `--check` to prove that the
committed master is a fixed point of the merge: synchronizing it would change
nothing.

    python3 scripts/product/sync_tool_catalog_with_the_capture.py
    python3 scripts/product/sync_tool_catalog_with_the_capture.py --check
"""

from __future__ import annotations

import argparse
import copy
import json
import sys
from pathlib import Path
from typing import Any

# The test suite loads this file by path, which does not put this directory on
# `sys.path`, so the sibling import has to be resolved explicitly to work in
# both contexts.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from generate_tool_catalog import render  # noqa: E402

DEFAULT_MASTER = Path("crates/cognicode-core/product/tools.json")
DEFAULT_CAPTURE = Path("product/tool-catalog-runtime.json")


def load_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def capture_runtime_metadata(capture: Any) -> dict[str, dict[str, Any]]:
    """The metadata the runtime publishes, by tool name.

    The capture is a real `tools/list`: each entry carries `_meta.cognicode`,
    which is exactly what the runtime puts on the wire.
    """
    if not isinstance(capture, list) or not capture:
        raise ValueError("the capture must be a non-empty tools/list array")
    published: dict[str, dict[str, Any]] = {}
    for entry in capture:
        if not isinstance(entry, dict):
            raise ValueError("every tools/list entry must be an object")
        name = entry.get("name")
        if not isinstance(name, str) or not name:
            raise ValueError("tool name must be a non-empty string")
        meta = entry.get("_meta")
        meta = meta.get("cognicode") if isinstance(meta, dict) else None
        if not isinstance(meta, dict):
            raise ValueError(f"tool {name!r} is missing _meta.cognicode")
        published[name] = meta
    return published


def merge_runtime_metadata(
    master: dict[str, Any], capture: Any
) -> tuple[dict[str, Any], list[str]]:
    """Merge the runtime's published metadata into the master's mirror.

    Pure: the inputs are not mutated, the merged document is a new object.
    Returns the merged document and the findings — the tools that could not be
    synchronized because only one of the two sides publishes them.
    """
    published = capture_runtime_metadata(capture)
    merged = copy.deepcopy(master)
    findings: list[str] = []
    matched: set[str] = set()
    for tool in merged.get("tools", []):
        name = tool.get("name")
        if not isinstance(name, str) or not name:
            raise ValueError("every master entry must carry a non-empty name")
        runtime = published.get(name)
        if runtime is None:
            findings.append(
                f"{name}: the master publishes it and the capture does not; its "
                "runtime metadata cannot be synchronized"
            )
            continue
        matched.add(name)
        mirror = tool.get("runtime_metadata")
        if not isinstance(mirror, dict):
            raise ValueError(f"{name}: runtime_metadata must be an object")
        # Keys the runtime publishes win; keys only the master carries (the
        # curated ones) stay, with their values.
        for key, value in runtime.items():
            mirror[key] = value
    for name in published:
        if name not in matched:
            findings.append(
                f"{name}: the runtime publishes it and the master does not"
            )
    return merged, findings


def capture_input_schemas(capture: Any) -> dict[str, dict[str, Any]]:
    """The argument schema the runtime advertises, by tool name.

    The capture is a real `tools/list`: each entry carries the `inputSchema`
    the runtime put on the wire, which the runtime derives from the struct
    that reads the arguments.
    """
    if not isinstance(capture, list) or not capture:
        raise ValueError("the capture must be a non-empty tools/list array")
    published: dict[str, dict[str, Any]] = {}
    for entry in capture:
        if not isinstance(entry, dict):
            raise ValueError("every tools/list entry must be an object")
        name = entry.get("name")
        if not isinstance(name, str) or not name:
            raise ValueError("tool name must be a non-empty string")
        schema = entry.get("inputSchema")
        if not isinstance(schema, dict):
            raise ValueError(f"tool {name!r} is missing its inputSchema")
        published[name] = schema
    return published


def merge_input_schemas(
    master: dict[str, Any], capture: Any
) -> tuple[dict[str, Any], list[str]]:
    """Mirror the runtime's argument schema into the master's.

    The published shape is the shape the server reads. A copy of it that is
    written by hand is a second description of the same thing, and it rots:
    four tools accepted an argument the published schema never named, so a
    client that builds its call from the schema could not pass them.

    Pure: the inputs are not mutated, the merged document is a new object.
    """
    published = capture_input_schemas(capture)
    merged = copy.deepcopy(master)
    findings: list[str] = []
    matched: set[str] = set()
    for tool in merged.get("tools", []):
        name = tool.get("name")
        if not isinstance(name, str) or not name:
            raise ValueError("every master entry must carry a non-empty name")
        schema = published.get(name)
        if schema is None:
            findings.append(
                f"{name}: the master publishes it and the capture does not; its "
                "argument schema cannot be synchronized"
            )
            continue
        matched.add(name)
        tool["input_schema"] = copy.deepcopy(schema)
    for name in published:
        if name not in matched:
            findings.append(
                f"{name}: the runtime publishes it and the master does not"
            )
    return merged, findings


def merge_output_contracts(
    master: dict[str, Any], contracts: dict[str, Any]
) -> list[str]:
    """Mirror the derived output contracts into the master's `output_schema`.

    Pure: the inputs are not mutated, the merged document is a new object.
    Returns the findings — the tools whose contract the derivation does not
    carry.

    The contract the master publishes for a tool is the one the runtime
    derives from the type that serialises the answer. A copy of it written
    by hand is a second description of a shape, and the copy is the one
    that rots: it can lose a field the type still carries, and nothing
    forces it to follow.
    """
    findings: list[str] = []
    for tool in master.get("tools", []):
        name = tool.get("name")
        if not isinstance(name, str) or not name:
            raise ValueError("every master entry must carry a non-empty name")
        contract = contracts.get(name)
        if contract is None:
            if tool.get("output_schema") is not None:
                findings.append(
                    f"{name}: the master publishes an output contract and the "
                    "derivation does not carry it; refresh the contracts with a "
                    "build that publishes that tool"
                )
            continue
        tool["output_schema"] = copy.deepcopy(contract)
    return findings


def merge_capture_output_contracts(
    capture: list[Any], contracts: dict[str, Any]
) -> list[str]:
    """Mirror the derived output contracts into the capture's `outputSchema`.

    The capture is a real `tools/list`, and the wire carries the contract
    the runtime derives — so the copy the capture holds is a copy of a
    derived contract, and it rots the way copies rot. Mirroring the
    derivation into it keeps the capture saying what the wire says.

    Pure: the inputs are not mutated, the merged capture is a new object.
    """
    findings: list[str] = []
    for entry in capture:
        if not isinstance(entry, dict):
            raise ValueError("every capture entry must be an object")
        name = entry.get("name")
        if not isinstance(name, str) or not name:
            raise ValueError("every capture entry must carry a non-empty name")
        contract = contracts.get(name)
        if contract is None:
            continue
        entry["outputSchema"] = copy.deepcopy(contract)
    return findings


def merge_with_the_capture(
    master: dict[str, Any],
    capture: Any,
    contracts: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], list[str]]:
    """Synchronize every field the runtime owns.

    The runtime metadata and the argument schema are the two mirrors the
    capture carries. The curated fields — the nine no generator owns, and
    the runtime metadata keys the runtime does not publish — are not the
    runtime's to change, and this merge leaves them alone.

    `contracts` is the derivation of the output contracts. When it is
    given, the third mirror is synchronized from it too.
    """
    merged, findings = merge_runtime_metadata(master, capture)
    merged, schema_findings = merge_input_schemas(merged, capture)
    findings = findings + schema_findings
    if contracts is not None:
        contract_findings = merge_output_contracts(merged, contracts)
        findings = findings + contract_findings
    return merged, findings


def drifted_tools(master: dict[str, Any], merged: dict[str, Any]) -> list[str]:
    """The tools whose mirror the merge changes."""
    before = {
        t["name"]: (
            t.get("runtime_metadata"),
            t.get("input_schema"),
            t.get("output_schema"),
        )
        for t in master.get("tools", [])
    }
    changed = []
    for tool in merged.get("tools", []):
        name = tool["name"]
        if before.get(name) != (
            tool.get("runtime_metadata"),
            tool.get("input_schema"),
            tool.get("output_schema"),
        ):
            changed.append(name)
    return changed


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--master", type=Path, default=DEFAULT_MASTER)
    parser.add_argument("--capture", type=Path, default=DEFAULT_CAPTURE)
    parser.add_argument(
        "--output-contracts",
        type=Path,
        help=(
            "the derived output contracts: "
            "`cargo run -p cognicode-mcp --bin dump_output_contracts > contracts.json`. "
            "Without it, the output contract is left as it is."
        ),
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify that the master is synchronized; do not write",
    )
    args = parser.parse_args()
    try:
        master = load_json(args.master)
        capture = load_json(args.capture)
        contracts = load_json(args.output_contracts) if args.output_contracts else None
        merged, findings = merge_with_the_capture(master, capture, contracts)
        rendered = render(merged)
        capture_rendered = None
        if contracts is not None:
            # The capture carries its own copy of the wire's output contracts;
            # the derivation refreshes it, so the capture stops carrying a
            # hand-written copy of what the wire publishes.
            refreshed = copy.deepcopy(capture)
            findings = findings + merge_capture_output_contracts(refreshed, contracts)
            capture_rendered = render(refreshed)
        if args.check:
            current = args.master.read_text(encoding="utf-8")
            if current != rendered:
                changed = drifted_tools(master, merged)
                raise ValueError(
                    "the master is not synchronized with the capture; these tools "
                    f"differ: {', '.join(changed)}"
                )
            if args.output_contracts:
                current_capture = args.capture.read_text(encoding="utf-8")
                if current_capture != capture_rendered:
                    raise ValueError(
                        "the capture does not carry the derived output contracts; "
                        "refresh it with `--output-contracts`"
                    )
            if findings:
                raise ValueError("; ".join(findings))
            print(f"the master is synchronized with the capture: {args.master}")
            return 0
        args.master.write_text(rendered, encoding="utf-8")
        if args.output_contracts:
            args.capture.write_text(capture_rendered, encoding="utf-8")
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"tool catalog synchronization failed: {exc}", file=sys.stderr)
        return 1
    changed = drifted_tools(master, merged)
    print(f"the master is synchronized with the capture: {args.master}")
    if changed:
        print(f"synchronized {len(changed)} tools: {', '.join(changed)}")
    if args.output_contracts:
        print(f"the capture carries the derived output contracts: {args.capture}")
    for finding in findings:
        print(f"  {finding}", file=sys.stderr)
    return 1 if findings else 0


if __name__ == "__main__":
    raise SystemExit(main())
