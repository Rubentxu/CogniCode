//! AFV-09 (CGH-367): selective refinement inference over the
//! AFV-01/AFV-03 engine — candidates (intervals, comparisons,
//! affine relations, callee preconditions) classified as proven
//! facts, admitted hypotheses, discarded or open; an incorrect
//! progress goal that cannot close by weakening or by assuming
//! output facts; vacuous precondition handling; solver timeout
//! and out-of-fragment preservation; explanation by proof
//! identity for context-pack/Guard-style observers; and the
//! measured candidate-set matrix. Real verdicts run on Z3 under
//! `smt-z3`; stub-solver tests cover the open-state paths.

use std::sync::atomic::{AtomicUsize, Ordering};

use cognicode_core::application::context_pack::formal::{Disposition, Provenance};
use cognicode_core::application::verification::infer_symbol;
use cognicode_core::domain::verification::port::{
    SmtSolver, SolverError, SolverOutcome, SourceFile,
};
use cognicode_core::domain::verification::{
    CallApplication, CandidateClass, CandidateKind, CandidateScope, Contract, ContractDeclaration,
    Expr, GoalDisposition, InferenceOptions, InferenceReport, LogicalState, RefinementRole,
    ScalarParam, ScalarType, SourceSpan, Stmt, SummaryRegistry, SymbolIdentity, TypedBody,
    TypedBodyProvider, explain_goal, explain_obligation, infer_call_refinements, infer_refinements,
    parse_expr,
};
use cognicode_core::infrastructure::verification::RustScalarBodyProvider;

const TARGET: &str = "x86_64-unknown-linux-gnu";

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

struct CountingSolver<S> {
    inner: S,
    calls: AtomicUsize,
}

impl<S: SmtSolver> SmtSolver for CountingSolver<S> {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn check(
        &self,
        smtlib: &str,
        variables: &[String],
        timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.check(smtlib, variables, timeout_ms)
    }
}

const GOOD_STEP_SRC: &str =
    "pub fn step(used: i32, limit: i32) -> i32 { if used < limit { used + 1 } else { used } }\n";
const IDLE_STEP_SRC: &str = "pub fn step(used: i32, limit: i32) -> i32 { used }\n";
const CLAMP_SRC: &str = "pub fn clamp_nonneg(x: i32) -> i32 { if x < 0 { 0 } else { x } }\n";
const PROGRESS_POST: &str = "((used < limit && out == used + 1) || (used == limit && out == used))";

fn step_native(used: i32, limit: i32) -> i32 {
    if used < limit { used + 1 } else { used }
}

fn progress_holds(used: i32, limit: i32, out: i32) -> bool {
    (used < limit && out == used + 1) || (used == limit && out == used)
}

fn by_text<'a>(
    report: &'a InferenceReport,
    text: &str,
) -> &'a cognicode_core::domain::verification::RefinementCandidate {
    report
        .candidates
        .iter()
        .find(|c| c.text == text)
        .unwrap_or_else(|| {
            panic!(
                "candidate `{text}` present in {:?}",
                report
                    .candidates
                    .iter()
                    .map(|c| &c.text)
                    .collect::<Vec<_>>()
            )
        })
}

fn assert_partition(report: &InferenceReport) {
    let m = &report.metrics;
    let sum = m.proven
        + m.admitted
        + m.still_candidate
        + m.discarded_incompatible
        + m.discarded_not_proved
        + m.open
        + m.out_of_fragment;
    assert_eq!(sum, m.candidates_total, "metrics partition: {report:?}");
    assert_eq!(m.candidates_total, report.candidates.len());
    assert_eq!(
        m.admitted,
        report.admitted_hypothesis_ids.len(),
        "admitted ids publish the admitted set"
    );
    assert_eq!(m.proven, report.proven_fact_ids.len());
    assert!(
        report.candidates.iter().all(|c| !c.reason.is_empty()),
        "every candidate carries a reason"
    );
}

