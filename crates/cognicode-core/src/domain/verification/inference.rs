//! Selective refinement inference (AFV-09, CGH-367) — pure domain.
//!
//! Given a scalar (or modelled-call) goal that the AFV-01/AFV-03
//! engine cannot close as stated, this module generates a bounded
//! set of candidate predicates — intervals, comparisons between
//! variables, affine relations, facts about `out`, and instantiated
//! callee preconditions at call sites — and classifies each one
//! through the same SMT port the checker uses:
//!
//! - **proven fact**: `Pre ∧ body ⇒ candidate` is unsatisfiable in
//!   its negation, in the model. Only these may be published as
//!   facts.
//! - **candidate**: compatible with the precondition, not implied
//!   by it. It stays a proposal.
//! - **admitted hypothesis**: a candidate the closing search had to
//!   assume to prove the goal. Admission is explicit, per candidate,
//!   with its identity published; it never upgrades the candidate
//!   to a fact, and the goal stays *closed under assumptions*, not
//!   proved outright.
//! - **discarded**: incompatible with the precondition (input
//!   scope) or with the body under the precondition (output
//!   scope), or refuted for output facts. Kept in the report with
//!   the reason, never silently dropped.
//! - **open**: the solver could not decide (timeout/unknown) or
//!   the backend failed. The candidate keeps that state; nothing
//!   downstream may treat it as proved or discarded.
//! - **out of fragment**: a caller-supplied predicate outside the
//!   linear inference fragment. Preserved with its reason.
//!
//! Three guardrails are structural, not conventional:
//!
//! 1. The goal postcondition is fixed input. The closing search
//!    only ever strengthens the precondition side; no code path
//!    weakens `post`, and output-scope candidates are never
//!    admitted as hypotheses, so a goal cannot be closed by
//!    assuming facts about its own return value.
//! 2. An empty precondition domain is `VacuousPre`: inference
//!    proves nothing there and closes nothing.
//! 3. There is no role that turns a candidate into binding
//!    project intent. Roles are exactly `candidate`,
//!    `proven_fact` and `admitted_hypothesis`; promotion under a
//!    consumer's own rules (declared contracts, Guard admission)
//!    is that consumer's decision, mirroring
//!    `application::context_pack::formal`'s consultive-only
//!    disposition for inferred material.
//!
//! The search is deliberately selective and incomplete by design:
//! candidates are capped (`InferenceOptions::max_candidates`),
//! singles are tried first, then a greedy maximal compatible set
//! pruned of redundancies. Failure to close is reported as an open
//! goal with the refuting witness and the facts that do hold, via
//! [`explain_goal`].

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::contract::Contract;
use super::formula::{build_query, execute};
use super::modular::{
    CallApplication, ContractDeclaration, LookupError, SummaryRegistry, and_exprs, bound_names,
    instantiate, not_expr, or_exprs,
};
use super::outcome::{LogicalState, sha256_hex};
use super::port::{SmtSolver, SolverError, SolverOutcome};
use super::types::{BinOpKind, Expr, ScalarParam, Stmt, TypedBody};

/// Epistemic role of one refinement candidate. There is deliberately
/// no fourth role that would make an inferred predicate binding
/// project intent by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefinementRole {
    /// A proposal: compatible with the precondition, not proved.
    Candidate,
    /// Proved in the model under the precondition (and body, for
    /// output facts).
    ProvenFact,
    /// Assumed to close the goal. Published as an assumption with
    /// its identity; never a fact.
    AdmittedHypothesis,
}

impl RefinementRole {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::ProvenFact => "proven_fact",
            Self::AdmittedHypothesis => "admitted_hypothesis",
        }
    }
}

/// What a candidate is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateScope {
    /// Over caller/body input variables; usable as an admitted
    /// hypothesis.
    Input,
    /// Over `out`; classifiable as fact or discarded, never
    /// admitted as a hypothesis for its own goal.
    Output,
    /// An instantiated callee precondition at a call site; usable
    /// as an admitted hypothesis over caller variables.
    Call,
}

/// Shape of a candidate predicate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateKind {
    /// `x >= c`, `x <= c` and strict witness-boundary variants.
    Interval,
    /// `a < b`, `a <= b`, `a == b` between two variables.
    Comparison,
    /// Affine relations such as `a + 1 == b` or `out == x - 1`.
    Affine,
    /// One atom of an instantiated callee precondition.
    CalleePrecondition,
    /// Supplied by the caller through `extra_candidates`.
    Supplied,
}

/// Classification outcome for one candidate in one report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateClass {
    /// Proved in the model; role `proven_fact`.
    Proven,
    /// Used by the closing search; role `admitted_hypothesis`.
    Admitted,
    /// Compatible, not proved, not used; role `candidate`.
    Candidate,
    /// Contradicts the precondition (input/call) or the body
    /// under the precondition (output).
    DiscardedIncompatible,
    /// Output candidate refuted under precondition + body.
    DiscardedNotProved,
    /// Solver could not decide, backend failed, or the goal
    /// domain is empty so nothing was proved.
    Open,
    /// Outside the linear inference fragment.
    OutOfFragment,
}

/// One classified candidate predicate, as published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefinementCandidate {
    /// Stable identity: `cand-<digest>` over scope + predicate
    /// text. Context packs and Guard observe this identity; they
    /// do not re-run inference to recover it.
    pub id: String,
    pub text: String,
    pub kind: CandidateKind,
    pub scope: CandidateScope,
    pub role: RefinementRole,
    pub class: CandidateClass,
    pub reason: String,
}

/// The obligation a report refers to. Its digest covers the goal
/// texts and the body digest, so a weakened or altered goal is a
/// different goal identity — inference can never quietly swap it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofGoal {
    pub id: String,
    pub symbol: String,
    pub pre_text: String,
    pub post_text: String,
    pub body_digest: String,
    /// Fragment profile of the body under inference (AFV-13:
    /// published from the body, not assumed Rust). Additive:
    /// goals serialized before this field existed deserialize
    /// as the Rust profile, the only one then published.
    #[serde(default = "default_goal_profile")]
    pub profile: String,
}

fn default_goal_profile() -> String {
    super::types::PROFILE_ID.to_string()
}

/// How the goal stands after inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalDisposition {
    /// The unmodified goal was already proved in the model.
    AlreadyProved,
    /// The goal follows once the admitted hypotheses are assumed.
    /// The admitted identities are published in the report; the
    /// goal is not proved outright.
    ClosedUnderAssumptions,
    /// No admitted set closed the goal.
    Open,
    /// The precondition admits no modelled input. Nothing is
    /// proved and nothing closes.
    VacuousPre,
    /// The goal or a call could not be modelled (unknown contract
    /// variables, unresolved callee, solver capability).
    Unsupported,
}

/// Deterministic cost/impact accounting for one inference run.
/// `solver_queries` is the measured cost unit (one port call per
/// query); class counts partition `candidates_total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct InferenceMetrics {
    pub candidates_total: usize,
    pub proven: usize,
    pub admitted: usize,
    pub still_candidate: usize,
    pub discarded_incompatible: usize,
    pub discarded_not_proved: usize,
    pub open: usize,
    pub out_of_fragment: usize,
    pub solver_queries: usize,
    /// Generated predicates skipped because generation hit
    /// `max_candidates`.
    pub generated_truncated: usize,
}

/// Full inference result for one goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InferenceReport {
    pub goal: ProofGoal,
    pub profile: String,
    pub target: String,
    pub backend: String,
    /// Logical state of the goal before inference (the AFV-01 /
    /// modular vocabulary, unchanged).
    pub initial_state: LogicalState,
    pub disposition: GoalDisposition,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub admitted_hypothesis_ids: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proven_fact_ids: Vec<String>,
    pub candidates: Vec<RefinementCandidate>,
    /// Refuting witness for the goal as stated (or for the best
    /// closing attempt), when a solver produced one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<BTreeMap<String, String>>,
    pub metrics: InferenceMetrics,
    pub diagnostics: Vec<String>,
}

