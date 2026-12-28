//! The durable snapshot of the graph, and the one decision that says whether
//! it is served or calculated again.
//!
//! ## What this owns
//!
//! The snapshot is the product's own state: it lives in the user's cache,
//! keyed by the workspace, and it names the analyzer that calculated it. It
//! used to live inside the analysed tree, and it was owned by the MCP's
//! interface layer — so the CLI could not reach it, and the CLI rebuilt the
//! whole graph on every run.
//!
//! Here the snapshot and the decision live together, in the application
//! layer: both interfaces call the same function, and what one of them
//! calculates the other one serves.
//!
//! ## The decision
//!
//! `load_or_build_graph` serves the snapshot when it can —the tree has not
//! changed since it was calculated, and the analyzer that calculated it is
//! the one standing here— and calculates the graph when it cannot. A
//! snapshot that cannot be served is not evidence of anything: it is
//! rebuilt, and the reason is in the log.
//!
//! ## A rebuild the user can see (CGH-284)
//!
//! Every release bump changes the producer key even when the snapshot
//! schema and the analyzer's logic are unchanged: the version string, the
//! release commit and the source digest all move, and the digest hashes
//! `Cargo.toml`/`Cargo.lock` themselves. So the first graph query after an
//! upgrade always rejects the snapshot it finds and pays a full rebuild —
//! on the Fabric lab that is tens of seconds, against a second warm. The
//! rejection was also invisible: it was a `tracing::warn!`, and the goal
//! commands never install a subscriber, so the first query after an
//! upgrade stalled in silence.
//!
//! The decision does not change: a snapshot from another analyzer is still
//! not served as this analyzer's (see `SnapshotKey`), because serving it
//! under this build's identity would fabricate provenance and freeze the
//! fixes the upgrade carries. What changes is that the rebuild is
//! announced before it starts: the reason travels on the returned
//! [`LoadedGraph`] and is handed to a [`GraphRebuildObserver`] when one is
//! named, so a surface with a terminal prints one progress line on its
//! observability channel instead of stalling without a word.

use crate::application::analysis_basis::GraphSource;
use crate::application::error::{AppError, AppResult};
use crate::application::graph_cache;
use crate::application::graph_measure::GraphMeasure;
use crate::application::services::analysis_service::{AnalysisService, TreeState};
use crate::application::work_budget::{BudgetCut, GraphWorkBudget, WorkPhase};
use crate::domain::aggregates::call_graph::CallGraph;
use crate::domain::findings::digest::{DigestStream, sha256_hex};
use crate::domain::value_objects::file_manifest::FileManifest;
use crate::domain::value_objects::{
    AnalyzerBuild, Language, SNAPSHOT_SCHEMA, ScopeFingerprint, SnapshotKey,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A source file of the tree, the language it is read in, and the time it
/// was written.
///
/// The application's own name for what the walk found: the path, the
/// language the registry assigns to it, and the time whose absence does not
/// condemn the file. The infrastructure's source file carries more —the
/// size— and the application does not need it.
#[derive(Debug, Clone)]
pub struct TreeFile {
    /// The path, as the walk found it.
    pub path: PathBuf,
    /// The language the registry assigns to the extension.
    ///
    /// Always present: a file the registry does not read is not a source
    /// file of the tree, it is a gap the walk declares among its holes.
    pub language: Language,
    /// The modification time, in milliseconds since the epoch.
    ///
    /// `None` when the filesystem did not report one: an absent time is
    /// not the epoch, and it does not condemn the file by itself — the
    /// content hash decides.
    pub mtime_millis: Option<i64>,
}

/// The graph the product answers with, and where it came from.
///
/// `Clone` because one build answers every caller that asked for it while it
/// ran (see `single_flight`): the graph is shared, the rest is copied.
#[derive(Clone)]
pub struct LoadedGraph {
    /// The graph, as the service holds it now.
    pub graph: Arc<CallGraph>,
    /// The manifest that says which files the graph was built from.
    ///
    /// `None` when the graph was served without one: a session that kept
    /// its own graph does not have to describe it again.
    pub manifest: Option<FileManifest>,
    /// Where the graph came from.
    ///
    /// The answer has to say which of the three it was: a graph calculated
    /// now and a graph calculated before are the same answer only when
    /// the tree did not change, and the consumer is the one who has to
    /// know that the product checked —and who checked.
    pub source: GraphSource,
    /// The tree as it was when the answer was decided.
    ///
    /// The holes the tree has RIGHT NOW travel here. The persisted graph
    /// cannot know about them: a hole is not one of the files the graph
    /// is built from, so it is not in the manifest, and the freshness
    /// check cannot see it. The verdict of a served answer is therefore
    /// computed against the tree the consumer is asking about, not
    /// against the tree the snapshot was taken from.
    pub tree: TreeState,
    /// What the answer covers.
    ///
    /// It is measured here, once, by the one owner of that decision: the
    /// source says where the graph came from, the report is the report of
    /// the build of THIS call, the holes are the ones the tree has NOW,
    /// and the material says whether the tree holds anything to read.
    ///
    /// Every surface that answers with this graph publishes this
    /// coverage, and they all ask the same function — two rules that look
    /// alike are two rules, and the second one goes stale while the first
    /// one is kept.
    pub coverage: crate::application::services::analyze::Coverage,
    /// What each stage that produced this answer cost.
    ///
    /// The stages that did not run are not measured: their fields are
    /// absent, which is "not measured on this route", never zero.
    pub timings: crate::application::graph_timings::GraphPhaseTimings,
    /// Why this graph was rebuilt instead of served, when a durable
    /// snapshot was there to reject (CGH-284).
    ///
    /// `Some` only on the built route that found a snapshot it could not
    /// serve: a first-ever build (nothing to reject), a forced rebuild
    /// (the caller asked for the tree to be read again) and a served
    /// snapshot all carry `None`. A consumer can therefore tell "built
    /// because this is the first query after an upgrade" from "built
    /// because there was no cache" without guessing from timings.
    pub rebuild_reason: Option<SnapshotRebuildReason>,
}

/// Why a graph was rebuilt instead of served from the durable snapshot.
///
/// The two ways a snapshot that is present on disk can fail to be served
/// before the tree is even compared. A snapshot whose manifest no longer
/// describes the tree is a third way, and it is not named here: that
/// rejection is the ordinary freshness decision, not a cache the upgrade
/// stranded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotRebuildReason {
    /// The snapshot was produced by another analyzer: another version,
    /// another source digest or another commit, under the same snapshot
    /// schema. This is the first query after a version bump (CGH-284).
    ProducerMismatch {
        /// The version the snapshot declares.
        snapshot_version: String,
        /// The source digest the snapshot declares.
        snapshot_source_digest: String,
        /// The version of the analyzer standing here.
        current_version: String,
        /// The source digest of the analyzer standing here.
        current_source_digest: String,
    },
    /// A snapshot file is present but cannot be read as a current
    /// snapshot: corrupt, truncated, or written under another schema.
    UnreadableSnapshot,
    /// The same analyzer, over the same workspace, under the same
    /// schema — but a different declared scope (CGH-316): the boundary
    /// the walk sees now excludes repositories the snapshot's build
    /// walked, or the reverse. The snapshot describes another scope's
    /// tree, so it is rebuilt and the notice says why.
    BoundaryChanged {
        /// The nested repositories the snapshot's scope excluded.
        snapshot_excluded_repositories: Vec<String>,
        /// The nested repositories the current scope excludes.
        current_excluded_repositories: Vec<String>,
    },
}

