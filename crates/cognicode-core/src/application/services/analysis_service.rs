//! Analysis Service - Handles code analysis operations
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(
    clippy::doc_overindented_list_items,
    clippy::len_zero,
    clippy::type_complexity,
    clippy::useless_vec,
    unused_comparisons
)]
// The `absurd_extreme_comparisons` blanket that used to sit here is gone.
// Every `count >= 0` it permitted has been replaced by the value the fixture
// actually implies, so the next unfailable assertion in this file becomes a
// compile error instead of a silent pass.

use crate::application::analysis_basis::Budget;
use crate::application::dto::{
    AnalysisMetadata, DeadCodeEntry, DeadCodeReason, DeadCodeResult, GraphCoverageMetrics,
    GraphReuse, GraphStatsDto, ModuleDependenciesResult, ModuleDependency, ModuleDependencyGraph,
    RelationCandidate, SymbolDto,
};
use crate::application::error::{AppError, AppResult};
use crate::application::graph_snapshot::LoadedGraph;
pub use crate::application::graph_snapshot::TreeFile;
use crate::application::ingest::types::FileFacts;
use crate::application::ports::SharedGraph;
use crate::application::ports::graph_build::{GraphBuild, SymbolLookup};
use crate::application::services::usage_search::FileOccurrences;
use crate::application::single_flight::SingleFlight;
use crate::application::work_budget::{GraphWorkBudget, WorkPhase};
use crate::domain::aggregates::CallGraph;
use crate::domain::aggregates::call_graph::SymbolId;
use crate::domain::ports::community_detection::CommunityDetectionPort;
use crate::domain::services::{ComplexityCalculator, CycleDetector};
use crate::domain::value_objects::{Language, SymbolLocation};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::info;

/// The tree as it is right now.
///
/// The files the graph is built from, and the holes the walk declares. One
/// walk says both: the walk that decides whether a snapshot is still fresh
/// is the same walk that says what the tree cannot offer.
#[derive(Clone)]
pub struct TreeState {
    /// The source files the walk found.
    pub files: Vec<TreeFile>,
    /// The holes the walk declares.
    ///
    /// The type is the domain's: what the walk could not cover is a fact
    /// about the coverage, not about the walker.
    pub holes: Vec<crate::domain::graph_report::SkippedFile>,
    /// The nested repositories the workspace boundary excluded.
    ///
    /// Not holes: nothing behind the boundary was ever declared inside
    /// the scope. They travel with the tree because the snapshot key is
    /// derived from this same walk — a boundary that moved changes the
    /// scope even when no file inside it did (CGH-316).
    pub excluded_repositories: Vec<PathBuf>,
}

/// How a build obtains the repository that holds the relations, and how
/// a file becomes facts.
///
/// The seams of a build belong to the port now: the pipeline that uses
/// them lives with the adapter, and a caller that wants to observe how
/// a build works names the builder, not the service. They are re-exported
/// here under the names this module always used.
pub use crate::application::ports::graph_build::{FactsReader, RepositoryFactory};

/// La respuesta de una consulta al índice de símbolos, con la base
/// temporal que la produce (TASK-221: una respuesta de análisis
/// identifica su cobertura y base temporal). `graph_revision` es la
/// revisión del grafo que alimentó el índice — 0 cuando el servicio no
/// tiene cabeza todavía — y `directory` el directorio canónico que
/// acota lo que esta respuesta puede ver.
#[derive(Debug, Clone)]
pub struct SymbolIndexAnswer {
    pub locations: Vec<SymbolLocation>,
    pub graph_revision: u64,
    pub directory: PathBuf,
}

/// Service for analyzing code structure and complexity
pub struct AnalysisService {
    complexity_calculator: ComplexityCalculator,
    cycle_detector: CycleDetector,
    graph_cache: Arc<dyn SharedGraph>,
    /// TASK-221 — índices de símbolos por (directorio canónico,
    /// revisión del grafo que los produjo). El contenido viene SIEMPRE
    /// de la cabeza del grafo; la revisión lo invalida (un rebuild
    /// publica una cabeza nueva y las entradas de la anterior se
    /// caen); el directorio acota lo que una consulta puede ver; y el
    /// `Arc` comparte el índice sin clonarlo consulta a consulta.
    symbol_index: Mutex<
        std::collections::HashMap<
            (PathBuf, Option<crate::domain::value_objects::CheckpointId>),
            std::sync::Arc<dyn SymbolLookup>,
        >,
    >,
    /// The capability that builds the graph of a tree.
    ///
    /// The service does not build the graph: it asks for it, publishes
    /// what the build proved and answers questions about the result.
    /// The pipeline that reads the tree lives with the adapter that can
    /// read it, and there is one of it — the route that answers
    /// synchronously and the route that answers without blocking the
    /// runtime ask the same question and get the same answer.
    graph_build: Arc<dyn GraphBuild>,
    /// Coverage metrics from the last graph build
    coverage_metrics: Mutex<Option<GraphCoverageMetrics>>,
    /// F2.W8: skipped-file report from the last graph build. None
    /// until the first successful `build_project_graph` /
    /// `build_project_graph_filtered` / `build_graph_per_file` /
    /// `build_graph_with_strategy` call.
    last_build_report: Mutex<Option<crate::domain::graph_report::BuildReport>>,
    /// What each stage of the last filtered build cost. Taken (cleared)
    /// by whoever publishes the build, so a reading is never attributed
    /// to a build that did not produce it.
    build_timings: Mutex<Option<crate::application::graph_timings::GraphPhaseTimings>>,
    /// The coverage of the graph the service holds.
    ///
    /// The report says what a BUILD proved; this says what the graph the
    /// service holds covers. The two are not the same fact: a graph served
    /// from the snapshot was built by another session, and its coverage is
    /// measured against the tree as it is NOW.
    ///
    /// It is remembered because a question is answered with the graph the
    /// session already holds, and that graph was measured when it was
    /// loaded: asking again must not answer with a different coverage than
    /// the first question did.
    ///
    /// `None` until somebody measures it: a coverage nobody measured is
    /// not "complete", and the answer says "unknown".
    last_measure: crate::application::graph_measure::MeasureCell,
    /// What the recent operations of this session cost. The window is
    /// per session: a percentile over every workspace of a process is a
    /// percentile over a question nobody asked.
    ///
    /// The window is `pub(crate)` because the methods that read and
    /// write it live in the module that owns the vocabulary of the
    /// cost; the field itself is not something a caller should touch.
    pub(crate) reparse_costs: Mutex<crate::application::reparse_cost::CostWindow>,
    /// How much of the previous graph the last build kept.
    ///
    /// The ledger that decides it belongs to the builder: the service
    /// publishes the number the build produced and keeps it until the
    /// next build replaces it.
    reuse_metrics: Mutex<Option<GraphReuse>>,
    /// Somebody who is watching the tree and can say that a manifest
    /// still describes it.
    ///
    /// Empty when nobody is watching: the product then decides the
    /// freshness by itself, which is what it always did. The oracle is a
    /// port, not an implementation: the service never learns how the
    /// answer travels.
    ///
    /// It is set once, by whoever names the watcher first, because the
    /// watcher belongs to the service and not to the session that happens
    /// to ask: a service two sessions share has to answer the same way to
    /// both.
    freshness_oracle: std::sync::OnceLock<Arc<dyn crate::application::freshness::FreshnessOracle>>,
    /// Who is told that a graph is about to be rebuilt instead of served
    /// from the durable snapshot (CGH-284).
    ///
    /// Empty when nobody named one: the rebuild then carries its reason
    /// only on the returned `LoadedGraph`. The observer is a port, like
    /// the freshness oracle: the service hands it the notice and never
    /// learns where the notice went. Set once, by whoever names it first.
    graph_rebuild_observer:
        std::sync::OnceLock<Arc<dyn crate::application::graph_snapshot::GraphRebuildObserver>>,
    /// The graph builds in progress, by tree: concurrent callers share one.
    graph_builds: SingleFlight<PathBuf, LoadedGraph, AppError>,
    /// The capability that finds the communities of a graph.
    ///
    /// The service does not know which algorithm finds them: it asks
    /// the port, and the port's adapter is named by the composition
    /// root.
    community_detection: Arc<dyn CommunityDetectionPort>,
}

impl AnalysisService {
    /// Creates a new AnalysisService
    ///
    /// The adapters are chosen by the composition root
    /// ([`interface::composition`](crate::interface::composition)), which
    /// is the one place that says which implementation the product
    /// ships. This constructor asks for the product's own ones, so a
    /// caller that composes nothing still gets a service that builds
    /// the graph the way the product builds it.
    pub fn new() -> Self {
        Self::default()
    }

    /// A service with the given builder and the given graph cache.
    ///
    /// The composition root is the caller: it is the one place that says
    /// which implementation the product ships, and this is the door that
    /// lets it say it without the application layer naming an adapter.
    pub(crate) fn with_ports(
        graph_build: Arc<dyn GraphBuild>,
        graph_cache: Arc<dyn SharedGraph>,
        community_detection: Arc<dyn CommunityDetectionPort>,
    ) -> Self {
        Self {
            complexity_calculator: ComplexityCalculator::new(),
            cycle_detector: CycleDetector::new(),
            graph_cache,
            graph_build,
            community_detection,
            symbol_index: Mutex::new(std::collections::HashMap::new()),
            coverage_metrics: Mutex::new(None),
            last_build_report: Mutex::new(None),
            build_timings: Mutex::new(None),
            last_measure: Default::default(),
            reparse_costs: Mutex::new(Default::default()),
            reuse_metrics: Mutex::new(None),
            freshness_oracle: std::sync::OnceLock::new(),
            graph_rebuild_observer: std::sync::OnceLock::new(),
            graph_builds: SingleFlight::new(),
        }
    }

    /// A service that builds the graph with the given capability.
    ///
    /// The seam is the port: a caller that wants to observe how a build
    /// works —how many times a file was interpreted, what the repository
    /// does with a relation it refuses— names the builder it wants and
    /// hands it over here.
    pub fn with_graph_build(mut self, graph_build: Arc<dyn GraphBuild>) -> Self {
        self.graph_build = graph_build;
        self
    }

    /// Creates a new AnalysisService with a shared GraphCache
    ///
    /// This allows multiple services (e.g., WorkspaceSession and HandlerContext)
    /// to share the same graph cache, preventing duplicate builds.
    pub fn with_graph_cache(cache: Arc<dyn SharedGraph>) -> Self {
        // The fields are listed once, in `default`. A second copy of the
        // list is a second place where a new field can be forgotten,
        // and a service that forgets a field is a service that
        // publishes a different answer depending on how it was built.
        Self {
            graph_cache: cache,
            ..Self::default()
        }
    }

    /// The service that asks `oracle` whether the tree it holds is still
    /// fresh.
    ///
    /// The oracle is a port: the service asks it a question and takes the
    /// answer, and it never learns where the answer came from.
    pub fn with_freshness_oracle(
        self,
        oracle: Option<Arc<dyn crate::application::freshness::FreshnessOracle>>,
    ) -> Self {
        if let Some(oracle) = oracle {
            let _ = self.freshness_oracle.set(oracle);
        }
        self
    }

    /// Names the watcher of a service that is already shared.
    ///
    /// A context that brings its own analysis service cannot rebuild it
    /// with a watcher, and a service that two sessions share cannot have
    /// one watcher per session. The first watcher named is the one that
    /// stays.
    pub fn set_freshness_oracle(
        &self,
        oracle: Arc<dyn crate::application::freshness::FreshnessOracle>,
    ) {
        let _ = self.freshness_oracle.set(oracle);
    }

    /// The oracle that watches the tree, if somebody is watching it.
    pub fn freshness_oracle(
        &self,
    ) -> Option<&Arc<dyn crate::application::freshness::FreshnessOracle>> {
        self.freshness_oracle.get()
    }

    /// The service that tells `observer` when a graph is about to be
    /// rebuilt instead of served from the durable snapshot (CGH-284).
    pub fn with_graph_rebuild_observer(
        self,
        observer: Arc<dyn crate::application::graph_snapshot::GraphRebuildObserver>,
    ) -> Self {
        let _ = self.graph_rebuild_observer.set(observer);
        self
    }

    /// Names the rebuild observer of a service that is already shared.
    ///
    /// The first observer named is the one that stays, for the same
    /// reason as the freshness oracle's: a service two sessions share
    /// answers the same way to both.
    pub fn set_graph_rebuild_observer(
        &self,
        observer: Arc<dyn crate::application::graph_snapshot::GraphRebuildObserver>,
    ) {
        let _ = self.graph_rebuild_observer.set(observer);
    }

    /// The observer a rebuild is announced to, if somebody named one.
    pub fn graph_rebuild_observer(
        &self,
    ) -> Option<&Arc<dyn crate::application::graph_snapshot::GraphRebuildObserver>> {
        self.graph_rebuild_observer.get()
    }

    /// Announces that the graph of `notice.workspace` is about to be
    /// rebuilt instead of served.
    ///
    /// Called by the snapshot decision before the tree is read again, so
    /// a surface can print its progress line before the wait starts
    /// (CGH-284). With no observer named, the notice goes nowhere and
    /// the reason still travels on the returned graph.
    pub fn notify_graph_rebuilding(
        &self,
        notice: &crate::application::graph_snapshot::GraphRebuildNotice,
    ) {
        if let Some(observer) = self.graph_rebuild_observer.get() {
            observer.graph_is_rebuilding(notice);
        }
    }

    /// Returns the graph cache for accessing the project graph.
    ///
    /// Replacing the graph through this handle bypasses the build report;
    /// consumers therefore see coverage as `unknown` unless the caller also
    /// records a measure for the new graph revision.
    pub fn graph_cache(&self) -> Arc<dyn SharedGraph> {
        self.graph_cache.clone()
    }

