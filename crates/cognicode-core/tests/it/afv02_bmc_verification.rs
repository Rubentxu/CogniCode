//! AFV-02 (CGH-360): bounded model checking over the AFV-01 IR.
//!
//! Corpus: the laboratory `step(used, limit)` family — correct
//! (`used < limit`), edge mutant (`used <= limit`), idle mutant
//! (`used`) — checked from zero with k=1 and k=2. `Bounded` vs
//! `ProvedInModel` is decided by the sufficiency (induction) probe;
//! refutation witnesses are replayed concretely and cross-checked
//! against native twins below, which are the authorized execution
//! of the original implementations (the analyzer never executes
//! analyzed source; it executes the lowered IR in its own replay).

use std::collections::{BTreeMap, VecDeque};

use cognicode_core::application::verification::{BmcTexts, verify_bmc_symbol};
use cognicode_core::domain::verification::port::{
    SmtSolver, SolverError, SolverOutcome, SourceFile,
};
use cognicode_core::domain::verification::{
    BmcCoverSpec, BmcSpec, BmcState, CoverStatus, ScalarType, Sufficiency, TypedBodyProvider,
    Value, check_bmc, eval_body, parse_bmc_expr,
};
use cognicode_core::infrastructure::verification::{RustScalarBodyProvider, UnsupportedSolver};

const TARGET: &str = "x86_64-unknown-linux-gnu";

fn load(text: &str, symbol: &str) -> cognicode_core::domain::verification::TypedBody {
    RustScalarBodyProvider
        .load(
            &[SourceFile {
                path: "fixture.rs".to_string(),
                text: text.to_string(),
            }],
            symbol,
        )
        .expect("fixture loads into the scalar fragment")
}

const GOOD_SRC: &str =
    "pub fn step(used: i32, limit: i32) -> i32 { if used < limit { used + 1 } else { used } }\n";
const EDGE_SRC: &str =
    "pub fn step(used: i32, limit: i32) -> i32 { if used <= limit { used + 1 } else { used } }\n";
const IDLE_SRC: &str = "pub fn step(used: i32, limit: i32) -> i32 { used }\n";
const INC_SRC: &str = "pub fn inc(x: i32) -> i32 { x + 1 }\n";

fn good_native(used: i32, limit: i32) -> i32 {
    if used < limit { used + 1 } else { used }
}
fn edge_native(used: i32, limit: i32) -> i32 {
    if used <= limit { used + 1 } else { used }
}
fn idle_native(used: i32, _limit: i32) -> i32 {
    used
}

fn spec(bound: usize, check_sufficiency: bool, covers: Vec<(&str, usize, &str)>) -> BmcSpec {
    spec_full(bound, check_sufficiency, covers, None)
}

fn spec_full(
    bound: usize,
    check_sufficiency: bool,
    covers: Vec<(&str, usize, &str)>,
    step_property: Option<&str>,
) -> BmcSpec {
    BmcSpec {
        harness: "check_prefix".to_string(),
        bound,
        state_var: "used".to_string(),
        initial: parse_bmc_expr("used == 0").unwrap(),
        initial_text: "used == 0".to_string(),
        assumptions: parse_bmc_expr("1 <= limit && limit <= 255").unwrap(),
        assumptions_text: "1 <= limit && limit <= 255".to_string(),
        invariant: parse_bmc_expr("used >= 0 && used <= limit").unwrap(),
        invariant_text: "used >= 0 && used <= limit".to_string(),
        step_property: step_property.map(|t| parse_bmc_expr(t).unwrap()),
        step_property_text: step_property.map(str::to_string),
        covers: covers
            .into_iter()
            .map(|(name, at_step, expr)| BmcCoverSpec {
                name: name.to_string(),
                expr: parse_bmc_expr(expr).unwrap(),
                expr_text: expr.to_string(),
                at_step,
            })
            .collect(),
        check_sufficiency,
    }
}

const PROGRESS: &str = "(used < limit && out == used + 1) || (used == limit && out == used)";

