//! Bounded model checking over a typed scalar body (AFV-02, CGH-360).
//!
//! AFV-01 decides one execution of a body (`Pre ∧ body ⇒ Post`).
//! This module unwinds a transition function `step(state, inputs…)`:
//! from an initial state and symbolic inputs it builds the trace
//! `x₀ → x₁ → … → xₖ` (path guards per transition, state expressions
//! substituted forward), then asks the SMT port, per obligation:
//!
//! - feasibility of `assumptions ∧ initial ∧ paths`;
//! - the invariant at every trace state `x₀..xₖ`, and an optional
//!   per-transition step property (`out` = next state);
//! - each declared cover at its declared step;
//! - *sufficiency*: whether the invariant is inductive under one
//!   step for every assumption-satisfying input.
//!
//! A clean run to depth `k` is only [`BmcState::Bounded`]. Promotion
//! to [`BmcState::ProvedInModel`] additionally requires the
//! sufficiency queries to be unsatisfiable (and the initial state to
//! satisfy the invariant, which the step-0 assertion already
//! decides); a refuted induction keeps the result `Bounded` with the
//! induction witness published, never a proof.
//!
//! Counterexample witnesses are never trusted from the solver alone:
//! they are replayed concretely through [`super::eval::eval_body`]
//! (the lowered original body, executed by the verifier itself —
//! never the analyzed source). A replay that panics on checked
//! overflow is [`BmcState::Overflow`], a replay that confirms the
//! violation is [`BmcState::RefutedInModel`], and a replay that does
//! not reproduce the solver's claim is [`BmcState::Failed`].
//!
//! States are deliberately separate: contradictory assumptions
//! (`Vacuous`), undecided queries (`Open`), missing capability
//! (`Unsupported`), backend failure (`Failed`), unreachable covers
//! within the bound (`InsufficientBound`, unless already promoted by
//! a proved induction) and overflow never collapse into one another.
//! Every effective query is recorded in [`BmcReport::checks`] with
//! its harness, bound and verdict.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::contract::ContractError;
use super::eval::{EvalError, Value, eval_body};
use super::formula::{bound_assumption, build_query, execute};
use super::outcome::{ConfidenceBasis, sha256_hex};
use super::port::{SmtSolver, SolverError, SolverOutcome};
use super::types::{BinOpKind, Expr, ScalarParam, ScalarType, TypedBody};

/// Maximum supported unwinding depth. The exigible corpus is k=1/k=2;
/// the cap keeps expression substitution (one nesting per step) from
/// exploding, and exceeding it is a `Failed` report, not a hang.
pub const MAX_BOUND: usize = 16;

/// Stable logical states of a bounded check. `Bounded` and
/// `ProvedInModel` are distinct by construction (see module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BmcState {
    /// Induction proved: the invariant holds at every depth, not
    /// only up to the bound.
    ProvedInModel,
    /// No violation up to the bound, but no promotion proof.
    Bounded,
    /// A replayed concrete trace violates the invariant/property.
    RefutedInModel,
    /// Assumptions ∧ initial ∧ trace admit no modelled input.
    Vacuous,
    /// A decisive query was undecided (timeout/unknown).
    Open,
    /// The solver build carries no real backend.
    Unsupported,
    /// Malformed spec, solver backend failure, or a witness that
    /// does not replay.
    Failed,
    /// Witness replay panicked on checked overflow: the failing
    /// execution is an overflow, not an assertion violation.
    Overflow,
    /// Checked to the bound, but a required cover is unreachable
    /// within it (and sufficiency did not promote the result).
    InsufficientBound,
}

impl BmcState {
    /// Stable snake_case name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::ProvedInModel => "proved_in_model",
            Self::Bounded => "bounded",
            Self::RefutedInModel => "refuted_in_model",
            Self::Vacuous => "vacuous",
            Self::Open => "open",
            Self::Unsupported => "unsupported",
            Self::Failed => "failed",
            Self::Overflow => "overflow",
            Self::InsufficientBound => "insufficient_bound",
        }
    }
}

/// Outcome of the sufficiency (induction) probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Sufficiency {
    /// The caller did not ask for promotion evidence.
    NotRequested,
    /// Invariant is inductive under one step: promotion is sound.
    Proved,
    /// A concrete input/state satisfying the invariant steps outside
    /// it: the bound must not be promoted.
    Refuted { witness: BTreeMap<String, String> },
    /// The induction query was undecided.
    Undecided { reason: String },
    /// Sufficiency was not evaluable in this run (earlier verdict).
    NotApplicable { reason: String },
}

/// One declared cover obligation and its bounded verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverStatus {
    Reached,
    Unreachable,
    Undecided,
    NotRun,
}

/// Result of one cover at its declared step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BmcCoverResult {
    pub name: String,
    pub at_step: usize,
    pub status: CoverStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<BTreeMap<String, String>>,
}

