//! AFV-10 (CGH-368): loop invariants, separate termination, BMC bounds.
//!
//! Corpus: the laboratory counter/accumulator family
//! (`count_to`, `count_double`, bound/body mutants, a stuck loop),
//! the independent task-draining and project-timeline fixtures in
//! `fixtures/loop-invariants/`, and the Kani/Flux comparables run
//! by `fixtures/loop-invariants/run-oracles.sh` (evidence logs are
//! committed beside the fixtures; this file covers the rust-loop-v1
//! side). Native twins below are the authorized execution of the
//! fixture functions; the analyzer itself only ever executes the
//! lowered IR during witness replay.

use std::collections::BTreeMap;

use cognicode_core::application::verification::{LoopTexts, verify_loop_symbol};
use cognicode_core::domain::verification::port::{
    SmtSolver, SolverError, SolverOutcome, SourceFile,
};
use cognicode_core::domain::verification::{
    LoopProgram, LoopSpec, LoopState, TerminationState, TypedBodyProvider, check_loop,
    eval_loop_concrete, parse_loop_expr,
};
use cognicode_core::infrastructure::verification::{
    RustLoopBodyProvider, RustScalarBodyProvider, UnsupportedSolver,
};

const TARGET: &str = "x86_64-unknown-linux-gnu";

fn load_loop(text: &str, symbol: &str) -> LoopProgram {
    RustLoopBodyProvider
        .load_loop(
            &[SourceFile {
                path: "fixture.rs".to_string(),
                text: text.to_string(),
            }],
            symbol,
        )
        .expect("fixture loads into the loop profile")
}

fn sources(text: &str) -> Vec<SourceFile> {
    vec![SourceFile {
        path: "fixture.rs".to_string(),
        text: text.to_string(),
    }]
}

const COUNT_TO_SRC: &str =
    "pub fn count_to(n: usize) -> usize { let mut i: usize = 0; while i < n { i += 1; } i }\n";
const COUNT_DOUBLE_SRC: &str = "pub fn count_double(n: usize) -> usize { let mut i: usize = 0; let mut acc: usize = 0; while i < n { acc += 2; i += 1; } acc }\n";
const COUNT_DOUBLE_MUTANT_SRC: &str = "pub fn count_double(n: usize) -> usize { let mut i: usize = 0; let mut acc: usize = 0; while i <= n { acc += 2; i += 1; } acc }\n";
const COUNT_DOUBLE_BODY_MUTANT_SRC: &str = "pub fn count_double(n: usize) -> usize { let mut i: usize = 0; let mut acc: usize = 0; while i < n { acc += 1; i += 1; } acc }\n";
const STUCK_SRC: &str = "pub fn stuck(n: usize) -> usize { let mut i: usize = 0; let mut acc: usize = 0; while i < n { acc += 0; } acc }\n";

fn count_to_native(n: usize) -> usize {
    let mut i: usize = 0;
    while i < n {
        i += 1;
    }
    i
}

fn count_double_native(n: usize) -> usize {
    let mut i: usize = 0;
    let mut acc: usize = 0;
    while i < n {
        acc += 2;
        i += 1;
    }
    acc
}

fn spec(
    bound: Option<usize>,
    pre: &str,
    invariant: &str,
    variant: Option<&str>,
    post: &str,
) -> LoopSpec {
    LoopSpec {
        harness: "afv10".to_string(),
        bound,
        pre: parse_loop_expr(pre).unwrap(),
        pre_text: pre.to_string(),
        invariant: parse_loop_expr(invariant).unwrap(),
        invariant_text: invariant.to_string(),
        variant: variant.map(|v| parse_loop_expr(v).unwrap()),
        variant_text: variant.map(str::to_string),
        post: parse_loop_expr(post).unwrap(),
        post_text: post.to_string(),
    }
}

fn double_spec(bound: Option<usize>) -> LoopSpec {
    spec(
        bound,
        "n <= 10",
        "i <= n && acc == 2 * i",
        Some("n - i"),
        "out == 2 * n",
    )
}

/// A solver that can never decide: proves timeouts never promote.
struct UnknownSolver;

impl SmtSolver for UnknownSolver {
    fn name(&self) -> &str {
        "stub-unknown"
    }
    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        let _ = timeout_ms;
        Ok(SolverOutcome::Unknown("stub timeout".to_string()))
    }
}

