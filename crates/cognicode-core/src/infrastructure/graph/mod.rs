//! Graph module - Petgraph-based graph implementations
//!
//! This module provides various graph construction strategies:
//! - `PetGraphStore`: Full petgraph-based graph store
//! - `CallGraphProjection`: Read-side petgraph projection for graph algorithms
//! - `GraphCache`: Thread-safe cache for call graphs (ADR-035 checkpointing)
//! - `CheckpointId` / `VersionedGraphCache`: snapshot-isolation ring (ADR-035)
//! - `LightweightIndex`: Fast symbol index without edges
//! - `SymbolIndex`: Symbol index with cache management
//! - `OnDemandGraphBuilder`: Lazy graph construction
//! - `PerFileGraphCache`: Per-file graph caching
//! - `semantic_layer`: The one place that asks a language's own reader
//!   what a file declares, shared by every path that builds a graph.
//! - `GraphStrategy`: Unified interface for different strategies
//! - `FileManifest` / `IncrementalScanner` (gated behind `persistence`):
//!   mtime + SHA-256 content-hash tracking for incremental graph rescans.
//! - `SnapshotProvider`: Domain port for versioned graph snapshots (ADR-035).
//!
//! What a package declares about the crates it pulls is not published: the
//! manifest is the judge of a call written through a crate, and the judge
//! lives inside the crate that asks it.
//!
//! ```
//! use cognicode_core::infrastructure::graph::package::Manifests;
//! ```

pub mod analytics;
pub mod call_graph_projection;
/// Who owns a call, and the scope that answers it: the rule is written once
/// and the scope is the only thing that differs between the routes.
mod call_ownership;
pub mod checkpoint;
// E37 design D5 — fact-derived generic graph projection, gated on the
// evidence kernel (the port consumes evidence-kernel facts and emits
// graph types).
#[cfg(feature = "evidence-kernel")]
pub mod generic_graph_projection;
pub mod graph_cache;
pub mod lightweight_index;
pub mod on_demand_graph;
/// What a package declares about the crates it pulls: the manifest is the
/// only place that says which crate of a path belongs to the project.
pub mod package;
/// Why a manifest could not be judged.
///
/// What a package DECLARES stays inside the crate: the judge is not
/// published. What happened to the judge IS published, because a
/// manifest that could not be read leaves a hole in the coverage and the
/// consumer has to be able to name it. This is the same class of fact as
/// a parse failure: the file could not be understood, and the answer is
/// incomplete because of it.
pub use package::ManifestHole;
// F2.W7: promoted from private so `AnalysisService::build_project_graph`
// (the path the real `cognicode-mcp` binary exercises) can use
// `GlobalSymbolIndex` for scope-aware resolution. The public surface
// is the `GlobalSymbolIndex` type only; the rest of the module stays
// crate-internal.
pub mod pending;
pub mod per_file_graph;
pub mod pet_graph_store;
pub mod project_graph;
pub mod projection_cache;
/// What the last build already proved, and what a change invalidates.
pub mod reuse;
pub mod semantic_layer;
pub mod snapshot_cache;
pub mod snapshot_graph_executor;
pub mod snapshot_provider;
/// The files a graph is built from, decided once: the builder and the
/// manifest that says whether the graph is still fresh both ask this.
pub mod source_files;
pub mod source_inventory;
pub mod strategy;
pub mod symbol_index;

#[cfg(feature = "persistence")]
pub mod file_manifest;
#[cfg(feature = "persistence")]
pub mod incremental_scanner;

#[cfg(test)]
mod checkpoint_tests;

pub use crate::domain::ports::call_graph_projection::{
    CallGraphProjectionPort, ExplanationHop, ExplanationView, ProjectionError, SubgraphDirection,
    SubgraphEdge, SubgraphView,
};
pub use call_graph_projection::{
    CallGraphProjection, PetgraphProjectionFactory, project_call_graph,
};
pub use checkpoint::{CheckpointId, VersionedGraphCache};
#[cfg(feature = "evidence-kernel")]
pub use generic_graph_projection::FactGenericGraphProjection;
pub use graph_cache::{DEFAULT_RETENTION, GraphCache};
pub use lightweight_index::{
    DeclarationBase, DeclarationSearch, DeclarationSearchError, LightweightIndex, SymbolLocation,
    find_declarations, find_declarations_within, unindexed_language_gaps,
};
pub use on_demand_graph::{CallHierarchyResult, HierarchyEntry, OnDemandGraphBuilder};
pub use per_file_graph::PerFileGraphCache;
pub use pet_graph_store::PetGraphStore;
pub use snapshot_provider::{SnapshotError, SnapshotEvent, SnapshotProvider};
// `TraversalDirection` is a domain value object since ST-02 slice 3; this is a
// re-export of the one definition, so the modules below that already spelled
// it this way did not have to change.
pub use crate::domain::value_objects::TraversalDirection;
pub use strategy::{
    FullGraphStrategy, GraphStrategy, GraphStrategyFactory, LightweightStrategy, OnDemandStrategy,
    PerFileStrategy,
};
pub use symbol_index::{CacheConfig, SymbolIndex};

#[cfg(feature = "persistence")]
pub use file_manifest::{FileManifest, FileRecord, ScanDelta};
#[cfg(feature = "persistence")]
pub use incremental_scanner::{IncrementalScanResult, IncrementalScanner};