/// The explanation of one obligation: only the goal and the proven
/// facts. Candidates and admitted hypotheses are not facts and do
/// not appear here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObligationExplanation {
    pub goal_id: String,
    pub symbol: String,
    pub pre_text: String,
    pub post_text: String,
    pub proven_facts: Vec<RefinementCandidate>,
}

/// Recover the goal + proven facts of `goal_id` from a report.
/// Returns `None` for an unknown identity: an explanation is never
/// widened to "everything in the report".
#[must_use]
pub fn explain_goal(report: &InferenceReport, goal_id: &str) -> Option<ObligationExplanation> {
    if report.goal.id != goal_id {
        return None;
    }
    Some(ObligationExplanation {
        goal_id: report.goal.id.clone(),
        symbol: report.goal.symbol.clone(),
        pre_text: report.goal.pre_text.clone(),
        post_text: report.goal.post_text.clone(),
        proven_facts: report
            .candidates
            .iter()
            .filter(|c| c.class == CandidateClass::Proven)
            .cloned()
            .collect(),
    })
}

/// Look an obligation explanation up by identity across reports —
/// the shape a consumer registry (context pack, Guard) uses. The
/// lookup reads published identities only; it runs no solver query
/// and re-derives no inference.
#[must_use]
pub fn explain_obligation(
    reports: &[InferenceReport],
    goal_id: &str,
) -> Option<ObligationExplanation> {
    reports.iter().find_map(|r| explain_goal(r, goal_id))
}

/// Bounds for one inference run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferenceOptions {
    /// Hard cap on generated + supplied candidates kept.
    pub max_candidates: usize,
    /// Per-query solver timeout passed to the port.
    pub timeout_ms: u64,
    /// Caller-supplied predicate texts, validated against the
    /// linear fragment and classified like generated ones.
    pub extra_candidates: Vec<String>,
    /// Whether output-scope facts are generated/classified.
    pub include_output_facts: bool,
}

impl Default for InferenceOptions {
    fn default() -> Self {
        Self {
            max_candidates: 64,
            timeout_ms: 10_000,
            extra_candidates: Vec::new(),
            include_output_facts: true,
        }
    }
}

// ----- internal machinery -----

struct CountingSolver<'a> {
    inner: &'a dyn SmtSolver,
    queries: Cell<usize>,
}

impl SmtSolver for CountingSolver<'_> {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn check(
        &self,
        smtlib: &str,
        variables: &[String],
        timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        self.queries.set(self.queries.get() + 1);
        self.inner.check(smtlib, variables, timeout_ms)
    }
}

enum Q {
    Sat(BTreeMap<String, String>),
    Unsat,
    Unknown(String),
    Failed(String),
}

fn ask(
    solver: &CountingSolver<'_>,
    declared: &[ScalarParam],
    names: &[String],
    assertions: Vec<Expr>,
    timeout_ms: u64,
) -> Q {
    let query = build_query(declared, &assertions);
    match solver.check(&query, names, timeout_ms) {
        Ok(SolverOutcome::Sat(model)) => Q::Sat(model),
        Ok(SolverOutcome::Unsat) => Q::Unsat,
        Ok(SolverOutcome::Unknown(reason)) => Q::Unknown(reason),
        Err(SolverError::CapabilityMissing(msg)) => Q::Failed(format!("capability missing: {msg}")),
        Err(SolverError::Backend(msg)) => Q::Failed(format!("solver backend failure: {msg}")),
    }
}

fn goal_id(symbol: &str, pre_text: &str, post_text: &str, body_digest: &str) -> String {
    let digest = sha256_hex(&format!("{symbol}\n{pre_text}\n{post_text}\n{body_digest}"));
    format!("goal-{}", &digest[..16])
}

fn candidate_id(scope: CandidateScope, text: &str) -> String {
    let scope_name = match scope {
        CandidateScope::Input => "input",
        CandidateScope::Output => "output",
        CandidateScope::Call => "call",
    };
    let digest = sha256_hex(&format!("{scope_name}\n{text}"));
    format!("cand-{}", &digest[..16])
}

/// Render an expression in the contract DSL. Deterministic; used
/// for identities, deduplication and publication.
#[must_use]
pub fn render_expr(expr: &Expr) -> String {
    fn arith(expr: &Expr) -> String {
        match expr {
            Expr::Int(v) => v.to_string(),
            Expr::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Expr::Var(name) => name.clone(),
            Expr::Neg(inner) => format!("-{}", arith(inner)),
            Expr::Not(inner) => format!("!{}", boolean(inner)),
            Expr::If { .. } => "(ite)".to_string(),
            Expr::BinOp { op, lhs, rhs, .. } => {
                let sym = match op {
                    BinOpKind::Add | BinOpKind::SatAdd => "+",
                    BinOpKind::Sub | BinOpKind::SatSub => "-",
                    BinOpKind::Mul => "*",
                    BinOpKind::Eq => "==",
                    BinOpKind::Ne => "!=",
                    BinOpKind::Lt => "<",
                    BinOpKind::Le => "<=",
                    BinOpKind::Gt => ">",
                    BinOpKind::Ge => ">=",
                    BinOpKind::And => "&&",
                    BinOpKind::Or => "||",
                };
                format!("{} {sym} {}", arith(lhs), arith(rhs))
            }
        }
    }
    fn boolean(expr: &Expr) -> String {
        match expr {
            Expr::BinOp { op, lhs, rhs, .. } if *op == BinOpKind::And => {
                format!("({}) && ({})", boolean(lhs), boolean(rhs))
            }
            Expr::BinOp { op, lhs, rhs, .. } if *op == BinOpKind::Or => {
                format!("({}) || ({})", boolean(lhs), boolean(rhs))
            }
            Expr::Not(inner) => format!("!({})", boolean(inner)),
            Expr::BinOp { op, lhs, rhs, .. } => {
                let sym = match op {
                    BinOpKind::Eq => "==",
                    BinOpKind::Ne => "!=",
                    BinOpKind::Lt => "<",
                    BinOpKind::Le => "<=",
                    BinOpKind::Gt => ">",
                    BinOpKind::Ge => ">=",
                    _ => "!=",
                };
                format!("{} {sym} {}", arith(lhs), arith(rhs))
            }
            other => arith(other),
        }
    }
    boolean(expr)
}

fn split_and(expr: &Expr) -> Vec<Expr> {
    match expr {
        Expr::BinOp {
            op: BinOpKind::And,
            lhs,
            rhs,
            ..
        } => {
            let mut out = split_and(lhs);
            out.extend(split_and(rhs));
            out
        }
        Expr::Bool(true) => Vec::new(),
        other => vec![other.clone()],
    }
}

fn collect_ints(expr: &Expr, out: &mut Vec<i128>) {
    match expr {
        Expr::Int(v) => out.push(*v),
        Expr::BinOp { lhs, rhs, .. } => {
            collect_ints(lhs, out);
            collect_ints(rhs, out);
        }
        Expr::Not(inner) | Expr::Neg(inner) => collect_ints(inner, out),
        Expr::If { cond, then, else_ } => {
            collect_ints(cond, out);
            collect_ints(then, out);
            collect_ints(else_, out);
        }
        Expr::Bool(_) | Expr::Var(_) => {}
    }
}

