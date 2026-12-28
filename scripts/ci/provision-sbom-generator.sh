#!/usr/bin/env bash
# Provision the pinned cargo-cyclonedx generator for the delivery lane.
#
# This is the only script allowed to install the SBOM generator.
# `build-sboms-for-lane.sh` and the SBOM contract tests only consume what
# this stage prepared; they fail fast with a diagnostic when the tool is
# absent or reports a different version.
#
# Usage:
#   provision-sbom-generator.sh [--prepare|--check]
#
#   --prepare (default)  Reuse the pinned tool when already prepared;
#                        otherwise install it at the pinned version and
#                        verify it. A present tool with a different version
#                        is a discrepancy, not something to overwrite
#                        silently: it fails with exit 3.
#   --check              Verify only; never installs. Exit 2 when absent,
#                        exit 3 on a version/health discrepancy.
#
# Recorded time (separate from the build stage's execution_ms marker):
#   sbom-generator: action=<installed|reused> version=<pin> preparation_ms=<n>

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/ci/sbom-generator-lib.sh
source "${SCRIPT_DIR}/sbom-generator-lib.sh"

MODE="prepare"
case "${1:-}" in
  ""|--prepare) MODE="prepare" ;;
  --check) MODE="check" ;;
  -h|--help)
    echo "usage: $0 [--prepare|--check]"
    exit 0
    ;;
  *)
    echo "::error::usage: $0 [--prepare|--check]" >&2
    exit 1
    ;;
esac
if (( $# > 1 )); then
  echo "::error::usage: $0 [--prepare|--check]" >&2
  exit 1
fi

START_MS="$(sbom_now_ms)"
PIN="$(sbom_generator_pin)" || exit 1

if command -v cargo-cyclonedx >/dev/null 2>&1; then
  VERSION="$(sbom_require_generator)" || exit $?
  ACTION="reused"
else
  if [[ "${MODE}" == "check" ]]; then
    echo "::error::cargo-cyclonedx is not prepared (pinned version ${PIN})." >&2
    echo "         Run scripts/ci/provision-sbom-generator.sh without --check in the provision stage." >&2
    exit 2
  fi
  if ! command -v cargo >/dev/null 2>&1; then
    echo "::error::cargo not found; cannot install pinned cargo-cyclonedx ${PIN}." >&2
    exit 1
  fi
  echo "::group::Installing cargo-cyclonedx ${PIN} (pinned)"
  if ! cargo install cargo-cyclonedx --version "${PIN}" --locked; then
    echo "::endgroup::"
    echo "::error::failed to install pinned cargo-cyclonedx ${PIN}; the delivery lane stops." >&2
    exit 1
  fi
  echo "::endgroup::"
  hash -r 2>/dev/null || true
  VERSION="$(sbom_require_generator)" || exit $?
  ACTION="installed"
fi

ELAPSED_MS=$(( $(sbom_now_ms) - START_MS ))
echo "sbom-generator: action=${ACTION} version=${VERSION} preparation_ms=${ELAPSED_MS}"
