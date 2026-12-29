//! Formal-proof reuse (AFV-06): when a verification result may be
//! served again, and when it must be computed again.
//!
//! AFV-01 (`domain::verification`) decides one contract over one
//! typed body; AFV-02 adds bounded checks. Neither said when a
//! *decided* result is still valid on a later revision or in another
//! agent worktree. This module is that decision, built from the
//! parts the product already has: the [`Coordinator`] scheduler
//! (single-flight, per-consumer budgets, CI reservations,
//! cancellation), the published [`ReadScope`] resolution, and
//! snapshot identities (`SnapshotId` via the `SnapshotStore` facade
//! — no parallel snapshot timeline is introduced). No scheduler or
//! daemon is added here; the core gains no second one.
//!
//! ## The fingerprint, exactly
//!
//! A formal result is reusable only under an exact-content
//! [`FormalFingerprint`]: SHA-256 over a canonical length-prefixed
//! encoding document
//! holding, in full,
//!
//! - `schema` — `cognicode.formal-fingerprint/v1`;
//! - the body **IR**: parameters and `self` fields (name and machine
//!   type, enum type name and variant count included), return type,
//!   and the statement tree. Spans, file, line and the source-text
//!   digest are *not* in it: a line moved by an edit above the
//!   function is the same proof obligation, and `<` becoming `<=`
//!   is a different one (the operator is in the tree);
//! - the contract: `pre` and `post` as expression trees (formatting
//!   of the contract text does not invalidate; its meaning does);
//! - `profile` — the fragment profile the body was accepted under;
//! - `target` — the machine triple the types were modelled for;
//! - `transitive` — sorted `(symbol, digest)` summaries of every
//!   callee contract/body the obligation depends on. A callee whose
//!   contract changes changes its summary digest, hence this
//!   fingerprint, hence every consumer recomputes;
//! - `solver` — backend name plus the version/capability descriptor
//!   the caller supplies (a proof is a statement about the solver
//!   that produced it);
//! - `limits` — the per-query timeout (ms) and the optional bound.
//!   A result decided under different limits is a different
//!   obligation statement and is recomputed, never stretched.
//!
//! Two things are deliberately **not** keys, ever: graph equality
//! (a graph cannot see `<` vs `<=` inside a body it summarises as
//! one node) and a source SHA alone (`body_digest` cannot see the
//! contract, the target, the solver, or a callee). Either alone
//! would reuse proofs across obligations that merely look alike.
//!
//! ## When reuse is allowed, and when it is pending
//!
//! [`reuse_decision`] answers `Reusable` only when **all** hold:
//! the fingerprint matches exactly; the stored logical state is a
//! decided one ([`LogicalState::ProvedInModel`],
//! [`LogicalState::RefutedInModel`] or [`LogicalState::Vacuous`] —
//! `Open`/`Unsupported`/`Failed`/`Bounded`/`Sampled` are never
//! stored, so they are recomputed or stay pending, never served);
//! the current coverage is complete; every transitive summary is
//! registered and unchanged; and the stored read scope proves
//! itself still valid against the changed facts
//! ([`resolve_reads`] = `Valid`). Anything else — a truncated or
//! unresolved scope, an unattributed or escalated change, missing
//! facts — is `Recompute` with the reasons named: uncertainty
//! never collapses into reuse, it collapses into pending.
//!
//! ## Overlays and revisions
//!
//! A record remembers which overlay produced it and on which
//! snapshot. Same-overlay reuse follows the rules above. A
//! different overlay (another agent worktree over the same base
//! SHA) may receive the proof only when the content is exact
//! **and** the scope is exact and still `Valid` **and** the
//! transitive set is unchanged: sharing a base SHA is, by itself,
//! never a reason. The evidence is never rewritten: a reused
//! record keeps the report, fingerprint and producing snapshot it
//! was created with, and names the overlay it is now bound to, so
//! causality stays traceable instead of fabricated. Exact-content
//! deduplication in [`FormalProofStore`] likewise keeps one record
//! per (overlay, snapshot, scope, report) — identical content
//! collapses, distinct scopes and identities are preserved.
//!
//! ## Scheduling, budgets, cancellation
//!
//! [`verify_formal_cached`] is the only entry point. A reusable
//! record is served with no solver call and no budget spend. A
//! miss goes through the existing [`Coordinator`] with a
//! [`WorkKey`] of the formal-verification work, the request
//! snapshot and the `SymbolicFeasibility` capability: concurrent
//! requests for the same key share one physical computation
//! (single-flight), per-consumer budgets and CI reservations apply
//! unchanged, and a consumer whose revision is cancelled observes
//! `Cancelled` while the flight itself is neither abandoned nor
//! duplicated. The compute closure consults the scheduler's
//! cancellation flag before storing anything, so a cancelled run
//! leaves no record behind.
//!
//! ## Cost honesty
//!
//! Preparation (frontend load, symbolic execution, query build)
//! and solver time are separable everywhere this module measures:
//! the fingerprint is computed from the already-lowered IR and
//! contract, and the warm path is a map lookup plus a scope
//! resolution. Timings published in tests/benches are labelled by
//! backend (stub solver vs real Z3 under `smt-z3`) and by machine;
//! a stub-solver microsecond is never presented as solver
//! evidence. Analysis without formal verification never builds a
//! fingerprint: the machinery hangs off the verification entry
//! point only, so the non-formal path pays nothing for it — the
//! benchmarks measure that overhead separately instead of
//! asserting it away.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::application::cancellation::CancellationFlag;
use crate::domain::evidence_kernel::ids::SnapshotId;
use crate::domain::findings::detector_ir::AnalysisCapability;
use crate::domain::naming::NamespacedName;
use crate::domain::verification::port::SmtSolver;
use crate::domain::verification::{
    Contract, LogicalState, TypedBody, VerificationReport, check_contract, sha256_hex,
};

