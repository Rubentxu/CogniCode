//! The one pipeline that builds the graph of a tree.
//!
//! The graph of a project used to be built twice: once by the route that
//! answers synchronously and once by the route that answers without
//! blocking the runtime. The two copies were the same lines in the same
//! order, and they drifted —a route that built its repository by another
//! rule would publish a graph the other routes did not, and nothing said
//! so until a consumer compared the two answers.
//!
//! There is one pipeline here, and the two routes ask it the same
//! question. The asynchronous route is still asynchronous on the outside:
//! it runs this pipeline in a blocking task and publishes what it
//! produced. What it does not do is decide the graph by another rule.
//!
//! ## What the pipeline owns
//!
//! * the walk of the tree ([`source_files`], the owner of "which files
//!   are the project"),
//! * the facts of every file ([`semantic_layer`](crate::infrastructure::graph::semantic_layer)),
//! * the relations of the graph ([`per_file_graph`](crate::infrastructure::graph::per_file_graph),
//!   [`reuse`](crate::infrastructure::graph::reuse),
//!   [`pending`](crate::infrastructure::graph::pending)),
//! * the ledger of what the last build proved ([`reuse`](crate::infrastructure::graph::reuse)),
//! * the cache of what each file declared (`FileFactsCache`).
//!
//! The application layer asks for the result of a build and publishes it;
//! it does not know how the build was made, and it has no second copy of
//! the rules to drift.

use crate::application::dto::{GraphCoverageMetrics, GraphReuse};
use crate::application::error::{AppError, AppResult};
use crate::application::graph_timings::GraphPhaseTimings;
use crate::application::ingest::types::{FileFacts, FileRelation};
use crate::application::ports::graph_build::{
    FactsReader, GraphBuild, GraphBuildOutcome, RepositoryFactory, SymbolLookup,
};
use crate::application::services::analysis_service::TreeState;
use crate::application::services::file_facts_cache::FileFactsCache;
use crate::application::services::usage_search::FileOccurrences;
use crate::application::work_budget::{GraphWorkBudget, WorkPhase};
use crate::domain::aggregates::call_graph::SymbolId;
use crate::domain::aggregates::{CallGraph, Symbol};
use crate::domain::graph_report::{BuildReport, BuildStatus, SkipReason, SkippedFile};
use crate::domain::services::attach_relations;
use crate::domain::value_objects::{CallSite, Location, PendingReference, RejectedRelation};
use crate::infrastructure::graph::lightweight_index::{LightweightIndex, SymbolLocation};
use crate::infrastructure::graph::per_file_graph::{GlobalSymbolIndex, PerFileGraphCache};
use crate::infrastructure::graph::reuse::{DeclaredFile, Resolution, ReuseLedger};
use crate::infrastructure::graph::semantic_layer::{compute_content_hash, read_file_facts};
use crate::infrastructure::graph::source_files;
use crate::infrastructure::parser::TreeSitterParser;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::{info, warn};

/// The builder the product ships: one pipeline, one ledger, one cache.
///
/// It is the implementation of [`GraphBuild`], the port the application
/// layer asks. It holds the state a build needs between builds — the
/// ledger of what the last build proved and the cache of what each file
/// declared — because a build that forgot them would answer the same
/// question twice and pay twice for it.
pub struct ProjectGraphBuilder {
    /// How a build obtains the repository that holds the relations.
    repository_factory: RepositoryFactory,
    /// How a file becomes facts.
    facts_reader: FactsReader,
    /// What each file declared the last time it was read, by path, under
    /// the identity of the bytes it was read from.
    file_cache: FileFactsCache,
    /// What the service remembers between builds: what the last one
    /// proved, and how much of it this one kept.
    reuse: ReuseState,
}

impl ProjectGraphBuilder {
    /// The builder the product uses when nobody injects another one.
    pub fn new() -> Self {
        Self {
            repository_factory: Arc::new(|| {
                Box::new(crate::infrastructure::graph::PetGraphStore::new())
                    as Box<dyn crate::domain::traits::DependencyRepository>
            }),
            facts_reader: Arc::new(read_file_facts),
            file_cache: FileFactsCache::default(),
            reuse: ReuseState::default(),
        }
    }