impl SnapshotRebuildReason {
    /// The word this reason is published with.
    pub fn published_label(&self) -> &'static str {
        match self {
            Self::ProducerMismatch { .. } => "producer-mismatch",
            Self::UnreadableSnapshot => "unreadable-snapshot",
            Self::BoundaryChanged { .. } => "boundary-changed",
        }
    }
}

/// A rebuild about to happen, announced before the tree is read.
///
/// Carries the workspace whose graph is being rebuilt and why. The
/// decision has already been taken when this exists: it is a progress
/// signal, not a veto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRebuildNotice {
    /// The workspace whose graph is being rebuilt.
    pub workspace: PathBuf,
    /// Why the snapshot on disk was not served.
    pub reason: SnapshotRebuildReason,
}

impl GraphRebuildNotice {
    /// The one progress line a surface with a terminal prints for this
    /// notice, on its observability channel.
    ///
    /// The line names both analyzers when the producer changed —the
    /// snapshot's and this build's—, because "rebuilding" alone does not
    /// tell the person whether the wait is the upgrade's one-off cost or
    /// a cache that never works. It never claims the rebuilt graph is
    /// ready or the snapshot was served: the rebuild is about to start.
    pub fn progress_line(&self) -> String {
        let workspace = self.workspace.to_string_lossy();
        match &self.reason {
            SnapshotRebuildReason::ProducerMismatch {
                snapshot_version,
                snapshot_source_digest,
                current_version,
                current_source_digest,
            } => format!(
                "Rebuilding the graph of {workspace}: the cached snapshot was produced by \
                 analyzer {snapshot_version} (source {}), this build is {current_version} \
                 (source {}), so the snapshot is not served. The first query after an \
                 upgrade rebuilds the whole graph and can take as long as a cold build.",
                short_digest(snapshot_source_digest),
                short_digest(current_source_digest),
            ),
            SnapshotRebuildReason::UnreadableSnapshot => format!(
                "Rebuilding the graph of {workspace}: the cached snapshot could not be read \
                 as a current snapshot, so it is not served. This query rebuilds the whole \
                 graph."
            ),
            SnapshotRebuildReason::BoundaryChanged {
                snapshot_excluded_repositories,
                current_excluded_repositories,
            } => format!(
                "Rebuilding the graph of {workspace}: the cached snapshot was calculated \
                 over a different workspace boundary (it excluded {snapshot_excluded_repositories:?}; \
                 the current scope excludes {current_excluded_repositories:?}), so the snapshot \
                 is not served. This query rebuilds the whole graph."
            ),
        }
    }
}

/// The first characters of a source digest, for a progress line.
///
/// A digest identifies a build out loud when it is read whole; a progress
/// line only has to tell two builds apart, so it shows a prefix and says
/// so with an ellipsis instead of printing sixty-four hex digits.
fn short_digest(digest: &str) -> String {
    match digest.char_indices().nth(12) {
        Some((byte, _)) => format!("{}…", &digest[..byte]),
        None => digest.to_string(),
    }
}

/// Who is told that a graph is about to be rebuilt instead of served.
///
/// A port, like the freshness oracle: the decision names the notice, and
/// the surface decides where it goes —the CLI's standard error, a server's
/// log, a test's recording. Nobody naming an observer changes nothing on
/// the wire: the reason still travels on [`LoadedGraph`].
pub trait GraphRebuildObserver: Send + Sync {
    /// A snapshot was rejected and the tree is about to be read again.
    fn graph_is_rebuilding(&self, notice: &GraphRebuildNotice);
}

/// The answer, with the coverage it was measured with.
///
/// The coverage is decided by [`coverage_verdict`] —the one owner of that
/// decision— and the caller hands it to the service, because the next
/// question of the same session is answered with the graph that is already
/// held, and that graph was measured when it was loaded.
///
/// [`coverage_verdict`]: crate::application::services::analyze::coverage_verdict
// Eight arguments because this is the one constructor of `LoadedGraph`:
// every route of the decision assembles the same answer from the same
// parts, and a builder would only move the list somewhere else.
#[allow(clippy::too_many_arguments)]
fn loaded(
    service: &AnalysisService,
    graph: Arc<CallGraph>,
    manifest: Option<FileManifest>,
    source: GraphSource,
    tree: TreeState,
    timings: crate::application::graph_timings::GraphPhaseTimings,
    status: Option<&crate::domain::graph_report::BuildStatus>,
    rebuild_reason: Option<SnapshotRebuildReason>,
) -> LoadedGraph {
    // The build that calculated THIS graph: the snapshot's stored status
    // when one is handed in (the graph was served from disk, so this
    // session's last build is some other graph's), else this session's
    // own last build.
    let own_report = service.get_last_build_report();
    let effective_status = status.or(own_report.as_ref().map(|report| &report.status));
    let coverage = crate::application::services::analyze::coverage_verdict(
        source,
        effective_status,
        &tree.holes,
        crate::application::services::analyze::holds_material(graph.symbol_count()),
    );
    LoadedGraph {
        graph,
        manifest,
        source,
        tree,
        coverage,
        timings,
        rebuild_reason,
    }
}

/// Ties the coverage of a read to the revision of the graph it measured.
///
/// `dated_by` is the manifest of the graph the session already held, for
/// the route that serves it without reading the tree again: the answer
/// carries no manifest of its own, and the session's is the one that dates
/// it.
///
/// A reader that takes the graph afterwards publishes this coverage and
/// this origin only if the graph it took is the one measured here.
fn remember_the_measure(
    service: &AnalysisService,
    project_dir: &Path,
    graph: &LoadedGraph,
    dated_by: Option<&FileManifest>,
) {
    service.graph_measures().record(GraphMeasure::new(
        service.current_graph_revision(),
        &graph.graph,
        graph.coverage.clone(),
        graph.source,
        canonical_workspace(project_dir),
        graph.manifest.as_ref().or(dated_by).map(source_digest),
    ));
}

/// The graph of `project_dir`, served from the snapshot when it can be and
/// calculated when it cannot.
///
/// One decision, for every interface: the MCP and the CLI call this, so
/// what one of them calculates the other one serves.
///
/// `session_manifest` is the manifest of the graph the service already
/// holds, when it holds one: the session's own record of what it read. It
/// is how a session that already calculated the graph knows that the tree
/// has not changed since. `None` means "this session has calculated
/// nothing yet".
///
/// `force_rebuild` says the caller wants the tree read again whatever the
/// snapshot says. The CLI's `--rebuild` is that flag.
///
/// Callers that ask for the same tree while a build of it is running share
/// that build: one parses, the rest wait and receive its answer, whether it
/// is a graph or a failure. A forced rebuild never joins one — it asked for
/// the tree to be read again, and the build in progress may be about to
/// serve the snapshot.
pub fn load_or_build_graph(
    service: &AnalysisService,
    project_dir: &Path,
    cache_root: Option<&Path>,
    session_manifest: Option<&FileManifest>,
    force_rebuild: bool,
) -> AppResult<LoadedGraph> {
    load_or_build_graph_with_budget(
        service,
        project_dir,
        cache_root,
        session_manifest,
        force_rebuild,
        &GraphWorkBudget::producer_default(crate::application::work_budget::never_cancelled()),
    )
}

