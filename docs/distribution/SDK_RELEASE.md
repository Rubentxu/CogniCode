# SDK release guide

How the three library crates relate, what was measured to build, and how a
release is cut and rolled back. Which crates are libraries is declared in
`SDK_SURFACES.json`; what may change between versions is the
[semver policy](SEMVER_POLICY.md). Applications and internal crates are out of
scope and carry no Rust API promise. `cognicode-graph-wasm` left this release
set (CGH-212.05.01): it is published from cognicode-explorer, and the versions
of it already on crates.io are unaffected. The packaging unit that
`cognicode-core` publication waits on is a pending decision (CGH-219): the
rehearsal in the procedure below is red until it lands; see the Packaging
unit decision section at the end of this guide.

## Dependency graph

Normal dependencies between the library crates, as `cargo metadata` reports
them. A contract compares this list with the manifests.

- `cognicode-core` -> `cognicode-graph-algos`, `cognicode-macros`
- `cognicode-graph-algos` ->
- `cognicode-macros` ->

## Supported feature combinations

Each row was built with `cargo check --offline --locked -p <crate> <flags>`
on the host target. `checked` means that build succeeded; it says nothing
about the tests. `not measured` is a gap, not a promise. The `--no-default-features`
rows of a crate whose default set is empty build the same code as its default
row; they are listed so the claim is explicit.

| Crate | Flags | Status |
|---|---|---|
| `cognicode-macros` | `(default)` | checked |
| `cognicode-graph-algos` | `(default)` | checked |
| `cognicode-graph-algos` | `--no-default-features` | checked |
| `cognicode-graph-algos` | `--no-default-features --features petgraph-adapter` | checked |
| `cognicode-core` | `(default)` | checked |
| `cognicode-core` | `--no-default-features` | checked |
| `cognicode-core` | `--no-default-features --features persistence` | checked |
| `cognicode-core` | `--no-default-features --features ownership` | checked |
| `cognicode-core` | `--no-default-features --features evidence-kernel` | checked |
| `cognicode-core` | `--no-default-features --features program-analysis-server` | checked |
| `cognicode-core` | `--no-default-features --features contract-store` | checked |
| `cognicode-core` | `--no-default-features --features test-support` | checked |
| `cognicode-core` | `--no-default-features --features evidence-cli-ladybug` | checked |
| `cognicode-core` | `--all-features` | not measured |

Pairs and larger sets of `cognicode-core` features were not built either.
Targets: `cognicode-graph-algos` also builds for `wasm32-unknown-unknown`;
`cognicode-core` does not (its dependency `mio` fails to compile there), so it
is a native-only library.

## Toolchain

The minimum supported Rust version is the `rust-version` of each manifest,
inherited from the workspace. The product publishes the same floor in
`manifest.toml`, and `rust-toolchain.toml` pins the toolchain the repository is
verified with; a contract keeps the manifests and `manifest.toml` equal. No
lower floor was measured, so none is claimed.

## Examples

There are no `macros` programs under `examples/`, and the one in
`core` is a measurement instrument, not a usage example; the runnable material
for those crates is the documentation tests that `cargo test --doc` executes
(core: 2 run, macros: 6 are marked `ignore`).

- `cognicode-graph-algos`: `examples/page_rank.rs`, run with `cargo run --example page_rank -p cognicode-graph-algos`
- `cognicode-core`: `examples/measure_incremental_scanner.rs`, a measurement instrument for the incremental scanner (not a product route), run with `cargo run --example measure_incremental_scanner -p cognicode-core`; `examples/measure_syntax_gaps.rs`, a measurement instrument that reports which source files the bundled grammars cannot read cleanly (not a product route), run with `cargo run --example measure_syntax_gaps -p cognicode-core`; `examples/context_delta_benchmark.rs`, a measurement instrument that measures the bytes and tokens a context delta sends again against a full resend, assuming no provider cache (not a product route), run with `cargo run --example context_delta_benchmark -p cognicode-core`
- `cognicode-macros`: none yet

## Release and rollback

Publication order follows the dependency graph, dependencies first:

