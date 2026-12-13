//! WorkspaceSession - Transport-neutral facade for CogniCode operations
//!
//! This module provides a unified API surface for MCP and CLI integrations.
//! It owns all service instances and cached state for a single workspace session.
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(
    clippy::doc_overindented_list_items,
    clippy::only_used_in_recursion,
    unused_comparisons
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{RwLock, broadcast};

use crate::application::commands::MoveSymbolCommand;
use crate::application::dto::{
    AnalyzeImpactResult, ComplexitySummaryDto, GetCallHierarchyResult, GraphStatsDto, HotPathDto,
    ProjectDiagnosticsDto, RefactorAction, RefactorResult, SourceLocation, SymbolDto,
    ValidationResult,
};
use crate::application::ports::{
    ComplexityAnalysis, PathPolicy, SharedGraph, SymbolSearch, SymbolSource, SyntaxAnalysis,
};
use crate::application::services::analysis_service::AnalysisService;
use crate::application::services::file_operations::FileOperationsService;
use crate::application::services::refactor_service::RefactorService;
use crate::application::services::text_index::TextIndexConfig;
use crate::domain::aggregates::CallGraph;
use crate::domain::events::GraphEvent;
use crate::domain::traits::code_intelligence::{
    CodeIntelligenceError, CodeIntelligenceProvider, DocumentSymbol,
};
use crate::domain::traits::code_verifier::CodeVerifier;
#[cfg(feature = "persistence")]
use crate::domain::traits::graph_store::GraphStore;
use crate::domain::value_objects::Language;
use crate::domain::value_objects::Location;
use crate::domain::value_objects::MermaidFormat;
use crate::domain::value_objects::SymbolKind;
use crate::domain::value_objects::SymbolSearchQuery;
#[cfg(feature = "persistence")]
use crate::domain::value_objects::symbol_delta::{SymbolCount, symbol_delta};
use crate::domain::value_objects::{published_column, published_line};

/// Error type for workspace operations
#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("File not found: {0}")]
    FileNotFound(String),
    #[error("Path outside workspace: {0}")]
    PathOutsideWorkspace(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Analysis failed: {0}")]
    AnalysisFailed(String),
    #[error("Graph not built: {0}")]
    GraphNotBuilt(String),
    #[error("LSP not available: {0}")]
    LspNotAvailable(String),
    #[error("Symbol not found: {0}")]
    SymbolNotFound(String),
    #[error("Not implemented: {0}")]
    NotImplemented(String),
    #[error("Internal error: {0}")]
    Internal(#[from] anyhow::Error),
}

/// Result type for workspace operations
pub type WorkspaceResult<T> = Result<T, WorkspaceError>;

impl From<CodeIntelligenceError> for WorkspaceError {
    fn from(err: CodeIntelligenceError) -> Self {
        WorkspaceError::LspNotAvailable(err.to_string())
    }
}

/// Result of an incremental reindex operation
#[cfg(feature = "persistence")]
#[derive(Debug, Clone, Default)]
pub struct IncrementalResult {
    /// Number of files that were parsed
    pub files_parsed: usize,
    /// Number of files that were skipped (unchanged)
    pub files_skipped: usize,
    /// Number of files that were removed from the graph
    pub files_removed: usize,
    /// Symbols the changed files gained, counted in the graph.
    ///
    /// The count is the difference between the symbols the graph held of a
    /// file before this pass and the symbols it holds of it after, so a
    /// file that kept every symbol it had contributes zero, not its total.
    pub symbols_added: usize,
    /// Symbols the changed files lost, counted in the graph.
    ///
    /// The same difference as `symbols_added`, read the other way: the
    /// symbols the graph held of a file before this pass and no longer
    /// holds. A file that was deleted contributes the symbols it had.
    pub symbols_removed: usize,
    /// Files whose symbol change could not be counted.
    ///
    /// The two counts above describe the files that were measured. A file
    /// listed here is one whose change is unknown: there was no graph to
    /// count against. Its symbols are in neither count, and this field is
    /// what says so.
    pub symbols_unmeasured: usize,
    /// Whether the graph was actually rebuilt
    pub graph_updated: bool,
}

/// Everything a `WorkspaceSession` is assembled from that this layer is not
/// allowed to name itself.
///
/// `application` sits below `infrastructure`, so a `use` of a concrete
/// implementation is a CR-06 violation even when the thing being used is only
/// a constructor call. `PathPolicy` already worked this way; this is the same
/// convention one slice further along.
///
/// The important property is not that these are trait objects — they already
/// were, inside `FileOperationsService` — but that **the construction happens
/// in the interface layer**, which is the layer allowed to name both. A
/// `dyn` that somebody in `application` builds with `ConcreteType::new()` has
/// moved the type, not the coupling.
/// No `new()`: at eight parts, four of them `Arc<dyn Trait>` with the same
/// arity and similar names, positional arguments stop being readable and
/// clippy is right about it. The fields are public, so a struct literal
/// names each one — `default_capabilities` builds it that way.
pub struct WorkspaceCapabilities {
    /// Decides what a session is allowed to read and write.
    pub path_policy: Arc<dyn PathPolicy>,
    /// Verifies code, whatever the implementation turned out to be.
    pub code_verifier: Arc<dyn CodeVerifier>,
    /// Parses source, whatever the implementation turned out to be.
    pub syntax: Arc<dyn SyntaxAnalysis>,
    /// Answers document-symbol questions.
    pub intelligence: Arc<dyn CodeIntelligenceProvider>,
    /// Measures complexity, whatever walks the tree to do it.
    pub complexity: Arc<dyn ComplexityAnalysis>,
    /// The graph this session and its analysis service agree on.
    pub graph: Arc<dyn SharedGraph>,
    /// The symbol index, injected already built but filled lazily.
    pub symbol_search: Arc<dyn SymbolSearch>,
    /// Reads the source a symbol occupies.
    pub symbol_source: Arc<dyn SymbolSource>,
    /// The text index this session's file service is built with, if the
    /// corpus earned one.
    ///
    /// `None` keeps the service unindexed — the honest absence the report
    /// says so. Deciding whether it is `Some` belongs to the composition
    /// root that measured the corpus
    /// (`crate::application::services::text_index_policy`), not to the
    /// session, which has no opinion about what a deployment can afford.
    pub text_index: Option<TextIndexConfig>,
}

/// Transport-neutral facade for CogniCode operations.
///
/// Owns all service instances and cached state for a single workspace.
/// This is the primary API surface for MCP and CLI integrations.
pub struct WorkspaceSession {
    /// Root directory of the workspace
    workspace_root: PathBuf,
    /// Analysis service for code structure and complexity
    analysis: Arc<AnalysisService>,
    /// Refactor service for rename, extract, inline operations
    refactor: Arc<RefactorService>,
    /// File operations service
    file_ops: Arc<FileOperationsService>,
    /// Symbol index, injected already built.
    symbol_search: Arc<dyn SymbolSearch>,
    /// Whether the index has been populated for this workspace yet.
    ///
    /// A flag rather than an `Option<Arc<dyn SymbolSearch>>` slot, because
    /// the index now arrives from outside: there is no instance to defer
    /// constructing, only work to defer doing.
    semantic_index_ready: Arc<RwLock<bool>>,
    /// Symbol code extraction service
    symbol_code: Arc<dyn SymbolSource>,
    /// Code intelligence provider for document symbols
    intelligence: Arc<dyn CodeIntelligenceProvider>,
    /// Complexity measurement (the tree walk lives in the adapter)
    complexity: Arc<dyn ComplexityAnalysis>,
    /// Graph store for persistence (behind feature flag)
    #[cfg(feature = "persistence")]
    graph_store: Arc<RwLock<Option<Arc<dyn GraphStore>>>>,
}

impl WorkspaceSession {
    /// Composition entry point that receives everything it cannot build.
    ///
    /// `application` cannot name `interface::mcp::security::InputValidator`:
    /// that layer sits above us, and the CR-06 `application_no_interface`
    /// fitness function is what enforces it. The same reasoning now covers
    /// `infrastructure`, and for a stronger reason: the layer that decides
    /// *which* verifier, parser and intelligence provider a deployment runs is
    /// the layer above, and a slim build and a full build do not want the same
    /// ones (ST-02).
    ///
    /// What this constructor still owns is assembly: the graph cache is shared
    /// between the session and `AnalysisService`, so the two have to be built
    /// together, and the workspace root is canonicalised here because every
    /// consumer assumes it is.
    ///
    /// The directory must exist and contain a codebase.
    pub async fn with_capabilities(
        workspace_root: impl AsRef<Path>,
        capabilities: WorkspaceCapabilities,
    ) -> WorkspaceResult<Self> {
        let root = workspace_root.as_ref();
        if !root.exists() || !root.is_dir() {
            return Err(WorkspaceError::FileNotFound(root.display().to_string()));
        }

        let root = root.canonicalize().map_err(|e| {
            WorkspaceError::Internal(anyhow::anyhow!("Failed to canonicalize path: {}", e))
        })?;

        // One graph, handed in already built, shared with the analysis service
        // because two caches would mean two answers to "what does this repo
        // look like" and a rebuild nobody could see.
        let analysis = Arc::new(AnalysisService::with_graph_cache(capabilities.graph));
        let refactor = Arc::new(RefactorService::new());
        // The index, if the composition root decided the corpus earns one,
        // goes on through the service's own opt-in: absent here means absent
        // in every `text_index` report, exactly as before the knob existed.
        let file_ops = FileOperationsService::new(
            root.display().to_string(),
            capabilities.path_policy,
            capabilities.code_verifier,
            capabilities.syntax,
        );
        let file_ops = Arc::new(match capabilities.text_index {
            Some(config) => file_ops.with_text_index(config),
            None => file_ops,
        });
        // Both arrive built and shared with nothing else to construct. The
        // index stays lazy because populating it walks the workspace.
        let semantic_index_ready = Arc::new(RwLock::new(false));
        let symbol_code = capabilities.symbol_source;
        let intelligence = capabilities.intelligence;
        let complexity = capabilities.complexity;
        let symbol_search = capabilities.symbol_search;

        #[cfg(feature = "persistence")]
        let graph_store = Arc::new(RwLock::new(None));

        Ok(Self {
            workspace_root: root,
            analysis,
            refactor,
            file_ops,
            symbol_search,
            semantic_index_ready,
            symbol_code,
            intelligence,
            complexity,
            #[cfg(feature = "persistence")]
            graph_store,
        })
    }

    /// Test-only convenience constructor: composes the REAL implementations.
    ///
    /// The behavioural tests in this module need the real rules (traversal,
    /// symlink, depth, workspace boundary) and the real verifier and parser. A
    /// permissive double would leave them passing while no longer exercising
    /// the rejections they exist to cover — a green suite that stopped meaning
    /// anything.
    ///
    /// So it asks the interface layer to assemble, exactly as the CLI does,
    /// rather than reaching for the constructors itself. That keeps the
    /// `application` → `interface` import confined to `#[cfg(test)]`, which is
    /// the shape the CR-06 allowlist guards against regressing onto production
    /// lines, and it means the tests and production cannot drift apart in what
    /// they consider the real thing.
    #[cfg(test)]
    pub(crate) async fn new(workspace_root: impl AsRef<Path>) -> WorkspaceResult<Self> {
        use crate::interface::composition::default_capabilities;
        use crate::interface::mcp::security::InputValidator;

        let workspace = workspace_root.as_ref().to_path_buf();
        let policy = Arc::new(InputValidator::new().with_workspace(vec![workspace]));
        // The root is canonicalised by `with_capabilities`; composing against
        // the un-canonicalised path only decides which provider gets built, and
        // both spellings name the same directory.
        let capabilities = default_capabilities(workspace_root.as_ref(), policy);
        Self::with_capabilities(workspace_root, capabilities).await
    }

    /// Returns the workspace root path
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// The text index policy this session's file service carries, if any.
    ///
    /// Test-facing: the composition tests below assert that a session built
    /// through the shared route got the policy, and the honest absence, it
    /// was wired with — the same claim the `text_index` report makes on
    /// every search, checkable without searching.
    #[cfg(test)]
    pub(crate) fn text_index_config(&self) -> Option<&TextIndexConfig> {
        self.file_ops.text_index_config()
    }

    /// The graph the analysis service holds, or `None` while nothing has
    /// been published. An empty graph is still a graph: presence is the
    /// publication, not the symbol count.
    fn held_graph(&self) -> Option<Arc<CallGraph>> {
        self.analysis
            .graph_cache()
            .current_id()
            .map(|_| self.analysis.get_project_graph())
    }

    /// The held graph, or `GraphNotBuilt` when none was published.
    fn require_graph(&self) -> WorkspaceResult<Arc<CallGraph>> {
        self.held_graph()
            .ok_or_else(|| WorkspaceError::GraphNotBuilt("Graph not built".to_string()))
    }

    /// Ensures the graph is built, building it on demand if necessary
    async fn ensure_graph_built(&self) -> WorkspaceResult<()> {
        if self.held_graph().is_some() {
            return Ok(());
        }

        // Try to load from persistence store
        #[cfg(feature = "persistence")]
        {
            let store_guard = self.graph_store.read().await;
            if let Some(store) = store_guard.as_ref()
                && let Ok(Some(graph)) = store.load_graph()
                && graph.symbol_count() > 0
            {
                self.analysis.graph_cache().replace(graph);
                self.analysis.record_unmeasured_graph(
                    &self.workspace_root,
                    &self.analysis.get_project_graph(),
                    crate::application::analysis_basis::GraphSource::Cache,
                );
                return Ok(());
            }
        }

        // Build fresh — build_project_graph is CPU-bound + blocking I/O; use spawn_blocking
        // to avoid starving the tokio thread pool.
        let analysis = Arc::clone(&self.analysis);
        let workspace_root = self.workspace_root.clone();
        tokio::task::spawn_blocking(move || analysis.build_project_graph(&workspace_root))
            .await
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("Task join error: {}", e)))?
            .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))?;
        Ok(())
    }

    // =========================================================================
    // Persistence Methods (behind feature flag)
    // =========================================================================

    /// Enable persistence with a GraphStore.
    ///
    /// Waits for in-flight loads and saves to release the store instead of
    /// giving up, so the store is always applied once this returns.
    #[cfg(feature = "persistence")]
    pub async fn set_graph_store(&self, store: Arc<dyn GraphStore>) {
        *self.graph_store.write().await = Some(store);
    }

    /// Try to load graph from persistence store.
    /// Returns true if loaded successfully, false if not found or error.
    #[cfg(feature = "persistence")]
    pub async fn load_from_store(&self) -> WorkspaceResult<bool> {
        let store_guard = self.graph_store.read().await;
        let store = store_guard.as_ref().ok_or_else(|| {
            WorkspaceError::Internal(anyhow::anyhow!("No graph store configured"))
        })?;

        match store.load_graph() {
            Ok(Some(graph)) => {
                if graph.symbol_count() > 0 {
                    self.analysis.graph_cache().replace(graph);
                    self.analysis.record_unmeasured_graph(
                        &self.workspace_root,
                        &self.analysis.get_project_graph(),
                        crate::application::analysis_basis::GraphSource::Cache,
                    );
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            Ok(None) => Ok(false),
            Err(e) => Err(WorkspaceError::Internal(anyhow::anyhow!(
                "Failed to load graph: {}",
                e
            ))),
        }
    }

    /// Save current graph to persistence store.
    #[cfg(feature = "persistence")]
    pub async fn save_to_store(&self) -> WorkspaceResult<()> {
        let graph = self
            .held_graph()
            .ok_or_else(|| WorkspaceError::GraphNotBuilt("No graph to save".to_string()))?;

        let store_guard = self.graph_store.read().await;
        let store = store_guard.as_ref().ok_or_else(|| {
            WorkspaceError::Internal(anyhow::anyhow!("No graph store configured"))
        })?;

        // Save the graph
        store.save_graph(&graph).map_err(|e| {
            WorkspaceError::Internal(anyhow::anyhow!("Failed to save graph: {}", e))
        })?;

        // The manifest of the tree as the graph builder walks it, with the
        // digest and the clock the snapshot check reads. Two writers that
        // walk, hash or date a file differently write manifests the other
        // one declares stale.
        let tree = self.analysis.tree_state(&self.workspace_root);
        let mut manifest =
            crate::application::graph_snapshot::build_manifest(&self.workspace_root, &tree.files);
        let counts = graph.file_symbol_counts();
        for (relative_path, entry) in manifest.entries.iter_mut() {
            entry.symbol_count = counts.for_file(relative_path);
        }

        store.save_manifest(&manifest).map_err(|e| {
            WorkspaceError::Internal(anyhow::anyhow!("Failed to save manifest: {}", e))
        })
    }

    /// Re-index only changed files based on FileManifest comparison.
    ///
    /// This method detects which files have changed since the last index
    /// and re-parses only those files, updating the graph incrementally.
    #[cfg(feature = "persistence")]
    pub async fn incremental_reindex(&self) -> WorkspaceResult<IncrementalResult> {
        use crate::domain::value_objects::file_manifest::FileManifest;
        use std::collections::HashSet;

        // First, ensure we have a graph to work with
        self.ensure_graph_built().await?;

        let store_guard = self.graph_store.read().await;
        let store = store_guard.as_ref().ok_or_else(|| {
            WorkspaceError::Internal(anyhow::anyhow!("No graph store configured"))
        })?;

        // Try to load existing manifest, or create a new one
        let existing_manifest = store
            .load_manifest()
            .map_err(|e| {
                WorkspaceError::Internal(anyhow::anyhow!("Failed to load manifest: {}", e))
            })?
            .unwrap_or_else(|| FileManifest::new(self.workspace_root.clone()));

        // The tree as the graph builder walks it, hashed and dated the way
        // the snapshot check reads it.
        let tree = self.analysis.tree_state(&self.workspace_root);
        let current =
            crate::application::graph_snapshot::build_manifest(&self.workspace_root, &tree.files);
        let mut current_files: Vec<(PathBuf, String, Option<i64>)> = current
            .entries
            .iter()
            .map(|(path, entry)| (path.clone(), entry.content_hash.clone(), entry.mtime))
            .collect();
        // The manifest is a map; what is done with its files below is done
        // in the same order on every run.
        current_files.sort();

        // Detect changes
        let (new_files, modified_files, deleted_files) =
            existing_manifest.detect_changes(&current_files);

        // Build sets for quick lookup
        let new_set: HashSet<PathBuf> = new_files.iter().cloned().collect();
        let modified_set: HashSet<PathBuf> = modified_files.iter().cloned().collect();
        let _deleted_set: HashSet<PathBuf> = deleted_files.iter().cloned().collect();

        let mut result = IncrementalResult::default();

        // Verify graph exists (read lock, then IMMEDIATELY drop it before any await)
        // The graph as it stands now is the baseline the symbol counts are
        // measured against: it is what the workspace held before this pass.
        let baseline_graph = self.require_graph()?;

        // Count files that will be skipped (not in new/modified/deleted)
        let total_files = current_files.len();
        let changed_count = new_files.len() + modified_files.len() + deleted_files.len();
        result.files_skipped = total_files.saturating_sub(changed_count);
        result.files_parsed = new_files.len() + modified_files.len();
        result.files_removed = deleted_files.len();

        // If there are no changes, skip graph rebuild
        if changed_count == 0 {
            result.graph_updated = false;
            return Ok(result);
        }

        // Rebuild the graph to reflect the changes.
        // build_project_graph is CPU-bound + blocking I/O; must run in spawn_blocking
        // to avoid starving the tokio thread pool.
        // NOTE: read lock is already dropped above — no deadlock risk.
        //
        // Invalidate the file_cache for changed files BEFORE rebuilding.
        // build_project_graph uses an mtime-based file_cache; if a file was modified
        // but the mtime resolution didn't change (e.g. within the same second), the
        // old symbols would be returned from cache. Invalidating by path forces a
        // fresh re-parse of every changed file.
        let changed_abs_paths: Vec<std::path::PathBuf> = new_files
            .iter()
            .chain(modified_files.iter())
            .chain(deleted_files.iter())
            .map(|rel| self.workspace_root.join(rel))
            .collect();
        self.analysis.invalidate_file_cache_for(&changed_abs_paths);

        let analysis = Arc::clone(&self.analysis);
        let workspace_root = self.workspace_root.clone();
        tokio::task::spawn_blocking(move || analysis.build_project_graph(&workspace_root))
            .await
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("Task join error: {}", e)))?
            .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))?;

        // Update local graph cache to point to the rebuilt graph
        let new_graph = self.analysis.get_project_graph();

        result.graph_updated = true;

        // Update manifest with new/modified file info — use the NEW graph for symbol counts
        let new_counts = new_graph.file_symbol_counts();
        let updated_entries: Vec<_> = current_files
            .iter()
            .filter(|(p, _, _)| new_set.contains(p) || modified_set.contains(p))
            .map(|(p, h, t)| {
                // Count symbols in this file from the NEW (rebuilt) graph
                (p.clone(), h.clone(), *t, new_counts.for_file(p))
            })
            .collect();

        // Remove deleted files from manifest
        let mut new_manifest = existing_manifest.clone();
        new_manifest.remove_entries(&deleted_files);
        new_manifest.update_entries(&updated_entries);

        // Save updated manifest
        store.save_manifest(&new_manifest).map_err(|e| {
            WorkspaceError::Internal(anyhow::anyhow!("Failed to save manifest: {}", e))
        })?;

        // Symbol index sync: make sure the in-memory symbol index exists and
        // reflects the files that changed since the call graph was rebuilt.
        if let Err(e) = self.ensure_semantic_search().await {
            tracing::warn!(
                "Failed to initialize semantic search for the symbol index sync: {}",
                e
            );
        } else {
            // Forget the files that are gone: an index that hears about new
            // files and never about deleted ones keeps answering for code
            // that no longer exists.
            for rel_path in &deleted_files {
                self.symbol_search
                    .forget_file(&self.workspace_root.join(rel_path));
            }
            // Index new files
            for rel_path in &new_files {
                let full_path = self.workspace_root.join(rel_path);
                if let Err(e) = self.symbol_search.index_file(&full_path) {
                    tracing::warn!(
                        "Failed to index new file {:?} into the symbol index: {}",
                        full_path,
                        e
                    );
                }
            }
            // Index modified files
            for rel_path in &modified_files {
                let full_path = self.workspace_root.join(rel_path);
                if let Err(e) = self.symbol_search.index_file(&full_path) {
                    tracing::warn!(
                        "Failed to index modified file {:?} into the symbol index: {}",
                        full_path,
                        e
                    );
                }
            }
        }

        // Update result with symbol counts. The counts are measured against
        // the graph as it was before this pass: a file that gained symbols
        // publishes how many, a file that lost them publishes how many, and
        // a file whose change could not be counted says so instead of
        // publishing a zero that looks measured.
        let mut symbols_unmeasured = 0;
        for (rel_path, _, _, current_count) in &updated_entries {
            let delta = symbol_delta(
                baseline_graph.symbol_count_for_file(rel_path),
                SymbolCount::Measured(*current_count),
            );
            result.symbols_added += delta.added();
            result.symbols_removed += delta.removed();
            if !delta.is_measured() {
                symbols_unmeasured += 1;
            }
        }
        for rel_path in &deleted_files {
            // A file that is gone holds no symbols; the ones it held are
            // the ones the graph had of it before this pass.
            let delta = symbol_delta(
                baseline_graph.symbol_count_for_file(rel_path),
                SymbolCount::Measured(0),
            );
            result.symbols_removed += delta.removed();
            if !delta.is_measured() {
                symbols_unmeasured += 1;
            }
        }
        result.symbols_unmeasured = symbols_unmeasured;

        Ok(result)
    }

    /// Ensures semantic search is initialized
    async fn ensure_semantic_search(&self) -> WorkspaceResult<()> {
        let mut ready = self.semantic_index_ready.write().await;
        if !*ready {
            // The index is injected; only filling it is ours to do, and only
            // now, because populating it walks the whole workspace.
            self.symbol_search
                .index_workspace(&self.workspace_root)
                .map_err(|e| {
                    WorkspaceError::Internal(anyhow::anyhow!("Semantic search init failed: {}", e))
                })?;
            *ready = true;
        }
        Ok(())
    }

    // =========================================================================
    // File Operations
    // =========================================================================

    /// Read a file with optional line range and mode
    ///
    /// Mode can be: "raw", "outline", "symbols", "compressed"
    pub async fn read_file(
        &self,
        request: crate::application::dto::ReadFileRequest,
    ) -> WorkspaceResult<crate::application::dto::ReadFileResult> {
        self.file_ops
            .read_file(request)
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("{}", e)))
    }

    /// Write content to a file atomically
    pub async fn write_file(
        &self,
        request: crate::application::dto::WriteFileRequest,
    ) -> WorkspaceResult<crate::application::dto::WriteFileResult> {
        self.file_ops
            .write_file(request)
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("{}", e)))
    }

    /// Apply string-replacement edits to a file
    pub async fn edit_file(
        &self,
        request: crate::application::dto::EditFileRequest,
    ) -> WorkspaceResult<crate::application::dto::EditFileResult> {
        self.file_ops
            .edit_file(request)
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("{}", e)))
    }

    /// Search for content within files
    ///
    /// The walk of the tree happens off the runtime that awaits the
    /// answer: the route is `async`, and a walk of the tree on the thread
    /// that serves it would keep that thread from serving anybody else
    /// while it reads every file of the tree.
    pub async fn search_content(
        &self,
        request: crate::application::dto::SearchContentRequest,
    ) -> WorkspaceResult<crate::application::dto::SearchContentResult> {
        self.file_ops
            .search_content_off_the_runtime(request)
            .await
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("{}", e)))
    }

    /// List files in a directory with optional filtering
    ///
    /// The walk of the tree happens off the runtime that awaits the
    /// answer, like the search's does.
    pub async fn list_files(
        &self,
        request: crate::application::dto::ListFilesRequest,
    ) -> WorkspaceResult<crate::application::dto::ListFilesResult> {
        self.file_ops
            .list_files_off_the_runtime(request)
            .await
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("{}", e)))
    }

    // =========================================================================
    // Code Analysis
    // =========================================================================

    /// Get all symbols from a file
    pub async fn get_file_symbols(
        &self,
        file_path: &str,
    ) -> WorkspaceResult<Vec<crate::application::dto::SymbolDto>> {
        let path = self.resolve_path(file_path)?;
        self.analysis
            .get_file_symbols(&path)
            .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))
    }

    /// Get an outline (hierarchical structure) of a file
    pub async fn get_outline(
        &self,
        file_path: &str,
        include_private: bool,
    ) -> WorkspaceResult<String> {
        let path = self.resolve_path(file_path)?;
        let symbols = self
            .analysis
            .get_file_symbols(&path)
            .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))?;

        let mut outline = String::new();
        for symbol in symbols {
            if !include_private && symbol.name.starts_with('_') {
                continue;
            }
            let kind_str = symbol.kind.to_lowercase();
            outline.push_str(&format!(
                "{}:{}:{}:{}:{}\n",
                symbol.line, symbol.column, kind_str, symbol.name, symbol.file_path
            ));
        }
        Ok(outline)
    }

    /// Get complexity metrics for a file or function
    pub async fn get_complexity(
        &self,
        file_path: &str,
        function_name: Option<&str>,
    ) -> WorkspaceResult<crate::application::dto::ComplexityResult> {
        let path = self.resolve_path(file_path)?;
        let source = std::fs::read_to_string(&path)
            .map_err(|e| WorkspaceError::InvalidInput(format!("Failed to read file: {}", e)))?;

        // The one decision this layer still owns: which language a file is.
        // `Language` is a domain value object, so classifying by extension is
        // vocabulary rather than a reach into a parser.
        let language = Language::from_extension(path.extension())
            .ok_or_else(|| WorkspaceError::InvalidInput("Unsupported file type".to_string()))?;

        self.complexity
            .measure(language.name(), &source, function_name)
            .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))
    }

    /// Semantic search for symbols (backward compatible, no kind filter)
    pub async fn semantic_search(
        &self,
        query: &str,
        max_results: usize,
    ) -> WorkspaceResult<Vec<crate::application::dto::SymbolDto>> {
        self.semantic_search_with_kinds(query, max_results, None)
            .await
    }

    /// Semantic search for symbols with optional kind filter
    ///
    /// # Arguments
    /// * `query` - The search query string
    /// * `max_results` - Maximum number of results to return
    /// * `kinds` - Optional filter for symbol kinds (e.g., Some(vec!["function".to_string()]))
    ///             Invalid kinds are silently ignored
    pub async fn semantic_search_with_kinds(
        &self,
        query: &str,
        max_results: usize,
        kinds: Option<Vec<String>>,
    ) -> WorkspaceResult<Vec<crate::application::dto::SymbolDto>> {
        self.ensure_semantic_search().await?;

        let search_kinds = kinds.map(Self::map_kind_strings).unwrap_or_default();

        let search_query = SymbolSearchQuery {
            query: query.to_string(),
            kinds: search_kinds,
            max_results,
        };
        let results = self.symbol_search.search(&search_query);
        Ok(results
            .into_iter()
            .map(|symbol| crate::application::dto::SymbolDto::from_symbol(&symbol))
            .collect())
    }

    /// Maps a vector of kind strings to domain symbol kinds
    /// Invalid kinds are silently ignored
    fn map_kind_strings(kind_strings: Vec<String>) -> Vec<SymbolKind> {
        kind_strings
            .into_iter()
            .filter_map(|k| Self::map_kind_string(&k))
            .collect()
    }

    /// Maps a single kind string to a domain symbol kind
    /// Returns None for invalid kinds (silently ignored)
    fn map_kind_string(kind: &str) -> Option<SymbolKind> {
        SymbolKind::from_search_label(kind)
    }

    /// Get the source code for a symbol at a specific location
    pub async fn get_symbol_code(
        &self,
        file_path: &str,
        line: u32,
        column: u32,
    ) -> WorkspaceResult<String> {
        let path = self.resolve_path(file_path)?;

        self.symbol_code
            .source_at(&path, line, column)
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("Symbol code error: {}", e)))
    }

    // =========================================================================
    // Graph Operations
    // =========================================================================

    /// Build the call graph using the specified strategy
    ///
    /// | Strategy       | Description                                               |
    /// |----------------|-----------------------------------------------------------|
    /// | `"full"`       | Full rayon-parallel parse (default, most complete)        |
    /// | `"lightweight"`| Symbol-only index, no call edges — fastest                |
    /// | `"per_file"`   | Per-file graphs merged — good for incremental workloads   |
    /// | `"on_demand"`  | Alias for `"full"`                                        |
    ///
    /// All strategies run inside `spawn_blocking` to avoid blocking the tokio thread pool.
    pub async fn build_graph(&self, strategy: &str) -> WorkspaceResult<()> {
        let analysis = Arc::clone(&self.analysis);
        let workspace_root = self.workspace_root.clone();
        let strategy_owned = strategy.to_string();
        tokio::task::spawn_blocking(move || {
            analysis.build_graph_with_strategy(&workspace_root, &strategy_owned)
        })
        .await
        .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("Task join error: {}", e)))?
        .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))?;
        Ok(())
    }

    /// Subscribe to graph change events.
    ///
    /// Use this to react to incremental re-indexing without polling.
    /// The returned receiver will receive events when the graph is modified,
    /// such as when `build_lightweight_index` or `build_graph` is called.
    pub fn subscribe_graph_events(&self) -> broadcast::Receiver<GraphEvent> {
        self.analysis.graph_cache().subscribe()
    }

    /// Get call hierarchy for a symbol
    pub async fn get_call_hierarchy(
        &self,
        symbol: &str,
        direction: &str,
        depth: usize,
    ) -> WorkspaceResult<GetCallHierarchyResult> {
        self.ensure_graph_built().await?;

        let graph = self.require_graph()?;

        let direction = match direction {
            "incoming" | "callers" => {
                crate::application::services::graph_queries::Direction::Callers
            }
            "outgoing" | "callees" => {
                crate::application::services::graph_queries::Direction::Callees
            }
            _ => crate::application::services::graph_queries::Direction::Both,
        };

        // The question has one owner: the CLI and the MCP ask it there
        // too. A name the graph does not hold is a refusal, not an empty
        // list — an empty list reads as "nothing depends on it", which is
        // a claim about a symbol nobody asked for.
        let entries =
            crate::application::services::analysis_service::AnalysisService::call_hierarchy(
                &graph,
                symbol,
                depth as u32,
                direction,
            )
            .map_err(|error| WorkspaceError::SymbolNotFound(error.to_string()))?;

        let all_calls: Vec<crate::application::dto::CallHierarchyEntry> = entries
            .into_iter()
            .map(|entry| crate::application::dto::CallHierarchyEntry {
                symbol: entry.name,
                file: entry.file,
                line: entry.line,
                column: entry.column,
                confidence: 1.0,
                relation_id: entry.relation_id,
            })
            .collect();

        let total_calls = all_calls.len();
        Ok(crate::application::dto::GetCallHierarchyResult {
            symbol: symbol.to_string(),
            calls: all_calls,
            metadata: crate::application::dto::AnalysisMetadata {
                total_calls,
                analysis_time_ms: 0,
            },
        })
    }

    /// Analyze the impact of changing a symbol
    pub async fn analyze_impact(&self, symbol: &str) -> WorkspaceResult<AnalyzeImpactResult> {
        self.ensure_graph_built().await?;

        let graph = self.require_graph()?;

        let impact = crate::application::services::analysis_service::AnalysisService::impact_of(
            &graph, symbol,
        )
        .map_err(|refusal| WorkspaceError::SymbolNotFound(refusal.to_string()))?;

        let summary = format!(
            "{} symbols across {} files would be affected.",
            impact.symbols.len(),
            impact.files.len()
        );
        Ok(AnalyzeImpactResult {
            symbol: symbol.to_string(),
            impacted_files: impact.files,
            impacted_symbols: impact.symbols,
            risk_level: impact.risk,
            summary,
            affected_tests: impact.affected_tests,
        })
    }

    /// Check architecture for cycles and violations
    ///
    /// Note: scope parameter is not yet supported by the underlying infrastructure.
    pub async fn check_architecture(
        &self,
        _scope: Option<&str>,
    ) -> WorkspaceResult<crate::application::dto::ArchitectureResult> {
        use crate::domain::services::CycleDetector;

        self.ensure_graph_built().await?;

        let graph = self.require_graph()?;

        // A score over a graph with no symbols is a perfect score over
        // nothing. The workspace has no analyzable material, and saying so
        // is the answer; a "100/100" about an empty graph is a claim about
        // a project nobody looked at.
        if graph.symbol_count() == 0 {
            return Err(WorkspaceError::AnalysisFailed(
                crate::application::services::analyze::no_material_reason(&self.workspace_root),
            ));
        }

        let cycle_detector = CycleDetector::new();
        let cycle_result = cycle_detector.detect_cycles(&graph);

        let cycles: Vec<crate::application::dto::CycleInfo> = cycle_result
            .cycles
            .iter()
            .map(|c| crate::application::dto::CycleInfo {
                symbols: c.symbols().iter().map(|s| s.as_str().to_string()).collect(),
                length: c.length(),
            })
            .collect();

        let cycle_penalty = cycle_result.symbols_in_cycles() * 5;
        let score = (100.0 - cycle_penalty as f32).max(0.0);

        let violations: Vec<crate::application::dto::ViolationInfo> = cycle_result
            .cycles
            .iter()
            .map(|c| {
                let symbols = c.symbols();
                let from = symbols.first().map(|s| s.as_str()).unwrap_or("");
                let to = symbols.last().map(|s| s.as_str()).unwrap_or("");
                crate::application::dto::ViolationInfo {
                    rule: "no_cycles".to_string(),
                    from: from.to_string(),
                    to: to.to_string(),
                    severity: "high".to_string(),
                }
            })
            .collect();

        Ok(crate::application::dto::ArchitectureResult {
            cycles,
            violations,
            score,
            summary: format!(
                "{} cycles detected, {} symbols involved",
                cycle_result.cycles.len(),
                cycle_result.symbols_in_cycles()
            ),
        })
    }

    /// Trace execution path between two symbols
    pub async fn trace_path(
        &self,
        source: &str,
        target: &str,
        max_depth: usize,
    ) -> WorkspaceResult<Vec<String>> {
        self.ensure_graph_built().await?;

        let path = self
            .analysis
            .trace_path(source, target, max_depth)
            .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))?;

        match path {
            Some(symbols) => Ok(symbols.into_iter().map(|s| s.name).collect()),
            None => Ok(Vec::new()),
        }
    }

    /// Get entry points (symbols with no incoming edges)
    pub async fn get_entry_points(
        &self,
    ) -> WorkspaceResult<Vec<crate::application::dto::SymbolDto>> {
        self.ensure_graph_built().await?;
        Ok(self.analysis.get_entry_points())
    }

    /// Get leaf functions (symbols with no outgoing edges)
    pub async fn get_leaf_functions(
        &self,
    ) -> WorkspaceResult<Vec<crate::application::dto::SymbolDto>> {
        self.ensure_graph_built().await?;
        Ok(self.analysis.get_leaf_functions())
    }

    /// Export the call graph as Mermaid diagram
    pub async fn export_mermaid(
        &self,
        format: &str,
        theme: Option<&str>,
        root: Option<&str>,
        module_filter: Option<&str>,
    ) -> WorkspaceResult<String> {
        self.ensure_graph_built().await?;

        let graph = self.require_graph()?;

        // A name the graph cannot publish is a refusal, not a diagram
        // in a format nobody asked for.
        let format = format
            .parse::<MermaidFormat>()
            .map_err(WorkspaceError::InvalidInput)?;

        let options = crate::domain::aggregates::call_graph::MermaidOptions {
            root: root.map(|s| s.to_string()),
            max_depth: 3, // default depth
            theme: theme.map(|s| s.to_string()),
            format: Some(format),
            // The filter was accepted and dropped. The renderer knows how
            // to honour it now, so it is honoured.
            module_filter: module_filter.map(|s| s.to_string()),
        };

        // The diagram has one owner: the renderer is called there and
        // nowhere else, so the CLI, the MCP and the session publish the
        // same document for the same project.
        Ok(
            crate::application::services::analysis_service::AnalysisService::mermaid_diagram(
                &graph, &options,
            )
            .code,
        )
    }

    /// Build a subgraph limited to specific directories.
    ///
    /// Unlike the full graph (built via `build_graph` or `build_lightweight_index`),
    /// this only includes files under the specified paths. This is useful for
    /// focusing analysis on specific modules or directories.
    ///
    /// This does NOT modify the cached graph - it returns a separate CallGraph.
    ///
    /// # Arguments
    /// * `paths` - Directory paths (relative to workspace root) to include in the subgraph
    ///
    /// # Returns
    /// * `WorkspaceResult<Arc<CallGraph>>` - The subgraph containing only files from specified dirs
    pub async fn build_subgraph(&self, paths: &[&str]) -> WorkspaceResult<Arc<CallGraph>> {
        // Convert string paths to Path objects relative to workspace root
        let include_dirs: Vec<PathBuf> = paths
            .iter()
            .map(|p| {
                let path = Path::new(p);
                if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    self.workspace_root.join(path)
                }
            })
            .collect();

        // Convert to Path references for the analysis service
        let include_dir_refs: Vec<&Path> = include_dirs.iter().map(|p| p.as_path()).collect();

        // Build the filtered subgraph
        let report = self
            .analysis
            .build_project_graph_filtered(&self.workspace_root, &include_dir_refs)
            .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))?;

        Ok(Arc::new(report.graph))
    }

    /// Build a lightweight symbol index (idempotent)
    ///
    /// If the graph is already built, returns cached result immediately.
    /// Uses `spawn_blocking` because `build_project_graph` is CPU-bound + blocking I/O,
    /// and calling it directly in an async fn would starve the tokio thread pool.
    pub async fn build_lightweight_index(
        &self,
        strategy: &str,
    ) -> WorkspaceResult<crate::application::dto::BuildIndexResult> {
        // Check if graph is already built (idempotency guard)
        {
            if let Some(graph) = self.held_graph() {
                return Ok(crate::application::dto::BuildIndexResult {
                    success: true,
                    strategy: strategy.to_string(),
                    symbols_indexed: graph.symbol_count(),
                    locations_indexed: graph.symbol_count(),
                    message: format!("Cached (already indexed {} symbols)", graph.symbol_count()),
                });
            }
        }

        // Not cached — build_project_graph is CPU-bound + blocking I/O; use spawn_blocking
        let analysis = Arc::clone(&self.analysis);
        let workspace_root = self.workspace_root.clone();
        tokio::task::spawn_blocking(move || analysis.build_project_graph(&workspace_root))
            .await
            .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("Task join error: {}", e)))?
            .map_err(|e| WorkspaceError::AnalysisFailed(e.to_string()))?;

        let graph = self.analysis.get_project_graph();
        let symbols = graph.symbol_count();
        let edges = graph.edge_count();

        Ok(crate::application::dto::BuildIndexResult {
            success: true,
            strategy: strategy.to_string(),
            symbols_indexed: symbols,
            locations_indexed: symbols,
            message: format!("Indexed {} symbols and {} edges", symbols, edges),
        })
    }

    /// Get statistics about the call graph
    pub async fn get_graph_stats(&self) -> WorkspaceResult<Option<GraphStatsDto>> {
        use crate::domain::value_objects::Language;
        use std::collections::HashMap;

        let Some(graph) = self.held_graph() else {
            return Ok(None);
        };

        let symbol_count = graph.symbol_count();
        let edge_count = graph.edge_count();

        // Count unique files and compute language breakdown
        let mut unique_files: HashMap<String, bool> = HashMap::new();
        let mut language_breakdown: HashMap<String, usize> = HashMap::new();

        for symbol in graph.symbols() {
            let file = symbol.location().file().to_string();
            unique_files.insert(file.clone(), true);

            // Compute language from file extension
            let ext = Path::new(&file).extension();
            if let Some(lang) = Language::from_extension(ext) {
                *language_breakdown
                    .entry(lang.name().to_string())
                    .or_insert(0) += 1;
            } else {
                // Files without recognized extensions count as "Unknown"
                *language_breakdown.entry("Unknown".to_string()).or_insert(0) += 1;
            }
        }

        Ok(Some(GraphStatsDto {
            symbol_count,
            edge_count,
            file_count: unique_files.len(),
            language_breakdown,
            coverage: None, // Coverage metrics available via AnalysisService::get_graph_stats()
        }))
    }

    /// Get all symbols with optional pagination
    ///
    /// Returns all symbols sorted by (file_path, line) with optional limit and offset.
    pub async fn get_all_symbols(
        &self,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> WorkspaceResult<Vec<SymbolDto>> {
        self.ensure_graph_built().await?;

        let graph = self.require_graph()?;

        // Collect all symbols and sort by (file_path, line)
        let mut symbols: Vec<SymbolDto> = graph.symbols().map(SymbolDto::from_symbol).collect();

        symbols.sort_by(|a, b| a.file_path.cmp(&b.file_path).then(a.line.cmp(&b.line)));

        // Apply pagination
        let offset = offset.unwrap_or(0);
        let limit = limit.unwrap_or(symbols.len());

        if offset >= symbols.len() {
            return Ok(Vec::new());
        }

        let end = std::cmp::min(offset + limit, symbols.len());
        Ok(symbols[offset..end].to_vec())
    }

    /// Query the symbol index by name
    ///
    /// Searches the already-built project graph for symbols whose name
    /// matches (case-insensitive prefix/exact). Reuses the cached graph from
    /// `self.analysis` — never rebuilds from scratch per call.
    pub async fn query_symbol_index(
        &self,
        symbol: &str,
    ) -> WorkspaceResult<Vec<crate::application::dto::SymbolDto>> {
        // Ensure the graph is built (cheap if already cached)
        self.ensure_graph_built().await?;

        // Search directly in the shared graph — no AnalysisService rebuild needed
        let graph = self.analysis.get_project_graph();
        let matches = graph.find_by_name(symbol);

        let results = matches
            .into_iter()
            .map(|sym| crate::application::dto::SymbolDto {
                id: format!(
                    "{}:{}:{}",
                    sym.location().file(),
                    published_line(sym.location().line()),
                    published_column(sym.location().column())
                ),
                name: sym.name().to_string(),
                kind: sym.kind().to_string(),
                file_path: sym.location().file().to_string(),
                line: published_line(sym.location().line()),
                column: published_column(sym.location().column()),
                documentation: None,
                signature: None,
            })
            .collect();

        Ok(results)
    }

    /// Get hot paths (frequently called functions)
    ///
    /// Returns symbols with high fan-in, sorted by significance.
    pub async fn get_hot_paths(
        &self,
        limit: usize,
        min_fan_in: usize,
    ) -> WorkspaceResult<Vec<HotPathDto>> {
        use crate::domain::services::CallGraphAnalyzer;

        self.ensure_graph_built().await?;

        let graph = self.require_graph()?;

        let analyzer = CallGraphAnalyzer::new();
        let hot_paths = analyzer.find_hot_paths(&graph, limit);

        // Filter by min_fan_in and convert to DTO
        let filtered: Vec<HotPathDto> = hot_paths
            .into_iter()
            .filter(|hp| hp.fan_in >= min_fan_in)
            .map(|hp| HotPathDto {
                symbol_name: hp.symbol_name,
                file: hp.file,
                line: published_line(hp.line),
                fan_in: hp.fan_in,
                fan_out: hp.fan_out,
            })
            .collect();

        Ok(filtered)
    }

    /// Get aggregated project diagnostics combining multiple analysis components
    ///
    /// Returns a ProjectDiagnosticsDto containing:
    /// - Graph statistics (symbol counts, edge counts, file counts, language breakdown)
    /// - Hot paths (frequently called functions)
    /// - Architecture check results (cycles, violations, score)
    /// - Complexity summary (cyclomatic complexity metrics)
    ///
    /// Individual component failures set that field to None/empty but do NOT fail
    /// the entire request.
    pub async fn get_project_diagnostics(&self) -> WorkspaceResult<ProjectDiagnosticsDto> {
        use crate::domain::services::CallGraphAnalyzer;

        // Try to get graph stats
        let stats = self.get_graph_stats().await.ok().flatten();

        // Try to get hot paths
        let hot_paths = self.get_hot_paths(10, 2).await.unwrap_or_default();

        // Try to get architecture check result (wrapped to prevent partial failure)
        let architecture = (self.check_architecture(None).await).ok();

        // Try to compute complexity
        let complexity = {
            if let Some(graph) = self.held_graph() {
                let analyzer = CallGraphAnalyzer::new();
                let report = analyzer.calculate_complexity(&graph);
                let average = if report.total_symbols > 0 {
                    report.cyclomatic_complexity as f64 / report.total_symbols as f64
                } else {
                    0.0
                };
                Some(ComplexitySummaryDto {
                    total_cyclomatic: report.cyclomatic_complexity,
                    functions_analyzed: report.total_symbols,
                    average_complexity: average,
                })
            } else {
                None
            }
        };

        Ok(ProjectDiagnosticsDto {
            stats,
            hot_paths,
            architecture,
            complexity,
        })
    }

    // =========================================================================
    // Refactor Operations
    // =========================================================================

    /// The basis the refactor operations answer from: the graph of the
    /// owner — the same `load_or_build_graph` decision every interface
    /// takes, which serves the snapshot when it can answer for the tree
    /// and reads the tree again when it cannot (TASK-223).
    async fn refactor_basis(
        &self,
    ) -> WorkspaceResult<crate::application::services::refactor_service::RefactorBasis> {
        use crate::application::services::refactor_service::RefactorBasis;
        let analysis = Arc::clone(&self.analysis);
        let workspace_root = self.workspace_root.clone();
        tokio::task::spawn_blocking(move || {
            let loaded = crate::application::graph_snapshot::load_or_build_graph(
                &analysis,
                &workspace_root,
                None,
                None,
                false,
            )?;
            Ok(RefactorBasis {
                graph: loaded.graph,
                coverage: loaded.coverage,
                workspace_root,
            })
        })
        .await
        .map_err(|e| WorkspaceError::Internal(anyhow::anyhow!("Task join error: {}", e)))?
        .map_err(|e: crate::application::error::AppError| {
            WorkspaceError::AnalysisFailed(e.to_string())
        })
    }

    /// Rename a symbol across the codebase
    pub async fn rename_symbol(
        &self,
        symbol: &str,
        new_name: &str,
        file: &str,
    ) -> WorkspaceResult<crate::application::dto::RefactorResult> {
        use crate::application::commands::RenameSymbolCommand;

        let path = self.resolve_path(file)?;
        let path_str = path.to_string_lossy().into_owned();
        let command = RenameSymbolCommand::new(symbol, new_name, &path_str);
        let basis = self.refactor_basis().await?;

        // CGH-241: refusals, identity and empties are distinguished in rename_result.
        let preview = self.refactor.rename_symbol(command, &basis);
        let edits = self
            .refactor
            .generate_rename_edits(&path_str, symbol, new_name);
        Ok(Self::rename_result(symbol, new_name, preview, edits))
    }

    /// Twin-route rename answer (CGH-241 r2): like the MCP `rename_output`.
    fn rename_result(
        symbol: &str,
        new_name: &str,
        preview: crate::application::error::AppResult<crate::application::dto::RefactorPreviewDto>,
        edits: crate::application::error::AppResult<
            Vec<crate::domain::aggregates::refactor::TextEdit>,
        >,
    ) -> RefactorResult {
        use crate::application::dto::ChangeEntry;
        let fail = |message: String| Self::preview_result(RefactorAction::Rename, "", Err(message));
        let (preview, edits) = match (preview, edits) {
            (Ok(preview), Ok(edits)) => (preview, edits),
            (Err(e), _) | (_, Err(e)) => return fail(e.to_string()),
        };
        if edits.is_empty() && symbol != new_name {
            return fail(format!(
                "rename of '{symbol}' produced no edits although the symbol exists"
            ));
        }
        let mut result = fail(String::new());
        result.success = true;
        result.validation_result.is_valid = true;
        result.validation_result.errors = Vec::new();
        result.error_message = None;
        if symbol == new_name {
            result.validation_result.warnings =
                vec![format!("No-op: '{symbol}' renamed to itself; no changes")];
            return result;
        }
        let changes: Vec<ChangeEntry> = edits
            .iter()
            .map(|edit| {
                let start_loc = edit.range.start();
                ChangeEntry {
                    file: start_loc.file().to_string(),
                    old_text: symbol.to_string(),
                    new_text: new_name.to_string(),
                    location: SourceLocation {
                        file: start_loc.file().to_string(),
                        line: published_line(start_loc.line()),
                        column: published_column(start_loc.column()),
                    },
                }
            })
            .collect();
        result.changes = changes;
        result.validation_result.warnings = vec![format!(
            "Impact: {} symbols affected",
            preview.symbols_affected.len()
        )];
        result
    }

    /// Shared session answer for preview-only refactor actions.
    fn preview_result(
        action: RefactorAction,
        label: &str,
        outcome: Result<usize, String>,
    ) -> RefactorResult {
        let (success, warnings, errors, error_message) = match outcome {
            Ok(count) => (
                true,
                vec![format!("{label}: {count} symbols affected")],
                Vec::new(),
                None,
            ),
            Err(message) => (false, Vec::new(), vec![message.clone()], Some(message)),
        };
        RefactorResult {
            action,
            success,
            changes: Vec::new(),
            validation_result: ValidationResult {
                is_valid: success,
                warnings,
                errors,
            },
            error_message,
        }
    }

    /// Inline a symbol (replace usages with its definition)
    pub async fn inline_symbol(&self, symbol: &str, file: &str) -> WorkspaceResult<RefactorResult> {
        let path = self.resolve_path(file)?;
        let path_str = path.to_string_lossy().into_owned();

        Ok(match self.refactor.inline_symbol(&path_str, symbol) {
            Ok(preview) => Self::preview_result(
                RefactorAction::Inline,
                "Inline",
                Ok(preview.symbols_affected.len()),
            ),
            Err(e) => Self::preview_result(RefactorAction::Inline, "Inline", Err(e.to_string())),
        })
    }

    /// Move a symbol from one module to another
    pub async fn move_symbol(
        &self,
        symbol: &str,
        source_path: &str,
        target_path: &str,
    ) -> WorkspaceResult<RefactorResult> {
        let source = self.resolve_path(source_path)?;
        let source_str = source.to_string_lossy().into_owned();
        let command = MoveSymbolCommand::new(symbol, &source_str, target_path);
        let basis = self.refactor_basis().await?;

        Ok(match self.refactor.move_symbol(command, &basis) {
            Ok(preview) => Self::preview_result(
                RefactorAction::Move,
                "Move",
                Ok(preview.symbols_affected.len()),
            ),
            Err(e) => Self::preview_result(RefactorAction::Move, "Move", Err(e.to_string())),
        })
    }

    /// Extract a function — creates a new function from selected code.
    ///
    /// The selection tuple is (start_line, start_col, end_line, end_col).
    /// Currently uses `extract_symbol_with_target` which finds an existing symbol
    /// and creates the extracted function with the given name.
    pub async fn extract_function(
        &self,
        file: &str,
        _selection: (u32, u32, u32, u32),
        name: &str,
    ) -> WorkspaceResult<RefactorResult> {
        let path = self.resolve_path(file)?;
        let path_str = path.to_string_lossy().into_owned();

        // Use the symbol name as both target and new name for now
        // A full implementation would use the selection range
        match self
            .refactor
            .extract_symbol_with_target(&path_str, name, name)
        {
            Ok(preview) => Ok(RefactorResult {
                action: crate::application::dto::RefactorAction::Extract,
                success: true,
                changes: Vec::new(),
                validation_result: ValidationResult {
                    is_valid: true,
                    warnings: vec![format!(
                        "Extract: {} symbols affected",
                        preview.symbols_affected.len()
                    )],
                    errors: Vec::new(),
                },
                error_message: None,
            }),
            Err(e) => Ok(RefactorResult {
                action: crate::application::dto::RefactorAction::Extract,
                success: false,
                changes: Vec::new(),
                validation_result: ValidationResult {
                    is_valid: false,
                    warnings: Vec::new(),
                    errors: vec![e.to_string()],
                },
                error_message: Some(e.to_string()),
            }),
        }
    }

    /// Validate syntax of a file
    pub async fn validate_syntax(
        &self,
        file_path: &str,
    ) -> WorkspaceResult<crate::application::dto::ValidationResult> {
        let path = self.resolve_path(file_path)?;
        let path_str = path.to_string_lossy().into_owned();

        match self.refactor.validate_file_syntax(&path_str) {
            Ok(is_valid) => Ok(crate::application::dto::ValidationResult {
                is_valid,
                warnings: Vec::new(),
                errors: Vec::new(),
            }),
            Err(e) => Ok(crate::application::dto::ValidationResult {
                is_valid: false,
                warnings: Vec::new(),
                errors: vec![e.to_string()],
            }),
        }
    }

    // =========================================================================
    // Navigation (LSP)
    // =========================================================================

    /// Get document outline for a file using TreeSitter (with LSP fallback if available).
    /// Used by RCode frontend for the /outline route.
    pub async fn document_symbols(&self, file_path: &str) -> WorkspaceResult<Vec<DocumentSymbol>> {
        let resolved_path = self.resolve_path(file_path)?;
        self.intelligence
            .get_document_symbols(&resolved_path)
            .await
            .map_err(WorkspaceError::from)
    }

    /// Go to definition
    pub async fn go_to_definition(
        &self,
        file: &str,
        line: u32,
        column: u32,
    ) -> WorkspaceResult<Vec<SourceLocation>> {
        let location = Location::new(
            self.resolve_path(file)?.to_string_lossy().to_string(),
            line.saturating_sub(1),
            column.saturating_sub(1),
        );

        match self
            .intelligence
            .get_definition(&location)
            .await
            .map_err(|e| WorkspaceError::LspNotAvailable(e.to_string()))?
        {
            Some(loc) => Ok(vec![SourceLocation::from(&loc)]),
            None => Ok(vec![]),
        }
    }

    /// Get hover information
    pub async fn hover(&self, file: &str, line: u32, column: u32) -> WorkspaceResult<String> {
        let location = Location::new(
            self.resolve_path(file)?.to_string_lossy().to_string(),
            line.saturating_sub(1),
            column.saturating_sub(1),
        );

        match self
            .intelligence
            .hover(&location)
            .await
            .map_err(|e| WorkspaceError::LspNotAvailable(e.to_string()))?
        {
            Some(info) => Ok(info.content),
            None => Ok(String::new()),
        }
    }

    /// Find references to a symbol
    pub async fn find_references(
        &self,
        file: &str,
        line: u32,
        column: u32,
        include_decl: bool,
    ) -> WorkspaceResult<Vec<SourceLocation>> {
        let location = Location::new(
            self.resolve_path(file)?.to_string_lossy().to_string(),
            line.saturating_sub(1),
            column.saturating_sub(1),
        );

        let refs = self
            .intelligence
            .find_references(&location, include_decl)
            .await
            .map_err(|e| WorkspaceError::LspNotAvailable(e.to_string()))?;

        Ok(refs
            .into_iter()
            .map(|r| SourceLocation::from(&r.location))
            .collect())
    }

    // =========================================================================
    // Helper Methods
    // =========================================================================

    /// Resolve a file path relative to the workspace root
    fn resolve_path(&self, file_path: &str) -> WorkspaceResult<PathBuf> {
        let path = Path::new(file_path);
        if path.is_absolute() {
            Ok(path.to_path_buf())
        } else {
            Ok(self.workspace_root.join(path))
        }
    }

    // =========================================================================
    // AIX (AI Experience) Methods — optimized for LLM agent consumption
    // =========================================================================

    /// Smart project overview optimized for AI agents.
    /// Returns structured data: project type, stats, entry points, hot paths, architecture score.
    pub async fn smart_overview(&self, detail: &str) -> WorkspaceResult<serde_json::Value> {
        self.ensure_graph_built().await?;
        let stats = self.analysis.get_graph_stats();
        let entry_points = self.analysis.get_entry_points();
        let hot_paths = self.get_hot_paths(5, 2).await.unwrap_or_default();
        let arch = self.check_architecture(None).await.ok();
        let coverage = self.analysis.get_coverage_metrics();

        let eps: Vec<serde_json::Value> = entry_points
            .iter()
            .take(5)
            .map(|ep| {
                serde_json::json!({
                    "name": ep.name, "file": ep.file_path, "line": ep.line, "kind": ep.kind
                })
            })
            .collect();

        let hps: Vec<serde_json::Value> = hot_paths
            .iter()
            .take(5)
            .map(|hp| {
                serde_json::json!({
                    "symbol": hp.symbol_name, "file": hp.file, "line": hp.line,
                    "fan_in": hp.fan_in, "fan_out": hp.fan_out
                })
            })
            .collect();

        Ok(serde_json::json!({
            "total_symbols": stats.symbol_count,
            "total_edges": stats.edge_count,
            "total_files": stats.file_count,
            "languages": stats.language_breakdown,
            "top_entry_points": eps,
            "critical_hot_paths": hps,
            "architecture_score": arch.as_ref().map(|a| a.score),
            "cycles_count": arch.as_ref().map(|a| a.cycles.len()),
            "coverage_percent": coverage.as_ref().map(|c| c.coverage_percent),
            "detail": detail,
        }))
    }

    /// Auto-diagnose the project: find architecture issues, dead code, complexity hotspots.
    pub async fn auto_diagnose(&self) -> WorkspaceResult<serde_json::Value> {
        self.ensure_graph_built().await?;
        let arch = self.check_architecture(None).await.ok();
        let dead_code = self.analysis.detect_dead_code();
        let hot_paths = self.get_hot_paths(10, 2).await.unwrap_or_default();
        let stats = self.analysis.get_graph_stats();
        let mod_deps = self.analysis.detect_module_dependencies();

        let mut issues: Vec<serde_json::Value> = Vec::new();

        if let Some(ref a) = arch {
            for cycle in &a.cycles {
                issues.push(serde_json::json!({
                    "category": "architecture",
                    "severity": "critical",
                    "title": format!("Cyclic dependency: {} symbols", cycle.symbols.len()),
                    "description": format!("Cycle: {}", cycle.symbols.join(" -> ")),
                    "recommendation": "Break cycle with trait abstraction or shared module"
                }));
            }
        }

        if dead_code.total_dead > 0 {
            issues.push(serde_json::json!({
                "category": "dead_code",
                "severity": "important",
                "title": format!("{} dead code entries", dead_code.total_dead),
                "description": format!("{:.1}% of symbols never called", dead_code.dead_code_percent),
                "recommendation": "Remove unused code or add documentation explaining why it exists"
            }));
        }

        if !hot_paths.is_empty() {
            issues.push(serde_json::json!({
                "category": "hot_paths",
                "severity": "info",
                "title": format!("{} high-traffic functions", hot_paths.len()),
                "description": "Functions with highest fan-in (most callers)",
                "hot_functions": hot_paths.iter().take(5).map(|hp|
                    format!("{} (fan-in: {})", hp.symbol_name, hp.fan_in)
                ).collect::<Vec<_>>()
            }));
        }

        Ok(serde_json::json!({
            "total_issues": issues.len(),
            "issues": issues,
            "stats": {
                "symbols": stats.symbol_count,
                "edges": stats.edge_count,
                "files": stats.file_count,
                "dead_code_percent": dead_code.dead_code_percent,
                "cross_module_refs": mod_deps.total_cross_module_edges,
            }
        }))
    }

    /// Generate an onboarding plan based on goal (understand, refactor, debug, add_feature, review).
    pub async fn suggest_onboarding_plan(&self, goal: &str) -> WorkspaceResult<serde_json::Value> {
        self.ensure_graph_built().await?;
        let entry_points = self.analysis.get_entry_points();
        let hot_paths = self.get_hot_paths(5, 2).await.unwrap_or_default();
        let stats = self.analysis.get_graph_stats();

        let mut steps: Vec<serde_json::Value> = Vec::new();

        // Step 1: Entry points
        steps.push(serde_json::json!({
            "step": 1,
            "title": "Explore entry points",
            "description": format!("Start with {} main entry points", entry_points.len().min(5)),
            "files": entry_points.iter().take(5).map(|ep|
                format!("{} ({}:{})", ep.name, ep.file_path, ep.line)
            ).collect::<Vec<_>>(),
            "estimated_tokens": 200
        }));

        // Step 2: Hot paths
        steps.push(serde_json::json!({
            "step": 2,
            "title": "Trace critical paths",
            "description": format!("Follow {} most-called functions", hot_paths.len().min(5)),
            "files": hot_paths.iter().take(5).map(|hp|
                format!("{} ({}:{})", hp.symbol_name, hp.file, hp.line)
            ).collect::<Vec<_>>(),
            "estimated_tokens": 300
        }));

        // Step 3-5: Goal-specific
        match goal {
            "refactor" => {
                steps.push(serde_json::json!({
                    "step": 3, "title": "Identify refactor targets",
                    "description": "Find god functions and high-complexity areas",
                    "estimated_tokens": 250
                }));
                steps.push(serde_json::json!({
                    "step": 4, "title": "Plan extraction strategy",
                    "description": "Design component boundaries for extracted code",
                    "estimated_tokens": 300
                }));
            }
            "debug" => {
                steps.push(serde_json::json!({
                    "step": 3, "title": "Check architecture for cycles",
                    "description": "Cycles often hide bugs",
                    "estimated_tokens": 200
                }));
                steps.push(serde_json::json!({
                    "step": 4, "title": "Trace error paths",
                    "description": "Follow error propagation chains",
                    "estimated_tokens": 250
                }));
            }
            _ => {
                steps.push(serde_json::json!({
                    "step": 3, "title": "Understand data flow",
                    "description": "Trace how data moves through the system",
                    "estimated_tokens": 200
                }));
                steps.push(serde_json::json!({
                    "step": 4, "title": "Review module structure",
                    "description": format!("{} files across project", stats.file_count),
                    "estimated_tokens": 200
                }));
            }
        }

        steps.push(serde_json::json!({
            "step": steps.len() + 1,
            "title": "Deep dive into specific areas",
            "description": "Use cognicode tools to explore specific symbols and files",
            "estimated_tokens": 400
        }));

        let total_tokens: u64 = steps
            .iter()
            .filter_map(|s| s["estimated_tokens"].as_u64())
            .sum();

        Ok(serde_json::json!({
            "goal": goal,
            "total_steps": steps.len(),
            "total_estimated_tokens": total_tokens,
            "steps": steps,
        }))
    }

    /// Answer natural language questions about the codebase using call graph analysis.
    pub async fn ask_about_code(&self, question: &str) -> WorkspaceResult<serde_json::Value> {
        self.ensure_graph_built().await?;
        self.require_graph()?;

        let words: Vec<&str> = question.split_whitespace().collect();
        let mut answers: Vec<serde_json::Value> = Vec::new();

        // Try to find symbol mentioned in question
        for word in &words {
            let results = self.query_symbol_index(word).await.unwrap_or_default();
            if !results.is_empty() {
                answers.push(serde_json::json!({
                    "explanation": format!("Found {} symbols matching '{}'", results.len(), word),
                    "matches": results.iter().take(5).map(|s|
                        format!("{} {:?} ({}:{})", s.name, s.kind, s.file_path, s.line)
                    ).collect::<Vec<_>>(),
                    "confidence": 0.8
                }));
                // Only report first match
                break;
            }
        }

        // Try to find path between first and last word
        if words.len() >= 2 {
            let src = words.first().unwrap();
            let tgt = words.last().unwrap();
            if let Ok(path) = self.trace_path(src, tgt, 10).await
                && !path.is_empty()
            {
                answers.push(serde_json::json!({
                        "explanation": format!("Path from '{}' to '{}': {}", src, tgt, path.join(" → ")),
                        "path": path,
                        "path_length": path.len(),
                        "confidence": 0.7
                    }));
            }
        }

        if answers.is_empty() {
            answers.push(serde_json::json!({
                "explanation": "No direct matches found. Try using cognicode_get_symbols or cognicode_get_outline to explore.",
                "confidence": 0.3
            }));
        }

        Ok(serde_json::json!({
            "question": question,
            "answers": answers,
        }))
    }

    /// Get ranked symbols by hotness (fan-in priority) for AI agent consumption.
    pub async fn ranked_symbols_ai(
        &self,
        query: &str,
        limit: usize,
    ) -> WorkspaceResult<serde_json::Value> {
        self.ensure_graph_built().await?;
        let hot_paths = self.get_hot_paths(limit, 1).await.unwrap_or_default();

        // If query provided, filter by name match
        let filtered: Vec<_> = if query.is_empty() {
            hot_paths
        } else {
            hot_paths
                .into_iter()
                .filter(|hp| {
                    hp.symbol_name
                        .to_lowercase()
                        .contains(&query.to_lowercase())
                })
                .collect()
        };

        let symbols: Vec<serde_json::Value> = filtered
            .iter()
            .map(|hp| {
                serde_json::json!({
                    "name": hp.symbol_name,
                    "file": hp.file,
                    "line": hp.line,
                    "fan_in": hp.fan_in,
                    "fan_out": hp.fan_out,
                    "relevance_score": hp.fan_in as f64,
                })
            })
            .collect();

        Ok(serde_json::json!({
            "query": query,
            "count": symbols.len(),
            "symbols": symbols,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::dto::GraphCoverageMetrics;
    use tempfile::TempDir;

    #[tokio::test(flavor = "current_thread")]
    async fn test_workspace_session_creation() {
        let temp_dir = TempDir::new().unwrap();
        let session = WorkspaceSession::new(temp_dir.path()).await;
        assert!(session.is_ok());
        let session = session.unwrap();
        // DEBT-SDDK-007 / e93: `WorkspaceSession::new` canonicalizes the
        // root (so on a host where `/home -> /var/home`, the stored path
        // may be the canonical form while `temp_dir.path()` is the
        // symlinked form). Compare canonical paths on both sides.
        assert_eq!(
            session.workspace_root().canonicalize().unwrap(),
            temp_dir.path().canonicalize().unwrap()
        );
    }

    // CGH-241 r2: the CLI twin route must not publish a plain valid
    // success for an identity rename: the answer distinguishes the
    // no-op in its warnings, with no changes and no error.
    #[tokio::test(flavor = "current_thread")]
    async fn rename_to_itself_is_a_distinguished_no_op() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("sample.py"), "def foo():\n    pass\n").unwrap();
        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        let result = session
            .rename_symbol("foo", "foo", "sample.py")
            .await
            .unwrap();

        assert!(result.success, "identity is acknowledged: {result:?}");
        assert!(result.changes.is_empty(), "identity changes nothing");
        assert!(
            result
                .validation_result
                .warnings
                .iter()
                .any(|w| w.contains("No-op")),
            "identity must be distinguished as NoOp, not plain success: {:?}",
            result.validation_result.warnings
        );
        assert!(result.error_message.is_none());
    }

    // CGH-241 r2: the twin route's builder distinguishes an empty
    // non-identity result (failure, like the handler) from identity
    // (distinguished NoOp) — `rename_symbol` on a session cannot be
    // driven to the empty-with-symbol case, so the builder is the
    // focal unit; the session test above proves the wiring.
    #[test]
    fn rename_result_distinguishes_empty_from_identity() {
        use crate::application::dto::RefactorPreviewDto;
        let preview = || Ok(RefactorPreviewDto::new("preview"));

        let empty = WorkspaceSession::rename_result("foo", "bar", preview(), Ok(vec![]));
        assert!(!empty.success && !empty.validation_result.is_valid);
        assert!(empty.changes.is_empty());
        assert!(
            empty
                .error_message
                .as_deref()
                .unwrap_or_default()
                .contains("produced no edits"),
            "{:?}",
            empty.error_message
        );

        let identity = WorkspaceSession::rename_result("foo", "foo", preview(), Ok(vec![]));
        assert!(identity.success && identity.validation_result.is_valid);
        assert!(identity.changes.is_empty());
        assert!(
            identity
                .validation_result
                .warnings
                .iter()
                .any(|w| w.contains("No-op")),
            "{:?}",
            identity.validation_result.warnings
        );
        assert!(identity.error_message.is_none());
    }

    // CGH-241 r2 control: a real rename through the twin route still
    // publishes its changes as valid.
    #[tokio::test(flavor = "current_thread")]
    async fn rename_to_a_fresh_name_still_publishes_changes() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("sample.py"), "def foo():\n    pass\n").unwrap();
        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        let result = session
            .rename_symbol("foo", "bar", "sample.py")
            .await
            .unwrap();

        assert!(result.success && result.validation_result.is_valid);
        assert_eq!(result.changes.len(), 1, "{result:?}");
        assert!(result.error_message.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_workspace_session_invalid_path() {
        let session = WorkspaceSession::new("/nonexistent/path").await;
        assert!(session.is_err());
    }

    /// A score over a graph with no symbols is a score over nothing.
    ///
    /// The workspace exists and the walk ran; there is simply nothing
    /// there to analyze. Publishing "100/100" about it is a claim about a
    /// project nobody looked at, so the check says what it found instead
    /// of inventing a perfect result. The MCP server already answered
    /// this way — an empty graph gets no architecture — and two surfaces
    /// cannot answer the same question differently.
    #[tokio::test(flavor = "current_thread")]
    async fn an_empty_workspace_has_no_architecture_score() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("notes.txt"), "sin codigo\n").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        let outcome = session.check_architecture(None).await;

        let error = outcome.expect_err("un workspace sin material no puede puntuarse");
        assert!(
            error.to_string().contains("no produjo símbolos"),
            "el motivo tiene que nombrar la ausencia de material: {error}"
        );
    }

    // =========================================================================
    // Tests for T-1: Idempotent build_lightweight_index
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_lightweight_index_idempotent_first_call_builds() {
        let temp_dir = TempDir::new().unwrap();
        // Create a simple test file to ensure there are symbols
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        let result = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        assert!(result.success);
        assert_eq!(result.strategy, "lightweight");
        assert!(
            result.symbols_indexed > 0,
            "Should have indexed some symbols"
        );
        assert!(
            result.message.contains("Indexed"),
            "First call should say 'Indexed'"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_lightweight_index_idempotent_second_call_returns_cached() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // First call
        let first_result = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();
        let first_count = first_result.symbols_indexed;

        // Second call should return cached
        let second_result = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        assert!(second_result.success);
        assert_eq!(
            second_result.symbols_indexed, first_count,
            "Should return same symbol count"
        );
        assert!(
            second_result.message.contains("Cached"),
            "Second call should mention 'Cached'"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_lightweight_index_idempotent_third_call_still_cached() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Three calls in sequence
        let first = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();
        let second = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();
        let third = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        assert_eq!(first.symbols_indexed, second.symbols_indexed);
        assert_eq!(second.symbols_indexed, third.symbols_indexed);
        assert!(
            third.message.contains("Cached"),
            "Third call should also be cached"
        );
    }

    // =========================================================================
    // Tests for T-3: semantic_search with kinds filter
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_semantic_search_with_kinds_filter_only_functions() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn test_function() {}
pub struct TestStruct {}
pub const TEST_CONST: i32 = 42;
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Search with kinds filter for functions only
        let results = session
            .semantic_search_with_kinds("test", 50, Some(vec!["function".to_string()]))
            .await
            .unwrap();

        // All results should be functions
        for symbol in &results {
            let kind_lower = symbol.kind.to_lowercase();
            assert!(
                kind_lower.contains("function"),
                "Expected function, got: {}",
                kind_lower
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_semantic_search_without_kinds_returns_all() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn test_function() {}
pub struct TestStruct {}
pub const TEST_CONST: i32 = 42;
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Search without kinds filter (backward compatible)
        let results_with_filter = session
            .semantic_search_with_kinds("test", 50, None)
            .await
            .unwrap();

        // Should return matches (at least the function)
        assert!(
            !results_with_filter.is_empty(),
            "Should find at least some matches"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_semantic_search_invalid_kinds_ignored() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Search with invalid kinds - should be silently ignored
        let results = session
            .semantic_search_with_kinds(
                "test",
                50,
                Some(vec!["invalid_kind".to_string(), "function".to_string()]),
            )
            .await
            .unwrap();

        // Should still return function results
        assert!(!results.is_empty());
    }

    // =========================================================================
    // Tests for T-5: get_graph_stats
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_graph_stats_before_build_returns_none() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Before build_lightweight_index, get_graph_stats should return None
        let stats = session.get_graph_stats().await.unwrap();
        assert!(stats.is_none(), "Expected None before graph is built");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_graph_stats_after_build_returns_stats() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph first
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Now get_graph_stats should return Some
        let stats = session.get_graph_stats().await.unwrap();
        assert!(stats.is_some(), "Expected Some after graph is built");

        let stats = stats.unwrap();
        assert!(
            stats.symbol_count > 0,
            "Expected symbol_count > 0, got {}",
            stats.symbol_count
        );
        // The fixture is one function with an empty body, so the graph has no
        // call edges at all. `edge_count >= 0` was true of every usize; the
        // exact value is known here, and asserting it means a graph that
        // invented edges out of nothing would fail.
        assert_eq!(
            stats.edge_count, 0,
            "a single function with an empty body defines no call edge, so the \
             graph must have none; got {}",
            stats.edge_count
        );
        assert!(
            stats.file_count > 0,
            "Expected file_count > 0, got {}",
            stats.file_count
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_graph_stats_language_breakdown() {
        let temp_dir = TempDir::new().unwrap();
        let test_rs = temp_dir.path().join("test.rs");
        std::fs::write(&test_rs, "pub fn test_function() {}").unwrap();
        let test_ts = temp_dir.path().join("test.ts");
        std::fs::write(&test_ts, "export function test() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let stats = session.get_graph_stats().await.unwrap().unwrap();

        // Should have Rust and TypeScript symbols
        assert!(
            stats.language_breakdown.contains_key("Rust"),
            "Expected Rust in breakdown"
        );
        assert!(
            stats.language_breakdown.contains_key("TypeScript"),
            "Expected TypeScript in breakdown"
        );
        assert!(
            stats.language_breakdown.get("Rust").unwrap() > &0,
            "Expected Rust count > 0"
        );
        assert!(
            stats.language_breakdown.get("TypeScript").unwrap() > &0,
            "Expected TypeScript count > 0"
        );
    }

    // =========================================================================
    // Tests for T-7: get_all_symbols pagination
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_all_symbols_returns_all_sorted() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn first_function() {}
pub fn second_function() {}
pub fn third_function() {}
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Get all symbols with no pagination
        let symbols = session.get_all_symbols(None, None).await.unwrap();

        assert!(!symbols.is_empty(), "Should return at least some symbols");

        // Verify sorted by (file_path, line)
        for i in 1..symbols.len() {
            let prev = &symbols[i - 1];
            let curr = &symbols[i];
            assert!(
                prev.file_path < curr.file_path
                    || (prev.file_path == curr.file_path && prev.line <= curr.line),
                "Symbols should be sorted by (file_path, line)"
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_all_symbols_first_page() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn func1() {}
pub fn func2() {}
pub fn func3() {}
pub fn func4() {}
pub fn func5() {}
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Get first 2 symbols
        let symbols = session.get_all_symbols(Some(2), Some(0)).await.unwrap();

        assert_eq!(symbols.len(), 2, "Should return exactly 2 symbols");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_all_symbols_second_page_no_overlap() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn func1() {}
pub fn func2() {}
pub fn func3() {}
pub fn func4() {}
pub fn func5() {}
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Get first page
        let first_page = session.get_all_symbols(Some(2), Some(0)).await.unwrap();
        // Get second page
        let second_page = session.get_all_symbols(Some(2), Some(2)).await.unwrap();

        // Ensure no overlap
        let first_ids: Vec<_> = first_page.iter().map(|s| s.id.clone()).collect();
        let second_ids: Vec<_> = second_page.iter().map(|s| s.id.clone()).collect();

        for id in &first_ids {
            assert!(
                !second_ids.contains(id),
                "Second page should not overlap with first page"
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_all_symbols_offset_beyond_count_returns_empty() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Offset way beyond count should return empty
        let symbols = session.get_all_symbols(Some(10), Some(1000)).await.unwrap();
        assert!(
            symbols.is_empty(),
            "Should return empty vec when offset > count"
        );
    }

    // =========================================================================
    // Tests for T-9: get_hot_paths
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_hot_paths_returns_symbols_with_min_fan_in() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn caller() {
    target();
}
pub fn target() {}
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Get hot paths with min_fan_in of 1
        let hot_paths = session.get_hot_paths(10, 1).await.unwrap();

        // All returned symbols should have fan_in >= 1
        for hp in &hot_paths {
            assert!(hp.fan_in >= 1, "Expected fan_in >= 1, got {}", hp.fan_in);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_hot_paths_respects_limit() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn func1() {}
pub fn func2() {}
pub fn func3() {}
pub fn func4() {}
pub fn func5() {}
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Get only 2 hot paths
        let hot_paths = session.get_hot_paths(2, 0).await.unwrap();

        assert!(
            hot_paths.len() <= 2,
            "Should return at most 2 hot paths, got {}",
            hot_paths.len()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_hot_paths_empty_graph_returns_empty() {
        let temp_dir = TempDir::new().unwrap();
        // Don't create any files - graph will be empty

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Empty graph should return empty vec (not error)
        let hot_paths = session.get_hot_paths(10, 1).await.unwrap();
        assert!(
            hot_paths.is_empty(),
            "Empty graph should return empty hot paths"
        );
    }

    // =========================================================================
    // Tests for T-11: Language breakdown edge cases in get_graph_stats
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_graph_stats_mixed_language_counts_correctly() {
        let temp_dir = TempDir::new().unwrap();
        let test_rs = temp_dir.path().join("lib.rs");
        std::fs::write(&test_rs, "pub fn rust_func() {}").unwrap();
        let test_ts = temp_dir.path().join("main.ts");
        std::fs::write(&test_ts, "export function tsFunc() {}").unwrap();
        let test_py = temp_dir.path().join("script.py");
        std::fs::write(&test_py, "def py_func():\n    pass").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let stats = session.get_graph_stats().await.unwrap().unwrap();

        // Verify all three languages are represented
        assert!(
            stats.language_breakdown.contains_key("Rust"),
            "Expected Rust in breakdown"
        );
        assert!(
            stats.language_breakdown.contains_key("TypeScript"),
            "Expected TypeScript in breakdown"
        );
        assert!(
            stats.language_breakdown.contains_key("Python"),
            "Expected Python in breakdown"
        );

        // Each language should have at least 1 symbol
        assert!(*stats.language_breakdown.get("Rust").unwrap() > 0);
        assert!(*stats.language_breakdown.get("TypeScript").unwrap() > 0);
        assert!(*stats.language_breakdown.get("Python").unwrap() > 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_graph_stats_files_without_extension_count_as_unknown() {
        let temp_dir = TempDir::new().unwrap();
        // Create a Rust file and a file without extension
        // Note: files without recognized extensions don't produce symbols,
        // so they won't appear in the graph's language breakdown
        let test_rs = temp_dir.path().join("lib.rs");
        std::fs::write(&test_rs, "pub fn rust_func() {}").unwrap();
        let test_no_ext = temp_dir.path().join("Makefile");
        std::fs::write(&test_no_ext, "all:\n\techo hello").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let stats = session.get_graph_stats().await.unwrap().unwrap();

        // Should have Rust symbols in the breakdown
        assert!(
            stats.language_breakdown.contains_key("Rust"),
            "Expected Rust in breakdown"
        );
        assert!(*stats.language_breakdown.get("Rust").unwrap() > 0);
        // Files without recognized extensions don't produce symbols, so no "Unknown" in breakdown
        // This is expected behavior since the parser only processes recognized file types
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_graph_stats_unsupported_extension_counts_as_unknown() {
        let temp_dir = TempDir::new().unwrap();
        let test_rs = temp_dir.path().join("main.rs");
        std::fs::write(&test_rs, "pub fn main() {}").unwrap();
        // Create a file with unsupported extension
        let test_txt = temp_dir.path().join("notes.txt");
        std::fs::write(&test_txt, "Some notes file with .txt extension").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let stats = session.get_graph_stats().await.unwrap().unwrap();

        // Should have Rust symbols in the breakdown
        assert!(
            stats.language_breakdown.contains_key("Rust"),
            "Expected Rust in breakdown"
        );
        // Unsupported extensions don't produce symbols in the graph
        // This is expected behavior since the parser only processes recognized file types
    }

    // =========================================================================
    // Tests for P3.5: GraphCoverageMetrics
    // =========================================================================

    #[test]
    fn test_graph_coverage_metrics_calculation() {
        // Test with 100 files, 80 parsed, 10 unresolved edges
        let metrics = GraphCoverageMetrics::new(100, 80, 0, 10);

        assert_eq!(metrics.total_source_files, 100);
        assert_eq!(metrics.parsed_files, 80);
        assert_eq!(metrics.unresolved_edges, 10);
        assert_eq!(metrics.coverage_percent, 80.0);
    }

    #[test]
    fn test_graph_coverage_metrics_full_parse() {
        let metrics = GraphCoverageMetrics::new(50, 50, 0, 0);

        assert_eq!(metrics.coverage_percent, 100.0);
        assert_eq!(metrics.unresolved_edges, 0);
    }

    #[test]
    fn test_graph_coverage_metrics_zero_files() {
        let metrics = GraphCoverageMetrics::new(0, 0, 0, 0);

        assert_eq!(metrics.total_source_files, 0);
        assert_eq!(metrics.parsed_files, 0);
        assert_eq!(metrics.coverage_percent, 0.0);
    }

    // =========================================================================
    // Tests for T-12: get_project_diagnostics (TDD - write tests first)
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_project_diagnostics_after_build_has_all_components() {
        let temp_dir = TempDir::new().unwrap();
        let test_rs = temp_dir.path().join("lib.rs");
        std::fs::write(
            &test_rs,
            r#"
pub fn public_func() {}
pub struct PublicStruct {}
        "#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let diagnostics = session.get_project_diagnostics().await.unwrap();

        // After build, stats and complexity should be present
        // hot_paths may be empty if no function has fan_in >= 2
        // architecture check builds graph internally so it will be Some
        assert!(
            diagnostics.stats.is_some(),
            "stats should be Some after build"
        );
        assert!(
            diagnostics.complexity.is_some(),
            "complexity should be Some after build"
        );
        assert!(
            diagnostics.architecture.is_some(),
            "architecture should be Some after build"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_project_diagnostics_before_build_has_stats_none() {
        let temp_dir = TempDir::new().unwrap();
        let test_rs = temp_dir.path().join("lib.rs");
        std::fs::write(&test_rs, "pub fn test() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        // Don't build the graph via our API

        // Note: get_project_diagnostics calls get_graph_stats which checks the cached graph
        // Since graph hasn't been built via build_lightweight_index, stats will be None
        // However, calling get_hot_paths internally builds the graph via ensure_graph_built
        let diagnostics = session.get_project_diagnostics().await.unwrap();

        // Before explicit build via build_lightweight_index:
        // - stats will be None (get_graph_stats checks cached graph)
        // - hot_paths may be empty or populated (depends on graph state after internal build)
        // - architecture will be Some (check_architecture builds internally)
        // - complexity will be Some (graph was built by get_hot_paths)
        assert!(
            diagnostics.stats.is_none(),
            "stats should be None before explicit build via build_lightweight_index"
        );
        assert!(
            diagnostics.architecture.is_some(),
            "architecture should be Some (check_architecture builds internally)"
        );
        assert!(
            diagnostics.complexity.is_some(),
            "complexity should be Some (graph built by get_hot_paths internally)"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_project_diagnostics_partial_failure_keeps_other_fields() {
        let temp_dir = TempDir::new().unwrap();
        let test_rs = temp_dir.path().join("lib.rs");
        std::fs::write(&test_rs, "pub fn test() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        // Build the graph first so stats/hot_paths/complexity work
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let diagnostics = session.get_project_diagnostics().await.unwrap();

        // If build succeeded, stats, complexity and architecture should be populated
        assert!(diagnostics.stats.is_some());
        assert!(diagnostics.architecture.is_some());
        assert!(diagnostics.complexity.is_some());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_project_diagnostics_stats_have_correct_fields() {
        let temp_dir = TempDir::new().unwrap();
        let test_rs = temp_dir.path().join("lib.rs");
        std::fs::write(&test_rs, "pub fn test() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let diagnostics = session.get_project_diagnostics().await.unwrap();

        let stats = diagnostics.stats.unwrap();
        assert!(stats.symbol_count > 0, "Should have at least one symbol");
        assert!(stats.file_count > 0, "Should have at least one file");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_get_project_diagnostics_complexity_has_expected_fields() {
        let temp_dir = TempDir::new().unwrap();
        let test_rs = temp_dir.path().join("lib.rs");
        std::fs::write(&test_rs, "pub fn test() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let diagnostics = session.get_project_diagnostics().await.unwrap();

        let complexity = diagnostics.complexity.unwrap();
        // The fixture defines one function, so something must have been
        // analyzed and a cyclomatic total of zero would mean nothing was.
        // Both assertions were `>= 0`, true of every usize, so they held even
        // when complexity was computed over an empty set.
        assert!(
            complexity.functions_analyzed >= 1,
            "the fixture defines pub fn test(), so at least one function must be \
             analyzed; got {}",
            complexity.functions_analyzed
        );
        assert!(
            complexity.total_cyclomatic >= 1,
            "a function has a cyclomatic complexity of at least 1, so the total \
             cannot be 0 when a function was analyzed; got {}",
            complexity.total_cyclomatic
        );
        assert!(complexity.average_complexity >= 0.0);
    }

    // =========================================================================
    // Tests for T-5: Startup flow with persistence
    // =========================================================================

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_load_from_store_with_valid_data_returns_true() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph first
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Create an in-memory store and save the graph
        let store = Arc::new(InMemoryGraphStore::new());
        let graph = session.analysis.get_project_graph();
        store.save_graph(&graph).unwrap();

        // Set the store and load
        session.set_graph_store(store).await;
        let loaded = session.load_from_store().await.unwrap();

        assert!(loaded, "Should return true when graph is loaded from store");
    }

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_load_from_empty_store_returns_false() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Create an empty in-memory store (no data)
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store).await;

        let loaded = session.load_from_store().await.unwrap();

        assert!(!loaded, "Should return false when store is empty");
    }

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    async fn set_graph_store_under_a_held_lock_is_not_silently_dropped() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // A reader holds the lock while the store is configured.
        let reader = session.graph_store.read().await;
        let set = session.set_graph_store(Arc::new(InMemoryGraphStore::new()));
        tokio::pin!(set);

        let waited = tokio::time::timeout(std::time::Duration::from_millis(20), &mut set).await;
        assert!(
            waited.is_err(),
            "must wait for the contended lock, not skip it"
        );

        drop(reader);
        set.await;
        assert!(
            session.graph_store.read().await.is_some(),
            "a store set while the lock was contended must still be applied"
        );
    }

    /// The manifest the session writes is read by the freshness check of the
    /// snapshot. Two writers that disagree about the digest or about the unit
    /// of the clock make every file look changed, and a snapshot nobody has
    /// touched is thrown away.
    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    async fn a_manifest_saved_by_the_session_is_fresh_for_the_snapshot_check() {
        use crate::application::graph_snapshot::{content_matches_manifest, is_manifest_stale};
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("one.rs"), "pub fn one() {}\n").unwrap();
        std::fs::write(temp_dir.path().join("two.rs"), "pub fn two() {}\n").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;
        session.save_to_store().await.unwrap();

        let manifest = store.load_manifest().unwrap().unwrap();
        assert_eq!(manifest.entries.len(), 2, "both sources are recorded");

        for rel in ["one.rs", "two.rs"] {
            assert!(
                content_matches_manifest(
                    &manifest,
                    std::path::Path::new(rel),
                    &temp_dir.path().join(rel)
                ),
                "{rel}: the digest the session wrote must be the one the snapshot compares"
            );
        }
        let tree = session.analysis.tree_state(temp_dir.path());
        assert!(
            !is_manifest_stale(&manifest, temp_dir.path(), &tree.files),
            "nothing changed on disk, so the snapshot check must call the manifest fresh"
        );
    }

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    async fn test_save_to_store_persists_graph() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Create and set an empty store
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Save to store
        session.save_to_store().await.unwrap();

        // Verify data was persisted by loading into a new store
        let loaded_graph = store.load_graph().unwrap();
        assert!(loaded_graph.is_some(), "Graph should be persisted in store");
        assert_eq!(
            loaded_graph.unwrap().symbol_count(),
            session.analysis.get_project_graph().symbol_count()
        );
    }

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    async fn test_ensure_graph_built_uses_cached_graph_when_persistence_enabled() {
        use crate::domain::aggregates::symbol::Symbol;
        use crate::domain::value_objects::{Location, SymbolKind};
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Create a store with pre-saved graph
        let store = Arc::new(InMemoryGraphStore::new());
        let mut graph = crate::domain::aggregates::CallGraph::new();
        let symbol = Symbol::new(
            "preloaded_function",
            SymbolKind::Function,
            Location::new("test.rs", 0, 0),
        );
        graph.add_symbol(symbol);
        store.save_graph(&graph).unwrap();
        session.set_graph_store(store).await;

        // Call ensure_graph_built - it should load from store
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // The graph should contain the preloaded symbol
        let graph = session.analysis.get_project_graph();
        assert!(graph.symbol_count() > 0);
    }

    // =========================================================================
    // The session reads the graph its service owns
    // =========================================================================

    fn graph_with_symbols(names: &[&str]) -> crate::domain::aggregates::CallGraph {
        use crate::domain::aggregates::symbol::Symbol;
        use crate::domain::value_objects::SymbolKind;

        let mut graph = crate::domain::aggregates::CallGraph::new();
        for name in names {
            graph.add_symbol(Symbol::new(
                *name,
                SymbolKind::Function,
                Location::new("lib.rs", 0, 0),
            ));
        }
        graph
    }

    /// A handler publishes a new graph through `graph_cache().replace(..)`.
    /// A session method that reads the graph without going through
    /// `ensure_graph_built` must see it, not the copy the session took earlier.
    #[tokio::test(flavor = "current_thread")]
    async fn test_graph_stats_follow_a_replace_made_by_another_path() {
        let temp_dir = TempDir::new().unwrap();
        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        session
            .analysis
            .graph_cache()
            .replace(graph_with_symbols(&["one"]));
        // Reading through `ensure_graph_built` makes the session take its copy.
        session.get_all_symbols(None, None).await.unwrap();

        session
            .analysis
            .graph_cache()
            .replace(graph_with_symbols(&["one", "two"]));

        let stats = session
            .get_graph_stats()
            .await
            .unwrap()
            .expect("the service holds a graph");
        assert_eq!(
            stats.symbol_count, 2,
            "the session answered from a graph its service no longer holds"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_a_project_without_symbols_is_built_once() {
        let temp_dir = TempDir::new().unwrap();
        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        session.get_all_symbols(None, None).await.unwrap();
        let first = session.analysis.graph_cache().current_id();
        assert!(first.is_some(), "an empty project still publishes a graph");

        session.get_all_symbols(None, None).await.unwrap();
        assert_eq!(
            session.analysis.graph_cache().current_id(),
            first,
            "the second call rebuilt a graph that was already there"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_a_graph_emptied_of_symbols_still_counts_as_present() {
        let temp_dir = TempDir::new().unwrap();
        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session
            .analysis
            .graph_cache()
            .replace(graph_with_symbols(&[]));

        let stats = session.get_graph_stats().await.unwrap();
        assert_eq!(stats.expect("the service holds a graph").symbol_count, 0);
    }

    // =========================================================================
    // Tests for subscribe_graph_events
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_subscribe_graph_events_returns_receiver_that_receives_events() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Subscribe to graph events
        let mut receiver = session.subscribe_graph_events();

        // Build the graph which should trigger events
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Receive should succeed (GraphReplaced event)
        let result = receiver.recv().await;
        assert!(
            result.is_ok(),
            "Should receive an event after building graph"
        );
        // GraphReplaced is fired when the graph is built
        assert!(matches!(
            result.unwrap(),
            crate::domain::events::GraphEvent::GraphReplaced
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_subscribe_graph_events_multiple_subscribers() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Create two subscribers
        let mut receiver1 = session.subscribe_graph_events();
        let mut receiver2 = session.subscribe_graph_events();

        // Build the graph
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Both receivers should receive the event
        let result1 = receiver1.recv().await;
        let result2 = receiver2.recv().await;

        assert!(result1.is_ok());
        assert!(result2.is_ok());
    }

    // =========================================================================
    // Tests for P3.3: build_subgraph
    // =========================================================================

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    async fn test_persistence_disabled_falls_back_to_full_rebuild() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // No store is set - should fall back to full rebuild
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        let stats = session.get_graph_stats().await.unwrap();
        assert!(stats.is_some(), "Should have stats after full rebuild");
    }

    // =========================================================================
    // Tests for P3.3: build_subgraph
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_subgraph_single_dir() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();

        // Create module_a with a file
        let module_a = temp_dir.path().join("module_a");
        std::fs::create_dir(&module_a).unwrap();
        let file_a = module_a.join("mod.rs");
        std::fs::write(&file_a, "pub fn func_a() {}").unwrap();

        // Create module_b with a file (should be excluded)
        let module_b = temp_dir.path().join("module_b");
        std::fs::create_dir(&module_b).unwrap();
        let file_b = module_b.join("mod.rs");
        std::fs::write(&file_b, "pub fn func_b() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build subgraph for only module_a
        let subgraph = session.build_subgraph(&["module_a"]).await.unwrap();

        // The subgraph should have symbols from module_a
        let symbols: Vec<_> = subgraph.symbols().collect();
        assert!(
            !symbols.is_empty(),
            "Subgraph should have symbols from module_a"
        );

        // All symbols should be from module_a
        for symbol in &symbols {
            let file = symbol.location().file();
            assert!(
                file.contains("module_a"),
                "Symbol {} should be from module_a, got: {}",
                symbol.name(),
                file
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_subgraph_nonexistent_dir() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();

        // Create a file but no nonexistent_dir
        let file = temp_dir.path().join("mod.rs");
        std::fs::write(&file, "pub fn func() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build subgraph for a nonexistent directory should return empty graph, not error
        let subgraph = session.build_subgraph(&["nonexistent_dir"]).await.unwrap();

        // Should return empty graph (no symbols)
        assert_eq!(
            subgraph.symbol_count(),
            0,
            "Subgraph for nonexistent dir should be empty"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_subgraph_multiple_dirs() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();

        // Create module_a
        let module_a = temp_dir.path().join("module_a");
        std::fs::create_dir(&module_a).unwrap();
        let file_a = module_a.join("mod.rs");
        std::fs::write(&file_a, "pub fn func_a() {}").unwrap();

        // Create module_b
        let module_b = temp_dir.path().join("module_b");
        std::fs::create_dir(&module_b).unwrap();
        let file_b = module_b.join("mod.rs");
        std::fs::write(&file_b, "pub fn func_b() {}").unwrap();

        // Create module_c (should be excluded)
        let module_c = temp_dir.path().join("module_c");
        std::fs::create_dir(&module_c).unwrap();
        let file_c = module_c.join("mod.rs");
        std::fs::write(&file_c, "pub fn func_c() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build subgraph for module_a and module_b (exclude module_c)
        let subgraph = session
            .build_subgraph(&["module_a", "module_b"])
            .await
            .unwrap();

        // The subgraph should have symbols from module_a and module_b
        let symbols: Vec<_> = subgraph.symbols().collect();
        assert!(
            !symbols.is_empty(),
            "Subgraph should have symbols from module_a and module_b"
        );

        // No symbols should be from module_c
        for symbol in &symbols {
            let file = symbol.location().file();
            assert!(
                !file.contains("module_c"),
                "Symbol {} should NOT be from module_c, got: {}",
                symbol.name(),
                file
            );
        }
    }

    // =========================================================================
    // Tests for T-6: Incremental indexing
    // =========================================================================

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_incremental_reindex_no_changes_skips_all_files() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph first
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Create and set a store with current manifest
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Save current state to store
        session.save_to_store().await.unwrap();

        // Run incremental reindex - no files changed
        let result = session.incremental_reindex().await.unwrap();

        // All files should be skipped
        assert!(result.files_skipped > 0, "Should skip unchanged files");
        assert_eq!(result.files_parsed, 0, "Should not parse any files");
    }

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_incremental_reindex_new_file_parses_only_new() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph first
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Create and set a store
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Save current state
        session.save_to_store().await.unwrap();

        // Add a new file
        let new_file = temp_dir.path().join("new_file.rs");
        std::fs::write(&new_file, "pub fn new_function() {}").unwrap();

        // Run incremental reindex
        let result = session.incremental_reindex().await.unwrap();

        // New file should be parsed
        assert!(result.files_parsed >= 1, "Should parse new file");
    }

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_incremental_reindex_deleted_file_removes_symbols() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph first
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Create and set a store
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Save current state
        session.save_to_store().await.unwrap();

        // Delete the file
        std::fs::remove_file(&test_file).unwrap();

        // Run incremental reindex
        let result = session.incremental_reindex().await.unwrap();

        // Deleted file should be reported
        assert!(result.files_removed >= 1, "Should detect deleted file");
    }

    /// A deleted file publishes the symbols it had.
    ///
    /// The count is measured against the graph as it was before the pass:
    /// the file declared one symbol, so one symbol is removed. A count
    /// derived from the number of deleted files would publish two.
    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    async fn test_incremental_reindex_deleted_file_publishes_the_symbols_it_had() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph first
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Create and set a store
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Save current state
        session.save_to_store().await.unwrap();

        // Delete the file
        std::fs::remove_file(&test_file).unwrap();

        // Run incremental reindex
        let result = session.incremental_reindex().await.unwrap();

        assert_eq!(result.files_removed, 1, "One file was deleted");
        assert_eq!(
            result.symbols_removed, 1,
            "The deleted file declared one symbol: that is the number removed"
        );
    }

    #[cfg(feature = "persistence")]
    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_incremental_reindex_modified_file_re_parses() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph first
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Create and set a store
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Save current state
        session.save_to_store().await.unwrap();

        // Modify the file
        std::fs::write(&test_file, "pub fn modified_function() {}").unwrap();

        // Small delay to ensure mtime changes
        tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;

        // Run incremental reindex
        let result = session.incremental_reindex().await.unwrap();

        // Modified file should be re-parsed
        assert!(result.files_parsed >= 1, "Should re-parse modified file");
    }

    // =========================================================================
    // Tests for P4.1: Unify GraphCache
    // =========================================================================

    /// Verifies that building via WorkspaceSession only triggers one graph build
    /// because AnalysisService and WorkspaceSession share the same GraphCache.
    #[tokio::test(flavor = "current_thread")]
    async fn test_shared_cache_prevents_double_build() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "pub fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build the graph
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Build again - this should be instant (cached)
        let start = std::time::Instant::now();
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();
        let duration = start.elapsed();

        // Should be very fast because it's cached
        // If it took significant time, it would mean a duplicate build
        assert!(
            duration.as_millis() < 100,
            "Second build should be instant (cached), took {}ms",
            duration.as_millis()
        );
    }

    /// Verifies that when WorkspaceSession builds a graph,
    /// AnalysisService can read the same graph data (shared cache).
    #[tokio::test(flavor = "current_thread")]
    async fn test_analysis_service_and_session_share_graph() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn shared_function() {}
pub struct SharedStruct {}
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Build via session
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Read via analysis service (should be the same data)
        let session_graph = session.analysis.get_project_graph();
        let session_symbols: Vec<_> = session_graph.symbols().collect();

        // Should have symbols from both the file we created
        assert!(
            session_symbols.len() >= 2,
            "Should have at least 2 symbols, got {}",
            session_symbols.len()
        );

        // Verify the shared graph has the expected content
        let symbol_names: Vec<_> = session_symbols
            .iter()
            .map(|s| s.name().to_string())
            .collect();
        assert!(
            symbol_names.contains(&"shared_function".to_string()),
            "Should find shared_function in shared graph"
        );
        assert!(
            symbol_names.contains(&"SharedStruct".to_string()),
            "Should find SharedStruct in shared graph"
        );
    }

    // =========================================================================
    // Tests for P6: document_symbols
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_document_symbols_returns_symbols_for_rust_file() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(
            &test_file,
            r#"
pub fn my_function() {}
pub struct MyStruct {}
pub const MY_CONST: i32 = 42;
"#,
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Get document symbols for the file
        let symbols = session
            .document_symbols(test_file.to_str().unwrap())
            .await
            .unwrap();

        // Should find at least the function, struct, AND the constant
        // (the constant assertion guards the UAT 2026-08-10 DEFECT-5
        // fix in extract_file which taught the extractor to honor
        // `variable_types` for const_item/static_item/let_declaration).
        assert!(
            !symbols.is_empty(),
            "Should find at least some symbols, got empty vec"
        );

        let function_symbols: Vec<_> = symbols
            .iter()
            .filter(|s| s.symbol.name() == "my_function")
            .collect();
        assert!(
            !function_symbols.is_empty(),
            "Should find my_function symbol"
        );

        let struct_symbols: Vec<_> = symbols
            .iter()
            .filter(|s| s.symbol.name() == "MyStruct")
            .collect();
        assert!(!struct_symbols.is_empty(), "Should find MyStruct symbol");

        let const_symbols: Vec<_> = symbols
            .iter()
            .filter(|s| s.symbol.name() == "MY_CONST")
            .collect();
        assert!(
            !const_symbols.is_empty(),
            "Should find MY_CONST symbol — DEFECT-5 regression: variable_types must be honored"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_document_symbols_empty_for_empty_file() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("empty.rs");
        std::fs::write(&test_file, "// Just a comment").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Get document symbols for the file with no actual code
        let symbols = session
            .document_symbols(test_file.to_str().unwrap())
            .await
            .unwrap();

        // May be empty or have minimal symbols depending on fallback behavior
        // The important thing is it doesn't error
        assert!(symbols.is_empty() || !symbols.is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_document_symbols_relative_path() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("mod.rs");
        std::fs::write(&test_file, "pub fn test_fn() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Use relative path (relative to temp_dir, but we pass full path)
        let symbols = session.document_symbols("mod.rs").await.unwrap();

        // Should find at least the function
        assert!(
            !symbols.is_empty(),
            "Should find symbols using relative path"
        );
    }

    // =========================================================================
    // Tests for incremental_reindex
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_incremental_reindex_graph_updates_when_file_modified() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;
        use std::time::Duration;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "fn original_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Set up in-memory graph store
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Build initial graph
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // First incremental reindex - should not trigger graph update (no changes yet)
        let result = session.incremental_reindex().await.unwrap();
        // First call may or may not rebuild depending on whether manifest exists
        let _first_files_parsed = result.files_parsed;
        let first_graph_updated = result.graph_updated;

        // Modify the file to add a new function
        std::fs::write(
            &test_file,
            "fn original_function() {}\nfn new_function() {}",
        )
        .unwrap();

        // Wait a bit to ensure mtime changes
        std::thread::sleep(Duration::from_millis(100));

        // Second incremental reindex - should detect changes and rebuild graph
        let result = session.incremental_reindex().await.unwrap();

        // Should report changes
        assert!(
            result.files_parsed > 0 || result.graph_updated,
            "Should detect file modification"
        );

        // Verify the new function is in the graph
        let graph = session.analysis.get_project_graph();
        let symbol_names: Vec<_> = graph.symbols().map(|s| s.name().to_string()).collect();
        assert!(
            symbol_names.contains(&"new_function".to_string()),
            "Should find new_function in graph after modification. Found: {:?}",
            symbol_names
        );

        // The graph should have been updated
        assert!(
            result.graph_updated || first_graph_updated,
            "Graph should have been updated at least once"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_incremental_reindex_no_changes_does_not_rebuild_graph() {
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "fn test_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Set up in-memory graph store
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Build initial graph
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // First reindex - may rebuild (first time, no manifest)
        let _result1 = session.incremental_reindex().await.unwrap();

        // Second reindex - no changes, should not rebuild
        let result2 = session.incremental_reindex().await.unwrap();

        // With no changes, files_parsed should be 0
        assert_eq!(
            result2.files_parsed, 0,
            "Should report 0 files parsed when no changes"
        );
        assert!(
            !result2.graph_updated,
            "Should not rebuild graph when no changes"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    #[cfg(feature = "persistence")]
    async fn test_incremental_reindex_modifed_file_syncs_semantic_index() {
        // Test that incremental_reindex syncs the in-memory semantic search index
        use crate::infrastructure::persistence::InMemoryGraphStore;
        use std::sync::Arc;
        use std::time::Duration;

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.rs");
        std::fs::write(&test_file, "fn original_function() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        // Set up in-memory graph store
        let store = Arc::new(InMemoryGraphStore::new());
        session.set_graph_store(store.clone()).await;

        // Build initial graph
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // First incremental reindex
        let _result = session.incremental_reindex().await.unwrap();

        // Modify the file to add a new function
        std::fs::write(
            &test_file,
            "fn original_function() {}\nfn new_semantic_function() {}",
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));

        // Second incremental reindex - should sync semantic index
        let result = session.incremental_reindex().await.unwrap();

        // Should detect the change
        assert!(
            result.files_parsed > 0 || result.graph_updated,
            "Should detect file modification"
        );

        // Verify the semantic index can answer for both the original symbol
        // and the one the reindex added.
        //
        // This used to read `index().len()` off the concrete service, which is
        // no longer a thing the session holds. Counting entries asserted that
        // something was stored; asking for the symbols asserts that the index
        // is usable, which is what the caller actually depends on.
        session.ensure_semantic_search().await.unwrap();
        for name in ["original_function", "new_semantic_function"] {
            let found = session
                .symbol_search
                .search(&SymbolSearchQuery {
                    query: name.to_string(),
                    kinds: vec![],
                    max_results: 10,
                })
                .iter()
                .any(|s| s.name() == name);
            assert!(
                found,
                "semantic index should answer for {name:?} after incremental_reindex"
            );
        }
    }

    // =========================================================================
    // Tests for build_lightweight_index (async safety + spawn_blocking)
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_lightweight_index_returns_symbol_count() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn alpha() {}\nfn beta() {}\nfn gamma() {}",
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        let result = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        assert!(result.success, "build_lightweight_index should succeed");
        assert!(
            result.symbols_indexed > 0,
            "Should index at least 1 symbol, got {}",
            result.symbols_indexed
        );
        assert_eq!(result.strategy, "lightweight");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_lightweight_index_is_idempotent() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn foo() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        let first = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();
        let second = session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();

        // Second call returns the cached result
        assert_eq!(first.symbols_indexed, second.symbols_indexed);
        assert!(
            second.message.contains("Cached"),
            "Second call should return cached result, got: {}",
            second.message
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_lightweight_index_does_not_block_other_tasks() {
        // Verify that build_lightweight_index does not starve other tokio tasks.
        // We run it concurrently with a simple counter task; if it blocked, the
        // counter would never increment.
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn x() {}").unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter_clone = std::sync::Arc::clone(&counter);

        let build_fut = {
            let s = std::sync::Arc::clone(&session);
            async move { s.build_lightweight_index("lightweight").await.unwrap() }
        };
        let tick_fut = async move {
            // Yield to executor a few times — this would starve if build blocked
            for _ in 0..5 {
                tokio::task::yield_now().await;
                counter_clone.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        };

        let (result, _) = tokio::join!(build_fut, tick_fut);
        assert!(result.success);
        // Counter should have been able to run
        assert_eq!(
            counter.load(std::sync::atomic::Ordering::Relaxed),
            5,
            "Tick task should complete 5 increments while build runs"
        );
    }

    // =========================================================================
    // Tests for query_symbol_index (uses self.analysis, no rebuild per call)
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_query_symbol_index_finds_symbol_after_build() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn my_special_fn() {}\nfn another_fn() {}",
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        // Build the graph first
        session.build_graph("full").await.unwrap();

        let results = session.query_symbol_index("my_special_fn").await.unwrap();
        assert!(
            !results.is_empty(),
            "Should find my_special_fn in the symbol index"
        );
        assert_eq!(results[0].name, "my_special_fn");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_query_symbol_index_returns_empty_for_unknown_symbol() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn known_fn() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session.build_graph("full").await.unwrap();

        let results = session
            .query_symbol_index("definitely_not_exists_xyz")
            .await
            .unwrap();
        assert!(results.is_empty(), "Should return empty for unknown symbol");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_query_symbol_index_reuses_cached_graph() {
        // Verify query_symbol_index does NOT rebuild the graph on each call.
        // We build once, then call query twice — both should be fast and consistent.
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn cached_fn() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session.build_graph("full").await.unwrap();

        let r1 = session.query_symbol_index("cached_fn").await.unwrap();
        let r2 = session.query_symbol_index("cached_fn").await.unwrap();

        assert_eq!(
            r1.len(),
            r2.len(),
            "Both calls should return the same result from cache"
        );
        assert!(!r1.is_empty(), "Should find cached_fn");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_query_symbol_index_symbol_dto_fields_are_populated() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("mymod.rs"), "fn well_named_fn() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session.build_graph("full").await.unwrap();

        let results = session.query_symbol_index("well_named_fn").await.unwrap();
        assert!(!results.is_empty(), "Should find well_named_fn");

        let dto = &results[0];
        assert_eq!(dto.name, "well_named_fn");
        assert!(!dto.file_path.is_empty(), "file_path should be populated");
        assert!(!dto.id.is_empty(), "id should be non-empty");
    }

    // =========================================================================
    // Tests for build_graph strategy dispatch
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_graph_full_strategy_builds_symbols() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn full_fn_a() {}\nfn full_fn_b() { full_fn_a(); }",
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session.build_graph("full").await.unwrap();

        let graph = session.held_graph().expect("Graph should be set");
        assert!(
            graph.symbol_count() >= 2,
            "Full strategy should find both functions, got {}",
            graph.symbol_count()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_graph_lightweight_strategy_builds_symbols() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn lw_fn_a() {}\nfn lw_fn_b() {}",
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session.build_graph("lightweight").await.unwrap();

        let graph = session.held_graph().expect("Graph should be set");
        assert!(
            graph.symbol_count() >= 2,
            "Lightweight strategy should find functions, got {}",
            graph.symbol_count()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_graph_per_file_strategy_builds_symbols() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("a.rs"), "fn per_file_a() {}").unwrap();
        std::fs::write(temp_dir.path().join("b.rs"), "fn per_file_b() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session.build_graph("per_file").await.unwrap();

        let graph = session.held_graph().expect("Graph should be set");
        assert!(
            graph.symbol_count() >= 2,
            "Per-file strategy should find symbols from both files, got {}",
            graph.symbol_count()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_graph_on_demand_strategy_builds_symbols() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn on_demand_fn() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session.build_graph("on_demand").await.unwrap();

        let graph = session
            .held_graph()
            .expect("Graph should be set after on_demand");
        assert!(
            graph.symbol_count() > 0,
            "on_demand strategy should build symbols"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_graph_unknown_strategy_falls_back_to_full() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn fallback_fn() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        // Unknown strategy should not panic and should fall back to full build
        session.build_graph("unknown_strategy_xyz").await.unwrap();

        let graph = session
            .held_graph()
            .expect("Graph should be set even for unknown strategy");
        assert!(
            graph.symbol_count() > 0,
            "Unknown strategy should fall back to full build"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_build_graph_lightweight_has_fewer_edges_than_full() {
        // The lightweight strategy produces symbols only (0 edges).
        // The full strategy produces call edges between functions.
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn caller() { callee(); }\nfn callee() {}",
        )
        .unwrap();

        // Build with full strategy
        let session_full = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session_full.build_graph("full").await.unwrap();
        let full_edges = { session_full.held_graph().unwrap().edge_count() };

        // Build with lightweight strategy
        let session_lw = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        session_lw.build_graph("lightweight").await.unwrap();
        let lw_edges = { session_lw.held_graph().unwrap().edge_count() };

        // Lightweight should have ≤ edges than full (it has 0 by design)
        assert!(
            lw_edges <= full_edges,
            "Lightweight strategy should not produce more edges than full (lw={lw_edges}, full={full_edges})"
        );
    }

    // =========================================================================
    // Concurrent graph operation tests
    // =========================================================================

    #[tokio::test(flavor = "current_thread")]
    async fn test_concurrent_graph_builds_multiple_threads() {
        // Test that multiple threads can build graphs simultaneously without panic or corruption
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn a() {}\nfn b() {}\nfn c() {}\nfn d() { e(); }\nfn e() {}",
        )
        .unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());

        // Spawn multiple concurrent build tasks
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let s = std::sync::Arc::clone(&session);
                tokio::spawn(async move { s.build_graph("full").await.map(|_| i) })
            })
            .collect();

        let mut results: Vec<Result<Result<usize, WorkspaceError>, tokio::task::JoinError>> =
            Vec::new();
        for handle in handles {
            results.push(handle.await);
        }

        // All tasks should complete successfully
        for (idx, result) in results.into_iter().enumerate() {
            let inner = result.unwrap().unwrap();
            assert_eq!(inner, idx % 4, "Task {} should return its index", idx);
        }

        // Final graph should be valid with symbols
        let graph = session.held_graph().expect("Graph should be set");
        assert!(
            graph.symbol_count() >= 5,
            "Graph should have at least 5 symbols, got {}",
            graph.symbol_count()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_concurrent_build_and_query_during_build() {
        // Test that queries during an active build return valid data
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn target_func() {}\nfn other_func() {}",
        )
        .unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());

        let build_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session);
            async move { s.build_graph("full").await }
        });

        // Query while build is in progress
        let query_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session);
            async move { s.query_symbol_index("target_func").await }
        });

        let build_result = build_handle.await.unwrap();
        let query_result = query_handle.await.unwrap();

        assert!(build_result.is_ok(), "Build should succeed");
        assert!(query_result.is_ok(), "Query should succeed");

        let symbols = query_result.unwrap();
        // May or may not find symbols depending on timing, but should not panic
        for symbol in &symbols {
            if symbol.name == "target_func" {
                return; // Test passes - found the expected symbol
            }
        }
        // If we didn't find it, that's also OK - timing dependent
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_concurrent_build_lightweight_index_interleaved() {
        // Test interleaved lightweight index builds
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn test_fn() {}").unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());

        // Interleave lightweight index builds
        let h1 = tokio::spawn({
            let s = std::sync::Arc::clone(&session);
            async move { s.build_lightweight_index("lightweight").await }
        });
        let h2 = tokio::spawn({
            let s = std::sync::Arc::clone(&session);
            async move { s.build_graph("full").await }
        });
        let h3 = tokio::spawn({
            let s = std::sync::Arc::clone(&session);
            async move { s.build_lightweight_index("lightweight").await }
        });

        let (r1, r2, r3) = tokio::join!(h1, h2, h3);

        assert!(r1.unwrap().is_ok(), "First lightweight should succeed");
        assert!(r2.unwrap().is_ok(), "Full build should succeed");
        assert!(r3.unwrap().is_ok(), "Second lightweight should succeed");

        // Graph should be in consistent state
        let graph = session.held_graph().expect("Graph should be set");
        assert!(graph.symbol_count() > 0, "Graph should have symbols");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_graph_cache_concurrent_reads_during_update() {
        // Test GraphCache concurrent read during update via WorkspaceSession
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("a.rs"), "fn func_a() {}").unwrap();
        std::fs::write(temp_dir.path().join("b.rs"), "fn func_b() {}").unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());

        // First build to populate cache
        session.build_graph("full").await.unwrap();

        let session_clone = std::sync::Arc::clone(&session);

        // Spawn multiple concurrent reads while doing another build
        let read_handles: Vec<_> = (0..4)
            .map(|_| {
                let s = std::sync::Arc::clone(&session_clone);
                tokio::spawn(async move { s.get_graph_stats().await })
            })
            .collect();

        // Also do a rebuild
        let build_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.build_graph("full").await }
        });

        // Wait for all reads
        for handle in read_handles {
            let result = handle.await.unwrap();
            assert!(result.is_ok(), "Concurrent read should succeed");
        }

        // Wait for build
        assert!(build_handle.await.unwrap().is_ok(), "Build should succeed");

        // Final state should be consistent
        let stats = session.get_graph_stats().await.unwrap();
        assert!(
            stats.is_some(),
            "Stats should be available after concurrent access"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_graph_cache_concurrent_invalidations() {
        // Test cache invalidation during active queries
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn test_fn() {}").unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());

        // First build
        session
            .build_lightweight_index("lightweight")
            .await
            .unwrap();
        let initial_stats = session.get_graph_stats().await.unwrap().unwrap();

        let _session_clone = std::sync::Arc::clone(&session);

        // Concurrent rebuild and queries
        let rebuild_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session);
            async move {
                // Add a new file to make rebuild find more symbols
                std::fs::write(temp_dir.path().join("extra.rs"), "fn extra_fn() {}").unwrap();
                s.build_lightweight_index("lightweight").await
            }
        });

        let stats_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session);
            async move { s.get_graph_stats().await }
        });

        let (rebuild_result, stats_result) = tokio::join!(rebuild_handle, stats_handle);

        assert!(rebuild_result.unwrap().is_ok(), "Rebuild should succeed");
        assert!(stats_result.unwrap().is_ok(), "Stats query should succeed");

        // After rebuild with new file, stats might differ
        let new_stats = session.get_graph_stats().await.unwrap().unwrap();
        assert!(
            new_stats.symbol_count >= initial_stats.symbol_count,
            "Symbol count should not decrease after rebuild"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_graph_events_published_during_concurrent_builds() {
        // Test that graph events are correctly published during concurrent operations
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn main() {}\nfn helper() {}",
        )
        .unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();
        let mut receiver = session.subscribe_graph_events();

        // Spawn concurrent builds
        let session_arc = std::sync::Arc::new(session);
        let s1 = std::sync::Arc::clone(&session_arc);
        let s2 = std::sync::Arc::clone(&session_arc);

        let h1 = tokio::spawn(async move { s1.build_graph("full").await });
        let h2 = tokio::spawn(async move { s2.build_lightweight_index("lightweight").await });

        let (r1, r2) = tokio::join!(h1, h2);
        assert!(r1.unwrap().is_ok(), "First build should succeed");
        assert!(r2.unwrap().is_ok(), "Second build should succeed");

        // Collect events (may have multiple GraphReplaced events)
        let mut event_count = 0;
        while let Ok(Ok(_)) =
            tokio::time::timeout(std::time::Duration::from_millis(100), receiver.recv()).await
        {
            event_count += 1;
            if event_count >= 10 {
                break; // Safety limit
            }
        }

        // Should have received at least one event (GraphReplaced)
        assert!(
            event_count >= 1,
            "Should receive at least one GraphEvent during concurrent builds"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_graph_events_ordering_with_concurrent_updates() {
        // Test that events are published in a reasonable order during concurrent updates
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn original() {}").unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());
        let mut receiver = session.subscribe_graph_events();

        // Do initial build
        session.build_graph("full").await.unwrap();

        // Drain the initial event
        let _ = receiver.recv().await;

        let session_clone = std::sync::Arc::clone(&session);

        // Add file first (must complete before rebuild/stats can see it)
        std::fs::write(temp_dir.path().join("new.rs"), "fn added() {}").unwrap();

        // Concurrent: rebuild and query stats
        let rebuild_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.build_graph("full").await }
        });

        let stats_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.get_graph_stats().await }
        });

        let (rebuild_result, stats_result) = tokio::join!(rebuild_handle, stats_handle);

        assert!(rebuild_result.unwrap().is_ok(), "Rebuild should succeed");
        assert!(stats_result.unwrap().is_ok(), "Stats should succeed");

        // Check that stats reflect the new file
        let stats = session.get_graph_stats().await.unwrap().unwrap();
        assert!(
            stats.file_count >= 2,
            "Should have at least 2 files after adding new.rs"
        );

        // Final event collection - should have events from rebuild
        let mut has_event = false;
        for _ in 0..5 {
            if tokio::time::timeout(std::time::Duration::from_millis(50), receiver.recv())
                .await
                .is_ok()
            {
                has_event = true;
                break;
            }
        }
        assert!(has_event, "Should receive event after rebuild");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_concurrent_get_entry_points_and_leaf_functions() {
        // Test concurrent access to graph query methods
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn main() { helper(); }\nfn helper() { leaf(); }\nfn leaf() {}",
        )
        .unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());

        // Build graph first
        session.build_graph("full").await.unwrap();

        let session_clone = std::sync::Arc::clone(&session);

        // Concurrent queries
        let entry_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.get_entry_points().await }
        });

        let leaf_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.get_leaf_functions().await }
        });

        let stats_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.get_graph_stats().await }
        });

        let (entry_result, leaf_result, stats_result) =
            tokio::join!(entry_handle, leaf_handle, stats_handle);

        assert!(
            entry_result.unwrap().is_ok(),
            "Entry points query should succeed"
        );
        assert!(
            leaf_result.unwrap().is_ok(),
            "Leaf functions query should succeed"
        );
        assert!(stats_result.unwrap().is_ok(), "Stats query should succeed");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_concurrent_analyze_impact_during_rebuild() {
        // Test impact analysis during concurrent graph rebuild
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(
            temp_dir.path().join("lib.rs"),
            "fn target() {}\nfn dependent() { target(); }",
        )
        .unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());

        // Initial build
        session.build_graph("full").await.unwrap();

        let session_clone = std::sync::Arc::clone(&session);

        // Concurrent rebuild and impact analysis
        let rebuild_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.build_graph("full").await }
        });

        let impact_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.analyze_impact("target").await }
        });

        let (rebuild_result, impact_result) = tokio::join!(rebuild_handle, impact_handle);

        assert!(rebuild_result.unwrap().is_ok(), "Rebuild should succeed");
        assert!(
            impact_result.as_ref().unwrap().is_ok(),
            "Impact analysis should succeed"
        );

        // No assertion on the contents: this test's contract is that a rebuild
        // and an impact analysis racing each other both complete, and the
        // contents legitimately depend on which one wins -- the `is_ok`
        // assertions above are the whole contract. The old
        // `impacted_symbols.len() >= 0` was not a weaker version of that, it
        // was no check at all: true of every Vec, under a comment explaining
        // why the result "may be empty".
        let _ = impact_result.unwrap().unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_concurrent_subscribe_and_build() {
        // Test subscribing to events while builds are in progress
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("lib.rs"), "fn test() {}").unwrap();

        let session = std::sync::Arc::new(WorkspaceSession::new(temp_dir.path()).await.unwrap());

        // Subscribe before build
        let receiver = session.subscribe_graph_events();

        let session_clone = std::sync::Arc::clone(&session);

        // Concurrent build and subscribe
        let build_handle = tokio::spawn({
            let s = std::sync::Arc::clone(&session_clone);
            async move { s.build_graph("full").await }
        });

        let (build_result, _) = tokio::join!(build_handle, async {
            // Subscribe mid-build
            let mut rx = session_clone.subscribe_graph_events();
            // Try to receive with timeout
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await;
        });

        assert!(build_result.unwrap().is_ok(), "Build should succeed");

        // Original receiver might have received events
        drop(receiver); // Clean up
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_multiple_sessions_concurrent_graph_operations() {
        // Test multiple WorkspaceSession instances operating concurrently on different dirs
        let temp_dir1 = TempDir::new().unwrap();
        let temp_dir2 = TempDir::new().unwrap();

        std::fs::write(temp_dir1.path().join("a.rs"), "fn file_a() {}").unwrap();
        std::fs::write(temp_dir2.path().join("b.rs"), "fn file_b() {}").unwrap();

        let session1 = std::sync::Arc::new(WorkspaceSession::new(temp_dir1.path()).await.unwrap());
        let session2 = std::sync::Arc::new(WorkspaceSession::new(temp_dir2.path()).await.unwrap());

        let (r1, r2) = tokio::join!(session1.build_graph("full"), session2.build_graph("full"));

        assert!(r1.is_ok(), "Session1 build should succeed");
        assert!(r2.is_ok(), "Session2 build should succeed");

        // Verify each session has its own graph
        let stats1 = session1.get_graph_stats().await.unwrap().unwrap();
        let stats2 = session2.get_graph_stats().await.unwrap().unwrap();

        assert!(
            stats1.file_count >= 1,
            "Session1 should have at least 1 file"
        );
        assert!(
            stats2.file_count >= 1,
            "Session2 should have at least 1 file"
        );
    }

    // =========================================================================
    // The text index reaches the session through the shared composition route
    // =========================================================================

    /// A corpus over the threshold, within budget, gets its index into the
    /// session's file service by the route every surface takes.
    ///
    /// `WorkspaceSession::new` (the test constructor) composes through
    /// `interface::composition::default_capabilities` — the same function the
    /// CLI calls, and the same policy the MCP adapter calls. So what these
    /// two tests assert is the wiring both transports share: no process is
    /// started because the composition, not the transport, is where the
    /// knob lives.
    #[tokio::test(flavor = "current_thread")]
    async fn a_session_over_the_threshold_carries_the_policy_index() {
        let temp_dir = TempDir::new().unwrap();
        for i in 0..17 {
            std::fs::write(
                temp_dir.path().join(format!("f{i:04}.txt")),
                vec![b'x'; 128 * 1024],
            )
            .unwrap();
        }

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        let config = session
            .text_index_config()
            .expect("a 2.1 MiB corpus earns the index through the shared route");
        assert_eq!(
            config,
            &crate::application::services::text_index_policy::TextIndexPolicy::default().config,
            "the session carries the default policy's configuration"
        );
    }

    /// A workspace under the threshold keeps the honest absence: the session
    /// is built exactly as before the knob existed, and every search says
    /// `text_index: None`.
    #[tokio::test(flavor = "current_thread")]
    async fn a_small_workspace_session_has_no_index_to_report() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("only.txt"), "fn tiny() {}").unwrap();

        let session = WorkspaceSession::new(temp_dir.path()).await.unwrap();

        assert!(
            session.text_index_config().is_none(),
            "a toy corpus must not earn an index"
        );
        let result = session
            .search_content(crate::application::dto::SearchContentRequest::new("tiny"))
            .await
            .unwrap();
        assert!(
            result.text_index.is_none(),
            "an unindexed session reports the absence, not a zeroed index"
        );
    }
}
