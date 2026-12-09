//! Artifact SBOMs read against the resolved inventory.
//!
//! An SBOM is a claim by its producer. Reading one fills the distributed
//! layer of an inventory at best partially: the artifact itself is never
//! inspected, a signature is never verified and nothing in a document is
//! executed or fetched. Ambiguity (repeated components, a PURL with no
//! source, a subject that is not a workspace member) is reported, never
//! guessed.
//!
//! * [`parse_sbom`] reads a CycloneDX or SPDX JSON document within bounds,
//!   detecting SPDX by its `spdxVersion`; both produce one [`ParsedSbom`].
//! * [`parse_cyclonedx`] reads CycloneDX only.
//! * [`compare_distribution`] compares one unit's resolved inventory with it.

pub mod compare;
pub mod cyclonedx;
mod edges;
pub mod model;
mod read;
pub mod spdx;

pub use compare::{
    ArtifactBinding, BindingState, Check, CheckState, ComparisonRequest, DistributionCounts,
    DistributionFinding, DistributionFindingKind, DistributionReport, Expectation, ListedComponent,
    PackageDistribution, Presence, SubjectResolution, UnmatchedComponent, cargo_crate_of,
    compare_distribution,
};
pub use cyclonedx::parse_cyclonedx;
pub use edges::{EdgeComparison, EdgeStatement};
pub use model::{
    ComponentFacts, ComponentScope, ParsedSbom, SbomClaim, SbomComponent, SbomDiagnostic,
    SbomDiagnosticKind, SbomError, SbomFormat, SbomLimits, SbomStage, SbomSubject,
};
pub use read::parse_sbom;
pub use spdx::parse_spdx;

#[cfg(test)]
mod edges_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod spdx_tests;
