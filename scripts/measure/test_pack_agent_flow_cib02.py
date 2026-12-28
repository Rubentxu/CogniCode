"""CIB-02 contracts for pack_agent_flow: profiles A/B/C/D, Guard read-only, smoke plan.

Offline tests at the same seams as the CIB-01 suite (scripted model and
executors). What they pin:

  - the four profiles nest exactly: A shell, B +LSP, C +CogniCode, D +Guard
    consultive read-only; terminal (shell) is present in every profile.
  - no profile offers a `ctx` or codegraph fallback tool, and every profile
    registry names what it denies, so contamination is a test failure, not
    a reading of the trace.
  - D cannot admit or edit: Guard mutation/admission tools are denied by
    the Guard executor without reaching the Guard session.
  - a not-offered tool reads `unsupported`, a failed or timed-out tool
    reads `unknown`, each with its reason; the record names the tools
    effectively invoked.
  - the CIB-02 smoke plan is 2 questions x 4 profiles x 2 repetitions in a
    reproducible shuffled order, with the Guard strata kept apart.
"""

import importlib.util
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

CASE = {
    "id": "cib01-single-flight",
    "tree": "app",
    "query": "single flight",
    "ground_truth": {
        "symbols": [{"name": "SingleFlight", "file": "single_flight.rs", "lines": [65, 67]}],
        "required": ["SingleFlight"],
    },
}
CASE2 = {
    "id": "cib01-file-facts-cache",
    "tree": "app",
    "query": "file facts cache",
    "ground_truth": {
        "symbols": [{"name": "FileFactsCache", "file": "f.rs", "lines": [1, 2]}],
        "required": ["FileFactsCache"],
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


class FakeGuardSession:
    """Records every call; the D read-only contract is that mutations never arrive."""

    def __init__(self):
        self.calls = []

    def tools(self):
        return [{"name": name, "description": name,
                 "inputSchema": {"type": "object", "properties": {}}}
                for name in paf.GUARD_READONLY_TOOLS]

    def call(self, tool, arguments):
        self.calls.append(tool)
        return {"text": "catalogue", "bytes": 9, "ms": 1.0, "failed": False}

    def close(self):
        return None


class ProfileSurfaceContracts(unittest.TestCase):
    def test_profiles_nest_and_terminal_is_always_present(self):
        self.assertEqual(paf.PROFILES, ("A", "B", "C", "D"))
        names = {arm: set(paf.ARM_TOOL_NAMES[arm]) for arm in paf.PROFILES}
        self.assertTrue(set(paf.SHELL_TOOL_NAMES) <= names["A"])
        self.assertEqual(names["A"], set(paf.SHELL_TOOL_NAMES))
        self.assertEqual(names["B"], names["A"] | set(paf.LSP_TOOL_NAMES))
        self.assertEqual(names["C"], names["B"] | set(paf.COGNI_TOOL_NAMES))
        self.assertEqual(names["D"], names["C"] | set(paf.GUARD_READONLY_TOOLS))
        self.assertTrue(names["A"] < names["B"] < names["C"] < names["D"])

    def test_no_profile_offers_ctx_or_codegraph_fallback(self):
        for arm in paf.PROFILES:
            for name in paf.ARM_TOOL_NAMES[arm]:
                self.assertNotIn("ctx", name)
                self.assertNotIn("codegraph", name)
            for fallback in paf.FALLBACK_TOOL_NAMES:
                self.assertIn(fallback, paf.ARM_DENIED_TOOLS[arm])

    def test_registry_names_allowed_and_denied_disjointly(self):
        for arm in paf.PROFILES:
            allowed = set(paf.ARM_TOOL_NAMES[arm])
            denied = set(paf.ARM_DENIED_TOOLS[arm])
            self.assertFalse(allowed & denied, arm)
            # A denies LSP/CogniCode/Guard; B denies CogniCode/Guard; C and
            # the read-only D deny every Guard mutation and admission tool.
            self.assertTrue(set(paf.GUARD_DENIED_TOOLS) <= denied - allowed | denied)
            for mutation in paf.GUARD_DENIED_TOOLS:
                self.assertIn(mutation, denied, (arm, mutation))
                self.assertNotIn(mutation, allowed, (arm, mutation))
        self.assertTrue(set(paf.LSP_TOOL_NAMES) <= set(paf.ARM_DENIED_TOOLS["A"]))
        self.assertTrue(set(paf.COGNI_TOOL_NAMES) <= set(paf.ARM_DENIED_TOOLS["A"]))
        self.assertTrue(set(paf.COGNI_TOOL_NAMES) <= set(paf.ARM_DENIED_TOOLS["B"]))
        self.assertTrue(set(paf.GUARD_READONLY_TOOLS) <= set(paf.ARM_DENIED_TOOLS["C"]))

    def test_arm_b_builds_shell_plus_lsp_without_cogni_server(self):
        with tempfile.TemporaryDirectory() as tmp:
            # build_executor only checks executability (the server starts on
            # first LSP call): a dummy executable stands in for rust-analyzer.
            dummy = Path(tmp) / "rust-analyzer"
            dummy.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            dummy.chmod(0o755)
            executor, tools, _setup = paf.build_executor(
                "B", "", str(dummy), tmp)
            try:
                offered = [t["name"] for t in tools]
                self.assertEqual(offered,
                                 list(paf.SHELL_TOOL_NAMES) + list(paf.LSP_TOOL_NAMES))
            finally:
                executor.close()

    def test_arm_d_without_guard_binary_fails_loudly(self):
        with tempfile.TemporaryDirectory() as tmp, self.assertRaises(RuntimeError):
            paf.build_executor("D", "/nonexistent/cognicode-mcp",
                               "/nonexistent/rust-analyzer", tmp,
                               guard_server="/nonexistent/cognicode-guard-mcp")


class GuardReadOnlyContracts(unittest.TestCase):
    def test_consultive_tools_route_to_the_guard_session(self):
        session = FakeGuardSession()
        guard = paf.GuardExecutor(session)
        answer = guard.call("guard_next_actions", {})
        self.assertFalse(answer["failed"])
        self.assertEqual(answer["kind"], "guard")
        self.assertEqual(session.calls, ["guard_next_actions"])

    def test_mutation_and_admission_tools_never_reach_the_session(self):
        session = FakeGuardSession()
        guard = paf.GuardExecutor(session)
        for tool in ("guard_check", "guard_evolution_transition",
                     "guard_ledger_decision_record", "guard_propose_transition",
                     "guard_profile_set", "guard_fix_apply", "anything_else"):
            answer = guard.call(tool, {"patch": "edit everything"})
            self.assertTrue(answer["failed"], tool)
            self.assertTrue(answer.get("denied"), tool)
            self.assertEqual(answer["kind"], "guard")
        self.assertEqual(session.calls, [])


class OutcomeContracts(unittest.TestCase):
    def test_not_offered_tool_is_unsupported_with_reason(self):
        executor = paf.CompositeExecutor({})
        model = FakeModel([
            ("tool", "lsp_definition", {"file": "a.rs", "symbol": "X"}),
            ("text", "SingleFlight is in single_flight.rs:65."),
        ])
        result = paf.run_case(executor, model, CASE, "A", [], 8, 1200)
        tool_entry = [e for e in result["trace"] if e["tool"] == "lsp_definition"][0]
        self.assertEqual(tool_entry["outcome"], "unsupported")
        self.assertIn("not offered", tool_entry["reason"])
        self.assertEqual(result["invoked_tools"], ["lsp_definition"])

    def test_failed_tool_is_unknown_with_reason(self):
        class FailingExecutor:
            def call(self, tool, arguments):
                return {"text": "lsp unavailable: server missing", "ms": 1.0,
                        "failed": True, "timed_out": False, "kind": "lsp"}

            def close(self):
                return None

        model = FakeModel([
            ("tool", "lsp_definition", {"file": "a.rs", "symbol": "X"}),
            ("text", "SingleFlight is in single_flight.rs:65."),
        ])
        result = paf.run_case(FailingExecutor(), model, CASE, "B", [], 8, 1200)
        tool_entry = result["trace"][0]
        self.assertEqual(tool_entry["outcome"], "unknown")
        self.assertIn("lsp unavailable", tool_entry["reason"])
        self.assertEqual(result["invoked_tools"], ["lsp_definition"])

    def test_invoked_tools_are_distinct_and_sorted(self):
        class OkExecutor:
            def call(self, tool, arguments):
                return {"text": "hit", "bytes": 3, "ms": 1.0, "failed": False,
                        "timed_out": False, "kind": "shell"}

            def close(self):
                return None

        model = FakeModel([
            ("tool", "rg_search", {"pattern": "x"}),
            ("tool", "rg_search", {"pattern": "y"}),
            ("tool", "read_file", {"path": "a.rs"}),
            ("text", "done"),
        ])
        result = paf.run_case(OkExecutor(), model, CASE, "A", [], 8, 1200)
        self.assertEqual(result["invoked_tools"], ["read_file", "rg_search"])
        self.assertTrue(all(e["outcome"] == "supported" for e in result["trace"]))


class SmokePlanContracts(unittest.TestCase):
    def test_plan_is_16_sessions_shuffled_reproducibly(self):
        plan = paf.cib02_plan([CASE, CASE2], paf.PROFILES, 2, seed=347)
        self.assertEqual(len(plan), 16)
        combos = {(s["case"], s["arm"], s["rep"]) for s in plan}
        self.assertEqual(len(combos), 16)
        again = paf.cib02_plan([CASE, CASE2], paf.PROFILES, 2, seed=347)
        self.assertEqual([s["session_id"] for s in plan],
                         [s["session_id"] for s in again])
        self.assertEqual([s["position"] for s in plan], list(range(16)))

    def test_strata_are_declared_separately_never_merged(self):
        strata = paf.cib02_strata(arm_d_stratum="published",
                                  published_binary="cognicode-guard-mcp",
                                  local_binary="")
        self.assertEqual(strata["published"]["status"], "selected")
        self.assertEqual(strata["local-optin"]["status"], "NOT_RUN")
        self.assertIn("cause", strata["local-optin"])
        flipped = paf.cib02_strata(arm_d_stratum="local-optin",
                                   published_binary="cognicode-guard-mcp",
                                   local_binary="")
        self.assertEqual(flipped["local-optin"]["status"], "NOT_RUN")
        self.assertEqual(flipped["published"]["status"], "NOT_RUN")


if __name__ == "__main__":
    unittest.main()