    /// The real files of a project tree, in the order the inventory walks
    /// them, for a question that only needs to look at them and stops at
    /// the first answer. Nothing is measured and no hole is reported; a
    /// route that must publish coverage asks [`Self::tree_state`].
    ///
    /// The walk is the builder's: the application asks it and takes the
    /// files it names.
    pub fn real_files(&self, project_dir: &Path) -> impl Iterator<Item = PathBuf> {
        self.graph_build.source_files(project_dir).into_iter()
    }

    /// The tree as it is right now.
    ///
    /// The application layer does not walk the tree: the service is the
    /// window to the infrastructure that does. What comes back is what the
    /// application needs —the files, and the holes— and nothing else.
    pub fn tree_state(&self, project_dir: &Path) -> TreeState {
        self.graph_build.tree(project_dir)
    }

    /// Where an identifier occurs in one file of the tree, with the source
    /// it was read from, or the hole the file leaves when it cannot say.
    ///
    /// The file is opened and parsed by the builder, which is where the
    /// parser lives; what goes back is data. A file that cannot be opened
    /// or parsed is not a file without occurrences: the cause travels with
    /// it, in the same shape the walk uses for the holes it declares.
    pub(crate) fn identifier_in_file(
        &self,
        path: &Path,
        language: Language,
        identifier: &str,
    ) -> Result<FileOccurrences, crate::domain::graph_report::SkippedFile> {
        self.graph_build
            .occurrences_in_file(path, language, identifier)
    }

    /// The longest the full build may take, declared by the work itself:
    /// the walk is proportional to the workspace, so no category window
    /// covers a platform-scale tree (measured over a minute). The
    /// dispatch window is derived from this number, so the deadline
    /// cannot discard a build it was too short to cover. The response
    /// is bounded separately, by pagination.
    pub const BUILD_GRAPH_BUDGET: Budget = Budget::graph_producer_default();

    /// The longest the full build may take.
    pub fn build_graph_worst_case() -> std::time::Duration {
        Self::BUILD_GRAPH_BUDGET
            .max_elapsed
            .expect("the build graph budget declares its time bound above")
    }

    /// Builds the full project graph explicitly.
    ///
    /// This method constructs the complete call graph for the project,
    /// parsing all source files and building all symbol relationships.
    /// Use this when you need the complete graph for global analysis.
    pub fn build_full_graph(&self, project_dir: &Path) -> AppResult<()> {
        self.build_project_graph(project_dir)
    }

    /// Finds symbols by name using the lightweight index, scoped to the
    /// directory the caller names (TASK-221).
    ///
    /// The index follows the graph and the directory: its content comes
    /// from the current graph head and nothing else — one filling path,
    /// so the answer cannot depend on who filled it first — the graph
    /// revision it was built from invalidates it (a rebuild publishes a
    /// new head and the entries of the old one are dropped), the
    /// canonical directory bounds what a query can see, and the `Arc`
    /// is shared instead of cloned per query.
    ///
    /// The answer carries its temporal basis: the revision of the graph
    /// that fed the index (0 when the service holds no head yet) and
    /// the canonical directory this answer is bounded by.
    pub fn find_symbol(&self, symbol_name: &str, directory: &Path) -> SymbolIndexAnswer {
        let dir = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
        let revision = self.graph_cache.current_id();
        let index = self.ensure_symbol_index_for(directory);
        SymbolIndexAnswer {
            locations: index.lookup(symbol_name),
            graph_revision: revision.map(|c| c.0).unwrap_or(0),
            directory: dir,
        }
    }

    /// The shared index for a directory at the current graph revision:
    /// the same `Arc` every query on that directory uses until the head
    /// changes. A revision that is not the current one is not the index
    /// — the stale entries are dropped — and a miss builds the index
    /// from the graph head, filtered by the canonical directory.
    pub fn shared_symbol_index(&self, directory: &Path) -> std::sync::Arc<dyn SymbolLookup> {
        let dir = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
        let revision = self.graph_cache.current_id();
        let mut guard = self.symbol_index.lock().unwrap();

        // Una entrada de otra revisión describe un árbol que ya no es
        // el que la cabeza publica: se cae, sea cual sea su directorio.
        guard.retain(|(_, r), _| *r == revision);

        if let Some(index) = guard.get(&(dir.clone(), revision)) {
            return index.clone();
        }
        let graph = self.graph_cache.get();
        let arc = self.graph_build.symbol_index(&graph, &dir);
        guard.insert((dir, revision), arc.clone());
        arc
    }

    fn ensure_symbol_index_for(&self, directory: &Path) -> std::sync::Arc<dyn SymbolLookup> {
        self.shared_symbol_index(directory)
    }

    /// Builds a call graph by scanning all source files in a directory
    ///
    /// Walks the directory recursively, parses each supported source file,
    /// extracts symbols and call relationships, and builds a project-wide call graph.
    /// Invalidates `file_cache` entries for specific absolute paths.
    /// Must be called before `build_project_graph` when files have been modified
    /// externally so that the mtime-based cache does not return stale symbols.
    pub fn invalidate_file_cache_for(&self, paths: &[std::path::PathBuf]) {
        self.graph_build.forget_files(paths);
    }

    /// Reads one file that changed, and keeps what it read for the build
    /// that follows.
    ///
    /// The incremental reindex needs the facts of the file it was told
    /// changed, and the build that rebuilds the graph needs the same facts:
    /// reading the file in both places interprets the same bytes twice. The
    /// facts are therefore handed to the cache under the identity the build
    /// will measure the file by, and the build finds them there. A build
    /// that measures another identity — the file changed again in between —
    /// does not find them and reads the file itself.
    ///
    /// A file that cannot be read is an error and the cache is untouched:
    /// the caller decides what a file nobody could read means.
    pub fn read_changed_file(&self, path: &Path) -> AppResult<Arc<FileFacts>> {
        self.graph_build.read_changed_file(path)
    }

    /// What each stage of the last filtered build cost, taken once.
    ///
    /// Taking clears it: a stage reading kept from an earlier build would
    /// be attributed to this one, and an answer that cannot be dated
    /// cannot be compared with another one.
    pub fn take_build_timings(
        &self,
    ) -> Option<crate::application::graph_timings::GraphPhaseTimings> {
        self.build_timings.lock().unwrap().take()
    }

    pub fn build_project_graph(&self, project_dir: &Path) -> AppResult<()> {
        self.build_project_graph_within(
            project_dir,
            &GraphWorkBudget::new(
                Budget::graph_producer_default(),
                crate::application::work_budget::never_cancelled(),
            ),
        )
    }

    /// Builds the whole-project graph within `budget` and publishes it
    /// only if the budget still stands at publication.
    ///
    /// The budget is consulted before the graph replaces the one the
    /// service holds, and again after: a withdrawal that lands while
    /// the replacement itself is in flight —the publication held
    /// open— restores the graph that was valid before, and the build
    /// answers with the cut instead of a published graph. The report
    /// and the measure are recorded only on the published route, so a
    /// cut build leaves no trace that later queries could mistake for
    /// a build that happened.
    pub fn build_project_graph_within(
        &self,
        project_dir: &Path,
        budget: &GraphWorkBudget,
    ) -> AppResult<()> {
        info!("Building project graph for directory: {:?}", project_dir);

        // The whole project is the filtered route over the root as its only
        // included directory: one pipeline decides what a source is, what a
        // hole is and what the graph holds. What this entry point adds is
        // the state the service keeps for later queries.
        let report =
            self.build_project_graph_filtered_within(project_dir, &[project_dir], budget)?;
        let previous = self.graph_cache.get();
        budget
            .check(WorkPhase::Publication)
            .map_err(|cut| cut.to_app_error())?;
        self.graph_cache.replace(report.graph.clone());
        if let Err(cut) = budget.check(WorkPhase::Publication) {
            self.graph_cache.restore(previous);
            return Err(cut.to_app_error());
        }
        *self.last_build_report.lock().unwrap() = Some(report.clone());
        self.record_build_measure(project_dir, &self.get_project_graph(), &report);
        Ok(())
    }

    /// Builds the project graph using the named strategy.
    ///
    /// | Strategy     | Behaviour                                                         |
    /// |--------------|-------------------------------------------------------------------|
    /// | `"full"`     | Full rayon-parallel parse of all source files (default)           |
    /// | `"lightweight"` | Lightweight symbol-only index, faster but no call edges        |
    /// | `"per_file"` | Per-file graphs merged into one; good for incremental workloads   |
    /// | `"on_demand"` | Alias for `"full"` — on-demand sub-graphs are query-time only   |
    /// | anything else | Falls back to `"full"`                                           |
    ///
    /// All strategies update `graph_cache` so that `get_project_graph()` reflects
    /// the result immediately after this call returns.
    pub fn build_graph_with_strategy(&self, project_dir: &Path, strategy: &str) -> AppResult<()> {
        match strategy {
            "lightweight" => self.build_graph_lightweight(project_dir),
            "per_file" => self.build_graph_per_file(project_dir),
            // "full", "on_demand", or any other value
            _ => self.build_project_graph(project_dir),
        }
    }

    /// Lightweight strategy: builds a symbol-only index (no call edges) and
    /// stores it in `graph_cache`.
    ///
    /// Significantly faster than the full strategy for large codebases when only
    /// symbol lookup is required (e.g. `query_symbol_index`).
    fn build_graph_lightweight(&self, project_dir: &Path) -> AppResult<()> {
        let graph = self.graph_build.build_symbols_only(project_dir)?;
        self.graph_cache.replace(graph);
        self.record_unmeasured_graph(
            project_dir,
            &self.get_project_graph(),
            crate::application::analysis_basis::GraphSource::Built,
        );
        Ok(())
    }

    /// Per-file strategy: builds a per-file graph for every source file in
    /// `project_dir` and merges them into a single `CallGraph` stored in
    /// `graph_cache`.
    ///
    /// This is **another rule**, not a second copy of the rule the
    /// whole-project route applies: the files are read one at a time and
    /// their graphs are merged, so a file can be re-read without
    /// re-reading its neighbours. It publishes no timings and no reuse
    /// metrics, because it does not run the pipeline that measures them.
    ///
    /// This is a thin shim over `build_graph_per_file_with_report`. The
    /// typed method is the single source of truth; the legacy method
    /// keeps the `AppResult<()>` signature for callers that do not
    /// need the report. `get_last_build_report()` is updated either
    /// way.
    pub fn build_graph_per_file(&self, project_dir: &Path) -> AppResult<()> {
        self.build_graph_per_file_with_report(project_dir)
            .map(|_| ())
    }

    /// Per-file strategy with the typed report. Takes its files from
    /// the `SourceInventory` — the same set `build_project_graph` reads,
    /// with the security blocklist and the perf skips applied once —
    /// and hands them to the adapter, which merges one graph per file
    /// and names the files it could not read.
    ///
    /// The returned `BuildReport` is also stored in `last_build_report`
    /// and `graph_cache` is updated with the merged graph. The legacy
    /// `build_graph_per_file` is a shim over this.
    pub fn build_graph_per_file_with_report(
        &self,
        project_dir: &Path,
    ) -> AppResult<crate::domain::graph_report::BuildReport> {
        let outcome = self.graph_build.build_per_file(project_dir)?;
        if let Some(coverage) = outcome.coverage {
            *self.coverage_metrics.lock().unwrap() = Some(coverage);
        }
        let final_report = outcome.report;
        *self.last_build_report.lock().unwrap() = Some(final_report.clone());
        self.graph_cache.replace(final_report.graph.clone());
        self.record_build_measure(project_dir, &self.get_project_graph(), &final_report);
        Ok(final_report)
    }

    /// Builds the project graph for the directories in `include_dirs`,
    /// and publishes what it could not cover.
    ///
    /// This route is the whole-project one with a filter over the
    /// files: it walks with the same inventory, classifies with the
    /// same classifier, and publishes the same kind of report. Two
    /// routes of one product that give two different guarantees are one
    /// defect waiting to be found, so this one says what it covered too.
    ///
    /// # Arguments
    /// * `project_dir` - The project directory to scan
    /// * `include_dirs` - Directories to include (as an allowlist). Files outside
    ///                   these directories are excluded.
    ///
    /// # Returns
    /// * `AppResult<BuildReport>` - The graph of the included
    ///   directories, with the report of what was not covered.
    pub fn build_project_graph_filtered(
        &self,
        project_dir: &Path,
        include_dirs: &[&Path],
    ) -> AppResult<crate::domain::graph_report::BuildReport> {
        self.build_project_graph_filtered_within(
            project_dir,
            include_dirs,
            &GraphWorkBudget::new(
                Budget::graph_producer_default(),
                crate::application::work_budget::never_cancelled(),
            ),
        )
    }

    /// [`Self::build_project_graph_filtered`] within `budget`: the
    /// producer consults it at every stage and publishes nothing when
    /// cut. The bookkeeping this route records (coverage, timings,
    /// reuse) is recorded only for a build that returned.
    pub fn build_project_graph_filtered_within(
        &self,
        project_dir: &Path,
        include_dirs: &[&Path],
        budget: &GraphWorkBudget,
    ) -> AppResult<crate::domain::graph_report::BuildReport> {
        crate::application::measure::record_graph_build();
        let outcome = self
            .graph_build
            .build_within(project_dir, include_dirs, budget)?;
        if let Some(coverage) = &outcome.coverage {
            crate::application::measure::record_files_read(coverage.parsed_files as u64);
        }
        if let crate::domain::graph_report::BuildStatus::Partial { pending, .. } =
            &outcome.report.status
        {
            crate::application::measure::record_pending_evaluated(pending.len() as u64);
        }
        if let Some(coverage) = outcome.coverage {
            *self.coverage_metrics.lock().unwrap() = Some(coverage);
        }
        if let Some(timings) = outcome.timings {
            *self.build_timings.lock().unwrap() = Some(timings);
        }
        if let Some(reuse) = outcome.reuse {
            *self.reuse_metrics.lock().unwrap() = Some(reuse);
        }
        Ok(outcome.report)
    }

