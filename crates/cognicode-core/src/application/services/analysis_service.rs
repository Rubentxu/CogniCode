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
use crate::application::services::file_facts_cache::FileFactsCache;
use crate::application::services::usage_search::{FileOccurrences, Occurrence};
use crate::application::single_flight::SingleFlight;
use crate::domain::aggregates::CallGraph;
use crate::domain::aggregates::call_graph::SymbolId;
use crate::domain::services::{ComplexityCalculator, CycleDetector, attach_relations};
use crate::domain::traits::{DependencyRepository, ParseError};
use crate::domain::value_objects::{Language, RejectedRelation};
use crate::infrastructure::graph::per_file_graph::GlobalSymbolIndex;
use crate::infrastructure::graph::semantic_layer::compute_content_hash;
use crate::infrastructure::graph::semantic_layer::read_file_facts;
use crate::infrastructure::graph::{GraphCache, LightweightIndex, PetGraphStore, SymbolLocation};
use crate::infrastructure::parser::TreeSitterParser;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::{info, warn};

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
    /// The type is the infrastructure's, and it is named here on purpose:
    /// this is the one place in the application that looks at the tree,
    /// and the report types live there until the architecture programme
    /// moves them behind a port.
    pub holes: Vec<crate::infrastructure::graph::per_file_graph::SkippedFile>,
}

impl TreeState {
    /// The tree as a walk that already happened found it.
    ///
    /// The goals that read the tree walk it once and need two things from
    /// it: the files the walk found and the holes it declared. This is
    /// that walk, already paid — the reader of the tree and the reader of
    /// its freshness are the same walk, and a second one would be paying
    /// twice for the same tree.
    pub fn of(inventory: &crate::infrastructure::graph::source_files::SourceInventory) -> Self {
        Self {
            files: inventory
                .source_files()
                .filter_map(|file| {
                    Some(TreeFile {
                        path: file.path.clone(),
                        language: file.language?,
                        mtime_millis: file.mtime_millis,
                    })
                })
                .collect(),
            holes: inventory.coverage_holes(),
        }
    }
}

/// How a build obtains the repository that holds the relations.
///
/// The repository is created per build and not shared between builds: a
/// build owns the relations it publishes, and a repository shared across
/// builds would let two builds write into the same graph.
pub type RepositoryFactory = Arc<dyn Fn() -> Box<dyn DependencyRepository> + Send + Sync>;

/// The repository a build uses when nobody injects another one.
fn default_repository_factory() -> RepositoryFactory {
    Arc::new(|| Box::new(PetGraphStore::new()) as Box<dyn DependencyRepository>)
}

/// How a build turns the source of one file into the facts it declares:
/// the language, the source and the path the file is published under.
///
/// The reader is the one place a source becomes facts. It is a seam so that
/// a caller can observe how many times a file is interpreted; what a build
/// publishes is decided by the facts, not by who read them.
pub type FactsReader =
    Arc<dyn Fn(Language, &str, &str) -> Result<FileFacts, ParseError> + Send + Sync>;

/// The reader a build uses when nobody injects another one.
fn default_facts_reader() -> FactsReader {
    Arc::new(read_file_facts)
}

/// La respuesta de una consulta al índice de símbolos, con la base
/// temporal que la produce (TASK-221: una respuesta de análisis
/// identifica su cobertura y base temporal). `graph_revision` es la
/// revisión del grafo que alimentó el índice — 0 cuando el servicio no
/// tiene cabeza todavía — y `directory` el directorio canónico que
/// acota lo que esta respuesta puede ver.
#[derive(Debug, Clone)]
pub struct SymbolIndexAnswer {
    pub locations: Vec<crate::infrastructure::graph::SymbolLocation>,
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
            std::sync::Arc<LightweightIndex>,
        >,
    >,
    /// What each file declared the last time it was read, by path, under
    /// the identity of the bytes it was read from (see `FileFactsCache`).
    file_cache: FileFactsCache,
    /// Coverage metrics from the last graph build
    coverage_metrics: Mutex<Option<GraphCoverageMetrics>>,
    /// F2.W8: skipped-file report from the last graph build. None
    /// until the first successful `build_project_graph` /
    /// `build_project_graph_filtered` / `build_graph_per_file` /
    /// `build_graph_with_strategy` call.
    last_build_report: Mutex<Option<crate::infrastructure::graph::per_file_graph::BuildReport>>,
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
    /// What the service remembers between builds: what the last one
    /// proved, and how much of it this one kept.
    ///
    /// The handle is clonable because the asynchronous route builds the
    /// graph in a task that cannot borrow `self`: the route that publishes
    /// the number has to be the route that did the work.
    reuse: ReuseState,
    /// How a build obtains the repository that holds the relations.
    ///
    /// The product's own repository never refuses a relation, so a
    /// refusal could not be observed at all without this seam. The seam
    /// changes where the repository comes from and nothing else: what a
    /// build publishes is decided by the rules, not by the factory.
    repository_factory: RepositoryFactory,
    /// How a file becomes facts. Shared by every route that reads a file.
    facts_reader: FactsReader,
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
    /// The graph builds in progress, by tree: concurrent callers share one.
    graph_builds: SingleFlight<PathBuf, LoadedGraph, AppError>,
}

/// What the service remembers between builds about what the last one proved.
///
/// The ledger describes the last build this service did, and it is replaced
/// wholesale by each build. A build that covers a different set of files
/// keeps nothing — the ledger's answers describe a project this one is not.
#[derive(Clone, Default)]
struct ReuseState {
    /// What the last build proved.
    ledger: Arc<Mutex<crate::infrastructure::graph::reuse::ReuseLedger>>,
    /// How much of the previous graph the last build kept. None until the
    /// first successful build on this service instance.
    metrics: Arc<Mutex<Option<GraphReuse>>>,
}

impl ReuseState {
    /// Resolves the relationships of a build, keeping what the last build
    /// proved, and publishes how much was kept.
    ///
    /// The three graph routes share this one method on purpose. A route that
    /// resolved on its own would publish its own number for the same tree,
    /// and `h24_the_routes_say_the_same` already exists to catch exactly
    /// that: three routes that answer differently about the same project
    /// are three graphs.
    ///
    /// The pending references are looked up again in every build: their
    /// candidates are the declarations of the caller's own module, and that
    /// is not the set the ledger keeps answers about. They are counted as
    /// work done, because they are.
    fn resolve(
        &self,
        calls: &[crate::domain::value_objects::CallSite],
        index: &GlobalSymbolIndex,
        declared_files: Vec<crate::infrastructure::graph::reuse::DeclaredFile>,
        pending_lookups: usize,
    ) -> crate::infrastructure::graph::reuse::Resolution {
        let mut ledger = self.ledger.lock().unwrap();
        let changes = ledger.changes(&declared_files);
        let mut resolution =
            crate::infrastructure::graph::reuse::resolve(calls, index, &ledger, &changes);
        resolution.resolved += pending_lookups;
        ledger.remember(declared_files, &mut resolution);
        *self.metrics.lock().unwrap() = Some(GraphReuse {
            relationships_resolved: resolution.resolved,
            relationships_reused: resolution.reused,
        });
        resolution
    }
}

