//! Value Objects for CogniCode Domain
//!
//! Value objects are immutable types that are defined by their attributes rather than a unique identity.

pub mod call_site;
pub mod checkpoint_id;
pub mod client_identity;
pub mod community;
pub mod declaration;
pub mod dependency_type;
pub mod edge_kind;
pub mod edge_metadata;
pub mod edge_weight;
pub mod file_manifest;
pub mod file_time;
pub mod identifier_occurrence;
pub mod language;
pub mod lexical_path;
pub mod location;
pub mod mermaid_format;
pub mod name_comparison;
pub mod node_kind;
pub mod pending_reference;
pub mod provenance;
pub mod refactor_analysis;
pub mod rejected_relation;
pub mod revision_id;
pub mod snapshot_key;
pub mod source_range;
pub mod symbol_delta;
pub mod symbol_kind;
pub mod symbol_location;
pub mod symbol_search;
pub mod target_resolution;
pub mod traversal_direction;
pub mod walk_filter;
pub mod workspace_boundary;
pub mod workspace_id;
pub mod workspace_trust;

pub use call_site::{CallSite, Receiver};
pub use checkpoint_id::CheckpointId;
pub use client_identity::ClientIdentity;
pub use community::{Community, CommunityResult, SurprisingConnection};
pub use declaration::Declaration;
pub use dependency_type::DependencyType;
pub use edge_kind::EdgeKind;
pub use edge_metadata::EdgeMetadata;
pub use edge_weight::EdgeWeight;
pub use file_manifest::{FileEntry, FileManifest};
pub use identifier_occurrence::IdentifierOccurrence;
pub use language::{Language, LanguageSymbols, MacroCallShape, NameRule};
pub use location::{
    Location, PUBLISHED_COLUMN_BASE, PUBLISHED_LINE_BASE, published_column, published_line,
};
pub use mermaid_format::MermaidFormat;
pub use name_comparison::NameComparison;
pub use node_kind::NodeKind;
pub use pending_reference::{PendingClass, PendingReference, ScopeAnswer};
pub use provenance::Provenance;
pub use refactor_analysis::{ExtractableBlock, FunctionDefinition, RefactorCallSite};
pub use rejected_relation::RejectedRelation;
pub use revision_id::{ParseRevisionIdError, RevisionId};
pub use snapshot_key::{
    ANALYZER_COMMIT, ANALYZER_SOURCE_DIGEST, AnalyzerBuild, BOUNDARY_POLICY, SNAPSHOT_SCHEMA,
    ScopeFingerprint, SnapshotKey,
};
pub use source_range::SourceRange;
pub use symbol_delta::{SymbolCount, SymbolDelta, symbol_delta};
pub use symbol_kind::SymbolKind;
pub use symbol_location::SymbolLocation;
pub use symbol_search::SymbolSearchQuery;
pub use target_resolution::TargetResolution;
pub use traversal_direction::TraversalDirection;
pub use walk_filter::{WalkDecision, WalkFilter};
pub use workspace_boundary::{
    BoundaryExclusions, new_boundary_exclusions, prunes_as_nested_repository, repository_marker,
    take_boundary_exclusions,
};
pub use workspace_id::{WorkspaceId, WorkspaceIdError};
pub use workspace_trust::WorkspaceTrust;
