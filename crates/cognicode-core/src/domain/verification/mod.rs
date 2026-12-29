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
pub mod flux_lane;
pub mod formula;
pub mod inference;
pub mod loops;
pub mod modular;
pub mod outcome;
pub mod port;
pub mod profile;
pub mod types;

pub use bmc::{
    BmcCheck, BmcCoverResult, BmcCoverSpec, BmcCoverage, BmcEvidence, BmcReport, BmcSpec, BmcState,
    BmcTraceStep, CoverStatus, MAX_BOUND, Sufficiency, check_bmc, parse_bmc_expr, spec_digest,
};
pub use contract::{Contract, ContractError, parse_expr};
pub use eval::{EvalError, Value, eval_body};
pub use formula::{ExceptionPath, SymbolicBody, build_query, execute};
pub use inference::{
    CandidateClass, CandidateKind, CandidateScope, GoalDisposition, InferenceMetrics,
    InferenceOptions, InferenceReport, ObligationExplanation, ProofGoal, RefinementCandidate,
    RefinementRole, explain_goal, explain_obligation, infer_call_refinements, infer_refinements,
    render_expr,
};
pub use loops::{
    LOOP_MAX_BOUND, LOOP_PROFILE_ID, LoopCheck, LoopProgram, LoopReport, LoopSpec, LoopState,
    TerminationState, check_loop, eval_loop_concrete, loop_spec_digest, parse_loop_expr,
};
pub use outcome::{
    AdmissionState, ConfidenceBasis, CoverageReport, LogicalState, ReplayState, VerificationReport,
    check_contract, sha256_hex,
};
pub use port::{
    ProviderError, SmtSolver, SolverError, SolverOutcome, SourceFile, TypedBodyProvider,
};
pub use profile::{
    C_CLANG_VERSION_PIN, C_PROFILE_ID, C_STD_PIN, GO_BUILD_TAGS, GO_PROFILE_ID, GO_VERSION_PIN,
    GO_XTOOLS_VERSION_PIN, JAVASCRIPT_GRAMMAR_PIN, KOTLIN_DEFAULT_JVM_TARGET,
    KOTLIN_DISTRIBUTION_SHA256, KOTLIN_JAVA_VERSION_PIN, KOTLIN_PROFILE_ID, KOTLIN_VERSION_PIN,
    LanguageId, LanguageProfile, NODE_VERSION_PIN, PYTHON_GRAMMAR_PIN, PYTHON_PROFILE_ID,
    PYTHON_VERSION_PIN, TYPESCRIPT_GRAMMAR_PIN, TYPESCRIPT_PROFILE_ID, TYPESCRIPT_VERSION_PIN,
    c_target_for_triple, go_target_for_triple, registered_profiles,
};
pub use types::{
    BinOpKind, Expr, JS_SAFE_INT_BOUND, PROFILE_ID, ScalarParam, ScalarType, SourceSpan, Stmt,
    TypedBody,
};
// AFV-03: modular refinement checking + prepared Flux lane. The
// `ContractDeclaration` is the single typed contract declaration
// shared with the BMC engine (AFV-02) via `contract()`.
pub use flux_lane::{
    ExpectedOwn, FluxCaseSheet, FluxLaneReport, FluxOptions, FluxVerdict, ParityVerdict,
    RejectionClass, WitnessReplay, all_sheets, classify_rejection, compare_verdicts,
    inference_sheets, laboratory_sheets, lane_report, real_body_sheet,
};
pub use modular::{
    CallApplication, CallObligation, CalleeSummary, ContractDeclaration, IdentityError,
    LookupError, ModularReport, ObligationKey, ObligationState, SummaryRegistry, SymbolIdentity,
    body_read_set, check_modular_caller, eval_modular,
};