    /// Builds the project graph asynchronously without blocking the tokio runtime.
    ///
    /// This method wraps the synchronous `build_project_graph()` in `tokio::task::spawn_blocking()`
    /// to execute heavy file I/O and parsing on a blocking thread pool, keeping the async
    /// runtime responsive.
    ///
    /// # Arguments
    /// * `dir` - The project directory to scan
    ///
    /// # Returns
    /// * `AppResult<()>` - Success or error
    pub async fn build_project_graph_async(&self, dir: &Path) -> AppResult<()> {
        self.build_project_graph_async_within(
            dir,
            &GraphWorkBudget::new(
                Budget::graph_producer_default(),
                crate::application::work_budget::never_cancelled(),
            ),
        )
        .await
    }

    /// [`Self::build_project_graph_async`] within `budget`: the same
    /// pipeline and the same publication guard as the synchronous
    /// route, on a blocking thread. The budget's counters are shared
    /// with the blocking task; its flag is polled by the producer
    /// between batches, so a caller that stops waiting still stops
    /// the work it no longer wants.
    pub async fn build_project_graph_async_within(
        &self,
        dir: &Path,
        budget: &GraphWorkBudget,
    ) -> AppResult<()> {
        // A root that does not exist is not a project with zero files: it
        // is a project that was never there. The whole-project route says
        // so, and two routes answering the same question differently is
        // the defect this file exists to prevent.
        if !dir.exists() {
            return Err(AppError::InvalidParameter(format!(
                "Directory does not exist: {}",
                dir.display()
            )));
        }

        // The builder travels into the blocking task with the rest of the
        // state: a route that built its graph by another rule would publish
        // a graph the other routes do not. It is the same builder the
        // synchronous route asks, and the same pipeline answers both.
        let graph_build = self.graph_build.clone();
        let dir_path = dir.to_path_buf();
        let task_budget = budget.clone();

        // The heavy work runs on a blocking thread pool, so the async
        // runtime stays responsive. What comes back is what the build
        // proved: the graph, the coverage and the holes.
        let outcome = tokio::task::spawn_blocking(move || {
            let root = dir_path.as_path();
            graph_build.build_within(root, &[root], &task_budget)
        })
        .await
        .map_err(|e| AppError::AnalysisError(format!("Task join error: {}", e)))?
        // A producer failure travels as itself —budget cut included—
        // instead of flattened into a build-error string.
        ?;

        if let Some(coverage) = outcome.coverage {
            *self.coverage_metrics.lock().unwrap() = Some(coverage);
        }
        if let Some(reuse) = outcome.reuse {
            *self.reuse_metrics.lock().unwrap() = Some(reuse);
        }

        // MEDIDO 2026-10-19: esta ruta no publicaba `BuildReport`, asi que
        // `get_last_build_report()` devolvia lo que hubiera dejado la ultima
        // ruta CORRIDA, no lo que acababa de pasar esta. `reparse_on_edit`
        // usa esta ruta, asi que tras editar un consumidor leia cobertura
        // pre-edicion. Se publica aqui, fuera del `spawn_blocking`, porque
        // el reporte pertenece al servicio y no a la tarea bloqueante.
        // El estado lleva las tres coberturas: los ficheros que el recorrido
        // no pudo procesar, las referencias que no se pudieron atar a una
        // declaración, y las relaciones que el almacén no confirmó.
        // "Complete" sólo se dice cuando las tres están completas; esta ruta
        // no puede decir "complete" sobre una cobertura de relaciones que no
        // midió.
        let report = outcome.report;
        // The same publication guard as the synchronous route: a
        // withdrawal that lands while the replacement is in flight
        // restores the graph that was valid before.
        let previous = self.graph_cache.get();
        budget
            .check(WorkPhase::Publication)
            .map_err(|cut| cut.to_app_error())?;
        self.graph_cache.replace(report.graph.clone());
        if let Err(cut) = budget.check(WorkPhase::Publication) {
            self.graph_cache.restore(previous);
            return Err(cut.to_app_error());
        }
        *self.last_build_report.lock().unwrap() = Some(report.clone());
        self.record_build_measure(dir, &self.get_project_graph(), &report);

        Ok(())
    }

    /// Returns the project graph from cache
    pub fn get_project_graph(&self) -> Arc<CallGraph> {
        self.graph_cache.get()
    }

    /// La revisión de la cabeza del grafo que el servicio publica (0
    /// cuando no hay cabeza): la base temporal que las respuestas del
    /// índice de símbolos declaran (TASK-221).
    pub fn current_graph_revision(&self) -> u64 {
        self.graph_cache.current_id().map(|c| c.0).unwrap_or(0)
    }

    /// The graph builds in progress: `load_or_build_graph` runs through it.
    pub fn graph_builds(&self) -> &SingleFlight<PathBuf, LoadedGraph, AppError> {
        &self.graph_builds
    }

    /// Returns statistics about the call graph, including coverage metrics
    ///
    /// Coverage metrics are only available after `build_project_graph` or
    /// `build_project_graph_async` has been called.
    pub fn get_graph_stats(&self) -> GraphStatsDto {
        use std::collections::HashMap;

        let graph = self.graph_cache.get();
        let symbol_count = graph.symbol_count();
        let edge_count = graph.edge_count();

        // Count unique files and compute language breakdown
        let mut unique_files: HashMap<String, bool> = HashMap::new();
        let mut language_breakdown: HashMap<String, usize> = HashMap::new();

        for symbol in graph.symbols() {
            let file = symbol.location().file().to_string();
            unique_files.insert(file.clone(), true);

            // Compute language from file extension
            let ext = std::path::Path::new(&file).extension();
            if let Some(lang) = Language::from_extension(ext) {
                *language_breakdown
                    .entry(lang.name().to_string())
                    .or_insert(0) += 1;
            } else {
                *language_breakdown.entry("Unknown".to_string()).or_insert(0) += 1;
            }
        }

        // Get coverage metrics
        let coverage = self.coverage_metrics.lock().unwrap().clone();

        GraphStatsDto {
            symbol_count,
            edge_count,
            file_count: unique_files.len(),
            language_breakdown,
            coverage,
        }
    }

    /// Returns coverage metrics from the last graph build.
    pub fn get_coverage_metrics(&self) -> Option<GraphCoverageMetrics> {
        self.coverage_metrics.lock().unwrap().clone()
    }

    /// Returns how much of the previous graph the last build kept.
    ///
    /// Devuelve cuánto de la construcción anterior se conservó. Es la
    /// diferencia entre «el grafo está completo» y «el grafo se rehizo
    /// entero»: las dos cosas dan un grafo completo, y solo una de ellas
    /// es barata.
    pub fn get_reuse_metrics(&self) -> Option<GraphReuse> {
        *self.reuse_metrics.lock().unwrap()
    }

    /// F2.W8: returns the [`BuildReport`] from the last graph build,
    /// or `None` if no build has run yet on this service instance.
    ///
    /// The report carries a [`BuildStatus`] that is either `Complete`
    /// (every file in the walk was processed) or `Partial { skipped }`
    /// (one or more files were dropped — see [`SkippedFile`] for the
    /// per-file reason and the [`SkipReason`] variants).
    ///
    /// [`BuildReport`]: crate::domain::graph_report::BuildReport
    /// [`BuildStatus`]: crate::domain::graph_report::BuildStatus
    /// [`SkippedFile`]: crate::domain::graph_report::SkippedFile
    /// [`SkipReason`]: crate::domain::graph_report::SkipReason
    pub fn get_last_build_report(&self) -> Option<crate::domain::graph_report::BuildReport> {
        self.last_build_report.lock().unwrap().clone()
    }

    /// Records measured build coverage against the graph revision just published.
    fn record_build_measure(
        &self,
        project_dir: &Path,
        graph: &CallGraph,
        report: &crate::domain::graph_report::BuildReport,
    ) {
        let coverage = crate::application::services::analyze::coverage_verdict(
            crate::application::analysis_basis::GraphSource::Built,
            Some(&report.status),
            &[],
            crate::application::services::analyze::holds_material(graph.symbol_count()),
        );
        self.record_graph_measure(
            project_dir,
            graph,
            coverage,
            crate::application::analysis_basis::GraphSource::Built,
        );
    }

    /// Records an explicitly unmeasured graph, so an older revision's
    /// coverage cannot be attributed to a graph loaded from an external store.
    pub(crate) fn record_unmeasured_graph(
        &self,
        project_dir: &Path,
        graph: &CallGraph,
        source: crate::application::analysis_basis::GraphSource,
    ) {
        self.record_graph_measure(
            project_dir,
            graph,
            crate::application::services::analyze::Coverage::Unmeasured,
            source,
        );
    }

    fn record_graph_measure(
        &self,
        project_dir: &Path,
        graph: &CallGraph,
        coverage: crate::application::services::analyze::Coverage,
        source: crate::application::analysis_basis::GraphSource,
    ) {
        self.last_measure
            .record(crate::application::graph_measure::GraphMeasure::new(
                self.current_graph_revision(),
                graph,
                coverage,
                source,
                project_dir.to_string_lossy().into_owned(),
                None,
            ));
    }

    /// The coverage of the graph the service holds.
    ///
    /// `None` when nobody measured it: the graph may have arrived from
    /// somewhere that does not say what it covers, and a coverage nobody
    /// measured is not a coverage that was found to be complete.
    pub fn get_last_coverage(&self) -> Option<crate::application::services::analyze::Coverage> {
        self.last_measure.last_coverage()
    }

    /// What was measured about the graph the service holds, tied to the
    /// revision it was measured for. The coverage is decided by
    /// [`coverage_verdict`], the one owner of that decision; this only
    /// keeps it, so the next question answered with the same graph
    /// publishes the same coverage.
    ///
    /// [`coverage_verdict`]: crate::application::services::analyze::coverage_verdict
    pub fn graph_measures(&self) -> &crate::application::graph_measure::MeasureCell {
        &self.last_measure
    }

    /// Extracts symbols from a file
    ///
    /// The file is opened and parsed by the builder, which is where the
    /// parser lives; what comes back is the domain's vocabulary, mapped
    /// to the shape this method publishes.
    pub fn get_file_symbols(&self, path: &Path) -> AppResult<Vec<SymbolDto>> {
        let symbols = self.graph_build.symbols_in_file(path)?;
        Ok(symbols.iter().map(SymbolDto::from_symbol).collect())
    }

    /// Checks for cycles in the dependency graph
    ///
    /// Returns a cycle detection result with information about any cycles found.
    /// Uses the CycleDetector service to analyze the call graph.
    pub fn check_cycles(&self, graph: &CallGraph) -> crate::domain::services::CycleDetectionResult {
        self.cycle_detector.detect_cycles(graph)
    }

    /// What depends on the symbols called `name`.
    ///
    /// The single implementation of the impact question: every surface that
    /// asks it calls this one.
    pub fn impact_of(
        graph: &CallGraph,
        name: &str,
    ) -> Result<super::impact_of::ImpactOf, super::graph_queries::GraphQueryError> {
        super::impact_of::impact_of(graph, name)
    }

    /// What depends on the one declaration `id` identifies.
    ///
    /// The qualified twin of [`Self::impact_of`]: no name is resolved, so
    /// a homonym needs no refusal first.
    pub fn impact_of_id(
        graph: &CallGraph,
        id: &crate::domain::aggregates::call_graph::SymbolId,
    ) -> Result<super::impact_of::ImpactOf, super::graph_queries::GraphQueryError> {
        super::impact_of::impact_of_id(graph, id)
    }

    /// Calculates the cyclomatic complexity based on decision points
    ///
    /// Returns a complexity report with risk assessment.
    pub fn calculate_complexity(
        &self,
        symbol_name: &str,
        decision_points: &[crate::domain::services::DecisionPoint],
        exit_points: usize,
    ) -> crate::domain::services::ComplexityReport {
        let cyclomatic = self
            .complexity_calculator
            .cyclomatic_complexity(decision_points, exit_points);
        let risk = self.complexity_calculator.risk_level(cyclomatic);

        crate::domain::services::ComplexityReport {
            symbol_name: symbol_name.to_string(),
            cyclomatic,
            cognitive: 0, // Cognitive complexity requires AST analysis
            decision_point_count: decision_points.len(),
            max_nesting_depth: 0, // Would require deeper AST analysis
            exit_point_count: exit_points,
            risk,
        }
    }

    /// Finds minimal set of symbols that need to be removed to break all cycles
    ///
    /// This is useful for refactoring cyclic dependencies.
    pub fn find_minimal_feedback_set(&self, graph: &CallGraph) -> Vec<SymbolId> {
        self.cycle_detector.find_minimal_feedback_set(graph)
    }

    /// Gets all entry points in the call graph (symbols with no incoming edges)
    ///
    /// Entry points are functions that are not called by any other function in the
    /// codebase. These are typically main functions, exported APIs, or independent
    /// utilities.
    pub fn get_entry_points(&self) -> Vec<SymbolDto> {
        let graph = self.get_project_graph();
        super::graph_queries::entry_points(&graph)
            .iter()
            .map(SymbolDto::from_symbol)
            .collect()
    }

    /// Gets all leaf functions in the call graph (symbols with no outgoing edges)
    ///
    /// Leaf functions are functions that don't call any other functions. These are
    /// typically leaf-node utilities, simple getters, or functions that interact
    /// with external systems directly.
    pub fn get_leaf_functions(&self) -> Vec<SymbolDto> {
        let graph = self.get_project_graph();
        super::graph_queries::leaf_functions(&graph)
            .iter()
            .map(SymbolDto::from_symbol)
            .collect()
    }

