//! AFV-06 (CGH-364): formal-proof reuse across revisions and agent
//! overlays — exact-content fingerprint (never graph equality,
//! never source SHA alone), invalidation by `<`→`<=` and by callee
//! contract, read-scope validity, overlay isolation with evidence
//! preserved, and scheduling through the existing `Coordinator`
//! (single-flight, budgets, CI reservation, cancellation with no
//! abandoned work).
//!
//! Equivalence oracle: a reused report must equal a full recompute
//! (`check_contract` over the same IR/contract/solver) — over a
//! small corpus with a stub solver here, and with real Z3 under
//! `smt-z3` below. Stub timings measure preparation+lookup only and
//! are labelled as such; they are never solver evidence.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cognicode_core::application::change_tracking::cost::CostEstimator;
use cognicode_core::application::change_tracking::formal_reuse::{
    FormalFingerprint, FormalInputs, FormalProofStore, FormalReuseReason, FormalVerifyOutcome,
    FormalVerifyRequest, OverlayTag, SolverIdentity, StoredFormalProof, TimingSummary,
    TransitiveSummary, memory_peak_kb, obligation_scope, reuse_decision, semantic_digest,
    verify_formal_cached,
};
use cognicode_core::application::change_tracking::read_scope::{
    ChangedFacts, ReadBreadth, ScopedRead,
};
use cognicode_core::application::change_tracking::scheduling::{
    ConsumerClass, Coordinator, DaemonProbe, QueuePolicy, RevisionTag, RunStatus,
};
use cognicode_core::domain::budgets::BudgetDeclaration;
use cognicode_core::domain::evidence_kernel::ids::SnapshotId;
use cognicode_core::domain::verification::port::{
    SmtSolver, SolverError, SolverOutcome, SourceFile,
};
use cognicode_core::domain::verification::{
    Contract, LogicalState, TypedBody, TypedBodyProvider, check_contract,
};
use cognicode_core::infrastructure::verification::RustScalarBodyProvider;

const TARGET: &str = "x86_64-unknown-linux-gnu";
const STEP_SRC: &str = "pub fn step(x: i32) -> i32 { if x < 10 { x + 1 } else { x } }\n";
const STEP_LE_SRC: &str = "pub fn step(x: i32) -> i32 { if x <= 10 { x + 1 } else { x } }\n";
const STEP_SHIFTED_SRC: &str = "// unrelated header comment pushing the body down\n\npub fn step(x: i32) -> i32 { if x < 10 { x + 1 } else { x } }\n";
const CLAMP_SRC: &str = "pub fn clamp_nonneg(x: i32) -> i32 { if x < 0 { 0 } else { x } }\n";
const CALLEE_V1_SRC: &str = "pub fn helper(x: i32) -> i32 { x + 1 }\n";
const CALLEE_V2_SRC: &str = "pub fn helper(x: i32) -> i32 { x + 2 }\n";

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

fn contract(pre: &str, post: &str) -> Contract {
    Contract::parse(pre, post).expect("contract parses")
}

fn stub_solver() -> SolverIdentity {
    SolverIdentity {
        name: "stub".to_string(),
        descriptor: "test-double-1".to_string(),
    }
}

fn inputs<'a>(
    body: &'a TypedBody,
    contract: &'a Contract,
    transitive: &'a [TransitiveSummary],
) -> FormalInputs<'a> {
    FormalInputs {
        body,
        contract,
        target: TARGET,
        transitive,
        solver: stub_solver(),
        timeout_ms: 1_000,
        bound: None,
    }
}

fn coordinator(capacity: usize, ci_reserved: usize, effects: Option<u64>) -> Coordinator {
    let declaration = match effects {
        Some(n) => BudgetDeclaration::effects(NonZeroU64::new(n).expect("nonzero")),
        None => BudgetDeclaration::none(),
    };
    Coordinator::new(
        QueuePolicy {
            capacity,
            ci_reserved,
        },
        declaration,
        Arc::new(CostEstimator::new()),
    )
}

/// Feasibility `Sat`, full query `Unsat` ⇒ `ProvedInModel`, counting calls.
struct ProvingSolver {
    calls: AtomicUsize,
}

impl ProvingSolver {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl SmtSolver for ProvingSolver {
    fn name(&self) -> &str {
        "stub"
    }
    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        _timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(if n.is_multiple_of(2) {
            SolverOutcome::Sat(BTreeMap::new())
        } else {
            SolverOutcome::Unsat
        })
    }
}

struct UnknownSolver {
    calls: AtomicUsize,
}

impl SmtSolver for UnknownSolver {
    fn name(&self) -> &str {
        "stub"
    }
    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        _timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(SolverOutcome::Unknown("timeout".to_string()))
    }
}