1. `cognicode-graph-algos`
2. `cognicode-macros`
3. `cognicode-core`

Procedure, from a clean checkout of `main` at the release commit:

1. Set the version in the root `Cargo.toml`: `[workspace.package]` and the
   three `version =` of the internal entries in `[workspace.dependencies]`,
   which must equal it (a contract checks this). The three crates inherit it.
2. Rehearse the whole release without uploading: `bash
   scripts/distribution/rehearse-sdk-publish.sh`. It runs one
   `cargo publish --dry-run --locked` that names the three crates (it runs the
   same `cargo package` build of each tarball that a real publish would), so `core`
   verifies against the packaged copies of `graph-algos` and `macros` even though
   they are not yet on the registry. Running the dry-run per crate fails for
   `core` (`no matching package named cognicode-graph-algos`); that is the
   ordering, not a defect. Fix anything it reports before publishing.
3. Check what would stop the upload, read-only: `bash
   scripts/distribution/preflight-sdk-publish.sh`. It prints `READY` or
   `BLOCKED` naming each missing condition (registry credential, a crate name
   or version already taken on crates.io, an unclean tree, `HEAD` not at
   `origin/main`) and exits non-zero unless ready. It never publishes or logs in.
4. Publish in the order above with the operator's registry token, waiting for
   each crate to be indexed before publishing the next. One command does
   steps 3 to 5 and refuses to start unless the preflight says `READY`:
   `bash scripts/distribution/publish-sdk.sh --confirm-publish` (irreversible;
   `--resume` finishes a release that stopped halfway, skipping crates already
   on crates.io). It never logs in.
5. Verify from a clean consumer project that depends on the published
   versions only: `bash scripts/distribution/verify-sdk-consumer.sh
   --confirm-published` (read-only; it builds a fresh project with exact
   `=<version>` pins and rejects any path dependency).
6. Tag the release commit.

One command for the whole procedure above: `bash
scripts/distribution/release-sdk.sh <version>` (or `just sdk-release <version>`).
It requires a clean tree at `origin/main`, a `<version>` greater than the current
one, bumps the four places in the root `Cargo.toml`, refreshes `Cargo.lock`, runs
the rehearsal, commits on `release/v<version>`, pushes it and opens the pull
request. It never publishes or tags. `main` only accepts changes through a pull
request, so merging that one PR is the only step left to you. After the merge, run
`bash scripts/distribution/release-sdk.sh --publish` from `main`: it fast-forwards,
runs `publish-sdk.sh --confirm-publish --resume`, and only if that succeeds creates
the annotated tag `v<version>` and pushes it. It needs the registry credential
already stored (it never logs in); the publish is irreversible.

Automatic releases: after a version bump has merged into `main`, `bash
scripts/distribution/auto-release-sdk.sh` (or `just sdk-auto-release`)
publishes that version only if crates.io does not have it yet, by delegating to
`publish-sdk.sh --confirm-publish --resume`; with nothing new it exits 0 and
uploads nothing. Before deciding it fast-forwards its checkout to `origin/main`
(`git fetch` + `git merge --ff-only`), so a bump merged after the checkout was made
is still seen; a checkout that cannot fast-forward stops the run. `--check` prints
the decision without publishing and without touching the checkout. It needs the
registry credential in the environment and is a building block for a scheduler the operator may add; the supported path is
`release-sdk.sh` above. It never logs in and never tags.

Rollback: a published version cannot be overwritten or deleted. If a release is
defective, run `cargo yank --version <x.y.z> <crate>` for every affected crate
(this stops new resolutions and leaves existing lockfiles working), then
publish a patch release with the fix, following the compatibility rules in
`SEMVER_POLICY.md`. A release that fails halfway is completed or yanked in the
same order; consumers must never be left with a published crate whose
dependency is missing.

## Packaging unit decision (CGH-219): pending

`cognicode-core` 0.108.0 cannot be published while `cognicode-domain` is
`publish = false` and absent from crates.io. The rehearsal measures it:
`bash scripts/distribution/rehearse-sdk-publish.sh` → rc=101, identical on
the clean base `63acefb4` (measured twice in CGH-212.04.03):

