#!/usr/bin/env python3
"""Synthetic-capture tests for normalize_kani.py (CGH-360).

These samples are hand-built to the classification contract
(assertion failure vs unwinding vs unknown vs unsupported vs
not_run). They do NOT validate the real Kani 0.69.0 schema: that
validation requires an actual Kani run, which is NOT_RUN in this
environment. Run: python3 scripts/kani-parity/test_normalize.py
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

    empty = run_normalizer({}, reason="kani absent (synthetic)")
    assert empty["lane_status"] == "not_run"
    assert empty["decided"] == 0
    assert len(empty["gaps"]) == 51
    assert empty["discrepancies"] == []
    print("test_normalize: all synthetic classification assertions passed")


if __name__ == "__main__":
    main()
