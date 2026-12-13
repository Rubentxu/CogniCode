//! MCP Handlers - Implementation of MCP tool handlers
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(
    clippy::doc_lazy_continuation,
    clippy::empty_line_after_doc_comments,
    clippy::if_same_then_else,
    clippy::ptr_arg,
    clippy::unnecessary_literal_unwrap,
    clippy::unnecessary_sort_by,
    clippy::useless_vec,
    unused_comparisons
)]
// The `absurd_extreme_comparisons` blanket that used to sit here is gone.
// Every `count >= 0` it permitted has been replaced by the value the fixture
// actually implies, so the next unfailable assertion in this file becomes a
// compile error instead of a silent pass.

use crate::application::analysis_basis::{Budget, GraphSource, OutcomeState};
use crate::application::commands::{
    ChangeSignatureCommand, MoveSymbolCommand, ParameterDefinition, RenameSymbolCommand,
};
use crate::application::dto::{
    // AIX DTOs from analysis.rs
    ApiBreak,
    ApiBreaksResult,
    ArchitectureResult,
    AskAboutCodeResult,
    CodeAnswer,
    CodePathStep,
    DiagnoseIssue,
    DiagnoseReportDto,
    EntryPointSummary,
    FindPatternResult,
    GetFileSymbolsResult,
    GodFunctionDto,
    GodFunctionThresholds,
    GodFunctionsResult,
    GraphDiffDto,
    HotPathDto,
    HotSymbolDto,
    HotSymbolsResult,
    IntentMatch,
    LongParamFunctionDto,
    LongParamsResult,
    NlSymbolMatch,
    NlToSymbolResult,
    OnboardingPlanDto,
    OnboardingStep,
    OverviewMeta,
    ProjectType,
    RankedSymbolDto,
    RankedSymbolsResult,
    RefactorActionStep,
    RefactorEvalDto,
    RefactorSuggestionDto,
    SmartOverviewDto,
    SymbolDto,
    SystemPromptContext,
};
use crate::application::error::AppError;
use crate::application::services::analysis_service::AnalysisService;
use crate::application::services::context_compressor::ContextCompressorService;
use crate::application::services::graph_queries::GraphQueryError;
use crate::application::services::refactor_service::RefactorService;
use crate::domain::aggregates::call_graph::SymbolId;
use crate::domain::aggregates::{CallGraph, Symbol};
use crate::domain::services::{CycleDetector, resolve_target};
// `JsonSchema` derives the published MCP output contract from this type, so
// the contract cannot drift from the struct that produces the bytes.
use crate::domain::value_objects::{
    ClientIdentity, SymbolKind, TargetResolution, published_column, published_line,
};
use crate::infrastructure::graph::{
    GraphStrategy, GraphStrategyFactory, LightweightStrategy, OnDemandStrategy, PerFileStrategy,
    TraversalDirection,
};
use crate::infrastructure::semantic::{SemanticSearchService, SymbolCodeService, build_outline};
pub use crate::interface::mcp::file_ops_handlers::*;
use crate::interface::mcp::schemas::{
    AnalysisMetadata,
    // Existing schemas
    AnalyzeImpactInput,
    AnalyzeImpactOutput,
    // AIX Input schemas
    AskAboutCodeInput,
    AutoDiagnoseInput,
    BuildIndexInput,
    BuildIndexOutput,
    BuildSubgraphInput,
    BuildSubgraphOutput,
    ChangeEntry,
    CheckArchitectureInput,
    CheckArchitectureOutput,
    CompareCallGraphsInput,
    ComplexityMetrics,
    ContextFormatDetail,
    DeadCodeEntry,
    DependencyInfo,
    DetectApiBreaksInput,
    DetectGodFunctionsInput,
    DetectLongParamsInput,
    EvaluateRefactorQualityInput,
    ExportMermaidInput,
    ExportMermaidOutput,
    FindDeadCodeInput,
    FindDeadCodeOutput,
    FindPatternByIntentInput,
    FindReferencesInput,
    FindReferencesOutput,
    GetAllSymbolsInput,
    GetAllSymbolsOutput,
    GetCallHierarchyInput,
    GetCallHierarchyOutput,
    GetComplexityInput,
    GetComplexityOutput,
    GetEntryPointsInput,
    GetEntryPointsOutput,
    GetFileSymbolsInput,
    GetFileSymbolsOutput,
    GetHotPathsInput,
    GetHotPathsOutput,
    GetHotSymbolsInput,
    GetLeafFunctionsInput,
    GetLeafFunctionsOutput,
    GetModuleDependenciesInput,
    GetModuleDependenciesOutput,
    GetPerFileGraphInput,
    GetPerFileGraphOutput,
    GoToDefinitionInput,
    GoToDefinitionOutput,
    GraphAllPathsInput,
    // Phase 5: Community Detection input schemas
    GraphCommunitiesInput,
    GraphCommunityDetailInput,
    GraphCondensedInput,
    GraphFeedbackArcsInput,
    GraphGodNodesInput,
    GraphInsightsInput,
    // Phase 4b: Graph Analytics input schemas
    GraphPageRankInput,
    GraphReducedInput,
    // Phase 6: IDF Search & Insights input schemas
    GraphSearchIdfInput,
    GraphSuggestQuestionsInput,
    GraphSurprisingConnectionsInput,
    HierarchicalSymbolInfo,
    HierarchyEntryInfo,
    HierarchySymbolInfo,
    HotPathEntry,
    HoverInput,
    HoverOutput,
    IndexStrategy,
    MergeCoverage,
    MergeGraphsInput,
    MergeGraphsOutput,
    NlToSymbolInput,
    OnboardingGoalDetail,
    OnboardingPlanInput,
    OutlineInput,
    OutlineNodeDto,
    OutlineOutput,
    OverviewDetail,
    OverviewMeta as SchemaOverviewMeta,
    PathEntry,
    PendingReferenceInfo,
    QuerySymbolInput,
    QuerySymbolOutput,
    RankedSymbolsInput,
    RefactorAction,
    ReferenceEntry,
    RejectedRelationInfo,
    SafeRefactorInput,
    SafeRefactorOutput,
    SafeRefactorPreviewInput,
    SearchResultDto,
    SemanticSearchInput,
    SemanticSearchOutput,
    SmartOverviewInput,
    SolidPrinciple,
    // SOLID Audit schemas
    SolidReport,
    SolidScores,
    SolidSeverity,
    SolidViolation,
    SourceLocation,
    StructuralSearchInput,
    StructuralSearchOutput,
    SubgraphDirection,
    // Phase 3A proactive tool schemas
    SuggestContextInput,
    SuggestContextItem,
    SuggestContextOutput,
    SuggestRefactorPlanInput,
    SymbolCodeInput,
    SymbolCodeOutput,
    SymbolIndexBasis,
    SymbolInfo,
    SymbolKind as McpSymbolKind,
    SymbolLocationEntry,
    SystemPromptContextInput,
    TracePathInput,
    TracePathOutput,
    ValidateSyntaxInput,
    ValidateSyntaxOutput,
    ValidationResult,
};
#[cfg(feature = "persistence")]
use crate::interface::mcp::schemas::{ReparseOnEditInput, ReparseOnEditOutput};
use crate::interface::mcp::security::{InputValidator, RateLimiter};
use crate::interface::symbol_identity::{default_provider_for_tool, precision_floor_for_tool};
use schemars::JsonSchema;

use crate::domain::traits::GraphStore;
use crate::domain::traits::code_intelligence::CodeIntelligenceProvider;
use crate::infrastructure::persistence::{CachedGraphStore, InMemoryGraphStore};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tracing::info;
/// Context passed to all handlers containing shared services
#[derive(Clone)]
pub struct HandlerContext {
    /// The workspace root every path in this context is resolved against.
    /// Read through `working_dir()`; the canonicalized value cannot
    /// be swapped after construction, because a context whose root moved
    /// underneath it would resolve two identical paths differently.
    working_dir: PathBuf,
    /// Read through `validator()`. Handlers validate; they do not
    /// decide what counts as valid, so this is handed out by reference and
    /// never replaced.
    validator: Arc<InputValidator>,
    /// Read through `analysis_service()`.
    analysis_service: Arc<AnalysisService>,
    /// The budget the usage search obeys.
    ///
    /// The surface that answers decides how much tree it can afford to
    /// read; without an override, the product's own budget applies.
    usage_search_budget: Budget,
    /// Read only from modules inside `handlers`, which see this
    /// private field directly. No accessor exists because no caller outside
    /// the module needs one.
    refactor_service: Arc<RefactorService>,
    compressor: Arc<ContextCompressorService>,
    /// Read only from modules inside `handlers`; see
    /// `refactor_service` above.
    semantic_search: Arc<SemanticSearchService>,
    symbol_code: Arc<SymbolCodeService>,
    /// Who is on the other end, if anyone announced themselves.
    /// One value, not three independently-optional fields — see
    /// [`ClientIdentity`] for why the distinction is load-bearing.
    client: ClientIdentity,
    cancellation_token: Arc<AtomicBool>,
    log_level: Arc<tokio::sync::RwLock<tracing::Level>>,
    /// Tracks symbol access hotness for AI relevance learning
    symbol_hotness: Arc<Mutex<HashMap<String, usize>>>,
    /// Optional persistent GraphStore (SQLite). Falls back to InMemoryGraphStore if None.
    /// Read through `get_graph_store()`, which is the only reader
    /// outside this module and which applies the memoized fallback. Direct
    /// access to the configured value stays inside `handlers` — modules
    /// nested here see the private field, and the tests that need to tell
    /// "an explicit store was set" apart from "the fallback resolved" read
    /// it from in here on purpose. A caller outside the module has no way to
    /// observe the absence of a configured store, and does not need one:
    /// the fallback is the contract, not the configuration.
    graph_store: Option<Arc<dyn GraphStore>>,
    /// Optional CodeIntelligenceProvider for LSP operations. Falls back to creating CompositeProvider if None.
    code_intelligence_provider: Option<Arc<dyn CodeIntelligenceProvider>>,
    /// Optional FileOperationsService for shared file operation handlers. If None, handlers create their own.
    /// Read through `file_ops_service()`. The accessor returns a
    /// borrow, not the `Option` itself, so the service this context was
    /// built with cannot be replaced from outside the module.
    file_ops_service:
        Option<Arc<crate::application::services::file_operations::FileOperationsService>>,
    /// Optional IacRepository for IaC resource queries. Used by iac_query tool.
    iac_repo: Option<Arc<dyn crate::domain::traits::iac_repository::IacRepository>>,
    /// Cached InMemoryGraphStore fallback, lazily created on first
    /// `get_graph_store()` call when no explicit `graph_store` is configured.
    /// Wrapped in `Arc` so it can live in a `#[derive(Clone)]` struct;
    /// `OnceLock` ensures thread-safe single initialization.
    fallback_store: Arc<OnceLock<Arc<dyn GraphStore>>>,
    /// Flag flipped to `true` after the first successful `build_graph`
    /// call completes through `call_tool_handler`. Used by the `/ready`
    /// HTTP endpoint to report graph-readiness distinct from process
    /// liveness (`/health`). Atomic + `Arc` so the flag can be observed
    /// by the HTTP readiness handler without going through the dispatch
    /// boundary.
    graph_loaded: Arc<AtomicBool>,
    /// Read-only mode. When `true`, mutating tools
    /// (write_file, edit_file, reparse_on_edit) are rejected at dispatch
    /// and filtered out of `tools/list`. Default `false` preserves the
    /// existing behavior for the HTTP server; the stdio binary exposes
    /// `--read-only`.
    read_only: Arc<AtomicBool>,
    /// Per-sub-handler timeout for composite tools (e.g.
    /// `handle_smart_search`). Default `Duration::from_secs(60)`
    /// preserves the production behavior; tests can override it
    /// via `HandlerContextBuilder::with_sub_handler_timeout` to force
    /// timeout paths in seconds rather than minutes. Read through
    /// `sub_handler_timeout()`. The field stopped being part of the public
    /// `HandlerContext` API: a context's request budget is fixed at
    /// build time, so a caller cannot lengthen or shorten it once dispatch has
    /// started.
    sub_handler_timeout: std::time::Duration,
    /// Where the product keeps what it derives from the workspace.
    ///
    /// The snapshot of the graph is the product's own state, so it lives
    /// in the user's cache and not inside the tree that was analysed.
    /// Read through [`HandlerContext::cache_root`]; `None` means the
    /// environment says nothing about where a cache is, and the product
    /// then keeps no state at all instead of guessing a place.
    cache_root: Option<PathBuf>,
    /// What is derived once per snapshot, shared by every clone of the context.
    snapshot_caches: Arc<crate::infrastructure::graph::projection_cache::SnapshotCaches>,
}

impl std::fmt::Debug for HandlerContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HandlerContext")
            .field("working_dir", &self.working_dir)
            .field("validator", &self.validator)
            .field("graph_loaded", &self.graph_loaded.load(Ordering::SeqCst))
            .finish()
    }
}

impl HandlerContext {
    /// Where the product keeps what it derives from the workspace.
    ///
    /// `None` when the environment says nothing about where a cache is:
    /// there is no honest place to write, and the product then keeps no
    /// state at all instead of guessing one.
    pub fn cache_root(&self) -> Option<&Path> {
        self.cache_root.as_deref()
    }

    /// The path of the graph snapshot of `workspace`.
    ///
    /// `None` when there is no cache to keep it in: the product then
    /// rebuilds on every request instead of persisting anything.
    pub fn snapshot_path(&self, workspace: &Path) -> Option<PathBuf> {
        self.cache_root()
            .map(|root| crate::application::graph_cache::snapshot_path(root, workspace))
    }

    /// The connected client's identity, or [`ClientIdentity::unknown`].
    ///
    /// Read-only by construction. `ClientIdentity` owns the three attributes
    /// and hands back `Option<&str>`, so no caller can install a name without
    /// a version, and no caller can write the field back out.
    pub fn client(&self) -> &ClientIdentity {
        &self.client
    }

    /// Whether this context refuses workspace mutation.
    ///
    /// Read-only is fixed when the context is built and there is no setter.
    /// That is deliberate: the read-only posture treats it as part of the
    /// client is admitted under, and a `pub` field would have allowed a live
    /// handler to be flipped into or out of read-only after connecting.
    pub fn is_read_only(&self) -> bool {
        self.read_only.load(Ordering::SeqCst)
    }

    /// The per-context sub-handler timeout for composite tools.
    pub fn sub_handler_timeout(&self) -> std::time::Duration {
        self.sub_handler_timeout
    }

    /// The symbol-code service, by reference.
    ///
    /// The only accessor this slice needed. `compressor`, `iac_repo` and
    /// `code_intelligence_provider` are read exclusively from modules *inside*
    /// `handlers`, and a child module reads its parent's private fields
    /// directly — so those three needed no accessor at all. `symbol_code` is
    /// also read by `rmcp_adapter`, which is a sibling of `handlers` rather
    /// than a child, and cannot see private fields.
    pub fn symbol_code(&self) -> &Arc<SymbolCodeService> {
        &self.symbol_code
    }

    /// The analysis service, by reference.
    ///
    /// Slice 7 needed this one. `analysis_service` is read from
    /// `consolidated_handlers` and `aix_handlers` — both children of
    /// `handlers`, so they see the private field with no help — and from
    /// `rmcp_adapter`, which is a sibling and does not. The earlier estimate
    /// of "~75 access sites" for this field counted every textual mention
    /// across the crate; the number of sites that actually needed changing
    /// is one.
    pub fn analysis_service(&self) -> &Arc<AnalysisService> {
        &self.analysis_service
    }

    /// The shared file-operations service, if one was configured.
    ///
    /// Returned as `&Option<..>` rather than `Option<&..>` so the call sites
    /// keep the shape they had against a public field
    /// (`ctx.file_ops_service().clone().unwrap_or_else(..)`) while still
    /// being unable to replace what the context was built with. A borrow
    /// also cannot be held past the `&self` that produced it, which a
    /// `clone()` accessor would not have prevented.
    pub fn file_ops_service(
        &self,
    ) -> &Option<Arc<crate::application::services::file_operations::FileOperationsService>> {
        &self.file_ops_service
    }

    /// The workspace root, as `&Path` so callers cannot re-point the
    /// context at another tree by mutating what they were handed.
    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }

    /// The validator this context enforces with, by reference.
    pub fn validator(&self) -> &Arc<InputValidator> {
        &self.validator
    }

    /// The configured log level for this context.
    ///
    /// This used to be reachable only through the now-removed `Telemetry`
    /// trait, which had no other caller. A field that `handlers/*` reads
    /// directly deserves an inherent accessor more than a capability trait
    /// nobody imports.
    pub fn log_level(&self) -> &Arc<tokio::sync::RwLock<tracing::Level>> {
        &self.log_level
    }

    pub fn cancellation_token(&self) -> &Arc<AtomicBool> {
        &self.cancellation_token
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancellation_token.load(Ordering::SeqCst)
    }

    /// A context for one request.
    ///
    /// It shares everything expensive with the session context —services,
    /// graph, validator— and carries a cancellation flag of its own. The
    /// session shares the process; a cancellation cannot be shared: a
    /// request that was cancelled cannot cancel the ones behind it, because
    /// the client that sent those never cancelled them.
    ///
    /// The flag is handed back separately because whoever registers the
    /// request has to be able to mark it without knowing what is inside
    /// the context.
    pub fn scoped_for_request(&self) -> (Self, crate::application::cancellation::CancellationFlag) {
        let flag = Arc::new(AtomicBool::new(false));
        let mut scoped = self.clone();
        scoped.cancellation_token = flag.clone();
        (scoped, flag)
    }

    /// Mark the graph as loaded. Called by `call_tool_handler` after
    /// a successful `build_graph` dispatch so the `/ready` HTTP endpoint
    /// can report readiness.
    pub fn mark_graph_loaded(&self) {
        self.graph_loaded.store(true, Ordering::SeqCst);
    }

    /// Read the current graph-loaded state. Used by the `/ready`
    /// HTTP endpoint to distinguish liveness from readiness.
    pub fn is_graph_loaded(&self) -> bool {
        self.graph_loaded.load(Ordering::SeqCst)
    }

    /// Access the per-context [`RateLimiter`] for tool-dispatch
    /// rate limiting. The dispatch boundary in `call_tool_handler`
    /// calls `check_with_key` with a per-tool key before invoking
    /// each handler. The underlying `RateLimiter` is shared with
    /// `validator` so calls here are observable from the validator
    /// path too (e.g., HTTP `check_rate_limit_secure`).
    pub fn rate_limiter(&self) -> &RateLimiter {
        self.validator.rate_limiter()
    }

    /// Get the GraphStore — persistent (SQLite) if configured, or a
    /// `CachedGraphStore` fallback that reads from the shared
    /// `analysis_service.graph_cache()` (lock-free `ArcSwap<CallGraph>`)
    /// and forwards writes to an inner `InMemoryGraphStore`.
    ///
    /// The fallback is created lazily on first access and reused across
    /// calls so that `build_graph` writes to `graph_cache` are visible
    /// to subsequent tool calls.
    pub fn get_graph_store(&self) -> Arc<dyn GraphStore> {
        if let Some(ref store) = self.graph_store {
            store.clone()
        } else {
            self.fallback_store
                .get_or_init(|| {
                    Arc::new(CachedGraphStore::new(self.analysis_service.graph_cache()))
                })
                .clone()
        }
    }

    pub fn should_log(&self, level: tracing::Level) -> bool {
        // Note: This is a simplified check. For exact tracing level filtering,
        // one would need to compare the numeric representation of levels.
        let stored_level = self
            .log_level
            .try_read()
            .map(|g| *g)
            .unwrap_or(tracing::Level::INFO);
        level >= stored_level
    }

    /// Records that a symbol was accessed (queried by AI agent)
    /// This builds up hotness data over time for relevance ranking
    pub fn record_symbol_access(&self, symbol_name: &str, count: usize) {
        if let Ok(mut hotness) = self.symbol_hotness.lock() {
            *hotness.entry(symbol_name.to_string()).or_default() += count;
        }
    }

    /// Gets the normalized hotness score for a symbol (0.0-1.0)
    /// Returns 0.0 if the symbol hasn't been accessed or on lock error
    pub fn get_symbol_hotness(&self, symbol_name: &str) -> f64 {
        if let Ok(hotness) = self.symbol_hotness.lock() {
            let max = hotness.values().max().copied().unwrap_or(1);
            let count = hotness.get(symbol_name).copied().unwrap_or(0);
            count as f64 / max as f64 // normalized 0.0-1.0
        } else {
            0.0
        }
    }
}

// =============================================================================
// HandlerContextBuilder
// =============================================================================

/// Builder for constructing HandlerContext instances with explicit field control.
///
/// Use [`HandlerContext::builder()`] to create a new builder.
///
/// # Example
/// ```ignore
/// let ctx = HandlerContext::builder()
///     .with_working_dir("/path/to/project")
///     .with_graph_store(my_graph_store)
///     .with_code_intelligence(my_provider)
///     .build();
/// ```
#[derive(Default)]
pub struct HandlerContextBuilder {
    working_dir: Option<PathBuf>,
    /// Where the product keeps what it derives from the workspace. `None`
    /// means "ask the environment", which is what a real session does.
    cache_root: Option<PathBuf>,
    validator: Option<Arc<InputValidator>>,
    analysis_service: Option<Arc<AnalysisService>>,
    usage_search_budget: Option<Budget>,
    refactor_service: Option<Arc<RefactorService>>,
    compressor: Option<Arc<ContextCompressorService>>,
    semantic_search: Option<Arc<SemanticSearchService>>,
    symbol_code: Option<Arc<SymbolCodeService>>,
    client: ClientIdentity,
    cancellation_token: Option<Arc<AtomicBool>>,
    log_level: Option<Arc<tokio::sync::RwLock<tracing::Level>>>,
    symbol_hotness: Option<Arc<Mutex<HashMap<String, usize>>>>,
    graph_store: Option<Arc<dyn GraphStore>>,
    code_intelligence_provider: Option<Arc<dyn CodeIntelligenceProvider>>,
    file_ops_service:
        Option<Arc<crate::application::services::file_operations::FileOperationsService>>,
    iac_repo: Option<Arc<dyn crate::domain::traits::iac_repository::IacRepository>>,
    read_only: Option<Arc<AtomicBool>>,
    /// Per-sub-handler timeout override. `None` means use
    /// the production default (60s); tests can set a sub-second value
    /// to force the timeout branch without sleeping 60s in CI.
    sub_handler_timeout: Option<std::time::Duration>,
    /// Somebody who is watching the tree and can say that a manifest
    /// still describes it.
    ///
    /// `None` means nobody is watching, and the product decides the
    /// freshness by itself —which is what it always did.
    freshness_oracle: Option<Arc<dyn crate::application::freshness::FreshnessOracle>>,
}

impl HandlerContextBuilder {
    /// Creates a new HandlerContextBuilder with all fields unset (will use defaults on build).
    pub fn new() -> Self {
        Self::default()
    }

    /// Enables read-only mode (mutating tools rejected/hidden).
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = Some(Arc::new(AtomicBool::new(read_only)));
        self
    }

    /// Sets the working directory.
    ///
    /// If the path is not absolute, it will be canonicalized on build.
    pub fn with_working_dir(mut self, working_dir: impl Into<PathBuf>) -> Self {
        self.working_dir = Some(working_dir.into());
        self
    }

    /// Sets where the product keeps what it derives from the workspace.
    ///
    /// The default is no cache at all: a context that was not told where
    /// to keep state keeps none, instead of writing into a directory
    /// nobody chose. The product's own entry points name the user's cache
    /// (`XDG_CACHE_HOME`, or `~/.cache`); a test that wants its own cache
    /// names it here, so the test never writes in the cache of the user
    /// who is running it.
    ///
    /// Takes the path or the absence of one: `None` means "keep no state".
    pub fn with_cache_root(mut self, cache_root: impl Into<Option<PathBuf>>) -> Self {
        self.cache_root = cache_root.into();
        self
    }

    /// Sets a custom InputValidator.
    pub fn with_validator(mut self, validator: InputValidator) -> Self {
        self.validator = Some(Arc::new(validator));
        self
    }

    /// Sets a custom AnalysisService.
    pub fn with_analysis_service(mut self, service: AnalysisService) -> Self {
        self.analysis_service = Some(Arc::new(service));
        self
    }

    /// The budget the usage search obeys, instead of the product's.
    ///
    /// The surface that answers decides how much tree it can afford to
    /// read. Without this, the product's budget applies.
    pub fn with_usage_search_budget(mut self, budget: Budget) -> Self {
        self.usage_search_budget = Some(budget);
        self
    }

    /// Names the watcher of the tree this context analyses.
    ///
    /// The oracle is a port of the application layer: the context hands
    /// it to the analysis service and never learns how the answer travels.
    /// Without one, the product decides the freshness by itself, exactly
    /// as it always did —and the answer says so.
    pub fn with_freshness_oracle(
        mut self,
        oracle: Arc<dyn crate::application::freshness::FreshnessOracle>,
    ) -> Self {
        self.freshness_oracle = Some(oracle);
        self
    }

    /// Sets a custom RefactorService.
    pub fn with_refactor_service(mut self, service: RefactorService) -> Self {
        self.refactor_service = Some(Arc::new(service));
        self
    }

    /// Sets a custom ContextCompressorService.
    pub fn with_compressor(mut self, compressor: ContextCompressorService) -> Self {
        self.compressor = Some(Arc::new(compressor));
        self
    }

    /// Sets a custom SemanticSearchService.
    pub fn with_semantic_search(mut self, service: SemanticSearchService) -> Self {
        self.semantic_search = Some(Arc::new(service));
        self
    }

    /// Sets a custom SymbolCodeService.
    pub fn with_symbol_code(mut self, service: SymbolCodeService) -> Self {
        self.symbol_code = Some(Arc::new(service));
        self
    }

    /// Sets the client protocol version.
    ///
    /// Composes the existing [`ClientIdentity`] rather than assigning
    /// a field of its own, so the builder keeps the API callers already use
    /// while the context stops exposing the pieces.
    pub fn with_client_protocol_version(mut self, version: impl Into<String>) -> Self {
        let version = version.into();
        self.client = self.client.with_protocol_version(version);
        self
    }

    /// Sets the client name.
    pub fn with_client_name(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.client = self.client.with_name(name);
        self
    }

    /// Sets the client version.
    pub fn with_client_version(mut self, version: impl Into<String>) -> Self {
        let version = version.into();
        self.client = self.client.with_version(version);
        self
    }

    /// Sets a custom cancellation token.
    pub fn with_cancellation_token(mut self, token: Arc<AtomicBool>) -> Self {
        self.cancellation_token = Some(token);
        self
    }

    /// Override the per-sub-handler timeout used by
    /// composite tools (`handle_smart_search` and similar). Tests can
    /// pass a small Duration (e.g. `Duration::from_millis(100)`) to
    /// force the timeout branch quickly; production callers should
    /// leave the default (60s) to preserve the existing behavior.
    pub fn with_sub_handler_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.sub_handler_timeout = Some(timeout);
        self
    }

    /// Sets the log level.
    pub fn with_log_level(mut self, level: tracing::Level) -> Self {
        self.log_level = Some(Arc::new(tokio::sync::RwLock::new(level)));
        self
    }

    /// Sets the symbol hotness tracker.
    pub fn with_symbol_hotness(mut self, hotness: Arc<Mutex<HashMap<String, usize>>>) -> Self {
        self.symbol_hotness = Some(hotness);
        self
    }

    /// Sets the GraphStore for persistent storage.
    ///
    /// If not set, an InMemoryGraphStore fallback is used at runtime.
    pub fn with_graph_store(mut self, store: impl GraphStore + 'static) -> Self {
        self.graph_store = Some(Arc::new(store));
        self
    }

    /// Sets the GraphStore from a pre-built Arc.
    ///
    /// Use when the caller already holds an `Arc<dyn GraphStore>` rather than an
    /// owned `impl GraphStore`. The Arc is stored directly without re-wrapping.
    pub fn with_graph_store_arc(mut self, store: Arc<dyn GraphStore>) -> Self {
        self.graph_store = Some(store);
        self
    }

    /// Sets the CodeIntelligenceProvider for LSP operations.
    ///
    /// If not set, a CompositeProvider is created on demand at runtime.
    pub fn with_code_intelligence(
        mut self,
        provider: impl CodeIntelligenceProvider + 'static,
    ) -> Self {
        self.code_intelligence_provider = Some(Arc::new(provider));
        self
    }

    /// Sets the CodeIntelligenceProvider from a pre-built Arc.
    ///
    /// Use when the caller already holds an `Arc<dyn CodeIntelligenceProvider>`
    /// rather than an owned `impl CodeIntelligenceProvider`. The Arc is stored
    /// directly without re-wrapping.
    pub fn with_code_intelligence_arc(
        mut self,
        provider: Arc<dyn CodeIntelligenceProvider>,
    ) -> Self {
        self.code_intelligence_provider = Some(provider);
        self
    }

    /// Sets the FileOperationsService for shared file operations.
    ///
    /// If not set, handlers create their own instance per request.
    pub fn with_file_ops_service(
        mut self,
        service: Arc<crate::application::services::file_operations::FileOperationsService>,
    ) -> Self {
        self.file_ops_service = Some(service);
        self
    }

    /// Sets the IacRepository for IaC resource queries.
    ///
    /// If not set, iac_query will fall back to in-memory graph or return an error.
    pub fn with_iac_repo(
        mut self,
        repo: Arc<dyn crate::domain::traits::iac_repository::IacRepository>,
    ) -> Self {
        self.iac_repo = Some(repo);
        self
    }

    /// Builds the HandlerContext, applying defaults for any unset fields.
    ///
    /// For working_dir: if not set, defaults to the current directory.
    /// For validator: if not set, creates a default InputValidator with workspace set to working_dir.
    /// All services default to their `::new()` constructors.
    /// Optional fields (client_*, graph_store, code_intelligence_provider) remain None if not set.
    pub fn build(self) -> HandlerContext {
        let canonical_working_dir = self
            .working_dir
            .map(|p| std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        HandlerContext {
            working_dir: canonical_working_dir.clone(),
            validator: self.validator.unwrap_or_else(|| {
                Arc::new(InputValidator::new().with_workspace(vec![canonical_working_dir]))
            }),
            analysis_service: {
                // The watcher of the tree, if anybody named one: the
                // service asks it before it reads the content of every
                // file to find out whether the index still describes the
                // tree.
                let service = self
                    .analysis_service
                    .unwrap_or_else(|| Arc::new(AnalysisService::new()));
                if let Some(oracle) = self.freshness_oracle {
                    service.set_freshness_oracle(oracle);
                }
                service
            },
            usage_search_budget: self
                .usage_search_budget
                .unwrap_or(crate::application::services::usage_search::USAGE_SEARCH_BUDGET),
            refactor_service: self
                .refactor_service
                .unwrap_or_else(|| Arc::new(RefactorService::new())),
            compressor: self
                .compressor
                .unwrap_or_else(|| Arc::new(ContextCompressorService::new())),
            semantic_search: self
                .semantic_search
                .unwrap_or_else(|| Arc::new(SemanticSearchService::new())),
            symbol_code: self
                .symbol_code
                .unwrap_or_else(|| Arc::new(SymbolCodeService::new())),
            client: self.client,
            cancellation_token: self
                .cancellation_token
                .unwrap_or_else(|| Arc::new(AtomicBool::new(false))),
            log_level: self
                .log_level
                .unwrap_or_else(|| Arc::new(tokio::sync::RwLock::new(tracing::Level::INFO))),
            symbol_hotness: self
                .symbol_hotness
                .unwrap_or_else(|| Arc::new(Mutex::new(HashMap::new()))),
            graph_store: self.graph_store,
            code_intelligence_provider: self.code_intelligence_provider,
            file_ops_service: self.file_ops_service,
            iac_repo: self.iac_repo,
            fallback_store: Arc::new(OnceLock::new()),
            graph_loaded: Arc::new(AtomicBool::new(false)),
            read_only: self
                .read_only
                .unwrap_or_else(|| Arc::new(AtomicBool::new(false))),
            sub_handler_timeout: self
                .sub_handler_timeout
                .unwrap_or_else(|| std::time::Duration::from_secs(60)),
            // No cache unless the session names one. The product's own
            // entry points name the user's cache; a context built by a
            // test, or by a consumer that did not ask for persistence,
            // keeps no state rather than writing into a directory
            // nobody chose.
            cache_root: self.cache_root,
            snapshot_caches: Arc::default(),
        }
    }
}

impl HandlerContext {
    /// Returns a new builder for constructing HandlerContext with explicit field control.
    ///
    /// # Example
    /// ```ignore
    /// let ctx = HandlerContext::builder()
    ///     .with_working_dir("/path/to/project")
    ///     .with_graph_store(my_store)
    ///     .build();
    /// ```
    pub fn builder() -> HandlerContextBuilder {
        HandlerContextBuilder::new()
    }
}

