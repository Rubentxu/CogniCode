//! The goal `pack` over the change of a real Git repository, with the
//! context delta of a session.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use super::*;

const LIB: &str = "pub fn parse(input: &str) -> u32 {\n    input.len() as u32\n}\n\npub fn run() -> u32 {\n    parse(\"x\")\n}\n";
/// The same file with another body: the lines of the declaration do not
/// move, so the declaration that did not change keeps its range.
const CHANGED: &str = "pub fn parse(input: &str) -> u32 {\n    input.trim().len() as u32\n}\n\npub fn run() -> u32 {\n    parse(\"x\")\n}\n";
/// The same file with another signature: the declaration the session holds
/// is not the one the code declares now.
const RESIGNED: &str = "pub fn parse(input: &str) -> u64 {\n    input.len() as u64\n}\n\npub fn run() -> u64 {\n    parse(\"x\")\n}\n";

fn git(repo: &Path, args: &[&str]) {
    let none = repo.join("no-git-configuration");
    let output = Command::new("git")
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", &none)
        .env("GIT_CONFIG_SYSTEM", &none)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(repo)
        .output()
        .expect("git is available");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write(repo: &Path, relative: &str, text: &str) {
    let path = repo.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    write(repo, "src/lib.rs", LIB);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "base"]);
    dir
}

fn run_pack(root: &Path, arguments: Value) -> Result<Value, String> {
    run(&GoalEnvironment::new(root, None), &arguments)
}

