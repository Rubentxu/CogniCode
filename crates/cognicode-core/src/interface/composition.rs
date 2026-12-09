//! Where a `WorkspaceSession` is actually assembled.
//!
//! This is the composition root the architecture was asking for, and it lives
//! here because this is the layer that is allowed to name both
//! `application` and `infrastructure`. Before it existed, the assembly lived
//! inside `WorkspaceSession::with_path_policy`, which meant the session
//! imported `RustVerifier`, `TreeSitterSyntaxAnalysis` and `CompositeProvider`
//! to call three `::new()`s on them. The types were already behind traits one
//! level down — `FileOperationsService` holds `Arc<dyn CodeVerifier>` and
//! `Arc<dyn SyntaxAnalysis>` — so what the import actually bought was the
//! right to *choose* the implementation, and choosing is composition.
//!
//! That is the whole argument for the file: a `dyn` that the layer below it
//! instantiates has moved the type, not the coupling.
//!
//! It also gives the tests somewhere honest to go. The 75 behavioural tests in
//! `workspace_session.rs` deliberately build the real validator, the real
//! verifier and the real parser, because a permissive double would leave them
//! green while no longer exercising the rejections they exist to cover. Rather
//! than let each of them re-assemble that by hand — or let `application` grow
//! its own `::new()` calls back — they call the same function production calls.

use std::path::Path;
use std::sync::Arc;

use crate::application::services::text_index::TextIndexConfig;
use crate::application::services::text_index_policy::TextIndexPolicy;
use crate::application::workspace_session::WorkspaceCapabilities;
use crate::domain::safety::SafetyGate;
use crate::domain::traits::code_intelligence::CodeIntelligenceProvider;
use crate::domain::traits::code_verifier::CodeVerifier;
use crate::domain::value_objects::WorkspaceTrust;
use crate::infrastructure::complexity::TreeSitterComplexity;
use crate::infrastructure::graph::GraphCache;
use crate::infrastructure::graph::analytics::community_detection::LabelPropagationDetection;
use crate::infrastructure::graph::project_graph::ProjectGraphBuilder;
use crate::infrastructure::graph::source_inventory::TreeSourceInventory;
use crate::infrastructure::lsp::providers::composite::{CompositeProvider, TierPolicy};
use crate::infrastructure::lsp::trust::trust_from_environment;
use crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis;
use crate::infrastructure::refactor::{TreeSitterRefactorParser, TreeSitterRefactorStrategies};
use crate::infrastructure::scip_loader::load_workspace_scip_index;
use crate::infrastructure::semantic::{SemanticSearchService, SymbolCodeService};
use crate::infrastructure::verification::RustVerifier;
use crate::infrastructure::vfs::VirtualFileSystemEditor;

/// The code-intelligence provider of a workspace.
///
/// The workspace's trust comes from the environment: a language server runs
/// the workspace build, so an unconfirmed workspace gets the tree-sitter
/// answer and says why. The SCIP tier is not a language server — it answers
/// from an index somebody already produced — so it stays available.
///
/// A workspace that declares a SCIP index bound to it gets the S3 tier, the
/// one that answers from the index somebody produced. A workspace that
/// declares none keeps the S2/S1/S0 pipeline, and a workspace that declares
/// one the loader refuses keeps it too: a stale or foreign index is
/// reported and ignored, never answered from.
pub fn code_intelligence_provider(root: &Path) -> CompositeProvider {
    code_intelligence_provider_with_trust(root, trust_from_environment())
}

/// The code-intelligence provider of a workspace, with the trust the caller
/// states for it.
pub fn code_intelligence_provider_with_trust(
    root: &Path,
    trust: WorkspaceTrust,
) -> CompositeProvider {
    match load_workspace_scip_index(root) {
        Ok(Some(loaded)) => {
            CompositeProvider::with_scip_index(root, loaded.index, TierPolicy::all())
                .with_trust(trust)
        }
        Ok(None) => CompositeProvider::new(root).with_trust(trust),
        Err(error) => {
            tracing::warn!(
                %error,
                "the declared SCIP index is not usable; continuing without the S3 tier"
            );
            CompositeProvider::new(root).with_trust(trust)
        }
    }
}

/// The text index a deployment gets for `root` when nothing overrides it.
///
/// One rule for every surface: the CLI's session (through
/// [`default_capabilities`]) and the MCP server (through the same function)
/// ask [`TextIndexPolicy`], which measures the corpus and grants the index
/// only above the threshold and inside the memory budget. `None` is the
/// honest absence the reports already speak of — with the reason in the log,
/// never silence.
pub fn default_text_index_config(root: &Path) -> Option<TextIndexConfig> {
    TextIndexPolicy::default().config_for(root)
}

/// The capabilities a deployment gets when nothing overrides them.
///
/// `path_policy` stays a parameter because it is the one part that is *not* a
/// default: the validator's allowed workspace comes from how the user invoked
/// us, and only the caller knows that.
pub fn default_capabilities(
    root: &Path,
    path_policy: Arc<dyn crate::application::ports::PathPolicy>,
) -> WorkspaceCapabilities {
    let intelligence: Arc<dyn CodeIntelligenceProvider> =
        Arc::new(code_intelligence_provider(root));
    let code_verifier: Arc<dyn CodeVerifier> = Arc::new(RustVerifier::new());
    let syntax: Arc<dyn crate::application::ports::SyntaxAnalysis> =
        Arc::new(TreeSitterSyntaxAnalysis::new());
    let complexity: Arc<dyn crate::application::ports::ComplexityAnalysis> =
        Arc::new(TreeSitterComplexity);
    let graph: Arc<dyn crate::application::ports::SharedGraph> = Arc::new(GraphCache::new());
    let symbol_search: Arc<dyn crate::application::ports::SymbolSearch> =
        Arc::new(SemanticSearchService::new());
    let symbol_source: Arc<dyn crate::application::ports::SymbolSource> =
        Arc::new(SymbolCodeService::new());

    WorkspaceCapabilities {
        path_policy,
        code_verifier,
        syntax,
        intelligence,
        complexity,
        graph,
        symbol_search,
        symbol_source,
        text_index: default_text_index_config(root),
    }
}

/// The analysis service a deployment gets when nobody names another one.
///
/// The adapters are chosen **here**, in the composition root: the
/// application layer names no infrastructure, and this is the one place
/// that says which implementation the product ships. The service's own
/// `new` asks for this one, so a caller that never composes anything
/// still gets a service that builds the graph the way the product builds
/// it — with the one pipeline, and not with a second copy of it.
impl Default for crate::application::services::analysis_service::AnalysisService {
    fn default() -> Self {
        crate::application::services::analysis_service::AnalysisService::with_ports(
            Arc::new(ProjectGraphBuilder::new()),
            Arc::new(GraphCache::new()),
            Arc::new(LabelPropagationDetection),
        )
    }
}

/// The refactor service a deployment gets when nobody names another one.
///
/// The adapters are chosen **here**, in the composition root: the
/// application layer names no infrastructure, and this is the one place
/// that says which implementation the product ships. The service's own
/// `new` asks for this one, so a caller that never composes anything
/// still gets a service that refactors the way the product refactors.
impl Default for crate::application::services::refactor_service::RefactorService {
    fn default() -> Self {
        let safety = Arc::new(SafetyGate::default());
        crate::application::services::refactor_service::RefactorService::with_ports(
            Arc::new(TreeSitterRefactorParser),
            Arc::new(TreeSitterRefactorStrategies::new(safety.clone())),
            safety,
            Arc::new(VirtualFileSystemEditor),
            Arc::new(TreeSourceInventory),
        )
    }
}
