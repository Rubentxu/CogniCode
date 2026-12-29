//! AFV-03 (CGH-361): modular refinement checking over the AFV-01
//! scalar profile — laboratory corpus (good/edge/idle ×
//! range/progress), correct/incorrect/incompatible modular calls,
//! contract-change invalidation by symbol identity + digest,
//! overflow obligations, the prepared Flux lane (NOT_RUN), and
//! the manifest use case. Native twins are the independent
//! oracle for concrete/witness replay; Flux itself is absent on
//! this machine and is never claimed to have run.

use std::collections::BTreeMap;

use cognicode_core::domain::verification::port::{
    ProviderError, SmtSolver, SolverError, SolverOutcome, SourceFile,
};
use cognicode_core::domain::verification::{
    CallApplication, Contract, ContractDeclaration, Expr, FluxVerdict, LogicalState,
    ObligationState, ScalarParam, ScalarType, SourceSpan, Stmt, SummaryRegistry, SymbolIdentity,
    TypedBody, TypedBodyProvider, Value, all_sheets, check_modular_caller, eval_modular,
    lane_report, parse_expr,
};
use cognicode_core::infrastructure::verification::{RustScalarBodyProvider, UnsupportedSolver};

const TARGET: &str = "x86_64-unknown-linux-gnu";
const LAB_PRE: &str = "1 <= limit && limit <= 255 && 0 <= used && used <= limit";
const RANGE_POST: &str = "out >= 0 && out <= limit";
const PROGRESS_POST: &str = "((used < limit && out == used + 1) || (used == limit && out == used))";

const GOOD_SRC: &str =
    "pub fn step(used: i32, limit: i32) -> i32 { if used < limit { used + 1 } else { used } }\n";
#[cfg(feature = "smt-z3")]
const EDGE_SRC: &str =
    "pub fn step(used: i32, limit: i32) -> i32 { if used <= limit { used + 1 } else { used } }\n";
const IDLE_SRC: &str = "pub fn step(used: i32, limit: i32) -> i32 { used }\n";
#[cfg(feature = "smt-z3")]
const INC_SRC: &str = "pub fn inc(x: i32) -> i32 { x + 1 }\n";

fn good_native(used: i32, limit: i32) -> i32 {
    if used < limit { used + 1 } else { used }
}
fn idle_native(used: i32, _limit: i32) -> i32 {
    used
}
#[cfg(feature = "smt-z3")]
fn progress_holds(used: i128, limit: i128, out: i128) -> bool {
    (used < limit && out == used + 1) || (used == limit && out == used)
}

fn source(path: &str, text: &str) -> SourceFile {
    SourceFile {
        path: path.to_string(),
        text: text.to_string(),
    }
}

fn load(text: &str, symbol: &str) -> TypedBody {
    RustScalarBodyProvider
        .load(&[source("fixture.rs", text)], symbol)
        .expect("fixture loads into the scalar fragment")
}

fn span() -> SourceSpan {
    SourceSpan {
        file: "caller.rs".to_string(),
        start_line: 1,
        start_column: 1,
        end_line: 1,
        end_column: 2,
    }
}

/// Hand-built caller IR for the modelled fragment: the body reads
/// the call result from a fresh variable bound nowhere in the
/// caller (`return r;`). The Rust frontend refuses real call
/// syntax in this profile (tested below); callers arrive as IR.
fn caller_typed(symbol: &str, params: &[(&str, ScalarType)], result_var: &str) -> TypedBody {
    TypedBody {
        symbol: symbol.to_string(),
        file: "caller.rs".to_string(),
        span: span(),
        params: params
            .iter()
            .map(|(name, ty)| ScalarParam {
                name: name.to_string(),
                ty: ty.clone(),
                span: span(),
            })
            .collect(),
        self_fields: Vec::new(),
        return_type: ScalarType::I32,
        body: vec![Stmt::Return(Expr::Var(result_var.to_string()))],
        body_digest: "caller".to_string(),
        profile: "rust-scalar-v1".to_string(),
    }
}

fn step_caller() -> TypedBody {
    caller_typed(
        "advance",
        &[("used", ScalarType::I32), ("limit", ScalarType::I32)],
        "r",
    )
}

