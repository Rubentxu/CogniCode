//! One answer to the shortest path, and the depth contract of every surface.
//!
//! The core answered the question of the shortest path in more than one
//! place: the aggregate walked the graph counting EDGES, and the
//! application service walked it again counting the SYMBOLS of the path,
//! each with its own breadth-first walk. The CLI and the MCP asked the
//! application service, so the two surfaces agreed with each other, and
//! the change pack asked the aggregate: two walks, one question, and
//! limits that differ by a hop.
//!
//! This file pins four things:
//!
//! - the shortest path has ONE walk, the one of the aggregate, and the
//!   two live consumers of the question reach it;
//! - the surface and the aggregate answer the SAME question about the
//!   SAME graph, and their limits differ only in the unit they count;
//! - the surface publishes the unit of its limit where it publishes the
//!   question;
//! - the weighted walk of the projection and the enumeration of the
//!   analytic answer OTHER questions, and the same graph proves it.

use cognicode_core::application::services::analysis_service::AnalysisService;
use cognicode_core::application::services::graph_analytics::GraphAnalyticsService;
use cognicode_core::application::services::impact_analysis::ImpactAnalysisService;
use cognicode_core::domain::aggregates::Symbol;
use cognicode_core::domain::aggregates::call_graph::{CallGraph, SymbolId};
use cognicode_core::domain::services::ExtractionContext;
use cognicode_core::domain::value_objects::{DependencyType, Location, SymbolKind};
use cognicode_core::infrastructure::graph::project_call_graph;

use crate::source_scan::{declares_word, source_of};

/// The walk that owns the question of the shortest path.
const OWNER: &str = "crates/cognicode-core/src/domain/aggregates/call_graph.rs";

/// The live consumers of the question, and the name each of them reaches
/// the owner by.
///
/// The first is the service the CLI and the MCP ask, one source at a time.
/// The second is the change pack, which asks the aggregate for the paths
/// between the symbols a change touches through the reverse-cone walk:
/// one breadth-first pass over the reverse edges answers, for every source
/// at once, the question `find_path_with_max_depth` answers one at a time.
const CONSUMERS: [(&str, &str); 2] = [
    (
        "crates/cognicode-core/src/application/services/graph_queries.rs",
        "find_path_with_max_depth",
    ),
    (
        "crates/cognicode-core/src/application/context_pack/change/select.rs",
        "find_reaching_paths",
    ),
];

/// A symbol of the given name.
fn symbol(name: &str, line: u32) -> Symbol {
    Symbol::new(
        name,
        SymbolKind::Function,
        Location::new("chain.rs", line, 1),
    )
}

/// The names of the symbols of a path, in order.
fn names(path: &[Symbol]) -> Vec<&str> {
    path.iter().map(|symbol| symbol.name()).collect()
}

/// The names of the symbols of a path of ids.
fn names_of(graph: &CallGraph, path: &[SymbolId]) -> Vec<String> {
    path.iter()
        .map(|id| {
            graph
                .get_symbol(id)
                .map(|symbol| symbol.name().to_string())
                .unwrap_or_default()
        })
        .collect()
}

/// A chain of three symbols: `a` calls `b`, and `b` calls `c`.
///
/// The path that joins them holds three symbols and two edges, which is
/// what makes the difference between the two units visible.
fn chain() -> (CallGraph, SymbolId, SymbolId) {
    let mut graph = CallGraph::new();
    let a = graph.add_symbol(symbol("a", 1));
    let b = graph.add_symbol(symbol("b", 2));
    let c = graph.add_symbol(symbol("c", 3));
    graph
        .add_dependency(&a, &b, DependencyType::Calls)
        .expect("a calls b");
    graph
        .add_dependency(&b, &c, DependencyType::Calls)
        .expect("b calls c");
    (graph, a, c)
}

/// The question of the shortest path has one walk.
///
/// The application service used to walk the graph a second time, with its
/// own breadth-first frontier, and to answer the same question with a
/// limit counted in another unit. Two walks over the same graph are two
/// answers, and the answers drift apart the day one of them changes.
///
/// The structural half of the proof is here; the behavioural half is in
/// `the_surface_and_the_aggregate_answer_the_same_question`, and the
/// parity of the two surfaces is in the CLI↔MCP equivalence.
#[test]
fn the_core_answers_the_shortest_path_once() {
    let owner = source_of(OWNER);
    assert!(
        declares_word(&owner, "find_path_with_max_depth"),
        "the aggregate owns the walk of the shortest path: {OWNER}"
    );

    for (consumer, question) in CONSUMERS {
        let content = source_of(consumer);
        assert!(
            declares_word(&content, question),
            "{consumer} does not ask the owner for the shortest path \
             (`{question}`); a second walk is a second answer to the same \
             question"
        );
    }
}