fn request<'a>(
    inputs: FormalInputs<'a>,
    changed: ChangedFacts,
    overlay: &str,
    snapshot: u64,
    revision: &str,
) -> FormalVerifyRequest<'a> {
    let scope = obligation_scope(
        [ScopedRead {
            path: inputs.body.file.clone(),
            symbol: Some(inputs.body.symbol.clone()),
        }],
        ReadBreadth::Pointwise,
    );
    FormalVerifyRequest {
        inputs,
        scope,
        changed,
        overlay: OverlayTag::new(overlay),
        snapshot: SnapshotId::new(snapshot),
        revision: RevisionTag::new(revision),
        consumer: ConsumerClass::Agent,
        required: true,
        direct_units: 1,
        daemon: DaemonProbe::ABSENT,
        coverage_complete: true,
    }
}

#[test]
fn fingerprint_sees_operator_not_line_or_sha() {
    let lt = load(STEP_SRC, "step");
    let le = load(STEP_LE_SRC, "step");
    let shifted = load(STEP_SHIFTED_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");

    let fp_lt = FormalFingerprint::compute(&inputs(&lt, &c, &[]));
    let fp_le = FormalFingerprint::compute(&inputs(&le, &c, &[]));
    let fp_shifted = FormalFingerprint::compute(&inputs(&shifted, &c, &[]));

    // `<` → `<=` conserves the graph (same symbol, same shape) but
    // is a different obligation: the fingerprint must differ.
    assert_ne!(fp_lt, fp_le, "operator change must invalidate");
    // A line moved by an unrelated edit above the body is the same
    // obligation: IR identical, fingerprint identical, span moved.
    // (The frontend's body_digest happens to be equal too — it
    // hashes only the function text — which is exactly why a
    // source SHA can never be the whole key: it cannot see the
    // contract, target, solver, limits or callees asserted below.)
    assert_eq!(lt.body_digest, shifted.body_digest);
    assert_ne!(lt.span.start_line, shifted.span.start_line);
    assert_eq!(fp_lt, fp_shifted);

    // Contract, target, solver and limits are all obligation content.
    let other_post = contract("0 <= x && x < 10", "out >= x");
    assert_ne!(
        fp_lt,
        FormalFingerprint::compute(&inputs(&lt, &other_post, &[]))
    );
    let mut variant = inputs(&lt, &c, &[]);
    variant.target = "aarch64-unknown-linux-gnu";
    assert_ne!(fp_lt, FormalFingerprint::compute(&variant));
    let mut variant = inputs(&lt, &c, &[]);
    variant.solver.descriptor = "test-double-2".to_string();
    assert_ne!(fp_lt, FormalFingerprint::compute(&variant));
    let mut variant = inputs(&lt, &c, &[]);
    variant.timeout_ms = 5_000;
    assert_ne!(fp_lt, FormalFingerprint::compute(&variant));
}

#[test]
fn callee_contract_change_invalidates_consumer_via_transitive_summary() {
    let consumer = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");
    let callee_v1 = TransitiveSummary::of(
        "helper",
        &load(CALLEE_V1_SRC, "helper"),
        &contract("true", "out > x"),
    );
    let callee_v2 = TransitiveSummary::of(
        "helper",
        &load(CALLEE_V2_SRC, "helper"),
        &contract("true", "out > x"),
    );
    assert_ne!(callee_v1.digest, callee_v2.digest);
    assert_ne!(
        FormalFingerprint::compute(&inputs(&consumer, &c, std::slice::from_ref(&callee_v1))),
        FormalFingerprint::compute(&inputs(&consumer, &c, std::slice::from_ref(&callee_v2)))
    );

    // Stored under v1; asked under v2 with an otherwise quiet change.
    let solver = ProvingSolver::new();
    let store = Arc::new(FormalProofStore::new());
    let coord = coordinator(4, 1, None);
    let first = verify_formal_cached(
        &coord,
        &store,
        request(
            inputs(&consumer, &c, std::slice::from_ref(&callee_v1)),
            ChangedFacts::default(),
            "overlay-a",
            7,
            "rev-1",
        ),
        &solver,
    );
    assert!(matches!(first, FormalVerifyOutcome::Scheduled { .. }));
    let stored = store
        .records(&FormalFingerprint::compute(&inputs(
            &consumer,
            &c,
            std::slice::from_ref(&callee_v1),
        )))
        .into_iter()
        .next()
        .expect("stored");
    let decision = reuse_decision(
        &stored,
        &inputs(&consumer, &c, std::slice::from_ref(&callee_v2)),
        &ChangedFacts::default(),
        &OverlayTag::new("overlay-a"),
        SnapshotId::new(8),
        true,
    );
    assert!(
        decision.reasons().iter().any(|r| matches!(
            r,
            FormalReuseReason::TransitiveChanged { symbol, .. } if symbol == "helper"
        )),
        "{decision:?}"
    );
    // And an unregistered dependency (dropped summary) is pending too.
    let decision = reuse_decision(
        &stored,
        &inputs(&consumer, &c, &[]),
        &ChangedFacts::default(),
        &OverlayTag::new("overlay-a"),
        SnapshotId::new(8),
        true,
    );
    assert!(
        decision.reasons().iter().any(|r| matches!(
            r,
            FormalReuseReason::UnregisteredTransitive { symbol } if symbol == "helper"
        )),
        "{decision:?}"
    );
    let _ = semantic_digest(&consumer, &c);
}

#[test]
fn reused_report_equals_full_recompute_over_corpus() {
    let cases: Vec<(&str, &str, &str, &str)> = vec![
        (STEP_SRC, "step", "0 <= x && x < 10", "out > x && out <= 10"),
        (CLAMP_SRC, "clamp_nonneg", "x < 0 || x >= 0", "out >= 0"),
        (
            "pub fn sat_add_u(a: usize, b: usize) -> usize { a.saturating_add(b) }\n",
            "sat_add_u",
            "true",
            "out >= a",
        ),
    ];
    for (src, symbol, pre, post) in cases {
        let body = load(src, symbol);
        let c = contract(pre, post);
        let solver = ProvingSolver::new();
        let store = Arc::new(FormalProofStore::new());
        let coord = coordinator(4, 1, None);

        let cold = verify_formal_cached(
            &coord,
            &store,
            request(
                inputs(&body, &c, &[]),
                ChangedFacts::default(),
                "overlay-a",
                7,
                "rev-1",
            ),
            &solver,
        );
        let cold_report = cold.report().expect("cold report").clone();
        assert_eq!(cold_report.logical_state, LogicalState::ProvedInModel);
        let calls_after_cold = solver.calls();
        assert_eq!(calls_after_cold, 2, "feasibility + full query");

        let warm = verify_formal_cached(
            &coord,
            &store,
            request(
                inputs(&body, &c, &[]),
                ChangedFacts::default(),
                "overlay-a",
                7,
                "rev-1",
            ),
            &solver,
        );
        assert!(warm.was_reused(), "second ask must be served from store");
        assert_eq!(
            solver.calls(),
            calls_after_cold,
            "warm path calls no solver"
        );
        assert_eq!(warm.report(), Some(&cold_report));

        // Independent oracle: full recompute from the pure checker.
        let recomputed = check_contract(&body, &c, &ProvingSolver::new(), TARGET, 1_000);
        assert_eq!(
            warm.report(),
            Some(&recomputed),
            "reused == recompute for {symbol}"
        );
    }
}

fn stored_step_proof(
    store: &Arc<FormalProofStore>,
    coord: &Coordinator,
    solver: &ProvingSolver,
) -> StoredFormalProof {
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");
    let outcome = verify_formal_cached(
        coord,
        store,
        request(
            inputs(&body, &c, &[]),
            ChangedFacts::default(),
            "overlay-a",
            7,
            "rev-1",
        ),
        solver,
    );
    assert!(matches!(outcome, FormalVerifyOutcome::Scheduled { .. }));
    store
        .records(&FormalFingerprint::compute(&inputs(&body, &c, &[])))
        .into_iter()
        .next()
        .expect("proof stored")
}

#[test]
fn unrelated_change_reuses_touched_read_and_truncation_revalidate() {
    let store = Arc::new(FormalProofStore::new());
    let coord = coordinator(4, 1, None);
    let solver = ProvingSolver::new();
    let stored = stored_step_proof(&store, &coord, &solver);
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");

    // Unrelated change, complete read-set: reuse.
    let unrelated = ChangedFacts::from_changed_scopes([ScopedRead {
        path: "other.rs".to_string(),
        symbol: Some("other".to_string()),
    }]);
    let decision = reuse_decision(
        &stored,
        &inputs(&body, &c, &[]),
        &unrelated,
        &OverlayTag::new("overlay-a"),
        SnapshotId::new(8),
        true,
    );
    assert!(decision.is_reusable(), "{decision:?}");
    assert_eq!(decision.report(), Some(&stored.report));

    // The read itself changed: invalidated, recompute.
    let touched = ChangedFacts::from_changed_scopes([ScopedRead {
        path: "fixture.rs".to_string(),
        symbol: Some("step".to_string()),
    }]);
    let decision = reuse_decision(
        &stored,
        &inputs(&body, &c, &[]),
        &touched,
        &OverlayTag::new("overlay-a"),
        SnapshotId::new(8),
        true,
    );
    assert!(
        decision
            .reasons()
            .iter()
            .any(|r| matches!(r, FormalReuseReason::ScopeNotValid { .. })),
        "{decision:?}"
    );

    // Escalated (facts cannot express) change: pending even when
    // the named read is untouched.
    let mut escalated = ChangedFacts::default();
    escalated.escalate("other.rs");
    let decision = reuse_decision(
        &stored,
        &inputs(&body, &c, &[]),
        &escalated,
        &OverlayTag::new("overlay-a"),
        SnapshotId::new(8),
        true,
    );
    assert!(!decision.is_reusable(), "{decision:?}");

    // Partial coverage: pending.
    let decision = reuse_decision(
        &stored,
        &inputs(&body, &c, &[]),
        &ChangedFacts::default(),
        &OverlayTag::new("overlay-a"),
        SnapshotId::new(8),
        false,
    );
    assert!(
        decision
            .reasons()
            .iter()
            .any(|r| matches!(r, FormalReuseReason::CoverageIncomplete)),
        "{decision:?}"
    );

    // Truncated stored scope: the record cannot prove what it read.
    let mut truncated_record = stored.clone();
    truncated_record.scope.truncated = true;
    let decision = reuse_decision(
        &truncated_record,
        &inputs(&body, &c, &[]),
        &ChangedFacts::default(),
        &OverlayTag::new("overlay-a"),
        SnapshotId::new(8),
        true,
    );
    assert!(
        decision
            .reasons()
            .iter()
            .any(|r| matches!(r, FormalReuseReason::ScopeNotValid { .. })),
        "truncated scope must revalidate: {decision:?}"
    );
}

#[test]
fn overlay_b_gets_no_proof_from_a_by_base_sha_alone_but_exact_content_binds_honestly() {
    let store = Arc::new(FormalProofStore::new());
    let coord = coordinator(4, 1, None);
    let solver = ProvingSolver::new();
    let stored = stored_step_proof(&store, &coord, &solver);
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");

    // B over the same base, its own read of `step` changed: no proof.
    let touched = ChangedFacts::from_changed_scopes([ScopedRead {
        path: "fixture.rs".to_string(),
        symbol: Some("step".to_string()),
    }]);
    let decision = reuse_decision(
        &stored,
        &inputs(&body, &c, &[]),
        &touched,
        &OverlayTag::new("overlay-b"),
        SnapshotId::new(9),
        true,
    );
    assert!(!decision.is_reusable(), "{decision:?}");
    assert!(decision.reasons().iter().any(|r| matches!(
        r,
        FormalReuseReason::OverlayMismatch { .. } | FormalReuseReason::ScopeNotValid { .. }
    )));

    // B with exact content, exact scope, untouched reads: the proof
    // is bound to B with its evidence and origin untouched.
    let decision = reuse_decision(
        &stored,
        &inputs(&body, &c, &[]),
        &ChangedFacts::default(),
        &OverlayTag::new("overlay-b"),
        SnapshotId::new(9),
        true,
    );
    let bound = match &decision {
        cognicode_core::application::change_tracking::formal_reuse::FormalReuseDecision::Reusable {
            proof,
            bound_overlay,
            bound_snapshot,
        } => ((**proof).clone(), bound_overlay.clone(), *bound_snapshot),
        other => panic!("expected reusable, got {other:?}"),
    };
    assert_eq!(bound.0, stored, "evidence/identity preserved verbatim");
    assert_eq!(
        bound.0.produced_in,
        SnapshotId::new(7),
        "origin snapshot kept"
    );
    assert_eq!(
        bound.0.overlay,
        OverlayTag::new("overlay-a"),
        "origin overlay kept"
    );
    assert_eq!(bound.1, OverlayTag::new("overlay-b"));
    assert_eq!(bound.2, SnapshotId::new(9));
}

#[test]
fn open_results_are_never_stored_or_served() {
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");
    let solver = UnknownSolver {
        calls: AtomicUsize::new(0),
    };
    let store = Arc::new(FormalProofStore::new());
    let coord = coordinator(4, 1, None);
    for _ in 0..2 {
        let outcome = verify_formal_cached(
            &coord,
            &store,
            request(
                inputs(&body, &c, &[]),
                ChangedFacts::default(),
                "overlay-a",
                7,
                "rev-1",
            ),
            &solver,
        );
        assert_eq!(
            outcome.report().map(|r| r.logical_state),
            Some(LogicalState::Open)
        );
        assert!(!outcome.was_reused());
    }
    assert_eq!(
        solver.calls.load(Ordering::SeqCst),
        2,
        "each ask recomputes; nothing cached"
    );
    assert!(store.is_empty());
}

#[test]
fn store_dedups_exact_content_and_preserves_distinct_scopes() {
    let store = Arc::new(FormalProofStore::new());
    let coord = coordinator(4, 1, None);
    let solver = ProvingSolver::new();
    let stored = stored_step_proof(&store, &coord, &solver);
    assert!(!store.store(stored.clone()), "exact duplicate collapses");
    assert_eq!(store.len(), 1);

    let mut other_scope = stored.clone();
    other_scope.scope = obligation_scope(
        [
            ScopedRead {
                path: "fixture.rs".to_string(),
                symbol: Some("step".to_string()),
            },
            ScopedRead {
                path: "other.rs".to_string(),
                symbol: Some("other".to_string()),
            },
        ],
        ReadBreadth::Pointwise,
    );
    assert!(store.store(other_scope), "distinct scope is preserved");
    assert_eq!(store.len(), 2);

    // JSON round-trip preserves records; unknown schema refuses.
    let json = store.to_json().expect("to_json");
    let restored = FormalProofStore::from_json(&json).expect("from_json");
    assert_eq!(restored.len(), 2);
    assert_eq!(
        restored.records(&stored.fingerprint),
        store.records(&stored.fingerprint)
    );
    assert!(FormalProofStore::from_json(r#"{"schema":"nope","records":[]}"#).is_err());
}

#[test]
fn store_refuses_undecided_states() {
    let mut record = {
        let store = Arc::new(FormalProofStore::new());
        let coord = coordinator(4, 1, None);
        let solver = ProvingSolver::new();
        stored_step_proof(&store, &coord, &solver)
    };
    record.report.logical_state = LogicalState::Open;
    let store = FormalProofStore::new();
    assert!(!store.store(record));
    assert!(store.is_empty());
}

// ---------- Scheduler: single-flight, cancellation, budgets ----------

struct Gate {
    open: Mutex<bool>,
    cv: std::sync::Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(false),
            cv: std::sync::Condvar::new(),
        })
    }
    fn wait(&self) {
        let mut guard = self.open.lock().expect("gate lock");
        while !*guard {
            guard = self.cv.wait(guard).expect("gate condvar");
        }
    }
    fn open(&self) {
        *self.open.lock().expect("gate lock") = true;
        self.cv.notify_all();
    }
}