    /// Replaces the factory that creates the repository of a build.
    ///
    /// The product's own repository accepts every relation, so the
    /// refusal path is unreachable without this seam. Injecting a
    /// repository that refuses is how a caller observes what the
    /// product does with a relation the store did not confirm.
    pub fn with_repository_factory<F>(mut self, factory: F) -> Self
    where
        F: Fn() -> Box<dyn crate::domain::traits::DependencyRepository> + Send + Sync + 'static,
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
        F: Fn(
                crate::domain::value_objects::Language,
                &str,
                &str,
            ) -> Result<FileFacts, crate::domain::traits::ParseError>
            + Send
            + Sync
            + 'static,
    {
        self.facts_reader = Arc::new(reader);
        self
    }
}

impl Default for ProjectGraphBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// What the builder remembers between builds about what the last one
/// proved.
///
/// The ledger describes the last build this builder did, and it is
/// replaced wholesale by each build. A build that covers a different set
/// of files keeps nothing — the ledger's answers describe a project this
/// one is not.
#[derive(Clone, Default)]
struct ReuseState {
    /// What the last build proved.
    ledger: Arc<Mutex<ReuseLedger>>,
    /// How much of the previous graph the last build kept. None until the
    /// first successful build on this builder instance.
    metrics: Arc<Mutex<Option<GraphReuse>>>,
}