// ---------- stub-solver tests (always on) ----------

#[test]
fn timeout_preserves_open_candidates_and_goal() {
    let body = load(GOOD_STEP_SRC, "step");
    let contract = Contract::parse("true", PROGRESS_POST).unwrap();
    let report = infer_refinements(
        &body,
        &contract,
        &UnknownSolver,
        TARGET,
        &InferenceOptions::default(),
    );
    assert_eq!(report.initial_state, LogicalState::Open);
    assert_eq!(report.disposition, GoalDisposition::Open);
    assert_eq!(report.metrics.proven, 0);
    assert_eq!(report.metrics.admitted, 0);
    assert!(report.metrics.open > 0, "{report:?}");
    assert!(report.metrics.solver_queries > 0);
    assert_partition(&report);
}

#[test]
fn out_of_fragment_and_unparseable_supplied_candidates_are_preserved() {
    let body = load(GOOD_STEP_SRC, "step");
    let contract = Contract::parse("true", PROGRESS_POST).unwrap();
    let options = InferenceOptions {
        extra_candidates: vec![
            "used * limit < 3".to_string(),
            "used %% limit == 0".to_string(),
            "ghost > 1".to_string(),
        ],
        ..InferenceOptions::default()
    };
    let report = infer_refinements(&body, &contract, &UnknownSolver, TARGET, &options);
    for text in ["used * limit < 3", "used %% limit == 0", "ghost > 1"] {
        let cand = by_text(&report, text);
        assert_eq!(cand.class, CandidateClass::OutOfFragment, "{cand:?}");
        assert_eq!(cand.role, RefinementRole::Candidate);
        assert!(!cand.reason.is_empty());
    }
    assert_eq!(report.metrics.out_of_fragment, 3);
    assert_partition(&report);
}

#[test]
fn explain_by_unknown_id_returns_none() {
    let body = load(GOOD_STEP_SRC, "step");
    let contract = Contract::parse("true", PROGRESS_POST).unwrap();
    let report = infer_refinements(
        &body,
        &contract,
        &UnknownSolver,
        TARGET,
        &InferenceOptions::default(),
    );
    assert!(explain_goal(&report, "goal-does-not-exist").is_none());
    assert!(explain_obligation(std::slice::from_ref(&report), "goal-does-not-exist").is_none());
    let explanation = explain_goal(&report, &report.goal.id).expect("own goal id resolves");
    assert_eq!(explanation.goal_id, report.goal.id);
    assert_eq!(explanation.post_text, PROGRESS_POST);
    assert!(
        explanation.proven_facts.is_empty(),
        "nothing was proved under the stub solver"
    );
}

// ---------- real Z3 tests ----------

#[cfg(feature = "smt-z3")]
mod real_backend {
    use super::*;
    use cognicode_core::infrastructure::verification::Z3InProcessSolver;

    fn z3() -> Z3InProcessSolver {
        Z3InProcessSolver::new(10_000)
    }

    fn opts() -> InferenceOptions {
        InferenceOptions {
            timeout_ms: 10_000,
            ..InferenceOptions::default()
        }
    }

