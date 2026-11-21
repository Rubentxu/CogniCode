#!/usr/bin/env python3
"""Measure the complete structured answer of the goal `pack`.

An instrument, not a suite test. It answers one question: **how many bytes
does the whole structured answer cost, and does the default byte cap hold it?**

The answer the pack publishes is the `GoalPack` — the envelope, the items with
their ids and digests, the omissions, the ambiguities, the navigation and the
coverage. The text the `budget` report counts is a different, smaller payload.
This instrument measures the first one, because that is the one the byte cap
(`max_response_bytes`) has to bound.

How it measures it:

* it calls the real product surface (`cognicode pack --format json`), so the
  number is the one a consumer receives and not a reconstruction;
* it reads `response_budget.used_bytes`, which the product itself computed on
  the serialized answer, and cross-checks it against the compact
  re-serialization of the same answer;
* it runs every request **with the default caps** — no `--max-tokens`, no
  `--max-response-bytes` — because the question is whether the defaults refuse
  an ordinary request. A refusal is reported, and it fails the run.

Usage:

```sh
# build the binary the instrument drives (debug is fine: the sizes do not
# depend on the optimisation level)
CARGO_BUILD_JOBS=4 cargo build -p cognicode-cli --bin cognicode

python3 scripts/measure/pack_response_bytes.py
python3 scripts/measure/pack_response_bytes.py --binary target/release/cognicode
python3 scripts/measure/pack_response_bytes.py --workspace crates/cognicode-core/src
python3 scripts/measure/pack_response_bytes.py --out /tmp/pack-response-bytes.json
```

What the numbers depend on, and what the report says about it:

* the ids of the items are absolute paths, so the size of an answer depends on
  where the checkout lives. The report prints the absolute path of every
  workspace it measured, because a number without it is not comparable.
* the ambiguity report is one id per homonym, so the size of an answer that
  answers "this name is ambiguous" grows with the number of homonyms of the
  tree. The report prints how many candidates each ambiguity carried.
* the host is shared, so the report prints the load average and the cores.

MEDIDO 2026-11-21 (rustc 1.96.0, debug build, Ubuntu 24.04, 12 cores, load
average 32.54 while the measurement ran, checkout at
`/home/rdcabrera/Proyectos/rust/cognicode-platform/CogniCode/.claude/worktrees/cgh-128-full-response-budget`):

    workspace            request            measured  limit  items  candidates  ambiguity_candidates
    fixture-homonyms     single-symbol           3522  131072      2           2                     0
    fixture-homonyms     ambiguous-name         11284  131072      0           0                    51
    fixture-homonyms     intent-selection      11120  131072      7          50                     0
    fixture-homonyms     adaptive-diagnose       6877  131072      3           3                     0
    repo-tree            single-symbol           8712  131072      4           6                     0
    repo-tree            ambiguous-name         67006  131072      0           0                   354
    repo-tree            intent-selection      13268  131072      6          50                     0
    repo-tree            adaptive-diagnose      12234  131072      3          16                     0

Three things that measurement says, and that a default of 4.000 never held:
the envelope alone costs about 3.5 KB, an ordinary default request costs
about 13 KB, and the largest default request measured is 67,006 bytes — the
answer to a name that 354 symbols declare, where the ambiguity report carries
one absolute-path id per homonym. 128 KiB is the smallest power of two that
holds that measurement; 64 KiB does not.

The same measurement, run against a binary whose default cap was 16.000, is
what showed that number to be wrong: the `repo-tree ambiguous-name` request
was refused with "the pack response is 67005 bytes, over its max_response_bytes
of 16000" — an ordinary request that names no cap, refused by the cap that is
supposed to hold it.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_BINARY = ROOT / "target/debug/cognicode"

# The trees the instrument measures by default, and the requests it asks of
# each one. Every request names no cap: the point is the default's behaviour.
#
# `fixture-homonyms` is a committed corpus of the repo: 51 files that declare
# `pub fn init()`, plus one unique symbol. It is the largest ambiguity the
# repo's own fixtures can produce.
#
# `repo-tree` is the source of the core crate: a real tree with hundreds of
# homonyms and long absolute paths in every id.
WORKSPACES = [
    {
        "label": "fixture-homonyms",
        "path": "crates/cognicode-core/testdata/massive_collision_corpus",
        "requests": [
            ("single-symbol", ["--symbols", "compute"]),
            ("ambiguous-name", ["--symbols", "init"]),
            ("intent-selection", ["--intent", "init"]),
            ("adaptive-diagnose", ["--symbols", "compute", "--mode", "diagnose"]),
        ],
    },
    {
        "label": "repo-tree",
        "path": "crates/cognicode-core/src",
        "requests": [
            ("single-symbol", ["--symbols", "load_tool_catalog"]),
            ("ambiguous-name", ["--symbols", "new"]),
            ("intent-selection", ["--intent", "cache"]),
            ("adaptive-diagnose", ["--symbols", "load_tool_catalog", "--mode", "diagnose"]),
        ],
    },
]

# A request that takes the whole tree apart costs a minute in a debug build;
# the instrument does not hang forever on it.
DEADLINE_SECONDS = 900


def run_pack(binary: Path, workspace: Path, request: list[str]) -> dict:
    """One `pack` call over one tree, and what came back."""
    started = time.monotonic()
    proc = subprocess.run(
        [str(binary), "pack", "--format", "json", *request],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=DEADLINE_SECONDS,
        check=False,
    )
    elapsed = time.monotonic() - started
    if proc.returncode != 0 or not proc.stdout.strip():
        return {
            "refused": True,
            "reason": (proc.stderr.strip() or proc.stdout.strip())[:400],
            "seconds": round(elapsed, 1),
        }
    payload = json.loads(proc.stdout)
    result = payload.get("result")
    if result is None:
        return {
            "refused": True,
            "reason": f"the answer carries no result: {str(payload)[:200]}",
            "seconds": round(elapsed, 1),
        }
    budget = result.get("response_budget") or {}
    compact = len(json.dumps(result, separators=(",", ":"), ensure_ascii=False).encode())
    ambiguities = result.get("ambiguities") or []
    return {
        "refused": False,
        "measured_bytes": budget.get("used_bytes"),
        "limit_bytes": budget.get("limit_bytes"),
        "compact_bytes": compact,
        "items": len(result.get("items") or []),
        "candidates": (result.get("selection") or {}).get("candidates"),
        "ambiguity_candidates": sum(len(a.get("candidates") or []) for a in ambiguities),
        "tokens": ((result.get("budget") or {}).get("used") or {}).get("tokens"),
        "status": result.get("status"),
        "seconds": round(elapsed, 1),
    }


def host_conditions(binary: Path) -> dict:
    """The conditions the numbers were measured under."""
    try:
        rustc = subprocess.run(
            ["rustc", "--version"], capture_output=True, text=True, timeout=30, check=False
        ).stdout.strip()
    except OSError:
        rustc = "unknown"
    return {
        "kernel": platform.platform(),
        "cores": os.cpu_count(),
        "load_average": [round(value, 2) for value in os.getloadavg()],
        "rustc": rustc,
        "cargo_build_jobs": os.environ.get("CARGO_BUILD_JOBS", "unset"),
        "binary": str(binary),
        "binary_mtime": time.strftime(
            "%Y-%m-%dT%H:%M:%S", time.localtime(binary.stat().st_mtime)
        ),
        "checkout": str(ROOT),
    }


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument(
        "--binary",
        type=Path,
        default=DEFAULT_BINARY,
        help="the cognicode binary to drive (default: %(default)s)",
    )
    parser.add_argument(
        "--workspace",
        type=Path,
        action="append",
        default=None,
        help="a tree to measure; repeatable. Overrides the built-in set.",
    )
    parser.add_argument(
        "--out", type=Path, default=None, help="write the report as JSON to this file"
    )
    args = parser.parse_args()

    binary = args.binary.resolve()
    if not binary.is_file():
        print(f"the binary does not exist: {binary}", file=sys.stderr)
        return 2

    workspaces = WORKSPACES
    if args.workspace:
        workspaces = [
            {
                "label": path.name or str(path),
                "path": str(path),
                "requests": [
                    ("single-symbol", ["--symbols", "new"]),
                    ("intent-selection", ["--intent", "cache"]),
                ],
            }
            for path in args.workspace
        ]

    print(
        f"{'workspace':<20} {'request':<20} {'measured':>9} {'limit':>8} "
        f"{'items':>5} {'cands':>6} {'amb':>5}  refused"
    )
    rows: list[dict] = []
    refused = 0
    for workspace in workspaces:
        tree = (ROOT / workspace["path"]).resolve()
        if not tree.is_dir():
            print(f"the workspace does not exist: {tree}", file=sys.stderr)
            return 2
        for label, request in workspace["requests"]:
            outcome = run_pack(binary, tree, request)
            outcome["workspace"] = workspace["label"]
            outcome["workspace_path"] = str(tree)
            outcome["request"] = label
            outcome["argv"] = request
            rows.append(outcome)
            if outcome["refused"]:
                refused += 1
                print(
                    f"{workspace['label']:<20} {label:<20} {'-':>9} {'-':>8} "
                    f"{'-':>5} {'-':>6} {'-':>5}  {outcome['reason'][:80]}"
                )
            else:
                print(
                    f"{workspace['label']:<20} {label:<20} "
                    f"{outcome['measured_bytes']:>9} {outcome['limit_bytes']:>8} "
                    f"{outcome['items']:>5} {str(outcome['candidates']):>6} "
                    f"{outcome['ambiguity_candidates']:>5}  no"
                )

    measured = [row["measured_bytes"] for row in rows if not row["refused"]]
    report = {
        "host": host_conditions(binary),
        "rows": rows,
        "largest_measured_bytes": max(measured) if measured else None,
        "refused_requests": refused,
    }
    if args.out:
        args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(f"the report is written: {args.out}")

    print()
    print("host:")
    for key, value in report["host"].items():
        print(f"  {key}: {value}")
    print(f"largest measured default request: {report['largest_measured_bytes']} bytes")
    print(f"default requests refused by the default cap: {refused}")
    if refused:
        print(
            "the default cap refuses an ordinary request: the default does not "
            "hold what the product answers on its own"
        )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
