#!/usr/bin/env python3
"""Unit and mutation tests for the FSQ-09 harness (CGH-333).

The tests pin the request-lifecycle rules the essay depends on: a producer
active past its deadline fails, a request finished or cancelled passes, a
cancellation that matches nobody (foreign or late) is recorded unmatched and
does not poison what follows, and a process that dies before starting fails.
They exercise the same pure functions the timed cells call, so a regression
in the classification is caught without needing the large fixture trees.
"""
from __future__ import annotations

import importlib.util
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).with_name("fsq09_worktree_load.py")
spec = importlib.util.spec_from_file_location("fsq09_worktree_load", MODULE_PATH)
fsq = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = fsq
assert spec.loader is not None
spec.loader.exec_module(fsq)


def start_event(rid, tool="trace", t_ns=0):
    return {"event": "request_start", "id": rid, "tool": tool, "pid": 1,
            "t_ns": t_ns}


def end_event(rid, outcome="ok", cancelled_flag=False, tool="trace",
              counters=None, t_ns=5):
    return {"event": "request_end", "id": rid, "tool": tool, "pid": 1,
            "t_ns": t_ns, "elapsed_ns": t_ns, "outcome": outcome,
            "cancelled_flag": cancelled_flag,
            "alloc_instrumented": True, "counters": counters or {}}


def cancel_event(rid, matched, t_ns=3):
    return {"event": "request_cancel", "id": rid, "matched": matched,
            "pid": 1, "t_ns": t_ns}


class FakeDaemon:
    """Stand-in for McpDaemon driven by measure events, no real process."""

    def __init__(self, behaviour: str):
        self.behaviour = behaviour
        self.events: list[dict] = []
        self.alive = True
        self.next_id = 10
        self.active: set[int] = set()
        self.responses: dict[int, dict] = {}
        self.cancel_called_with: list[int] = []

    def is_alive(self) -> bool:
        return self.alive

    def measure_events(self) -> list[dict]:
        return list(self.events)

    def fire_async(self, tool: str, arguments: dict) -> int:
        self.next_id += 1
        rid = self.next_id
        self.active.add(rid)
        self.events.append(start_event(rid, tool))
        if self.behaviour == "finish_immediately":
            self.active.discard(rid)
            self.events.append(end_event(rid, counters={"graph_builds": 0,
                                                        "files_read": 1}))
            self.responses[rid] = {"id": rid, "result": {"ok": True}}
        if self.behaviour == "late_withdrawal":
            # The work ended, but the request was still registered when
            # the withdrawal arrived (end t=5 strictly before cancel t=10).
            self.events.append(end_event(rid, counters={}))
            self.responses[rid] = {"id": rid, "result": {"ok": True}}
        return rid

    def cancel(self, request_id: int) -> None:
        self.cancel_called_with.append(request_id)
        if request_id in self.active:
            if self.behaviour == "cancel_honored":
                self.active.discard(request_id)
                self.events.append(cancel_event(request_id, True))
                self.events.append(end_event(request_id, outcome="cancelled",
                                             cancelled_flag=True))
                self.responses[request_id] = {"id": request_id,
                                              "result": {"isError": True}}
                return
            if self.behaviour == "completed_despite_cancel":
                self.active.discard(request_id)
                self.events.append(cancel_event(request_id, True))
                self.events.append(end_event(request_id, outcome="ok"))
                self.responses[request_id] = {"id": request_id,
                                              "result": {"ok": True}}
                return
            if self.behaviour == "late_withdrawal":
                self.events.append(cancel_event(request_id, True, t_ns=10))
                return
            if self.behaviour == "ignores_cancel":
                self.events.append(cancel_event(request_id, True))
                return
        self.events.append(cancel_event(request_id, False))

    def poll_id(self, rid: int, timeout_s: float):
        return self.responses.get(rid)

    def call(self, tool: str, arguments: dict, timeout_s: float = 30.0) -> dict:
        rid = self.fire_async(tool, arguments)
        return {"request_id": rid, "latency_s": 0.001, "timed_out": False,
                "response": self.responses.get(rid), "measure": {}}


