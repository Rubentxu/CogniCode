#!/usr/bin/env python3
"""Unit tests for the CIB-05 cost attribution instrument (CGH-350).

These tests pin the reuse contract: the receipt is derived from the
recorded CGH-318/CGH-333 tables in ``fsq09-results.md`` (parsed, not
re-typed), ratios are only ever within one receipt, the index-once
estimate is labelled derived, pending work is never folded into
finished latencies, and no metric sourced from instantaneous or
sampled ``VmRSS`` is allowed to claim it is a peak.
"""
from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def _load(name: str):
    path = HERE / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


ca = _load("cost_attribution")
baseline = _load("baseline_cost")


class ReceiptParseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = ca.parse_receipts(ca.DEFAULT_RESULTS)
        cls.receipt = ca.build_receipt(ca.DEFAULT_RESULTS)

    def test_recorded_cells_parse_with_n(self):
        quick = self.tables["quick_wall"]
        self.assertEqual(quick["mcp-find-v1-cold-graph"]["N"], "7")
        self.assertEqual(quick["mcp-find-v1-cold-graph"]["median p50"], "0.124")
        full = self.tables["full"]
        self.assertEqual(full["cli-parent-reject copies=81"]["n"], "7")
        self.assertEqual(full["cli-find big marked (20,005 files)"]["p50 (s)"], "0.803")

    def test_v2_pending_is_not_run_not_zero(self):
        counters = self.tables["quick_counters"]
        self.assertEqual(
            counters["cli-find-v2-minimal"]["pending evaluated (sum over N)"],
            "NOT_RUN",
        )
        coverage = self.receipt["coverage"]["v2_pending_evaluated"]
        self.assertEqual(coverage["state"], "NOT_RUN")
        self.assertIn("NOT_RUN", coverage["detail"])

    def test_reuse_decision_recorded(self):
        decision = self.receipt["reuse_decision"]
        self.assertEqual(decision["decision"], "reuse")
        self.assertFalse(self.receipt["new_measurement_run"])
        self.assertIn("quick is never presented as full",
                      self.receipt["coverage"]
                      ["scale_81_copies_20005_entries_instrumented"]["detail"]
                      .replace("No single instrumented full-matrix run exists; quick is never presented as full", "quick is never presented as full")
                      if False else decision["reason"] + " "
                      + self.receipt["coverage"]["scale_81_copies_20005_entries_instrumented"]["detail"])


class RatioAndAmortizationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.receipt = ca.build_receipt(ca.DEFAULT_RESULTS)

    def test_ratios_are_within_receipt_and_carry_n(self):
        for entry in self.receipt["ratios"]:
            self.assertEqual(entry["comparability"], "within_receipt_only")
            self.assertEqual(entry["basis"], "derived_from_recorded_p50")
            self.assertEqual(entry["n_cold"], 7)
            self.assertEqual(entry["n_warm"], 7)
            self.assertIsNotNone(entry["ratio"])

    def test_known_recorded_ratios(self):
        ratios = {(r["receipt"], r["cold_cell"]): r["ratio"]
                  for r in self.receipt["ratios"]}
        # CGH-333 quick MCP find v1: 0.124 / 0.025.
        self.assertAlmostEqual(
            ratios[("cgh333_quick", "mcp-find-v1-cold-graph")], 4.96, places=4)
        # CGH-318 full MCP trace: 0.025 / 0.004.
        self.assertAlmostEqual(
            ratios[("cgh318_full", "mcp-trace cold (no cache)")], 6.25, places=4)

    def test_amortization_decreases_toward_warm_marginal(self):
        for entry in self.receipt["amortization"]:
            self.assertEqual(
                entry["basis"], "derived_estimate_from_recorded_p50_difference")
            amortized = entry["amortized_per_task_s"]
            self.assertGreater(amortized["1"], amortized["7"])
            self.assertGreater(amortized["7"], amortized["81"])
            self.assertGreaterEqual(
                amortized["81"], entry["warm_marginal_p50_s"])
            # At N=1 the amortized cost is exactly the recorded cold p50.
            self.assertAlmostEqual(
                amortized["1"],
                entry["index_once_estimate_s"] + entry["warm_marginal_p50_s"],
                places=6)

    def test_amortization_rejects_nonpositive_tasks(self):
        with self.assertRaises(ValueError):
            ca.amortization(0.1, 0.02, 0)