#[test]
fn step_ir_matches_all_native_twins_on_a_grid() {
    for (src, native) in [
        (GOOD_SRC, good_native as fn(i32, i32) -> i32),
        (EDGE_SRC, edge_native),
        (IDLE_SRC, idle_native),
    ] {
        let body = load(src, "step");
        for used in [0, 1, 2, 5] {
            for limit in [0, 1, 2, 5] {
                let inputs: BTreeMap<String, Value> = [
                    ("used", Value::Int(used as i128, ScalarType::I32)),
                    ("limit", Value::Int(limit as i128, ScalarType::I32)),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
                let got = eval_body(&body, &inputs).expect("step evals");
                assert_eq!(
                    got.as_int(),
                    native(used, limit) as i128,
                    "used={used} limit={limit}"
                );
            }
        }
    }
}

// ---------- Solver doubles: honest separated states without Z3 ----------

struct ConstSolver(SolverOutcome);
impl SmtSolver for ConstSolver {
    fn name(&self) -> &str {
        "stub"
    }
    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        _timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        Ok(self.0.clone())
    }
}

struct ErrSolver;
impl SmtSolver for ErrSolver {
    fn name(&self) -> &str {
        "stub-err"
    }
    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        _timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        Err(SolverError::Backend("boom".to_string()))
    }
}

struct ScriptedSolver {
    answers: std::sync::Mutex<VecDeque<SolverOutcome>>,
}
impl ScriptedSolver {
    fn new(answers: Vec<SolverOutcome>) -> Self {
        Self {
            answers: std::sync::Mutex::new(answers.into()),
        }
    }
}
impl SmtSolver for ScriptedSolver {
    fn name(&self) -> &str {
        "stub-scripted"
    }
    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        _timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        self.answers
            .lock()
            .expect("script mutex")
            .pop_front()
            .ok_or_else(|| SolverError::Backend("script exhausted".to_string()))
    }
}

fn model(pairs: &[(&str, &str)]) -> SolverOutcome {
    SolverOutcome::Sat(
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

#[test]
fn unknown_timeout_is_open_never_bounded_or_proved() {
    let body = load(GOOD_SRC, "step");
    let solver = ConstSolver(SolverOutcome::Unknown("timeout".to_string()));
    let report = check_bmc(&body, &spec(1, true, vec![]), &solver, TARGET, 1_000);
    assert_eq!(report.state, BmcState::Open);
    assert_eq!(report.checks[0].verdict, "unknown");
    assert!(report.diagnostics.iter().any(|d| d.contains("undecided")));
}

#[test]
fn missing_backend_is_unsupported_and_backend_error_is_failed() {
    let body = load(GOOD_SRC, "step");
    let report = check_bmc(
        &body,
        &spec(1, false, vec![]),
        &UnsupportedSolver,
        TARGET,
        1_000,
    );
    assert_eq!(report.state, BmcState::Unsupported);
    assert_eq!(report.backend, "none");
    let report = check_bmc(&body, &spec(1, false, vec![]), &ErrSolver, TARGET, 1_000);
    assert_eq!(report.state, BmcState::Failed);
}

#[test]
fn overflow_replay_is_its_own_state_not_a_refutation() {
    let body = load(INC_SRC, "inc");
    let mut inc_spec = spec(1, false, vec![]);
    inc_spec.state_var = "x".to_string();
    inc_spec.initial = parse_bmc_expr("x == 2147483647").unwrap();
    inc_spec.initial_text = "x == 2147483647".to_string();
    inc_spec.assumptions = parse_bmc_expr("true").unwrap();
    inc_spec.assumptions_text = "true".to_string();
    inc_spec.invariant = parse_bmc_expr("x >= 0").unwrap();
    inc_spec.invariant_text = "x >= 0".to_string();
    // feasibility Sat, invariant@0 Unsat, invariant@1 Sat at i32::MAX:
    // replaying x+1 concretely must classify Overflow, not Refuted.
    let solver = ScriptedSolver::new(vec![
        model(&[("x__0", "2147483647")]),
        SolverOutcome::Unsat,
        model(&[("x__0", "2147483647"), ("x__1", "-2147483648")]),
    ]);
    let report = check_bmc(&body, &inc_spec, &solver, TARGET, 1_000);
    assert_eq!(
        report.state,
        BmcState::Overflow,
        "diagnostics: {:?}",
        report.diagnostics
    );
    assert_eq!(report.trace.len(), 1);
    assert_eq!(report.trace[0].state_out, None);
    assert!(report.diagnostics.iter().any(|d| d.contains("overflow")));
}

#[test]
fn malformed_specs_are_failed_reports() {
    let body = load(GOOD_SRC, "step");
    let solver = ConstSolver(SolverOutcome::Unsat);
    let report = check_bmc(&body, &spec(0, false, vec![]), &solver, TARGET, 1_000);
    assert_eq!(report.state, BmcState::Failed);
    let report = check_bmc(
        &body,
        &spec(1, false, vec![("deep", 2, "used == 2")]),
        &solver,
        TARGET,
        1_000,
    );
    assert_eq!(report.state, BmcState::Failed);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.contains("beyond bound"))
    );
    let mut bad = spec(1, false, vec![]);
    bad.state_var = "nope".to_string();
    let report = check_bmc(&body, &bad, &solver, TARGET, 1_000);
    assert_eq!(report.state, BmcState::Failed);
}