class DeadDaemon(FakeDaemon):
    """Process that died before its first request ever started."""

    def __init__(self):
        super().__init__("dead")
        self.alive = False

    def fire_async(self, tool: str, arguments: dict) -> int:
        self.next_id += 1
        return self.next_id

    def cancel(self, request_id: int) -> None:  # pragma: no cover - asserted
        raise AssertionError("a dead daemon must not be sent a cancellation")


class LifecycleTests(unittest.TestCase):
    def test_finished_request_passes(self):
        events = [start_event(1), end_event(1)]
        obs = fsq.request_lifecycle(events, 1, process_alive=True)
        self.assertEqual(obs["classification"], "finished")
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertTrue(all(item["ok"] for item in verdict), verdict)

    def test_cancelled_request_passes(self):
        events = [start_event(1), cancel_event(1, True),
                  end_event(1, outcome="cancelled", cancelled_flag=True)]
        obs = fsq.request_lifecycle(events, 1, process_alive=True)
        self.assertEqual(obs["classification"], "cancelled")
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertTrue(all(item["ok"] for item in verdict), verdict)

    def test_foreign_cancel_recorded_unmatched_and_finished(self):
        events = [start_event(1), cancel_event(1, False), end_event(1)]
        obs = fsq.request_lifecycle(events, 1, process_alive=True)
        self.assertEqual(obs["classification"], "finished")
        self.assertFalse(obs["matched_cancel"])
        self.assertTrue(obs["unmatched_cancel"])
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertTrue(all(item["ok"] for item in verdict), verdict)

    def test_completed_despite_cancel_fails(self):
        events = [start_event(1), cancel_event(1, True),
                  end_event(1, outcome="ok", cancelled_flag=True)]
        obs = fsq.request_lifecycle(events, 1, process_alive=True)
        self.assertEqual(obs["classification"], "completed_despite_cancel")
        self.assertTrue(obs["withdrawal_before_end"])
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertFalse(all(item["ok"] for item in verdict))
        self.assertIn("completed_despite_cancel", verdict[0]["detail"])

    def test_end_strictly_before_matched_withdrawal_is_already_finished(self):
        events = [start_event(1), end_event(1, t_ns=5),
                  cancel_event(1, True, t_ns=6)]
        obs = fsq.request_lifecycle(events, 1, process_alive=True)
        self.assertEqual(obs["classification"], "finished_late_withdrawal")
        self.assertFalse(obs["withdrawal_before_end"])
        self.assertTrue(obs["late_matched_cancel"])
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertTrue(all(item["ok"] for item in verdict), verdict)

    def test_equal_timestamps_mean_withdrawal_reached_the_request(self):
        events = [start_event(1), cancel_event(1, True, t_ns=5),
                  end_event(1, t_ns=5)]
        obs = fsq.request_lifecycle(events, 1, process_alive=True)
        self.assertEqual(obs["classification"], "completed_despite_cancel")
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertFalse(all(item["ok"] for item in verdict), verdict)

    def test_cancelled_flag_true_with_late_timestamp_still_fails(self):
        events = [start_event(1), end_event(1, cancelled_flag=True, t_ns=5),
                  cancel_event(1, True, t_ns=6)]
        obs = fsq.request_lifecycle(events, 1, process_alive=True)
        self.assertEqual(obs["classification"], "completed_despite_cancel")
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertFalse(all(item["ok"] for item in verdict), verdict)

    def test_file_order_decides_when_timestamps_are_absent(self):
        before = [start_event(1), cancel_event(1, True, t_ns=None),
                  end_event(1, t_ns=None)]
        obs_before = fsq.request_lifecycle(before, 1, process_alive=True)
        self.assertEqual(obs_before["classification"], "completed_despite_cancel")
        after = [start_event(1), end_event(1, t_ns=None),
                 cancel_event(1, True, t_ns=None)]
        obs_after = fsq.request_lifecycle(after, 1, process_alive=True)
        self.assertEqual(obs_after["classification"], "finished_late_withdrawal")
        self.assertTrue(all(item["ok"]
                            for item in fsq.cancel_observation_verdict(obs_after)))

    def test_active_producer_past_deadline_fails(self):
        events = [start_event(1)]
        obs = fsq.request_lifecycle(events, 1, process_alive=True)
        self.assertEqual(obs["classification"], "active")
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertFalse(all(item["ok"] for item in verdict))
        self.assertIn("past deadline", verdict[0]["detail"])

    def test_dead_before_start_fails(self):
        obs = fsq.request_lifecycle([], 1, process_alive=False)
        self.assertEqual(obs["classification"], "dead_before_start")
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertFalse(all(item["ok"] for item in verdict))
        self.assertIn("dead_before_start", verdict[0]["detail"])

    def test_not_started_while_alive_fails(self):
        obs = fsq.request_lifecycle([], 1, process_alive=True)
        self.assertEqual(obs["classification"], "not_started")
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertFalse(all(item["ok"] for item in verdict))

    def test_process_dead_without_end_is_ended_without_record(self):
        obs = fsq.request_lifecycle([start_event(1)], 1, process_alive=False)
        self.assertEqual(obs["classification"], "ended_without_record")
        verdict = fsq.cancel_observation_verdict(obs)
        self.assertFalse(all(item["ok"] for item in verdict))

    def test_cli_null_request_id_matches(self):
        events = [start_event(None, "find"),
                  end_event(None, counters={"graph_builds": 0,
                                            "files_read": 3})]
        obs = fsq.request_lifecycle(events, None, process_alive=True)
        self.assertEqual(obs["classification"], "finished")
        self.assertEqual(obs["counters"]["files_read"], 3)