/// The surface and the aggregate answer the same question about the same
/// graph.
///
/// The surface counts its limit in the SYMBOLS of the path and the
/// aggregate counts its in EDGES, and a path of `D` symbols has `D - 1`
/// edges. The answer is the same one: the same path, symbol for symbol,
/// for every limit.
///
/// This is the property that makes the two units one question instead of
/// two: the conversion happens where the limit is published, and the walk
/// that answers is the aggregate's, the one the change pack asks too.
#[test]
fn the_surface_and_the_aggregate_answer_the_same_question() {
    let (graph, a, c) = chain();

    for symbols in 2..=4 {
        let by_symbols = AnalysisService::trace_path_between(&graph, &a, &c, symbols).map(|path| {
            names(&path)
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        });
        let by_edges = graph
            .find_path_with_max_depth(&a, &c, symbols - 1)
            .map(|path| names_of(&graph, &path));

        assert_eq!(
            by_symbols,
            by_edges,
            "a limit of {symbols} symbols is a limit of {} edges, and both \
             answer the same question: {by_symbols:?} / {by_edges:?}",
            symbols - 1
        );
    }
}

/// The same number is one hop stricter in the surface than in the
/// aggregate.
///
/// The surface counts the symbols of the path, so a limit of two does not
/// reach a symbol that is three symbols away. The aggregate counts the
/// edges, so a limit of two does reach it. That difference is the whole
/// of the depth contract, and it is a difference of units, not of walks.
#[test]
fn the_same_number_is_one_hop_stricter_in_the_surface() {
    let (graph, a, c) = chain();

    assert!(
        AnalysisService::trace_path_between(&graph, &a, &c, 2).is_none(),
        "two symbols of path do not reach a symbol three symbols away"
    );

    let by_edges = graph
        .find_path_with_max_depth(&a, &c, 2)
        .expect("two edges reach it");
    assert_eq!(
        names_of(&graph, &by_edges),
        vec!["a".to_string(), "b".to_string(), "c".to_string()],
        "the aggregate counts the limit in edges: two of them are two hops"
    );
}

/// The surface publishes its limit in symbols, and the catalog says so.
///
/// A path of exactly `max_depth` symbols is found and one symbol more is
/// not; a limit of zero bounds nothing. The published description of the
/// tool says the same thing, because a reader that cannot tell which unit
/// the limit counts reads a different contract than the one the tool
/// applies.
#[test]
fn the_surface_publishes_its_limit_in_symbols() {
    let (graph, a, c) = chain();

    let three = AnalysisService::trace_path_between(&graph, &a, &c, 3)
        .expect("a path of three symbols fits in a limit of three symbols");
    assert_eq!(names(&three), vec!["a", "b", "c"]);

    assert!(
        AnalysisService::trace_path_between(&graph, &a, &c, 2).is_none(),
        "a path of three symbols does not fit in a limit of two symbols"
    );

    let unbounded = AnalysisService::trace_path_between(&graph, &a, &c, 0)
        .expect("a limit of zero bounds nothing");
    assert_eq!(names(&unbounded), vec!["a", "b", "c"]);

    let catalog = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("product/tools.json"),
    )
    .expect("the master catalog is part of the tree");
    assert!(
        catalog.contains("Maximum depth for path search, counted in the symbols of the path"),
        "the published catalog declares the unit of the limit of `trace_path`"
    );
}

