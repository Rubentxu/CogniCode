//! The port that builds the graph of a tree.
//!
//! `AnalysisService` used to build the graph itself: it walked the tree,
//! read every file, resolved every relation, kept the ledger of what the
//! previous build proved and published the report — and it did all of
//! that **twice**, once for the route that answers synchronously and
//! once for the route that answers without blocking the runtime. The two
//! copies were the same lines in the same order, and a pipeline written
//! twice is a pipeline that answers twice.
//!
//! The port is **one capability**: build the graph of this tree and say
//! what you could not cover. Its vocabulary is the domain's — `CallGraph`,
//! `BuildReport`, `BuildStatus`, `SkippedFile`, `SymbolLocation` — and
//! the tree it reads is the tree the walk owns
//! (`infrastructure::graph::source_files`). The pipeline that reads it
//! lives with the adapter that can read it, and there is one of it.
//!
//! ## The methods, counted
//!
//! Ten, because ten is what the call sites use, measured rather than
//! mirrored:
//!
//! | Method | Who asks |
//! |---|---|
//! | [`GraphBuild::build`] | the filtered route and the whole-project route |
//! | [`GraphBuild::build_per_file`] | the per-file strategy |
//! | [`GraphBuild::build_symbols_only`] | the symbol-only strategy |
//! | [`GraphBuild::tree`] | the freshness check and the snapshot manifest |
//! | [`GraphBuild::source_files`] | the consumer that asks whether a tree has material |
//! | [`GraphBuild::symbols_in_file`] | the consumer that asks what one file declares |
//! | [`GraphBuild::occurrences_in_file`] | the usage search |
//! | [`GraphBuild::read_changed_file`] | the incremental reindex |
//! | [`GraphBuild::forget_files`] | the incremental reindex |
//! | [`GraphBuild::symbol_index`] | the symbol lookup |
//!
//! A port with one method per module of the adapter would be a second
//! copy of the class, and the copy would drift: that is what the two
//! copies of the pipeline did. These ten are ten questions, not ten
//! modules.

use crate::application::dto::{GraphCoverageMetrics, GraphReuse};
use crate::application::error::AppResult;
use crate::application::graph_timings::GraphPhaseTimings;
use crate::application::ingest::types::FileFacts;
use crate::application::services::analysis_service::TreeState;
use crate::application::services::usage_search::FileOccurrences;
use crate::application::work_budget::GraphWorkBudget;
use crate::domain::aggregates::{CallGraph, Symbol};
use crate::domain::graph_report::{BuildReport, SkippedFile};
use crate::domain::traits::{DependencyRepository, ParseError};
use crate::domain::value_objects::{Language, SymbolLocation};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How a build obtains the repository that holds the relations.
///
/// The repository is created per build and not shared between builds: a
/// build owns the relations it publishes, and a repository shared across
/// builds would let two builds write into the same graph.
pub type RepositoryFactory = Arc<dyn Fn() -> Box<dyn DependencyRepository> + Send + Sync>;

/// How a build turns the source of one file into the facts it declares:
/// the language, the source and the path the file is published under.
///
/// The reader is the one place a source becomes facts. It is a seam so
/// that a caller can observe how many times a file is interpreted; what a
/// build publishes is decided by the facts, not by who read them.
pub type FactsReader =
    Arc<dyn Fn(Language, &str, &str) -> Result<FileFacts, ParseError> + Send + Sync>;

/// The index of the symbols of a graph.
///
/// One question — "where is the symbol named this?" — and the locations
/// that answer it. The index behind it is the adapter's; the answers are
/// the domain's.
pub trait SymbolLookup: Send + Sync {
    /// The locations of the symbols named `name`.
    ///
    /// An empty name asks for every symbol of the index.
    fn lookup(&self, name: &str) -> Vec<SymbolLocation>;
}

/// What a build of the graph produced.
///
/// A build publishes three coverages and a cost. The coverages are facts
/// about the tree; the cost is a fact about the run. A build that
/// measured none of them says `None` rather than a number it did not
/// measure.
#[derive(Clone, Debug)]
pub struct GraphBuildOutcome {
    /// The graph, and what the build could not cover.
    pub report: BuildReport,
    /// How much of the tree the build covered.
    pub coverage: Option<GraphCoverageMetrics>,
    /// What each stage of the build cost.
    pub timings: Option<GraphPhaseTimings>,
    /// How much of the previous graph the build kept.
    pub reuse: Option<GraphReuse>,
}