    #[test]
    fn admitted_hypothesis_closes_previously_open_progress_goal() {
        // Native oracle: under any admitted relational hypothesis
        // of the used/limit shape, the good body really progresses.
        for used in [-2i32, 0, 3, 255] {
            for limit in [-1i32, 0, 3, 10] {
                if used <= limit {
                    let native_out = step_native(used, limit);
                    assert!(
                        progress_holds(used, limit, native_out),
                        "native progress used={used} limit={limit} out={native_out}"
                    );
                }
            }
        }

        let sources = vec![source("fixture.rs", GOOD_STEP_SRC)];
        let report = infer_symbol(
            &sources,
            "step",
            "true",
            PROGRESS_POST,
            TARGET,
            &z3(),
            &opts(),
        )
        .unwrap();
        assert_eq!(
            report.initial_state,
            LogicalState::RefutedInModel,
            "{report:?}"
        );
        assert_eq!(report.disposition, GoalDisposition::ClosedUnderAssumptions);
        assert_eq!(
            report.goal.post_text, PROGRESS_POST,
            "the goal is never weakened"
        );
        assert!(!report.admitted_hypothesis_ids.is_empty());
        for id in &report.admitted_hypothesis_ids {
            let cand = report
                .candidates
                .iter()
                .find(|c| &c.id == id)
                .expect("admitted id resolves");
            assert_eq!(cand.role, RefinementRole::AdmittedHypothesis);
            assert_eq!(cand.class, CandidateClass::Admitted);
            assert!(
                ["used < limit", "used <= limit", "used == limit"].contains(&cand.text.as_str()),
                "admitted hypothesis is a relational bound, got `{}`",
                cand.text
            );
            assert_ne!(
                cand.scope,
                CandidateScope::Output,
                "output facts are never admitted"
            );
        }
        assert_partition(&report);
    }

    #[test]
    fn proven_output_fact_with_already_proved_goal() {
        let body = load(CLAMP_SRC, "clamp_nonneg");
        let contract = Contract::parse("true", "out >= 0").unwrap();
        let report = infer_refinements(&body, &contract, &z3(), TARGET, &opts());
        assert_eq!(
            report.initial_state,
            LogicalState::ProvedInModel,
            "{report:?}"
        );
        assert_eq!(report.disposition, GoalDisposition::AlreadyProved);
        assert_eq!(report.metrics.admitted, 0);
        let cand = by_text(&report, "out >= 0");
        assert_eq!(cand.class, CandidateClass::Proven);
        assert_eq!(cand.role, RefinementRole::ProvenFact);
        assert_eq!(cand.scope, CandidateScope::Output);
        assert_partition(&report);
    }