class WithdrawalTests(unittest.TestCase):
    def test_active_producer_past_deadline_is_detected(self):
        daemon = FakeDaemon("ignores_cancel")
        result = fsq.observe_withdrawal(daemon, "trace", {"symbol": "caller"},
                                        start_deadline_s=0.05,
                                        end_deadline_s=0.05)
        final = result["final"]
        self.assertEqual(final["classification"], "active")
        self.assertTrue(final.get("timed_out"))
        verdict = fsq.cancel_observation_verdict(final)
        self.assertFalse(all(item["ok"] for item in verdict), verdict)
        self.assertEqual(daemon.cancel_called_with, [result["request_id"]])

    def test_honoured_cancel_passes(self):
        daemon = FakeDaemon("cancel_honored")
        result = fsq.observe_withdrawal(daemon, "trace", {"symbol": "caller"},
                                        start_deadline_s=0.1,
                                        end_deadline_s=0.1)
        final = result["final"]
        self.assertEqual(final["classification"], "cancelled")
        self.assertTrue(result["cancel_recorded"])
        self.assertTrue(result["cancel_matched"])
        verdict = fsq.cancel_observation_verdict(final)
        self.assertTrue(all(item["ok"] for item in verdict), verdict)

    def test_finished_before_withdrawal_is_finished_not_failure(self):
        daemon = FakeDaemon("finish_immediately")
        result = fsq.observe_withdrawal(daemon, "trace", {"symbol": "caller"},
                                        start_deadline_s=0.1,
                                        end_deadline_s=0.1)
        final = result["final"]
        self.assertEqual(final["classification"], "finished")
        self.assertTrue(result["cancel_recorded"])
        self.assertFalse(result["cancel_matched"])
        verdict = fsq.cancel_observation_verdict(final)
        self.assertTrue(all(item["ok"] for item in verdict), verdict)

    def test_completed_despite_cancel_is_detected(self):
        daemon = FakeDaemon("completed_despite_cancel")
        result = fsq.observe_withdrawal(daemon, "trace", {"symbol": "caller"},
                                        start_deadline_s=0.1,
                                        end_deadline_s=0.1)
        final = result["final"]
        self.assertEqual(final["classification"], "completed_despite_cancel")
        self.assertTrue(result["cancel_matched"])
        verdict = fsq.cancel_observation_verdict(final)
        self.assertFalse(all(item["ok"] for item in verdict), verdict)
        strict = fsq.withdrawal_cell_checks(result)
        self.assertFalse(all(item["ok"] for item in strict), strict)

    def test_late_withdrawal_over_finished_work_never_passes_strict_cell(self):
        daemon = FakeDaemon("late_withdrawal")
        result = fsq.observe_withdrawal(daemon, "trace", {"symbol": "caller"},
                                        start_deadline_s=0.1,
                                        end_deadline_s=0.1)
        final = result["final"]
        self.assertEqual(final["classification"], "finished_late_withdrawal")
        self.assertTrue(result["cancel_matched"])
        self.assertTrue(result["ended_before_withdraw"])
        verdict = fsq.cancel_observation_verdict(final)
        self.assertTrue(all(item["ok"] for item in verdict), verdict)
        strict = fsq.withdrawal_cell_checks(result)
        failed = [item["name"] for item in strict if not item["ok"]]
        self.assertIn("request still in flight when withdrawal sent", failed)
        self.assertIn("request ended by cancellation", failed)

    def test_strict_withdrawal_cell_passes_only_on_honoured_cancel(self):
        daemon = FakeDaemon("cancel_honored")
        result = fsq.observe_withdrawal(daemon, "trace", {"symbol": "caller"},
                                        start_deadline_s=0.1,
                                        end_deadline_s=0.1)
        strict = fsq.withdrawal_cell_checks(result)
        self.assertTrue(all(item["ok"] for item in strict), strict)

    def test_dead_before_start_is_detected_and_no_cancel_sent(self):
        daemon = DeadDaemon()
        result = fsq.observe_withdrawal(daemon, "trace", {"symbol": "caller"},
                                        start_deadline_s=0.05,
                                        end_deadline_s=0.05)
        final = result["final"]
        self.assertEqual(final["classification"], "dead_before_start")
        self.assertFalse(result["cancel_sent"])
        verdict = fsq.cancel_observation_verdict(final)
        self.assertFalse(all(item["ok"] for item in verdict), verdict)

    def test_await_lifecycle_reports_timeout_for_active_request(self):
        daemon = FakeDaemon("ignores_cancel")
        rid = daemon.fire_async("trace", {})
        obs = fsq.await_lifecycle(daemon, rid, 0.05, lambda o: o["ended"])
        self.assertEqual(obs["classification"], "active")
        self.assertTrue(obs.get("timed_out"))