#[test]
fn loop_ir_matches_native_twins_on_a_grid() {
    let count_to = load_loop(COUNT_TO_SRC, "count_to");
    let count_double = load_loop(COUNT_DOUBLE_SRC, "count_double");
    for n in 0..=12usize {
        let inputs: BTreeMap<String, i128> = BTreeMap::from([("n".to_string(), n as i128)]);
        let (_, out, iters) = eval_loop_concrete(&count_to, &inputs, 100).unwrap();
        assert_eq!(out, count_to_native(n) as i128, "count_to n={n}");
        assert_eq!(iters, n, "count_to iterations n={n}");
        let (_, out, iters) = eval_loop_concrete(&count_double, &inputs, 100).unwrap();
        assert_eq!(out, count_double_native(n) as i128, "count_double n={n}");
        assert_eq!(iters, n, "count_double iterations n={n}");
    }
}

#[test]
fn scalar_profile_still_refuses_loops_and_loop_profile_is_distinct() {
    let err = RustScalarBodyProvider
        .load(&sources(COUNT_DOUBLE_SRC), "count_double")
        .expect_err("scalar profile must keep refusing loops");
    assert!(
        matches!(
            err,
            cognicode_core::domain::verification::ProviderError::Unsupported { .. }
        ),
        "scalar profile must refuse the loop body as Unsupported: {err}"
    );
    let prog = load_loop(COUNT_DOUBLE_SRC, "count_double");
    assert_eq!(prog.profile, "rust-loop-v1");
    assert_eq!(
        prog.state_vars
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        vec!["i", "acc"]
    );
}

#[test]
fn timeout_is_open_never_proved_and_missing_backend_is_unsupported() {
    let prog = load_loop(COUNT_DOUBLE_SRC, "count_double");
    let open = check_loop(&prog, &double_spec(None), &UnknownSolver, TARGET, 5_000);
    assert_eq!(open.state, LoopState::Open, "{:?}", open.diagnostics);
    assert!(!matches!(open.termination, TerminationState::Proved));

    let texts = LoopTexts {
        harness: "afv10".to_string(),
        bound: None,
        pre: "n <= 10".to_string(),
        invariant: "i <= n && acc == 2 * i".to_string(),
        variant: Some("n - i".to_string()),
        post: "out == 2 * n".to_string(),
    };
    let unsupported = verify_loop_symbol(
        &sources(COUNT_DOUBLE_SRC),
        "count_double",
        &texts,
        TARGET,
        &UnsupportedSolver,
        5_000,
    )
    .unwrap();
    assert_eq!(unsupported.state, LoopState::Unsupported);
    assert!(
        unsupported.evidence.elapsed_ms > 0 || !unsupported.checks.is_empty(),
        "application layer stamps evidence even for unsupported runs"
    );
}

#[test]
fn malformed_loop_specs_are_failed_reports() {
    let prog = load_loop(COUNT_DOUBLE_SRC, "count_double");
    let unknown = spec(
        None,
        "ghost <= 10",
        "i <= n && acc == 2 * i",
        Some("n - i"),
        "out == 2 * n",
    );
    let report = check_loop(&prog, &unknown, &UnknownSolver, TARGET, 5_000);
    assert_eq!(report.state, LoopState::Failed);
    assert!(report.pending.contains(&"initiation".to_string()));

    let bad_bound = spec(
        Some(0),
        "n <= 10",
        "i <= n && acc == 2 * i",
        Some("n - i"),
        "out == 2 * n",
    );
    let report = check_loop(&prog, &bad_bound, &UnknownSolver, TARGET, 5_000);
    assert_eq!(report.state, LoopState::Failed);
}

#[cfg(feature = "smt-z3")]
mod real_backend {
    use super::*;
    use cognicode_core::infrastructure::verification::Z3InProcessSolver;

    fn z3() -> Z3InProcessSolver {
        Z3InProcessSolver::new(5_000)
    }

    fn check_kinds(report: &cognicode_core::domain::verification::LoopReport) -> Vec<String> {
        report
            .checks
            .iter()
            .map(|c| format!("{}:{}", c.kind, c.name))
            .collect()
    }

