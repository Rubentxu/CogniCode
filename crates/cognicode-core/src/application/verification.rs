//! Use case: verify one scalar contract from a Rust revision (AFV-01).
//!
//! Orchestrates the ports: the typed-body provider lowers one
//! unambiguous symbol, the contract parser reads `Pre`/`Post`, and
//! the pure checker decides `Pre ∧ body ⇒ Post` behind the SMT port.
//! Provider and contract failures are errors; every decided or
//! undecided verification is a [`VerificationReport`] whose logical
//! state says exactly how far the evidence goes.

use std::fmt;

use crate::domain::verification::bmc::{BmcCoverSpec, BmcSpec, parse_bmc_expr};
use crate::domain::verification::port::{ProviderError, SmtSolver, SourceFile, TypedBodyProvider};
use crate::domain::verification::{
    BmcReport, Contract, ContractError, InferenceOptions, InferenceReport, VerificationReport,
    check_bmc, check_contract, infer_refinements,
};
use crate::infrastructure::verification::{
    CScalarBodyProvider, CompilerApiSidecar, GoScalarBodyProvider, KotlinScalarBodyProvider,
    PythonScalarBodyProvider, RustScalarBodyProvider, TypeScriptScalarBodyProvider,
    discover_clang_bin,
};

/// Why the use case could not produce a report at all.
#[derive(Debug)]
pub enum VerifyError {
    /// The symbol is missing, ambiguous, unparseable, or outside the
    /// scalar profile.
    Provider(ProviderError),
    /// The contract text does not parse.
    Contract(ContractError),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider(e) => write!(f, "{e}"),
            Self::Contract(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for VerifyError {}

impl From<ProviderError> for VerifyError {
    fn from(error: ProviderError) -> Self {
        Self::Provider(error)
    }
}

impl From<ContractError> for VerifyError {
    fn from(error: ContractError) -> Self {
        Self::Contract(error)
    }
}

/// Verify `symbol` in `sources` against the contract `pre`/`post`.
///
/// `target` is the machine triple the scalar types are modelled for
/// (recorded in the report). `timeout_ms` bounds each solver query.
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be loaded unambiguously
/// within the profile, or the contract does not parse. Solver
/// incapacity/timeout/failure are *states in the report*, not errors.
pub fn verify_symbol(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<VerificationReport, VerifyError> {
    let contract = Contract::parse(pre, post)?;
    let provider = RustScalarBodyProvider;
    let body = provider.load(sources, symbol)?;
    Ok(check_contract(&body, &contract, solver, target, timeout_ms))
}

/// Verify `symbol` (`<import-path>.<FuncName>`) in Go `sources`
/// against the contract `pre`/`post` (AFV-12).
///
/// The Go frontend (`go/types` + `go/ssa`, via the helper binary at
/// `helper_bin`) lowers the function into the same typed-body IR and
/// the same [`check_contract`] backend decides it — no new solver, no
/// duplicated verification logic. The report carries
/// `language = "go"` and `profile = "go-scalar-v1"`; out-of-profile
/// Go functions fail as provider gaps and produce no report.
///
/// # Errors
/// [`VerifyError`] if the helper cannot run, the symbol cannot be
/// resolved by package identity, the function is outside the Go
/// profile, or the contract does not parse.
#[allow(clippy::too_many_arguments)] // mirrors verify_symbol plus the Go helper path
pub fn verify_go_symbol(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
    helper_bin: &std::path::Path,
) -> Result<VerificationReport, VerifyError> {
    let contract = Contract::parse(pre, post)?;
    let provider = GoScalarBodyProvider::new(helper_bin).with_target(target);
    let body = provider.load(sources, symbol)?;
    Ok(check_contract(&body, &contract, solver, target, timeout_ms))
}

/// Verify `symbol` (fully qualified Kotlin name) in Kotlin `sources`
/// against the contract `pre`/`post` (AFV-13).
///
/// The Kotlin source frontend lowers the function into the same
/// typed-body IR and the same [`check_contract`] backend decides
/// it — no new solver, no duplicated logic, and no JVM bridge is
/// executed. The report carries `language = "kotlin"` and
/// `profile = "kotlin-scalar-v1"`; out-of-profile Kotlin functions
/// fail as provider gaps and produce no report.
///
/// # Errors
/// [`VerifyError`] if the module configuration is stale, the symbol
/// cannot be resolved by fully qualified name, the function is
/// outside the Kotlin profile, or the contract does not parse.
pub fn verify_kotlin_symbol(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<VerificationReport, VerifyError> {
    let contract = Contract::parse(pre, post)?;
    let provider = KotlinScalarBodyProvider::new();
    let body = provider.load(sources, symbol)?;
    Ok(check_contract(&body, &contract, solver, target, timeout_ms))
}

/// Verify `symbol` (`name` or `module.name`) in Python `sources`
/// against the contract `pre`/`post` (AFV-14).
///
/// The Python frontend is a pure tree-sitter parse: no user code is
/// executed, imported or evaluated during analysis. It lowers the
/// function into the same typed-body IR and the same
/// [`check_contract`] backend decides it — no new solver, no
/// duplicated verification logic. The report carries
/// `language = "python"` and `profile = "python-scalar-v1"`, with
/// the mathematical-integer assumptions published per variable.
/// Out-of-profile Python functions (dynamic dispatch, calls
/// without a contract, undemonstrated types) fail as provider gaps
/// and produce no report.
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be resolved by module
/// identity, a file does not parse, the function is outside the
/// Python profile, or the contract does not parse.
pub fn verify_python_symbol(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<VerificationReport, VerifyError> {
    let contract = Contract::parse(pre, post)?;
    let provider = PythonScalarBodyProvider;
    let body = provider.load(sources, symbol)?;
    Ok(check_contract(&body, &contract, solver, target, timeout_ms))
}

/// Verify `symbol` (`name` or `module.name`) in C `sources`
/// against the contract `pre`/`post` (AFV-16).
///
/// The C frontend is the Clang AST candidate (`clang
/// -ast-dump=json` subprocess over a materialized snapshot):
/// analysis parses and type-checks only — no analyzed code is
/// compiled to an executable, linked or run. It lowers the
/// function into the same typed-body IR with target-fixed
/// integer widths, promotions and usual arithmetic conversions
/// modelled explicitly; the same [`check_contract`] backend
/// decides it. The report carries `language = "c"` and
/// `profile = "c-scalar-v1"`; signed overflow (UB in C) is a
/// validity guard in the model, never a modelled result.
/// Out-of-profile C functions (pointers, calls, loops, floats,
/// division, …) fail as provider gaps and produce no report.
///
/// # Errors
/// [`VerifyError`] if Clang cannot run or rejects the snapshot,
/// the symbol cannot be resolved by module identity, the
/// function is outside the C profile, or the contract does not
/// parse.
pub fn verify_c_symbol(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<VerificationReport, VerifyError> {
    let contract = Contract::parse(pre, post)?;
    let provider = CScalarBodyProvider::new(discover_clang_bin()).with_target(target);
    let body = provider.load(sources, symbol)?;
    Ok(check_contract(&body, &contract, solver, target, timeout_ms))
}


/// Verify `symbol` (`name` or `module.name`) in TypeScript or
/// JavaScript `sources` against the contract `pre`/`post`
/// (AFV-15, the common `typescript-scalar-v1` profile).
///
/// The frontend is a pure tree-sitter parse: no user code, no
/// Node and no compiler is executed during analysis. It lowers
/// the function into the same typed-body IR and the same
/// [`check_contract`] backend decides it — no new solver, no
/// duplicated logic. The report carries
/// `language = "typescript"` and `profile =
/// "typescript-scalar-v1"` for both spellings, publishes the
/// safe-integer/`bigint` assumptions per variable, and declares
/// the exact-fragment coverage limit. Type annotations are
/// runtime hypotheses, never guarantees. Out-of-profile sources
/// (general `number` behaviour, coercions, calls, dynamic
/// dispatch, `null`/`undefined` values) fail as provider gaps
/// and produce no report.
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be resolved by module
/// identity, a file does not parse, the function is outside the
/// profile, or the contract does not parse.
pub fn verify_typescript_symbol(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<VerificationReport, VerifyError> {
    verify_typescript_symbol_with_api(sources, symbol, pre, post, target, solver, timeout_ms, None)
}

/// [`verify_typescript_symbol`] joined with a pinned TypeScript
/// Compiler API sidecar resolution (`compiler_api_json`, the
/// harness-produced JSON document): the symbol must resolve in
/// the sidecar at the pinned compiler version or the request
/// fails loudly instead of degrading to tree-sitter-only
/// identity.
#[allow(clippy::too_many_arguments)] // mirrors verify_symbol plus the sidecar
pub fn verify_typescript_symbol_with_api(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
    compiler_api_json: Option<&str>,
) -> Result<VerificationReport, VerifyError> {
    let contract = Contract::parse(pre, post)?;
    let provider = match compiler_api_json {
        Some(json) => {
            let sidecar = CompilerApiSidecar::parse(json).map_err(|message| {
                VerifyError::Provider(ProviderError::Parse {
                    file: "<compiler-api-sidecar>".to_string(),
                    message,
                })
            })?;
            TypeScriptScalarBodyProvider::with_compiler_api(sidecar)
        }
        None => TypeScriptScalarBodyProvider::new(),
    };
    let body = provider.load(sources, symbol)?;
    Ok(check_contract(&body, &contract, solver, target, timeout_ms))
}

/// Run one bounded check of a C `symbol` under `texts`
/// (AFV-16): the same BMC engine as Rust/Go/Kotlin/Python,
/// over the C frontend's typed body. Mirrors
/// [`verify_kotlin_bmc_symbol`].
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be loaded or a spec text
/// does not parse. Every solver/bound outcome is a report state.
pub fn verify_c_bmc_symbol(
    sources: &[SourceFile],
    symbol: &str,
    texts: &BmcTexts,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<BmcReport, VerifyError> {
    let started = std::time::Instant::now();
    let mut covers = Vec::with_capacity(texts.covers.len());
    for cover in &texts.covers {
        covers.push(BmcCoverSpec {
            name: cover.name.clone(),
            expr: parse_bmc_expr(&cover.expr)?,
            expr_text: cover.expr.clone(),
            at_step: cover.at_step,
        });
    }
    let spec = BmcSpec {
        harness: texts.harness.clone(),
        bound: texts.bound,
        state_var: texts.state_var.clone(),
        initial: parse_bmc_expr(&texts.initial)?,
        initial_text: texts.initial.clone(),
        assumptions: parse_bmc_expr(&texts.assumptions)?,
        assumptions_text: texts.assumptions.clone(),
        invariant: parse_bmc_expr(&texts.invariant)?,
        invariant_text: texts.invariant.clone(),
        step_property: match &texts.step_property {
            Some(text) => Some(parse_bmc_expr(text)?),
            None => None,
        },
        step_property_text: texts.step_property.clone(),
        covers,
        check_sufficiency: texts.check_sufficiency,
    };
    let provider = CScalarBodyProvider::new(discover_clang_bin()).with_target(target);
    let body = provider.load(sources, symbol)?;
    let mut report = check_bmc(&body, &spec, solver, target, timeout_ms);
    report.evidence.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report.evidence.memory_peak_kb = memory_peak_kb();
    Ok(report)
}

/// Run one bounded check of a Kotlin `symbol` under `texts`
/// (AFV-13): the same BMC engine as Rust/Go, over the Kotlin
/// frontend's typed body. Mirrors [`verify_bmc_symbol`].
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be loaded or a spec text
/// does not parse. Every solver/bound outcome is a report state.
pub fn verify_kotlin_bmc_symbol(
    sources: &[SourceFile],
    symbol: &str,
    texts: &BmcTexts,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<BmcReport, VerifyError> {
    let started = std::time::Instant::now();
    let mut covers = Vec::with_capacity(texts.covers.len());
    for cover in &texts.covers {
        covers.push(BmcCoverSpec {
            name: cover.name.clone(),
            expr: parse_bmc_expr(&cover.expr)?,
            expr_text: cover.expr.clone(),
            at_step: cover.at_step,
        });
    }
    let spec = BmcSpec {
        harness: texts.harness.clone(),
        bound: texts.bound,
        state_var: texts.state_var.clone(),
        initial: parse_bmc_expr(&texts.initial)?,
        initial_text: texts.initial.clone(),
        assumptions: parse_bmc_expr(&texts.assumptions)?,
        assumptions_text: texts.assumptions.clone(),
        invariant: parse_bmc_expr(&texts.invariant)?,
        invariant_text: texts.invariant.clone(),
        step_property: match &texts.step_property {
            Some(text) => Some(parse_bmc_expr(text)?),
            None => None,
        },
        step_property_text: texts.step_property.clone(),
        covers,
        check_sufficiency: texts.check_sufficiency,
    };
    let provider = KotlinScalarBodyProvider::new();
    let body = provider.load(sources, symbol)?;
    let mut report = check_bmc(&body, &spec, solver, target, timeout_ms);
    report.evidence.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report.evidence.memory_peak_kb = memory_peak_kb();
    Ok(report)
}

/// Run one bounded check of a TypeScript/JavaScript `symbol`
/// under `texts` (AFV-15): the same BMC engine as Rust/Go/Kotlin/
/// Python, over the JS/TS frontend's typed body. Mirrors
/// [`verify_kotlin_bmc_symbol`].
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be loaded or a spec text
/// does not parse. Every solver/bound outcome is a report state.
pub fn verify_typescript_bmc_symbol(
    sources: &[SourceFile],
    symbol: &str,
    texts: &BmcTexts,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<BmcReport, VerifyError> {
    let started = std::time::Instant::now();
    let mut covers = Vec::with_capacity(texts.covers.len());
    for cover in &texts.covers {
        covers.push(BmcCoverSpec {
            name: cover.name.clone(),
            expr: parse_bmc_expr(&cover.expr)?,
            expr_text: cover.expr.clone(),
            at_step: cover.at_step,
        });
    }
    let spec = BmcSpec {
        harness: texts.harness.clone(),
        bound: texts.bound,
        state_var: texts.state_var.clone(),
        initial: parse_bmc_expr(&texts.initial)?,
        initial_text: texts.initial.clone(),
        assumptions: parse_bmc_expr(&texts.assumptions)?,
        assumptions_text: texts.assumptions.clone(),
        invariant: parse_bmc_expr(&texts.invariant)?,
        invariant_text: texts.invariant.clone(),
        step_property: match &texts.step_property {
            Some(text) => Some(parse_bmc_expr(text)?),
            None => None,
        },
        step_property_text: texts.step_property.clone(),
        covers,
        check_sufficiency: texts.check_sufficiency,
    };
    let provider = TypeScriptScalarBodyProvider::new();
    let body = provider.load(sources, symbol)?;
    let mut report = check_bmc(&body, &spec, solver, target, timeout_ms);
    report.evidence.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report.evidence.memory_peak_kb = memory_peak_kb();
    Ok(report)
}

/// Infer selective refinements for `symbol` against `pre`/`post`
/// (AFV-09). The goal postcondition is fixed: inference only
/// classifies candidate predicates and reports which ones are
/// proved facts, which are explicit admitted hypotheses, and
/// which stay open or discarded — it never returns a weakened
/// contract. Provider and contract failures are errors, as in
/// [`verify_symbol`].
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be loaded or the contract
/// does not parse.
pub fn infer_symbol(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    options: &InferenceOptions,
) -> Result<InferenceReport, VerifyError> {
    let contract = Contract::parse(pre, post)?;
    let provider = RustScalarBodyProvider;
    let body = provider.load(sources, symbol)?;
    Ok(infer_refinements(&body, &contract, solver, target, options))
}

/// Text form of one BMC cover obligation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BmcCoverText {
    pub name: String,
    pub at_step: usize,
    pub expr: String,
}

/// Text form of a bounded-check request (AFV-02). Parsed here so the
/// CLI never builds domain `Expr`s itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BmcTexts {
    pub harness: String,
    pub bound: usize,
    pub state_var: String,
    pub initial: String,
    pub assumptions: String,
    pub invariant: String,
    pub step_property: Option<String>,
    pub covers: Vec<BmcCoverText>,
    pub check_sufficiency: bool,
}

/// Peak RSS of this process in KiB, when the host exposes it
/// (`/proc/self/status` `VmHWM` on Linux). Evidence only.
fn memory_peak_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok());
        }
    }
    None
}

/// Run one bounded check of `symbol` under `texts` and stamp the
/// report with attributable evidence (elapsed time, peak memory,
/// frontier in `coverage`). The pure checker stays clock-free.
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be loaded or a spec text
/// does not parse. Every solver/bound outcome is a report state.
pub fn verify_bmc_symbol(
    sources: &[SourceFile],
    symbol: &str,
    texts: &BmcTexts,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<BmcReport, VerifyError> {
    let started = std::time::Instant::now();
    let mut covers = Vec::with_capacity(texts.covers.len());
    for cover in &texts.covers {
        covers.push(BmcCoverSpec {
            name: cover.name.clone(),
            expr: parse_bmc_expr(&cover.expr)?,
            expr_text: cover.expr.clone(),
            at_step: cover.at_step,
        });
    }
    let spec = BmcSpec {
        harness: texts.harness.clone(),
        bound: texts.bound,
        state_var: texts.state_var.clone(),
        initial: parse_bmc_expr(&texts.initial)?,
        initial_text: texts.initial.clone(),
        assumptions: parse_bmc_expr(&texts.assumptions)?,
        assumptions_text: texts.assumptions.clone(),
        invariant: parse_bmc_expr(&texts.invariant)?,
        invariant_text: texts.invariant.clone(),
        step_property: match &texts.step_property {
            Some(text) => Some(parse_bmc_expr(text)?),
            None => None,
        },
        step_property_text: texts.step_property.clone(),
        covers,
        check_sufficiency: texts.check_sufficiency,
    };
    let provider = RustScalarBodyProvider;
    let body = provider.load(sources, symbol)?;
    let mut report = check_bmc(&body, &spec, solver, target, timeout_ms);
    report.evidence.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report.evidence.memory_peak_kb = memory_peak_kb();
    Ok(report)
}

/// Text form of a loop-check request (AFV-10). Parsed here so the
/// CLI never builds domain `Expr`s itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopTexts {
    pub harness: String,
    /// `None` = inductive mode; `Some(k)` = bounded (BMC) mode.
    pub bound: Option<usize>,
    pub pre: String,
    pub invariant: String,
    /// `None` leaves the termination obligations pending.
    pub variant: Option<String>,
    pub post: String,
}

/// Run one loop check of `symbol` under `texts` and stamp the
/// report with attributable evidence (elapsed time, peak memory),
/// mirroring [`verify_bmc_symbol`]. The pure checker stays
/// clock-free.
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be loaded as a loop program
/// or a spec text does not parse. Every solver/bound/termination
/// outcome is a report state.
pub fn verify_loop_symbol(
    sources: &[SourceFile],
    symbol: &str,
    texts: &LoopTexts,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<crate::domain::verification::LoopReport, VerifyError> {
    let started = std::time::Instant::now();
    let spec = crate::domain::verification::LoopSpec {
        harness: texts.harness.clone(),
        bound: texts.bound,
        pre: parse_bmc_expr(&texts.pre)?,
        pre_text: texts.pre.clone(),
        invariant: parse_bmc_expr(&texts.invariant)?,
        invariant_text: texts.invariant.clone(),
        variant: match &texts.variant {
            Some(text) => Some(parse_bmc_expr(text)?),
            None => None,
        },
        variant_text: texts.variant.clone(),
        post: parse_bmc_expr(&texts.post)?,
        post_text: texts.post.clone(),
    };
    let provider = crate::infrastructure::verification::RustLoopBodyProvider;
    let prog = provider.load_loop(sources, symbol)?;
    let mut report =
        crate::domain::verification::check_loop(&prog, &spec, solver, target, timeout_ms);
    report.evidence.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    report.evidence.memory_peak_kb = memory_peak_kb();
    Ok(report)
}