    /// Detects potentially dead code in the call graph.
    ///
    /// Dead code = callable or type definition symbols that are NOT reachable
    /// from any entry point (root symbols with no incoming edges).
    ///
    /// Confidence scoring:
    /// - 0.5: Symbol is public (may be API used externally)
    /// - 0.95: Symbol is private (unlikely to be called externally)
    ///
    /// Note: This only detects functions/types that have NO incoming edges.
    /// For more accurate detection with references (F3.2), more edges need
    /// to be populated.
    pub fn detect_dead_code(&self) -> DeadCodeResult {
        let start = std::time::Instant::now();
        let graph = self.get_project_graph();

        let dead_ids = graph.find_dead_code();
        let total_symbols = graph.symbols().count();

        let dead_code: Vec<DeadCodeEntry> = dead_ids
            .iter()
            .filter_map(|id| {
                let symbol = graph.get_symbol(id)?;
                let kind_str = symbol.kind().to_string();
                let kind = match kind_str.as_str() {
                    "function" => super::super::dto::SymbolKind::Function,
                    "method" => super::super::dto::SymbolKind::Method,
                    "constructor" => super::super::dto::SymbolKind::Constructor,
                    "class" => super::super::dto::SymbolKind::Class,
                    "struct" => super::super::dto::SymbolKind::Struct,
                    "enum" => super::super::dto::SymbolKind::Enum,
                    "trait" => super::super::dto::SymbolKind::Trait,
                    "type" | "interface" => super::super::dto::SymbolKind::TypeAlias,
                    _ => super::super::dto::SymbolKind::Unknown,
                };

                // For now, all dead code gets NoIncomingEdges reason
                // Visibility-based confidence could be added later
                let confidence = 0.5;
                let reason = DeadCodeReason::NoIncomingEdges;

                Some(DeadCodeEntry::from_symbol(symbol, kind, reason, confidence))
            })
            .collect();

        let total_dead = dead_code.len();
        let dead_code_percent = if total_symbols > 0 {
            (total_dead as f32 / total_symbols as f32) * 100.0
        } else {
            0.0
        };

        DeadCodeResult {
            dead_code,
            total_dead,
            total_symbols,
            dead_code_percent,
            metadata: AnalysisMetadata {
                total_calls: graph.edge_count(),
                analysis_time_ms: start.elapsed().as_millis() as u64,
            },
        }
    }

    /// Suggests potential relation candidates for a symbol that appears dead.
    ///
    /// A symbol is considered a candidate for missing relations if it has no callers.
    /// This method uses three heuristics to find candidate symbols that might be
    /// the missing callers:
    ///
    /// 1. **Same file** (confidence 0.7): Other symbols in the same source file
    /// 2. **Same community** (confidence 0.5): Symbols in the same community via Label Propagation
    /// 3. **Name match** (confidence 0.3): Symbols sharing tokenized name components
    ///
    /// Returns an empty vec if the symbol already has callers (not dead).
    pub fn suggest_relation_candidates(&self, symbol_id: &str) -> Vec<RelationCandidate> {
        use crate::application::services::relation_candidates::CandidateFinder;

        let graph = self.get_project_graph();
        CandidateFinder::find_candidates(&graph, symbol_id, self.community_detection.as_ref())
    }

    /// Detects module-level dependencies and cycles in the call graph.
    ///
    /// Groups symbol-level edges into module-level edges, detects cycles using
    /// Tarjan SCC, and calculates coupling scores.
    pub fn detect_module_dependencies(&self) -> ModuleDependenciesResult {
        let start = std::time::Instant::now();
        let graph = self.get_project_graph();

        let (modules_data, cycles, coupling_matrix) = graph.find_module_dependencies();

        let total_cross_module_edges: usize = coupling_matrix.values().sum();
        let total_modules = modules_data.len();

        let modules: Vec<ModuleDependency> = modules_data
            .into_iter()
            .map(|(module, depends_on, depended_by, coupling_score)| {
                let total_deps = depends_on.len() + depended_by.len();
                let stability = if total_deps > 0 {
                    depended_by.len() as f32 / total_deps as f32
                } else {
                    0.5 // Isolated module
                };
                ModuleDependency {
                    module,
                    depends_on,
                    depended_by,
                    coupling_score,
                    stability,
                }
            })
            .collect();

        let coupling_matrix_vec: Vec<(String, String, usize)> = coupling_matrix
            .into_iter()
            .map(|((from, to), count)| (from, to, count))
            .collect();

        ModuleDependenciesResult {
            graph: ModuleDependencyGraph {
                modules,
                cycles: cycles.clone(),
                coupling_matrix: coupling_matrix_vec,
            },
            total_modules,
            total_cross_module_edges,
            cycle_count: cycles.len(),
            metadata: AnalysisMetadata {
                total_calls: graph.edge_count(),
                analysis_time_ms: start.elapsed().as_millis() as u64,
            },
        }
    }

    /// Returns all symbols in the project graph with optional pagination.
    ///
    /// Returns symbols sorted by (file_path, line).
    pub fn get_all_symbols(
        &self,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Vec<super::super::dto::SymbolDto> {
        let graph = self.get_project_graph();

        // Collect all symbols and sort by (file_path, line)
        let mut symbols: Vec<_> = graph
            .symbols()
            .map(super::super::dto::SymbolDto::from_symbol)
            .collect();

        symbols.sort_by(|a, b| a.file_path.cmp(&b.file_path).then(a.line.cmp(&b.line)));

        // Apply pagination
        let offset = offset.unwrap_or(0);
        let limit = limit.unwrap_or(symbols.len());

        if offset >= symbols.len() {
            return Vec::new();
        }

        let end = std::cmp::min(offset + limit, symbols.len());
        symbols[offset..end].to_vec()
    }

    /// Traces an execution path between two symbols using BFS
    ///
    /// Returns the path from source to target if one exists, or None if no path
    /// is found. The path includes both source and target symbols.
    ///
    /// When max_depth is 0, no depth limit is applied.
    pub fn trace_path(
        &self,
        source_name: &str,
        target_name: &str,
        max_depth: usize,
    ) -> AppResult<Option<Vec<SymbolDto>>> {
        let graph = self.get_project_graph();

        // The question has one owner: the CLI and the MCP ask it there too.
        super::graph_queries::trace_path(&graph, source_name, target_name, max_depth)
            .map(|path| path.map(|symbols| symbols.iter().map(SymbolDto::from_symbol).collect()))
            .map_err(|error| match error {
                super::graph_queries::GraphQueryError::Ambiguous { name, candidates } => {
                    AppError::AmbiguousSymbol { name, candidates }
                }
                super::graph_queries::GraphQueryError::NotFound { name } => {
                    AppError::SymbolNotFound(format!("Symbol not found: {name}"))
                }
            })
    }
}

pub use crate::application::services::usage_search::{
    ContextData, UsageResult, UsageSearch, UsageSearchParams,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_get_file_symbols_python() {
        let mut file = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(file, "def hello():").unwrap();
        writeln!(file, "    pass").unwrap();
        writeln!(file).unwrap();
        writeln!(file, "class MyClass:").unwrap();
        writeln!(file, "    def method(self):").unwrap();
        writeln!(file, "        pass").unwrap();

        let service = AnalysisService::new();
        let symbols = service.get_file_symbols(file.path()).unwrap();

        // Should find hello function and MyClass
        let names: Vec<_> = symbols.iter().map(|s| s.name.clone()).collect();
        assert!(
            names.contains(&"hello".to_string()),
            "Should find hello function"
        );
        assert!(
            names.contains(&"MyClass".to_string()),
            "Should find MyClass"
        );
    }

    #[test]
    fn test_get_file_symbols_rust() {
        let mut file = NamedTempFile::with_suffix(".rs").unwrap();
        writeln!(file, "fn main() {{}}").unwrap();
        writeln!(file).unwrap();
        writeln!(file, "struct MyStruct {{}}").unwrap();

        let service = AnalysisService::new();
        let symbols = service.get_file_symbols(file.path()).unwrap();

        let names: Vec<_> = symbols.iter().map(|s| s.name.clone()).collect();
        assert!(
            names.contains(&"main".to_string()),
            "Should find main function"
        );
        assert!(
            names.contains(&"MyStruct".to_string()),
            "Should find MyStruct"
        );
    }

    #[test]
    fn test_get_file_symbols_unsupported_extension() {
        let mut file = NamedTempFile::with_suffix(".xyz").unwrap();
        writeln!(file, "some content").unwrap();

        let service = AnalysisService::new();
        let result = service.get_file_symbols(file.path());
        assert!(result.is_err());
    }

    #[test]
    fn get_file_symbols_of_a_build_gradle_lists_its_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let build = "plugins { id 'groovy' }\ntasks.register('lint') {\n  dependsOn 'compile'\n}\ntask('package') { }\n";
        std::fs::write(dir.path().join("build.gradle"), build).unwrap();
        std::fs::write(dir.path().join("other.gradle"), build).unwrap();
        let service = AnalysisService::new();

        let listed = service
            .get_file_symbols(&dir.path().join("build.gradle"))
            .unwrap();
        let named = |l: &[SymbolDto]| -> Vec<(String, u32)> {
            let mut v: Vec<_> = l
                .iter()
                .filter(|s| s.name != "<script>")
                .map(|s| (s.name.clone(), s.line))
                .collect();
            v.sort();
            v
        };
        let tasks = named(&listed);
        assert_eq!(tasks, [("lint".to_string(), 2), ("package".to_string(), 5)]);

        let other = service
            .get_file_symbols(&dir.path().join("other.gradle"))
            .unwrap();
        assert!(named(&other).is_empty(), "{other:?}");
    }

    #[test]
    fn test_symbol_locations_have_correct_file_path() {
        let mut file = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(file, "def hello():").unwrap();
        writeln!(file, "    pass").unwrap();

        let service = AnalysisService::new();
        let symbols = service.get_file_symbols(file.path()).unwrap();

        assert!(!symbols.is_empty());
        assert_eq!(symbols[0].file_path, file.path().to_str().unwrap());
    }

    #[test]
    fn test_build_project_graph() {
        // Create a temp directory with Python files
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path();

        // Create first Python file
        let file1_path = temp_path.join("module1.py");
        std::fs::write(
            &file1_path,
            r#"
def a():
    b()
    c()

def b():
    c()

def c():
    pass
"#,
        )
        .unwrap();

        // Create second Python file
        let file2_path = temp_path.join("module2.py");
        std::fs::write(
            &file2_path,
            r#"
def d():
    a()
    c()
"#,
        )
        .unwrap();

        let service = AnalysisService::new();
        service.build_project_graph(temp_path).unwrap();

        let graph = service.get_project_graph();

        // The graph should have symbols from both files
        assert!(
            graph.symbol_count() >= 4,
            "Should have at least 4 symbols (a, b, c, d)"
        );
    }

    #[test]
    fn test_check_cycles_empty_graph() {
        let service = AnalysisService::new();
        let graph = CallGraph::new();

        let result = service.check_cycles(&graph);
        assert!(!result.has_cycles);
        assert!(result.cycles.is_empty());
    }

    #[test]
    fn test_check_cycles_with_cycle() {
        use crate::domain::aggregates::Symbol;
        use crate::domain::value_objects::{DependencyType, Location, SymbolKind};

        let service = AnalysisService::new();
        let mut graph = CallGraph::new();

        // Create a -> b -> a cycle
        let a = Symbol::new("a", SymbolKind::Function, Location::new("test.rs", 1, 1));
        let b = Symbol::new("b", SymbolKind::Function, Location::new("test.rs", 2, 1));

        let id_a = graph.add_symbol(a);
        let id_b = graph.add_symbol(b);

        graph
            .add_dependency(&id_a, &id_b, DependencyType::Calls)
            .unwrap();
        graph
            .add_dependency(&id_b, &id_a, DependencyType::Calls)
            .unwrap();

        let result = service.check_cycles(&graph);
        assert!(result.has_cycles);
        assert_eq!(result.cycles.len(), 1);
    }

    #[test]
    fn test_calculate_complexity_simple() {
        let service = AnalysisService::new();

        let report = service.calculate_complexity("test_func", &[], 1);

        assert_eq!(report.symbol_name, "test_func");
        assert_eq!(report.cyclomatic, 1);
        assert_eq!(report.risk, crate::domain::services::ComplexityRisk::Low);
    }

    #[test]
    fn test_calculate_complexity_with_decisions() {
        use crate::domain::services::DecisionPoint;

        let service = AnalysisService::new();

        let decision_points = vec![DecisionPoint::If, DecisionPoint::While, DecisionPoint::For];
        let report = service.calculate_complexity("complex_func", &decision_points, 1);

        assert_eq!(report.cyclomatic, 4); // 1 base + 3 decision points
        assert_eq!(report.decision_point_count, 3);
    }

    #[test]
    fn test_find_minimal_feedback_set_no_cycles() {
        use crate::domain::aggregates::Symbol;
        use crate::domain::value_objects::{DependencyType, Location, SymbolKind};

        let service = AnalysisService::new();
        let mut graph = CallGraph::new();

        // Linear graph: a -> b -> c (no cycles)
        let a = Symbol::new("a", SymbolKind::Function, Location::new("test.rs", 1, 1));
        let b = Symbol::new("b", SymbolKind::Function, Location::new("test.rs", 2, 1));
        let c = Symbol::new("c", SymbolKind::Function, Location::new("test.rs", 3, 1));

        let id_a = graph.add_symbol(a);
        let id_b = graph.add_symbol(b);
        let id_c = graph.add_symbol(c);

        graph
            .add_dependency(&id_a, &id_b, DependencyType::Calls)
            .unwrap();
        graph
            .add_dependency(&id_b, &id_c, DependencyType::Calls)
            .unwrap();

        let feedback_set = service.find_minimal_feedback_set(&graph);
        assert!(feedback_set.is_empty());
    }

