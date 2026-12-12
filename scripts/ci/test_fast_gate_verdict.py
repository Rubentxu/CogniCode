#!/usr/bin/env python3
"""Contract: the verdict of the fast gate is the exit code of the suite.

`scripts/ci/fast-gate.sh` runs the format check and the contract suite and
ends with one line, `GATE fast PASS|FAIL <short-sha> <failed checks>`, whose
exit code is the verdict. The verdict of the suite stage is the exit code of
`scripts/ci/run-all-contracts.sh`.

It did not use to be. The stage counted the failed contracts out of the text
of the failure report, with a pattern that only knew non-negative exit codes.
A contract killed by a signal leaves `rc=-15` in the report, the count came
out as zero, and a red suite printed `GATE fast PASS <sha> 0` and exited 0: a
gate that reports green on a tree it did not verify. A report cut before it
was complete did the same. The report is evidence for the reader; it cannot
be asked whether the stage failed.

What this runs. The real wrapper, the real suite entry point and the real
runner, copied as they are into a temporary tree, with the two neighbours
that are not under test replaced: `cargo` on `PATH` (the format check exits
0, so nothing is compiled) and `scripts/ci/tree_witness.py` (the real one
needs a git repository, and the fixture is not one). The contracts of the
fixture are a few lines each. No product contract is built or run.

The corpus, and the failure each row is here to catch:

    green suite             PASS, exit 0. A fix must not redden a healthy suite.
    failed assertion        FAIL 1. The contract is named, counted and printed.
    SIGTERM                 FAIL 1. The report says `rc=-15`; the gate fails.
    assertion + SIGTERM     FAIL 2. A killed contract is counted like any other.
    truncated report        FAIL 1, twice. Cut before it names a contract, the
                            count is zero and the gate fails anyway. Cut after
                            it names one, the report has no last newline and
                            the verdict still gets a line of its own.
    absent report           FAIL 1. The serial runner (`CONTRACTS_JOBS=1`)
                            writes no report at all.
    suite exits 2           FAIL 1. "Non-zero" is not "one": a witness that
                            cannot decide fails the suite after it passed.

How the broken reports are made. The real runner cannot be asked to write a
cut report, and asking it to would test the double instead of the gate. The
suite entry point runs the tree witness after the report is written and
before the gate reads it, so the witness double is where a row cuts the real
report on disk; the exit code of the suite is not touched.

Run: python3 scripts/run_contract_tests.py scripts/ci/test_fast_gate_verdict.py
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tempfile
import traceback
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# The wrapper under test and the two scripts it calls, copied as they are.
REAL_SCRIPTS = (
    "scripts/ci/fast-gate.sh",
    "scripts/ci/run-all-contracts.sh",
    "scripts/run_contract_tests.py",
)

# `GATE fast PASS|FAIL <short-sha> <failed checks>`: the last line of the lane.
VERDICT = re.compile(r"^GATE fast (PASS|FAIL) (\S+) (\d+)$")

# The format check of the lane, reduced to its answer. Nothing is compiled.
CARGO_DOUBLE = "#!/bin/sh\nexit 0\n"

# The real witness needs a git repository and fails closed without one. This
# one answers 0, unless the row declares a cut of the failure report or its
# own exit code through the environment.
WITNESS_DOUBLE = '''\
"""Double of the tree witness: it decides what its row declares, nothing else.

