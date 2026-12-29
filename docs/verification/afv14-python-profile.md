# AFV-14 — Python scalar profile (CGH-372)

Adds a Python frontend to the existing scalar verification backend.
The backend is unchanged in substance: the same contract vocabulary
(`Pre`/`Post` over the body variables plus `out`), the same
typed-body IR, the same symbolic execution and SMT normalization,
and the same engines (scalar AFV-01, BMC AFV-02) decide Python
bodies. There is **no new solver and no duplicated verification
logic**. The two IR additions are additive — a mathematical-integer
scalar type and a modelled-raise statement — so Rust and Go bodies
and previously published JSON are unaffected.

## Profile identity

| Field | Value |
| --- | --- |
| Profile id | `python-scalar-v1` |
| Language id | `python` |
| Frontend | pure `tree-sitter-python` AST parse in `infrastructure::verification::python_frontend` (no interpreter, no helper binary) |
| Grammar pin | `tree-sitter-python 0.23.6` |
| Python pin | CPython `3.15.3` — the native-execution **oracle** of the conformance corpus; the analyzer itself never runs Python |
| Default target | `x86_64-unknown-linux-gnu` (recorded in the report; Python `int` has no machine width to model for it) |

The registry of profiles is `registered_profiles()` in
`domain::verification::profile`; it is the descriptor external
consumers (CLI, MCP, Guard) receive next to a report's
`language`/`profile`/`coverage`/`witness`.

## Shape accepted (`python-scalar-v1`)

One **top-level function** (no decorators, no `async`, no nesting,
no methods), resolved by identity: `name` (must be unambiguous
across the snapshot) or `module.name`, where `module` derives from
the snapshot-relative path (`pkg/mod.py` → `pkg.mod`,
`pkg/__init__.py` → `pkg`). The lowered body carries the qualified
symbol, the SHA-256 digest of the function text and real spans
(function + parameters, as for Rust); translation metadata carries
per-file snapshot digests and the modelled exception names.

- Parameters: plain positional parameters annotated bare `int` or
  `bool`. Annotations are published **assumptions** about inputs
  (`int x: mathematical integer, unbounded …`), never runtime
  proofs — Python annotations do not constrain runtime types, and
  the analyzer executes nothing to check them. A parameter without
  an `int`/`bool` annotation is an undemonstrated runtime type and
  a gap. The return annotation is optional: without it, every
  return must demonstrate the same type. Defaults, splats and
  keyword/positional-only markers are gaps (their expressions are
  never evaluated by the analyzer).
- Statements: assignment and `+=`/`-=`/`*=`, `if`/`elif`/`else`,
  `return`, `pass` (docstrings are no-ops), and explicit `raise`.
- Expressions: integer/bool literals, demonstrated variables,
  `+ - *`, comparisons, `and`/`or`/`not`, unary `+`/`-`,
  parenthesized expressions, conditional expressions.
- Exceptions, modelled only: `raise Name` and
  `raise Name("literal")` lower to `Stmt::Raise`. Symbolic
  execution keeps raising paths separate from returning paths; a
  reachable modelled exception under `Pre` refutes the contract in
  total form with a witness, and an unreachable one is stated in
  diagnostics when the returning proof succeeds. Bare re-raise,
  chaining (`from`), attribute-raised identities and non-literal
  constructor arguments are gaps. `try`/`except` is a gap in this
  slice: guard the raising condition in `Pre` instead.

Everything else is a **gap**, refused as `Unsupported` with the
construct named and no body produced — hence no report and no
coverage elevation: dynamic dispatch (attribute/subscript access),
calls without a contract (methods and builtins included),
undemonstrated types (unknown names, `str`/`float`/`None`/
collection values, type-changing rebinding, bool/int mixing,
int-as-condition truthiness), loops, division/modulo/power/
bitwise/shift operators, chained comparisons, tuple/multiple
returns and implicit `None` returns.

## Semantics vs native Python (declared)

Python `int` is the **exact mathematical integer**: unbounded, no
wrap, no overflow. The profile models it as a distinct IR type
(`PyInt`, published as `py_int`) over the solver's unbounded `Int`
sort: no bounds are asserted for it in the query and `+`/`-`/`*`
carry no overflow guard. It is never equated with a Rust `u32` or
any machine width — the report's per-variable assumptions and
`coverage.overflow_model` declare this explicitly. Concrete
evaluation shares the host `i128` envelope and reports beyond it
as unsupported (the solver model stays unbounded); integer
literals beyond `i128` are refused rather than truncated.

`bool` is modelled as 0/1 **distinct** from `int`. Python's
bool-is-int aliasing (`True + 1 == 2`, `True == 1`) is outside the
profile and refused, never silently coerced.

The conformance corpus asserts both sides against native CPython
execution: values agree on the accepted fragment (including
`2**70` and `10**30`, beyond every machine width), and a modelled
`raise ValueError` is a native exception and a model `Raised`
outcome — asserted as such, never conflated with a return.

## Consumption

- CLI: `cognicode verify-scalar --language python --path <snapshot
  dir> --symbol <module>.<func> …` emits the same report JSON as
  Rust/Go, with `language: "python"`, `profile:
  "python-scalar-v1"`. No helper binary or interpreter is needed.
- Core API: `application::verification::verify_python_symbol`
  plus `PythonScalarBodyProvider::load_with_meta` (pins, snapshot
  digests, modelled exceptions). Guard and MCP consume the
  registered profile + report fields; there is no separate Python
  result vocabulary and no new MCP tool (scalar verification is a
  CLI/core surface for Rust and Go too — parity).
- BMC (AFV-02) runs on Python step bodies unchanged through
  `check_bmc`: the corpus proves range/progress for a good `step`
  with **no upper bound** on `limit` (unbounded integer), detects
  the `<=` mutant at k=2 and the inert return via the progress
  property, and reaches the `used == limit` cover. CLI
  `verify-bmc` remains Rust-sourced, exactly as for Go in AFV-12;
  Python BMC is available through the common API.

## Oracles, conformance and cost

The only execution oracle is **native CPython** in the test
harness (`tests/it/afv14_python_profile.rs`), over fixtures the
test file itself authored; the analyzer never executes analyzed
code (proven by a module-level side-effect fixture that leaves no
marker file after load + verify, and by decorator refusal without
evaluation). Measured on the corpus machine (CPython 3.15.3,
Z3 in-process): **25/25 native-vs-model cases matched** (integer
arithmetic incl. `2**70`/`10**30`, branches/`elif`, bool, modelled
exception) and **15 frontend loads + 3 verifications in ~60 ms**.
The former Python-AST/Z3 laboratory is antecedent only: its
coincidences are not evidence for this profile.

## Known limits (named, not hidden)

- No loops, no `try`/`except`, no calls/summaries (modular
  summaries for Python callees are future work), no classes or
  methods, no division/modulo/power/bitwise/shifts.
- Host `i128` envelope for concrete evaluation and literals
  (solver model unbounded); annotations are assumptions, so every
  Python verdict is conditional on exact-int/exact-bool inputs as
  published — a caller passing `True` where `int` is assumed (or
  vice versa) is outside the modelled contract.
- BMC over a body with modelled raises reasons over the returning
  paths only; raise reachability is a scalar-contract question
  (`check_contract`), not queried by the BMC engine in this slice.
- CLI `verify-bmc` has no `--language` (parity with Go); use the
  common `check_bmc` API for Python step bodies.
