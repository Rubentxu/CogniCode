#!/usr/bin/env bash
# Generate canonical CycloneDX SBOMs per published binary and stage
# them in the layout consumed by `stage-platform-payloads.sh`.
#
# Contract (must match what the flatten script expects):
#
#   crates/<component>-<rust-target-triple>.cdx.json
#
# where `<component>` is one of `cogh`, `cognicode`, `cognicode-mcp`
# (the `published_components()` set in
# `crates/cognicode-cli/src/cmd/release_contract.rs`) and
# `<rust-target-triple>` is e.g. `x86_64-unknown-linux-gnu`.
#
# Generator provisioning:
#
#   The generator (`cargo-cyclonedx`) is provisioned once by
#   `scripts/ci/provision-sbom-generator.sh` at the version pinned in
#   `scripts/ci/cargo-cyclonedx.version`. This script never installs the
#   tool: absence fails fast with exit 2 and a version discrepancy exits 3,
#   so the delivery lane stops instead of racing implicit installs from
#   tests. The prepared version is printed as `version=<pin>`.
#
#   Each distinct crate directory is generated once even when it backs
#   several published components (`cogh` and `cognicode` share
#   `cognicode-cli`), so a run invokes the generator once per crate rather
#   than once per component. Execution time is printed separately from the
#   provision stage as `execution_ms=<n>`.
#
# Background:
#
# `cargo cyclonedx --format json` from the workspace root produces no
# output: the tool only writes a SBOM when invoked inside a single
# crate directory. Even from inside a crate it has two relevant
# `--describe` modes:
#
#   --describe crate       (default) one SBOM for the whole crate
#   --describe binaries    one SBOM per cargo `[[bin]]` target, named
#                          `<bin-name>_bin.cdx.json`
#
# The distribution contract demands a SBOM **per published binary**
# (one tarball ships one binary; one SBOM accompanies it). The
# per-crate SBOM conflates all the crate's bins and would attach a
# single SBOM file to multiple tarballs, breaking the per-payload
# pairing that `cognicode-release verify` enforces. Therefore:
#
#   - We invoke `--describe binaries` so each published bin gets its
#     own SBOM file (`cogh_bin.cdx.json`, `cognicode_bin.cdx.json`,
#     `cognicode-mcp_bin.cdx.json`).
#   - We rename those to the canonical layout
#     `<component>-<rust_target>.cdx.json` so the flatten script can
#     find them.
#   - We also rename any pre-existing per-crate `*.cdx.json` files
#     for the published crate, so a previous in-tree commit does not
#     survive into the upload.
#   - We validate every expected SBOM exists before moving any into the
#     canonical layout and fail loudly if one is missing, so a defective
#     generator run cannot leave a partially staged release and a future
#     drift in `cargo-cyclonedx` output naming cannot silently ship a
#     release with no SBOM.
#
# Side effects (relative to the workspace root):
#   - writes/overwrites `crates/<crate>/<bin>_bin.cdx.json` (cargo-cyclonedx output)
#   - writes the canonical SBOMs under `crates/<component>-<target>.cdx.json`
#   - removes stray per-bin SBOMs of non-published bins
#
# Usage: build-sboms-for-lane.sh <rust-target-triple> [<workspace-root>]
#   workspace-root defaults to $(pwd) and must be the CogniCode repo root.

set -euo pipefail

RUST_TARGET="${1:-}"
WORKSPACE_ROOT="${2:-$(pwd)}"

if [[ -z "${RUST_TARGET}" ]]; then
  echo "::error::usage: $0 <rust-target-triple> [<workspace-root>]" >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/ci/sbom-generator-lib.sh
source "${SCRIPT_DIR}/sbom-generator-lib.sh"

# Crate and binary mapping for the published components. The
# `published_components()` set is the single source of truth in the
# release_contract; this table mirrors it explicitly so the build
# script can be inspected without compiling Rust.
#
# Format: <component-stem>|<crate-dir>|<bin-name>
COMPONENT_MAP=(
  "cogh|cognicode-cli|cogh"
  "cognicode|cognicode-cli|cognicode"
  "cognicode-mcp|cognicode-mcp|cognicode-mcp"
)

# The generator must have been prepared by the lane provision stage.
# Never install it here: absence (exit 2) and version discrepancy (exit 3)
# are distinct fast failures so the lane stops with a precise diagnostic.
GENERATOR_VERSION="$(sbom_require_generator)" || exit $?
EXECUTION_START_MS="$(sbom_now_ms)"