#[test]
fn application_stamps_attributable_evidence() {
    let sources = vec![SourceFile {
        path: "step.rs".to_string(),
        text: GOOD_SRC.to_string(),
    }];
    let texts = BmcTexts {
        harness: "check_prefix".to_string(),
        bound: 1,
        state_var: "used".to_string(),
        initial: "used == 0".to_string(),
        assumptions: "1 <= limit && limit <= 255".to_string(),
        invariant: "used >= 0 && used <= limit".to_string(),
        step_property: None,
        covers: vec![],
        check_sufficiency: false,
    };
    let solver = ConstSolver(SolverOutcome::Unknown("timeout".to_string()));
    let report = verify_bmc_symbol(&sources, "step", &texts, TARGET, &solver, 1_000).unwrap();
    assert_eq!(report.state, BmcState::Open);
    assert!(report.coverage.queries >= 1);
    assert!(report.checks.iter().all(|c| c.bound == 1));
    // Elapsed is stamped by the application layer (0 ms is possible
    // for a stub; the field is evidence, not a verdict).
    let _ = report.evidence.elapsed_ms;
}

#[cfg(feature = "smt-z3")]
mod real_backend {
    use super::*;
    use cognicode_core::infrastructure::verification::Z3InProcessSolver;

    fn z3() -> Z3InProcessSolver {
        Z3InProcessSolver::new(5_000)
    }

    #[test]
    fn good_step_is_bounded_without_sufficiency_and_proved_with_it() {
        let body = load(GOOD_SRC, "step");
        for k in [1usize, 2] {
            let bounded = check_bmc(&body, &spec(k, false, vec![]), &z3(), TARGET, 5_000);
            assert_eq!(
                bounded.state,
                BmcState::Bounded,
                "k={k}: {:?}",
                bounded.diagnostics
            );
            assert_eq!(bounded.sufficiency, Sufficiency::NotRequested);
            let proved = check_bmc(&body, &spec(k, true, vec![]), &z3(), TARGET, 5_000);
            assert_eq!(
                proved.state,
                BmcState::ProvedInModel,
                "k={k}: {:?}",
                proved.diagnostics
            );
            assert_eq!(proved.sufficiency, Sufficiency::Proved);
            assert!(
                proved
                    .checks
                    .iter()
                    .any(|c| c.kind == "sufficiency" && c.verdict == "unsat")
            );
            assert!(proved.checks.iter().all(|c| c.bound == k));
            assert_eq!(proved.coverage.bound, k);
            assert!(proved.coverage.queries >= 3);
        }
    }

