//! Loop-invariant verification over pure local state (AFV-10, CGH-368).
//!
//! A loop program is one `while` loop over scalar local state:
//! `init` statements, a guard, straight `body` statements and a tail
//! expression evaluated at loop exit. Two modes share the engine:
//!
//! - *Inductive mode* discharges the exact verification conditions
//!   `initiation` (`Pre ∧ init ⇒ Inv`), `preservation`
//!   (`Pre ∧ Inv ∧ guard ∧ body ⇒ Inv′`) and `exit`
//!   (`Pre ∧ Inv ∧ ¬guard ⇒ Post[out := tail]`).
//! - *Bounded mode* unwinds the loop to depth `k` (BMC, AFV-02
//!   style): the invariant/postcondition are checked on prefixes
//!   `0..=k` and the guard reachability at `k` decides whether the
//!   unwinding is sufficient for an exit conclusion over the
//!   modelled domain. A bounded clean run is never promoted without
//!   the inductive VCs, and a timeout never promotes anything.
//!
//! Termination is a separate axis ([`TerminationState`]): it is
//! proved only when a declared variant discharges
//! `variant_nonneg` (`Pre ∧ Inv ∧ guard ⇒ variant ≥ 0`) and
//! `variant_decrease` (one body step strictly decreases it).
//! Partial correctness without a proved variant is
//! [`LoopState::PartialCorrectnessProved`] with the pending
//! termination obligations named exactly — never `ProvedInModel`.
//!
//! Refutation witnesses are replayed concretely through the lowered
//! IR before any refuted state is published (overflow during replay
//! is its own state). Nothing here executes analyzed source, touches
//! I/O or the heap-model: state is scalar locals only. The scalar
//! profile (`rust-scalar-v1`) is untouched — bodies with loops stay
//! `Unsupported` there; this profile is `rust-loop-v1`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::bmc::BmcEvidence;
use super::contract::ContractError;
use super::eval::{EvalError, Value, eval_expr, exec_block};
use super::formula::{bound_assumption, build_query, expand};
use super::outcome::{ConfidenceBasis, sha256_hex};
use super::port::{SmtSolver, SolverError, SolverOutcome};
use super::types::{BinOpKind, Expr, ScalarParam, ScalarType, SourceSpan, Stmt};

/// Profile identifier published with every loop result (AFV-10).
/// Distinct from `rust-scalar-v1`: the scalar guarantees are not
/// extended by implication, they are superseded only for the loop
/// operations this profile certifies one by one.
pub const LOOP_PROFILE_ID: &str = "rust-loop-v1";

/// Maximum BMC unwinding depth supported in bounded mode.
pub const LOOP_MAX_BOUND: usize = 16;

/// A typed `while`-loop program over scalar local state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopProgram {
    pub symbol: String,
    pub file: String,
    pub span: SourceSpan,
    /// Symbolic inputs (function parameters), fixed for the run.
    pub params: Vec<ScalarParam>,
    /// Loop-carried scalar locals (written by init and/or body).
    pub state_vars: Vec<ScalarParam>,
    /// Statements before the loop.
    pub init: Vec<Stmt>,
    /// Loop guard over params + state vars.
    pub guard: Expr,
    /// Loop body statements (no nested loops, no `return`).
    pub body: Vec<Stmt>,
    /// Tail expression evaluated in the exit state (`out`).
    pub tail: Expr,
    pub return_type: ScalarType,
    pub body_digest: String,
    pub profile: String,
}

impl LoopProgram {
    /// Every modelled variable: inputs first, then loop state.
    #[must_use]
    pub fn variables(&self) -> Vec<ScalarParam> {
        let mut vars = self.params.clone();
        vars.extend(self.state_vars.iter().cloned());
        vars
    }

    fn state_names(&self) -> Vec<String> {
        self.state_vars.iter().map(|v| v.name.clone()).collect()
    }
}

/// Stable logical states of a loop check. Partial correctness and
/// proved termination are distinct states by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopState {
    /// All partial VCs plus the separate termination axis proved.
    ProvedInModel,
    /// Initiation/preservation/exit proved for every iteration;
    /// termination NOT proved (see `pending`/`termination`).
    PartialCorrectnessProved,
    /// Bounded prefixes clean and exit reached within `k` over the
    /// modelled domain; no inductive promotion claimed.
    Bounded,
    /// A replayed concrete execution violates a named obligation.
    RefutedInModel,
    /// Checked to `k`, but the guard is still reachable at `k` for
    /// some modelled input: the unwinding is insufficient.
    InsufficientBound,
    /// A decisive query was undecided (timeout/unknown).
    Open,
    /// No modelled input satisfies the precondition/init path.
    Vacuous,
    /// The solver build carries no real backend.
    Unsupported,
    /// Malformed spec/program, backend failure, or a witness that
    /// does not replay.
    Failed,
    /// Witness replay panicked on checked overflow.
    Overflow,
}

impl LoopState {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::ProvedInModel => "proved_in_model",
            Self::PartialCorrectnessProved => "partial_correctness_proved",
            Self::Bounded => "bounded",
            Self::RefutedInModel => "refuted_in_model",
            Self::InsufficientBound => "insufficient_bound",
            Self::Open => "open",
            Self::Vacuous => "vacuous",
            Self::Unsupported => "unsupported",
            Self::Failed => "failed",
            Self::Overflow => "overflow",
        }
    }
}

/// The termination axis, deliberately separate from partial
/// correctness. `Proved` requires the declared variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminationState {
    Proved,
    Refuted {
        witness: BTreeMap<String, String>,
    },
    /// A termination obligation is still open (exact name in the
    /// report's `pending` list); termination is not claimed.
    NotProved {
        reason: String,
    },
    NotApplicable {
        reason: String,
    },
}

impl TerminationState {
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::Refuted { .. } => "refuted",
            Self::NotProved { .. } => "not_proved",
            Self::NotApplicable { .. } => "not_applicable",
        }
    }
}

/// One effective query (or replay-free outcome) of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopCheck {
    /// `feasibility`, `initiation`, `preservation`, `exit`,
    /// `variant_nonneg`, `variant_decrease`, `bmc_invariant`,
    /// `bmc_exit`, `bmc_guard_at_bound`, `replay`, `validation`.
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<usize>,
    /// `sat`, `unsat`, `unknown` or `not_run`.
    pub verdict: String,
    pub detail: String,
}

/// The loop-check report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopReport {
    pub symbol: String,
    pub harness: String,
    pub profile: String,
    pub target: String,
    pub backend: String,
    pub body_digest: String,
    /// `inductive` or `bounded(k=N)` — the declared scope of any
    /// positive claim in this report.
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound: Option<usize>,
    /// Normalized SMT-LIB2 for the deepest/decisive query.
    pub formula: String,
    pub assumptions: Vec<String>,
    pub state: LoopState,
    pub termination: TerminationState,
    /// Exact unproved obligations (e.g. `termination:variant_decrease`)
    /// so a pending goal is attributable, never silent.
    pub pending: Vec<String>,
    pub confidence_basis: ConfidenceBasis,
    pub checks: Vec<LoopCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<BTreeMap<String, String>>,
    pub diagnostics: Vec<String>,
    pub evidence: BmcEvidence,
    /// Init/body symbolic path counts jointed per mode.
    pub init_paths: usize,
    pub body_paths: usize,
}

/// The loop specification: contract texts already parsed to `Expr`s
/// over params + state vars (`out` only in `post`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopSpec {
    pub harness: String,
    /// `None` = inductive mode; `Some(k)` = bounded mode, k ≤ 16.
    pub bound: Option<usize>,
    pub pre: Expr,
    pub pre_text: String,
    pub invariant: Expr,
    pub invariant_text: String,
    /// Termination variant expression; `None` leaves termination
    /// pending by construction.
    pub variant: Option<Expr>,
    pub variant_text: Option<String>,
    pub post: Expr,
    pub post_text: String,
}

fn and2(a: Expr, b: Expr) -> Expr {
    Expr::bin(BinOpKind::And, a, b, None)
}

