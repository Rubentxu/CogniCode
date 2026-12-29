# AFV-03 — Modular refinement checking and the Flux parity lane

CGH-361 builds the modular refinement engine on the AFV-01 scalar
profile (CGH-359, `rust-scalar-v1`). This document describes what
is checked today, how invalidation works, what the fragment does
not cover, and the exact state of the Flux parity lane.

## The single typed contract declaration

`ContractDeclaration` (`domain::verification::modular`) is the one
typed contract declaration of this slice family. It wraps the
AFV-01 `Contract` — the same `Expr` ASTs produced by the small
contract DSL parser — with:

- the **qualified symbol identity** (`step`, `QueuePolicy::admits`);
- the **parameter signature** (`self` fields first, then
  parameters, aligning call arguments) and return type;
- the **read-set**: variables the symbolic body output, its path
  condition and the contract actually read (derived from the body
  in `from_body`, never asserted by the caller);
- a **digest** over identity + signature + pre/post texts +
  read-set. Spans and source lines are provenance only and are
  excluded from the digest.

BMC (AFV-02) consumes the same declaration through
`ContractDeclaration::contract()`; `check_contract` (AFV-01) keeps
working unchanged, so `verify-scalar` output is unaffected.

Refined types map to this vocabulary as follows: a parameter's
refined type is its `ScalarType` plus the precondition conjuncts
over it (Flux's `requires`); the return refinement is the
postcondition over `out`; subtyping at a call is the solver query
that the caller state implies the callee precondition (below).

## Modular checking

A callee is proved once with the AFV-01 checker. Only a
`ProvedInModel` callee is distilled into a `CalleeSummary` —
postcondition plus the overflow-carrying path condition — and
registered in the `SummaryRegistry`. A callee that fails to prove
never becomes a summary; callers see `UnknownCallee`.

A call site is a `CallApplication`, declared explicitly: the
fresh result variable the caller body reads (`Var(result_var)`,
bound nowhere in the caller), the callee identity, the digest
the caller was proved against, and argument expressions over the
caller's declared variables. Nothing evaluates arbitrary text:
contracts and arguments go through the AFV-01 DSL parser to
ASTs, and bodies are AFV-01 IR.

For each call, with arguments substituted:

- **expect/assume**: `(pre ∧ path) ⇒ post[out := result_var]`
  is assumed when reasoning about the caller;
- **obligation**: `pre ∧ path` must hold at the call. `path`
  carries the callee's checked-overflow guards, so an argument
  that would overflow a callee operation violates the obligation
  (native replay shows the panic).

Queries mirror AFV-01: Q0 feasibility (`Vacuous` on an empty
caller precondition — never counted as a proof), Q1 every call
obligation (subtyping + overflow; refuted with a witness that
attributes the violated call), Q2 the caller postcondition under
the summaries. Unknown/timeout/solver failure map to
`Open`/`Unsupported`/`Failed`, never to success.

### Invalidation by identity and digest

Changing a callee's precondition, postcondition, signature or
read-set changes its declaration digest. A `CallApplication`
pins the digest it was proved against; `SummaryRegistry::resolve`
then fails with `ContractChanged` and the caller report surfaces
an `Invalidated` obligation (state `Open`, diagnostic naming
pinned vs registered digest). Moving the callee in its file
(line/span changes only) keeps the digest and the proof. The
bare name is never identity: `Alpha::step` and `Beta::step`
resolve independently.

### Fragment limits (explicit, not silent)

- Call sites are modelled as binding their result variable
  unconditionally (straight-line fragment v1); arguments are
  expressions over the caller's declared variables.
- The AFV-01 Rust frontend still refuses real call syntax
  (`Unsupported: function call`) — modular bodies arrive as IR
  (manifest JSON in the manifest vocabulary that converts to
  the AFV-01 IR, or programmatically loaded `TypedBody`s).
  Rust-source call lowering is future work, named here rather
  than faked.
- Operations outside the scalar profile keep the AFV-01
  explicit states (`Unsupported` with span/construct).

### Consumption

`cognicode verify-modular --manifest <file.json>` runs the
`modular_verification` use case and emits one JSON document:
per-callee AFV-01 reports plus the caller `ModularReport`
(logical state in the AFV-01 vocabulary, per-call obligations
with read-sets, witness, normalized formula). Exit code 0
whenever reports were produced; manifest/contract errors exit
non-zero. Without the `smt-z3` build feature the same shapes
are produced with `unsupported` states.

`eval_modular` is the concrete mirror (AFV-01 evaluator, callee
bodies plugged into caller result variables) used by tests as
the independent native-replay oracle for witnesses.

## Flux parity lane: prepared, NOT_RUN

Flux is **not installed on this machine** (verified: no `flux`
on `PATH`, none in `~/.cargo/bin`) and CGH-361 carries no install
authorization. AC3's real-run and AC4's zero-discrepancy claims
are therefore delivered as `NOT_RUN` with the lane prepared:

- Six laboratory sheets (`lab/{good,edge,idle}/{range,progress}`)
  transcribed from the laboratory Flux fixtures: plain body,
  AFV-01 pre/post, verbatim `#[flux::sig]` text, expected
  own-engine verdict. Own-engine results over that domain: good
  proves range and progress; the inert body proves range and
  refutes progress; the `<=` edge body refutes both.
- One real-body sheet with an independent contract for
  `QueuePolicy::admits` from the product source in this revision
  (proved by this engine under `smt-z3`).
- Recorded options per sheet: `check_overflow = "strict"`,
  empty `trusted`/`ignore`/`include`, toolchain and Flux version
  `NOT_RUN` until pinned at install time.
- Denominator: **7 comparable cases, 0 decided by Flux**,
  7 not run, 0 discrepancies among decided cases (vacuous over
  an empty decided set — reported as such, not as agreement).
- Classifier/comparator (`flux_lane`): a Flux rejection alone
  is never a bug. It classifies as `NotEstablished` (no
  independent witness), `SpecError` (infeasible specification,
  including own-engine vacuity), or `ConfirmedRefutation`
  (native replay violates the post at a witness).
  `compare_verdicts` only returns agreement when both sides
  decided; inconclusive sides are named.

### Exact install candidate (not executed; supervisor decision)

Per the official Flux installation guide
(<https://flux-rs.github.io/flux/guide/install.html>), for this
x86_64 Linux machine the prebuilt route is:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://raw.githubusercontent.com/flux-rs/flux/main/install.sh | sh
```

It installs the sysroot to `~/.flux/sysroot` (with its pinned
Rust toolchain via rustup) and links `flux` / `cargo-flux` into
`~/.cargo/bin`. Pinning: `cargo flux self update --to
nightly-yyyy-mm-dd`; record `flux --version` and the sysroot
manifest toolchain before any parity run. Uninstall:
`cargo flux self uninstall`. Nothing was installed by CGH-361.

## Tests

`crates/cognicode-core/tests/it/afv03_modular_verification.rs`
(always-on states + `smt-z3` corpus) and
`crates/cognicode-cli/tests/it/afv03_verify_modular_command.rs`.
Run, with the isolated target directory this ticket mandates:

```bash
CARGO_TARGET_DIR=$PWD/target-afv03 TMPDIR=$PWD/.tmp-afv03 \
BINDGEN_EXTRA_CLANG_ARGS="-I/home/linuxbrew/.linuxbrew/include" \
cargo test -p cognicode-core --features smt-z3 --test it afv03_
```