/// [`load_or_build_graph`] within the caller's work budget.
///
/// The budget travels with the caller: its cancellation flag is the
/// caller's interest in the shared build, and its limits bound every
/// stage of the decision —inventory, durable-snapshot load, hashing,
/// the producer's batches and resolution, and publication. A caller
/// that withdraws stops waiting without cancelling the build for
/// whoever remains; the producer is stopped only when every attached
/// caller has withdrawn, and an interrupted decision replaces neither
/// the graph the service holds nor the durable snapshot on disk.
pub fn load_or_build_graph_with_budget(
    service: &AnalysisService,
    project_dir: &Path,
    cache_root: Option<&Path>,
    session_manifest: Option<&FileManifest>,
    force_rebuild: bool,
    budget: &GraphWorkBudget,
) -> AppResult<LoadedGraph> {
    if force_rebuild {
        return decide_the_graph(
            service,
            project_dir,
            cache_root,
            session_manifest,
            true,
            budget,
        );
    }
    let flag = budget
        .caller_flag()
        .unwrap_or_else(crate::application::work_budget::never_cancelled);
    service.graph_builds().run_cancellable(
        project_dir.to_path_buf(),
        &flag,
        || budget.withdrawal_error(),
        |signal| {
            let signal = signal.clone();
            let producer_budget =
                budget.with_withdrawal_check(std::sync::Arc::new(move || signal.is_set()));
            decide_the_graph(
                service,
                project_dir,
                cache_root,
                session_manifest,
                false,
                &producer_budget,
            )
        },
    )
}

/// A cut the decision reports: logged where a server's logs live —
/// standard error, never the answer's channel— and carried as the
/// error itself, diagnostic line and all.
fn budget_cut(cut: BudgetCut) -> AppError {
    tracing::warn!("{cut}");
    cut.to_app_error()
}

