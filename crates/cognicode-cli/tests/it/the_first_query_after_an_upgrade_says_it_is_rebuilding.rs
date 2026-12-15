//! The first query after an upgrade says it is rebuilding (CGH-284).
//!
//! ## The hole
//!
//! A version bump changes the producer key the snapshot declares —
//! version, release commit and source digest, which hashes the very
//! manifests the bump edits — so the first graph query after an upgrade
//! always rejects the snapshot it finds and pays a full rebuild. On a
//! large tree that is tens of seconds, and it was silent: the rejection
//! was a `tracing::warn!`, and the goal commands never install a tracing
//! subscriber, so `cognicode trace` stalled with nothing on either
//! channel.
//!
//! ## What is measured here
//!
//! The real binary, over a cache of its own:
//!
//! 1. A first-ever query (no snapshot on disk) rebuilds and announces
//!    nothing: there is no stranded cache to explain.
//! 2. The snapshot is then marked as another analyzer's —the version it
//!    declares rewritten at the same length, the simulation the core
//!    suite uses for a bump— and the next query announces the rebuild on
//!    stderr BEFORE answering, names both analyzers, and still answers
//!    exactly what the first query answered: the snapshot of another
//!    analyzer is not served as this one's, it is rebuilt.
//! 3. The query after that serves the rebuilt snapshot and announces
//!    nothing.
//!
//! The answer travels on stdout and the announcement on stderr, so a
//! consumer parsing stdout never sees the progress line, and a person at
//! a terminal sees both.

use crate::common;

use std::path::{Path, PathBuf};
use std::process::Command;

/// The line the binary prints when it rebuilds instead of serving.
const REBUILDING: &str = "Rebuilding the graph of ";

/// Runs `trace --symbol caller` in `dir` with `cache` as the cache, and
/// returns (stdout, stderr).
fn run_trace(dir: &Path, cache: &Path) -> (String, String) {
    let binary = common::binary_path("cognicode");
    let output = Command::new(&binary)
        .args(["trace", "--symbol", "caller"])
        .current_dir(dir)
        .env("XDG_CACHE_HOME", cache)
        .output()
        .unwrap_or_else(|e| panic!("failed to spawn {}: {e}", binary.display()));
    assert!(
        output.status.success(),
        "trace exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// A workspace with a caller and a callee, and the temporary root that
/// holds it and its cache.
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

/// The single snapshot file the product keeps for the workspace.
fn snapshot_file(cache: &Path) -> PathBuf {
    let dir = cache.join("cognicode");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("the cache holds the snapshot")
        .map(|entry| entry.expect("a cache entry").path())
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(
        entries.len(),
        1,
        "one workspace, one snapshot file: {entries:?}"
    );
    entries.pop().expect("one entry")
}

/// Marks the snapshot as another analyzer's: the version it declares,
/// rewritten digit by digit at the same length so the file stays
/// legible and only the identity changes. Returns the version it now
/// declares.
fn declare_another_version(snapshot: &Path) -> String {
    let version = common::workspace_version();
    let other: String = version
        .chars()
        .map(|c| if c.is_ascii_digit() { '9' } else { c })
        .collect();
    assert_ne!(other, version, "the simulated version has to be another");
    let bytes = std::fs::read(snapshot).expect("the snapshot is written");
    assert_eq!(
        bytes
            .windows(version.len())
            .filter(|window| *window == version.as_bytes())
            .count(),
        1,
        "the snapshot declares its producer's version exactly once; \
         marked twice it would not be one bump simulation"
    );
    let position = bytes
        .windows(version.len())
        .position(|window| window == version.as_bytes())
        .expect("the snapshot declares a version");
    let mut tampered = bytes;
    tampered[position..position + version.len()].copy_from_slice(other.as_bytes());
    std::fs::write(snapshot, tampered).expect("the snapshot is marked");
    other
}

#[test]
fn the_first_query_after_an_upgrade_says_it_is_rebuilding() {
    let (_root, workspace, cache) = workspace_with_root();
    let version = common::workspace_version();

    // 1. First-ever query: builds, answers, announces nothing.
    let (first_stdout, first_stderr) = run_trace(&workspace, &cache);
    assert!(
        first_stdout.contains("caller"),
        "the first query answers: {first_stdout}"
    );
    assert!(
        !first_stderr.contains(REBUILDING),
        "with no snapshot on disk there is no stranded cache to explain: {first_stderr}"
    );

    // 2. The snapshot now declares another analyzer —the upgrade—: the
    //    next query announces the rebuild on stderr, names both
    //    analyzers, and answers the same as the first query did.
    let other_version = declare_another_version(&snapshot_file(&cache));
    let (second_stdout, second_stderr) = run_trace(&workspace, &cache);
    assert_eq!(
        second_stdout, first_stdout,
        "the rebuilt answer is the first answer: another analyzer's \
         snapshot was not served as this one's"
    );
    assert!(
        second_stderr.contains(REBUILDING),
        "the rebuild is announced on stderr before the answer: {second_stderr}"
    );
    assert!(
        second_stderr.contains(&other_version),
        "the announcement names the analyzer that produced the snapshot: {second_stderr}"
    );
    assert!(
        second_stderr.contains(&version),
        "the announcement names this build: {second_stderr}"
    );
    assert!(
        second_stderr.contains("is not served"),
        "the announcement never claims the snapshot was served: {second_stderr}"
    );

    // 3. The rebuilt snapshot names this analyzer now: served, and
    //    announced nothing.
    let (third_stdout, third_stderr) = run_trace(&workspace, &cache);
    assert_eq!(third_stdout, first_stdout, "the served answer is the same");
    assert!(
        !third_stderr.contains(REBUILDING),
        "a served snapshot announces no rebuild: {third_stderr}"
    );
}