fn and_all(exprs: &[Expr]) -> Expr {
    let mut iter = exprs.iter().cloned();
    let first = iter.next().unwrap_or(Expr::Bool(true));
    iter.fold(first, and2)
}

fn substitute_state(expr: &Expr, state: &BTreeMap<String, Expr>) -> Expr {
    expr.substitute(&|name| state.get(name).cloned())
}

/// One symbolic execution path of a statement block.
#[derive(Clone)]
struct SymPath {
    condition: Expr,
    guards: Vec<Expr>,
    env: BTreeMap<String, Expr>,
    returned: bool,
}

fn exec_paths(
    stmts: &[Stmt],
    env: &BTreeMap<String, Expr>,
    condition: Expr,
    guards: Vec<Expr>,
    out: &mut Vec<SymPath>,
) {
    if stmts.is_empty() {
        out.push(SymPath {
            condition,
            guards,
            env: env.clone(),
            returned: false,
        });
        return;
    }
    match &stmts[0] {
        Stmt::Let { name, expr } | Stmt::Assign { name, expr } => {
            let mut next_guards = guards.clone();
            let value = expand(expr, env, &mut next_guards);
            let mut next_env = env.clone();
            next_env.insert(name.clone(), value);
            exec_paths(&stmts[1..], &next_env, condition, next_guards, out);
        }
        Stmt::Return(_) => out.push(SymPath {
            condition,
            guards,
            env: env.clone(),
            returned: true,
        }),
        // A modelled raise terminates the path like a return. Loop
        // programs come from the Rust loop frontend, which never
        // produces `Raise`; this arm only keeps the match total.
        Stmt::Raise { .. } => out.push(SymPath {
            condition,
            guards,
            env: env.clone(),
            returned: true,
        }),
        Stmt::If { cond, then, else_ } => {
            let mut then_guards = guards.clone();
            let c = expand(cond, env, &mut then_guards);
            let mut rest = then.clone();
            rest.extend_from_slice(&stmts[1..]);
            exec_paths(
                &rest,
                env,
                and2(condition.clone(), c.clone()),
                then_guards,
                out,
            );
            let mut rest = else_.clone();
            rest.extend_from_slice(&stmts[1..]);
            exec_paths(
                &rest,
                env,
                and2(condition, Expr::Not(Box::new(c))),
                guards,
                out,
            );
        }
    }
}

fn path_antecedent(path: &SymPath) -> Expr {
    let mut conjunct = path.condition.clone();
    for guard in &path.guards {
        conjunct = and2(conjunct, guard.clone());
    }
    conjunct
}

fn identity_env(prog: &LoopProgram) -> BTreeMap<String, Expr> {
    prog.variables()
        .iter()
        .map(|v| (v.name.clone(), Expr::Var(v.name.clone())))
        .collect()
}

fn state_exprs_of(prog: &LoopProgram, env: &BTreeMap<String, Expr>) -> BTreeMap<String, Expr> {
    prog.state_vars
        .iter()
        .filter_map(|v| env.get(&v.name).map(|e| (v.name.clone(), e.clone())))
        .collect()
}

fn unknown_vars(expr: &Expr, allowed: &BTreeSet<String>, allow_out: bool, out: &mut Vec<String>) {
    for v in expr.variables() {
        if !(allowed.contains(&v) || out.contains(&v) || allow_out && v == "out") {
            out.push(v);
        }
    }
}

// ----- concrete evaluation / replay (lowered IR only) -----

fn parse_model_value(text: &str) -> Option<i128> {
    let t = text.trim();
    if let Some(inner) = t.strip_prefix("(- ").and_then(|s| s.strip_suffix(')')) {
        inner.trim().parse::<i128>().ok().map(|v| -v)
    } else {
        t.parse::<i128>().ok()
    }
}

fn eval_int_spec(expr: &Expr, env: &BTreeMap<String, i128>) -> Option<i128> {
    match expr {
        Expr::Int(v) => Some(*v),
        Expr::Bool(b) => Some(i128::from(*b)),
        Expr::Var(name) => env.get(name).copied(),
        Expr::Not(inner) => eval_bool_spec(inner, env).map(|b| i128::from(!b)),
        Expr::Neg(inner) => eval_int_spec(inner, env)?.checked_neg(),
        Expr::If { cond, then, else_ } => {
            if eval_bool_spec(cond, env)? {
                eval_int_spec(then, env)
            } else {
                eval_int_spec(else_, env)
            }
        }
        Expr::BinOp { op, lhs, rhs, .. } => {
            let l = eval_int_spec(lhs, env)?;
            let r = eval_int_spec(rhs, env)?;
            Some(match op {
                BinOpKind::Add | BinOpKind::SatAdd => l.checked_add(r)?,
                BinOpKind::Sub | BinOpKind::SatSub => l.checked_sub(r)?,
                BinOpKind::Mul => l.checked_mul(r)?,
                BinOpKind::Eq => i128::from(l == r),
                BinOpKind::Ne => i128::from(l != r),
                BinOpKind::Lt => i128::from(l < r),
                BinOpKind::Le => i128::from(l <= r),
                BinOpKind::Gt => i128::from(l > r),
                BinOpKind::Ge => i128::from(l >= r),
                BinOpKind::And => i128::from(l != 0 && r != 0),
                BinOpKind::Or => i128::from(l != 0 || r != 0),
            })
        }
    }
}

fn eval_bool_spec(expr: &Expr, env: &BTreeMap<String, i128>) -> Option<bool> {
    match expr {
        Expr::Bool(b) => Some(*b),
        Expr::BinOp {
            op: BinOpKind::And,
            lhs,
            rhs,
            ..
        } => Some(eval_bool_spec(lhs, env)? && eval_bool_spec(rhs, env)?),
        Expr::BinOp {
            op: BinOpKind::Or,
            lhs,
            rhs,
            ..
        } => Some(eval_bool_spec(lhs, env)? || eval_bool_spec(rhs, env)?),
        Expr::Not(inner) => eval_bool_spec(inner, env).map(|b| !b),
        Expr::If { cond, then, else_ } => {
            if eval_bool_spec(cond, env)? {
                eval_bool_spec(then, env)
            } else {
                eval_bool_spec(else_, env)
            }
        }
        _ => eval_int_spec(expr, env).map(|v| v != 0),
    }
}

fn seed_env(prog: &LoopProgram, inputs: &BTreeMap<String, i128>) -> BTreeMap<String, Value> {
    let mut env: BTreeMap<String, Value> = BTreeMap::new();
    for param in prog.variables() {
        let value = inputs.get(&param.name).copied().unwrap_or(0);
        env.insert(param.name.clone(), Value::Int(value, param.ty.clone()));
    }
    env
}

fn ints_of(env: &BTreeMap<String, Value>) -> BTreeMap<String, i128> {
    env.iter().map(|(k, v)| (k.clone(), v.as_int())).collect()
}

/// Concrete run of the lowered loop program (the authorized replay
/// oracle — never the analyzed source). `# Errors` from
/// [`EvalError`]: checked overflow is a panic outcome.
pub fn eval_loop_concrete(
    prog: &LoopProgram,
    inputs: &BTreeMap<String, i128>,
    max_iterations: usize,
) -> Result<(BTreeMap<String, i128>, i128, usize), EvalError> {
    let mut env = seed_env(prog, inputs);
    match exec_block(&prog.init, &mut env)? {
        super::eval::Flow::Continue => {}
        super::eval::Flow::Return(_) => {
            return Err(EvalError::Unsupported(
                "return inside loop init".to_string(),
            ));
        }
        super::eval::Flow::Raise(exception) => {
            return Err(EvalError::Raised { exception });
        }
    }
    let mut iterations = 0usize;
    while eval_expr(&prog.guard, &env)?.as_bool() {
        if iterations >= max_iterations {
            return Err(EvalError::Unsupported(format!(
                "iteration cap {max_iterations} exceeded (loop may not terminate)"
            )));
        }
        match exec_block(&prog.body, &mut env)? {
            super::eval::Flow::Continue => {}
            super::eval::Flow::Return(_) => {
                return Err(EvalError::Unsupported(
                    "return inside loop body".to_string(),
                ));
            }
            super::eval::Flow::Raise(exception) => {
                return Err(EvalError::Raised { exception });
            }
        }
        iterations += 1;
    }
    let state = ints_of(&env);
    let out = eval_expr(&prog.tail, &env)?.as_int();
    Ok((state, out, iterations))
}