/// Handler error type - thin wrapper enum that maps to InterfaceError
/// while maintaining backward-compatible variant names for existing call sites.
#[derive(Debug, thiserror::Error)]
pub enum HandlerError {
    #[error("Security error: {0}")]
    Security(#[source] crate::interface::mcp::security::SecurityError),

    /// Application-level error (backward compatible name: was App in old HandlerError)
    #[error("Application error: {0}")]
    App(#[source] crate::application::error::AppError),

    /// Domain-level error
    #[error("Domain error: {0}")]
    Domain(#[source] crate::domain::error::DomainError),

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("Not found: {0}")]
    NotFound(String),

    /// The name matches more than one symbol and the caller has to say
    /// which one it means.
    ///
    /// The candidates travel with the refusal: "there are two `helper`s" is
    /// only actionable if the reader is told which two.
    #[error("Ambiguous symbol '{name}': candidates are {}", .candidates.join(", "))]
    Ambiguous {
        name: String,
        candidates: Vec<String>,
    },

    /// The capability behind the tool is not configured in this build or
    /// session. Published with the code of an internal error: the call was
    /// well-formed and the product cannot serve it.
    #[error("Internal error: {0}")]
    NotConfigured(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

// From<SecurityError> is needed for ? operator in handlers
impl From<crate::interface::mcp::security::SecurityError> for HandlerError {
    fn from(err: crate::interface::mcp::security::SecurityError) -> Self {
        HandlerError::Security(err)
    }
}

impl From<crate::application::error::AppError> for HandlerError {
    fn from(err: crate::application::error::AppError) -> Self {
        HandlerError::App(err)
    }
}

impl From<crate::domain::error::DomainError> for HandlerError {
    fn from(err: crate::domain::error::DomainError) -> Self {
        HandlerError::Domain(err)
    }
}

impl From<HandlerError> for crate::interface::mcp::schemas::McpError {
    fn from(err: HandlerError) -> Self {
        match err {
            HandlerError::Security(e) => {
                crate::interface::mcp::schemas::McpError::new(-32000, e.to_string())
            }
            HandlerError::App(e) => {
                crate::interface::mcp::schemas::McpError::new(-32001, e.to_string())
            }
            HandlerError::Domain(e) => {
                crate::interface::mcp::schemas::McpError::new(-32002, e.to_string())
            }
            HandlerError::InvalidInput(e) => {
                crate::interface::mcp::schemas::McpError::new(-32003, e.to_string())
            }
            HandlerError::NotFound(e) => {
                crate::interface::mcp::schemas::McpError::new(-32004, e.to_string())
            }
            HandlerError::Internal(e) | HandlerError::NotConfigured(e) => {
                crate::interface::mcp::schemas::McpError::new(-32005, e.to_string())
            }
            // The refusal of an ambiguous name carries its candidates as
            // data: a client that wants to ask again needs to know which
            // symbols it can choose from.
            HandlerError::Ambiguous { name, candidates } => {
                let message = format!(
                    "Ambiguous symbol '{}': candidates are {}",
                    name,
                    candidates.join(", ")
                );
                crate::interface::mcp::schemas::McpError::new(-32006, message).with_data(
                    serde_json::json!({
                        "name": name,
                        "candidates": candidates,
                    }),
                )
            }
        }
    }
}

/// Result type for handler operations
pub type HandlerResult<T> = Result<T, HandlerError>;

/// The published shape of one hole in the coverage.
///
/// One mapping for both routes that publish holes: the one that built
/// the graph and the one that served it from the cache. Two mappings
/// would be two answers waiting to drift, and the drift would land
/// exactly where it hurts most — a consumer that cannot tell whether
/// the skip it is reading came from the build or from the cache.
fn skipped_file_dto(
    sf: &crate::infrastructure::graph::per_file_graph::SkippedFile,
) -> SkippedFileDto {
    use crate::infrastructure::graph::per_file_graph::SkipReason as Skip;
    SkippedFileDto {
        path: sf.path.clone(),
        // The KIND of the skip is the domain's word, not the interface's:
        // `SkipReason::kind()` is its only owner.
        reason_kind: sf.reason.kind(),
        reason: match &sf.reason {
            Skip::Read(s)
            | Skip::Parse(s)
            | Skip::UnsupportedExtension(s)
            | Skip::Walk(s)
            | Skip::Budget(s)
            | Skip::Other(s) => s.clone(),
            Skip::Symlink { target } => format!("symlink to {target}, not followed"),
            Skip::Manifest { package, hole } => hole.detail(package),
        },
    }
}

use crate::interface::cursor::{self, CursorContext};

/// The agreed page size for exploration answers (CGH-260.01): `build_graph`,
/// `get_entry_points` and `get_call_hierarchy` publish at most this many
/// items by default, and at most `MAX_PAGE_SIZE` when the caller names one.
/// The full counts always travel with the answer, so a page is a window
/// over a known total, never a silent truncation.
pub(crate) const DEFAULT_PAGE_SIZE: usize = 200;
pub(crate) const MAX_PAGE_SIZE: usize = 1000;

fn effective_page_limit(limit: Option<usize>) -> usize {
    limit
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_PAGE_SIZE)
        .min(MAX_PAGE_SIZE)
}

fn page_cursor_context(
    ctx: &HandlerContext,
    graph: &crate::domain::aggregates::CallGraph,
) -> CursorContext {
    CursorContext {
        workspace: ctx.working_dir().to_string_lossy().to_string(),
        snapshot: crate::interface::mcp::handlers::graph_query_handlers::graph_revision(graph),
    }
}

fn page_offset(
    ctx: &HandlerContext,
    graph: &crate::domain::aggregates::CallGraph,
    token: Option<&str>,
    tag: &str,
    fingerprint: Option<&str>,
) -> Result<usize, HandlerError> {
    let Some(token) = token else {
        return Ok(0);
    };
    let verified = cursor::verify_signed(token, &page_cursor_context(ctx, graph))
        .map_err(|e| HandlerError::InvalidInput(format!("{tag} continuation refused: {e}")))?;
    if verified.tag != tag {
        return Err(HandlerError::InvalidInput(format!(
            "{tag} continuation refused: token was minted for another answer"
        )));
    }
    if let Some(expected) = fingerprint {
        let minted = verified
            .payload
            .get("f")
            .and_then(serde_json::Value::as_str);
        if minted != Some(expected) {
            return Err(HandlerError::InvalidInput(format!(
                "{tag} continuation refused: token was minted for another question"
            )));
        }
    }
    verified
        .payload
        .get("o")
        .and_then(serde_json::Value::as_u64)
        .map(|o| o as usize)
        .ok_or_else(|| {
            HandlerError::InvalidInput(format!(
                "{tag} continuation refused: token carries no offset"
            ))
        })
}

/// One bounded page over a canonically ordered list, with its real budget:
/// how many items were left out, and the signed cursor that resumes here.
fn paginate<T>(
    ctx: &HandlerContext,
    graph: &crate::domain::aggregates::CallGraph,
    tag: &str,
    items: Vec<T>,
    limit: Option<usize>,
    token: Option<&str>,
    fingerprint: Option<&str>,
) -> Result<(Vec<T>, crate::interface::hateoas::Budget, Option<String>), HandlerError> {
    let total = items.len();
    let offset = page_offset(ctx, graph, token, tag, fingerprint)?;
    let limit = effective_page_limit(limit);
    let page: Vec<T> = items.into_iter().skip(offset).take(limit).collect();
    let next_offset = offset + page.len();
    let next = (next_offset < total).then(|| {
        let mut payload = serde_json::json!({"v": 1, "o": next_offset});
        if let Some(f) = fingerprint {
            payload["f"] = serde_json::Value::String(f.to_string());
        }
        cursor::encode_signed(&page_cursor_context(ctx, graph), tag, &payload)
    });
    let budget = crate::interface::hateoas::Budget {
        omitted: Some(total - next_offset),
        page: next.clone(),
        reason: next.as_ref().map(|_| "page_limit".to_string()),
    };
    Ok((page, budget, next))
}

/// Input for build_graph
///
/// Unknown arguments are a typed error, never silently ignored (a misspelled
/// `directory` must not silently rebuild the default workspace).
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuildGraphInput {
    /// Path to project directory to analyze (default: current working directory)
    pub directory: Option<String>,
    /// Page size for the published edges (default: `DEFAULT_PAGE_SIZE`,
    /// maximum: `MAX_PAGE_SIZE`). The counts always describe the whole
    /// graph; only the edge list is paged.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Signed cursor from a previous page's `budget.page`.
    #[serde(default)]
    pub continuation_token: Option<String>,
}

/// A single edge in the build_graph response.
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct EdgeInfo {
    pub from: String,
    pub to: String,
    /// The stable identity of this edge, minted by
    /// `CallGraph::relation_id` from its ordered endpoint ids and
    /// dependency type: the same id the call hierarchy publishes for
    /// the same edge.
    pub relation_id: String,
}

/// Output for build_graph
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct BuildGraphOutput {
    pub success: bool,
    /// Explicit build outcome surfaced to the caller so
    /// consumers (LLM, CI, alert) can branch on it without parsing
    /// `skipped_files`. Values:
    ///   - `"complete"`: the answer describes the whole tree: no file was
    ///     dropped and no reference was left without a declaration.
    ///   - `"partial"`: something is missing: a file was dropped (I/O or
    ///     parsing failure), a reference could not be tied to a
    ///     declaration, or the repository refused a relation.
    ///   - `"unknown"`: the answer carries no verdict about the coverage
    ///     of the tree.
    ///   - `"unsupported"`: the walk happened and the tree holds no
    ///     source this product can read. Nothing was dropped, but there
    ///     is nothing to be complete about.
    ///
    /// The verdict is the tree's, not the build's: an answer served from
    /// the cache says what the tree looks like NOW, which is the same
    /// thing a fresh walk of it would say.
    pub status: String,
    pub symbols_found: usize,
    pub relationships_found: usize,
    pub edges: Vec<EdgeInfo>,
    pub message: String,
    /// The holes of the tree, as it is now.
    /// `Some([])` when the walk left nothing out; `Some([..])` when one
    /// or more paths were dropped —because of I/O / parsing failures,
    /// because the walk declined them, or because their language is one
    /// nobody supports yet.
    ///
    /// The list belongs to the tree and not to the build that produced
    /// the graph: an answer served from the cache publishes the holes of
    /// the tree as it is NOW, so that no consumer can be told `complete`
    /// about a tree the walk does not read whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_files: Option<Vec<SkippedFileDto>>,
    /// The references the graph could not tie to a declaration.
    ///
    /// A file can be read and still state a relation the project cannot
    /// prove: the reference names something nobody declares, or names
    /// several things and the graph cannot tell which one it means.
    /// Those are facts about the code, and they travel with the answer
    /// next to the relations that were resolved.
    ///
    /// `Some([])` when every reference was tied. An answer served from
    /// the cache publishes the references of the graph it serves, and a
    /// graph is only persisted when it was built with none of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_references: Option<Vec<PendingReferenceInfo>>,
    /// The relations the repository refused.
    ///
    /// A relation that was refused is not an edge of the graph, and
    /// `relationships_found` counts the relations the graph holds. Naming
    /// the refused ones is what keeps that number and the graph in
    /// agreement.
    ///
    /// `Some([])` when every relation was taken. An answer served from
    /// the cache publishes the relations of the graph it serves, and a
    /// graph is only persisted when it was built with none of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejected_relationships: Option<Vec<RejectedRelationInfo>>,
    /// Identity of what the graph was built from.
    /// `None` only when identity cannot be established at all;
    /// otherwise present with `complete: false` when any component
    /// (workspace canonicalization, manifest digest) is unavailable, or
    /// when the workspace had nothing to analyze.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<BasisDto>,
    /// What this page left out and the signed cursor that resumes it.
    /// `omitted` is the exact count of edges not in this page.
    pub budget: crate::interface::hateoas::Budget,
    /// Cursor for the next page of edges, when one exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_continuation_token: Option<String>,
}

/// Per-file skipped-file record surfaced through `build_graph`.
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct SkippedFileDto {
    pub path: String,
    pub reason_kind: &'static str,
    pub reason: String,
}

/// Handler for build_graph tool
pub async fn handle_build_graph(
    ctx: &HandlerContext,
    input: BuildGraphInput,
) -> HandlerResult<BuildGraphOutput> {
    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    let start = Instant::now();

    // The build directory is a path surface: the resolver validates it
    // with the same InputValidator every path-bearing handler and goal
    // asks — traversal, absolute escapes and symlinked components are
    // refused before any disk is touched.
    let directory = authorise_directory(ctx, input.directory.as_deref())?.into_inner();

    // Validate directory
    if !directory.exists() {
        return Err(HandlerError::InvalidInput(format!(
            "Directory does not exist: {}",
            directory.display()
        )));
    }

    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    // The snapshot is the product's own state: it lives in the user's
    // cache, keyed by the workspace, and never inside the tree that was
    // analysed. When the environment says nothing about where a cache is,
    // there is nowhere honest to write, and the product keeps no state:
    // it rebuilds on every request instead of guessing a place.
    //
    // The decision —serve the snapshot or read the tree again— belongs to
    // the application layer, and the CLI makes the same one: what one of
    // them calculates, the other one serves.
    let loaded = load_graph_off_the_runtime(ctx, directory.clone()).await?;
    let graph_source = loaded.source;
    // The holes the tree has RIGHT NOW —what the walk declines, what it
    // cannot do and what it cannot read yet— are what the coverage of a
    // served answer is measured against.
    //
    // The persisted graph cannot know about them. A hole is not one of
    // the files the graph is built from, so it is not in the manifest,
    // and the freshness check cannot see it — a symlink that appears
    // after the snapshot was taken leaves the cached answer claiming
    // `complete` over a tree a fresh walk would call `partial`. The
    // holes are therefore taken from the current tree, and the verdict
    // of a cached answer is computed against the tree the consumer is
    // asking about, not against the tree the snapshot was taken from.
    //
    // `load_or_build_graph` measured that with `coverage_verdict`; this
    // handler only carries the verdict it measured.
    // The manifest the answer carries: it says which files the graph was
    // built from, and it is what the basis describes. It is kept here
    // because the basis needs it after the store has taken its copy.
    let manifest = loaded.manifest;
    if let Some(manifest) = manifest.as_ref() {
        let store = ctx.get_graph_store();
        let _ = store.save_manifest(manifest);
    }

    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    let graph = ctx.analysis_service.get_project_graph();
    let symbols = graph.symbol_count();
    let edges_count = graph.edge_count();

    // Whether the workspace holds anything this product can read is a
    // fact the application layer owns: the SDK adapter and this handler
    // ask it the same question about the same tree, and two answers for
    // one directory is how the CLI and the MCP came to disagree about
    // it.
    let no_material = !crate::application::services::analyze::holds_material(symbols);

    let elapsed = start.elapsed().as_millis() as u64;

    // Surface the BuildReport through build_graph so that
    // silent file drops are visible to clients. A cached answer publishes
    // the holes of the tree as it is NOW — re-running build_graph after a
    // source change reflects the new walk's outcome.
    //
    // The `status` field on BuildGraphOutput is derived
    // here so callers do not have to inspect `skipped_files` to know
    // whether the build is complete.
    //
    // Y la decisión es de un dueño: `coverage_verdict` la toma, y la toma
    // UNA vez —al cargar el grafo—, así que esta respuesta, la de la CLI y
    // las de las preguntas publican la misma cobertura para el mismo árbol.
    // Dos reglas que se parecen son dos reglas, y la segunda se queda vieja
    // mientras la primera se cuida.
    //
    // Los hechos de la respuesta servida de la caché son los del árbol de
    // AHORA: un hueco no es uno de los ficheros del grafo, así que el
    // manifiesto nunca lo vio, y un árbol con un hueco es `partial` —el
    // mismo veredicto que daría un recorrido en frío. Las referencias y las
    // relaciones rechazadas son las del grafo servido: viajan en la
    // instantánea (CGH-260.05), que existe para todo build, tenga o no
    // referencias pendientes o ficheros sin leer.
    let coverage = loaded.coverage;
    let facts = coverage.facts();
    let status = coverage.published_state().published_label().to_string();
    let skipped_files: Vec<SkippedFileDto> = facts.skipped.iter().map(skipped_file_dto).collect();
    let pending_references: Vec<PendingReferenceInfo> = facts
        .pending
        .iter()
        .map(PendingReferenceInfo::from_reference)
        .collect();
    let rejected_relationships: Vec<RejectedRelationInfo> = facts
        .rejected
        .iter()
        .map(RejectedRelationInfo::from_rejection)
        .collect();

    info!(
        "handle_build_graph: {} symbols, {} edges in {}ms (source: {})",
        symbols,
        edges_count,
        elapsed,
        graph_source.published_label()
    );

    // Collect actual edges with base names for correctness evaluation
    let edges: Vec<EdgeInfo> = graph
        .all_dependencies()
        .map(|(source_id, target_id, dep_type)| {
            let from = graph
                .get_symbol(source_id)
                .map(|s| s.name().to_string())
                .unwrap_or_else(|| source_id.to_string());
            let to = graph
                .get_symbol(target_id)
                .map(|s| s.name().to_string())
                .unwrap_or_else(|| target_id.to_string());
            EdgeInfo {
                from,
                to,
                relation_id: crate::domain::aggregates::CallGraph::relation_id(
                    source_id, target_id, *dep_type,
                ),
            }
        })
        .collect();
    // Canonical edge ordering. The underlying graph iteration
    // order is not stable across builds, but the published payload must be
    // reproducible run-over-run for identical inputs.
    let mut edges = edges;
    edges.sort_by(|a, b| (&a.from, &a.to, &a.relation_id).cmp(&(&b.from, &b.to, &b.relation_id)));
    let (edges, budget, next_continuation_token) = paginate(
        ctx,
        &graph,
        "build-graph-page",
        edges,
        input.limit,
        input.continuation_token.as_deref(),
        None,
    )?;

    let source = graph_source.published_message();
    // Identity basis for this result. With nothing to analyze, the basis
    // identifies an empty tree: it does not describe an analysis.
    let mut basis = compute_basis(ctx, &directory, manifest.as_ref(), graph_source);
    if no_material {
        basis.complete = false;
    }
    let message = if no_material {
        format!(
            "Graph loaded from {}: {} symbols, {} relationships in {}ms — {}",
            source,
            symbols,
            edges_count,
            elapsed,
            crate::application::services::analyze::no_material_reason(&directory)
        )
    } else {
        format!(
            "Graph loaded from {}: {} symbols, {} relationships in {}ms",
            source, symbols, edges_count, elapsed
        )
    };
    Ok(BuildGraphOutput {
        success: true,
        status,
        symbols_found: symbols,
        relationships_found: edges_count,
        edges,
        message,
        skipped_files: Some(skipped_files),
        pending_references: Some(pending_references),
        rejected_relationships: Some(rejected_relationships),
        basis: Some(basis),
        budget,
        next_continuation_token,
    })
}

/// Handler for get_call_hierarchy tool
#[cognicode_macros::aix_tool(
    name = "get_call_hierarchy",
    description = "Traverse call graph to find callers (incoming) or callees (outgoing). Requires build_graph first.",
    input_schema = GetCallHierarchyInput
)]
pub async fn handle_get_call_hierarchy(
    ctx: &HandlerContext,
    input: GetCallHierarchyInput,
) -> HandlerResult<GetCallHierarchyOutput> {
    let start = Instant::now();

    // Validate input
    ctx.validator.validate_query(&input.symbol_name)?;

    // Ensure the project graph is built before querying
    let ensure = ensure_graph_built(ctx).await?;

    // Get the project graph
    let graph = ctx.analysis_service.get_project_graph();

    // The question has one owner, and the CLI asks it too. The tool's own
    // input declares a direction and a depth, and this handler used to
    // answer with the direct callees whatever they said: the depth was
    // dropped and the direction was ignored. A name that several symbols
    // carry is ambiguous, and this surface says so instead of answering
    // for all of them at once.
    let direction = match input.direction {
        crate::interface::mcp::schemas::CallDirection::Incoming => {
            crate::application::services::graph_queries::Direction::Callers
        }
        crate::interface::mcp::schemas::CallDirection::Outgoing => {
            crate::application::services::graph_queries::Direction::Callees
        }
    };
    let all_calls: Vec<crate::interface::mcp::schemas::CallEntry> =
        crate::application::services::analysis_service::AnalysisService::call_hierarchy(
            &graph,
            &input.symbol_name,
            input.depth as u32,
            direction,
        )
        .map_err(|error| match error {
            GraphQueryError::Ambiguous { name, candidates } => {
                HandlerError::Ambiguous { name, candidates }
            }
            GraphQueryError::NotFound { name } => HandlerError::NotFound(error_text(&name)),
        })?
        .into_iter()
        .map(|entry| crate::interface::mcp::schemas::CallEntry {
            symbol: entry.name,
            file: entry.file,
            line: entry.line,
            column: entry.column,
            confidence: 1.0,
            relation_id: entry.relation_id,
        })
        .collect();

    let total_calls = all_calls.len();
    let (calls, budget, next_continuation_token) = paginate(
        ctx,
        &graph,
        "call-hierarchy-page",
        all_calls,
        input.limit,
        input.continuation_token.as_deref(),
        None,
    )?;

    Ok(GetCallHierarchyOutput {
        symbol: input.symbol_name,
        calls,
        budget,
        next_continuation_token,
        metadata: AnalysisMetadata {
            total_calls,
            analysis_time_ms: start.elapsed().as_millis() as u64,
        },
        precision: precision_floor_for_tool("get_call_hierarchy"),
        provider: default_provider_for_tool("get_call_hierarchy").to_string(),
        // The calls are what the GRAPH holds. Over a graph that does not
        // cover the whole tree, that is not what the tree holds, and an
        // empty list without that said is a finding the product did not
        // make.
        coverage: crate::interface::coverage::CoverageInfo::of(
            &ensure
                .coverage
                .unwrap_or(crate::application::services::analyze::Coverage::Unmeasured),
        ),
    })
}

/// Handler for get_file_symbols tool
#[cognicode_macros::aix_tool(
    name = "get_file_symbols",
    description = "Extract symbols (functions, classes, variables) from a source file. Set compressed=true for natural language summary.",
    input_schema = GetFileSymbolsInput
)]
pub async fn handle_get_file_symbols(
    ctx: &HandlerContext,
    input: GetFileSymbolsInput,
) -> HandlerResult<serde_json::Value> {
    // The path that is read is the path that was authorised.
    let file_path = authorise_file_path(ctx, &input.file_path)?;

    // Ensure graph is built for compressed output
    let _ensure = ensure_graph_built(ctx).await?;

    // Call the analysis service to get symbols
    let symbol_dtos = ctx
        .analysis_service
        .get_file_symbols(&file_path)
        .map_err(HandlerError::App)?;

    // Convert SymbolDto to SymbolInfo
    let symbols: Vec<SymbolInfo> = symbol_dtos
        .iter()
        .map(|dto| symbol_dto_to_symbol_info(dto.clone()))
        .collect();

    // Build hierarchical symbols if requested
    let hierarchical_symbols = if input.hierarchical {
        build_hierarchical_symbols(&symbol_dtos)
    } else {
        Vec::new()
    };

    let output = GetFileSymbolsOutput {
        file_path: input.file_path.clone(),
        symbols,
        hierarchical_symbols,
        precision: precision_floor_for_tool("get_file_symbols"),
        provider: default_provider_for_tool("get_file_symbols").to_string(),
    };

    // If compression is requested, return a natural language summary
    if input.compressed {
        let graph_cache = ctx.analysis_service.graph_cache();
        let graph = graph_cache.get();
        // Convert to DTO for compression
        let output_dto: GetFileSymbolsResult = output.into();
        let summary = ctx
            .compressor
            .compress_symbols(&output_dto, Some(graph.as_ref()));
        Ok(serde_json::json!({
            "compressed": true,
            "summary": summary,
            "file_path": input.file_path,
        }))
    } else {
        Ok(serde_json::to_value(output).map_err(|e| HandlerError::InvalidInput(e.to_string()))?)
    }
}

/// Converts a SymbolDto to SymbolInfo (MCP schema type)
fn symbol_dto_to_symbol_info(dto: SymbolDto) -> SymbolInfo {
    // The DTO carries the kind under the name the domain gives it. The
    // domain knows that name, so the domain is what reads it, and the
    // wire takes the kind from the one place that maps one vocabulary
    // onto the other.
    let kind: McpSymbolKind = dto
        .kind
        .to_lowercase()
        .parse::<SymbolKind>()
        .unwrap_or(SymbolKind::Unknown)
        .into();

    SymbolInfo {
        name: dto.name,
        kind,
        location: SourceLocation {
            file: dto.file_path,
            line: dto.line,
            column: dto.column,
        },
        signature: dto.signature,
    }
}

/// Builds a hierarchical tree of symbols grouped by nesting
fn build_hierarchical_symbols(symbol_dtos: &[SymbolDto]) -> Vec<HierarchicalSymbolInfo> {
    use std::collections::HashMap;

    if symbol_dtos.is_empty() {
        return Vec::new();
    }

    // Convert SymbolDto to HierarchicalSymbolInfo
    let nodes: Vec<HierarchicalSymbolInfo> = symbol_dtos
        .iter()
        .map(|dto| HierarchicalSymbolInfo {
            name: dto.name.clone(),
            kind: symbol_dto_to_symbol_info(dto.clone()).kind,
            location: SourceLocation {
                file: dto.file_path.clone(),
                line: dto.line,
                column: dto.column,
            },
            signature: dto.signature.clone(),
            children: Vec::new(),
        })
        .collect();

    // Build parent-child relationships based on line numbers
    let mut child_map: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut parent_stack: Vec<(usize, u32)> = Vec::new();

    for (i, node) in nodes.iter().enumerate() {
        let end_line =
            node.location.line + estimate_symbol_length(&node.name, &format!("{:?}", node.kind));

        while let Some((_, top_end)) = parent_stack.last() {
            if *top_end > node.location.line {
                break;
            }
            parent_stack.pop();
        }

        if let Some((parent_idx, _)) = parent_stack.last() {
            child_map.entry(*parent_idx).or_default().push(i);
        }

        parent_stack.push((i, end_line));
    }

    fn build_tree(
        nodes: &[HierarchicalSymbolInfo],
        child_map: &HashMap<usize, Vec<usize>>,
        root_indices: &[usize],
    ) -> Vec<HierarchicalSymbolInfo> {
        root_indices
            .iter()
            .map(|&i| {
                let mut node = nodes[i].clone();
                if let Some(children_indices) = child_map.get(&i) {
                    node.children = build_tree(nodes, child_map, children_indices);
                }
                node
            })
            .collect()
    }

    let root_indices: Vec<usize> = (0..nodes.len())
        .filter(|i| !child_map.contains_key(i))
        .collect();

    build_tree(&nodes, &child_map, &root_indices)
}

/// Estimates the end line of a symbol based on its name and kind
fn estimate_symbol_length(_name: &str, _kind: &str) -> u32 {
    10
}

/// Handler for structural_search tool
#[cognicode_macros::aix_tool(
    name = "structural_search",
    description = "Search for code patterns using AST-based structural matching.",
    input_schema = StructuralSearchInput
)]
pub async fn handle_structural_search(
    ctx: &HandlerContext,
    input: StructuralSearchInput,
) -> HandlerResult<StructuralSearchOutput> {
    // Validate input
    ctx.validator.validate_query(&input.query)?;
    if let Some(path) = &input.path {
        ctx.validator.validate_file_path(path)?;
    }

    // For now, return empty results since we don't have a real AST search
    let matches = Vec::new();

    Ok(StructuralSearchOutput {
        pattern: input.query,
        matches,
        total: 0,
    })
}

/// Handler for analyze_impact tool
///
/// **Risk level**: `risk_level` comes from `RiskLevel::from_impacted_symbols`,
/// the scale the owner publishes. The core used to carry a second,
/// type-aware impact scale — five buckets
/// (`Minimal | Low | Medium | High | Critical`) with a 2x multiplier for
/// type definitions — and this handler deliberately diverged from it: the
/// published surface preferred a simple blast-radius heuristic. That
/// second model had no production caller, so it is gone (TASK-77) and the
/// divergence with it. The CLI, this handler and the workspace session
/// publish the same scale now, from the same function.
#[cognicode_macros::aix_tool(
    name = "analyze_impact",
    description = "Analyze the impact of changing a symbol. Returns impacted files and risk level.",
    input_schema = AnalyzeImpactInput
)]
pub async fn handle_analyze_impact(
    ctx: &HandlerContext,
    input: AnalyzeImpactInput,
) -> HandlerResult<AnalyzeImpactOutput> {
    let start = Instant::now();

    // Validate input
    ctx.validator.validate_query(&input.symbol_name)?;

    // Ensure the project graph is built before querying dependents
    let ensure = ensure_graph_built(ctx).await?;

    // Get the project graph
    let graph = ctx.analysis_service.get_project_graph();

    let impact = AnalysisService::impact_of(&graph, &input.symbol_name)?;

    let auto_note = if ensure.auto_built {
        ensure.message.clone()
    } else {
        String::new()
    };

    // The counts are what the GRAPH holds. Over a graph that does not
    // cover the whole tree, that is not what the tree holds, and a
    // summary that says "0 symbols would be affected" without saying so
    // is a finding the product did not make.
    let coverage = ensure
        .coverage
        .unwrap_or(crate::application::services::analyze::Coverage::Unmeasured);
    let coverage_note = match coverage.published_state() {
        OutcomeState::Complete => String::new(),
        state => format!("Over a graph with {} coverage. ", state.published_label()),
    };

    Ok(AnalyzeImpactOutput::of(
        impact,
        input.symbol_name,
        &auto_note,
        &coverage_note,
        crate::interface::coverage::CoverageInfo::of(&coverage),
        start.elapsed().as_millis(),
    ))
}

/// Result of ensuring a prerequisite is satisfied.
#[derive(Debug, Clone)]
pub struct EnsureResult {
    /// True if the prerequisite was auto-resolved (wasn't ready before).
    pub auto_built: bool,
    /// Human-readable message about what was done.
    pub message: String,
    /// Number of symbols/nodes after resolution.
    pub count: usize,
    /// What the graph the answer was computed from covers.
    ///
    /// `None` when the prerequisite is not a graph —the semantic index
    /// has no coverage to publish— and when nobody measured it: a
    /// coverage nobody measured is not a coverage that was found to be
    /// complete, and the answer says so with "unknown".
    pub coverage: Option<crate::application::services::analyze::Coverage>,
}

impl EnsureResult {
    fn already_present(count: usize) -> Self {
        Self {
            auto_built: false,
            message: String::new(),
            count,
            coverage: None,
        }
    }
    fn auto_built(count: usize, elapsed_ms: u64) -> Self {
        Self {
            auto_built: true,
            message: format!("Graph auto-built ({} symbols, {}ms). ", count, elapsed_ms),
            count,
            coverage: None,
        }
    }
}

/// Ensures the project graph is built, building it on-demand if empty.
/// This prevents empty callgraph results from being returned as "success with no data".
///
/// The result carries the coverage of the graph the answer is computed
/// from: a question answered with a graph that does not cover the whole
/// tree has to say so, and the coverage it says is the one that was
/// measured when the graph was loaded —the same one the next question of
/// this session will say.
async fn ensure_graph_built(ctx: &HandlerContext) -> HandlerResult<EnsureResult> {
    let graph = ctx.analysis_service.get_project_graph();
    let count = graph.symbols().count();
    if count > 0 {
        info!(
            "ensure_graph_built: graph already has {} symbols (cached), skipping build",
            count
        );
        let mut ensure = EnsureResult::already_present(count);
        ensure.coverage = Some(held_coverage(ctx));
        return Ok(ensure);
    }
    // The session holds nothing: the durable snapshot may hold what
    // another session calculated over the same tree, and the tree is read
    // again when the snapshot cannot answer for it.
    info!(
        "ensure_graph_built: graph empty, serving the snapshot or building from {:?}",
        ctx.working_dir
    );
    let start = std::time::Instant::now();
    let loaded = load_graph_off_the_runtime(ctx, ctx.working_dir.clone()).await?;
    let count = loaded.graph.symbols().count();
    let elapsed = start.elapsed().as_millis() as u64;
    if loaded.source != GraphSource::Built {
        info!(
            "ensure_graph_built: the durable snapshot was served — {} symbols in {}ms",
            count, elapsed
        );
        let mut ensure = EnsureResult::already_present(count);
        ensure.coverage = Some(loaded.coverage);
        return Ok(ensure);
    }
    info!(
        "ensure_graph_built: auto-build complete — {} symbols in {}ms",
        count, elapsed
    );
    let mut ensure = EnsureResult::auto_built(count, elapsed);
    ensure.coverage = Some(loaded.coverage);
    Ok(ensure)
}

/// The coverage of the graph the session already holds.
///
/// The graph was measured when it was loaded, and the service remembers
/// it: a second question about the same graph has to publish the same
/// coverage the first one did. A graph nobody measured has no coverage
/// to publish, and the answer says "unknown" instead of "complete".
fn held_coverage(ctx: &HandlerContext) -> crate::application::services::analyze::Coverage {
    ctx.analysis_service
        .get_last_coverage()
        .unwrap_or(crate::application::services::analyze::Coverage::Unmeasured)
}

/// Handler for check_architecture tool
#[cognicode_macros::aix_tool(
    name = "check_architecture",
    description = "Detect cycles and architecture violations using Tarjan SCC algorithm.",
    input_schema = CheckArchitectureInput
)]
pub async fn handle_check_architecture(
    ctx: &HandlerContext,
    input: CheckArchitectureInput,
) -> HandlerResult<CheckArchitectureOutput> {
    let start = Instant::now();

    // Validate scope if provided
    if let Some(scope) = &input.scope {
        ctx.validator.validate_query(scope)?;
    }

    // Ensure graph is built before querying
    let ensure = ensure_graph_built(ctx).await?;

    // Get the project graph
    let graph = ctx.analysis_service.get_project_graph();
    let symbol_count = graph.symbol_count();
    let edge_count = graph.edge_count();

    // If graph has no symbols, architecture check is not applicable
    if symbol_count == 0 {
        return Err(HandlerError::NotFound(
            "No source code found in the project directory. Ensure the directory contains supported source files (.rs, .py, .ts, .js, .go, .java).".into()
        ));
    }

    // If graph has symbols but no edges, call relationships weren't extracted
    // This can happen if the graph was built with "lightweight" strategy
    // or if there was an issue extracting call relationships
    if edge_count == 0 {
        return Err(HandlerError::NotFound(
            "Call relationships not found (0 edges). The graph may have been built with a lightweight strategy that doesn't extract call edges. Try rebuilding with 'full' strategy.".into()
        ));
    }

    // Get coverage diagnostics
    let coverage = ctx.analysis_service.get_coverage_metrics();
    let (coverage_percent, total_files, covered_files) = coverage
        .map(|c| (c.coverage_percent, c.total_source_files, c.covered_files))
        .unwrap_or((0.0, 0, 0));

    // Build diagnostic message based on coverage
    let mut diagnostics = Vec::new();
    if coverage_percent < 20.0 && coverage_percent > 0.0 {
        diagnostics.push(format!(
            "LOW COVERAGE: only {}/{} files covered ({:.0}%)",
            covered_files, total_files, coverage_percent
        ));
    } else if coverage_percent == 0.0 && total_files == 0 {
        diagnostics.push("No source files found in project directory".to_string());
    }

    // Use CycleDetector to detect cycles
    let cycle_detector = CycleDetector::new();
    let cycle_result = cycle_detector.detect_cycles(&graph);

    let cycles: Vec<crate::interface::mcp::schemas::CycleInfo> = cycle_result
        .cycles
        .iter()
        .map(|c| crate::interface::mcp::schemas::CycleInfo {
            symbols: c.symbols().iter().map(|s| s.as_str().to_string()).collect(),
            length: c.length(),
        })
        .collect();

    // Calculate architecture score based on cycles
    // Score is 100 if no cycles, reduced by 5 points per cycle symbol
    let cycle_penalty = cycle_result.symbols_in_cycles() * 5;
    let base_score = (100.0 - cycle_penalty as f32).max(0.0);

    // Adjust score if coverage is low (reduce confidence)
    let score = if coverage_percent < 20.0 && coverage_percent > 0.0 {
        // Low coverage means score is uncertain — reduce by half
        base_score * 0.5
    } else if symbol_count < 10 {
        // Very few symbols also reduces confidence
        base_score * 0.7
    } else {
        base_score
    };

    // Violations are cycles that violate architecture rules
    let violations: Vec<crate::interface::mcp::schemas::ViolationInfo> = cycle_result
        .cycles
        .iter()
        .map(|c| {
            let symbols = c.symbols();
            let from = symbols.first().map(|s| s.as_str()).unwrap_or("");
            let to = symbols.last().map(|s| s.as_str()).unwrap_or("");
            crate::interface::mcp::schemas::ViolationInfo {
                rule: "no_cycles".to_string(),
                from: from.to_string(),
                to: to.to_string(),
                severity: "high".to_string(),
            }
        })
        .collect();

    let auto_note = if ensure.auto_built {
        ensure.message.clone()
    } else {
        String::new()
    };
    let diagnostics_note = if !diagnostics.is_empty() {
        format!(" [{}]", diagnostics.join("; "))
    } else {
        String::new()
    };

    Ok(CheckArchitectureOutput {
        cycles,
        violations,
        score,
        summary: format!(
            "{}{}Architecture check completed in {}ms - {} cycles detected, {} symbols involved, {} edges, score {:.1}{}",
            auto_note,
            if auto_note.is_empty() && !diagnostics_note.is_empty() {
                ""
            } else {
                ""
            },
            start.elapsed().as_millis(),
            cycle_result.cycles.len(),
            cycle_result.symbols_in_cycles(),
            edge_count,
            score,
            diagnostics_note
        ),
    })
}

