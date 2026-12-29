#!/usr/bin/env python3
"""Normalize Kani output to per-obligation verdicts (CGH-360, AFV-02).

Input: the parity manifest plus a captures directory holding, per
harness, `<harness>.json`, `<harness>.out` or `<harness>.err`
(Kani run by scripts/kani-parity/run-kani-parity.sh). Output: one
JSON report whose rows separate

  pass | assertion_failure | unwinding_assertion | unknown |
  unsupported | assumed (assumptions of decided harnesses) | not_run

Exit codes of Kani are never consulted: only obligation-level
records are. A capture that was never produced is `not_run`, not
evidence. JSON captures are parsed recursively (record shape:
any object carrying a status/result/verdict field plus a
description/name/check_id); text captures are matched by the
manifest's per-obligation keywords with the verdict token read
from the same line or the three following lines. Both paths are
exercised by test_normalize.py against SYNTHETIC captures: the
real 0.69.0 output schema is not validated until Kani is actually
installed and run (lane status NOT_RUN until then, by design).

Real 0.69.0 reconciliation (first real run, CGH-360 parity
closure): standalone `kani <file>` (no `verify` subcommand, no
`--output-format json`) in the default `regular` format prints
per-check blocks `Check N: <id>` / `Status:` / `Description:` /
`Location:`, with cover properties reported as `SATISFIED`. The
text matcher therefore parses those blocks first (status read
from the block itself, not the following lines) and only falls
back to the legacy same-line window for block-less text. The
`-Z export-json` file the lane stores as evidence omits
descriptions of passing checks, so it is not a normalization
input. A lane timeout marker (`UNKNOWN timeout ...` appended by
run-kani-parity.sh to the capture's .err) classifies the
harness obligations `unknown` instead of `not_run`.
"""

import argparse
import json
import sys
from pathlib import Path

PASS_TOKENS = ("SUCCESS", "PASS")
FAIL_TOKENS = ("FAILURE", "FAIL")
STATUS_KEYS = ("status", "result", "verdict", "check_status", "outcome")


def classify_text(text: str) -> str | None:
    up = text.upper()
    if "UNSUPPORTED" in up or "NOT SUPPORTED" in up:
        return "unsupported"
    # Real 0.69.0 cover verdicts: SATISFIED (reached) vs
    # UNSATISFIABLE (not reached). Check the negative form first:
    # it contains the positive substring.
    if "UNSATISFIED" in up or "UNSATISFIABLE" in up:
        return "assertion_failure"
    if "SATISFIED" in up:
        return "pass"
    if "UNWIND" in up and any(t in up for t in FAIL_TOKENS):
        return "unwinding_assertion"
    if "UNKNOWN" in up:
        return "unknown"
    if any(t in up for t in PASS_TOKENS):
        return "pass"
    if any(t in up for t in FAIL_TOKENS):
        return "assertion_failure"
    if "UNWIND" in up:
        return "unwinding_assertion"
    return None


def classify_record(rec: dict) -> str | None:
    status = ""
    for key in STATUS_KEYS:
        if isinstance(rec.get(key), str):
            status = rec[key]
            break
    desc = " ".join(
        str(rec.get(k, "")) for k in ("description", "name", "check_id", "message", "kind")
    )
    return classify_text(f"{status} {desc}")


def collect_records(node, out):
    if isinstance(node, dict):
        if any(k in node for k in STATUS_KEYS) and any(
            k in node for k in ("description", "name", "check_id", "message")
        ):
            out.append(node)
        for value in node.values():
            collect_records(value, out)
    elif isinstance(node, list):
        for item in node:
            collect_records(item, out)


def parse_json_capture(text: str):
    records = []
    try:
        collect_records(json.loads(text), records)
        return records
    except json.JSONDecodeError:
        pass
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("{"):
            try:
                collect_records(json.loads(line), records)
            except json.JSONDecodeError:
                continue
    return records


def match_json_records(records, obligations):
    """Map records to obligations by manifest keywords. Returns
    ({obligation_id: verdict_detail}, unmatched_count)."""
    verdicts = {}
    matched_records = set()
    for ob in obligations:
        for idx, rec in enumerate(records):
            desc = " ".join(
                str(rec.get(k, ""))
                for k in ("description", "name", "check_id", "message")
            ).lower()
            if any(kw.lower() in desc for kw in ob["match"]):
                verdict = classify_record(rec)
                if verdict is not None:
                    verdicts[ob["id"]] = (verdict, desc.strip()[:200])
                    matched_records.add(idx)
                break
    return verdicts, len(records) - len(matched_records)


def parse_check_blocks(text: str):
    """Parse real Kani 0.69.0 `regular` output check blocks.

    Shape per block:
        Check 1: check_prefix.panic.1
             - Status: SUCCESS
             - Description: "assertion failed: x1 <= limit"
             - Location: <file>:<line>:<col> in function <fn>
    Returns [{id, status, description, location}] in file order.
    """
    blocks = []
    current = None
    for raw in text.splitlines():
        line = raw.strip()
        if line.startswith("Check ") and ": " in line:
            if current is not None:
                blocks.append(current)
            current = {
                "id": line.split(": ", 1)[1].strip(),
                "status": "",
                "description": "",
                "location": "",
            }
        elif current is not None:
            if line.startswith("- Status:"):
                current["status"] = line[len("- Status:"):].strip()
            elif line.startswith("- Description:"):
                current["description"] = line[len("- Description:"):].strip().strip('"')
            elif line.startswith("- Location:"):
                current["location"] = line[len("- Location:"):].strip()
    if current is not None:
        blocks.append(current)
    return [b for b in blocks if b["status"] or b["description"]]


