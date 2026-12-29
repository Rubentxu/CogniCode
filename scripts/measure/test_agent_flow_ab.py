import hashlib
import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("agent_flow_ab.py")
SPEC = importlib.util.spec_from_file_location("agent_flow_ab", SCRIPT)
assert SPEC and SPEC.loader
harness = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = harness
SPEC.loader.exec_module(harness)

FIXED = "pub fn idle(x: i32) -> i32 { if x < 10 { x + 1 } else { x } }\n"
ORIGINAL = "pub fn idle(x: i32) -> i32 { x }\n"


def build_fixture_corpus(root):
    case_id = "X1-progress"
    files = {
        f"cases/{case_id}/candidate.rs": ORIGINAL,
        f"cases/{case_id}/visible_tests.rs": (
            "#[cfg(test)]\nmod visible {\n    use super::idle;\n"
            "    #[test] fn idle_preserves() { assert_eq!(idle(5), 5); }\n}\n"
        ),
        f"gold/{case_id}/hidden_tests.rs": (
            "#[cfg(test)]\nmod hidden {\n    use super::idle;\n"
            "    #[test] fn progress() { for x in 0..10 { assert!(idle(x) > x); } }\n}\n"
        ),
        f"gold/{case_id}/formal.json": json.dumps({
            "obligations": [{"symbol": "idle", "pre": "0 <= x && x < 10", "post": "out > x"}]
        }),
    }
    corpus = {
        "schema": "afv11-corpus/v1", "task": "TEST",
        "cases": [{
            "id": case_id, "family": "progress sentinel",
            "candidate": "SENTINEL_DEFECT idle returns its input",
            "contract": "idle progresses: out > x for 0 <= x < 10",
            "gold_class": "SENTINEL_GOLD",
            "witness": {"x": "SENTINEL_WITNESS"},
            "lane": {"kind": "scalar", "symbol": "idle",
                     "pre": "0 <= x && x < 10", "post": "out > x"},
        }],
    }
    files["corpus.json"] = json.dumps(corpus)
    for rel, text in files.items():
        dest = root / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(text)
    hashes = {rel: hashlib.sha256(text.encode()).hexdigest() for rel, text in files.items()}
    (root / "manifest.json").write_text(json.dumps(
        {"schema": "afv11-seal/v1", "files": len(hashes), "hashes_sha256": hashes}))
    return corpus["cases"][0]


class PureHelpers(unittest.TestCase):
    def test_pct_nearest_rank(self):
        self.assertEqual(harness.pct([40, 10, 30, 20], 50), 20)
        self.assertEqual(harness.pct([40, 10, 30, 20], 95), 40)
        self.assertEqual(harness.pct([7], 50), 7)
        self.assertIsNone(harness.pct([], 50))
        self.assertIsNone(harness.pct([None], 95))

    def test_lane_class_mirrors_score_py(self):
        self.assertEqual(harness.lane_class("proved_in_model"), "proved")
        self.assertEqual(harness.lane_class("refuted_in_model"), "refuted")
        self.assertEqual(harness.lane_class("insufficient_bound"), "unknown")
        self.assertEqual(harness.lane_class("vacuous"), "vacuous")
        self.assertEqual(harness.lane_class(None), "error_shape")
        self.assertEqual(
            harness.lane_class("modular:caller=unsupported,obligation=unknown_callee"),
            "not_established")

    def test_strip_kani_block(self):
        src = (
            "pub fn step(x: i32) -> i32 { x + 1 }\n"
            "#[kani::proof]\nfn check() { let y = step(1); assert!(y > 0); }\n"
            "pub fn other() -> i32 { 2 }\n"
        )
        out = harness.strip_kani_block(src)
        self.assertNotIn("kani", out)
        self.assertIn("pub fn step", out)
        self.assertIn("pub fn other", out)
        self.assertEqual(harness.strip_kani_block("pub fn a() {}\n"), "pub fn a() {}\n")

    def test_extract_step_increment(self):
        self.assertEqual(harness.extract_step_increment("used + 2"), 2)
        self.assertEqual(harness.extract_step_increment("used+1"), 1)
        self.assertIsNone(harness.extract_step_increment("used + x"))


