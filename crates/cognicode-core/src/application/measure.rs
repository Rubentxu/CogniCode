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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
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
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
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
    if let Some(path) = std::env::var_os(LOG_ENV).filter(|value| !value.is_empty()) {
        let _ = LOG_PATH.set(PathBuf::from(path));
        LOGGING.store(true, Ordering::Relaxed);
    }
    let alloc_asked = std::env::var_os(ALLOC_ENV)
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    if alloc_instrumented && alloc_asked && LOGGING.load(Ordering::Relaxed) {
        ALLOC_COUNTING.store(true, Ordering::Relaxed);
    }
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
    let Some(path) = LOG_PATH.get() else {
        return;
    };
    let Ok(line) = serde_json::to_string(event) else {
        return;
    };
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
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
        let start = snapshot();
        let started_ns = now_ns();
        append_event(&json!({
            "event": "request_start",
            "id": id,
            "tool": tool,
            "pid": std::process::id(),
            "t_ns": started_ns,
        }));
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
        append_event(&json!({
            "event": "request_end",
            "id": self.id,
            "tool": self.tool,
            "pid": std::process::id(),
            "t_ns": now_ns(),
            "elapsed_ns": now_ns().saturating_sub(self.started_ns),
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
