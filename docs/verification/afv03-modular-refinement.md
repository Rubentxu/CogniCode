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

## Flux parity lane: executed (CGH-361 closure)

The AFV-03 preparation (sheets, classifier/comparator and recorded
options in `flux_lane`) was executed against the real Flux checker
under supervisor authorization. Pin: Flux **9f00f61 (2026-12-24)**
(sysroot `sha_full = 9f00f61850cda11a25f0c98f412a9a9d08246112`),
sysroot toolchain **nightly-2026-11-23-x86_64-unknown-linux-gnu**
(rustc 1.102.0-nightly `137d1d494` 2026-11-22; bundled z3 4.15.3
and `fixpoint` in the sysroot bin directory). No self-update was
performed. Executable fixtures live in `fixtures/flux-parity/`
(seven standalone crates plus `run.sh`); raw per-crate logs,
`versions.txt`, the native-replay output and the own-engine oracle
log are committed under `fixtures/flux-parity/evidence/`.

Declared harness (semantics unchanged; expectations/oracle were
not edited after seeing verdicts):

- Invocation is `flux-driver` directly
  (`RUSTC=~/.flux/sysroot/bin/flux-driver`,
  `RUSTFLAGS=-Fverify=on -Ffull-compilation=on -Fsummary=true`,
  nightly `LD_LIBRARY_PATH`, `RUSTC_WRAPPER` emptied so sccache
  cannot wrap the driver, isolated `CARGO_TARGET_DIR` under
  `target-flux361/flux/<crate>`, `TMPDIR` under the worktree,
  120 s timeout per crate; see `run.sh`). Measured reason:
  `cargo flux check` on this build spawns cargo with
  `RUSTC=flux-driver` but no `-Fverify` flag reaches the driver,
  so verification stays off — a deliberately false signature
  (`v == 999999`) is accepted with exit 0. The lane therefore
  uses the brief-sanctioned `flux-driver` route with explicit
  flags. A false-signature control under the lane invocation is
  rejected (E0999), proving the checker is active.
- Fixture sources omit `#![register_tool(flux)]`: in verify mode
  the driver pre-registers the tool, and keeping the line is a
  `duplicate_tools` error. Laboratory sources are otherwise
  verbatim (diff against the laboratory fixtures shows only that
  line removed); `#![feature(register_tool)]` is kept.
- Options on every sheet: `check_overflow = "strict"` (in-file
  `#[flux::opts]`), `trusted = []`, `ignore = []`,
  `include = []` (no `--Finclude`/`--Ftrusted`/`--Fignore` flags;
  accepted summaries report `0 trusted; 0 ignored`).
  `--Fstd-extern-specs` is off (see the real sheet below).
- Real sheet signature fixes, declared: the AFV-03 draft sig
  text is placed on the `admits` method (a sig on the `impl`
  block is silently inert: 0 constraints solved). Field access
  (`p.capacity`) is rejected (`no field capacity on sort
  QueuePolicy`), so the sheet precondition
  `capacity >= 1 && agent_active + ci_active < capacity && class == 1`
  is encoded faithfully with indices:
  `#[flux::refined_by(cap: int, res: int)]` plus
  `#[flux::field(usize[cap])]`/`[res]` on `QueuePolicy`, and
  `#[flux::refined_by(c: int)]` plus variant indices
  `Agent = [0]`, `Ci = [1]` on `ConsumerClass` (so `class == 1`
  means `Ci`, exactly as in the AFV-01 DSL). Body and types are
  otherwise verbatim from `scheduling.rs`, derives included.

Per-sheet results (Flux verdict normalized as in `flux_lane`;
own verdict from the `smt-z3` oracle tests; replay from native
execution — exhaustive over the laboratory domain of 32895
inputs and over 15504 small-domain real-body cases):

| Sheet | Flux | Own oracle | Native replay | Parity |
|---|---|---|---|---|
| `lab/good/range` | Accepted (exit 0; 1 checked, 5 constraints) | Proved | 0 violations / 32895 | AgreeProved |
| `lab/good/progress` | Accepted (exit 0; 1 checked, 4 constraints) | Proved | 0 violations / 32895 | AgreeProved |
| `lab/edge/range` | Rejected E0999 at `used + 1`, condition `v <= l` | Refuted | Violated at `(used=1, limit=1, out=2)` | AgreeRefutedConfirmed |
| `lab/edge/progress` | Rejected E0999 at `used + 1`, progress condition | Refuted | Violated at `(1, 1, 2)` | AgreeRefutedConfirmed |
| `lab/idle/range` | Accepted (exit 0; 1 checked, 1 constraint) | Proved | 0 violations / 32895 | AgreeProved |
| `lab/idle/progress` | Rejected E0999 at `used` return, progress condition | Refuted | Violated at `(used=0, limit=1, out=0)` | AgreeRefutedConfirmed |
| `real/queuepolicy-admits/ci-admitted` | Rejected E0999 (single error at `return false`) | Proved | No violation in 15504 cases (+ boundary) | FluxRejectedNotEstablished |

Denominator: **7 comparable cases, 7 executed by Flux, 6 with
decided agreement** (3 proved, 3 refuted-confirmed), **1 rejected
as not established**, and **0 semantic discrepancies among the
decided-agree cases**. The not-established case is neither
agreement nor discrepancy and is never counted as proved by
Flux. Every rejection was classified with the existing
classifier (`classify_rejection` / `compare_verdicts`): the three
laboratory rejections are `ConfirmedRefutation` (feasible spec +
native witness replay violates the post, matching the own-engine
refutation, so `AgreeRefutedConfirmed`); the real-body rejection
is `NotEstablished` (feasible spec, replay finds no violation).

Real-sheet cause (analyzed, not hidden): under the sheet
precondition the `total >= capacity` branch is mathematically
unreachable and `Ci` returns `true`, which the own engine proves
(`ProvedInModel`) and native replay confirms exhaustively at
small domain. Flux rejects only the `return false` postcondition
because its `saturating_add` model without std extern specs
cannot prove `a.saturating_add(b) < cap` from `a + b < cap`
(micro-probes: the saturating goal is rejected while the plain
`a + b < cap` goal under the identical `requires` is accepted).
Enabling std extern specs was attempted and fails on this build
(E0463: injected `flux_alloc` dependencies `flux_core` /
`flux_attrs` not found; explicit `--extern` injection does not
restore the saturating model). Follow-up, if Flux-side proof of
this sheet is required: repair std extern-spec injection for
the pinned sysroot. The property itself stands established by
the own engine plus native sweep; no body bug is claimed.

The `flux_lane` sheets keep their AFV-03 preparation status
(`flux_status = not_run`, `lane_report()` unchanged as the
preparation view); their `FluxOptions` pins now record the exact
toolchain and Flux version above. Executed verdicts are the
fixtures, logs and this table.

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

The closure oracle run additionally needed
`LIBRARY_PATH`/`LD_LIBRARY_PATH` pointing at the linuxbrew z3
library (the `smt-z3` link otherwise fails with
`library not found: z3` under this machine's mold driver; an
unversioned `libstdc++.so` symlink in the same search path was
also required). The executed Flux lane itself runs with
`bash fixtures/flux-parity/run.sh` (see the section above).