fn call_to(callee: &TypedBody, contract: &Contract, args: &[&str]) -> CallApplication {
    let decl = ContractDeclaration::from_body(callee, contract.clone()).unwrap();
    CallApplication {
        result_var: "r".to_string(),
        callee: SymbolIdentity::new(callee.symbol.clone()).unwrap(),
        expected_digest: decl.digest().to_string(),
        args: args.iter().map(|a| parse_expr(a).unwrap()).collect(),
    }
}

fn inputs(pairs: &[(&str, i128)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), Value::Int(*v, ScalarType::I32)))
        .collect()
}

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

// ---------- always-on tests (no solver needed) ----------

#[test]
fn property_dsl_never_evaluates_arbitrary_text() {
    assert!(parse_expr("step(used, limit)").is_err());
    assert!(parse_expr("used = 1").is_err());
    assert!(parse_expr("used; out").is_err());
    assert!(Contract::parse(LAB_PRE, "step(used, limit)").is_err());
    assert!(parse_expr(PROGRESS_POST).is_ok());
}

#[test]
fn identity_and_digest_invalidation_without_a_solver() {
    let good = load(GOOD_SRC, "step");
    let contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
    let decl_v1 = ContractDeclaration::from_body(&good, contract.clone()).unwrap();
    let pinned = decl_v1.digest().to_string();
    let mut registry = SummaryRegistry::new();
    registry.register_proved(&good, decl_v1);
    let identity = SymbolIdentity::new("step").unwrap();
    assert!(registry.resolve(&identity, &pinned).is_ok());

    // Postcondition change: new digest, old pin invalidated.
    let decl_v2 =
        ContractDeclaration::from_body(&good, Contract::parse(LAB_PRE, RANGE_POST).unwrap())
            .unwrap();
    assert_ne!(decl_v2.digest(), pinned);
    registry.register_proved(&good, decl_v2);
    assert!(matches!(
        registry.resolve(&identity, &pinned).unwrap_err(),
        cognicode_core::domain::verification::LookupError::ContractChanged { .. }
    ));

    // Line shift only (same source, blank lines first): same digest.
    let shifted = load(&format!("\n\n\n{GOOD_SRC}"), "step");
    assert_ne!(shifted.span.start_line, good.span.start_line);
    let decl_shifted = ContractDeclaration::from_body(&shifted, contract).unwrap();
    assert_eq!(decl_shifted.digest(), pinned);
}

#[test]
fn unknown_callee_and_bad_shape_are_explicit_without_a_solver() {
    let good = load(GOOD_SRC, "step");
    let callee_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
    let caller = step_caller();
    let caller_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
    let caller_decl = ContractDeclaration::from_body(&caller, caller_contract).unwrap();

    // Unknown callee: registry empty.
    let call = call_to(&good, &callee_contract, &["used", "limit"]);
    let report = check_modular_caller(
        &caller,
        &caller_decl,
        &[call],
        &SummaryRegistry::new(),
        &UnsupportedSolver,
        TARGET,
        1_000,
    );
    assert_eq!(report.logical_state, LogicalState::Unsupported);
    assert_eq!(report.obligations[0].state, ObligationState::UnknownCallee);

    // Bad shape: arity mismatch against a registered summary.
    let mut registry = SummaryRegistry::new();
    let decl = ContractDeclaration::from_body(&good, callee_contract.clone()).unwrap();
    registry.register_proved(&good, decl);
    let mut bad = call_to(&good, &callee_contract, &["used"]);
    let report = check_modular_caller(
        &caller,
        &caller_decl,
        &[bad.clone()],
        &registry,
        &UnsupportedSolver,
        TARGET,
        1_000,
    );
    assert_eq!(report.logical_state, LogicalState::Unsupported);
    assert_eq!(
        report.obligations[0].state,
        ObligationState::UnsupportedShape
    );

    // Valid shape but no real solver in this build: capability
    // missing is a state, never a proof.
    bad.args = vec![parse_expr("used").unwrap(), parse_expr("limit").unwrap()];
    let report = check_modular_caller(
        &caller,
        &caller_decl,
        &[bad],
        &registry,
        &UnsupportedSolver,
        TARGET,
        1_000,
    );
    assert_eq!(report.logical_state, LogicalState::Unsupported);
    assert_eq!(report.backend, "none");
}