/// One effective query (or replay-free obligation) of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BmcCheck {
    /// `feasibility`, `assertion`, `cover`, `sufficiency` or `vacuity_reason`.
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<usize>,
    pub bound: usize,
    /// `sat`, `unsat`, `unknown` or `not_run`.
    pub verdict: String,
    pub detail: String,
}

/// One replayed transition of a witness trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BmcTraceStep {
    pub step: usize,
    pub inputs: BTreeMap<String, i128>,
    pub state_in: i128,
    /// `None` when this transition panicked on overflow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_out: Option<i128>,
}

/// Attributable timing/memory evidence, filled by the application
/// layer (the pure checker never reads a clock or the filesystem).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BmcEvidence {
    pub elapsed_ms: u64,
    /// Peak RSS in KiB when the host exposes it, else `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_peak_kb: Option<u64>,
}

/// What the bounded exploration covered — and its frontier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BmcCoverage {
    pub paths_per_step: usize,
    pub variables: Vec<String>,
    pub bound: usize,
    pub queries: usize,
}

/// The bounded-check report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BmcReport {
    pub symbol: String,
    pub harness: String,
    pub profile: String,
    pub target: String,
    pub backend: String,
    pub body_digest: String,
    pub bound: usize,
    /// Normalized SMT-LIB2 for the deepest assertion query.
    pub formula: String,
    pub assumptions: Vec<String>,
    pub coverage: BmcCoverage,
    pub state: BmcState,
    pub confidence_basis: ConfidenceBasis,
    pub checks: Vec<BmcCheck>,
    pub covers: Vec<BmcCoverResult>,
    pub sufficiency: Sufficiency,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_state: Option<i128>,
    pub trace: Vec<BmcTraceStep>,
    pub diagnostics: Vec<String>,
    pub evidence: BmcEvidence,
}

/// One declared cover: an expression over the state variable and the
/// inputs, evaluated at `at_step` of the trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BmcCoverSpec {
    pub name: String,
    pub expr: Expr,
    pub expr_text: String,
    pub at_step: usize,
}

/// The bounded-check specification over one transition body.
///
/// `state_var` names the body variable carried across steps (e.g.
/// `used` in `step(used, limit)`); every other body variable is a
/// symbolic input, fixed for the whole trace. Expressions mention
/// the original variable names; the checker renames per step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BmcSpec {
    /// Harness identity published in every check row.
    pub harness: String,
    /// Unwinding depth k (1..=[`MAX_BOUND`]).
    pub bound: usize,
    pub state_var: String,
    /// Over the state variable (initial trace state).
    pub initial: Expr,
    pub initial_text: String,
    /// Over the inputs (and optionally the initial state).
    pub assumptions: Expr,
    pub assumptions_text: String,
    /// Over state variable + inputs; asserted at x₀..xₖ.
    pub invariant: Expr,
    pub invariant_text: String,
    /// Optional per-transition property over state variable (`in`),
    /// `out` (next state) and inputs.
    pub step_property: Option<Expr>,
    pub step_property_text: Option<String>,
    pub covers: Vec<BmcCoverSpec>,
    /// Run the induction probe before any promotion to proved.
    pub check_sufficiency: bool,
}

fn tname(state_var: &str, step: usize) -> String {
    format!("{state_var}__{step}")
}

fn and_all(exprs: &[Expr]) -> Expr {
    let mut iter = exprs.iter().cloned();
    let first = iter.next().unwrap_or(Expr::Bool(true));
    iter.fold(first, |acc, e| Expr::bin(BinOpKind::And, acc, e, None))
}

fn rename_state(expr: &Expr, state_var: &str, replacement: Expr) -> Expr {
    expr.substitute(&|name| {
        if name == state_var {
            Some(replacement.clone())
        } else {
            None
        }
    })
}

/// Concrete integer evaluation of a spec expression. `None` means
/// overflow of a machine-width operation or a missing variable —
/// both are replay failures, never a silently assumed value.
fn eval_int(expr: &Expr, env: &BTreeMap<String, i128>) -> Option<i128> {
    match expr {
        Expr::Int(v) => Some(*v),
        Expr::Bool(b) => Some(i128::from(*b)),
        Expr::Var(name) => env.get(name).copied(),
        Expr::Not(inner) => eval_bool(inner, env).map(|b| i128::from(!b)),
        // Spec expressions are mathematical (no machine width), so
        // negation is unbounded here; machine-width overflow of the
        // body itself is caught by `eval_body` during replay.
        Expr::Neg(inner) => eval_int(inner, env)?.checked_neg(),
        Expr::If { cond, then, else_ } => {
            if eval_bool(cond, env)? {
                eval_int(then, env)
            } else {
                eval_int(else_, env)
            }
        }
        Expr::BinOp {
            op,
            lhs,
            rhs,
            width,
        } => {
            let l = eval_int(lhs, env)?;
            let r = eval_int(rhs, env)?;
            let raw: Option<i128> = match op {
                BinOpKind::Add => l.checked_add(r),
                BinOpKind::Sub => l.checked_sub(r),
                BinOpKind::Mul => l.checked_mul(r),
                BinOpKind::SatAdd => l.checked_add(r),
                BinOpKind::SatSub => l.checked_sub(r),
                BinOpKind::Eq => Some(i128::from(l == r)),
                BinOpKind::Ne => Some(i128::from(l != r)),
                BinOpKind::Lt => Some(i128::from(l < r)),
                BinOpKind::Le => Some(i128::from(l <= r)),
                BinOpKind::Gt => Some(i128::from(l > r)),
                BinOpKind::Ge => Some(i128::from(l >= r)),
                BinOpKind::And => Some(i128::from(l != 0 && r != 0)),
                BinOpKind::Or => Some(i128::from(l != 0 || r != 0)),
            };
            let v = raw?;
            match op {
                BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul => match width {
                    Some(ty) => {
                        let (min, max) = ty.range();
                        (v >= min && v <= max).then_some(v)
                    }
                    None => Some(v),
                },
                BinOpKind::SatAdd | BinOpKind::SatSub => match width {
                    Some(ty) => {
                        let (min, max) = ty.range();
                        Some(v.clamp(min, max))
                    }
                    None => Some(v),
                },
                _ => Some(v),
            }
        }
    }
}