/// Concrete prefix state: after init plus at most `steps` taken
/// iterations (fewer when the guard goes false earlier).
fn concrete_prefix(
    prog: &LoopProgram,
    inputs: &BTreeMap<String, i128>,
    steps: usize,
) -> Result<BTreeMap<String, i128>, EvalError> {
    let mut env = seed_env(prog, inputs);
    match exec_block(&prog.init, &mut env)? {
        super::eval::Flow::Continue => {}
        super::eval::Flow::Return(_) => {
            return Err(EvalError::Unsupported(
                "return inside loop init".to_string(),
            ));
        }
        super::eval::Flow::Raise(exception) => {
            return Err(EvalError::Raised { exception });
        }
    }
    for _ in 0..steps {
        if !eval_expr(&prog.guard, &env)?.as_bool() {
            break;
        }
        match exec_block(&prog.body, &mut env)? {
            super::eval::Flow::Continue => {}
            super::eval::Flow::Return(_) => {
                return Err(EvalError::Unsupported(
                    "return inside loop body".to_string(),
                ));
            }
            super::eval::Flow::Raise(exception) => {
                return Err(EvalError::Raised { exception });
            }
        }
    }
    Ok(ints_of(&env))
}

enum ReplayVerdict {
    Confirmed,
    Mismatch,
    Overflow { operation: String, width: String },
    Failed { reason: String },
}

fn model_inputs(
    prog: &LoopProgram,
    model: &BTreeMap<String, String>,
    names: &[String],
) -> Result<BTreeMap<String, i128>, String> {
    let mut out = BTreeMap::new();
    for name in names {
        match model.get(name).and_then(|v| parse_model_value(v)) {
            Some(v) => {
                out.insert(name.clone(), v);
            }
            None => {
                let _ = prog;
                return Err(format!("solver model has no value for `{name}`"));
            }
        }
    }
    Ok(out)
}

fn replay_outcome(result: Result<(), EvalError>) -> ReplayVerdict {
    match result {
        Ok(()) => ReplayVerdict::Confirmed,
        Err(EvalError::PanicOverflow { operation, width }) => {
            ReplayVerdict::Overflow { operation, width }
        }
        Err(EvalError::MissingVariable(name)) => ReplayVerdict::Failed {
            reason: format!("replay missing variable `{name}`"),
        },
        Err(EvalError::Unsupported(reason)) => ReplayVerdict::Failed { reason },
        Err(EvalError::Raised { exception }) => ReplayVerdict::Failed {
            reason: format!("replay raised modelled exception `{exception}`"),
        },
    }
}

/// Confirm-attempt for one refuted obligation over a concrete env.
fn confirm(
    prog: &LoopProgram,
    spec: &LoopSpec,
    kind: &str,
    env: &BTreeMap<String, i128>,
) -> ReplayVerdict {
    // Guard/step semantics shared by preservation + variant kinds.
    let step_once = |env_in: &BTreeMap<String, i128>| -> Result<BTreeMap<String, i128>, EvalError> {
        let mut venv = seed_env(prog, env_in);
        match exec_block(&prog.body, &mut venv)? {
            super::eval::Flow::Continue => Ok(ints_of(&venv)),
            super::eval::Flow::Return(_) => Err(EvalError::Unsupported(
                "return inside loop body".to_string(),
            )),
            super::eval::Flow::Raise(exception) => Err(EvalError::Raised { exception }),
        }
    };
    let result: Result<(), EvalError> = (|| match kind {
        "initiation" => {
            let state = concrete_prefix(prog, env, 0)?;
            if eval_bool_spec(&spec.invariant, &state) == Some(false) {
                Ok(())
            } else {
                Err(EvalError::Unsupported("mismatch".to_string()))
            }
        }
        "preservation" => {
            if eval_bool_spec(&spec.invariant, env) != Some(true)
                || eval_bool_spec(&prog.guard, env) != Some(true)
            {
                return Err(EvalError::Unsupported("mismatch".to_string()));
            }
            let next = step_once(env)?;
            if eval_bool_spec(&spec.invariant, &next) == Some(false) {
                Ok(())
            } else {
                Err(EvalError::Unsupported("mismatch".to_string()))
            }
        }
        "exit" | "bmc_exit" => {
            if eval_bool_spec(&prog.guard, env) != Some(false) {
                return Err(EvalError::Unsupported("mismatch".to_string()));
            }
            let venv = seed_env(prog, env);
            let out = eval_expr(&prog.tail, &venv)?.as_int();
            let mut post_env = env.clone();
            post_env.insert("out".to_string(), out);
            if eval_bool_spec(&spec.post, &post_env) == Some(false) {
                Ok(())
            } else {
                Err(EvalError::Unsupported("mismatch".to_string()))
            }
        }
        "variant_nonneg" => {
            let Some(variant) = spec.variant.as_ref() else {
                return Err(EvalError::Unsupported(
                    "variant kind without variant".to_string(),
                ));
            };
            if eval_bool_spec(&spec.invariant, env) == Some(true)
                && eval_bool_spec(&prog.guard, env) == Some(true)
                && eval_int_spec(variant, env).is_some_and(|v| v < 0)
            {
                Ok(())
            } else {
                Err(EvalError::Unsupported("mismatch".to_string()))
            }
        }
        "variant_decrease" => {
            let Some(variant) = spec.variant.as_ref() else {
                return Err(EvalError::Unsupported(
                    "variant kind without variant".to_string(),
                ));
            };
            if eval_bool_spec(&spec.invariant, env) != Some(true)
                || eval_bool_spec(&prog.guard, env) != Some(true)
            {
                return Err(EvalError::Unsupported("mismatch".to_string()));
            }
            let cur = eval_int_spec(variant, env)
                .ok_or_else(|| EvalError::Unsupported("missing variant".to_string()))?;
            let next_env = step_once(env)?;
            let next = eval_int_spec(variant, &next_env)
                .ok_or_else(|| EvalError::Unsupported("missing variant".to_string()))?;
            if next >= cur {
                Ok(())
            } else {
                Err(EvalError::Unsupported("mismatch".to_string()))
            }
        }
        _ => Err(EvalError::Unsupported(format!(
            "no replay for kind `{kind}`"
        ))),
    })();
    match result {
        Ok(()) => ReplayVerdict::Confirmed,
        Err(EvalError::Unsupported(reason)) if reason == "mismatch" => ReplayVerdict::Mismatch,
        other => replay_outcome(other),
    }
}

// ----- solver queries -----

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

enum VcResult {
    Proved,
    Refuted(BTreeMap<String, String>),
    Open(String),
    Unsupported(String),
    Backend(String),
}

fn run_vc(
    solver: &dyn SmtSolver,
    vars: &[ScalarParam],
    antecedent: &[Expr],
    negated: &Expr,
    timeout_ms: u64,
) -> VcResult {
    let mut assertions = antecedent.to_vec();
    assertions.push(negated.clone());
    match run_query(solver, vars, &assertions, timeout_ms) {
        Query::Unsat => VcResult::Proved,
        Query::Sat(model) => VcResult::Refuted(model),
        Query::Unknown(reason) => VcResult::Open(reason),
        Query::CapabilityMissing(msg) => VcResult::Unsupported(msg),
        Query::Backend(msg) => VcResult::Backend(msg),
    }
}