/// First solver call blocks on the gate (observed cancellation
/// points are channel/condvar waits, never sleeps); later calls pass.
struct BlockingProvingSolver {
    calls: AtomicUsize,
    gate: Arc<Gate>,
}

impl SmtSolver for BlockingProvingSolver {
    fn name(&self) -> &str {
        "stub"
    }
    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        _timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        // Every call waits while the gate is closed (it stays open
        // once opened, so post-release calls pass straight through):
        // concurrent leaders deterministically hold their slots.
        self.gate.wait();
        Ok(if n.is_multiple_of(2) {
            SolverOutcome::Sat(BTreeMap::new())
        } else {
            SolverOutcome::Unsat
        })
    }
}

fn wait_until(deadline_ms: u64, mut cond: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while !cond() {
        if started.elapsed() > Duration::from_millis(deadline_ms) {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

fn spawn_verify(
    coord: Arc<Coordinator>,
    store: Arc<FormalProofStore>,
    solver: Arc<BlockingProvingSolver>,
    consumer: ConsumerClass,
    overlay: &str,
    snapshot: u64,
    revision: &str,
) -> std::thread::JoinHandle<FormalVerifyOutcome> {
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");
    let overlay = overlay.to_string();
    let revision = revision.to_string();
    std::thread::spawn(move || {
        let mut req = request(
            inputs(&body, &c, &[]),
            ChangedFacts::default(),
            &overlay,
            snapshot,
            &revision,
        );
        req.consumer = consumer;
        verify_formal_cached(&coord, &store, req, solver.as_ref())
    })
}

#[test]
fn concurrent_asks_share_one_flight_and_a_cancelled_joiner_leaves_no_work() {
    let coord = Arc::new(coordinator(4, 1, None));
    let store = Arc::new(FormalProofStore::new());
    let gate = Gate::new();
    let solver = Arc::new(BlockingProvingSolver {
        calls: AtomicUsize::new(0),
        gate: Arc::clone(&gate),
    });

    let leader = spawn_verify(
        Arc::clone(&coord),
        Arc::clone(&store),
        Arc::clone(&solver),
        ConsumerClass::Agent,
        "overlay-a",
        7,
        "rev-leader",
    );
    assert!(
        wait_until(5_000, || solver.calls.load(Ordering::SeqCst) >= 1),
        "leader must reach the solver"
    );
    let joiner = spawn_verify(
        Arc::clone(&coord),
        Arc::clone(&store),
        Arc::clone(&solver),
        ConsumerClass::Agent,
        "overlay-a",
        7,
        "rev-joiner",
    );
    assert!(
        wait_until(5_000, || coord.metrics().requests_joined == 1),
        "joiner must be parked on the leader's flight"
    );

    // Cancel only the joiner's revision while the flight runs.
    let report = coord.cancel_revision(&RevisionTag::new("rev-joiner"));
    assert_eq!(report.cancelled, 1);
    gate.open();

    let leader_outcome = leader.join().expect("leader thread");
    let joiner_outcome = joiner.join().expect("joiner thread");
    match &leader_outcome {
        FormalVerifyOutcome::Scheduled { outcome } => {
            assert!(
                matches!(outcome.status, RunStatus::Pass(ref r) if r.logical_state == LogicalState::ProvedInModel),
                "{outcome:?}"
            );
            assert!(!outcome.joined);
        }
        other => panic!("leader: {other:?}"),
    }
    match &joiner_outcome {
        FormalVerifyOutcome::Scheduled { outcome } => {
            assert_eq!(outcome.status, RunStatus::Cancelled);
            assert!(outcome.joined);
        }
        other => panic!("joiner: {other:?}"),
    }
    let metrics = coord.metrics();
    assert_eq!(metrics.physical_computations, 1, "one physical computation");
    assert_eq!(
        solver.calls.load(Ordering::SeqCst),
        2,
        "no duplicate solver work"
    );
    assert_eq!(store.len(), 1, "leader's decided proof stored exactly once");

    // No abandoned flight: the next ask is a store hit, still no solver.
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");
    let third = verify_formal_cached(
        &coord,
        &store,
        request(
            inputs(&body, &c, &[]),
            ChangedFacts::default(),
            "overlay-a",
            7,
            "rev-1",
        ),
        solver.as_ref(),
    );
    assert!(third.was_reused());
    assert_eq!(solver.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn cancelled_leader_discards_result_and_joiner_terminates() {
    let coord = Arc::new(coordinator(4, 1, None));
    let store = Arc::new(FormalProofStore::new());
    let gate = Gate::new();
    let solver = Arc::new(BlockingProvingSolver {
        calls: AtomicUsize::new(0),
        gate: Arc::clone(&gate),
    });

    let leader = spawn_verify(
        Arc::clone(&coord),
        Arc::clone(&store),
        Arc::clone(&solver),
        ConsumerClass::Agent,
        "overlay-a",
        7,
        "rev-leader",
    );
    assert!(wait_until(5_000, || solver.calls.load(Ordering::SeqCst) >= 1));
    let joiner = spawn_verify(
        Arc::clone(&coord),
        Arc::clone(&store),
        Arc::clone(&solver),
        ConsumerClass::Agent,
        "overlay-a",
        7,
        "rev-joiner",
    );
    assert!(wait_until(5_000, || coord.metrics().requests_joined == 1));

    let report = coord.cancel_revision(&RevisionTag::new("rev-leader"));
    assert_eq!(report.cancelled, 1);
    gate.open();

    let leader_outcome = leader.join().expect("leader thread");
    let joiner_outcome = joiner.join().expect("joiner thread");
    match &leader_outcome {
        FormalVerifyOutcome::Scheduled { outcome } => {
            assert_eq!(outcome.status, RunStatus::Cancelled, "{outcome:?}");
        }
        other => panic!("leader: {other:?}"),
    }
    match &joiner_outcome {
        FormalVerifyOutcome::Scheduled { outcome } => {
            assert!(
                !matches!(outcome.status, RunStatus::Pass(_)),
                "joiner must never inherit a cancelled leader's pass: {outcome:?}"
            );
        }
        other => panic!("joiner: {other:?}"),
    }
    assert!(store.is_empty(), "cancelled run stores nothing");

    // The flight is fully retired: a fresh ask leads and succeeds.
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");
    let again = verify_formal_cached(
        &coord,
        &store,
        request(
            inputs(&body, &c, &[]),
            ChangedFacts::default(),
            "overlay-a",
            7,
            "rev-1",
        ),
        solver.as_ref(),
    );
    assert!(
        matches!(&again, FormalVerifyOutcome::Scheduled { outcome } if matches!(outcome.status, RunStatus::Pass(_))),
        "{again:?}"
    );
    assert_eq!(store.len(), 1);
}

#[test]
fn budget_refusal_never_calls_the_solver() {
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");
    let solver = ProvingSolver::new();
    let store = Arc::new(FormalProofStore::new());
    let coord = coordinator(4, 1, Some(1));

    let mut required = request(
        inputs(&body, &c, &[]),
        ChangedFacts::default(),
        "overlay-a",
        7,
        "rev-1",
    );
    required.direct_units = 5;
    let outcome = verify_formal_cached(&coord, &store, required, &solver);
    match &outcome {
        FormalVerifyOutcome::Scheduled { outcome } => {
            assert!(
                matches!(
                    outcome.status,
                    RunStatus::Inconclusive(
                        cognicode_core::application::change_tracking::scheduling::InconclusiveReason::BudgetExhausted { attempted: 5, remaining: 1 }
                    )
                ),
                "{outcome:?}"
            );
        }
        other => panic!("{other:?}"),
    }

    let mut optional = request(
        inputs(&body, &c, &[]),
        ChangedFacts::default(),
        "overlay-a",
        7,
        "rev-1",
    );
    optional.direct_units = 5;
    optional.required = false;
    let outcome = verify_formal_cached(&coord, &store, optional, &solver);
    match &outcome {
        FormalVerifyOutcome::Scheduled { outcome } => {
            assert_eq!(outcome.status, RunStatus::Deferred);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(solver.calls(), 0, "refused work must not reach the solver");
    assert!(store.is_empty());
}

#[test]
fn agent_flood_is_shed_before_ci_reservation() {
    let coord = Arc::new(coordinator(2, 1, None));
    let store = Arc::new(FormalProofStore::new());
    let gate = Gate::new();
    let solver = Arc::new(BlockingProvingSolver {
        calls: AtomicUsize::new(0),
        gate: Arc::clone(&gate),
    });

    let ci = spawn_verify(
        Arc::clone(&coord),
        Arc::clone(&store),
        Arc::clone(&solver),
        ConsumerClass::Ci,
        "overlay-ci",
        7,
        "rev-ci",
    );
    assert!(wait_until(5_000, || solver.calls.load(Ordering::SeqCst) >= 1));
    let agent = spawn_verify(
        Arc::clone(&coord),
        Arc::clone(&store),
        Arc::clone(&solver),
        ConsumerClass::Agent,
        "overlay-a",
        8,
        "rev-agent",
    );
    assert!(
        wait_until(5_000, || solver.calls.load(Ordering::SeqCst) >= 2),
        "the one agent slot must be admitted while CI holds its reservation"
    );

    // Second concurrent agent flight: capacity is now full and the
    // agent sub-capacity (capacity - ci_reserved) is spent.
    let body = load(STEP_SRC, "step");
    // A different obligation (different post) so the shed ask cannot
    // be served from the store: it must reach the scheduler.
    let c = contract("0 <= x && x < 10", "out >= x");
    let shed = verify_formal_cached(
        &coord,
        &store,
        request(
            inputs(&body, &c, &[]),
            ChangedFacts::default(),
            "overlay-a",
            9,
            "rev-agent-2",
        ),
        solver.as_ref(),
    );
    match &shed {
        FormalVerifyOutcome::Scheduled { outcome } => {
            assert!(
                matches!(
                    outcome.status,
                    RunStatus::Inconclusive(
                        cognicode_core::application::change_tracking::scheduling::InconclusiveReason::QueueFull
                    )
                ),
                "{outcome:?}"
            );
        }
        other => panic!("{other:?}"),
    }

    gate.open();
    let _ = ci.join().expect("ci thread");
    let _ = agent.join().expect("agent thread");
}

#[test]
fn timing_samples_are_labelled_and_warm_lookup_skips_preparation() {
    // Honest labels: stub solver, this process, this machine. These
    // numbers measure preparation + lookup; solver evidence comes
    // from the `smt-z3` module below and the benchmarks.
    let body = load(STEP_SRC, "step");
    let c = contract("0 <= x && x < 10", "out > x && out <= 10");
    let store = Arc::new(FormalProofStore::new());
    let coord = coordinator(4, 1, None);
    let solver = ProvingSolver::new();
    let _ = stored_step_proof(&store, &coord, &solver);

    const N: usize = 15;
    let mut cold: Vec<Duration> = Vec::with_capacity(N);
    let mut warm: Vec<Duration> = Vec::with_capacity(N);
    let mut fingerprint: Vec<Duration> = Vec::with_capacity(N);
    for _ in 0..N {
        let started = Instant::now();
        let _ = check_contract(&body, &c, &ProvingSolver::new(), TARGET, 1_000);
        cold.push(started.elapsed());
        let started = Instant::now();
        let _ = FormalFingerprint::compute(&inputs(&body, &c, &[]));
        fingerprint.push(started.elapsed());
        let started = Instant::now();
        let decision = store.resolve(
            &inputs(&body, &c, &[]),
            &ChangedFacts::default(),
            &OverlayTag::new("overlay-a"),
            SnapshotId::new(7),
            true,
        );
        assert!(decision.is_reusable());
        warm.push(started.elapsed());
    }
    let cold_summary = TimingSummary::of(&cold).expect("cold samples");
    let warm_summary = TimingSummary::of(&warm).expect("warm samples");
    let fp_summary = TimingSummary::of(&fingerprint).expect("fingerprint samples");
    eprintln!(
        "AFV-06 stub-backend timings (n={N}): cold(p50={:?} p95={:?} max={:?}) \
         fingerprint(p50={:?} p95={:?}) warm-resolve(p50={:?} p95={:?} max={:?}) \
         memory_peak_kb={:?}",
        cold_summary.p50,
        cold_summary.p95,
        cold_summary.max,
        fp_summary.p50,
        fp_summary.p95,
        warm_summary.p50,
        warm_summary.p95,
        warm_summary.max,
        memory_peak_kb(),
    );
    assert_eq!(cold_summary.count, N);
    // Warm serving (fingerprint + lookup + scope check) must not be
    // slower than a full preparation+stub-solver pass at p50.
    assert!(
        warm_summary.p50 <= cold_summary.p95,
        "warm p50 {:?} vs cold p95 {:?}",
        warm_summary.p50,
        cold_summary.p95
    );
}

#[cfg(feature = "smt-z3")]
mod real_backend {
    use super::*;
    use cognicode_core::infrastructure::verification::Z3InProcessSolver;

    struct CountingZ3 {
        inner: Z3InProcessSolver,
        calls: AtomicUsize,
    }

    impl SmtSolver for CountingZ3 {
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

    fn z3_inputs<'a>(
        body: &'a TypedBody,
        c: &'a Contract,
        solver: &CountingZ3,
    ) -> FormalInputs<'a> {
        FormalInputs {
            body,
            contract: c,
            target: TARGET,
            transitive: &[],
            solver: SolverIdentity::of(solver, solver.inner.version_descriptor()),
            timeout_ms: 10_000,
            bound: None,
        }
    }

    #[test]
    fn z3_reused_equals_recompute_and_le_mutant_is_a_new_obligation() {
        let solver = CountingZ3 {
            inner: Z3InProcessSolver::new(10_000),
            calls: AtomicUsize::new(0),
        };
        let store = Arc::new(FormalProofStore::new());
        let coord = coordinator(4, 1, None);

        let body = load(STEP_SRC, "step");
        let c = contract("0 <= x && x < 10", "out > x && out <= 10");
        let started = Instant::now();
        let cold = verify_formal_cached(
            &coord,
            &store,
            request(
                z3_inputs(&body, &c, &solver),
                ChangedFacts::default(),
                "overlay-a",
                7,
                "rev-1",
            ),
            &solver,
        );
        let cold_elapsed = started.elapsed();
        let cold_report = cold.report().expect("cold report").clone();
        assert_eq!(
            cold_report.logical_state,
            LogicalState::ProvedInModel,
            "{cold_report:?}"
        );
        assert_eq!(cold_report.backend, "z3-in-process");
        let calls_after_cold = solver.calls.load(Ordering::SeqCst);
        assert_eq!(calls_after_cold, 2);

        let started = Instant::now();
        let warm = verify_formal_cached(
            &coord,
            &store,
            request(
                z3_inputs(&body, &c, &solver),
                ChangedFacts::default(),
                "overlay-a",
                7,
                "rev-1",
            ),
            &solver,
        );
        let warm_elapsed = started.elapsed();
        assert!(warm.was_reused());
        assert_eq!(
            solver.calls.load(Ordering::SeqCst),
            calls_after_cold,
            "warm calls no solver"
        );
        assert_eq!(warm.report(), Some(&cold_report));

        // Independent oracle: full recompute bypassing the cache entirely.
        let recomputed = check_contract(&body, &c, &Z3InProcessSolver::new(10_000), TARGET, 10_000);
        assert_eq!(
            warm.report(),
            Some(&recomputed),
            "reused == full recompute (real Z3)"
        );

        eprintln!(
            "AFV-06 real-Z3 timings (this machine): cold={cold_elapsed:?} warm={warm_elapsed:?} memory_peak_kb={:?} solver_descriptor={}",
            memory_peak_kb(),
            solver.inner.version_descriptor(),
        );

        // The `<=` mutant under the wide precondition is refuted;
        // it is a different fingerprint, so it computes (and its
        // witness is served on warm reuse, unchanged).
        let le_body = load(STEP_LE_SRC, "step");
        let le_contract = contract("0 <= x && x <= 10", "out > x && out <= 10");
        let le_cold = verify_formal_cached(
            &coord,
            &store,
            request(
                z3_inputs(&le_body, &le_contract, &solver),
                ChangedFacts::default(),
                "overlay-a",
                7,
                "rev-1",
            ),
            &solver,
        );
        let le_report = le_cold.report().expect("le report").clone();
        assert_eq!(
            le_report.logical_state,
            LogicalState::RefutedInModel,
            "{le_report:?}"
        );
        assert_eq!(
            le_report
                .witness
                .as_ref()
                .unwrap()
                .get("x")
                .map(String::as_str),
            Some("10")
        );
        let le_warm = verify_formal_cached(
            &coord,
            &store,
            request(
                z3_inputs(&le_body, &le_contract, &solver),
                ChangedFacts::default(),
                "overlay-a",
                7,
                "rev-1",
            ),
            &solver,
        );
        assert!(le_warm.was_reused());
        assert_eq!(le_warm.report(), Some(&le_report));
    }
}