impl AnalysisService {
    /// Creates a new AnalysisService
    pub fn new() -> Self {
        Self {
            complexity_calculator: ComplexityCalculator::new(),
            cycle_detector: CycleDetector::new(),
            graph_cache: Arc::new(GraphCache::new()),
            symbol_index: Mutex::new(std::collections::HashMap::new()),
            file_cache: FileFactsCache::default(),
            coverage_metrics: Mutex::new(None),
            last_build_report: Mutex::new(None),
            build_timings: Mutex::new(None),
            last_measure: Default::default(),
            reparse_costs: Mutex::new(Default::default()),
            reuse: ReuseState::default(),
            repository_factory: default_repository_factory(),
            facts_reader: default_facts_reader(),
            freshness_oracle: std::sync::OnceLock::new(),
            graph_builds: SingleFlight::new(),
        }
    }

    /// Creates a new AnalysisService with a shared GraphCache
    ///
    /// This allows multiple services (e.g., WorkspaceSession and HandlerContext)
    /// to share the same graph cache, preventing duplicate builds.
    pub fn with_graph_cache(cache: Arc<dyn SharedGraph>) -> Self {
        // The fields are listed once, in `new`. A second copy of the
        // list is a second place where a new field can be forgotten,
        // and a service that forgets a field is a service that
        // publishes a different answer depending on how it was built.
        let mut service = Self::new();
        service.graph_cache = cache;
        service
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

    /// Replaces the factory that creates the repository of a build.
    ///
    /// The product's own repository accepts every relation, so the
    /// refusal path is unreachable without this seam. Injecting a
    /// repository that refuses is how a caller observes what the
    /// product does with a relation the store did not confirm.
    pub fn with_repository_factory<F>(mut self, factory: F) -> Self
    where
        F: Fn() -> Box<dyn DependencyRepository> + Send + Sync + 'static,
    {
        self.repository_factory = Arc::new(factory);
        self
    }

    /// Replaces the reader that turns a file into its facts.
    ///
    /// Every route reads a file through it, so injecting a reader that
    /// counts is how a caller observes how many times a file was
    /// interpreted.
    pub fn with_facts_reader<F>(mut self, reader: F) -> Self
    where
        F: Fn(Language, &str, &str) -> Result<FileFacts, ParseError> + Send + Sync + 'static,
    {
        self.facts_reader = Arc::new(reader);
        self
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
    pub fn real_files(project_dir: &Path) -> impl Iterator<Item = PathBuf> {
        crate::infrastructure::graph::source_files::real_files(project_dir)
    }

    /// The tree as it is right now.
    ///
    /// The application layer does not walk the tree: the service is the
    /// window to the infrastructure that does. What comes back is what the
    /// application needs —the files, and the holes— and nothing else.
    pub fn tree_state(&self, project_dir: &Path) -> TreeState {
        let inventory = crate::infrastructure::graph::source_files::inventory(project_dir);
        TreeState::of(&inventory)
    }

    /// Where an identifier occurs in one file of the tree, with the source
    /// it was read from, or the hole the file leaves when it cannot say.
    ///
    /// The file is opened and parsed here, where the application reaches the
    /// infrastructure; what goes back is data. A file that cannot be opened
    /// or parsed is not a file without occurrences: the cause travels with
    /// it, in the same shape the walk uses for the holes it declares.
    pub(crate) fn identifier_in_file(
        &self,
        path: &Path,
        language: Language,
        identifier: &str,
    ) -> Result<FileOccurrences, crate::infrastructure::graph::per_file_graph::SkippedFile> {
        use crate::infrastructure::graph::per_file_graph::{SkipReason, SkippedFile};

        let source = std::fs::read_to_string(path).map_err(|error| {
            crate::infrastructure::graph::source_files::unreadable(path, &error)
        })?;
        // The parser comes before the filter, on purpose: a language
        // whose grammar cannot be loaded leaves the hole it has always
        // left — the filter skips the parse, not the parser. The parser
        // itself comes from the thread's cache, because a search that
        // builds one parser per file pays for the tree, not for the
        // question.
        let parser = TreeSitterParser::with_cache(language).map_err(|error| SkippedFile {
            path: path.to_string_lossy().into_owned(),
            reason: SkipReason::Parse(error.to_string()),
        })?;
        // A file that does not name the identifier cannot hold an
        // occurrence of it: the parser compares the text of an
        // identifier node with the name, and that text is a slice of the
        // source. So the file is read (the search has to read it to
        // know) and not parsed — and the parse is the expensive half of
        // a search, because a tree has far more files that do not name
        // the symbol than files that do.
        if !source.contains(identifier) {
            return Ok(FileOccurrences {
                source,
                occurrences: Vec::new(),
            });
        }
        let found = parser
            .find_all_occurrences_of_identifier(&source, identifier)
            .map_err(|error| SkippedFile {
                path: path.to_string_lossy().into_owned(),
                reason: SkipReason::Parse(error.to_string()),
            })?;
        let occurrences = found
            .into_iter()
            .map(|occurrence| Occurrence {
                line: occurrence.line,
                column: occurrence.column,
                context: occurrence.context,
                is_declaration: occurrence.is_declaration,
            })
            .collect();
        Ok(FileOccurrences {
            source,
            occurrences,
        })
    }

    /// Whether the last build covered the whole tree.
    ///
    /// A build with holes is not a build that can be persisted: a snapshot
    /// of it would be served later as if it were complete.
    pub fn last_build_was_complete(&self) -> bool {
        matches!(
            self.last_build_report
                .lock()
                .unwrap()
                .as_ref()
                .map(|report| &report.status),
            Some(crate::infrastructure::graph::per_file_graph::BuildStatus::Complete)
        )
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
            locations: index.find_symbol(symbol_name).to_vec(),
            graph_revision: revision.map(|c| c.0).unwrap_or(0),
            directory: dir,
        }
    }

    /// The shared index for a directory at the current graph revision:
    /// the same `Arc` every query on that directory uses until the head
    /// changes. A revision that is not the current one is not the index
    /// — the stale entries are dropped — and a miss builds the index
    /// from the graph head, filtered by the canonical directory.
    pub fn shared_symbol_index(&self, directory: &Path) -> std::sync::Arc<LightweightIndex> {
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
        let mut index = LightweightIndex::new();
        for symbol in graph.symbols() {
            let file = symbol.location().file();
            if !Path::new(file).starts_with(&dir) {
                continue;
            }
            let location = SymbolLocation::of(symbol.name(), symbol.location(), *symbol.kind());
            index.insert(location);
        }
        let arc = std::sync::Arc::new(index);
        guard.insert((dir, revision), arc.clone());
        arc
    }

    fn ensure_symbol_index_for(&self, directory: &Path) -> std::sync::Arc<LightweightIndex> {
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
        self.file_cache.invalidate(paths);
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
        let unreadable = |cause: &dyn std::fmt::Display| {
            AppError::AnalysisError(format!("{}: {cause}", path.display()))
        };
        // Measured before it is read: an identity older than the bytes can
        // only make the build read the file again, never trust stale facts.
        let measured = crate::infrastructure::graph::source_files::measured(path)
            .map_err(|e| unreadable(&e))?;
        let language = measured
            .language
            .ok_or_else(|| unreadable(&"not a source file"))?;
        let source = std::fs::read_to_string(path).map_err(|e| unreadable(&e))?;
        let content_hash = compute_content_hash(&source);
        let key = path.to_string_lossy().into_owned();
        let facts = (self.facts_reader)(language, &source, &key).map_err(|e| unreadable(&e))?;
        Ok(self.file_cache.seed(
            key,
            measured.mtime_secs(),
            measured.size,
            content_hash,
            facts,
        ))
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
        info!("Building project graph for directory: {:?}", project_dir);

        // The whole project is the filtered route over the root as its only
        // included directory: one pipeline decides what a source is, what a
        // hole is and what the graph holds. What this entry point adds is
        // the state the service keeps for later queries.
        let report = self.build_project_graph_filtered(project_dir, &[project_dir])?;
        *self.last_build_report.lock().unwrap() = Some(report.clone());
        self.graph_cache.replace(report.graph.clone());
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

    /// Lightweight strategy: builds a symbol-only index (no call edges) using
    /// `LightweightIndex::build_index`, then converts the index entries into a
    /// minimal `CallGraph` (symbols only, 0 edges) and stores it in `graph_cache`.
    ///
    /// Significantly faster than the full strategy for large codebases when only
    /// symbol lookup is required (e.g. `query_symbol_index`).
    fn build_graph_lightweight(&self, project_dir: &Path) -> AppResult<()> {
        use crate::domain::aggregates::Symbol;
        use crate::domain::aggregates::call_graph::SymbolId;
        use crate::domain::value_objects::Location;
        use crate::infrastructure::graph::LightweightIndex;

        let mut index = LightweightIndex::new();
        index
            .build_index(project_dir)
            .map_err(|e| AppError::AnalysisError(e.to_string()))?;

        // Convert index entries to a minimal CallGraph (symbols, no call edges)
        let mut store = (self.repository_factory)();
        for (name, locations) in index.entries() {
            for loc in locations {
                let sym_kind = loc.symbol_kind;
                let location = Location::new(loc.file.clone(), loc.line, loc.column);
                let symbol = Symbol::new(name.clone(), sym_kind, location);
                let id = SymbolId::new(symbol.fully_qualified_name());
                store
                    .add_symbol(&id, &symbol)
                    .map_err(|e| AppError::AnalysisError(e.to_string()))?;
            }
        }
        let graph = store.get_call_graph();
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
    /// Useful when incremental, file-level invalidation is important.
    ///
    /// H1.3 (delivery-first-radical, package integration): this is now
    /// a thin shim over `build_graph_per_file_with_report`. The
    /// typed method is the single source of truth; the legacy method
    /// keeps the `AppResult<()>` signature for callers that do not
    /// need the report. `get_last_build_report()` is updated either
    /// way.
    pub fn build_graph_per_file(&self, project_dir: &Path) -> AppResult<()> {
        self.build_graph_per_file_with_report(project_dir)
            .map(|_| ())
    }

    /// Per-file strategy with the H1.1 typed report. Takes its files from
    /// the `SourceInventory` — the same set `build_project_graph` reads,
    /// with the security blocklist and the perf skips applied once —,
    /// feeds the `Analyze` set to `PerFileGraphCache::merge_with_report`,
    /// and records the K0 honest gap (`.kt`/`.kts`) as
    /// `SkipReason::UnsupportedExtension` so the consumer can see the
    /// K0 bridge instead of a silent discard.
    ///
    /// The returned `BuildReport` is also stored in `last_build_report`
    /// and `graph_cache` is updated with the merged graph. The legacy
    /// `build_graph_per_file` is a shim over this.
    pub fn build_graph_per_file_with_report(
        &self,
        project_dir: &Path,
    ) -> AppResult<crate::infrastructure::graph::per_file_graph::BuildReport> {
        use crate::infrastructure::graph::PerFileGraphCache;
        use crate::infrastructure::graph::per_file_graph::{
            BuildReport as PfgBuildReport, BuildStatus as PfgBuildStatus,
            SkippedFile as PfgSkippedFile,
        };

        let cache = PerFileGraphCache::with_project_dir(project_dir.to_string_lossy().into_owned());

        // The files are the inventory's, the same ones `build_project_graph`
        // is built from: two routes of one product that read different sets
        // of files answer the same question differently and neither says so.
        let inventory = crate::infrastructure::graph::source_files::inventory(project_dir);
        let file_paths: Vec<std::path::PathBuf> = inventory
            .source_files()
            .map(|file| file.path.clone())
            .collect();
        // The holes of the tree are the inventory's, and the inventory is
        // the one that decides which of them there are: a source in a
        // language we know about but have not yet wired (Kotlin), what the
        // walk declined and did not cover anyway, and what it could not do
        // (a directory it could not read). Dropping them would return
        // `Complete`, the same lie the walk was fixed to stop telling.
        //
        // The list is asked of its owner instead of composed here: a route
        // that composes the holes on its own is a second answer waiting to
        // drift apart from the first.
        let tree_holes: Vec<PfgSkippedFile> = inventory.coverage_holes();

        let file_path_refs: Vec<&Path> = file_paths.iter().map(|p| p.as_path()).collect();
        let cache_report = cache.merge_with_report(&file_path_refs);

        // Merge the per-file cache's own report (.rs parse/read
        // failures) with our K0 honest-gap skips. The envelope
        // collapses to Complete only when EVERY list is empty.
        let (graph, mut all_skipped, all_pending, all_rejected) = match cache_report.status {
            PfgBuildStatus::Complete => (cache_report.graph, Vec::new(), Vec::new(), Vec::new()),
            PfgBuildStatus::Partial {
                skipped,
                pending,
                rejected,
            } => (cache_report.graph, skipped, pending, rejected),
        };
        all_skipped.extend(tree_holes);
        // `GraphCoverageMetrics` is the numeric projection of the same
        // coverage fact carried by `BuildStatus`. The per-file route has no
        // separate cache lifetime here, so every non-skipped analyzed file is
        // parsed in this build; skipped analyzed files are not covered.
        let total_source_files = file_paths.len();
        let covered_files = file_paths
            .iter()
            .filter(|path| {
                !all_skipped
                    .iter()
                    .any(|skipped| skipped.path == path.to_string_lossy())
            })
            .count();
        let unresolved_edges = all_pending.len();
        *self.coverage_metrics.lock().unwrap() = Some(GraphCoverageMetrics::new(
            total_source_files,
            covered_files,
            0,
            unresolved_edges,
        ));

        let final_status =
            if all_skipped.is_empty() && all_pending.is_empty() && all_rejected.is_empty() {
                PfgBuildStatus::Complete
            } else {
                PfgBuildStatus::Partial {
                    skipped: all_skipped,
                    pending: all_pending,
                    rejected: all_rejected,
                }
            };
        let final_report = PfgBuildReport {
            graph,
            status: final_status,
        };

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
    ) -> AppResult<crate::infrastructure::graph::per_file_graph::BuildReport> {
        use rayon::prelude::*;

        // A root that does not exist is not a project with zero files: it
        // is a project that was never there. Without this, the walk yields
        // nothing, the graph comes out empty and the route answers `Ok`
        // with a `Complete` status — a claim of completeness about a
        // tree nobody walked. The whole-project route says so, and two
        // routes answering the same question differently is the defect
        // this file exists to prevent.
        if !project_dir.exists() {
            return Err(AppError::InvalidParameter(format!(
                "Directory does not exist: {}",
                project_dir.display()
            )));
        }

        let build_started = std::time::Instant::now();
        let mut store = (self.repository_factory)();
        // The resolver keeps the multiconset of the homonyms and only
        // resolves when a rule demonstrates it, so a call is never
        // wired against whichever homonym the traversal happened to
        // reach first.
        let mut global_index = GlobalSymbolIndex::new();

        // Coverage tracking
        let mut parsed_files: usize = 0;
        let mut cached_files: usize = 0;
        let mut unresolved_edges: usize = 0;

        // The files are decided by the inventory the whole-project route
        // uses, so the two routes agree on what a source is, on what is
        // a gap and on what is a legitimate exclusion. The inventory
        // also keeps what the walk declined and what it could not do:
        // both are holes in the coverage, and both travel with the
        // report.
        let inventory = crate::infrastructure::graph::source_files::inventory(project_dir);
        let included = |path: &Path| include_dirs.iter().any(|dir| path.starts_with(dir));

        let mut skipped: Vec<crate::infrastructure::graph::per_file_graph::SkippedFile> =
            Vec::new();
        for entry in inventory.coverage_holes() {
            if included(Path::new(&entry.path)) {
                skipped.push(entry);
            }
        }

        // What the walk saw and what the route keeps: the two are
        // different numbers, and the log has to say which is which.
        let seen_files = inventory.files.len();
        let files_with_lang = inventory
            .files
            .iter()
            .filter(|file| file.language.is_some())
            .count();

        let files: Vec<_> = inventory
            .files
            .into_iter()
            .filter(|file| included(&file.path))
            .filter(|file| file.language.is_some())
            .map(|file| {
                let file_path = file.path.to_string_lossy().into_owned();
                let mtime = file.mtime_secs();
                let size = file.size;
                (file.path, file.language, file_path, mtime, size)
            })
            .collect();

        let total_files = files.len();

        info!(
            "build_project_graph_filtered: stage=walk — {} files seen, {} included",
            seen_files, total_files
        );
        if files_with_lang == 0 && seen_files > 0 {
            warn!(
                "build_project_graph_filtered: stage=walk — {} total files but 0 recognized languages. \
                 Check that source files have supported extensions (.rs, .py, .go, .java, .ts, .js, etc.)",
                seen_files
            );
        }

        let walk_done = std::time::Instant::now();

        // The skips are collected from the parallel pass, so they live
        // behind a lock.
        let skipped: std::sync::Arc<
            std::sync::Mutex<Vec<crate::infrastructure::graph::per_file_graph::SkippedFile>>,
        > = std::sync::Arc::new(std::sync::Mutex::new(skipped));

        let results: Vec<_> = files
            .into_par_iter()
            .filter_map(|(path, language, file_path, mtime, size)| {
                let language = language.unwrap();
                let path_for_skip = file_path.clone();
                let skipped = skipped.clone();

                {
                    // A file that cannot be read is a hole in the
                    // coverage, and it is named in the report. It is
                    // never counted as if it had been read.
                    let source = match std::fs::read_to_string(&path) {
                        Ok(s) => s,
                        Err(e) => {
                            skipped.lock().unwrap().push(
                                crate::infrastructure::graph::per_file_graph::SkippedFile {
                                    path: path_for_skip.clone(),
                                    reason: crate::infrastructure::graph::per_file_graph::classify_io_error(&e),
                                },
                            );
                            return None;
                        }
                    };
                    let content_hash = compute_content_hash(&source);

                    if let Some(remembered) =
                        self.file_cache
                            .lookup(&file_path, mtime, size, content_hash)
                    {
                        return Some((
                            file_path,
                            mtime,
                            size,
                            content_hash,
                            remembered.facts,
                            // Read ahead of this build and not yet counted by
                            // any: this build interprets it, as far as the
                            // coverage is concerned.
                            remembered.unfolded,
                        ));
                    }

                    // A file whose reader fails is excluded from parsed
                    // coverage and reported, never silently counted as
                    // parsed with empty results.
                    let facts = match (self.facts_reader)(language, &source, &file_path) {
                        Ok(facts) => facts,
                        Err(e) => {
                            skipped.lock().unwrap().push(
                                crate::infrastructure::graph::per_file_graph::SkippedFile {
                                    path: file_path.clone(),
                                    reason: crate::infrastructure::graph::per_file_graph::classify_parse_error(&e),
                                },
                            );
                            return None;
                        }
                    };

                    Some((
                        file_path,
                        mtime,
                        size,
                        content_hash,
                        Arc::new(facts),
                        true, // from_cache = false (parsed)
                    ))
                }
            })
            .collect();

        // The order in which the files are folded is the order in which
        // the index receives their symbols, and the index reports the
        // candidates of a repeated name in the order it received them. A
        // directory listing is the machine's order, not the project's,
        // so the files are folded in path order: what the graph reports
        // must not depend on where the tree happens to live.
        let mut results = results;
        results.sort_by(|a, b| a.0.cmp(&b.0));

        // Stage: parse — what the pass read, and what it took from the
        // cache of files. The log says both, because a build that reads
        // nothing and a build that reuses everything look the same from
        // the outside.
        let files_cached = results
            .iter()
            .filter(|(_, _, _, _, _, was_parsed)| !was_parsed)
            .count();
        let files_parsed = results.len() - files_cached;
        let total_symbols_extracted: usize = results
            .iter()
            .map(|(_, _, _, _, facts, _)| facts.symbols.len())
            .sum();
        let total_relationships_found: usize = results
            .iter()
            .map(|(_, _, _, _, facts, _)| facts.identified.len() + facts.calls.len())
            .sum();

        info!(
            "build_project_graph_filtered: stage=parse — {} files ({} parsed, {} cached), {} symbols, {} relationships",
            results.len(),
            files_parsed,
            files_cached,
            total_symbols_extracted,
            total_relationships_found
        );

        if files_parsed == 0 && files_cached == 0 && files_with_lang > 0 {
            warn!(
                "build_project_graph_filtered: stage=parse — {} language files found but 0 parsed or cached. \
                 Possible tree-sitter parsing failure.",
                files_with_lang
            );
        }

        let parse_done = std::time::Instant::now();

        let mut all_calls: Vec<crate::domain::value_objects::CallSite> = Vec::new();
        // What each file declares, for the ledger that decides what the
        // next build can keep.
        let mut declared_files: Vec<crate::infrastructure::graph::reuse::DeclaredFile> = Vec::new();
        let mut identified_relations: Vec<crate::application::ingest::types::FileRelation> =
            Vec::new();
        // The references the files state and nobody declared. They are
        // not relations yet: the project may still be able to tie them
        // to a declaration in another file.
        let mut pending_references: Vec<crate::domain::value_objects::PendingReference> =
            Vec::new();

        for (file_path, mtime, size, content_hash, facts, was_parsed) in results {
            if was_parsed {
                parsed_files += 1;
            } else {
                cached_files += 1;
            }
            // What this file declares, and the identity of each
            // declaration: the ledger decides by that identity what a
            // change can have altered.
            declared_files.push(crate::infrastructure::graph::reuse::DeclaredFile::of(
                file_path.clone(),
                content_hash,
                &facts.symbols,
            ));
            if was_parsed {
                self.file_cache.remember(
                    file_path.clone(),
                    mtime,
                    size,
                    content_hash,
                    facts.clone(),
                );
            }

            for symbol in &facts.symbols {
                let symbol_id = SymbolId::new(symbol.fully_qualified_name());
                store
                    .add_symbol(&symbol_id, symbol)
                    .map_err(|e| AppError::AnalysisError(e.to_string()))?;
                global_index.insert(
                    symbol_id,
                    std::path::PathBuf::from(&file_path),
                    symbol.name(),
                );
            }

            // A relation whose two ends are already identified is not
            // looked up by name: the reader that produced it already
            // knew both ends.
            identified_relations.extend(facts.identified.iter().cloned());

            // A reference whose far end is not identified is kept, with
            // its origin: the project may still be able to tie it to a
            // declaration in another file, and if it cannot, the
            // consumer has to hear about it.
            pending_references.extend(facts.pending.iter().cloned());

            // The calls travel as they were read: the file they are written
            // in is what lets the resolver apply the scope-aware rules, and
            // the line is what lets a refusal be pointed at.
            all_calls.extend(facts.calls.iter().cloned());
        }

        let ingest_done = std::time::Instant::now();

        // The relations whose ends are already identified go in now
        // that every symbol of every file is in the store.
        //
        // The store is the one that says whether it takes a relation:
        // one it refuses is a hole in the graph, and a hole nobody names
        // is indistinguishable from a relation the code never stated.
        let mut rejected: Vec<RejectedRelation> = Vec::new();
        rejected.extend(attach_relations(
            |source, target, kind| store.add_dependency(source, target, kind),
            identified_relations.iter().map(|relation| {
                (
                    relation.caller.clone(),
                    relation.callee.clone(),
                    relation.kind,
                )
            }),
        ));

        // The references the files could not tie to a declaration are
        // looked up now that every symbol of every file is in the
        // index: the declaration they name may live in another file of
        // the project. What the lookup proves becomes a relation; what
        // it cannot prove stays pending and travels with the report.
        let pending_count = pending_references.len();
        let pending_resolution = crate::infrastructure::graph::pending::resolve_pending_references(
            pending_references,
            &global_index,
        );
        rejected.extend(attach_relations(
            |source, target, kind| store.add_dependency(source, target, kind),
            pending_resolution
                .proven
                .iter()
                .map(|(source_id, target_id, kind)| (source_id.clone(), target_id.clone(), *kind)),
        ));

        // The relationships the resolver looks up by name go through the
        // ledger: the ones the change cannot have altered are kept from the
        // last build, and only the rest are looked up again.
        let resolution =
            self.reuse
                .resolve(&all_calls, &global_index, declared_files, pending_count);
        rejected.extend(attach_relations(
            |source, target, kind| store.add_dependency(source, target, kind),
            resolution
                .edges
                .iter()
                .map(|(caller, callee, kind)| (caller.clone(), callee.clone(), *kind)),
        ));
        unresolved_edges += resolution.unresolved;

        // The refusals that are holes in what the graph knows travel with
        // the report: a call whose name the project declares and cannot
        // tie to one of its declarations is a relation the graph does not
        // carry, and the consumer has to hear about it instead of reading
        // a graph that is missing something as a graph that has nothing.
        let mut pending = pending_resolution.pending;
        pending.extend(resolution.pending);

        let call_graph = store.get_call_graph();

        // Stage: resolve — the number the log publishes is the number the
        // graph holds, the same number the response publishes. What did
        // not make it is named, not hidden: the references that could not
        // be tied to a declaration, and the relations the store refused.
        info!(
            "build_project_graph_filtered: stage=resolve — {} relationships, {} unresolved, {} refused",
            call_graph.edge_count(),
            unresolved_edges,
            rejected.len()
        );

        let resolve_done = std::time::Instant::now();

        // The status carries the three coverages: the files the walk could
        // not process, the references it could not tie to a declaration,
        // and the relations the store refused.
        // "Complete" is only said when all of them are whole.
        let skipped_vec = {
            let guard = skipped.lock().unwrap();
            guard.clone()
        };
        let status = if skipped_vec.is_empty() && pending.is_empty() && rejected.is_empty() {
            crate::infrastructure::graph::per_file_graph::BuildStatus::Complete
        } else {
            crate::infrastructure::graph::per_file_graph::BuildStatus::Partial {
                skipped: skipped_vec,
                pending,
                rejected,
            }
        };

        // Update coverage metrics for this subgraph (separate from cached graph)
        let coverage =
            GraphCoverageMetrics::new(total_files, parsed_files, cached_files, unresolved_edges);
        *self.coverage_metrics.lock().unwrap() = Some(coverage);

        // Stage: done — the graph, and the languages it was built from.
        let mut lang_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for symbol in call_graph.symbols() {
            let file = symbol.location().file();
            let lang = std::path::Path::new(file)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("unknown")
                .to_string();
            *lang_counts.entry(lang).or_default() += 1;
        }
        info!(
            "build_project_graph_filtered: stage=done — {} symbols, {} edges ({} parsed files, {} unresolved). Languages: {:?}",
            call_graph.symbol_count(),
            call_graph.edge_count(),
            parsed_files,
            unresolved_edges,
            lang_counts
        );

        let ms = |from: std::time::Instant, to: std::time::Instant| {
            to.duration_since(from).as_millis() as u64
        };
        *self.build_timings.lock().unwrap() =
            Some(crate::application::graph_timings::GraphPhaseTimings {
                walk_ms: Some(ms(build_started, walk_done)),
                parse_ms: Some(ms(walk_done, parse_done)),
                ingest_ms: Some(ms(parse_done, ingest_done)),
                resolve_ms: Some(ms(ingest_done, resolve_done)),
                build_ms: Some(ms(build_started, resolve_done)),
                files_parsed: Some(parsed_files),
                files_cached: Some(cached_files),
                cache_lookup_ms: None,
                snapshot_serialize_ms: None,
            });

        Ok(crate::infrastructure::graph::per_file_graph::BuildReport {
            graph: call_graph,
            status,
        })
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

        let graph_cache = self.graph_cache.clone();
        let file_cache = self.file_cache.clone();
        let facts_reader = self.facts_reader.clone();
        let reuse = self.reuse.clone();
        // The factory travels into the blocking task with the rest of the
        // state: a route that built its repository by another rule would
        // publish a graph the other routes do not.
        let repository_factory = self.repository_factory.clone();
        let dir_path = dir.to_path_buf();

        // Spawn blocking task to run the heavy computation. Devuelve tambien el
        // grafo y los huecos: el `BuildReport` se publica fuera del
        // closure, que exige `'static` y no puede tocar `self`.
        let result: Result<
            Result<
                (
                    GraphCoverageMetrics,
                    CallGraph,
                    Vec<crate::infrastructure::graph::per_file_graph::SkippedFile>,
                    Vec<crate::domain::value_objects::PendingReference>,
                    Vec<crate::domain::value_objects::RejectedRelation>,
                ),
                AppError,
            >,
            tokio::task::JoinError,
        > = tokio::task::spawn_blocking(move || {
                // Create a minimal service context for building the graph
                let store = std::sync::Mutex::new((repository_factory)());
                // H4.2: mismo defecto que `build_project_graph_filtered` — un
                // `HashMap<String, SymbolId>` no distingue dos homónimos, así que
                // toda llamada se cableaba contra el que sobrevivió por orden de
                // recorrido. `GlobalSymbolIndex` guarda el multiconjunto y solo
                // resuelve cuando una regla lo demuestra.
                let mut global_index = GlobalSymbolIndex::new();

                // Coverage tracking
                let mut parsed_files: usize = 0;
                let mut cached_files: usize = 0;
                let mut unresolved_edges: usize = 0;

                use rayon::prelude::*;

                // The files the graph is built from are decided in one
                // place, so the three routes that build the graph decide
                // the same thing. This route used to walk on its own, and
                // that had two consequences: a symlink the walk declined
                // disappeared in silence —and a route that says `Complete`
                // over a tree it does not describe is the direction that
                // costs the most— and the rules of the walk had a second
                // copy that could drift from the one the inventory owns.
                let inventory = crate::infrastructure::graph::source_files::inventory(&dir_path);

                // What the walk DECLINED (a symlink it refused to follow)
                // and what the walk could not DO (a directory it could not
                // read, an entry it could not measure) are holes in the
                // coverage, and they travel with the report. The gap of a
                // language nobody supports yet is a hole too, and the
                // inventory already knows which files are one.
                let mut k0_skipped: Vec<crate::infrastructure::graph::per_file_graph::SkippedFile> =
                    Vec::new();
                k0_skipped.extend(inventory.coverage_holes());

                // The denominator of the coverage is the files the graph
                // was built from: a file no language claims was never a
                // candidate. A README or a lockfile is a decision, not a
                // lack.
                let files: Vec<_> = inventory
                    .files
                    .into_iter()
                    .filter(|file| file.language.is_some())
                    .map(|file| {
                        let file_path = file.path.to_string_lossy().into_owned();
                        let mtime = file.mtime_secs();
                        let size = file.size;
                        (file.path, file.language, file_path, mtime, size)
                    })
                    .collect();

                let total_files = files.len();

                // A file the walk could not read or parse is a hole in the
                // file coverage, and it is recorded as one —the mismo
                // contrato que cumple la ruta sincrona—. Dejarlo caer en
                // silencio haria que las dos rutas dieran veredictos
                // distintos sobre el mismo arbol.
                let dropped: std::sync::Mutex<
                    Vec<crate::infrastructure::graph::per_file_graph::SkippedFile>,
                > = std::sync::Mutex::new(Vec::new());

                let results: Vec<_> = files
                    .into_par_iter()
                    .filter_map(|(path, language, file_path, mtime, size)| {
                        let language = language.unwrap();
                        let path_for_skip = file_path.clone();
                        let dropped = &dropped;

                        {
                            // PRF audit H-01: invalidate on mtime
                            // OR size OR content_hash mismatch.
                            let source = match std::fs::read_to_string(&path) {
                                Ok(source) => source,
                                Err(e) => {
                                    dropped.lock().unwrap().push(
                                        crate::infrastructure::graph::per_file_graph::SkippedFile {
                                            path: path_for_skip.clone(),
                                            reason: crate::infrastructure::graph::per_file_graph::classify_io_error(&e),
                                        },
                                    );
                                    return None;
                                }
                            };
                            let content_hash = compute_content_hash(&source);

                            if let Some(remembered) =
                                file_cache.lookup(&file_path, mtime, size, content_hash)
                            {
                                return Some((
                                    file_path,
                                    mtime,
                                    size,
                                    content_hash,
                                    remembered.facts,
                                    // Read ahead of this build and not yet
                                    // counted by any: it counts as parsed here.
                                    remembered.unfolded,
                                ));
                            }

                            // Same contract as the sync builder: a file
                            // whose reader fails is excluded from parsed
                            // coverage and reported, never silently
                            // defaulted to empty results.
                            let facts = match facts_reader(language, &source, &file_path) {
                                Ok(facts) => facts,
                                Err(e) => {
                                    tracing::warn!("reading {} failed: {}", file_path, e);
                                    dropped.lock().unwrap().push(
                                        crate::infrastructure::graph::per_file_graph::SkippedFile {
                                            path: path_for_skip.clone(),
                                            reason: crate::infrastructure::graph::per_file_graph::classify_parse_error(&e),
                                        },
                                    );
                                    return None;
                                }
                            };

                            Some((
                                file_path,
                                mtime,
                                size,
                                content_hash,
                                Arc::new(facts),
                                true, // from_cache = false (parsed)
                            ))
                        }
                    })
                    .collect();

                // The fold order must not depend on the order the machine
                // listed the files in: the index of repeated names keeps
                // the candidates in the order it received them, so another
                // order is another answer. The other two routes fold in
                // `file_path` order, and this one now does the same.
                let mut results = results;
                results.sort_by(|a, b| a.0.cmp(&b.0));

                let mut all_calls: Vec<crate::domain::value_objects::CallSite> = Vec::new();
                // What each file declares, for the ledger that decides what the
                // next build can keep.
                let mut declared_files: Vec<crate::infrastructure::graph::reuse::DeclaredFile> =
                    Vec::new();
                let mut identified_relations: Vec<crate::application::ingest::types::FileRelation> =
                    Vec::new();
                let mut pending_references: Vec<crate::domain::value_objects::PendingReference> =
                    Vec::new();

                for (file_path, mtime, size, content_hash, facts, was_parsed) in results {
                    if was_parsed {
                        parsed_files += 1;
                    } else {
                        cached_files += 1;
                    }
                    // What this file declares, and the identity of each
                    // declaration: the ledger decides by that identity
                    // what a change can have altered.
                    declared_files.push(crate::infrastructure::graph::reuse::DeclaredFile::of(
                        file_path.clone(),
                        content_hash,
                        &facts.symbols,
                    ));
                    // PRF audit H-01: cache entries keyed by
                    // (mtime, size, content_hash). A file the cache already
                    // held under this identity is not written again.
                    if was_parsed {
                        file_cache.remember(
                            file_path.clone(),
                            mtime,
                            size,
                            content_hash,
                            facts.clone(),
                        );
                    }

                    for symbol in &facts.symbols {
                        let symbol_id = SymbolId::new(symbol.fully_qualified_name());
                        store
                            .lock()
                            .unwrap()
                            .add_symbol(&symbol_id, symbol)
                            .map_err(|e| AppError::AnalysisError(e.to_string()))?;
                        global_index.insert(
                            symbol_id,
                            std::path::PathBuf::from(&file_path),
                            symbol.name(),
                        );
                    }

                    // A relation whose two ends are already identified is
                    // not looked up by name: the reader that produced it
                    // already knew both ends.
                    identified_relations.extend(facts.identified.iter().cloned());

                    // A reference whose far end is not identified is kept,
                    // with its origin: the project may still be able to tie
                    // it to a declaration in another file.
                    pending_references.extend(facts.pending.iter().cloned());

                    // The calls travel as they were read: the file they are
                    // written in is what lets the resolver apply the
                    // scope-aware rules, and the line is what lets a
                    // refusal be pointed at.
                    all_calls.extend(facts.calls.iter().cloned());
                }

                // The relations whose ends are already identified go in now
                // that every symbol of every file is in the store. The ones
                // the repository refuses are kept: a refused relation is a
                // hole in the graph, and a hole nobody names is
                // indistinguishable from a relation the code never stated.
                let mut rejected: Vec<RejectedRelation> = Vec::new();
                {
                    let mut guard = store.lock().unwrap();
                    rejected.extend(attach_relations(
                        |source, target, kind| guard.add_dependency(source, target, kind),
                        identified_relations
                            .iter()
                            .map(|relation| (relation.caller.clone(), relation.callee.clone(), relation.kind)),
                    ));
                }

                // The references the files could not tie to a declaration are
                // looked up now that every symbol of every file is in the
                // index: the declaration they name may live in another file
                // of the project. What the lookup proves becomes a relation;
                // what it cannot prove stays pending and travels with the
                // report. This is the same rule the synchronous path
                // applies, and both must apply it: two paths that answer
                // differently about the same project are two graphs.
                let pending_count = pending_references.len();
                let pending_resolution =
                    crate::infrastructure::graph::pending::resolve_pending_references(
                        pending_references,
                        &global_index,
                    );
                {
                    let mut guard = store.lock().unwrap();
                    rejected.extend(attach_relations(
                        |source, target, kind| guard.add_dependency(source, target, kind),
                        pending_resolution
                            .proven
                            .iter()
                            .map(|(source_id, target_id, kind)| (source_id.clone(), target_id.clone(), *kind)),
                    ));
                }

                // The relationships the resolver looks up by name go through
                // the ledger: the ones the change cannot have altered are kept
                // from the last build, and only the rest are looked up again.
                let resolution = reuse.resolve(
                    &all_calls,
                    &global_index,
                    declared_files,
                    pending_count,
                );
                {
                    let mut guard = store.lock().unwrap();
                    rejected.extend(attach_relations(
                        |source, target, kind| guard.add_dependency(source, target, kind),
                        resolution
                            .edges
                            .iter()
                            .map(|(caller, callee, kind)| (caller.clone(), callee.clone(), *kind)),
                    ));
                }
                unresolved_edges += resolution.unresolved;

                // The refusals that are holes in what the graph knows travel
                // with the report: a call whose name the project declares and
                // cannot tie to one of its declarations is a relation the
                // graph does not carry, and the consumer has to hear about
                // it instead of reading a graph that is missing something as
                // a graph that has nothing.
                let mut pending = pending_resolution.pending;
                pending.extend(resolution.pending);

                let call_graph = store.into_inner().unwrap().get_call_graph();
                graph_cache.replace(call_graph.clone());

                // Compute coverage
                let coverage = GraphCoverageMetrics::new(
                    total_files,
                    parsed_files,
                    cached_files,
                    unresolved_edges,
                );

                // The files the walk could not read or parse are part of
                // the file coverage, and they travel with the report: a
                // build that dropped a file cannot say it read them all.
                k0_skipped.extend(dropped.lock().unwrap().iter().cloned());

                // And so does what the walk could not do at all: a
                // directory it could not read is a hole in the coverage,
                // and a hole that nobody counts is not a hole — it is a
                // claim of completeness that nothing backs. The inventory
                // already published them with the declined ones.

                Ok((coverage, call_graph, k0_skipped, pending, rejected))
            })
            .await;

        let (coverage, call_graph, k0_skipped, k0_pending, k0_rejected) = result
            .map_err(|e| AppError::AnalysisError(format!("Task join error: {}", e)))?
            .map_err(|e| AppError::AnalysisError(format!("Build error: {}", e)))?;

        // Store coverage metrics
        *self.coverage_metrics.lock().unwrap() = Some(coverage);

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
        let status = if k0_skipped.is_empty() && k0_pending.is_empty() && k0_rejected.is_empty() {
            crate::infrastructure::graph::per_file_graph::BuildStatus::Complete
        } else {
            crate::infrastructure::graph::per_file_graph::BuildStatus::Partial {
                skipped: k0_skipped,
                pending: k0_pending,
                rejected: k0_rejected,
            }
        };
        let report = crate::infrastructure::graph::per_file_graph::BuildReport {
            graph: call_graph,
            status,
        };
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
        *self.reuse.metrics.lock().unwrap()
    }

    /// F2.W8: returns the [`BuildReport`] from the last graph build,
    /// or `None` if no build has run yet on this service instance.
    ///
    /// The report carries a [`BuildStatus`] that is either `Complete`
    /// (every file in the walk was processed) or `Partial { skipped }`
    /// (one or more files were dropped — see [`SkippedFile`] for the
    /// per-file reason and the [`SkipReason`] variants).
    ///
    /// [`BuildReport`]: crate::infrastructure::graph::per_file_graph::BuildReport
    /// [`BuildStatus`]: crate::infrastructure::graph::per_file_graph::BuildStatus
    /// [`SkippedFile`]: crate::infrastructure::graph::per_file_graph::SkippedFile
    /// [`SkipReason`]: crate::infrastructure::graph::per_file_graph::SkipReason
    pub fn get_last_build_report(
        &self,
    ) -> Option<crate::infrastructure::graph::per_file_graph::BuildReport> {
        self.last_build_report.lock().unwrap().clone()
    }

    /// Records measured build coverage against the graph revision just published.
    fn record_build_measure(
        &self,
        project_dir: &Path,
        graph: &CallGraph,
        report: &crate::infrastructure::graph::per_file_graph::BuildReport,
    ) {
        let coverage = crate::application::services::analyze::coverage_verdict(
            crate::application::analysis_basis::GraphSource::Built,
            Some(report),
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
    pub fn get_file_symbols(&self, path: &Path) -> AppResult<Vec<SymbolDto>> {
        // Read the source file
        let source = std::fs::read_to_string(path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read file {}: {}", path.display(), e))
        })?;

        // Detect language from file extension
        let language = Language::from_extension(path.extension()).ok_or_else(|| {
            AppError::InvalidParameter(format!("Unsupported file type: {}", path.display()))
        })?;

        // Create parser for the detected language (uses thread-local cache)
        let parser = TreeSitterParser::with_cache(language)
            .map_err(|e| AppError::AnalysisError(format!("Failed to create parser: {}", e)))?;

        // Parse the file and extract symbols
        let file_path = path.to_str().unwrap_or("unknown");
        let symbols = parser
            .find_all_symbols_with_path(&source, file_path)
            .map_err(|e| AppError::AnalysisError(format!("Failed to parse symbols: {}", e)))?;

        // Convert to DTOs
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
        CandidateFinder::find_candidates(&graph, symbol_id)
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
    /// When max_depth is 0, no depth limit is applied; the limit counts the symbols of the path.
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

impl Default for AnalysisService {
    fn default() -> Self {
        Self::new()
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
    fn test_debug_call_relationships_in_real_code() {
        use crate::domain::traits::DependencyRepository;
        use crate::domain::value_objects::Language;
        use crate::infrastructure::parser::TreeSitterParser;

        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let real_file = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/application/services/analysis_service.rs");

        let source = std::fs::read_to_string(&real_file).expect("Should read real file");

        let relationships = parser
            .find_call_relationships(&source, &real_file.to_string_lossy())
            .expect("Should find relationships");

        println!(
            "[DEBUG] Found {} call relationships in analysis_service.rs",
            relationships.len()
        );

        for (i, (caller, callee)) in relationships.iter().take(20).enumerate() {
            println!("[DEBUG] {}. {} -> {}", i + 1, caller.name(), callee);
        }

        // Now test with a real PetGraphStore to see if edges get added
        let mut store = crate::infrastructure::graph::PetGraphStore::new();

        // Add symbols first
        for (caller, _) in &relationships {
            let caller_id =
                crate::domain::aggregates::call_graph::SymbolId::new(caller.fully_qualified_name());
            store
                .add_dependency(
                    &caller_id,
                    &caller_id,
                    crate::domain::value_objects::DependencyType::Defines,
                )
                .ok();
        }

        let symbols_in_store = store.get_all_symbols();
        println!("[DEBUG] Symbols in store: {}", symbols_in_store.len());
        for (i, sym) in symbols_in_store.iter().take(10).enumerate() {
            println!(
                "[DEBUG]   {}. {} (fqn: {})",
                i + 1,
                sym.name(),
                sym.fully_qualified_name()
            );
        }

        // Now try to find a callee
        let callee_to_find = "WalkDir";
        let found = store
            .get_all_symbols()
            .into_iter()
            .find(|s| s.name() == callee_to_find);
        println!(
            "[DEBUG] Looking for '{}': found={}",
            callee_to_find,
            found.is_some()
        );
        if let Some(f) = found {
            println!(
                "[DEBUG]   Found: {} with fqn: {}",
                f.name(),
                f.fully_qualified_name()
            );
        }

        // Re-enabled by M0.12 (#[ignore] audit 2026-09-27):
        // this test parses analysis_service.rs (~3000+ lines) end-to-end
        // and verifies call relationships + symbol store integration.
        // Was #[ignore]d under "integration: parses 1400+ line real
        // source file" — but it is bounded (single file, ~0.1s) and
        // pins the contract that find_call_relationships + PetGraphStore
        // work on real source. Lesson 79.
        assert!(
            !relationships.is_empty(),
            "Should find at least some call relationships in real code (got {})",
            relationships.len()
        );
        assert!(
            !symbols_in_store.is_empty(),
            "PetGraphStore should hold ≥1 symbol after adding relationships (got {})",
            symbols_in_store.len()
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
            use crate::infrastructure::graph::per_file_graph::BuildStatus;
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
    fn u15_skipped_names(
        report: &crate::infrastructure::graph::per_file_graph::BuildReport,
    ) -> Vec<String> {
        use crate::infrastructure::graph::per_file_graph::BuildStatus;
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
