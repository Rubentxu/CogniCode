//! The published shape of the production grounding seam.
//!
//! Before the source extractor became a port (CGH-204), the grounding
//! seam read the source with the core's own tree-sitter extractor, and
//! its published signature said so by *not* mentioning it:
//!
//! ```text
//! ingest_rust_facts(fact_store, ws, snap, path, source, hash)
//! ```
//!
//! The port made the collaborator explicit, and the published signature
//! grew a parameter. Rust has no overloading, so the published name
//! keeps the published arity and the port-taking seam takes a new name
//! ([`ingest_rust_facts_with_extraction`]).
//!
//! The published call still means the same thing: it reads the source
//! with the tree-sitter extractor, exactly as it did before the port
//! existed. The extractor is an infrastructure adapter, so the body
//! lives in this seam rather than in the application layer (see
//! [`crate::compat`]).

use std::path::Path;

use crate::application::fact_bridge::production_grounding::{
    GroundedIngestReceipt, ProductionGroundingError, ingest_rust_facts_with_extraction,
};
use crate::domain::evidence_kernel::ids::SnapshotId;
use crate::domain::evidence_kernel::ports::FactStore;
use crate::domain::value_objects::WorkspaceId;
use crate::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction;

/// The extractor the published seam used: the core's own tree-sitter
/// reading of a source file.
fn default_extraction() -> TreeSitterSourceExtraction {
    TreeSitterSourceExtraction
}

/// Grounds the declarations of a Rust file in the fact store, read with
/// the core's own extractor.
///
/// This is the published signature of `v0.107.0` and earlier. The
/// port-taking seam is [`ingest_rust_facts_with_extraction`].
///
/// # Errors
/// The extraction failed, or the fact store could not commit the batch.
pub async fn ingest_rust_facts(
    fact_store: &dyn FactStore,
    ws: &WorkspaceId,
    snap: &SnapshotId,
    path: &Path,
    source: &str,
    hash: &str,
) -> Result<GroundedIngestReceipt, ProductionGroundingError> {
    ingest_rust_facts_with_extraction(
        fact_store,
        &default_extraction(),
        ws,
        snap,
        path,
        source,
        hash,
    )
    .await
}
