//! The graph questions, answered once.
//!
//! ## Why this module exists
//!
//! The CLI and the MCP are adapters over one service. When each surface
//! answers a graph question on its own, the two answers drift apart, and
//! the reader gets whichever one it happened to ask:
//!
//! - the CLI cut the list of hot paths to the limit **before** it applied
//!   the fan-in threshold, so a project with twenty functions called by
//!   three others published one of them;
//! - the CLI asked the trace for a fully qualified name and answered
//!   "not found" for the simple name the MCP answers;
//! - the CLI cut the entry points and the leaf functions to twenty
//!   without saying so;
//! - the CLI's hierarchy walked a graph of its own, built by another
//!   strategy, and the MCP's hierarchy walked the project graph;
//! - the mermaid diagram had three renderers, and the two surfaces that
//!   publish one published different documents.
//!
//! So the questions live here, and both surfaces ask them here. What
//! belongs here is the *semantics* of a question: which symbols answer
//! it, in which order, and what a refusal looks like. What each surface
//! *shows* — a table, a JSON document, a diagram — belongs to the
//! surface.
//!
//! ## The rule for names
//!
//! A name is resolved by the domain's rule (`resolve_target`): a name one
//! symbol carries resolves to it, a name several carry is ambiguous and
//! says which ones, and a name none carries is not found. The application
//! layer does not pick between homonyms: it cannot prove which one was
//! meant, and an answer through a symbol nobody named is worse than no
//! answer.
//!
//! The rule for depth
//!
//! The shortest path between two symbols has ONE answer, and it is the
//! domain's: the breadth-first walk of the aggregate
//! ([`CallGraph::find_path_with_max_depth`]). This module does not walk
//! the graph a second time to answer it — it asks the aggregate and
//! translates the limit the surface publishes into the limit the aggregate
//! counts.
//!
//! The aggregate counts its limit in EDGES: a path of exactly `max_depth`
//! edges is found. The surfaces that ask here count theirs in the SYMBOLS
//! of the path: a path of exactly `max_depth` symbols is found, and one
//! symbol more is not. A path of `D` symbols has `D - 1` edges, so the
//! same number is one hop stricter here than in the aggregate. A limit of
//! zero means no limit in both.
//!
//! The other two answers to a path question are different questions, and
//! neither of them is this one: the enumeration ([`trace_paths`]) lists
//! EVERY path it finds — a symbol may be visited three times on the way —
//! and the analytic of the graph of indices enumerates the SIMPLE paths
//! of that graph; the weighted walk of the projection answers for the
//! CHEAPEST path, where the price of an edge is the confidence it
//! carries.

use std::collections::VecDeque;

// `CostEstimator` is a pure value type, so it lives in the ungated
// `change_tracking::cost` module; this always-compiled module cites it
// there rather than through the gated `scheduling` path (CGH-218
// AC6a). The gated path re-exports it, so nothing else moves.
use crate::application::change_tracking::cost::CostEstimator;
use crate::application::services::analysis_service::AnalysisService;
use crate::application::services::graph_operators::{
    Explain, QueryError, Relation, Target, TypedQuery, run,
};
use crate::application::services::graph_query::{
    GraphQueryAnswer, GraphQueryRequest, TraversalFilter,
};
use crate::domain::aggregates::Symbol;
use crate::domain::aggregates::call_graph::{CallGraph, MermaidOptions, SymbolId};
use crate::domain::services::resolve_target;
use crate::domain::value_objects::{
    DependencyType, SymbolKind, TargetResolution, published_column, published_line,
};

/// Which way a hierarchy question walks the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The symbols that call this one.
    Callers,
    /// The symbols this one calls.
    Callees,
    /// Both sides.
    Both,
}

impl Direction {
    /// The name a surface prints for this direction.
    pub fn as_str(&self) -> &'static str {
        match self {
            Direction::Callers => "callers",
            Direction::Callees => "callees",
            Direction::Both => "both",
        }
    }
}

/// One row of the hot-paths answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotPath {
    /// The identity of the symbol: the name alone does not say which one.
    pub id: SymbolId,
    pub name: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub fan_in: usize,
    pub fan_out: usize,
}

/// One entry of a hierarchy answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyEntry {
    pub name: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    /// How far from the root the entry is. 1 is a direct neighbour.
    pub depth: u32,
    /// The side the entry was reached from.
    pub direction: Direction,
    /// The stable identity of the edge that reached this entry, as
    /// minted by `CallGraph::relation_id`: the same id `build_graph`
    /// publishes for that edge.
    pub relation_id: String,
}

/// A diagram, and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidDiagram {
    /// The diagram itself.
    pub code: String,
    /// The nodes the diagram declares.
    pub node_count: usize,
    /// The edges the diagram declares.
    pub edge_count: usize,
}

