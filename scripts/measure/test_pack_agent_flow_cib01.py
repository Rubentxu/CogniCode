"""CIB-01 contracts for pack_agent_flow: arms, usage, estimate, evaluator, preservation.

These tests carry no network and no real model: the model and the tool
surface are scripted fakes at the same seams the runner uses in production
(`ask` returning Anthropic-shaped blocks, `call` returning text/bytes/ms).
What they pin is the measurement contract: provider usage and tool I/O are
kept apart, reasoning is null when unsupplied, a fallen run keeps its
record, and the evaluator separates a wrong answer from a stale citation.
"""

import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("pack_agent_flow.py")
REPO_ROOT = SCRIPT.resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("pack_agent_flow", SCRIPT)
assert SPEC and SPEC.loader
paf = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = paf
SPEC.loader.exec_module(paf)

PINNED = "a1a814ef8f84175d1cd6bdc0964bd944937a0281"


def make_tree(base: Path) -> Path:
    lines = ["// filler"] * 100
    lines[9] = "pub fn unrelated() {}"
    lines[64] = "pub struct SingleFlight<K, T, E> {"
    lines[65] = "    flights: Mutex<HashMap<K, Arc<Flight<T, E>>>>,"
    lines[66] = "}"
    (base / "single_flight.rs").write_text("\n".join(lines) + "\n", encoding="utf-8")
    (base / "other.rs").write_text("pub struct OtherThing;\n", encoding="utf-8")
    return base


CASE = {
    "id": "cib01-single-flight",
    "tree": "app",
    "query": "single flight",
    "ground_truth": {
        "symbols": [{"name": "SingleFlight", "file": "single_flight.rs", "lines": [65, 67]}],
        "required": ["SingleFlight"],
    },
}


class FakeModel:
    """A scripted model at the ask() seam, with the runner's usage counters."""

    def __init__(self, script):
        self.script = list(script)
        self.per_call = []
        self.calls = 0
        self.input_tokens = 0
        self.output_tokens = 0
        self.cache_read_input_tokens = 0
        self.cache_creation_input_tokens = 0
        self.reasoning_tokens = None

    def usage_snapshot(self):
        return {
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "cache_read_input_tokens": self.cache_read_input_tokens,
            "cache_creation_input_tokens": self.cache_creation_input_tokens,
            "reasoning_tokens": self.reasoning_tokens,
            "model_calls": self.calls,
            "fields_seen": ["input_tokens", "output_tokens"],
        }

    def ask(self, system, messages, tools, max_tokens):
        step = self.script.pop(0)
        if step[0] == "timeout":
            self.per_call.append({"ms": 5.0, "usage": None, "stop_reason": None,
                                  "error": "timeout"})
            raise paf.ModelTimeout("the model did not answer within 1s")
        if step[0] == "error":
            self.per_call.append({"ms": 5.0, "usage": None, "stop_reason": None,
                                  "error": "http 500"})
            raise paf.ModelError("the model answered 500: boom")
        self.calls += 1
        self.input_tokens += 100
        self.output_tokens += 10
        self.cache_read_input_tokens += 40
        self.reasoning_tokens = (self.reasoning_tokens or 0) + 5
        self.per_call.append({"ms": 7.0, "usage": {"input_tokens": 100}, "stop_reason": None,
                              "error": None})
        if step[0] == "tool":
            content = [{"type": "tool_use", "id": "u1", "name": step[1], "input": step[2]}]
        else:
            content = [{"type": "text", "text": step[1]}]
        return {"answer": {"content": content}, "ms": 7.0}


class FakeExecutor:
    def call(self, tool, arguments):
        text = "single_flight.rs:65: pub struct SingleFlight"
        return {"text": text, "bytes": len(text.encode()), "ms": 1.5,
                "failed": False, "timed_out": False, "kind": "shell"}

    def close(self):
        return None


class ProviderUsageContracts(unittest.TestCase):
    def test_minimax_shaped_usage_keeps_cache_and_thinking_separate(self):
        usage = paf.provider_usage_of({
            "input_tokens": 38,
            "output_tokens": 21,
            "cache_read_input_tokens": 0,
            "output_tokens_details": {"thinking_tokens": 19},
        })
        self.assertEqual(usage["input_tokens"], 38)
        self.assertEqual(usage["output_tokens"], 21)
        self.assertEqual(usage["cache_read_input_tokens"], 0)
        self.assertEqual(usage["reasoning_tokens"], 19)

    def test_reasoning_is_null_when_the_provider_supplies_none(self):
        usage = paf.provider_usage_of({"input_tokens": 1, "output_tokens": 2})
        self.assertIsNone(usage["reasoning_tokens"])
        self.assertEqual(usage["cache_read_input_tokens"], 0)
        self.assertEqual(usage["cache_creation_input_tokens"], 0)

    def test_openai_shaped_cached_tokens_are_read(self):
        usage = paf.provider_usage_of({
            "prompt_tokens": 10,
            "completion_tokens": 3,
            "prompt_tokens_details": {"cached_tokens": 4},
            "completion_tokens_details": {"reasoning_tokens": 2},
        })
        # completion_tokens_details is not read as reasoning by design: only
        # output_tokens_details/reasoning_tokens are. Cached still surfaces.
        self.assertEqual(usage["cache_read_input_tokens"], 4)
        self.assertEqual(usage["input_tokens"], 10)


