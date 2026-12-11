#!/usr/bin/env bash
# scripts/test-run.sh — the single daily entrypoint for test selection/runner.
#
# `just test`, `just test-unit` and `just test-integration` all delegate here,
# so the selection is named in exactly one place for the daily flow. The
# selection mirrors the gate's (`scripts/test-gate.sh`): ONE `--tests`
# selection over the workspace under the `gate` nextest profile, split by
# target kind when a half is asked for (`not kind(test)` = unit,
# `kind(test)` = integration). The halves are disjoint and their union is
# the full `--tests` selection, so no test runs twice.
#
# The old recipes ran `cargo test --lib` and then `cargo test --tests`:
# `--tests` includes the lib/bin unit tests, so every unit test ran twice
# (measured census before this change: 5602 unit tests duplicated inside a
# 7976-test `--tests` selection = 13578 executions for 7976 unique tests).
#
# Doctests are not run by nextest, so `all` (and `doc`) additionally runs
# `cargo test --workspace --doc` exactly once.
#
# CONFIGURATIONS: this entrypoint is the DEFAULT-features configuration
# only. The features configuration is a different configuration and is not
# trimmed here: its equivalent protection is the feature lane of
# `scripts/test-gate.sh` (`feature check (all features)` + `tests
# (features)`), which this script does not replace or reduce.
#
# SCOPE: whole workspace, always. That is the global fallback: no
# affected-tests trimming happens here, so uncertainty about a radius can
# never silently shrink this lane. (The gate's radius decision lives in
# `scripts/gate_scope.py`; this daily lane does not presume it.) An empty
# selection is a FAILURE (`--no-tests=fail`), never a pass: NOT_RUN is not
# PASS.
#
# Usage:
#   bash scripts/test-run.sh [all|unit|integration|doc]
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MODE="${1:-all}"
case "$MODE" in
  all|unit|integration|doc) ;;
  *) echo "ERROR: unknown mode '$MODE' (all|unit|integration|doc)" >&2; exit 2 ;;
esac

if [ "$MODE" != "doc" ] && ! cargo nextest --version >/dev/null 2>&1; then
  printf 'FAIL: cargo-nextest no esta instalado. Instálalo con: cargo install cargo-nextest --locked\n' >&2
  printf '      (infraestructura, no una regresión)\n' >&2
  exit 2
fi

rc=0

run_nextest() {
  local label="$1"; shift
  printf '\n--- %s ---\n' "$label"
  if cargo nextest run --profile gate --workspace --tests "$@" --no-tests=fail; then
    printf 'OK: %s\n' "$label"
  else
    local step_rc=$?
    printf 'FAIL (rc=%d): %s\n' "$step_rc" "$label" >&2
    rc=1
  fi
}

case "$MODE" in
  unit)
    run_nextest "unit tests" -E 'not kind(test)'
    ;;
  integration)
    run_nextest "integration tests" -E 'kind(test)'
    ;;
  all)
    run_nextest "all tests (unit + integration, once each)"
    ;;
esac

if [ "$MODE" = "all" ] || [ "$MODE" = "doc" ]; then
  printf '\n--- doc tests ---\n'
  if cargo test --workspace --doc; then
    printf 'OK: doc tests\n'
  else
    doc_rc=$?
    printf 'FAIL (rc=%d): doc tests\n' "$doc_rc" >&2
    rc=1
  fi
fi

exit "$rc"
