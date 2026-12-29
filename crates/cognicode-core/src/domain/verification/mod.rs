//! Scalar contract verification (AFV-01) — pure domain vocabulary.
//!
//! A typed Rust body (from the `TypedBodyProvider` port) plus a
//! contract (`Pre`/`Post` over its variables and `out`) is checked by
//! symbolic execution to a normalized SMT-LIB2 query, decided behind
//! the `SmtSolver` port. Logical states, confidence basis, witness and
//! coverage are published in [`VerificationReport`]; replay and
//! admission are separate axes this slice never sets.
//!
//! Pure domain: no parser, no solver library, no I/O. The Rust
//! frontend and the Z3 adapter live in `infrastructure::verification`.

pub mod bmc;
pub mod contract;
pub mod eval;
pub mod formula;
pub mod outcome;
pub mod port;
pub mod types;

pub use bmc::{
    BmcCheck, BmcCoverResult, BmcCoverSpec, BmcCoverage, BmcEvidence, BmcReport, BmcSpec, BmcState,
    BmcTraceStep, CoverStatus, MAX_BOUND, Sufficiency, check_bmc, parse_bmc_expr, spec_digest,
};
pub use contract::{Contract, ContractError, parse_expr};
pub use eval::{EvalError, Value, eval_body};
pub use formula::{SymbolicBody, build_query, execute};
pub use outcome::{
    AdmissionState, ConfidenceBasis, CoverageReport, LogicalState, ReplayState, VerificationReport,
    check_contract, sha256_hex,
};
pub use port::{
    ProviderError, SmtSolver, SolverError, SolverOutcome, SourceFile, TypedBodyProvider,
};
pub use types::{
    BinOpKind, Expr, PROFILE_ID, ScalarParam, ScalarType, SourceSpan, Stmt, TypedBody,
};
