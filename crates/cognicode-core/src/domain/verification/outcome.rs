//! Verification outcome: stable logical states and the report.
//!
//! Three axes are deliberately separate (AFV-01 AC4):
//!
//! - the *logical state* of `Pre ∧ body ⇒ Post` in the model;
//! - *replay*: this slice never replays a run, so it stays
//!   `NotReplayed`;
//! - *admission*: a verification report is not a detector admission,
//!   so it stays `NotAdmitted`. Detector admission/planning keeps its
//!   own vocabulary in `domain::findings`.
//!
//! Empty domain, timeout, solver failure and missing capability map
//! to `Vacuous`/`Open`/`Failed`/`Unsupported` — never to success.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::contract::Contract;
use super::formula::{bound_assumption, build_query, execute};
use super::port::{SmtSolver, SolverError, SolverOutcome};
use super::profile::{
    C_PROFILE_ID, GO_PROFILE_ID, KOTLIN_PROFILE_ID, LanguageId, PYTHON_PROFILE_ID,
    TYPESCRIPT_PROFILE_ID,
};
use super::types::{Expr, SourceSpan, TypedBody};

/// Stable logical states published by the scalar verifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogicalState {
    /// `Pre ∧ ¬Post` is unsatisfiable in the model: the contract holds
    /// for every modelled input.
    ProvedInModel,
    /// Reserved for bounded-exploration backends (not produced by the
    /// exact SMT backend of this slice).
    Bounded,
    /// Reserved for sampling backends (not produced by this slice).
    Sampled,
    /// A model of `Pre ∧ ¬Post` exists; the witness is published.
    RefutedInModel,
    /// The solver could not decide (timeout / unknown).
    Open,
    /// The body or backend is outside the supported fragment/capability.
    Unsupported,
    /// The precondition admits no input: the implication is vacuous.
    Vacuous,
    /// The query or contract is malformed, or the backend failed.
    Failed,
}

impl LogicalState {
    /// Stable snake_case name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::ProvedInModel => "proved_in_model",
            Self::Bounded => "bounded",
            Self::Sampled => "sampled",
            Self::RefutedInModel => "refuted_in_model",
            Self::Open => "open",
            Self::Unsupported => "unsupported",
            Self::Vacuous => "vacuous",
            Self::Failed => "failed",
        }
    }
}

/// What the logical state rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfidenceBasis {
    /// An exhaustive unsatisfiability result over the model.
    ExhaustiveModel,
    /// A concrete satisfying model (counterexample witness).
    SatisfyingModel,
    /// No solver verdict backs this state.
    None,
}

impl ConfidenceBasis {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::ExhaustiveModel => "exhaustive_model",
            Self::SatisfyingModel => "satisfying_model",
            Self::None => "none",
        }
    }
}

/// Replay axis. AFV-01 produces no replayable run record beyond the
/// normalized formula, so this stays `NotReplayed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayState {
    NotReplayed,
}

/// Admission axis. A verification report admits nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdmissionState {
    NotAdmitted,
}

/// What the model covered — and what it deliberately did not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageReport {
    /// Execution paths joined into the path condition.
    pub paths: usize,
    /// Modelled variables (parameters + `self` fields).
    pub variables: Vec<String>,
    /// How checked overflow is treated by the model.
    pub overflow_model: String,
    /// Fragment profile the body was accepted under.
    pub fragment: String,
}

/// The verification report returned by the use case and the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub symbol: String,
    /// Source language of the profile that produced the body
    /// (AFV-12). Additive: reports serialized before this field
    /// existed deserialize as Rust, which is the only language
    /// that could have produced them.
    #[serde(default)]
    pub language: LanguageId,
    pub profile: String,
    /// Target triple the machine types were modelled for.
    pub target: String,
    /// Normalized SMT-LIB2 query for `Pre ∧ body ∧ ¬Post`.
    pub formula: String,
    /// Function and parameter spans in the revision.
    pub spans: Vec<SourceSpan>,
    /// SHA-256 (hex) of the function source text.
    pub body_digest: String,
    /// SHA-256 (hex) of the contract texts.
    pub contract_digest: String,
    /// Model assumptions (machine bounds per variable).
    pub assumptions: Vec<String>,
    /// Backend that answered, or that refused (`none`).
    pub backend: String,
    pub coverage: CoverageReport,
    pub logical_state: LogicalState,
    pub confidence_basis: ConfidenceBasis,
    /// Counterexample when `RefutedInModel` (variable → value).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<BTreeMap<String, String>>,
    pub diagnostics: Vec<String>,
    pub replay_state: ReplayState,
    pub admission_state: AdmissionState,
}