#[test]
fn solver_unknown_never_proves_a_modular_caller() {
    let good = load(GOOD_SRC, "step");
    let contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
    let caller = step_caller();
    let caller_decl =
        ContractDeclaration::from_body(&caller, Contract::parse(LAB_PRE, PROGRESS_POST).unwrap())
            .unwrap();
    let mut registry = SummaryRegistry::new();
    registry.register_proved(
        &good,
        ContractDeclaration::from_body(&good, contract.clone()).unwrap(),
    );
    let call = call_to(&good, &contract, &["used", "limit"]);
    let unknown = ConstSolver(SolverOutcome::Unknown("timeout".to_string()));
    let report = check_modular_caller(
        &caller,
        &caller_decl,
        &[call],
        &registry,
        &unknown,
        TARGET,
        1_000,
    );
    assert_eq!(report.logical_state, LogicalState::Open);
}

#[test]
fn modular_concrete_eval_matches_native_twins() {
    let good = load(GOOD_SRC, "step");
    let idle = load(IDLE_SRC, "step");
    let contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
    let caller = step_caller();
    let call = call_to(&good, &contract, &["used", "limit"]);
    let callees: BTreeMap<String, TypedBody> =
        [("step".to_string(), good.clone())].into_iter().collect();
    for (used, limit) in [(0i128, 1i128), (1, 1), (2, 3), (5, 5)] {
        let got = eval_modular(
            &caller,
            std::slice::from_ref(&call),
            &callees,
            &inputs(&[("used", used), ("limit", limit)]),
        )
        .expect("modular eval");
        assert_eq!(
            got.as_int(),
            good_native(used as i32, limit as i32) as i128,
            "advance({used},{limit})"
        );
    }
    let idle_callees: BTreeMap<String, TypedBody> =
        [("step".to_string(), idle)].into_iter().collect();
    let got = eval_modular(
        &caller,
        &[call],
        &idle_callees,
        &inputs(&[("used", 3), ("limit", 2)]),
    )
    .expect("idle modular eval");
    assert_eq!(got.as_int(), idle_native(3, 2) as i128);
}

#[test]
fn rust_frontend_refuses_real_call_syntax_explicitly() {
    let src = "pub fn step(used: i32, limit: i32) -> i32 { used }\n\
              pub fn advance(used: i32, limit: i32) -> i32 { step(used, limit) }\n";
    let err = RustScalarBodyProvider
        .load(&[source("calls.rs", src)], "advance")
        .expect_err("real calls are outside the single-body fragment");
    assert!(matches!(err, ProviderError::Unsupported { .. }), "{err}");
    assert!(err.to_string().contains("function call"), "{err}");
}

#[test]
fn flux_lane_is_prepared_and_honestly_not_run() {
    let sheets = all_sheets();
    assert_eq!(sheets.len(), 7);
    let report = lane_report();
    assert_eq!(
        (report.comparable, report.flux_decided, report.flux_not_run),
        (7, 0, 7)
    );
    assert_eq!(report.status, "not_run");
    let lab: Vec<_> = sheets.iter().filter(|s| s.id.starts_with("lab/")).collect();
    assert_eq!(lab.len(), 6);
    for sheet in &sheets {
        assert_eq!(sheet.flux_status, "not_run", "{}", sheet.id);
        assert_eq!(sheet.options.check_overflow, "strict", "{}", sheet.id);
        assert!(sheet.options.std_extern_specs, "{}", sheet.id);
        assert!(sheet.options.trusted.is_empty() && sheet.options.ignore.is_empty());
        assert!(
            Contract::parse(&sheet.pre, &sheet.post).is_ok(),
            "{}",
            sheet.id
        );
        assert_eq!(
            cognicode_core::domain::verification::compare_verdicts(
                LogicalState::ProvedInModel,
                &FluxVerdict::NotRun,
                true,
                cognicode_core::domain::verification::WitnessReplay::NotReplayed,
            ),
            cognicode_core::domain::verification::ParityVerdict::FluxNotRun,
            "{}",
            sheet.id
        );
    }
    let real = sheets
        .iter()
        .find(|s| s.symbol == "QueuePolicy::admits")
        .unwrap();
    assert_eq!(real.body_variant, "product");
}

// ---------- real-solver corpus (feature `smt-z3`) ----------

#[cfg(feature = "smt-z3")]
mod real_backend {
    use super::*;
    use cognicode_core::application::modular_verification::{
        ManifestCall, ManifestFunction, ModularManifest, verify_modular_bodies,
        verify_modular_manifest,
    };
    use cognicode_core::domain::verification::{ExpectedOwn, LogicalState as LS, check_contract};
    use cognicode_core::infrastructure::verification::Z3InProcessSolver;

