import importlib.util
import io
import sys
import unittest
from contextlib import redirect_stdout
from pathlib import Path


SCRIPT = Path(__file__).with_name("context_pack_ab.py")
SPEC = importlib.util.spec_from_file_location("context_pack_ab", SCRIPT)
assert SPEC and SPEC.loader
context_pack_ab = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = context_pack_ab
SPEC.loader.exec_module(context_pack_ab)


MEASURED = {
    "samples": 12,
    "recall_at_10": 0.5,
    "failed_calls": 0,
    "false_positive_ratio": 0.0,
    "end_to_end_bytes": {"p50": 1000},
}


class SavingVerdictContracts(unittest.TestCase):
    def test_every_verdict_carries_the_same_keys(self) -> None:
        verdicts = [
            context_pack_ab.saving_verdict({}, {}),
            context_pack_ab.saving_verdict(MEASURED, {"samples": 0}),
            context_pack_ab.saving_verdict(MEASURED, MEASURED),
        ]

        for verdict in verdicts:
            self.assertEqual(set(verdict), {"accepted", "cheaper", "reason"})
            self.assertIsInstance(verdict["cheaper"], bool)
            self.assertIsInstance(verdict["accepted"], bool)
            self.assertTrue(verdict["reason"])

    def test_an_arm_without_measurement_is_not_a_saving(self) -> None:
        verdict = context_pack_ab.saving_verdict(MEASURED, {})

        self.assertFalse(verdict["accepted"])
        self.assertFalse(verdict["cheaper"])
        self.assertEqual(verdict["reason"], "an arm has no measurement")

    def test_the_table_prints_a_verdict_without_the_cheaper_key(self) -> None:
        report = {
            "samples_per_case": 0,
            "cases": {},
            "arms": {},
            "styles": {},
            "saving": {"accepted": False, "reason": "an arm has no measurement"},
        }
        corpus = {"corpus_version": "pack-eval-corpus/v1", "cases": []}
        stream = io.StringIO()

        with redirect_stdout(stream):
            context_pack_ab.print_table(report, corpus)

        self.assertIn("cheaper=None", stream.getvalue())


if __name__ == "__main__":
    unittest.main()