/// The shortest of two routes is the one that comes out, and it holds
/// only edges the graph holds.
///
/// The path is not a walk of the adjacency that happens to arrive first:
/// it is the shortest one, and every two consecutive symbols of it are
/// joined by an edge the graph really has.
#[test]
fn the_shortest_of_two_routes_is_the_one_that_comes_out() {
    let mut graph = CallGraph::new();
    let a = graph.add_symbol(symbol("a", 1));
    let b = graph.add_symbol(symbol("b", 2));
    let c = graph.add_symbol(symbol("c", 3));
    let d = graph.add_symbol(symbol("d", 4));
    let e = graph.add_symbol(symbol("e", 5));
    for (from, to) in [(&a, &b), (&b, &c), (&a, &d), (&d, &e), (&e, &c)] {
        graph
            .add_dependency(from, to, DependencyType::Calls)
            .expect("the graph holds the edge");
    }

    let path = AnalysisService::trace_path_between(&graph, &a, &c, 0)
        .expect("the graph holds a path from a to c");
    assert_eq!(
        names(&path),
        vec!["a", "b", "c"],
        "the short route comes out, not the first one the walk meets"
    );

    for (from, to) in [(&a, &b), (&b, &c)] {
        assert!(
            graph
                .dependencies(from)
                .any(|(dependency, _)| dependency == to),
            "{from:?} -> {to:?} is not an edge the graph holds"
        );
    }
}

/// The weighted walk of the projection answers another question.
///
/// The projection asks for the CHEAPEST path, where the price of an edge
/// is the confidence it carries, and it is not bounded by depth. The
/// shortest path asks for the path with the fewest hops, whatever the
/// confidence of its edges.
///
/// The graph below is built so that the two answers differ: the direct
/// edge is the one with the least confidence, and the two-hop route is
/// the one whose edges are trusted. The shortest path takes the direct
/// edge; the weighted walk takes the trusted route, which is one hop
/// longer.
#[test]
fn the_weighted_walk_answers_another_question() {
    let mut graph = CallGraph::new();
    let a = graph.add_symbol(symbol("a", 1));
    let m = graph.add_symbol(symbol("m", 2));
    let t = graph.add_symbol(symbol("t", 3));

    // The direct edge is the least trusted one: an unresolved edge.
    graph
        .add_dependency_with_provenance(
            &a,
            &t,
            DependencyType::Calls,
            ExtractionContext::Unresolved,
        )
        .expect("a calls t, without trusting it");
    // The two-hop route is the trusted one.
    for (from, to) in [(&a, &m), (&m, &t)] {
        graph
            .add_dependency_with_provenance(
                from,
                to,
                DependencyType::Calls,
                ExtractionContext::Heuristic { score: 0.9 },
            )
            .expect("the trusted edge is in the graph");
    }

    let shortest = AnalysisService::trace_path_between(&graph, &a, &t, 0)
        .expect("the graph holds a path from a to t");
    assert_eq!(
        names(&shortest),
        vec!["a", "t"],
        "the shortest path counts the hops, and the direct edge is one hop"
    );

    let projection = project_call_graph(&graph);
    let weighted = ImpactAnalysisService::new()
        .shortest_path(projection.as_ref(), &a, &t)
        .expect("the projection holds a path from a to t");
    assert_eq!(
        weighted.path,
        vec![
            a.as_str().to_string(),
            m.as_str().to_string(),
            t.as_str().to_string()
        ],
        "the weighted walk takes the trusted route, which is one hop longer"
    );
    assert!(
        weighted.total_cost < 1.0,
        "the trusted route costs less than the direct edge: {weighted:?}"
    );
}

/// The analytic enumerates, and the shortest path chooses.
///
/// The analytic answers «every path», and the shortest path answers «the
/// path». The same graph proves it: the diamond holds three paths and the
/// shortest path is one of them.
#[test]
fn the_analytic_enumerates_instead_of_choosing() {
    let mut graph = CallGraph::new();
    let a = graph.add_symbol(symbol("a", 1));
    let b = graph.add_symbol(symbol("b", 2));
    let c = graph.add_symbol(symbol("c", 3));
    let d = graph.add_symbol(symbol("d", 4));
    for (from, to) in [(&a, &b), (&a, &c), (&a, &d), (&b, &d), (&c, &d)] {
        graph
            .add_dependency(from, to, DependencyType::Calls)
            .expect("the graph holds the edge");
    }

    let projection = project_call_graph(&graph);
    let every = GraphAnalyticsService::all_simple_paths(projection.as_ref(), &a, &d, 5);
    assert_eq!(
        every.len(),
        3,
        "the analytic enumerates every path of the diamond: {every:?}"
    );

    let chosen = AnalysisService::trace_path_between(&graph, &a, &d, 0)
        .expect("the graph holds a path from a to d");
    assert_eq!(
        names(&chosen),
        vec!["a", "d"],
        "the shortest path chooses one of them, and it is the direct one"
    );
}
