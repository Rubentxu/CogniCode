//! AFV-01 (CGH-359): scalar contract verification from real Rust
//! source — corpus vs native execution, `step` proved/refuted, the
//! product function `QueuePolicy::admits`, honest solver states, and
//! the `SymbolicFeasibility` planning case with a real backend.
//!
//! The corpus sources below are *fixtures*: the analyzer never
//! executes them. Native twins in this file are the independent
//! oracle for the lowered IR on boundary inputs.

use std::collections::BTreeMap;

use cognicode_core::application::change_tracking::scheduling::{ConsumerClass, QueuePolicy};
use cognicode_core::application::verification::verify_symbol;
use cognicode_core::domain::verification::TypedBodyProvider;
use cognicode_core::domain::verification::port::{
    ProviderError, SmtSolver, SolverError, SolverOutcome, SourceFile,
};
use cognicode_core::domain::verification::{
    ConfidenceBasis, LogicalState, ScalarType, Value, eval_body,
};
use cognicode_core::infrastructure::verification::{RustScalarBodyProvider, UnsupportedSolver};

const TARGET: &str = "x86_64-unknown-linux-gnu";

fn source(path: &str, text: &str) -> SourceFile {
    SourceFile {
        path: path.to_string(),
        text: text.to_string(),
    }
}

fn load(text: &str, symbol: &str) -> cognicode_core::domain::verification::TypedBody {
    RustScalarBodyProvider
        .load(&[source("fixture.rs", text)], symbol)
        .expect("fixture loads into the scalar fragment")
}

fn inputs(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

// ---------- Corpus fixtures (source) + native twins (oracle) ----------

const STEP_SRC: &str = "pub fn step(x: i32) -> i32 { if x < 10 { x + 1 } else { x } }\n";
fn step_native(x: i32) -> i32 {
    if x < 10 { x + 1 } else { x }
}

#[cfg(feature = "smt-z3")]
const STEP_LE_SRC: &str = "pub fn step(x: i32) -> i32 { if x <= 10 { x + 1 } else { x } }\n";

#[cfg(feature = "smt-z3")]
const STEP_INERT_SRC: &str = "pub fn step(x: i32) -> i32 { if x < 10 { x } else { x } }\n";

const CLAMP_SRC: &str = "pub fn clamp_nonneg(x: i32) -> i32 { if x < 0 { 0 } else { x } }\n";
fn clamp_native(x: i32) -> i32 {
    if x < 0 { 0 } else { x }
}

const SAT_SRC: &str = "pub fn sat_add_u(a: usize, b: usize) -> usize { a.saturating_add(b) }\n";
fn sat_native(a: usize, b: usize) -> usize {
    a.saturating_add(b)
}

const INC_SRC: &str = "pub fn inc(x: i32) -> i32 { x + 1 }\n";

const SELECT_SRC: &str = "pub fn select(a: i32, b: i32, flag: bool) -> i32 {\n    let y = if flag { a } else { b };\n    y + 1\n}\n";
fn select_native(a: i32, b: i32, flag: bool) -> i32 {
    let y = if flag { a } else { b };
    y + 1
}

#[test]
fn corpus_ir_matches_native_execution_on_boundary_inputs() {
    let step = load(STEP_SRC, "step");
    for x in [i32::MIN, -1, 0, 9, 10, 11, i32::MAX] {
        let got = eval_body(
            &step,
            &inputs(&[("x", Value::Int(x as i128, ScalarType::I32))]),
        )
        .expect("step evals");
        assert_eq!(got.as_int(), step_native(x) as i128, "step({x})");
    }

    let clamp = load(CLAMP_SRC, "clamp_nonneg");
    for x in [i32::MIN, -5, 0, 7, i32::MAX] {
        let got = eval_body(
            &clamp,
            &inputs(&[("x", Value::Int(x as i128, ScalarType::I32))]),
        )
        .expect("clamp evals");
        assert_eq!(got.as_int(), clamp_native(x) as i128, "clamp_nonneg({x})");
    }

    let sat = load(SAT_SRC, "sat_add_u");
    for (a, b) in [
        (0usize, 0usize),
        (1, 2),
        (usize::MAX, 1),
        (usize::MAX, usize::MAX),
    ] {
        let got = eval_body(
            &sat,
            &inputs(&[
                ("a", Value::Int(a as i128, ScalarType::Usize)),
                ("b", Value::Int(b as i128, ScalarType::Usize)),
            ]),
        )
        .expect("sat evals");
        assert_eq!(got.as_int(), sat_native(a, b) as i128, "sat_add_u({a},{b})");
    }

    let select = load(SELECT_SRC, "select");
    for (a, b, flag) in [(3, 4, true), (3, 4, false), (-1, 0, true)] {
        let got = eval_body(
            &select,
            &inputs(&[
                ("a", Value::Int(a as i128, ScalarType::I32)),
                ("b", Value::Int(b as i128, ScalarType::I32)),
                ("flag", Value::Bool(flag)),
            ]),
        )
        .expect("select evals");
        assert_eq!(got.as_int(), select_native(a, b, flag) as i128);
    }

    // Checked overflow is a panic outcome in the IR, mirroring the
    // native checked_add oracle (plain `+` would panic the test).
    let inc = load(INC_SRC, "inc");
    let overflow = eval_body(
        &inc,
        &inputs(&[("x", Value::Int(i32::MAX as i128, ScalarType::I32))]),
    );
    assert!(matches!(
        overflow,
        Err(cognicode_core::domain::verification::EvalError::PanicOverflow { .. })
    ));
    assert_eq!(i32::MAX.checked_add(1), None);
    let ok =
        eval_body(&inc, &inputs(&[("x", Value::Int(41, ScalarType::I32))])).expect("inc evals");
    assert_eq!(ok.as_int(), 42);
}

#[test]
fn ambiguous_and_out_of_profile_symbols_are_rejected() {
    let sources = vec![source("a.rs", STEP_SRC), source("b.rs", STEP_SRC)];
    let provider = RustScalarBodyProvider;
    let err = provider.load(&sources, "step").expect_err("ambiguous");
    assert!(matches!(err, ProviderError::Ambiguous { .. }), "{err}");

    let err = provider
        .load(&[source("a.rs", STEP_SRC)], "nope")
        .expect_err("not found");
    assert!(matches!(err, ProviderError::NotFound { .. }), "{err}");

    let loop_src = source("loop.rs", "pub fn spin(x: i32) -> i32 { loop { x } }\n");
    let err = provider
        .load(&[loop_src], "spin")
        .expect_err("outside profile");
    assert!(matches!(err, ProviderError::Unsupported { .. }), "{err}");
}

// ---------- Solver doubles for the honest non-success states ----------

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

#[test]
fn unknown_timeout_and_solver_failure_never_become_success() {
    let sources = vec![source("fixture.rs", STEP_SRC)];
    let pre = "0 <= x && x < 10";
    let post = "out > x && out <= 10";

    let unknown = ConstSolver(SolverOutcome::Unknown("timeout".to_string()));
    let report = verify_symbol(&sources, "step", pre, post, TARGET, &unknown, 1_000).unwrap();
    assert_eq!(report.logical_state, LogicalState::Open);
    assert_eq!(report.confidence_basis, ConfidenceBasis::None);

    let report = verify_symbol(&sources, "step", pre, post, TARGET, &ErrSolver, 1_000).unwrap();
    assert_eq!(report.logical_state, LogicalState::Failed);

    let missing = UnsupportedSolver;
    let report = verify_symbol(&sources, "step", pre, post, TARGET, &missing, 1_000).unwrap();
    assert_eq!(report.logical_state, LogicalState::Unsupported);
    assert_eq!(report.backend, "none");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.contains("capability missing"))
    );
}