fn names(answer: &Value, field: &str) -> Vec<String> {
    answer["delta"][field]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_delta_sends_the_items_the_change_touched_and_keeps_the_rest() {
    let dir = project();
    let first = run_pack(
        dir.path(),
        json!({"symbols": ["parse"], "delta_session": "s1"}),
    )
    .unwrap();
    let state = first["state"].clone();
    assert!(state.is_object(), "answer: {first}");
    assert_eq!(state["session"], "s1");

    write(dir.path(), "src/lib.rs", CHANGED);
    let second = run_pack(
        dir.path(),
        json!({
            "symbols": ["parse"],
            "delta_session": "s1",
            "change_scope": "working_tree",
            "delta": state,
        }),
    )
    .unwrap();

    assert_eq!(names(&second, "changed"), vec!["parse".to_string()]);
    assert!(names(&second, "unchanged").contains(&"run".to_string()));
    assert!(names(&second, "removed").is_empty());
    // The item that changed travels with its body.
    let item = &second["items"][0];
    assert_eq!(item["name"], "parse");
    assert!(item["signature"].as_str().unwrap().contains("parse"));
    // The text of the delta names the two parts apart.
    let text = second["delta"]["text"].as_str().unwrap();
    assert!(text.contains("cacheable prefix:"));
    assert!(text.contains("volatile delta:"));
}

#[test]
fn a_body_change_keeps_the_projection_above_the_symbol() {
    let dir = project();
    let first = run_pack(
        dir.path(),
        json!({"symbols": ["parse"], "delta_session": "s1"}),
    )
    .unwrap();
    let state = first["state"].clone();

    write(dir.path(), "src/lib.rs", CHANGED);
    let second = run_pack(
        dir.path(),
        json!({
            "symbols": ["parse"],
            "delta_session": "s1",
            "change_scope": "working_tree",
            "delta": state,
        }),
    )
    .unwrap();

    let projection = &second["delta"]["projection"];
    assert_eq!(projection["outcome"], "preserved", "answer: {second}");
    // The levels that survive are the two upper ones, which are inferences
    // of the graph; the three lower ones are facts of the code and are read
    // again from the head.
    assert_eq!(projection["preserved_levels"], json!(["L3", "L4"]));
    assert_eq!(projection["recomputed_levels"], json!(["L0", "L1", "L2"]));
    // The report names what was preserved and what was recomputed: the
    // ladder of every symbol the session holds is the same, and the body of
    // the one that changed travels again.
    assert!(
        !projection["preserved"].as_array().unwrap().is_empty(),
        "answer: {second}"
    );
    assert!(projection["recomputed"].as_array().unwrap().is_empty());
    assert_eq!(names(&second, "changed"), vec!["parse".to_string()]);
    // The projection describes the snapshot the session held: it is stale
    // until the session is revalidated against the head.
    assert_eq!(projection["stale"], true);
}

#[test]
fn a_signature_change_does_not_keep_the_projection_above_the_symbol() {
    let dir = project();
    let first = run_pack(
        dir.path(),
        json!({"symbols": ["parse"], "delta_session": "s1"}),
    )
    .unwrap();
    let state = first["state"].clone();

    write(dir.path(), "src/lib.rs", RESIGNED);
    let second = run_pack(
        dir.path(),
        json!({
            "symbols": ["parse"],
            "delta_session": "s1",
            "change_scope": "working_tree",
            "delta": state,
        }),
    )
    .unwrap();

    let projection = &second["delta"]["projection"];
    assert_eq!(projection["outcome"], "recomputed", "answer: {second}");
    assert_eq!(projection["reason"], "signature_changed");
    // Nothing is published as preserved, and every level is built again.
    assert!(projection["preserved"].as_array().unwrap().is_empty());
    assert!(!projection["recomputed"].as_array().unwrap().is_empty());
    assert_eq!(
        projection["recomputed_levels"],
        json!(["L0", "L1", "L2", "L3", "L4"])
    );
}

#[test]
fn a_delta_of_another_session_is_refused() {
    let dir = project();
    let first = run_pack(
        dir.path(),
        json!({"symbols": ["parse"], "delta_session": "s1"}),
    )
    .unwrap();
    let state = first["state"].clone();

    write(dir.path(), "src/lib.rs", CHANGED);
    let refused = run_pack(
        dir.path(),
        json!({
            "symbols": ["parse"],
            "delta_session": "s2",
            "change_scope": "working_tree",
            "delta": state,
        }),
    )
    .expect_err("a delta is never used across sessions");

    assert!(refused.contains("session"), "refusal: {refused}");
}

#[test]
fn two_sessions_with_different_anchors_do_not_mix() {
    let dir = project();
    let one = run_pack(
        dir.path(),
        json!({"symbols": ["parse"], "delta_session": "s1"}),
    )
    .unwrap();
    let two = run_pack(
        dir.path(),
        json!({"symbols": ["run"], "delta_session": "s2"}),
    )
    .unwrap();

    let state_one = one["state"].clone();
    let state_two = two["state"].clone();
    assert_eq!(state_one["session"], "s1");
    assert_eq!(state_two["session"], "s2");
    assert_eq!(state_one["anchors"], json!(["parse"]));
    assert_eq!(state_two["anchors"], json!(["run"]));

    write(dir.path(), "src/lib.rs", CHANGED);
    // The state of one session is not the state of the other: the anchors
    // do not match, and the delta is refused.
    let refused = run_pack(
        dir.path(),
        json!({
            "symbols": ["run"],
            "delta_session": "s1",
            "change_scope": "working_tree",
            "delta": state_one,
        }),
    )
    .expect_err("a delta is never used across requests");

    assert!(refused.contains("anchors"), "refusal: {refused}");
}

#[test]
fn a_recompute_without_a_deliverable_body_is_not_counted_as_changed() {
    let dir = project();
    let first = run_pack(
        dir.path(),
        json!({"symbols": ["parse"], "delta_session": "s1"}),
    )
    .unwrap();
    let mut state = first["state"].clone();
    // A new analyzer turn over a state holding one item the head cannot
    // deliver (its file is intact, its name is gone from the evidence):
    // that recompute is pending, without a body.
    state["analyzer"] = json!("sha256:old-parser");
    let items = state["items"]
        .as_array_mut()
        .expect("the state holds items");
    assert!(!items.is_empty(), "answer: {first}");
    items[0]["id"] = json!("ghost:parse:99");
    items[0]["name"] = json!("ghost");

    let second = run_pack(
        dir.path(),
        json!({
            "symbols": ["parse"],
            "delta_session": "s1",
            "change_scope": "working_tree",
            "delta": state,
        }),
    )
    .unwrap();

    // AC3: no deliverable body, no changed content.
    assert!(
        !names(&second, "changed").contains(&"ghost".to_string()),
        "answer: {second}"
    );
    assert!(
        !names(&second, "removed").contains(&"ghost".to_string()),
        "answer: {second}"
    );
    let delivered = second["items"]
        .as_array()
        .expect("the answer carries items");
    assert!(
        delivered.iter().all(|item| item["name"] != "ghost"),
        "answer: {second}"
    );
    // The pending recompute is explicit in the notes, and the state at the
    // same transition keeps the old analyzer and the held ghost item.
    let notes = second["delta"]["notes"]
        .as_array()
        .expect("the delta carries notes");
    assert!(
        notes
            .iter()
            .any(|note| note.as_str().is_some_and(|note| note.contains("pending"))),
        "answer: {second}"
    );
    let next_state = &second["delta"]["state"];
    assert_eq!(
        next_state["analyzer"], "sha256:old-parser",
        "answer: {second}"
    );
    assert!(
        next_state["items"]
            .as_array()
            .expect("the next state holds items")
            .iter()
            .any(|item| item["name"] == "ghost"),
        "answer: {second}"
    );
}