class TranscriptParsing(unittest.TestCase):
    def test_observed_usage_and_tools(self):
        lines = [
            "muse: workspace root: /somewhere (banner noise)",
            json.dumps({"payload_type": "run.model.configured",
                        "payload": {"model_id": "muse-ember-1.1"}}),
            json.dumps({"payload_type": "tool.result",
                        "payload": {"correlation_facts": {"tool_name": "read_file"}}}),
            json.dumps({"payload_type": "tool.result",
                        "payload": {"correlation_facts": {"tool_name": "bash"}}}),
            json.dumps({"payload_type": "tool.result",
                        "payload": {"correlation_facts": {"tool_name": "read_file"}}}),
            json.dumps({"payload_type": "run.usage", "payload": {
                "calls": 3,
                "models": [{"model": "muse-ember-1.1", "input_tokens": 100,
                            "cached_tokens": 60, "output_tokens": 12,
                            "reasoning_tokens": 3, "calls": 3}]}}),
            "not json at all",
        ]
        parsed = harness.parse_transcript("\n".join(lines), "prompt")
        self.assertEqual(parsed["model_resolved"], "muse-ember-1.1")
        self.assertEqual(parsed["tokens_source"], "observed")
        self.assertEqual(parsed["tokens"],
                         {"input": 100, "cached": 60, "output": 12, "reasoning": 3})
        self.assertEqual(parsed["model_calls"], 3)
        self.assertEqual(parsed["tool_calls"], 3)
        self.assertEqual(parsed["tool_breakdown"], {"read_file": 2, "bash": 1})

    def test_estimated_without_usage(self):
        text = '{"payload_type": "something.else", "payload": {}}\n'
        parsed = harness.parse_transcript(text, "12345678")
        self.assertEqual(parsed["tokens_source"], "estimated")
        self.assertEqual(parsed["tokens"]["estimated_total"],
                         -(-(len(text) + 8) // 4))
        self.assertIsNone(parsed["model_calls"])

    def test_empty_transcript_is_none(self):
        parsed = harness.parse_transcript("  \n", "prompt")
        self.assertEqual(parsed["tokens_source"], "none")
        self.assertIsNone(parsed["tokens"])
        self.assertEqual(parsed["tool_calls"], 0)


class PromptSurface(unittest.TestCase):
    def setUp(self):
        self.case = {
            "id": "X1-progress", "family": "progress sentinel",
            "candidate": "SENTINEL_DEFECT idle returns its input",
            "contract": "idle progresses: out > x for 0 <= x < 10",
            "gold_class": "SENTINEL_GOLD",
            "witness": {"x": "SENTINEL_WITNESS"},
            "lane": {"kind": "scalar", "symbol": "idle",
                     "pre": "SENTINEL_PRE", "post": "SENTINEL_POST"},
        }

    def test_oracle_sentinels_never_reach_any_prompt(self):
        for arm in ("baseline", "producto"):
            prompt = harness.build_prompt(self.case, arm, "/pinned/cognicode", ORIGINAL)
            for sentinel in ("SENTINEL_DEFECT", "SENTINEL_GOLD", "SENTINEL_WITNESS",
                             "SENTINEL_PRE", "SENTINEL_POST"):
                self.assertNotIn(sentinel, prompt, f"{arm} leaked {sentinel}")
            self.assertIn(self.case["contract"], prompt)

    def test_arm_surfaces_differ_only_in_formal_block(self):
        base = harness.build_prompt(self.case, "baseline", "/pinned/cognicode", ORIGINAL)
        prod = harness.build_prompt(self.case, "producto", "/pinned/cognicode", ORIGINAL)
        self.assertNotIn("/pinned/cognicode", base)
        self.assertNotIn("verify-scalar", base)
        self.assertIn("/pinned/cognicode", prod)
        self.assertIn("verify-scalar --path candidate.rs", prod)
        self.assertIn("idle", prod)  # public function names come from visible code
        head, sep, _ = prod.partition("Formal verification tool available (optional, not required):")
        self.assertTrue(sep)
        self.assertTrue(head.endswith("\n") or head == base.split("Instructions:")[0])
        self.assertIn("Instructions:", prod)
        self.assertEqual(base.split("Instructions:", 1)[1],
                         prod.split("Instructions:", 1)[1])


class JudgeAndDryRun(unittest.TestCase):
    def test_judge_fixed_text_hidden_green_formal_not_run_labelled(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "corpus"
            root.mkdir()
            case = build_fixture_corpus(root)
            env = harness.build_env([])
            verdict = harness.judge_case(root, case, FIXED, "", Path(td) / "judge", env, 120)
            self.assertEqual(verdict["hidden"]["status"], "green")
            # Visible encodes the old behaviour: red, but never decisive.
            self.assertEqual(verdict["visible"]["status"], "red")
            self.assertEqual(verdict["formal"]["status"], "NOT_RUN")
            self.assertTrue(verdict["correct"])
            self.assertEqual(verdict["correct_basis"], "hidden_green_formal_NOT_RUN")

    def test_judge_no_json_lane_is_no_verdict_fallback(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "corpus"
            root.mkdir()
            case = build_fixture_corpus(root)
            fake_bin = Path(td) / "fake-cognicode"
            fake_bin.write_text("#!/bin/sh\necho 'unsupported construct' >&2\nexit 1\n")
            fake_bin.chmod(0o755)
            verdict = harness.judge_case(root, case, FIXED, str(fake_bin), Path(td) / "judge",
                                         harness.build_env([]), 120)
            self.assertEqual(verdict["formal"]["lane_class"], "error_shape")
            self.assertTrue(verdict["formal"]["no_verdict"])
            self.assertIsNone(verdict["formal_compatible"])
            self.assertTrue(verdict["correct"])  # hidden green, labelled fallback
            self.assertEqual(verdict["correct_basis"], "hidden_green_formal_NOT_RUN")

    def test_judge_original_text_hidden_red(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "corpus"
            root.mkdir()
            case = build_fixture_corpus(root)
            verdict = harness.judge_case(root, case, ORIGINAL, "", Path(td) / "judge",
                                         harness.build_env([]), 120)
            self.assertEqual(verdict["hidden"]["status"], "red")
            self.assertFalse(verdict["correct"])

    def test_verify_manifest_ok_and_tamper(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "corpus"
            root.mkdir()
            build_fixture_corpus(root)
            ok, sha, mismatches = harness.verify_manifest(root)
            self.assertTrue(ok)
            self.assertEqual(mismatches, [])
            self.assertEqual(sha, harness.sha256_file(root / "manifest.json"))
            (root / "cases/X1-progress/candidate.rs").write_text(FIXED)
            ok2, _, mismatches2 = harness.verify_manifest(root)
            self.assertFalse(ok2)
            self.assertTrue(any("candidate.rs" in m for m in mismatches2))

    def test_dry_run_traverses_copy_and_judge_without_model(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "corpus"
            root.mkdir()
            build_fixture_corpus(root)
            out_dir, work_dir = Path(td) / "out", Path(td) / "work"
            rc = harness.main([
                "--corpus-dir", str(root), "--out-dir", str(out_dir),
                "--work-dir", str(work_dir), "--reps", "1", "--no-model",
            ])
            self.assertEqual(rc, 0)
            receipt = json.loads((out_dir / "receipt.json").read_text())
            self.assertEqual(receipt["status"], "dry_run")
            self.assertTrue(receipt["corpus"]["manifest_ok_before"])
            self.assertTrue(receipt["corpus"]["manifest_ok_after"])
            self.assertEqual(len(receipt["runs"]), 2)  # 1 case x 2 arms x rep1
            for run in receipt["runs"]:
                self.assertEqual(run["status"], "dry_run_no_model")
                self.assertFalse(run["changed"])
                self.assertEqual(run["judge"]["hidden"]["status"], "red")
            self.assertEqual(receipt["aggregate"]["baseline"]["executed"], 0)
            table = (out_dir / "table.md").read_text()
            self.assertIn("DRY-RUN sin modelo", table)
            # Worktree copy really happened, without any gold material.
            wt = work_dir / "X1-progress__baseline__rep1" / "wt"
            self.assertTrue((wt / "candidate.rs").is_file())
            self.assertFalse((wt / "gold").exists())

    def test_manifest_mismatch_aborts_before_runs(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "corpus"
            root.mkdir()
            build_fixture_corpus(root)
            (root / "cases/X1-progress/candidate.rs").write_text(FIXED)
            rc = harness.main([
                "--corpus-dir", str(root), "--out-dir", str(Path(td) / "out"),
                "--work-dir", str(Path(td) / "work"), "--reps", "1", "--no-model",
            ])
            self.assertEqual(rc, 2)
            receipt = json.loads((Path(td) / "out/receipt.json").read_text())
            self.assertEqual(receipt["runs"], [])


class AggregateRender(unittest.TestCase):
    def _run(self, arm, status, correct=None, cause=None):
        return {
            "case": "X1-progress", "arm": arm, "rep": 1, "status": status, "cause": cause,
            "changed": True,
            "agent": {"wall_ms": 1000.0, "model_calls": 4, "tool_calls": 3,
                      "tokens_source": "observed",
                      "tokens": {"input": 500, "cached": 0, "output": 50, "reasoning": 5}},
            "judge": {"correct": correct, "hidden": {"status": "green"},
                      "formal": {"lane_class": "proved", "status": "ran"}},
        }

    def test_aggregate_rates_and_not_run(self):
        runs = [self._run("baseline", "completed", True),
                self._run("baseline", "timeout", False),
                self._run("producto", "not_run", None, "cogni_bin_missing:/nope")]
        runs[1]["rep"] = 2
        agg = harness.aggregate(runs)
        self.assertEqual(agg["baseline"]["executed"], 2)
        self.assertEqual(agg["baseline"]["correct_rate"], 0.5)
        self.assertEqual(agg["baseline"]["tokens_input_observed"], 1000)
        self.assertEqual(agg["baseline"]["wall_ms_p50"], 1000.0)
        self.assertEqual(agg["producto"]["executed"], 0)
        self.assertIsNone(agg["producto"]["correct_rate"])
        self.assertIn("cogni_bin_missing:/nope", agg["producto"]["not_run_causes"])

        receipt = {
            "mode": "agent",
            "corpus": {"manifest_sha256_before": "abc", "manifest_ok_before": True,
                       "manifest_ok_after": True},
            "pinned": {"model": "m", "effort": "medium", "timeout_s": 600, "reps": 1,
                       "cases": ["X1-progress"], "arms": ["baseline", "producto"],
                       "budget_runs_planned": 2},
            "aggregate": agg, "runs": runs,
        }
        md = harness.render_markdown(receipt)
        self.assertIn("| baseline | 2 | 1 | 0.5 |", md)
        self.assertIn("NOT_RUN x1", md)
        self.assertIn("cogni_bin_missing:/nope", md)


if __name__ == "__main__":
    unittest.main()