/// The decision itself, once: what `load_or_build_graph` runs for the caller
/// that leads.
fn decide_the_graph(
    service: &AnalysisService,
    project_dir: &Path,
    cache_root: Option<&Path>,
    session_manifest: Option<&FileManifest>,
    force_rebuild: bool,
    budget: &GraphWorkBudget,
) -> AppResult<LoadedGraph> {
    // Before anything is inventoried, loaded or hashed: a caller
    // that has already withdrawn, or a deadline already spent, does
    // no work at all.
    budget.check(WorkPhase::Inventory).map_err(budget_cut)?;
    let snapshot_path = cache_root.map(|root| graph_cache::snapshot_path(root, project_dir));
    // The cache lookup is timed from the moment the decision starts: what
    // it costs to serve a snapshot is the deserialization plus the walk
    // that decided it could be served, and the two are the cache route.
    let lookup_started = std::time::Instant::now();
    // Why the built route below is rebuilding instead of serving, when a
    // snapshot was on disk to reject (CGH-284). Stays `None` on every
    // other route: no snapshot, a forced rebuild, a stale manifest.
    let mut rebuild_reason: Option<SnapshotRebuildReason> = None;

    if !force_rebuild {
        // The session holds a graph already: it is the answer, as long as
        // the tree has not changed since it was calculated.
        let session_holds_a_graph = {
            let graph = service.graph_cache().get();
            graph.symbol_count() > 0 || graph.edge_count() > 0
        };
        if session_holds_a_graph {
            if let Some(manifest) = session_manifest {
                let tree = service.tree_state(project_dir);
                budget
                    .charge_entries(tree.files.len() as u64, WorkPhase::Inventory)
                    .map_err(budget_cut)?;
                let vouched = vouched_for(service, manifest, project_dir, &tree);
                // The staleness check reads file contents to hash
                // them: the budget is consulted before that reading,
                // and only when the cheaper word does not vouch.
                let stale = if vouched {
                    false
                } else {
                    budget.check(WorkPhase::Hashing).map_err(budget_cut)?;
                    is_manifest_stale_within(manifest, project_dir, &tree.files, budget)
                        .map_err(budget_cut)?
                };
                if vouched || !stale {
                    let revision = service.current_graph_revision();
                    let graph = service.get_project_graph();
                    let held_still = revision == service.current_graph_revision();
                    let mut served = loaded(
                        service,
                        graph,
                        None,
                        if vouched {
                            GraphSource::Daemon
                        } else {
                            GraphSource::Cache
                        },
                        tree,
                        // Served from the graph this session already
                        // holds: no stage ran now, so none is measured.
                        crate::application::graph_timings::GraphPhaseTimings::default(),
                        None,
                        None,
                    );
                    // The report of the build that produced this graph is
                    // the session's own, so what that build measured is
                    // what the graph covers: the holes of the tree now say
                    // nothing about the references the build left pending.
                    // The measure is taken only if it describes this very
                    // graph; otherwise the coverage stays the one the tree
                    // gives.
                    if held_still
                        && let Some(measure) = service.graph_measures().of(revision, &served.graph)
                    {
                        served.coverage = measure.coverage;
                    }
                    remember_the_measure(service, project_dir, &served, Some(manifest));
                    return Ok(served);
                }
            }
            // The session's graph is stale, or nothing says what it read:
            // the tree is read again.
        } else if let Some(path) = snapshot_path.as_ref().filter(|path| path.exists()) {
            // Before the snapshot is deserialized: the load is one
            // indivisible read, capped in bytes by whichever bound
            // is tighter, the snapshot format's own or this budget's.
            budget.check(WorkPhase::CacheLoad).map_err(budget_cut)?;
            let snapshot_cap =
                MAX_SNAPSHOT_BYTES.min(budget.limits().max_bytes.unwrap_or(MAX_SNAPSHOT_BYTES));
            let durable_snapshot = load_durable_snapshot_capped(path, snapshot_cap);
            if durable_snapshot.is_none() {
                // A snapshot file is there but cannot be read as a
                // current snapshot. Announce the rebuild before paying
                // it (CGH-284): before this, the rejection was a log line
                // the goal commands never printed.
                rebuild_reason = Some(SnapshotRebuildReason::UnreadableSnapshot);
                service.notify_graph_rebuilding(&GraphRebuildNotice {
                    workspace: project_dir.to_path_buf(),
                    reason: SnapshotRebuildReason::UnreadableSnapshot,
                });
            }
            if let Some((key, graph, manifest, skipped, pending, rejected)) = durable_snapshot {
                let cache_lookup_ms = lookup_started.elapsed().as_millis() as u64;
                // The session holds nothing: the durable snapshot may still
                // hold what another session calculated over the same tree.
                //
                // The first question is about the producer and the
                // declared scope. A snapshot written by another
                // analyzer —another version, another source, another
                // capability set— describes a graph this analyzer did
                // not calculate, so it is not evidence of anything
                // here. A snapshot calculated over another scope —the
                // boundary moved since it was written: a neighbouring
                // checkout arrived or left— describes another tree than
                // the one now declared, even by this same analyzer.
                //
                // The scope is read from the tree now, by the same walk
                // that decides freshness below: one walk says both, and
                // the common case still pays it once. What changed is
                // only the order of the questions — the producer
                // question used to cost nothing because the key did not
                // yet name a scope that only the tree knows.
                let tree = service.tree_state(project_dir);
                let current_key = snapshot_key_for(project_dir, &tree.excluded_repositories);
                if key.same_producer_as(&current_key) {
                    // Scan source files and compare hashes. The walk that
                    // decides the freshness also says what holes the tree
                    // has now, so it is done once.
                    budget
                        .charge_entries(tree.files.len() as u64, WorkPhase::Inventory)
                        .map_err(budget_cut)?;
                    let vouched = vouched_for(service, &manifest, project_dir, &tree);
                    let stale = if vouched {
                        false
                    } else {
                        budget.check(WorkPhase::Hashing).map_err(budget_cut)?;
                        is_manifest_stale_within(&manifest, project_dir, &tree.files, budget)
                            .map_err(budget_cut)?
                    };
                    if vouched || !stale {
                        // Before publishing the served graph: a
                        // withdrawal that landed while the snapshot
                        // loaded leaves the session's graph untouched.
                        budget.check(WorkPhase::Publication).map_err(budget_cut)?;
                        // The graph served is the one just published, not a
                        // copy of it: the next call that serves the session's
                        // graph hands out this same `Arc`, so whatever is
                        // derived per snapshot is derived once.
                        service.graph_cache().replace(graph);
                        // The served graph's own holes: the files its build
                        // could not process (only while still in the tree —
                        // a deleted one names nothing, a fixed one would
                        // have made the manifest stale), the references it
                        // could not tie and the relations it refused travel
                        // in the snapshot, so the served coverage names them
                        // instead of claiming an empty set.
                        let still_skipped: Vec<_> = skipped
                            .into_iter()
                            .filter(|file| tree.files.iter().any(|f| f.path == file.path))
                            .collect();
                        let stored_status = if still_skipped.is_empty()
                            && pending.is_empty()
                            && rejected.is_empty()
                        {
                            crate::domain::graph_report::BuildStatus::Complete
                        } else {
                            crate::domain::graph_report::BuildStatus::Partial {
                                skipped: still_skipped,
                                pending,
                                rejected,
                            }
                        };
                        let served = loaded(
                            service,
                            service.get_project_graph(),
                            Some(manifest),
                            if vouched {
                                GraphSource::Daemon
                            } else {
                                GraphSource::Cache
                            },
                            tree,
                            crate::application::graph_timings::GraphPhaseTimings {
                                cache_lookup_ms: Some(cache_lookup_ms),
                                ..Default::default()
                            },
                            Some(&stored_status),
                            None,
                        );
                        remember_the_measure(service, project_dir, &served, None);
                        return Ok(served);
                    }
                } else if key.workspace == current_key.workspace
                    && key.analyzer == current_key.analyzer
                    && key.schema == current_key.schema
                {
                    // Same producer, same workspace, same schema — another
                    // scope. The snapshot was calculated over a boundary
                    // the tree no longer declares (or the reverse), so
                    // serving it would publish one scope's graph as
                    // another's. Announce the rebuild and name the move.
                    tracing::warn!(
                        "the durable snapshot was calculated over a different workspace \
                         boundary (it excluded {:?}; the current scope excludes {:?}); \
                         it is rebuilt",
                        key.scope.excluded_repositories,
                        current_key.scope.excluded_repositories
                    );
                    let reason = SnapshotRebuildReason::BoundaryChanged {
                        snapshot_excluded_repositories: key.scope.excluded_repositories.clone(),
                        current_excluded_repositories: current_key
                            .scope
                            .excluded_repositories
                            .clone(),
                    };
                    rebuild_reason = Some(reason.clone());
                    service.notify_graph_rebuilding(&GraphRebuildNotice {
                        workspace: project_dir.to_path_buf(),
                        reason,
                    });
                } else {
                    tracing::warn!(
                        "the durable snapshot was produced by another analyzer \
                     (version {}, source {}, commit {:?}); this one is \
                     version {}, source {}; it is rebuilt",
                        key.analyzer.version,
                        key.analyzer.source_digest,
                        key.analyzer.commit,
                        current_key.analyzer.version,
                        current_key.analyzer.source_digest
                    );
                    // Announce the rebuild before paying it (CGH-284). The
                    // first query after a version bump always lands here —
                    // the bump moves the version, the commit and the source
                    // digest (which hashes the manifests the bump edits) —
                    // and on a large tree it costs a full cold build. The
                    // snapshot is still not served as this analyzer's: the
                    // notice says so, and the reason travels on the answer.
                    let reason = SnapshotRebuildReason::ProducerMismatch {
                        snapshot_version: key.analyzer.version.clone(),
                        snapshot_source_digest: key.analyzer.source_digest.clone(),
                        current_version: current_key.analyzer.version.clone(),
                        current_source_digest: current_key.analyzer.source_digest.clone(),
                    };
                    rebuild_reason = Some(reason.clone());
                    service.notify_graph_rebuilding(&GraphRebuildNotice {
                        workspace: project_dir.to_path_buf(),
                        reason,
                    });
                }
            }
        }
    }

    // The manifest is taken BEFORE the build. A manifest written after
    // the graph could describe a tree the graph never saw: a file that
    // appeared between the two would be in the manifest and missing from
    // the graph, and the next call would find the manifest fresh and
    // serve a graph that does not cover the tree. Taken first, the
    // manifest is always at or before the graph, so anything that changes
    // in between invalidates it.
    let tree = service.tree_state(project_dir);
    budget
        .charge_entries(tree.files.len() as u64, WorkPhase::Inventory)
        .map_err(budget_cut)?;
    // The manifest hashes every file's content: consulted before
    // that reading, so an entries cut or a withdrawal stops the
    // decision before the tree is read a second time.
    budget.check(WorkPhase::Hashing).map_err(budget_cut)?;
    let manifest = build_manifest_within(project_dir, &tree.files, budget).map_err(budget_cut)?;
    service.build_project_graph_within(project_dir, budget)?;
    // The stages of THIS build, taken so that the next reading cannot be
    // attributed to it. A route that did not record stages leaves the
    // timings absent, which is what an unmeasured stage means.
    let mut timings = service.take_build_timings().unwrap_or_default();

    // Persist the snapshot of every build (CGH-260.05). Requiring a
    // `Complete` build made the snapshot unreachable on any real tree:
    // a homonym call leaves a pending reference and a malformed
    // fixture leaves a skipped file, so every process paid the full
    // build again and the partial branch deleted what an older build
    // may have saved.
    //
    // A served snapshot stays honest without the gate: the coverage
    // verdict measures the files against the tree as it is NOW (a
    // skipped file that gets fixed makes the manifest stale and the
    // tree is read again; one that stays unreadable is named as a
    // hole), and the pending references and rejected relations the
    // build stated travel inside the snapshot and are published from
    // the stored status — never as an empty set.
    let build_report = service.get_last_build_report();
    let (skipped, pending, rejected) = match build_report.as_ref().map(|r| &r.status) {
        Some(crate::domain::graph_report::BuildStatus::Partial {
            skipped,
            pending,
            rejected,
        }) => (skipped.clone(), pending.clone(), rejected.clone()),
        _ => (Vec::new(), Vec::new(), Vec::new()),
    };
    // The manifest the caller keeps describes the TREE that was read, not
    // the completeness of the graph: a build that left holes read the tree
    // all the same, and its manifest says which tree it read. A response
    // that cannot be dated cannot be compared with another one, and the
    // answer that most needs a date is the one with holes: the consumer
    // has to know whether it is from before or after the change.
    // Before the durable snapshot is replaced: an interruption here
    // leaves the snapshot that was valid standing, and answers with
    // the cut instead of a built graph.
    budget.check(WorkPhase::Publication).map_err(budget_cut)?;
    let manifest_to_keep = match snapshot_path.as_ref() {
        Some(path) => {
            // The snapshot is written with the key of the analyzer
            // that just calculated it, over the scope the tree read
            // before the build declared. A snapshot that does not name
            // its producer —or its scope— cannot be told apart from one
            // written by another build over another boundary. Saving
            // replaces any older snapshot atomically, so a stale one
            // never survives this build.
            let key = snapshot_key_for(project_dir, &tree.excluded_repositories);
            let graph = service.get_project_graph();
            let serialize_started = std::time::Instant::now();
            if let Err(e) =
                save_durable_snapshot(path, &key, &graph, &manifest, &skipped, &pending, &rejected)
            {
                tracing::warn!("durable snapshot save failed: {}", e);
            }
            timings.snapshot_serialize_ms = Some(serialize_started.elapsed().as_millis() as u64);
            Some(manifest)
        }
        None => {
            tracing::warn!(
                "no cache root is configured: the graph snapshot is not persisted, \
                 and every request rebuilds the graph"
            );
            Some(manifest)
        }
    };

    let built = loaded(
        service,
        service.get_project_graph(),
        manifest_to_keep,
        GraphSource::Built,
        tree,
        timings,
        None,
        rebuild_reason,
    );
    remember_the_measure(service, project_dir, &built, None);
    Ok(built)
}