/// The name a question could not be answered for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphQueryError {
    /// Several symbols carry the name: the question has no single answer
    /// until it says which one it means.
    Ambiguous {
        name: String,
        candidates: Vec<String>,
    },
    /// No symbol carries the name.
    NotFound { name: String },
}

impl std::fmt::Display for GraphQueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphQueryError::Ambiguous { name, candidates } => {
                write!(f, "Symbol '{name}' is ambiguous: {}", candidates.join(", "))
            }
            GraphQueryError::NotFound { name } => write!(
                f,
                "Symbol '{name}' is not in the project graph; its result is unknown."
            ),
        }
    }
}

impl std::error::Error for GraphQueryError {}

/// The symbols with the most callers.
///
/// The threshold is applied **before** the cut. A project with twenty
/// functions called by three others and one called by nobody answers with
/// the twenty: cutting first and filtering afterwards publishes the one
/// that survived a limit that ran before the question was asked.
///
/// The answer is ordered by fan-in, and the order of equal fan-ins is
/// decided by the name and the file, so two runs over the same project
/// publish the same table.
pub fn hot_paths(graph: &CallGraph, limit: usize, min_fan_in: usize) -> Vec<HotPath> {
    let mut rows: Vec<HotPath> = graph
        .symbols()
        .filter_map(|symbol| {
            let id = SymbolId::new(symbol.fully_qualified_name());
            let fan_in = graph.callers(&id).len();
            let fan_out = graph.callees(&id).len();
            if fan_in < min_fan_in {
                return None;
            }
            Some(HotPath {
                id,
                name: symbol.name().to_string(),
                file: symbol.location().file().to_string(),
                line: published_line(symbol.location().line()),
                column: published_column(symbol.location().column()),
                fan_in,
                fan_out,
            })
        })
        .collect();

    rows.sort_by(|a, b| {
        b.fan_in
            .cmp(&a.fan_in)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
    });
    rows.truncate(limit);
    rows
}

/// The symbols nothing calls: the entry points.
///
/// Every one of them. A list that stops at twenty without saying so is
/// a list that lies about its own length. This is the unfiltered set;
/// the tool surface answers through [`entry_points_filtered`], whose
/// default keeps only executable roots from production paths.
pub fn entry_points(graph: &CallGraph) -> Vec<Symbol> {
    graph
        .roots()
        .iter()
        .filter_map(|id| graph.get_symbol(id).cloned())
        .collect()
}

/// Whether a path belongs to a tree that is not the product's own code:
/// a linked worktree copy, or test data/fixtures.
///
/// Segment-wise, so `src/fixtures.rs` is production and
/// `tests/fixtures/sample.rs` is not.
pub fn is_non_production_path(path: &str) -> bool {
    path.split(['/', '\\'])
        .any(|segment| matches!(segment, ".worktrees" | "testdata" | "fixtures"))
}

/// Which roots an entry-point answer keeps. All filters combine (AND)
/// and run here, in the service, before any paging: the total a caller
/// pages over is the filtered set, never the raw root count.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryPointFilter {
    /// Keep only these kinds. `None` keeps every kind the other
    /// filters admit.
    pub kinds: Option<Vec<SymbolKind>>,
    /// Keep only symbols whose name contains this text, case-insensitively.
    pub name_contains: Option<String>,
    /// Keep only symbols whose file path contains this text.
    pub path_contains: Option<String>,
    /// Keep only callable roots (`SymbolKind::is_callable`).
    pub executable_only: bool,
    /// Keep roots under non-production paths (see
    /// [`is_non_production_path`]) instead of excluding them.
    pub include_non_production: bool,
}

impl Default for EntryPointFilter {
    fn default() -> Self {
        Self {
            kinds: None,
            name_contains: None,
            path_contains: None,
            executable_only: true,
            include_non_production: false,
        }
    }
}

/// The roots that survive `filter`, in canonical root order.
pub fn entry_points_filtered(graph: &CallGraph, filter: &EntryPointFilter) -> Vec<Symbol> {
    let needle = filter.name_contains.as_deref().map(str::to_lowercase);
    graph
        .roots()
        .iter()
        .filter_map(|id| graph.get_symbol(id))
        .filter(|symbol| {
            (!filter.executable_only || symbol.kind().is_callable())
                && filter
                    .kinds
                    .as_ref()
                    .is_none_or(|kinds| kinds.contains(symbol.kind()))
                && needle
                    .as_ref()
                    .is_none_or(|n| symbol.name().to_lowercase().contains(n.as_str()))
                && filter
                    .path_contains
                    .as_ref()
                    .is_none_or(|p| symbol.location().file().contains(p.as_str()))
                && (filter.include_non_production
                    || !is_non_production_path(symbol.location().file()))
        })
        .cloned()
        .collect()
}