def match_text_capture(text: str, obligations):
    blocks = parse_check_blocks(text)
    if blocks:
        verdicts = {}
        for ob in obligations:
            for block in blocks:
                desc = block["description"]
                if any(kw.lower() in desc.lower() for kw in ob["match"]):
                    verdict = classify_text(f"{block['status']} {desc}")
                    if verdict is not None:
                        detail = (
                            f"{block['id']} {block['status']} {desc!r} "
                            f"at {block['location']}"
                        )
                        verdicts[ob["id"]] = (verdict, detail[:300])
                    break
        return verdicts
    lines = text.splitlines()
    verdicts = {}
    for ob in obligations:
        for i, line in enumerate(lines):
            low = line.lower()
            if any(kw.lower() in low for kw in ob["match"]):
                window = "\n".join(lines[i : i + 4])
                verdict = classify_text(window)
                if verdict is not None:
                    verdicts[ob["id"]] = (verdict, line.strip()[:200])
                break
    return verdicts


def expected_matches(expected: str, verdict: str) -> bool:
    if expected == "pass":
        return verdict == "pass"
    if expected == "reached":
        return verdict == "pass"
    if expected == "fail":
        return verdict in ("assertion_failure", "unwinding_assertion")
    if expected == "assumed":
        return verdict == "assumed"
    return False


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("manifest", type=Path)
    ap.add_argument("captures", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--reason", default="", help="why the lane did not run (NOT_RUN cause)")
    ap.add_argument("--kani-observed", default="")
    args = ap.parse_args()

    manifest = json.loads(args.manifest.read_text())
    per_harness = []
    discrepancies = []
    gaps = []
    denominator = 0
    decided = 0
    unmatched_total = 0

    for entry in manifest["harnesses"]:
        harness = entry["harness"]
        obligations = entry["obligations"]
        denominator += len(obligations)
        verdicts = {}
        unmatched = 0
        capture_lines = []
        # Captures are keyed by fixture file stem (unique per
        # manifest row; variants share harness names across files).
        # variant__harness and bare harness keys remain accepted
        # for hand-built captures (test_normalize.py).
        keys = [
            Path(entry["file"]).stem,
            f"{entry.get('variant', '')}__{harness}",
            harness,
        ]
        for suffix in (".json", ".out", ".err"):
            path = next(
                (args.captures / f"{k}{suffix}" for k in keys
                 if (args.captures / f"{k}{suffix}").is_file()),
                None,
            )
            if path is not None:
                text = path.read_text(errors="replace")
                capture_lines.append(text)
                if suffix == ".json":
                    records = parse_json_capture(text)
                    if records:
                        v, unmatched = match_json_records(records, obligations)
                        verdicts.update(v)
        if capture_lines:
            for ob_id, kv in match_text_capture(
                "\n".join(capture_lines), obligations
            ).items():
                verdicts.setdefault(ob_id, kv)
        timed_out = any("UNKNOWN timeout" in t for t in capture_lines)
        harness_decided = bool(verdicts)
        rows = []
        for ob in obligations:
            if ob["kind"] == "assumption":
                if harness_decided:
                    verdict, detail = "assumed", "harness decided; assumption accepted"
                elif timed_out:
                    verdict, detail = "unknown", "lane timeout (UNKNOWN marker in capture .err)"
                else:
                    verdict, detail = "not_run", "no capture"
                kv = (verdict, detail)
            elif ob["id"] in verdicts:
                kv = verdicts[ob["id"]]
            elif timed_out:
                kv = ("unknown", "lane timeout (UNKNOWN marker in capture .err); no retry")
            else:
                kv = ("not_run", "no matching obligation record")
            verdict, detail = kv
            if verdict != "not_run":
                decided += 1
            row = {
                "harness": harness,
                "obligation": ob["id"],
                "kind": ob["kind"],
                "expected": ob["expected"],
                "verdict": verdict,
                "detail": detail,
            }
            rows.append(row)
            if verdict in ("unknown", "unsupported", "not_run"):
                gaps.append(row)
            elif not expected_matches(ob["expected"], verdict):
                discrepancies.append(row)
        unmatched_total += unmatched
        per_harness.append(
            {
                "harness": harness,
                "file": entry["file"],
                "variant": entry.get("variant", ""),
                "control": entry.get("control", False),
                "obligations": rows,
            }
        )

    lane_status = "not_run" if args.reason else ("decided" if decided == denominator else "partial")
    report = {
        "tool": "kani-parity-normalizer",
        "ticket": "CGH-360 (AFV-02)",
        "pinned_kani_version": manifest["pinned_kani_version"],
        "observed_kani_version": args.kani_observed or None,
        "lane_status": lane_status,
        "reason": args.reason or None,
        "denominator": denominator,
        "decided": decided,
        "gaps": gaps,
        "discrepancies": discrepancies,
        "unmatched_records": unmatched_total,
        "per_harness": per_harness,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(
        f"kani-parity normalized: status={lane_status} decided={decided}/{denominator} "
        f"discrepancies={len(discrepancies)} gaps={len(gaps)} report={args.out}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
