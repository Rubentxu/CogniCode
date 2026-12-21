//! The differential test of the goals that load the project's graph.
//!
//! ## What it says
//!
//! For every goal that loads the graph: the same workspace, the same
//! question, two routes —with a session and without one— and the same
//! published answer. The two answers are compared field by field, because
//! a goal that published something different depending on the route would
//! publish two truths about the same tree.
//!
//! ## What makes it discriminate
//!
//! The store of the session counts the times it was asked for the
//! manifest and the times the session published one. A goal that stopped
//! reading the graph through the session would build its own: the counter
//! would stay at zero and the test would fail. A goal that consulted the
//! session but built the graph again on every call would publish a second
//! manifest, and that test would fail too. Two answers that happen to be
//! equal would not have noticed either.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use crate::application::services::analysis_service::AnalysisService;
use crate::domain::aggregates::call_graph::CallGraph;
use crate::domain::traits::graph_store::{GraphStore, StoreError};
use crate::domain::value_objects::file_manifest::FileManifest;
use crate::infrastructure::graph::analytics::ranking_stats::RankingStatsCache;
use crate::infrastructure::persistence::CachedGraphStore;
use crate::interface::goals::{
    GoalEnvironment, audit, change, find, impact, overview, pack, trace,
};

/// A store that counts what the session asked it and published through it.
///
/// The manifest is read and written by the session that owns the store,
/// and by nothing else on this path, so the counters are the number of
/// times a goal went through the session and the number of times the
/// graph behind it was built.
struct CountingStore {
    inner: Arc<dyn GraphStore>,
    reads: AtomicUsize,
    saves: AtomicUsize,
}

impl CountingStore {
    /// How many times the session asked for the manifest.
    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    /// How many times the session published a manifest of its own.
    fn saves(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }
}

impl GraphStore for CountingStore {
    fn save_graph(&self, graph: &CallGraph) -> Result<(), StoreError> {
        self.inner.save_graph(graph)
    }

    fn load_graph(&self) -> Result<Option<CallGraph>, StoreError> {
        self.inner.load_graph()
    }

    fn save_manifest(&self, manifest: &FileManifest) -> Result<(), StoreError> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        self.inner.save_manifest(manifest)
    }

    fn load_manifest(&self) -> Result<Option<FileManifest>, StoreError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.inner.load_manifest()
    }

    fn clear(&self) -> Result<(), StoreError> {
        self.inner.clear()
    }

    fn exists(&self) -> Result<bool, StoreError> {
        self.inner.exists()
    }
}

/// A session whose store counts what it is asked.
fn counting_session() -> (
    crate::interface::project_graph::GraphSession,
    Arc<CountingStore>,
) {
    let analysis = Arc::new(AnalysisService::new());
    let inner: Arc<dyn GraphStore> = Arc::new(CachedGraphStore::new(analysis.graph_cache()));
    let store = Arc::new(CountingStore {
        inner,
        reads: AtomicUsize::new(0),
        saves: AtomicUsize::new(0),
    });
    let session = crate::interface::project_graph::GraphSession::new(
        analysis,
        store.clone(),
        Arc::new(RankingStatsCache::default()),
    );
    (session, store)
}

/// A project with something to declare and something to call.
///
/// `parse` is used by `run` in the same file, so a rename of it touches one
/// file and the owner of the change accepts it; `helper` is declared and
/// used on its own.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    write(
        dir.path(),
        "src/lib.rs",
        "pub fn parse(input: &str) -> u32 {\n    input.len() as u32\n}\n\npub fn run() -> u32 {\n    parse(\"x\")\n}\n",
    );
    write(
        dir.path(),
        "src/other.rs",
        "pub fn helper() -> u32 {\n    7\n}\n",
    );
    dir
}

/// Writes a file of the project, making the directories it needs.
fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("the file has a parent"))
        .expect("the directory is created");
    std::fs::write(path, text).expect("the file is written");
}

