# AFV-13 — Kotlin scalar profile (CGH-371)

Adds a Kotlin frontend to the existing scalar verification backend.
The backend is unchanged in substance: the same contract vocabulary
(`Pre`/`Post` over the body variables plus `out`), the same
typed-body IR, the same symbolic execution and SMT normalization,
the same refinement inference (AFV-09) and the same engines
(scalar AFV-01, BMC AFV-02, modular AFV-03) decide Kotlin bodies.
There is **no new solver, no duplicated verification logic and no
JVM bridge executed by any consumer** (Guard included): lowering
is pure source analysis in Rust, and `kotlinc` appears only as a
conformance oracle in tests. Rust and Go results are untouched:
`VerificationReport` gains only the additive `language` value
`kotlin` (old JSON without it still deserializes as Rust).

## Profile identity

| Field | Value |
| --- | --- |
| Profile id | `kotlin-scalar-v1` |
| Language id | `kotlin` |
| Frontend | Pure-Rust source frontend in `crates/cognicode-core/src/infrastructure/verification/kotlin_frontend.rs`; K2/FIR is the candidate compiler-grade frontend (below) |
| Compiler pin | `kotlinc-jvm 2.2.21` (last stable 2.2.x, JetBrains/kotlin `v2.2.21`) |
| Distribution SHA-256 | `a623871f1cd9c938946948b70ef9170879f0758043885bbd30c32f024e511714` (`kotlin-compiler-2.2.21.zip`, verified against the release `.sha256` file; downloaded contained in the task temp dir, never installed system-wide) |
| JDK pin | Temurin `25.0.4.1` (`kotlinc-jvm 2.2.21 (JRE 25.0.4.1+1-LTS)`) |
| Default JVM target | `17` (module configuration may name another; effective value is recorded in translation metadata and typed artifacts) |
| Module configuration | Optional `cognicode.kotlin.json` in the snapshot: `{module, kotlinVersion, jvmTarget, classpath}`. A `kotlinVersion` other than the pin is stale and refused before any verdict |

The registry of profiles is `registered_profiles()` in
`domain::verification::profile` (extended additively with Kotlin);
it is the descriptor external consumers (CLI, MCP, Guard) receive
next to a report's `language`/`profile`/`coverage`/`witness`.

## K2/FIR as candidate

The K2 compiler's FIR analysis API (`kotlin-compiler-embeddable`)
is the natural compiler-grade frontend for a future slice: it
would give resolved symbols, smart casts and exhaustiveness from
the compiler itself. It is recorded here as the **candidate**, not
the certified frontend of this slice, because the certified
fragment is a small pure-scalar subset whose symbol resolution
(package/type/member identity, snapshot digests, module pin) and
lowering are fully testable against native execution today, and a
FIR helper would be a JVM program owned by the analysis toolchain
— never a runtime dependency of Guard. Adopting it later changes
only the frontend behind `TypedBodyProvider`; the IR, engines,
DTO and artifact vocabulary stay. Until then, CogniCode graph
type references are never treated as semantic bodies: the frontend
accepts only bodies it can lower completely, and unresolved
references are named gaps.

## Shape accepted (`kotlin-scalar-v1`)

One function — top-level, `object` member, or `class` member —
resolved by fully qualified name
(`<package>.<function>` or `<package>.<Type>.<member>`) in one
module snapshot. The lowered body carries the qualified symbol,
the function source digest (SHA-256 of the declaration text) and
real spans; translation metadata carries the module, pinned
compiler version, JVM target, classpath and per-file snapshot
digests, so a changed snapshot cannot reuse a prior identity.
Ambiguous fully qualified names are refused, never guessed.

- Parameters, scalar `object`/`class` properties (constructor
  `val`/`var` or literal-initialized members, read as the body's
  state variables) and the single result: `Int`, `Long` or
  `Boolean`. The application target is pure state logic:
  concurrency invariants and PipelineK states written as pure
  functions (e.g. `step(used, limit)`), decided by the same BMC
  engine as Rust/Go.
- Statements/expressions: `val`/`var`, assignment to mutable
  locals/fields, `if` (statement and expression), `when`
  (subject and subjectless, value/range/`else` branches),
  `return`, expression bodies, `+ - *` (checked in the IR, see
  below), comparisons, `x in a..b`, `&&`/`||`/`!`, unary `-`,
  block expressions with substituted locals, and
  `toInt()`/`toLong()` conversions.
- Nullability: a nullable parameter `x: Int?` is modelled as the
  value variable `x` plus a Boolean flag variable `x_is_null`
  (both visible to contracts; listed in `nullable_params`). Uses
  are accepted only under a null check, smart-cast narrowing
  (`if (x != null)`, `&&`/`||` guards), elvis (`x ?: fallback`),
  or `x == null`/`!= null` comparisons. Nullable results are a
  gap (the IR has a single scalar `out`).