fn eval_bool(expr: &Expr, env: &BTreeMap<String, i128>) -> Option<bool> {
    match expr {
        Expr::Bool(b) => Some(*b),
        Expr::BinOp {
            op: BinOpKind::And,
            lhs,
            rhs,
            ..
        } => Some(eval_bool(lhs, env)? && eval_bool(rhs, env)?),
        Expr::BinOp {
            op: BinOpKind::Or,
            lhs,
            rhs,
            ..
        } => Some(eval_bool(lhs, env)? || eval_bool(rhs, env)?),
        Expr::Not(inner) => eval_bool(inner, env).map(|b| !b),
        Expr::If { cond, then, else_ } => {
            if eval_bool(cond, env)? {
                eval_bool(then, env)
            } else {
                eval_bool(else_, env)
            }
        }
        _ => eval_int(expr, env).map(|v| v != 0),
    }
}

fn parse_model_value(text: &str) -> Option<i128> {
    let t = text.trim();
    if let Some(inner) = t.strip_prefix("(- ").and_then(|s| s.strip_suffix(')')) {
        inner.trim().parse::<i128>().ok().map(|v| -v)
    } else {
        t.parse::<i128>().ok()
    }
}

enum Query {
    Sat(BTreeMap<String, String>),
    Unsat,
    Unknown(String),
    CapabilityMissing(String),
    Backend(String),
}

fn run_query(
    solver: &dyn SmtSolver,
    vars: &[ScalarParam],
    assertions: &[Expr],
    timeout_ms: u64,
) -> Query {
    let names: Vec<String> = vars.iter().map(|v| v.name.clone()).collect();
    match solver.check(&build_query(vars, assertions), &names, timeout_ms) {
        Ok(SolverOutcome::Sat(model)) => Query::Sat(model),
        Ok(SolverOutcome::Unsat) => Query::Unsat,
        Ok(SolverOutcome::Unknown(reason)) => Query::Unknown(reason),
        Err(SolverError::CapabilityMissing(msg)) => Query::CapabilityMissing(msg),
        Err(SolverError::Backend(msg)) => Query::Backend(msg),
    }
}

struct Replay {
    initial_state: Option<i128>,
    inputs: BTreeMap<String, i128>,
    trace: Vec<BmcTraceStep>,
    kind: ReplayKind,
}

enum ReplayKind {
    /// Trace reached the target step; caller checks the violation.
    Reached,
    Overflow {
        operation: String,
        width: String,
    },
    /// Model lacks a needed value or the body cannot be evaluated.
    Failed {
        reason: String,
    },
}