class MeasurementTests(unittest.TestCase):
    def test_payload_pending_v2_is_not_run_never_zero(self):
        pending, reason = fsq.payload_pending({"graph_coverage_evaluated": False})
        self.assertIsNone(pending)
        self.assertIn("not evaluated", reason)

    def test_payload_pending_v1_counts_references(self):
        payload = {"graph_coverage_evaluated": True,
                   "coverage": {"pending_references": ["a", "b", "c"]}}
        self.assertEqual(fsq.payload_pending(payload), (3, None))

    def test_payload_pending_breakdown_total(self):
        payload = {"graph_coverage_evaluated": True,
                   "coverage": {"pending_breakdown": {"total": 7}}}
        self.assertEqual(fsq.payload_pending(payload), (7, None))

    def test_payload_pending_evaluated_without_facts_reports_reason(self):
        pending, reason = fsq.payload_pending({"graph_coverage_evaluated": True})
        self.assertIsNone(pending)
        self.assertIn("absent", reason)

    def test_alloc_counters_only_reported_when_instrumented(self):
        run = {"measure": {"alloc_instrumented": False,
                           "counters": {"alloc_count": 5, "alloc_bytes": 10}}}
        counters = fsq.measure_counters(run)
        self.assertIsNone(counters["alloc_count"])
        self.assertIsNone(counters["alloc_bytes"])
        run["measure"]["alloc_instrumented"] = True
        counters = fsq.measure_counters(run)
        self.assertEqual(counters["alloc_count"], 5)
        self.assertEqual(counters["alloc_bytes"], 10)

    def test_measure_log_picks_last_end_and_counters(self):
        with tempfile.TemporaryDirectory() as td:
            log = Path(td) / "measure.jsonl"
            log.write_text("\n".join([
                json.dumps(start_event(1)),
                json.dumps(end_event(1, counters={"graph_builds": 1,
                                                  "files_read": 4})),
                json.dumps(start_event(2)),
                json.dumps(end_event(2, counters={"graph_builds": 0,
                                                  "files_read": 2})),
            ]) + "\n")
            summary = fsq.summarize_measure_log(log)
            self.assertEqual(summary["counters"]["graph_builds"], 0)
            self.assertEqual(summary["counters"]["files_read"], 2)
            self.assertEqual(fsq.measure_for_request(
                fsq.read_measure_events(log), 1)["counters"]["files_read"], 4)

    def test_comparable_payload_ignores_graph_source_only(self):
        cold = {"basis": {"graph_source": "built", "digest": "d"},
                "freshness": {"graph_source": "built"},
                "callers": ["caller"]}
        warm = {"basis": {"graph_source": "cache", "digest": "d"},
                "freshness": {"graph_source": "cache"},
                "callers": ["caller"]}
        self.assertEqual(fsq.comparable_payload(cold),
                         fsq.comparable_payload(warm))
        different = json.loads(json.dumps(warm))
        different["callers"] = []
        self.assertNotEqual(fsq.comparable_payload(cold),
                            fsq.comparable_payload(different))

    def test_cell_stats_small_n_p95_equals_max(self):
        runs = [{"wall_s": v} for v in (0.1, 0.5, 0.2)]
        stats = fsq.cell_stats(runs, "wall_s")
        self.assertEqual(stats["n"], 3)
        self.assertAlmostEqual(stats["p50"], 0.2)
        self.assertAlmostEqual(stats["max"], 0.5)
        self.assertAlmostEqual(stats["p95"], 0.5)

    @unittest.skipUnless(sys.platform.startswith("linux"), "inotify is Linux")
    def test_inotify_barrier_observes_source_open(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "a.rs").write_text("fn callee() {}\n")
            fd, libc, err = fsq.inotify_open_watch(root)
            self.assertIsNone(err)
            self.assertIsNotNone(fd)
            try:
                (root / "a.rs").read_text()
                opened = fsq.drain_inotify(fd, libc)
            finally:
                os.close(fd)
            self.assertIn("a.rs", opened)


