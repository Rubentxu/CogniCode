//! The `graph` subcommands ask about one declaration by qualified id.
//!
//! `hierarchy`, `trace-path` and `impact` take a name or the id `find`
//! publishes (`--symbol-id`, `--from-id`/`--to-id`): a name several
//! declarations carry keeps being refused with its candidates, and an
//! id names one declaration among homonyms directly. `on-demand` is
//! the documented exception: it resolves by name over its own index
//! and does not refuse homonyms.

use std::path::Path;
use std::process::{Command, Output};

use crate::common;

/// Runs the binary against `project` as cwd and returns its output.
fn run(project: &Path, args: &[&str]) -> Output {
    let cache = common::isolated_cache();
    Command::new(common::binary_path("cognicode"))
        .args(["--format", "json"])
        .args(args)
        .env("XDG_CACHE_HOME", cache.path())
        .current_dir(project)
        .output()
        .expect("run cognicode")
}

/// The ids `find` publishes for a name, read from its JSON answer.
fn find_ids(project: &Path, symbol: &str) -> Vec<String> {
    let cache = common::isolated_cache();
    let out = Command::new(common::binary_path("cognicode"))
        .args(["find", "--symbol", symbol, "--format", "json"])
        .env("XDG_CACHE_HOME", cache.path())
        .current_dir(project)
        .output()
        .expect("run cognicode find");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "find failed: {stdout}");
    let value: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("find answers with JSON");
    value["result"]["locations"]
        .as_array()
        .expect("locations is an array")
        .iter()
        .filter_map(|location| location["id"].as_str().map(str::to_string))
        .collect()
}

/// Two Kotlin mains, each calling a leaf only its own file declares.
fn kotlin_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/AMain.kt"),
        "package demo\n\nfun main() {\n    alphaLeaf()\n}\n\nfun alphaLeaf() {\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("src/BMain.kt"),
        "package demo\n\nfun main() {\n    betaLeaf()\n}\n\nfun betaLeaf() {\n}\n",
    )
    .unwrap();
    dir
}

fn main_id(project: &Path, file: &str) -> String {
    find_ids(project, "main")
        .into_iter()
        .find(|id| id.contains(file))
        .unwrap_or_else(|| panic!("a main declared in {file}"))
}

#[test]
fn hierarchy_by_qualified_id_answers_for_one_homonym() {
    let dir = kotlin_project();
    let b_main = main_id(dir.path(), "BMain");

    // The single bare argument after --symbol-id is the directory.
    // It is passed absolute, the same form `find` publishes ids in:
    // an id names its declaration in the graph built over that path.
    let project = dir.path().to_string_lossy().into_owned();
    let out = run(
        dir.path(),
        &["graph", "hierarchy", "--symbol-id", &b_main, &project],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        out.status.success(),
        "hierarchy by id failed: {stdout} {stderr}"
    );
    let value: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("hierarchy answers with JSON");
    assert_eq!(
        value["kind"], "hierarchy",
        "the answer is a hierarchy: {stdout}"
    );
    assert!(
        value["root_file"]
            .as_str()
            .is_some_and(|f| f.contains("BMain")),
        "the root is B's main: {stdout}"
    );
    assert!(stdout.contains("betaLeaf"), "B main's callee: {stdout}");
    assert!(
        !stdout.contains("alphaLeaf"),
        "A main's callee must not appear: {stdout}"
    );
}

#[test]
fn hierarchy_by_name_still_refuses_the_homonym_with_its_candidates() {
    let dir = kotlin_project();

    let out = run(dir.path(), &["graph", "hierarchy", "main", "."]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        !out.status.success(),
        "an ambiguous name exited 0: {stdout}"
    );
    assert!(
        stderr.contains("Ambiguous") && stderr.contains("AMain") && stderr.contains("BMain"),
        "the refusal must name both candidates: {stderr}"
    );
}

#[test]
fn name_and_id_together_are_refused_as_one_target() {
    let dir = kotlin_project();
    let b_main = main_id(dir.path(), "BMain");

    let out = run(
        dir.path(),
        &["graph", "hierarchy", "main", "--symbol-id", &b_main, "."],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(!out.status.success(), "two targets exited 0");
    assert!(
        stderr.contains("takes one target"),
        "the refusal names the one-target rule: {stderr}"
    );
}

#[test]
fn hierarchy_without_a_target_is_refused() {
    let dir = kotlin_project();

    let out = run(dir.path(), &["graph", "hierarchy"]);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(!out.status.success(), "no target exited 0");
    assert!(
        stderr.contains("takes one target"),
        "the refusal names the one-target rule: {stderr}"
    );
}

/// A found trace-path, not a not-found document that merely echoes
/// the ids it was asked about: the kind says which answer it is, and
/// the hops are the declarations the path walked.
fn the_path_was_found(stdout_json: &[u8], stdout: &str) {
    let value: serde_json::Value =
        serde_json::from_slice(stdout_json).expect("trace-path answers with JSON");
    assert_eq!(
        value["kind"], "trace_path_found",
        "a path was found, not echoed: {stdout}"
    );
    let hops = value["hops"].as_array().expect("hops is an array");
    assert_eq!(hops.len(), 2, "main calls alphaLeaf directly: {stdout}");
    assert_eq!(hops[0]["name"], "main", "the path starts at main: {stdout}");
    assert!(
        hops[0]["file"]
            .as_str()
            .is_some_and(|f| f.contains("AMain")),
        "the path starts at A main: {stdout}"
    );
    assert_eq!(
        hops[1]["name"], "alphaLeaf",
        "the path ends at alphaLeaf: {stdout}"
    );
}

#[test]
fn trace_path_by_qualified_ids_finds_the_path_between_homonyms() {
    let dir = kotlin_project();
    let a_main = main_id(dir.path(), "AMain");
    let alpha = find_ids(dir.path(), "alphaLeaf");
    assert_eq!(alpha.len(), 1, "one alphaLeaf: {alpha:?}");

    let project = dir.path().to_string_lossy().into_owned();
    let out = run(
        dir.path(),
        &[
            "graph",
            "trace-path",
            "--from-id",
            &a_main,
            "--to-id",
            &alpha[0],
            &project,
        ],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        out.status.success(),
        "trace-path by ids failed: {stdout} {stderr}"
    );
    the_path_was_found(&out.stdout, &stdout);
}

#[test]
fn impact_by_qualified_id_names_only_its_own_caller() {
    let dir = kotlin_project();
    let alpha = find_ids(dir.path(), "alphaLeaf");
    assert_eq!(alpha.len(), 1, "one alphaLeaf: {alpha:?}");

    let project = dir.path().to_string_lossy().into_owned();
    let out = run(
        dir.path(),
        &["graph", "impact", "--symbol-id", &alpha[0], &project],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        out.status.success(),
        "impact by id failed: {stdout} {stderr}"
    );
    assert!(
        stdout.contains("AMain"),
        "the caller of this alphaLeaf is in AMain: {stdout}"
    );
}

#[test]
fn on_demand_does_not_refuse_a_homonym_by_name() {
    // Documented exception: on-demand resolves the root by name over
    // its own index (first location found) and never refuses. This
    // pins that semantics so changing it is a decision, not drift.
    let dir = kotlin_project();

    let out = run(dir.path(), &["graph", "on-demand", "main", "."]);

    assert!(out.status.success(), "on-demand refused a homonym");
}