/// Whether somebody who is watching the tree says that `manifest` still
/// describes it.
///
/// Two things have to hold for the answer to be worth anything:
///
/// 1. The tree the watcher is watching is the tree the manifest was taken
///    from. The modification times decide that, and they are free: the
///    walk already read them. A file that changed after the manifest was
///    taken has a later time, and a manifest that does not know a file
///    is a manifest of another tree.
/// 2. The watcher is talking about THIS manifest. The digest of the
///    manifest is what binds the two: a watcher that is watching another
///    build says nothing about this one.
///
/// When both hold, the content of the tree does not have to be read to
/// know that the index still describes it. That is the whole point of the
/// watcher: it is the one that has to notice the change that leaves the
/// modification time alone.
fn vouched_for(
    service: &AnalysisService,
    manifest: &FileManifest,
    project_dir: &Path,
    tree: &TreeState,
) -> bool {
    let Some(oracle) = service.freshness_oracle() else {
        return false;
    };
    if !manifest_mtimes_agree(manifest, project_dir, &tree.files) {
        return false;
    }
    oracle.vouches_for(manifest)
}

/// The digest of a manifest: the tree state it describes.
///
/// The manifest is a map of files to what was read from them, and this
/// digest is over that map —sorted by path, because the map itself is
/// not ordered, and two manifests of the same tree state have to have
/// the same digest whatever order they were built in.
///
/// It is the thing that binds a claim to a tree state: a watcher that
/// says "my index is fresh" says it about a digest, and a client can
/// tell whether that digest is the one of the manifest it holds.
pub fn manifest_digest(manifest: &FileManifest) -> String {
    let mut entries: Vec<(
        &PathBuf,
        &crate::domain::value_objects::file_manifest::FileEntry,
    )> = manifest.entries.iter().collect();
    entries.sort_by(|left, right| left.0.cmp(right.0));

    let mut stream = DigestStream::new();
    for (relative, entry) in entries {
        stream
            .update(relative.to_string_lossy().as_bytes())
            .update(b"\0")
            .update(entry.content_hash.as_bytes())
            .update(b"\0")
            .update(entry.mtime.unwrap_or_default().to_string().as_bytes())
            .update(b"\n");
    }
    stream.finish_hex()
}

/// The digest of the sources a manifest describes.
///
/// The manifest says what was read from each file; this digest is over
/// that —the relative paths and the content hashes, sorted, because the
/// map itself is not ordered— and it is the identity of the *sources*:
/// two analyses that read the same files with the same contents have the
/// same digest, and a file whose content changed has a different one.
///
/// It is not the digest of the tree *state*: the times a file was read at
/// are a different fact, and they are checked against the tree by
/// [`manifest_mtimes_agree`]. A digest that mixed the two would say that
/// a file nobody touched was read again.
pub fn source_digest(manifest: &FileManifest) -> String {
    let mut entries: Vec<(
        &PathBuf,
        &crate::domain::value_objects::file_manifest::FileEntry,
    )> = manifest.entries.iter().collect();
    entries.sort_by(|left, right| left.0.cmp(right.0));

    let mut stream = DigestStream::new();
    for (relative, entry) in entries {
        stream
            .update(relative.to_string_lossy().as_bytes())
            .update(b"\0")
            .update(entry.content_hash.as_bytes())
            .update(b"\n");
    }
    stream.finish_hex()
}

/// Atomically persist the graph + manifest snapshot to
/// `db_path` (temp file + rename, so an interrupted write never leaves a
/// half-written snapshot that could be mistaken for valid evidence).
///
/// The temp file uses a per-process unique name
/// (`cache.tmp.<pid>.<seq>`), not a fixed slot. Two writers on the same
/// workspace never share a temp path; an interrupted writer leaves a
/// file whose name identifies the dying process for post-mortem.
///
/// The snapshot carries the **key** —who produced it, over what, and with
/// which shape— next to the graph and the manifest. Without it, a snapshot
/// is a graph with no author, and any other build would serve it as its own.
/// What a durable snapshot holds: its producer key, the graph, the
/// manifest that dates it, and the files its build skipped, the pending
/// references it could not tie and the relations it refused
/// (CGH-260.05).
pub type DurableSnapshot = (
    SnapshotKey,
    crate::domain::aggregates::call_graph::CallGraph,
    crate::domain::value_objects::file_manifest::FileManifest,
    Vec<crate::domain::graph_report::SkippedFile>,
    Vec<crate::domain::value_objects::PendingReference>,
    Vec<crate::domain::value_objects::RejectedRelation>,
);

pub fn save_durable_snapshot(
    db_path: &Path,
    key: &SnapshotKey,
    graph: &crate::domain::aggregates::call_graph::CallGraph,
    manifest: &crate::domain::value_objects::file_manifest::FileManifest,
    skipped: &[crate::domain::graph_report::SkippedFile],
    pending: &[crate::domain::value_objects::PendingReference],
    rejected: &[crate::domain::value_objects::RejectedRelation],
) -> std::io::Result<()> {
    use bincode::config::standard;
    use bincode::serde::encode_to_vec;

    // The version says what the snapshot means, and the meaning of a
    // snapshot changed several times: a graph is now only "complete" when its
    // references are tied too, and a snapshot written before that says
    // complete about a graph that had holes in it; the manifest now records
    // a modification time that can be absent, a shape the previous layout
    // cannot hold; the snapshot names the analyzer that produced it, a
    // shape the previous layout cannot hold either; and since CGH-260.05
    // it also carries the pending references and rejected relations of
    // its build, so a served answer can name them. A snapshot of an
    // older version is therefore not evidence of anything: it is rebuilt.
    let snapshot = (
        SNAPSHOT_SCHEMA,
        key,
        graph,
        manifest,
        skipped,
        pending,
        rejected,
    );
    let bytes = encode_to_vec(snapshot, standard())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = tmp_path_for(db_path);
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, db_path)
}

/// Returns a unique tmp path for `db_path`.
///
/// Each call appends `<pid>.<seq>` so concurrent writers on the same
/// workspace never collide on the temp slot. The sequence counter is
/// an atomic monotonic per-process counter (no two consecutive calls
/// from the same process produce the same path even after many
/// snapshots).
pub fn tmp_path_for(db_path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = format!(
        "{}.tmp.{}.{}",
        db_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("graph.cache"),
        pid,
        seq
    );
    db_path.with_file_name(file_name)
}

/// Load a durable snapshot. Returns `None` on any
/// parse failure — a corrupt snapshot is treated as absent (rebuild),
/// never as valid evidence.
///
/// The key comes back with the graph: who produced it is part of what the
/// snapshot says, and the caller decides whether that producer is the one
/// standing here.
pub fn load_durable_snapshot(db_path: &Path) -> Option<DurableSnapshot> {
    load_durable_snapshot_capped(db_path, MAX_SNAPSHOT_BYTES)
}

/// Largest snapshot the reader will pull into memory. The bytes come from
/// a file on disk that this run did not necessarily write: a truncated
/// write, a foreign file or a corrupted cache are all possible, and
/// bincode cannot allocate beyond what the bytes it is given can back, so
/// bounding the bytes bounds the decode.
pub const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024 * 1024;