    #[test]
    fn edge_mutant_at_k1_stays_bounded_because_induction_refutes_promotion() {
        let body = load(EDGE_SRC, "step");
        let report = check_bmc(&body, &spec(1, true, vec![]), &z3(), TARGET, 5_000);
        assert_eq!(report.state, BmcState::Bounded, "{:?}", report.diagnostics);
        match &report.sufficiency {
            Sufficiency::Refuted { witness } => {
                assert_eq!(witness.get("limit").map(String::as_str), Some("1"));
                assert_eq!(witness.get("used__0").map(String::as_str), Some("1"));
            }
            other => panic!("expected induction refuted, got {other:?}"),
        }
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains("must not be promoted"))
        );
    }

    #[test]
    fn edge_mutant_at_k2_is_refuted_with_the_0_to_1_to_2_trace() {
        let body = load(EDGE_SRC, "step");
        let report = check_bmc(&body, &spec(2, true, vec![]), &z3(), TARGET, 5_000);
        assert_eq!(
            report.state,
            BmcState::RefutedInModel,
            "{:?}",
            report.diagnostics
        );
        let witness = report.witness.as_ref().expect("witness published");
        assert_eq!(witness.get("limit").map(String::as_str), Some("1"));
        assert_eq!(report.initial_state, Some(0));
        let outs: Vec<i128> = report.trace.iter().filter_map(|t| t.state_out).collect();
        assert_eq!(outs, vec![1, 2]);
        // Authorized execution of the original implementation (native
        // twin) reproduces the same trace and the violation.
        let x1 = edge_native(0, 1);
        let x2 = edge_native(x1, 1);
        assert_eq!((x1, x2), (1, 2));
        assert!(x2 > 1, "capacity 1 exceeded by the replayed trace");
    }

    #[test]
    fn idle_mutant_is_refuted_by_the_progress_step_property_at_k1() {
        let body = load(IDLE_SRC, "step");
        let report = check_bmc(
            &body,
            &spec_full(1, false, vec![], Some(PROGRESS)),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            BmcState::RefutedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.trace.len(), 1);
        assert_eq!(report.trace[0].state_out, Some(0));
        // Native twin: idle never progresses when a slot is free.
        assert_eq!(idle_native(0, 1), 0);
    }

    #[test]
    fn good_step_satisfies_progress_and_promotes_with_it() {
        let body = load(GOOD_SRC, "step");
        let report = check_bmc(
            &body,
            &spec_full(2, true, vec![], Some(PROGRESS)),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            BmcState::ProvedInModel,
            "{:?}",
            report.diagnostics
        );
    }

    #[test]
    fn contradictory_assumptions_are_vacuous_with_their_own_reason() {
        let body = load(GOOD_SRC, "step");
        let mut bad = spec(2, true, vec![]);
        bad.assumptions = parse_bmc_expr("1 <= limit && limit <= 0").unwrap();
        bad.assumptions_text = "1 <= limit && limit <= 0".to_string();
        let report = check_bmc(&body, &bad, &z3(), TARGET, 5_000);
        assert_eq!(report.state, BmcState::Vacuous);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains("contradictory assumptions")),
            "{:?}",
            report.diagnostics
        );
    }

    #[test]
    fn unreachable_cover_is_insufficient_bound_unless_induction_promotes() {
        let body = load(GOOD_SRC, "step");
        // used == 2 at step 1 needs two increments: beyond k=1.
        let report = check_bmc(
            &body,
            &spec(1, false, vec![("deep", 1, "used == 2")]),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            BmcState::InsufficientBound,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.covers[0].status, CoverStatus::Unreachable);
        // With a proved induction the property is proved at any
        // depth; the cover remains an evidence gap, named as such.
        let proved = check_bmc(
            &body,
            &spec(1, true, vec![("deep", 1, "used == 2")]),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(proved.state, BmcState::ProvedInModel);
        assert_eq!(proved.covers[0].status, CoverStatus::Unreachable);
    }

    #[test]
    fn reachable_cover_reports_its_witness_inputs() {
        let body = load(GOOD_SRC, "step");
        let report = check_bmc(
            &body,
            &spec(2, false, vec![("full", 2, "used == limit")]),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(report.state, BmcState::Bounded);
        assert_eq!(report.covers[0].status, CoverStatus::Reached);
        let witness = report.covers[0].witness.as_ref().expect("cover witness");
        // Any limit works for the oracle check (limit=1 reaches the
        // cover as 0 -> 1 -> 1; limit=2 as 0 -> 1 -> 2): execute the
        // native implementation on the published witness instead of
        // guessing which model the solver picked.
        let limit: i32 = witness
            .get("limit")
            .expect("limit in cover witness")
            .parse()
            .expect("limit parses");
        let x2 = good_native(good_native(0, limit), limit);
        assert_eq!(x2, limit);
    }

    #[test]
    fn overflow_at_the_boundary_is_trace_infeasible_not_success() {
        let body = load(INC_SRC, "inc");
        let mut inc_spec = spec(1, false, vec![]);
        inc_spec.state_var = "x".to_string();
        inc_spec.initial = parse_bmc_expr("x == 2147483647").unwrap();
        inc_spec.initial_text = "x == 2147483647".to_string();
        inc_spec.assumptions = parse_bmc_expr("true").unwrap();
        inc_spec.assumptions_text = "true".to_string();
        inc_spec.invariant = parse_bmc_expr("x >= 0").unwrap();
        inc_spec.invariant_text = "x >= 0".to_string();
        let report = check_bmc(&body, &inc_spec, &z3(), TARGET, 5_000);
        // The checked-overflow guard excludes the only path: the
        // trace is infeasible. That is Vacuous with its reason,
        // never Bounded/Proved. (The Overflow state itself is
        // exercised by concrete replay in the stub test above.)
        assert_eq!(report.state, BmcState::Vacuous, "{:?}", report.diagnostics);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains("trace infeasible"))
        );
        assert_eq!(i32::MAX.checked_add(1), None);
    }
}