class RenderTests(unittest.TestCase):
    def test_render_includes_environment_stats_and_not_run(self):
        report = fsq.Report()
        report.cell("mcp-find-v2-minimal", {
            "runs": [
                {"latency_s": 0.01, "graph_builds": 0, "files_read": 1,
                 "pending_evaluated": None,
                 "pending_not_evaluated_reason": "not evaluated by the v2 declaration contract",
                 "alloc_count": 10, "alloc_bytes": 1024,
                 "rss_peak_mib": 20.0},
                {"latency_s": 0.02, "graph_builds": 0, "files_read": 1,
                 "pending_evaluated": None,
                 "pending_not_evaluated_reason": "not evaluated by the v2 declaration contract",
                 "alloc_count": 10, "alloc_bytes": 1024,
                 "rss_peak_mib": 21.0},
            ],
            "latency": fsq.cell_stats([{"latency_s": 0.01},
                                       {"latency_s": 0.02}], "latency_s"),
            "rss": fsq.cell_stats([{"rss_peak_mib": 20.0},
                                   {"rss_peak_mib": 21.0}], "rss_peak_mib"),
        })
        report.check("mcp-find-v2-minimal", "no constructor on v2", True, "0")
        report.skip("mcp-find-big-marked", "full matrix", "quick suite")
        env_block = {
            "cognicode": "/bin/cognicode", "mcp": "/bin/cognicode-mcp",
            "version": "0.110.3", "head": "abc123", "reps": 2,
            "mode": "quick",
            "environment": {"platform": "Linux-test", "cpu_count": 64,
                            "mem_total_gib": 94.0, "python": "3.13"},
            "cognicode_sha256": "aaa", "mcp_sha256": "bbb",
            "started_at": "2026-01-01T00:00:00+0000",
            "duration_s": 12.5,
        }
        md = fsq.render_markdown(report, env_block)
        for needle in ("median p50", "| p95 |", "| max |", "N",
                       "Linux-test", "does not claim tail stability",
                       "NOT_RUN", "mcp-find-big-marked",
                       "not evaluated by the v2 declaration contract",
                       "mode: `quick`", "duration: 12.5s"):
            self.assertIn(needle, md)

    def test_render_shows_n_and_max_values(self):
        report = fsq.Report()
        report.cell("cli-cell", {
            "runs": [{"wall_s": 0.1}, {"wall_s": 0.4}],
            "wall": fsq.cell_stats([{"wall_s": 0.1}, {"wall_s": 0.4}], "wall_s"),
        })
        md = fsq.render_markdown(report, {
            "cognicode": "c", "mcp": "m", "version": "0.110.3",
            "head": "h", "reps": 2, "mode": "quick", "environment": {},
            "started_at": "t",
        })
        self.assertIn("| cli-cell | 2 | 0.250 | 0.400 | 0.400 |", md)


if __name__ == "__main__":
    unittest.main()