The suite entry point runs `compare` once the runner has written the failure
report and before the gate reads it, so a row that wants the report cut on
disk says so here. The exit code of the suite is the one the runner gave.
"""
import os
import sys
from pathlib import Path


def main(argv):
    if argv[0] != "compare":
        return 0
    report = Path(os.environ["CONTRACTS_FAILURE_REPORT"])
    cut_to = os.environ.get("FIXTURE_CUT_REPORT_TO")
    if cut_to is not None and report.is_file():
        report.write_bytes(report.read_bytes()[: int(cut_to)])
    return int(os.environ.get("FIXTURE_WITNESS_RC", "0"))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
'''

PASSING = "def test_passes():\n    pass\n"
FAILED_ASSERTION = "def test_fails():\n    assert False, 'expected control failure'\n"
KILLED_BY_SIGTERM = (
    "import os\n"
    "import signal\n"
    "\n"
    "\n"
    "def test_dies():\n"
    "    os.kill(os.getpid(), signal.SIGTERM)\n"
)

GREEN = {"test_passes.py": PASSING}
ASSERTION = {"test_fails_assertion.py": FAILED_ASSERTION}
SIGTERM = {"test_dies_by_sigterm.py": KILLED_BY_SIGTERM}

# What a row may set for the suite. Anything inherited is dropped first, so a
# row decides and the environment that runs this contract does not.
ROW_ENVIRONMENT = frozenset({"CONTRACTS_JOBS", "FIXTURE_CUT_REPORT_TO", "FIXTURE_WITNESS_RC"})


def build_fixture(root: Path, contracts: dict[str, str]) -> None:
    """A tree with the real lane and the contracts the row declares."""
    for relative in REAL_SCRIPTS:
        target = root / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / relative, target)
    (root / "scripts/ci/tree_witness.py").write_text(WITNESS_DOUBLE, encoding="utf-8")
    # The suite entry point hands the runner `scripts/product/test_*.py` as a
    # glob. With nothing to match, bash passes the pattern itself and the
    # runner fails on a file that does not exist.
    product = root / "scripts/product"
    product.mkdir()
    (product / "test_control.py").write_text(PASSING, encoding="utf-8")
    for name, body in contracts.items():
        (root / "scripts/ci" / name).write_text(body, encoding="utf-8")
    cargo = root / "bin" / "cargo"
    cargo.parent.mkdir()
    cargo.write_text(CARGO_DOUBLE, encoding="utf-8")
    cargo.chmod(0o755)


def run_gate(contracts: dict[str, str], **suite_environment: str) -> subprocess.CompletedProcess[str]:
    """Run the real wrapper over a fixture; what it printed and how it exited."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        build_fixture(root, contracts)
        environment = {name: value for name, value in os.environ.items() if name not in ROW_ENVIRONMENT}
        environment["PATH"] = f"{root / 'bin'}{os.pathsep}{environment.get('PATH', '')}"
        # The parallel runner is the one that writes the failure report.
        environment["CONTRACTS_JOBS"] = "2"
        environment.update(suite_environment)
        return subprocess.run(
            ["bash", "scripts/ci/fast-gate.sh"],
            cwd=root,
            env=environment,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )


def assert_verdict(done: subprocess.CompletedProcess[str], state: str, checks: int) -> str:
    """The lane ended with `GATE fast <state> <sha> <checks>` and its exit code
    is that verdict. Returns what the lane printed."""
    lines = done.stdout.strip().splitlines()
    assert lines, f"the lane printed no verdict\nstderr:\n{done.stderr}"
    match = VERDICT.match(lines[-1])
    assert match, f"the last line is not the verdict\n{done.stdout}\nstderr:\n{done.stderr}"
    found_state, found_checks = match.group(1), int(match.group(3))
    assert found_state == state, f"expected GATE fast {state}, the lane said {lines[-1]}\n{done.stdout}"
    assert found_checks == checks, f"expected {checks} failed check(s), the lane said {lines[-1]}\n{done.stdout}"
    expected_exit = 0 if state == "PASS" else 1
    assert done.returncode == expected_exit, (
        f"GATE fast {state} must exit {expected_exit}, the lane exited {done.returncode}\n{done.stdout}"
    )
    return done.stdout


def test_a_green_suite_passes() -> None:
    stdout = assert_verdict(run_gate(GREEN), "PASS", 0)
    assert "--- " not in stdout, f"a green lane prints no stage\n{stdout}"