    fn z3() -> Z3InProcessSolver {
        Z3InProcessSolver::new(10_000)
    }

    fn witness_int(report_witness: &BTreeMap<String, String>, name: &str) -> i128 {
        report_witness
            .get(name)
            .and_then(|s| s.parse::<i128>().ok())
            .unwrap_or_else(|| panic!("witness missing {name}: {report_witness:?}"))
    }

    #[test]
    fn laboratory_corpus_matches_expected_verdicts_per_property() {
        for sheet in all_sheets()
            .into_iter()
            .filter(|s| s.id.starts_with("lab/"))
        {
            let body = load(&sheet.body_source, "step");
            let contract = Contract::parse(&sheet.pre, &sheet.post).unwrap();
            let report = check_contract(&body, &contract, &z3(), TARGET, 10_000);
            match sheet.expected_own {
                ExpectedOwn::Proved => assert_eq!(
                    report.logical_state,
                    LS::ProvedInModel,
                    "{}: {report:?}",
                    sheet.id
                ),
                ExpectedOwn::Refuted => assert_eq!(
                    report.logical_state,
                    LS::RefutedInModel,
                    "{}: {report:?}",
                    sheet.id
                ),
            }
        }
        // AC1 sentence, stated directly: the inert body satisfies
        // range and refutes progress over the whole agreed domain.
        let idle = load(IDLE_SRC, "step");
        let range = check_contract(
            &idle,
            &Contract::parse(LAB_PRE, RANGE_POST).unwrap(),
            &z3(),
            TARGET,
            10_000,
        );
        assert_eq!(range.logical_state, LS::ProvedInModel);
        let progress = check_contract(
            &idle,
            &Contract::parse(LAB_PRE, PROGRESS_POST).unwrap(),
            &z3(),
            TARGET,
            10_000,
        );
        assert_eq!(progress.logical_state, LS::RefutedInModel);
        let witness = progress.witness.expect("progress witness");
        let (u, l) = (
            witness_int(&witness, "used"),
            witness_int(&witness, "limit"),
        );
        assert!(!progress_holds(
            u,
            l,
            idle_native(u as i32, l as i32) as i128
        ));
    }