impl ReuseState {
    /// Resolves the relationships of a build, keeping what the last build
    /// proved, and publishes how much was kept.
    ///
    /// The pending references are looked up again in every build: their
    /// candidates are the declarations of the caller's own module, and that
    /// is not the set the ledger keeps answers about. They are counted as
    /// work done, because they are.
    fn resolve(
        &self,
        calls: &[CallSite],
        index: &GlobalSymbolIndex,
        declared_files: Vec<DeclaredFile>,
        pending_lookups: usize,
    ) -> Resolution {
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

impl GraphBuild for ProjectGraphBuilder {
    /// The graph of the tree, restricted to the directories that are
    /// named, and what the build could not cover.
    ///
    /// Unbounded: no caller's withdrawal travels with it. A surface
    /// that has one asks [`GraphBuild::build_within`] instead — the
    /// same pipeline, consulted at every stage.
    fn build(&self, project_dir: &Path, include_dirs: &[&Path]) -> AppResult<GraphBuildOutcome> {
        self.build_within(project_dir, include_dirs, &GraphWorkBudget::unbounded())
    }

    /// The graph of the tree within `budget`.
    ///
    /// The budget is consulted before the inventory, charged with the
    /// entries the walk saw, and consulted again before every batch
    /// of files handed to the parallel reader (at most
    /// `max_batch_files` at a time), before each file is read, and
    /// before resolution. A cut stops the scheduling of further
    /// batches and publishes nothing: the graph this build was going
    /// to return exists only in this call's store, which is dropped.
    fn build_within(
        &self,
        project_dir: &Path,
        include_dirs: &[&Path],
        budget: &GraphWorkBudget,
    ) -> AppResult<GraphBuildOutcome> {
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

        // Before the inventory: a caller that has already withdrawn,
        // or a deadline already spent, does not walk the tree at all.
        budget
            .check(WorkPhase::Inventory)
            .map_err(|cut| cut.to_app_error())?;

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
        let inventory = source_files::inventory_within(project_dir, budget)
            .map_err(|cut| cut.to_app_error())?;
        // The entries the walk saw are charged before anything is
        // read: a tree bigger than the budget stops here, having read
        // no file content yet.
        budget
            .charge_entries(inventory.files.len() as u64, WorkPhase::Inventory)
            .map_err(|cut| cut.to_app_error())?;
        let included = |path: &Path| include_dirs.iter().any(|dir| path.starts_with(dir));

        let mut skipped: Vec<SkippedFile> = Vec::new();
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
        let skipped: Arc<Mutex<Vec<SkippedFile>>> = Arc::new(Mutex::new(skipped));

        // The files are handed to the parallel reader in batches, and
        // the budget is consulted before each batch is scheduled: a
        // withdrawal therefore stops the scheduling of the producer's
        // own work, with at most one batch —the one in flight— read
        // ahead of the cut. Inside a batch each file is charged
        // before it is read, and a worker that finds the budget spent
        // skips its file without reading it.
        let mut results: Vec<_> = Vec::new();
        let mut batch_start = 0;
        while batch_start < files.len() {
            budget
                .check(WorkPhase::Parsing)
                .map_err(|cut| cut.to_app_error())?;
            let batch_len = budget.begin_batch(files.len() - batch_start);
            let batch = &files[batch_start..batch_start + batch_len];
            batch_start += batch_len;

            let mut batch_results: Vec<_> = batch
                .par_iter()
                .filter_map(|(path, language, file_path, mtime, size)| {
                    let language = language.unwrap();
                    let path_for_skip = file_path.clone();
                    let skipped = skipped.clone();
                    let (mtime, size) = (*mtime, *size);
                    let file_path = file_path.clone();

                    if budget.is_cut() {
                        return None;
                    }
                    if budget
                        .charge_file(size, &file_path, WorkPhase::Parsing)
                        .is_err()
                    {
                        return None;
                    }

                    {
                        // A file that cannot be read is a hole in the
                        // coverage, and it is named in the report. It is
                        // never counted as if it had been read.
                        let source = match std::fs::read_to_string(path) {
                            Ok(s) => s,
                            Err(e) => {
                                skipped.lock().unwrap().push(SkippedFile {
                                    path: path_for_skip.clone(),
                                    reason: crate::domain::graph_report::classify_io_error(&e),
                                });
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
                                skipped.lock().unwrap().push(SkippedFile {
                                    path: file_path.clone(),
                                    reason: crate::domain::graph_report::classify_parse_error(&e),
                                });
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

            results.append(&mut batch_results);
            // A cut recorded inside the batch —withdrawal, deadline,
            // a bound passed— stops the build here, before any
            // further batch is scheduled.
            budget
                .check(WorkPhase::Parsing)
                .map_err(|cut| cut.to_app_error())?;
        }

        // The order in which the files are folded is the order in which
        // the index receives their symbols, and the index reports the
        // candidates of a repeated name in the order it received them. A
        // directory listing is the machine's order, not the project's,
        // so the files are folded in path order: what the graph reports
        // must not depend on where the tree happens to live.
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

        let mut all_calls: Vec<CallSite> = Vec::new();
        // What each file declares, for the ledger that decides what the
        // next build can keep.
        let mut declared_files: Vec<DeclaredFile> = Vec::new();
        let mut identified_relations: Vec<FileRelation> = Vec::new();
        // The references the files state and nobody declared. They are
        // not relations yet: the project may still be able to tie them
        // to a declaration in another file.
        let mut pending_references: Vec<PendingReference> = Vec::new();

        for (file_path, mtime, size, content_hash, facts, was_parsed) in results {
            if was_parsed {
                parsed_files += 1;
            } else {
                cached_files += 1;
            }
            // What this file declares, and the identity of each
            // declaration: the ledger decides by that identity what a
            // change can have altered.
            declared_files.push(DeclaredFile::of(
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
                global_index.insert(symbol_id, PathBuf::from(&file_path), symbol.name());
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
            |source, target, weight| store.add_dependency_with_weight(source, target, weight),
            identified_relations.iter().map(|relation| {
                (
                    relation.caller.clone(),
                    relation.callee.clone(),
                    relation.weight,
                )
            }),
        ));

        // The references the files could not tie to a declaration are
        // looked up now that every symbol of every file is in the
        // index: the declaration they name may live in another file of
        // the project. What the lookup proves becomes a relation; what
        // it cannot prove stays pending and travels with the report.
        // Resolution is consulted before it runs, and charged with
        // the candidates it is about to consider: the references the
        // files stated plus the calls the resolver looks up by name.
        // A cut here publishes nothing either —the graph is still
        // only this call's store—.
        budget
            .charge_candidates(
                (pending_references.len() + all_calls.len()) as u64,
                WorkPhase::Resolution,
            )
            .map_err(|cut| cut.to_app_error())?;
        let pending_count = pending_references.len();
        let pending_resolution = crate::infrastructure::graph::pending::resolve_pending_references(
            pending_references,
            &global_index,
        );
        rejected.extend(attach_relations(
            |source, target, weight| store.add_dependency_with_weight(source, target, weight),
            pending_resolution
                .proven
                .iter()
                .map(|(source_id, target_id, weight)| {
                    (source_id.clone(), target_id.clone(), *weight)
                }),
        ));

        // The relationships the resolver looks up by name go through the
        // ledger: the ones the change cannot have altered are kept from the
        // last build, and only the rest are looked up again.
        let resolution =
            self.reuse
                .resolve(&all_calls, &global_index, declared_files, pending_count);
        rejected.extend(attach_relations(
            |source, target, weight| store.add_dependency_with_weight(source, target, weight),
            resolution
                .edges
                .iter()
                .map(|(caller, callee, weight)| (caller.clone(), callee.clone(), *weight)),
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
            BuildStatus::Complete
        } else {
            BuildStatus::Partial {
                skipped: skipped_vec,
                pending,
                rejected,
            }
        };

        // Update coverage metrics for this subgraph (separate from cached graph)
        let coverage =
            GraphCoverageMetrics::new(total_files, parsed_files, cached_files, unresolved_edges);

        // Stage: done — the graph, and the languages it was built from.
        let mut lang_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for symbol in call_graph.symbols() {
            let file = symbol.location().file();
            let lang = Path::new(file)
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
        let timings = GraphPhaseTimings {
            walk_ms: Some(ms(build_started, walk_done)),
            parse_ms: Some(ms(walk_done, parse_done)),
            ingest_ms: Some(ms(parse_done, ingest_done)),
            resolve_ms: Some(ms(ingest_done, resolve_done)),
            build_ms: Some(ms(build_started, resolve_done)),
            files_parsed: Some(parsed_files),
            files_cached: Some(cached_files),
            cache_lookup_ms: None,
            snapshot_serialize_ms: None,
        };

        // One last consultation before the outcome leaves the
        // producer: a withdrawal that landed during resolution is a
        // cut here, not a graph handed to be published.
        budget
            .check(WorkPhase::Resolution)
            .map_err(|cut| cut.to_app_error())?;

        Ok(GraphBuildOutcome {
            report: BuildReport {
                graph: call_graph,
                status,
            },
            coverage: Some(coverage),
            timings: Some(timings),
            reuse: *self.reuse.metrics.lock().unwrap(),
        })
    }

    /// The per-file graph of the tree, and what the build could not cover.
    fn build_per_file(&self, project_dir: &Path) -> AppResult<GraphBuildOutcome> {
        let cache = PerFileGraphCache::with_project_dir(project_dir.to_string_lossy().into_owned());

        // The files are the inventory's, the same ones `build_project_graph`
        // is built from: two routes of one product that read different sets
        // of files answer the same question differently and neither says so.
        let inventory = source_files::inventory(project_dir);
        let file_paths: Vec<PathBuf> = inventory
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
        let tree_holes: Vec<SkippedFile> = inventory.coverage_holes();

        let file_path_refs: Vec<&Path> = file_paths.iter().map(|p| p.as_path()).collect();
        let cache_report = cache.merge_with_report(&file_path_refs);

        // Merge the per-file cache's own report (.rs parse/read
        // failures) with our K0 honest-gap skips. The envelope
        // collapses to Complete only when EVERY list is empty.
        let (graph, mut all_skipped, all_pending, all_rejected) = match cache_report.status {
            BuildStatus::Complete => (cache_report.graph, Vec::new(), Vec::new(), Vec::new()),
            BuildStatus::Partial {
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
        let coverage =
            GraphCoverageMetrics::new(total_source_files, covered_files, 0, unresolved_edges);

        let final_status =
            if all_skipped.is_empty() && all_pending.is_empty() && all_rejected.is_empty() {
                BuildStatus::Complete
            } else {
                BuildStatus::Partial {
                    skipped: all_skipped,
                    pending: all_pending,
                    rejected: all_rejected,
                }
            };
        let report = BuildReport {
            graph,
            status: final_status,
        };

        Ok(GraphBuildOutcome {
            report,
            coverage: Some(coverage),
            timings: None,
            reuse: None,
        })
    }

    /// The symbols of the tree, without the relations between them.
    fn build_symbols_only(&self, project_dir: &Path) -> AppResult<CallGraph> {
        let mut index = LightweightIndex::new();
        index
            .build_index(project_dir)
            .map_err(|e| AppError::AnalysisError(e.to_string()))?;

        // Convert index entries to a minimal CallGraph (symbols, no call edges)
        let mut store = (self.repository_factory)();
        for (_bucket, locations) in index.entries() {
            for loc in locations {
                let sym_kind = loc.symbol_kind;
                let location = Location::new(loc.file.clone(), loc.line, loc.column);
                // The declaration as its reader spelled and named it:
                // the bucket is the folded name, and rebuilding the
                // symbol from it would rename every declaration and
                // lose the identity a reader of its own minted.
                let mut symbol = Symbol::new(loc.name.clone(), sym_kind, location);
                if !loc.id.is_empty() {
                    symbol.set_fqn_override(&loc.id);
                }
                let id = SymbolId::new(symbol.fully_qualified_name());
                store
                    .add_symbol(&id, &symbol)
                    .map_err(|e| AppError::AnalysisError(e.to_string()))?;
            }
        }
        Ok(store.get_call_graph())
    }

    /// The tree as it is right now: the files the walk found and the
    /// holes it declares.
    fn tree(&self, project_dir: &Path) -> TreeState {
        source_files::tree_state(&source_files::inventory(project_dir))
    }

    /// The files of the tree, in the order the walk found them.
    fn source_files(&self, project_dir: &Path) -> Vec<PathBuf> {
        source_files::real_files(project_dir).collect()
    }

    /// The symbols one file declares.
    fn symbols_in_file(&self, path: &Path) -> AppResult<Vec<Symbol>> {
        // Read the source file
        let source = std::fs::read_to_string(path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read file {}: {}", path.display(), e))
        })?;

        // Detect language from file extension
        let language = crate::domain::value_objects::Language::from_extension(path.extension())
            .ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", path.display()))
            })?;

        // Create parser for the detected language (uses thread-local cache)
        let parser = TreeSitterParser::with_cache(language)
            .map_err(|e| AppError::AnalysisError(format!("Failed to create parser: {}", e)))?;

        // Parse the file and extract symbols
        let file_path = path.to_str().unwrap_or("unknown");
        parser
            .find_all_symbols_with_path(&source, file_path)
            .map_err(|e| AppError::AnalysisError(format!("Failed to parse symbols: {}", e)))
    }

    /// Where an identifier occurs in one file of the tree.
    fn occurrences_in_file(
        &self,
        path: &Path,
        language: crate::domain::value_objects::Language,
        identifier: &str,
    ) -> Result<FileOccurrences, SkippedFile> {
        let source = std::fs::read_to_string(path)
            .map_err(|error| source_files::unreadable(path, &error))?;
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
        let occurrences = found;
        Ok(FileOccurrences {
            source,
            occurrences,
        })
    }

    /// Reads one changed file and keeps what it read for the build that
    /// follows.
    fn read_changed_file(&self, path: &Path) -> AppResult<Arc<FileFacts>> {
        let unreadable = |cause: &dyn std::fmt::Display| {
            AppError::AnalysisError(format!("{}: {cause}", path.display()))
        };
        // Measured before it is read: an identity older than the bytes can
        // only make the build read the file again, never trust stale facts.
        let measured = source_files::measured(path).map_err(|e| unreadable(&e))?;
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

    /// Forgets what was read for these paths: the next build reads them
    /// again.
    fn forget_files(&self, paths: &[PathBuf]) {
        self.file_cache.invalidate(paths);
    }

    /// The index of the symbols of a graph, bounded by a directory.
    fn symbol_index(&self, graph: &CallGraph, directory: &Path) -> Arc<dyn SymbolLookup> {
        let mut index = LightweightIndex::new();
        for symbol in graph.symbols() {
            let file = symbol.location().file();
            if !Path::new(file).starts_with(directory) {
                continue;
            }
            let location = SymbolLocation::of_symbol(symbol);
            index.insert(location);
        }
        Arc::new(index)
    }
}

/// The index of the symbols of a graph is the product's own index.
///
/// The port asks one question and the index answers it; the index behind
/// the answer is the adapter's, and the locations it hands back are the
/// domain's.
impl SymbolLookup for LightweightIndex {
    fn lookup(&self, name: &str) -> Vec<SymbolLocation> {
        self.find_symbol(name)
    }
}