#[test]
fn admits_ir_matches_native_product_function_on_a_grid() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/application/change_tracking/scheduling.rs"
    );
    let text = std::fs::read_to_string(path).expect("scheduling.rs readable");
    let body = load(&text, "QueuePolicy::admits");
    for capacity in [0usize, 1, 2, 4] {
        for ci_reserved in [0usize, 1, 2] {
            for (class, disc) in [(ConsumerClass::Agent, 0i128), (ConsumerClass::Ci, 1i128)] {
                for agent_active in [0usize, 1, 3] {
                    for ci_active in [0usize, 1, 2] {
                        let policy = QueuePolicy {
                            capacity,
                            ci_reserved,
                        };
                        let native = policy.admits(class, agent_active, ci_active);
                        let got = eval_body(
                            &body,
                            &inputs(&[
                                ("capacity", Value::Int(capacity as i128, ScalarType::Usize)),
                                (
                                    "ci_reserved",
                                    Value::Int(ci_reserved as i128, ScalarType::Usize),
                                ),
                                ("class", Value::Int(disc, ScalarType::Usize)),
                                (
                                    "agent_active",
                                    Value::Int(agent_active as i128, ScalarType::Usize),
                                ),
                                (
                                    "ci_active",
                                    Value::Int(ci_active as i128, ScalarType::Usize),
                                ),
                            ]),
                        )
                        .expect("admits evals");
                        assert_eq!(
                            got.as_int() != 0,
                            native,
                            "admits cap={capacity} res={ci_reserved} class={disc} a={agent_active} ci={ci_active}"
                        );
                    }
                }
            }
        }
    }
}

#[cfg(feature = "smt-z3")]
mod real_backend {
    use super::*;
    use std::collections::BTreeSet;

    use cognicode_core::domain::findings::detector_ir::AnalysisCapability;
    use cognicode_core::domain::findings::execution::BackendRegistry;
    use cognicode_core::infrastructure::verification::{ScalarSymbolicBackend, Z3InProcessSolver};

    fn z3() -> Z3InProcessSolver {
        Z3InProcessSolver::new(10_000)
    }

