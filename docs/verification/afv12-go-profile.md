# AFV-12 — Go scalar profile (CGH-370)

Adds a Go frontend to the existing scalar verification backend. The
backend is unchanged in substance: the same contract vocabulary
(`Pre`/`Post` over the body variables plus `out`), the same typed-body
IR, the same symbolic execution and SMT normalization, and the same
engines (scalar AFV-01, BMC AFV-02, modular AFV-03) decide Go bodies.
There is **no new solver and no duplicated verification logic**. Rust
results are untouched: the new IR scalar types are additive, and
`VerificationReport` gains one additive `language` field (old JSON
without it still deserializes, as Rust).

## Profile identity

| Field | Value |
| --- | --- |
| Profile id | `go-scalar-v1` |
| Language id | `go` |
| Frontend | `go/types` (type identity + widths) + `go/ssa` (typed SSA), in `crates/cognicode-core/go-frontend` |
| Go pin | `go1.27.5` |
| `golang.org/x/tools` pin | `v0.54.0` (`go.mod`/`go.sum` committed with the helper) |
| Default target | `x86_64-unknown-linux-gnu` → `linux/amd64`; other triples map by `go_target_for_triple` and the frontend records the GOOS/GOARCH it used |
| Build tags | none by default; accepted explicitly and recorded in translation metadata |

The registry of profiles is `registered_profiles()` in
`domain::verification::profile`; it is the descriptor external
consumers (CLI, MCP, Guard) receive next to a report's
`language`/`profile`/`coverage`/`witness`.

## Shape accepted (`go-scalar-v1`)

One **free function** (no methods, no generics, no variadic) of one
package in a module snapshot, resolved by identity:
`<import-path>.<FuncName>` against the package scope of exactly that
import path. The lowered body carries the qualified symbol, the
function source digest (SHA-256 of the declaration text) and real
spans; translation metadata carries per-file snapshot digests, so a
changed snapshot cannot reuse a previous verdict's identity.

- Parameters and the single result: scalar `bool` or integer types
  (`int8..int64`, `uint8..uint64`, `int`/`uint`/`uintptr` at the
  target width, named types through their scalar underlying type).
  Unnamed parameters are synthesized as `p0`, `p1`, …
- Statements/expressions: `if`/`else`, `return`, `+ - *` (checked in
  the IR, see below), comparisons, `&&`/`||`/`!`, unary `-`, phi
  merges at joins, value-preserving conversions (identity), and
  narrowing conversions under the guard encoding below.
- `(scalar, error)` results **only** when the error is nil on every
  return (verified per `return` in SSA); the scalar is then the
  modelled result and `dropped_nil_error` is recorded. Any non-nil
  error path is a gap.

Everything else is a **gap**, refused as `Unsupported` with the
construct named and no body produced — hence no report and no
coverage elevation (in particular no S4 compiler-IR coverage claim):
goroutines (`go`), channels, calls (no summaries in this fragment),
loops (back edges), maps/slices/structs, floats/complex/strings,
division/remainder/shifts/bitwise-on-integers, closures/free
variables, methods, and multiple results other than the nil-error
pattern above.

## Semantics vs native Go (declared subset)

Go integer arithmetic **wraps** modulo 2ⁿ; the shared IR's `+ - *`
are checked operations whose per-path overflow-freedom guards
exclude overflowing inputs from the modelled paths (the AFV-01
model). The Go profile declares exactly that: the model is exact on
the non-overflowing subset, wrapping executions are outside the
modelled paths, and the report's `coverage.overflow_model` says so
for `go-scalar-v1` instead of repeating the Rust wording.

Conversions follow the same rule, computed with `go/types` widths
for the target GOARCH:

- range-preserving (source range ⊆ target range): identity;
- narrowing/sign-changing: lowered to the guarded encoding
  `x + 0` at the target width, so the path guard admits exactly the
  value-preserving inputs and truncating executions are outside the
  modelled paths. The count is published as `guarded_conversions`.

The conformance corpus asserts both sides of this fence against
native execution: in-subset inputs agree value-for-value; wrapping
inputs return the wrapped value natively and an overflow panic in
model evaluation (never a silent equal verdict).

## Consumption

- CLI: `cognicode verify-scalar --language go --path <snapshot dir>
  --symbol <import-path>.<FuncName> --go-frontend-bin <helper> …`
  emits the same report JSON as Rust, with `language: "go"`,
  `profile: "go-scalar-v1"`. Build the helper with
  `go build -o cognicode-go-frontend .` in
  `crates/cognicode-core/go-frontend` (or set
  `COGNICODE_GO_FRONTEND_BIN`).
- Core API: `application::verification::verify_go_symbol` plus
  `GoScalarBodyProvider::load_with_meta` (versions, snapshot digests,
  `dropped_nil_error`, `guarded_conversions`). Guard and MCP consume
  the registered profile + report fields; there is no separate Go
  result vocabulary to translate.
- BMC (AFV-02) runs on Go step bodies unchanged: the corpus checks
  range/progress for a good `step`, the `<=` mutant (refuted at k=2
  with trace 0→1→2 over limit 1) and the inert return (refuted by
  the progress step-property at k=1).

## Oracles

Frontend and semantics are compared with **native Go oracles**:
`go/types` is the type oracle inside the frontend and `go run` of an
authorized harness is the execution oracle in the corpus
(`tests/it/afv12_go_profile.rs`). Kani/Flux are Rust-specific
oracles and are compared directly only where the contract is
equivalent (Rust bodies); the AFV-02 BMC fixtures are mirrored for
Go through the shared engine instead of cross-running Kani on Go.

## Known limits (named, not hidden)

- No loops: Go `for`/`while` bodies are gaps (the Rust loop profile
  machinery is not reused for Go in this slice).
- No calls/summaries, no methods/receivers, no interfaces beyond the
  nil-error result pattern.
- `(scalar, bool)` and non-nil `(scalar, error)` multi-results are
  gaps: the shared IR has a single `out`, and inventing a second
  modelled result variable would be unsound.
- No MCP tool registration in this slice: scalar verification is not
  an MCP tool for Rust either; the MCP/Guard-facing contract is the
  registered profile descriptor and the report's
  language/profile/coverage/witness fields.