fn collect_ints_stmts(stmts: &[Stmt], out: &mut Vec<i128>) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { expr, .. } | Stmt::Assign { expr, .. } | Stmt::Return(expr) => {
                collect_ints(expr, out);
            }
            Stmt::If { cond, then, else_ } => {
                collect_ints(cond, out);
                collect_ints_stmts(then, out);
                collect_ints_stmts(else_, out);
            }
            Stmt::Raise { .. } => {}
        }
    }
}

fn is_linear(expr: &Expr) -> bool {
    match expr {
        Expr::Int(_) | Expr::Bool(_) | Expr::Var(_) => true,
        Expr::Not(inner) => is_linear(inner),
        Expr::Neg(inner) => is_linear(inner),
        Expr::If { .. } => false,
        Expr::BinOp { op, lhs, rhs, .. } => match op {
            BinOpKind::Add
            | BinOpKind::Sub
            | BinOpKind::SatAdd
            | BinOpKind::SatSub
            | BinOpKind::Eq
            | BinOpKind::Ne
            | BinOpKind::Lt
            | BinOpKind::Le
            | BinOpKind::Gt
            | BinOpKind::Ge
            | BinOpKind::And
            | BinOpKind::Or => is_linear(lhs) && is_linear(rhs),
            BinOpKind::Mul => {
                (matches!(**lhs, Expr::Int(_)) && is_linear(rhs))
                    || (matches!(**rhs, Expr::Int(_)) && is_linear(lhs))
            }
        },
    }
}

fn is_boolean_position(expr: &Expr) -> bool {
    match expr {
        Expr::Bool(_) | Expr::Var(_) => true,
        Expr::Not(inner) => is_boolean_position(inner),
        Expr::BinOp { op, lhs, rhs, .. } => match op {
            BinOpKind::And | BinOpKind::Or => is_boolean_position(lhs) && is_boolean_position(rhs),
            BinOpKind::Eq
            | BinOpKind::Ne
            | BinOpKind::Lt
            | BinOpKind::Le
            | BinOpKind::Gt
            | BinOpKind::Ge => is_linear(lhs) && is_linear(rhs),
            _ => false,
        },
        Expr::Int(_) | Expr::Neg(_) | Expr::If { .. } => false,
    }
}

/// Validate a predicate against the linear inference fragment over
/// `allowed_vars`. Err carries the reason preserved in the report.
fn validate_fragment(expr: &Expr, allowed_vars: &[String]) -> Result<(), String> {
    if !is_boolean_position(expr) || !is_linear(expr) {
        return Err(
            "outside the linear inference fragment (nonlinear, conditional or non-boolean)"
                .to_string(),
        );
    }
    let vars = expr.variables();
    if let Some(bad) = vars.iter().find(|v| !allowed_vars.contains(v)) {
        return Err(format!("mentions undeclared variable `{bad}`"));
    }
    Ok(())
}

fn cmp(op: BinOpKind, lhs: Expr, rhs: Expr) -> Expr {
    Expr::bin(op, lhs, rhs, None)
}

fn var(name: &str) -> Expr {
    Expr::Var(name.to_string())
}

struct RawCandidate {
    expr: Expr,
    kind: CandidateKind,
    scope: CandidateScope,
}

struct Generated {
    raw: Vec<RawCandidate>,
    truncated: usize,
    restatements_skipped: usize,
}

fn generate(
    vars: &[ScalarParam],
    pre: &Expr,
    post: &Expr,
    stmts: &[Stmt],
    witness: Option<&BTreeMap<String, String>>,
    include_output: bool,
    max_candidates: usize,
) -> Generated {
    // Constant pool in source-priority order: refuting witness
    // boundaries first (they name what a hypothesis must exclude),
    // then small constants, contract constants, body constants.
    let mut pool: Vec<i128> = Vec::new();
    let mut witness_consts: BTreeSet<i128> = BTreeSet::new();
    let mut push_const = |v: i128, witness: bool, pool: &mut Vec<i128>| {
        if witness {
            witness_consts.insert(v);
        }
        if !pool.contains(&v) {
            pool.push(v);
        }
    };
    if let Some(model) = witness {
        for value in model.values() {
            if let Ok(v) = value.parse::<i128>() {
                for cand in [v - 1, v, v + 1] {
                    push_const(cand, true, &mut pool);
                }
            }
        }
    }
    for v in [0, 1, -1] {
        push_const(v, false, &mut pool);
    }
    let mut contract_ints = Vec::new();
    collect_ints(pre, &mut contract_ints);
    collect_ints(post, &mut contract_ints);
    for v in contract_ints {
        push_const(v, false, &mut pool);
    }
    let mut body_ints = Vec::new();
    collect_ints_stmts(stmts, &mut body_ints);
    for v in body_ints {
        push_const(v, false, &mut pool);
    }
    pool.truncate(16);

    let pre_atoms: BTreeSet<String> = split_and(pre).iter().map(render_expr).collect();
    let mut raw: Vec<RawCandidate> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut truncated = 0usize;
    let mut restatements_skipped = 0usize;

    let push = |expr: Expr,
                kind: CandidateKind,
                scope: CandidateScope,
                raw: &mut Vec<RawCandidate>,
                seen: &mut BTreeSet<String>,
                truncated: &mut usize,
                restatements_skipped: &mut usize| {
        let text = render_expr(&expr);
        let key = format!("{scope:?}:{text}");
        if scope != CandidateScope::Output && pre_atoms.contains(&text) {
            *restatements_skipped += 1;
            return;
        }
        if !seen.insert(key) {
            return;
        }
        if raw.len() >= max_candidates {
            *truncated += 1;
            return;
        }
        raw.push(RawCandidate { expr, kind, scope });
    };

    for param in vars {
        for &c in &pool {
            push(
                cmp(BinOpKind::Ge, var(&param.name), Expr::Int(c)),
                CandidateKind::Interval,
                CandidateScope::Input,
                &mut raw,
                &mut seen,
                &mut truncated,
                &mut restatements_skipped,
            );
            push(
                cmp(BinOpKind::Le, var(&param.name), Expr::Int(c)),
                CandidateKind::Interval,
                CandidateScope::Input,
                &mut raw,
                &mut seen,
                &mut truncated,
                &mut restatements_skipped,
            );
            if witness_consts.contains(&c) {
                push(
                    cmp(BinOpKind::Lt, var(&param.name), Expr::Int(c)),
                    CandidateKind::Interval,
                    CandidateScope::Input,
                    &mut raw,
                    &mut seen,
                    &mut truncated,
                    &mut restatements_skipped,
                );
                push(
                    cmp(BinOpKind::Gt, var(&param.name), Expr::Int(c)),
                    CandidateKind::Interval,
                    CandidateScope::Input,
                    &mut raw,
                    &mut seen,
                    &mut truncated,
                    &mut restatements_skipped,
                );
            }
        }
    }
    for i in 0..vars.len() {
        for j in (i + 1)..vars.len() {
            let (a, b) = (&vars[i].name, &vars[j].name);
            for op in [BinOpKind::Lt, BinOpKind::Le, BinOpKind::Eq] {
                push(
                    cmp(op, var(a), var(b)),
                    CandidateKind::Comparison,
                    CandidateScope::Input,
                    &mut raw,
                    &mut seen,
                    &mut truncated,
                    &mut restatements_skipped,
                );
            }
            for rhs in [
                cmp(BinOpKind::Add, var(a), Expr::Int(1)),
                cmp(BinOpKind::Sub, var(a), Expr::Int(1)),
            ] {
                push(
                    cmp(BinOpKind::Eq, rhs, var(b)),
                    CandidateKind::Affine,
                    CandidateScope::Input,
                    &mut raw,
                    &mut seen,
                    &mut truncated,
                    &mut restatements_skipped,
                );
            }
        }
    }
    if include_output {
        for param in vars {
            let out = || var("out");
            let v = &param.name;
            let relations: Vec<(Expr, CandidateKind)> = vec![
                (cmp(BinOpKind::Eq, out(), var(v)), CandidateKind::Affine),
                (cmp(BinOpKind::Ge, out(), var(v)), CandidateKind::Comparison),
                (cmp(BinOpKind::Le, out(), var(v)), CandidateKind::Comparison),
                (cmp(BinOpKind::Gt, out(), var(v)), CandidateKind::Comparison),
                (cmp(BinOpKind::Lt, out(), var(v)), CandidateKind::Comparison),
                (
                    cmp(
                        BinOpKind::Eq,
                        out(),
                        Expr::bin(BinOpKind::Add, var(v), Expr::Int(1), None),
                    ),
                    CandidateKind::Affine,
                ),
                (
                    cmp(
                        BinOpKind::Eq,
                        out(),
                        Expr::bin(BinOpKind::Sub, var(v), Expr::Int(1), None),
                    ),
                    CandidateKind::Affine,
                ),
            ];
            for (expr, kind) in relations {
                push(
                    expr,
                    kind,
                    CandidateScope::Output,
                    &mut raw,
                    &mut seen,
                    &mut truncated,
                    &mut restatements_skipped,
                );
            }
        }
        for &c in &pool {
            push(
                cmp(BinOpKind::Ge, var("out"), Expr::Int(c)),
                CandidateKind::Interval,
                CandidateScope::Output,
                &mut raw,
                &mut seen,
                &mut truncated,
                &mut restatements_skipped,
            );
            push(
                cmp(BinOpKind::Le, var("out"), Expr::Int(c)),
                CandidateKind::Interval,
                CandidateScope::Output,
                &mut raw,
                &mut seen,
                &mut truncated,
                &mut restatements_skipped,
            );
        }
    }

    Generated {
        raw,
        truncated,
        restatements_skipped,
    }
}