    #[test]
    fn incorrect_progress_goal_cannot_close_by_weakening_or_output_assumption() {
        let body = load(IDLE_STEP_SRC, "step");
        let contract = Contract::parse("true", "out == used + 1").unwrap();
        let before = contract.clone();
        let report = infer_refinements(&body, &contract, &z3(), TARGET, &opts());
        assert_eq!(
            contract, before,
            "inference never mutates the goal contract"
        );
        assert_eq!(report.goal.post_text, "out == used + 1");
        assert_eq!(
            report.initial_state,
            LogicalState::RefutedInModel,
            "{report:?}"
        );
        assert_eq!(
            report.disposition,
            GoalDisposition::Open,
            "the idle body cannot progress"
        );
        assert!(report.admitted_hypothesis_ids.is_empty());
        // The tempting output assumption exists as a candidate and
        // is discarded — the inert body contradicts it under every
        // input — never admitted.
        let tempting = by_text(&report, "out == used + 1");
        assert_eq!(
            tempting.class,
            CandidateClass::DiscardedIncompatible,
            "{tempting:?}"
        );
        assert!(
            tempting.reason.contains("contradicts the body"),
            "{tempting:?}"
        );
        assert_eq!(tempting.role, RefinementRole::Candidate);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains("remains open")),
            "{:?}",
            report.diagnostics
        );
        // Weakening the postcondition is a *different goal*, not a
        // way to close this one: its identity differs.
        let weakened = infer_refinements(
            &body,
            &Contract::parse("true", "out == used").unwrap(),
            &z3(),
            TARGET,
            &opts(),
        );
        assert_ne!(weakened.goal.id, report.goal.id);
        assert_eq!(weakened.disposition, GoalDisposition::AlreadyProved);
        assert_partition(&report);
    }

    #[test]
    fn empty_precondition_is_vacuous_not_success() {
        let body = load(
            "pub fn step(x: i32) -> i32 { if x < 10 { x + 1 } else { x } }\n",
            "step",
        );
        let contract = Contract::parse("x < 0 && x > 0", "out > x").unwrap();
        let report = infer_refinements(&body, &contract, &z3(), TARGET, &opts());
        assert_eq!(report.initial_state, LogicalState::Vacuous, "{report:?}");
        assert_eq!(report.disposition, GoalDisposition::VacuousPre);
        assert_eq!(
            report.metrics.proven, 0,
            "nothing is proved over an empty domain"
        );
        assert_eq!(report.metrics.admitted, 0, "an empty domain closes nothing");
        assert!(
            report
                .candidates
                .iter()
                .all(|c| c.class == CandidateClass::Open),
            "every candidate preserves the open state"
        );
        assert_partition(&report);
    }

    #[test]
    fn incompatible_and_not_proved_candidates_are_discarded_with_reason() {
        let body = load(CLAMP_SRC, "clamp_nonneg");
        let contract = Contract::parse("x >= 0 && x < 10", "out >= 0").unwrap();
        let options = InferenceOptions {
            extra_candidates: vec!["x > 100".to_string(), "out >= 5".to_string()],
            ..opts()
        };
        let report = infer_refinements(&body, &contract, &z3(), TARGET, &options);
        let incompatible = by_text(&report, "x > 100");
        assert_eq!(
            incompatible.class,
            CandidateClass::DiscardedIncompatible,
            "{incompatible:?}"
        );
        assert!(incompatible.reason.contains("contradicts the precondition"));
        let not_proved = by_text(&report, "out >= 5");
        assert_eq!(
            not_proved.class,
            CandidateClass::DiscardedNotProved,
            "{not_proved:?}"
        );
        assert!(!not_proved.reason.is_empty());
        assert_partition(&report);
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

    #[test]
    fn call_inference_admits_callee_precondition_atom() {
        let callee = load(
            "pub fn inc_bounded(x: i32, limit: i32) -> i32 { x + 1 }\n",
            "inc_bounded",
        );
        let callee_contract = Contract::parse("x < limit", "out == x + 1").unwrap();
        let decl = ContractDeclaration::from_body(&callee, callee_contract).unwrap();
        let digest = decl.digest().to_string();
        let mut registry = SummaryRegistry::new();
        registry.register_proved(&callee, decl);

        let caller = TypedBody {
            symbol: "advance".to_string(),
            file: "caller.rs".to_string(),
            span: span(),
            params: vec![
                ScalarParam {
                    name: "used".to_string(),
                    ty: ScalarType::I32,
                    span: span(),
                },
                ScalarParam {
                    name: "limit".to_string(),
                    ty: ScalarType::I32,
                    span: span(),
                },
            ],
            self_fields: Vec::new(),
            return_type: ScalarType::I32,
            body: vec![Stmt::Return(Expr::Var("r".to_string()))],
            body_digest: "advance".to_string(),
            profile: "rust-scalar-v1".to_string(),
        };
        let caller_decl = ContractDeclaration::from_texts(
            SymbolIdentity::new("advance").unwrap(),
            caller.params.clone(),
            Vec::new(),
            ScalarType::I32,
            "1 <= limit && limit <= 255",
            "out == used + 1",
            std::collections::BTreeSet::new(),
        )
        .unwrap();
        let call = CallApplication {
            result_var: "r".to_string(),
            callee: SymbolIdentity::new("inc_bounded").unwrap(),
            expected_digest: digest,
            args: vec![parse_expr("used").unwrap(), parse_expr("limit").unwrap()],
        };
        let report = infer_call_refinements(
            &caller,
            &caller_decl,
            &call,
            &registry,
            &z3(),
            TARGET,
            &opts(),
        );
        assert_eq!(
            report.initial_state,
            LogicalState::RefutedInModel,
            "{report:?}"
        );
        assert_eq!(report.disposition, GoalDisposition::ClosedUnderAssumptions);
        let admitted: Vec<_> = report
            .candidates
            .iter()
            .filter(|c| c.class == CandidateClass::Admitted)
            .collect();
        assert!(
            admitted.iter().any(|c| c.scope == CandidateScope::Call
                && c.kind == CandidateKind::CalleePrecondition
                && c.text == "used < limit"),
            "callee precondition atom admitted: {admitted:?}"
        );
        assert_partition(&report);
    }

    #[test]
    fn explain_returns_only_proven_facts_and_the_goal() {
        let body = load(CLAMP_SRC, "clamp_nonneg");
        let contract = Contract::parse("true", "out >= 0").unwrap();
        let report = infer_refinements(&body, &contract, &z3(), TARGET, &opts());
        let explanation = explain_obligation(std::slice::from_ref(&report), &report.goal.id)
            .expect("the obligation resolves by identity");
        assert_eq!(explanation.goal_id, report.goal.id);
        assert_eq!(explanation.symbol, "clamp_nonneg");
        assert_eq!(explanation.pre_text, "true");
        assert_eq!(explanation.post_text, "out >= 0");
        assert!(!explanation.proven_facts.is_empty());
        for fact in &explanation.proven_facts {
            assert_eq!(fact.class, CandidateClass::Proven);
            assert_eq!(fact.role, RefinementRole::ProvenFact);
            assert!(report.proven_fact_ids.contains(&fact.id));
        }
        let explained_ids: std::collections::BTreeSet<&str> = explanation
            .proven_facts
            .iter()
            .map(|f| f.id.as_str())
            .collect();
        let proven_ids: std::collections::BTreeSet<&str> =
            report.proven_fact_ids.iter().map(String::as_str).collect();
        assert_eq!(
            explained_ids, proven_ids,
            "explanation facts are exactly the proven set"
        );
    }

    #[test]
    fn context_pack_and_guard_observe_identity_without_reinferring() {
        let counting = CountingSolver {
            inner: z3(),
            calls: AtomicUsize::new(0),
        };
        let body = load(CLAMP_SRC, "clamp_nonneg");
        let contract = Contract::parse("true", "out >= 0").unwrap();
        let report = infer_refinements(&body, &contract, &counting, TARGET, &opts());
        let queries_after_inference = counting.calls.load(Ordering::SeqCst);
        assert!(queries_after_inference > 0);

        // A context-pack/Guard-style observer annotates the
        // published identities with the formal-context vocabulary
        // (inference provenance, consultive disposition) and looks
        // the obligation up — no solver query, no second inference.
        let registry = vec![report.clone()];
        let explanation = explain_obligation(&registry, &report.goal.id)
            .expect("observer resolves the proof identity");
        let observation = serde_json::json!({
            "goal_id": explanation.goal_id,
            "symbol": explanation.symbol,
            "provenance": Provenance::Inference.code(),
            "disposition": Disposition::Consultive.code(),
            "proven_fact_ids": explanation.proven_facts.iter().map(|f| &f.id).collect::<Vec<_>>(),
            "admitted_hypothesis_ids": report.admitted_hypothesis_ids,
        });
        let rendered = observation.to_string();
        assert!(rendered.contains(&report.goal.id));
        assert!(rendered.contains("inference"));
        assert!(rendered.contains("consultive"));
        assert_eq!(
            counting.calls.load(Ordering::SeqCst),
            queries_after_inference,
            "observing the identity ran no further solver query"
        );
        // No inferred candidate is published with a binding role.
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(
            !serialized.contains("\"required\""),
            "no required-intent role: {serialized}"
        );
    }

    #[test]
    fn inference_matrix_measured() {
        let cases: Vec<(&str, InferenceReport)> = vec![
            (
                "progress-open",
                infer_refinements(
                    &load(GOOD_STEP_SRC, "step"),
                    &Contract::parse("true", PROGRESS_POST).unwrap(),
                    &z3(),
                    TARGET,
                    &opts(),
                ),
            ),
            (
                "clamp-proved",
                infer_refinements(
                    &load(CLAMP_SRC, "clamp_nonneg"),
                    &Contract::parse("true", "out >= 0").unwrap(),
                    &z3(),
                    TARGET,
                    &opts(),
                ),
            ),
            (
                "clamp-unbounded",
                infer_refinements(
                    &load(CLAMP_SRC, "clamp_nonneg"),
                    &Contract::parse("true", "out >= 0 && out <= 10").unwrap(),
                    &z3(),
                    TARGET,
                    &opts(),
                ),
            ),
            (
                "idle-incorrect",
                infer_refinements(
                    &load(IDLE_STEP_SRC, "step"),
                    &Contract::parse("true", "out == used + 1").unwrap(),
                    &z3(),
                    TARGET,
                    &opts(),
                ),
            ),
            (
                "empty-pre",
                infer_refinements(
                    &load(
                        "pub fn step(x: i32) -> i32 { if x < 10 { x + 1 } else { x } }\n",
                        "step",
                    ),
                    &Contract::parse("x < 0 && x > 0", "out > x").unwrap(),
                    &z3(),
                    TARGET,
                    &opts(),
                ),
            ),
        ];
        for (name, report) in &cases {
            let m = &report.metrics;
            let admitted_texts: Vec<&str> = report
                .candidates
                .iter()
                .filter(|c| c.class == CandidateClass::Admitted)
                .map(|c| c.text.as_str())
                .collect();
            println!(
                "AFV09CASE {name} disposition={:?} initial={:?} admitted_texts={admitted_texts:?} total={} proven={} admitted={} candidate={} discarded_incompatible={} discarded_not_proved={} open={} out_of_fragment={} queries={} truncated={}",
                report.disposition,
                report.initial_state,
                m.candidates_total,
                m.proven,
                m.admitted,
                m.still_candidate,
                m.discarded_incompatible,
                m.discarded_not_proved,
                m.open,
                m.out_of_fragment,
                m.solver_queries,
                m.generated_truncated,
            );
            assert_partition(report);
            assert!(
                m.solver_queries > 0,
                "{name}: cost measured in solver queries"
            );
        }
        // The unbounded clamp goal refutes as stated (native
        // oracle: clamp_nonneg(20) == 20 violates out <= 10) and
        // closes only under an admitted input bound.
        let clamp_unbounded = cases
            .iter()
            .find(|(n, _)| *n == "clamp-unbounded")
            .unwrap()
            .1
            .clone();
        assert_eq!(clamp_unbounded.initial_state, LogicalState::RefutedInModel);
        assert_eq!(
            clamp_unbounded.disposition,
            GoalDisposition::ClosedUnderAssumptions
        );
        assert!(
            clamp_unbounded.admitted_hypothesis_ids.iter().any(|id| {
                let c = clamp_unbounded
                    .candidates
                    .iter()
                    .find(|c| &c.id == id)
                    .unwrap();
                // Any input upper bound on x that the search
                // admitted names the missing hypothesis (the
                // exact bound depends on solver witness order).
                c.scope == CandidateScope::Input
                    && (c.text.starts_with("x <=") || c.text.starts_with("x <"))
            }),
            "admitted input bound names the missing hypothesis: {:?}",
            clamp_unbounded.admitted_hypothesis_ids
        );
        assert_eq!(
            {
                let mut v = 20i32;
                if v < 0 {
                    v = 0
                }
                v
            },
            20,
            "native oracle witness"
        );

        let timeout_report = infer_refinements(
            &load(GOOD_STEP_SRC, "step"),
            &Contract::parse("true", PROGRESS_POST).unwrap(),
            &UnknownSolver,
            TARGET,
            &opts(),
        );
        let m = &timeout_report.metrics;
        println!(
            "AFV09CASE timeout-stub disposition={:?} total={} open={} queries={}",
            timeout_report.disposition, m.candidates_total, m.open, m.solver_queries
        );
        assert!(m.open > 0);
        assert_partition(&timeout_report);
    }
}