/// The symbols that call nothing: the leaf functions.
pub fn leaf_functions(graph: &CallGraph) -> Vec<Symbol> {
    graph
        .leaves()
        .iter()
        .filter_map(|id| graph.get_symbol(id).cloned())
        .collect()
}

/// The symbol a name means, or the refusal to guess.
///
/// The rule is the domain's (`resolve_target`), so this surface and every
/// other one answer the question of a name the same way.
pub fn resolve(graph: &CallGraph, name: &str) -> Result<SymbolId, GraphQueryError> {
    match resolve_target(graph, name) {
        TargetResolution::Resolved(id) => Ok(id),
        TargetResolution::Ambiguous { name, candidates } => Err(GraphQueryError::Ambiguous {
            name,
            candidates: candidates
                .iter()
                .map(|candidate| candidate.as_str().to_string())
                .collect(),
        }),
        TargetResolution::Unresolved(_) => Err(GraphQueryError::NotFound {
            name: name.to_string(),
        }),
    }
}

/// The call path from one name to another, if there is one.
///
/// `max_depth` of zero means no limit. The limit is counted in the
/// SYMBOLS of the path: a path of exactly `max_depth` symbols is found,
/// and one symbol more is not. The path is the shortest one the graph
/// holds, and it names the symbols by the name the reader gave.
pub fn trace_path(
    graph: &CallGraph,
    from: &str,
    to: &str,
    max_depth: usize,
) -> Result<Option<Vec<Symbol>>, GraphQueryError> {
    let source = resolve(graph, from)?;
    let target = resolve(graph, to)?;
    let path = shortest_path(graph, &source, &target, max_depth);
    Ok(path.map(|ids| {
        ids.iter()
            .filter_map(|id| graph.get_symbol(id).cloned())
            .collect()
    }))
}

/// Every call path from one name to another, up to `max_depth`.
///
/// The limit is counted in the SYMBOLS of the path, like the limit of the
/// shortest path. A symbol is visited at most three times on the way, so a
/// graph with a cycle does not answer with an endless number of paths.
pub fn trace_paths(
    graph: &CallGraph,
    from: &str,
    to: &str,
    max_depth: usize,
) -> Result<Vec<Vec<Symbol>>, GraphQueryError> {
    let source = resolve(graph, from)?;
    let target = resolve(graph, to)?;
    let paths = all_paths(graph, &source, &target, max_depth);
    Ok(paths
        .into_iter()
        .map(|ids| {
            ids.iter()
                .filter_map(|id| graph.get_symbol(id).cloned())
                .collect()
        })
        .collect())
}

/// What a symbol reaches, and what reaches it.
///
/// The walk is breadth-first from the symbol the name means, up to
/// `depth` hops. The root itself is not an entry: the answer is about
/// the neighbours, not about the symbol that was asked about. The walk is
/// the one the typed read operators run, so a hierarchy and a typed query
/// over the same relations read the graph the same way.
pub fn hierarchy(
    graph: &CallGraph,
    symbol: &str,
    depth: u32,
    direction: Direction,
) -> Result<Vec<HierarchyEntry>, GraphQueryError> {
    let root = resolve(graph, symbol)?;
    hierarchy_by_id(graph, &root, depth, direction)
}

/// What the declaration `id` identifies reaches, and what reaches it.
///
/// The qualified twin of [`hierarchy`]: no name is resolved, so a
/// homonym needs no refusal first — the caller already knows which
/// declaration they mean (the one `find` published).
pub fn hierarchy_by_id(
    graph: &CallGraph,
    id: &SymbolId,
    depth: u32,
    direction: Direction,
) -> Result<Vec<HierarchyEntry>, GraphQueryError> {
    if depth == 0 {
        return Ok(Vec::new());
    }
    let relations = match direction {
        Direction::Callers => vec![Relation::Callers],
        Direction::Callees => vec![Relation::Callees],
        Direction::Both => vec![Relation::Callers, Relation::Callees],
    };
    let query = TypedQuery::new(Target::Id(id.clone()), relations).with_depth(depth);
    let (neighbours, _) = neighbours(graph, &query, None).map_err(|error| match error {
        QueryError::Graph(error) => error,
        QueryError::Invalid(invalid) => {
            unreachable!("a hierarchy builds a valid query by construction: {invalid}")
        }
    })?;
    Ok(neighbours
        .into_iter()
        .map(|neighbour| HierarchyEntry {
            name: neighbour.name,
            file: neighbour.file,
            line: neighbour.line,
            column: neighbour.column,
            depth: neighbour.depth,
            relation_id: neighbour.relation_id,
            direction: match neighbour.relation {
                Relation::Callers => Direction::Callers,
                _ => Direction::Callees,
            },
        })
        .collect())
}