/// Replay a refutation witness; `Some((state, diagnostic))` means
/// the run must stop with that state.
fn handle_refutation(
    report: &mut LoopReport,
    prog: &LoopProgram,
    spec: &LoopSpec,
    kind: &str,
    name: &str,
    model: &BTreeMap<String, String>,
    env_names: &[String],
) -> Option<(LoopState, String)> {
    report.witness = Some(model.clone());
    let env = match model_inputs(prog, model, env_names) {
        Ok(env) => env,
        Err(reason) => {
            report.checks.push(LoopCheck {
                kind: "replay".to_string(),
                name: name.to_string(),
                step: None,
                verdict: "not_run".to_string(),
                detail: reason.clone(),
            });
            return Some((
                LoopState::Failed,
                format!(
                    "solver witness could not be replayed, so no refutation is published: {reason}"
                ),
            ));
        }
    };
    // Bounded invariant refutations arrive as a prefix state, not a
    // one-step state: confirm against the invariant directly.
    let verdict = if kind == "bmc_invariant" {
        if eval_bool_spec(&spec.invariant, &env) == Some(false) {
            ReplayVerdict::Confirmed
        } else {
            ReplayVerdict::Mismatch
        }
    } else {
        confirm(prog, spec, kind, &env)
    };
    match verdict {
        ReplayVerdict::Confirmed => {
            report.checks.push(LoopCheck {
                kind: "replay".to_string(),
                name: name.to_string(),
                step: None,
                verdict: "sat".to_string(),
                detail: "reproduced".to_string(),
            });
            Some((
                LoopState::RefutedInModel,
                format!("{kind} obligation `{name}` violated; trace reproduced by concrete replay"),
            ))
        }
        ReplayVerdict::Mismatch => {
            report.checks.push(LoopCheck {
                kind: "replay".to_string(),
                name: name.to_string(),
                step: None,
                verdict: "not_run".to_string(),
                detail: "mismatch".to_string(),
            });
            Some((
                LoopState::Failed,
                "solver witness did not reproduce under concrete replay; no refutation is published"
                    .to_string(),
            ))
        }
        ReplayVerdict::Overflow { operation, width } => {
            report.checks.push(LoopCheck {
                kind: "replay".to_string(),
                name: name.to_string(),
                step: None,
                verdict: "sat".to_string(),
                detail: "overflow".to_string(),
            });
            Some((
                LoopState::Overflow,
                format!(
                    "witness replay panicked: checked `{operation}` overflowed {width}; the counterexample is an overflow, not an assertion violation"
                ),
            ))
        }
        ReplayVerdict::Failed { reason } => {
            report.checks.push(LoopCheck {
                kind: "replay".to_string(),
                name: name.to_string(),
                step: None,
                verdict: "not_run".to_string(),
                detail: reason.clone(),
            });
            Some((
                LoopState::Failed,
                format!(
                    "solver witness could not be replayed, so no refutation is published: {reason}"
                ),
            ))
        }
    }
}

fn finish(
    report: &mut LoopReport,
    state: LoopState,
    basis: ConfidenceBasis,
    diagnostic: Option<String>,
) -> LoopReport {
    report.state = state;
    report.confidence_basis = basis;
    if let Some(d) = diagnostic {
        report.diagnostics.push(d);
    }
    report.clone()
}

fn record(report: &mut LoopReport, kind: &str, name: &str, verdict: &str, detail: &str) {
    report.checks.push(LoopCheck {
        kind: kind.to_string(),
        name: name.to_string(),
        step: None,
        verdict: verdict.to_string(),
        detail: detail.to_string(),
    });
}

/// Check `prog` under `spec` through `solver` (see module docs).
///
/// # Panics
/// Never. Malformed specs/programs, solver failures and undecided
/// queries become report states with the pending obligations named.
#[must_use]
pub fn check_loop(
    prog: &LoopProgram,
    spec: &LoopSpec,
    solver: &dyn SmtSolver,
    target: &str,
    timeout_ms: u64,
) -> LoopReport {
    let vars = prog.variables();
    let var_names: Vec<String> = vars.iter().map(|v| v.name.clone()).collect();
    let state_names = prog.state_names();
    let param_names: Vec<String> = prog.params.iter().map(|v| v.name.clone()).collect();
    let scope = match spec.bound {
        None => "inductive".to_string(),
        Some(k) => format!("bounded(k={k})"),
    };
    let mut report = LoopReport {
        symbol: prog.symbol.clone(),
        harness: spec.harness.clone(),
        profile: prog.profile.clone(),
        target: target.to_string(),
        backend: solver.name().to_string(),
        body_digest: prog.body_digest.clone(),
        scope: scope.clone(),
        bound: spec.bound,
        formula: String::new(),
        assumptions: vars.iter().map(bound_assumption).collect(),
        state: LoopState::Failed,
        termination: TerminationState::NotApplicable {
            reason: "check did not reach the termination axis".to_string(),
        },
        pending: Vec::new(),
        confidence_basis: ConfidenceBasis::None,
        checks: Vec::new(),
        witness: None,
        diagnostics: Vec::new(),
        evidence: BmcEvidence::default(),
        init_paths: 0,
        body_paths: 0,
    };
    report.assumptions.push(format!("pre: {}", spec.pre_text));
    report
        .assumptions
        .push(format!("invariant: {}", spec.invariant_text));
    if let Some(text) = &spec.variant_text {
        report.assumptions.push(format!("variant: {text}"));
    }
    report.assumptions.push(format!("post: {}", spec.post_text));

    // ----- symbolic paths -----
    let identity = identity_env(prog);
    let mut init_paths: Vec<SymPath> = Vec::new();
    exec_paths(
        &prog.init,
        &identity,
        Expr::Bool(true),
        Vec::new(),
        &mut init_paths,
    );
    let mut body_paths: Vec<SymPath> = Vec::new();
    exec_paths(
        &prog.body,
        &identity,
        Expr::Bool(true),
        Vec::new(),
        &mut body_paths,
    );
    report.init_paths = init_paths.len();
    report.body_paths = body_paths.len();
    let mut tail_guards: Vec<Expr> = Vec::new();
    let tail_expr = expand(&prog.tail, &identity, &mut tail_guards);

    // ----- validation (Failed, never a guessed interpretation) -----
    let mut validation: Option<String> = None;
    if prog.state_vars.is_empty() {
        validation = Some("loop program declares no state variables".to_string());
    } else if matches!(spec.bound, Some(0)) || spec.bound.is_some_and(|k| k > LOOP_MAX_BOUND) {
        validation = Some(format!(
            "bound {:?} outside supported unwinding range 1..={LOOP_MAX_BOUND}",
            spec.bound
        ));
    } else if init_paths.iter().any(|p| p.returned) || body_paths.iter().any(|p| p.returned) {
        validation =
            Some("`return` inside loop init/body is outside the rust-loop-v1 profile".to_string());
    } else if spec.bound.is_some() && (init_paths.len() != 1 || body_paths.len() != 1) {
        validation = Some(format!(
            "bounded mode unwinds a single init/body path (found {} init, {} body paths); use inductive mode for branching bodies",
            init_paths.len(),
            body_paths.len()
        ));
    } else {
        let allowed: BTreeSet<String> = var_names.iter().cloned().collect();
        let mut unknown: Vec<String> = Vec::new();
        unknown_vars(&spec.pre, &allowed, false, &mut unknown);
        unknown_vars(&spec.invariant, &allowed, false, &mut unknown);
        if let Some(variant) = &spec.variant {
            unknown_vars(variant, &allowed, false, &mut unknown);
        }
        unknown_vars(&spec.post, &allowed, true, &mut unknown);
        unknown_vars(&prog.guard, &allowed, false, &mut unknown);
        unknown_vars(&prog.tail, &allowed, false, &mut unknown);
        if !unknown.is_empty() {
            validation = Some(format!(
                "spec/program mentions unknown variable(s): {}",
                unknown.join(", ")
            ));
        }
    }
    if let Some(reason) = validation {
        record(&mut report, "validation", "spec", "not_run", &reason);
        report.pending = vec![
            "initiation".to_string(),
            "preservation".to_string(),
            "exit".to_string(),
            "termination:variant_nonneg".to_string(),
            "termination:variant_decrease".to_string(),
        ];
        return finish(
            &mut report,
            LoopState::Failed,
            ConfidenceBasis::None,
            Some(reason),
        );
    }

    match spec.bound {
        Some(k) => check_bounded(
            prog,
            spec,
            solver,
            timeout_ms,
            &mut report,
            &init_paths,
            &body_paths,
            &tail_expr,
            &tail_guards,
            k,
        ),
        None => check_inductive(
            prog,
            spec,
            solver,
            timeout_ms,
            &mut report,
            &vars,
            &var_names,
            &state_names,
            &param_names,
            &init_paths,
            &body_paths,
            &tail_expr,
            &tail_guards,
        ),
    }
}

