//! The `compare` goal over the real MCP wire.
//!
//! The goal is implemented once and the CLI and the MCP share it. What this
//! file pins is what an MCP client sees:
//!
//! 1. **A success is data, and only data, on stdout.** Every line the server
//!    writes parses as JSON-RPC; the harness fails on any prose line.
//! 2. **The answer names its evidence**: both revisions, the producer, the
//!    coverage, and why impact and reuse were not evaluated.
//! 3. **A comparison that cannot be made is a failure** (`isError: true`),
//!    never an empty comparison that reads as "nothing changed".
//! 4. **The dispatch deadline can cut the goal.** The goal does blocking Git
//!    work; running it on the async worker made the deadline unobservable.

use crate::common::McpSession;
use cognicode_core::application::revision_snapshots::RevisionSnapshotStore;
use cognicode_core::interface::mcp::error::{ErrorKind, InterfaceError};
use cognicode_core::interface::mcp::handlers::HandlerContext;
use cognicode_mcp::rmcp_adapter::call_tool_handler_with_window;
use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn git(root: &Path, args: &[&str]) -> String {
    let no_configuration = root.join("no-git-configuration");
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &no_configuration)
        .env("GIT_CONFIG_SYSTEM", &no_configuration)
        .output()
        .expect("git is installed");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git prints UTF-8")
}

/// A repository with two commits that change `src.rs`.
fn repository_with_two_commits() -> (tempfile::TempDir, String) {
    let directory = tempfile::tempdir().expect("repository");
    let root = directory.path();
    git(root, &["init", "--quiet"]);
    git(root, &["config", "user.name", "CogniCode tests"]);
    git(root, &["config", "user.email", "tests@example.invalid"]);
    std::fs::write(root.join("src.rs"), "fn first() {}\n").expect("base source");
    git(root, &["add", "src.rs"]);
    git(root, &["commit", "--quiet", "-m", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]).trim().to_string();
    std::fs::write(root.join("src.rs"), "fn second() {}\n").expect("candidate source");
    git(root, &["add", "src.rs"]);
    git(root, &["commit", "--quiet", "-m", "candidate"]);
    (directory, base)
}

/// `compare` through a server with a cache of its own.
async fn compare_over_the_wire(workspace: &Path, base: &str, head: &str) -> Value {
    let session = McpSession::spawn_with_flags(workspace, &["--profile", "full"])
        .await
        .expect("spawn");
    ask_compare(session, base, head).await
}

/// `compare` through a server that keeps what it derives in `cache`.
async fn compare_over_the_wire_in(workspace: &Path, cache: &Path, base: &str, head: &str) -> Value {
    let session = McpSession::spawn_with_cache_and_flags(workspace, cache, &["--profile", "full"])
        .await
        .expect("spawn");
    ask_compare(session, base, head).await
}

async fn ask_compare(mut session: McpSession, base: &str, head: &str) -> Value {
    let response = session
        .request(
            "tools/call",
            json!({"name": "compare", "arguments": {"base_ref": base, "head_ref": head}}),
        )
        .await
        .expect("tools/call");
    session.shutdown().await;
    response
}

