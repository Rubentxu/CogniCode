#!/usr/bin/env python3
"""Synthetic-capture tests for normalize_kani.py (CGH-360).

These samples are hand-built to the classification contract
(assertion failure vs unwinding vs unknown vs unsupported vs
not_run). The `real_*` captures below transcribe the actual
Kani 0.69.0 `regular` output shape (per-check Status/Description
blocks, SATISFIED covers) observed in the first real lane run.
Run: python3 scripts/kani-parity/test_normalize.py
"""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
MANIFEST = HERE / "manifest.json"
NORMALIZER = HERE / "normalize_kani.py"

JSON_CAPTURE = {
    "good__check_prefix": [
        {"description": "assert!(x1 <= limit)", "status": "SUCCESS"},
        {"description": "cover smallest limit", "status": "SUCCESS"},
    ],
    "good__check_step": [
        {"description": "assert!((used < limit && y == used + 1) || (used == limit && y == used))", "status": "SUCCESS"},
        {"description": "cover full", "status": "SUCCESS"},
        {"description": "cover free slot", "status": "UNKNOWN"},
    ],
    "edge__check_step": [
        {"description": "assert!((used < limit && y == used + 1) || (used == limit && y == used))", "status": "FAILURE"},
    ],
}
TEXT_CAPTURE = """note: unwinding assertion failed: assert!(!ci_ok || total < capacity)
Status: FAILURE
"""
TEXT_UNSUPPORTED = """unsupported: construct not supported by kani for y == used + 1 progress check
"""


def run_normalizer(captures: dict, reason=""):
    with tempfile.TemporaryDirectory(dir=ROOT / ".tmp-afv02") as td:
        td = Path(td)
        for harness, rows in captures.items():
            if isinstance(rows, str):
                (td / f"{harness}.err").write_text(rows)
            else:
                (td / f"{harness}.json").write_text(json.dumps(rows))
        out = td / "report.json"
        subprocess.run(
            [sys.executable, str(NORMALIZER), str(MANIFEST), str(td), str(out),
             "--reason", reason],
            check=True, capture_output=True, text=True,
        )
        return json.loads(out.read_text())


def verdict(report, harness, obligation, variant=None):
    for h in report["per_harness"]:
        if h["harness"] == harness and (variant is None or h.get("variant") == variant):
            for ob in h["obligations"]:
                if ob["obligation"] == obligation:
                    return ob["verdict"]
    raise AssertionError(f"{harness}/{obligation} not in report")