struct Work {
    expr: Expr,
    cand: RefinementCandidate,
}

fn work_from_raw(raw: RawCandidate) -> Work {
    let text = render_expr(&raw.expr);
    let id = candidate_id(raw.scope, &text);
    Work {
        expr: raw.expr,
        cand: RefinementCandidate {
            id,
            text,
            kind: raw.kind,
            scope: raw.scope,
            role: RefinementRole::Candidate,
            class: CandidateClass::Candidate,
            reason: String::new(),
        },
    }
}

fn mark(work: &mut Work, class: CandidateClass, reason: impl Into<String>) {
    work.cand.class = class;
    work.cand.role = match class {
        CandidateClass::Proven => RefinementRole::ProvenFact,
        CandidateClass::Admitted => RefinementRole::AdmittedHypothesis,
        _ => RefinementRole::Candidate,
    };
    work.cand.reason = reason.into();
}

fn classify_input(
    solver: &CountingSolver<'_>,
    declared: &[ScalarParam],
    names: &[String],
    pre: &Expr,
    work: &mut Work,
    timeout_ms: u64,
) {
    match ask(
        solver,
        declared,
        names,
        vec![pre.clone(), work.expr.clone()],
        timeout_ms,
    ) {
        Q::Unsat => mark(
            work,
            CandidateClass::DiscardedIncompatible,
            "contradicts the precondition in the model (precondition and candidate admit no common input)",
        ),
        Q::Unknown(reason) => mark(
            work,
            CandidateClass::Open,
            format!("compatibility undecided: {reason}; state preserved as open"),
        ),
        Q::Failed(msg) => mark(
            work,
            CandidateClass::Open,
            format!("compatibility not checked ({msg}); state preserved as open"),
        ),
        Q::Sat(_) => match ask(
            solver,
            declared,
            names,
            vec![pre.clone(), not_expr(work.expr.clone())],
            timeout_ms,
        ) {
            Q::Unsat => mark(
                work,
                CandidateClass::Proven,
                "implied by the precondition in the model (no counterexample model exists)",
            ),
            Q::Sat(_) => mark(
                work,
                CandidateClass::Candidate,
                "compatible with the precondition but not implied by it; usable only as an admitted hypothesis",
            ),
            Q::Unknown(reason) => mark(
                work,
                CandidateClass::Open,
                format!("provability undecided: {reason}; state preserved as open"),
            ),
            Q::Failed(msg) => mark(
                work,
                CandidateClass::Open,
                format!("provability not checked ({msg}); state preserved as open"),
            ),
        },
    }
}

fn classify_output(
    solver: &CountingSolver<'_>,
    declared: &[ScalarParam],
    names: &[String],
    base: &[Expr],
    output_expr: &Expr,
    work: &mut Work,
    timeout_ms: u64,
) {
    let instantiated = work.expr.substitute(&|name| {
        if name == "out" {
            Some(output_expr.clone())
        } else {
            None
        }
    });
    let mut with = base.to_vec();
    with.push(instantiated.clone());
    match ask(solver, declared, names, with, timeout_ms) {
        Q::Unsat => mark(
            work,
            CandidateClass::DiscardedIncompatible,
            "contradicts the body under the precondition in the model",
        ),
        Q::Unknown(reason) => mark(
            work,
            CandidateClass::Open,
            format!("compatibility undecided: {reason}; state preserved as open"),
        ),
        Q::Failed(msg) => mark(
            work,
            CandidateClass::Open,
            format!("compatibility not checked ({msg}); state preserved as open"),
        ),
        Q::Sat(_) => {
            let mut negated = base.to_vec();
            negated.push(not_expr(instantiated));
            match ask(solver, declared, names, negated, timeout_ms) {
                Q::Unsat => mark(
                    work,
                    CandidateClass::Proven,
                    "proved for every modelled input under the precondition (output fact)",
                ),
                Q::Sat(_) => mark(
                    work,
                    CandidateClass::DiscardedNotProved,
                    "refuted under precondition and body in the model; an output fact is never admitted as a hypothesis",
                ),
                Q::Unknown(reason) => mark(
                    work,
                    CandidateClass::Open,
                    format!("provability undecided: {reason}; state preserved as open"),
                ),
                Q::Failed(msg) => mark(
                    work,
                    CandidateClass::Open,
                    format!("provability not checked ({msg}); state preserved as open"),
                ),
            }
        }
    }
}

enum Close {
    Closed,
    NotClosed(Option<BTreeMap<String, String>>),
    Undecided(String),
}

struct SearchOutcome {
    admitted: Vec<usize>,
    refuting_witness: Option<BTreeMap<String, String>>,
    undecided_reason: Option<String>,
}

/// Singles first, then a greedy maximal feasible set, pruned of
/// hypotheses whose removal still closes. `feasible(set)` must be
/// Sat-preserving monotone (true exactly when the set keeps a
/// model); `closes(set)` tests the original goal unchanged.
fn search_admitted(
    pool: &[usize],
    exprs_of: &dyn Fn(usize) -> Expr,
    feasible: &dyn Fn(&[Expr]) -> bool,
    closes: &dyn Fn(&[Expr]) -> Close,
) -> SearchOutcome {
    let mut undecided_reason: Option<String> = None;
    let mut last_witness: Option<BTreeMap<String, String>> = None;
    for &idx in pool {
        match closes(&[exprs_of(idx)]) {
            Close::Closed => {
                return SearchOutcome {
                    admitted: vec![idx],
                    refuting_witness: None,
                    undecided_reason: None,
                };
            }
            Close::NotClosed(model) => {
                if model.is_some() {
                    last_witness = model;
                }
            }
            Close::Undecided(reason) => {
                undecided_reason.get_or_insert(reason);
            }
        }
    }
    let mut set: Vec<usize> = Vec::new();
    for &idx in pool {
        let mut trial: Vec<Expr> = set.iter().map(|&i| exprs_of(i)).collect();
        trial.push(exprs_of(idx));
        if feasible(&trial) {
            set.push(idx);
        }
    }
    let set_exprs: Vec<Expr> = set.iter().map(|&i| exprs_of(i)).collect();
    match closes(&set_exprs) {
        Close::Closed => {
            let mut pruned = set.clone();
            for idx in set.clone() {
                let without: Vec<usize> = pruned.iter().copied().filter(|&i| i != idx).collect();
                let exprs: Vec<Expr> = without.iter().map(|&i| exprs_of(i)).collect();
                if matches!(closes(&exprs), Close::Closed) {
                    pruned = without;
                }
            }
            SearchOutcome {
                admitted: pruned,
                refuting_witness: None,
                undecided_reason: None,
            }
        }
        Close::NotClosed(model) => SearchOutcome {
            admitted: Vec::new(),
            refuting_witness: model.or(last_witness),
            undecided_reason,
        },
        Close::Undecided(reason) => SearchOutcome {
            admitted: Vec::new(),
            refuting_witness: last_witness,
            undecided_reason: Some(reason),
        },
    }
}