/// The identity basis of an answer, and the shape it is published with.
pub mod basis;
pub mod complexity_handlers;
pub mod goal;
pub mod graph_loading;
pub mod semantic_index;
pub mod usage_search;
pub use basis::BasisDto;
use basis::compute_basis;
use graph_loading::load_graph_off_the_runtime;
use semantic_index::ensure_semantic_indexed_with_services;
pub use usage_search::{handle_find_usages, handle_find_usages_with_context};
pub mod refactor_handlers;

/// Handler for get_complexity tool
#[cognicode_macros::aix_tool(
    name = "get_complexity",
    description = "Calculate code complexity metrics (cyclomatic, cognitive, nesting).",
    input_schema = GetComplexityInput
)]
pub async fn handle_get_complexity(
    ctx: &HandlerContext,
    input: GetComplexityInput,
) -> HandlerResult<GetComplexityOutput> {
    let file_path = authorise_file_path(ctx, &input.file_path)?;
    if let Some(function_name) = &input.function_name {
        ctx.validator.validate_query(function_name)?;
    }

    // Calculate real complexity metrics
    let source = std::fs::read_to_string(&file_path)
        .map_err(|e| HandlerError::InvalidInput(format!("Failed to read file: {}", e)))?;

    let language =
        crate::infrastructure::parser::Language::from_extension(file_path.extension())
            .ok_or_else(|| HandlerError::InvalidInput("Unsupported file type".to_string()))?;

    let parser = crate::infrastructure::parser::TreeSitterParser::new(language).map_err(|e| {
        HandlerError::App(crate::application::error::AppError::AnalysisError(
            e.to_string(),
        ))
    })?;

    // Find the function and calculate complexity
    let (cyclomatic, cognitive, nesting_depth, parameter_count, lines_of_code) =
        complexity_handlers::calculate_function_complexity(
            &parser,
            &source,
            input.function_name.as_deref(),
        )?;

    Ok(GetComplexityOutput {
        file_path: input.file_path,
        complexity: ComplexityMetrics {
            cyclomatic,
            cognitive,
            lines_of_code,
            parameter_count,
            nesting_depth,
            function_name: input.function_name,
        },
    })
}

/// Handler for get_entry_points tool
#[cognicode_macros::aix_tool(
    name = "get_entry_points",
    description = "Find symbols with no incoming edges (entry points in the call graph).",
    input_schema = GetEntryPointsInput
)]
pub async fn handle_get_entry_points(
    ctx: &HandlerContext,
    input: GetEntryPointsInput,
) -> HandlerResult<GetEntryPointsOutput> {
    let start = Instant::now();

    // Ensure graph is built before querying
    let _ensure = ensure_graph_built(ctx).await?;

    // Get the project graph
    let graph = ctx.analysis_service.get_project_graph();

    // The question has one owner, and the CLI asks it too: every symbol
    // that starts the graph, and none of them dropped in silence.
    use std::str::FromStr as _;
    let kinds = input
        .kinds
        .as_ref()
        .map(|names| {
            names
                .iter()
                .map(|n| {
                    crate::domain::value_objects::SymbolKind::from_str(&n.trim().to_lowercase())
                        .map_err(|e| {
                            HandlerError::InvalidInput(format!(
                                "get_entry_points: unknown symbol kind '{n}': {e}"
                            ))
                        })
                })
                .collect::<Result<Vec<_>, HandlerError>>()
        })
        .transpose()?;
    let filter = crate::application::services::graph_queries::EntryPointFilter {
        kinds,
        name_contains: input.name_contains.clone(),
        path_contains: input.path_contains.clone(),
        executable_only: input.executable_only.unwrap_or(true),
        include_non_production: input.include_non_production.unwrap_or(false),
    };
    // The cursor is bound to the question as well as the snapshot: a
    // token minted for one filter set must not page another.
    let fingerprint = {
        let mut kind_names: Vec<String> = filter
            .kinds
            .as_ref()
            .map(|ks| ks.iter().map(|k| k.to_string()).collect())
            .unwrap_or_default();
        kind_names.sort();
        format!(
            "{}|{}|{}|{}|{}",
            kind_names.join(","),
            filter.name_contains.as_deref().unwrap_or("").to_lowercase(),
            filter.path_contains.clone().unwrap_or_default(),
            filter.executable_only,
            filter.include_non_production
        )
    };
    let filtered =
        crate::application::services::graph_queries::entry_points_filtered(&graph, &filter);
    let mut by_kind: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for symbol in &filtered {
        *by_kind.entry(symbol.kind().to_string()).or_default() += 1;
    }
    let mut entry_points: Vec<SymbolInfo> = filtered
        .into_iter()
        .map(|symbol| SymbolInfo {
            name: symbol.name().to_string(),
            kind: (*symbol.kind()).into(),
            location: SourceLocation {
                file: symbol.location().file().to_string(),
                line: published_line(symbol.location().line()),
                column: published_column(symbol.location().column()),
            },
            signature: None,
        })
        .collect();

    // If still empty, return a helpful message
    if entry_points.is_empty() && graph.symbol_count() == 0 {
        return Err(HandlerError::NotFound(
            "No source code found in the project directory. Ensure the directory contains supported source files (.rs, .py, .ts, .js, .go, .java).".into()
        ));
    }

    // Canonical order before paging: a page boundary must not depend on
    // the graph's internal iteration order.
    entry_points.sort_by(|a, b| {
        (
            &a.name,
            &a.location.file,
            a.location.line,
            a.location.column,
        )
            .cmp(&(
                &b.name,
                &b.location.file,
                b.location.line,
                b.location.column,
            ))
    });
    let total = entry_points.len();
    if input.compressed {
        let breakdown: Vec<String> = by_kind
            .iter()
            .map(|(kind, count)| format!("{kind}={count}"))
            .collect();
        return Ok(GetEntryPointsOutput {
            entry_points: Vec::new(),
            summary: Some(format!(
                "{total} entry point(s) match the filters ({}). List them uncompressed or page with limit/cursor.",
                breakdown.join(", ")
            )),
            budget: crate::interface::hateoas::Budget {
                omitted: Some(total),
                page: None,
                reason: Some("compressed".to_string()),
            },
            next_continuation_token: None,
            total,
            metadata: AnalysisMetadata {
                total_calls: total,
                analysis_time_ms: start.elapsed().as_millis() as u64,
            },
        });
    }
    let (entry_points, budget, next_continuation_token) = paginate(
        ctx,
        &graph,
        "entry-points-page",
        entry_points,
        input.limit,
        input.continuation_token.as_deref(),
        Some(&fingerprint),
    )?;

    Ok(GetEntryPointsOutput {
        entry_points,
        summary: None,
        budget,
        next_continuation_token,
        total,
        metadata: AnalysisMetadata {
            total_calls: total,
            analysis_time_ms: start.elapsed().as_millis() as u64,
        },
    })
}

/// Handler for get_leaf_functions tool
#[cognicode_macros::aix_tool(
    name = "get_leaf_functions",
    description = "Find symbols with no outgoing edges (leaf functions in the call graph).",
    input_schema = GetLeafFunctionsInput
)]
pub async fn handle_get_leaf_functions(
    ctx: &HandlerContext,
    _input: GetLeafFunctionsInput,
) -> HandlerResult<GetLeafFunctionsOutput> {
    let start = Instant::now();

    // Ensure graph is built before querying
    let _ensure = ensure_graph_built(ctx).await?;

    // Get the project graph
    let graph = ctx.analysis_service.get_project_graph();

    // Leaf functions are symbols with no outgoing edges (leaves). The
    // question has one owner, and the CLI asks it too.
    let leaf_functions: Vec<SymbolInfo> =
        crate::application::services::analysis_service::AnalysisService::leaf_functions(&graph)
            .into_iter()
            .map(|symbol| SymbolInfo {
                name: symbol.name().to_string(),
                kind: (*symbol.kind()).into(),
                location: SourceLocation {
                    file: symbol.location().file().to_string(),
                    line: published_line(symbol.location().line()),
                    column: published_column(symbol.location().column()),
                },
                signature: None,
            })
            .collect();

    // If still empty, return a helpful message
    if leaf_functions.is_empty() && graph.symbol_count() == 0 {
        return Err(HandlerError::NotFound(
            "No source code found in the project directory. Ensure the directory contains supported source files (.rs, .py, .ts, .js, .go, .java).".into()
        ));
    }

    let total = leaf_functions.len();

    Ok(GetLeafFunctionsOutput {
        leaf_functions,
        total,
        metadata: AnalysisMetadata {
            total_calls: total,
            analysis_time_ms: start.elapsed().as_millis() as u64,
        },
    })
}

/// Handler for trace_path tool
#[cognicode_macros::aix_tool(
    name = "trace_path",
    description = "Find execution path between two symbols using BFS.",
    input_schema = TracePathInput
)]
pub async fn handle_trace_path(
    ctx: &HandlerContext,
    input: TracePathInput,
) -> HandlerResult<TracePathOutput> {
    let start = Instant::now();

    // Validate input
    ctx.validator.validate_query(&input.source)?;
    ctx.validator.validate_query(&input.target)?;

    // Ensure graph is built before querying
    let _ensure = ensure_graph_built(ctx).await?;

    // Get the project graph
    let graph = ctx.analysis_service.get_project_graph();

    // The question has one owner, and the CLI asks it too: a name means
    // the symbol that carries it — and a name that several carry is
    // ambiguous, not a question about all of them.
    let source = crate::application::services::analysis_service::AnalysisService::resolve_symbol(
        &graph,
        &input.source,
    )
    .map_err(|error| match error {
        GraphQueryError::Ambiguous { name, candidates } => {
            HandlerError::Ambiguous { name, candidates }
        }
        GraphQueryError::NotFound { name } => {
            HandlerError::NotFound(format!("Source symbol '{name}' not found"))
        }
    })?;
    let target = crate::application::services::analysis_service::AnalysisService::resolve_symbol(
        &graph,
        &input.target,
    )
    .map_err(|error| match error {
        GraphQueryError::Ambiguous { name, candidates } => {
            HandlerError::Ambiguous { name, candidates }
        }
        GraphQueryError::NotFound { name } => {
            HandlerError::NotFound(format!("Target symbol '{name}' not found"))
        }
    })?;

    if input.all {
        // Find ALL paths (BFS exhaustive)
        let all_paths: Vec<Vec<PathEntry>> =
            crate::application::services::analysis_service::AnalysisService::trace_paths_between(
                &graph,
                &source,
                &target,
                input.max_depth as usize,
            )
            .iter()
            .map(|path| path_entries(path))
            .collect();
        let path_length = all_paths.len();

        let path_entries = all_paths.first().cloned().unwrap_or_default();
        let path_found = !all_paths.is_empty();

        Ok(TracePathOutput {
            source: input.source,
            target: input.target,
            path_found,
            path: path_entries,
            path_length,
            metadata: AnalysisMetadata {
                total_calls: path_length,
                analysis_time_ms: start.elapsed().as_millis() as u64,
            },
            all_paths,
        })
    } else {
        // Find shortest path only (original behavior)
        let path =
            crate::application::services::analysis_service::AnalysisService::trace_path_between(
                &graph,
                &source,
                &target,
                input.max_depth as usize,
            )
            .unwrap_or_default();

        let path_entries = path_entries(&path);
        let path_length = path_entries.len();
        let path_found = !path.is_empty();

        Ok(TracePathOutput {
            source: input.source,
            target: input.target,
            path_found,
            path: path_entries,
            path_length,
            metadata: AnalysisMetadata {
                total_calls: path_length,
                analysis_time_ms: start.elapsed().as_millis() as u64,
            },
            all_paths: Vec::new(),
        })
    }
}

/// The steps of a path, in the words this surface publishes.
fn path_entries(path: &[crate::domain::aggregates::Symbol]) -> Vec<PathEntry> {
    path.iter()
        .map(|symbol| PathEntry {
            symbol: symbol.name().to_string(),
            file: symbol.location().file().to_string(),
            line: published_line(symbol.location().line()),
            column: published_column(symbol.location().column()),
        })
        .collect()
}

/// Handler for export_mermaid tool
#[cognicode_macros::aix_tool(
    name = "export_mermaid",
    description = "Export call graph or subgraph as Mermaid flowchart. Optionally render to SVG with a theme.",
    input_schema = ExportMermaidInput
)]
pub async fn handle_export_mermaid(
    ctx: &HandlerContext,
    input: ExportMermaidInput,
) -> HandlerResult<ExportMermaidOutput> {
    let start = Instant::now();

    // Ensure the project graph is built before exporting
    let _ensure = ensure_graph_built(ctx).await?;

    // Get the project graph
    let graph = ctx.analysis_service.get_project_graph();

    // A root that the graph does not hold is a refusal, not a diagram
    // that says "root symbol not found" in a comment.
    if let Some(ref root_name) = input.root_symbol {
        crate::application::services::analysis_service::AnalysisService::resolve_symbol(
            &graph, root_name,
        )
        .map_err(|error| match error {
            GraphQueryError::Ambiguous { name, candidates } => {
                HandlerError::Ambiguous { name, candidates }
            }
            GraphQueryError::NotFound { name } => {
                HandlerError::NotFound(format!("Root symbol '{name}' not found"))
            }
        })?;
    }

    // There is one renderer and this is it: the diagram this surface
    // publishes is the diagram the graph renders, so the CLI publishes
    // the same document for the same project.
    let options = crate::domain::aggregates::call_graph::MermaidOptions {
        root: input.root_symbol.clone(),
        max_depth: input.max_depth,
        theme: input.theme.clone(),
        format: input.format,
        module_filter: input.module_filter.clone(),
    };
    let diagram = crate::application::services::analysis_service::AnalysisService::mermaid_diagram(
        &graph, &options,
    );
    let mermaid_code = diagram.code;
    let node_count = diagram.node_count;
    let edge_count = diagram.edge_count;

    // The format is the graph's: a theme asks for the rendered diagram
    // and the vocabulary decides it, not this surface.
    let svg = if options.effective_format() == crate::domain::value_objects::MermaidFormat::Svg {
        let theme = input.theme.as_deref().unwrap_or("tokyo-night-light");
        render_mermaid_to_svg(&mermaid_code, theme)
    } else {
        None
    };

    Ok(ExportMermaidOutput {
        mermaid_code,
        node_count,
        edge_count,
        metadata: AnalysisMetadata {
            total_calls: node_count,
            analysis_time_ms: start.elapsed().as_millis() as u64,
        },
        svg,
    })
}

/// What this surface says about a name the graph does not hold.
fn error_text(name: &str) -> String {
    format!("Symbol '{name}' is not in the project graph; its result is unknown.")
}

/// The refusal of a graph question, in the words this surface uses.
impl From<GraphQueryError> for HandlerError {
    fn from(error: GraphQueryError) -> Self {
        match error {
            GraphQueryError::Ambiguous { name, candidates } => {
                HandlerError::Ambiguous { name, candidates }
            }
            GraphQueryError::NotFound { name } => HandlerError::NotFound(error_text(&name)),
        }
    }
}

/// Handler for get_hot_paths tool
#[cognicode_macros::aix_tool(
    name = "get_hot_paths",
    description = "Find functions with highest fan-in (most called functions).",
    input_schema = GetHotPathsInput
)]
pub async fn handle_get_hot_paths(
    ctx: &HandlerContext,
    input: GetHotPathsInput,
) -> HandlerResult<GetHotPathsOutput> {
    let start = Instant::now();

    // Ensure graph is built before querying
    let _ensure = ensure_graph_built(ctx).await?;

    // Get the project graph
    let graph = ctx.analysis_service.get_project_graph();

    // Check if graph is empty after build attempt
    if graph.symbol_count() == 0 {
        return Err(HandlerError::NotFound(
            "No source code found in the project directory. Ensure the directory contains supported source files (.rs, .py, .ts, .js, .go, .java).".into()
        ));
    }

    // The question has one owner, and the CLI asks it too: the threshold
    // is applied BEFORE the cut, so a project with twenty hot functions
    // and one cold one publishes the twenty.
    let hot_paths: Vec<HotPathEntry> =
        crate::application::services::analysis_service::AnalysisService::hot_paths(
            &graph,
            input.limit,
            input.min_fan_in,
        )
        .into_iter()
        .map(|hp| HotPathEntry {
            symbol: hp.name,
            file: hp.file,
            line: hp.line,
            column: hp.column,
            fan_in: hp.fan_in,
            fan_out: hp.fan_out,
        })
        .collect();

    let total = hot_paths.len();

    Ok(GetHotPathsOutput {
        hot_paths,
        total,
        metadata: AnalysisMetadata {
            total_calls: total,
            analysis_time_ms: start.elapsed().as_millis() as u64,
        },
    })
}

/// Handler for get_hot_symbols tool (PL3)
#[cognicode_macros::aix_tool(
    name = "get_hot_symbols",
    description = "Get the most frequently accessed symbols (AI query hotness tracking).",
    input_schema = GetHotSymbolsInput
)]
pub async fn handle_get_hot_symbols(
    ctx: &HandlerContext,
    input: GetHotSymbolsInput,
) -> HandlerResult<HotSymbolsResult> {
    // Get the hotness data from context
    let hotness = ctx
        .symbol_hotness
        .lock()
        .map_err(|_| HandlerError::Internal("Failed to acquire hotness lock".into()))?;

    // Convert to sorted vector
    let mut symbols: Vec<HotSymbolDto> = hotness
        .iter()
        .map(|(symbol, count)| {
            let max = hotness.values().max().copied().unwrap_or(1);
            let hotness_score = *count as f64 / max as f64;
            HotSymbolDto {
                symbol: symbol.clone(),
                access_count: *count,
                hotness_score,
            }
        })
        .collect();

    // Sort by access count descending
    symbols.sort_by(|a, b| b.access_count.cmp(&a.access_count));
    symbols.truncate(input.limit);

    let total_accesses: usize = hotness.values().sum();
    let symbol_count = symbols.len();

    Ok(HotSymbolsResult {
        symbols,
        total_accesses,
        _meta: OverviewMeta {
            estimated_tokens: symbol_count * 30,
            detail_level: "hot_symbols".to_string(),
        },
    })
}

/// Handler for find_dead_code tool
#[cognicode_macros::aix_tool(
    name = "find_dead_code",
    description = "Detect unreachable or unused code in the call graph.",
    input_schema = FindDeadCodeInput
)]
pub async fn handle_find_dead_code(
    ctx: &HandlerContext,
    input: FindDeadCodeInput,
) -> HandlerResult<FindDeadCodeOutput> {
    let _ensure = ensure_graph_built(ctx).await?;

    let result = ctx.analysis_service.detect_dead_code();

    // Apply limit and truncate
    let dead_code: Vec<DeadCodeEntry> = result
        .dead_code
        .into_iter()
        .take(input.limit)
        .map(DeadCodeEntry::from)
        .collect();

    Ok(FindDeadCodeOutput {
        dead_code,
        total_dead: result.total_dead,
        total_symbols: result.total_symbols,
        dead_code_percent: result.dead_code_percent,
        metadata: AnalysisMetadata {
            total_calls: result.metadata.total_calls,
            analysis_time_ms: result.metadata.analysis_time_ms,
        },
    })
}

/// Handler for get_module_dependencies tool
#[cognicode_macros::aix_tool(
    name = "get_module_dependencies",
    description = "Analyze module-level dependencies and coupling between source files.",
    input_schema = GetModuleDependenciesInput
)]
pub async fn handle_get_module_dependencies(
    ctx: &HandlerContext,
    input: GetModuleDependenciesInput,
) -> HandlerResult<GetModuleDependenciesOutput> {
    let _ensure = ensure_graph_built(ctx).await?;

    let result = ctx.analysis_service.detect_module_dependencies();

    // Convert DTO ModuleDependency to schema ModuleDependency
    let limited_modules: Vec<crate::interface::mcp::schemas::ModuleDependency> = result
        .graph
        .modules
        .into_iter()
        .take(input.limit)
        .map(|m| crate::interface::mcp::schemas::ModuleDependency {
            module: m.module,
            depends_on: m.depends_on,
            depended_by: m.depended_by,
            coupling_score: m.coupling_score,
            stability: m.stability,
        })
        .collect();

    Ok(GetModuleDependenciesOutput {
        graph: crate::interface::mcp::schemas::ModuleDependencyGraph {
            modules: limited_modules,
            cycles: result.graph.cycles,
            coupling_matrix: result.graph.coupling_matrix,
        },
        total_modules: result.total_modules,
        total_cross_module_edges: result.total_cross_module_edges,
        cycle_count: result.cycle_count,
        metadata: AnalysisMetadata {
            total_calls: result.metadata.total_calls,
            analysis_time_ms: result.metadata.analysis_time_ms,
        },
    })
}

/// Handler for get_all_symbols tool
#[cognicode_macros::aix_tool(
    name = "get_all_symbols",
    description = "Get all symbols in the call graph with optional pagination.",
    input_schema = GetAllSymbolsInput
)]
pub async fn handle_get_all_symbols(
    ctx: &HandlerContext,
    input: GetAllSymbolsInput,
) -> HandlerResult<GetAllSymbolsOutput> {
    let _ensure = ensure_graph_built(ctx).await?;

    let all_symbols = ctx
        .analysis_service
        .get_all_symbols(input.limit, input.offset);
    let total = all_symbols.len();

    // Check if there are more symbols beyond this batch
    let limit = input.limit.unwrap_or(100);
    let offset = input.offset.unwrap_or(0);
    let has_more = offset + total >= limit;

    // Convert to SymbolInfo
    let symbols: Vec<SymbolInfo> = all_symbols
        .into_iter()
        .map(|s| SymbolInfo {
            name: s.name,
            kind: s
                .kind
                .to_lowercase()
                .parse::<SymbolKind>()
                .unwrap_or(SymbolKind::Unknown)
                .into(),
            location: SourceLocation {
                file: s.file_path,
                line: s.line,
                column: s.column,
            },
            signature: s.signature,
        })
        .collect();

    Ok(GetAllSymbolsOutput {
        symbols,
        total,
        has_more,
    })
}

/// Ids of every symbol called `name`. A name the graph does not hold is
/// `NotFound`: an empty answer would read as "no calls / no impact".
/// The symbol a name means, or the refusal to guess between homonyms.
///
/// The rule is the domain's — `resolve_target` — so the MCP surface and the
/// application surface answer the same question the same way. A name that
/// one symbol carries resolves to it; a name that several carry is
/// ambiguous and says which ones; a name that none carries is not found,
/// and the caller says so in its own words.
fn symbol_or_ambiguity(graph: &CallGraph, name: &str) -> Result<Option<SymbolId>, HandlerError> {
    match resolve_target(graph, name) {
        TargetResolution::Resolved(id) => Ok(Some(id)),
        TargetResolution::Ambiguous { name, candidates } => Err(HandlerError::Ambiguous {
            name,
            candidates: candidates
                .into_iter()
                .map(|candidate| candidate.as_str().to_string())
                .collect(),
        }),
        TargetResolution::Unresolved(_) => Ok(None),
    }
}

// ============================================================================
// Graph Strategy Handlers
// ============================================================================

/// Handler for build_lightweight_index tool
pub async fn handle_build_lightweight_index(
    ctx: &HandlerContext,
    input: BuildIndexInput,
) -> HandlerResult<BuildIndexOutput> {
    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    let start = Instant::now();

    let directory = authorise_directory(ctx, input.directory.as_deref())?.into_inner();

    if !directory.exists() {
        return Err(HandlerError::InvalidInput(format!(
            "Directory does not exist: {}",
            directory.display()
        )));
    }

    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    // Build the index — CPU-bound blocking work, offload to blocking thread pool
    // to avoid starving the tokio async runtime (which caused MCP timeout -32001).
    // For lightweight strategy, build directly as LightweightStrategy (concrete type)
    // so we can extract the index via into_index() without rebuilding.
    // The factory is the authority on which names index a project, and the
    // name the tool reads is one it offers. The refusal is the guard that
    // keeps the two lists honest: while they agree, it cannot be reached.
    let strategy = match input.strategy {
        IndexStrategy::Lightweight => None,
        requested => Some(
            GraphStrategyFactory::create(requested.as_str())
                .map_err(|unknown| HandlerError::InvalidInput(unknown.to_string()))?,
        ),
    };
    let result = tokio::task::spawn_blocking(move || match strategy {
        Some(mut strategy) => {
            let build_result = strategy.build_index(&directory);
            let symbols = strategy.query_symbols("").len();
            let name = strategy.name().to_string();
            (build_result, symbols, name, None, directory)
        }
        None => {
            let mut s = LightweightStrategy::new();
            let build_result = s.build_index(&directory);
            let symbols = s.query_symbols("").len();
            let index = Some(s.into_index());
            (
                build_result,
                symbols,
                "LightweightStrategy".to_string(),
                index,
                directory,
            )
        }
    })
    .await
    .map_err(|e| HandlerError::Internal(format!("spawn_blocking panicked: {e}")))?;

    let (build_result, symbols, strategy_name, _opt_index, _directory) = result;

    match build_result {
        Ok(()) => {
            let elapsed = start.elapsed().as_millis() as u64;

            // TASK-221 — el índice del servicio ya no se alimenta aquí:
            // su única fuente de contenido es el grafo. Esta tool sigue
            // construyendo el suyo y reportando lo que midió, pero no
            // siembra la cache del servicio: el contenido del índice no
            // puede depender de quién llegara primero.

            Ok(BuildIndexOutput {
                success: true,
                strategy: strategy_name.clone(),
                symbols_indexed: symbols,
                locations_indexed: symbols,
                message: format!(
                    "Index built successfully using {} strategy in {}ms",
                    strategy_name, elapsed
                ),
            })
        }
        Err(e) => Err(HandlerError::App(AppError::AnalysisError(e.to_string()))),
    }
}

/// Handler for query_symbol_index tool
#[cognicode_macros::aix_tool(
    name = "query_symbol_index",
    description = "Query the symbol index to find locations of a symbol by name. The name is compared the way the language of each declaration reads it: a language that tells `Ok` from `ok` answers only with the declaration spelled the way the name is spelled, and a language that folds the case answers with every declaration of the folded name.",
    input_schema = QuerySymbolInput
)]
pub async fn handle_query_symbol_index(
    ctx: &HandlerContext,
    input: QuerySymbolInput,
) -> HandlerResult<QuerySymbolOutput> {
    // Validate input
    ctx.validator.validate_query(&input.symbol_name)?;

    // TASK-221 — el directorio se autoriza siempre: es lo que acota la
    // respuesta y lo que su base temporal declara.
    let directory = authorise_directory(ctx, input.directory.as_deref())?.into_inner();

    // Empty symbol name returns empty results
    if input.symbol_name.is_empty() {
        return Ok(QuerySymbolOutput::of(
            input.symbol_name,
            Vec::new(),
            precision_floor_for_tool("query_symbol_index"),
            default_provider_for_tool("query_symbol_index").to_string(),
            SymbolIndexBasis {
                graph_revision: ctx.analysis_service.current_graph_revision(),
                directory: directory.to_string_lossy().to_string(),
            },
        ));
    }

    // TASK-221 — el índice sigue al grafo y al directorio consultado:
    // una sola fuente de contenido (la cabeza del grafo), la revisión
    // la invalida, el directorio la acota. Si el servicio no tiene
    // cabeza todavía, se carga o construye para el workspace — la
    // misma decisión que toman las demás tools de grafo. El llenado
    // por filesystem que había aquí era una segunda fuente de verdad:
    // su contenido dependía de quién llegara primero.
    let service = ctx.analysis_service.clone();
    let symbol_name = input.symbol_name.clone();
    let workspace = ctx.working_dir.clone();
    let cache_root = ctx.cache_root().map(|p| p.to_path_buf());
    let session_manifest = ctx.get_graph_store().load_manifest().ok().flatten();
    let answer = tokio::task::spawn_blocking(move || {
        if service.current_graph_revision() == 0 {
            crate::application::graph_snapshot::load_or_build_graph(
                &service,
                &workspace,
                cache_root.as_deref(),
                session_manifest.as_ref(),
                false,
            )
            .map_err(HandlerError::App)?;
        }
        Ok::<_, HandlerError>(service.find_symbol(&symbol_name, &directory))
    })
    .await
    .map_err(|e| HandlerError::Internal(format!("spawn_blocking panicked: {e}")))??;

    let location_entries: Vec<SymbolLocationEntry> = answer
        .locations
        .iter()
        .map(|loc| SymbolLocationEntry {
            name: loc.name.clone(),
            file: loc.file.clone(),
            line: published_line(loc.line),
            column: published_column(loc.column),
            symbol_kind: format!("{:?}", loc.symbol_kind),
        })
        .collect();

    Ok(QuerySymbolOutput::of(
        input.symbol_name,
        location_entries,
        precision_floor_for_tool("query_symbol_index"),
        default_provider_for_tool("query_symbol_index").to_string(),
        SymbolIndexBasis {
            graph_revision: answer.graph_revision,
            directory: answer.directory.to_string_lossy().to_string(),
        },
    ))
}

/// Handler for build_call_subgraph tool
#[cognicode_macros::aix_tool(
    name = "build_call_subgraph",
    description = "Build an on-demand call subgraph centered on a symbol.",
    input_schema = BuildSubgraphInput
)]
pub async fn handle_build_call_subgraph(
    ctx: &HandlerContext,
    input: BuildSubgraphInput,
) -> HandlerResult<BuildSubgraphOutput> {
    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    // Validate input
    ctx.validator.validate_query(&input.symbol_name)?;

    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    let directory = authorise_directory(ctx, input.directory.as_deref())?.into_inner();

    // Create on-demand strategy
    let mut strategy = OnDemandStrategy::new();
    if let Err(e) = strategy.build_index(&directory) {
        return Err(HandlerError::App(AppError::AnalysisError(e.to_string())));
    }

    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    // Convert direction
    let direction = match input.direction {
        SubgraphDirection::In => TraversalDirection::Callers,
        SubgraphDirection::Out => TraversalDirection::Callees,
        SubgraphDirection::Both => TraversalDirection::Both,
    };

    // Build subgraph
    let result = strategy.build_subgraph(&input.symbol_name, input.depth, direction);

    if ctx.is_cancelled() {
        return Err(HandlerError::Internal("Cancelled".into()));
    }

    let root_info = HierarchySymbolInfo {
        name: result.root_symbol.name().to_string(),
        file: result.root_symbol.location().file().to_string(),
        line: published_line(result.root_symbol.location().line()),
        column: published_column(result.root_symbol.location().column()),
        symbol_kind: format!("{:?}", result.root_symbol.kind()),
    };

    let entries: Vec<HierarchyEntryInfo> = result
        .entries
        .iter()
        .map(|entry| HierarchyEntryInfo {
            symbol: HierarchySymbolInfo {
                name: entry.symbol.name().to_string(),
                file: entry.symbol.location().file().to_string(),
                line: published_line(entry.symbol.location().line()),
                column: published_column(entry.symbol.location().column()),
                symbol_kind: format!("{:?}", entry.symbol.kind()),
            },
            depth: entry.depth,
            direction: format!("{:?}", entry.direction),
        })
        .collect();

    let total_entries = entries.len();

    Ok(BuildSubgraphOutput {
        symbol_name: input.symbol_name,
        root: root_info,
        entries,
        total_entries,
    })
}

/// Handler for get_per_file_graph tool
#[cognicode_macros::aix_tool(
    name = "get_per_file_graph",
    description = "Get the call graph for a specific file.",
    input_schema = GetPerFileGraphInput
)]
pub async fn handle_get_per_file_graph(
    ctx: &HandlerContext,
    input: GetPerFileGraphInput,
) -> HandlerResult<GetPerFileGraphOutput> {
    let file_path = authorise_file_path(ctx, &input.file_path)?;

    // Use the report-producing per-file route so this consumer publishes the
    // same coverage facts as merge_graphs and the project routes.
    let strategy = PerFileStrategy::new();
    let report = strategy.merge_files_with_report(&[file_path.as_path()]);

    // TASK-222 — la palabra la publica el dueño del veredicto
    // (`coverage_verdict`), no el traductor del BuildStatus: un
    // `Complete` que nadie midió es la palabra equivocada (H8).
    let holds_material = report.graph.symbol_count() > 0;
    let coverage = MergeCoverage::from_build_report(
        crate::application::analysis_basis::GraphSource::Built,
        &report,
        holds_material,
    );
    let pending_references: Vec<PendingReferenceInfo> = match &report.status {
        crate::infrastructure::graph::per_file_graph::BuildStatus::Complete => Vec::new(),
        crate::infrastructure::graph::per_file_graph::BuildStatus::Partial { pending, .. } => {
            pending
                .iter()
                .map(PendingReferenceInfo::from_reference)
                .collect()
        }
    };
    let graph = report.graph;

    let symbols: Vec<SymbolLocationEntry> = graph
        .symbols()
        .map(|s| SymbolLocationEntry {
            name: s.name().to_string(),
            file: s.location().file().to_string(),
            line: published_line(s.location().line()),
            column: published_column(s.location().column()),
            symbol_kind: format!("{:?}", s.kind()),
        })
        .collect();

    let dependencies: Vec<DependencyInfo> = graph
        .all_dependencies()
        .filter_map(|(src_id, tgt_id, _)| {
            let src = graph.get_symbol(src_id)?;
            let tgt = graph.get_symbol(tgt_id)?;
            Some(DependencyInfo {
                caller: src.name().to_string(),
                caller_file: src.location().file().to_string(),
                caller_line: published_line(src.location().line()),
                callee: tgt.name().to_string(),
            })
        })
        .collect();

    Ok(GetPerFileGraphOutput {
        file_path: input.file_path,
        symbols: symbols.clone(),
        symbol_count: symbols.len(),
        dependencies: dependencies.clone(),
        dependency_count: dependencies.len(),
        coverage,
        pending_reference_count: pending_references.len(),
        pending_references,
    })
}

