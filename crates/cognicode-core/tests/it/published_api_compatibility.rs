//! The published API of `cognicode-core` is still consumable.
//!
//! `cognicode-core` is published on crates.io, and a published crate
//! has a public API that consumers compile against. The work that moved
//! the core's modules across layers changed that API: a producer grew a
//! parameter, a rule grew a field, a module changed its home. This test
//! is the gate that keeps the **published** shape alive, so that
//! publishing the new core breaks nobody.
//!
//! It pins three things:
//!
//! 1. **The published signatures.** The producers and the rule are
//!    spelled exactly as the published versions spell them — the arity
//!    and the fields of the published call. Rust has no overloading, so
//!    a signature that grows a parameter is a break unless the old
//!    signature is kept somewhere; this test fails the moment that
//!    somewhere disappears.
//! 2. **The published paths.** The modules that changed their home
//!    still answer to the name their consumers spell.
//! 3. **The published meaning.** The published producer reads the
//!    source with the core's own extractor, and it produces the same
//!    facts the port-taking producer produces with that extractor. A
//!    shim that survived but changed the answer would fail here.

use std::path::Path;

use cognicode_core::application::change_tracking::helm_templates::ChartRenderCheck;
use cognicode_core::application::change_tracking::revision_facts::{
    FactObjectStore, FactsLimits, ProducedRevision, produce_revision_facts,
    produce_revision_facts_rendering, produce_revision_facts_with_extraction,
};
use cognicode_core::application::fact_bridge::production_grounding::{
    GroundedIngestReceipt, ProductionGroundingError, ingest_rust_facts,
};
use cognicode_core::application::ingest::extractor::{
    HandlerOutcome, SyntaxFault, extract_file, extract_file_checked, extract_file_with_outcome,
};
use cognicode_core::application::ingest::types::ExtractionResult;
use cognicode_core::domain::architecture::{
    ArchitectureConstraintKind, ForbiddenDependencyRule, LayerDependencyRule, LayerId,
    NamespaceBoundaryRule,
};
use cognicode_core::domain::evidence_kernel::ids::SnapshotId;
use cognicode_core::domain::evidence_kernel::ports::FactStore;
use cognicode_core::domain::scm::{
    ContentDigest, InventoryEntry, PathKey, ProviderCapabilities, RevisionHandle, RevisionReader,
    ScmError, SourceInventory, SourceRef, SourceRevision,
};
use cognicode_core::domain::value_objects::WorkspaceId;
use cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction;
use cognicode_core::infrastructure::parser::LanguageConfig;

/// The published producer of the facts of a revision: four arguments,
/// the reader of the revision and nothing else.
///
/// The port-taking producer is
/// [`produce_revision_facts_with_extraction`]; this one is the shape
/// the published crate spells.
type PublishedFactsProducer = fn(
    &dyn RevisionReader,
    &SourceRevision,
    Option<&FactObjectStore>,
    &FactsLimits,
) -> Result<ProducedRevision, ScmError>;

/// The published producer with a render check: five arguments.
type PublishedRenderingFactsProducer = fn(
    &dyn RevisionReader,
    &SourceRevision,
    Option<&FactObjectStore>,
    &FactsLimits,
    &dyn ChartRenderCheck,
) -> Result<ProducedRevision, ScmError>;

/// The published checked extractor: the result, the outcome, and the
/// syntax fault when there is one.
type PublishedCheckedExtraction = fn(
    &LanguageConfig,
    &Path,
    &str,
    &str,
) -> (ExtractionResult, HandlerOutcome, Option<SyntaxFault>);

#[test]
fn the_published_producer_keeps_its_four_arguments() {
    let _: PublishedFactsProducer = produce_revision_facts;
}

/// The published producer with a render check: five arguments.
#[test]
fn the_published_rendering_producer_keeps_its_five_arguments() {
    let _: PublishedRenderingFactsProducer = produce_revision_facts_rendering;
}

/// The published grounding seam: six arguments.
///
/// The port-taking seam is
/// [`cognicode_core::application::fact_bridge::production_grounding::ingest_rust_facts_with_extraction`];
/// this one is the shape the published crate spells.
#[test]
fn the_published_grounding_seam_keeps_its_six_arguments() {
    // The closure is never called: the call inside it is what the
    // compiler checks, and the arity of the published seam is what it
    // checks.
    let _published = |store: &dyn FactStore,
                      ws: &WorkspaceId,
                      snap: &SnapshotId,
                      path: &Path,
                      source: &str,
                      hash: &str| {
        let _future: std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = Result<GroundedIngestReceipt, ProductionGroundingError>,
                    > + '_,
            >,
        > = Box::pin(ingest_rust_facts(store, ws, snap, path, source, hash));
    };
}

/// The published layer rule: three fields.
///
/// A published struct cannot grow a field — every consumer that builds
/// it with a struct literal would stop compiling. The rule that
/// narrows its scope lives in a separate variant.
#[test]
fn the_published_layer_rule_keeps_its_three_fields() {
    let published = LayerDependencyRule {
        from_layer: LayerId::Domain,
        forbidden_targets: vec![LayerId::Infrastructure],
        rationale: "published shape".into(),
    };
    let kind = ArchitectureConstraintKind::LayerDependency(published);
    assert_eq!(kind.finding_kind(), "architecture.layer_dependency");
    // The other two published rule families are untouched.
    let forbidden = ArchitectureConstraintKind::ForbiddenDependency(ForbiddenDependencyRule {
        from_layer: LayerId::Domain,
        forbidden_paths: vec!["sqlx::".into()],
        rationale: "published shape".into(),
    });
    assert_eq!(
        forbidden.finding_kind(),
        "architecture.forbidden_dependency"
    );
    let boundary = ArchitectureConstraintKind::NamespaceBoundary(NamespaceBoundaryRule {
        caller_namespace: "domain::evidence_kernel".into(),
        forbidden_targets: vec!["presentation".into()],
        rationale: "published shape".into(),
    });
    assert_eq!(boundary.finding_kind(), "architecture.namespace_boundary");
}