fn metrics_of(
    candidates: &[RefinementCandidate],
    queries: usize,
    truncated: usize,
) -> InferenceMetrics {
    let mut m = InferenceMetrics {
        candidates_total: candidates.len(),
        solver_queries: queries,
        generated_truncated: truncated,
        ..InferenceMetrics::default()
    };
    for c in candidates {
        match c.class {
            CandidateClass::Proven => m.proven += 1,
            CandidateClass::Admitted => m.admitted += 1,
            CandidateClass::Candidate => m.still_candidate += 1,
            CandidateClass::DiscardedIncompatible => m.discarded_incompatible += 1,
            CandidateClass::DiscardedNotProved => m.discarded_not_proved += 1,
            CandidateClass::Open => m.open += 1,
            CandidateClass::OutOfFragment => m.out_of_fragment += 1,
        }
    }
    m
}

#[allow(clippy::too_many_arguments)]
fn finish_report(
    goal: ProofGoal,
    target: &str,
    backend: &str,
    initial_state: LogicalState,
    disposition: GoalDisposition,
    works: Vec<Work>,
    extra_published: Vec<RefinementCandidate>,
    witness: Option<BTreeMap<String, String>>,
    queries: usize,
    truncated: usize,
    diagnostics: Vec<String>,
) -> InferenceReport {
    let mut candidates: Vec<RefinementCandidate> = works.into_iter().map(|w| w.cand).collect();
    candidates.extend(extra_published);
    let admitted_hypothesis_ids: Vec<String> = candidates
        .iter()
        .filter(|c| c.class == CandidateClass::Admitted)
        .map(|c| c.id.clone())
        .collect();
    let proven_fact_ids: Vec<String> = candidates
        .iter()
        .filter(|c| c.class == CandidateClass::Proven)
        .map(|c| c.id.clone())
        .collect();
    let metrics = metrics_of(&candidates, queries, truncated);
    let profile = goal.profile.clone();
    InferenceReport {
        goal,
        profile,
        target: target.to_string(),
        backend: backend.to_string(),
        initial_state,
        disposition,
        admitted_hypothesis_ids,
        proven_fact_ids,
        candidates,
        witness,
        metrics,
        diagnostics,
    }
}

fn supplied_candidates(
    texts: &[String],
    allowed_vars: &[String],
    max_candidates: usize,
    existing_texts: &BTreeSet<String>,
) -> (Vec<Work>, Vec<RefinementCandidate>) {
    let mut works = Vec::new();
    let mut published = Vec::new();
    for text in texts {
        let scope = if text
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|t| t == "out")
        {
            CandidateScope::Output
        } else {
            CandidateScope::Input
        };
        let rejected = |reason: String, published: &mut Vec<RefinementCandidate>| {
            published.push(RefinementCandidate {
                id: candidate_id(scope, text),
                text: text.clone(),
                kind: CandidateKind::Supplied,
                scope,
                role: RefinementRole::Candidate,
                class: CandidateClass::OutOfFragment,
                reason,
            });
        };
        match super::contract::parse_expr(text) {
            Err(e) => rejected(
                format!("does not parse in the contract DSL: {e}"),
                &mut published,
            ),
            Ok(expr) => match validate_fragment(&expr, allowed_vars) {
                Err(reason) => rejected(reason, &mut published),
                Ok(()) => {
                    let rendered = render_expr(&expr);
                    let key = format!("{scope:?}:{rendered}");
                    if existing_texts.contains(&key)
                        || existing_texts.len() + works.len() >= max_candidates
                    {
                        continue;
                    }
                    works.push(Work {
                        expr,
                        cand: RefinementCandidate {
                            id: candidate_id(scope, &rendered),
                            text: rendered,
                            kind: CandidateKind::Supplied,
                            scope,
                            role: RefinementRole::Candidate,
                            class: CandidateClass::Candidate,
                            reason: String::new(),
                        },
                    });
                }
            },
        }
    }
    (works, published)
}

fn existing_keys(works: &[Work]) -> BTreeSet<String> {
    works
        .iter()
        .map(|w| format!("{:?}:{}", w.cand.scope, w.cand.text))
        .collect()
}

fn open_witness_text(witness: &Option<BTreeMap<String, String>>) -> String {
    match witness {
        Some(model) => {
            let parts: Vec<String> = model.iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!("refuting witness ({})", parts.join(", "))
        }
        None => "no refuting witness was produced".to_string(),
    }
}