/// Concretely replay a solver witness through the lowered body.
/// This is the authorized execution of the original implementation
/// (as lowered by AFV-01) that validates every refutation.
fn replay(
    body: &TypedBody,
    spec: &BmcSpec,
    state_ty: &ScalarType,
    inputs_spec: &[ScalarParam],
    model: &BTreeMap<String, String>,
    upto_step: usize,
) -> Replay {
    let mut inputs: BTreeMap<String, i128> = BTreeMap::new();
    for param in inputs_spec {
        match model.get(&param.name).and_then(|v| parse_model_value(v)) {
            Some(v) => {
                inputs.insert(param.name.clone(), v);
            }
            None => {
                return Replay {
                    initial_state: None,
                    inputs,
                    trace: Vec::new(),
                    kind: ReplayKind::Failed {
                        reason: format!("solver model has no value for input `{}`", param.name),
                    },
                };
            }
        }
    }
    let start_name = tname(&spec.state_var, 0);
    let Some(mut cur) = model.get(&start_name).and_then(|v| parse_model_value(v)) else {
        return Replay {
            initial_state: None,
            inputs,
            trace: Vec::new(),
            kind: ReplayKind::Failed {
                reason: format!("solver model has no value for initial state `{start_name}`"),
            },
        };
    };
    let initial_state = cur;
    let mut trace = Vec::new();
    for step in 1..=upto_step {
        let mut env: BTreeMap<String, Value> = inputs
            .iter()
            .map(|(k, v)| {
                let ty = inputs_spec
                    .iter()
                    .find(|p| &p.name == k)
                    .map(|p| p.ty.clone())
                    .unwrap_or(ScalarType::I32);
                (k.clone(), Value::Int(*v, ty))
            })
            .collect();
        env.insert(spec.state_var.clone(), Value::Int(cur, state_ty.clone()));
        match eval_body(body, &env) {
            Ok(out) => {
                let next = out.as_int();
                trace.push(BmcTraceStep {
                    step,
                    inputs: inputs.clone(),
                    state_in: cur,
                    state_out: Some(next),
                });
                cur = next;
            }
            Err(EvalError::PanicOverflow { operation, width }) => {
                trace.push(BmcTraceStep {
                    step,
                    inputs: inputs.clone(),
                    state_in: cur,
                    state_out: None,
                });
                return Replay {
                    initial_state: Some(initial_state),
                    inputs,
                    trace,
                    kind: ReplayKind::Overflow { operation, width },
                };
            }
            Err(error) => {
                return Replay {
                    initial_state: Some(initial_state),
                    inputs,
                    trace,
                    kind: ReplayKind::Failed {
                        reason: format!("witness replay failed at step {step}: {error}"),
                    },
                };
            }
        }
    }
    Replay {
        initial_state: Some(initial_state),
        inputs,
        trace,
        kind: ReplayKind::Reached,
    }
}

fn concrete_env(
    spec: &BmcSpec,
    inputs: &BTreeMap<String, i128>,
    state_value: i128,
    out_value: Option<i128>,
) -> BTreeMap<String, i128> {
    let mut env = inputs.clone();
    env.insert(spec.state_var.clone(), state_value);
    if let Some(out) = out_value {
        env.insert("out".to_string(), out);
    }
    env
}

