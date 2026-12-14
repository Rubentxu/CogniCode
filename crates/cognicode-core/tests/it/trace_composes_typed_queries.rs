//! The `trace` goal composes one typed query over the project graph:
//! lookup, expand, filter and top-k under a budget. These tests drive the
//! goal over a real tree and read what it publishes: the rows, the plan it
//! ran, what it spent and whether the answer is complete.

#![cfg(unix)]

use cognicode_core::interface::cursor::CursorContext;
use cognicode_core::interface::goals::GoalEnvironment;
use cognicode_core::interface::goals::trace::{self, GoalTrace, TraceDirection, TraceLimits};
use cognicode_core::interface::hateoas::envelope_for;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
    std::fs::write(path, contents).expect("the file is written");
}

/// A tree where `target` is called from two modules and from itself through
/// a cycle (`ping` and `pong`), and where `twin` is declared twice.
fn tree() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_path_buf();
    write(
        &root.join("src/lib.rs"),
        "pub mod api;\npub mod jobs;\npub fn target() -> u32 {\n    1\n}\n",
    );
    write(
        &root.join("src/api/mod.rs"),
        "pub fn from_api() -> u32 {\n    crate::target()\n}\n\
         pub fn also_from_api() -> u32 {\n    crate::target()\n}\n",
    );
    write(
        &root.join("src/jobs/mod.rs"),
        "pub fn from_jobs() -> u32 {\n    crate::target()\n}\n\
         pub fn ping(n: u32) -> u32 {\n    pong(n)\n}\n\
         pub fn pong(n: u32) -> u32 {\n    ping(n)\n}\n",
    );
    write(
        &root.join("src/one.rs"),
        "pub fn twin() -> u32 {\n    1\n}\n",
    );
    write(
        &root.join("src/two.rs"),
        "pub fn twin() -> u32 {\n    2\n}\n",
    );
    (dir, root)
}

fn run(root: &Path, symbol: &str, direction: &str, depth: u32, limits: &TraceLimits) -> GoalTrace {
    trace::trace(
        &GoalEnvironment::new(root, None),
        symbol,
        TraceDirection::parse(direction).expect("a side the tests name is a side"),
        depth,
        limits,
    )
    .expect("the goal answers")
}

fn names(answer: &GoalTrace) -> Vec<String> {
    let mut names: Vec<String> = answer.entries.iter().map(|e| e.name.clone()).collect();
    names.sort();
    names
}

#[test]
fn a_module_filter_keeps_only_the_callers_of_that_module() {
    let (_tmp, root) = tree();
    let limits = TraceLimits {
        module: Some("api".into()),
        ..TraceLimits::default()
    };

    let answer = run(&root, "target", "callers", 1, &limits);

    assert_eq!(names(&answer), ["also_from_api", "from_api"]);
    assert_eq!(answer.status, "complete");
}

#[test]
fn top_k_lists_the_best_rows_and_says_how_many_matched() {
    let (_tmp, root) = tree();
    let limits = TraceLimits {
        top_k: Some(1),
        ..TraceLimits::default()
    };

    let answer = run(&root, "target", "callers", 1, &limits);

    assert_eq!(answer.entries.len(), 1);
    assert_eq!(answer.explain.matched, 3);
    assert_eq!(answer.explain.listed, 1);
    assert!(
        answer
            .summary
            .contains("3 matched and the best 1 are listed")
    );
}

#[test]
fn the_explain_publishes_the_plan_and_what_it_spent() {
    let (_tmp, root) = tree();

    let answer = run(&root, "target", "callers", 1, &TraceLimits::default());

    assert!(answer.explain.spent_visits > 0);
    assert!(answer.explain.estimated_visits > 0);
    let rendered = trace::render(&serde_json::to_value(&answer).expect("JSON"));
    assert!(rendered.contains("plan: lookup > expand > filter > topk"));
}

#[test]
fn a_budget_that_runs_out_gives_a_partial_answer_and_a_partial_envelope() {
    let (_tmp, root) = tree();
    let limits = TraceLimits {
        budget: Some(2),
        ..TraceLimits::default()
    };

    let answer = run(&root, "target", "callers", 1, &limits);

    assert_eq!(answer.status, "partial");
    assert!(answer.explain.spent_visits <= 2);
    assert!(answer.summary.contains("partial"));
    let full = run(&root, "target", "callers", 1, &TraceLimits::default());
    assert!(answer.entries.len() < full.entries.len());

    let value = serde_json::to_value(&answer).expect("JSON");
    let ctx = CursorContext {
        workspace: root.to_string_lossy().into_owned(),
        snapshot: String::new(),
    };
    let envelope = envelope_for("trace", &Map::new(), &value, &ctx);
    assert_eq!(envelope.state, "partial");
}