/// A symbol a typed query reached, as a surface publishes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Neighbour {
    pub name: String,
    /// The graph identity of this symbol: the id a caller can hand back
    /// as a qualified target instead of guessing among homonyms.
    pub id: String,
    pub file: String,
    /// The line, as published (counted from one).
    pub line: u32,
    /// The column, as published (counted from one).
    pub column: u32,
    /// How far from the target the symbol was first reached.
    pub depth: u32,
    /// The relation that reached it.
    pub relation: Relation,
    /// The stable identity of the edge that reached it.
    pub relation_id: String,
}

/// The symbols a typed query reaches, in the order surfaces publish them
/// (nearest first, then by relation, name, file and line), and the account
/// of how the query found them.
///
/// Which symbols are listed is the query's decision (filter, top-k,
/// budget); the order they are published in is not, so a surface that
/// asks for the five best still publishes them the way it publishes all.
pub fn neighbours(
    graph: &CallGraph,
    query: &TypedQuery,
    estimator: Option<&CostEstimator>,
) -> Result<(Vec<Neighbour>, Explain), QueryError> {
    let answer = run(graph, query, estimator)?;
    let mut neighbours: Vec<Neighbour> = answer
        .rows
        .iter()
        .filter_map(|row| {
            let symbol = graph.get_symbol(&row.id)?;
            Some(Neighbour {
                name: symbol.name().to_string(),
                id: row.id.as_str().to_string(),
                file: symbol.location().file().to_string(),
                line: published_line(symbol.location().line()),
                column: published_column(symbol.location().column()),
                depth: row.depth,
                relation: row.relation,
                relation_id: row.relation_id.clone(),
            })
        })
        .collect();
    neighbours.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| a.relation.as_str().cmp(b.relation.as_str()))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
    });
    Ok((neighbours, answer.explain))
}

/// The project as a Mermaid diagram.
///
/// There is one renderer and this is it: the diagram a surface publishes
/// is the one the graph renders, so two surfaces over the same project
/// publish the same document.
pub fn mermaid(graph: &CallGraph, options: &MermaidOptions) -> MermaidDiagram {
    let code = graph.to_mermaid_with_options("Call Graph", options);
    let node_count = code
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            trimmed.contains('[') && trimmed.ends_with(']')
        })
        .count();
    let edge_count = code.lines().filter(|line| line.contains(" --> ")).count();
    MermaidDiagram {
        code,
        node_count,
        edge_count,
    }
}

/// One detected community, as the call-flow diagram needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunitySection {
    /// The community's own identifier, as the detection published it.
    pub id: u32,
    /// The community's label.
    pub label: String,
    /// How many symbols the community holds.
    pub size: usize,
}

/// A community detection, as the call-flow diagram needs it.
///
/// The detection is an algorithm the infrastructure layer owns; this is
/// what the diagram needs of it, and nothing more.
#[derive(Debug, Clone, Default)]
pub struct CommunityDetection {
    /// The communities, in the order the detection published them.
    pub communities: Vec<CommunitySection>,
    /// Which community each symbol belongs to, by the symbol's identifier.
    pub node_communities: std::collections::HashMap<String, u32>,
}

/// The call flow between the project's communities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunityCallflow {
    /// The Mermaid document.
    pub mermaid: String,
    /// How many communities the detection found.
    pub community_count: usize,
    /// How many of them the diagram draws.
    pub sections_drawn: usize,
}

/// The call flow between the project's communities.
///
/// The communities are the SECTIONS of the diagram: one box per
/// community, one arrow per relation between communities, labelled with
/// the calls that carry it.
///
/// `max_sections` is how many communities the diagram draws. The ones it
/// leaves out are not dropped in silence: `community_count` says how many
/// the detection found.
///
/// The document is a function of the graph and of the detection it is
/// given: the boxes come out in the order the detection published, and
/// the arrows in the order of their ends.
///
/// Known limitation: the detection itself is not stable across runs — the
/// node indexes it works on come from a hash map, so the same project
/// yields a different partition each time. The diagram is faithful to
/// the detection it was given; it does not make the detection repeatable.
pub fn community_callflow(
    graph: &CallGraph,
    detection: &CommunityDetection,
    max_sections: usize,
) -> CommunityCallflow {
    use std::collections::{BTreeMap, HashMap};

    let drawn: Vec<&CommunitySection> = detection.communities.iter().take(max_sections).collect();

    // The position of each drawn community in the diagram, by the
    // community's own id.
    let position_of: HashMap<u32, usize> = drawn
        .iter()
        .enumerate()
        .map(|(position, community)| (community.id, position))
        .collect();

    // The calls between the drawn communities, counted. A `BTreeMap` so
    // the arrows come out in the same order every time: the diagram is
    // published, and its order is a promise.
    let mut relations: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (source, _) in graph.symbol_ids() {
        let Some(&source_community) = detection.node_communities.get(source.as_str()) else {
            continue;
        };
        let Some(&source_position) = position_of.get(&source_community) else {
            continue;
        };
        for (callee, dependency) in graph.callees(source) {
            if dependency != DependencyType::Calls {
                continue;
            }
            let Some(&callee_community) = detection.node_communities.get(callee.as_str()) else {
                continue;
            };
            let Some(&callee_position) = position_of.get(&callee_community) else {
                continue;
            };
            if source_position == callee_position {
                continue;
            }
            *relations
                .entry((source_position, callee_position))
                .or_insert(0) += 1;
        }
    }

    let mut mermaid = String::from("graph LR\n");
    mermaid.push_str(&format!(
        "    %% Call flow between {} communities\n",
        drawn.len()
    ));
    for (position, community) in drawn.iter().enumerate() {
        mermaid.push_str(&format!(
            "    C{position}[\"{}\\n{} symbols\"]\n",
            mermaid_label(&community.label),
            community.size
        ));
    }
    for ((from, to), calls) in &relations {
        mermaid.push_str(&format!("    C{from} -->|{calls}| C{to}\n"));
    }
    mermaid.push_str("    classDef community fill:#e1f5fe,stroke:#01579b\n");
    if !drawn.is_empty() {
        let names: Vec<String> = (0..drawn.len())
            .map(|position| format!("C{position}"))
            .collect();
        mermaid.push_str(&format!("    class {} community\n", names.join(",")));
    }

    CommunityCallflow {
        mermaid,
        community_count: detection.communities.len(),
        sections_drawn: drawn.len(),
    }
}

