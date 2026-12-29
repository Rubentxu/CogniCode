"""CIB-04 contracts for pack_agent_flow: frozen prompts, 32-session plan.

Offline tests at the same seams as the CIB-01/CIB-02 suites (scripted model
and executor). What they pin:

  - the CIB-04 system prompt in code is byte-identical to the prompt frozen
    in cib04_preregistro.json before any pilot session;
  - the CIB-04 user message is the preregistered template (replica text,
    pinned commit, repo, atomic-claims contract) and the legacy message
    shape is unchanged for non-CIB-04 cases;
  - the pilot plan is 8 prompt-cases x 4 profiles x 1 rep = 32 unique
    sessions in a reproducible seed-349 order;
  - a CIB-04 run_case uses the CIB-04 system prompt and stamps elapsed_ms
    on trace entries, while a legacy case keeps the old trace shape.
"""

import importlib.util
import json
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("pack_agent_flow.py")
REPO_ROOT = SCRIPT.resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("pack_agent_flow", SCRIPT)
assert SPEC and SPEC.loader
paf = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = paf
SPEC.loader.exec_module(paf)

PREREG = json.loads(
    (SCRIPT.with_name("cib04_preregistro.json")).read_text(encoding="utf-8"))
CORPUS = json.loads(
    (SCRIPT.with_name("cib04_corpus.json")).read_text(encoding="utf-8"))

PINNED = "c9499a33028ca5208d2825e1ed08f7043e17293e"
CIB04_CASE = {
    "id": "CIB-Q05-r1",
    "tree": "guard-root",
    "query": "Describe guard's path from adoption decision to authorized result.",
    "ground_truth": {"symbols": [], "required": []},
    "cib04": {
        "question_id": "CIB-Q05", "replica_index": 1, "split": "pilot",
        "difficulty": "medium", "family": "decision-contract",
        "repo": "cognicode-guard", "pinned_commit": PINNED,
        "negative_design": False,
    },
}
LEGACY_CASE = {
    "id": "cib01-single-flight",
    "tree": "app",
    "query": "single flight",
    "ground_truth": {"symbols": [{"name": "SingleFlight"}], "required": ["SingleFlight"]},
}


class FakeModel:
    def __init__(self, script):
        self.script = list(script)
        self.per_call = []
        self.calls = 0
        self.input_tokens = 0
        self.output_tokens = 0
        self.cache_read_input_tokens = 0
        self.cache_creation_input_tokens = 0
        self.reasoning_tokens = None
        self.systems_seen = []

    def usage_snapshot(self):
        return {
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "cache_read_input_tokens": self.cache_read_input_tokens,
            "cache_creation_input_tokens": self.cache_creation_input_tokens,
            "reasoning_tokens": self.reasoning_tokens,
            "model_calls": self.calls,
            "fields_seen": [],
        }

    def ask(self, system, messages, tools, max_tokens):
        self.systems_seen.append(system)
        step = self.script.pop(0)
        self.calls += 1
        self.input_tokens += 10
        self.per_call.append({"ms": 1.0, "usage": {}, "stop_reason": None, "error": None})
        if step[0] == "tool":
            content = [{"type": "tool_use", "id": f"u{self.calls}",
                        "name": step[1], "input": step[2]}]
        else:
            content = [{"type": "text", "text": step[1]}]
        return {"answer": {"content": content}, "ms": 1.0}


class FakeExecutor:
    def call(self, name, arguments):
        return {"text": "evidence text", "bytes": 13, "ms": 1.0,
                "failed": False, "timed_out": False, "kind": "shell"}

    def close(self):
        return None