#[test]
fn a_cycle_ends_and_lists_each_symbol_once() {
    let (_tmp, root) = tree();

    let answer = run(&root, "ping", "callers", 6, &TraceLimits::default());

    assert_eq!(names(&answer), ["pong"]);
    assert_eq!(answer.status, "complete");
}

#[test]
fn a_homonym_is_refused_with_its_candidates_and_never_picked() {
    let (_tmp, root) = tree();

    let error = trace::trace(
        &GoalEnvironment::new(&root, None),
        "twin",
        TraceDirection::Callers,
        1,
        &TraceLimits::default(),
    )
    .expect_err("two declarations share the name");

    assert!(error.contains("twin"), "{error}");
    assert!(
        error.contains("one.rs") && error.contains("two.rs"),
        "{error}"
    );
}

#[test]
fn a_query_that_is_not_valid_is_refused_without_running() {
    let (_tmp, root) = tree();

    let depth = trace::trace(
        &GoalEnvironment::new(&root, None),
        "target",
        TraceDirection::Callers,
        0,
        &TraceLimits::default(),
    )
    .expect_err("depth zero is not a query");
    // CGH-260.04 (AC2): the side is a real enum now, so a text that is
    // not a side is refused when the input is read, naming the variants
    // it expected — before any query runs.
    let side = serde_json::from_value::<trace::TraceInput>(serde_json::json!({
        "symbol": "target", "direction": "MATCH (n) RETURN n"
    }))
    .expect_err("text is not a side");
    assert!(
        side.to_string().contains("unknown variant"),
        "the refusal names the expected sides: {side}"
    );
    let top_k = trace::trace(
        &GoalEnvironment::new(&root, None),
        "target",
        TraceDirection::Callers,
        1,
        &TraceLimits {
            top_k: Some(0),
            ..TraceLimits::default()
        },
    )
    .expect_err("a top-k of zero lists nothing");

    assert!(depth.contains("not valid"), "{depth}");
    assert!(top_k.contains("not valid"), "{top_k}");
}

#[test]
fn the_goal_reads_the_limits_from_its_arguments() {
    let (_tmp, root) = tree();
    let value: Value = serde_json::json!({
        "symbol": "target", "direction": "callers", "depth": 1, "module": "jobs", "top_k": 5
    });
    let input: trace::TraceInput = serde_json::from_value(value).expect("the input parses");

    assert_eq!(input.module.as_deref(), Some("jobs"));
    assert_eq!(input.top_k, Some(5));
    let limits = TraceLimits {
        module: input.module,
        top_k: input.top_k,
        budget: input.budget,
    };
    let answer = run(
        &root,
        &input.symbol,
        input.direction.as_str(),
        input.depth,
        &limits,
    );
    assert_eq!(names(&answer), ["from_jobs"]);
}

/// CGH-260.04 (AC2): the published schema of `trace` carries the real
/// enum for `direction`, the same values the goal accepts — not a free
/// string whose description lists them in prose.
#[test]
fn the_trace_schema_publishes_the_real_direction_enum() {
    let schema = cognicode_core::interface::schema::schema_of::<trace::TraceInput>();
    let direction = &schema["properties"]["direction"];
    // schemars spells a documented enum as `oneOf` of consts and an
    // undocumented one as `enum`; either way the schema names the set.
    let values: Vec<&str> = match direction.get("enum").and_then(|v| v.as_array()) {
        Some(variants) => variants
            .iter()
            .map(|v| v.as_str().expect("a variant name"))
            .collect(),
        None => direction["oneOf"]
            .as_array()
            .unwrap_or_else(|| panic!("direction publishes its variants: {direction}"))
            .iter()
            .map(|v| v["const"].as_str().expect("a variant const"))
            .collect(),
    };
    assert_eq!(
        values,
        [
            "callers",
            "callees",
            "both",
            "implementors",
            "contracts",
            "dependents"
        ],
        "the schema enum is the parser's set: {direction}"
    );
}