/// The label of a box, in a form Mermaid can read.
///
/// A quote would close the box and a newline would break the document:
/// the label is text that came from a file path, and neither may reach
/// the diagram as it is.
fn mermaid_label(label: &str) -> String {
    label
        .replace('"', "'")
        .replace(['\n', '\r'], " ")
        .trim()
        .to_string()
}

/// The shortest call path between two symbols, up to `max_depth`.
///
/// The limit is counted in the SYMBOLS of the path — the aggregate that
/// walks the graph counts its own limit in edges, and a path of `D`
/// symbols has `D - 1` of them.
///
/// `max_depth` of zero means no limit.
pub fn trace_path_between(
    graph: &CallGraph,
    source: &SymbolId,
    target: &SymbolId,
    max_depth: usize,
) -> Option<Vec<Symbol>> {
    shortest_path(graph, source, target, max_depth).map(|ids| {
        ids.iter()
            .filter_map(|id| graph.get_symbol(id).cloned())
            .collect()
    })
}

/// Every simple call path between two symbols, up to `max_depth`.
///
/// The limit is counted in the SYMBOLS of the path, like the limit of the
/// shortest path.
pub fn trace_paths_between(
    graph: &CallGraph,
    source: &SymbolId,
    target: &SymbolId,
    max_depth: usize,
) -> Vec<Vec<Symbol>> {
    all_paths(graph, source, target, max_depth)
        .into_iter()
        .map(|ids| {
            ids.iter()
                .filter_map(|id| graph.get_symbol(id).cloned())
                .collect()
        })
        .collect()
}

/// The shortest call path between two symbols, up to `max_depth`.
///
/// The walk belongs to the aggregate ([`CallGraph::find_path_with_max_depth`]),
/// which counts its limit in edges; this function translates the limit of
/// the surface, which counts it in the symbols of the path.
///
/// `max_depth` of zero means no limit.
fn shortest_path(
    graph: &CallGraph,
    source: &SymbolId,
    target: &SymbolId,
    max_depth: usize,
) -> Option<Vec<SymbolId>> {
    match max_depth {
        // No limit, and the aggregate reads a limit of zero as no limit too.
        0 => graph.find_path_with_max_depth(source, target, 0),
        // A path of one symbol is the source itself, and no edge fits in
        // it. The aggregate reads a limit of zero EDGES as no limit, so
        // this case is answered here.
        1 => (source == target).then(|| vec![source.clone()]),
        // A path of `max_depth` symbols has `max_depth - 1` edges.
        symbols => graph.find_path_with_max_depth(source, target, symbols - 1),
    }
}

/// Every simple call path between two symbols, up to `max_depth`.
///
/// A symbol is visited at most three times on the way: a graph with a
/// cycle would otherwise answer with an endless number of paths.
fn all_paths(
    graph: &CallGraph,
    source: &SymbolId,
    target: &SymbolId,
    max_depth: usize,
) -> Vec<Vec<SymbolId>> {
    let mut paths: Vec<Vec<SymbolId>> = Vec::new();
    let mut queue: VecDeque<(SymbolId, Vec<SymbolId>)> = VecDeque::new();
    let mut visits: std::collections::HashMap<SymbolId, usize> = std::collections::HashMap::new();

    queue.push_back((source.clone(), vec![source.clone()]));
    *visits.entry(source.clone()).or_insert(0) += 1;

    while let Some((current, path)) = queue.pop_front() {
        if current == *target {
            paths.push(path);
            continue;
        }
        if max_depth > 0 && path.len() >= max_depth {
            continue;
        }
        for (callee_id, _) in graph.callees(&current) {
            let count = *visits.get(&callee_id).unwrap_or(&0);
            if count < 3 {
                *visits.entry(callee_id.clone()).or_insert(0) += 1;
                let mut new_path = path.clone();
                new_path.push(callee_id.clone());
                queue.push_back((callee_id.clone(), new_path));
            }
        }
    }

    paths
}