use super::cost::WorkId;
use super::read_scope::{ChangedFacts, ReadBreadth, ReadScope, ReadVerdict, resolve_reads};
use super::scheduling::{
    CheckOutput, Computed, ConsumerClass, Coordinator, DaemonProbe, RevisionTag, RunOutcome,
    RunStatus, ScheduleRequest, WorkKey,
};

/// Schema of the canonical fingerprint document.
pub const FORMAL_FINGERPRINT_SCHEMA: &str = "cognicode.formal-fingerprint/v1";

/// Schema of the serialized proof store.
pub const FORMAL_PROOF_STORE_SCHEMA: &str = "cognicode.formal-proof-store/v1";

/// The work identity every formal verification schedules under.
pub const FORMAL_WORK_NAME: &str = "verify.formal";

/// Which solver produced (or will produce) the result: backend name
/// plus the version/capability descriptor. The descriptor is the
/// caller's evidence about the backend (e.g. its build/version
/// string); `unknown` is accepted but makes the fingerprint honest
/// about not knowing more.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SolverIdentity {
    pub name: String,
    pub descriptor: String,
}

impl SolverIdentity {
    /// Identity of `solver` with a caller-supplied descriptor.
    #[must_use]
    pub fn of(solver: &dyn SmtSolver, descriptor: impl Into<String>) -> Self {
        Self {
            name: solver.name().to_string(),
            descriptor: descriptor.into(),
        }
    }
}

/// One transitive dependency summary: a callee symbol and the digest
/// of its contract+body content. The consumer obligation depends on
/// the callee's meaning, so the digest is part of the fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TransitiveSummary {
    pub symbol: String,
    pub digest: String,
}

impl TransitiveSummary {
    /// Summary of callee `symbol` from its lowered body and contract.
    /// Spans and source formatting are excluded, like the
    /// fingerprint itself: the summary is the callee's meaning.
    #[must_use]
    pub fn of(symbol: &str, body: &TypedBody, contract: &Contract) -> Self {
        Self {
            symbol: symbol.to_string(),
            digest: semantic_digest(body, contract),
        }
    }
}

/// Canonical semantic digest of a body+contract pair (IR trees only).
#[must_use]
pub fn semantic_digest(body: &TypedBody, contract: &Contract) -> String {
    let mut out = String::new();
    encode_body(body, &mut out);
    out.push_str("|pre=");
    encode_expr(&contract.pre, &mut out);
    out.push_str("|post=");
    encode_expr(&contract.post, &mut out);
    sha256_hex(&out)
}