    #[test]
    fn modular_correct_call_is_proved_end_to_end() {
        let good = load(GOOD_SRC, "step");
        let callee_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let caller = step_caller();
        let caller_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let call = call_to(&good, &callee_contract, &["used", "limit"]);
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(good, callee_contract)],
            &[call],
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(outcome.callees[0].logical_state, LS::ProvedInModel);
        assert_eq!(
            outcome.caller.logical_state,
            LS::ProvedInModel,
            "{outcome:?}"
        );
        assert_eq!(
            outcome.caller.obligations[0].state,
            ObligationState::Established
        );
        assert_eq!(
            outcome.caller.obligations[0].read_set,
            vec!["limit".to_string(), "used".to_string()]
        );
    }

    #[test]
    fn modular_incorrect_precondition_is_refuted_with_native_replay() {
        let good = load(GOOD_SRC, "step");
        let callee_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let caller = step_caller();
        // Caller admits states where used > limit; the callee
        // precondition (used <= limit) is then violated.
        let caller_contract = Contract::parse(
            "1 <= limit && limit <= 255 && 0 <= used && used <= limit + 5",
            PROGRESS_POST,
        )
        .unwrap();
        let call = call_to(&good, &callee_contract, &["used", "limit"]);
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(good, callee_contract)],
            &[call],
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(outcome.callees[0].logical_state, LS::ProvedInModel);
        assert_eq!(
            outcome.caller.logical_state,
            LS::RefutedInModel,
            "{outcome:?}"
        );
        assert_eq!(
            outcome.caller.obligations[0].state,
            ObligationState::Violated
        );
        // Independent replay: native execution at the witness
        // really breaks the expected progress property.
        let witness = outcome.caller.witness.clone().expect("witness");
        let (u, l) = (
            witness_int(&witness, "used"),
            witness_int(&witness, "limit"),
        );
        let native_out = good_native(u as i32, l as i32) as i128;
        assert!(
            !progress_holds(u, l, native_out),
            "native replay at used={u} limit={l} out={native_out} must violate progress"
        );
    }

    #[test]
    fn incompatible_contracts_are_refuted_at_the_caller_post() {
        // Callee proved only for range; caller expects progress.
        // The summaries are compatible at the call (precondition
        // established) but too weak for the caller postcondition.
        let idle = load(IDLE_SRC, "step");
        let callee_contract = Contract::parse(LAB_PRE, RANGE_POST).unwrap();
        let caller = step_caller();
        let caller_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let call = call_to(&idle, &callee_contract, &["used", "limit"]);
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(idle, callee_contract)],
            &[call],
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(outcome.callees[0].logical_state, LS::ProvedInModel);
        assert_eq!(
            outcome.caller.logical_state,
            LS::RefutedInModel,
            "{outcome:?}"
        );
        assert_eq!(
            outcome.caller.obligations[0].state,
            ObligationState::Established
        );
    }

    #[test]
    fn empty_caller_precondition_is_vacuous_not_proved() {
        let good = load(GOOD_SRC, "step");
        let callee_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let caller = step_caller();
        let caller_contract = Contract::parse("used < 0 && used > 0", PROGRESS_POST).unwrap();
        let call = call_to(&good, &callee_contract, &["used", "limit"]);
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(good, callee_contract)],
            &[call],
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(outcome.caller.logical_state, LS::Vacuous, "{outcome:?}");
    }

    #[test]
    fn contract_changes_invalidate_by_identity_and_digest() {
        let good = load(GOOD_SRC, "step");
        let progress_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let caller = step_caller();
        let caller_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let pinned_call = call_to(&good, &progress_contract, &["used", "limit"]);

        // Postcondition change (callee still proves the new one):
        // the caller's pinned digest no longer resolves.
        let range_contract = Contract::parse(LAB_PRE, RANGE_POST).unwrap();
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(good.clone(), range_contract)],
            std::slice::from_ref(&pinned_call),
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(outcome.caller.logical_state, LS::Open, "{outcome:?}");
        assert_eq!(
            outcome.caller.obligations[0].state,
            ObligationState::Invalidated
        );
        assert!(
            outcome
                .caller
                .diagnostics
                .iter()
                .any(|d| d.contains("changed"))
        );

        // Precondition change likewise invalidates.
        let stronger = Contract::parse(
            "1 <= limit && limit <= 255 && 0 <= used && used < limit",
            PROGRESS_POST,
        )
        .unwrap();
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(good.clone(), stronger)],
            std::slice::from_ref(&pinned_call),
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(
            outcome.caller.obligations[0].state,
            ObligationState::Invalidated
        );

        // Line shift only: identical digest, caller still proved.
        let shifted = load(&format!("\n\n{GOOD_SRC}"), "step");
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(shifted, progress_contract.clone())],
            &[pinned_call],
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(
            outcome.caller.logical_state,
            LS::ProvedInModel,
            "{outcome:?}"
        );
    }

    #[test]
    fn same_bare_name_different_identity_does_not_resolve() {
        let good = load(GOOD_SRC, "step");
        let contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let mut beta_body = good.clone();
        beta_body.symbol = "Beta::step".to_string();
        let caller = step_caller();
        let caller_decl = ContractDeclaration::from_body(
            &caller,
            Contract::parse(LAB_PRE, PROGRESS_POST).unwrap(),
        )
        .unwrap();
        let mut registry = SummaryRegistry::new();
        registry.register_proved(
            &beta_body,
            ContractDeclaration::from_body(&beta_body, contract.clone()).unwrap(),
        );
        // Caller pinned Alpha::step (never registered): unknown
        // identity, even though the bare name `step` exists.
        let call = CallApplication {
            result_var: "r".to_string(),
            callee: SymbolIdentity::new("Alpha::step").unwrap(),
            expected_digest: "0".repeat(64),
            args: vec![parse_expr("used").unwrap(), parse_expr("limit").unwrap()],
        };
        let report = check_modular_caller(
            &caller,
            &caller_decl,
            &[call],
            &registry,
            &z3(),
            TARGET,
            10_000,
        );
        assert_eq!(report.logical_state, LS::Unsupported);
        assert_eq!(report.obligations[0].state, ObligationState::UnknownCallee);
    }

    #[test]
    fn callee_overflow_violates_the_call_obligation_explicitly() {
        let inc = load(INC_SRC, "inc");
        let callee_contract = Contract::parse("0 <= x && x < 2147483647", "out == x + 1").unwrap();
        let caller = caller_typed("use_inc", &[("x", ScalarType::I32)], "r");
        let caller_contract = Contract::parse("0 <= x", "out == x + 1").unwrap();
        let call = CallApplication {
            result_var: "r".to_string(),
            callee: SymbolIdentity::new("inc").unwrap(),
            expected_digest: ContractDeclaration::from_body(&inc, callee_contract.clone())
                .unwrap()
                .digest()
                .to_string(),
            args: vec![parse_expr("x").unwrap()],
        };
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(inc.clone(), callee_contract)],
            std::slice::from_ref(&call),
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(outcome.callees[0].logical_state, LS::ProvedInModel);
        // x == i32::MAX satisfies the caller precondition but
        // overflows the callee's checked `x + 1`: violated.
        assert_eq!(
            outcome.caller.logical_state,
            LS::RefutedInModel,
            "{outcome:?}"
        );
        assert_eq!(
            outcome.caller.obligations[0].state,
            ObligationState::Violated
        );
        // Concrete replay agrees: checked overflow is a panic.
        let callees: BTreeMap<String, TypedBody> = [("inc".to_string(), inc)].into_iter().collect();
        let replay = eval_modular(
            &caller,
            &[call],
            &callees,
            &inputs(&[("x", i32::MAX as i128)]),
        );
        assert!(matches!(
            replay,
            Err(cognicode_core::domain::verification::EvalError::PanicOverflow { .. })
        ));
    }

    #[test]
    fn real_product_body_sheet_is_proved_with_its_independent_contract() {
        let sheet = all_sheets()
            .into_iter()
            .find(|s| s.symbol == "QueuePolicy::admits")
            .unwrap();
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/application/change_tracking/scheduling.rs"
        );
        let text = std::fs::read_to_string(path).expect("scheduling.rs readable");
        let body = load(&text, "QueuePolicy::admits");
        let contract = Contract::parse(&sheet.pre, &sheet.post).unwrap();
        let report = check_contract(&body, &contract, &z3(), TARGET, 10_000);
        assert_eq!(report.logical_state, LS::ProvedInModel, "{report:?}");
        assert_eq!(report.symbol, "QueuePolicy::admits");
    }

    #[test]
    fn manifest_use_case_proves_and_detects_a_stale_pin() {
        let good = load(GOOD_SRC, "step");
        let caller = step_caller();
        let manifest = ModularManifest {
            caller: ManifestFunction::new(&caller, LAB_PRE, PROGRESS_POST),
            callees: vec![ManifestFunction::new(&good, LAB_PRE, PROGRESS_POST)],
            calls: vec![ManifestCall {
                result: "r".to_string(),
                callee: "step".to_string(),
                expected_digest: None,
                args: vec!["used".to_string(), "limit".to_string()],
            }],
        };
        let outcome = verify_modular_manifest(&manifest, TARGET, &z3(), 10_000).unwrap();
        assert_eq!(outcome.callees[0].logical_state, LS::ProvedInModel);
        assert_eq!(
            outcome.caller.logical_state,
            LS::ProvedInModel,
            "{outcome:?}"
        );

        let mut stale = manifest;
        stale.calls[0].expected_digest = Some("0".repeat(64));
        let outcome = verify_modular_manifest(&stale, TARGET, &z3(), 10_000).unwrap();
        assert_eq!(
            outcome.caller.obligations[0].state,
            ObligationState::Invalidated
        );
        assert_ne!(outcome.caller.logical_state, LS::ProvedInModel);
    }

    #[test]
    fn unproved_callee_never_becomes_a_summary() {
        // Edge body cannot prove progress: registering it must
        // fail, so the caller sees an unknown callee, not a proof.
        let edge = load(EDGE_SRC, "step");
        let callee_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let caller = step_caller();
        let caller_contract = Contract::parse(LAB_PRE, PROGRESS_POST).unwrap();
        let call = call_to(&edge, &callee_contract, &["used", "limit"]);
        let outcome = verify_modular_bodies(
            &caller,
            &caller_contract,
            &[(edge, callee_contract)],
            &[call],
            TARGET,
            &z3(),
            10_000,
        )
        .unwrap();
        assert_eq!(outcome.callees[0].logical_state, LS::RefutedInModel);
        assert_eq!(outcome.caller.logical_state, LS::Unsupported, "{outcome:?}");
        assert_eq!(
            outcome.caller.obligations[0].state,
            ObligationState::UnknownCallee
        );
    }
}