class FrozenPromptContracts(unittest.TestCase):
    def test_system_prompt_matches_preregistration(self):
        self.assertEqual(paf.CIB04_SYSTEM,
                         PREREG["prompts"]["system_prompt_cib04"])

    def test_user_message_matches_preregistered_template(self):
        template = PREREG["prompts"]["session_user_message_template"]
        expected = (template
                    .replace("{replica_text}", CIB04_CASE["query"])
                    .replace("{commit}", PINNED)
                    .replace("{repo}", "cognicode-guard"))
        self.assertEqual(paf.question_of(CIB04_CASE), expected)

    def test_legacy_question_shape_unchanged(self):
        self.assertEqual(
            paf.question_of(LEGACY_CASE),
            "single flight\n"
            "Name the symbol or symbols of the project that answer this, with the file "
            "where each one is declared.")


class PilotPlanContracts(unittest.TestCase):
    def test_corpus_is_the_pilot_split_only(self):
        self.assertEqual(len(CORPUS["cases"]), 8)
        question_ids = sorted({c["cib04"]["question_id"] for c in CORPUS["cases"]})
        self.assertEqual(question_ids,
                         ["CIB-Q05", "CIB-Q06", "CIB-Q07", "CIB-Q08"])
        for case in CORPUS["cases"]:
            self.assertEqual(case["cib04"]["split"], "pilot")
            # No gold in the runner corpus: required stays empty by design.
            self.assertEqual(case["ground_truth"]["required"], [])
            self.assertEqual(case["ground_truth"]["symbols"], [])

    def test_every_tree_resolves_to_a_real_directory(self):
        # Regression for attempt 1: "../<sibling>" from the worktree root
        # resolved inside .worktrees/ to directories that do not exist, so
        # every tool call failed and the C/D MCP servers exited instantly.
        for tree in CORPUS["trees"]:
            resolved = (REPO_ROOT / tree["path"]).resolve()
            self.assertTrue(resolved.is_dir(),
                            f"{tree['id']} path {tree['path']} -> {resolved}")

    def test_plan_is_32_unique_sessions_reproducible(self):
        plan_a = paf.cib02_plan(CORPUS["cases"], paf.PROFILES, 1, 349)
        plan_b = paf.cib02_plan(CORPUS["cases"], paf.PROFILES, 1, 349)
        self.assertEqual(plan_a, plan_b)
        self.assertEqual(len(plan_a), 32)
        self.assertEqual(len({s["session_id"] for s in plan_a}), 32)
        self.assertEqual([s["position"] for s in plan_a], list(range(32)))

    def test_preregistration_freezes_the_same_design(self):
        self.assertEqual(PREREG["sessions_design"]["total_sessions"], 32)
        self.assertEqual(PREREG["sessions_design"]["seed"], 349)
        self.assertEqual(PREREG["split_decision"]["holdout_questions_consumed"], [])
        self.assertEqual(PREREG["split_decision"]["dev_questions_consumed"], [])


class RunCaseContracts(unittest.TestCase):
    def test_cib04_run_uses_frozen_system_and_stamps_elapsed(self):
        model = FakeModel([
            ("tool", "rg_search", {"pattern": "verifier"}),
            ("text", "- Guard refuses self-authorisation, see a.rs:10-12."),
        ])
        result = paf.run_case(FakeExecutor(), model, CIB04_CASE, "A", [], 8, 1200)
        self.assertEqual(model.systems_seen[0], paf.CIB04_SYSTEM)
        self.assertIn("elapsed_ms", result["trace"][0])
        self.assertEqual(result["trace"][0]["outcome"], "supported")

    def test_legacy_run_keeps_old_system_and_trace_shape(self):
        model = FakeModel([
            ("tool", "rg_search", {"pattern": "SingleFlight"}),
            ("text", "SingleFlight is in single_flight.rs:65."),
        ])
        result = paf.run_case(FakeExecutor(), model, LEGACY_CASE, "A", [], 8, 1200)
        self.assertEqual(model.systems_seen[0], paf.SYSTEM)
        self.assertNotIn("elapsed_ms", result["trace"][0])


if __name__ == "__main__":
    unittest.main()