    #[test]
    fn accumulator_proves_initiation_preservation_exit_and_termination() {
        let prog = load_loop(COUNT_DOUBLE_SRC, "count_double");
        let report = check_loop(&prog, &double_spec(None), &z3(), TARGET, 5_000);
        assert_eq!(
            report.state,
            LoopState::ProvedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.termination, TerminationState::Proved);
        assert!(report.pending.is_empty(), "{:?}", report.pending);
        assert_eq!(report.profile, "rust-loop-v1");
        let kinds = check_kinds(&report);
        for expected in [
            "feasibility:init",
            "initiation:initiation@0",
            "preservation:preservation@0",
            "exit:exit_post",
            "variant_nonneg:variant_nonneg",
            "variant_decrease:variant_decrease@0",
        ] {
            assert!(
                kinds.iter().any(|k| k == expected),
                "missing {expected} in {kinds:?}"
            );
        }
        assert!(
            report
                .checks
                .iter()
                .filter(|c| c.verdict == "unsat")
                .count()
                >= 5,
            "{:?}",
            report.checks
        );
        assert!(report.scope.contains("inductive"), "{}", report.scope);
    }

    #[test]
    fn counter_proves_with_its_variant() {
        let prog = load_loop(COUNT_TO_SRC, "count_to");
        let report = check_loop(
            &prog,
            &spec(None, "n <= 10", "i <= n", Some("n - i"), "out == n"),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            LoopState::ProvedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.termination, TerminationState::Proved);
    }

