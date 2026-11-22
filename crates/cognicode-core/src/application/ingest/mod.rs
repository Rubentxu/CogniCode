//! Ingest pipeline — Scan → Extract → Resolve → Cluster →
//! Analyze → Report.
//!
//! The PG-bound stages (pg_upsert_stage, service run_scan, and the
//! `IngestController` job orchestrator) were removed with the full
//! postgres removal (e29-7). The remaining stages are PG-free; the
//! IngestCommitPort (implemented by ladybug) is the persistence seam.
//!
//! The extract, refresh and analyze stages went the same way, for a
//! different reason: no production path called them, so the pipeline
//! they belonged to was never wired. What is left is the scan of the
//! tree and the observation of what it found.

pub mod edge_diff;
pub mod extractor;
pub mod independent_syntax;
pub mod observation;
pub mod scan;
pub mod types;
pub mod watcher;

#[cfg(feature = "ownership")]
pub mod codeowners;
#[cfg(feature = "ownership")]
pub use codeowners::CodeOwnersMap;
#[cfg(feature = "ownership")]
pub mod blame;
#[cfg(feature = "ownership")]
pub use blame::enrich_with_blame;

pub use controller::{StaticWorkspaceResolver, WorkspaceResolver};
pub mod controller;
pub use extractor::extract_file;
pub use observation::Observation;
pub use scan::{
    FileInventory, ScanEntry, WalkOmission, classify_file, hash_file, noise_directories,
    observed_extensions, scan_for_changes, scan_for_changes_with_coverage, walk_files,
    walk_inventory,
};
pub use types::{
    ChangeDecision, ChangeKind, ExtractionEdge, ExtractionResult, FailedFile, FileChange, FileType,
    Freshness, ScanManifestEntry, ScanProgress, ScanResult, ScanStage, TargetRef, TypeRef,
    TypeRefContext,
};