def main():
    report = run_normalizer({
        **JSON_CAPTURE,
        "queue_policy__check_admits": TEXT_CAPTURE,
        "idle__check_step": TEXT_UNSUPPORTED,
    })
    assert verdict(report, "check_prefix", "assert_range_k1", "good") == "pass"
    assert verdict(report, "check_prefix", "cover_smallest_limit", "good") == "pass"
    assert verdict(report, "check_step", "assert_progress", "good") == "pass"
    # edge progress is expected to fail: a kani FAILURE agrees with
    # the oracle and must not become a discrepancy.
    assert verdict(report, "check_step", "assert_progress", "edge") == "assertion_failure"
    assert not any(
        d["obligation"] == "assert_progress" and d["harness"] == "check_step"
        and d.get("detail") for d in report["discrepancies"]
        if d["expected"] == "fail"
    )
    # unknown cover is a gap, not a discrepancy.
    assert verdict(report, "check_step", "cover_free_slot", "good") == "unknown"
    assert verdict(report, "check_step", "assume_bounds", "good") == "assumed"
    assert verdict(report, "check_admits", "assert_agent_total_lt_capacity") == "unwinding_assertion"
    assert verdict(report, "check_step", "assert_progress", "idle") == "unsupported"
    assert report["denominator"] == 51, report["denominator"]
    gap_keys = {(g["harness"], g["obligation"]) for g in report["gaps"]}
    assert ("check_step", "cover_free_slot") in gap_keys
    assert ("check_step", "assert_progress") in gap_keys  # idle unsupported
    # unwinding failure where pass was expected (queue) is a discrepancy.
    assert any(
        d["obligation"] == "assert_agent_total_lt_capacity"
        for d in report["discrepancies"]
    ), report["discrepancies"]

    # Real Kani 0.69.0 `regular` format: per-check blocks with the
    # Status line BEFORE the Description; covers report SATISFIED.
    # Transcribed from an actual 0.69.0 run (good_k1/good_k2 shape).
    real_prefix = """Kani Rust Verifier 0.69.0 (standalone)
Checking harness check_prefix...
RESULTS:
Check 1: step.panic.1
\t - Status: SUCCESS
\t - Description: "attempt to add with overflow"
\t - Location: fixtures/good_k1.rs:3:23 in function step

Check 2: check_prefix.cover.1
\t - Status: SATISFIED
\t - Description: "smallest limit"
\t - Location: fixtures/good_k1.rs:10:5 in function check_prefix

Check 3: check_prefix.panic.1
\t - Status: SUCCESS
\t - Description: "assertion failed: x1 <= limit"
\t - Location: fixtures/good_k1.rs:13:5 in function check_prefix

Check 4: check_prefix.panic.2
\t - Status: SUCCESS
\t - Description: "assertion failed: x2 <= limit"
\t - Location: fixtures/good_k2.rs:15:5 in function check_prefix

SUMMARY:
 ** 0 of 2 failed
 ** 1 of 1 cover properties satisfied
VERIFICATION:- SUCCESSFUL
"""
    real_queue = """RESULTS:
Check 1: check_admits.cover.1
\t - Status: SATISFIED
\t - Description: "reserve in play"
\t - Location: fixtures/queue_admits.rs:36:5 in function check_admits

Check 2: check_admits.panic.1
\t - Status: SUCCESS
\t - Description: "assertion failed: !agent_ok || total < capacity"
\t - Location: fixtures/queue_admits.rs:42:5 in function check_admits

Check 3: check_admits.panic.2
\t - Status: SUCCESS
\t - Description: "assertion failed: !agent_ok || agent_active + ci_reserved < capacity || ci_reserved > capacity"
\t - Location: fixtures/queue_admits.rs:43:5 in function check_admits

VERIFICATION:- SUCCESSFUL
"""
    real = run_normalizer({
        "good__check_prefix": real_prefix,
        "queue_policy__check_admits": real_queue,
        # Lane timeout marker (run-kani-parity.sh appends to .err):
        # obligations classify unknown, never silently not_run.
        "idle__check_prefix": "UNKNOWN timeout after 180s\n",
    })
    assert verdict(real, "check_prefix", "assert_range_k1", "good") == "pass"
    assert verdict(real, "check_prefix", "assert_range_k2", "good") == "pass"
    assert verdict(real, "check_prefix", "cover_smallest_limit", "good") == "pass"
    assert verdict(real, "check_prefix", "assume_bounds", "good") == "assumed"
    assert verdict(real, "check_admits", "assert_agent_total_lt_capacity") == "pass"
    assert verdict(real, "check_admits", "assert_agent_bound") == "pass"
    assert verdict(real, "check_admits", "cover_reserve_in_play") == "pass"
    assert verdict(real, "check_prefix", "assert_range_k1", "idle") == "unknown"
    assert any(
        g["obligation"] == "assert_range_k1" and g.get("variant", "idle") == "idle"
        for g in real["gaps"]
    ), real["gaps"]

    empty = run_normalizer({}, reason="kani absent (synthetic)")
    assert empty["lane_status"] == "not_run"
    assert empty["decided"] == 0
    assert len(empty["gaps"]) == 51
    assert empty["discrepancies"] == []
    print("test_normalize: all synthetic classification assertions passed")


if __name__ == "__main__":
    main()