// Canonical encoding: length-prefixed fields, so no two distinct
// obligations can encode to the same byte string. Hand-rolled
// because the recursive `Expr` tree through `serde_json::json!`
// hits the compiler recursion limit; the encoding walks the same
// trees the derives serialize, at runtime instead.
fn push_field(out: &mut String, text: &str) {
    out.push_str(&text.len().to_string());
    out.push(':');
    out.push_str(text);
    out.push(';');
}

fn encode_ty(ty: &crate::domain::verification::ScalarType, out: &mut String) {
    use crate::domain::verification::ScalarType;
    match ty {
        ScalarType::Enum {
            type_name,
            variant_count,
        } => {
            out.push_str("enum;");
            push_field(out, type_name);
            out.push_str(&variant_count.to_string());
            out.push(';');
        }
        // Fixed-width integers (AFV-12) encode by their stable name,
        // exactly like i32/usize/bool always have.
        other => {
            out.push_str(&other.name());
            out.push(';');
        }
    }
}

fn op_name(op: crate::domain::verification::BinOpKind) -> &'static str {
    use crate::domain::verification::BinOpKind;
    match op {
        BinOpKind::Add => "add",
        BinOpKind::Sub => "sub",
        BinOpKind::Mul => "mul",
        BinOpKind::SatAdd => "sat_add",
        BinOpKind::SatSub => "sat_sub",
        BinOpKind::Eq => "eq",
        BinOpKind::Ne => "ne",
        BinOpKind::Lt => "lt",
        BinOpKind::Le => "le",
        BinOpKind::Gt => "gt",
        BinOpKind::Ge => "ge",
        BinOpKind::And => "and",
        BinOpKind::Or => "or",
    }
}

fn encode_expr(expr: &crate::domain::verification::Expr, out: &mut String) {
    use crate::domain::verification::Expr;
    match expr {
        Expr::Int(value) => {
            out.push_str("int=");
            out.push_str(&value.to_string());
            out.push(';');
        }
        Expr::Bool(value) => {
            out.push_str(if *value { "bool=true;" } else { "bool=false;" });
        }
        Expr::Var(name) => {
            out.push_str("var=");
            push_field(out, name);
        }
        Expr::BinOp {
            op,
            lhs,
            rhs,
            width,
        } => {
            out.push_str("bin=");
            out.push_str(op_name(*op));
            out.push('(');
            encode_expr(lhs, out);
            out.push(',');
            encode_expr(rhs, out);
            out.push_str(",w=");
            match width {
                Some(ty) => encode_ty(ty, out),
                None => out.push_str("none;"),
            }
            out.push(')');
        }
        Expr::Not(inner) => {
            out.push_str("not(");
            encode_expr(inner, out);
            out.push(')');
        }
        Expr::Neg(inner) => {
            out.push_str("neg(");
            encode_expr(inner, out);
            out.push(')');
        }
        Expr::If { cond, then, else_ } => {
            out.push_str("if(");
            encode_expr(cond, out);
            out.push_str(",then=");
            encode_expr(then, out);
            out.push_str(",else=");
            encode_expr(else_, out);
            out.push(')');
        }
    }
}

fn encode_params(params: &[crate::domain::verification::ScalarParam], out: &mut String) {
    use crate::domain::verification::ScalarParam;
    out.push_str(&params.len().to_string());
    out.push('(');
    for param in params {
        let ScalarParam { name, ty, .. } = param;
        push_field(out, name);
        encode_ty(ty, out);
    }
    out.push(')');
}

fn encode_stmts(stmts: &[crate::domain::verification::Stmt], out: &mut String) {
    use crate::domain::verification::Stmt;
    out.push_str(&stmts.len().to_string());
    out.push('(');
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, expr } => {
                out.push_str("let=");
                push_field(out, name);
                encode_expr(expr, out);
            }
            Stmt::Assign { name, expr } => {
                out.push_str("assign=");
                push_field(out, name);
                encode_expr(expr, out);
            }
            Stmt::If { cond, then, else_ } => {
                out.push_str("ifstmt(");
                encode_expr(cond, out);
                out.push_str(",then=");
                encode_stmts(then, out);
                out.push_str(",else=");
                encode_stmts(else_, out);
                out.push(')');
            }
            Stmt::Return(expr) => {
                out.push_str("return(");
                encode_expr(expr, out);
                out.push(')');
            }
            Stmt::Raise { exception } => {
                out.push_str("raise=");
                push_field(out, exception);
            }
        }
    }
    out.push(')');
}

