//! The context pack: the symbols that answer a request, with the evidence
//! that backs each one and a budget that holds.
//!
//! See [`service::ContextPackService`] for the contract. The module reads
//! through ports and owns no index, no store and no graph: a pack is an
//! ephemeral projection over the frozen snapshot it is given.

pub mod adaptive;
pub mod change;
mod declaration_memo;
pub mod detail;
// The context delta: what a session keeps, and what changes when the tree
// changes. It is gated by the evidence kernel because it resolves the
// session's read scope against the changed facts, and that resolution is
// the one the kernel owns.
#[cfg(feature = "evidence-kernel")]
pub mod delta;
pub mod expansion;
pub mod formal;
pub mod measure;
pub mod policy;
pub mod ports;
// What of a pack survives a change: the projection above the symbols. It is
// gated with the delta it reads, because it decides over the plan of a
// session and over the seed of a change.
#[cfg(feature = "evidence-kernel")]
pub mod projection;
pub mod render;
pub mod rerank;
pub mod selection;
pub mod service;

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "evidence-kernel"))]
mod delta_tests;

#[cfg(all(test, feature = "evidence-kernel"))]
mod projection_tests;

pub use adaptive::{Adaptive, AdaptiveReport};
#[cfg(feature = "evidence-kernel")]
pub use delta::{
    ContextDelta, DeclarationsEvidence, DeltaDecision, DeltaInputs, DeltaItem, DeltaOutcome,
    DeltaPlan, DeltaReason, DeltaRefusal, FileDigestEvidence, HeadDeclaration, HeadEvidence,
    plan_delta, render_delta, signature_digest,
};
pub use detail::{Representation, Segment};
pub use expansion::{
    DEFAULT_MAX_VISITS, ExpansionReport, ExpansionStatus, Interrupt, NoInterrupt, Stop, WorkBudget,
};
pub use formal::{
    DeclaredContractInput, Disposition, FormalCandidate, FormalContext, FormalDetail,
    FormalDetailError, FormalRequest, PreviewReport, PropertyCandidate, Provenance,
};
pub use measure::{LexicalV1, MeasureKind, Measured, TokenMeasure, Utf8UpperBound, measure_named};
pub use policy::{Detail, Expansion, POLICY_VERSION, Purpose, Role, SelectionPolicy, Weights};
pub use ports::{
    DeclarationReader, DeclarationSpan, NoRelevance, Ranked, Relevance, SnapshotView, SourceReader,
};
#[cfg(feature = "evidence-kernel")]
pub use projection::{
    ProjectionOutcome, ProjectionReason, ProjectionReport, decide as decide_projection,
};
pub use selection::{
    Ambiguity, Candidate, ContextSelection, MAX_CANDIDATES, Reason, SelectionRequest, focus_digest,
    focus_terms, select,
};
pub use service::{
    AmbiguousAnchor, BudgetReport, ContextPack, ContextPackError, ContextPackService, ItemRange,
    ItemSelection, OMISSIONS_LISTED, Omission, PackItem, PackRequest, SourceCache,
};
