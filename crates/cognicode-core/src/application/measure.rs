//! Opt-in measurement counters for the FSQ-09 worktree-load essay.
//!
//! The module is inert unless the process was started with
//! `COGNICODE_MEASURE_LOG` pointing at a file path. In that mode it appends
//! one JSON line per observed event: `request_start`, `request_cancel` and
//! `request_end`. The `request_end` event carries the counter delta for the
//! request (graph-build constructor calls, source files read, pending
//! references evaluated by the build, allocations and allocated bytes).
//!
//! The counters are process-wide atomics. That is exact for one request in
//! flight (every CLI one-shot and the sequential MCP cells) and shared when
//! two requests overlap; the essay states that attribution limit. With the
//! variable unset the default behaviour is unchanged: every recorder is a
//! single relaxed-atomic branch that is false.
//!
//! Allocation counting additionally requires the binary to be built with
//! the `measure-alloc` feature, which declares
//! [`CountingAlloc`] as its global allocator. The flag is only armed by
//! [`init_from_env`], so an instrumented binary run without the
//! environment behaves like the shipped binary.

use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Environment variable naming the JSONL file measurement events go to.
pub const LOG_ENV: &str = "COGNICODE_MEASURE_LOG";
/// Environment variable that arms the counting global allocator (`1`).
pub const ALLOC_ENV: &str = "COGNICODE_MEASURE_ALLOC";

static LOGGING: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNTING: AtomicBool = AtomicBool::new(false);
static GRAPH_BUILDS: AtomicU64 = AtomicU64::new(0);
static FILES_READ: AtomicU64 = AtomicU64::new(0);
static PENDING_EVALUATED: AtomicU64 = AtomicU64::new(0);
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static LOG_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static LOG_LOCK: Mutex<()> = Mutex::new(());

/// Counter values read at one point in time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Calls to the graph-build constructor route.
    pub graph_builds: u64,
    /// Source files whose content was read by an observed route.
    pub files_read: u64,
    /// Pending references the build evaluated and reported.
    pub pending_evaluated: u64,
    /// Allocation requests observed while the counting allocator was armed.
    pub alloc_count: u64,
    /// Bytes requested by those allocations.
    pub alloc_bytes: u64,
}

impl Counters {
    fn delta(self, start: Counters) -> Counters {
        Counters {
            graph_builds: self.graph_builds.saturating_sub(start.graph_builds),
            files_read: self.files_read.saturating_sub(start.files_read),
            pending_evaluated: self
                .pending_evaluated
                .saturating_sub(start.pending_evaluated),
            alloc_count: self.alloc_count.saturating_sub(start.alloc_count),
            alloc_bytes: self.alloc_bytes.saturating_sub(start.alloc_bytes),
        }
    }

    fn to_json(self) -> Value {
        json!({
            "graph_builds": self.graph_builds,
            "files_read": self.files_read,
            "pending_evaluated": self.pending_evaluated,
            "alloc_count": self.alloc_count,
            "alloc_bytes": self.alloc_bytes,
        })
    }
}