/// CGH-266: every place `find` publishes carries the graph identity of
/// the declaration, so a caller never has to re-derive it from a file
/// and a line.
#[test]
fn find_publishes_the_graph_identity_of_each_twin() {
    use cognicode_core::interface::goals::find::find;

    let (_tmp, root) = tree();
    let answer = find(&GoalEnvironment::new(&root, None), "twin").expect("the goal answers");

    assert_eq!(answer.locations.len(), 2);
    let mut ids: Vec<&str> = answer
        .locations
        .iter()
        .map(|place| place.id.as_deref().expect("the graph knows this declaration"))
        .collect();
    ids.sort();
    assert!(ids[0].contains("one.rs:twin:0"), "{}", ids[0]);
    assert!(ids[1].contains("two.rs:twin:0"), "{}", ids[1]);
}

/// CGH-264 + trace parity: a homonym traced by its qualified identity
/// answers what the name refuses, and every entry carries the stable
/// identity of both the neighbour and the edge that reached it.
#[test]
fn a_twin_traced_by_its_id_answers_and_entries_carry_edge_identities() {
    use cognicode_core::domain::aggregates::call_graph::{CallGraph, SymbolId};
    use cognicode_core::domain::value_objects::DependencyType;
    use cognicode_core::interface::goals::find::find;

    let (_tmp, root) = tree();
    let env = GoalEnvironment::new(&root, None);

    let twins = find(&env, "twin").expect("the goal answers");
    let one_id = twins
        .locations
        .iter()
        .find(|place| place.file.ends_with("one.rs"))
        .and_then(|place| place.id.clone())
        .expect("the first twin has an identity");
    let by_id = trace::trace_by_id(
        &env,
        &one_id,
        TraceDirection::Both,
        1,
        &TraceLimits::default(),
    )
    .expect("one qualified twin can be traced");
    assert_eq!(by_id.symbol, "twin");

    let target_id = find(&env, "target")
        .expect("the goal answers")
        .locations[0]
        .id
        .clone()
        .expect("target has an identity");
    let callers = trace::trace_by_id(
        &env,
        &target_id,
        TraceDirection::Callers,
        1,
        &TraceLimits::default(),
    )
    .expect("target by id answers");
    assert_eq!(names(&callers), ["also_from_api", "from_api", "from_jobs"]);
    for entry in &callers.entries {
        let expected_edge = CallGraph::relation_id(
            &SymbolId::new(entry.id.clone()),
            &SymbolId::new(target_id.clone()),
            DependencyType::Calls,
        );
        assert_eq!(
            entry.relation_id, expected_edge,
            "the published edge identity is the graph's for {}",
            entry.name
        );
    }
}

/// The goal takes exactly one target: a name or an identity, never both
/// and never neither.
#[test]
fn trace_run_refuses_both_targets_and_neither() {
    let (_tmp, root) = tree();
    let env = GoalEnvironment::new(&root, None);

    let both = trace::run(
        &env,
        &serde_json::json!({"symbol": "twin", "symbol_id": "somewhere:twin:0"}),
    )
    .expect_err("two targets are not a quiet choice");
    assert!(both.contains("not both"), "{both}");

    let neither = trace::run(&env, &serde_json::json!({}))
        .expect_err("no target is not a quiet empty answer");
    assert!(neither.contains("needs a target"), "{neither}");
}

/// CGH-264 (impact slice): the impact goal takes the same qualified
/// target as `trace`. One twin by its id answers (matched one, its own
/// dependents); the name still refuses.
#[test]
fn impact_by_id_answers_for_one_twin_what_the_name_refuses() {
    use cognicode_core::interface::goals::find::find;
    use cognicode_core::interface::goals::impact;

    let (_tmp, root) = tree();
    let env = GoalEnvironment::new(&root, None);

    let by_name = impact::impact(&env, "twin").expect_err("a homonym has no single impact");
    assert!(by_name.contains("twin"), "{by_name}");

    let one_id = find(&env, "twin")
        .expect("the goal answers")
        .locations
        .into_iter()
        .find(|place| place.file.ends_with("one.rs"))
        .and_then(|place| place.id)
        .expect("the first twin has an identity");
    let answer = impact::impact_by_id(&env, &one_id).expect("one qualified twin answers");
    assert_eq!(answer.symbol, "twin");
    assert_eq!(answer.matched, 1);

    let both = impact::run(
        &env,
        &serde_json::json!({"symbol": "twin", "symbol_id": one_id}),
    )
    .expect_err("two targets are not a quiet choice");
    assert!(both.contains("not both"), "{both}");

    let neither = impact::run(&env, &serde_json::json!({}))
        .expect_err("no target is not a quiet empty answer");
    assert!(neither.contains("needs a target"), "{neither}");
}
