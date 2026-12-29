//! Change tracking — derived operational decisions over semantic diffs.
//!
//! e68 WU2 lives here: the affected-work planner. It composes the WU1
//! [`FactDelta`](crate::domain::evidence_kernel::semantic_diff::FactDelta)
//! with the e66 [`ReadSet`](crate::domain::readset::ReadSet) introspection.
//! The plan is a
//! derived operational decision, never a canonical Fact; nothing here
//! writes to the Evidence Kernel.
//!
//! The cost vocabulary (`WorkId`, `CostEstimator`) is pure value types
//! with no evidence-kernel dependency, so it stays ungated: the
//! graph-query surface cites it without the kernel (CGH-218 AC6a).

// The `FactDelta` link above points into `evidence_kernel::semantic_diff`,
// which is behind the `evidence-kernel` feature. With the feature off the
// link cannot resolve, and rustdoc would warn at doc-build time only. The
// allow is scoped to this module and this one lint, conditional on the
// feature being off; with the feature on the link resolves and the lint
// stays armed. Same pattern as `domain::evidence_kernel` (CGH-218).
#![cfg_attr(
    not(feature = "evidence-kernel"),
    allow(rustdoc::broken_intra_doc_links)
)]

pub mod cost;

#[cfg(feature = "evidence-kernel")]
pub mod planner;

#[cfg(feature = "evidence-kernel")]
pub mod scheduling;

#[cfg(feature = "evidence-kernel")]
pub mod scm_delta;

#[cfg(feature = "evidence-kernel")]
pub mod complete_snapshot;

#[cfg(feature = "evidence-kernel")]
pub mod hooks;

#[cfg(feature = "evidence-kernel")]
pub mod helm_templates;

#[cfg(feature = "evidence-kernel")]
pub mod revision_facts;

#[cfg(feature = "evidence-kernel")]
pub mod terraform_buckets;

#[cfg(feature = "evidence-kernel")]
pub mod detector_runs;

#[cfg(feature = "evidence-kernel")]
pub mod mode_benchmark;

#[cfg(feature = "evidence-kernel")]
pub mod read_scope;

#[cfg(feature = "evidence-kernel")]
pub mod derived_reuse;

#[cfg(feature = "evidence-kernel")]
pub mod formal_reuse;
