//! The published shape of the revision-facts producer.
//!
//! Before the source extractor became a port (CGH-204), the producer
//! read the source with the core's own tree-sitter extractor and the
//! published signature said so by *not* mentioning it:
//!
//! ```text
//! produce_revision_facts(reader, revision, objects, limits)
//! ```
//!
//! The port made the collaborator explicit, and the published signature
//! grew a parameter. Rust has no overloading: the published name cannot
//! accept both arities. So the published name keeps the published
//! arity, and the port-taking producer takes a new name
//! ([`produce_revision_facts_with_extraction`]).
//!
//! The published call still means the same thing: it reads the source
//! with the tree-sitter extractor, exactly as it did before the port
//! existed. The extractor is an infrastructure adapter, so the body
//! lives in this seam rather than in the application layer (see
//! [`crate::compat`]).

use crate::application::change_tracking::helm_templates::ChartRenderCheck;
use crate::application::change_tracking::revision_facts::{
    FactObjectStore, FactsLimits, ProducedRevision, produce_revision_facts_with_extraction,
    produce_revision_facts_rendering_with_extraction,
};
use crate::domain::scm::{RevisionReader, ScmError, SourceRevision};
use crate::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction;

/// The extractor the published producer used: the core's own tree-sitter
/// reading of a source file.
fn default_extraction() -> TreeSitterSourceExtraction {
    TreeSitterSourceExtraction
}

/// Assembles the facts of `revision`, read with the core's own
/// extractor.
///
/// This is the published signature of `v0.107.0` and earlier: the
/// producer read the source itself. The port-taking producer is
/// [`produce_revision_facts_with_extraction`].
///
/// # Errors
/// The inventory of the revision could not be read: with no inventory
/// there is no honest partial answer. Per-file failures are
/// [`FactGap`](crate::application::change_tracking::revision_facts::FactGap)s,
/// not errors.
pub fn produce_revision_facts(
    reader: &dyn RevisionReader,
    revision: &SourceRevision,
    objects: Option<&FactObjectStore>,
    limits: &FactsLimits,
) -> Result<ProducedRevision, ScmError> {
    produce_revision_facts_with_extraction(
        reader,
        revision,
        objects,
        limits,
        &default_extraction(),
    )
}

/// [`produce_revision_facts`] with a render check for Helm charts.
///
/// This is the published signature of `v0.107.0` and earlier. The
/// port-taking producer is
/// [`produce_revision_facts_rendering_with_extraction`].
///
/// # Errors
/// As [`produce_revision_facts`].
pub fn produce_revision_facts_rendering(
    reader: &dyn RevisionReader,
    revision: &SourceRevision,
    objects: Option<&FactObjectStore>,
    limits: &FactsLimits,
    charts: &dyn ChartRenderCheck,
) -> Result<ProducedRevision, ScmError> {
    produce_revision_facts_rendering_with_extraction(
        reader,
        revision,
        objects,
        limits,
        charts,
        &default_extraction(),
    )
}