// ----- inductive mode -----

#[allow(clippy::too_many_arguments)]
fn check_inductive(
    prog: &LoopProgram,
    spec: &LoopSpec,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
    report: &mut LoopReport,
    vars: &[ScalarParam],
    _var_names: &[String],
    _state_names: &[String],
    param_names: &[String],
    init_paths: &[SymPath],
    body_paths: &[SymPath],
    tail_expr: &Expr,
    tail_guards: &[Expr],
) -> LoopReport {
    let all_names: Vec<String> = vars.iter().map(|v| v.name.clone()).collect();
    // feasibility: Pre ∧ init-paths satisfiable?
    let init_disj = init_paths
        .iter()
        .map(path_antecedent)
        .fold(None::<Expr>, |acc, e| {
            Some(acc.map_or(e.clone(), |a| Expr::bin(BinOpKind::Or, a, e, None)))
        })
        .unwrap_or(Expr::Bool(false));
    match run_query(
        solver,
        vars,
        &[spec.pre.clone(), init_disj.clone()],
        timeout_ms,
    ) {
        Query::Sat(_) => record(
            report,
            "feasibility",
            "init",
            "sat",
            "modelled initial state exists",
        ),
        Query::Unsat => {
            record(
                report,
                "feasibility",
                "init",
                "unsat",
                "no modelled initial state",
            );
            let detail = match run_query(solver, vars, std::slice::from_ref(&spec.pre), timeout_ms)
            {
                Query::Unsat => "precondition admits no modelled input",
                _ => "initial path infeasible under the precondition (branch/overflow guards)",
            };
            report.pending = vec![
                "initiation".to_string(),
                "preservation".to_string(),
                "exit".to_string(),
            ];
            return finish(
                report,
                LoopState::Vacuous,
                ConfidenceBasis::ExhaustiveModel,
                Some(detail.to_string()),
            );
        }
        Query::Unknown(reason) => {
            record(report, "feasibility", "init", "unknown", &reason);
            report.pending = vec!["feasibility".to_string()];
            return finish(
                report,
                LoopState::Open,
                ConfidenceBasis::None,
                Some(format!("feasibility undecided: {reason}")),
            );
        }
        Query::CapabilityMissing(msg) => {
            record(report, "feasibility", "init", "not_run", &msg);
            return finish(
                report,
                LoopState::Unsupported,
                ConfidenceBasis::None,
                Some(format!("solver capability missing: {msg}")),
            );
        }
        Query::Backend(msg) => {
            record(report, "feasibility", "init", "not_run", &msg);
            return finish(
                report,
                LoopState::Failed,
                ConfidenceBasis::None,
                Some(format!("solver backend failure: {msg}")),
            );
        }
    }

    // initiation per init path
    for (idx, path) in init_paths.iter().enumerate() {
        let name = format!("initiation@{idx}");
        let mut ante = vec![spec.pre.clone(), path_antecedent(path)];
        let next_state = state_exprs_of(prog, &path.env);
        let neg = Expr::Not(Box::new(substitute_state(&spec.invariant, &next_state)));
        match run_vc(solver, vars, &ante, &neg, timeout_ms) {
            VcResult::Proved => record(report, "initiation", &name, "unsat", "holds"),
            VcResult::Open(reason) => {
                record(report, "initiation", &name, "unknown", &reason);
                report.pending = vec![name.clone()];
                return finish(
                    report,
                    LoopState::Open,
                    ConfidenceBasis::None,
                    Some(format!("{name} undecided: {reason}")),
                );
            }
            VcResult::Unsupported(msg) => {
                record(report, "initiation", &name, "not_run", &msg);
                return finish(
                    report,
                    LoopState::Unsupported,
                    ConfidenceBasis::None,
                    Some(format!("solver capability missing: {msg}")),
                );
            }
            VcResult::Backend(msg) => {
                record(report, "initiation", &name, "not_run", &msg);
                return finish(
                    report,
                    LoopState::Failed,
                    ConfidenceBasis::None,
                    Some(format!("solver backend failure: {msg}")),
                );
            }
            VcResult::Refuted(model) => {
                record(report, "initiation", &name, "sat", "witness found");
                ante.clear();
                match handle_refutation(
                    report,
                    prog,
                    spec,
                    "initiation",
                    &name,
                    &model,
                    param_names,
                ) {
                    Some((state, diag)) => {
                        report.pending = vec![name.clone()];
                        return finish(report, state, ConfidenceBasis::SatisfyingModel, Some(diag));
                    }
                    None => unreachable!("refutation always stops the run"),
                }
            }
        }
    }

    // preservation per body path
    for (idx, path) in body_paths.iter().enumerate() {
        let name = format!("preservation@{idx}");
        let ante = vec![
            spec.pre.clone(),
            spec.invariant.clone(),
            prog.guard.clone(),
            path_antecedent(path),
        ];
        let next_state = state_exprs_of(prog, &path.env);
        let neg = Expr::Not(Box::new(substitute_state(&spec.invariant, &next_state)));
        match run_vc(solver, vars, &ante, &neg, timeout_ms) {
            VcResult::Proved => record(report, "preservation", &name, "unsat", "holds"),
            VcResult::Open(reason) => {
                record(report, "preservation", &name, "unknown", &reason);
                report.pending = vec![name.clone()];
                return finish(
                    report,
                    LoopState::Open,
                    ConfidenceBasis::None,
                    Some(format!("{name} undecided: {reason}")),
                );
            }
            VcResult::Unsupported(msg) => {
                record(report, "preservation", &name, "not_run", &msg);
                return finish(
                    report,
                    LoopState::Unsupported,
                    ConfidenceBasis::None,
                    Some(format!("solver capability missing: {msg}")),
                );
            }
            VcResult::Backend(msg) => {
                record(report, "preservation", &name, "not_run", &msg);
                return finish(
                    report,
                    LoopState::Failed,
                    ConfidenceBasis::None,
                    Some(format!("solver backend failure: {msg}")),
                );
            }
            VcResult::Refuted(model) => {
                record(report, "preservation", &name, "sat", "witness found");
                match handle_refutation(
                    report,
                    prog,
                    spec,
                    "preservation",
                    &name,
                    &model,
                    &all_names,
                ) {
                    Some((state, diag)) => {
                        report.pending = vec![name.clone()];
                        return finish(report, state, ConfidenceBasis::SatisfyingModel, Some(diag));
                    }
                    None => unreachable!("refutation always stops the run"),
                }
            }
        }
    }

    // exit postcondition (generic exit state)
    {
        let mut ante = vec![
            spec.pre.clone(),
            spec.invariant.clone(),
            Expr::Not(Box::new(prog.guard.clone())),
        ];
        ante.extend(tail_guards.iter().cloned());
        let post_at = spec.post.substitute(&|name| {
            if name == "out" {
                Some(tail_expr.clone())
            } else {
                None
            }
        });
        let neg = Expr::Not(Box::new(post_at));
        report.formula = build_query(vars, &[and_all(&ante), neg.clone()]);
        match run_vc(solver, vars, &ante, &neg, timeout_ms) {
            VcResult::Proved => record(report, "exit", "exit_post", "unsat", "holds"),
            VcResult::Open(reason) => {
                record(report, "exit", "exit_post", "unknown", &reason);
                report.pending = vec!["exit_post".to_string()];
                return finish(
                    report,
                    LoopState::Open,
                    ConfidenceBasis::None,
                    Some(format!("exit_post undecided: {reason}")),
                );
            }
            VcResult::Unsupported(msg) => {
                record(report, "exit", "exit_post", "not_run", &msg);
                return finish(
                    report,
                    LoopState::Unsupported,
                    ConfidenceBasis::None,
                    Some(format!("solver capability missing: {msg}")),
                );
            }
            VcResult::Backend(msg) => {
                record(report, "exit", "exit_post", "not_run", &msg);
                return finish(
                    report,
                    LoopState::Failed,
                    ConfidenceBasis::None,
                    Some(format!("solver backend failure: {msg}")),
                );
            }
            VcResult::Refuted(model) => {
                record(report, "exit", "exit_post", "sat", "witness found");
                match handle_refutation(report, prog, spec, "exit", "exit_post", &model, &all_names)
                {
                    Some((state, diag)) => {
                        report.pending = vec!["exit_post".to_string()];
                        return finish(report, state, ConfidenceBasis::SatisfyingModel, Some(diag));
                    }
                    None => unreachable!("refutation always stops the run"),
                }
            }
        }
    }

    // ----- termination axis (separate) -----
    let Some(variant) = &spec.variant else {
        report.termination = TerminationState::NotProved {
            reason: "no variant declared: termination obligations variant_nonneg and variant_decrease are pending; partial correctness alone never proves termination".to_string(),
        };
        report.pending = vec![
            "termination:variant_nonneg".to_string(),
            "termination:variant_decrease".to_string(),
        ];
        report.scope = "inductive (partial correctness only; termination not proved)".to_string();
        return finish(
            report,
            LoopState::PartialCorrectnessProved,
            ConfidenceBasis::ExhaustiveModel,
            Some("initiation, preservation and exit hold for every iteration if the loop exits; termination is NOT proved (no variant declared)".to_string()),
        );
    };

    // variant_nonneg: Pre ∧ Inv ∧ guard ⇒ variant ≥ 0
    let ante = vec![spec.pre.clone(), spec.invariant.clone(), prog.guard.clone()];
    let neg_nonneg = Expr::Not(Box::new(Expr::bin(
        BinOpKind::Ge,
        variant.clone(),
        Expr::Int(0),
        None,
    )));
    match run_vc(solver, vars, &ante, &neg_nonneg, timeout_ms) {
        VcResult::Proved => record(report, "variant_nonneg", "variant_nonneg", "unsat", "holds"),
        VcResult::Open(reason) => {
            record(
                report,
                "variant_nonneg",
                "variant_nonneg",
                "unknown",
                &reason,
            );
            report.termination = TerminationState::NotProved {
                reason: format!("variant_nonneg undecided: {reason}"),
            };
            report.pending = vec![
                "termination:variant_nonneg".to_string(),
                "termination:variant_decrease".to_string(),
            ];
            return finish(
                report,
                LoopState::PartialCorrectnessProved,
                ConfidenceBasis::ExhaustiveModel,
                Some(format!(
                    "partial correctness proved; termination not proved: variant_nonneg undecided ({reason})"
                )),
            );
        }
        VcResult::Unsupported(msg) => {
            record(report, "variant_nonneg", "variant_nonneg", "not_run", &msg);
            return finish(
                report,
                LoopState::Unsupported,
                ConfidenceBasis::None,
                Some(format!("solver capability missing: {msg}")),
            );
        }
        VcResult::Backend(msg) => {
            record(report, "variant_nonneg", "variant_nonneg", "not_run", &msg);
            return finish(
                report,
                LoopState::Failed,
                ConfidenceBasis::None,
                Some(format!("solver backend failure: {msg}")),
            );
        }
        VcResult::Refuted(model) => {
            record(
                report,
                "variant_nonneg",
                "variant_nonneg",
                "sat",
                "witness found",
            );
            match handle_refutation(
                report,
                prog,
                spec,
                "variant_nonneg",
                "variant_nonneg",
                &model,
                &all_names,
            ) {
                Some((LoopState::RefutedInModel, diag)) => {
                    report.termination = TerminationState::Refuted {
                        witness: model.clone(),
                    };
                    report.pending = vec!["termination:variant_nonneg".to_string()];
                    return finish(
                        report,
                        LoopState::PartialCorrectnessProved,
                        ConfidenceBasis::SatisfyingModel,
                        Some(format!(
                            "partial correctness proved; termination refuted at variant_nonneg: {diag}"
                        )),
                    );
                }
                Some((state, diag)) => {
                    return finish(report, state, ConfidenceBasis::SatisfyingModel, Some(diag));
                }
                None => unreachable!("refutation always stops the run"),
            }
        }
    }

    // variant_decrease per body path
    for (idx, path) in body_paths.iter().enumerate() {
        let name = format!("variant_decrease@{idx}");
        let ante = vec![
            spec.pre.clone(),
            spec.invariant.clone(),
            prog.guard.clone(),
            path_antecedent(path),
        ];
        let next_state = state_exprs_of(prog, &path.env);
        let variant_next = substitute_state(variant, &next_state);
        let neg = Expr::Not(Box::new(Expr::bin(
            BinOpKind::Lt,
            variant_next,
            variant.clone(),
            None,
        )));
        match run_vc(solver, vars, &ante, &neg, timeout_ms) {
            VcResult::Proved => record(report, "variant_decrease", &name, "unsat", "holds"),
            VcResult::Open(reason) => {
                record(report, "variant_decrease", &name, "unknown", &reason);
                report.termination = TerminationState::NotProved {
                    reason: format!("{name} undecided: {reason}"),
                };
                report.pending = vec![format!("termination:{name}")];
                return finish(
                    report,
                    LoopState::PartialCorrectnessProved,
                    ConfidenceBasis::ExhaustiveModel,
                    Some(format!(
                        "partial correctness proved; termination not proved: {name} undecided ({reason})"
                    )),
                );
            }
            VcResult::Unsupported(msg) => {
                record(report, "variant_decrease", &name, "not_run", &msg);
                return finish(
                    report,
                    LoopState::Unsupported,
                    ConfidenceBasis::None,
                    Some(format!("solver capability missing: {msg}")),
                );
            }
            VcResult::Backend(msg) => {
                record(report, "variant_decrease", &name, "not_run", &msg);
                return finish(
                    report,
                    LoopState::Failed,
                    ConfidenceBasis::None,
                    Some(format!("solver backend failure: {msg}")),
                );
            }
            VcResult::Refuted(model) => {
                record(report, "variant_decrease", &name, "sat", "witness found");
                match handle_refutation(
                    report,
                    prog,
                    spec,
                    "variant_decrease",
                    &name,
                    &model,
                    &all_names,
                ) {
                    Some((LoopState::RefutedInModel, diag)) => {
                        report.termination = TerminationState::Refuted {
                            witness: model.clone(),
                        };
                        report.pending = vec![format!("termination:{name}")];
                        return finish(
                            report,
                            LoopState::PartialCorrectnessProved,
                            ConfidenceBasis::SatisfyingModel,
                            Some(format!(
                                "partial correctness proved; termination refuted at {name}: {diag}"
                            )),
                        );
                    }
                    Some((state, diag)) => {
                        return finish(report, state, ConfidenceBasis::SatisfyingModel, Some(diag));
                    }
                    None => unreachable!("refutation always stops the run"),
                }
            }
        }
    }

    report.termination = TerminationState::Proved;
    report.pending = Vec::new();
    report.scope = "inductive: initiation+preservation+exit hold for every iteration; termination proved by declared variant".to_string();
    finish(
        report,
        LoopState::ProvedInModel,
        ConfidenceBasis::ExhaustiveModel,
        Some("all VCs proved: initiation, preservation, exit postcondition, variant_nonneg and variant_decrease".to_string()),
    )
}

