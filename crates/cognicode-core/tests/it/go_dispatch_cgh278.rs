//! CGH-278 — Go command-table dispatch is invisible in the call graph,
//! and the `trace` goal declares that limit.
//!
//! The fixture (`tests/fixtures/go_dispatch_cgh278/`) mirrors the
//! IkasForge dispatcher: handlers registered as values in a table of
//! structs with a function-typed field, invoked as `c.run(args[1:])`.
//! The extractor reads that call by its written name (`run`), so the
//! graph never links the dispatcher to the registered handlers and a
//! registration is not a call. Direct calls in the same fixture do
//! link — that contrast is the precision boundary. The chosen
//! behaviour is the documentation branch: the edges do not exist yet
//! (following a function value to the functions stored in it is a
//! separate analysis), and the goal publishes the limitation where
//! its precision is declared.

#![cfg(unix)]

use std::path::PathBuf;

use cognicode_core::interface::goals::trace::{self, GoalTrace, TraceDirection, TraceLimits};
use cognicode_core::interface::goals::{GoalEnvironment, TRACE, tools_json_entry};

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/go_dispatch_cgh278")
}

fn trace(symbol: &str, direction: &str) -> GoalTrace {
    trace::trace(
        &GoalEnvironment::new(&fixture_dir(), None),
        symbol,
        TraceDirection::parse(direction).expect("a side the tests name is a side"),
        1,
        &TraceLimits::default(),
    )
    .expect("the goal answers over the fixture")
}

fn names(answer: &GoalTrace) -> Vec<String> {
    let mut names: Vec<String> = answer.entries.iter().map(|e| e.name.clone()).collect();
    names.sort();
    names
}

#[test]
fn the_table_dispatcher_calls_only_what_it_writes_directly() {
    let answer = trace("run", "callees");

    assert_eq!(names(&answer), ["usage"]);
    assert!(
        answer.coverage.pending_references.is_empty(),
        "the dispatch call is read by its written name and tied away; \
         its invisibility is the declared limit, not a pending hole: {:?}",
        answer.coverage.pending_references
    );
}

#[test]
fn direct_dispatch_in_the_same_package_does_link() {
    let answer = trace("directDispatch", "callees");

    assert_eq!(names(&answer), ["cmdAlpha", "usage"]);
}

#[test]
fn registered_handlers_show_no_caller_from_the_table() {
    assert_eq!(names(&trace("cmdAlpha", "callers")), ["directDispatch"]);
    assert_eq!(names(&trace("cmdBeta", "callers")), Vec::<String>::new());
    assert_eq!(names(&trace("init", "callees")), Vec::<String>::new());
}

#[test]
fn the_trace_goal_declares_the_function_value_limit() {
    let entry = tools_json_entry(&TRACE);
    let limitations = entry
        .get("limitations")
        .and_then(|value| value.as_array())
        .expect("the trace goal publishes its limitations");

    assert!(
        limitations.iter().any(|limitation| {
            let text = limitation.as_str().unwrap_or_default();
            text.contains("function value") && text.contains("ast-heuristic")
        }),
        "the published limitations declare the Go function-value dispatch \
         limit and its precision: {limitations:?}"
    );
}