fn encode_body(body: &TypedBody, out: &mut String) {
    out.push_str("params=");
    encode_params(&body.params, out);
    out.push_str("|self=");
    encode_params(&body.self_fields, out);
    out.push_str("|ret=");
    encode_ty(&body.return_type, out);
    out.push_str("|body=");
    encode_stmts(&body.body, out);
}

/// Everything a formal obligation is made of. Two obligations with
/// the same [`FormalInputs`] are the same obligation; any semantic
/// difference — body operator, contract, target, a callee summary,
/// the solver, the limits — is a different fingerprint.
#[derive(Debug, Clone)]
pub struct FormalInputs<'a> {
    pub body: &'a TypedBody,
    pub contract: &'a Contract,
    /// Machine triple the scalar types are modelled for.
    pub target: &'a str,
    /// Transitive callee summaries the obligation depends on.
    /// Sorted and deduplicated when fingerprinted.
    pub transitive: &'a [TransitiveSummary],
    pub solver: SolverIdentity,
    /// Per-query timeout in milliseconds (part of the obligation).
    pub timeout_ms: u64,
    /// Optional exploration bound (bounded obligations).
    pub bound: Option<u64>,
}

/// The exact-content identity of a formal obligation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FormalFingerprint(String);

impl FormalFingerprint {
    /// Fingerprint of `inputs`, per the module contract.
    #[must_use]
    pub fn compute(inputs: &FormalInputs<'_>) -> Self {
        let mut transitive: Vec<&TransitiveSummary> = inputs.transitive.iter().collect();
        transitive.sort();
        transitive.dedup();
        let mut document = String::new();
        document.push_str(FORMAL_FINGERPRINT_SCHEMA);
        document.push_str("|profile=");
        push_field(&mut document, &inputs.body.profile);
        document.push_str("|target=");
        push_field(&mut document, inputs.target);
        document.push_str("|body=");
        encode_body(inputs.body, &mut document);
        document.push_str("|pre=");
        encode_expr(&inputs.contract.pre, &mut document);
        document.push_str("|post=");
        encode_expr(&inputs.contract.post, &mut document);
        document.push_str("|transitive=");
        document.push_str(&transitive.len().to_string());
        document.push('(');
        for summary in &transitive {
            push_field(&mut document, &summary.symbol);
            push_field(&mut document, &summary.digest);
        }
        document.push(')');
        document.push_str("|solver=");
        push_field(&mut document, &inputs.solver.name);
        push_field(&mut document, &inputs.solver.descriptor);
        document.push_str(&format!(
            "|limits={};{};",
            inputs.timeout_ms,
            inputs
                .bound
                .map_or_else(|| "none".to_string(), |b| b.to_string())
        ));
        let mut hasher = Sha256::new();
        hasher.update(document.as_bytes());
        Self(
            hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        )
    }