pub fn load_durable_snapshot_capped(db_path: &Path, max_bytes: u64) -> Option<DurableSnapshot> {
    use bincode::config::standard;
    use bincode::serde::decode_from_slice;

    use std::io::Read;

    let file = std::fs::File::open(db_path).ok()?;
    if file.metadata().ok()?.len() > max_bytes {
        return None;
    }
    // The length was read before the contents: a file that grows in between
    // is still cut at the cap, and a cut snapshot fails to decode.
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    let (snapshot, consumed): ((String, _, _, _, _, _, _), usize) =
        decode_from_slice(&bytes, standard()).ok()?;
    if consumed != bytes.len() || snapshot.0 != SNAPSHOT_SCHEMA {
        return None;
    }
    Some((
        snapshot.1, snapshot.2, snapshot.3, snapshot.4, snapshot.5, snapshot.6,
    ))
}

/// La clave del análisis de `project_dir` sobre el ámbito que el
/// recorrido observó en ese árbol (CGH-316).
///
/// Un solo sitio la construye —el que guarda y el que compara—, para
/// que el ámbito declarado no pueda separarse entre la escritura y la
/// lectura: las raíces son la raíz canónica elegida y las exclusiones
/// son las que el mismo recorrido que decidió el inventario apartó.
/// Quien llama ya caminó el árbol una vez; esta clave no camina nada.
pub fn snapshot_key_for(project_dir: &Path, excluded_repositories: &[PathBuf]) -> SnapshotKey {
    let workspace = canonical_workspace(project_dir);
    SnapshotKey::new(workspace.clone(), AnalyzerBuild::current(), SNAPSHOT_SCHEMA).with_scope(
        ScopeFingerprint::new(
            std::iter::once(workspace),
            excluded_repositories
                .iter()
                .map(|path| path.to_string_lossy().into_owned()),
        ),
    )
}

/// El workspace canónico: el mismo string en la clave y en la base.
///
/// Un solo sitio lo decide, para que la clave que se guarda y la que se
/// compara no puedan separarse por una canonicalización distinta.
pub fn canonical_workspace(project_dir: &Path) -> String {
    project_dir
        .canonicalize()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| project_dir.to_string_lossy().to_string())
}

/// Whether every file the manifest knows is still there, with the same
/// modification time, and no file is missing from the manifest.
///
/// This is the cheap half of the freshness check: the walk already read
/// the times, so comparing them costs nothing. It cannot tell a file
/// whose content changed with the time left alone —that is what the
/// content hash is for— but it does catch every ordinary change, and it
/// is what decides whether the expensive half is worth paying.
pub fn manifest_mtimes_agree(
    manifest: &crate::domain::value_objects::file_manifest::FileManifest,
    project_dir: &Path,
    files: &[TreeFile],
) -> bool {
    // The files that can change the graph are decided by the same rule
    // the graph builder uses. A manifest that covered a different set
    // would miss the files it does not know about, and a change in one
    // of those would leave the cached graph in place while the product
    // reported a complete build over sources that no longer exist.
    let mut checked = 0usize;
    for file in files {
        let path = &file.path;
        let rel = path.strip_prefix(project_dir).unwrap_or(path);
        checked += 1;
        match manifest.entries.get(rel) {
            Some(entry) if entry.mtime == file.mtime_millis => {}
            _ => return false, // new, modified, or missing from manifest
        }
    }
    // If manifest has more entries than files checked, files were deleted
    checked == manifest.entries.len()
}

/// Checks whether any source file has changed since the manifest was saved.
///
/// Staleness is decided on three independent signals, in order of cost:
///
/// 1. Filesystem walk to enumerate the current source files
/// 2. Per-file mtime comparison (cheap)
/// 3. Content hash comparison (expensive, but authoritative)
///
/// A file that is modified, added, or deleted invalidates the manifest.
///
/// A source file that cannot be read at all (permissions revoked,
/// deleted mid-scan) is treated as a change: serving the cached graph
/// would hide the loss of coverage behind a stale "complete" result.
///
/// New files not in the manifest and files in the manifest but absent
/// from disk also invalidate the snapshot.
///
/// The files are passed in rather than walked here: the walk is the
/// cost the cache exists to avoid paying twice, and the same walk also
/// says what holes the tree has right now.
pub fn is_manifest_stale(
    manifest: &crate::domain::value_objects::file_manifest::FileManifest,
    project_dir: &Path,
    files: &[TreeFile],
) -> bool {
    is_manifest_stale_within(manifest, project_dir, files, &GraphWorkBudget::unbounded())
        .expect("an unbounded budget never cuts")
}