/// The capability that builds the graph of a tree.
///
/// The implementation lives in `infrastructure`, and there is one of it:
/// the route that answers synchronously and the route that answers
/// without blocking the runtime ask it the same question and get the
/// same answer.
pub trait GraphBuild: Send + Sync {
    /// The graph of the tree, restricted to the directories that are
    /// named, and what the build could not cover.
    ///
    /// `include_dirs` is an allowlist of directories: a file outside
    /// them is not part of the graph. An empty list includes nothing,
    /// which is not the same as including everything.
    fn build(&self, project_dir: &Path, include_dirs: &[&Path]) -> AppResult<GraphBuildOutcome>;

    /// [`Self::build`] within a work budget: the caller's withdrawal
    /// and bounds travel to the producer, which consults them before
    /// the inventory, before each scheduled batch of files, before
    /// resolution — and stops scheduling its own work when cut,
    /// publishing nothing.
    ///
    /// The default is the historical answer for an implementer that
    /// has no producer of its own to bound: it builds as [`Self::build`]
    /// does and does not consult the budget. The product's builder
    /// overrides it; a build through this method is therefore never
    /// *less* bounded than the pipeline behind it.
    fn build_within(
        &self,
        project_dir: &Path,
        include_dirs: &[&Path],
        budget: &GraphWorkBudget,
    ) -> AppResult<GraphBuildOutcome> {
        let _ = budget;
        self.build(project_dir, include_dirs)
    }

    /// The per-file graph of the tree, and what the build could not cover.
    ///
    /// One graph per file, merged into one. This is **another rule**, not
    /// a second copy of the rule [`Self::build`] applies: the files are
    /// read one at a time and their graphs are merged, so a file can be
    /// re-read without re-reading its neighbours.
    ///
    /// It publishes no timings and no reuse metrics because it does not
    /// run the pipeline that measures them: the two numbers belong to
    /// the build that keeps the ledger of what the last build proved.
    fn build_per_file(&self, project_dir: &Path) -> AppResult<GraphBuildOutcome>;

    /// The symbols of the tree, without the relations between them.
    ///
    /// A symbol-only build measures no coverage, so it publishes no
    /// report: what it says is what the graph holds, not what it did
    /// not cover.
    fn build_symbols_only(&self, project_dir: &Path) -> AppResult<CallGraph>;

    /// The tree as it is right now: the files the walk found and the
    /// holes it declares.
    ///
    /// One walk says both, and the reader of the tree and the reader of
    /// its freshness are the same walk.
    fn tree(&self, project_dir: &Path) -> TreeState;

    /// The files of the tree, in the order the walk found them.
    ///
    /// Nothing is measured and no hole is reported; a route that must
    /// publish coverage asks [`Self::tree`].
    fn source_files(&self, project_dir: &Path) -> Vec<PathBuf>;

    /// The symbols one file declares.
    ///
    /// The file is opened and parsed by the adapter; what goes back is
    /// the domain's own vocabulary, and the caller maps it to whatever
    /// shape it publishes.
    fn symbols_in_file(&self, path: &Path) -> AppResult<Vec<Symbol>>;

    /// Where an identifier occurs in one file of the tree.
    ///
    /// The file is read and parsed by the adapter; what goes back is
    /// data. A file that cannot be opened or parsed is not a file
    /// without occurrences: the cause travels with it, in the same
    /// shape the walk uses for the holes it declares.
    fn occurrences_in_file(
        &self,
        path: &Path,
        language: Language,
        identifier: &str,
    ) -> Result<FileOccurrences, SkippedFile>;

    /// Reads one changed file and keeps what it read for the build that
    /// follows.
    ///
    /// The incremental reindex needs the facts of the file it was told
    /// changed, and the build that rebuilds the graph needs the same
    /// facts: reading the file in both places interprets the same bytes
    /// twice. The facts are therefore handed to the cache under the
    /// identity the build will measure the file by, and the build finds
    /// them there.
    fn read_changed_file(&self, path: &Path) -> AppResult<Arc<FileFacts>>;

    /// Forgets what was read for these paths: the next build reads them
    /// again.
    fn forget_files(&self, paths: &[PathBuf]);

    /// The index of the symbols of a graph, bounded by a directory.
    ///
    /// The index is built from the head of the graph and from nothing
    /// else: one filling path, so the answer cannot depend on who
    /// filled it first. The directory bounds what the index can see.
    fn symbol_index(&self, graph: &CallGraph, directory: &Path) -> Arc<dyn SymbolLookup>;
}