    /// The digest, as written down.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for FormalFingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// An agent overlay: one worktree/revision line asking for proofs.
/// Distinct overlays never share a record by base SHA alone.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OverlayTag(String);

impl OverlayTag {
    #[must_use]
    pub fn new(tag: impl Into<String>) -> Self {
        Self(tag.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A stored, decided formal result with the conditions under which
/// it may be served again. The report is evidence and is never
/// rewritten by reuse; `produced_in`/`overlay` say who produced it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFormalProof {
    pub fingerprint: FormalFingerprint,
    pub report: VerificationReport,
    /// What the computation read, published as a read scope.
    pub scope: ReadScope,
    /// Snapshot the proof was produced on.
    pub produced_in: SnapshotId,
    /// Overlay that produced it.
    pub overlay: OverlayTag,
    /// Transitive summaries in force when it was produced.
    pub transitive: Vec<TransitiveSummary>,
    /// Whether the producing run's coverage was complete.
    pub coverage_complete: bool,
}

impl StoredFormalProof {
    /// Whether the logical state is a decided one that may be
    /// stored and served. `Open`, `Unsupported`, `Failed`,
    /// `Bounded` and `Sampled` never are.
    #[must_use]
    pub fn state_is_reusable(state: LogicalState) -> bool {
        matches!(
            state,
            LogicalState::ProvedInModel | LogicalState::RefutedInModel | LogicalState::Vacuous
        )
    }

    /// Whether this record's state may be served again.
    #[must_use]
    pub fn is_reusable_state(&self) -> bool {
        Self::state_is_reusable(self.report.logical_state)
    }
}

/// Why a stored proof was not served again. Every non-reuse is
/// pending work (`Recompute`), never a silent miss.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormalReuseReason {
    /// No record exists for this fingerprint.
    NoStoredProof,
    /// The stored state is not a decided one.
    NonReusableState { state: LogicalState },
    /// Content differs: body IR, contract, profile, target,
    /// transitive summaries, solver identity or limits.
    FingerprintMismatch {
        stored: FormalFingerprint,
        current: FormalFingerprint,
    },
    /// A transitive dependency the stored proof relied on is not
    /// registered in the current inputs.
    UnregisteredTransitive { symbol: String },
    /// A transitive summary changed (callee contract/body moved).
    TransitiveChanged {
        symbol: String,
        stored_digest: String,
        current_digest: String,
    },
    /// The current run's coverage is incomplete: partial coverage
    /// leaves the obligation pending.
    CoverageIncomplete,
    /// The stored scope does not prove the proof still holds.
    ScopeNotValid {
        resolution: Box<super::read_scope::ReadResolution>,
    },
    /// Another overlay asked, and exact-content cross-overlay
    /// admission (exact scope, still valid, transitive set intact)
    /// was not proven.
    OverlayMismatch {
        stored: OverlayTag,
        current: OverlayTag,
    },
}

/// The verdict on serving a stored proof again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormalReuseDecision {
    /// Serve the stored evidence as it stands, bound to the
    /// requesting overlay/snapshot. The record itself is unchanged.
    Reusable {
        proof: Box<StoredFormalProof>,
        bound_overlay: OverlayTag,
        bound_snapshot: SnapshotId,
    },
    /// Compute again (or stay pending): every reason found.
    Recompute { reasons: Vec<FormalReuseReason> },
}

impl FormalReuseDecision {
    #[must_use]
    pub fn is_reusable(&self) -> bool {
        matches!(self, FormalReuseDecision::Reusable { .. })
    }

    #[must_use]
    pub fn reasons(&self) -> &[FormalReuseReason] {
        match self {
            FormalReuseDecision::Reusable { .. } => &[],
            FormalReuseDecision::Recompute { reasons } => reasons,
        }
    }