    #[test]
    fn test_find_minimal_feedback_set_with_cycle() {
        use crate::domain::aggregates::Symbol;
        use crate::domain::value_objects::{DependencyType, Location, SymbolKind};

        let service = AnalysisService::new();
        let mut graph = CallGraph::new();

        // a -> b -> a cycle
        let a = Symbol::new("a", SymbolKind::Function, Location::new("test.rs", 1, 1));
        let b = Symbol::new("b", SymbolKind::Function, Location::new("test.rs", 2, 1));

        let id_a = graph.add_symbol(a);
        let id_b = graph.add_symbol(b);

        graph
            .add_dependency(&id_a, &id_b, DependencyType::Calls)
            .unwrap();
        graph
            .add_dependency(&id_b, &id_a, DependencyType::Calls)
            .unwrap();

        let feedback_set = service.find_minimal_feedback_set(&graph);
        // Should find at least one symbol to break the cycle
        assert!(!feedback_set.is_empty());
    }

    #[test]
    fn test_full_analysis_workflow() {
        use std::io::Write;
        use tempfile::TempDir;

        let service = AnalysisService::new();
        let temp_dir = TempDir::new().unwrap();

        // Create a test Rust file with multiple symbols and call relationships
        let rust_file_path = temp_dir.path().join("test_lib.rs");
        let mut file = std::fs::File::create(&rust_file_path).unwrap();
        writeln!(file, "pub fn helper_function() -> i32 {{").unwrap();
        writeln!(file, "    return 42;").unwrap();
        writeln!(file, "}}").unwrap();
        writeln!(file).unwrap();
        writeln!(file, "pub fn main_function() -> i32 {{").unwrap();
        writeln!(file, "    let x = helper_function();").unwrap();
        writeln!(file, "    if x > 0 {{").unwrap();
        writeln!(file, "        return x;").unwrap();
        writeln!(file, "    }}").unwrap();
        writeln!(file, "    return 0;").unwrap();
        writeln!(file, "}}").unwrap();
        drop(file);

        // 1. TEST: get_file_symbols - extract symbols from a file
        let symbols = service.get_file_symbols(&rust_file_path).unwrap();
        let symbol_names: Vec<_> = symbols.iter().map(|s| s.name.clone()).collect();
        assert!(
            symbol_names.contains(&"helper_function".to_string()),
            "Should find helper_function"
        );
        assert!(
            symbol_names.contains(&"main_function".to_string()),
            "Should find main_function"
        );

        // 2. TEST: build_project_graph - build call graph for the project
        service.build_project_graph(temp_dir.path()).unwrap();
        let graph = service.get_project_graph();
        assert!(
            graph.symbol_count() >= 2,
            "Graph should have at least 2 symbols"
        );

        // 3. TEST: check_cycles - detect cycles in the graph
        let cycle_result = service.check_cycles(&graph);
        assert!(
            !cycle_result.has_cycles,
            "Simple linear calls should not have cycles"
        );

        // 4. TEST: impact_of - what depends on a symbol
        //
        // Use the symbol the graph holds rather than constructing one by hand.
        // The impact question is asked by name, as every surface asks it.
        let impact = AnalysisService::impact_of(&graph, "helper_function")
            .expect("the graph must contain helper_function");
        assert_eq!(
            impact.symbols,
            vec!["main_function".to_string()],
            "main_function is the only caller of helper_function in this fixture"
        );

        // 5. TEST: calculate_complexity - calculate cyclomatic complexity
        use crate::domain::services::DecisionPoint;
        let decision_points = vec![DecisionPoint::If];
        let complexity_report = service.calculate_complexity("main_function", &decision_points, 2);
        assert_eq!(complexity_report.symbol_name, "main_function");
        // Formula: base(1) + decision_points(1) + exit_points(2) - 1 = 3
        assert_eq!(
            complexity_report.cyclomatic, 3,
            "Should have cyclomatic complexity of 3 for 1 if and 2 exit points"
        );
        assert_eq!(
            complexity_report.risk,
            crate::domain::services::ComplexityRisk::Low
        );

        // 6. TEST: find_minimal_feedback_set - find symbols to break cycles
        let feedback_set = service.find_minimal_feedback_set(&graph);
        // Without cycles, feedback set should be empty
        assert!(
            feedback_set.is_empty(),
            "Without cycles, feedback set should be empty"
        );
    }

    #[test]
    fn test_traverse_callees_and_callers() {
        use crate::domain::aggregates::{CallGraph, Symbol};
        use crate::domain::value_objects::{DependencyType, Location, SymbolKind};

        let mut graph = CallGraph::new();

        // Create: a -> b -> c, and a -> d
        let a = Symbol::new("a", SymbolKind::Function, Location::new("test.rs", 1, 1));
        let b = Symbol::new("b", SymbolKind::Function, Location::new("test.rs", 2, 1));
        let c = Symbol::new("c", SymbolKind::Function, Location::new("test.rs", 3, 1));
        let d = Symbol::new("d", SymbolKind::Function, Location::new("test.rs", 4, 1));

        let id_a = graph.add_symbol(a);
        let id_b = graph.add_symbol(b);
        let id_c = graph.add_symbol(c);
        let id_d = graph.add_symbol(d);

        graph
            .add_dependency(&id_a, &id_b, DependencyType::Calls)
            .unwrap();
        graph
            .add_dependency(&id_b, &id_c, DependencyType::Calls)
            .unwrap();
        graph
            .add_dependency(&id_a, &id_d, DependencyType::Calls)
            .unwrap();

        // Test traverse_callees with depth=1 from 'a'
        let callees_depth1 = graph.traverse_callees(&id_a, 1);
        println!(
            "[TRAVERSE] callees of 'a' with depth=1: {:?}",
            callees_depth1.len()
        );
        for ce in &callees_depth1 {
            println!("  - {} at {}:{}", ce.symbol_name, ce.file, ce.line);
        }
        assert!(
            callees_depth1.len() == 2,
            "Should have 2 direct callees (b and d)"
        );

        // Test traverse_callees with depth=2 from 'a'
        let callees_depth2 = graph.traverse_callees(&id_a, 2);
        println!(
            "[TRAVERSE] callees of 'a' with depth=2: {:?}",
            callees_depth2.len()
        );
        for ce in &callees_depth2 {
            println!("  - {} at {}:{}", ce.symbol_name, ce.file, ce.line);
        }
        assert!(
            callees_depth2.len() >= 2,
            "Should have at least 2 callees (b, d, c)"
        );

        // Test traverse_callers with depth=1 from 'c'
        let callers_c = graph.traverse_callers(&id_c, 1);
        println!(
            "[TRAVERSE] callers of 'c' with depth=1: {:?}",
            callers_c.len()
        );
        assert!(callers_c.len() == 1, "Should have 1 direct caller (b)");

        // Test traverse_callers with depth=2 from 'c'
        let callers_c_depth2 = graph.traverse_callers(&id_c, 2);
        println!(
            "[TRAVERSE] callers of 'c' with depth=2: {:?}",
            callers_c_depth2.len()
        );
        assert!(
            callers_c_depth2.len() >= 1,
            "Should have at least 1 caller (a through b)"
        );

        // Test fan_in and fan_out
        assert_eq!(
            graph.fan_in(&id_a),
            0,
            "a should have fan_in=0 (no callers)"
        );
        assert_eq!(
            graph.fan_out(&id_a),
            2,
            "a should have fan_out=2 (calls b and d)"
        );
        assert_eq!(
            graph.fan_in(&id_c),
            1,
            "c should have fan_in=1 (called by b)"
        );
        assert_eq!(
            graph.fan_out(&id_c),
            0,
            "c should have fan_out=0 (no callees)"
        );
    }

    #[test]
    fn test_mermaid_export() {
        use crate::domain::aggregates::{CallGraph, Symbol};
        use crate::domain::value_objects::{DependencyType, Location, SymbolKind};

        let mut graph = CallGraph::new();

        let a = Symbol::new("main", SymbolKind::Function, Location::new("main.rs", 1, 1));
        let b = Symbol::new(
            "process",
            SymbolKind::Function,
            Location::new("main.rs", 10, 1),
        );
        let c = Symbol::new(
            "validate",
            SymbolKind::Function,
            Location::new("util.rs", 5, 1),
        );

        let id_a = graph.add_symbol(a);
        let id_b = graph.add_symbol(b);
        let id_c = graph.add_symbol(c);

        graph
            .add_dependency(&id_a, &id_b, DependencyType::Calls)
            .unwrap();
        graph
            .add_dependency(&id_b, &id_c, DependencyType::Calls)
            .unwrap();

        let mermaid = graph.to_mermaid_with_options(
            "Test Call Graph",
            &crate::domain::aggregates::call_graph::MermaidOptions::default(),
        );

        println!("[MERMAID] Generated diagram:\n{}", mermaid);

        assert!(mermaid.contains("flowchart"), "Should contain 'flowchart'");
        assert!(mermaid.contains("main"), "Should contain 'main' node");
        assert!(mermaid.contains("process"), "Should contain 'process' node");
        assert!(
            mermaid.contains("validate"),
            "Should contain 'validate' node"
        );
        assert!(mermaid.contains("-->"), "Should contain edges");
    }

    // =========================================================================
    // H4.2 - no invented edges
    // =========================================================================

    /// MEDIDO (RED): este proyecto producía una arista `main → helper`.
    ///
    /// `helper` está declarada en `alpha.rs` **y** en `beta.rs`. El
    /// constructorFiltered resolvía contra un `HashMap<String, SymbolId>`
    /// plano, donde el segundo `insert` pisa al primero: el `get` devolvía
    /// siempre exactamente un símbolo y la arista se dibujaba contra el
    /// homónimo que sobrevivió por azar de orden de recorrido.
    ///
    /// Eso es la arista falsa que toda la ley de H4/K2 prohíbe, y que la
    /// ruta `build_project_graph` ya evita usando `GlobalSymbolIndex`.
    /// La ley se cumple por construcción cuando solo `Resolved` nombra
    /// un destino: aquí no hay regla que desambigue dos homónimos, así
    /// que no puede haber destino.
    #[test]
    fn h42_filtered_graph_invents_no_edge_against_a_homonym() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();
        for (file, body) in [
            ("alpha.rs", "pub fn helper() -> i32 { 1 }"),
            ("beta.rs", "pub fn helper() -> i32 { 2 }"),
            ("main.rs", "pub fn caller() -> i32 { helper() }"),
        ] {
            std::fs::write(root.join(file), body).unwrap();
        }

        let service = AnalysisService::new();
        let report = service
            .build_project_graph_filtered(root, &[root])
            .expect("filtered graph should build");
        let graph = &report.graph;

        let helper_edges = graph
            .all_dependencies()
            .filter(|(_, target, _)| {
                graph
                    .get_symbol(target)
                    .map(|s| s.name().eq_ignore_ascii_case("helper"))
                    .unwrap_or(false)
            })
            .count();

