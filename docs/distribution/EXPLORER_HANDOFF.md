# Explorer decommission receipt

Where the Explorer lives now and what a consumer can rely on. Every statement
is a fact checked by `scripts/ci/test_explorer_handoff.py` or an explicit
limitation.

## What moved

- The Explorer lives in <https://github.com/Rubentxu/cognicode-explorer>. The
  migration boundary is its annotated tag `v0.102.1` (tag object `32d546e7`),
  on `main` at `3f8e10f2`, which pins core `v0.102.1`.
- The crates crates/cognicode-explorer and crates/cognicode-runtime are no
  longer members of the root `Cargo.toml`, and `SDK_SURFACES.json` no longer
  classifies them. The last commit of this repository that built them as
  workspace members is `cdab6378` (`main`, release `v0.103.0`).
- The directory copy has been removed from the tree: the crates
  crates/cognicode-explorer and crates/cognicode-runtime and the
  scripts/explorer/ dev-up helpers no longer exist in this repository (named
  in prose on purpose: a removed path is not a live reference). A tracked directory outside the workspace
  is still a second source of truth that drifts, so the decommission is not
  done until the paths are gone.

## What is no longer part of CogniCode

- The `cognicode-control-plane`, `explorer-api` and `explorer-mcp` binaries.
  None of them is a release asset (`INSTALL.md`, "Release assets").
- The Explorer has no Rust API promise here: see `SEMVER_POLICY.md`. The
  `cognicode`, `cognicode-mcp` and `cogh` contracts do not depend on it.
- The Explorer API is not hosted in this repository's container: the
  `Dockerfile` and `docker-entrypoint.sh` build and start only the CogniCode
  MCP binaries, and the justfile recipes that built `explorer-api` from
  the runtime crate are gone. The external repository builds its
  own container.

## How to consume it

Build or install the Explorer from the external repository at `v0.102.1` or a
later tag. This repository does not build it.

## What else left this repository

- The frontend copy has been removed from the tree: `apps/explorer-ui` was a
  stale fork of the UI the external repository owns, and it was deleted on
  2026-11-23 (CGH-212.01). The UI, the server it talks to and the contract
  test between them live in the external repository now.
- The `EXPLORER_API_TARGET` variable of this repository's example environment
  is read by the Explorer frontend's Vite config, which now lives in the
  external repository. The example file itself still names the old path,
  because the machine's commit policy forbids touching paths that match
  `**/.env.*`; the name is stale, the variable and its default are not.

## Limitations

- The external repository's own dependency install, container build and
  release publication were not run for this receipt.