    /// The served report, when reusable.
    #[must_use]
    pub fn report(&self) -> Option<&VerificationReport> {
        match self {
            FormalReuseDecision::Reusable { proof, .. } => Some(&proof.report),
            FormalReuseDecision::Recompute { .. } => None,
        }
    }
}

/// Decides whether `stored` may be served for the obligation
/// `current` in `overlay` on `snapshot`, given what changed since
/// the proof was produced (`changed`) and whether the current
/// run's coverage is complete.
#[must_use]
pub fn reuse_decision(
    stored: &StoredFormalProof,
    current: &FormalInputs<'_>,
    changed: &ChangedFacts,
    overlay: &OverlayTag,
    snapshot: SnapshotId,
    coverage_complete: bool,
) -> FormalReuseDecision {
    let mut reasons: Vec<FormalReuseReason> = Vec::new();

    if !stored.is_reusable_state() {
        reasons.push(FormalReuseReason::NonReusableState {
            state: stored.report.logical_state,
        });
    }

    let current_fingerprint = FormalFingerprint::compute(current);
    if stored.fingerprint != current_fingerprint {
        reasons.push(FormalReuseReason::FingerprintMismatch {
            stored: stored.fingerprint.clone(),
            current: current_fingerprint,
        });
    }

    let stored_transitive: BTreeMap<&str, &str> = stored
        .transitive
        .iter()
        .map(|s| (s.symbol.as_str(), s.digest.as_str()))
        .collect();
    let current_transitive: BTreeMap<&str, &str> = current
        .transitive
        .iter()
        .map(|s| (s.symbol.as_str(), s.digest.as_str()))
        .collect();
    for (symbol, digest) in &stored_transitive {
        match current_transitive.get(symbol) {
            None => reasons.push(FormalReuseReason::UnregisteredTransitive {
                symbol: (*symbol).to_string(),
            }),
            Some(current_digest) if current_digest != digest => {
                reasons.push(FormalReuseReason::TransitiveChanged {
                    symbol: (*symbol).to_string(),
                    stored_digest: (*digest).to_string(),
                    current_digest: (*current_digest).to_string(),
                });
            }
            Some(_) => {}
        }
    }
    for symbol in current_transitive.keys() {
        if !stored_transitive.contains_key(symbol) {
            reasons.push(FormalReuseReason::UnregisteredTransitive {
                symbol: (*symbol).to_string(),
            });
        }
    }

    if !coverage_complete {
        reasons.push(FormalReuseReason::CoverageIncomplete);
    }

    let resolution = resolve_reads(Some(&stored.scope), changed);
    let scope_valid = resolution.verdict == ReadVerdict::Valid;
    if !scope_valid {
        reasons.push(FormalReuseReason::ScopeNotValid {
            resolution: Box::new(resolution),
        });
    }

    let cross_overlay = stored.overlay != *overlay;
    if cross_overlay
        && !(stored.scope.is_exact()
            && scope_valid
            && stored_transitive == current_transitive
            && coverage_complete)
    {
        reasons.push(FormalReuseReason::OverlayMismatch {
            stored: stored.overlay.clone(),
            current: overlay.clone(),
        });
    }

    if reasons.is_empty() {
        FormalReuseDecision::Reusable {
            proof: Box::new(stored.clone()),
            bound_overlay: overlay.clone(),
            bound_snapshot: snapshot,
        }
    } else {
        FormalReuseDecision::Recompute { reasons }
    }
}

/// Content-addressed store of decided formal proofs, keyed by
/// fingerprint. Distinct overlays/scopes/identities under one
/// fingerprint are all preserved; an exact duplicate (same
/// fingerprint, overlay, snapshot, scope, transitive set, coverage
/// and report) is stored once.
#[derive(Debug, Default)]
pub struct FormalProofStore {
    by_fingerprint: Mutex<BTreeMap<FormalFingerprint, Vec<StoredFormalProof>>>,
}

impl FormalProofStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Store `record`. Returns `false` — storing nothing — when the
    /// state is not a decided reusable one, or when an exact
    /// duplicate is already present.
    pub fn store(&self, record: StoredFormalProof) -> bool {
        if !record.is_reusable_state() {
            return false;
        }
        let mut guard = self.by_fingerprint.lock().expect("formal proof store lock");
        let bucket = guard.entry(record.fingerprint.clone()).or_default();
        if bucket.iter().any(|existing| existing == &record) {
            return false;
        }
        bucket.push(record);
        true
    }

    /// Records stored under `fingerprint`, in insertion order.
    #[must_use]
    pub fn records(&self, fingerprint: &FormalFingerprint) -> Vec<StoredFormalProof> {
        self.by_fingerprint
            .lock()
            .expect("formal proof store lock")
            .get(fingerprint)
            .cloned()
            .unwrap_or_default()
    }