/// [`is_manifest_stale`] within a caller's work budget.
///
/// Each file whose content has to be compared is charged before it is
/// read: a withdrawal, a deadline or a per-file bound stops the check at
/// its next file instead of after hashing the whole tree.
pub fn is_manifest_stale_within(
    manifest: &crate::domain::value_objects::file_manifest::FileManifest,
    project_dir: &Path,
    files: &[TreeFile],
    budget: &GraphWorkBudget,
) -> Result<bool, BudgetCut> {
    if !manifest_mtimes_agree(manifest, project_dir, files) {
        return Ok(true);
    }

    for file in files {
        budget.check(WorkPhase::Hashing)?;
        let path = &file.path;
        let rel = path.strip_prefix(project_dir).unwrap_or(path);
        let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let file_name = path.to_string_lossy();
        budget.charge_file(size, &file_name, WorkPhase::Hashing)?;
        // Mtime alone is not sufficient. A tool
        // can rewrite the file bytes while keeping the original
        // timestamp (e.g. restoring a backup, partial restore,
        // `touch -r`). Compare the on-disk content_hash against
        // the stored one to detect that case.
        //
        // A file whose content can no longer be
        // read (e.g. permissions revoked after the snapshot)
        // invalidates the snapshot — serving it would hide the
        // loss of coverage behind a stale "complete" result.
        //
        // A file whose clock nobody read has no time to compare:
        // both sides are absent, the times agree, and the file
        // does not invalidate the snapshot by itself. What decides
        // is the content hash.
        if !content_matches_manifest(manifest, rel, path) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the file at `path` still has the content the manifest recorded.
///
/// The content hash is what decides; the modification time is only a
/// hint. A file the manifest does not know, and a file that cannot be
/// read, are not known to be unchanged.
///
/// This is the one place that compares a file against what the
/// manifest says about it, so the freshness of the snapshot and the
/// decision of an incremental reindex cannot disagree about the same
/// file.
pub fn content_matches_manifest(
    manifest: &crate::domain::value_objects::file_manifest::FileManifest,
    rel_path: &Path,
    path: &Path,
) -> bool {
    let Some(entry) = manifest.entries.get(rel_path) else {
        return false;
    };
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    crate::application::measure::record_file_read();
    sha256_hex(&bytes) == entry.content_hash
}

/// La marca de un fichero que se enumero pero no se pudo leer.
///
/// No puede coincidir con un digest real, porque un digest hexadecimal no
/// lleva letras fuera de `a`..`f`.
pub(crate) const UNREADABLE_CONTENT: &str = "unreadable";

/// Records one file in a manifest under its path relative to `project_dir`.
///
/// The one place that decides the key and shape of a manifest entry, so the
/// route that hashes bytes on disk and the route that hashes the bytes it
/// read agree on the manifest and its digest.
pub(crate) fn record_manifest_entry(
    manifest: &mut crate::domain::value_objects::file_manifest::FileManifest,
    project_dir: &Path,
    path: &Path,
    mtime_millis: Option<i64>,
    content_hash: String,
) {
    use crate::domain::value_objects::file_manifest::FileEntry;

    let relative = path.strip_prefix(project_dir).unwrap_or(path).to_path_buf();
    let _ = manifest.entries.insert(
        relative,
        FileEntry {
            content_hash,
            mtime: mtime_millis,
            symbol_count: 0,
        },
    );
}

/// The manifest of the tree, from the files the walk found.
///
/// The files are the ones the graph builder walks with, so the manifest
/// describes the graph it is the freshness key of.
pub fn build_manifest(
    project_dir: &Path,
    files: &[TreeFile],
) -> crate::domain::value_objects::file_manifest::FileManifest {
    build_manifest_within(project_dir, files, &GraphWorkBudget::unbounded())
        .expect("an unbounded budget never cuts")
}

/// [`build_manifest`] within a caller's work budget.
///
/// Every file is charged before its content is read, so a file over the
/// per-file bound is refused whole before it is opened and a withdrawal
/// starts no further read.
pub fn build_manifest_within(
    project_dir: &Path,
    files: &[TreeFile],
    budget: &GraphWorkBudget,
) -> Result<crate::domain::value_objects::file_manifest::FileManifest, BudgetCut> {
    use crate::domain::value_objects::file_manifest::FileManifest;

    let mut manifest = FileManifest::new(project_dir.to_path_buf());

    for file in files {
        budget.check(WorkPhase::Hashing)?;
        let size = std::fs::metadata(&file.path)
            .map(|meta| meta.len())
            .unwrap_or(0);
        let file_name = file.path.to_string_lossy();
        budget.charge_file(size, &file_name, WorkPhase::Hashing)?;
        // Content_hash must hash CONTENT, not metadata.
        // The previous mtime proxy produced identical digests for
        // different files written in the same millisecond.
        //
        // A file that cannot be read has no content hash. What is stored
        // then is the mark of not having read it, which no real digest
        // can collide with; the freshness of the snapshot is decided by
        // the real hash, when the file can be read.
        let content_hash = crate::infrastructure::graph::source_files::read_content(&file.path)
            .map(|bytes| {
                crate::application::measure::record_file_read();
                sha256_hex(&bytes)
            })
            .unwrap_or_else(|_| UNREADABLE_CONTENT.to_string());
        record_manifest_entry(
            &mut manifest,
            project_dir,
            &file.path,
            file.mtime_millis,
            content_hash,
        );
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two files inserted out of order on purpose: the digests sort by path.
    fn two_file_manifest() -> FileManifest {
        let mut manifest = FileManifest::new(PathBuf::from("/ws"));
        manifest.update_entries(&[
            (PathBuf::from("b.rs"), "h2".to_string(), Some(7), 1),
            (PathBuf::from("a.rs"), "h1".to_string(), Some(5), 1),
        ]);
        manifest
    }

    /// The expected values are the SHA-256 of the documented byte layout,
    /// computed outside the code under test with
    /// `printf 'a.rs\x00h1\x005\nb.rs\x00h2\x007\n' | sha256sum`.
    #[test]
    fn the_manifest_digest_is_a_fixed_vector() {
        assert_eq!(
            manifest_digest(&two_file_manifest()),
            "986359449951ab17fba8f0576820f10047ecf9a710492cde697f9643b6b9022d"
        );
    }

    /// `printf 'a.rs\x00h1\nb.rs\x00h2\n' | sha256sum`: the times are not part
    /// of the identity of the sources.
    #[test]
    fn the_source_digest_is_a_fixed_vector() {
        assert_eq!(
            source_digest(&two_file_manifest()),
            "7bff9cb310eaa6cf7994710b5062f6b1ae4857e298c811c2e620c0b3fd8febff"
        );
    }

    /// A workspace with one caller and one callee, and the temporary root
    /// that holds it and its cache.
    fn workspace_with_root() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().expect("a temporary root");
        let ws = root.path().join("ws");
        std::fs::create_dir_all(&ws).expect("the workspace is created");
        std::fs::write(
            ws.join("a.rs"),
            "fn callee() -> u32 { 1 }\nfn caller() -> u32 { callee() }\n",
        )
        .expect("the source is written");
        let cache = root.path().join("cache");
        (root, ws, cache)
    }

    #[test]
    fn the_second_call_serves_what_the_first_one_calculated() {
        let (_root, workspace, cache) = workspace_with_root();

        let first = load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            false,
        )
        .expect("the first call answers");
        assert!(
            first.source == GraphSource::Built,
            "the first call had nothing to serve: it calculated the graph"
        );

        // Another session: its own service, its own empty graph, and the
        // same cache.
        let second = load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            false,
        )
        .expect("the second call answers");
        assert!(
            second.source != GraphSource::Built,
            "the second call served the snapshot the first one wrote"
        );
        assert_eq!(
            first.graph.symbol_count(),
            second.graph.symbol_count(),
            "the served graph is the calculated one: the consumer cannot tell \
             them apart"
        );
        assert_eq!(
            first.graph.edge_count(),
            second.graph.edge_count(),
            "the served graph holds the same relations: the consumer cannot \
             tell them apart"
        );
    }

    /// CGH-260.05: a build that read every file but left a reference
    /// untied — a call to a name two declarations share — still
    /// persists its snapshot, and the next session serves it with the
    /// pending reference named in its coverage instead of paying the
    /// full build again. Before this, the snapshot only existed for a
    /// `Complete` build, which no real tree produces, so every process
    /// rebuilt from zero.
    #[test]
    fn a_build_with_pending_references_still_serves_its_snapshot() {
        let root = tempfile::tempdir().expect("a temporary root");
        let ws = root.path().join("ws");
        std::fs::create_dir_all(&ws).expect("the workspace is created");
        std::fs::write(ws.join("a.rs"), "pub fn twin() -> u32 { 1 }\n").expect("a.rs");
        std::fs::write(ws.join("b.rs"), "pub fn twin() -> u32 { 2 }\n").expect("b.rs");
        std::fs::write(ws.join("c.rs"), "pub fn caller() -> u32 { twin() }\n").expect("c.rs");
        let cache = root.path().join("cache");

        let first = load_or_build_graph(&AnalysisService::new(), &ws, Some(&cache), None, false)
            .expect("the first call answers");
        assert_eq!(first.source, GraphSource::Built);
        let first_pending = first.coverage.facts().pending.len();
        assert!(
            first_pending >= 1,
            "the ambiguous call leaves a pending reference: {:?}",
            first.coverage.facts()
        );
        assert!(
            first.coverage.facts().skipped.is_empty(),
            "every file was read: {:?}",
            first.coverage.facts()
        );

        let second = load_or_build_graph(&AnalysisService::new(), &ws, Some(&cache), None, false)
            .expect("the second call answers");
        assert_eq!(
            second.source,
            GraphSource::Cache,
            "the second session serves the snapshot the first one wrote"
        );
        assert_eq!(
            second.graph.symbol_count(),
            first.graph.symbol_count(),
            "the served graph is the calculated one"
        );
        assert_eq!(
            second.coverage.facts().pending.len(),
            first_pending,
            "the pending reference travels in the snapshot and the served \
             coverage names it: {:?}",
            second.coverage.facts()
        );
    }

    #[test]
    fn the_forced_call_reads_the_tree_again() {
        let (_root, workspace, cache) = workspace_with_root();

        load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            false,
        )
        .expect("the first call answers");

        let forced = load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            true,
        )
        .expect("the forced call answers");
        assert!(
            forced.source == GraphSource::Built,
            "the caller that asks for the tree again gets the tree read \
             again: the snapshot is not what it asked for"
        );
    }

    #[test]
    fn a_tree_that_changed_is_read_again() {
        let (_root, workspace, cache) = workspace_with_root();

        load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            false,
        )
        .expect("the first call answers");

        std::fs::write(workspace.join("b.rs"), "fn other() -> u32 { 2 }\n")
            .expect("the tree changed");

        let after = load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            false,
        )
        .expect("the call answers");
        assert!(
            after.source == GraphSource::Built,
            "the snapshot describes a tree that no longer exists: it is not \
             served"
        );
        assert!(
            after.graph.symbol_count() > 1,
            "the tree was read again, and the new symbol is in the graph"
        );
    }

    /// Records every rebuild notice it is handed, in order.
    #[derive(Default)]
    struct RecordingObserver {
        notices: std::sync::Mutex<Vec<GraphRebuildNotice>>,
    }

    impl GraphRebuildObserver for RecordingObserver {
        fn graph_is_rebuilding(&self, notice: &GraphRebuildNotice) {
            self.notices
                .lock()
                .expect("the lock is not poisoned")
                .push(notice.clone());
        }
    }

    fn service_with_recorder() -> (AnalysisService, Arc<RecordingObserver>) {
        let recorder = Arc::new(RecordingObserver::default());
        let service = AnalysisService::new()
            .with_graph_rebuild_observer(recorder.clone() as Arc<dyn GraphRebuildObserver>);
        (service, recorder)
    }

    /// Rewrites the analyzer version the snapshot declares, digit by
    /// digit at the same length —another build, legible file— and
    /// returns the version it now declares. The same simulation
    /// `a_snapshot_says_who_produced_it` uses for a version bump.
    fn declare_another_version(cache: &Path, workspace: &Path) -> String {
        let snapshot = graph_cache::snapshot_path(cache, workspace);
        let original = std::fs::read(&snapshot).expect("the snapshot is written");
        let version = env!("CARGO_PKG_VERSION");
        let other: String = version
            .chars()
            .map(|c| if c.is_ascii_digit() { '9' } else { c })
            .collect();
        assert_ne!(other, version, "the simulated version has to be another");
        assert_eq!(
            other.len(),
            version.len(),
            "same length or the file stops legible"
        );
        let position = original
            .windows(version.len())
            .position(|window| window == version.as_bytes())
            .expect("the snapshot declares its producer's version");
        let mut tampered = original;
        tampered[position..position + version.len()].copy_from_slice(other.as_bytes());
        std::fs::write(&snapshot, tampered).expect("the snapshot is marked");
        other
    }

    /// CGH-284: the first query after a version bump finds a snapshot
    /// another analyzer produced, so it rebuilds — and says so before
    /// paying for it. The decision is unchanged (the other analyzer's
    /// snapshot is still not served as this one's); what is new is the
    /// notice, and the reason travels on the answer. The next query
    /// serves the rebuilt snapshot and announces nothing.
    #[test]
    fn a_snapshot_from_another_build_is_rebuilt_with_a_notice() {
        let (_root, workspace, cache) = workspace_with_root();

        let first = load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            false,
        )
        .expect("the first call answers");
        assert_eq!(first.source, GraphSource::Built);
        assert_eq!(
            first.rebuild_reason, None,
            "a first-ever build had no snapshot to reject"
        );

        let other_version = declare_another_version(&cache, &workspace);

        let (service, recorder) = service_with_recorder();
        let rebuilt = load_or_build_graph(&service, &workspace, Some(&cache), None, false)
            .expect("the call answers");
        assert_eq!(
            rebuilt.source,
            GraphSource::Built,
            "another analyzer's snapshot is not served as this one's"
        );
        assert_eq!(
            rebuilt.graph.symbol_count(),
            first.graph.symbol_count(),
            "the rebuilt graph describes the same unchanged tree"
        );

        let notices = recorder.notices.lock().expect("the lock is not poisoned");
        assert_eq!(notices.len(), 1, "one rebuild notice: {notices:?}");
        let notice = &notices[0];
        assert_eq!(notice.workspace, workspace);
        assert_eq!(
            notice.reason,
            SnapshotRebuildReason::ProducerMismatch {
                snapshot_version: other_version.clone(),
                snapshot_source_digest: AnalyzerBuild::current().source_digest,
                current_version: env!("CARGO_PKG_VERSION").to_string(),
                current_source_digest: AnalyzerBuild::current().source_digest.clone(),
            },
            "the notice names both analyzers: the snapshot's and this build's"
        );
        assert_eq!(
            notice.reason.published_label(),
            "producer-mismatch",
            "the reason publishes with one word"
        );
        let line = notice.progress_line();
        assert!(
            line.starts_with("Rebuilding the graph of "),
            "the progress line says a rebuild is starting: {line}"
        );
        assert!(
            line.contains(&other_version) && line.contains(env!("CARGO_PKG_VERSION")),
            "the progress line names the snapshot's analyzer and this build's: {line}"
        );
        assert!(
            line.contains("is not served"),
            "the progress line never claims the snapshot was served: {line}"
        );
        drop(notices);
        assert_eq!(
            rebuilt.rebuild_reason.as_ref(),
            Some(&notice_reason(&recorder)),
            "the reason travels on the answer"
        );

        // The rebuilt snapshot names this analyzer now: the next query
        // serves it and announces nothing.
        let (third_service, third_recorder) = service_with_recorder();
        let served = load_or_build_graph(&third_service, &workspace, Some(&cache), None, false)
            .expect("the third call answers");
        assert_eq!(served.source, GraphSource::Cache);
        assert_eq!(served.rebuild_reason, None);
        assert!(
            third_recorder
                .notices
                .lock()
                .expect("the lock is not poisoned")
                .is_empty(),
            "a served snapshot announces no rebuild"
        );
    }

    fn notice_reason(recorder: &Arc<RecordingObserver>) -> SnapshotRebuildReason {
        recorder
            .notices
            .lock()
            .expect("the lock is not poisoned")
            .first()
            .expect("one notice was recorded")
            .reason
            .clone()
    }

    /// CGH-284: a snapshot file that cannot be read as a current
    /// snapshot is rebuilt with a notice too — before this, the
    /// undecodable file fell through to a silent rebuild exactly like
    /// the producer mismatch did.
    #[test]
    fn an_unreadable_snapshot_is_rebuilt_with_a_notice() {
        let (_root, workspace, cache) = workspace_with_root();

        load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            false,
        )
        .expect("the first call answers");

        let snapshot = graph_cache::snapshot_path(&cache, &workspace);
        let mut bytes = std::fs::read(&snapshot).expect("the snapshot is written");
        bytes.push(0xff);
        std::fs::write(&snapshot, bytes).expect("the snapshot is corrupted");

        let (service, recorder) = service_with_recorder();
        let rebuilt = load_or_build_graph(&service, &workspace, Some(&cache), None, false)
            .expect("the call answers");
        assert_eq!(rebuilt.source, GraphSource::Built);
        assert_eq!(
            rebuilt.rebuild_reason,
            Some(SnapshotRebuildReason::UnreadableSnapshot)
        );
        let notices = recorder.notices.lock().expect("the lock is not poisoned");
        assert_eq!(notices.len(), 1, "one rebuild notice: {notices:?}");
        assert_eq!(notices[0].reason, SnapshotRebuildReason::UnreadableSnapshot);
        assert!(
            notices[0].progress_line().contains("could not be read"),
            "the progress line says the snapshot could not be read: {}",
            notices[0].progress_line()
        );
    }

    #[test]
    fn a_snapshot_with_trailing_bytes_is_not_valid_evidence() {
        let (_root, workspace, cache) = workspace_with_root();
        load_or_build_graph(
            &AnalysisService::new(),
            &workspace,
            Some(&cache),
            None,
            false,
        )
        .expect("the first call answers");

        let snapshot = graph_cache::snapshot_path(&cache, &workspace);
        let mut bytes = std::fs::read(&snapshot).expect("the snapshot is written");
        bytes.push(0xff);
        std::fs::write(&snapshot, bytes).expect("the snapshot is corrupted");

        assert!(
            load_durable_snapshot(&snapshot).is_none(),
            "a valid prefix followed by garbage must not be served as a snapshot"
        );
    }
}