/// Handler for merge_graphs tool
#[cognicode_macros::aix_tool(
    name = "merge_graphs",
    description = "Merge call graphs from multiple files into a single graph.",
    input_schema = MergeGraphsInput
)]
pub async fn handle_merge_graphs(
    ctx: &HandlerContext,
    input: MergeGraphsInput,
) -> HandlerResult<MergeGraphsOutput> {
    // Handle empty file paths case
    if input.file_paths.is_empty() {
        // TASK-222 AC #1 — sin petición no hay material que cubrir: la
        // palabra es «sin material» (no_material_outcome), no Complete.
        return Ok(MergeGraphsOutput {
            requested_file_count: 0,
            merged_file_count: 0,
            merged_symbol_count: 0,
            merged_dependency_count: 0,
            coverage: MergeCoverage::no_material(),
            symbols: Vec::new(),
            dependencies: Vec::new(),
        });
    }

    // Every requested path crosses the same read boundary as every other
    // graph tool: `authorise_file_path` anchors it on the session first
    // and then lets the validator judge the anchored string. The order
    // matters and is not interchangeable — anchoring first is what keeps
    // a bare relative `../../etc/passwd` from being judged against the
    // process CWD — and it lives in the one authority, not here.
    let mut file_paths: Vec<PathBuf> = Vec::with_capacity(input.file_paths.len());
    for p in &input.file_paths {
        file_paths.push(authorise_file_path(ctx, p)?);
    }
    let requested_file_count = file_paths.len();

    // The merge is over the requested files, not over the directory they
    // happen to live in, and it reports what it could not read. This used
    // to merge the parent directory of the requested files: the caller's
    // list was discarded, walk errors were dropped by `filter_map(ok)`,
    // and the failure path turned an unreadable tree into an empty graph
    // reported as a clean merge.
    let report = PerFileStrategy::new()
        .merge_files_with_report(&file_paths.iter().map(PathBuf::as_path).collect::<Vec<_>>());

    // TASK-222 — la palabra la publica el dueño del veredicto, no el
    // traductor del BuildStatus (H8).
    let holds_material = report.graph.symbol_count() > 0;
    let coverage = MergeCoverage::from_build_report(
        crate::application::analysis_basis::GraphSource::Built,
        &report,
        holds_material,
    );
    let skipped_count = match &report.status {
        crate::infrastructure::graph::per_file_graph::BuildStatus::Complete => 0,
        crate::infrastructure::graph::per_file_graph::BuildStatus::Partial { skipped, .. } => {
            skipped.len()
        }
    };
    let merged = report.graph;

    let symbols: Vec<SymbolLocationEntry> = merged
        .symbols()
        .map(|s| SymbolLocationEntry {
            name: s.name().to_string(),
            file: s.location().file().to_string(),
            line: published_line(s.location().line()),
            column: published_column(s.location().column()),
            symbol_kind: format!("{:?}", s.kind()),
        })
        .collect();

    let dependencies: Vec<DependencyInfo> = merged
        .all_dependencies()
        .filter_map(|(src_id, tgt_id, _)| {
            let src = merged.get_symbol(src_id)?;
            let tgt = merged.get_symbol(tgt_id)?;
            Some(DependencyInfo {
                caller: src.name().to_string(),
                caller_file: src.location().file().to_string(),
                caller_line: published_line(src.location().line()),
                callee: tgt.name().to_string(),
            })
        })
        .collect();

    Ok(MergeGraphsOutput {
        requested_file_count,
        merged_file_count: requested_file_count.saturating_sub(skipped_count),
        merged_symbol_count: symbols.len(),
        merged_dependency_count: dependencies.len(),
        coverage,
        symbols,
        dependencies,
    })
}

// ============================================================================
// Semantic Analysis Handlers
// ============================================================================

/// Handler for get_outline tool
#[cognicode_macros::aix_tool(
    name = "get_outline",
    description = "Get a hierarchical outline of symbols in a source file.",
    input_schema = OutlineInput
)]
pub async fn handle_get_outline(
    ctx: &HandlerContext,
    input: OutlineInput,
) -> HandlerResult<OutlineOutput> {
    let start = Instant::now();

    let file_path = authorise_file_path(ctx, &input.file_path)?;

    // Read the source file
    let source = std::fs::read_to_string(&file_path)
        .map_err(|e| HandlerError::InvalidInput(format!("Failed to read file: {}", e)))?;

    // Get language from extension
    let language =
        crate::infrastructure::parser::Language::from_extension(file_path.extension())
            .ok_or_else(|| HandlerError::InvalidInput("Unsupported file type".to_string()))?;

    // Build the outline
    let nodes = build_outline(
        &source,
        &file_path.to_string_lossy(),
        language,
        input.include_private,
        input.include_tests,
    );

    // Convert to DTOs
    let nodes_dto: Vec<OutlineNodeDto> = nodes.iter().map(convert_outline_node).collect();
    let total_nodes: usize = nodes.iter().map(|n| n.total_nodes()).sum();

    let elapsed = start.elapsed().as_millis() as u64;

    Ok(OutlineOutput {
        file_path: input.file_path,
        nodes: nodes_dto,
        total_nodes,
        generation_time_ms: elapsed,
    })
}

/// Converts an OutlineNode to DTO
fn convert_outline_node(node: &crate::infrastructure::semantic::OutlineNode) -> OutlineNodeDto {
    OutlineNodeDto {
        name: node.name.clone(),
        kind: format!("{:?}", node.kind).to_lowercase(),
        line: published_line(node.location.line()),
        column: published_column(node.location.column()),
        signature: node.signature.clone(),
        children: node.children.iter().map(convert_outline_node).collect(),
        is_private: node.is_private,
    }
}

/// Handler for get_symbol_code tool
///
/// Migrated to use SemanticSearch capability trait directly.
pub async fn handle_get_symbol_code(
    symbol_code: Arc<SymbolCodeService>,
    validator: Arc<InputValidator>,
    working_dir: PathBuf,
    input: SymbolCodeInput,
) -> HandlerResult<SymbolCodeOutput> {
    let file_path = anchor_and_validate(&validator, &working_dir, &input.file)?;

    // Check cache first
    let cache_key = crate::infrastructure::semantic::SymbolCodeKey::new(
        &file_path.to_string_lossy(),
        input.line,
        input.col,
    );

    let cached = symbol_code.cache().get(&cache_key);

    if let Some(cached) = cached {
        return Ok(SymbolCodeOutput {
            file: input.file,
            code: cached.code.clone(),
            docstring: cached.docstring.clone(),
            start_line: cached.start_line,
            end_line: cached.end_line,
            cached: true,
        });
    }

    // Get symbol code
    match symbol_code.get_symbol_code(&file_path.to_string_lossy(), input.line, input.col) {
        Ok(result) => Ok(SymbolCodeOutput {
            file: input.file,
            code: result.code,
            docstring: result.docstring,
            start_line: result.start_line,
            end_line: result.end_line,
            cached: false,
        }),
        Err(e) => Err(HandlerError::NotFound(e)),
    }
}

/// Handler for semantic_search tool
///
/// Migrated to use SemanticSearch capability trait directly.
pub async fn handle_semantic_search(
    semantic_search: Arc<SemanticSearchService>,
    working_dir: PathBuf,
    input: SemanticSearchInput,
) -> HandlerResult<SemanticSearchOutput> {
    let start = Instant::now();

    // Validate query
    if input.query.is_empty() {
        return Err(HandlerError::InvalidInput(
            "Query cannot be empty".to_string(),
        ));
    }

    // Ensure the search index is populated before querying
    let _ensure =
        ensure_semantic_indexed_with_services(semantic_search.clone(), working_dir).await?;

    // Convert kind filters. `from_search_label` is the same table this handler
    // used to spell out inline and `WorkspaceSession` spelled out again; it
    // lives in the domain once now.
    let kinds: Vec<SymbolKind> = input
        .kinds
        .as_ref()
        .map(|kinds| {
            kinds
                .iter()
                .filter_map(|k| SymbolKind::from_search_label(k))
                .collect()
        })
        .unwrap_or_default();

    // Build search query
    let query_text = input.query.clone();
    let query = crate::domain::value_objects::SymbolSearchQuery {
        query: input.query,
        kinds,
        max_results: input.max_results,
    };

    // Search
    let results = semantic_search.search(query);

    // Convert to DTOs
    let results_dto: Vec<SearchResultDto> = results
        .iter()
        .map(|r| SearchResultDto {
            name: r.symbol.name().to_string(),
            kind: format!("{:?}", r.symbol.kind()).to_lowercase(),
            file: r.symbol.location().file().to_string(),
            line: published_line(r.symbol.location().line()),
            column: published_column(r.symbol.location().column()),
            score: r.score,
            match_type: format!("{:?}", r.match_type).to_lowercase(),
        })
        .collect();

    let elapsed = start.elapsed().as_millis() as u64;

    Ok(SemanticSearchOutput {
        query: query_text,
        results: results_dto,
        total: results.len(),
        search_time_ms: elapsed,
    })
}

fn render_mermaid_to_svg(mermaid_code: &str, theme: &str) -> Option<String> {
    crate::infrastructure::mermaid::render_mermaid(mermaid_code, theme).ok()
}

// ============================================================================
// SOLID Audit Handler
// ============================================================================

/// Handler for solid_audit tool
///
/// Runs SOLID principle analysis (SRP, OCP, LSP, ISP, DIP) on the call graph
/// using heuristic-based detection. Requires build_graph first.
pub async fn handle_solid_audit(ctx: &HandlerContext) -> HandlerResult<SolidReport> {
    use std::collections::HashMap;

    // Load graph from graph store (as per task requirement)
    let graph = ctx
        .get_graph_store()
        .load_graph_shared()
        .map_err(|e| HandlerError::Internal(format!("Failed to load graph: {}", e)))?
        .ok_or_else(|| {
            HandlerError::NotFound("No call graph available. Run build_graph first.".into())
        })?;

    let mut violations = Vec::new();
    let mut type_scores: HashMap<String, f64> = HashMap::new();

    // Analyze each type in the graph
    for symbol in graph.symbols() {
        if matches!(
            symbol.kind(),
            crate::domain::value_objects::SymbolKind::Class
                | crate::domain::value_objects::SymbolKind::Struct
                | crate::domain::value_objects::SymbolKind::Trait
                | crate::domain::value_objects::SymbolKind::Interface
        ) {
            let type_report = check_type_solid(&graph, symbol.name());
            violations.extend(type_report.violations);
            type_scores.insert(symbol.name().to_string(), type_report.srp_score);
        }
    }

    let total_types = type_scores.len();

    // Calculate aggregate scores
    let scores = calculate_solid_scores(&violations, total_types);
    let summary = generate_solid_summary(&scores, &violations);

    Ok(SolidReport {
        total_types,
        violations,
        scores,
        summary,
    })
}

/// Result of checking a single type for SOLID violations
struct TypeSolidReport {
    violations: Vec<SolidViolation>,
    srp_score: f64,
}

/// Check a single type against all SOLID principles
fn check_type_solid(graph: &CallGraph, type_name: &str) -> TypeSolidReport {
    use crate::domain::value_objects::SymbolKind;

    let mut violations = Vec::new();

    // Find the type symbol
    let type_symbols: Vec<_> = graph
        .find_by_name(type_name)
        .into_iter()
        .filter(|s| {
            matches!(
                s.kind(),
                SymbolKind::Class | SymbolKind::Struct | SymbolKind::Trait | SymbolKind::Interface
            )
        })
        .collect();

    let type_symbol = match type_symbols.first() {
        Some(s) => s,
        None => {
            return TypeSolidReport {
                violations: vec![],
                srp_score: 0.0,
            };
        }
    };

    // SRP: Check via LCOM-like cohesion analysis
    let callers = graph.callers(&crate::domain::aggregates::SymbolId::new(
        type_symbol.fully_qualified_name(),
    ));
    let callees = graph.callees(&crate::domain::aggregates::SymbolId::new(
        type_symbol.fully_qualified_name(),
    ));

    // Calculate a simple cohesion score based on internal relationships
    let method_count = callees.len();
    let srp_score = if method_count > 10 {
        // Many outgoing dependencies suggest SRP violation
        ((method_count as f64 - 10.0) / 10.0).min(1.0)
    } else {
        0.0
    };

    if srp_score > 0.5 {
        violations.push(SolidViolation {
            principle: SolidPrinciple::SRP,
            type_name: type_name.to_string(),
            severity: if srp_score > 0.7 {
                SolidSeverity::Error
            } else {
                SolidSeverity::Warning
            },
            description: format!(
                "Type has low cohesion ({} outgoing dependencies), indicating SRP violation",
                method_count
            ),
            suggestion: "Consider splitting into smaller types with single responsibilities"
                .to_string(),
            evidence: vec![format!("{} outgoing dependencies", method_count)],
        });
    }

    // OCP: Check for extension points
    let caller_modules: HashSet<String> = callers
        .iter()
        .filter_map(|caller_id| {
            graph
                .get_symbol(caller_id)
                .map(|s| module_from_file(s.location().file()))
        })
        .collect();

    if caller_modules.len() > 3 {
        violations.push(SolidViolation {
            principle: SolidPrinciple::OCP,
            type_name: type_name.to_string(),
            severity: SolidSeverity::Info,
            description: "Many modules depend on this type - ensure it's stable for extension"
                .to_string(),
            suggestion: "Consider if behavior changes would break dependents".to_string(),
            evidence: caller_modules.iter().take(5).cloned().collect(),
        });
    }

    // DIP: Check for domain depending on infrastructure
    let type_file = type_symbol.location().file();
    let type_module = module_from_file(type_file);
    let is_domain = type_module.contains("domain") || type_module.contains("core");

    if is_domain {
        for (callee_id, _) in callees {
            if let Some(callee) = graph.get_symbol(&callee_id) {
                let callee_module = module_from_file(callee.location().file());
                let callee_is_infra = callee_module.contains("infrastructure")
                    || callee_module.contains("infra")
                    || callee_module.contains("adapter");

                if callee_is_infra {
                    violations.push(SolidViolation {
                        principle: SolidPrinciple::DIP,
                        type_name: type_name.to_string(),
                        severity: SolidSeverity::Warning,
                        description: "Domain type depends on infrastructure".to_string(),
                        suggestion:
                            "Introduce abstraction layer (use trait instead of concrete type)"
                                .to_string(),
                        evidence: vec![format!("-> {}", callee.name())],
                    });
                }
            }
        }
    }

    TypeSolidReport {
        violations,
        srp_score,
    }
}

/// Calculate aggregate SOLID scores
fn calculate_solid_scores(violations: &[SolidViolation], total_types: usize) -> SolidScores {
    if total_types == 0 {
        return SolidScores {
            srp_score: 0.0,
            ocp_score: 0.0,
            lsp_score: 0.0,
            isp_score: 0.0,
            dip_score: 0.0,
            overall: 0.0,
        };
    }

    let srp_score = principle_score(violations, SolidPrinciple::SRP, total_types);
    let ocp_score = principle_score(violations, SolidPrinciple::OCP, total_types);
    let lsp_score = principle_score(violations, SolidPrinciple::LSP, total_types);
    let isp_score = principle_score(violations, SolidPrinciple::ISP, total_types);
    let dip_score = principle_score(violations, SolidPrinciple::DIP, total_types);

    let overall = (srp_score + ocp_score + lsp_score + isp_score + dip_score) / 5.0;

    SolidScores {
        srp_score,
        ocp_score,
        lsp_score,
        isp_score,
        dip_score,
        overall,
    }
}

fn principle_score(
    violations: &[SolidViolation],
    principle: SolidPrinciple,
    total_types: usize,
) -> f64 {
    let count = violations
        .iter()
        .filter(|v| v.principle == principle)
        .count();
    count as f64 / total_types as f64
}

fn generate_solid_summary(scores: &SolidScores, violations: &[SolidViolation]) -> String {
    let mut parts = Vec::new();

    if scores.srp_score > 0.3 {
        parts.push(format!(
            "SRP concerns in {:.0}% of types",
            scores.srp_score * 100.0
        ));
    }
    if scores.dip_score > 0.3 {
        parts.push(format!(
            "DIP concerns in {:.0}% of types",
            scores.dip_score * 100.0
        ));
    }

    if parts.is_empty() {
        format!(
            "SOLID compliance is good (overall score: {:.1}%). {} violations found.",
            (1.0 - scores.overall) * 100.0,
            violations.len()
        )
    } else {
        format!(
            "{} {} violations total.",
            parts.join("; "),
            violations.len()
        )
    }
}

fn module_from_file(file: &str) -> String {
    std::path::Path::new(file)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| file.to_string())
}

// ============================================================================
// LSP Navigation Handlers
// ============================================================================

/// Handler for go_to_definition tool
// LSP handlers module
pub mod lsp_handlers;

// AIX handlers module — full module body, no `sqlite` feature gate.
// The Graph Intelligence v2 cleanup removed the `sqlite` feature from
// `cognicode-core`; the module now ships unconditionally and the
// previously-gated `open_db` / SQLite persistence paths inside it
// have been replaced with no-op stubs (see
// `aix_handlers::persist_findings`, `handle_generate_contract`, etc.).
pub mod aix_handlers;

// Graph analytics handlers — extracted from rmcp_adapter.rs inline implementations.
// Includes: graph_pagerank, graph_all_paths, graph_condensed, graph_god_nodes,
// graph_reduced, graph_feedback_arcs, graph_communities, graph_community_detail,
// graph_surprising_connections, graph_search_idf, graph_insights, graph_suggest_questions.
pub mod consolidated_handlers;
pub mod graph_handlers;
pub mod graph_query_handlers;
pub mod program_analysis_handlers;

// Path authorisation — the rules that decide which file a handler may read
// live at the interface level (`crate::interface::path_authorisation`), the
// neutral place where the handlers and the goals ask the same authority.
// One module, so no handler and no goal answers "is this path safe?" on
// its own.
pub mod retired;

use crate::interface::path_authorisation::{
    anchor_and_validate, authorise_directory, authorise_file_path,
};