    /// Total stored records across fingerprints.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_fingerprint
            .lock()
            .expect("formal proof store lock")
            .values()
            .map(Vec::len)
            .sum()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Resolve `current` against every record stored under its
    /// fingerprint: the first reusable record wins; otherwise the
    /// recompute reasons of the first candidate (or
    /// [`FormalReuseReason::NoStoredProof`]) are the answer.
    #[must_use]
    pub fn resolve(
        &self,
        current: &FormalInputs<'_>,
        changed: &ChangedFacts,
        overlay: &OverlayTag,
        snapshot: SnapshotId,
        coverage_complete: bool,
    ) -> FormalReuseDecision {
        let fingerprint = FormalFingerprint::compute(current);
        let candidates = self.records(&fingerprint);
        let mut first_reasons: Option<Vec<FormalReuseReason>> = None;
        for candidate in &candidates {
            let decision = reuse_decision(
                candidate,
                current,
                changed,
                overlay,
                snapshot,
                coverage_complete,
            );
            if decision.is_reusable() {
                return decision;
            }
            if first_reasons.is_none() {
                first_reasons = Some(decision.reasons().to_vec());
            }
        }
        FormalReuseDecision::Recompute {
            reasons: first_reasons.unwrap_or_else(|| vec![FormalReuseReason::NoStoredProof]),
        }
    }

    /// Serialize the store as JSON under
    /// [`FORMAL_PROOF_STORE_SCHEMA`]. Persistence itself belongs to
    /// the caller's snapshot machinery; records pin their producing
    /// snapshot so a restored record never outlives its identity.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        let guard = self.by_fingerprint.lock().expect("formal proof store lock");
        let records: Vec<&StoredFormalProof> = guard.values().flat_map(|v| v.iter()).collect();
        serde_json::to_string(&serde_json::json!({
            "schema": FORMAL_PROOF_STORE_SCHEMA,
            "records": records,
        }))
    }

    /// Restore a store written by [`Self::to_json`]. Unknown schema
    /// is an error, never an empty store pretending to be complete.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        let document: serde_json::Value = serde_json::from_str(text)?;
        if document.get("schema")
            != Some(&serde_json::Value::String(
                FORMAL_PROOF_STORE_SCHEMA.to_string(),
            ))
        {
            return Err(serde::de::Error::custom(
                "unknown formal proof store schema",
            ));
        }
        let records: Vec<StoredFormalProof> = serde_json::from_value(
            document
                .get("records")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        )?;
        let store = Self::new();
        for record in records {
            store.store(record);
        }
        Ok(store)
    }
}

/// One cached-verification request.
pub struct FormalVerifyRequest<'a> {
    pub inputs: FormalInputs<'a>,
    /// Scope the computation reads; stored with its result.
    pub scope: ReadScope,
    /// What changed since stored proofs were produced.
    pub changed: ChangedFacts,
    pub overlay: OverlayTag,
    pub snapshot: SnapshotId,
    /// Scheduler revision identity (cancellation scope).
    pub revision: RevisionTag,
    pub consumer: ConsumerClass,
    pub required: bool,
    pub direct_units: u64,
    pub daemon: DaemonProbe,
    pub coverage_complete: bool,
}

/// Outcome of [`verify_formal_cached`]: served from the store, or
/// scheduled through the existing [`Coordinator`].
#[derive(Debug, Clone)]
pub enum FormalVerifyOutcome {
    Reused {
        decision: FormalReuseDecision,
    },
    Scheduled {
        outcome: Box<RunOutcome<VerificationReport>>,
    },
}

impl FormalVerifyOutcome {
    /// The report, when one was produced or served. `None` for a
    /// scheduled refusal/cancellation (see the run status).
    #[must_use]
    pub fn report(&self) -> Option<&VerificationReport> {
        match self {
            FormalVerifyOutcome::Reused { decision } => decision.report(),
            FormalVerifyOutcome::Scheduled { outcome } => match &outcome.status {
                RunStatus::Pass(report) => Some(report),
                _ => None,
            },
        }
    }

    #[must_use]
    pub fn was_reused(&self) -> bool {
        matches!(self, FormalVerifyOutcome::Reused { .. })
    }
}

