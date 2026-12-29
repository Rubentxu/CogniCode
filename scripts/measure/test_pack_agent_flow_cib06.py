"""CIB-06 contracts for pack_agent_flow: frozen prompts, dev plan, forced final.

Offline tests at the same seams as the CIB-04 suite (scripted model and
executor). What they pin:

  - the sealed-corpus system prompt and the forced-final message in code
    are byte-identical to cib06_preregistro.json (frozen before sessions);
  - the CIB-06 corpus is the dev split only (8 prompt-cases, prompts only,
    trees resolve) and each gate shard plans 16 reproducible sessions;
  - the forced final round fires exactly once, tools-free, only on budget
    exhaustion: answered replaces the answer, error/empty keep the prior
    text, early completion never invokes it, and runs without the flag
    keep the legacy result shape (no `forced_final` key).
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
    (SCRIPT.with_name("cib06_preregistro.json")).read_text(encoding="utf-8"))
CORPUS = json.loads(
    (SCRIPT.with_name("cib06_corpus.json")).read_text(encoding="utf-8"))

PINNED = "6c838c56ee587ff5d64b9d417859581da1694b62"
CIB06_CASE = {
    "id": "CIB-Q01-r1",
    "tree": "cogni-root",
    "query": "Trace the paginated content-search path in CogniCode source.",
    "ground_truth": {"symbols": [], "required": []},
    "cib06": {
        "question_id": "CIB-Q01", "replica_index": 1, "split": "dev",
        "difficulty": "medium", "family": "reachability",
        "repo": "CogniCode", "pinned_commit": PINNED,
        "negative_design": False,
    },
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
        self.tools_seen = []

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
        self.tools_seen.append(list(tools))
        step = self.script.pop(0)
        if step[0] == "error":
            raise RuntimeError(step[1])
        self.calls += 1
        self.input_tokens += 10
        self.per_call.append({"ms": 1.0, "usage": {}, "stop_reason": None, "error": None})
        if step[0] == "tool":
            content = [{"type": "tool_use", "id": f"u{self.calls}",
                        "name": step[1], "input": step[2]}]
        elif step[0] == "tooltext":
            content = [{"type": "text", "text": step[1]},
                       {"type": "tool_use", "id": f"u{self.calls}",
                        "name": step[2], "input": step[3]}]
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

    def test_forced_final_message_matches_preregistration(self):
        self.assertEqual(
            paf.FORCED_FINAL_MESSAGE,
            PREREG["corrected_design"]["forced_final_user_message"])

    def test_user_message_matches_preregistered_template(self):
        template = PREREG["prompts"]["session_user_message_template"]
        expected = (template
                    .replace("{replica_text}", CIB06_CASE["query"])
                    .replace("{commit}", PINNED)
                    .replace("{repo}", "CogniCode"))
        self.assertEqual(paf.question_of(CIB06_CASE), expected)


class GatePlanContracts(unittest.TestCase):
    def test_corpus_is_the_dev_split_only(self):
        self.assertEqual(len(CORPUS["cases"]), 8)
        question_ids = sorted({c["cib06"]["question_id"] for c in CORPUS["cases"]})
        self.assertEqual(question_ids,
                         ["CIB-Q01", "CIB-Q02", "CIB-Q03", "CIB-Q04"])
        for case in CORPUS["cases"]:
            self.assertEqual(case["cib06"]["split"], "dev")
            self.assertEqual(case["ground_truth"]["required"], [])
            self.assertEqual(case["ground_truth"]["symbols"], [])

    def test_every_tree_resolves_to_a_real_directory(self):
        for tree in CORPUS["trees"]:
            resolved = (REPO_ROOT / tree["path"]).resolve()
            self.assertTrue(resolved.is_dir(),
                            f"{tree['id']} path {tree['path']} -> {resolved}")

    def test_gate_shards_plan_16_sessions_each(self):
        for arms in (["A", "C"], ["B", "D"]):
            plan_a = paf.cib02_plan(CORPUS["cases"], arms, 1, 351)
            plan_b = paf.cib02_plan(CORPUS["cases"], arms, 1, 351)
            self.assertEqual(plan_a, plan_b)
            self.assertEqual(len(plan_a), 16)
            self.assertEqual(len({s["session_id"] for s in plan_a}), 16)
            self.assertEqual({s["arm"] for s in plan_a}, set(arms))

    def test_preregistration_freezes_gate_and_envelope(self):
        self.assertEqual(PREREG["arithmetic_576_resolution"]
                         ["confirmatory_preregistered_sessions"], 96)
        self.assertEqual(PREREG["envelope_au351"]["attempt_total"]
                         ["model_calls_max"], 944)
        self.assertEqual(PREREG["gate_fase_a"]["G1"].count("0."), 3)


class ForcedFinalContracts(unittest.TestCase):
    def test_exhaustion_triggers_one_tools_free_final_answer(self):
        model = FakeModel([
            ("tool", "rg_search", {"pattern": "search_content"}),
            ("tool", "read_file", {"path": "a.rs"}),
            ("text", "- SearchContent bounds a page.\n- Cursor binds revision."),
        ])
        result = paf.run_case(FakeExecutor(), model, CIB06_CASE, "A", [], 2, 1500,
                              forced_final=True)
        self.assertEqual(result["status"], "budget_exhausted")
        self.assertEqual(model.calls, 3)
        self.assertEqual(model.tools_seen[-1], [])
        self.assertEqual(result["answer"],
                         "- SearchContent bounds a page.\n- Cursor binds revision.")
        self.assertEqual(result["forced_final"]["outcome"], "answered")
        self.assertTrue(result["forced_final"]["invoked"])
        self.assertEqual(result["provider_usage"]["model_calls"], 3)
        self.assertIn("elapsed_ms", result["trace"][0])

    def test_early_completion_never_invokes_forced_final(self):
        model = FakeModel([
            ("tool", "rg_search", {"pattern": "search_content"}),
            ("text", "- Done."),
        ])
        result = paf.run_case(FakeExecutor(), model, CIB06_CASE, "A", [], 24, 1500,
                              forced_final=True)
        self.assertEqual(result["status"], "completed")
        self.assertEqual(model.calls, 2)
        self.assertFalse(result["forced_final"]["invoked"])
        self.assertEqual(result["forced_final"]["outcome"], "not_invoked")
        self.assertEqual(result["answer"], "- Done.")

    def test_forced_error_keeps_prior_answer_text(self):
        model = FakeModel([
            ("tooltext", "Let me look.", "rg_search", {"pattern": "cursor"}),
            ("error", "provider down"),
        ])
        result = paf.run_case(FakeExecutor(), model, CIB06_CASE, "A", [], 1, 1500,
                              forced_final=True)
        self.assertEqual(result["status"], "budget_exhausted")
        self.assertEqual(result["answer"], "Let me look.")
        self.assertEqual(result["forced_final"]["outcome"], "error")
        self.assertIn("provider down", result["forced_final"]["error"])

    def test_forced_empty_keeps_prior_answer_text(self):
        model = FakeModel([
            ("tooltext", "Let me look.", "rg_search", {"pattern": "cursor"}),
            ("text", ""),
        ])
        result = paf.run_case(FakeExecutor(), model, CIB06_CASE, "A", [], 1, 1500,
                              forced_final=True)
        self.assertEqual(result["answer"], "Let me look.")
        self.assertEqual(result["forced_final"]["outcome"], "empty")

    def test_without_flag_legacy_shape_is_kept(self):
        model = FakeModel([
            ("tool", "rg_search", {"pattern": "search_content"}),
            ("tool", "rg_search", {"pattern": "cursor"}),
        ])
        result = paf.run_case(FakeExecutor(), model, CIB06_CASE, "A", [], 2, 1500)
        self.assertEqual(result["status"], "budget_exhausted")
        self.assertEqual(model.calls, 2)
        self.assertNotIn("forced_final", result)


if __name__ == "__main__":
    unittest.main()