/// Arms the instrumentation from the process environment.
///
/// `alloc_instrumented` is true when the binary was compiled with the
/// `measure-alloc` feature and declares [`CountingAlloc`]. It must run once
/// before any request, before worker threads spawn.
pub fn init_from_env(alloc_instrumented: bool) {
    let log = std::env::var_os(LOG_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let alloc_asked = std::env::var_os(ALLOC_ENV)
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    init_from_values(log, alloc_instrumented, alloc_asked);
}

/// Applies one configuration to the process-wide observability state.
///
/// init_from_env is the production caller; the unit tests call it with an
/// explicit configuration so the gating can be exercised without depending
/// on the process environment.
fn init_from_values(log: Option<PathBuf>, alloc_instrumented: bool, alloc_asked: bool) {
    let (path, logging) = match log {
        Some(path) => (Some(path), true),
        None => (None, false),
    };
    *lock_log_path() = path;
    LOGGING.store(logging, Ordering::Relaxed);
    ALLOC_COUNTING.store(
        alloc_instrumented && alloc_asked && logging,
        Ordering::Relaxed,
    );
}

fn lock_log_path() -> std::sync::MutexGuard<'static, Option<PathBuf>> {
    LOG_PATH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether request logging is armed.
#[inline]
pub fn is_enabled() -> bool {
    LOGGING.load(Ordering::Relaxed)
}

/// Whether the counting allocator is armed.
#[inline]
pub fn is_alloc_counting() -> bool {
    ALLOC_COUNTING.load(Ordering::Relaxed)
}

/// Records one graph-build constructor call.
#[inline]
pub fn record_graph_build() {
    if LOGGING.load(Ordering::Relaxed) {
        GRAPH_BUILDS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Records `count` source files read.
#[inline]
pub fn record_files_read(count: u64) {
    if count > 0 && LOGGING.load(Ordering::Relaxed) {
        FILES_READ.fetch_add(count, Ordering::Relaxed);
    }
}

/// Records one source file read.
#[inline]
pub fn record_file_read() {
    record_files_read(1);
}

/// Records pending references evaluated by a build.
#[inline]
pub fn record_pending_evaluated(count: u64) {
    if count > 0 && LOGGING.load(Ordering::Relaxed) {
        PENDING_EVALUATED.fetch_add(count, Ordering::Relaxed);
    }
}

/// Records one allocation request of `bytes` bytes.
#[inline]
pub fn record_alloc(bytes: usize) {
    if ALLOC_COUNTING.load(Ordering::Relaxed) {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

/// A snapshot of every process-wide counter.
pub fn snapshot() -> Counters {
    Counters {
        graph_builds: GRAPH_BUILDS.load(Ordering::Relaxed),
        files_read: FILES_READ.load(Ordering::Relaxed),
        pending_evaluated: PENDING_EVALUATED.load(Ordering::Relaxed),
        alloc_count: ALLOC_COUNT.load(Ordering::Relaxed),
        alloc_bytes: ALLOC_BYTES.load(Ordering::Relaxed),
    }
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
}

/// Appends one event line to the configured log, when logging is armed.
pub fn append_event(event: &Value) {
    let Some(path) = lock_log_path().clone() else {
        return;
    };
    let Ok(line) = serde_json::to_string(event) else {
        return;
    };
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    let _guard = LOG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = file.write_all(line.as_bytes());
    let _ = file.write_all(b"\n");
}

/// The guard of one observed request: writes its start and waits for
/// [`RequestGuard::finish`] (or its drop) to write the end event.
pub struct RequestGuard {
    active: bool,
    id: Option<Value>,
    tool: String,
    started_ns: u64,
    start: Counters,
}

impl RequestGuard {
    /// Opens a request observation, writing `request_start` immediately.
    pub fn begin(id: Option<Value>, tool: &str) -> Self {
        if !LOGGING.load(Ordering::Relaxed) {
            return Self {
                active: false,
                id: None,
                tool: String::new(),
                started_ns: 0,
                start: Counters::default(),
            };
        }
        // The start event is emitted before the counter snapshot: the
        // allocation done to write it belongs to the essay, not to the
        // work the request is charged with.
        let started_ns = now_ns();
        append_event(&json!({
            "event": "request_start",
            "id": id,
            "tool": tool,
            "pid": std::process::id(),
            "t_ns": started_ns,
        }));
        let start = snapshot();
        Self {
            active: true,
            id,
            tool: tool.to_string(),
            started_ns,
            start,
        }
    }

    /// Closes the request observation with its outcome and counter delta.
    pub fn finish(mut self, outcome: &str, cancelled: bool) {
        self.write(outcome, cancelled);
        self.active = false;
    }

    fn write(&self, outcome: &str, cancelled: bool) {
        if !self.active {
            return;
        }
        // The delta is taken before serialising the event: the logging write
        // itself is not part of the work measured for this request.
        let end = snapshot();
        let delta = end.delta(self.start);
        let ended_ns = now_ns();
        append_event(&json!({
            "event": "request_end",
            "id": self.id,
            "tool": self.tool,
            "pid": std::process::id(),
            "t_ns": ended_ns,
            "elapsed_ns": ended_ns.saturating_sub(self.started_ns),
            "outcome": outcome,
            "cancelled_flag": cancelled,
            "alloc_instrumented": ALLOC_COUNTING.load(Ordering::Relaxed),
            "counters": delta.to_json(),
        }));
    }
}

impl Drop for RequestGuard {
    fn drop(&mut self) {
        if self.active {
            self.write("unfinished", false);
            self.active = false;
        }
    }
}

/// Starts observing one request. With logging disabled it is a no-op guard.
pub fn begin_request(id: Option<Value>, tool: &str) -> RequestGuard {
    RequestGuard::begin(id, tool)
}

/// Records an inbound cancellation notification and whether it matched a
/// live request.
pub fn record_cancel(id: Value, matched: bool) {
    if !LOGGING.load(Ordering::Relaxed) {
        return;
    }
    append_event(&json!({
        "event": "request_cancel",
        "id": id,
        "matched": matched,
        "pid": std::process::id(),
        "t_ns": now_ns(),
    }));
}

/// A pass-through allocator that counts allocation requests when armed.
///
/// It is only installed as the global allocator by binaries built with the
/// `measure-alloc` feature; without the environment variable it delegates
/// every operation to [`System`] with one relaxed-atomic flag check.
pub struct CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_alloc(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record_alloc(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record_alloc(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn lock_test() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn reset() {
        init_from_values(None, false, false);
        GRAPH_BUILDS.store(0, Ordering::Relaxed);
        FILES_READ.store(0, Ordering::Relaxed);
        PENDING_EVALUATED.store(0, Ordering::Relaxed);
        ALLOC_COUNT.store(0, Ordering::Relaxed);
        ALLOC_BYTES.store(0, Ordering::Relaxed);
    }

    fn read_events(path: &Path) -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("event json"))
            .collect()
    }

    fn with_env<R>(log: Option<&Path>, alloc: Option<&str>, body: impl FnOnce() -> R) -> R {
        let saved_log = std::env::var_os(LOG_ENV);
        let saved_alloc = std::env::var_os(ALLOC_ENV);
        unsafe {
            match log {
                Some(path) => std::env::set_var(LOG_ENV, path),
                None => std::env::remove_var(LOG_ENV),
            }
            match alloc {
                Some(value) => std::env::set_var(ALLOC_ENV, value),
                None => std::env::remove_var(ALLOC_ENV),
            }
        }
        let result = body();
        unsafe {
            match saved_log {
                Some(value) => std::env::set_var(LOG_ENV, value),
                None => std::env::remove_var(LOG_ENV),
            }
            match saved_alloc {
                Some(value) => std::env::set_var(ALLOC_ENV, value),
                None => std::env::remove_var(ALLOC_ENV),
            }
        }
        result
    }

    #[test]
    fn init_without_env_is_inert_and_creates_no_file() {
        let _lock = lock_test();
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let untouched = dir.path().join("never.jsonl");
        // A guard created while disabled writes nothing anywhere.
        with_env(None, None, || {
            init_from_env(true);
            assert!(!is_enabled());
            assert!(!is_alloc_counting());
            let guard = begin_request(Some(json!(1)), "find");
            record_graph_build();
            record_files_read(4);
            record_alloc(128);
            guard.finish("ok", false);
        });
        assert!(!is_enabled());
        assert!(!is_alloc_counting());
        assert!(!untouched.exists());
        assert_eq!(read_events(&untouched).len(), 0);
        reset();
    }

    #[test]
    fn init_with_log_env_emits_start_and_end_with_counter_delta() {
        let _lock = lock_test();
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("measure.jsonl");
        assert!(
            !log.exists(),
            "configuring must not create the log by itself"
        );
        with_env(Some(&log), None, || {
            init_from_env(false);
            assert!(is_enabled());
            assert!(!is_alloc_counting());
            assert!(!log.exists(), "only an event creates the log file");
            let guard = begin_request(Some(json!(7)), "find");
            record_graph_build();
            record_files_read(3);
            record_pending_evaluated(2);
            record_alloc(64);
            guard.finish("ok", false);
        });
        let events = read_events(&log);
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(events[0]["event"], "request_start");
        assert_eq!(events[0]["id"], json!(7));
        assert_eq!(events[0]["tool"], "find");
        assert_eq!(events[1]["event"], "request_end");
        assert_eq!(events[1]["outcome"], "ok");
        assert_eq!(events[1]["cancelled_flag"], false);
        assert_eq!(events[1]["alloc_instrumented"], false);
        assert_eq!(events[1]["counters"]["graph_builds"], 1);
        assert_eq!(events[1]["counters"]["files_read"], 3);
        assert_eq!(events[1]["counters"]["pending_evaluated"], 2);
        assert_eq!(events[1]["counters"]["alloc_count"], 0);
        assert_eq!(events[1]["counters"]["alloc_bytes"], 0);
        reset();
    }

    #[test]
    fn dropping_a_guard_records_an_unfinished_request() {
        let _lock = lock_test();
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("measure.jsonl");
        with_env(Some(&log), None, || {
            init_from_env(false);
            let guard = begin_request(Some(json!("req-9")), "trace");
            drop(guard);
        });
        let events = read_events(&log);
        let end = events
            .iter()
            .find(|event| event["event"] == "request_end")
            .expect("end event");
        assert_eq!(end["outcome"], "unfinished");
        assert_eq!(end["id"], json!("req-9"));
        reset();
    }

    #[test]
    fn allocation_counting_is_gated_by_environment_and_feature_flag() {
        let _lock = lock_test();
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("measure.jsonl");
        // Not instrumented: asked but no feature flag declared.
        with_env(Some(&log), Some("1"), || {
            init_from_env(false);
            assert!(!is_alloc_counting());
            let guard = begin_request(Some(json!(1)), "find");
            record_alloc(128);
            guard.finish("ok", false);
        });
        let events = read_events(&log);
        let end = events
            .iter()
            .find(|event| event["event"] == "request_end")
            .expect("end event");
        assert_eq!(end["alloc_instrumented"], false);
        assert_eq!(end["counters"]["alloc_count"], 0);

        // Instrumented but not asked: allocations are still not counted.
        reset();
        let log2 = dir.path().join("measure2.jsonl");
        with_env(Some(&log2), None, || {
            init_from_env(true);
            assert!(!is_alloc_counting());
            let guard = begin_request(Some(json!(2)), "find");
            record_alloc(128);
            guard.finish("ok", false);
        });
        let events = read_events(&log2);
        let end = events
            .iter()
            .find(|event| event["event"] == "request_end")
            .expect("end event");
        assert_eq!(end["alloc_instrumented"], false);
        assert_eq!(end["counters"]["alloc_count"], 0);

        // Instrumented and asked: only allocations inside the request count.
        reset();
        let log3 = dir.path().join("measure3.jsonl");
        with_env(Some(&log3), Some("1"), || {
            init_from_env(true);
            assert!(is_alloc_counting());
            let guard = begin_request(Some(json!(3)), "find");
            record_alloc(100);
            record_alloc(28);
            guard.finish("ok", false);
        });
        let events = read_events(&log3);
        let end = events
            .iter()
            .find(|event| event["event"] == "request_end")
            .expect("end event");
        assert_eq!(end["alloc_instrumented"], true);
        assert_eq!(end["counters"]["alloc_count"], 2);
        assert_eq!(end["counters"]["alloc_bytes"], 128);
        reset();
    }

    #[test]
    fn request_counter_delta_is_isolated_per_request() {
        let _lock = lock_test();
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("measure.jsonl");
        with_env(Some(&log), None, || {
            init_from_env(false);
            let first = begin_request(Some(json!(1)), "find");
            record_files_read(5);
            record_cancel(json!(1), true);
            first.finish("cancelled", true);
            let second = begin_request(Some(json!(2)), "trace");
            record_graph_build();
            second.finish("ok", false);
        });
        let events = read_events(&log);
        assert_eq!(events.len(), 5, "{events:?}");
        assert_eq!(events[1]["event"], "request_cancel");
        assert_eq!(events[1]["matched"], true);
        let ends: Vec<&Value> = events
            .iter()
            .filter(|event| event["event"] == "request_end")
            .collect();
        assert_eq!(ends[0]["counters"]["files_read"], 5);
        assert_eq!(ends[0]["counters"]["graph_builds"], 0);
        assert_eq!(ends[0]["outcome"], "cancelled");
        assert_eq!(ends[1]["counters"]["files_read"], 0);
        assert_eq!(ends[1]["counters"]["graph_builds"], 1);
        reset();
    }

    #[test]
    fn counter_recorders_are_inert_while_disabled() {
        let _lock = lock_test();
        reset();
        let before = snapshot();
        record_graph_build();
        record_files_read(9);
        record_file_read();
        record_pending_evaluated(3);
        record_alloc(64);
        let after = snapshot();
        assert_eq!(before, after);
    }
}