/// The same question, asked with a session and without one.
///
/// The answers have to be the same, and the session has to be the one that
/// answered: the store counts the reads and the writes of the manifest, so
/// a goal that built the graph on its own would leave the counters at zero
/// and a goal that built it again on every call would publish a second
/// manifest.
fn differential(goal: &str, ask: impl for<'a> Fn(&GoalEnvironment<'a>) -> Result<Value, String>) {
    let project = project();
    let one_shot = ask(&GoalEnvironment::new(project.path(), None))
        .expect("the goal answers without a session");

    let (session, store) = counting_session();
    let environment = GoalEnvironment::new(project.path(), None).with_session(&session);
    let with_session = ask(&environment).expect("the goal answers with a session");

    assert_eq!(
        with_session, one_shot,
        "the goal `{goal}` answers the same with a session and without one"
    );
    assert!(
        store.reads() > 0,
        "the goal `{goal}` read the graph through the session"
    );

    ask(&environment).expect("the goal answers with a session");
    assert_eq!(
        store.saves(),
        1,
        "the goal `{goal}` built the graph once and reused it on the second call"
    );
}

#[test]
fn the_audit_goal_answers_the_same_with_a_session_and_without_one() {
    differential("audit", |environment| audit::run(environment, &json!({})));
}

#[test]
fn the_change_goal_answers_the_same_with_a_session_and_without_one() {
    differential("change", |environment| {
        change::run(
            environment,
            &json!({"symbol": "parse", "new_name": "parse_it"}),
        )
    });
}

/// CGH-314 (FSQ-05): `find` no longer loads the graph by default, so
/// the session differential of the graph goals does not apply to it.
/// It answers the same with a session and without one, and the store
/// counts prove why: the session was never asked for a manifest and
/// never published one — the search read the sources itself.
#[test]
fn the_find_goal_answers_from_declarations_and_leaves_the_session_untouched() {
    let project = project();
    let one_shot = find::run(
        &GoalEnvironment::new(project.path(), None),
        &json!({"symbol": "parse"}),
    )
    .expect("the goal answers without a session");

    let (session, store) = counting_session();
    let environment = GoalEnvironment::new(project.path(), None).with_session(&session);
    let with_session = find::run(&environment, &json!({"symbol": "parse"}))
        .expect("the goal answers with a session");
    find::run(&environment, &json!({"symbol": "parse"})).expect("the goal answers again");

    assert_eq!(
        with_session, one_shot,
        "the find goal answers the same with a session and without one"
    );
    assert_eq!(
        store.reads(),
        0,
        "find did not read the graph through the session"
    );
    assert_eq!(
        store.saves(),
        0,
        "find built and published no graph through the session"
    );
}

/// CGH-314 (AC4): a relation query after a `find` in the same session
/// offers the same result as in a clean process. The comparison is
/// over the answer minus its `basis`: where the graph came from is a
/// property of the route, the relations are the result.
#[test]
fn a_trace_after_a_find_in_the_same_session_matches_a_clean_trace() {
    let project = project();
    let arguments = json!({"symbol": "parse", "direction": "both", "depth": 1});

    let (session, _store) = counting_session();
    let environment = GoalEnvironment::new(project.path(), None).with_session(&session);
    find::run(&environment, &json!({"symbol": "parse"})).expect("find answers first");
    let after_find = trace::run(&environment, &arguments).expect("trace answers");

    let clean = trace::run(&GoalEnvironment::new(project.path(), None), &arguments)
        .expect("trace answers clean");

    let without_basis = |mut answer: Value| {
        answer
            .as_object_mut()
            .expect("the trace answer is an object")
            .remove("basis");
        answer
    };
    assert_eq!(
        without_basis(after_find),
        without_basis(clean),
        "a find before the trace does not change the relations it publishes"
    );
}

#[test]
fn the_impact_goal_answers_the_same_with_a_session_and_without_one() {
    differential("impact", |environment| {
        impact::run(environment, &json!({"symbol": "parse"}))
    });
}

#[test]
fn the_overview_goal_answers_the_same_with_a_session_and_without_one() {
    differential("overview", |environment| {
        overview::run(environment, &json!({}))
    });
}

#[test]
fn the_trace_goal_answers_the_same_with_a_session_and_without_one() {
    differential("trace", |environment| {
        trace::run(
            environment,
            &json!({"symbol": "parse", "direction": "both", "depth": 1}),
        )
    });
}

#[test]
fn the_pack_goal_answers_the_same_with_a_session_and_without_one() {
    differential("pack", |environment| {
        pack::run(environment, &json!({"intent": "parse", "max_tokens": 200}))
    });
}