fn text(response: &Value) -> String {
    response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn a_comparison_answers_with_its_evidence_and_nothing_else_on_stdout() {
    let (repository, base) = repository_with_two_commits();
    let cache = tempfile::tempdir().expect("cache");

    let response = compare_over_the_wire_in(repository.path(), cache.path(), &base, "HEAD").await;

    assert_eq!(
        response["result"]["isError"].as_bool(),
        Some(false),
        "a comparison that could be made is not a failure: {response}"
    );
    let answer: Value = serde_json::from_str(&text(&response)).expect("the answer is JSON");
    assert_eq!(answer["producer"], "git");
    assert_eq!(answer["base"]["requested_ref"], base.as_str());
    assert_eq!(answer["candidate"]["requested_ref"], "HEAD");
    assert_ne!(answer["base"]["revision"], answer["candidate"]["revision"]);
    assert_eq!(answer["coverage"]["changed_paths"], 1);
    assert_eq!(answer["changes"][0]["path"], "src.rs");
    assert_eq!(answer["changes"][0]["kind"], "modified");
    // The impact is computed from produced revision facts. The server names a
    // cache, so the detector run over the base revision wrote its read-set
    // and reuse is a real verdict, one per detector that writes a read-set:
    //
    // - `structure.function_definition` read the function that was renamed,
    //   so its work is affected and must run again;
    // - `structure.type_definition` reads the definitions of a type, and the
    //   trusted boundary of that detector names the type kinds, so the
    //   renamed function is proven outside its projection and its work is
    //   unaffected;
    // - `infrastructure.unprotected_s3_bucket` records no boundary at all, so
    //   it cannot be proven that the added definition is outside it, and
    //   `configuration.unused_helm_value` — which reads the chart values of
    //   the tree and writes a read-set too — cannot either.
    assert_eq!(answer["impact_status"], "evaluated");
    assert_eq!(
        answer["work_reuse_status"], "partial",
        "the detectors cannot prove the added definition unread: {}",
        answer["work_reuse_reason"]
    );
    assert_eq!(answer["work_reuse"]["affected"], 1);
    assert_eq!(answer["work_reuse"]["unknown"], 2);
    assert_eq!(answer["work_reuse"]["unaffected"], 1);
    let verdicts: Vec<(&str, &str)> = answer["work_reuse"]["works"]
        .as_array()
        .expect("one verdict per detector that wrote a read-set")
        .iter()
        .map(|work| {
            (
                work["work"].as_str().expect("work"),
                work["disposition"].as_str().expect("disposition"),
            )
        })
        .collect();
    assert_eq!(
        verdicts,
        [
            ("configuration.unused_helm_value", "unknown"),
            ("infrastructure.unprotected_s3_bucket", "unknown"),
            ("structure.function_definition", "affected"),
            ("structure.type_definition", "unaffected"),
        ],
        "{answer}"
    );
    // The renamed function the detector read forces a re-run on the head, and
    // the answer says so instead of presenting the base findings as current.
    let heads = answer["head_findings"]
        .as_array()
        .expect("one per detector");
    assert_eq!(heads.len(), 4, "{answer}");
    assert_eq!(heads[0]["detector"], "structure.function_definition");
    assert_eq!(heads[0]["reuse"], "rerun", "{answer}");
    assert_eq!(heads[0]["findings"][0]["file"], "src.rs");
    assert_eq!(heads[1]["detector"], "structure.type_definition");
    assert_eq!(
        heads[1]["reuse"], "reused",
        "the renamed function is a function, and the type detector reads types: {answer}"
    );
    assert_eq!(heads[2]["detector"], "infrastructure.unprotected_s3_bucket");
    assert_ne!(
        heads[2]["reuse"], "reused",
        "a fact was added that the bucket detector could not have read: {answer}"
    );
    assert_eq!(heads[3]["detector"], "configuration.unused_helm_value");
    assert_ne!(
        heads[3]["reuse"], "reused",
        "a fact was added that the Helm detector could not have read: {answer}"
    );
    // What the answer says it persisted is on disk, in the cache the server
    // was given and nowhere else.
    assert_eq!(answer["revision_facts"]["persisted"], true, "{answer}");
    let canonical = repository.path().canonicalize().expect("canonical root");
    let snapshots = RevisionSnapshotStore::for_workspace(cache.path(), &canonical);
    assert_eq!(
        snapshot_files(snapshots.root()),
        2,
        "one snapshot per compared revision"
    );
}

/// The `.snap` files directly under `dir`: the revision snapshots, apart
/// from the per-file fact objects that live in a subdirectory.
fn snapshot_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "snap"))
                .count()
        })
        .unwrap_or(0)
}

#[tokio::test]
async fn a_workspace_that_is_not_a_repository_answers_as_a_failure() {
    let workspace = tempfile::tempdir().expect("workspace");

    let response = compare_over_the_wire(workspace.path(), "HEAD~1", "HEAD").await;

    assert_eq!(
        response["result"]["isError"].as_bool(),
        Some(true),
        "no repository means no comparison, not an empty one: {response}"
    );
    assert!(
        text(&response).contains("cannot"),
        "the failure says what could not be done: {}",
        text(&response)
    );
}

#[tokio::test]
async fn a_revision_that_does_not_exist_answers_as_a_failure() {
    let (repository, base) = repository_with_two_commits();

    let response = compare_over_the_wire(repository.path(), &base, "no-such-ref").await;

    assert_eq!(
        response["result"]["isError"].as_bool(),
        Some(true),
        "an unknown revision is not an empty comparison: {response}"
    );
    assert!(
        text(&response).contains("cannot resolve candidate revision"),
        "the failure names the revision that failed: {}",
        text(&response)
    );
}

#[tokio::test]
async fn two_unrelated_histories_answer_as_a_failure() {
    let (repository, base) = repository_with_two_commits();
    let root = repository.path();
    git(root, &["checkout", "--quiet", "--orphan", "island"]);
    git(root, &["rm", "-rf", "--quiet", "."]);
    std::fs::write(root.join("island.rs"), "fn island() {}\n").expect("island source");
    git(root, &["add", "island.rs"]);
    git(root, &["commit", "--quiet", "-m", "island"]);

    let response = compare_over_the_wire(root, &base, "island").await;

    assert_eq!(
        response["result"]["isError"].as_bool(),
        Some(true),
        "histories without a common ancestor are not comparable as a diff: {response}"
    );
}

/// The dispatch deadline cuts a `compare` call.
///
/// The goal runs blocking Git work. On the async worker the deadline cannot
/// be observed, so the call answered late, with its result, as if the window
/// had been respected.
#[tokio::test]
async fn the_dispatch_deadline_cuts_a_comparison() {
    let (repository, base) = repository_with_two_commits();
    let ctx = HandlerContext::builder()
        .with_working_dir(repository.path().to_path_buf())
        .build();
    let request = CallToolRequestParams::new("compare".to_string()).with_arguments(
        json!({"base_ref": base, "head_ref": "HEAD"})
            .as_object()
            .cloned()
            .unwrap_or_default(),
    );

    let outcome: Result<String, InterfaceError> =
        call_tool_handler_with_window(&ctx, request, Some(Duration::from_nanos(1))).await;

    let error = outcome.expect_err("the deadline cuts a comparison that outlives it");
    assert_eq!(
        error.kind(),
        ErrorKind::Timeout,
        "the call was cut by the deadline and the answer says another thing: {error}"
    );
}
