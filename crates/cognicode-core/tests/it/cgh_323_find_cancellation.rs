//! CGH-323 (AC3): a withdrawn follower of a shared graph stops only its
//! own wait; the producer keeps working for the consumer that still wants
//! the graph, and the next query over the same session is correct.
//!
//! ## What this pins
//!
//! `find` with `include_graph_coverage: true` (v1) asks the session for the
//! graph. When the session has no graph yet, the first caller becomes the
//! producer and the next callers park behind it in the shared flight. A
//! cancellation belongs to the request that asked for it: the follower
//! that withdraws is answered with a cut naming its cancellation, the
//! producer keeps building for the leader, and once the graph is
//! published the next declaration and graph queries answer correctly.
//!
//! ## How the test stays deterministic
//!
//! The graph cache holds its publication until the test releases it, and
//! the test releases it only after the follower is parked and withdrawn
//! and its answer has arrived. Every wait carries its own deadline and no
//! step sleeps.

use cognicode_core::application::ports::SharedGraph;
use cognicode_core::application::services::analysis_service::AnalysisService;
use cognicode_core::domain::aggregates::CallGraph;
use cognicode_core::domain::events::GraphEvent;
use cognicode_core::domain::value_objects::CheckpointId;
use cognicode_core::infrastructure::graph::GraphCache;
use cognicode_core::infrastructure::persistence::InMemoryGraphStore;
use cognicode_core::interface::goals::{self, GoalEnvironment};
use cognicode_core::interface::mcp::handlers::HandlerContext;
use cognicode_core::interface::project_graph::GraphSession;
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(10);

/// The graph cache of the service, with the publication held back until the
/// test lets it through.
struct HeldGraph {
    inner: GraphCache,
    publications: AtomicUsize,
    released: Mutex<bool>,
    release_signal: Condvar,
}

impl HeldGraph {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: GraphCache::new(),
            publications: AtomicUsize::new(0),
            released: Mutex::new(false),
            release_signal: Condvar::new(),
        })
    }

    /// Lets every held publication through, now and from here on.
    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.release_signal.notify_all();
    }

    /// How many builds reached their publication.
    fn publications(&self) -> usize {
        self.publications.load(Ordering::SeqCst)
    }
}

impl SharedGraph for HeldGraph {
    fn get(&self) -> Arc<CallGraph> {
        self.inner.get()
    }

    fn replace(&self, graph: CallGraph) {
        self.publications.fetch_add(1, Ordering::SeqCst);
        let released = self.released.lock().unwrap();
        let (_released, timeout) = self
            .release_signal
            .wait_timeout_while(released, DEADLINE * 3, |released| !*released)
            .unwrap();
        assert!(
            !timeout.timed_out(),
            "the test never released the build: the publication was held for too long"
        );
        self.inner.set(graph);
    }

    fn restore(&self, graph: Arc<CallGraph>) {
        self.publications.fetch_add(1, Ordering::SeqCst);
        self.inner.restore(graph);
    }

    fn current_id(&self) -> Option<CheckpointId> {
        self.inner.current_id()
    }

