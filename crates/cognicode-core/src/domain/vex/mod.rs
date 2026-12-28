//! The vocabulary of the VEX proposals.
//!
//! A proposal here is a **candidate**: what was observed about the reach of
//! a vulnerable package, the observations it rests on, and the holes it
//! could not see. The module is pure domain — no I/O, no clock, no
//! network — and it holds three things:
//!
//! - [`model`](crate::domain::vex::model) — the vocabulary itself, and the rule that decides what a
//!   proposal may say.
//! - [`reachability`](crate::domain::vex::reachability) — how the reach is decided, and how the code of a
//!   package is found in the analysed tree.
//! - [`openvex`](crate::domain::vex::openvex) and [`cyclonedx`](crate::domain::vex::cyclonedx) — the two documents a proposal is
//!   published as. Both are candidates, both carry no signature, and both
//!   are identified by the digest of their content.
//!
//! The rule the whole module obeys is one sentence: **the absence of a
//! path is not a clean bill.** A proposal says `not_affected` only when a
//! normative justification, sufficient evidence, an explicit authorisation
//! and a fixed artefact digest are all there; without the four it says
//! `under_investigation`, and the gaps it carries say why.

pub mod cyclonedx;
pub mod model;
pub mod openvex;
pub mod reachability;

pub use model::{
    ApiIdentity, ArtifactFingerprint, CitationKind, DeclarationBinding, EvidenceCitation,
    NormativeJustification, OperatorAuthorization, PackageIdentity, ProposalBasis, Reachability,
    ReachabilityGap, ReachabilityHop, ReachabilityPath, SearchCoverage, VexProposal, VexStatus,
};
pub use reachability::{ReachabilityFinding, assess};

#[cfg(test)]
mod tests;