/// The service the surfaces ask.
///
/// The CLI command and the MCP tool are adapters over one service, so the
/// question they put has to reach the same answer either way. These are
/// the doors: every surface that asks one of these questions comes in
/// here, and the answer is the one this module computes.
///
/// The functions above are the implementation; these are the name they
/// are asked by. Nothing else implements these questions.
impl AnalysisService {
    /// The symbols with the most callers.
    pub fn hot_paths(graph: &CallGraph, limit: usize, min_fan_in: usize) -> Vec<HotPath> {
        self::hot_paths(graph, limit, min_fan_in)
    }

    /// The symbols nothing calls: the entry points.
    pub fn entry_points(graph: &CallGraph) -> Vec<Symbol> {
        self::entry_points(graph)
    }

    /// The symbols that call nothing: the leaf functions.
    pub fn leaf_functions(graph: &CallGraph) -> Vec<Symbol> {
        self::leaf_functions(graph)
    }

    /// The symbol a name means, or the refusal to guess.
    pub fn resolve_symbol(graph: &CallGraph, name: &str) -> Result<SymbolId, GraphQueryError> {
        self::resolve(graph, name)
    }

    /// The call path from one name to another, if there is one.
    ///
    /// `max_depth` is counted in the SYMBOLS of the path, and a limit of
    /// zero means no limit.
    pub fn trace_path_by_name(
        graph: &CallGraph,
        from: &str,
        to: &str,
        max_depth: usize,
    ) -> Result<Option<Vec<Symbol>>, GraphQueryError> {
        self::trace_path(graph, from, to, max_depth)
    }

    /// Every call path from one name to another, up to `max_depth`.
    ///
    /// `max_depth` is counted in the SYMBOLS of the path, like the limit
    /// of the shortest path.
    pub fn trace_paths_by_name(
        graph: &CallGraph,
        from: &str,
        to: &str,
        max_depth: usize,
    ) -> Result<Vec<Vec<Symbol>>, GraphQueryError> {
        self::trace_paths(graph, from, to, max_depth)
    }

    /// The shortest call path between two symbols, up to `max_depth`.
    ///
    /// `max_depth` is counted in the SYMBOLS of the path, and a limit of
    /// zero means no limit.
    pub fn trace_path_between(
        graph: &CallGraph,
        source: &SymbolId,
        target: &SymbolId,
        max_depth: usize,
    ) -> Option<Vec<Symbol>> {
        self::trace_path_between(graph, source, target, max_depth)
    }

    /// Every simple call path between two symbols, up to `max_depth`.
    ///
    /// `max_depth` is counted in the SYMBOLS of the path, like the limit
    /// of the shortest path.
    pub fn trace_paths_between(
        graph: &CallGraph,
        source: &SymbolId,
        target: &SymbolId,
        max_depth: usize,
    ) -> Vec<Vec<Symbol>> {
        self::trace_paths_between(graph, source, target, max_depth)
    }

    /// What a symbol reaches, and what reaches it.
    pub fn call_hierarchy(
        graph: &CallGraph,
        symbol: &str,
        depth: u32,
        direction: Direction,
    ) -> Result<Vec<HierarchyEntry>, GraphQueryError> {
        self::hierarchy(graph, symbol, depth, direction)
    }

    /// What the declaration `id` identifies reaches, and what reaches it.
    ///
    /// The qualified twin of [`Self::call_hierarchy`]: no name is
    /// resolved, so a homonym needs no refusal first.
    pub fn call_hierarchy_by_id(
        graph: &CallGraph,
        id: &SymbolId,
        depth: u32,
        direction: Direction,
    ) -> Result<Vec<HierarchyEntry>, GraphQueryError> {
        self::hierarchy_by_id(graph, id, depth, direction)
    }

    /// The project as a Mermaid diagram.
    pub fn mermaid_diagram(graph: &CallGraph, options: &MermaidOptions) -> MermaidDiagram {
        self::mermaid(graph, options)
    }

    /// The call flow between the project's communities.
    pub fn community_callflow(
        graph: &CallGraph,
        detection: &CommunityDetection,
        max_sections: usize,
    ) -> CommunityCallflow {
        self::community_callflow(graph, detection, max_sections)
    }