// ----- bounded mode (BMC unwinding) -----

#[allow(clippy::too_many_arguments)]
fn check_bounded(
    prog: &LoopProgram,
    spec: &LoopSpec,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
    report: &mut LoopReport,
    init_paths: &[SymPath],
    body_paths: &[SymPath],
    tail_expr: &Expr,
    tail_guards: &[Expr],
    bound: usize,
) -> LoopReport {
    let init_path = &init_paths[0];
    let body_path = &body_paths[0];
    let param_names: Vec<String> = prog.params.iter().map(|v| v.name.clone()).collect();

    // renamed SMT vars: params + state__t for t in 0..=k
    let mut smt_vars: Vec<ScalarParam> = prog.params.clone();
    for t in 0..=bound {
        for state_var in &prog.state_vars {
            smt_vars.push(ScalarParam {
                name: format!("{}__{t}", state_var.name),
                ty: state_var.ty.clone(),
                span: state_var.span.clone(),
            });
        }
    }
    let rename_at = |t: usize| -> BTreeMap<String, Expr> {
        prog.state_vars
            .iter()
            .map(|v| (v.name.clone(), Expr::Var(format!("{}__{t}", v.name))))
            .collect()
    };
    // state_t maps (state name -> expr over params + renamed vars)
    let mut states: Vec<BTreeMap<String, Expr>> = Vec::new();
    {
        let first = state_exprs_of(prog, &init_path.env);
        let named0 = rename_at(0);
        let mut s0: BTreeMap<String, Expr> = BTreeMap::new();
        for state_var in &prog.state_vars {
            let raw = first
                .get(&state_var.name)
                .cloned()
                .unwrap_or_else(|| Expr::Var(state_var.name.clone()));
            s0.insert(state_var.name.clone(), substitute_state(&raw, &named0));
        }
        states.push(s0);
    }
    for t in 1..=bound {
        let prev = states[t - 1].clone();
        let raw_next = state_exprs_of(prog, &body_path.env);
        let mut next: BTreeMap<String, Expr> = BTreeMap::new();
        for state_var in &prog.state_vars {
            let raw = raw_next
                .get(&state_var.name)
                .cloned()
                .unwrap_or_else(|| Expr::Var(state_var.name.clone()));
            next.insert(state_var.name.clone(), substitute_state(&raw, &prev));
        }
        states.push(next);
    }
    let at = |expr: &Expr, t: usize| substitute_state(expr, &states[t]);
    let init_ante = {
        let raw = path_antecedent(init_path);
        substitute_state(&raw, &rename_at(0))
    };
    // base_prefix(t): pre ∧ init ∧ (guard_j ∧ body_j) for j < t
    let base_prefix = |t: usize| -> Vec<Expr> {
        let mut base = vec![spec.pre.clone(), init_ante.clone()];
        for state_j in states.iter().take(t) {
            base.push(substitute_state(&prog.guard, state_j));
            base.push(substitute_state(&path_antecedent(body_path), state_j));
        }
        base
    };

    // feasibility over pre ∧ init
    match run_query(
        solver,
        &smt_vars,
        &[spec.pre.clone(), init_ante.clone()],
        timeout_ms,
    ) {
        Query::Sat(_) => record(
            report,
            "feasibility",
            "init",
            "sat",
            "modelled initial state exists",
        ),
        Query::Unsat => {
            record(
                report,
                "feasibility",
                "init",
                "unsat",
                "no modelled initial state",
            );
            report.pending = vec!["bounded:feasibility".to_string()];
            return finish(
                report,
                LoopState::Vacuous,
                ConfidenceBasis::ExhaustiveModel,
                Some("precondition admits no modelled initial state".to_string()),
            );
        }
        Query::Unknown(reason) => {
            record(report, "feasibility", "init", "unknown", &reason);
            return finish(
                report,
                LoopState::Open,
                ConfidenceBasis::None,
                Some(format!("feasibility undecided: {reason}")),
            );
        }
        Query::CapabilityMissing(msg) => {
            record(report, "feasibility", "init", "not_run", &msg);
            return finish(
                report,
                LoopState::Unsupported,
                ConfidenceBasis::None,
                Some(format!("solver capability missing: {msg}")),
            );
        }
        Query::Backend(msg) => {
            record(report, "feasibility", "init", "not_run", &msg);
            return finish(
                report,
                LoopState::Failed,
                ConfidenceBasis::None,
                Some(format!("solver backend failure: {msg}")),
            );
        }
    }

    // invariant + exit postcondition on every prefix
    for t in 0..=bound {
        let base = base_prefix(t);
        // invariant@t
        {
            let name = format!("invariant@{t}");
            let neg = Expr::Not(Box::new(at(&spec.invariant, t)));
            if t == bound {
                let mut a = base.clone();
                a.push(neg.clone());
                report.formula = build_query(&smt_vars, &[and_all(&a)]);
            }
            match run_vc(solver, &smt_vars, &base, &neg, timeout_ms) {
                VcResult::Proved => {
                    report.checks.push(LoopCheck {
                        kind: "bmc_invariant".to_string(),
                        name: name.clone(),
                        step: Some(t),
                        verdict: "unsat".to_string(),
                        detail: "holds on prefix".to_string(),
                    });
                }
                VcResult::Open(reason) => {
                    report.checks.push(LoopCheck {
                        kind: "bmc_invariant".to_string(),
                        name: name.clone(),
                        step: Some(t),
                        verdict: "unknown".to_string(),
                        detail: reason.clone(),
                    });
                    report.pending = vec![name.clone()];
                    return finish(
                        report,
                        LoopState::Open,
                        ConfidenceBasis::None,
                        Some(format!("{name} undecided: {reason}")),
                    );
                }
                VcResult::Unsupported(msg) => {
                    return finish(
                        report,
                        LoopState::Unsupported,
                        ConfidenceBasis::None,
                        Some(format!("solver capability missing: {msg}")),
                    );
                }
                VcResult::Backend(msg) => {
                    return finish(
                        report,
                        LoopState::Failed,
                        ConfidenceBasis::None,
                        Some(format!("solver backend failure: {msg}")),
                    );
                }
                VcResult::Refuted(model) => {
                    report.checks.push(LoopCheck {
                        kind: "bmc_invariant".to_string(),
                        name: name.clone(),
                        step: Some(t),
                        verdict: "sat".to_string(),
                        detail: "witness found".to_string(),
                    });
                    // replay through concrete prefix of length t
                    let params = match model_inputs(prog, &model, &param_names) {
                        Ok(p) => p,
                        Err(reason) => {
                            return finish(
                                report,
                                LoopState::Failed,
                                ConfidenceBasis::None,
                                Some(format!("solver witness could not be replayed: {reason}")),
                            );
                        }
                    };
                    let env = match concrete_prefix(prog, &params, t) {
                        Ok(env) => env,
                        Err(EvalError::PanicOverflow { operation, width }) => {
                            report.witness = Some(model.clone());
                            return finish(
                                report,
                                LoopState::Overflow,
                                ConfidenceBasis::SatisfyingModel,
                                Some(format!(
                                    "witness replay panicked: checked `{operation}` overflowed {width} at prefix {t}"
                                )),
                            );
                        }
                        Err(error) => {
                            return finish(
                                report,
                                LoopState::Failed,
                                ConfidenceBasis::None,
                                Some(format!("solver witness could not be replayed: {error}")),
                            );
                        }
                    };
                    if eval_bool_spec(&spec.invariant, &env) == Some(false) {
                        report.witness = Some(model.clone());
                        record(report, "replay", &name, "sat", "reproduced");
                        report.pending = vec![name.clone()];
                        return finish(
                            report,
                            LoopState::RefutedInModel,
                            ConfidenceBasis::SatisfyingModel,
                            Some(format!(
                                "invariant violated at prefix {t}; trace reproduced by concrete replay"
                            )),
                        );
                    }
                    return finish(report, LoopState::Failed, ConfidenceBasis::None, Some("solver witness did not reproduce under concrete replay; no refutation is published".to_string()));
                }
            }
        }
        // exit postcondition@t when the guard is false
        {
            let name = format!("exit_post@{t}");
            let tail_t = at(tail_expr, t);
            let guards_t: Vec<Expr> = tail_guards.iter().map(|g| at(g, t)).collect();
            let post_t = spec.post.substitute(&|n| {
                if n == "out" {
                    Some(tail_t.clone())
                } else {
                    None
                }
            });
            let mut ante = base.clone();
            ante.push(Expr::Not(Box::new(at(&prog.guard, t))));
            ante.extend(guards_t);
            let neg = Expr::Not(Box::new(post_t));
            match run_vc(solver, &smt_vars, &ante, &neg, timeout_ms) {
                VcResult::Proved => {
                    report.checks.push(LoopCheck {
                        kind: "bmc_exit".to_string(),
                        name: name.clone(),
                        step: Some(t),
                        verdict: "unsat".to_string(),
                        detail: "holds on exit prefixes".to_string(),
                    });
                }
                VcResult::Open(reason) => {
                    report.checks.push(LoopCheck {
                        kind: "bmc_exit".to_string(),
                        name: name.clone(),
                        step: Some(t),
                        verdict: "unknown".to_string(),
                        detail: reason.clone(),
                    });
                    report.pending = vec![name.clone()];
                    return finish(
                        report,
                        LoopState::Open,
                        ConfidenceBasis::None,
                        Some(format!("{name} undecided: {reason}")),
                    );
                }
                VcResult::Unsupported(msg) => {
                    return finish(
                        report,
                        LoopState::Unsupported,
                        ConfidenceBasis::None,
                        Some(format!("solver capability missing: {msg}")),
                    );
                }
                VcResult::Backend(msg) => {
                    return finish(
                        report,
                        LoopState::Failed,
                        ConfidenceBasis::None,
                        Some(format!("solver backend failure: {msg}")),
                    );
                }
                VcResult::Refuted(model) => {
                    report.checks.push(LoopCheck {
                        kind: "bmc_exit".to_string(),
                        name: name.clone(),
                        step: Some(t),
                        verdict: "sat".to_string(),
                        detail: "witness found".to_string(),
                    });
                    let params = match model_inputs(prog, &model, &param_names) {
                        Ok(p) => p,
                        Err(reason) => {
                            return finish(
                                report,
                                LoopState::Failed,
                                ConfidenceBasis::None,
                                Some(format!("solver witness could not be replayed: {reason}")),
                            );
                        }
                    };
                    let env = match concrete_prefix(prog, &params, t) {
                        Ok(env) => env,
                        Err(EvalError::PanicOverflow { operation, width }) => {
                            report.witness = Some(model.clone());
                            return finish(
                                report,
                                LoopState::Overflow,
                                ConfidenceBasis::SatisfyingModel,
                                Some(format!(
                                    "witness replay panicked: checked `{operation}` overflowed {width} at prefix {t}"
                                )),
                            );
                        }
                        Err(error) => {
                            return finish(
                                report,
                                LoopState::Failed,
                                ConfidenceBasis::None,
                                Some(format!("solver witness could not be replayed: {error}")),
                            );
                        }
                    };
                    // confirm() needs the full prefix env, not the model:
                    match confirm(prog, spec, "exit", &env) {
                        ReplayVerdict::Confirmed => {
                            report.witness = Some(model.clone());
                            record(report, "replay", &name, "sat", "reproduced");
                            report.pending = vec![name.clone()];
                            return finish(
                                report,
                                LoopState::RefutedInModel,
                                ConfidenceBasis::SatisfyingModel,
                                Some(format!(
                                    "exit postcondition violated at prefix {t}; trace reproduced by concrete replay"
                                )),
                            );
                        }
                        ReplayVerdict::Overflow { operation, width } => {
                            report.witness = Some(model.clone());
                            return finish(
                                report,
                                LoopState::Overflow,
                                ConfidenceBasis::SatisfyingModel,
                                Some(format!(
                                    "witness replay panicked: checked `{operation}` overflowed {width}"
                                )),
                            );
                        }
                        _ => {
                            return finish(report, LoopState::Failed, ConfidenceBasis::None, Some("solver witness did not reproduce under concrete replay; no refutation is published".to_string()));
                        }
                    }
                }
            }
        }
    }

    // guard reachability at the bound: sufficiency of the unwinding
    let guard_name = format!("guard_at_bound@{bound}");
    let mut guard_assertions = base_prefix(bound);
    guard_assertions.push(at(&prog.guard, bound));
    report.formula = build_query(&smt_vars, &[and_all(&guard_assertions)]);
    let still_running = match run_query(solver, &smt_vars, &guard_assertions, timeout_ms) {
        Query::Sat(model) => {
            record(
                report,
                "bmc_guard_at_bound",
                &guard_name,
                "sat",
                "guard still reachable at bound",
            );
            let _ = model;
            true
        }
        Query::Unsat => {
            record(
                report,
                "bmc_guard_at_bound",
                &guard_name,
                "unsat",
                "guard false at bound for every modelled input",
            );
            false
        }
        Query::Unknown(reason) => {
            record(
                report,
                "bmc_guard_at_bound",
                &guard_name,
                "unknown",
                &reason,
            );
            report.pending = vec!["bounded:guard_at_bound".to_string()];
            return finish(
                report,
                LoopState::Open,
                ConfidenceBasis::None,
                Some(format!("guard-at-bound undecided: {reason}")),
            );
        }
        Query::CapabilityMissing(msg) => {
            return finish(
                report,
                LoopState::Unsupported,
                ConfidenceBasis::None,
                Some(format!("solver capability missing: {msg}")),
            );
        }
        Query::Backend(msg) => {
            return finish(
                report,
                LoopState::Failed,
                ConfidenceBasis::None,
                Some(format!("solver backend failure: {msg}")),
            );
        }
    };

    report.termination = TerminationState::NotProved {
        reason: format!(
            "bounded mode (k={bound}) does not prove termination; the variant obligations remain pending"
        ),
    };
    if still_running {
        report.pending = vec![
            format!("bounded:exit_within_k (guard reachable at k={bound})"),
            "termination:variant_nonneg".to_string(),
            "termination:variant_decrease".to_string(),
        ];
        report.scope = format!(
            "bounded(k={bound}): prefixes 0..={bound} checked; guard still reachable at k={bound} — unwinding insufficient for an exit conclusion over the modelled domain"
        );
        finish(
            report,
            LoopState::InsufficientBound,
            ConfidenceBasis::ExhaustiveModel,
            Some(format!(
                "no violation up to k={bound}, but some modelled input is still looping at k={bound}; deepen the bound, shrink the precondition domain, or prove the inductive VCs"
            )),
        )
    } else {
        report.pending = vec![
            "inductive:initiation".to_string(),
            "inductive:preservation".to_string(),
            "inductive:exit".to_string(),
            "termination:variant_nonneg".to_string(),
            "termination:variant_decrease".to_string(),
        ];
        report.scope = format!(
            "bounded(k={bound}): prefixes 0..={bound} checked and exit reached within k for every modelled input; NOT an inductive proof and NOT a termination proof"
        );
        finish(
            report,
            LoopState::Bounded,
            ConfidenceBasis::ExhaustiveModel,
            Some(format!(
                "clean to k={bound} with exit reached inside the bound over the modelled domain; promotion requires the inductive VCs (run without --bound)"
            )),
        )
    }
}

/// Parse one loop-spec expression text (same parser as AFV-01/02).
pub fn parse_loop_expr(text: &str) -> Result<Expr, ContractError> {
    super::contract::parse_expr(text)
}

/// SHA-256 of a loop spec's texts, for evidence attribution.
#[must_use]
pub fn loop_spec_digest(spec: &LoopSpec) -> String {
    sha256_hex(&format!(
        "{}\n{}\n{}\n{:?}\n{}\n{:?}",
        spec.harness,
        spec.pre_text,
        spec.invariant_text,
        spec.variant_text,
        spec.post_text,
        spec.bound
    ))
}