```text
error: failed to prepare local package for uploading

Caused by:
  no matching package named `cognicode-domain` found
  location searched: crates.io index
  required by package `cognicode-core v0.107.0 (...)`
```

`SDK_SURFACES.json` anticipates it: `cognicode-domain` is classified
`internal` and the published surface stays `cognicode_core::domain` "until
the packaging unit lands". The gap opened when the domain was extracted in
CGH-195 (2026-11-23, after 0.107.0); this is the first publish attempt that
exercises it. CGH-219 spiked the mechanism space (M1–M5, base `63acefb4`, the toolchain
the repo is pinned to) and the decision it leaves is **pending**: the
mechanism is measured, but it is not unique.

### What the spike measured

- **M1 — naming the unpublished crate in the publish set is refused.**
  `cargo publish --dry-run --locked -p cognicode-core -p cognicode-domain`
  → rc=101, before any packaging: `` `cognicode-domain` cannot be published.
  `package.publish` must be set to `true` or a non-empty list in Cargo.toml
  to publish. `` A `publish = false` crate can never join the package set:
  there is no cargo-level packaging unit.
- **M2 — the real publish is sequential, one crate per invocation.**
  `publish-sdk.sh` publishes the three crates with one
  `cargo publish --locked -p <crate>` each (lines 35, 53–59). The
  single-crate shape fails identically on this base:
  `cargo publish --dry-run --locked -p cognicode-core` → rc=101, the same
  `no matching package named cognicode-domain` error.
- **M3 — the published core carries no domain code.** `cargo package --list
  -p cognicode-core` → 531 files, zero from `cognicode-domain`; the core
  manifest has only `exclude` entries, no `include`. The domain code lives
  in `crates/cognicode-domain/src/`: 296 files, 86,888 lines.
- **M4 — any mechanism must preserve the forwarding.** The core forwards
  seven features to `cognicode-domain/…` (`crates/cognicode-core/Cargo.toml`
  lines 38–77), depends on the domain crate (line 83) and dev-depends on it
  with `test-support` (line 210); the root manifest pins it (`Cargo.toml`
  line 83). The feature names are the same on both crates: the domain
  carries the gated vocabulary and the core forwards it.
- **M5 — no cargo mode resolves a path dependency against a packaged copy of
  an unpublished workspace crate.** `cargo publish --dry-run --locked
  --workspace` → rc=101, failing earlier and on a different crate
  (`cognicode-sandbox` depends on `cognicode-mcp` without a version). The
  cargo note in that error states the mechanism outright: "The published
  dependency will use the version from crates.io, the `path`
  specification will be removed from the dependency declaration."

**Conclusion.** No cargo-level mechanism publishes the core while the domain
stays internal: the published manifest of `cognicode-core` cannot declare a
dependency on a crate that crates.io does not have, and the published package
must physically contain everything it compiles. The only mechanism left is a
**source-level packaging unit**: the domain source moves into the core
package, the core manifest drops the dependency, and the published surface
`cognicode_core::domain` (the re-export at
`crates/cognicode-core/src/lib.rs` line 17) becomes the real module tree.
That is option (a) of CGH-219 — but it is not one option: it forks on the
fate of the `cognicode-domain` crate.

### The two finalists (the fork is the decision)