        assert_eq!(
            helper_edges, 0,
            "two homonyms with no rule to disambiguate must produce no edge, \
             got {helper_edges}"
        );
    }

    /// H4.2, second site. `build_project_graph_async` was a separate
    /// implementation with the same last-writer-wins `HashMap`, and it is the
    /// one MCP `reparse_on_edit` reaches. A guard that only exercised the
    /// filtered builder would leave that one unprotected, so the contract is
    /// stated once and checked at both entry points.
    #[tokio::test]
    async fn h42_async_graph_invents_no_edge_against_a_homonym() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();
        for (file, body) in [
            ("alpha.rs", "pub fn helper() -> i32 { 1 }"),
            ("beta.rs", "pub fn helper() -> i32 { 2 }"),
            ("main.rs", "pub fn caller() -> i32 { helper() }"),
        ] {
            std::fs::write(root.join(file), body).unwrap();
        }

        let service = AnalysisService::new();
        service
            .build_project_graph_async(root)
            .await
            .expect("async graph should build");

        let graph = service.graph_cache().get();
        let helper_edges = graph
            .all_dependencies()
            .filter(|(_, target, _)| {
                graph
                    .get_symbol(target)
                    .map(|s| s.name().eq_ignore_ascii_case("helper"))
                    .unwrap_or(false)
            })
            .count();

        assert_eq!(
            helper_edges, 0,
            "two homonyms with no rule to disambiguate must produce no edge, \
             got {helper_edges}"
        );
    }

    // =========================================================================
    // P4.4 - build_project_graph_async tests
    // =========================================================================

    #[tokio::test]
    async fn test_build_project_graph_async_completes_without_blocking() {
        use tempfile::TempDir;
        use tokio::time::{Duration, timeout};

        // Create a temp directory with Python files
        let temp_dir = TempDir::new().unwrap();
        let temp_path = temp_dir.path();

        // Create a Python file
        let file_path = temp_path.join("module.py");
        std::fs::write(
            &file_path,
            r#"
def a():
    b()

def b():
    pass
"#,
        )
        .unwrap();

        let service = AnalysisService::new();

        // Spawn the async build and verify it completes within 5 seconds
        // (If it blocked the tokio runtime, this would hang or take much longer)
        let result = timeout(
            Duration::from_secs(5),
            service.build_project_graph_async(temp_path),
        )
        .await;

        assert!(
            result.is_ok(),
            "build_project_graph_async should complete within timeout"
        );
        assert!(
            result.unwrap().is_ok(),
            "build_project_graph_async should succeed"
        );

        // Verify the graph was actually built
        let graph = service.get_project_graph();
        assert!(
            graph.symbol_count() >= 2,
            "Graph should have at least 2 symbols (a, b)"
        );
    }

    #[tokio::test]
    async fn test_build_project_graph_async_returns_handle_for_await() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();
        let temp_path = temp_dir.path();

        // Create a simple Python file
        let file_path = temp_path.join("test.py");
        std::fs::write(&file_path, "def hello(): pass\n").unwrap();

        let service = AnalysisService::new();

        // The method should be awaitable directly
        let result = service.build_project_graph_async(temp_path).await;
        assert!(
            result.is_ok(),
            "build_project_graph_async should be awaitable"
        );
    }

    // =========================================================================
    // P3.3 - build_project_graph_filtered tests
    // =========================================================================

    #[test]
    fn test_build_project_graph_filtered_single_dir() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();
        let temp_path = temp_dir.path();

        // Create module_a with a file
        let module_a = temp_path.join("module_a");
        std::fs::create_dir(&module_a).unwrap();
        let file_a = module_a.join("mod.rs");
        std::fs::write(&file_a, "pub fn func_a() {}").unwrap();

        // Create module_b with a file (should be excluded)
        let module_b = temp_path.join("module_b");
        std::fs::create_dir(&module_b).unwrap();
        let file_b = module_b.join("mod.rs");
        std::fs::write(&file_b, "pub fn func_b() {}").unwrap();

        let service = AnalysisService::new();

        // Build filtered graph for only module_a
        let include_dirs = vec![temp_path.join("module_a")];
        let include_dir_refs: Vec<&Path> = include_dirs.iter().map(|p| p.as_path()).collect();
        let report = service
            .build_project_graph_filtered(temp_path, &include_dir_refs)
            .unwrap();

        // The graph should have symbols from module_a
        let symbols: Vec<_> = report.graph.symbols().collect();
        assert!(
            !symbols.is_empty(),
            "Filtered graph should have symbols from module_a"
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

    #[test]
    fn test_build_project_graph_filtered_nonexistent_dir() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();
        let temp_path = temp_dir.path();

        // Create a file but no nonexistent_dir
        let file = temp_path.join("mod.rs");
        std::fs::write(&file, "pub fn func() {}").unwrap();

        let service = AnalysisService::new();

        // Build filtered graph for a nonexistent directory should return empty graph
        let include_dirs = vec![temp_path.join("nonexistent_dir")];
        let include_dir_refs: Vec<&Path> = include_dirs.iter().map(|p| p.as_path()).collect();
        let report = service
            .build_project_graph_filtered(temp_path, &include_dir_refs)
            .unwrap();

        // Should return empty graph (no symbols)
        assert_eq!(
            report.graph.symbol_count(),
            0,
            "Filtered graph for nonexistent dir should be empty"
        );
    }

    #[test]
    fn test_build_project_graph_filtered_multiple_dirs() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();
        let temp_path = temp_dir.path();

        // Create module_a
        let module_a = temp_path.join("module_a");
        std::fs::create_dir(&module_a).unwrap();
        let file_a = module_a.join("mod.rs");
        std::fs::write(&file_a, "pub fn func_a() {}").unwrap();

        // Create module_b
        let module_b = temp_path.join("module_b");
        std::fs::create_dir(&module_b).unwrap();
        let file_b = module_b.join("mod.rs");
        std::fs::write(&file_b, "pub fn func_b() {}").unwrap();

        // Create module_c (should be excluded)
        let module_c = temp_path.join("module_c");
        std::fs::create_dir(&module_c).unwrap();
        let file_c = module_c.join("mod.rs");
        std::fs::write(&file_c, "pub fn func_c() {}").unwrap();

        let service = AnalysisService::new();

        // Build filtered graph for module_a and module_b (exclude module_c)
        let include_dirs = vec![temp_path.join("module_a"), temp_path.join("module_b")];
        let include_dir_refs: Vec<&Path> = include_dirs.iter().map(|p| p.as_path()).collect();
        let report = service
            .build_project_graph_filtered(temp_path, &include_dir_refs)
            .unwrap();

        // The graph should have symbols from module_a and module_b
        let symbols: Vec<_> = report.graph.symbols().collect();
        assert!(
            !symbols.is_empty(),
            "Filtered graph should have symbols from module_a and module_b"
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

    #[test]
    fn test_build_project_graph_filtered_does_not_modify_cached_graph() {
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();
        let temp_path = temp_dir.path();

        // Create a file in src
        let src = temp_path.join("src");
        std::fs::create_dir(&src).unwrap();
        let file = src.join("mod.rs");
        std::fs::write(&file, "pub fn func() {}").unwrap();

        let service = AnalysisService::new();

        // Build full graph first
        service.build_project_graph(temp_path).unwrap();
        let cached_count = service.get_project_graph().symbol_count();

        // Build filtered graph for a subdirectory
        let include_dirs = vec![temp_path.join("src")];
        let include_dir_refs: Vec<&Path> = include_dirs.iter().map(|p| p.as_path()).collect();
        let _filtered_graph = service
            .build_project_graph_filtered(temp_path, &include_dir_refs)
            .unwrap();

        // The cached graph should be unchanged
        assert_eq!(
            service.get_project_graph().symbol_count(),
            cached_count,
            "Cached graph should not be modified by build_project_graph_filtered"
        );
    }

    /// F2.W7 — RED → GREEN tests.
    ///
    /// The bug that motivated F2.W7: the legacy resolver inside
    /// `AnalysisService::build_project_graph` (the path used by the
    /// real `cognicode-mcp` binary) used a flat `name_lower → SymbolId`
    /// map with a lexicographic-FQN tie-break. F2.W5 fixed the same
    /// bug in `FullGraphStrategy` / `PerFileStrategy`, but those
    /// strategies are NOT what the binary invokes. The binary goes
    /// through `analysis_service::build_project_graph` and so the
    /// bug was still live for the end user.
    ///
    /// The corpus `crates/cognicode-core/testdata/cross_file_scope_aware/`
    /// exercises five resolution rules on a small Rust crate; see
    /// `cross_file_scope_aware/CORPUS.md` for the per-call expected
    /// destination.
    ///
    /// **FQN convention**: in CogniCode, `Symbol::fully_qualified_name()`
    /// is the string `<file_path>:<symbol_name>:<line>`. So the
    /// `caller_in_lib` symbol registered by the parser has FQN
    /// `<corpus>/src/lib.rs:caller_in_lib:5`, not just `caller_in_lib`.
    /// The tests assert on the trailing segments to stay readable.
    mod w7_scope_aware_resolution_tests {
        use super::*;
        use crate::domain::aggregates::call_graph::SymbolId;

        fn corpus_path() -> std::path::PathBuf {
            let manifest = std::env::var("CARGO_MANIFEST_DIR")
                .expect("CARGO_MANIFEST_DIR must be set during cargo test");
            let crate_root = std::path::PathBuf::from(manifest);
            let workspace_root = crate_root
                .ancestors()
                .nth(2)
                .expect("workspace root has at least 2 ancestors")
                .to_path_buf();
            workspace_root.join("crates/cognicode-core/testdata/cross_file_scope_aware")
        }

        /// Build the project graph and return the FQN of the unique
        /// outgoing target whose name == `callee_leaf`. Returns `None`
        /// when no such target exists — the resolver dropped the edge
        /// honestly, which is the right behaviour per D33.
        fn unique_target_fqn_for(callee_leaf: &str) -> Option<String> {
            let service = AnalysisService::new();
            let path = corpus_path();
            service
                .build_project_graph(&path)
                .expect("build_project_graph should succeed on the fixture");
            let graph = service.get_project_graph();
            let caller_id = graph
                .symbols()
                .find(|s| s.name() == "caller_in_lib")
                .map(|s| SymbolId::new(s.fully_qualified_name()))
                .expect("caller_in_lib must exist in the fixture graph");
            let mut targets: Vec<String> = graph
                .dependencies(&caller_id)
                .filter_map(|(tid, _)| {
                    let sym = graph.get_symbol(tid)?;
                    if sym.name() == callee_leaf {
                        Some(sym.fully_qualified_name().to_string())
                    } else {
                        None
                    }
                })
                .collect();
            targets.sort();
            targets.dedup();
            targets.first().cloned()
        }

        fn outgoing_target_names_for_caller_in_lib() -> Vec<String> {
            let service = AnalysisService::new();
            let path = corpus_path();
            service
                .build_project_graph(&path)
                .expect("build_project_graph should succeed on the fixture");
            let graph = service.get_project_graph();
            let caller_id = graph
                .symbols()
                .find(|s| s.name() == "caller_in_lib")
                .map(|s| SymbolId::new(s.fully_qualified_name()))
                .expect("caller_in_lib must exist in the fixture graph");
            graph
                .dependencies(&caller_id)
                .filter_map(|(tid, _)| graph.get_symbol(tid).map(|s| s.name().to_string()))
                .collect()
        }

        #[test]
        fn w7_single_candidate_cross_file_resolves_to_nested_callee() {
            // Rule 1: 1 candidate globally → use it.
            let target = unique_target_fqn_for("callee_in_nested");
            let fqn = target.expect("callee_in_nested should resolve");
            assert!(
                fqn.contains("nested/mod.rs:callee_in_nested"),
                "expected target to live in nested/mod.rs, got {:?}",
                fqn
            );
        }

        #[test]
        fn w7_homonym_in_callers_file_resolves_locally() {
            // Rule 2: multiple candidates, one lives in caller's file
            // → use the local one.
            let target = unique_target_fqn_for("local_helper");
            let fqn = target.expect("local_helper should resolve to the local one");
            assert!(
                fqn.contains("src/lib.rs:local_helper:"),
                "expected caller-in-file rule to pick local lib.rs::local_helper, got {:?}",
                fqn
            );
        }

        #[test]
        fn w7_single_candidate_cross_file_resolves_to_ambig_compute() {
            // Rule 3: 1 candidate globally → use it.
            let target = unique_target_fqn_for("compute");
            let fqn = target.expect("compute should resolve");
            assert!(
                fqn.contains("ambig/mod.rs:compute"),
                "expected target to live in ambig/mod.rs, got {:?}",
                fqn
            );
        }

        #[test]
        fn w7_homonym_three_way_resolves_to_callers_file_local() {
            // Rule 4: the case the old FQN-lexicographic rule got
            // wrong (it picked `ambig::shared_name`).
            let target = unique_target_fqn_for("shared_name");
            let fqn = target.expect("shared_name should resolve to the local one");
            assert!(
                fqn.contains("src/lib.rs:shared_name:"),
                "expected caller-in-file rule to pick local lib.rs::shared_name, got {:?}",
                fqn
            );
        }

        #[test]
        fn w7_two_way_homonym_no_caller_file_honest_drop() {
            // Rule: caller is in src/lib.rs; callee name lives in
            // BOTH src/nested/mod.rs and src/ambig/mod.rs. Neither is
            // the caller's file, so the "same file" rule does not
            // apply. Both candidates share the crate root, so the
            // "same crate root" rule applies — but with 2 candidates
            // it is genuinely ambiguous, so per D33 the resolver
            // MUST drop the edge rather than picking one.
            let target = unique_target_fqn_for("two_way_ambig");
            assert!(
                target.is_none(),
                "expected two_way_ambig to be dropped (genuine ambiguity, no caller-file anchor), got {:?}",
                target
            );
        }

        #[test]
        fn w7_no_invented_edges_outside_crate_root() {
            // Sanity: caller_in_lib has exactly 4 outgoing edges
            // after F2.W7 — one per resolved call site
            // (two_way_ambig is dropped per D33).
            let names = outgoing_target_names_for_caller_in_lib();
            assert_eq!(
                names.len(),
                4,
                "expected exactly 4 outgoing edges from caller_in_lib (5 call sites minus the 1 ambiguous drop), got {:?}",
                names
            );
            for n in &names {
                assert!(
                    matches!(
                        n.as_str(),
                        "callee_in_nested" | "local_helper" | "compute" | "shared_name"
                    ),
                    "unexpected outgoing target: {}",
                    n
                );
            }
        }
    }

    /// PRF-ANA-07 — corpus with massive homonym collisions.
    ///
    /// `cross_file_scope_aware/` (F2.W7) covered the 1-3 homonym case.
    /// PRF-ANA-07 attacks the next tier: a project with **51 symbols
    /// sharing the short name `init`** (50 sibling files + 1 local).
    /// The visibility rule must still pick the local even when the
    /// global candidate count is large.
    mod prf_ana_07_massive_collision_tests {
        use super::*;
        use crate::domain::aggregates::call_graph::SymbolId;

        fn corpus_path() -> std::path::PathBuf {
            let manifest = std::env::var("CARGO_MANIFEST_DIR")
                .expect("CARGO_MANIFEST_DIR must be set during cargo test");
            let crate_root = std::path::PathBuf::from(manifest);
            let workspace_root = crate_root
                .ancestors()
                .nth(2)
                .expect("workspace root has at least 2 ancestors")
                .to_path_buf();
            workspace_root.join("crates/cognicode-core/testdata/massive_collision_corpus")
        }

        /// Build the project graph and return the FQN of every outgoing
        /// target whose name == `callee_leaf` from `caller_in_lib`. The
        /// set is sorted and deduped to make assertions order-stable.
        fn outgoing_targets_for_caller(callee_leaf: &str) -> Vec<String> {
            let service = AnalysisService::new();
            let path = corpus_path();
            service
                .build_project_graph(&path)
                .expect("build_project_graph should succeed on the fixture");
            let graph = service.get_project_graph();
            let caller_id = graph
                .symbols()
                .find(|s| s.name() == "caller_in_lib")
                .map(|s| SymbolId::new(s.fully_qualified_name()))
                .expect("caller_in_lib must exist in the fixture graph");
            let mut targets: Vec<String> = graph
                .dependencies(&caller_id)
                .filter_map(|(tid, _)| {
                    let sym = graph.get_symbol(tid)?;
                    if sym.name() == callee_leaf {
                        Some(sym.fully_qualified_name().to_string())
                    } else {
                        None
                    }
                })
                .collect();
            targets.sort();
            targets.dedup();
            targets
        }

        #[test]
        fn mass_collision_same_name_picks_local() {
            // Visibility rule under stress: 51 candidates globally,
            // exactly one local. The resolver must NOT pick any of the
            // 50 sibling modules; it must pick the local.
            //
            // If a future regression reintroduces "first inserted" or
            // "lex-FQN-min" as the tie-break, this test fails because
            // the chosen target's FQN will not contain "lib.rs".
            let targets = outgoing_targets_for_caller("init");
            assert_eq!(
                targets.len(),
                1,
                "expected exactly 1 outgoing 'init' target from caller_in_lib, got {:?}",
                targets
            );
            let fqn = &targets[0];
            assert!(
                fqn.contains("lib.rs:init:"),
                "expected the chosen init to live in lib.rs (visibility anchor), got {:?}",
                fqn
            );
            // Sanity: NONE of the targets is one of the sibling modules.
            for sib in &["d1::", "d7::", "d25::", "d50::"] {
                assert!(
                    !fqn.contains(sib),
                    "resolved to a sibling homonym ({}) instead of local: {:?}",
                    sib,
                    fqn
                );
            }
        }

        #[test]
        fn single_candidate_cross_file_resolves_to_unique_sibling() {
            // Control: when exactly one file declares `compute`, the
            // single-candidate rule picks it, even in a corpus with
            // 51 other symbols in the same crate. This exercises
            // index construction at scale — a regression in
            // `GlobalSymbolIndex::resolve` that mishandled the
            // 1-candidate path would surface here.
            let targets = outgoing_targets_for_caller("compute");
            assert_eq!(
                targets.len(),
                1,
                "expected exactly 1 outgoing 'compute' target from caller_in_lib, got {:?}",
                targets
            );
            let fqn = &targets[0];
            assert!(
                fqn.contains("sibling_unique_compute.rs:compute:"),
                "expected compute to live in sibling_unique_compute.rs, got {:?}",
                fqn
            );
        }

        #[test]
        fn index_size_matches_corpus() {
            // Sanity: with 50 sibling `init` + 1 local + the caller +
            // `sibling_unique_compute::compute`, the global symbol index
            // must hold at least 51 entries (51 `init`s) and total
            // count > 50. This pinea that index construction is not
            // de-duplicating aggressively (which would be wrong:
            // each `init` is a distinct SymbolId in a distinct file).
            //
            // FQN format is `"{file}:{name}:{line}"` (per
            // `SymbolFqn::from_legacy_side`), so the d1 sibling's
            // `init` is `d1.rs:init:0`, not `d1::init`.
            let service = AnalysisService::new();
            let path = corpus_path();
            service
                .build_project_graph(&path)
                .expect("build_project_graph should succeed on the fixture");
            let graph = service.get_project_graph();
            let init_targets: Vec<String> = graph
                .symbols()
                .filter(|s| s.name() == "init")
                .map(|s| s.fully_qualified_name().to_string())
                .collect();
            assert!(
                init_targets.len() >= 51,
                "expected >= 51 'init' symbols (1 local + 50 sibling), got {}: {:?}",
                init_targets.len(),
                init_targets
            );
            // The local `init` is present. Its FQN is `src/lib.rs:init:0`.
            assert!(
                init_targets.iter().any(|f| f.contains("lib.rs:init:")),
                "expected a local 'init' (lib.rs) in the symbol list, got {:?}",
                init_targets
            );
            // The sibling `init`s are present (spot check d1, d25, d50).
            for sib in &["d1.rs:init:", "d25.rs:init:", "d50.rs:init:"] {
                assert!(
                    init_targets.iter().any(|f| f.contains(sib)),
                    "expected sibling homonym {} to be present in symbol list, got {:?}",
                    sib,
                    init_targets
                );
            }
        }
    }

    /// F2.W8 — RED tests for silent errors in `build_project_graph`.
    ///
    /// The bug F2.W8 addresses: `AnalysisService::build_project_graph`
    /// (the path the real `cognicode-mcp` binary uses) silently drops
    /// files that fail to read, fail to initialize the parser, or fail
    /// during AST extraction. The only externally observable signal of
    /// the omission today is `GraphCoverageMetrics::coverage_percent`,
    /// which is a derived ratio and gives the user no list of which
    /// files were dropped or why.
    ///
    /// F2.W2 introduced `BuildReport` / `SkippedFile` / `SkipReason`
    /// for `PerFileStrategy::merge_with_report` — but that API lives
    /// in `infrastructure/graph/` and is NOT used by `analysis_service`.
    /// The corpus `crates/cognicode-core/testdata/silent_errors_corpus/` is created
    /// alongside this test so the failure modes are reproducible.
    mod w8_silent_errors_tests {
        use super::*;
        use crate::application::dto::GraphCoverageMetrics;

        fn corpus_path() -> std::path::PathBuf {
            let manifest = std::env::var("CARGO_MANIFEST_DIR")
                .expect("CARGO_MANIFEST_DIR must be set during cargo test");
            let crate_root = std::path::PathBuf::from(manifest);
            let workspace_root = crate_root
                .ancestors()
                .nth(2)
                .expect("workspace root has at least 2 ancestors")
                .to_path_buf();
            workspace_root.join("crates/cognicode-core/testdata/silent_errors_corpus")
        }

        fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
            std::fs::create_dir_all(dst)?;
            for entry in std::fs::read_dir(src)? {
                let entry = entry?;
                let from = entry.path();
                let to = dst.join(entry.file_name());
                let file_type = entry.file_type()?;
                if file_type.is_dir() {
                    copy_dir_recursive(&from, &to)?;
                } else if file_type.is_file() {
                    std::fs::copy(&from, &to)?;
                }
            }
            Ok(())
        }

        /// Build the corpus into a private temp directory, mutate
        /// permissions / contents so that one file becomes unreadable
        /// and another becomes UTF-8-invalid, then build the graph
        /// and return (coverage_metrics, parsed_symbol_names).
        fn build_graph_with_corruption(
            unreadable_filename: &str,
            invalid_utf8_filename: &str,
        ) -> (GraphCoverageMetrics, Vec<String>) {
            use std::os::unix::fs::PermissionsExt;

            let src_corpus = corpus_path();
            let tmp = tempfile::tempdir().expect("tempdir");
            let dst = tmp.path().join("corpus");
            copy_dir_recursive(&src_corpus, &dst).expect("copy fixture");

            let unreadable = dst.join("src").join(unreadable_filename);
            std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000))
                .expect("set_permissions 000");

            let invalid = dst.join("src").join(invalid_utf8_filename);
            std::fs::write(&invalid, [0xFFu8, 0xFE, 0xFD, 0xFC]).expect("write invalid bytes");

            let service = AnalysisService::new();
            service
                .build_project_graph(&dst)
                .expect("build_project_graph should return Ok even with skipped files");

            let coverage = service
                .get_coverage_metrics()
                .expect("coverage metrics should be populated after a successful build");
            let graph = service.get_project_graph();
            let mut names: Vec<String> = graph.symbols().map(|s| s.name().to_string()).collect();
            names.sort();
            names.dedup();
            (coverage, names)
        }

        #[test]
        fn w8_unreadable_file_is_silently_dropped() {
            let (coverage, names) = build_graph_with_corruption("unreadable.rs", "invalid_utf8.rs");
            assert!(
                coverage.parsed_files >= 1,
                "expected at least 1 file parsed (ok.rs), got {} (coverage={}%)",
                coverage.parsed_files,
                coverage.coverage_percent
            );
            // The corpus contains 3 .rs files. After corruption 2
            // should be dropped, leaving exactly 1 parsed (ok.rs).
            assert_eq!(
                coverage.parsed_files, 1,
                "expected exactly 1 file parsed after corruption, got {} (coverage={}%)",
                coverage.parsed_files, coverage.coverage_percent
            );
            assert!(
                names.contains(&"normal_function".to_string()),
                "expected ok.rs::normal_function in the graph"
            );
        }

        #[test]
        fn w8_invalid_utf8_file_is_silently_dropped() {
            let (coverage, _names) =
                build_graph_with_corruption("unreadable.rs", "invalid_utf8.rs");
            assert!(
                coverage.coverage_percent < 100.0,
                "expected coverage below 100% when 2 of 3 source files are corrupted, got {}",
                coverage.coverage_percent
            );
        }

        #[test]
        fn w8_build_report_enumerates_skipped_files() {
            // Today `AnalysisService` exposes no way to obtain the
            // list of skipped files + reasons. After F2.W8 it must.
            // This test pins the public surface. The RED is that
            // this won't compile until we add `get_last_build_report`.
            let service = AnalysisService::new();
            let dst = corpus_path();
            service
                .build_project_graph(&dst)
                .expect("build_project_graph should succeed on unmodified corpus");
            let report = service
                .get_last_build_report()
                .expect("get_last_build_report must return Some after a build");
            use crate::domain::graph_report::BuildStatus;
            match report.status {
                BuildStatus::Complete => {
                    // ok.rs is the only source file — every build
                    // should land on Complete.
                }
                BuildStatus::Partial { skipped, .. } => {
                    panic!(
                        "expected Complete status with 1 valid source file, got Partial with {} skipped",
                        skipped.len()
                    );
                }
            }
        }
    }

    /// F2.W9 — mtime preserved: a file whose BYTES change but whose
    /// mtime stays the same must NOT be served stale from file_cache.
    mod w9_mtime_tests {
        use super::*;

        fn corpus_path() -> std::path::PathBuf {
            let manifest = std::env::var("CARGO_MANIFEST_DIR")
                .expect("CARGO_MANIFEST_DIR must be set during cargo test");
            let crate_root = std::path::PathBuf::from(manifest);
            let workspace_root = crate_root
                .ancestors()
                .nth(2)
                .expect("workspace root has at least 2 ancestors")
                .to_path_buf();
            workspace_root.join("crates/cognicode-core/testdata/silent_errors_corpus")
        }

        fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
            std::fs::create_dir_all(dst)?;
            for entry in std::fs::read_dir(src)? {
                let entry = entry?;
                let from = entry.path();
                let to = dst.join(entry.file_name());
                let file_type = entry.file_type()?;
                if file_type.is_dir() {
                    copy_dir_recursive(&from, &to)?;
                } else if file_type.is_file() {
                    std::fs::copy(&from, &to)?;
                }
            }
            Ok(())
        }

        #[test]
        fn w9_content_change_with_preserved_mtime_invalidates_cache() {
            let src_corpus = corpus_path();
            let tmp = tempfile::tempdir().expect("tempdir");
            let dst = tmp.path().join("corpus");
            copy_dir_recursive(&src_corpus, &dst).expect("copy fixture");

            let target = dst.join("src").join("ok.rs");
            let original_mtime = std::fs::metadata(&target)
                .expect("stat ok.rs")
                .modified()
                .expect("mtime");

            let service = AnalysisService::new();

            // Build #1: parse the pristine corpus. normal_function
            // returns 42.
            service.build_project_graph(&dst).expect("first build");
            let graph1 = service.get_project_graph();
            assert!(
                graph1.symbols().any(|s| s.name() == "normal_function"),
                "build #1 must contain normal_function"
            );

            // Mutate bytes but RESTORE the original mtime. Many
            // editors and refactoring tools write this way.
            std::fs::write(&target, "pub fn renamed_function() -> i32 { 43 }\n")
                .expect("rewrite ok.rs");
            let f = std::fs::File::options()
                .write(true)
                .open(&target)
                .expect("open for mtime restore");
            f.set_modified(original_mtime).expect("set_modified");
            drop(f);

            // Sanity: mtime really is preserved.
            let restored_mtime = std::fs::metadata(&target)
                .expect("stat ok.rs after rewrite")
                .modified()
                .expect("mtime");
            assert_eq!(
                original_mtime, restored_mtime,
                "test setup must preserve mtime"
            );

            // Build #2: the cache must NOT serve the stale entry —
            // content changed, so renamed_function must appear.
            service.build_project_graph(&dst).expect("second build");
            let graph2 = service.get_project_graph();
            assert!(
                graph2.symbols().any(|s| s.name() == "renamed_function"),
                "build #2 must see renamed_function: content changed even \
                 though mtime was preserved; stale cache entry was served"
            );
            assert!(
                !graph2.symbols().any(|s| s.name() == "normal_function"),
                "build #2 must NOT contain normal_function (it was renamed)"
            );
        }
    }

    /// PRF audit H-01 (operator 2026-09-22) — cache invalidation by content,
    /// not only mtime + size. This test pins the requirement that
    /// file_cache must invalidate when **bytes change but BOTH mtime and
    /// size are preserved**. The existing F2.W9 test only covers the
    /// case where mtime is preserved; if the editor also rewrites the
    /// file at the same size (a common refactor pattern: rename a symbol
    /// in place), the cache will return stale symbols.
    ///
    /// RED today: cache key is `(mtime, size)` (line 705-706), so any
    /// edit at same mtime + same size returns the cached entry. The
    /// test below asserts that the cache does NOT serve stale symbols
    /// in that scenario; it will fail until the cache key incorporates
    /// a content-derived signal (e.g. SHA-256 of bytes) — but the choice
    /// of signal is the operator's decision (see RELEASE-CANDIDATE §3
    /// H-01 and PRF-ANA-03 in RECONCILIATION-MATRIX).
    mod h01_cache_content_hash_tests {
        use super::*;

        fn corpus_path() -> std::path::PathBuf {
            let manifest = std::env::var("CARGO_MANIFEST_DIR")
                .expect("CARGO_MANIFEST_DIR must be set during cargo test");
            let crate_root = std::path::PathBuf::from(manifest);
            let workspace_root = crate_root
                .ancestors()
                .nth(2)
                .expect("workspace root has at least 2 ancestors")
                .to_path_buf();
            workspace_root.join("crates/cognicode-core/testdata/silent_errors_corpus")
        }

        fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
            std::fs::create_dir_all(dst)?;
            for entry in std::fs::read_dir(src)? {
                let entry = entry?;
                let from = entry.path();
                let to = dst.join(entry.file_name());
                let file_type = entry.file_type()?;
                if file_type.is_dir() {
                    copy_dir_recursive(&from, &to)?;
                } else if file_type.is_file() {
                    std::fs::copy(&from, &to)?;
                }
            }
            Ok(())
        }

        #[test]
        fn h01_byte_change_with_same_mtime_and_same_size_must_invalidate_cache() {
            let src_corpus = corpus_path();
            let tmp = tempfile::tempdir().expect("tempdir");
            let dst = tmp.path().join("corpus");
            copy_dir_recursive(&src_corpus, &dst).expect("copy fixture");

            let target = dst.join("src").join("ok.rs");
            let original_mtime = std::fs::metadata(&target)
                .expect("stat ok.rs")
                .modified()
                .expect("mtime");
            let original_size = std::fs::metadata(&target).expect("stat ok.rs").len();

            let service = AnalysisService::new();

            // Build #1: pristine corpus. normal_function is the only
            // function in ok.rs.
            service.build_project_graph(&dst).expect("first build");
            let graph1 = service.get_project_graph();
            assert!(
                graph1.symbols().any(|s| s.name() == "normal_function"),
                "build #1 must contain normal_function"
            );
            assert!(
                !graph1.symbols().any(|s| s.name() == "renamedfunction"),
                "build #1 must NOT contain renamedfunction yet"
            );

            // Mutate bytes AND preserve BOTH mtime AND size. The new
            // function name `renamedfunction` has the same length (15
            // chars) as `normal_function`, and the indentation/spacing
            // is preserved byte-for-byte so the file size is identical.
            std::fs::write(
                &target,
                "// ok.rs — file that parses successfully.\npub fn renamedfunction() -> i32 {\n    42\n}\n",
            )
            .expect("rewrite ok.rs at same size");
            // Restore mtime so cache invalidation cannot rely on mtime
            // changing.
            let f = std::fs::File::options()
                .write(true)
                .open(&target)
                .expect("open for mtime restore");
            f.set_modified(original_mtime).expect("set_modified");
            drop(f);

            // Sanity: BOTH mtime AND size really are preserved.
            let restored = std::fs::metadata(&target)
                .expect("stat ok.rs after rewrite")
                .modified()
                .expect("mtime");
            let restored_size = std::fs::metadata(&target)
                .expect("stat ok.rs after rewrite")
                .len();
            assert_eq!(original_mtime, restored, "test setup must preserve mtime");
            assert_eq!(
                original_size, restored_size,
                "test setup must preserve size (got {} vs original {})",
                restored_size, original_size
            );

            // Build #2: the cache must NOT serve the stale entry.
            // Content changed (renamed_function vs normal_function)
            // even though mtime AND size are both preserved.
            service.build_project_graph(&dst).expect("second build");
            let graph2 = service.get_project_graph();
            assert!(
                graph2.symbols().any(|s| s.name() == "renamedfunction"),
                "build #2 must see renamedfunction: content changed even \
                 though mtime AND size were preserved; stale cache entry \
                 was served. H-01 requires invalidation by content."
            );
            assert!(
                !graph2.symbols().any(|s| s.name() == "normal_function"),
                "build #2 must NOT contain normal_function (it was renamed \
                 at the same size and same mtime)"
            );
        }
    }

    // ============================================================================
    // U15 — cobertura honesta en corpus mixto.
    //
    // MEDIDO 2026-10-19. Esta prueba fijaba la regla ORIGINAL de U15
    // (2026-09-23): todo archivo sin parser cuenta como hueco, asi que
    // un `.txt` o un `.cob` obligaban a `Partial`. K0/H1.1 (2026-10-18,
    // 25 dias posterior, y la decision vigente en ROADMAP §11) la
    // sustituyo por una distincion de tres ramas: un lenguaje fuente
    // conocido-sin-soporte es un hueco; un asset es una DECISION.
    //
    // La preocupacion de U15 —"no digas Complete mientras descartas cosas
    // en silencio"— sigue siendo valida y sigue fijada aqui. Lo que
    // cambia es que se responde con una exclusion con nombre en vez de
    // con un hueco inflado. MEDIDO antes del arreglo: un repo Rust
    // normal (Cargo.toml + README.md, cero fuentes sin soporte) salia
    // `Partial skipped=2` por dos assets, y como `mod.rs:1312` borra el
    // snapshot durable cuando el build no es Complete, ese repo nunca
    // persistia nada.
    //
    // MEDIDO: el sujeto del hueco era el `.kt`: Kotlin
    // estaba en el catálogo y no tenía gramática, así que era un hueco
    // honesto con nombre. Al aterrizar la gramática, el `.kt` pasó a ser
    // fuente, y el hueco —como categoría— se queda SIN SUJETO: los 31
    // lenguajes del catálogo tienen gramática.
    //
    // U15 no se borra: se le cambia el sujeto por uno REAL. Un `.kt` que
    // NO PARSEA es una fuente que el producto no puede leer, y eso si es
    // cobertura incompleta que hay que decir. Y la otra mitad —un asset
    // no es un hueco— sigue viva y sigue siendo la que más cuesta:
    // contarla degrada un repo entero a `Partial` sin motivo.
    //
    // Las dos mitades se miden en dos pruebas porque son dos afirmaciones
    // que se pueden caer por separado: una prueba que las junta solo dice
    // que ALGO falló.
    // ============================================================================

    /// Un corpus con dos assets y dos fuentes que el producto sabe leer.
    fn u15_readable_corpus(temp_path: &std::path::Path) {
        // 1 archivo soportado (Python)
        std::fs::write(temp_path.join("supported.py"), "def a():\n    pass\n").unwrap();
        // 1 fuente Kotlin que parsea: con K1 es fuente, no hueco.
        std::fs::write(temp_path.join("Main.kt"), "class Main { fun x() = 1 }\n").unwrap();
        // 2 assets: fuera del alcance por decision, no por carencia.
        std::fs::write(
            temp_path.join("unsupported.cob"),
            "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. HELLO.\n",
        )
        .unwrap();
        std::fs::write(
            temp_path.join("notes.txt"),
            "this file has no parser at all\n",
        )
        .unwrap();
    }

    /// Los nombres de fichero de los omitidos de un reporte.
    fn u15_skipped_names(report: &crate::domain::graph_report::BuildReport) -> Vec<String> {
        use crate::domain::graph_report::BuildStatus;
        match &report.status {
            BuildStatus::Complete => Vec::new(),
            BuildStatus::Partial { skipped, .. } => skipped
                .iter()
                .map(|s| {
                    std::path::Path::new(&s.path)
                        .file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .to_string()
                })
                .collect(),
        }
    }

    #[test]
    fn test_u15_an_asset_is_not_a_gap_and_a_readable_source_is_analysed() {
        // La mitad que más cuesta: un asset NO es un hueco. Contarlo
        // degrada el build a `Partial` sin motivo, y como `mod.rs:1312`
        // borra el snapshot durable cuando el build no es Complete, el
        // repo entero deja de persistir nada.
        //
        // Y la otra mitad, que es la que se ha movido: un `.kt` que
        // parsea es una fuente que se ANALIZA. No basta con que no
        // aparezca en `skipped`: tiene que estar EN EL GRAFO, porque
        // "no colgado" y "leído" son cosas distintas.
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path();
        u15_readable_corpus(temp_path);

        let service = AnalysisService::new();
        service.build_project_graph(temp_path).unwrap();

        let report = service
            .get_last_build_report()
            .expect("build_project_graph debe poblar last_build_report");
        let skipped = u15_skipped_names(&report);

        assert!(
            skipped.is_empty(),
            "U15: un asset no es un hueco, y un `.kt` que parsea es fuente. \
             Nada de este corpus es cobertura incompleta, asi que el build \
             no puede degradarse a Partial. Reported: {skipped:?}"
        );

        let graph = service.get_project_graph();
        assert!(
            graph.symbols().any(|s| s.name() == "Main"),
            "U15: el `.kt` no esta colgado, pero tampoco esta leido: \
             una fuente que se descarta sin decir nada es exactamente \
             lo que U15 prohibe"
        );
    }

    #[test]
    fn test_u15_a_source_that_cannot_be_read_is_reported() {
        // La mitad con sujeto real: un `.kt` que NO PARSEA. El build
        // es `Partial` y nombra el fichero con su razón. Antes de K1
        // este papel lo hacía un `.kt` por ser un lenguaje sin soporte;
        // ahora lo hace por no parsear, que es la misma verdad con un
        // sujeto que existe.
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path();
        u15_readable_corpus(temp_path);
        std::fs::write(
            temp_path.join("Broken.kt"),
            "class Broken {\n    fun oops( {\n}\n",
        )
        .unwrap();

        let service = AnalysisService::new();
        service.build_project_graph(temp_path).unwrap();

        let report = service
            .get_last_build_report()
            .expect("build_project_graph debe poblar last_build_report");
        let skipped = u15_skipped_names(&report);

        assert!(
            skipped.iter().any(|n| n == "Broken.kt"),
            "U15: la fuente que no se pudo leer tiene que aparecer en \
             skipped. Reported: {skipped:?}"
        );
        for asset in ["unsupported.cob", "notes.txt"] {
            assert!(
                !skipped.iter().any(|n| n == asset),
                "U15: `{asset}` es un asset, no una fuente. Contarlo infla el hueco \
                 y degrada el build a Partial sin motivo. Reported: {skipped:?}"
            );
        }
    }
}
// ============================================================================
// find_symbol_usages tests (R1.1-R1.4)
// ============================================================================

