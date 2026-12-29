//! AFV-06 cost measurement: cold preparation+solve vs warm reuse.
//!
//! Run: `cargo bench -p cognicode-core --bench formal_reuse_benchmarks`
//!
//! Arms, labelled by what they actually pay:
//!
//! - `cold_prepare_and_stub_solve` — frontend load + symbolic
//!   execution + query build + a stub solver (Sat/Unsat toggle).
//!   The stub is instant, so this arm is an upper bound on
//!   preparation cost, NOT solver evidence; real solver time is
//!   the `smt-z3` integration module's printed cold/warm pair.
//! - `prepare_only` — load + symbolic execution + one query build.
//! - `fingerprint` — the exact-content obligation identity.
//! - `warm_resolve` — store lookup + scope resolution (no solver).
//! - `noformal_eval` — non-formal analysis of the same IR
//!   (`eval_body` on boundary inputs): the path that never builds
//!   a fingerprint. Comparing its cost with `fingerprint` +
//!   `warm_resolve` prices the reuse machinery honestly instead
//!   of asserting it free.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;

use criterion::{Criterion, black_box, criterion_group, criterion_main};

use cognicode_core::application::change_tracking::cost::CostEstimator;
use cognicode_core::application::change_tracking::formal_reuse::{
    FormalFingerprint, FormalInputs, FormalProofStore, FormalVerifyRequest, OverlayTag,
    SolverIdentity, StoredFormalProof, obligation_scope, verify_formal_cached,
};
use cognicode_core::application::change_tracking::read_scope::{
    ChangedFacts, ReadBreadth, ScopedRead,
};
use cognicode_core::application::change_tracking::scheduling::{
    ConsumerClass, Coordinator, DaemonProbe, QueuePolicy, RevisionTag,
};
use cognicode_core::domain::budgets::BudgetDeclaration;
use cognicode_core::domain::evidence_kernel::ids::SnapshotId;
use cognicode_core::domain::verification::port::{
    SmtSolver, SolverError, SolverOutcome, SourceFile,
};
use cognicode_core::domain::verification::{
    Contract, ScalarType, TypedBodyProvider, Value, build_query, check_contract, eval_body, execute,
};
use cognicode_core::infrastructure::verification::RustScalarBodyProvider;

const TARGET: &str = "x86_64-unknown-linux-gnu";
const STEP_SRC: &str = "pub fn step(x: i32) -> i32 { if x < 10 { x + 1 } else { x } }\n";

struct ToggleSolver {
    next_sat: Cell<bool>,
}

impl SmtSolver for ToggleSolver {
    fn name(&self) -> &str {
        "stub"
    }
    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        _timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        let sat = self.next_sat.get();
        self.next_sat.set(!sat);
        Ok(if sat {
            SolverOutcome::Sat(BTreeMap::new())
        } else {
            SolverOutcome::Unsat
        })
    }
}

fn load_step() -> cognicode_core::domain::verification::TypedBody {
    RustScalarBodyProvider
        .load(
            &[SourceFile {
                path: "fixture.rs".to_string(),
                text: STEP_SRC.to_string(),
            }],
            "step",
        )
        .expect("step loads")
}

fn step_inputs<'a>(
    body: &'a cognicode_core::domain::verification::TypedBody,
    contract: &'a Contract,
) -> FormalInputs<'a> {
    FormalInputs {
        body,
        contract,
        target: TARGET,
        transitive: &[],
        solver: SolverIdentity {
            name: "stub".to_string(),
            descriptor: "bench-1".to_string(),
        },
        timeout_ms: 1_000,
        bound: None,
    }
}

fn formal_reuse_benches(c: &mut Criterion) {
    let body = load_step();
    let contract = Contract::parse("0 <= x && x < 10", "out > x && out <= 10").expect("contract");
    let solver = ToggleSolver {
        next_sat: Cell::new(true),
    };

    // Seed the store with the decided proof for the warm arms.
    let coord = Coordinator::new(
        QueuePolicy {
            capacity: 4,
            ci_reserved: 1,
        },
        BudgetDeclaration::none(),
        Arc::new(CostEstimator::new()),
    );
    let store = Arc::new(FormalProofStore::new());
    let seeded = verify_formal_cached(
        &coord,
        &store,
        FormalVerifyRequest {
            inputs: step_inputs(&body, &contract),
            scope: obligation_scope(
                [ScopedRead {
                    path: "fixture.rs".to_string(),
                    symbol: Some("step".to_string()),
                }],
                ReadBreadth::Pointwise,
            ),
            changed: ChangedFacts::default(),
            overlay: OverlayTag::new("bench"),
            snapshot: SnapshotId::new(7),
            revision: RevisionTag::new("rev-bench"),
            consumer: ConsumerClass::Agent,
            required: true,
            direct_units: 1,
            daemon: DaemonProbe::ABSENT,
            coverage_complete: true,
        },
        &solver,
    );
    assert!(seeded.report().is_some(), "seed proof must decide");
    let stored: StoredFormalProof = store
        .records(&FormalFingerprint::compute(&step_inputs(&body, &contract)))
        .into_iter()
        .next()
        .expect("seeded proof stored");

    let mut group = c.benchmark_group("formal_reuse");

    group.bench_function("cold_prepare_and_stub_solve", |b| {
        b.iter(|| {
            let loaded = load_step();
            let report = check_contract(
                black_box(&loaded),
                black_box(&contract),
                &solver,
                TARGET,
                1_000,
            );
            black_box(report)
        });
    });

    group.bench_function("prepare_only", |b| {
        b.iter(|| {
            let loaded = load_step();
            let symbolic = execute(black_box(&loaded));
            let query = build_query(
                &loaded.variables(),
                &[contract.pre.clone(), symbolic.path_condition.clone()],
            );
            black_box((symbolic, query))
        });
    });

    group.bench_function("fingerprint", |b| {
        b.iter(|| black_box(FormalFingerprint::compute(&step_inputs(&body, &contract))));
    });

    group.bench_function("warm_resolve", |b| {
        b.iter(|| {
            black_box(store.resolve(
                &step_inputs(&body, &contract),
                &ChangedFacts::default(),
                &OverlayTag::new("bench"),
                SnapshotId::new(7),
                true,
            ))
        });
    });

    group.bench_function("noformal_eval", |b| {
        let mut input = BTreeMap::new();
        input.insert("x".to_string(), Value::Int(9, ScalarType::I32));
        b.iter(|| black_box(eval_body(&body, &input).expect("step evals")));
    });

    let _ = stored;
    group.finish();
}

criterion_group!(benches, formal_reuse_benches);
criterion_main!(benches);