/// SHA-256 of `text`, hex encoded. Shared by contract/body digests.
#[must_use]
pub fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

struct ReportBuilder {
    base: VerificationReport,
}

impl ReportBuilder {
    fn finish(
        mut self,
        state: LogicalState,
        basis: ConfidenceBasis,
        witness: Option<BTreeMap<String, String>>,
        diagnostic: Option<String>,
    ) -> VerificationReport {
        self.base.logical_state = state;
        self.base.confidence_basis = basis;
        self.base.witness = witness;
        if let Some(d) = diagnostic {
            self.base.diagnostics.push(d);
        }
        self.base
    }
}

fn from_solver_error(builder: ReportBuilder, error: SolverError) -> VerificationReport {
    match error {
        SolverError::CapabilityMissing(msg) => builder.finish(
            LogicalState::Unsupported,
            ConfidenceBasis::None,
            None,
            Some(format!("solver capability missing: {msg}")),
        ),
        SolverError::Backend(msg) => builder.finish(
            LogicalState::Failed,
            ConfidenceBasis::None,
            None,
            Some(format!("solver backend failure: {msg}")),
        ),
    }
}

/// Check `contract` against `body` through `solver`.
///
/// Query 0 (`bounds ∧ Pre ∧ path`) decides vacuity; query 1
/// (`bounds ∧ Pre ∧ path ∧ ¬Post[out := output]`) decides proof or
/// refutation. Unknown/timeout never becomes success.
///
/// Bodies with modelled raises (AFV-14, Python profile) add two
/// queries before that flow: precondition feasibility alone decides
/// vacuity, then each exceptional path is queried under `Pre`. A
/// reachable modelled exception refutes the contract in total form
/// (`RefutedInModel` with witness): the function raises instead of
/// establishing `Post`. Only when every exceptional path is
/// unreachable under `Pre` does the returning-path proof proceed,
/// and the report then states that exclusion explicitly.
///
/// # Panics
/// Never. Malformed contracts and unmodelled bodies produce a
/// `Failed`/`Unsupported` report instead.
#[must_use]
pub fn check_contract(
    body: &TypedBody,
    contract: &Contract,
    solver: &dyn SmtSolver,
    target: &str,
    timeout_ms: u64,
) -> VerificationReport {
    let symbolic = execute(body);
    let vars = body.variables();
    let var_names: Vec<String> = vars.iter().map(|v| v.name.clone()).collect();

    let post = contract.post.substitute(&|name| {
        if name == "out" {
            Some(symbolic.output.clone())
        } else {
            None
        }
    });
    let neg_post = Expr::Not(Box::new(post.clone()));

    let feasibility_query = build_query(
        &vars,
        &[contract.pre.clone(), symbolic.path_condition.clone()],
    );
    let full_query = build_query(
        &vars,
        &[
            contract.pre.clone(),
            symbolic.path_condition.clone(),
            neg_post,
        ],
    );

    let unknown_vars: Vec<String> = contract
        .pre
        .variables()
        .into_iter()
        .chain(contract.post.variables())
        .filter(|v| v != "out" && !var_names.contains(v))
        .collect();

    let assumptions: Vec<String> = vars.iter().map(bound_assumption).collect();
    let builder = ReportBuilder {
        base: VerificationReport {
            symbol: body.symbol.clone(),
            language: LanguageId::from_profile(&body.profile).unwrap_or_default(),
            profile: body.profile.clone(),
            target: target.to_string(),
            formula: full_query.clone(),
            spans: {
                let mut spans = vec![body.span.clone()];
                spans.extend(vars.iter().map(|v| v.span.clone()));
                spans
            },
            body_digest: body.body_digest.clone(),
            contract_digest: sha256_hex(&format!(
                "{}\n{}\n{}",
                contract.pre_text, contract.post_text, body.profile
            )),
            assumptions,
            backend: solver.name().to_string(),
            coverage: CoverageReport {
                paths: symbolic.path_count,
                variables: var_names.clone(),
                overflow_model: if body.profile == TYPESCRIPT_PROFILE_ID {
                    // AFV-15: a JS/TS `number` is an IEEE-754 double. The
                    // model is exact only inside the safe-integer fragment:
                    // inputs are asserted in [-(2^53-1), 2^53-1] and every
                    // checked operation carries a per-path guard keeping
                    // intermediates in that range, where double arithmetic
                    // is exact. Executions leaving the fragment — rounding
                    // beyond 2^53, fractional results, NaN, Infinity — are
                    // outside the modelled paths, so a proof can never claim
                    // them. `bigint` is exact and unbounded (no guards).
                    // This text is where that subset semantics is declared.
                    "typescript/javascript profile: `number` is modelled only in its \
                     safe-integer exact fragment ([-(2^53-1), 2^53-1], asserted on \
                     inputs and guarded on every intermediate, where IEEE-754 \
                     arithmetic is exact); executions that round beyond 2^53 or \
                     produce fractions, NaN or Infinity are outside the modelled \
                     paths. `bigint` is the exact unbounded integer. Number/bigint \
                     mixing, loose equality and coercions are refused by the \
                     frontend, never modelled"
                        .to_string()
                } else if body.profile == KOTLIN_PROFILE_ID {
                    // Kotlin/JVM Int/Long arithmetic wraps modulo 2^n
                    // silently; the shared IR's checked operations
                    // instead carry per-path overflow-freedom guards,
                    // so the model is exact on the non-overflowing
                    // subset and wrapping executions are outside the
                    // modelled paths. AFV-13 declares this subset
                    // semantics in the profile; it is never silent.
                    "kotlin profile: wrapping Int/Long arithmetic is modelled by the shared checked \
                     operations, which carry per-path overflow-freedom guards; inputs \
                     that wrap on the JVM are outside the modelled paths"
.to_string()
                } else if body.profile == PYTHON_PROFILE_ID {
                    // AFV-14: Python `int` is the exact mathematical
                    // integer. The SMT `Int` sort is unbounded, no
                    // bounds are asserted for it and `+ - *` carry
                    // no overflow guard — this text is where that
                    // semantics is declared, so `int` is never read
                    // as a machine width such as Rust `u32`.
                    "python profile: `int` is the exact mathematical integer (unbounded \
                     Int, no wrap, no machine bounds) and `+ - *` are exact integer \
                     operations; `bool` is modelled as 0/1 and never mixed with `int` \
                     (Python bool-is-int aliasing is outside the profile); modelled \
                     raises are explicit exceptional paths, excluded from the \
                     returning path condition"
                        .to_string()
                } else if body.profile == C_PROFILE_ID {
                    // AFV-16: signed overflow is undefined behaviour
                    // in C. The shared IR's checked operations carry
                    // per-path overflow-freedom/validity guards at
                    // the common type, so UB inputs (and the
                    // declared subset restriction for unsigned wrap
                    // and value-changing conversions) are outside
                    // the modelled paths — never a modelled result.
                    "c profile: checked operations at the common type carry per-path \
                     validity guards; signed overflow is undefined behaviour in C and \
                     is excluded as a validity condition, never modelled as a result; \
                     unsigned wrap and value-changing conversions are outside the \
                     certified subset"
                        .to_string()
                } else if body.profile == GO_PROFILE_ID {
                    // Go integer arithmetic wraps modulo 2^n; the
                    // shared IR's checked operations instead carry
                    // per-path overflow-freedom guards, so the model
                    // is exact on the non-overflowing subset and
                    // wrapping executions are outside the modelled
                    // paths. AFV-12 declares this subset semantics
                    // in the profile; it is never silent.
                    "go profile: wrapping arithmetic is modelled by the shared checked \
                     operations, which carry per-path overflow-freedom guards; inputs \
                     that wrap in native Go are outside the modelled paths"
                        .to_string()
                } else {
                    "checked operations carry per-path \
                     overflow-freedom guards; inputs that \
                     overflow are outside the modelled paths"
                        .to_string()
                },
                fragment: body.profile.clone(),
            },
            logical_state: LogicalState::Open,
            confidence_basis: ConfidenceBasis::None,
            witness: None,
            diagnostics: Vec::new(),
            replay_state: ReplayState::NotReplayed,
            admission_state: AdmissionState::NotAdmitted,
        },
    };

    if !unknown_vars.is_empty() {
        return builder.finish(
            LogicalState::Failed,
            ConfidenceBasis::None,
            None,
            Some(format!(
                "contract mentions unknown variable(s): {}",
                unknown_vars.join(", ")
            )),
        );
    }

    // AFV-14 modelled-raise gate: a reachable exception under
    // `Pre` refutes the contract before any returning-path proof.
    // Bodies without raises skip this block unchanged.
    if !symbolic.exception_paths.is_empty() {
        let pre_query = build_query(&vars, std::slice::from_ref(&contract.pre));
        match solver.check(&pre_query, &var_names, timeout_ms) {
            Ok(SolverOutcome::Unsat) => {
                return builder.finish(
                    LogicalState::Vacuous,
                    ConfidenceBasis::ExhaustiveModel,
                    None,
                    Some("precondition admits no modelled input".to_string()),
                );
            }
            Ok(SolverOutcome::Unknown(reason)) => {
                return builder.finish(
                    LogicalState::Open,
                    ConfidenceBasis::None,
                    None,
                    Some(format!("precondition feasibility undecided: {reason}")),
                );
            }
            Ok(SolverOutcome::Sat(_)) => {}
            Err(error) => return from_solver_error(builder, error),
        }
        for path in &symbolic.exception_paths {
            let raise_query = build_query(&vars, &[contract.pre.clone(), path.condition.clone()]);
            match solver.check(&raise_query, &var_names, timeout_ms) {
                Ok(SolverOutcome::Sat(model)) => {
                    let mut builder = builder;
                    builder.base.formula = raise_query;
                    return builder.finish(
                        LogicalState::RefutedInModel,
                        ConfidenceBasis::SatisfyingModel,
                        Some(model),
                        Some(format!(
                            "modelled exception `{}` is reachable under the \
                             precondition; the function raises instead of \
                             establishing the postcondition",
                            path.exception
                        )),
                    );
                }
                Ok(SolverOutcome::Unsat) => {}
                Ok(SolverOutcome::Unknown(reason)) => {
                    return builder.finish(
                        LogicalState::Open,
                        ConfidenceBasis::None,
                        None,
                        Some(format!(
                            "modelled exception `{}` reachability undecided: {reason}",
                            path.exception
                        )),
                    );
                }
                Err(error) => return from_solver_error(builder, error),
            }
        }
    }

    let feasibility = match solver.check(&feasibility_query, &var_names, timeout_ms) {
        Ok(outcome) => outcome,
        Err(error) => return from_solver_error(builder, error),
    };
    match feasibility {
        SolverOutcome::Unsat => builder.finish(
            LogicalState::Vacuous,
            ConfidenceBasis::ExhaustiveModel,
            None,
            Some("precondition admits no modelled input".to_string()),
        ),
        SolverOutcome::Unknown(reason) => builder.finish(
            LogicalState::Open,
            ConfidenceBasis::None,
            None,
            Some(format!("precondition feasibility undecided: {reason}")),
        ),
        SolverOutcome::Sat(_) => {
            let verdict = match solver.check(&full_query, &var_names, timeout_ms) {
                Ok(outcome) => outcome,
                Err(error) => return from_solver_error(builder, error),
            };
            match verdict {
                SolverOutcome::Unsat => builder.finish(
                    LogicalState::ProvedInModel,
                    ConfidenceBasis::ExhaustiveModel,
                    None,
                    (!symbolic.exception_paths.is_empty()).then(|| {
                        let mut names: Vec<&str> = Vec::new();
                        for path in &symbolic.exception_paths {
                            if !names.contains(&path.exception.as_str()) {
                                names.push(path.exception.as_str());
                            }
                        }
                        format!(
                            "modelled exception(s) {} are unreachable under the \
                             precondition (proved); the proof covers returning paths",
                            names.join(", ")
                        )
                    }),
                ),
                SolverOutcome::Sat(model) => builder.finish(
                    LogicalState::RefutedInModel,
                    ConfidenceBasis::SatisfyingModel,
                    Some(model),
                    None,
                ),
                SolverOutcome::Unknown(reason) => builder.finish(
                    LogicalState::Open,
                    ConfidenceBasis::None,
                    None,
                    Some(format!("contract query undecided: {reason}")),
                ),
            }
        }
    }
}