    /// The traversal a question in words walks.
    ///
    /// The MCP publishes `graph_query` and the CLI publishes
    /// `graph query`. Both ask this, so both walk the same traversal: a
    /// surface that walked its own would answer a second time, and the
    /// reader would get whichever one it happened to ask.
    pub fn graph_query(
        graph: &CallGraph,
        request: &GraphQueryRequest,
        filter: &TraversalFilter,
    ) -> GraphQueryAnswer {
        crate::application::services::graph_query::graph_query(graph, request, filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::aggregates::Symbol;
    use crate::domain::value_objects::{Location, SymbolKind};
    use std::collections::HashMap;

    fn sym(name: &str, file: &str) -> Symbol {
        Symbol::new(name, SymbolKind::Function, Location::new(file, 1, 1))
    }

    /// Two modules, each with two symbols that call each other, and one
    /// call from the first module to the second.
    fn two_modules() -> (CallGraph, Vec<SymbolId>) {
        let mut graph = CallGraph::new();
        let a = graph.add_symbol(sym("a", "src/one.rs"));
        let b = graph.add_symbol(sym("b", "src/one.rs"));
        let c = graph.add_symbol(sym("c", "src/two.rs"));
        let d = graph.add_symbol(sym("d", "src/two.rs"));
        graph
            .add_dependency(&a, &b, DependencyType::Calls)
            .expect("a calls b");
        graph
            .add_dependency(&c, &d, DependencyType::Calls)
            .expect("c calls d");
        graph
            .add_dependency(&a, &c, DependencyType::Calls)
            .expect("a calls c");
        (graph, vec![a, b, c, d])
    }

    /// The detection of that graph: two communities, and one call between
    /// them.
    fn detection(ids: &[SymbolId]) -> CommunityDetection {
        let mut node_communities = HashMap::new();
        node_communities.insert(ids[0].as_str().to_string(), 0);
        node_communities.insert(ids[1].as_str().to_string(), 0);
        node_communities.insert(ids[2].as_str().to_string(), 1);
        node_communities.insert(ids[3].as_str().to_string(), 1);
        CommunityDetection {
            communities: vec![
                CommunitySection {
                    id: 0,
                    label: "one".to_string(),
                    size: 2,
                },
                CommunitySection {
                    id: 1,
                    label: "two".to_string(),
                    size: 2,
                },
            ],
            node_communities,
        }
    }

    #[test]
    fn the_callflow_draws_a_section_per_community_and_the_calls_between_them() {
        let (graph, ids) = two_modules();
        let flow = community_callflow(&graph, &detection(&ids), 8);

        assert_eq!(
            flow.community_count, 2,
            "the count says how many there were"
        );
        assert_eq!(flow.sections_drawn, 2, "both sections are drawn");
        assert_eq!(
            flow.mermaid.matches('[').count(),
            2,
            "one box per community: {}",
            flow.mermaid
        );
        assert!(
            flow.mermaid.contains("C0 -->|1| C1"),
            "the diagram draws the call that crosses the communities: {}",
            flow.mermaid
        );
    }

    #[test]
    fn the_callflow_draws_only_the_sections_it_is_asked_for_and_says_how_many_there_were() {
        let (graph, ids) = two_modules();
        let flow = community_callflow(&graph, &detection(&ids), 1);

        assert_eq!(
            flow.community_count, 2,
            "the count says how many there were, not how many were drawn"
        );
        assert_eq!(flow.sections_drawn, 1, "only one section is drawn");
        assert_eq!(
            flow.mermaid.matches('[').count(),
            1,
            "one box, and no arrow to a section that is not drawn: {}",
            flow.mermaid
        );
    }

    #[test]
    fn hierarchy_entries_carry_the_graph_edge_relation_id() {
        let (graph, ids) = two_modules();
        let entries = hierarchy(&graph, "a", 2, Direction::Callees).expect("a is in the graph");
        let by_name: HashMap<&str, &HierarchyEntry> =
            entries.iter().map(|e| (e.name.as_str(), e)).collect();
        assert_eq!(
            by_name["b"].relation_id,
            CallGraph::relation_id(&ids[0], &ids[1], DependencyType::Calls),
            "la entrada directa lleva el id de la arista a->b"
        );
        assert_eq!(
            by_name["d"].relation_id,
            CallGraph::relation_id(&ids[2], &ids[3], DependencyType::Calls),
            "la entrada a profundidad lleva el id de la arista c->d que la alcanza"
        );
    }

    fn entry_point_fixture() -> CallGraph {
        let mut graph = CallGraph::new();
        let at = |graph: &mut CallGraph, name: &str, kind: SymbolKind, file: &str| {
            graph.add_symbol(Symbol::new(name, kind, Location::new(file, 1, 1)))
        };
        let main = at(&mut graph, "main", SymbolKind::Function, "src/main.rs");
        let helper = at(&mut graph, "helper", SymbolKind::Function, "src/main.rs");
        at(&mut graph, "counter", SymbolKind::Variable, "src/lib.rs");
        at(
            &mut graph,
            "wt_main",
            SymbolKind::Function,
            ".worktrees/wt/src/main.rs",
        );
        at(
            &mut graph,
            "sample_fn",
            SymbolKind::Function,
            "tests/fixtures/sample.rs",
        );
        at(&mut graph, "start", SymbolKind::Method, "src/engine.rs");
        graph
            .add_dependency(&main, &helper, DependencyType::Calls)
            .expect("main calls helper");
        graph
    }

    fn entry_names(symbols: &[Symbol]) -> Vec<&str> {
        symbols.iter().map(|s| s.name()).collect()
    }

    #[test]
    fn entry_point_filters_run_in_the_service() {
        let graph = entry_point_fixture();

        let got = entry_points_filtered(&graph, &EntryPointFilter::default());
        let default: Vec<&str> = entry_names(&got);
        let mut sorted = default.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            vec!["main", "start"],
            "sin filtros: solo raices ejecutables de produccion"
        );

        let all_roots = EntryPointFilter {
            executable_only: false,
            ..Default::default()
        };
        let got = entry_points_filtered(&graph, &all_roots);
        let mut names = entry_names(&got);
        names.sort();
        assert_eq!(names, vec!["counter", "main", "start"]);

        let with_non_production = EntryPointFilter {
            include_non_production: true,
            ..Default::default()
        };
        let got = entry_points_filtered(&graph, &with_non_production);
        let mut names = entry_names(&got);
        names.sort();
        assert_eq!(names, vec!["main", "sample_fn", "start", "wt_main"]);

        let variables = EntryPointFilter {
            kinds: Some(vec![SymbolKind::Variable]),
            executable_only: false,
            ..Default::default()
        };
        assert_eq!(
            entry_names(&entry_points_filtered(&graph, &variables)),
            vec!["counter"]
        );

        let by_name = EntryPointFilter {
            name_contains: Some("MAIN".to_string()),
            ..Default::default()
        };
        assert_eq!(
            entry_names(&entry_points_filtered(&graph, &by_name)),
            vec!["main"],
            "el filtro de nombre no distingue mayusculas"
        );

        let by_path = EntryPointFilter {
            path_contains: Some("fixtures".to_string()),
            include_non_production: true,
            ..Default::default()
        };
        assert_eq!(
            entry_names(&entry_points_filtered(&graph, &by_path)),
            vec!["sample_fn"]
        );

        let by_path_excluded = EntryPointFilter {
            path_contains: Some("fixtures".to_string()),
            ..Default::default()
        };
        assert!(
            entry_points_filtered(&graph, &by_path_excluded).is_empty(),
            "sin incluir no-produccion, la ruta filtrada no devuelve lo excluido"
        );
    }

    #[test]
    fn hierarchy_callers_carry_the_same_relation_id_as_the_edge() {
        let (graph, ids) = two_modules();
        let entries = hierarchy(&graph, "b", 1, Direction::Callers).expect("b is in the graph");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "a");
        assert_eq!(
            entries[0].relation_id,
            CallGraph::relation_id(&ids[0], &ids[1], DependencyType::Calls),
            "mirar la arista desde el destino devuelve el mismo id, orientado"
        );
    }