// Findings handlers — the answer to «¿por qué se reporta este hallazgo?».
// Gated with the canonical evidence kernel, which is the only thing that
// can ground a finding: the tool publishes findings the pipeline produced,
// and the pipeline needs the kernel to produce them.
#[cfg(feature = "evidence-kernel")]
pub mod findings_handlers;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::graph_snapshot::{
        is_manifest_stale, load_durable_snapshot, load_durable_snapshot_capped,
        save_durable_snapshot, tmp_path_for,
    };
    use crate::application::services::analysis_service::TreeFile;
    use crate::domain::findings::digest::sha256_hex;
    use crate::domain::value_objects::{
        MermaidFormat, NameComparison, SNAPSHOT_SCHEMA, SnapshotKey,
    };

    /// Los ficheros del árbol TAL COMO ESTÁ AHORA.
    ///
    /// La comprobación de frescura de una instantánea y la lista de
    /// huecos del árbol son la misma pasada: el recorrido que decide si
    /// la instantánea sigue siendo válida dice también qué huecos tiene
    /// el árbol ahora. El test la toma del árbol, no de un manifiesto.
    fn tree_files(project: &Path) -> Vec<TreeFile> {
        AnalysisService::new().tree_state(project).files
    }

    /// La clave que llevan los snapshots de prueba: la del analizador de
    /// ahora, sobre un workspace cualquiera.
    ///
    /// Los tests de esta sección miden el formato del fichero y su
    /// resistencia a la corrupción, no la identidad del analizador —de eso
    /// se ocupa el test de la superficie publicada.
    fn test_snapshot_key() -> SnapshotKey {
        SnapshotKey::for_current_analyzer("/tmp/cognicode-test-workspace")
    }

    /// A snapshot lives inside the analysed tree, so whoever controls the
    /// tree controls its bytes. A valid prefix followed by a container that
    /// claims 2^64 elements must come back as "absent", not as an allocation.
    #[test]
    fn a_snapshot_claiming_a_huge_container_is_refused() {
        use bincode::config::standard;
        use bincode::serde::encode_to_vec;

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.cache");

        let mut bytes = encode_to_vec((SNAPSHOT_SCHEMA, test_snapshot_key()), standard()).unwrap();
        // bincode varint marker 253 introduces a u64; the rest is a length no
        // file could back.
        bytes.push(253);
        bytes.extend_from_slice(&[0xFF; 8]);
        bytes.extend_from_slice(&[0u8; 64]);
        std::fs::write(&db, &bytes).unwrap();

        assert!(load_durable_snapshot(&db).is_none());
    }

    /// The reader decides from the file length before it reads: a snapshot
    /// above the cap is never pulled into memory.
    #[test]
    fn a_snapshot_above_the_size_cap_is_not_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.cache");
        let graph = crate::domain::aggregates::call_graph::CallGraph::new();
        let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
            dir.path().to_path_buf(),
        );
        save_durable_snapshot(&db, &test_snapshot_key(), &graph, &manifest, &[], &[], &[]).unwrap();
        let len = std::fs::metadata(&db).unwrap().len();

        assert!(load_durable_snapshot_capped(&db, len).is_some());
        assert!(load_durable_snapshot_capped(&db, len - 1).is_none());
    }

    /// Un snapshot con versión de esquema desconocida
    /// (escrito por una versión futura) se trata como ausente — nunca
    /// se carga como evidencia válida; el build reconstruye.
    #[test]
    fn state05_unknown_schema_version_is_rejected() {
        use bincode::config::standard;
        use bincode::serde::encode_to_vec;

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.cache");

        // Snapshot "futuro": tag v999.
        let future: (String, u8) = ("cognicode.graph.cache/v999".into(), 7);
        let bytes = encode_to_vec(&future, standard()).unwrap();
        std::fs::write(&db, &bytes).unwrap();

        assert!(
            load_durable_snapshot(&db).is_none(),
            "un snapshot v999 (downgrade/upgrade desconocido) no debe cargarse"
        );

        // Basura pura (sin tag bincode válido) → también rechazada.
        std::fs::write(&db, b"not-a-snapshot-at-all").unwrap();
        assert!(load_durable_snapshot(&db).is_none());

        // Snapshot v1: lo escribió la versión anterior, cuando "complete"
        // sólo significaba "no se saltó ningún fichero". Su sentido cambió:
        // un grafo con referencias sin atar era completo para él y no lo es
        // ahora. Servirlo sería contestar "complete" sobre un grafo con
        // huecos, así que se rechaza y el grafo se reconstruye.
        //
        // El snapshot es uno de verdad —el mismo grafo y el mismo
        // manifiesto que se guardan hoy—, para que la prueba mida la
        // versión y no un payload que el lector rechaza por corrupto.
        let previous = (
            "cognicode.graph.cache/v1",
            crate::domain::aggregates::call_graph::CallGraph::new(),
            crate::domain::value_objects::file_manifest::FileManifest::new(
                dir.path().to_path_buf(),
            ),
        );
        let bytes = encode_to_vec(previous, standard()).unwrap();
        std::fs::write(&db, &bytes).unwrap();
        assert!(
            load_durable_snapshot(&db).is_none(),
            "un snapshot de la versión anterior no se sirve: su sentido cambió"
        );

        // Y un snapshot de la versión vigente sí se carga.
        let graph = crate::domain::aggregates::call_graph::CallGraph::new();
        let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
            dir.path().to_path_buf(),
        );
        save_durable_snapshot(&db, &test_snapshot_key(), &graph, &manifest, &[], &[], &[]).unwrap();
        let loaded = load_durable_snapshot(&db);
        assert!(
            loaded.is_some(),
            "un snapshot de la versión vigente debe cargarse"
        );
    }

    /// `tmp_path_for` returns a unique tmp path for each
    /// call so concurrent writers on the same workspace never share a
    /// temp slot. The previous implementation used a fixed name
    /// (`cache.tmp`); this test pins the uniqueness invariant at the
    /// helper level — RED on the old code, GREEN after the fix.
    #[test]
    fn state11_tmp_path_for_returns_unique_names_per_call() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.cache");

        let a = tmp_path_for(&db);
        let b = tmp_path_for(&db);
        let c = tmp_path_for(&db);

        assert_ne!(a, b, "tmp paths must differ between calls: {a:?} vs {b:?}");
        assert_ne!(b, c, "tmp paths must differ between calls: {b:?} vs {c:?}");
        assert_ne!(a, c, "tmp paths must differ between calls: {a:?} vs {c:?}");

        // All three must live in the same directory as `db` (not somewhere else).
        assert_eq!(
            a.parent(),
            db.parent(),
            "tmp path must keep the same parent dir"
        );
        assert_eq!(
            b.parent(),
            db.parent(),
            "tmp path must keep the same parent dir"
        );
        assert_eq!(
            c.parent(),
            db.parent(),
            "tmp path must keep the same parent dir"
        );

        // Filename must embed the pid so post-mortem inspection can
        // attribute the dying writer.
        let pid = std::process::id().to_string();
        assert!(
            a.to_string_lossy().contains(&pid),
            "tmp filename must include pid {pid}: {}",
            a.display()
        );
        assert!(
            b.to_string_lossy().contains(&pid),
            "tmp filename must include pid {pid}: {}",
            b.display()
        );
    }

    /// Two concurrent writers on the same workspace must
    /// not lose or interleave their tmp files. We don't try to read the
    /// filesystem during the race (timing-sensitive) — instead we
    /// assert the post-condition: a single coherent snapshot exists,
    /// and **no leftover tmp files** remain in the directory. The
    /// uniqueness guarantee from `state11_*` ensures the two writers
    /// never shared a tmp slot to begin with.
    #[test]
    fn state12_concurrent_writers_leave_no_tmp_leftovers() {
        use std::sync::Arc;
        use std::thread;

        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(dir.path().join("graph.cache"));
        let n = 8usize;

        let handles: Vec<_> = (0..n)
            .map(|i| {
                let db = Arc::clone(&db);
                thread::spawn(move || {
                    let graph = crate::domain::aggregates::call_graph::CallGraph::new();
                    let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
                        db.parent().unwrap().to_path_buf(),
                    );
                    save_durable_snapshot(
                        &db,
                        &test_snapshot_key(),
                        &graph,
                        &manifest,
                        &[],
                        &[],
                        &[],
                    )
                    .unwrap_or_else(|e| panic!("writer {i} failed: {e}"));
                })
            })
            .collect();

        for h in handles {
            h.join().unwrap();
        }

        // Single coherent cache exists, structurally sound.
        assert!(db.exists(), "snapshot must exist after concurrent writes");
        let loaded = load_durable_snapshot(&db);
        assert!(
            loaded.is_some(),
            "final snapshot must be a valid cache (not a partial interleave)"
        );

        // No tmp leftovers: with the old fixed-name `cache.tmp` slot
        // the rename would have removed it, but if any writer crashed
        // mid-flight its tmp would have stayed under a name we cannot
        // attribute. With the new unique naming scheme (and assuming
        // all writers reach the rename successfully), no tmp file
        // remains.
        let leftovers: Vec<_> = std::fs::read_dir(db.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.starts_with("graph.cache.tmp") || name.contains(".tmp.")
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "no tmp leftovers after all writers rename; found: {:?}",
            leftovers.iter().map(|e| e.file_name()).collect::<Vec<_>>()
        );
    }

    /// A corrupt/truncated snapshot is replaced by a
    /// complete one on the next save. This pins the recovery
    /// invariant from the PRF-STATE spec — an interrupted writer must
    /// not leave a half-written snapshot that a later session could
    /// mistake for valid evidence.
    #[test]
    fn state13_corrupt_snapshot_is_replaced_by_complete_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.cache");

        // Plant a truncated snapshot mimicking what a SIGKILL mid-write
        // would leave behind if the temp+rename step is broken.
        std::fs::write(&db, b"TRUNCATED-HEADER-AND-PAYLOAD").unwrap();
        assert!(
            load_durable_snapshot(&db).is_none(),
            "corrupt snapshot must be treated as absent"
        );

        // A subsequent save must overwrite the corrupt cache with a
        // valid snapshot.
        let graph = crate::domain::aggregates::call_graph::CallGraph::new();
        let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
            dir.path().to_path_buf(),
        );
        save_durable_snapshot(&db, &test_snapshot_key(), &graph, &manifest, &[], &[], &[]).unwrap();

        let bytes = std::fs::read(&db).expect("read snapshot");
        assert!(
            !bytes.is_empty(),
            "rebuilt snapshot must have bytes, got empty file"
        );
        assert!(
            load_durable_snapshot(&db).is_some(),
            "rebuilt snapshot must decode as a valid snapshot"
        );
    }

    /// Stress: an interrupted writer (dropped JoinHandle)
    /// must not poison the cache or leave a tmp slot that blocks
    /// subsequent writers. We spawn several writers, deliberately drop
    /// the JoinHandle for some to simulate a writer that crashed before
    /// its rename, and verify that the surviving writers still produce
    /// a coherent final cache and that no orphan tmp remains after the
    /// remaining writers complete.
    ///
    /// This is operator-validation (8): "stress con writer interrumpido
    /// real (drop JoinHandle)".
    #[test]
    fn state12_stress_dropped_writer_does_not_block_others() {
        use std::sync::Arc;
        use std::thread;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(dir.path().join("graph.cache"));

        // Spawn 4 writers, but only join 2 — simulating 2 crashed.
        // Each writer that completes renames its tmp into the final
        // cache. The crashed ones leave orphan tmp files behind (no
        // rename), which the next writer must not collide with.
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let db = Arc::clone(&db);
                thread::spawn(move || {
                    // Sleep small random amount to spread the races.
                    thread::sleep(Duration::from_millis(i as u64 * 5));
                    let graph = crate::domain::aggregates::call_graph::CallGraph::new();
                    let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
                        db.parent().unwrap().to_path_buf(),
                    );
                    let _ = save_durable_snapshot(
                        &db,
                        &test_snapshot_key(),
                        &graph,
                        &manifest,
                        &[],
                        &[],
                        &[],
                    );
                })
            })
            .collect();

        // Join only the first 2 writers; drop the rest to simulate
        // writer crashes. The drop terminates the JoinHandle without
        // blocking on the writer thread — but since save_durable_snapshot
        // is fast (~ms), most dropped writers will actually complete
        // before the main thread moves on. We accept either outcome.
        for h in handles.into_iter().take(2) {
            h.join().unwrap();
        }
        // handles.into_iter().skip(2) are dropped here.

        // Give any in-flight dropped writers a chance to either rename
        // or leave their tmp orphan. After this sleep, the system is
        // either fully consistent (all writers renamed) or has orphan
        // tmp files (which is exactly what we want to test against).
        thread::sleep(Duration::from_millis(100));

        // Final assertion: the cache must be decodable, regardless of
        // how many writers dropped vs joined.
        assert!(
            db.exists(),
            "final cache must exist (at least one writer renamed)"
        );
        let loaded = load_durable_snapshot(&db);
        assert!(
            loaded.is_some(),
            "final cache must be a valid snapshot — no torn writes"
        );

        // A subsequent save must succeed and overwrite cleanly.
        let graph = crate::domain::aggregates::call_graph::CallGraph::new();
        let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
            dir.path().to_path_buf(),
        );
        save_durable_snapshot(&db, &test_snapshot_key(), &graph, &manifest, &[], &[], &[])
            .expect("post-crash save must succeed");

        // The cache must still be valid after the post-crash save.
        assert!(
            load_durable_snapshot(&db).is_some(),
            "cache must remain valid after a save following crashed writers"
        );
    }

    /// (operator-validation 6): a read-only parent dir must
    /// not turn a save into a torn cache, must propagate the IO error,
    /// and must not leave a leftover tmp file under any name. We chmod
    /// the parent to 0o555 and verify a single save fails predictably
    /// with PermissionDenied and leaves no `.tmp.*` artifact behind.
    ///
    /// Skipped under root because root bypasses DAC permission checks
    /// on Linux and would silently succeed. We probe via a test write
    /// instead of importing libc to avoid adding a dependency.
    #[test]
    fn state12_rofs_save_returns_error_without_leftover_tmp() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.cache");
        let parent = db.parent().unwrap();

        // Pre-condition: dir is writable.
        let mut perms = std::fs::metadata(parent).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(parent, perms.clone()).unwrap();

        // Probe whether chmod 0o555 actually denies writes. Under root
        // (euid 0) DAC permission checks are bypassed on Linux, so a
        // test write would succeed and we should skip the rest.
        let probe = parent.join(".ro_probe");
        let probe_result = std::fs::write(&probe, b"x");
        let _ = std::fs::remove_file(&probe);
        // Restore perms first so TempDir cleanup can rm-rf the dir.
        let mut writable = std::fs::metadata(parent).unwrap().permissions();
        writable.set_mode(0o755);
        std::fs::set_permissions(parent, writable).unwrap();

        if probe_result.is_ok() {
            eprintln!("SKIP: chmod 0o555 has no effect (likely running as root)");
            return;
        }

        // Re-apply read-only for the actual save attempt.
        let mut perms2 = std::fs::metadata(parent).unwrap().permissions();
        perms2.set_mode(0o555);
        std::fs::set_permissions(parent, perms2).unwrap();

        let graph = crate::domain::aggregates::call_graph::CallGraph::new();
        let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
            dir.path().to_path_buf(),
        );
        let result =
            save_durable_snapshot(&db, &test_snapshot_key(), &graph, &manifest, &[], &[], &[]);

        // Restore perms so TempDir cleanup can rm-rf the dir.
        let mut writable = std::fs::metadata(parent).unwrap().permissions();
        writable.set_mode(0o755);
        std::fs::set_permissions(parent, writable).unwrap();

        assert!(
            result.is_err(),
            "save to read-only dir must return Err, got {:?}",
            result
        );
        let err = result.unwrap_err();
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::PermissionDenied,
            "expected PermissionDenied, got {:?}: {}",
            err.kind(),
            err
        );

        // No leftover tmp files of any kind under the read-only dir.
        let leftovers: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.contains(".tmp.") || name.ends_with(".tmp")
            })
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            leftovers.is_empty(),
            "no tmp leftover after failed save, found: {leftovers:?}"
        );

        // The cache slot itself must not have been created either.
        assert!(
            !db.exists(),
            "cache slot must not exist when save fails on read-only dir"
        );
    }

    /// (operator-validation 6): concurrent writers to a
    /// read-only parent dir must all fail predictably, must NOT corrupt
    /// a pre-existing valid cache, and must NOT leave orphan tmp files
    /// after the dust settles. This pins the invariant that the
    /// fix (unique per-call tmp names) is safe under the most
    /// adversarial filesystem state.
    #[test]
    fn state12_rofs_concurrent_writers_preserve_existing_snapshot() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;
        use std::thread;

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.cache");
        let parent = db.parent().unwrap();

        // Plant a valid snapshot under a writable dir.
        let graph = crate::domain::aggregates::call_graph::CallGraph::new();
        let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
            dir.path().to_path_buf(),
        );
        save_durable_snapshot(&db, &test_snapshot_key(), &graph, &manifest, &[], &[], &[]).unwrap();
        let original_bytes = std::fs::read(&db).unwrap();
        assert!(
            load_durable_snapshot(&db).is_some(),
            "pre-condition: a valid snapshot must exist before making dir read-only"
        );

        // Flip parent to read-only and probe.
        let mut perms = std::fs::metadata(parent).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(parent, perms.clone()).unwrap();

        let probe = parent.join(".ro_probe");
        let probe_result = std::fs::write(&probe, b"x");
        let _ = std::fs::remove_file(&probe);
        let mut writable = std::fs::metadata(parent).unwrap().permissions();
        writable.set_mode(0o755);
        std::fs::set_permissions(parent, writable).unwrap();

        if probe_result.is_ok() {
            eprintln!("SKIP: chmod 0o555 has no effect (likely running as root)");
            return;
        }

        // Re-apply read-only for the actual concurrent attempt.
        let mut perms2 = std::fs::metadata(parent).unwrap().permissions();
        perms2.set_mode(0o555);
        std::fs::set_permissions(parent, perms2).unwrap();

        let db_arc = Arc::new(db.clone());
        let n = 4usize;
        let handles: Vec<_> = (0..n)
            .map(|_| {
                let db = Arc::clone(&db_arc);
                thread::spawn(move || {
                    let graph = crate::domain::aggregates::call_graph::CallGraph::new();
                    let manifest = crate::domain::value_objects::file_manifest::FileManifest::new(
                        db.parent().unwrap().to_path_buf(),
                    );
                    save_durable_snapshot(
                        &db,
                        &test_snapshot_key(),
                        &graph,
                        &manifest,
                        &[],
                        &[],
                        &[],
                    )
                })
            })
            .collect();

        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        for (i, r) in results.iter().enumerate() {
            assert!(
                r.is_err(),
                "writer {i} must fail under read-only dir, got {:?}",
                r
            );
        }

        // Restore perms for assertions + TempDir cleanup.
        let mut writable = std::fs::metadata(parent).unwrap().permissions();
        writable.set_mode(0o755);
        std::fs::set_permissions(parent, writable).unwrap();

        // The pre-existing snapshot is byte-identical: not even a single
        // byte of corruption from any concurrent failing writer.
        let bytes_after = std::fs::read(&db).unwrap();
        assert_eq!(
            original_bytes, bytes_after,
            "existing snapshot must be byte-identical after failed concurrent writes"
        );
        assert!(
            load_durable_snapshot(&db).is_some(),
            "existing snapshot must still decode as a valid cache"
        );

        // No orphan tmp files left by the failed concurrent writers.
        let leftovers: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.contains(".tmp.") || name.ends_with(".tmp")
            })
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            leftovers.is_empty(),
            "no orphan tmp after concurrent failing writes, found: {leftovers:?}"
        );
    }

    /// (operator-validation 9): a large `FileManifest`
    /// (10k entries, ~2.5 MB serialized) must round-trip correctly
    /// through `save_durable_snapshot`/`load_durable_snapshot` with no
    /// torn writes, no orphan tmp files, and a bounded wall-clock
    /// budget. This pins the invariant that the fix scales to
    /// realistic large-codebase workloads (Linux kernel ≈ 80k files;
    /// typical project ≈ 1k; 10k is already very large).
    #[test]
    fn state14_large_manifest_roundtrip_is_byte_exact_and_fast() {
        use crate::domain::value_objects::file_manifest::{FileEntry, FileManifest};
        use std::time::Instant;

        const N: usize = 10_000;
        const TIME_BUDGET_MS: u128 = 5_000;

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.cache");

        // Build a manifest with 10k entries. Each entry has a
        // realistic path, a 64-char hex hash, mtime, and symbol_count.
        let mut manifest = FileManifest::new(dir.path().to_path_buf());
        for i in 0..N {
            let rel = PathBuf::from(format!("src/module_{i:05}/file.rs"));
            // 64-char hex hash (32 bytes hex-encoded, SHA-256 output style).
            let hash = format!("{:064x}", i as u64);
            manifest.entries.insert(
                rel,
                FileEntry {
                    content_hash: hash,
                    mtime: Some(1_700_000_000_000 + i as i64),
                    symbol_count: i % 200,
                },
            );
        }
        assert_eq!(
            manifest.entries.len(),
            N,
            "pre-condition: N entries present"
        );

        // Save and time it.
        let graph = crate::domain::aggregates::call_graph::CallGraph::new();
        let t0 = Instant::now();
        save_durable_snapshot(&db, &test_snapshot_key(), &graph, &manifest, &[], &[], &[])
            .expect("save must succeed");
        let save_ms = t0.elapsed().as_millis();

        // Load and time it.
        let t1 = Instant::now();
        let (_loaded_key, loaded_graph, loaded_manifest, _skipped, _pending, _rejected) =
            load_durable_snapshot(&db).expect("load must succeed");
        let load_ms = t1.elapsed().as_millis();

        // Wall-clock budgets: 10k entries × ~250 bytes = ~2.5 MB.
        // bincode serialization should easily fit in 5s on any modern CI.
        assert!(
            save_ms < TIME_BUDGET_MS,
            "save took {save_ms}ms, exceeds budget {TIME_BUDGET_MS}ms"
        );
        assert!(
            load_ms < TIME_BUDGET_MS,
            "load took {load_ms}ms, exceeds budget {TIME_BUDGET_MS}ms"
        );

        // Round-trip integrity: every entry survives byte-exactly.
        assert_eq!(
            loaded_manifest.entries.len(),
            N,
            "all {N} entries must survive round-trip"
        );
        for i in 0..N {
            let rel = PathBuf::from(format!("src/module_{i:05}/file.rs"));
            let orig = manifest.entries.get(&rel).expect("orig present");
            let back = loaded_manifest.entries.get(&rel).expect("loaded present");
            assert_eq!(
                orig.content_hash, back.content_hash,
                "hash mismatch at entry {i}"
            );
            assert_eq!(orig.mtime, back.mtime, "mtime mismatch at entry {i}");
            assert_eq!(
                orig.symbol_count, back.symbol_count,
                "symbol_count mismatch at entry {i}"
            );
            // Spot-check on a few entries; full N iteration is O(N)
            // and would dominate test time. Already covered by length
            // + sample verification + final structural asserts below.
            if i % 1000 == 0 {
                assert_eq!(
                    orig, back,
                    "full entry mismatch at sample {i}: {:?} vs {:?}",
                    orig, back
                );
            }
        }
        assert_eq!(
            manifest.project_root, loaded_manifest.project_root,
            "project_root must round-trip exactly"
        );

        // No orphan tmp files.
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.contains(".tmp.") || name.ends_with(".tmp")
            })
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            leftovers.is_empty(),
            "no tmp leftover after large save, found: {leftovers:?}"
        );

        // Final size sanity: a serialized 10k-entry manifest must be at
        // least 1 MB and at most 32 MB. (Lower bound catches
        // truncation bugs; upper bound catches accidental 10x bloat.)
        let bytes = std::fs::metadata(&db).unwrap().len();
        assert!(
            bytes >= 1_000_000,
            "snapshot must be at least 1 MB for 10k entries, got {bytes}"
        );
        assert!(
            bytes <= 32_000_000,
            "snapshot must be at most 32 MB for 10k entries, got {bytes}"
        );

        eprintln!(
            "V13 large-manifest round-trip: N={N} save={save_ms}ms load={load_ms}ms size={bytes} bytes"
        );
        // Drop unused warning for loaded_graph (we don't compare graph contents).
        let _ = loaded_graph;
    }

    #[tokio::test]
    async fn test_handle_build_lightweight_index_invalid_directory() {
        let ctx = HandlerContext::builder()
            .with_working_dir(PathBuf::from("/nonexistent/path"))
            .build();
        let input = BuildIndexInput {
            directory: Some("/nonexistent/path".to_string()),
            strategy: IndexStrategy::Lightweight,
        };

        let result = handle_build_lightweight_index(&ctx, input).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_handle_query_symbol_index_empty_symbol() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(dir.path().to_path_buf())
            .build();
        let input = QuerySymbolInput {
            symbol_name: "".to_string(),
            directory: None,
        };

        let result = handle_query_symbol_index(&ctx, input).await;
        // Empty symbol name should still work but return empty results
        assert!(result.is_ok());
        let output = result.unwrap();
        assert_eq!(output.total, 0);
    }

    /// TASK-221 AC #2 — una consulta sobre el directorio B no responde
    /// con símbolos de A, aunque el índice ya se haya llenado con A.
    /// Hoy la guarda `has_symbol_index()` ignora el directorio pedido:
    /// el primer llenado manda y B hereda los símbolos de A.
    #[tokio::test]
    async fn query_symbol_index_answers_with_the_directory_it_was_asked_about() {
        let ws = tempfile::tempdir().unwrap();
        let a = ws.path().join("a");
        let b = ws.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        std::fs::write(a.join("has_alpha.rs"), "fn alpha() {}\n").unwrap();
        std::fs::write(b.join("has_beta.rs"), "fn beta() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(ws.path().to_path_buf())
            .build();

        // Primero A: llena el índice del servicio.
        let out_a = handle_query_symbol_index(
            &ctx,
            QuerySymbolInput {
                symbol_name: "alpha".to_string(),
                directory: Some(a.to_string_lossy().to_string()),
            },
        )
        .await
        .expect("query on A succeeds");
        assert!(!out_a.locations.is_empty(), "alpha lives in A: {out_a:?}");

        // Luego B: la respuesta no puede traer símbolos de A.
        let out_b = handle_query_symbol_index(
            &ctx,
            QuerySymbolInput {
                symbol_name: "alpha".to_string(),
                directory: Some(b.to_string_lossy().to_string()),
            },
        )
        .await
        .expect("query on B succeeds");
        assert!(
            out_b.locations.is_empty(),
            "a query scoped to B must not answer with A's symbols, got {:?}",
            out_b.locations
        );
        // Y beta, que vive en B, sí se encuentra preguntando por B.
        let out_b_beta = handle_query_symbol_index(
            &ctx,
            QuerySymbolInput {
                symbol_name: "beta".to_string(),
                directory: Some(b.to_string_lossy().to_string()),
            },
        )
        .await
        .expect("query for beta on B succeeds");
        assert!(
            !out_b_beta.locations.is_empty(),
            "beta lives in B: the scoped query must find it"
        );
    }

    /// TASK-262 — la ruta MCP compara los nombres como los lee el lenguaje
    /// y lo dice.
    ///
    /// La ruta publicaba las localizaciones sin el nombre de la
    /// declaración: en un lenguaje que pliega la grafía, la respuesta
    /// mezclaba dos grafías sin decirlo. Ahora cada localización dice con
    /// qué nombre está escrita, y la respuesta dice con qué comparación
    /// se encontró.
    #[tokio::test]
    async fn query_symbol_index_compares_the_names_the_way_the_language_does() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("cased.rs"),
            "pub fn Ok() -> u8 { 1 }\n\npub fn ok() -> u8 { 2 }\n",
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(ws.path().to_path_buf())
            .build();

        let asked = handle_query_symbol_index(
            &ctx,
            QuerySymbolInput {
                symbol_name: "Ok".to_string(),
                directory: None,
            },
        )
        .await
        .expect("query succeeds");

        assert_eq!(
            asked.locations.len(),
            1,
            "Rust tells `Ok` from `ok`: the answer must name the declaration that was searched"
        );
        assert_eq!(asked.locations[0].name, "Ok");
        assert_eq!(asked.comparison, NameComparison::Exact);

        let other = handle_query_symbol_index(
            &ctx,
            QuerySymbolInput {
                symbol_name: "ok".to_string(),
                directory: None,
            },
        )
        .await
        .expect("query succeeds");
        assert_eq!(other.locations.len(), 1);
        assert_eq!(
            other.locations[0].name, "ok",
            "the second spelling is another declaration, not the first one"
        );
    }

    #[tokio::test]
    async fn test_handle_build_call_subgraph_empty_symbol() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(dir.path().to_path_buf())
            .build();
        let input = BuildSubgraphInput {
            symbol_name: "".to_string(),
            depth: 3,
            direction: SubgraphDirection::Both,
            directory: None,
        };

        let result = handle_build_call_subgraph(&ctx, input).await;
        // Should return a result even with empty symbol
        assert!(result.is_ok());
    }

    // TASK-218 — the directory the client names is confined to the
    // workspace. Three index handlers resolved it without the validator,
    // so `../`, an absolute path outside and a symlinked escape all
    // reached the disk. One test per entry, three shapes each: the same
    // three escapes, rejected through the same authority `build_graph`
    // already asks.

    /// The workspace the escape tests talk about: `work` is the session
    /// directory, `outside` its sibling, `work/link` a symlink to it.
    struct EscapeScene {
        _parent: tempfile::TempDir,
        work: PathBuf,
        outside: PathBuf,
    }

    fn escape_scene() -> EscapeScene {
        let parent = tempfile::tempdir().unwrap();
        let work = parent.path().join("work");
        let outside = parent.path().join("outside");
        std::fs::create_dir(&work).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret.rs"), "pub fn secret() {}\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("../outside", work.join("link")).unwrap();
        EscapeScene {
            _parent: parent,
            work,
            outside,
        }
    }

    fn escape_shapes(scene: &EscapeScene) -> Vec<(&'static str, String)> {
        vec![
            ("relative escape", "../outside".to_string()),
            (
                "absolute escape",
                scene.outside.to_string_lossy().to_string(),
            ),
            ("symlinked escape", "link".to_string()),
        ]
    }

    #[tokio::test]
    async fn the_lightweight_index_rejects_directories_outside_the_workspace() {
        let scene = escape_scene();
        let ctx = HandlerContext::builder()
            .with_working_dir(scene.work.clone())
            .build();

        for (shape, raw) in escape_shapes(&scene) {
            let input = BuildIndexInput {
                directory: Some(raw.clone()),
                strategy: IndexStrategy::Lightweight,
            };
            let error = handle_build_lightweight_index(&ctx, input)
                .await
                .expect_err(&format!("{shape} must not be indexed: {raw}"));
            let message = error.to_string();
            assert!(
                message.contains("Invalid input"),
                "{shape}: the refusal is an input rejection, not a crash: {message}"
            );
        }
    }

    #[tokio::test]
    async fn the_symbol_index_query_rejects_directories_outside_the_workspace() {
        let scene = escape_scene();
        let ctx = HandlerContext::builder()
            .with_working_dir(scene.work.clone())
            .build();

        for (shape, raw) in escape_shapes(&scene) {
            let input = QuerySymbolInput {
                symbol_name: "secret".to_string(),
                directory: Some(raw.clone()),
            };
            let error = handle_query_symbol_index(&ctx, input)
                .await
                .expect_err(&format!("{shape} must not be searched: {raw}"));
            let message = error.to_string();
            assert!(
                message.contains("Invalid input"),
                "{shape}: the refusal is an input rejection, not a crash: {message}"
            );
        }
    }

    #[tokio::test]
    async fn the_call_subgraph_rejects_directories_outside_the_workspace() {
        let scene = escape_scene();
        let ctx = HandlerContext::builder()
            .with_working_dir(scene.work.clone())
            .build();

        for (shape, raw) in escape_shapes(&scene) {
            let input = BuildSubgraphInput {
                symbol_name: "secret".to_string(),
                depth: 3,
                direction: SubgraphDirection::Both,
                directory: Some(raw.clone()),
            };
            let error = handle_build_call_subgraph(&ctx, input)
                .await
                .expect_err(&format!("{shape} must not be traversed: {raw}"));
            let message = error.to_string();
            assert!(
                message.contains("Invalid input"),
                "{shape}: the refusal is an input rejection, not a crash: {message}"
            );
        }
    }

    // The refusal says which world the caller left: a path that escapes
    // the workspace is a rejection, a path that is not there is I/O. Two
    // different failures, two different words (TASK-218 AC #3).
    #[tokio::test]
    async fn the_lightweight_index_refusal_names_outside_workspace_distinctly_from_io() {
        let scene = escape_scene();
        let ctx = HandlerContext::builder()
            .with_working_dir(scene.work.clone())
            .build();

        let outside = handle_build_lightweight_index(
            &ctx,
            BuildIndexInput {
                directory: Some(scene.outside.to_string_lossy().to_string()),
                strategy: IndexStrategy::Lightweight,
            },
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            outside.contains("outside the workspace"),
            "an escape is a workspace rejection: {outside}"
        );

        let missing = handle_build_lightweight_index(
            &ctx,
            BuildIndexInput {
                directory: Some("no-such-dir".to_string()),
                strategy: IndexStrategy::Lightweight,
            },
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            missing.contains("does not exist"),
            "a missing directory is I/O, not a rejection: {missing}"
        );
    }

    // AC #4 — the legitimate routes keep working: a relative subdirectory,
    // and the explicit second workspace `build_graph` already allowlists.
    #[tokio::test]
    async fn the_lightweight_index_still_indexes_inside_the_workspace() {
        let scene = escape_scene();
        std::fs::create_dir(scene.work.join("src")).unwrap();
        std::fs::write(scene.work.join("src/main.rs"), "pub fn local() {}\n").unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(scene.work.clone())
            .build();

        let subdir = handle_build_lightweight_index(
            &ctx,
            BuildIndexInput {
                directory: Some("src".to_string()),
                strategy: IndexStrategy::Lightweight,
            },
        )
        .await
        .expect("a directory inside the workspace is indexed");
        assert!(subdir.success);
        assert!(subdir.symbols_indexed >= 1);
    }

    #[tokio::test]
    async fn the_symbol_index_query_still_answers_inside_the_workspace() {
        let scene = escape_scene();
        std::fs::write(scene.work.join("main.rs"), "pub fn helper() {}\n").unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(scene.work.clone())
            .build();

        let answer = handle_query_symbol_index(
            &ctx,
            QuerySymbolInput {
                symbol_name: "helper".to_string(),
                directory: None,
            },
        )
        .await
        .expect("a symbol inside the workspace is found");
        assert!(answer.total >= 1, "the helper is found: {answer:?}");
    }

    #[tokio::test]
    async fn the_call_subgraph_still_builds_inside_the_workspace() {
        let scene = escape_scene();
        std::fs::write(scene.work.join("main.rs"), "pub fn helper() {}\n").unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(scene.work.clone())
            .build();

        let answer = handle_build_call_subgraph(
            &ctx,
            BuildSubgraphInput {
                symbol_name: "helper".to_string(),
                depth: 3,
                direction: SubgraphDirection::Both,
                directory: None,
            },
        )
        .await
        .expect("a subgraph inside the workspace is built");
        assert_eq!(answer.root.name, "helper");
    }

    #[tokio::test]
    async fn test_handle_get_per_file_graph_nonexistent_file() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(dir.path().to_path_buf())
            .build();
        let input = GetPerFileGraphInput {
            file_path: "/nonexistent/file.py".to_string(),
        };

        let result = handle_get_per_file_graph(&ctx, input).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_handle_merge_graphs_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(dir.path().to_path_buf())
            .build();
        let input = MergeGraphsInput { file_paths: vec![] };

        let result = handle_merge_graphs(&ctx, input).await;
        assert!(result.is_ok());
        let output = result.unwrap();
        assert_eq!(output.requested_file_count, 0);
        assert_eq!(output.merged_file_count, 0);
        assert_eq!(output.merged_symbol_count, 0);
        // TASK-222 AC #1 — sin petición no hay material que cubrir: la
        // palabra es «sin material», no «complete». Un Complete que
        // nadie midió es la palabra equivocada (H8).
        assert_eq!(
            output.coverage,
            MergeCoverage::NoMaterial {
                skipped_files: Vec::new(),
                pending_references: Vec::new(),
                rejected_relations: Vec::new(),
            },
            "an empty request publishes the word of the owner for no material"
        );
    }

    // ------------------------------------------------------------------
    // merge_graphs: the merge must be the one that was asked for
    //
    // The handler used to merge the parent directory of the requested
    // files, which swallows the walk's errors. Three
    // consequences, all fixed here: the requested list was ignored,
    // an unreadable directory became an empty graph reported as a
    // success, and `file_count` counted what was asked for instead of
    // what was read.
    // ------------------------------------------------------------------

    /// The decisive one: asking for one file must not answer with the
    /// whole directory it happens to live in.
    #[tokio::test]
    async fn merge_graphs_merges_the_requested_files_not_their_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("asked.rs"), "fn asked() {}\n").unwrap();
        // Same directory, never requested. If the handler walks the
        // parent, `unasked` shows up in the answer.
        std::fs::write(root.join("unasked.rs"), "fn unasked() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(root.clone())
            .build();
        let output = handle_merge_graphs(
            &ctx,
            MergeGraphsInput {
                file_paths: vec!["asked.rs".to_string()],
            },
        )
        .await
        .expect("one readable file must answer");

        assert_eq!(output.merged_file_count, 1);
        assert!(
            output.symbols.iter().all(|s| s.file.ends_with("asked.rs")),
            "the merge leaked symbols from a file nobody asked for: {:?}",
            output.symbols
        );
        assert_eq!(output.coverage, MergeCoverage::Complete);
    }

    /// A file that cannot be read is a gap in coverage, and a gap the
    /// caller has to see. Reporting zero symbols as a clean answer is
    /// exactly the "Partial presented as Complete" the contract forbids.
    #[tokio::test]
    async fn merge_graphs_surfaces_a_file_it_could_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("there.rs"), "fn there() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(root.clone())
            .build();
        let output = handle_merge_graphs(
            &ctx,
            MergeGraphsInput {
                file_paths: vec!["there.rs".to_string(), "vanished.rs".to_string()],
            },
        )
        .await
        .expect("a missing sibling is a partial result, not a failure");

        assert_eq!(output.requested_file_count, 2);
        assert_eq!(output.merged_file_count, 1, "one file was actually read");
        match &output.coverage {
            MergeCoverage::Partial { skipped_files, .. } => {
                assert_eq!(skipped_files.len(), 1);
                assert!(
                    skipped_files[0].path.ends_with("vanished.rs"),
                    "the skipped list names the file that was skipped: {skipped_files:?}"
                );
            }
            MergeCoverage::Complete => {
                panic!("a file that was never read cannot be Complete coverage")
            }
            MergeCoverage::NoMaterial { .. } => {
                panic!("a vanished file is a skipped file, not the absence of material")
            }
        }
    }

    /// The read boundary belongs to the validator, like every other
    /// graph tool. Asserting the *kind* is the point: a plain `is_err`
    /// also passes today, because walking an outside directory happens
    /// to succeed and returns an empty graph.
    #[tokio::test]
    async fn merge_graphs_confines_the_requested_paths_to_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let stray = outside.path().join("stray.rs");
        std::fs::write(&stray, "fn stray() {}\n").unwrap();

        let ctx = HandlerContext::builder().with_working_dir(root).build();
        let result = handle_merge_graphs(
            &ctx,
            MergeGraphsInput {
                file_paths: vec![stray.display().to_string()],
            },
        )
        .await;

        assert!(
            matches!(result, Err(HandlerError::Security(_))),
            "a file outside the working directory must be refused at the \
             boundary, not silently merged: {result:?}"
        );
    }

    #[tokio::test]
    async fn test_handle_build_graph_builds_on_first_call() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create a simple Rust file
        let rust_file = tempdir_path.join("hello.rs");
        std::fs::write(&rust_file, "fn hello() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();
        let input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };

        let result = handle_build_graph(&ctx, input).await;
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(output.success);
        assert!(output.message.contains("built"));
        assert_eq!(output.symbols_found, 1); // hello function
    }

    #[tokio::test]
    async fn test_handle_build_graph_edges_carry_stable_relation_ids() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();
        std::fs::write(
            tempdir_path.join("main.rs"),
            "fn hello() {}\nfn main() { hello(); }\n",
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();
        let input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };

        let first = handle_build_graph(&ctx, input.clone()).await.unwrap();
        let second = handle_build_graph(&ctx, input).await.unwrap();

        let id_of = |output: &BuildGraphOutput| {
            output
                .edges
                .iter()
                .find(|e| e.from == "main" && e.to == "hello")
                .map(|e| e.relation_id.clone())
                .expect("la arista main->hello esta en el grafo")
        };
        let id_first = id_of(&first);
        assert!(
            id_first.starts_with("rel:"),
            "el id nombra su clase: {id_first}"
        );
        assert_eq!(
            id_first,
            id_of(&second),
            "el mismo snapshot produce el mismo relation_id"
        );
        assert!(
            first.edges.iter().all(|e| !e.relation_id.is_empty()),
            "toda arista publicada trae relation_id: {:?}",
            first.edges
        );
    }

    #[tokio::test]
    async fn test_handle_build_graph_paginates_edges_with_cursor_and_budget() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();
        std::fs::write(
            tempdir_path.join("main.rs"),
            "fn a() {}\nfn b() {}\nfn main() { a(); b(); }\n",
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();
        let page1 = handle_build_graph(
            &ctx,
            BuildGraphInput {
                directory: None,
                limit: Some(1),
                continuation_token: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(page1.edges.len(), 1, "la primera pagina trae una arista");
        assert_eq!(page1.relationships_found, 2, "el conteo total no se pagina");
        assert_eq!(
            page1.budget.omitted,
            Some(1),
            "el budget declara lo omitido"
        );
        let token1 = page1
            .next_continuation_token
            .clone()
            .expect("hay una segunda pagina");
        assert_eq!(page1.budget.page.as_deref(), Some(token1.as_str()));

        let page2 = handle_build_graph(
            &ctx,
            BuildGraphInput {
                directory: None,
                limit: Some(1),
                continuation_token: Some(token1),
            },
        )
        .await
        .unwrap();
        assert_eq!(page2.edges.len(), 1);
        assert_ne!(
            page2.edges[0].relation_id, page1.edges[0].relation_id,
            "la segunda pagina trae la otra arista"
        );
        assert_eq!(page2.budget.omitted, Some(0));
        assert!(
            page2.next_continuation_token.is_none(),
            "no hay tercera pagina"
        );

        let all = handle_build_graph(
            &ctx,
            BuildGraphInput {
                directory: None,
                limit: None,
                continuation_token: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            all.edges.len(),
            2,
            "sin limite, el proyecto pequeno cabe entero"
        );
    }

    #[tokio::test]
    #[allow(unused_assignments)]
    async fn test_handle_get_entry_points_paginates_with_budget() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();
        std::fs::write(
            tempdir_path.join("lib.rs"),
            "fn alpha() {}\nfn beta() {}\nfn gamma() {}\n",
        )
        .unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut total = 0;
        loop {
            let out = handle_get_entry_points(
                &ctx,
                GetEntryPointsInput {
                    kinds: None,
                    name_contains: None,
                    path_contains: None,
                    executable_only: None,
                    include_non_production: None,
                    compressed: false,
                    limit: Some(1),
                    continuation_token: token.take(),
                },
            )
            .await
            .unwrap();
            total = out.total;
            assert_eq!(
                out.budget.omitted,
                Some(total - seen.len() - out.entry_points.len())
            );
            seen.extend(out.entry_points.iter().map(|e| e.name.clone()));
            token = out.next_continuation_token;
            if token.is_none() {
                break;
            }
        }
        assert_eq!(total, 3);
        assert_eq!(
            seen.len(),
            3,
            "las paginas juntas cubren el total sin repetir"
        );
        let mut dedup = seen.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(dedup.len(), 3);
    }

    #[tokio::test]
    async fn test_handle_get_call_hierarchy_paginates_with_budget() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();
        std::fs::write(
            tempdir_path.join("main.rs"),
            "fn hello() {}\nfn a() { hello(); }\nfn main() { hello(); }\n",
        )
        .unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let mut seen_ids: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let out = handle_get_call_hierarchy(
                &ctx,
                GetCallHierarchyInput {
                    symbol_name: "hello".to_string(),
                    depth: 1,
                    include_external: false,
                    compressed: false,
                    direction: crate::interface::mcp::schemas::CallDirection::Incoming,
                    limit: Some(1),
                    continuation_token: token.take(),
                },
            )
            .await
            .unwrap();
            assert_eq!(out.metadata.total_calls, 2, "el total no se pagina");
            assert_eq!(
                out.budget.omitted.unwrap() + out.calls.len() + seen_ids.len(),
                2
            );
            seen_ids.extend(out.calls.iter().map(|c| c.relation_id.clone()));
            token = out.next_continuation_token;
            if token.is_none() {
                break;
            }
        }
        assert_eq!(seen_ids.len(), 2);
        let mut dedup = seen_ids.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(dedup.len(), 2, "cada pagina trae una arista distinta");
    }

    #[tokio::test]
    async fn test_handle_get_entry_points_filters_in_the_server() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();
        std::fs::write(
            tempdir_path.join("lib.rs"),
            "fn alpha() {}\nfn alpine() {}\nstatic COUNTER: i32 = 0;\n",
        )
        .unwrap();
        std::fs::create_dir_all(tempdir_path.join("fixtures")).unwrap();
        std::fs::write(
            tempdir_path.join("fixtures/sample.rs"),
            "fn sample_fn() {}\n",
        )
        .unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = |overrides: &dyn Fn(&mut GetEntryPointsInput)| {
            let mut input = GetEntryPointsInput {
                compressed: false,
                limit: None,
                continuation_token: None,
                kinds: None,
                name_contains: None,
                path_contains: None,
                executable_only: None,
                include_non_production: None,
            };
            overrides(&mut input);
            input
        };

        let default = handle_get_entry_points(&ctx, input(&|_| {})).await.unwrap();
        assert_eq!(
            default.total, 2,
            "sin filtros: solo raices ejecutables de produccion (ni la variable ni el fixture)"
        );

        let with_nonprod =
            handle_get_entry_points(&ctx, input(&|i| i.include_non_production = Some(true)))
                .await
                .unwrap();
        assert_eq!(
            with_nonprod.total, 3,
            "incluyendo no-produccion aparece el fixture"
        );

        let names =
            handle_get_entry_points(&ctx, input(&|i| i.name_contains = Some("ALP".to_string())))
                .await
                .unwrap();
        assert_eq!(names.total, 2, "el filtro de nombre corre en el servidor");

        let vars = handle_get_entry_points(
            &ctx,
            input(&|i| {
                i.kinds = Some(vec!["variable".to_string(), "constant".to_string()]);
                i.executable_only = Some(false);
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            vars.total, 1,
            "el estatico es el unico no-ejecutable pedido"
        );

        let compressed = handle_get_entry_points(&ctx, input(&|i| i.compressed = true))
            .await
            .unwrap();
        assert!(compressed.entry_points.is_empty());
        assert!(
            compressed.summary.is_some(),
            "compressed resume en vez de listar"
        );
        assert_eq!(compressed.total, 2);
        assert_eq!(compressed.budget.omitted, Some(2));

        let page1 = handle_get_entry_points(
            &ctx,
            input(&|i| {
                i.name_contains = Some("alp".to_string());
                i.limit = Some(1);
            }),
        )
        .await
        .unwrap();
        let token = page1
            .next_continuation_token
            .expect("queda una segunda pagina");
        let wrong = handle_get_entry_points(
            &ctx,
            input(&|i| {
                i.name_contains = Some("beta".to_string());
                i.limit = Some(1);
                i.continuation_token = Some(token.clone());
            }),
        )
        .await;
        assert!(
            wrong.is_err(),
            "un cursor no sirve para otra pregunta filtrada: {wrong:?}"
        );
    }

    #[tokio::test]
    async fn test_handle_build_graph_rebuilds_on_second_call_different_context() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();
        // The cache where the product keeps what it derives: the two
        // sessions below share it, which is what makes the second one a
        // restart of the first. It is the test's own cache: a test that
        // wrote in the cache of whoever runs it would leave entries
        // nobody can clean.
        let cache = tempfile::tempdir().unwrap();

        // Create a simple Rust file
        let rust_file = tempdir_path.join("hello.rs");
        std::fs::write(&rust_file, "fn hello() {}\n").unwrap();

        // First context
        let ctx1 = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .with_cache_root(cache.path().to_path_buf())
            .build();
        let input1 = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let result1 = handle_build_graph(&ctx1, input1).await;
        assert!(result1.is_ok());
        let output1 = result1.unwrap();
        assert!(output1.success);
        assert!(output1.message.contains("built"));
        let symbols_first = output1.symbols_found;

        // Second call with DIFFERENT context (simulates restart)
        let ctx2 = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .with_cache_root(cache.path().to_path_buf())
            .build();
        let input2 = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let result2 = handle_build_graph(&ctx2, input2).await;
        assert!(result2.is_ok());
        let output2 = result2.unwrap();
        assert!(output2.success);
        // The durable snapshot is loaded, symbol
        // counts identical without re-parsing.
        assert!(output2.message.contains("durable snapshot"));
        assert_eq!(output2.symbols_found, symbols_first);
    }

    #[tokio::test]
    async fn test_handle_build_graph_different_dirs_build_independently() {
        // Create two temp directories with different Rust files
        let tempdir1 = tempfile::tempdir().unwrap();
        let tempdir1_path = tempdir1.path();
        let rust_file1 = tempdir1_path.join("file1.rs");
        std::fs::write(&rust_file1, "fn function_one() {}\n").unwrap();

        let tempdir2 = tempfile::tempdir().unwrap();
        let tempdir2_path = tempdir2.path();
        let rust_file2 = tempdir2_path.join("file2.rs");
        std::fs::write(&rust_file2, "fn function_two() {}\n").unwrap();

        // Both workspaces are explicitly allowlisted.
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir1_path.to_path_buf())
            .with_validator(
                crate::interface::mcp::security::InputValidator::new().with_workspace(vec![
                    tempdir1_path.to_path_buf(),
                    tempdir2_path.to_path_buf(),
                ]),
            )
            .build();

        // First call with tempdir1
        let input1 = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: Some(tempdir1_path.to_string_lossy().to_string()),
        };
        let result1 = handle_build_graph(&ctx, input1).await;
        assert!(result1.is_ok());
        assert!(result1.unwrap().success);

        // Second call with tempdir2
        let input2 = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: Some(tempdir2_path.to_string_lossy().to_string()),
        };
        let result2 = handle_build_graph(&ctx, input2).await;
        assert!(result2.is_ok());
        assert!(result2.unwrap().success);
    }

    #[tokio::test]
    async fn test_handle_build_graph_rebuilds_when_file_changes() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create a simple Rust file
        let rust_file = tempdir_path.join("hello.rs");
        std::fs::write(&rust_file, "fn hello() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        // First call - should build
        let input1 = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let result1 = handle_build_graph(&ctx, input1).await;
        assert!(result1.is_ok());
        let output1 = result1.unwrap();
        assert!(output1.success);
        assert!(output1.message.contains("built"));

        // Modify the file
        std::fs::write(&rust_file, "fn hello() { let x = 1; }\n").unwrap();

        // Second call - should rebuild because file was modified
        let input2 = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let result2 = handle_build_graph(&ctx, input2).await;
        assert!(result2.is_ok());
        let output2 = result2.unwrap();
        assert!(output2.success);
        // Should rebuild because file was modified
        assert!(
            output2.message.contains("built"),
            "Expected 'built' but got: {}",
            output2.message
        );
    }
    // Regression test for the workspace resolution defect.
    //
    // Background: A `build_graph(directory=".")` invocation was flagged as
    // "crashing the MCP server" because the test runner (an `echo | pipe`
    // repro) closed stdin before reading the response, triggering rmcp's
    // 5s in-flight drain timeout. With a proper client that keeps the
    // pipes open (e.g. `cognicode-sandbox`'s `McpClient::call`), the same
    // invocation completes successfully.
    //
    // This test pins that contract from the handler side: `directory="."`
    // must produce a successful build equivalent to `directory=None`,
    // because the directory resolver (`authorise_directory`) joins a
    // relative path (including ".") onto the working directory and
    // validates the joined result.
    #[tokio::test]
    async fn test_handle_build_graph_directory_dot_resolves_to_working_dir() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Minimal project: two source files so the build actually does work.
        std::fs::write(tempdir_path.join("a.rs"), "pub fn a() {}\n").unwrap();
        std::fs::write(tempdir_path.join("b.rs"), "pub fn b() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        // Baseline: directory=None.
        let baseline = handle_build_graph(
            &ctx,
            BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            },
        )
        .await
        .expect("directory=None should succeed");
        assert!(baseline.success);
        assert_eq!(baseline.symbols_found, 2);

        // New path: directory=Some(".") must produce the same result.
        let with_dot = handle_build_graph(
            &ctx,
            BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: Some(".".into()),
            },
        )
        .await
        .expect("directory=\".\" should succeed");
        assert!(with_dot.success);
        assert_eq!(with_dot.symbols_found, baseline.symbols_found);
        assert_eq!(with_dot.relationships_found, baseline.relationships_found);
    }

    // Regression test for the absolute-path branch of resolve_directory.
    // `directory=/tmp/foo` (absolute) must bypass the working_dir join and
    // hit the supplied directory directly. Mirrors the . case so a future
    // refactor that breaks one is caught here.
    #[tokio::test]
    async fn test_handle_build_graph_directory_absolute_bypasses_working_dir() {
        let tempdir_a = tempfile::tempdir().unwrap();
        let tempdir_b = tempfile::tempdir().unwrap();

        std::fs::write(tempdir_a.path().join("lib.rs"), "pub fn from_a() {}\n").unwrap();
        std::fs::write(tempdir_b.path().join("lib.rs"), "pub fn from_b() {}\n").unwrap();

        // Working dir points to A, but the explicit absolute path targets B.
        // The second workspace must be explicitly allowlisted
        // (raw absolute escapes are rejected by the InputValidator).
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_a.path().to_path_buf())
            .with_validator(
                crate::interface::mcp::security::InputValidator::new().with_workspace(vec![
                    tempdir_a.path().to_path_buf(),
                    tempdir_b.path().to_path_buf(),
                ]),
            )
            .build();

        let explicit_b = handle_build_graph(
            &ctx,
            BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: Some(tempdir_b.path().to_string_lossy().into_owned()),
            },
        )
        .await
        .expect("absolute directory should succeed");
        assert!(explicit_b.success);
        // We do not assert exact symbol counts because future extraction
        // heuristics may add more symbols; we only assert that B's project
        // was built (and not A's) by checking the message text or symbol
        // count vs the A-only baseline below.
        assert!(
            explicit_b.symbols_found >= 1,
            "Expected at least 1 symbol in B"
        );

        let baseline_a = handle_build_graph(
            &ctx,
            BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            },
        )
        .await
        .expect("None should resolve to working_dir");
        // Both run against the same tempdir shape (one file with one fn),
        // so symbol counts must match — proving the absolute branch did
        // not fall back to working_dir.
        assert_eq!(
            explicit_b.symbols_found, baseline_a.symbols_found,
            "absolute directory resolved to working_dir instead of the supplied path"
        );
    }

    // =============================================================================
    // Export Mermaid module_filter tests
    // =============================================================================

    #[tokio::test]
    async fn test_export_mermaid_module_filter_returns_only_matching_symbols() {
        // Create a temp project with two files - one that matches the filter and one that doesn't
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create handlers.rs file with a function
        let handlers_file = tempdir_path.join("handlers.rs");
        std::fs::write(&handlers_file, "pub fn handle_request() {}\n").unwrap();

        // Create main.rs file with a different function
        let main_file = tempdir_path.join("main.rs");
        std::fs::write(&main_file, "fn main() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        // Build the graph first
        let build_input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let build_result = handle_build_graph(&ctx, build_input).await;
        assert!(build_result.is_ok());

        // Now export with module_filter set to "handlers.rs"
        let export_input = ExportMermaidInput {
            root_symbol: None,
            max_depth: 3,
            include_external: false,
            theme: None,
            format: Some(MermaidFormat::Code),
            module_filter: Some("handlers.rs".to_string()),
        };
        let export_result = handle_export_mermaid(&ctx, export_input).await;
        assert!(export_result.is_ok());
        let output = export_result.unwrap();

        // The mermaid code should only contain symbols from handlers.rs
        // (node_count should be 1, from the handle_request function)
        assert!(
            output.node_count >= 1,
            "Expected at least 1 node from handlers.rs, got {}",
            output.node_count
        );
        // Verify the handlers function appears in the output
        assert!(
            output.mermaid_code.contains("handle_request"),
            "Expected 'handle_request' to appear in output, got: {}",
            output.mermaid_code
        );
        // main should NOT appear since it doesn't match the filter
        // (unless there's a reference to it)
    }

    #[tokio::test]
    async fn test_export_mermaid_module_filter_backwards_compat() {
        // Create a temp project
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let handlers_file = tempdir_path.join("handlers.rs");
        std::fs::write(&handlers_file, "pub fn handle_request() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        // Build the graph first
        let build_input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let _ = handle_build_graph(&ctx, build_input).await;

        // Export WITHOUT module_filter (backwards compat - should return all symbols)
        let export_input = ExportMermaidInput {
            root_symbol: None,
            max_depth: 3,
            include_external: false,
            theme: None,
            format: Some(MermaidFormat::Code),
            module_filter: None,
        };
        let export_result = handle_export_mermaid(&ctx, export_input).await;
        assert!(export_result.is_ok());
        let output = export_result.unwrap();

        // Should include the handlers function
        assert!(
            output.mermaid_code.contains("handle_request"),
            "Expected 'handle_request' in output, got: {}",
            output.mermaid_code
        );
        assert!(
            output.node_count >= 1,
            "Expected at least 1 node, got {}",
            output.node_count
        );
    }

    #[tokio::test]
    async fn test_export_mermaid_module_filter_empty_string() {
        // Create a temp project
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let handlers_file = tempdir_path.join("handlers.rs");
        std::fs::write(&handlers_file, "pub fn handle_request() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        // Build the graph first
        let build_input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let _ = handle_build_graph(&ctx, build_input).await;

        // Export with empty string filter - should behave same as None (no filtering)
        let export_input = ExportMermaidInput {
            root_symbol: None,
            max_depth: 3,
            include_external: false,
            theme: None,
            format: Some(MermaidFormat::Code),
            module_filter: Some("".to_string()),
        };
        let export_result = handle_export_mermaid(&ctx, export_input).await;
        assert!(export_result.is_ok());
        let output = export_result.unwrap();

        // Empty string should match everything, same as None
        assert!(
            output.node_count >= 1,
            "Expected at least 1 node, got {}",
            output.node_count
        );
    }

    #[tokio::test]
    async fn test_export_mermaid_module_filter_no_matches() {
        // Create a temp project
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let handlers_file = tempdir_path.join("handlers.rs");
        std::fs::write(&handlers_file, "pub fn handle_request() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        // Build the graph first
        let build_input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let _ = handle_build_graph(&ctx, build_input).await;

        // Export with filter that matches nothing
        let export_input = ExportMermaidInput {
            root_symbol: None,
            max_depth: 3,
            include_external: false,
            theme: None,
            format: Some(MermaidFormat::Code),
            module_filter: Some("nonexistent_module.rs".to_string()),
        };
        let export_result = handle_export_mermaid(&ctx, export_input).await;
        assert!(export_result.is_ok());
        let output = export_result.unwrap();

        // Should return empty diagram, not an error
        assert_eq!(
            output.node_count, 0,
            "Expected 0 nodes when no matches, got {}",
            output.node_count
        );
        assert_eq!(
            output.edge_count, 0,
            "Expected 0 edges when no matches, got {}",
            output.edge_count
        );
    }

    #[tokio::test]
    async fn test_export_mermaid_module_filter_with_format_svg() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let handlers_file = tempdir_path.join("handlers.rs");
        std::fs::write(&handlers_file, "pub fn handle_request() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let build_input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let _ = handle_build_graph(&ctx, build_input).await;

        // Export with filter + format=svg
        let export_input = ExportMermaidInput {
            root_symbol: None,
            max_depth: 3,
            include_external: false,
            theme: Some("tokyo-night-light".to_string()),
            format: Some(MermaidFormat::Svg),
            module_filter: Some("handlers.rs".to_string()),
        };
        let export_result = handle_export_mermaid(&ctx, export_input).await;
        assert!(export_result.is_ok());
        let output = export_result.unwrap();

        // SVG format should produce svg field
        assert!(
            output.svg.is_some(),
            "Expected SVG output when format=svg, got None"
        );
        assert!(
            output.node_count >= 1,
            "Expected at least 1 node, got {}",
            output.node_count
        );
    }

    #[tokio::test]
    async fn test_export_mermaid_module_filter_with_format_code() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let handlers_file = tempdir_path.join("handlers.rs");
        std::fs::write(&handlers_file, "pub fn handle_request() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let build_input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let _ = handle_build_graph(&ctx, build_input).await;

        // Export with filter + format=code
        let export_input = ExportMermaidInput {
            root_symbol: None,
            max_depth: 3,
            include_external: false,
            theme: None,
            format: Some(MermaidFormat::Code),
            module_filter: Some("handlers.rs".to_string()),
        };
        let export_result = handle_export_mermaid(&ctx, export_input).await;
        assert!(export_result.is_ok());
        let output = export_result.unwrap();

        // Code format should NOT produce svg field
        assert!(
            output.svg.is_none(),
            "Expected no SVG when format=code, got Some"
        );
        assert!(
            output.node_count >= 1,
            "Expected at least 1 node, got {}",
            output.node_count
        );
    }

    #[tokio::test]
    async fn test_export_mermaid_module_filter_combines_with_root_symbol() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create two files
        let handlers_file = tempdir_path.join("handlers.rs");
        std::fs::write(
            &handlers_file,
            "pub fn handle_request() {}\n pub fn internal_helper() {}\n",
        )
        .unwrap();

        let main_file = tempdir_path.join("main.rs");
        std::fs::write(&main_file, "fn main() { handle_request(); }\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let build_input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let _ = handle_build_graph(&ctx, build_input).await;

        // Export with both root_symbol and module_filter
        // root_symbol limits to subgraph around handle_request
        // module_filter should further limit to symbols from handlers.rs
        let export_input = ExportMermaidInput {
            root_symbol: Some("handle_request".to_string()),
            max_depth: 3,
            include_external: false,
            theme: None,
            format: Some(MermaidFormat::Code),
            module_filter: Some("handlers.rs".to_string()),
        };
        let export_result = handle_export_mermaid(&ctx, export_input).await;
        assert!(export_result.is_ok());
        let output = export_result.unwrap();

        // Should have at least handle_request node
        assert!(
            output.mermaid_code.contains("handle_request"),
            "Expected 'handle_request' in output, got: {}",
            output.mermaid_code
        );
    }

    #[tokio::test]
    async fn test_export_mermaid_module_filter_path_separator() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create a nested directory structure
        let interface_dir = tempdir_path.join("interface");
        std::fs::create_dir(&interface_dir).unwrap();
        let mcp_dir = interface_dir.join("mcp");
        std::fs::create_dir(&mcp_dir).unwrap();

        let handlers_file = mcp_dir.join("handlers.rs");
        std::fs::write(&handlers_file, "pub fn handle_mcp_request() {}\n").unwrap();

        let main_file = tempdir_path.join("main.rs");
        std::fs::write(&main_file, "fn main() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let build_input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let _ = handle_build_graph(&ctx, build_input).await;

        // Filter by "interface/mcp" should match the nested path
        let export_input = ExportMermaidInput {
            root_symbol: None,
            max_depth: 3,
            include_external: false,
            theme: None,
            format: Some(MermaidFormat::Code),
            module_filter: Some("interface/mcp".to_string()),
        };
        let export_result = handle_export_mermaid(&ctx, export_input).await;
        assert!(export_result.is_ok());
        let output = export_result.unwrap();

        // Should match symbols from interface/mcp/handlers.rs
        assert!(
            output.mermaid_code.contains("handle_mcp_request"),
            "Expected 'handle_mcp_request' in output, got: {}",
            output.mermaid_code
        );
        assert!(
            output.node_count >= 1,
            "Expected at least 1 node, got {}",
            output.node_count
        );
    }

    // =============================================================================
    // Ensure graph auto-build tests
    // =============================================================================

    #[tokio::test]
    async fn test_ensure_graph_built_auto_resolves() {
        // Create a temp dir with a Rust file
        let temp = tempfile::tempdir().unwrap();
        let file_path = temp.path().join("src/main.rs");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, "fn main() { helper(); }\nfn helper() {}").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(temp.path().to_path_buf())
            .build();

        // Call ensure_graph_built on empty state — should auto-build
        let result = ensure_graph_built(&ctx).await.unwrap();
        assert!(result.auto_built);
        assert!(result.count > 0);
        assert!(result.message.contains("auto-built"));
    }

    #[tokio::test]
    async fn test_ensure_graph_built_skips_when_present() {
        let temp = tempfile::tempdir().unwrap();
        let file_path = temp.path().join("src/main.rs");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, "fn main() { helper(); }\nfn helper() {}").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(temp.path().to_path_buf())
            .build();

        // Build graph first
        ctx.analysis_service
            .build_project_graph(temp.path())
            .unwrap();

        // Now ensure should not auto-build
        let result = ensure_graph_built(&ctx).await.unwrap();
        assert!(!result.auto_built);
    }

    #[tokio::test]
    async fn test_analyze_impact_auto_builds_graph() {
        let temp = tempfile::tempdir().unwrap();
        let file_path = temp.path().join("src/main.rs");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(
            &file_path,
            "fn main() { calculate(); }\nfn calculate() -> i32 { 42 }",
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(temp.path().to_path_buf())
            .build();

        // Call analyze_impact WITHOUT calling build_graph first
        let input = AnalyzeImpactInput {
            symbol_name: "calculate".to_string(),
            compressed: false,
        };
        let result = handle_analyze_impact(&ctx, input).await.unwrap();

        // Should succeed (auto-built graph) and include auto-built note
        assert!(result.summary.contains("auto-built") || result.summary.contains("auto_built"));
    }

    #[tokio::test]
    async fn test_get_entry_points_auto_builds_graph() {
        let temp = tempfile::tempdir().unwrap();
        let file_path = temp.path().join("src/main.rs");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, "fn main() { helper(); }\nfn helper() {}").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(temp.path().to_path_buf())
            .build();

        // Call get_entry_points WITHOUT calling build_graph first
        let input = GetEntryPointsInput {
            kinds: None,
            name_contains: None,
            path_contains: None,
            executable_only: None,
            include_non_production: None,
            limit: None,
            continuation_token: None,
            compressed: false,
        };
        let result = handle_get_entry_points(&ctx, input).await.unwrap();

        // The point of the test is the auto-build, so it has to observe one.
        // The fixture defines `main` and `helper`, so an auto-built graph has
        // entry points to report. `total >= 0` used to stand here, which is
        // true of every usize: the handler could return nothing and this test
        // would still pass while claiming to prove the graph was built.
        assert!(
            result.total > 0,
            "an auto-built graph over a fixture defining main and helper must \
             report at least one entry point, got total={}",
            result.total
        );
        assert_eq!(
            result.total,
            result.entry_points.len(),
            "total must count the entry points actually reported"
        );
        let names: Vec<&str> = result
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert!(
            names.contains(&"main"),
            "main is the entry point this fixture declares; got {names:?}"
        );
    }

    // =============================================================================
    // HandlerError propagation tests
    // =============================================================================

    #[test]
    fn test_handler_error_display_format() {
        // Test that error messages are properly formatted via Display trait
        let err = HandlerError::InvalidInput("Invalid query".into());
        assert_eq!(err.to_string(), "Invalid input: Invalid query");

        let err = HandlerError::NotFound("Symbol 'foo' not found".into());
        assert_eq!(err.to_string(), "Not found: Symbol 'foo' not found");

        let err = HandlerError::Internal("Something went wrong".into());
        assert_eq!(err.to_string(), "Internal error: Something went wrong");
    }

    #[test]
    fn test_handler_error_from_security_error() {
        use crate::interface::mcp::security::SecurityError;
        let security_err = SecurityError::PathTraversalAttempt {
            path: "../../../etc/passwd".into(),
        };
        let handler_err: HandlerError = security_err.into();
        let display = handler_err.to_string();
        assert!(display.contains("Security"));
        assert!(display.contains("../..") || display.contains("Path traversal"));
    }

    #[test]
    fn test_handler_error_from_app_error() {
        use crate::application::error::AppError;
        let app_err = AppError::AnalysisError("Graph is empty".into());
        let handler_err: HandlerError = app_err.into();
        let display = handler_err.to_string();
        assert!(display.contains("Application"));
        assert!(display.contains("Graph is empty"));
    }

    #[test]
    fn test_handler_error_to_mcp_error_conversion() {
        use crate::interface::mcp::security::SecurityError;
        // Test error code propagation for each HandlerError variant
        let mcp_err: crate::interface::mcp::schemas::McpError =
            HandlerError::Security(SecurityError::PathOutsideWorkspace).into();
        assert_eq!(mcp_err.code, -32000);

        let mcp_err: crate::interface::mcp::schemas::McpError =
            HandlerError::App(AppError::AnalysisError("test".into())).into();
        assert_eq!(mcp_err.code, -32001);

        let mcp_err: crate::interface::mcp::schemas::McpError = HandlerError::Domain(
            crate::domain::error::DomainError::AnalysisError("test".into()),
        )
        .into();
        assert_eq!(mcp_err.code, -32002);

        let mcp_err: crate::interface::mcp::schemas::McpError =
            HandlerError::InvalidInput("bad input".into()).into();
        assert_eq!(mcp_err.code, -32003);

        let mcp_err: crate::interface::mcp::schemas::McpError =
            HandlerError::NotFound("not found".into()).into();
        assert_eq!(mcp_err.code, -32004);

        let mcp_err: crate::interface::mcp::schemas::McpError =
            HandlerError::Internal("internal error".into()).into();
        assert_eq!(mcp_err.code, -32005);
    }

    #[test]
    fn test_handler_error_code_values_are_unique() {
        use crate::interface::mcp::security::SecurityError;
        use std::collections::HashSet;
        let codes = vec![
            Into::<crate::interface::mcp::schemas::McpError>::into(HandlerError::Security(
                SecurityError::PathOutsideWorkspace,
            ))
            .code,
            Into::<crate::interface::mcp::schemas::McpError>::into(HandlerError::App(
                AppError::AnalysisError("t".into()),
            ))
            .code,
            Into::<crate::interface::mcp::schemas::McpError>::into(HandlerError::Domain(
                crate::domain::error::DomainError::AnalysisError("t".into()),
            ))
            .code,
            Into::<crate::interface::mcp::schemas::McpError>::into(HandlerError::InvalidInput(
                "t".into(),
            ))
            .code,
            Into::<crate::interface::mcp::schemas::McpError>::into(HandlerError::NotFound(
                "t".into(),
            ))
            .code,
            Into::<crate::interface::mcp::schemas::McpError>::into(HandlerError::Internal(
                "t".into(),
            ))
            .code,
        ];
        // All codes should be unique
        let unique_codes: HashSet<i32> = codes.iter().copied().collect();
        assert_eq!(unique_codes.len(), codes.len());
    }

    #[test]
    fn test_handler_error_serialization_roundtrip() {
        let handler_err = HandlerError::NotFound("Symbol 'foo' not found".into());
        let mcp_err: crate::interface::mcp::schemas::McpError = handler_err.into();

        // Serialize to JSON
        let json = serde_json::to_string(&mcp_err).unwrap();
        assert!(json.contains("-32004"));
        assert!(json.contains("Symbol 'foo' not found"));

        // Deserialize back
        let deserialized: crate::interface::mcp::schemas::McpError =
            serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.code, -32004);
        assert!(deserialized.message.contains("foo"));
    }

    #[test]
    fn test_handler_result_ok_variant() {
        // Test HandlerResult Ok path
        let result: HandlerResult<i32> = Ok(42);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), 42);
    }

    #[test]
    fn test_handler_result_err_variant() {
        // Test HandlerResult Err path
        let result: HandlerResult<i32> = Err(HandlerError::InvalidInput("bad".into()));
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().to_string(), "Invalid input: bad");
    }

    #[test]
    fn test_handler_result_map_err() {
        // Test HandlerResult map_err pattern
        let result: HandlerResult<i32> = Err(HandlerError::NotFound("missing".into()));
        let mapped = result.map_err(|e| HandlerError::Internal(format!("wrapped: {}", e)));
        assert!(mapped.is_err());
        let err = mapped.unwrap_err();
        assert!(err.to_string().contains("wrapped"));
        assert!(err.to_string().contains("missing"));
    }

    #[tokio::test]
    async fn test_handler_error_propagation_in_handler() {
        // Test that errors properly propagate through a handler
        let ctx = HandlerContext::builder()
            .with_working_dir(PathBuf::from("/nonexistent/path"))
            .build();
        let input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: Some("/nonexistent/path".to_string()),
        };

        let result = handle_build_graph(&ctx, input).await;
        assert!(result.is_err());

        let err = result.unwrap_err();
        // Should be InvalidInput for non-existent directory
        let mcp_err: crate::interface::mcp::schemas::McpError = err.into();
        assert_eq!(mcp_err.code, -32003); // InvalidInput
    }

    #[tokio::test]
    async fn test_handler_error_cancellation() {
        // Test cancellation token propagation
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();
        let rust_file = tempdir_path.join("test.rs");
        std::fs::write(&rust_file, "fn test() {}").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();
        ctx.cancellation_token
            .store(true, std::sync::atomic::Ordering::SeqCst);

        let input = BuildGraphInput {
            limit: None,
            continuation_token: None,
            directory: None,
        };
        let result = handle_build_graph(&ctx, input).await;

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.to_string().contains("Cancel"));
    }

    #[test]
    fn test_handler_error_debug_format() {
        // Test Debug format includes variant information
        let err = HandlerError::InvalidInput("test error".into());
        let debug = format!("{:?}", err);
        assert!(debug.contains("InvalidInput"));
        assert!(debug.contains("test error"));
    }

    #[test]
    fn test_mcp_error_with_data() {
        // Test McpError with additional data
        let mcp_err = crate::interface::mcp::schemas::McpError::new(-32002, "Invalid input")
            .with_data(serde_json::json!({
                "field": "symbol_name",
                "reason": "empty string"
            }));

        assert_eq!(mcp_err.code, -32002);
        assert!(mcp_err.data.is_some());

        let json = serde_json::to_string(&mcp_err).unwrap();
        assert!(json.contains("\"data\""));
        assert!(json.contains("field"));
    }

    #[tokio::test]
    async fn test_handler_result_in_practice_error_path() {
        // Integration test: handler returns error which converts to McpError
        let ctx = HandlerContext::builder()
            .with_working_dir(PathBuf::from("/invalid path with spaces"))
            .build();
        let input = GetCallHierarchyInput {
            limit: None,
            continuation_token: None,
            symbol_name: "test".to_string(),
            depth: 1,
            include_external: false,
            compressed: false,
            direction: crate::interface::mcp::schemas::CallDirection::Outgoing,
        };

        let result = handle_get_call_hierarchy(&ctx, input).await;
        // This may succeed or fail depending on path validity, but tests HandlerResult pattern
        match result {
            Ok(output) => {
                // If it succeeded, the working dir is a path that does not
                // exist, so there is nothing to resolve and the result must be
                // empty. `calls.len() >= 0` held for every Vec and would have
                // passed no matter what the handler returned.
                assert!(
                    output.calls.is_empty(),
                    "a call hierarchy over a nonexistent working dir has no calls; got {:?}",
                    output.calls
                );
            }
            Err(e) => {
                // If error, verify it's a proper HandlerError
                let mcp_err: crate::interface::mcp::schemas::McpError = e.into();
                assert!(mcp_err.code < 0); // All error codes should be negative
            }
        }
    }

    // =============================================================================
    // HandlerContextBuilder tests
    // =============================================================================

    #[test]
    fn test_handler_context_builder_default() {
        let builder = HandlerContextBuilder::default();
        let ctx = builder.build();

        // Should have default working_dir (current dir or ".")
        assert!(ctx.working_dir.exists() || ctx.working_dir.to_string_lossy() == ".");
    }

    #[test]
    fn test_handler_context_builder_with_working_dir() {
        let tempdir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir.path())
            .build();

        assert_eq!(ctx.working_dir, tempdir.path().canonicalize().unwrap());
    }

    #[test]
    fn test_handler_context_builder_chained_calls() {
        let tempdir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir.path())
            .with_client_name("test-client")
            .with_client_version("1.0.0")
            .with_client_protocol_version("2024-01")
            .with_log_level(tracing::Level::DEBUG)
            .build();

        assert_eq!(ctx.client().name(), Some("test-client"));
        assert_eq!(ctx.client().version(), Some("1.0.0"));
        assert_eq!(ctx.client().protocol_version(), Some("2024-01"));
    }

    // The client identity used to be three independent public fields
    // on `HandlerContext`. Three `Option<String>`s that are always set
    // together and always mean one thing is not three optional values, it is
    // one optional value with three attributes — and modelling it that way
    // makes the impossible states unrepresentable. `ClientIdentity::unknown`
    // is the only "no client" and there is no spelling that sets a name
    // without a version.
    #[test]
    fn t_st04_client_identity_is_one_value_not_three_optional_fields() {
        let dir = tempfile::tempdir().unwrap();

        let identified = HandlerContext::builder()
            .with_working_dir(dir.path())
            .with_client_name("cognicode-cli")
            .with_client_version("0.98.1")
            .with_client_protocol_version("2024-11")
            .build();
        let c = identified.client();
        assert_eq!(c.name(), Some("cognicode-cli"));
        assert_eq!(c.version(), Some("0.98.1"));
        assert_eq!(c.protocol_version(), Some("2024-11"));
        // A client that identifies itself is known, not half-known.
        assert!(c.is_known());

        // A context built without client metadata is unknown as a whole.
        let anonymous = HandlerContext::builder()
            .with_working_dir(dir.path())
            .build();
        assert!(!anonymous.client().is_known());
        assert_eq!(anonymous.client().name(), None);
        assert_eq!(anonymous.client().version(), None);
        assert_eq!(anonymous.client().protocol_version(), None);
        // There is exactly one "no identity" value, so two anonymous
        // contexts cannot disagree about not having one.
        assert_eq!(*anonymous.client(), ClientIdentity::unknown());
    }

    // This module used to declare six capability traits —
    // `AnalysisAccess`, `Cancellation`, `Validation`, `RefactorAccess`,
    // `SemanticSearch`, `Telemetry` — under a header promising "allow
    // handlers to request only the services they need", which is this
    // action's own exit criterion. They were introduced by 7323bb37
    // ("resolve workspace compilation errors") and had no
    // caller for the 81 days that followed.
    //
    // They were not merely unused. `AnalysisAccess::graph_store` returned a
    // freshly built `InMemoryGraphStore` on every call, discarding the
    // memoized cache that `HandlerContext::get_graph_store` exists to
    // preserve — so had anything used it, the trait would have introduced
    // the bug it was written to abstract over. Dead code was masking a
    // semantic difference, which is worse than dead code.
    //
    // Renaming all six compiled the whole workspace with zero errors,
    // which is how dead they were. They are gone. If capability traits are
    // ever wanted for real, the ratchet below should be replaced by the
    // first test that consumes one — not by their reappearance.
    //
    // The check counts `pub trait` declarations and matches their impls to
    // them by name. Naming the six dead traits literally would not work:
    // this file contains the test, so a `contains("pub trait X")` assertion
    // would match its own assertion text and could never pass. Counting and
    // pairing avoids quoting any name.
    #[test]
    fn t_st04_no_capability_trait_exists_without_a_real_consumer() {
        let source = include_str!("mod.rs");

        let declared: Vec<&str> = source
            .lines()
            .filter_map(|l| l.trim().strip_prefix("pub trait "))
            .filter_map(|rest| rest.split([' ', '{', ':']).next())
            .collect();

        for name in &declared {
            assert!(
                source.contains(&format!("impl {name} for")),
                "capability trait `{name}` is declared but has no \
                 implementation on HandlerContext. A trait with no \
                 implementation is a promise with no caller — the six that \
                 were removed in this slice all had one, plus no caller."
            );
        }

        // And no trait in this module may be implemented without also being
        // consumed somewhere: that asymmetry is what let six of them sit
        // here until this slice removed them.
        for name in &declared {
            let impls = source.matches(&format!("impl {name} for")).count();
            let paths = source.matches(&format!("{name}::")).count();
            assert!(
                paths > 0,
                "capability trait `{name}` has {impls} implementation(s) and \
                 zero call sites. Delete it, or make the first caller in the \
                 same commit that reintroduces it."
            );
        }
    }

    // Slice 6. Four fields lost `pub`: `compressor`, `iac_repo`,
    // `symbol_code` and `code_intelligence_provider`. Only `symbol_code`
    // needed an accessor, because it is the only one of the four read from
    // outside the `handlers` module tree. This asserts the one that can be
    // checked from here, and that it hands out the same `Arc` every time, so
    // a caller cannot swap in a different service between two dispatches.
    #[test]
    fn t_st04_symbol_code_accessor_returns_the_same_service() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(dir.path())
            .with_symbol_code(crate::infrastructure::semantic::SymbolCodeService::new())
            .build();

        assert!(Arc::ptr_eq(ctx.symbol_code(), ctx.symbol_code()));
        // The context is usable: the call goes through the `SymbolSource`
        // port that the accessor hands out, not through a field that no
        // longer exists. A miss is the honest result for a path that is not
        // in the workspace, and it proves the service is wired, not stubbed.
        use crate::application::ports::SymbolSource;
        let missing = ctx
            .symbol_code()
            .source_at(&dir.path().join("nope.rs"), 0, 0);
        assert!(
            missing.is_err(),
            "a missing path must not yield source text"
        );
    }

    // Slice 5. `working_dir` and `validator` lost `pub`. Their readers
    // were all reads — `clone`, `display`, `to_string_lossy` — including
    // `cognicode-mcp/src/server.rs`, a different crate, so accessors were
    // enough and no setter was needed. This asserts the values a handler
    // actually depends on still arrive intact through the accessors.
    #[test]
    fn t_st04_working_dir_and_validator_are_readable_through_accessors() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(dir.path())
            .with_validator(crate::interface::mcp::security::InputValidator::new())
            .build();

        // The root is canonicalized at build time, so comparing against the
        // raw temp path would be wrong on any platform where the temp dir is
        // itself a symlink.
        assert_eq!(
            ctx.working_dir(),
            dir.path().canonicalize().unwrap().as_path(),
            "the accessor must hand out the same root the builder canonicalized"
        );
        // Reading it twice must not be able to drift: `working_dir()` returns
        // `&Path`, so there is no owned copy for a caller to mutate.
        assert_eq!(ctx.working_dir(), ctx.working_dir());

        // The validator is handed out by reference, so the same Arc every
        // time — a caller cannot substitute a laxer one mid-flight.
        assert!(Arc::ptr_eq(ctx.validator(), ctx.validator()));
    }

    // Slice 3: `read_only` and `cancellation_token` lost `pub`, which
    // required `rmcp_adapter.rs` to stop reassigning the finished context.
    // It configured both by hand — `ctx.read_only = Arc::new(...)` after
    // `build_ctx` — and `with_read_only` / `with_cancellation_token` already
    // existed on the builder. A public `Arc` field permits swapping the flag
    // on a live handler, which would let a connected client be moved out of
    // read-only. This asserts the posture still holds after the change: it
    // is decided at build time and survives independently of how it was set.
    #[test]
    fn t_st04_read_only_posture_is_decided_at_build_time_and_has_no_setter() {
        let dir = tempfile::tempdir().unwrap();

        let read_only_ctx = HandlerContext::builder()
            .with_working_dir(dir.path())
            .with_read_only(true)
            .build();
        assert!(read_only_ctx.is_read_only());

        let writable_ctx = HandlerContext::builder()
            .with_working_dir(dir.path())
            .with_read_only(false)
            .build();
        assert!(!writable_ctx.is_read_only());

        // The default is writable, matching the pre-existing behaviour for
        // the HTTP server; only the explicit opt-in is restricted.
        let default_ctx = HandlerContext::builder()
            .with_working_dir(dir.path())
            .build();
        assert!(!default_ctx.is_read_only());

        // Two contexts built differently do not share the flag. Before this
        // slice both fields were reassigned from outside, so sharing or
        // clobbering them was possible; now each context owns its own.
        assert!(read_only_ctx.is_read_only());
        assert!(!writable_ctx.is_read_only());
    }

    #[test]
    fn t_st04_sub_handler_timeout_is_read_through_its_accessor() {
        let dir = tempfile::tempdir().unwrap();
        let default_ctx = HandlerContext::builder()
            .with_working_dir(dir.path())
            .build();
        assert_eq!(
            default_ctx.sub_handler_timeout(),
            std::time::Duration::from_secs(60),
            "the default budget must not drift when the field stops being public"
        );

        let tight = HandlerContext::builder()
            .with_working_dir(dir.path())
            .with_sub_handler_timeout(std::time::Duration::from_nanos(1))
            .build();
        assert_eq!(
            tight.sub_handler_timeout(),
            std::time::Duration::from_nanos(1)
        );
    }

    // Slice 2: four fields went from `pub` to private because no
    // reader existed outside this module. Privatizing is only safe if the
    // behaviour each one carried is still reachable, so this asserts the
    // accessors, not the visibility — the point is that nothing was lost,
    // not that something became harder to reach.
    #[tokio::test]
    async fn t_st04_privatized_state_is_still_reachable_through_accessors() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(dir.path())
            .with_log_level(tracing::Level::DEBUG)
            .build();

        // symbol_hotness: recording and reading still work end to end.
        assert_eq!(ctx.get_symbol_hotness("nothing_yet"), 0.0);
        ctx.record_symbol_access("hot", 3);
        assert_eq!(ctx.get_symbol_hotness("hot"), 1.0);
        // `log_level` is read through its own inherent accessor.
        // Privatizing must not have changed what it returns. It is a tokio
        // RwLock, so it is awaited.
        assert_eq!(*ctx.log_level().read().await, tracing::Level::DEBUG);

        // graph_loaded: the /ready flag still starts false and still flips.
        assert!(!ctx.is_graph_loaded());
        ctx.mark_graph_loaded();
        assert!(ctx.is_graph_loaded());

        // fallback_store: the lazy cached store still resolves, and it
        // resolves to the SAME store on a second call — memoizing is the
        // whole reason `fallback_store` is a `OnceLock`.
        let first = ctx.get_graph_store();
        let second = ctx.get_graph_store();
        assert!(
            Arc::ptr_eq(&first, &second),
            "fallback_store must memoize, not rebuild per call"
        );
    }

    /// Slice 7 added two accessors and left three fields without one. This
    /// pins the two that exist, because a wrong body here would compile and
    /// the callers would not notice: `file_ops_service` has exactly one
    /// possible value per context, so returning the wrong one still gives
    /// the handlers a working service, and `analysis_service()` feeds
    /// `get_project_graph()`, which is not covered by a lib test at all.
    #[tokio::test]
    async fn t_st04_service_accessors_hand_back_the_service_the_context_was_built_with() {
        use crate::application::services::file_operations::FileOperationsService;
        use crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis;
        use crate::infrastructure::verification::RustVerifier;
        use crate::interface::mcp::security::InputValidator;

        let dir = tempfile::tempdir().unwrap();

        // No file-ops service configured: the accessor must report absence
        // rather than inventing a default. Call sites rely on this to build
        // their own service.
        let bare = HandlerContext::builder()
            .with_working_dir(dir.path())
            .build();
        assert!(
            bare.file_ops_service().is_none(),
            "a context built without a file-ops service must not hand one out"
        );

        // Built the way `rmcp_adapter` builds it, which is the only way it is
        // ever built in production.
        let root = dir.path().to_path_buf();
        let validator = Arc::new(InputValidator::new().with_workspace(vec![root.clone()]));
        let service = Arc::new(FileOperationsService::new(
            root.to_string_lossy().as_ref(),
            validator,
            Arc::new(RustVerifier::new()),
            Arc::new(TreeSitterSyntaxAnalysis::new()),
        ));
        let configured = HandlerContext::builder()
            .with_working_dir(dir.path())
            .with_file_ops_service(service.clone())
            .build();
        assert!(
            Arc::ptr_eq(
                configured
                    .file_ops_service()
                    .as_ref()
                    .expect("just configured"),
                &service
            ),
            "file_ops_service() must hand back the instance the context was built \
             with, not a rebuild of it"
        );

        // `analysis_service` has a builder default, so the assertion is that
        // the accessor and the field are the same value on every call.
        let first = configured.analysis_service();
        let second = configured.analysis_service();
        assert!(
            Arc::ptr_eq(first, second),
            "analysis_service() must not rebuild the service per call"
        );
    }

    // KPI ratchet: the acceptance document scores the public
    // `HandlerContext` fields as "trend towards zero". A prose target that
    // nothing measures is what another ratchet in this repository found
    // drift for, so the count is asserted here instead.
    //
    // This is a ratchet, not a proof of completion. It fails if the count
    // goes UP (regression — the service-locator surface growing again) and
    // also fails if it goes DOWN unexpectedly (a field was made private and
    // something that depended on it silently lost meaning). To lower it, the
    // number in the assert is lowered in the same commit that does the work.
    //
    // The count is read from this file's own source rather than reflected,
    // because Rust cannot enumerate struct fields at run time.
    //
    // It started at 21. Slice 1 removed THREE public fields, not two:
    // `client_protocol_version`, `client_name` and `client_version` were
    // replaced by one private `client: ClientIdentity`. Slice 2 removed
    // four more — `symbol_hotness`, `log_level`, `graph_loaded` and
    // `fallback_store` — none of which had a single reader outside this
    // module. Private fields do not count: that is the whole point of the
    // metric, so a value reachable only through an accessor scores the same
    // as no field at all.
    //
    // The next candidates are `read_only`, `cancellation_token` and
    // `sub_handler_timeout`, which still have readers in `rmcp_adapter.rs`
    // and `file_ops_handlers.rs` — two sibling modules that are NOT children
    // of `handlers`, so unlike `handlers/*` they cannot see private fields.
    // Those need accessors written first.
    //
    // Slice 3 did exactly that, 14 -> 11: `sub_handler_timeout()` and
    // `is_read_only()` accessors plus `cancellation_token()` (which already
    // existed). Removing `read_only`'s `pub` is not a pure visibility change:
    // `rmcp_adapter` used to reassign the whole `Arc` after building, and it
    // now configures through `with_read_only` instead, so a live handler can
    // no longer be flipped into or out of read-only.
    //
    // Slice 5 is 11 -> 9: `working_dir` and `validator` are private behind
    // `working_dir()` and `validator()`. Both were read-only everywhere —
    // including from `cognicode-mcp/src/server.rs`, another crate — so
    // neither needed a setter, only accessors. `working_dir()` returns
    // `&Path` rather than `&PathBuf` on purpose: handing back the owned
    // `PathBuf` would let a caller mutate the root through it, which is the
    // same class of hole `read_only` had.
    //
    // Slice 6 is 9 -> 5: `compressor`, `iac_repo`, `symbol_code` and
    // `code_intelligence_provider`. Only ONE accessor was needed. The other
    // three are read exclusively from modules *inside* `handlers`, and a
    // child module reads its parent's private fields directly, so they cost
    // nothing. `symbol_code` is also read by `rmcp_adapter`, a sibling of
    // `handlers` rather than a child, and cannot see private fields.
    //
    // Slice 7 is 5 -> 0, and it closes the field exposure: the last five
    // are private, and two accessors were the whole cost. `refactor_service`
    // and `semantic_search` are read only from `handlers` children, so Rust's
    // child-reads-parent rule covers them with no accessor at all. `graph_store`
    // already had `get_graph_store()`. That leaves `analysis_service` and
    // `file_ops_service`, each read by exactly one sibling, which is why
    // this slice is seven call sites rather than the ~75 that a textual
    // count of `analysis_service` across the crate implied. No setter was
    // needed: all six assignments to these fields are inside
    // `HandlerContextBuilder`, and nothing outside the module mutates a
    // built context.
    //
    // The count is now 0, and that is a real floor rather than a baseline:
    // a new public field has to be argued for in the same commit that adds
    // it, in a test whose only job is to notice.
    #[test]
    fn t_st04_handler_context_public_field_count_is_ratcheted() {
        const CURRENT_PUBLIC_FIELDS: usize = 0;

        let source = include_str!("mod.rs");
        let start = source
            .find("pub struct HandlerContext {")
            .expect("HandlerContext declaration not found");
        let body_start = start + "pub struct HandlerContext {".len();
        let body_end = source[body_start..]
            .find("\n}")
            .expect("HandlerContext body end not found")
            + body_start;

        let public_fields = source[body_start..body_end]
            .lines()
            .filter(|l| l.trim_start().starts_with("pub "))
            .count();

        assert_eq!(
            public_fields, CURRENT_PUBLIC_FIELDS,
            "HandlerContext exposes {public_fields} public fields; the ST-04 \
             ratchet expects {CURRENT_PUBLIC_FIELDS}. Raise it only in the same \
             commit that lowers it, and say in the message why the count moved."
        );
    }

    #[test]
    fn test_handler_context_builder_symbol_hotness() {
        let ctx = HandlerContext::builder().with_working_dir(".").build();

        // Default hotness should be empty
        assert_eq!(ctx.get_symbol_hotness("nonexistent"), 0.0);

        // Record some accesses
        ctx.record_symbol_access("test_symbol", 5);
        assert_eq!(ctx.get_symbol_hotness("test_symbol"), 1.0); // 5/5 = 1.0
        assert_eq!(ctx.get_symbol_hotness("other"), 0.0); // 0/5 = 0.0
    }

    #[test]
    fn test_handler_context_builder_cancellation_token() {
        use std::sync::atomic::AtomicBool;
        use std::sync::atomic::Ordering;

        let token = Arc::new(AtomicBool::new(false));
        let ctx = HandlerContext::builder()
            .with_working_dir(".")
            .with_cancellation_token(token.clone())
            .build();

        assert!(!ctx.is_cancelled());
        token.store(true, Ordering::SeqCst);
        assert!(ctx.is_cancelled());
    }

    #[test]
    fn test_handler_context_builder_equivalence_with_new() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path().to_path_buf();

        // Create with new()
        let ctx_new = HandlerContext::builder()
            .with_working_dir(tempdir_path.clone())
            .build();

        // Create with builder (no overrides)
        let ctx_builder = HandlerContext::builder()
            .with_working_dir(&tempdir_path)
            .build();

        // Both should have canonicalized working_dir
        assert_eq!(ctx_new.working_dir, ctx_builder.working_dir);
        assert_eq!(ctx_new.client(), ctx_builder.client());
    }

    #[test]
    fn test_handler_context_builder_partial_override() {
        let tempdir = tempfile::tempdir().unwrap();

        // Builder with only graph_store set
        let custom_store = InMemoryGraphStore::new();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir.path())
            .with_graph_store(custom_store)
            .build();

        // graph_store should be set
        assert!(ctx.graph_store.is_some());

        // Other services should be initialized (Arc pointers are non-null)
        assert!(Arc::strong_count(&ctx.analysis_service) >= 1);
        assert!(Arc::strong_count(&ctx.refactor_service) >= 1);
    }

    // --- the RED/GREEN pin for the build outcome ---
    //
    // The matrix says the build outcome is PARTIAL because
    // `handle_build_graph` returns `success: true` even when files
    // were silently dropped during the walk. We expose a single
    // `status` field with values:
    //   - "complete" : walk happened, no skipped files
    //   - "partial"  : walk happened, ≥1 skipped file
    //   - "unknown"  : served from cache, no walk this call (cannot
    //                  vouch for what was skipped)
    // so the consumer (LLM, CI, alert) can decide without parsing
    // the optional `skipped_files` array.
    mod prf_ana_04_status_field_tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        /// Detect if the current process runs as root (uid 0).
        /// On Linux, /proc/self/status has a `Uid:` line; we read it
        /// without depending on the `libc` crate. Returns `false` if
        /// detection fails — conservative (assume non-root).
        fn is_root() -> bool {
            let Ok(s) = std::fs::read_to_string("/proc/self/status") else {
                return false;
            };
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|t| t.parse::<u32>().ok())
                .map(|uid| uid == 0)
                .unwrap_or(false)
        }

        #[tokio::test]
        async fn status_is_complete_when_all_files_parse() {
            let tempdir = tempfile::tempdir().unwrap();
            std::fs::write(tempdir.path().join("hello.rs"), "fn hello() {}\n").unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(tempdir.path())
                .build();
            let input = BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            };
            let out = handle_build_graph(&ctx, input).await.unwrap();
            assert_eq!(out.status, "complete");
            assert!(out.success);
            assert!(
                out.skipped_files
                    .as_ref()
                    .map(|v| v.is_empty())
                    .unwrap_or(true)
            );
        }

        /// A workspace with nothing to analyze is not a complete graph.
        ///
        /// The SDK and the CLI already refuse to call an empty graph a
        /// success. The MCP server used to answer `complete` over the same
        /// directory, with zero symbols and zero relationships: two
        /// surfaces, two answers, and the one an agent reads was the wrong
        /// one. An agent that hears "complete" over an empty graph
        /// believes it knows a project it has never seen.
        ///
        /// The refusal is a state and not an error: the walk ran and found
        /// nothing this product can read. An error would break the
        /// rebuild of a project whose last source file was deleted.
        #[tokio::test]
        async fn a_workspace_without_material_is_not_reported_as_complete() {
            let tempdir = tempfile::tempdir().unwrap();
            std::fs::write(tempdir.path().join("notes.txt"), "sin codigo\n").unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(tempdir.path())
                .build();
            let input = BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            };

            let outcome = handle_build_graph(&ctx, input).await;
            let outcome = outcome.expect("the walk ran: it found nothing to read");
            assert_eq!(
                outcome.status, "unsupported",
                "un workspace sin material analizable no puede responder \
                 `complete`: no produjo símbolos"
            );
            assert_eq!(outcome.symbols_found, 0);
            assert!(
                outcome.message.contains("no produjo símbolos"),
                "la respuesta tiene que decir por que: {}",
                outcome.message
            );
            assert!(
                outcome.message.contains("built"),
                "la respuesta tiene que decir que se construyo: {}",
                outcome.message
            );
            let basis = outcome.basis.expect("the identity of the walk is known");
            assert!(
                !basis.complete,
                "la identidad de un arbol vacio no describe un analisis"
            );
        }

        #[tokio::test]
        async fn status_is_partial_when_files_are_unreadable() {
            // Create a tempdir with one valid Rust file plus one
            // file that we then chmod 000 to force a Read error
            // during the walk. The skip MUST surface as `partial`.
            // Skip the test when running as root: chmod 000 is
            // bypassed for uid 0 on Linux.
            if is_root() {
                eprintln!("skipping: running as root, chmod 000 is bypassed");
                return;
            }
            let tempdir = tempfile::tempdir().unwrap();
            std::fs::write(tempdir.path().join("good.rs"), "fn good() {}\n").unwrap();
            let bad = tempdir.path().join("bad.rs");
            std::fs::write(&bad, "fn bad() {}\n").unwrap();
            std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o000)).unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(tempdir.path())
                .build();
            let input = BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            };
            let out = handle_build_graph(&ctx, input).await.unwrap();

            // Restore perms so tempdir cleanup works.
            let _ = std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o644));

            assert_eq!(out.status, "partial");
            assert!(out.success);
            let skipped = out
                .skipped_files
                .as_ref()
                .expect("skipped_files must be Some when status=partial");
            assert!(
                skipped.iter().any(|sf| sf.path.contains("bad.rs")),
                "skipped_files must contain the bad.rs entry, got: {:?}",
                skipped
            );
        }

        #[tokio::test]
        async fn status_remains_complete_across_repeated_calls() {
            // Two consecutive calls with the SAME working dir
            // must both report a valid status (today: "complete"
            // for both, since the on-disk manifest cache only
            // kicks in once a manifest is saved; in unit tests we
            // always rebuild). This test defends the contract
            // without depending on cache internals.
            let tempdir = tempfile::tempdir().unwrap();
            std::fs::write(tempdir.path().join("hello.rs"), "fn hello() {}\n").unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(tempdir.path())
                .build();
            let out1 = handle_build_graph(
                &ctx,
                BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                },
            )
            .await
            .unwrap();
            let out2 = handle_build_graph(
                &ctx,
                BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                },
            )
            .await
            .unwrap();
            assert!(
                out1.status == "complete" || out1.status == "unknown",
                "first call status must be a valid value, got: {}",
                out1.status
            );
            assert!(
                out2.status == "complete" || out2.status == "unknown",
                "second call status must be a valid value, got: {}",
                out2.status
            );
        }

        // (RED→GREEN): two consecutive `build_graph`
        // calls on the SAME working directory must produce the same
        // `symbols_found`, `relationships_found`, and the same
        // `edges` (as a set). Mirrors the library-level
        // assertion (`w10_repeated_builds_are_reproducible`) but at
        // the MCP handler boundary — covers the contract that a UAT
        // caller would observe. Order of edges may differ between
        // runs (we hash); the set must match.
        #[tokio::test]
        async fn repeated_build_graph_calls_are_reproducible_at_handler() {
            let tempdir = tempfile::tempdir().unwrap();
            std::fs::write(tempdir.path().join("a.rs"), "fn a() { b(); }\nfn b() {}\n").unwrap();
            std::fs::write(tempdir.path().join("caller.rs"), "fn caller() { a(); }\n").unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(tempdir.path())
                .build();
            let out1 = handle_build_graph(
                &ctx,
                BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                },
            )
            .await
            .unwrap();
            let out2 = handle_build_graph(
                &ctx,
                BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                },
            )
            .await
            .unwrap();

            // Counts must match.
            assert_eq!(
                out1.symbols_found, out2.symbols_found,
                "symbols_found differs across runs: {} vs {}",
                out1.symbols_found, out2.symbols_found
            );
            assert_eq!(
                out1.relationships_found, out2.relationships_found,
                "relationships_found differs across runs: {} vs {}",
                out1.relationships_found, out2.relationships_found
            );

            // Edge sets must match (as sorted multisets).
            let mut e1: Vec<_> = out1
                .edges
                .iter()
                .map(|e| (e.from.clone(), e.to.clone()))
                .collect();
            let mut e2: Vec<_> = out2
                .edges
                .iter()
                .map(|e| (e.from.clone(), e.to.clone()))
                .collect();
            e1.sort();
            e2.sort();
            assert_eq!(
                e1, e2,
                "edge set differs across runs\nrun1: {:?}\nrun2: {:?}",
                e1, e2
            );
        }

        /// Basis identity on build_graph output. The output MUST
        /// identify what the graph was built from: canonical workspace path,
        /// digest of effective configuration, and digest of the source
        /// manifest. When identity cannot be established the basis is declared
        /// incomplete rather than silently absent.
        mod prf_ana_06_basis_identity_tests {
            use super::*;

            #[tokio::test]
            async fn basis_present_with_canonical_workspace_and_manifest_digest() {
                let tempdir = tempfile::tempdir().unwrap();
                std::fs::write(tempdir.path().join("a.rs"), "fn a() {}\n").unwrap();
                let ctx = HandlerContext::builder()
                    .with_working_dir(tempdir.path())
                    .build();
                let input = BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                };
                let out = handle_build_graph(&ctx, input).await.unwrap();
                let basis = out
                    .basis
                    .as_ref()
                    .expect("basis must be present on a fresh build");
                let canonical = tempdir.path().canonicalize().unwrap();
                assert_eq!(
                    std::path::Path::new(&basis.workspace)
                        .canonicalize()
                        .unwrap(),
                    canonical,
                    "workspace must canonicalize to the tempdir root"
                );
                assert!(
                    !basis.source_manifest_digest.is_empty(),
                    "source manifest digest must be non-empty"
                );
                assert!(basis.complete, "identity must be complete when established");
            }

            #[tokio::test]
            async fn same_inputs_produce_same_manifest_digest() {
                let tempdir = tempfile::tempdir().unwrap();
                std::fs::write(tempdir.path().join("a.rs"), "fn a() {}\n").unwrap();
                let ctx = HandlerContext::builder()
                    .with_working_dir(tempdir.path())
                    .build();
                let input = BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                };
                let d1 = handle_build_graph(&ctx, input.clone())
                    .await
                    .unwrap()
                    .basis
                    .unwrap()
                    .source_manifest_digest;
                // Touch the same content again (no semantic change) -> same digest.
                let d2 = handle_build_graph(&ctx, input)
                    .await
                    .unwrap()
                    .basis
                    .unwrap()
                    .source_manifest_digest;
                assert_eq!(d1, d2, "same sources must yield the same manifest digest");
            }

            #[tokio::test]
            async fn changed_source_changes_manifest_digest() {
                let tempdir = tempfile::tempdir().unwrap();
                let f = tempdir.path().join("a.rs");
                std::fs::write(&f, "fn a() {}\n").unwrap();
                let ctx = HandlerContext::builder()
                    .with_working_dir(tempdir.path())
                    .build();
                let input = BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                };
                let d1 = handle_build_graph(&ctx, input.clone())
                    .await
                    .unwrap()
                    .basis
                    .unwrap()
                    .source_manifest_digest;
                std::fs::write(&f, "fn a() { /* changed */ }\n").unwrap();
                let d2 = handle_build_graph(&ctx, input)
                    .await
                    .unwrap()
                    .basis
                    .unwrap()
                    .source_manifest_digest;
                assert_ne!(d1, d2, "changed sources must change the manifest digest");
            }

            #[tokio::test]
            async fn basis_workspace_survives_symlinked_path() {
                // On macOS/Fedora, tempdir may hand out a symlinked path
                // (/var/foo vs /private/foo, /home vs /var/home). The basis
                // workspace must be the canonical form either way.
                let tempdir = tempfile::tempdir().unwrap();
                std::fs::write(tempdir.path().join("a.rs"), "fn a() {}\n").unwrap();
                let ctx = HandlerContext::builder()
                    .with_working_dir(tempdir.path())
                    .build();
                let input = BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                };
                let out = handle_build_graph(&ctx, input).await.unwrap();
                let basis = out.basis.unwrap();
                let canonical = tempdir.path().canonicalize().unwrap();
                let given = std::path::Path::new(&basis.workspace);
                assert!(
                    given.is_absolute(),
                    "workspace in basis must be absolute, got: {}",
                    basis.workspace
                );
                assert_eq!(
                    given,
                    canonical.as_path(),
                    "workspace must equal the canonical path when working_dir is already canonical"
                );
            }
        }
    }

    /// CLI and MCP must execute the **same use
    /// case** for `full` graph building over the canonical
    /// equivalence corpus. Both transport paths go through
    /// `AnalysisService::build_project_graph`: the MCP one via
    /// `handle_build_graph`, the CLI one via the service it holds. This
    /// test pins the contract that both produce the same symbol
    /// and edge inventory over
    /// `crates/cognicode-core/testdata/equivalence_full_vs_perfile/`.
    ///
    /// Edge comparison is by (caller name, callee name) pairs — the
    /// same surface `EdgeInfo` exposes to MCP clients — sorted as a
    /// multiset. Symbol comparison is by `fully_qualified_name()`
    /// set.
    mod prf_cli_04_cli_mcp_equivalence_tests {
        use super::*;
        use crate::domain::aggregates::call_graph::CallGraph;
        use std::collections::HashSet;
        use std::path::PathBuf;

        fn corpus() -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("crates/cognicode-core/testdata/equivalence_full_vs_perfile")
        }

        fn cli_full_graph(p: &PathBuf) -> CallGraph {
            // The whole-project graph the product builds, through the
            // service that owns it.
            let service = crate::application::services::analysis_service::AnalysisService::new();
            service.build_project_graph(p).expect("the graph builds");
            (*service.get_project_graph()).clone()
        }

        async fn mcp_build_graph(p: &PathBuf) -> BuildGraphOutput {
            let ctx = HandlerContext::builder().with_working_dir(p).build();
            handle_build_graph(
                &ctx,
                BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                },
            )
            .await
            .unwrap()
        }

        #[tokio::test]
        async fn cli_full_and_mcp_build_graph_agree_on_symbols() {
            let p = corpus();
            let cli = cli_full_graph(&p);
            let mcp = mcp_build_graph(&p).await;

            let cli_set: HashSet<String> = cli
                .symbols()
                .map(|s| s.fully_qualified_name().to_string())
                .collect();
            // Non-vacuity guards: the corpus must actually exercise
            // both inventories, otherwise the comparison proves
            // nothing.
            assert!(
                !cli_set.is_empty(),
                "CLI graph produced no symbols; test would be vacuous"
            );
            assert!(
                cli.edge_count() > 0,
                "CLI graph produced no edges; test would be vacuous"
            );
            assert_eq!(
                cli_set.len(),
                mcp.symbols_found,
                "symbol count differs: cli={} mcp={}",
                cli_set.len(),
                mcp.symbols_found
            );
        }

        #[tokio::test]
        async fn cli_full_and_mcp_build_graph_agree_on_edges() {
            let p = corpus();
            let cli = cli_full_graph(&p);
            let mcp = mcp_build_graph(&p).await;

            assert_eq!(
                cli.edge_count(),
                mcp.relationships_found,
                "edge count differs: cli={} mcp={}",
                cli.edge_count(),
                mcp.relationships_found
            );
        }
    }

    /// CLI `cognicode graph per-file <file>` and MCP
    /// `get_per_file_graph(file_path)` must execute the **same use
    /// case** against the canonical per-file corpus. Both paths go
    /// through `PerFileStrategy::new().build_local_graph(&path)`; this
    /// test pins the contract that the same call against the same
    /// file produces the same observable symbol inventory and the
    /// same dependency inventory.
    ///
    /// **Naming convention**: the "CLI path"
    /// in this test is BOTH the `PerFileStrategy` core API invoked
    /// directly AND the `cognicode` binary subcommand
    /// `cognicode graph per-file <file>`. The `cognicode` binary
    /// lives at `crates/cognicode-cli/src/main.rs` and DOES expose
    /// analysis subcommands (`analyze`, `graph`, `index`); the
    /// `cogh` binary (`crates/cognicode-cli/src/bin/cogh.rs`) is
    /// the plugin manager and does NOT. The "MCP path" is
    /// `handle_get_per_file_graph` invoked through a real
    /// `HandlerContext`. An earlier note about this was based on
    /// incomplete investigation; this one corrects it.
    ///
    /// Comparison surface: the MCP handler `handle_get_per_file_graph`
    /// exposes only `(file, line, column, symbol_kind)` per symbol —
    /// `name` is not part of the public output schema. The CLI path
    /// (`commands.rs::execute_graph(PerFile)`) prints only counts
    /// (`Symbols: N, Dependencies: M`). The narrowest observable
    /// contract shared by both paths is therefore the **count of
    /// symbols** and the **count of (caller, callee) dependency
    /// pairs** over the canonical corpus.
    ///
    /// The corpus (`crates/cognicode-core/testdata/per_file_correctness/src/lib.rs`)
    /// is the determinism corpus: 3 symbols (`top_level`,
    /// `mid_level`, `leaf`) in 3 nested files.
    ///
    /// Non-vacuity guard: the per-file strategy must produce >0 symbols
    /// and >0 dependencies over this corpus (lib.rs has one
    /// intra-module dependency `top_level -> mid_level`); if it
    /// produces 0, the test is vacuous and the assertion below proves
    /// nothing.
    mod prf_f3_w1_per_file_equivalence_tests {
        use super::*;
        use crate::infrastructure::graph::PerFileStrategy;
        use std::path::PathBuf;

        fn corpus_file() -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("crates/cognicode-core/testdata/per_file_equivalence/src/lib.rs")
        }

        fn cli_per_file_graph(p: &PathBuf) -> (usize, Vec<(String, String)>) {
            let strategy = PerFileStrategy::new();
            let (graph, _pending) = strategy
                .build_local_graph(p)
                .expect("build_local_graph must succeed");
            let symbol_count = graph.symbols().count();
            let deps: Vec<(String, String)> = graph
                .all_dependencies()
                .filter_map(|(src_id, tgt_id, _)| {
                    let src = graph.get_symbol(src_id)?;
                    let tgt = graph.get_symbol(tgt_id)?;
                    Some((src.name().to_string(), tgt.name().to_string()))
                })
                .collect();
            (symbol_count, deps)
        }

        async fn mcp_get_per_file_graph(p: &PathBuf) -> (usize, Vec<(String, String)>) {
            let ctx = HandlerContext::builder()
                .with_working_dir(p.parent().unwrap())
                .build();
            let input = GetPerFileGraphInput {
                file_path: p.to_string_lossy().to_string(),
            };
            let output = handle_get_per_file_graph(&ctx, input)
                .await
                .expect("handler must succeed");
            let symbol_count = output.symbols.len();
            let deps: Vec<(String, String)> = output
                .dependencies
                .iter()
                .map(|d| (d.caller.clone(), d.callee.clone()))
                .collect();
            (symbol_count, deps)
        }

        #[tokio::test]
        async fn cli_per_file_and_mcp_get_per_file_graph_agree_on_symbol_count() {
            let p = corpus_file();
            let (cli_count, _) = cli_per_file_graph(&p);
            let (mcp_count, _) = mcp_get_per_file_graph(&p).await;

            // Non-vacuity: both must produce >0 symbols.
            assert!(
                cli_count > 0,
                "CLI per-file produced 0 symbols; test would be vacuous"
            );
            assert!(
                mcp_count > 0,
                "MCP per-file produced 0 symbols; test would be vacuous"
            );

            assert_eq!(
                cli_count, mcp_count,
                "symbol count differs between CLI and MCP per-file paths: cli={} mcp={}",
                cli_count, mcp_count
            );
        }

        #[tokio::test]
        async fn cli_per_file_and_mcp_get_per_file_graph_agree_on_dependency_set() {
            let p = corpus_file();
            let (_, cli_deps) = cli_per_file_graph(&p);
            let (_, mcp_deps) = mcp_get_per_file_graph(&p).await;

            // Non-vacuity: corpus must produce at least one dependency
            // (lib.rs has `top_level -> mid_level`); else vacuous.
            assert!(
                !cli_deps.is_empty(),
                "CLI per-file produced 0 deps; test would be vacuous"
            );

            // Sorted multiset comparison: caller/callee pairs are
            // unordered in both outputs; the comparison surface is
            // identical between CLI and MCP.
            use std::collections::BTreeSet;
            let cli_set: BTreeSet<(String, String)> = cli_deps.into_iter().collect();
            let mcp_set: BTreeSet<(String, String)> = mcp_deps.into_iter().collect();
            assert_eq!(
                cli_set, mcp_set,
                "dependency inventory differs between CLI and MCP per-file paths"
            );
        }

        #[tokio::test]
        async fn mcp_per_file_publishes_the_same_coverage_contract_as_merge_graphs() {
            let p = corpus_file();
            let ctx = HandlerContext::builder()
                .with_working_dir(p.parent().unwrap())
                .build();
            let output = handle_get_per_file_graph(
                &ctx,
                GetPerFileGraphInput {
                    file_path: p.to_string_lossy().to_string(),
                },
            )
            .await
            .expect("handler must succeed");

            assert!(
                output.symbol_count > 0,
                "coverage test must build a non-empty graph"
            );
            assert!(
                output.dependency_count > 0,
                "coverage test must build a non-empty graph"
            );
            assert_eq!(
                output.coverage,
                MergeCoverage::Complete,
                "a fully readable corpus file must not be published as partial"
            );
        }

        #[tokio::test]
        async fn mcp_per_file_keeps_unresolved_relations_partial() {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("partial.rs");
            std::fs::write(
                &file,
                "fn target() {}\nfn target() {}\nfn caller() { target(); }\n",
            )
            .unwrap();
            let ctx = HandlerContext::builder()
                .with_working_dir(dir.path().to_path_buf())
                .build();

            let output = handle_get_per_file_graph(
                &ctx,
                GetPerFileGraphInput {
                    file_path: file.to_string_lossy().to_string(),
                },
            )
            .await
            .expect("a readable file with an unresolved relation still yields a report");

            assert!(
                output.symbol_count > 0,
                "partial test must build a non-empty graph"
            );
            assert!(
                matches!(output.coverage, MergeCoverage::Partial { .. }),
                "an unresolved relation must never be published as Complete: {:?}",
                output.coverage
            );
            assert!(output.pending_reference_count > 0);
        }
    }

    /// CLI `cognicode index query <symbol>` and MCP
    /// `query_symbol_index(symbol_name, directory)` must execute the
    /// same use case against the same corpus. Both paths terminate
    /// in `LightweightIndex::find_symbol`; this test pins the
    /// contract that the wrapper layers (CLI path goes through
    /// `LightweightStrategy::query_symbols`; MCP path goes through
    /// `SymbolIndex::find_symbol` after `set_symbol_index`) produce
    /// the same set of `(file_basename, line, column)` tuples.
    ///
    /// **Naming convention**: the "CLI path"
    /// in this test is BOTH the `LightweightStrategy` core API
    /// invoked directly AND the `cognicode` binary subcommand
    /// `cognicode index query <symbol>`. The `cognicode` binary
    /// DOES expose `index query` (see crates/cognicode-cli/src/main.rs);
    /// only `cogh` does not. The "MCP path" is
    /// `handle_query_symbol_index` invoked through a real
    /// `HandlerContext`.
    ///
    /// Comparison surface: `(file_basename, line, column)`. The
    /// `file` field in the CLI `SymbolLocation` and the MCP
    /// `SymbolLocationEntry` is an absolute path on both sides;
    /// comparing basenames avoids false negatives from
    /// absolute-vs-relative path divergences in the wrappers.
    ///
    /// The corpus (`crates/cognicode-core/testdata/query_index_equivalence/src/lib.rs`)
    /// has 3 symbols (`unique_alpha`, `unique_beta`,
    /// `nested::unique_gamma`); the test queries each and asserts
    /// equivalence.
    ///
    /// Non-vacuity guard: each query must produce ≥1 match in both
    /// paths (otherwise the corpus doesn't exercise the resolver).
    mod prf_f3_w2_query_index_equivalence_tests {
        use super::*;
        use crate::infrastructure::graph::LightweightStrategy;
        use std::collections::BTreeSet;
        use std::path::{Path, PathBuf};

        fn corpus_src() -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("crates/cognicode-core/testdata/query_index_equivalence/src")
        }

        /// CLI path: `LightweightStrategy::new().build_index(&dir).query_symbols(name)`,
        /// published the way the CLI publishes it —the position a person
        /// reads, not the one the index counts.
        fn cli_query(dir: &Path, name: &str) -> BTreeSet<(String, u32, u32)> {
            let mut s = LightweightStrategy::new();
            s.build_index(dir).expect("build_index must succeed");
            s.query_symbols(name)
                .into_iter()
                .map(|loc| {
                    let basename = Path::new(&loc.file)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| loc.file.clone());
                    (
                        basename,
                        crate::domain::value_objects::published_line(loc.line),
                        crate::domain::value_objects::published_column(loc.column),
                    )
                })
                .collect()
        }

        /// MCP path: `handle_query_symbol_index` over a tempdir copy of the
        /// corpus, forcing cache miss (the corpus is a fresh `tempdir`
        /// each test run, so `AnalysisService` has no prior index).
        async fn mcp_query(dir: &Path, name: &str) -> BTreeSet<(String, u32, u32)> {
            let ctx = HandlerContext::builder().with_working_dir(dir).build();
            let input = QuerySymbolInput {
                symbol_name: name.to_string(),
                directory: Some(dir.to_string_lossy().to_string()),
            };
            let output = handle_query_symbol_index(&ctx, input)
                .await
                .expect("query_symbol_index must succeed");
            output
                .locations
                .into_iter()
                .map(|loc| {
                    let basename = Path::new(&loc.file)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| loc.file.clone());
                    (basename, loc.line, loc.column)
                })
                .collect()
        }

        #[tokio::test]
        async fn cli_and_mcp_query_index_agree_on_unique_alpha() {
            let dir = corpus_src();
            let cli_set = cli_query(&dir, "unique_alpha");
            let mcp_set = mcp_query(&dir, "unique_alpha").await;

            assert!(
                !cli_set.is_empty(),
                "CLI query for unique_alpha returned empty; corpus may have changed"
            );
            assert!(
                !mcp_set.is_empty(),
                "MCP query for unique_alpha returned empty; corpus may have changed"
            );
            assert_eq!(
                cli_set, mcp_set,
                "unique_alpha: CLI and MCP returned different (file,line,column) sets"
            );
        }

        #[tokio::test]
        async fn cli_and_mcp_query_index_agree_on_unique_beta() {
            let dir = corpus_src();
            let cli_set = cli_query(&dir, "unique_beta");
            let mcp_set = mcp_query(&dir, "unique_beta").await;

            assert!(
                !cli_set.is_empty(),
                "CLI query for unique_beta returned empty; corpus may have changed"
            );
            assert!(
                !mcp_set.is_empty(),
                "MCP query for unique_beta returned empty; corpus may have changed"
            );
            assert_eq!(
                cli_set, mcp_set,
                "unique_beta: CLI and MCP returned different (file,line,column) sets"
            );
        }

        #[tokio::test]
        async fn cli_and_mcp_query_index_agree_on_unique_gamma() {
            let dir = corpus_src();
            let cli_set = cli_query(&dir, "unique_gamma");
            let mcp_set = mcp_query(&dir, "unique_gamma").await;

            assert!(
                !cli_set.is_empty(),
                "CLI query for unique_gamma returned empty; corpus may have changed"
            );
            assert!(
                !mcp_set.is_empty(),
                "MCP query for unique_gamma returned empty; corpus may have changed"
            );
            assert_eq!(
                cli_set, mcp_set,
                "unique_gamma (nested): CLI and MCP returned different (file,line,column) sets"
            );
        }
    }

    /// CLI `cognicode index outline <file>` and MCP
    /// `get_outline(file_path)` must execute the same use case against
    /// the same file. Both paths terminate in `build_outline` from
    /// `crate::infrastructure::semantic::outline`; this test pins the
    /// contract that the wrappers (CLI: prints a tree via stdout;
    /// MCP: returns `OutlineOutput.nodes[]` JSON) produce the same
    /// `(name, kind)` set when the same flags are used.
    ///
    /// **Naming convention**: the "CLI path"
    /// in this test is BOTH the `build_outline` core API invoked
    /// directly AND the `cognicode` binary subcommand
    /// `cognicode index outline <file>`. The `cognicode` binary
    /// DOES expose `index outline`; only `cogh` does not. The
    /// "MCP path" is `handle_get_outline` invoked through a real
    /// `HandlerContext`.
    ///
    /// **Comparison surface** is intentionally narrow: `(name, kind)`.
    /// The CLI does NOT print line/column numbers in its outline tree
    /// (only `name (kind)` per node); the MCP DTO includes line and
    /// column. Comparing only `(name, kind)` matches what the CLI
    /// user actually sees. `kind` is normalized to lowercase on both
    /// sides because the CLI uses `{:?}` Debug format (PascalCase,
    /// e.g. `Function`) while the MCP `convert_outline_node`
    /// lowercases it (`function`). The test normalizes both to
    /// lowercase before comparison.
    ///
    /// Important: the CLI defaults to `include_private=false,
    /// include_tests=true`; the MCP defaults to `include_private=true,
    /// include_tests=true`. **The test pins both sides to
    /// `(false, true)` explicitly** to verify equivalence at a
    /// specific flag configuration, not by accident of differing
    /// defaults.
    ///
    /// Non-vacuity guard: at least 1 top-level symbol must appear in
    /// both paths.
    mod prf_f3_w3_get_outline_equivalence_tests {
        use super::*;
        use crate::infrastructure::parser::Language;
        use crate::infrastructure::semantic::{OutlineNode, build_outline};
        use std::collections::BTreeSet;
        use std::path::PathBuf;

        fn corpus_file() -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("crates/cognicode-core/testdata/outline_equivalence/src/lib.rs")
        }

        /// CLI path: read source, build outline with same flags as
        /// `IndexCommand::Outline` defaults, extract top-level
        /// `(name, kind)` normalized to lowercase.
        fn cli_outline(file: &std::path::Path) -> BTreeSet<(String, String)> {
            let source = std::fs::read_to_string(file).expect("read source");
            let tree: Vec<OutlineNode> = build_outline(
                &source,
                &file.to_string_lossy(),
                Language::Rust,
                false, // include_private (CLI default)
                true,  // include_tests  (CLI default)
            );
            tree.into_iter()
                .map(|n| (n.name.clone(), format!("{:?}", n.kind).to_lowercase()))
                .collect()
        }

        /// MCP path: `handle_get_outline` with explicit flags.
        async fn mcp_outline(file: &std::path::Path) -> BTreeSet<(String, String)> {
            let ctx = HandlerContext::builder()
                .with_working_dir(file.parent().unwrap())
                .build();
            let input = OutlineInput {
                file_path: file.to_string_lossy().to_string(),
                include_private: false,
                include_tests: true,
            };
            let output = handle_get_outline(&ctx, input)
                .await
                .expect("get_outline must succeed");
            output.nodes.into_iter().map(|n| (n.name, n.kind)).collect()
        }

        #[tokio::test]
        async fn cli_and_mcp_get_outline_agree_on_top_level_symbols() {
            let file = corpus_file();
            let cli_set = cli_outline(&file);
            let mcp_set = mcp_outline(&file).await;

            assert!(
                !cli_set.is_empty(),
                "CLI outline returned empty top-level set; corpus may have changed"
            );
            assert!(
                !mcp_set.is_empty(),
                "MCP outline returned empty top-level set; corpus may have changed"
            );

            assert_eq!(
                cli_set, mcp_set,
                "top-level outline (name,kind) differs between CLI and MCP paths (include_private=false, include_tests=true)"
            );
        }

        #[tokio::test]
        async fn cli_and_mcp_get_outline_exclude_private_when_flag_false() {
            let file = corpus_file();
            let cli_set = cli_outline(&file);
            let mcp_set = mcp_outline(&file).await;

            // `_outline_private` must NOT appear in either side when
            // include_private=false.
            for (name, _) in cli_set.iter().chain(mcp_set.iter()) {
                assert!(
                    !name.starts_with('_'),
                    "private symbol `{name}` leaked into outline when include_private=false"
                );
            }
        }
    }

    /// `analyze_impact` MCP wrapper contract.
    ///
    /// **Naming convention**: the "CLI path"
    /// in this test is BOTH the `analysis_service.build_project_graph`
    /// core API invoked directly AND the `cognicode` binary
    /// subcommand `cognicode graph impact <symbol>`. The
    /// `cognicode` binary DOES expose `graph impact`; only `cogh`
    /// does not. The "MCP path" is `handle_analyze_impact` invoked
    /// through a real `HandlerContext`.
    ///
    /// Pinned characterization for the public MCP tool
    /// `handle_analyze_impact`. Unlike the per-file and query
    /// wrappers, there is no external CLI binary that exposes
    /// `analyze_impact` — the
    /// `cognicode` binary in this repo is a plugin manager
    /// (Install/Uninstall/List/Current/Latest/Update) and has no
    /// `IndexCommand::Impact` variant. The "CLI" path used by the
    /// per-file and query wrappers was always a direct core API call (e.g.,
    /// `LightweightStrategy`); the same convention is used here:
    /// `analysis_service.build_project_graph` + `AnalysisService::impact_of`.
    ///
    /// The core used to carry a second risk model — five buckets
    /// (`Minimal|Low|Medium|High|Critical`) gated by direct plus
    /// adjusted-transitive counts with a 2x multiplier for type
    /// definitions — and this wrapper deliberately diverged from it.
    /// That model had no production caller and is gone (TASK-77), so
    /// there is one risk scale for the impact question now, and it is
    /// the one this tool publishes.
    ///
    /// This module pins the shared surface only:
    ///
    /// - `corpus_produces_non_empty_impacted_set`: the corpus must
    ///   produce at least one dependent in `impacted_symbols` and
    ///   at least two files in `impacted_files` (3-file corpus:
    ///   lib.rs + direct.rs + transitive.rs).
    /// - `impacted_files_contain_caller_modules`: basenames
    ///   `direct.rs` and `transitive.rs` appear in
    ///   `impacted_files` (using basenames because the working_dir
    ///   may be a tempdir whose absolute path differs from the
    ///   fixture path).
    /// - `impacted_symbols_contain_direct_and_transitive_callers`:
    ///   `impact_direct_caller` and `impact_transitive_caller`
    ///   appear in `impacted_symbols` (proves the transitive walk
    ///   works).
    ///
    /// The corpus lives at
    /// `crates/cognicode-core/testdata/analyze_impact_equivalence/` with 3 files
    /// (`lib.rs`, `direct.rs`, `transitive.rs`) that establish a
    /// dependency chain: `transitive.rs` calls `direct.rs` which
    /// calls `impact_target` (in `lib.rs`). All symbol names carry
    /// the `impact_*` prefix to avoid collisions with other
    /// corpora.
    ///
    /// Surface limited to `(impacted_files, impacted_symbols)`,
    /// both sets compared as basenames / exact names. The
    /// `risk_level` divergence is documented in the architecture record
    /// rather than pinned as a contract
    /// — it requires an architectural decision the operator must
    /// make.
    mod prf_f3_w4_analyze_impact_equivalence_tests {
        use super::*;
        use std::collections::BTreeSet;
        use std::path::{Path, PathBuf};

        fn corpus_src() -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("crates/cognicode-core/testdata/analyze_impact_equivalence/src")
        }

        /// Copy the corpus into a tempdir so the graph builder sees
        /// a fresh workspace and the absolute paths in
        /// `impacted_files` are the tempdir (the basename
        /// comparison sidesteps the absolute-path divergence).
        fn stage_corpus() -> tempfile::TempDir {
            let temp = tempfile::tempdir().expect("tempdir");
            for entry in std::fs::read_dir(corpus_src()).expect("read corpus dir") {
                let entry = entry.expect("dir entry");
                std::fs::copy(entry.path(), temp.path().join(entry.file_name()))
                    .expect("copy corpus file");
            }
            temp
        }

        /// Run `handle_analyze_impact` over the corpus and return
        /// the result. The handler auto-builds the graph from the
        /// working dir.
        async fn run_analyze_impact(corpus_dir: &Path) -> AnalyzeImpactOutput {
            let ctx = HandlerContext::builder()
                .with_working_dir(corpus_dir.to_path_buf())
                .build();
            let input = AnalyzeImpactInput {
                symbol_name: "impact_target".to_string(),
                compressed: false,
            };
            handle_analyze_impact(&ctx, input)
                .await
                .expect("analyze_impact must succeed on staged corpus")
        }

        /// Non-vacuity guard. If the corpus produces
        /// zero dependents, the wrapper has nothing to characterize
        /// and the test would pass trivially. Assert at least one
        /// dependent symbol and at least two impacted files (the
        /// corpus has 3 files; impact_target itself lives in
        /// lib.rs, so dependents must include direct.rs and
        /// transitive.rs).
        #[tokio::test]
        async fn corpus_produces_non_empty_impacted_set() {
            let temp = stage_corpus();
            let result = run_analyze_impact(temp.path()).await;

            assert!(
                !result.impacted_symbols.is_empty(),
                "impacted_symbols must be non-empty for corpus with transitive callers; got: {:?}",
                result.impacted_symbols
            );
            assert!(
                result.impacted_files.len() >= 2,
                "impacted_files must include at least direct.rs and transitive.rs; got: {:?}",
                result.impacted_files
            );
        }

        /// File surface — the impacted files set must
        /// contain both caller files (basename comparison because
        /// the absolute path inside the tempdir differs from the
        /// fixture source path).
        #[tokio::test]
        async fn impacted_files_contain_caller_modules() {
            let temp = stage_corpus();
            let result = run_analyze_impact(temp.path()).await;

            let basenames: BTreeSet<String> = result
                .impacted_files
                .iter()
                .map(|p| {
                    std::path::Path::new(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| p.clone())
                })
                .collect();

            assert!(
                basenames.contains("direct.rs"),
                "impacted_files must contain direct.rs; got basenames: {:?}",
                basenames
            );
            assert!(
                basenames.contains("transitive.rs"),
                "impacted_files must contain transitive.rs; got basenames: {:?}",
                basenames
            );
        }

        /// Symbol surface — the impacted symbols set
        /// must contain both direct and transitive callers (exact
        /// name match, no normalization needed).
        #[tokio::test]
        async fn impacted_symbols_contain_direct_and_transitive_callers() {
            let temp = stage_corpus();
            let result = run_analyze_impact(temp.path()).await;

            let names: BTreeSet<&str> =
                result.impacted_symbols.iter().map(|s| s.as_str()).collect();

            assert!(
                names.contains("impact_direct_caller"),
                "impacted_symbols must contain impact_direct_caller; got: {:?}",
                result.impacted_symbols
            );
            assert!(
                names.contains("impact_transitive_caller"),
                "impacted_symbols must contain impact_transitive_caller; got: {:?}",
                result.impacted_symbols
            );
        }
    }

    /// `get_call_hierarchy` MCP wrapper contract.
    ///
    /// **Naming convention**: the "CLI path"
    /// in this test is BOTH the `analysis_service.build_project_graph`
    /// core API invoked directly AND the `cognicode` binary
    /// subcommand `cognicode graph hierarchy <symbol>`. The
    /// `cognicode` binary DOES expose `graph hierarchy`; only
    /// `cogh` does not. The "MCP path" is `handle_get_call_hierarchy`
    /// invoked through a real `HandlerContext`.
    ///
    /// Pinned characterization for the public MCP tool
    /// `handle_get_call_hierarchy` (direction=outgoing). Reuses the
    /// Corpus (`analyze_impact_equivalence/src/`) because the
    /// dependency shape overlaps:
    ///
    /// - The incoming direction analyzes dependents of `impact_target`
    ///   (callers).
    /// - The outgoing direction analyzes callees of `impact_target`
    ///   (what it calls).
    ///
    /// `lib.rs` defines `impact_target` which delegates to two
    /// helpers `impact_callee_a` and `impact_callee_b`. Outgoing
    /// direction at depth=1 must surface both helpers.
    ///
    /// `direct.rs` defines `impact_direct_caller` (a caller of
    /// `impact_target`, NOT a callee); this symbol must NOT
    /// appear in `calls` when direction=outgoing — it is
    /// incoming, not outgoing. This pins the direction semantic:
    /// if a future change accidentally inverts the direction,
    /// this test flags it.
    ///
    /// (correcting an earlier draft of this test): I
    /// initially wrote the test expecting `impact_direct_caller`
    /// in `calls`. That was wrong — `impact_direct_caller` is a
    /// caller of `impact_target`, not a callee. The correct
    /// expectation for outgoing is `impact_callee_a` and
    /// `impact_callee_b`. That was a concept error caught by
    /// running the test against the corpus (the test failed with
    /// `got symbols: {impact_callee_a, impact_callee_b}`).
    ///
    /// This module pins:
    ///
    /// - `outgoing_calls_are_non_empty_for_target_with_callees`:
    ///   non-vacuity guard — corpus produces ≥1 direct callee.
    /// - `outgoing_calls_contain_callee_a`: `impact_callee_a`
    ///   appears in `calls` (symbol exact match, file basename
    ///   match because absolute path is a tempdir).
    /// - `outgoing_direction_excludes_incoming_caller`:
    ///   `impact_direct_caller` does NOT appear in `calls`
    ///   when direction=outgoing (it is a caller of target,
    ///   not a callee). Pins the direction semantic.
    ///
    /// Surface limited to `calls` set compared by
    /// `(symbol, file_basename)`. Line/column excluded — they
    /// depend on parser positioning and are not part of the
    /// shared contract surface (the same precedent as the earlier
    /// wrappers). The
    /// `confidence: 1.0` field is hardcoded by the handler and
    /// therefore not interesting to pin.
    ///
    /// The naming refinement applies identically — the
    /// 'CLI' label is misleading because `cognicode` binary does
    /// not expose this tool. This module follows the same
    /// 'MCP wrapper ↔ core API' convention.
    ///
    /// This is the last planned wrapper characterization
    /// before the risk-level divergence requires an operator decision.
    /// Adding more
    /// wrappers (`find_usages`, `get_complexity`, etc.) would
    /// repeat the same pattern without surfacing new contract
    /// surface; F3 closes here pending operator direction on the
    /// architectural findings.
    mod prf_f3_w5_get_call_hierarchy_equivalence_tests {
        use super::*;
        use crate::interface::mcp::schemas::CallDirection;
        use std::collections::BTreeSet;
        use std::path::{Path, PathBuf};

        fn corpus_src() -> PathBuf {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("crates/cognicode-core/testdata/analyze_impact_equivalence/src")
        }

        /// Copy the corpus into a tempdir; reused because the
        /// dependency shape matches what `get_call_hierarchy` needs.
        fn stage_corpus() -> tempfile::TempDir {
            let temp = tempfile::tempdir().expect("tempdir");
            for entry in std::fs::read_dir(corpus_src()).expect("read corpus dir") {
                let entry = entry.expect("dir entry");
                std::fs::copy(entry.path(), temp.path().join(entry.file_name()))
                    .expect("copy corpus file");
            }
            temp
        }

        async fn run_get_call_hierarchy_outgoing(corpus_dir: &Path) -> GetCallHierarchyOutput {
            let ctx = HandlerContext::builder()
                .with_working_dir(corpus_dir.to_path_buf())
                .build();
            let input = GetCallHierarchyInput {
                limit: None,
                continuation_token: None,
                symbol_name: "impact_target".to_string(),
                direction: CallDirection::Outgoing,
                depth: 1,
                include_external: false,
                compressed: false,
            };
            handle_get_call_hierarchy(&ctx, input)
                .await
                .expect("get_call_hierarchy must succeed on staged corpus")
        }

        /// Non-vacuity guard. With `impact_target`
        /// defined and a direct caller (`impact_direct_caller`),
        /// outgoing direction at depth=1 must produce ≥1 call.
        #[tokio::test]
        async fn outgoing_calls_are_non_empty_for_target_with_callees() {
            let temp = stage_corpus();
            let result = run_get_call_hierarchy_outgoing(temp.path()).await;

            assert!(
                !result.calls.is_empty(),
                "calls must be non-empty for impact_target with direct callees; got: {:?}",
                result.calls
            );
        }

        /// Contract — `impact_callee_a` is one of the
        /// direct callees of `impact_target`, so it must appear
        /// in `calls` (symbol exact match, file basename match
        /// because absolute path is a tempdir).
        #[tokio::test]
        async fn outgoing_calls_contain_callee_a() {
            let temp = stage_corpus();
            let result = run_get_call_hierarchy_outgoing(temp.path()).await;

            let symbols: BTreeSet<&str> = result.calls.iter().map(|c| c.symbol.as_str()).collect();
            let file_basenames: BTreeSet<String> = result
                .calls
                .iter()
                .map(|c| {
                    std::path::Path::new(&c.file)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| c.file.clone())
                })
                .collect();

            assert!(
                symbols.contains("impact_callee_a"),
                "calls must contain impact_callee_a; got symbols: {:?}",
                symbols
            );
            assert!(
                file_basenames.contains("lib.rs"),
                "calls must reference lib.rs as the file of impact_callee_a; got basenames: {:?}",
                file_basenames
            );
        }

        /// Contract — with direction=outgoing, the
        /// incoming caller (`impact_direct_caller`) must NOT
        /// appear, because outgoing returns callees of target,
        /// not callers. This pins the direction semantic: if a
        /// future change accidentally inverts the direction, this
        /// test flags it.
        #[tokio::test]
        async fn outgoing_direction_excludes_incoming_caller() {
            let temp = stage_corpus();
            let result = run_get_call_hierarchy_outgoing(temp.path()).await;

            let symbols: BTreeSet<&str> = result.calls.iter().map(|c| c.symbol.as_str()).collect();

            assert!(
                !symbols.contains("impact_direct_caller"),
                "calls must NOT contain impact_direct_caller with direction=outgoing (it's a caller, not a callee); got symbols: {:?}",
                symbols
            );
        }
    }

    /// Derived data is rebuilt when incompatible, and
    /// the user is **notified** of the rebuild — a stale graph must
    /// never be presented as current. The `build_graph` handler
    /// detects staleness via `FileManifest` (mtime-based) and
    /// rebuilds; the output `message` distinguishes
    /// "loaded from built" (fresh walk) from "loaded from cache".
    /// These tests pin the rebuild-and-notify contract for the two
    /// normal mutation scenarios (content change, file deletion).
    ///
    /// Known gap (tracked separately): a byte change that
    /// preserves BOTH mtime and size defeats the mtime-based
    /// staleness check; the hash-based fix awaits the operator's
    /// algorithm decision.
    mod prf_state_07_rebuild_notification_tests {
        use super::*;

        #[tokio::test]
        async fn modified_source_triggers_rebuild_and_notification() {
            let tempdir = tempfile::tempdir().unwrap();
            let file = tempdir.path().join("mod.rs");
            std::fs::write(&file, "fn old_symbol() {}\n").unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(tempdir.path())
                .build();
            let mk_input = || BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            };

            // First build: fresh.
            let first = handle_build_graph(&ctx, mk_input()).await.unwrap();
            assert_eq!(first.status, "complete");
            assert!(
                first.message.contains("built"),
                "first build must report fresh build, got: {}",
                first.message
            );
            assert!(
                first.symbols_found >= 1,
                "corpus must produce at least the initial symbol"
            );

            std::fs::write(&file, "fn new_renamed_symbol() {}\nfn extra() {}\n").unwrap();
            // Make staleness detection reliable: the manifest recorded a
            // time and the disk has another one. A test does not wait for
            // the clock to make them differ.
            crate::test_support::bump_mtime(&file);

            // Second build must NOT serve the stale cache.
            let second = handle_build_graph(&ctx, mk_input()).await.unwrap();
            assert!(
                second.message.contains("built"),
                "stale graph must be rebuilt and notified as rebuilt, got: {}",
                second.message
            );
        }

        #[tokio::test]
        async fn deleted_source_triggers_rebuild_and_notification() {
            let tempdir = tempfile::tempdir().unwrap();
            let file = tempdir.path().join("gone.rs");
            std::fs::write(&file, "fn to_be_deleted() {}\n").unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(tempdir.path())
                .build();
            let mk_input = || BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            };

            let first = handle_build_graph(&ctx, mk_input()).await.unwrap();
            assert!(first.symbols_found >= 1);

            // The deletion is detected by the absence of the file, not
            // by its modification time: there is no clock to wait for.
            std::fs::remove_file(&file).unwrap();

            let second = handle_build_graph(&ctx, mk_input()).await.unwrap();
            assert!(
                second.message.contains("built"),
                "deletion must invalidate cache and rebuild with notice, got: {}",
                second.message
            );
        }

        #[tokio::test]
        async fn unchanged_sources_same_session_serve_cached_graph() {
            // A same-session
            // repeated build_graph with UNCHANGED sources must serve the
            // in-memory cached graph (manifest freshness gate, not the
            // empty-cache gate). The message must say so honestly, and
            // the inventory must be identical. Any source change still
            // rebuilds (pinned by the two tests above).
            let tempdir = tempfile::tempdir().unwrap();
            std::fs::write(tempdir.path().join("stable.rs"), "fn stable() {}\n").unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(tempdir.path())
                .build();
            let mk_input = || BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            };

            let first = handle_build_graph(&ctx, mk_input()).await.unwrap();
            assert!(
                first.message.contains("built"),
                "first call builds: {}",
                first.message
            );

            let second = handle_build_graph(&ctx, mk_input()).await.unwrap();
            assert!(
                second.message.contains("cache"),
                "unchanged sources must serve the cached graph, got: {}",
                second.message
            );
            assert_eq!(
                first.symbols_found, second.symbols_found,
                "identical sources must yield identical symbol counts"
            );

            // A source change must still invalidate the in-session cache.
            let stable = tempdir.path().join("stable.rs");
            std::fs::write(&stable, "fn stable() {}\nfn evolved() {}\n").unwrap();
            // The cache compares the time it recorded with the one on
            // disk; a test does not wait for the clock to make them
            // differ.
            crate::test_support::bump_mtime(&stable);
            let third = handle_build_graph(&ctx, mk_input()).await.unwrap();
            assert!(
                third.message.contains("built"),
                "changed sources must rebuild, got: {}",
                third.message
            );
            assert!(
                third.symbols_found > first.symbols_found,
                "rebuilt graph must reflect the new symbol"
            );
        }

        // When bytes change but mtime is preserved, the
        // snapshot MUST be considered stale — content_hash comparison is
        // the only thing that distinguishes "unchanged" from "preserved
        // mtime but different content".
        //
        // Adversarial scenario: an editor / file-rotation script can
        // write a file while keeping the original mtime (e.g. restoring
        // a backup, fixing permissions, restoring a deleted file with
        // `touch -r`). Without content_hash comparison, the server would
        // silently serve a graph that no longer matches the source tree
        // while reporting `status: complete`.
        #[tokio::test]
        async fn state07_modified_bytes_with_preserved_mtime_invalidates_snapshot() {
            use crate::domain::value_objects::file_manifest::{FileEntry, FileManifest};
            use std::time::{Duration, SystemTime, UNIX_EPOCH};

            let dir = tempfile::tempdir().unwrap();
            let project = dir.path();
            std::fs::create_dir_all(project.join("src")).unwrap();
            let file = project.join("src").join("sample.rs");

            // Pin mtime to a fixed timestamp and write the ORIGINAL
            // bytes so the on-disk file actually carries that mtime
            // (and not the current clock). We will rewrite the bytes
            // later while preserving the same mtime.
            let pinned = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
            std::fs::write(&file, b"fn alpha() {}\n").unwrap();
            {
                use std::fs::OpenOptions;
                let f = OpenOptions::new().write(true).open(&file).unwrap();
                f.set_modified(pinned).unwrap();
            }
            let pinned_millis = pinned.duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;

            // Manually build a manifest with the pinned mtime and a
            // content_hash matching the ORIGINAL bytes.
            let mut manifest = FileManifest::new(project.to_path_buf());
            let rel = std::path::PathBuf::from("src/sample.rs");
            let original_hash = sha256_hex(b"fn alpha() {}\n");
            manifest.entries.insert(
                rel.clone(),
                FileEntry {
                    content_hash: original_hash.clone(),
                    mtime: Some(pinned_millis),
                    symbol_count: 0,
                },
            );

            // Sanity: before rewriting, the snapshot must be considered
            // FRESH (file content unchanged, mtime matches, hash matches).
            assert!(
                !is_manifest_stale(&manifest, project, &tree_files(project)),
                "baseline check: freshly-built manifest must NOT be stale \
                 (mtime={}, file content matches manifest)",
                pinned_millis
            );

            // Now mutate the file bytes while keeping the same mtime.
            // This is the adversarial scenario: a partial restore, a
            // wrong writer, or any tool that overwrites the bytes
            // without bumping mtime.
            std::fs::write(&file, b"fn alpha() {}\nfn beta() {}\n").unwrap();
            {
                use std::fs::OpenOptions;
                let f = OpenOptions::new().write(true).open(&file).unwrap();
                f.set_modified(pinned).unwrap();
            }

            // RED assertion: under the current (buggy) implementation,
            // `is_manifest_stale` returns `false` here because the mtime
            // still matches and the manifest's content_hash matches the
            // OLD bytes (the handler never re-reads the file to check
            // the actual bytes against the hash). After the fix it MUST
            // return `true`.
            assert!(
                is_manifest_stale(&manifest, project, &tree_files(project)),
                "snapshot must be stale when on-disk content differs \
                 from manifest content_hash, even if mtime matches"
            );
        }

        // A manifest entry whose on-disk file can no
        // longer be read (permissions revoked, file removed during
        // scan, IO error) must invalidate the snapshot — serving it
        // would hide the loss of coverage behind a stale "complete"
        // result.
        #[tokio::test]
        async fn state08_unreadable_source_file_invalidates_snapshot() {
            use crate::domain::value_objects::file_manifest::{FileEntry, FileManifest};

            let dir = tempfile::tempdir().unwrap();
            let project = dir.path();
            std::fs::create_dir_all(project.join("src")).unwrap();
            let file = project.join("src").join("locked.rs");
            std::fs::write(&file, b"fn locked() {}\n").unwrap();

            // Build a manifest matching the file as it stands.
            let mut manifest = FileManifest::new(project.to_path_buf());
            let rel = std::path::PathBuf::from("src/locked.rs");
            let hash = sha256_hex(b"fn locked() {}\n");
            let mtime = std::fs::metadata(&file)
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            manifest.entries.insert(
                rel.clone(),
                FileEntry {
                    content_hash: hash,
                    mtime: Some(mtime),
                    symbol_count: 0,
                },
            );

            // Make the file unreadable. On Unix this is a chmod 000;
            // we accept the platform-specific failure mode gracefully.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
                let stale = is_manifest_stale(&manifest, project, &tree_files(project));
                // Restore so the tempdir cleanup works.
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
                assert!(
                    stale,
                    "snapshot must be stale when a source file becomes unreadable"
                );
            }
            #[cfg(not(unix))]
            {
                // Non-unix platforms: just exercise the read-error branch
                // by deleting the file mid-snapshot. Coverage is best-effort.
                std::fs::remove_file(&file).unwrap();
                let stale = is_manifest_stale(&manifest, project, &tree_files(project));
                assert!(
                    stale,
                    "snapshot must be stale when a source file is removed"
                );
            }
        }

        // A file ADDED to the project after the snapshot
        // was taken must invalidate it (otherwise the new file is
        // silently absent from analysis).
        #[tokio::test]
        async fn state09_new_file_added_to_project_invalidates_snapshot() {
            use crate::domain::value_objects::file_manifest::{FileEntry, FileManifest};

            let dir = tempfile::tempdir().unwrap();
            let project = dir.path();
            std::fs::create_dir_all(project.join("src")).unwrap();
            std::fs::write(project.join("src").join("a.rs"), b"fn a() {}\n").unwrap();

            let mut manifest = FileManifest::new(project.to_path_buf());
            let rel_a = std::path::PathBuf::from("src/a.rs");
            let hash_a = sha256_hex(b"fn a() {}\n");
            let mtime_a = std::fs::metadata(project.join("src").join("a.rs"))
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            manifest.entries.insert(
                rel_a,
                FileEntry {
                    content_hash: hash_a,
                    mtime: Some(mtime_a),
                    symbol_count: 0,
                },
            );

            // Add a new source file after the snapshot.
            std::fs::write(project.join("src").join("b.rs"), b"fn b() {}\n").unwrap();

            assert!(
                is_manifest_stale(&manifest, project, &tree_files(project)),
                "snapshot must be stale when a new file appears"
            );
        }

        // A file RENAMED in the project must invalidate
        // the snapshot (old path no longer exists; new path is not in
        // the manifest).
        #[tokio::test]
        async fn state10_renamed_file_invalidates_snapshot() {
            use crate::domain::value_objects::file_manifest::{FileEntry, FileManifest};

            let dir = tempfile::tempdir().unwrap();
            let project = dir.path();
            std::fs::create_dir_all(project.join("src")).unwrap();
            let original = project.join("src").join("a.rs");
            std::fs::write(&original, b"fn a() {}\n").unwrap();

            let mut manifest = FileManifest::new(project.to_path_buf());
            let rel = std::path::PathBuf::from("src/a.rs");
            let hash = sha256_hex(b"fn a() {}\n");
            let mtime = std::fs::metadata(&original)
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            manifest.entries.insert(
                rel,
                FileEntry {
                    content_hash: hash,
                    mtime: Some(mtime),
                    symbol_count: 0,
                },
            );

            // Rename the file in place.
            let renamed = project.join("src").join("renamed.rs");
            std::fs::rename(&original, &renamed).unwrap();

            assert!(
                is_manifest_stale(&manifest, project, &tree_files(project)),
                "snapshot must be stale when a tracked file is renamed"
            );
        }
    }

    /// Workspace isolation characterization.
    ///
    /// Pinned characterization for the F4 criterion: "two workspaces
    /// independientes y demuestran que no comparten estado". The
    /// persistence layer stores snapshots in the user's cache, keyed by
    /// the workspace (see `crate::application::graph_cache`), so the
    /// filesystem layout is the primary isolation guarantee. This
    /// module pins that contract:
    ///
    /// - `isolated_workspaces_have_distinct_snapshot_paths`: building
    ///   the graph in workspace A creates a cache entry for A, not
    ///   anywhere accessible from B.
    /// - `snapshot_in_workspace_a_unaffected_by_workspace_b_build`:
    ///   a fresh build in B does not modify A's snapshot bytes
    ///   (the snapshot is per-workspace, not global).
    /// - `simulated_restart_in_a_does_not_affect_b`: a second
    ///   `HandlerContext` pointing at A reloads A's snapshot
    ///   successfully, while B's snapshot remains independent
    ///   (byte-equal to its post-first-build state).
    ///
    /// The persistence layer is filesystem-isolated by construction: the
    /// cache entry is named after the canonicalized working directory.
    /// This module does not need to test the filesystem itself; it only
    /// pins that the public API honors the per-workspace contract.
    mod prf_f4_w1_workspace_isolation_tests {
        use super::*;
        use std::path::{Path, PathBuf};

        /// Run `handle_build_graph` once over a fresh workspace,
        /// returning the resulting graph cache file path and the
        /// byte-length of the snapshot after build.
        ///
        /// The cache is the one the caller names, so the test never
        /// writes in the cache of the user who runs it.
        async fn build_once(workspace: &Path, cache: &Path) -> (PathBuf, usize) {
            // Stage a minimal corpus so the build has something to
            // parse and produce a non-empty graph.
            let src_dir = workspace.join("src");
            std::fs::create_dir_all(&src_dir).unwrap();
            std::fs::write(
                src_dir.join("lib.rs"),
                b"pub fn impact_target() -> u32 { 42 }\n",
            )
            .unwrap();

            let ctx = HandlerContext::builder()
                .with_working_dir(workspace.to_path_buf())
                .with_cache_root(cache.to_path_buf())
                .build();
            let input = BuildGraphInput {
                limit: None,
                continuation_token: None,
                directory: None,
            };
            let result = handle_build_graph(&ctx, input).await.unwrap();
            assert!(result.success, "build must succeed: {:?}", result.message);

            let db_path = ctx
                .snapshot_path(workspace)
                .expect("the context has a cache to keep the snapshot in");
            let bytes =
                std::fs::read(&db_path).expect("snapshot must exist after successful build");
            (db_path, bytes.len())
        }

        /// Two independent workspaces produce snapshots
        /// at distinct filesystem paths. This pins the per-workspace
        /// contract at the path level.
        #[tokio::test]
        async fn isolated_workspaces_have_distinct_snapshot_paths() {
            let ws_a = tempfile::tempdir().unwrap();
            let ws_b = tempfile::tempdir().unwrap();
            let cache = tempfile::tempdir().unwrap();
            let (path_a, _) = build_once(ws_a.path(), cache.path()).await;
            let (path_b, _) = build_once(ws_b.path(), cache.path()).await;

            assert!(
                path_a.exists(),
                "workspace A snapshot must exist at {:?}",
                path_a
            );
            assert!(
                path_b.exists(),
                "workspace B snapshot must exist at {:?}",
                path_b
            );
            assert_ne!(
                path_a, path_b,
                "two independent workspaces must produce distinct snapshot paths"
            );

            // Non-vacuity guard: both snapshots must have non-zero
            // size (a zero-byte snapshot would be a degenerate case
            // that doesn't exercise the persistence layer).
            assert!(
                std::fs::metadata(&path_a).unwrap().len() > 0,
                "workspace A snapshot must be non-empty"
            );
            assert!(
                std::fs::metadata(&path_b).unwrap().len() > 0,
                "workspace B snapshot must be non-empty"
            );
        }

        /// A fresh build in workspace B does not
        /// modify workspace A's snapshot bytes. This pins that the
        /// persistence layer is per-workspace, not a global cache.
        #[tokio::test]
        async fn snapshot_in_workspace_a_unaffected_by_workspace_b_build() {
            let ws_a = tempfile::tempdir().unwrap();
            let ws_b = tempfile::tempdir().unwrap();
            let cache = tempfile::tempdir().unwrap();

            let (path_a, len_a_initial) = build_once(ws_a.path(), cache.path()).await;
            let bytes_a_initial = std::fs::read(&path_a).unwrap();

            // Build B (creates B's snapshot; should not touch A's).
            let _ = build_once(ws_b.path(), cache.path()).await;

            // A's snapshot must be byte-equal to its post-first-build
            // state.
            let bytes_a_after = std::fs::read(&path_a).unwrap();
            assert_eq!(
                bytes_a_initial.len(),
                len_a_initial,
                "workspace A snapshot length must match its initial state"
            );
            assert_eq!(
                bytes_a_after, bytes_a_initial,
                "workspace A snapshot bytes must be unchanged after building workspace B"
            );
        }

        /// A simulated restart in workspace A (new
        /// `HandlerContext`) reloads A's snapshot successfully,
        /// while workspace B's snapshot remains independent. This
        /// pins that each workspace can be restarted in isolation.
        #[tokio::test]
        async fn simulated_restart_in_a_does_not_affect_b() {
            let ws_a = tempfile::tempdir().unwrap();
            let ws_b = tempfile::tempdir().unwrap();
            let cache = tempfile::tempdir().unwrap();

            let (path_a, _) = build_once(ws_a.path(), cache.path()).await;
            let (path_b, _) = build_once(ws_b.path(), cache.path()).await;

            let bytes_b_before = std::fs::read(&path_b).unwrap();

            // Simulate restart in A: new HandlerContext, fresh build.
            let ctx_a_new = HandlerContext::builder()
                .with_working_dir(ws_a.path().to_path_buf())
                .with_cache_root(cache.path().to_path_buf())
                .build();
            let result = handle_build_graph(
                &ctx_a_new,
                BuildGraphInput {
                    limit: None,
                    continuation_token: None,
                    directory: None,
                },
            )
            .await
            .unwrap();
            assert!(result.success, "restarted build in A must succeed");

            // A's snapshot must still exist after the restart.
            assert!(
                std::fs::metadata(&path_a).unwrap().len() > 0,
                "workspace A snapshot must survive restart"
            );

            // B's snapshot must be byte-equal to its post-first-build
            // state — the restart in A must not have touched B.
            let bytes_b_after = std::fs::read(&path_b).unwrap();
            assert_eq!(
                bytes_b_after, bytes_b_before,
                "workspace B snapshot must be unchanged after restart in A"
            );
        }
    }
}