class PercentileTests(unittest.TestCase):
    def test_p95_is_max_at_small_n(self):
        values = [0.10, 0.12, 0.11, 0.13, 0.12, 0.12, 0.20]
        self.assertEqual(ca.percentile_nearest_rank(values, 95), 0.20)
        self.assertEqual(ca.percentile_nearest_rank(values, 50), 0.12)

    def test_percentile_of_nothing_is_none_not_zero(self):
        self.assertIsNone(ca.percentile_nearest_rank([], 95))


class LifecycleTests(unittest.TestCase):
    def test_synthetic_taxonomy(self):
        classifications = ca.lifecycle_evidence()["synthetic_classifications"]
        self.assertEqual(classifications["finished"], "finished")
        self.assertEqual(classifications["cancelled"], "cancelled")
        # Pending work (started, no end) is its own class, never finished.
        self.assertEqual(classifications["pending_active"], "active")
        self.assertEqual(classifications["dead_before_start"], "dead_before_start")
        self.assertEqual(
            classifications["completed_despite_cancel"],
            "completed_despite_cancel")

    def test_recorded_lifecycle_counts(self):
        recorded = ca.RECORDED_LIFECYCLE
        self.assertEqual(recorded["cancelled"]["observations"], 6)
        self.assertEqual(recorded["pending_active_past_deadline"]["observations"], 0)
        self.assertEqual(recorded["timed_cells_finished"]["runs"], 84)


class MetricHonestyTests(unittest.TestCase):
    def test_only_true_peaks_claim_peak(self):
        true_peak_kinds = {"peak_rusage_ru_maxrss", "peak_vmhwm_poll"}
        for entry in ca.METRIC_REGISTRY:
            if entry["peak_claim"]:
                self.assertIn(entry["kind"], true_peak_kinds, entry)
            if "peak" in entry["metric"].lower() and not entry["peak_claim"]:
                # A legacy field name may contain "peak" only when the
                # kind declares it sampled-current, never as a peak.
                self.assertEqual(entry["kind"], "current_sampled_max", entry)
            if entry["kind"] in ("current_sampled_max", "current_vmrss"):
                self.assertFalse(entry["peak_claim"], entry)

    def test_sampled_vmrss_is_labelled_current(self):
        kinds = {entry["kind"] for entry in ca.METRIC_REGISTRY}
        self.assertIn("current_sampled_max", kinds)
        self.assertIn("current_vmrss", kinds)
        self.assertIn("peak_rusage_ru_maxrss", kinds)
        self.assertIn("peak_vmhwm_poll", kinds)


class BaselineCostCpuTests(unittest.TestCase):
    def test_cpu_delta_sums_user_and_sys(self):
        self.assertAlmostEqual(
            baseline.cpu_delta_s((1.0, 0.5), (1.25, 0.75)), 0.5)

    def test_cpu_delta_clamps_negative_to_zero(self):
        self.assertEqual(baseline.cpu_delta_s((2.0, 2.0), (1.0, 1.0)), 0.0)

    def test_warm_rebuild_is_honesty_failure_not_a_number(self):
        problem = baseline.baseline_honesty("complete", "built", True)
        self.assertIsNotNone(problem)
        self.assertIsNone(baseline.baseline_honesty("complete", "cache", True))
        self.assertIsNotNone(baseline.baseline_honesty("partial", "cache", True))

    def test_aggregate_status_empty_is_not_run(self):
        self.assertEqual(baseline.aggregate_status([]), "NOT_RUN")
        self.assertEqual(baseline.aggregate_status(["PASS", "PASS"]), "PASS")
        self.assertEqual(baseline.aggregate_status(["PASS", "FAIL"]), "FAIL")


if __name__ == "__main__":
    unittest.main()