/// Infer selective refinements for one scalar goal.
///
/// The goal (`contract.post`) is never altered: the closing
/// search strengthens only the precondition side, and output
/// candidates are classified but never admitted. An empty
/// precondition domain yields [`GoalDisposition::VacuousPre`]
/// with nothing proved.
#[must_use]
pub fn infer_refinements(
    body: &TypedBody,
    contract: &Contract,
    solver: &dyn SmtSolver,
    target: &str,
    options: &InferenceOptions,
) -> InferenceReport {
    let counting = CountingSolver {
        inner: solver,
        queries: Cell::new(0),
    };
    let backend = solver.name().to_string();
    let goal = ProofGoal {
        id: goal_id(
            &body.symbol,
            &contract.pre_text,
            &contract.post_text,
            &body.body_digest,
        ),
        symbol: body.symbol.clone(),
        pre_text: contract.pre_text.clone(),
        post_text: contract.post_text.clone(),
        body_digest: body.body_digest.clone(),
        profile: body.profile.clone(),
    };
    let vars = body.variables();
    let names: Vec<String> = vars.iter().map(|v| v.name.clone()).collect();
    let symbolic = execute(body);
    let post = contract.post.substitute(&|name| {
        if name == "out" {
            Some(symbolic.output.clone())
        } else {
            None
        }
    });

    let unknown: Vec<String> = contract
        .pre
        .variables()
        .into_iter()
        .chain(contract.post.variables())
        .filter(|v| v != "out" && !names.contains(v))
        .collect();
    if !unknown.is_empty() {
        return finish_report(
            goal,
            target,
            &backend,
            LogicalState::Failed,
            GoalDisposition::Unsupported,
            Vec::new(),
            Vec::new(),
            None,
            counting.queries.get(),
            0,
            vec![format!(
                "contract mentions unknown variable(s): {}",
                unknown.join(", ")
            )],
        );
    }

    // Baseline: feasibility, then the goal as stated.
    let feasibility = ask(
        &counting,
        &vars,
        &names,
        vec![contract.pre.clone(), symbolic.path_condition.clone()],
        options.timeout_ms,
    );
    let (mut initial_state, mut goal_witness) = match &feasibility {
        Q::Unsat => (LogicalState::Vacuous, None),
        Q::Unknown(_) => (LogicalState::Open, None),
        Q::Failed(_) => (LogicalState::Failed, None),
        Q::Sat(_) => match ask(
            &counting,
            &vars,
            &names,
            vec![
                contract.pre.clone(),
                symbolic.path_condition.clone(),
                not_expr(post.clone()),
            ],
            options.timeout_ms,
        ) {
            Q::Unsat => (LogicalState::ProvedInModel, None),
            Q::Sat(model) => (LogicalState::RefutedInModel, Some(model)),
            Q::Unknown(_) => (LogicalState::Open, None),
            Q::Failed(_) => (LogicalState::Failed, None),
        },
    };

    let generated = generate(
        &vars,
        &contract.pre,
        &contract.post,
        &body.body,
        goal_witness.as_ref(),
        options.include_output_facts,
        options.max_candidates,
    );
    let mut works: Vec<Work> = generated.raw.into_iter().map(work_from_raw).collect();
    let mut allowed: Vec<String> = names.clone();
    allowed.push("out".to_string());
    let (supplied, mut published) = supplied_candidates(
        &options.extra_candidates,
        &allowed,
        options.max_candidates,
        &existing_keys(&works),
    );
    works.extend(supplied);
    let published_supplied = std::mem::take(&mut published);

    let mut diagnostics: Vec<String> = Vec::new();
    if generated.truncated > 0 {
        diagnostics.push(format!(
            "generation truncated: {} candidate(s) dropped at the max_candidates cap",
            generated.truncated
        ));
    }
    if generated.restatements_skipped > 0 {
        diagnostics.push(format!(
            "{} generated candidate(s) restated precondition atoms and were skipped",
            generated.restatements_skipped
        ));
    }

    // Empty or undecidable domain: preserve every candidate as
    // open; prove nothing, close nothing.
    match &feasibility {
        Q::Unsat => {
            for work in &mut works {
                mark(
                    work,
                    CandidateClass::Open,
                    "precondition admits no modelled input; nothing is proved over an empty domain",
                );
            }
            diagnostics.push(
                "empty precondition domain: the goal is vacuous as stated and inference closes nothing"
                    .to_string(),
            );
            return finish_report(
                goal,
                target,
                &backend,
                initial_state,
                GoalDisposition::VacuousPre,
                works,
                published_supplied,
                None,
                counting.queries.get(),
                generated.truncated,
                diagnostics,
            );
        }
        Q::Failed(msg) => {
            for work in &mut works {
                mark(
                    work,
                    CandidateClass::Open,
                    format!("not checked ({msg}); state preserved as open"),
                );
            }
            diagnostics.push(format!("solver failure at feasibility: {msg}"));
            return finish_report(
                goal,
                target,
                &backend,
                initial_state,
                GoalDisposition::Unsupported,
                works,
                published_supplied,
                None,
                counting.queries.get(),
                generated.truncated,
                diagnostics,
            );
        }
        _ => {}
    }

    for work in &mut works {
        match work.cand.scope {
            CandidateScope::Output => classify_output(
                &counting,
                &vars,
                &names,
                &[contract.pre.clone(), symbolic.path_condition.clone()],
                &symbolic.output,
                work,
                options.timeout_ms,
            ),
            _ => classify_input(
                &counting,
                &vars,
                &names,
                &contract.pre,
                work,
                options.timeout_ms,
            ),
        }
    }

    let mut disposition = match initial_state {
        LogicalState::ProvedInModel => GoalDisposition::AlreadyProved,
        _ => GoalDisposition::Open,
    };
    if initial_state != LogicalState::ProvedInModel {
        let pool: Vec<usize> = works
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                w.cand.scope == CandidateScope::Input
                    && matches!(w.cand.class, CandidateClass::Candidate)
            })
            .map(|(i, _)| i)
            .collect();
        let pre = contract.pre.clone();
        let path = symbolic.path_condition.clone();
        let post_ref = post.clone();
        let vars_ref = vars.clone();
        let names_ref = names.clone();
        let timeout_ms = options.timeout_ms;
        let feasible = |set: &[Expr]| {
            let mut assertions = vec![pre.clone(), path.clone()];
            assertions.extend(set.iter().cloned());
            matches!(
                ask(&counting, &vars_ref, &names_ref, assertions, timeout_ms),
                Q::Sat(_)
            )
        };
        let closes = |set: &[Expr]| {
            let mut assertions = vec![pre.clone(), path.clone()];
            assertions.extend(set.iter().cloned());
            assertions.push(not_expr(post_ref.clone()));
            match ask(&counting, &vars_ref, &names_ref, assertions, timeout_ms) {
                Q::Unsat => Close::Closed,
                Q::Sat(model) => Close::NotClosed(Some(model)),
                Q::Unknown(reason) => Close::Undecided(reason),
                Q::Failed(msg) => Close::Undecided(msg),
            }
        };
        let outcome = search_admitted(&pool, &|i| works[i].expr.clone(), &feasible, &closes);
        if outcome.admitted.is_empty() {
            if let Some(reason) = &outcome.undecided_reason {
                diagnostics.push(format!(
                    "goal remains open: closing search undecided ({reason}); no hypothesis was admitted on an undecided query"
                ));
            } else {
                diagnostics.push(format!(
                    "goal remains open: no candidate set proves it; {}",
                    open_witness_text(&outcome.refuting_witness)
                ));
            }
            if outcome.refuting_witness.is_some() {
                goal_witness = outcome.refuting_witness;
            }
        } else {
            disposition = GoalDisposition::ClosedUnderAssumptions;
            for &idx in &outcome.admitted {
                mark(
                    &mut works[idx],
                    CandidateClass::Admitted,
                    "admitted as an explicit hypothesis: with the other admitted hypotheses it proves the goal in the model; it is assumed, not proved",
                );
            }
            diagnostics.push(format!(
                "goal closed under {} admitted hypothesis(es); the unmodified goal is not proved outright",
                outcome.admitted.len()
            ));
        }
    }

    if initial_state == LogicalState::Open && matches!(feasibility, Q::Unknown(_)) {
        diagnostics.push(
            "precondition feasibility was undecided; candidate states above preserve that limit"
                .to_string(),
        );
    }
    let _ = &mut initial_state;
    finish_report(
        goal,
        target,
        &backend,
        initial_state,
        disposition,
        works,
        published_supplied,
        goal_witness,
        counting.queries.get(),
        generated.truncated,
        diagnostics,
    )
}

