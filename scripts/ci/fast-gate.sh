#!/usr/bin/env bash
# ============================================================================
# fast-gate.sh — the one-minute lane of CogniCode.
# ----------------------------------------------------------------------------
# What it does: runs the format check and the contract suite, prints only
# what failed, and ends with one verdict line:
#
#     GATE fast PASS <short-sha> 0
#     GATE fast FAIL <short-sha> <failed checks>
#
# The exit code IS the verdict: 0 for PASS, 1 for FAIL. A reader pays one
# line instead of a log.
#
# Why the contracts are called through `scripts/ci/run-all-contracts.sh`:
# that script is the single entry point of the suite (it discovers the
# contract files, fails closed on an empty glob, and runs the tree witness
# that catches residue). A second list of contract files would be a second
# source of truth, and it is the one that rots.
#
# Why this lane does not replace `just gate`: the gate is the background
# gate (unit tests, integration tests, mutants, an hour). This one fits in a
# merge.
# ============================================================================
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

# The short sha is the commit the verdict is about: `git rev-parse --short
# HEAD` in this repository. A dirty tree does not change the verdict — the
# contracts judge the tree, and the tree witness of the contract suite
# catches residue. The sha names the commit, not the working copy.
SHA="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"

failures=0
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

# ---------------------------------------------------------------------------
# 1. The format check. Same command as the `fmt-check` recipe: the verdict
#    has to come out of one process, so the command is repeated here and not
#    the recipe redefined.
# ---------------------------------------------------------------------------
if ! cargo fmt --all --check >"${work}/fmt.out" 2>&1; then
    echo "--- format: cargo fmt --all --check FAILED ---"
    cat "${work}/fmt.out"
    failures=$((failures + 1))
fi

# ---------------------------------------------------------------------------
# 2. The contract suite. The failure report is the runner's own: it carries
#    the rc, stdout and stderr of every contract that failed, and nothing
#    else. Pointing it at a private path keeps this lane independent of the
#    report another run left in the state directory.
# ---------------------------------------------------------------------------
# A file with content, as it is, ending with a newline. A report that was cut
# short of its last newline would, printed as it is, glue the verdict to that
# unfinished line.
show() { [ -s "$1" ] && printf '%s\n' "$(cat "$1")"; }

contracts_rc=0
CONTRACTS_FAILURE_REPORT="${work}/failure-report.txt" \
    bash scripts/ci/run-all-contracts.sh \
    >"${work}/contracts.out" 2>"${work}/contracts.err" || contracts_rc=$?

# The stage is red when the suite exits non-zero, and the report has no say
# in it. The report is evidence, and evidence goes missing: a contract
# killed by a signal leaves a negative rc, a report cut before it is
# complete names nothing, and a suite that fails without a failing contract
# writes none. The count below tells the reader how many contracts failed;
# it never tells the lane whether the stage failed.
if [ "${contracts_rc}" -ne 0 ]; then
    failed_contracts=0
    if [ -s "${work}/failure-report.txt" ]; then
        # A negative rc is a contract a signal killed: a failure too.
        failed_contracts="$(grep -cE '^--- .+ rc=-?[0-9]+ ---$' "${work}/failure-report.txt" || true)"
    fi
    case "${failed_contracts}" in ''|*[!0-9]*) failed_contracts=0 ;; esac
    if [ "${failed_contracts}" -eq 0 ]; then
        # The suite failed without a contract to name: the glob matched
        # nothing, the runner could not start, the tree witness found
        # residue, or the report is cut before it names a contract. The
        # lane names the stage and prints what evidence there is.
        echo "--- contracts: the suite FAILED ---"
        show "${work}/failure-report.txt"
        # No report file exists in the serial runner (`CONTRACTS_JOBS=1`):
        # it names each failed contract and its cause on its own stdout.
        # Show that diagnosis instead of a stage name alone (CGH-236, AC4);
        # the rc above is already the verdict either way.
        if [ ! -s "${work}/failure-report.txt" ]; then
            show "${work}/contracts.out"
        fi
        show "${work}/contracts.err"
        failed_contracts=1
    else
        # One entry per failed contract: the failing contracts, and only them.
        echo "--- contracts: ${failed_contracts} FAILED ---"
        show "${work}/failure-report.txt"
    fi
    failures=$((failures + failed_contracts))
fi

# ---------------------------------------------------------------------------
# 3. The verdict. The failure count is the number of red checks of the
#    lane: one per failed contract file, one for a failed format check and
#    one for a suite that failed without naming a contract.
# ---------------------------------------------------------------------------
if [ "${failures}" -eq 0 ]; then
    echo "GATE fast PASS ${SHA} 0"
    exit 0
fi

echo "GATE fast FAIL ${SHA} ${failures}"
exit 1