Scale, measured: 296 files / 86,888 lines move. The rewiring points are the
core re-export (`lib.rs` line 17), the seven feature forwards (the names
match the domain's, so the `cfg` gates keep working unchanged), the
dev-dependency (line 210), the domain build script (it bakes the analyzer
identity by including the core's `build.rs` by path), the domain crate's
doctests (CGH-218 repaired them to cite `cognicode_domain::…` paths), the
internal version pins the contract checks
(`test_sdk_surfaces.py`,
`test_internal_dependency_versions_equal_the_workspace_version`), the domain
feature lanes (`scripts/feature-lanes.sh`), the path-based tooling
references (`scripts/measure/baseline_cost.py`,
`scripts/product/language_source.py`,
`scripts/ci/test_snapshot_and_date_contracts.py`,
`scripts/ci/test_ratchets.py`), the `SDK_SURFACES.json` classification and
the release scripts and docs.

- **A1 — fuse and retire the crate.** The domain source moves into the core
  tree and `cognicode-domain` is removed. The published surface is unchanged;
  the internal classification line becomes a ghost and leaves
  `SDK_SURFACES.json`. Cost, measured: it reverses the CGH-195 extraction —
  the layering in which the domain is the vocabulary the core computes with —
  and it is structurally identical to option (c), "restructure core without
  domain", which CGH-219 rejects as disproportionate. The rejection of (c)
  and the adoption of A1 cannot both stand on the same evidence.
- **A2 — fuse and keep the crate as a mirror shell.** The domain source moves
  into the core tree (the same 296 files / 86,888 lines) and
  `cognicode-domain` stays `publish = false` as a shell that includes the
  core's copy by path — the pattern the repo already uses (the domain
  `build.rs` includes the core's `build.rs` by path, lines 20–22). The crate
  is never packaged, so the cross-package include stays legal. Cost,
  measured: no consumer of the domain crate exists outside the core
  (workspace grep: only the core manifests, the member lists and the root
  pin), so the shell is dead weight; the layering inverts (the "vocabulary"
  crate mirrors files owned by the core); and the analyzer identity has to
  be computed twice — deterministically the same digest, but two build
  scripts to keep equal.

### Rejected options, with reason

- **(b) flip `cognicode-domain` to `publish = true`.** Rejected by contract:
  it makes the domain a published surface with an irreversible semver load,
  contradicting `SDK_SURFACES.json` (internal, no compatibility promise).
  CGH-219 reconsiders it only if M1–M5 prove (a) impossible — they do not.
  Measured anyway, it is not the one-line change it looks like: the domain
  `build.rs` includes the core's `build.rs` by path (lines 20–22) and the
  crate's own manifest comment (lines 8–10) records that `cargo package`
  refuses the crate for exactly that reason. It was not run; it is rejected
  before measurement, per the task.
- **(c) restructure core without domain.** Rejected as disproportionate —
  with the measured caveat that finalist A1 is structurally (c); the boundary
  between (a) and (c) dissolves under the evidence, which is part of why the
  decision is not unique.
- **Considered and rejected in passing:** a git-source dependency on the
  domain. It makes the domain code fetchable by consumers, carries no semver
  promise and requires the repository to be reachable from every consumer —
  it does not keep the domain internal.

### Measured pendings (they apply under either finalist)

- **The domain pin is stale by construction.** `release-sdk.sh` (lines
  53–56) bumps `[workspace.package]` and the `core`/`graph-algos`/`macros`
  pins only. There are four internal pins in the root manifest (`core`,
  `graph-algos`, `macros` and `domain`, `Cargo.toml` line 83) and the
  contract requires every one of them to equal the workspace version
  (`test_sdk_surfaces.py`,
  `test_internal_dependency_versions_equal_the_workspace_version`); step 1
  of the procedure above says "the three `version =` of the internal
  entries" and the `release-sdk.sh` paragraph says "bumps the four places" —
  both undercount by one. A `release-sdk.sh`-driven bump would leave the
  domain pin behind and fail the contract. Under A1 the pin leaves with the
  crate; under A2 the sed must cover it.
- **The rehearsal stays red until the mechanism lands** (rc=101 measured on
  this base; the literal output above).
- **The preflight blocks on the credential only** (measured: `BLOCKED`,
  `crates.io credential missing`, with the tree clean and HEAD at
  `origin/main`). That is the gate working, not a defect.

### What resolves the decision

The A1/A2 choice decides whether the `cognicode-domain` crate — a classified
internal surface with a deliberate layering history (CGH-195) — is retired or
kept as a consumer-less mirror. It is material and hard to reverse once the
0.108.0 package is published, so it belongs to the supervisor, not to the
spike: no implementation has landed. After the ruling, the contract
(rehearse/preflight/publish/release scripts, `SDK_SURFACES.json`, this
guide, the pins) follows in one coherent change, and the rehearsal must turn
green with zero observable change on the published surface.