    #[test]
    fn hierarchy_by_id_walks_one_homonym_without_resolving_the_name() {
        let mut graph = CallGraph::new();
        let a_main = graph.add_symbol(sym("main", "src/one.rs"));
        let a_leaf = graph.add_symbol(sym("leaf_a", "src/one.rs"));
        let b_main = graph.add_symbol(sym("main", "src/two.rs"));
        let b_leaf = graph.add_symbol(sym("leaf_b", "src/two.rs"));
        graph
            .add_dependency(&a_main, &a_leaf, DependencyType::Calls)
            .expect("a main calls a leaf");
        graph
            .add_dependency(&b_main, &b_leaf, DependencyType::Calls)
            .expect("b main calls b leaf");

        // By name the homonym is refused, with both candidates named:
        // the qualified path must not weaken that refusal.
        let refused = hierarchy(&graph, "main", 1, Direction::Callees)
            .expect_err("a name two declarations carry is ambiguous");
        assert!(
            matches!(refused, GraphQueryError::Ambiguous { .. }),
            "the refusal is the ambiguity, not another error: {refused:?}"
        );

        // By id each declaration answers for itself.
        let entries_b =
            hierarchy_by_id(&graph, &b_main, 1, Direction::Callees).expect("by id it answers");
        assert_eq!(
            entries_b
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["leaf_b"],
            "the second main reaches only its own leaf"
        );
        let entries_a =
            hierarchy_by_id(&graph, &a_main, 1, Direction::Callees).expect("by id it answers");
        assert_eq!(
            entries_a
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["leaf_a"],
            "the first main reaches only its own leaf"
        );
    }
}