#[cfg(test)]
mod find_symbol_usages_tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn fixture_corpus() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cognicode-usages-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();

        fs::write(
            dir.join("src/lib.rs"),
            "fn alpha() -> i32 {\n    42\n}\n\nfn main() {\n    let x = alpha();\n    let y = alpha();\n    println!(\"{} {}\", x, y);\n}\n",
        )
        .unwrap();
        fs::write(dir.join("target/distractor.rs"), "fn alpha() {}").unwrap();

        dir
    }

    fn cleanup(dir: &PathBuf) {
        let _ = fs::remove_dir_all(dir);
    }

    // R1.1: include_declaration=true returns >= 3 occurrences,
    // exactly one flagged is_definition.
    #[test]
    fn r1_1_include_declaration_true_one_definition() {
        let dir = fixture_corpus();
        let service = AnalysisService::new();
        let usages = service
            .find_symbol_usages(UsageSearchParams {
                project_dir: dir.clone(),
                symbol_name: "alpha".to_string(),
                include_declaration: true,
                context_lines: None,
                first_only_definition: true,
                budget: crate::application::analysis_basis::Budget::default(),
            })
            .unwrap();
        cleanup(&dir);

        assert!(
            usages.len() >= 3,
            "expected >= 3 usages, got {}",
            usages.len()
        );
        let defs = usages.iter().filter(|u| u.is_definition).count();
        assert_eq!(defs, 1, "expected exactly one definition, got {}", defs);
    }

    // R1.2: include_declaration=false excludes definition occurrences.
    #[test]
    fn r1_2_exclude_declaration_omits_definition() {
        let dir = fixture_corpus();
        let service = AnalysisService::new();
        let usages = service
            .find_symbol_usages(UsageSearchParams {
                project_dir: dir.clone(),
                symbol_name: "alpha".to_string(),
                include_declaration: false,
                context_lines: None,
                first_only_definition: true,
                budget: crate::application::analysis_basis::Budget::default(),
            })
            .unwrap();
        cleanup(&dir);

        assert!(
            usages.iter().all(|u| !u.is_definition),
            "no definition should be present"
        );
        assert_eq!(usages.len(), 2, "only the two call sites remain");
    }

    // R1.3: files under target/, .git/, node_modules/ are never reported.
    #[test]
    fn r1_3_skip_dirs_never_reported() {
        let dir = fixture_corpus();
        let service = AnalysisService::new();
        let usages = service
            .find_symbol_usages(UsageSearchParams {
                project_dir: dir.clone(),
                symbol_name: "alpha".to_string(),
                include_declaration: true,
                context_lines: None,
                first_only_definition: true,
                budget: crate::application::analysis_basis::Budget::default(),
            })
            .unwrap();
        cleanup(&dir);

        assert!(
            usages.iter().all(|u| !u.file.contains("target/")),
            "no usage may come from target/"
        );
        assert!(
            usages.iter().all(|u| u.file.ends_with("src/lib.rs")),
            "only src/lib.rs may be reported"
        );
    }

    // R1.4: context_lines=Some(n) populates context; None leaves it absent.
    #[test]
    fn r1_4_context_lines_populated_or_absent() {
        let dir = fixture_corpus();
        let service = AnalysisService::new();

        let with_ctx = service
            .find_symbol_usages(UsageSearchParams {
                project_dir: dir.clone(),
                symbol_name: "alpha".to_string(),
                include_declaration: true,
                context_lines: Some(1),
                first_only_definition: true,
                budget: crate::application::analysis_basis::Budget::default(),
            })
            .unwrap();
        let without_ctx = service
            .find_symbol_usages(UsageSearchParams {
                project_dir: dir.clone(),
                symbol_name: "alpha".to_string(),
                include_declaration: true,
                context_lines: None,
                first_only_definition: true,
                budget: crate::application::analysis_basis::Budget::default(),
            })
            .unwrap();
        cleanup(&dir);

        assert!(with_ctx.iter().all(|u| u.context_lines.is_some()));
        let def = with_ctx.iter().find(|u| u.is_definition).unwrap();
        // Definition line: "fn alpha() -> i32 {" ; before is empty (line 0),
        // after holds line 2.
        assert_eq!(
            def.context_lines.as_ref().unwrap().current,
            "fn alpha() -> i32 {"
        );
        assert_eq!(def.context_lines.as_ref().unwrap().after, vec!["    42"]);
        assert!(without_ctx.iter().all(|u| u.context_lines.is_none()));
    }
}