Everything else is a **gap**, refused as `Unsupported` with the
construct named and no body produced — hence no report and no
coverage elevation: loops, calls (no summaries in this fragment),
division/remainder, `throw`/`try`, `!!` outside a narrowed
context, safe calls (`?.`), nullable uses without a check,
nullable returns, unsigned/floating/string/char types, generics,
extensions/receivers, `suspend`, collections/indexing, nested
types, supertypes and `is` checks.

## Semantics vs native Kotlin (declared subset)

JVM `Int`/`Long` arithmetic **wraps** modulo 2ⁿ; the shared IR's
`+ - *` are checked operations whose per-path overflow-freedom
guards exclude overflowing inputs from the modelled paths (the
AFV-01 model, as for Go). The Kotlin profile declares exactly
that: the model is exact on the non-overflowing subset, wrapping
executions are outside the modelled paths, and the report's
`coverage.overflow_model` says so for `kotlin-scalar-v1` instead
of repeating the Rust wording. Exceptions are gaps: a `throw`,
an unguarded nullable use or an un-narrowed `!!` never reaches
the model, so no NPE/exception path is silently dropped.

Conversions follow the Go rule, computed at JVM widths:

- widening (`Int.toLong()`, identity conversions): the value
  itself;
- narrowing (`Long.toInt()`): lowered to the guarded encoding
  `x + 0` checked at `Int` width, so the path guard admits
  exactly the value-preserving inputs and truncating executions
  are outside the modelled paths. The count is published as
  `guarded_conversions` in the translation metadata/artifact.

The conformance corpus asserts both sides of this fence against
native execution: in-subset inputs agree value-for-value;
wrapping inputs return the wrapped value natively and an
overflow panic in model evaluation (never a silent equal verdict).

## Consumption

- CLI: `cognicode verify-scalar --language kotlin --path <snapshot
  dir> --symbol <package>.<function> …` emits the same report JSON
  as Rust/Go, with `language: "kotlin"`, `profile:
  "kotlin-scalar-v1"`. No compiler flag exists or is needed: the
  command never runs `kotlinc` or a JVM.
- Core API: `application::verification::verify_kotlin_symbol` and
  `verify_kotlin_bmc_symbol` (same contract checker, refinement
  inference and BMC engine), plus
  `KotlinScalarBodyProvider::load_with_meta` (module, pinned
  versions, classpath, snapshot digests, `guarded_conversions`,
  `nullable_params`). Guard and MCP consume the registered
  profile + report fields; there is no separate Kotlin result
  vocabulary. A `.kt` source in an overlay candidate verifies
  through the same path while the base snapshot (the Guard v1
  inventory over it) is byte-for-byte untouched — proven by the
  overlay test in `afv13_kotlin_profile.rs`.
- Typed artifacts (AC4): `KotlinArtifact::publish` pins profile,
  compiler version, JVM target, classpath, snapshot digests, the
  manifest body and its digest. `KotlinArtifact::load` requires
  the caller's explicit `KotlinArtifactExpectation` and refuses
  divergences by name (`StaleCompiler`, `JvmTargetMismatch`,
  `ClasspathMismatch`, `StaleSnapshot`, `DigestMismatch`,
  `ProfileMismatch`) — stale data is reported, never reused.
  Budgets/divergences are published with the artifact: guarded
  conversion count, nullable parameters, snapshot digests, and
  (in reports) path count and overflow model.

## Oracles

Frontend and semantics are compared with **native Kotlin
oracles**: the pinned `kotlinc` compiles and runs an authorized
harness in a temp dir (`tests/it/afv13_kotlin_profile.rs`, gated
on `COGNICODE_KOTLINC` and asserting the `2.2.21` version line)
and the lowered IR is evaluated on the same boundary inputs.
Kani/Flux are Rust-specific oracles and are compared directly
only where the contract is equivalent (Rust bodies); the AFV-02
BMC fixtures are mirrored for Kotlin through the shared engine
instead of cross-running a JVM verifier on Kotlin.

## Known limits (named, not hidden)

- No loops, calls/summaries, division, exceptions, safe calls or
  nullable results: all are gaps, not approximations.
- Smart-cast narrowing covers `if` conditions and `&&`/`||`
  guards over nullable variables; richer flow (early returns
  assigning flags, `when` guards on null) is not modelled.
- Class/object properties must be scalar and literal-initialized
  (or constructor properties); their initial values are outside
  the modelled paths — state enters as body variables, as with
  Rust `&self` fields.
- Mixed `Int`/`Long` arithmetic without an explicit conversion
  is a gap (the native compiler rejects it too; the corpus
  proves the accepted conversions against native execution).
- No MCP tool registration in this slice: scalar verification is
  not an MCP tool for Rust/Go either; the MCP/Guard-facing
  contract is the registered profile descriptor and the report's
  language/profile/coverage/witness fields. The profile is
  admitted (`registered_profiles`) only with this pinned,
  conformance-tested fragment; widening `required` coverage to
  Kotlin remains a separate admission decision.