/// Verify the request obligation, serving a stored proof when one
/// is still valid and otherwise scheduling the computation through
/// `coordinator` (single-flight, budgets, CI reservations and
/// cancellation all ride the existing scheduler; nothing is
/// queued, threads are not spawned, and no daemon is consulted
/// beyond the caller's own [`DaemonProbe`]).
///
/// A computed decided report is stored under its fingerprint with
/// `req.scope`; a cancelled or undecided run stores nothing, so
/// the next request recomputes instead of inheriting a gap.
pub fn verify_formal_cached(
    coordinator: &Coordinator,
    store: &Arc<FormalProofStore>,
    req: FormalVerifyRequest<'_>,
    solver: &dyn SmtSolver,
) -> FormalVerifyOutcome {
    let decision = store.resolve(
        &req.inputs,
        &req.changed,
        &req.overlay,
        req.snapshot,
        req.coverage_complete,
    );
    if decision.is_reusable() {
        return FormalVerifyOutcome::Reused { decision };
    }

    let fingerprint = FormalFingerprint::compute(&req.inputs);
    let stored_transitive: Vec<TransitiveSummary> = req.inputs.transitive.to_vec();
    let body: &TypedBody = req.inputs.body;
    let contract: &Contract = req.inputs.contract;
    let target: &str = req.inputs.target;
    let timeout_ms = req.inputs.timeout_ms;
    let scope = req.scope.clone();
    let overlay = req.overlay.clone();
    let snapshot = req.snapshot;
    let coverage_complete = req.coverage_complete;
    let store_for_compute = Arc::clone(store);

    // The flight identity carries the fingerprint: only the exact
    // same obligation content (on the same snapshot) may share a
    // computation. Two different contracts on one snapshot lead
    // two flights, never one borrowed verdict.
    let work_name = format!("{FORMAL_WORK_NAME}.{}", fingerprint.as_str());
    let work = WorkId::new(NamespacedName::new(work_name).expect("valid work name"));
    let request = ScheduleRequest {
        consumer: req.consumer,
        key: WorkKey::new(work, snapshot, [AnalysisCapability::SymbolicFeasibility]),
        revision: req.revision.clone(),
        required: req.required,
        direct_units: req.direct_units,
    };
    let outcome = coordinator.run(&request, req.daemon, move |flag: &CancellationFlag| {
        if flag.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("cancelled before solver call".to_string());
        }
        let started = std::time::Instant::now();
        let report = check_contract(body, contract, solver, target, timeout_ms);
        let measured_units = u64::try_from(started.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        if flag.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("cancelled during solver call; result discarded".to_string());
        }
        if StoredFormalProof::state_is_reusable(report.logical_state) {
            store_for_compute.store(StoredFormalProof {
                fingerprint: fingerprint.clone(),
                report: report.clone(),
                scope: scope.clone(),
                produced_in: snapshot,
                overlay: overlay.clone(),
                transitive: stored_transitive.clone(),
                coverage_complete,
            });
        }
        Ok(Computed {
            output: CheckOutput::Pass(report),
            measured_units,
        })
    });
    FormalVerifyOutcome::Scheduled {
        outcome: Box::new(outcome),
    }
}

/// Nearest-rank percentile over duration samples; `None` when empty.
#[must_use]
pub fn percentile(samples: &[Duration], pct: u32) -> Option<Duration> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted: Vec<Duration> = samples.to_vec();
    sorted.sort();
    let rank = ((u64::from(pct.min(100)) * sorted.len() as u64).div_ceil(100)).max(1) as usize;
    sorted.get(rank - 1).copied()
}

/// Honest summary of a set of measured durations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingSummary {
    pub count: usize,
    pub p50: Duration,
    pub p95: Duration,
    pub max: Duration,
}

impl TimingSummary {
    #[must_use]
    pub fn of(samples: &[Duration]) -> Option<Self> {
        if samples.is_empty() {
            return None;
        }
        Some(Self {
            count: samples.len(),
            p50: percentile(samples, 50)?,
            p95: percentile(samples, 95)?,
            max: samples.iter().max().copied()?,
        })
    }
}

/// Peak RSS of this process in KiB (`VmHWM`), when the host exposes
/// it. Evidence only — never a gate.
#[must_use]
pub fn memory_peak_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok());
        }
    }
    None
}

/// Read scope of a computation that read exactly `reads` (pointwise
/// by default): the honest scope a single-symbol obligation
/// publishes, with nothing dropped unless the caller says so.
#[must_use]
pub fn obligation_scope(
    reads: impl IntoIterator<Item = super::read_scope::ScopedRead>,
    breadth: ReadBreadth,
) -> ReadScope {
    ReadScope::from_scoped_reads(reads, breadth)
}
