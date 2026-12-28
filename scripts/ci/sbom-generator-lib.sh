#!/usr/bin/env bash
# Shared helpers for the SBOM generator (cargo-cyclonedx) provision and build
# scripts. Sourced by `provision-sbom-generator.sh` and
# `build-sboms-for-lane.sh`; not meant to be executed directly.
#
# Contract:
#   - The pinned version lives in `scripts/ci/cargo-cyclonedx.version` next
#     to this file and is the single source of truth for both scripts.
#   - Version detection asks the resolved `cargo-cyclonedx` binary itself
#     (`cargo-cyclonedx cyclonedx --version`), so the generated SBOM carries
#     an identified generator version instead of trusting a filename.
#   - `sbom_require_generator` returns:
#       0  and prints the version when the pinned generator is ready;
#       2  when cargo-cyclonedx is absent (fast, actionable diagnostic);
#       3  when cargo-cyclonedx is present but broken or reports a different
#          version (a real discrepancy, not a provisioning gap).

# Directory containing this library (and the version pin file).
_sbom_lib_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Print the pinned cargo-cyclonedx version, ignoring comments/blank lines.
sbom_generator_pin() {
  local file="${_sbom_lib_dir}/cargo-cyclonedx.version"
  if [[ ! -f "${file}" ]]; then
    echo "::error::missing SBOM generator pin file: ${file}" >&2
    return 1
  fi
  local pin
  pin="$(awk 'NF && $1 !~ /^#/ {print $1; exit}' "${file}")"
  if [[ -z "${pin}" ]]; then
    echo "::error::empty SBOM generator pin file: ${file}" >&2
    return 1
  fi
  printf '%s\n' "${pin}"
}

# Milliseconds since the epoch, using bash's EPOCHREALTIME when available
# and falling back to whole-second SECONDS on older bash builds.
sbom_now_ms() {
  if [[ -n "${EPOCHREALTIME:-}" ]]; then
    local raw="${EPOCHREALTIME/,/.}"
    local seconds="${raw%.*}"
    local fraction="${raw#*.}000"
    printf '%s\n' "$(( 10#${seconds} * 1000 + 10#${fraction:0:3} ))"
  else
    printf '%s\n' "$(( SECONDS * 1000 ))"
  fi
}

# Print the version reported by the cargo-cyclonedx binary on PATH.
# Returns 1 if the binary is absent, 2 if it is present but broken.
sbom_generator_version() {
  local binary
  binary="$(command -v cargo-cyclonedx 2>/dev/null)" || return 1
  local output
  output="$("${binary}" cyclonedx --version 2>/dev/null)" || return 2
  local version
  version="$(printf '%s\n' "${output}" | awk 'NF {print $NF; exit}')"
  if [[ -z "${version}" ]]; then
    return 2
  fi
  printf '%s\n' "${version}"
}

# Verify that the pinned generator is prepared. Prints its version on
# success; returns 2 for absence and 3 for a version/health discrepancy.
sbom_require_generator() {
  local pin
  pin="$(sbom_generator_pin)" || return 1
  if ! command -v cargo-cyclonedx >/dev/null 2>&1; then
    echo "::error::cargo-cyclonedx is not prepared (pinned version ${pin})." >&2
    echo "         Run scripts/ci/provision-sbom-generator.sh from the lane provision stage." >&2
    echo "         Tests and build stages never install tools implicitly." >&2
    return 2
  fi
  local version
  version="$(sbom_generator_version)" || version=""
  if [[ -z "${version}" ]]; then
    echo "::error::cargo-cyclonedx is present but did not report a version (pinned ${pin})." >&2
    echo "         The installed binary is broken or is not cargo-cyclonedx; the lane stops." >&2
    return 3
  fi
  if [[ "${version}" != "${pin}" ]]; then
    echo "::error::cargo-cyclonedx version mismatch: found ${version}, pinned ${pin}." >&2
    echo "         The lane provision stage prepares the pinned version." >&2
    echo "         Update scripts/ci/cargo-cyclonedx.version deliberately or provision the pinned tool." >&2
    return 3
  fi
  printf '%s\n' "${version}"
}