/// Infer selective refinements for one modelled call site.
///
/// The candidate set leads with the atoms of the callee
/// precondition instantiated at this call (`CandidateScope::Call`),
/// followed by the relational/interval candidates over caller
/// variables. A set closes the caller goal only when both modular
/// queries hold under the admitted hypotheses: the call obligation
/// (`callee pre ∧ path` established) and the caller postcondition
/// under the callee summary. Unresolved or invalidated callees and
/// malformed call shapes are `Unsupported` dispositions, mirroring
/// `check_modular_caller`; inference never admits a hypothesis
/// against an unproved or changed callee contract.
#[must_use]
pub fn infer_call_refinements(
    caller: &TypedBody,
    caller_decl: &ContractDeclaration,
    call: &CallApplication,
    registry: &SummaryRegistry,
    solver: &dyn SmtSolver,
    target: &str,
    options: &InferenceOptions,
) -> InferenceReport {
    let counting = CountingSolver {
        inner: solver,
        queries: Cell::new(0),
    };
    let backend = solver.name().to_string();
    let contract = caller_decl.contract();
    let goal = ProofGoal {
        id: goal_id(
            &caller.symbol,
            &contract.pre_text,
            &contract.post_text,
            &caller.body_digest,
        ),
        symbol: caller.symbol.clone(),
        pre_text: contract.pre_text.clone(),
        post_text: contract.post_text.clone(),
        body_digest: caller.body_digest.clone(),
        profile: caller.profile.clone(),
    };
    let unsupported = |initial: LogicalState, diag: String| {
        finish_report(
            goal.clone(),
            target,
            &backend,
            initial,
            GoalDisposition::Unsupported,
            Vec::new(),
            Vec::new(),
            None,
            counting.queries.get(),
            0,
            vec![diag],
        )
    };
    if caller_decl.identity.as_str() != caller.symbol {
        return unsupported(
            LogicalState::Failed,
            format!(
                "caller declaration identity `{}` does not match body symbol `{}`",
                caller_decl.identity, caller.symbol
            ),
        );
    }
    let summary = match registry.resolve(&call.callee, &call.expected_digest) {
        Ok(s) => s,
        Err(e @ LookupError::ContractChanged { .. }) => {
            return unsupported(LogicalState::Open, e.to_string());
        }
        Err(e) => return unsupported(LogicalState::Unsupported, e.to_string()),
    };
    let caller_vars = caller.variables();
    let caller_names: Vec<String> = caller_vars.iter().map(|v| v.name.clone()).collect();
    let callee_vars = summary.declaration.variables();
    let mut bound = BTreeSet::new();
    bound_names(&caller.body, &mut bound);
    if call.args.len() != callee_vars.len() {
        return unsupported(
            LogicalState::Unsupported,
            format!(
                "call to `{}` has {} argument(s); the callee summary declares {} variable(s)",
                call.callee,
                call.args.len(),
                callee_vars.len()
            ),
        );
    }
    if call.result_var.is_empty()
        || caller_names.contains(&call.result_var)
        || bound.contains(&call.result_var)
    {
        return unsupported(
            LogicalState::Unsupported,
            format!(
                "result variable `{}` is not a fresh, unbound, caller-external name",
                call.result_var
            ),
        );
    }
    if let Some(bad) = call
        .args
        .iter()
        .flat_map(Expr::variables)
        .find(|v| !caller_names.contains(v))
    {
        return unsupported(
            LogicalState::Unsupported,
            format!("call argument mentions `{bad}`, which is not a caller variable"),
        );
    }

    let pre_i = instantiate(
        &summary.declaration.contract().pre,
        &callee_vars,
        &call.args,
        None,
    );
    let path_i = instantiate(&summary.path_condition, &callee_vars, &call.args, None);
    let post_i = instantiate(
        &summary.declaration.contract().post,
        &callee_vars,
        &call.args,
        Some(var(&call.result_var)),
    );
    let established = and_exprs(vec![pre_i.clone(), path_i.clone()]);
    let assumption = or_exprs(vec![
        not_expr(and_exprs(vec![pre_i.clone(), path_i])),
        post_i,
    ]);

    let mut declared = caller_vars.clone();
    declared.push(ScalarParam {
        name: call.result_var.clone(),
        ty: summary.declaration.return_type.clone(),
        span: caller.span.clone(),
    });
    let declared_names: Vec<String> = declared.iter().map(|v| v.name.clone()).collect();
    let symbolic = execute(caller);
    let post = contract.post.substitute(&|name| {
        if name == "out" {
            Some(symbolic.output.clone())
        } else {
            None
        }
    });
    let timeout_ms = options.timeout_ms;

    // Baseline under the summaries: feasibility, obligation, post.
    let base: Vec<Expr> = vec![
        contract.pre.clone(),
        symbolic.path_condition.clone(),
        assumption.clone(),
    ];
    let feasibility = ask(
        &counting,
        &declared,
        &declared_names,
        base.clone(),
        timeout_ms,
    );
    let (initial_state, goal_witness) = match &feasibility {
        Q::Unsat => (LogicalState::Vacuous, None),
        Q::Unknown(_) => (LogicalState::Open, None),
        Q::Failed(_) => (LogicalState::Failed, None),
        Q::Sat(_) => {
            let mut obl = base.clone();
            obl.push(not_expr(established.clone()));
            match ask(&counting, &declared, &declared_names, obl, timeout_ms) {
                Q::Sat(model) => (LogicalState::RefutedInModel, Some(model)),
                Q::Unsat => {
                    let mut pq = base.clone();
                    pq.push(not_expr(post.clone()));
                    match ask(&counting, &declared, &declared_names, pq, timeout_ms) {
                        Q::Unsat => (LogicalState::ProvedInModel, None),
                        Q::Sat(model) => (LogicalState::RefutedInModel, Some(model)),
                        Q::Unknown(_) => (LogicalState::Open, None),
                        Q::Failed(_) => (LogicalState::Failed, None),
                    }
                }
                Q::Unknown(_) => (LogicalState::Open, None),
                Q::Failed(_) => (LogicalState::Failed, None),
            }
        }
    };

    // Candidates: instantiated callee-precondition atoms first,
    // then generated caller-variable predicates and output facts.
    let generated = generate(
        &caller_vars,
        &contract.pre,
        &contract.post,
        &caller.body,
        goal_witness.as_ref(),
        options.include_output_facts,
        options.max_candidates,
    );
    let mut raw: Vec<RawCandidate> = Vec::new();
    for atom in split_and(&pre_i) {
        raw.push(RawCandidate {
            expr: atom,
            kind: CandidateKind::CalleePrecondition,
            scope: CandidateScope::Call,
        });
    }
    raw.extend(generated.raw);
    let mut truncated = generated.truncated;
    if raw.len() > options.max_candidates {
        truncated += raw.len() - options.max_candidates;
        raw.truncate(options.max_candidates);
    }
    // Deduplicate by rendered identity, callee atoms first.
    let mut seen: BTreeSet<String> = BTreeSet::new();
    raw.retain(|r| seen.insert(format!("{:?}:{}", r.scope, render_expr(&r.expr))));
    let mut works: Vec<Work> = raw.into_iter().map(work_from_raw).collect();
    let mut allowed = declared_names.clone();
    allowed.push("out".to_string());
    let (supplied, published_supplied) = supplied_candidates(
        &options.extra_candidates,
        &allowed,
        options.max_candidates,
        &existing_keys(&works),
    );
    works.extend(supplied);

    let mut diagnostics: Vec<String> = Vec::new();
    if truncated > 0 {
        diagnostics.push(format!(
            "candidate generation truncated: {truncated} candidate(s) dropped at the max_candidates cap"
        ));
    }

    match &feasibility {
        Q::Unsat => {
            for work in &mut works {
                mark(
                    work,
                    CandidateClass::Open,
                    "caller precondition admits no modelled input under the callee summaries; nothing is proved over an empty domain",
                );
            }
            diagnostics.push(
                "empty caller domain under the callee summaries: inference closes nothing"
                    .to_string(),
            );
            return finish_report(
                goal,
                target,
                &backend,
                initial_state,
                GoalDisposition::VacuousPre,
                works,
                published_supplied,
                None,
                counting.queries.get(),
                truncated,
                diagnostics,
            );
        }
        Q::Failed(msg) => {
            for work in &mut works {
                mark(
                    work,
                    CandidateClass::Open,
                    format!("not checked ({msg}); state preserved as open"),
                );
            }
            diagnostics.push(format!("solver failure at feasibility: {msg}"));
            return finish_report(
                goal,
                target,
                &backend,
                initial_state,
                GoalDisposition::Unsupported,
                works,
                published_supplied,
                None,
                counting.queries.get(),
                truncated,
                diagnostics,
            );
        }
        _ => {}
    }

    for work in &mut works {
        match work.cand.scope {
            CandidateScope::Output => classify_output(
                &counting,
                &declared,
                &declared_names,
                &base,
                &symbolic.output,
                work,
                timeout_ms,
            ),
            _ => classify_input(
                &counting,
                &declared,
                &declared_names,
                &contract.pre,
                work,
                timeout_ms,
            ),
        }
    }

    let mut disposition = match initial_state {
        LogicalState::ProvedInModel => GoalDisposition::AlreadyProved,
        _ => GoalDisposition::Open,
    };
    let mut final_witness = goal_witness;
    if initial_state != LogicalState::ProvedInModel {
        let pool: Vec<usize> = works
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                w.cand.scope != CandidateScope::Output
                    && matches!(w.cand.class, CandidateClass::Candidate)
            })
            .map(|(i, _)| i)
            .collect();
        let feasible = |set: &[Expr]| {
            let mut assertions = base.clone();
            assertions.extend(set.iter().cloned());
            matches!(
                ask(
                    &counting,
                    &declared,
                    &declared_names,
                    assertions,
                    timeout_ms
                ),
                Q::Sat(_)
            )
        };
        let closes = |set: &[Expr]| {
            let mut obl_assertions = base.clone();
            obl_assertions.extend(set.iter().cloned());
            obl_assertions.push(not_expr(established.clone()));
            match ask(
                &counting,
                &declared,
                &declared_names,
                obl_assertions,
                timeout_ms,
            ) {
                Q::Unsat => {
                    let mut post_assertions = base.clone();
                    post_assertions.extend(set.iter().cloned());
                    post_assertions.push(not_expr(post.clone()));
                    match ask(
                        &counting,
                        &declared,
                        &declared_names,
                        post_assertions,
                        timeout_ms,
                    ) {
                        Q::Unsat => Close::Closed,
                        Q::Sat(model) => Close::NotClosed(Some(model)),
                        Q::Unknown(reason) => Close::Undecided(reason),
                        Q::Failed(msg) => Close::Undecided(msg),
                    }
                }
                Q::Sat(model) => Close::NotClosed(Some(model)),
                Q::Unknown(reason) => Close::Undecided(reason),
                Q::Failed(msg) => Close::Undecided(msg),
            }
        };
        let outcome = search_admitted(&pool, &|i| works[i].expr.clone(), &feasible, &closes);
        if outcome.admitted.is_empty() {
            if let Some(reason) = &outcome.undecided_reason {
                diagnostics.push(format!(
                    "caller goal remains open: closing search undecided ({reason}); no hypothesis was admitted on an undecided query"
                ));
            } else {
                diagnostics.push(format!(
                    "caller goal remains open: no candidate set establishes the call and proves the postcondition; {}",
                    open_witness_text(&outcome.refuting_witness)
                ));
            }
            if outcome.refuting_witness.is_some() {
                final_witness = outcome.refuting_witness;
            }
        } else {
            disposition = GoalDisposition::ClosedUnderAssumptions;
            for &idx in &outcome.admitted {
                mark(
                    &mut works[idx],
                    CandidateClass::Admitted,
                    "admitted as an explicit hypothesis: with the other admitted hypotheses it establishes the callee precondition at this call site and proves the caller goal in the model; it is assumed, not proved",
                );
            }
            diagnostics.push(format!(
                "caller goal closed under {} admitted hypothesis(es) against callee `{}` (pinned digest {}); the unmodified caller goal is not proved outright",
                outcome.admitted.len(),
                call.callee,
                call.expected_digest
            ));
        }
    }

    finish_report(
        goal,
        target,
        &backend,
        initial_state,
        disposition,
        works,
        published_supplied,
        final_witness,
        counting.queries.get(),
        truncated,
        diagnostics,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::verification::contract::parse_expr;
    use crate::domain::verification::port::SolverOutcome;
    use crate::domain::verification::types::ScalarType;

    fn param(name: &str) -> ScalarParam {
        ScalarParam {
            name: name.to_string(),
            ty: ScalarType::I32,
            span: crate::domain::verification::types::SourceSpan {
                file: "fixture.rs".to_string(),
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: 2,
            },
        }
    }

    struct UnknownSolver;
    impl SmtSolver for UnknownSolver {
        fn name(&self) -> &str {
            "stub-unknown"
        }
        fn check(
            &self,
            _smtlib: &str,
            _variables: &[String],
            _timeout_ms: u64,
        ) -> Result<SolverOutcome, SolverError> {
            Ok(SolverOutcome::Unknown("timeout".to_string()))
        }
    }

    #[test]
    fn render_round_trip_shapes_are_stable() {
        for text in [
            "x >= 0",
            "x <= limit",
            "used + 1 == limit",
            "out == used - 1",
            "(x >= 0) && (x <= 10)",
        ] {
            let expr = parse_expr(text).unwrap();
            assert_eq!(render_expr(&expr), text, "{text}");
        }
    }

    #[test]
    fn fragment_validation_rejects_nonlinear_and_undeclared() {
        let allowed = vec!["x".to_string(), "y".to_string(), "out".to_string()];
        assert!(validate_fragment(&parse_expr("x * y < 3").unwrap(), &allowed).is_err());
        assert!(validate_fragment(&parse_expr("z < 3").unwrap(), &allowed).is_err());
        assert!(validate_fragment(&parse_expr("x + 1 == y").unwrap(), &allowed).is_ok());
        assert!(validate_fragment(&parse_expr("2 * x <= y").unwrap(), &allowed).is_ok());
    }

    #[test]
    fn generation_is_capped_deduped_and_skips_precondition_restatements() {
        let vars = vec![param("x"), param("y")];
        let pre = parse_expr("x >= 0 && x <= 10").unwrap();
        let post = parse_expr("out >= 0").unwrap();
        let mut witness = BTreeMap::new();
        witness.insert("x".to_string(), "42".to_string());
        let generated = generate(&vars, &pre, &post, &[], Some(&witness), true, 8);
        assert!(generated.raw.len() <= 8);
        assert!(generated.truncated > 0);
        assert!(generated.restatements_skipped >= 1);
        let texts: BTreeSet<String> = generated.raw.iter().map(|r| render_expr(&r.expr)).collect();
        assert_eq!(texts.len(), generated.raw.len(), "no duplicate renders");
    }

    #[test]
    fn role_vocabulary_has_no_binding_intent_value() {
        assert_eq!(RefinementRole::Candidate.name(), "candidate");
        assert_eq!(RefinementRole::ProvenFact.name(), "proven_fact");
        assert_eq!(
            RefinementRole::AdmittedHypothesis.name(),
            "admitted_hypothesis"
        );
        for role in [
            RefinementRole::Candidate,
            RefinementRole::ProvenFact,
            RefinementRole::AdmittedHypothesis,
        ] {
            assert_ne!(role.name(), "required");
        }
    }

    #[test]
    fn unknown_solver_preserves_open_state_without_proving_anything() {
        // Hand-built minimal body: return x.
        let body = TypedBody {
            symbol: "identity".to_string(),
            file: "fixture.rs".to_string(),
            span: param("x").span.clone(),
            params: vec![param("x")],
            self_fields: Vec::new(),
            return_type: ScalarType::I32,
            body: vec![Stmt::Return(var("x"))],
            body_digest: "identity".to_string(),
            profile: "rust-scalar-v1".to_string(),
        };
        let contract = Contract::parse("x >= 0", "out >= 0").unwrap();
        let report = infer_refinements(
            &body,
            &contract,
            &UnknownSolver,
            "x86_64-unknown-linux-gnu",
            &InferenceOptions::default(),
        );
        assert_eq!(report.initial_state, LogicalState::Open);
        assert_eq!(report.disposition, GoalDisposition::Open);
        assert!(report.metrics.open > 0, "{report:?}");
        assert_eq!(report.metrics.proven, 0);
        assert_eq!(report.metrics.admitted, 0);
        // Every candidate keeps a published reason.
        assert!(report.candidates.iter().all(|c| !c.reason.is_empty()));
    }
}