    fn get_at(&self, id: CheckpointId) -> Option<Arc<CallGraph>> {
        self.inner.get_at(id)
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<GraphEvent> {
        self.inner.subscribe()
    }
}

/// Spins until `condition` holds or the deadline passes; says which.
fn becomes_true_within_the_deadline(condition: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while !condition() {
        if started.elapsed() > DEADLINE {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

/// A workspace with one caller and one callee, and the temporary root that
/// holds it and the cache.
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
fn a_withdrawn_find_follower_stops_only_its_own_wait_and_the_next_query_is_correct() {
    let (_root, ws, cache) = workspace_with_root();
    let held = HeldGraph::new();
    let ctx = HandlerContext::builder()
        .with_working_dir(ws.clone())
        .with_cache_root(cache.clone())
        .with_graph_store(InMemoryGraphStore::new())
        .with_analysis_service(AnalysisService::with_graph_cache(held.clone()))
        .build();
    let service = ctx.analysis_service().clone();
    let session = GraphSession::new(
        service.clone(),
        ctx.get_graph_store(),
        ctx.ranking_stats_cache(),
    );
    let goal = goals::find("find").expect("the registry declares the goal `find`");
    let leader_flag = Arc::new(AtomicBool::new(false));
    let follower_flag = Arc::new(AtomicBool::new(false));
    let v1 = json!({"symbol": "callee", "include_graph_coverage": true});

    std::thread::scope(|scope| {
        let leader = {
            let (ws, cache, session, leader_flag, v1) = (&ws, &cache, &session, &leader_flag, &v1);
            scope.spawn(move || {
                let env = GoalEnvironment::new(ws, Some(cache))
                    .with_session(session)
                    .with_cancellation(leader_flag);
                (goal.run)(&env, v1)
            })
        };
        assert!(
            becomes_true_within_the_deadline(|| held.publications() == 1),
            "the leader reached its held publication"
        );

        let (follower_tx, follower_rx) = mpsc::channel();
        let follower = {
            let (ws, cache, session, follower_flag, v1) =
                (&ws, &cache, &session, &follower_flag, &v1);
            scope.spawn(move || {
                let env = GoalEnvironment::new(ws, Some(cache))
                    .with_session(session)
                    .with_cancellation(follower_flag);
                let _ = follower_tx.send((goal.run)(&env, v1));
            })
        };
        assert!(
            becomes_true_within_the_deadline(|| service.graph_builds().waiting(&ws) == 1),
            "the follower parked behind the leader's build"
        );

        follower_flag.store(true, Ordering::SeqCst);
        let withdrawn = follower_rx
            .recv_timeout(DEADLINE)
            .expect("the withdrawn follower is answered without waiting for the build");
        let message = withdrawn
            .expect_err("a withdrawn follower is cut, not answered")
            .to_string();
        assert!(message.contains("cause=cancelled"), "{message}");
        assert!(
            !message.contains("not in the project's symbols"),
            "a cut follower never reads as a complete absence: {message}"
        );
        assert_eq!(
            held.publications(),
            1,
            "the build is still at its one publication: the leader was not cancelled"
        );

        held.release();
        let leader_answer = leader
            .join()
            .expect("the leader does not panic")
            .expect("the leader is answered once the publication is released");
        assert_eq!(
            leader_answer["schema_version"], "cognicode.goal.find/v1",
            "{leader_answer}"
        );
        let locations = leader_answer["locations"]
            .as_array()
            .expect("the v1 answer lists its locations");
        assert_eq!(locations.len(), 1, "{leader_answer}");
        assert_eq!(locations[0]["name"], "callee", "{leader_answer}");
        follower.join().expect("the follower does not panic");
    });
    assert_eq!(held.publications(), 1, "the tree was parsed once");

    // The next query over the same session carries a healthy flag and
    // answers correctly in both contracts.
    let healthy = Arc::new(AtomicBool::new(false));
    let env = GoalEnvironment::new(&ws, Some(&cache))
        .with_session(&session)
        .with_cancellation(&healthy);

    let v2 = json!({"symbol": "callee"});
    let v2_answer = (goal.run)(&env, &v2).expect("the next declaration query answers");
    assert_eq!(
        v2_answer["schema_version"], "cognicode.goal.find/v2",
        "{v2_answer}"
    );
    let v2_locations = v2_answer["locations"]
        .as_array()
        .expect("the v2 answer lists its locations");
    assert_eq!(v2_locations.len(), 1, "{v2_answer}");
    assert_eq!(v2_locations[0]["name"], "callee", "{v2_answer}");

    let v1_answer = (goal.run)(&env, &v1).expect("the next graph query answers");
    assert_eq!(
        v1_answer["schema_version"], "cognicode.goal.find/v1",
        "{v1_answer}"
    );
    assert_eq!(v1_answer["graph_coverage_evaluated"], true, "{v1_answer}");
    let v1_locations = v1_answer["locations"]
        .as_array()
        .expect("the v1 answer lists its locations");
    assert_eq!(v1_locations.len(), 1, "{v1_answer}");
    assert_eq!(v1_locations[0]["name"], "callee", "{v1_answer}");
}