    #[test]
    fn bound_mutation_refutes_the_exit_obligation_exactly() {
        let prog = load_loop(COUNT_DOUBLE_MUTANT_SRC, "count_double");
        // Invariant weakened by the overshoot itself, so preservation
        // still holds and the failure lands exactly on exit_post.
        let mutant_spec = spec(
            None,
            "n <= 10",
            "i <= n + 1 && acc == 2 * i",
            Some("n - i"),
            "out == 2 * n",
        );
        let report = check_loop(&prog, &mutant_spec, &z3(), TARGET, 5_000);
        assert_eq!(
            report.state,
            LoopState::RefutedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.pending, vec!["exit_post".to_string()]);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.kind == "exit" && c.verdict == "sat"),
            "{:?}",
            report.checks
        );
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.kind == "preservation" && c.verdict == "unsat"),
            "preservation still holds for the mutant: {:?}",
            report.checks
        );
        // The mutant's Kani witness (n = 0: out = 2, expected 0) is
        // reproduced by our concrete replay of the lowered IR.
        let inputs: BTreeMap<String, i128> = BTreeMap::from([("n".to_string(), 0)]);
        let (_, out, _) = eval_loop_concrete(&prog, &inputs, 10).unwrap();
        assert_eq!(out, 2);
    }

    #[test]
    fn body_mutation_refutes_preservation_exactly() {
        let prog = load_loop(COUNT_DOUBLE_BODY_MUTANT_SRC, "count_double");
        let report = check_loop(&prog, &double_spec(None), &z3(), TARGET, 5_000);
        assert_eq!(
            report.state,
            LoopState::RefutedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.pending, vec!["preservation@0".to_string()]);
    }

    #[test]
    fn partial_correctness_without_variant_is_pending_not_proved() {
        let prog = load_loop(COUNT_DOUBLE_SRC, "count_double");
        let report = check_loop(
            &prog,
            &spec(
                None,
                "n <= 10",
                "i <= n && acc == 2 * i",
                None,
                "out == 2 * n",
            ),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            LoopState::PartialCorrectnessProved,
            "{:?}",
            report.diagnostics
        );
        assert!(matches!(
            report.termination,
            TerminationState::NotProved { .. }
        ));
        assert_eq!(
            report.pending,
            vec![
                "termination:variant_nonneg".to_string(),
                "termination:variant_decrease".to_string()
            ]
        );
    }

    #[test]
    fn wrong_variant_refutes_termination_but_not_partial_correctness() {
        let stuck = load_loop(STUCK_SRC, "stuck");
        let report = check_loop(
            &stuck,
            &spec(
                None,
                "n <= 10",
                "i <= n && acc == 0",
                Some("n - i"),
                "out == 0",
            ),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            LoopState::PartialCorrectnessProved,
            "{:?}",
            report.diagnostics
        );
        assert!(
            matches!(report.termination, TerminationState::Refuted { .. }),
            "{:?}",
            report.termination
        );
        assert_eq!(
            report.pending,
            vec!["termination:variant_decrease@0".to_string()]
        );
    }

    #[test]
    fn bmc_shows_insufficient_unwinding_and_sufficient_bound_scope() {
        let prog = load_loop(COUNT_DOUBLE_SRC, "count_double");
        let shallow = check_loop(&prog, &double_spec(Some(2)), &z3(), TARGET, 5_000);
        assert_eq!(
            shallow.state,
            LoopState::InsufficientBound,
            "{:?}",
            shallow.diagnostics
        );
        assert!(shallow.scope.contains("bounded(k=2)"), "{}", shallow.scope);
        assert!(shallow.scope.contains("insufficient"), "{}", shallow.scope);
        assert!(matches!(
            shallow.termination,
            TerminationState::NotProved { .. }
        ));

        let narrow = spec(
            Some(2),
            "n <= 2",
            "i <= n && acc == 2 * i",
            Some("n - i"),
            "out == 2 * n",
        );
        let bounded = check_loop(&prog, &narrow, &z3(), TARGET, 5_000);
        assert_eq!(
            bounded.state,
            LoopState::Bounded,
            "{:?}",
            bounded.diagnostics
        );
        assert!(
            bounded.scope.contains("NOT an inductive proof"),
            "{}",
            bounded.scope
        );
        assert!(
            bounded
                .pending
                .contains(&"inductive:preservation".to_string()),
            "{:?}",
            bounded.pending
        );
        assert!(!matches!(bounded.termination, TerminationState::Proved));
    }

    #[test]
    fn vacuous_precondition_is_its_own_state() {
        let prog = load_loop(COUNT_DOUBLE_SRC, "count_double");
        let report = check_loop(
            &prog,
            &spec(
                None,
                "n <= 0 && n >= 1",
                "i <= n && acc == 2 * i",
                Some("n - i"),
                "out == 2 * n",
            ),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(report.state, LoopState::Vacuous, "{:?}", report.diagnostics);
    }

    fn fixture_source(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/loop-invariants")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
    }

    #[test]
    fn task_draining_fixture_is_certified() {
        let text = fixture_source("task_progress.rs");
        let prog = load_loop(&text, "drain_tasks");
        let report = check_loop(
            &prog,
            &spec(
                None,
                "done <= total && total <= 50",
                "completed + remaining == total && remaining <= total",
                Some("remaining"),
                "out == total",
            ),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            LoopState::ProvedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.termination, TerminationState::Proved);
        // Native twin agreement on the certified operation.
        fn drain_native(done: usize, total: usize) -> usize {
            let mut completed = done;
            let mut remaining = total - done;
            while remaining > 0 {
                remaining -= 1;
                completed += 1;
            }
            completed
        }
        for (done, total) in [(0usize, 0usize), (0, 5), (3, 7), (50, 50)] {
            let inputs: BTreeMap<String, i128> = BTreeMap::from([
                ("done".to_string(), done as i128),
                ("total".to_string(), total as i128),
            ]);
            let (_, out, _) = eval_loop_concrete(&prog, &inputs, 200).unwrap();
            assert_eq!(out, drain_native(done, total) as i128);
        }
    }

    #[test]
    fn project_timeline_fixture_is_certified_and_its_mutant_refuted() {
        let text = fixture_source("project_timeline.rs");
        let prog = load_loop(&text, "plan_span");
        let good = spec(
            None,
            "start_week <= horizon_week && horizon_week <= 52",
            "planned + start_week == week && week <= horizon_week",
            Some("horizon_week - week"),
            "out + start_week == horizon_week",
        );
        let report = check_loop(&prog, &good, &z3(), TARGET, 5_000);
        assert_eq!(
            report.state,
            LoopState::ProvedInModel,
            "{:?}",
            report.diagnostics
        );

        let mutant_src = text.replace("while week < horizon_week", "while week <= horizon_week");
        let mutant = load_loop(&mutant_src, "plan_span");
        // Preservation-strength invariant so the overshoot fails at exit.
        let mutant_spec = spec(
            None,
            "start_week <= horizon_week && horizon_week <= 52",
            "planned + start_week == week && week <= horizon_week + 1",
            Some("horizon_week - week"),
            "out + start_week == horizon_week",
        );
        let refuted = check_loop(&mutant, &mutant_spec, &z3(), TARGET, 5_000);
        assert_eq!(
            refuted.state,
            LoopState::RefutedInModel,
            "{:?}",
            refuted.diagnostics
        );
        assert_eq!(refuted.pending, vec!["exit_post".to_string()]);
    }
}