    #[test]
    fn step_contract_is_proved_in_the_model() {
        let sources = vec![source("fixture.rs", STEP_SRC)];
        let report = verify_symbol(
            &sources,
            "step",
            "0 <= x && x < 10",
            "out > x && out <= 10",
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(
            report.logical_state,
            LogicalState::ProvedInModel,
            "{report:?}"
        );
        assert_eq!(report.confidence_basis, ConfidenceBasis::ExhaustiveModel);
        assert_eq!(report.backend, "z3-in-process");
        assert_eq!(report.profile, "rust-scalar-v1");
        assert_eq!(report.target, TARGET);
        assert!(report.formula.contains("(check-sat)"));
        assert!(report.formula.contains("declare-const x Int"));
        assert_eq!(report.body_digest.len(), 64);
        assert_eq!(report.contract_digest.len(), 64);
        assert_eq!(report.spans[0].file, "fixture.rs");
        assert_eq!(report.spans[0].start_line, 1);
        assert!(!report.assumptions.is_empty());
        assert_eq!(report.coverage.paths, 2);
        assert!(report.witness.is_none());
    }

    #[test]
    fn le_mutant_and_inert_return_are_refuted_with_witnesses() {
        let le = vec![source("fixture.rs", STEP_LE_SRC)];
        let report = verify_symbol(
            &le,
            "step",
            "0 <= x && x < 10",
            "out > x && out <= 10",
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        // NOTE: with pre x<10 the <= mutant also satisfies the
        // contract (x=9 -> 10). The refuting domain is x<=10.
        assert_eq!(
            report.logical_state,
            LogicalState::ProvedInModel,
            "{report:?}"
        );

        let le_wide = verify_symbol(
            &le,
            "step",
            "0 <= x && x <= 10",
            "out > x && out <= 10",
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(
            le_wide.logical_state,
            LogicalState::RefutedInModel,
            "{le_wide:?}"
        );
        assert_eq!(
            le_wide
                .witness
                .as_ref()
                .unwrap()
                .get("x")
                .map(String::as_str),
            Some("10")
        );

        let inert = vec![source("fixture.rs", STEP_INERT_SRC)];
        let refuted = verify_symbol(
            &inert,
            "step",
            "0 <= x && x < 10",
            "out > x && out <= 10",
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(
            refuted.logical_state,
            LogicalState::RefutedInModel,
            "{refuted:?}"
        );
        let witness = refuted.witness.expect("witness");
        assert_eq!(witness.get("x").map(String::as_str), Some("0"));
    }

    #[test]
    fn empty_domain_is_vacuous_not_proved() {
        let sources = vec![source("fixture.rs", STEP_SRC)];
        let report = verify_symbol(
            &sources,
            "step",
            "x < 0 && x > 0",
            "out > x",
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(report.logical_state, LogicalState::Vacuous, "{report:?}");
    }

    #[test]
    fn queue_policy_admits_from_the_real_product_source_is_proved() {
        // AC5: the actual product function, read from the actual
        // product file in this revision (no hand model).
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/application/change_tracking/scheduling.rs"
        );
        let text = std::fs::read_to_string(path).expect("scheduling.rs readable");
        let sources = vec![source("scheduling.rs", &text)];
        // class encodes ConsumerClass by match-arm order: 0=Agent, 1=Ci.
        // Pre admits only total<capacity; a Ci request is then admitted.
        let report = verify_symbol(
            &sources,
            "QueuePolicy::admits",
            "capacity >= 1 && agent_active + ci_active < capacity && class == 1",
            "out == 1",
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(
            report.logical_state,
            LogicalState::ProvedInModel,
            "{report:?}"
        );
        assert_eq!(report.symbol, "QueuePolicy::admits");

        // And the Agent branch: saturation of the agent sub-capacity
        // refuses admission.
        let refused = verify_symbol(
            &sources,
            "QueuePolicy::admits",
            "capacity >= 1 && ci_reserved <= capacity && agent_active + ci_active < capacity && agent_active >= capacity - ci_reserved && class == 0",
            "out == 0",
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(
            refused.logical_state,
            LogicalState::ProvedInModel,
            "{refused:?}"
        );
    }

    #[test]
    fn symbolic_feasibility_plans_with_the_real_backend_registered() {
        // AC3 second half: the pre-existing rejection test (no
        // provider) stays untouched in findings_graph_e2e.rs; with a
        // real solver behind ScalarSymbolicBackend the planner
        // selects it for SymbolicFeasibility.
        let mut registry = BackendRegistry::new();
        registry.register(Box::new(ScalarSymbolicBackend::with_solver(
            Box::new(z3()),
            true,
        )));
        let requires: BTreeSet<AnalysisCapability> = [AnalysisCapability::SymbolicFeasibility]
            .into_iter()
            .collect();
        let backend = registry.plan(&requires).expect("real backend covers it");
        assert_eq!(backend.name(), "scalar-symbolic");
        assert!(
            backend
                .capabilities()
                .contains(&AnalysisCapability::SymbolicFeasibility)
        );

        // Without a real solver the same backend advertises nothing:
        // planning still fails loud.
        let mut empty_registry = BackendRegistry::new();
        empty_registry.register(Box::new(ScalarSymbolicBackend::without_solver()));
        assert!(empty_registry.plan(&requires).is_err());
    }
}