/// Run the bounded check of `body` under `spec` through `solver`.
///
/// Query order is fixed: feasibility, invariant/step-property per
/// step, covers, sufficiency. The first decisive non-`Unsat`
/// assertion stops the run (its witness is replayed before any
/// state is published).
///
/// # Panics
/// Never. Malformed specs, solver failures and undecided queries
/// become report states.
#[must_use]
pub fn check_bmc(
    body: &TypedBody,
    spec: &BmcSpec,
    solver: &dyn SmtSolver,
    target: &str,
    timeout_ms: u64,
) -> BmcReport {
    let variables = body.variables();
    let var_names: Vec<String> = variables.iter().map(|v| v.name.clone()).collect();
    let covers_not_run: Vec<BmcCoverResult> = spec
        .covers
        .iter()
        .map(|c| BmcCoverResult {
            name: c.name.clone(),
            at_step: c.at_step,
            status: CoverStatus::NotRun,
            witness: None,
        })
        .collect();
    let mut report = BmcReport {
        symbol: body.symbol.clone(),
        harness: spec.harness.clone(),
        profile: body.profile.clone(),
        target: target.to_string(),
        backend: solver.name().to_string(),
        body_digest: body.body_digest.clone(),
        bound: spec.bound,
        formula: String::new(),
        assumptions: variables.iter().map(bound_assumption).collect(),
        coverage: BmcCoverage {
            paths_per_step: 0,
            variables: var_names.clone(),
            bound: spec.bound,
            queries: 0,
        },
        state: BmcState::Failed,
        confidence_basis: ConfidenceBasis::None,
        checks: Vec::new(),
        covers: covers_not_run,
        sufficiency: Sufficiency::NotApplicable {
            reason: "check did not reach the sufficiency probe".to_string(),
        },
        witness: None,
        initial_state: None,
        trace: Vec::new(),
        diagnostics: Vec::new(),
        evidence: BmcEvidence::default(),
    };
    let finish = |report: &mut BmcReport,
                  state: BmcState,
                  basis: ConfidenceBasis,
                  diagnostic: Option<String>|
     -> BmcReport {
        report.state = state;
        report.confidence_basis = basis;
        if let Some(d) = diagnostic {
            report.diagnostics.push(d);
        }
        report.coverage.queries = report
            .checks
            .iter()
            .filter(|c| c.verdict != "not_run")
            .count();
        report.clone()
    };
    macro_rules! record {
        ($kind:expr, $name:expr, $step:expr, $verdict:expr, $detail:expr) => {
            report.checks.push(BmcCheck {
                kind: $kind.to_string(),
                name: $name.to_string(),
                step: $step,
                bound: spec.bound,
                verdict: $verdict.to_string(),
                detail: $detail.to_string(),
            })
        };
    }

    // ----- spec validation (Failed, never a guessed interpretation) -----
    let state_param = variables.iter().find(|v| v.name == spec.state_var);
    let mut validation: Option<String> = None;
    if spec.bound == 0 || spec.bound > MAX_BOUND {
        validation = Some(format!(
            "bound {} outside supported unwinding range 1..={MAX_BOUND}",
            spec.bound
        ));
    } else if state_param.is_none() {
        validation = Some(format!(
            "state variable `{}` is not a variable of `{}` (variables: {})",
            spec.state_var,
            body.symbol,
            var_names.join(", ")
        ));
    } else if let Some(cover) = spec.covers.iter().find(|c| c.at_step > spec.bound) {
        validation = Some(format!(
            "cover `{}` is declared at step {} beyond bound {}",
            cover.name, cover.at_step, spec.bound
        ));
    } else {
        let allowed: BTreeSet<String> = var_names.iter().cloned().collect();
        let mut unknown: Vec<String> = Vec::new();
        let mut scan = |expr: &Expr, allow_out: bool| {
            for v in expr.variables() {
                if !(allowed.contains(&v) || unknown.contains(&v) || allow_out && v == "out") {
                    unknown.push(v);
                }
            }
        };
        scan(&spec.initial, false);
        scan(&spec.assumptions, false);
        scan(&spec.invariant, false);
        if let Some(prop) = &spec.step_property {
            scan(prop, true);
        }
        for cover in &spec.covers {
            scan(&cover.expr, false);
        }
        if !unknown.is_empty() {
            validation = Some(format!(
                "spec mentions unknown variable(s): {}",
                unknown.join(", ")
            ));
        }
    }
    let Some(state_param) = state_param.cloned() else {
        record!(
            "validation",
            "state_var",
            None,
            "not_run",
            "no state variable"
        );
        return finish(
            &mut report,
            BmcState::Failed,
            ConfidenceBasis::None,
            validation,
        );
    };
    if let Some(reason) = validation {
        record!("validation", "spec", None, "not_run", reason.clone());
        return finish(
            &mut report,
            BmcState::Failed,
            ConfidenceBasis::None,
            Some(reason),
        );
    }
    let state_ty = state_param.ty.clone();
    let inputs_spec: Vec<ScalarParam> = variables
        .iter()
        .filter(|v| v.name != spec.state_var)
        .cloned()
        .collect();

    // ----- trace construction -----
    let sym = execute(body);
    report.coverage.paths_per_step = sym.path_count;
    report
        .assumptions
        .push(format!("initial: {}", spec.initial_text));
    report
        .assumptions
        .push(format!("assumptions: {}", spec.assumptions_text));
    report
        .assumptions
        .push(format!("invariant: {}", spec.invariant_text));
    if let Some(text) = &spec.step_property_text {
        report.assumptions.push(format!("step property: {text}"));
    }
    let mut state_exprs: Vec<Expr> = vec![Expr::Var(tname(&spec.state_var, 0))];
    for step in 1..=spec.bound {
        let prev = state_exprs[step - 1].clone();
        state_exprs.push(rename_state(&sym.output, &spec.state_var, prev));
    }
    let at_state = |spec_expr: &Expr, step: usize| -> Expr {
        rename_state(spec_expr, &spec.state_var, state_exprs[step].clone())
    };
    let mut smt_vars: Vec<ScalarParam> = inputs_spec.clone();
    for step in 0..=spec.bound {
        smt_vars.push(ScalarParam {
            name: tname(&spec.state_var, step),
            ty: state_ty.clone(),
            span: state_param.span.clone(),
        });
    }
    let assumptions0 = rename_state(
        &spec.assumptions,
        &spec.state_var,
        Expr::Var(tname(&spec.state_var, 0)),
    );
    let initial0 = rename_state(
        &spec.initial,
        &spec.state_var,
        Expr::Var(tname(&spec.state_var, 0)),
    );
    let mut base: Vec<Expr> = vec![assumptions0.clone(), initial0.clone()];
    for step in 1..=spec.bound {
        base.push(rename_state(
            &sym.path_condition,
            &spec.state_var,
            state_exprs[step - 1].clone(),
        ));
    }
    let deepest = at_state(&spec.invariant, spec.bound);
    report.formula = build_query(&smt_vars, &[and_all(&base), Expr::Not(Box::new(deepest))]);
    let base_no_paths: Vec<Expr> = vec![assumptions0, initial0];

    // ----- feasibility: empty domain is Vacuous, with its own reason -----
    match run_query(solver, &smt_vars, &base, timeout_ms) {
        Query::CapabilityMissing(msg) => {
            record!("feasibility", "trace", None, "not_run", msg.clone());
            return finish(
                &mut report,
                BmcState::Unsupported,
                ConfidenceBasis::None,
                Some(format!("solver capability missing: {msg}")),
            );
        }
        Query::Backend(msg) => {
            record!("feasibility", "trace", None, "not_run", msg.clone());
            return finish(
                &mut report,
                BmcState::Failed,
                ConfidenceBasis::None,
                Some(format!("solver backend failure: {msg}")),
            );
        }
        Query::Unknown(reason) => {
            record!("feasibility", "trace", None, "unknown", reason.clone());
            return finish(
                &mut report,
                BmcState::Open,
                ConfidenceBasis::None,
                Some(format!("trace feasibility undecided: {reason}")),
            );
        }
        Query::Unsat => {
            record!("feasibility", "trace", None, "unsat", "no modelled trace");
            // Split the reason: assumptions+initial alone vs. with paths.
            let detail = match run_query(solver, &smt_vars, &base_no_paths, timeout_ms) {
                Query::Unsat => {
                    record!(
                        "vacuity_reason",
                        "assumptions_initial",
                        None,
                        "unsat",
                        "empty"
                    );
                    "contradictory assumptions or initial state: no input satisfies \
                     assumptions ∧ initial"
                }
                Query::Sat(_) => {
                    record!(
                        "vacuity_reason",
                        "assumptions_initial",
                        None,
                        "sat",
                        "feasible"
                    );
                    "trace infeasible: every transition path is excluded within the \
                     bound (branch conditions or checked-overflow guards)"
                }
                _ => {
                    record!(
                        "vacuity_reason",
                        "assumptions_initial",
                        None,
                        "unknown",
                        "undecided"
                    );
                    "no modelled trace; whether assumptions alone are feasible is undecided"
                }
            };
            return finish(
                &mut report,
                BmcState::Vacuous,
                ConfidenceBasis::ExhaustiveModel,
                Some(detail.to_string()),
            );
        }
        Query::Sat(_) => {
            record!("feasibility", "trace", None, "sat", "modelled trace exists");
        }
    }

    // ----- assertions per step; first Sat witness is replayed -----
    enum Refutation {
        Invariant { step: usize },
        StepProperty { step: usize },
    }
    let mut refutation: Option<(Refutation, BTreeMap<String, String>)> = None;
    'assertions: for step in 0..=spec.bound {
        let inv = at_state(&spec.invariant, step);
        let mut queries: Vec<(String, Expr, bool)> =
            vec![(format!("invariant@{step}"), Expr::Not(Box::new(inv)), false)];
        if step >= 1
            && let Some(prop) = &spec.step_property
        {
            let prop_at = prop.substitute(&|name| {
                if name == spec.state_var {
                    Some(state_exprs[step - 1].clone())
                } else if name == "out" {
                    Some(state_exprs[step].clone())
                } else {
                    None
                }
            });
            queries.push((
                format!("step_property@{step}"),
                Expr::Not(Box::new(prop_at)),
                true,
            ));
        }
        for (qname, negated, is_property) in queries {
            let mut assertions = base.clone();
            assertions.push(negated);
            match run_query(solver, &smt_vars, &assertions, timeout_ms) {
                Query::Unsat => {
                    record!(
                        "assertion",
                        qname,
                        Some(step),
                        "unsat",
                        "holds within bound"
                    );
                }
                Query::Sat(model) => {
                    record!(
                        "assertion",
                        qname.clone(),
                        Some(step),
                        "sat",
                        "witness found"
                    );
                    refutation = Some((
                        if is_property {
                            Refutation::StepProperty { step }
                        } else {
                            Refutation::Invariant { step }
                        },
                        model,
                    ));
                    break 'assertions;
                }
                Query::Unknown(reason) => {
                    record!("assertion", qname, Some(step), "unknown", reason.clone());
                    return finish(
                        &mut report,
                        BmcState::Open,
                        ConfidenceBasis::None,
                        Some(format!("assertion at step {step} undecided: {reason}")),
                    );
                }
                Query::CapabilityMissing(msg) => {
                    record!("assertion", qname, Some(step), "not_run", msg.clone());
                    return finish(
                        &mut report,
                        BmcState::Unsupported,
                        ConfidenceBasis::None,
                        Some(format!("solver capability missing: {msg}")),
                    );
                }
                Query::Backend(msg) => {
                    record!("assertion", qname, Some(step), "not_run", msg.clone());
                    return finish(
                        &mut report,
                        BmcState::Failed,
                        ConfidenceBasis::None,
                        Some(format!("solver backend failure: {msg}")),
                    );
                }
            }
        }
    }

    if let Some((kind, model)) = refutation {
        let (step, is_property) = match kind {
            Refutation::Invariant { step } => (step, false),
            Refutation::StepProperty { step } => (step, true),
        };
        let rep = replay(body, spec, &state_ty, &inputs_spec, &model, step);
        report.witness = Some(model);
        report.initial_state = rep.initial_state;
        report.trace = rep.trace.clone();
        report.sufficiency = Sufficiency::NotApplicable {
            reason: "run refuted before the sufficiency probe".to_string(),
        };
        return match rep.kind {
            ReplayKind::Overflow { operation, width } => {
                record!(
                    "replay",
                    format!("trace@{step}"),
                    Some(step),
                    "sat",
                    "overflow"
                );
                finish(
                    &mut report,
                    BmcState::Overflow,
                    ConfidenceBasis::SatisfyingModel,
                    Some(format!(
                        "witness replay panicked: checked `{operation}` overflowed {width} \
                         at step {step}; the counterexample is an overflow, not an \
                         assertion violation"
                    )),
                )
            }
            ReplayKind::Failed { reason } => {
                record!(
                    "replay",
                    format!("trace@{step}"),
                    Some(step),
                    "not_run",
                    reason.clone()
                );
                finish(
                    &mut report,
                    BmcState::Failed,
                    ConfidenceBasis::None,
                    Some(format!(
                        "solver witness could not be replayed, so no refutation is \
                         published: {reason}"
                    )),
                )
            }
            ReplayKind::Reached => {
                let (confirmed, what) = if is_property {
                    let last = rep.trace.last();
                    let ok = last.is_some_and(|t| {
                        let env = concrete_env(spec, &t.inputs, t.state_in, t.state_out);
                        spec.step_property
                            .as_ref()
                            .is_some_and(|p| eval_bool(p, &env) == Some(false))
                    });
                    (ok, format!("step property violated at transition {step}"))
                } else if step == 0 {
                    let init = rep.initial_state.unwrap_or(0);
                    let env = concrete_env(spec, &rep.inputs, init, None);
                    (
                        eval_bool(&spec.invariant, &env) == Some(false),
                        "invariant violated at the initial state".to_string(),
                    )
                } else {
                    let last = rep.trace.last();
                    let ok = last.is_some_and(|t| {
                        let env = concrete_env(spec, &t.inputs, t.state_out.unwrap_or(0), None);
                        eval_bool(&spec.invariant, &env) == Some(false)
                    });
                    (ok, format!("invariant violated at step {step}"))
                };
                if confirmed {
                    record!(
                        "replay",
                        format!("trace@{step}"),
                        Some(step),
                        "sat",
                        "reproduced"
                    );
                    finish(
                        &mut report,
                        BmcState::RefutedInModel,
                        ConfidenceBasis::SatisfyingModel,
                        Some(format!("{what}; trace reproduced by concrete replay")),
                    )
                } else {
                    record!(
                        "replay",
                        format!("trace@{step}"),
                        Some(step),
                        "not_run",
                        "mismatch"
                    );
                    finish(
                        &mut report,
                        BmcState::Failed,
                        ConfidenceBasis::None,
                        Some(
                            "solver witness did not reproduce under concrete replay; \
                             no refutation is published"
                                .to_string(),
                        ),
                    )
                }
            }
        };
    }

    // ----- covers at their declared steps -----
    let mut any_unreachable = false;
    for (idx, cover) in spec.covers.iter().enumerate() {
        let mut assertions = base.clone();
        assertions.push(at_state(&cover.expr, cover.at_step));
        match run_query(solver, &smt_vars, &assertions, timeout_ms) {
            Query::Sat(model) => {
                record!(
                    "cover",
                    cover.name.clone(),
                    Some(cover.at_step),
                    "sat",
                    "reached within bound"
                );
                let witness: BTreeMap<String, String> = model
                    .into_iter()
                    .filter(|(k, _)| inputs_spec.iter().any(|p| &p.name == k))
                    .collect();
                report.covers[idx] = BmcCoverResult {
                    name: cover.name.clone(),
                    at_step: cover.at_step,
                    status: CoverStatus::Reached,
                    witness: Some(witness),
                };
            }
            Query::Unsat => {
                record!(
                    "cover",
                    cover.name.clone(),
                    Some(cover.at_step),
                    "unsat",
                    "unreachable within bound"
                );
                any_unreachable = true;
                report.covers[idx].status = CoverStatus::Unreachable;
            }
            Query::Unknown(reason) => {
                record!(
                    "cover",
                    cover.name.clone(),
                    Some(cover.at_step),
                    "unknown",
                    reason.clone()
                );
                report.covers[idx].status = CoverStatus::Undecided;
                return finish(
                    &mut report,
                    BmcState::Open,
                    ConfidenceBasis::None,
                    Some(format!("cover `{}` undecided: {reason}", cover.name)),
                );
            }
            Query::CapabilityMissing(msg) => {
                record!(
                    "cover",
                    cover.name.clone(),
                    Some(cover.at_step),
                    "not_run",
                    msg.clone()
                );
                return finish(
                    &mut report,
                    BmcState::Unsupported,
                    ConfidenceBasis::None,
                    Some(format!("solver capability missing: {msg}")),
                );
            }
            Query::Backend(msg) => {
                record!(
                    "cover",
                    cover.name.clone(),
                    Some(cover.at_step),
                    "not_run",
                    msg.clone()
                );
                return finish(
                    &mut report,
                    BmcState::Failed,
                    ConfidenceBasis::None,
                    Some(format!("solver backend failure: {msg}")),
                );
            }
        }
    }

    // ----- sufficiency: induction before any promotion -----
    if spec.check_sufficiency {
        let s0 = Expr::Var(tname(&spec.state_var, 0));
        let mut ind_vars: Vec<ScalarParam> = inputs_spec.clone();
        ind_vars.push(ScalarParam {
            name: tname(&spec.state_var, 0),
            ty: state_ty.clone(),
            span: state_param.span.clone(),
        });
        let ind_base: Vec<Expr> = vec![
            rename_state(&spec.assumptions, &spec.state_var, s0.clone()),
            rename_state(&spec.invariant, &spec.state_var, s0.clone()),
            rename_state(&sym.path_condition, &spec.state_var, s0.clone()),
        ];
        let out1 = state_exprs[1].clone();
        let mut probes: Vec<(String, Expr)> = vec![(
            "induction_invariant".to_string(),
            Expr::Not(Box::new(rename_state(
                &spec.invariant,
                &spec.state_var,
                out1.clone(),
            ))),
        )];
        if let Some(prop) = &spec.step_property {
            let prop_at = prop.substitute(&|name| {
                if name == spec.state_var {
                    Some(s0.clone())
                } else if name == "out" {
                    Some(out1.clone())
                } else {
                    None
                }
            });
            probes.push((
                "induction_step_property".to_string(),
                Expr::Not(Box::new(prop_at)),
            ));
        }
        let mut sufficiency = Sufficiency::Proved;
        for (pname, negated) in probes {
            let mut assertions = ind_base.clone();
            assertions.push(negated);
            match run_query(solver, &ind_vars, &assertions, timeout_ms) {
                Query::Unsat => {
                    record!("sufficiency", pname, None, "unsat", "inductive");
                }
                Query::Sat(model) => {
                    record!(
                        "sufficiency",
                        pname.clone(),
                        None,
                        "sat",
                        "induction refuted"
                    );
                    sufficiency = Sufficiency::Refuted { witness: model };
                }
                Query::Unknown(reason) => {
                    record!("sufficiency", pname, None, "unknown", reason.clone());
                    sufficiency = Sufficiency::Undecided { reason };
                }
                Query::CapabilityMissing(msg) => {
                    record!("sufficiency", pname, None, "not_run", msg.clone());
                    return finish(
                        &mut report,
                        BmcState::Unsupported,
                        ConfidenceBasis::None,
                        Some(format!("solver capability missing: {msg}")),
                    );
                }
                Query::Backend(msg) => {
                    record!("sufficiency", pname, None, "not_run", msg.clone());
                    return finish(
                        &mut report,
                        BmcState::Failed,
                        ConfidenceBasis::None,
                        Some(format!("solver backend failure: {msg}")),
                    );
                }
            }
            if sufficiency != Sufficiency::Proved {
                break;
            }
        }
        report.sufficiency = sufficiency;
    } else {
        report.sufficiency = Sufficiency::NotRequested;
        record!("sufficiency", "induction", None, "not_run", "not requested");
    }

    // ----- final state: promotion only through a proved induction -----
    if report.sufficiency == Sufficiency::Proved {
        let note = if any_unreachable {
            Some(
                "induction proved, so the invariant holds at every depth; a declared \
                 cover is still unreachable within this bound (evidence gap, not a \
                 property gap)"
                    .to_string(),
            )
        } else {
            Some("invariant holds up to the bound and is inductive: promoted to proved".to_string())
        };
        finish(
            &mut report,
            BmcState::ProvedInModel,
            ConfidenceBasis::ExhaustiveModel,
            note,
        )
    } else if any_unreachable {
        finish(
            &mut report,
            BmcState::InsufficientBound,
            ConfidenceBasis::ExhaustiveModel,
            Some(format!(
                "no violation up to k={} but a required cover is unreachable within \
                 the bound; deepen the bound or fix the cover",
                spec.bound
            )),
        )
    } else {
        let note = match &report.sufficiency {
            Sufficiency::Refuted { witness } => format!(
                "no violation up to k={} and induction is refuted (witness {witness:?}); \
                 the bounded result must not be promoted",
                spec.bound
            ),
            Sufficiency::Undecided { reason } => format!(
                "no violation up to k={} but induction is undecided ({reason}); \
                 the bounded result must not be promoted",
                spec.bound
            ),
            _ => format!(
                "no violation up to k={}; without a proved induction the result \
                 stays bounded",
                spec.bound
            ),
        };
        finish(
            &mut report,
            BmcState::Bounded,
            ConfidenceBasis::ExhaustiveModel,
            Some(note),
        )
    }
}

/// Parse a spec expression text. Thin re-export of the AFV-01 parser
/// so application/CLI layers build [`BmcSpec`]s through one door.
pub fn parse_bmc_expr(text: &str) -> Result<Expr, ContractError> {
    super::contract::parse_expr(text)
}

/// SHA-256 of a spec's texts, for evidence attribution.
#[must_use]
pub fn spec_digest(spec: &BmcSpec) -> String {
    let covers: Vec<String> = spec
        .covers
        .iter()
        .map(|c| format!("{}@{}={}", c.name, c.at_step, c.expr_text))
        .collect();
    sha256_hex(&format!(
        "{}\n{}\n{}\n{}\n{:?}\n{}",
        spec.harness,
        spec.initial_text,
        spec.assumptions_text,
        spec.invariant_text,
        spec.step_property_text,
        covers.join("\n")
    ))
}
