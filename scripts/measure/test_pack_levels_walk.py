import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("pack_levels_walk.py")
SPEC = importlib.util.spec_from_file_location("pack_levels_walk", SCRIPT)
assert SPEC and SPEC.loader
pack_levels_walk = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = pack_levels_walk
SPEC.loader.exec_module(pack_levels_walk)


class TokenizerContracts(unittest.TestCase):
    def test_the_tokenizer_is_named_with_its_version(self) -> None:
        state = pack_levels_walk.tokenizer()

        self.assertEqual(state["library"], "tiktoken")
        self.assertEqual(state["encoding"], "o200k_base")
        if state["available"]:
            self.assertTrue(state["version"])
            self.assertIsNone(state["reason"])
        else:
            self.assertTrue(state["reason"])

    def test_tokens_are_none_without_a_tokenizer_instead_of_bytes(self) -> None:
        original = pack_levels_walk._TOKENIZER.copy()
        original_encoding = pack_levels_walk._ENCODING
        try:
            pack_levels_walk._TOKENIZER.update({
                "version": None, "available": False, "reason": "not installed here",
            })
            pack_levels_walk._ENCODING = None
            self.assertIsNone(pack_levels_walk.tokens_of("hola mundo"))
        finally:
            pack_levels_walk._TOKENIZER.update(original)
            pack_levels_walk._ENCODING = original_encoding


class FollowPolicyContracts(unittest.TestCase):
    def test_every_followed_rel_is_a_level_of_the_ladder(self) -> None:
        levels = set(pack_levels_walk.FACT_RELS) | set(pack_levels_walk.INFERRED_RELS)

        for rels in pack_levels_walk.FOLLOW_BY_TASK.values():
            for rel in rels:
                self.assertIn(rel, levels)

    def test_the_policy_only_follows_facts(self) -> None:
        for rels in pack_levels_walk.FOLLOW_BY_TASK.values():
            for rel in rels:
                self.assertIn(rel, pack_levels_walk.FACT_RELS)

    def test_the_inferred_levels_are_not_facts(self) -> None:
        self.assertEqual(
            set(pack_levels_walk.INFERRED_RELS) & set(pack_levels_walk.FACT_RELS), set()
        )


class BudgetContracts(unittest.TestCase):
    def test_both_pack_arms_share_the_budget_and_the_tokenizer(self) -> None:
        case = {"query": "selection policy", "anchor": "SelectionPolicy", "mode": "diagnose"}

        arguments = pack_levels_walk.pack_arguments(case, 2000)

        self.assertEqual(arguments["max_tokens"], 2000)
        self.assertEqual(arguments["tokenizer"], "lexical-v1")
        self.assertEqual(arguments["symbols"], ["SelectionPolicy"])
        self.assertEqual(arguments["mode"], "diagnose")


class VerdictContracts(unittest.TestCase):
    def test_a_case_reached_is_a_success(self) -> None:
        case = {"ground_truth": {"required": ["SelectionPolicy"]}}
        arm = {"read_text": "the symbol SelectionPolicy is here", "delivered": True}

        verdict = pack_levels_walk.judge(case, arm)

        self.assertTrue(verdict["success"])
        self.assertEqual(verdict["verdict"], "found")
        self.assertFalse(verdict["false_discard"])

    def test_a_missed_truth_is_a_false_discard(self) -> None:
        case = {"ground_truth": {"required": ["SelectionPolicy"]}}
        arm = {"read_text": "nothing about it", "delivered": True}

        verdict = pack_levels_walk.judge(case, arm)

        self.assertFalse(verdict["success"])
        self.assertEqual(verdict["verdict"], "not_found")
        self.assertTrue(verdict["false_discard"])
        self.assertEqual(verdict["missing"], ["SelectionPolicy"])

    def test_a_negative_case_that_says_nothing_is_a_success(self) -> None:
        case = {"negative": True, "ground_truth": {"required": []}}
        arm = {"read_text": "", "delivered": False}

        verdict = pack_levels_walk.judge(case, arm)

        self.assertTrue(verdict["success"])
        self.assertEqual(verdict["verdict"], "abstained_correct")

    def test_a_negative_case_that_answers_anyway_is_a_false_positive(self) -> None:
        case = {"negative": True, "ground_truth": {"required": []}}
        arm = {"read_text": "KubernetesOperator", "delivered": True}

        verdict = pack_levels_walk.judge(case, arm)

        self.assertFalse(verdict["success"])
        self.assertEqual(verdict["verdict"], "false_positive")


class GroundTruthContracts(unittest.TestCase):
    def test_a_symbol_declared_where_the_corpus_says_is_reachable(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "policy.rs").write_text(
                "\n".join([
                    "pub struct Weights;",
                    "pub struct SelectionPolicy {",
                    "    pub mode: u8,",
                    "}",
                ]),
                encoding="utf-8",
            )
            case = {"ground_truth": {"symbols": [
                {"name": "SelectionPolicy", "file": "policy.rs", "lines": [2, 4]},
            ]}}

            verdict = pack_levels_walk.reachable(case, root)

            self.assertTrue(verdict["reachable"])

    def test_a_symbol_that_moved_is_not_reachable(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "policy.rs").write_text("pub struct Other;\n", encoding="utf-8")
            case = {"ground_truth": {"symbols": [
                {"name": "SelectionPolicy", "file": "policy.rs", "lines": [2, 4]},
            ]}}

            verdict = pack_levels_walk.reachable(case, root)

            self.assertFalse(verdict["reachable"])


class AuthorityContracts(unittest.TestCase):
    def test_a_read_link_widens_nothing(self) -> None:
        records = {"case": {
            "case": "one",
            "pack_links": {
                "followed": [{
                    "rel": "read-range",
                    "followed": True,
                    "tool": "read_file",
                    "authority": "read",
                }],
            },
        }}

        summary = pack_levels_walk.link_summary(records)

        self.assertEqual(summary["widened"], [])
        self.assertEqual(summary["authorities"]["read-range"], ["read"])
        self.assertEqual(summary["followed"]["read-range"], 1)

    def test_a_link_that_is_not_a_read_is_reported(self) -> None:
        records = {"case": {
            "case": "one",
            "pack_links": {
                "followed": [{
                    "rel": "preview-change",
                    "followed": True,
                    "tool": "safe_refactor",
                    "authority": "mutating",
                }],
            },
        }}

        summary = pack_levels_walk.link_summary(records)

        self.assertEqual(len(summary["widened"]), 1)
        self.assertEqual(summary["widened"][0]["rel"], "preview-change")


class LinkFollowContracts(unittest.TestCase):
    def test_the_repository_counter_counts_the_followed_links(self) -> None:
        trace = [
            {
                "tool": "pack",
                "arguments": {},
                "links": [{"rel": "read-range", "tool": "read_file", "required_args": {"path": "a.rs"}}],
                "session": "one",
            },
            {
                "tool": "read_file",
                "arguments": {"path": "a.rs"},
                "links": [],
                "session": "one",
            },
        ]

        counted = pack_levels_walk.counted_links(trace)
        rows = {row["rel"]: row for row in counted["links"]}

        self.assertEqual(rows["read-range"]["offered"], 1)
        self.assertEqual(rows["read-range"]["followed"], 1)
        self.assertEqual(rows["read-range"]["verdict"], "seguido")


if __name__ == "__main__":
    unittest.main()