class EstimateContracts(unittest.TestCase):
    def test_estimate_names_its_method_and_stays_separate_from_usage(self):
        tokens, method = paf.estimate_tokens("x" * 400)
        self.assertTrue(method)
        self.assertGreater(tokens, 0)
        if method == "bytes_div_4_heuristic":
            self.assertEqual(tokens, 100)
        empty, _ = paf.estimate_tokens("")
        self.assertEqual(empty, 0)


class EvaluatorContracts(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = make_tree(Path(self.tmp.name))

    def tearDown(self):
        self.tmp.cleanup()

    def evaluate(self, answer, pinned=PINNED, head=PINNED):
        return paf.evaluate_answer(answer, CASE, str(self.root), pinned, head)

    def test_correct_answer_with_current_citation(self):
        result = self.evaluate("`SingleFlight` is declared in single_flight.rs:65.")
        self.assertEqual(result["verdict"], "correct")
        self.assertTrue(result["fact"]["ok"])
        self.assertEqual(result["location"]["citations"][0]["verdict"], "current")

    def test_wrong_answer_is_wrong_even_with_a_real_citation(self):
        result = self.evaluate("`OtherThing` lives in single_flight.rs:65.")
        self.assertEqual(result["verdict"], "wrong_answer")
        self.assertFalse(result["fact"]["ok"])

    def test_stale_citation_right_file_wrong_line(self):
        result = self.evaluate("`SingleFlight` is in single_flight.rs:10.")
        self.assertEqual(result["verdict"], "stale_citation")
        self.assertEqual(result["location"]["citations"][0]["verdict"], "stale")

    def test_citation_to_another_file_is_wrong_file(self):
        result = self.evaluate("`SingleFlight` is in other.rs:1.")
        self.assertEqual(result["location"]["citations"][0]["verdict"], "wrong_file")
        self.assertEqual(result["verdict"], "stale_citation")

    def test_citation_to_nothing_is_missing_file(self):
        result = self.evaluate("`SingleFlight` is in ghost.rs:3.")
        self.assertEqual(result["location"]["citations"][0]["verdict"], "missing_file")

    def test_no_citation_at_all_is_missing_not_stale(self):
        result = self.evaluate("`SingleFlight` is the single-flight primitive.")
        self.assertEqual(result["verdict"], "missing_citation")
        self.assertEqual(result["location"]["citations"], [])

    def test_repo_relative_citation_resolves_inside_the_tree(self):
        result = self.evaluate(
            "`SingleFlight` is declared in "
            "crates/cognicode-core/src/application/single_flight.rs:65.")
        self.assertEqual(result["location"]["citations"][0]["verdict"], "current")
        self.assertEqual(result["location"]["citations"][0]["resolved_file"],
                         "single_flight.rs")
        stale = self.evaluate(
            "`SingleFlight` is in crates/cognicode-core/src/application/other.rs:1.")
        self.assertEqual(stale["location"]["citations"][0]["verdict"], "wrong_file")

    def test_revision_mismatch_is_named_not_hidden(self):
        result = self.evaluate(
            "`SingleFlight` is declared in single_flight.rs:65.",
            pinned=PINNED, head="0" * 40)
        self.assertEqual(result["verdict"], "revision_mismatch")
        self.assertFalse(result["revision"]["match"])


class ShellExecutorContracts(unittest.TestCase):
    def test_rg_and_read_stay_inside_the_tree(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = make_tree(Path(tmp))
            shell = paf.ShellExecutor(str(root))
            found = shell.call("rg_search", {"pattern": "SingleFlight"})
            self.assertFalse(found["failed"])
            self.assertIn("SingleFlight", found["text"])
            read = shell.call("read_file", {"path": "single_flight.rs", "offset": 65, "limit": 1})
            self.assertIn("pub struct SingleFlight", read["text"])
            escape = shell.call("read_file", {"path": "../outside.rs"})
            self.assertTrue(escape["failed"])
            missing = shell.call("read_file", {"path": "nope.rs"})
            self.assertTrue(missing["failed"])


class RunPreservationContracts(unittest.TestCase):
    def test_timeout_run_keeps_trace_usage_and_partial_record(self):
        model = FakeModel([("tool", "rg_search", {"pattern": "SingleFlight"}), ("timeout",)])
        result = paf.run_case(FakeExecutor(), model, CASE, "A", [], 8, 1200)
        self.assertEqual(result["status"], "timeout")
        self.assertEqual(result["stopped_by"], "timeout")
        self.assertEqual(result["provider_usage"]["input_tokens"], 100)
        self.assertEqual(result["provider_usage"]["reasoning_tokens"], 5)
        self.assertEqual(result["tool_io"]["calls"], 1)
        self.assertGreater(result["tool_io"]["bytes"], 0)
        self.assertEqual(len(result["model_calls"]), 2)
        self.assertIsNone(result["model_calls"][1]["usage"])

    def test_completed_run_keeps_estimated_tokens_apart_from_provider_usage(self):
        model = FakeModel([
            ("tool", "rg_search", {"pattern": "SingleFlight"}),
            ("text", "SingleFlight is in single_flight.rs:65."),
        ])
        result = paf.run_case(FakeExecutor(), model, CASE, "A", [], 8, 1200)
        self.assertEqual(result["status"], "completed")
        self.assertTrue(result["success"])
        self.assertEqual(result["provider_usage"]["input_tokens"], 200)
        self.assertNotEqual(result["provider_usage"]["input_tokens"],
                            result["tool_io"]["estimated_tokens"])
        self.assertEqual(result["tool_io"]["by_kind"]["shell"]["calls"], 1)

    def test_budget_exhausted_run_is_preserved(self):
        model = FakeModel([("tool", "rg_search", {"pattern": "x"})] * 4)
        result = paf.run_case(FakeExecutor(), model, CASE, "A", [], 2, 1200)
        self.assertEqual(result["status"], "budget_exhausted")
        self.assertEqual(result["provider_usage"]["model_calls"], 2)


class ArmContracts(unittest.TestCase):
    def test_c_extends_a_and_neither_offers_guard(self):
        # CIB-01 contract, scoped to its two arms: Guard enters only in
        # CIB-02 profile D as a read-only consultive surface.
        self.assertTrue(set(paf.ARM_TOOL_NAMES["A"]) < set(paf.ARM_TOOL_NAMES["C"]))
        for arm in ("A", "C"):
            for name in paf.ARM_TOOL_NAMES[arm]:
                self.assertNotIn("guard", name.lower())

    def test_arm_a_builds_shell_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            executor, tools, _setup = paf.build_executor(
                "A", "", "/nonexistent/rust-analyzer", tmp)
            try:
                self.assertEqual([t["name"] for t in tools], list(paf.SHELL_TOOL_NAMES))
            finally:
                executor.close()

    def test_arm_c_without_binaries_fails_loudly(self):
        with tempfile.TemporaryDirectory() as tmp, self.assertRaises(RuntimeError):
            paf.build_executor("C", "/nonexistent/cognicode-mcp",
                               "/nonexistent/rust-analyzer", tmp)

    def test_lsp_unavailable_is_a_failed_tool_answer_not_a_crash(self):
        with tempfile.TemporaryDirectory() as tmp:
            lsp = paf.LspExecutor(tmp, "/nonexistent/rust-analyzer", wait_s=1.0)
            answer = lsp.call("lsp_definition", {"file": "a.rs", "symbol": "Thing"})
            self.assertTrue(answer["failed"])
            self.assertIn("unavailable", answer["text"])


class CorpusContracts(unittest.TestCase):
    def test_cib01_corpus_freezes_two_questions_at_the_pinned_revision(self):
        corpus = json.loads(
            (SCRIPT.with_name("cib01_corpus.json")).read_text(encoding="utf-8"))
        self.assertEqual(len(corpus["cases"]), 2)
        self.assertEqual(len(corpus["base_revision"]), 40)
        trees = {tree["id"]: tree for tree in corpus["trees"]}
        for case in corpus["cases"]:
            self.assertFalse(case["negative"])
            truth = case["ground_truth"]
            self.assertTrue(truth["required"])
            for symbol in truth["symbols"]:
                path = REPO_ROOT / trees[case["tree"]]["path"] / symbol["file"]
                self.assertTrue(path.is_file(), str(path))
                lines = path.read_text(encoding="utf-8").splitlines()
                first = symbol["lines"][0]
                self.assertIn(symbol["name"], lines[first - 1])


if __name__ == "__main__":
    unittest.main()
