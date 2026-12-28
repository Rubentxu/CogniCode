#!/usr/bin/env python3
"""CIB-05 (CGH-350): attribute cold/warm/incremental cost to finished work.

This instrument does not measure the product again. It reuses the two
recorded FSQ-09 receipts that already exist in ``fsq09-results.md`` and
derives the attribution both receipts were missing on their own:

- CGH-318 full run (release binaries, revision
  ``92cac66ca86e205c0c5e219afba6ed343db0986a``, N=7 per cell): the scale
  matrix — ambiguous-parent rejection at 0/1/8/81 copies, a legitimate
  20,005-entry tree, cold/warm/version-change/no-result on CLI and MCP.
  Counters there are external proxies only (allocations, direct
  constructor calls and v2 pendings are NOT_RUN in that run).
- CGH-333 quick run (debug binaries with ``measure-alloc``, revision
  ``a4a1779245e5d46576194a6040dc62a082419a42``, N=7 per timed cell): the
  instrumented counters — constructor calls, source reads, pending
  evaluated where the contract evaluates it, allocations — plus strict
  per-request lifecycle (finished / cancelled / active past deadline)
  and per-request CPU. Its 16 full-matrix cells are NOT_RUN in quick
  mode by design, and quick is never labelled full.

AC1 decision encoded here: neither receipt is a complete instrumented
matrix on its own; together they cover scale (318) and counters (333)
on different revisions and binary profiles, so their numbers are never
compared across receipts. Re-deriving ratios and amortization from the
recorded cells is the reuse; re-running the 81-copy / 20k-entry matrix
would only repeat CGH-318.

Honesty rules enforced by construction:

- Percentiles are nearest-rank (the fsq09 rule): at N=7 the p95 is the
  maximum. No tail-stability or SLO claim is made at this N.
- Every metric carries a ``kind``. A metric may only be named a peak
  when its kind is a real peak (wait4 rusage ``ru_maxrss``, or a VmHWM
  poll). Sampled ``VmRSS`` maxima are labelled sampled-current, never
  peak. See ``METRIC_REGISTRY``.
- Derived figures (``cold_over_warm`` ratios, the index-once estimate
  ``cold - warm`` and its amortization over N tasks) are labelled
  ``derived_from_recorded_p50``: arithmetic on published medians, not
  new measurements and not a direct build timer.
- Work that never finished is never folded into a latency: the
  lifecycle evidence keeps finished, cancelled and still-active
  (pending at the deadline) as separate counts.

Usage:

    python3 scripts/measure/cost_attribution.py --out scripts/measure/cib05_receipt.json
    python3 -m unittest scripts/measure/test_cost_attribution.py
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import math
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_RESULTS = HERE / "fsq09-results.md"

RECEIPTS = {
    "cgh318_full": {
        "task": "CGH-318 (FSQ-09)",
        "revision": "92cac66ca86e205c0c5e219afba6ed343db0986a",
        "binaries": "release, cognicode/cognicode-mcp 0.110.3",
        "n_per_cell": 7,
        "mode": "full matrix (0/1/8/81 copies, 20,005-entry tree)",
        "recorded_in": "scripts/measure/fsq09-results.md (first results table)",
    },
    "cgh333_quick": {
        "task": "CGH-333 (QMR-15)",
        "revision": "a4a1779245e5d46576194a6040dc62a082419a42",
        "binaries": "debug with measure-alloc, sha256 in fsq09-results.md",
        "n_per_cell": 7,
        "mode": "quick (16 full-matrix cells NOT_RUN; v2 pending NOT_RUN)",
        "recorded_in": "scripts/measure/fsq09-results.md (CGH-333 section)",
    },
}

# Recorded lifecycle facts from the CGH-333 strict cells (fsq09-results.md,
# "Lifecycle observation (AC1)" and the 5-repetition table). One-shot
# observations are reported as counts of observations, never as timed cells.
RECORDED_LIFECYCLE = {
    "timed_cells_finished": {
        "runs": 84,
        "detail": "12 timed quick cells x N=7, every run answered ok "
                  "(184 checks, 0 failures, exit 0)",
    },
    "cancelled": {
        "observations": 6,
        "detail": "strict withdrawal cell: 1 final run + 5/5 consecutive "
                  "repetitions, classification=cancelled, matched=true, "
                  "ended_before_withdraw=false",
    },
    "pending_active_past_deadline": {
        "observations": 0,
        "detail": "no recorded run left a producer active past the deadline; "
                  "the mutant that ignores withdrawal FAILs in "
                  "test_active_producer_past_deadline_is_detected",
    },
    "foreign_or_late_withdrawal_unmatched": {
        "observations": 2,
        "detail": "unknown id 9999999 and late cancel for finished id 4, "
                  "both matched=false, next request ok",
    },
    "ended_without_record_after_kill": {
        "observations": 1,
        "detail": "cli-kill-minimal: SIGTERM rc=-15, group empty, follow-up "
                  "query correct",
    },
}

# Metric honesty registry: name -> how the value is actually obtained.
# ``peak_claim`` is True only for true peaks; sampled VmRSS maxima and
# instantaneous VmRSS reads are explicitly not peaks.
METRIC_REGISTRY = [
    {"metric": "wall_s", "kind": "wall_perf_counter",
     "source": "perf_counter/monotonic around the call", "peak_claim": False},
    {"metric": "first_diag_s", "kind": "wall_to_first_output",
     "source": "first stderr/response byte timestamp", "peak_claim": False},
    {"metric": "cpu_s", "kind": "cpu_rusage",
     "source": "wait4 ru_utime+ru_stime (CLI child) or /proc/<pid>/stat "
               "delta over the request (MCP daemon)", "peak_claim": False},
    {"metric": "rss_peak_rusage_mib", "kind": "peak_rusage_ru_maxrss",
     "source": "kernel per-child high-water mark from wait4",
     "peak_claim": True},
    {"metric": "peak_rss_kb (baseline_cost.py)", "kind": "peak_vmhwm_poll",
     "source": "VmHWM sampled every 20 ms from /proc/<pid>/status while "
               "the child runs", "peak_claim": True},
    {"metric": "rss_peak_mib (fsq09 MCP daemon)", "kind": "current_sampled_max",
     "source": "maximum of VmRSS (current RSS) samples every 10 ms over "
               "the request window; a sampled current, not VmHWM",
     "peak_claim": False},
    {"metric": "rss_now_mib / settled RSS", "kind": "current_vmrss",
     "source": "instantaneous VmRSS read; labelled current, never peak",
     "peak_claim": False},
    {"metric": "constructor_calls / files_read / pending_evaluated / "
               "alloc_count / alloc_bytes", "kind": "instrumented_counters",
     "source": "opt-in COGNICODE_MEASURE_LOG counters (measure-alloc "
               "feature arms allocations); null/NOT_RUN when not armed",
     "peak_claim": False},
]


def _table_rows(lines: list[str], header_fragment: str) -> list[dict[str, str]]:
    """Parse the markdown table whose header contains ``header_fragment``."""
    for index, line in enumerate(lines):
        if line.startswith("|") and header_fragment in line:
            header = [c.strip() for c in line.strip().strip("|").split("|")]
            rows: list[dict[str, str]] = []
            for following in lines[index + 1:]:
                if not following.startswith("|"):
                    break
                cells = [c.strip() for c in following.strip().strip("|").split("|")]
                if all(set(c) <= {"-", " "} for c in cells):
                    continue
                rows.append(dict(zip(header, cells)))
            return rows
    raise ValueError(f"table with header containing {header_fragment!r} not found")


def _num(cell: str) -> float | None:
    try:
        return float(cell)
    except ValueError:
        return None


def parse_receipts(results_path: Path) -> dict[str, dict[str, dict[str, str]]]:
    """Extract the recorded CGH-318 and CGH-333 tables from fsq09-results.md."""
    lines = results_path.read_text(encoding="utf-8").splitlines()
    full = _table_rows(lines, "RSS p95/peak (MiB)")
    quick_wall = _table_rows(lines, "first diag p50 (s)")
    quick_counters = _table_rows(lines, "constructor calls (sum over N)")
    return {
        "full": {row["cell"]: row for row in full},
        "quick_wall": {row["cell"]: row for row in quick_wall},
        "quick_counters": {row["cell"]: row for row in quick_counters},
    }


def percentile_nearest_rank(values: list[float], pct: float) -> float | None:
    """Nearest-rank percentile: the fsq09 rule (p95 is the max below N=20)."""
    if not values:
        return None
    ordered = sorted(values)
    rank = max(1, math.ceil(pct / 100.0 * len(ordered)))
    return ordered[rank - 1]


def ratio(numerator: float | None, denominator: float | None) -> float | None:
    if numerator is None or denominator is None or denominator == 0:
        return None
    return round(numerator / denominator, 4)


def amortization(index_once_s: float, warm_marginal_s: float, tasks: int) -> float:
    """Per-task cost when one index build is shared by ``tasks`` tasks."""
    if tasks < 1:
        raise ValueError("tasks must be positive")
    return round((index_once_s + tasks * warm_marginal_s) / tasks, 6)


def _cell(tables: dict[str, dict[str, dict[str, str]]], table: str, name: str) -> dict[str, str]:
    try:
        return tables[table][name]
    except KeyError:
        raise ValueError(f"recorded cell {name!r} missing from {table} table") from None


def _pair_ratios(tables: dict[str, dict[str, dict[str, str]]]) -> list[dict]:
    """Within-receipt cold/warm and version-change ratios (p50 based)."""
    pairs = [
        # (receipt, cold cell, warm cell, kind)
        ("cgh333_quick", "mcp-find-v1-cold-graph", "mcp-find-v1-warm-graph", "cold_over_warm"),
        ("cgh333_quick", "mcp-trace-cold-minimal", "mcp-trace-warm-minimal", "cold_over_warm"),
        ("cgh333_quick", "cli-trace-cold-nocache", "cli-trace-warm-cache", "cold_over_warm"),
        ("cgh333_quick", "cli-find-v1-cold-graph", "cli-find-v1-warm-graph", "cold_over_warm"),
        ("cgh318_full", "mcp-trace cold (no cache)", "mcp-trace warm cache", "cold_over_warm"),
        ("cgh318_full", "cli-trace cold (no cache)", "cli-trace warm cache", "cold_over_warm"),
        ("cgh318_full", "cli-parent-reject copies=81", "cli-parent-reject copies=0", "scale_81_over_0"),
    ]
    out = []
    for receipt, cold_name, warm_name, kind in pairs:
        table = "quick_wall" if receipt == "cgh333_quick" else "full"
        cold = _cell(tables, table, cold_name)
        warm = _cell(tables, table, warm_name)
        cold_key = "median p50" if table == "quick_wall" else "p50 (s)"
        warm_key = cold_key
        out.append({
            "receipt": receipt,
            "kind": kind,
            "cold_cell": cold_name,
            "warm_cell": warm_name,
            "n_cold": int(cold["N"] if table == "quick_wall" else cold["n"]),
            "n_warm": int(warm["N"] if table == "quick_wall" else warm["n"]),
            "cold_p50_s": _num(cold[cold_key]),
            "warm_p50_s": _num(warm[warm_key]),
            "ratio": ratio(_num(cold[cold_key]), _num(warm[warm_key])),
            "basis": "derived_from_recorded_p50",
            "comparability": "within_receipt_only",
        })
    return out


def _amortization(tables: dict[str, dict[str, dict[str, str]]]) -> list[dict]:
    """Index-once estimates and per-task amortization over a shared snapshot.

    The index-once term is *estimated* as ``cold_p50 - warm_p50`` within
    one receipt (the cold cell includes the build the warm cell skips).
    It is not a direct build timer, and for CLI cells it also absorbs
    process-startup differences, so each entry names its surface.
    """
    pairs = [
        ("cgh333_quick", "mcp-find-v1-cold-graph", "mcp-find-v1-warm-graph",
         "one MCP daemon, graph built once then reused per task"),
        ("cgh333_quick", "mcp-trace-cold-minimal", "mcp-trace-warm-minimal",
         "one MCP daemon, snapshot built once then reused per task"),
        ("cgh333_quick", "cli-trace-cold-nocache", "cli-trace-warm-cache",
         "separate CLI processes; estimate includes process startup"),
    ]
    out = []
    for receipt, cold_name, warm_name, note in pairs:
        cold = _num(_cell(tables, "quick_wall", cold_name)["median p50"])
        warm = _num(_cell(tables, "quick_wall", warm_name)["median p50"])
        if cold is None or warm is None:
            continue
        index_once = round(cold - warm, 6)
        out.append({
            "receipt": receipt,
            "cold_cell": cold_name,
            "warm_cell": warm_name,
            "note": note,
            "basis": "derived_estimate_from_recorded_p50_difference",
            "index_once_estimate_s": index_once,
            "warm_marginal_p50_s": warm,
            "amortized_per_task_s": {
                str(tasks): amortization(index_once, warm, tasks)
                for tasks in (1, 7, 81)
            },
        })
    return out


def _coverage(tables: dict[str, dict[str, dict[str, str]]]) -> dict[str, dict[str, str]]:
    """Scenario x counter coverage across the two reused receipts.

    States: measured (an instrumented or proxy value exists in the named
    receipt), NOT_RUN (declared not run / not evaluated — never zero).
    Brief-edit invalidation has no recorded numbers in either receipt:
    the discriminant exists in ``snapshot_incremental.py`` (edit with
    size+mtime preserved vs the same edit with mtime bumped) but no run
    is committed, so its cost is NOT_RUN here rather than invented.
    """
    v2_pending = _cell(tables, "quick_counters", "cli-find-v2-minimal")[
        "pending evaluated (sum over N)"]
    return {
        "cold_wall_cpu_rss": {
            "state": "measured",
            "detail": "CGH-318 full (release) and CGH-333 quick (debug+"
                      "measure-alloc), N=7; RSS peak is rusage (CLI) / "
                      "sampled-current max (MCP), per METRIC_REGISTRY",
        },
        "warm_wall_cpu_rss": {
            "state": "measured",
            "detail": "same receipts; warm cells serve the durable "
                      "snapshot (constructor 0 in CGH-333 counters)",
        },
        "distinct_revision_invalidation": {
            "state": "measured",
            "detail": "version-change cells in both receipts: constructor "
                      "1/run, rebuild announced before the answer "
                      "(first-diag p50 0.016 s vs wall p50 0.048 s, CLI quick)",
        },
        "brief_edit_invalidation": {
            "state": "NOT_RUN",
            "detail": "no committed run; discriminant defined in "
                      "snapshot_incremental.py (size+mtime-preserved edit "
                      "vs mtime-bumped edit, source built/cache per run). "
                      "The file-manifest fastpath (size+mtime match skips "
                      "the hash) predicts the preserved-mtime edit is "
                      "served stale; that prediction is not a measurement",
        },
        "constructor_reads_pending_allocs": {
            "state": "measured_in_cgh333_only",
            "detail": "CGH-333 quick counters, N=7; CGH-318 has proxies "
                      "only (announcement, snapshot create/rewrite)",
        },
        "v2_pending_evaluated": {
            "state": "NOT_RUN",
            "detail": f"contract declares graph_coverage_evaluated=false; "
                      f"recorded cell value is {v2_pending!r}, never a "
                      "measured zero",
        },
        "scale_81_copies_20005_entries_instrumented": {
            "state": "NOT_RUN_as_single_run",
            "detail": "scale measured uninstrumented in CGH-318 full; "
                      "counters measured at minimal scale in CGH-333 "
                      "quick (16 full cells NOT_RUN there). No single "
                      "instrumented full-matrix run exists; quick is "
                      "never presented as full",
        },
        "cancelled_and_pending_lifecycle": {
            "state": "measured",
            "detail": "CGH-333 strict cells: cancelled with matched "
                      "withdrawal (see RECORDED_LIFECYCLE); pending is "
                      "the active/died classification, never folded "
                      "into finished latencies",
        },
    }


def _load_fsq09():
    path = HERE / "fsq09_worktree_load.py"
    spec = importlib.util.spec_from_file_location("fsq09_worktree_load", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def lifecycle_evidence() -> dict:
    """Re-execute the fsq09 lifecycle classifier on synthetic events.

    Proves the finished/cancelled/pending taxonomy the attribution
    relies on, using the same pure function the timed cells call.
    """
    fsq = _load_fsq09()

    def ev(kind, rid, t, **extra):
        event = {"event": kind, "id": rid, "t_ns": t}
        event.update(extra)
        return event

    cases = {
        "finished": [
            ev("request_start", 1, 0),
            ev("request_end", 1, 10, outcome="ok", cancelled_flag=False),
        ],
        "cancelled": [
            ev("request_start", 2, 0),
            ev("request_cancel", 2, 3, matched=True),
            ev("request_end", 2, 10, outcome="cancelled", cancelled_flag=True),
        ],
        "pending_active": [ev("request_start", 3, 0)],
        "dead_before_start": [],
        "completed_despite_cancel": [
            ev("request_start", 4, 0),
            ev("request_cancel", 4, 3, matched=True),
            ev("request_end", 4, 10, outcome="ok", cancelled_flag=False),
        ],
    }
    out = {}
    for name, events in cases.items():
        alive = name != "dead_before_start"
        rid = events[0]["id"] if events else 99
        out[name] = fsq.request_lifecycle(events, rid, process_alive=alive)[
            "classification"]
    return {"synthetic_classifications": out, "recorded": RECORDED_LIFECYCLE}


def build_receipt(results_path: Path) -> dict:
    tables = parse_receipts(results_path)
    return {
        "tool": "cost_attribution",
        "task": "CGH-350 (CIB-05)",
        "kind": "receipt_reuse_derivation",
        "new_measurement_run": False,
        "reuse_decision": {
            "decision": "reuse",
            "reason": "CGH-318 full matrix (scale, release) and CGH-333 "
                      "quick matrix (counters + lifecycle, debug) already "
                      "exist and are recorded in fsq09-results.md; neither "
                      "is a single instrumented full-matrix run, and no "
                      "cell is compared across receipts (different "
                      "revisions and binary profiles)",
            "ac1_pending_ac_confirmation": {
                "cgh318_ac2": "left unchecked PARTIAL in CGH-318: "
                              "allocations, direct constructor count and "
                              "v2 pendings NOT_RUN in that run",
                "cgh333_supersedes": "CGH-333 measured allocations "
                                     "(measure-alloc), direct constructor "
                                     "calls and pending evaluated (v1); "
                                     "v2 pending remains NOT_RUN by "
                                     "contract; 16 full-matrix cells "
                                     "NOT_RUN in quick mode, covered at "
                                     "scale by CGH-318 without counters",
            },
        },
        "receipts_reused": RECEIPTS,
        "metric_registry": METRIC_REGISTRY,
        "ratios": _pair_ratios(tables),
        "amortization": _amortization(tables),
        "coverage": _coverage(tables),
        "lifecycle": lifecycle_evidence(),
        "statistics_note": "N=7 per recorded cell; p50 is the median, "
                           "p95 is nearest-rank (= maximum at N=7). "
                           "Small-sample descriptors, not an SLO proof.",
        "not_run": [
            "brief-edit invalidation cost (no committed run)",
            "v2 pending evaluated (contract does not evaluate it)",
            "single instrumented full-matrix run at 81 copies / 20,005 "
            "entries (scale and counters measured in separate receipts)",
            "guard-bench semantics (covered in the Guard repo, CGH-350 "
            "AC4; not re-measured here)",
        ],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--results", type=Path, default=DEFAULT_RESULTS,
                        help="recorded fsq09-results.md to derive from")
    parser.add_argument("--out", type=Path, help="write the receipt JSON here too")
    args = parser.parse_args()
    try:
        receipt = build_receipt(args.results.resolve())
    except (OSError, ValueError) as error:
        print(json.dumps({"tool": "cost_attribution", "status": "FAIL",
                          "reason": str(error)}, indent=2, sort_keys=True))
        return 2
    text = json.dumps(receipt, indent=2, sort_keys=True)
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(text + "\n", encoding="utf-8")
    print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())