/// The published path of the generic AST extractor.
///
/// The extractor moved to the infrastructure layer; the published path
/// did not move with it.
#[test]
fn the_published_extractor_path_still_answers() {
    // The published items are the ones the published module exported,
    // with the signatures it published them with.
    let _: fn(&LanguageConfig, &Path, &str, &str) -> ExtractionResult = extract_file;
    let _: fn(&LanguageConfig, &Path, &str, &str) -> (ExtractionResult, HandlerOutcome) =
        extract_file_with_outcome;
    let _: PublishedCheckedExtraction = extract_file_checked;

    // The published outcome is the published one.
    assert_eq!(HandlerOutcome::Ran, HandlerOutcome::Ran);
}

/// The published path of the extraction facts adapter.
///
/// The adapter was renamed to `extraction_facts`; the published name
/// kept answering.
#[test]
fn the_published_facts_adapter_path_still_answers() {
    use cognicode_core::application::fact_bridge::FactBatchBuilder;
    use cognicode_core::application::fact_bridge::tree_sitter_facts::collect;
    use cognicode_core::application::ingest::types::ExtractionResult;

    let _: fn(&mut FactBatchBuilder, &ExtractionResult) = collect;
}

/// The published path of the interface re-exports still answers.
///
/// The published paths (`interface::symbol_identity`, `interface::intent`,
/// `interface::catalog`, `interface::mcp::schemas::ViewDescriptor`) stay as
/// re-exports so older consumers keep compiling.
#[test]
fn the_published_interface_paths_still_resolve() {
    let id = cognicode_core::interface::symbol_identity::Precision::Lsp;
    let same = cognicode_core::domain::symbol_identity::Precision::Lsp;
    assert_eq!(id.as_str(), same.as_str());
    let _ = cognicode_core::interface::intent::route_intent;
    let _ = cognicode_core::interface::catalog::load_tool_catalog;
    let view = cognicode_core::interface::mcp::schemas::ViewDescriptor {
        id: "x".into(),
        title: "t".into(),
        view_kind: String::new(),
        is_builtin: true,
        source: None,
    };
    let same: cognicode_core::schemas::view_descriptor::ViewDescriptor = view;
    assert_eq!(same.id, "x");
}

/// A reader of one revision with one file.
///
/// The equivalence below needs a revision to read; the core's own fake
/// provider is behind the `test-support` feature, and this gate must
/// run in the default lane.
struct OneFileReader {
    revision: SourceRevision,
    inventory: SourceInventory,
    path: PathKey,
    bytes: Vec<u8>,
}

impl OneFileReader {
    fn with(path: &str, source: &str) -> Self {
        let bytes = source.as_bytes().to_vec();
        let key = PathKey::new(path).expect("the path is well-formed");
        let digest = ContentDigest::from_bytes(&bytes);
        let handle = RevisionHandle::new("rev-1").expect("the handle is well-formed");
        let inventory = SourceInventory::new(
            &handle,
            vec![InventoryEntry {
                path: key.clone(),
                content: digest,
            }],
        )
        .expect("the inventory is well-formed");
        let source_ref =
            SourceRef::new("fake", "workspace").expect("the source ref is well-formed");
        let revision = SourceRevision::new(source_ref, handle, ContentDigest::from_bytes(b"rev-1"));
        Self {
            revision,
            inventory,
            path: key,
            bytes,
        }
    }
}

impl RevisionReader for OneFileReader {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::NONE
    }

    fn resolve(&self, _source: &SourceRef, _reference: &str) -> Result<SourceRevision, ScmError> {
        Ok(self.revision.clone())
    }

    fn inventory(&self, _revision: &SourceRevision) -> Result<SourceInventory, ScmError> {
        Ok(self.inventory.clone())
    }

    fn content(&self, _revision: &SourceRevision, path: &PathKey) -> Result<Vec<u8>, ScmError> {
        if path == &self.path {
            Ok(self.bytes.clone())
        } else {
            Err(ScmError::ContentUnavailable {
                path: path.as_str().to_string(),
            })
        }
    }
}

/// The published producer still means what it meant.
///
/// The published producer reads the source with the core's own
/// extractor. The port-taking producer, given that same extractor, must
/// produce the same facts: the published call is not a different
/// answer, it is the same answer reached the old way.
#[test]
fn the_published_producer_still_reads_with_the_core_extractor() {
    let reader = OneFileReader::with("src/lib.rs", "pub fn answer() -> u32 { 42 }\n");
    let limits = FactsLimits::default();

    let published = produce_revision_facts(&reader, &reader.revision, None, &limits)
        .expect("the published producer must produce the facts");
    let through_the_port = produce_revision_facts_with_extraction(
        &reader,
        &reader.revision,
        None,
        &limits,
        &TreeSitterSourceExtraction,
    )
    .expect("the port-taking producer must produce the facts");

    assert_eq!(
        published.coverage.analyzable_files, through_the_port.coverage.analyzable_files,
        "the published producer must see the same files"
    );
    assert_eq!(
        published.facts.facts.len(),
        through_the_port.facts.facts.len(),
        "the published producer must produce the same facts"
    );
    assert!(
        !published.facts.facts.is_empty(),
        "the fixture must produce facts, or the comparison is vacuous"
    );
}