# Clean up any stale per-crate SBOM files for the published crates,
# otherwise the upload would carry a stale `cognicode-cli.cdx.json`
# that the contract no longer recognises.
for entry in "${COMPONENT_MAP[@]}"; do
  IFS='|' read -r _stem crate_dir _bin <<<"${entry}"
  crate_root="${WORKSPACE_ROOT}/crates/${crate_dir}"
  if [[ -d "${crate_root}" ]]; then
    find "${crate_root}" -maxdepth 1 -type f -name '*.cdx.json' -delete
  fi
done

# Generate per-binary SBOMs once per distinct crate directory. `--target`
# pins the target triple embedded inside each SBOM metadata block, which
# is what downstream consumers rely on.
GENERATED_CRATES=()
for entry in "${COMPONENT_MAP[@]}"; do
  IFS='|' read -r _stem crate_dir _bin <<<"${entry}"
  if [[ " ${GENERATED_CRATES[*]:-} " == *" ${crate_dir} "* ]]; then
    continue
  fi
  GENERATED_CRATES+=("${crate_dir}")
done

for crate_dir in "${GENERATED_CRATES[@]}"; do
  crate_root="${WORKSPACE_ROOT}/crates/${crate_dir}"
  if [[ ! -d "${crate_root}" ]]; then
    echo "::error::crate directory missing: ${crate_root}" >&2
    exit 1
  fi
  echo "::group::cargo-cyclonedx for ${crate_dir} (target=${RUST_TARGET}, version=${GENERATOR_VERSION})"
  (
    cd "${crate_root}"
    cargo cyclonedx --format json --describe binaries --target "${RUST_TARGET}"
  )
  echo "::endgroup::"
done

# Validate that every expected per-binary SBOM exists before moving any
# file into the canonical layout. A defective generator run must not leave
# a partially staged SBOM set that looks publishable.
MISSING=()
for entry in "${COMPONENT_MAP[@]}"; do
  IFS='|' read -r _stem crate_dir bin <<<"${entry}"
  crate_root="${WORKSPACE_ROOT}/crates/${crate_dir}"
  generated="${crate_root}/${bin}_bin.cdx.json"
  if [[ ! -f "${generated}" ]]; then
    MISSING+=("${generated}")
  fi
done

if (( ${#MISSING[@]} > 0 )); then
  echo "::error::cargo-cyclonedx did not produce the expected per-binary SBOMs:" >&2
  for m in "${MISSING[@]}"; do
    echo "         ${m}" >&2
  done
  echo "       this usually means cargo-cyclonedx output naming changed" >&2
  echo "       or a published crate lost one of its [[bin]] targets." >&2
  exit 1
fi

# Rename / move each per-bin SBOM to the canonical contract name and
# location the flatten script consumes.
for entry in "${COMPONENT_MAP[@]}"; do
  IFS='|' read -r stem crate_dir bin <<<"${entry}"
  crate_root="${WORKSPACE_ROOT}/crates/${crate_dir}"
  generated="${crate_root}/${bin}_bin.cdx.json"
  canonical="${WORKSPACE_ROOT}/crates/${stem}-${RUST_TARGET}.cdx.json"
  mv -f -- "${generated}" "${canonical}"
  echo "staged ${canonical}"
done

# Defensive cleanup: any `*_bin.cdx.json` file left behind (in any
# crate, not just the published ones) belongs to a bin that is NOT
# in the published component map (e.g. mcp-client, cognicode-release,
# sandbox-orchestrator, explorer-mcp, explorer-api). They must not
# leak into the upload because the upload path is one level shallow
# and would skip them anyway, but leaving them on disk pollutes the
# workspace and confuses anyone inspecting the tree.
shopt -s nullglob
stray=( "${WORKSPACE_ROOT}"/crates/*/*_bin.cdx.json )
for s in "${stray[@]}"; do
  case "${s}" in
    "${WORKSPACE_ROOT}/crates/cogh-${RUST_TARGET}.cdx.json"|\
    "${WORKSPACE_ROOT}/crates/cognicode-${RUST_TARGET}.cdx.json"|\
    "${WORKSPACE_ROOT}/crates/cognicode-mcp-${RUST_TARGET}.cdx.json") continue ;;
  esac
  echo "::warning::removing stray per-bin SBOM not in published set: ${s}" >&2
  rm -f -- "${s}"
done

EXECUTION_MS=$(( $(sbom_now_ms) - EXECUTION_START_MS ))
echo "build-sboms-for-lane: timing execution_ms=${EXECUTION_MS}"
echo "build-sboms-for-lane: OK  target=${RUST_TARGET} version=${GENERATOR_VERSION} components=$(printf '%s ' "${COMPONENT_MAP[@]%%|*}")"