def test_a_failed_assertion_fails_the_gate_and_prints_the_contract() -> None:
    stdout = assert_verdict(run_gate(ASSERTION), "FAIL", 1)
    assert "--- contracts: 1 FAILED ---" in stdout, stdout
    assert "test_fails_assertion.py rc=1" in stdout, stdout
    assert "expected control failure" in stdout, stdout


def test_a_contract_killed_by_a_signal_fails_the_gate() -> None:
    stdout = assert_verdict(run_gate(SIGTERM), "FAIL", 1)
    # The premise and the verdict together: the report carries the negative
    # rc, and the gate fails instead of counting zero.
    assert "test_dies_by_sigterm.py rc=-15" in stdout, stdout
    assert "--- contracts: 1 FAILED ---" in stdout, stdout


def test_a_contract_killed_by_a_signal_is_counted_with_the_others() -> None:
    stdout = assert_verdict(run_gate({**ASSERTION, **SIGTERM}), "FAIL", 2)
    assert "test_fails_assertion.py rc=1" in stdout, stdout
    assert "test_dies_by_sigterm.py rc=-15" in stdout, stdout


# Where the rows cut the real report of a failed assertion, which begins with
# `REPORT_HEADER`. A whole report ends with its environment section. Cut
# after a few bytes the report names nothing whole; cut after the whole
# header and part of the next line it names one and has no last newline.
REPORT_HEADER = "--- test_fails_assertion.py rc=1 ---"
REPORT_FOOTER = "--- environment ---"
CUT_BEFORE_THE_NAME = str(len("--- test_fa"))
CUT_AFTER_THE_HEADER = str(len(REPORT_HEADER) + 1 + len("stdout:\n\n==="))


def test_a_report_cut_before_it_names_a_contract_does_not_turn_the_gate_green() -> None:
    # The report exists and is not empty, so the lane reads it; it names
    # nothing whole, so the count over it is zero.
    stdout = assert_verdict(run_gate(ASSERTION, FIXTURE_CUT_REPORT_TO=CUT_BEFORE_THE_NAME), "FAIL", 1)
    assert "--- test_fa" in stdout, "the cut report is still evidence and has to be printed\n" + stdout
    assert "rc=" not in stdout, "the report was not cut, so this row proved nothing\n" + stdout


def test_a_report_cut_mid_line_keeps_the_verdict_on_its_own_line() -> None:
    # The report still names its contract, so the lane prints it as it is:
    # no newline at its end, and the verdict right after it.
    stdout = assert_verdict(run_gate(ASSERTION, FIXTURE_CUT_REPORT_TO=CUT_AFTER_THE_HEADER), "FAIL", 1)
    assert "--- contracts: 1 FAILED ---" in stdout, stdout
    assert REPORT_HEADER in stdout, stdout
    assert REPORT_FOOTER not in stdout, "the report was not cut, so this row proved nothing\n" + stdout


def test_a_missing_report_does_not_turn_the_gate_green() -> None:
    # The serial runner reports failures on its own stdout and writes no file.
    # CGH-236 (AC4): with no report to show, the lane still names the failed
    # contract and its cause, and still exits with the failure rc.
    stdout = assert_verdict(run_gate(ASSERTION, CONTRACTS_JOBS="1"), "FAIL", 1)
    assert "test_fails_assertion.py" in stdout, (
        f"sin informe, el nombre del contrato fallido no se muestra\n{stdout}"
    )
    assert "expected control failure" in stdout, (
        f"sin informe, la causa del fallo no se muestra\n{stdout}"
    )


def test_a_suite_that_exits_with_two_fails_the_gate() -> None:
    assert_verdict(run_gate(GREEN, FIXTURE_WITNESS_RC="2"), "FAIL", 1)


def main() -> int:
    failed = 0
    for name, test in list(globals().items()):
        if not name.startswith("test_") or not callable(test):
            continue
        try:
            test()
        except Exception:  # noqa: BLE001 - a failing contract is data, not a crash
            failed += 1
            print(f"  FAIL {name}")
            traceback.print_exc(limit=4)
        else:
            print(f"  PASS {name}")
    print(f"fast gate verdict: {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
