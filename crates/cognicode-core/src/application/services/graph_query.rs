//! The graph question, answered once: the traversal every surface that
//! asks it walks.
//!
//! ## Why this module exists
//!
//! The MCP publishes `graph_query` and the CLI publishes `graph query`.
//! Both put the same question to the same graph, so both have to walk the
//! same traversal: two walks are two answers, and the reader gets
//! whichever one it happened to ask.
//!
//! So the semantics of the question live here — the seeds it names, the
//! walk it runs, the window it publishes, the limits it ran under and
//! whether a next page exists — and each surface asks this module for
//! them. The MCP and the CLI are adapters over this answer.
//!
//! ## What does not live here
//!
//! - **The cursor.** A cursor is anchored to a workspace and to the
//!   revision of a graph, it is signed, and it is refused with a typed
//!   error: that belongs to the interface that owns the surface, because
//!   the workspace and the revision are facts about that surface's
//!   session, not about the traversal.
//! - **The coverage of the graph that was read**, and the way the answer
//!   is shown: what a surface shows belongs to the surface.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::application::services::graph_operators::symbols_named;
use crate::domain::aggregates::call_graph::{CallGraph, SymbolId};
use crate::domain::value_objects::{Provenance, SymbolKind};

/// The question, as the traversal is asked.
///
/// `start` is the offset of the page into the canonical traversal: zero
/// for a whole answer, and the offset a cursor carries for the page that
/// follows one.
#[derive(Debug, Clone)]
pub struct GraphQueryRequest {
    /// The question, in the words a person asked it.
    pub question: String,
    /// The deepest level the walk reaches from the seeds.
    pub max_depth: usize,
    /// How many elements the page holds, counting seeds, discovered nodes
    /// and edges together.
    pub budget: usize,
    /// Where the page starts in the canonical traversal.
    pub start: usize,
}

/// Why the answer was cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TruncationReason {
    /// The page ran out of budget: the traversal has a next page.
    Budget,
    /// The walk reached the depth it was given: what lies beyond it is
    /// not part of the traversal, so there is nothing to continue.
    MaxDepth,
}

impl TruncationReason {
    /// The name a surface publishes for this reason.
    pub fn as_str(&self) -> &'static str {
        match self {
            TruncationReason::Budget => "budget",
            TruncationReason::MaxDepth => "max_depth",
        }
    }
}

/// A node the walk reached.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct GraphQueryNode {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub source_path: Option<String>,
    /// The words of the question that matched this node as a seed. Empty
    /// for a node the walk discovered.
    pub why_matched: Vec<String>,
}

/// One relation the walk followed, as the graph holds it.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct GraphQueryEdge {
    pub source: String,
    pub target: String,
    /// The kind of relation: `calls`, `imports`, `inherits`,
    /// `uses_generic`, `references`, `defines`, `annotated_by` or
    /// `contains`.
    pub relation: String,
    /// How the graph established the relation: `Extracted`, `Inferred`,
    /// `Ambiguous`, `Manual` or `Tested`.
    pub provenance: String,
    /// How sure the graph is, as it recorded it.
    pub confidence: f64,
    /// Whether this edge is the one through which the walk first reached
    /// its target. `false` for a relation that reaches a node the walk
    /// already knew, or a second relation between the same two nodes.
    pub discovers: bool,
}

/// What a filtered query left out of the walk because a filter excluded it,
/// as opposed to the budget or the depth.
///
/// The counts are over the part of the walk that ran: when the answer is
/// cut, what lies beyond the cut is counted by nobody.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct FilteredOut {
    /// Distinct symbols the walk reached and a node filter excluded: seeds
    /// and discovered nodes alike.
    pub nodes: usize,
    /// Relations the walk met and a filter excluded: those whose provenance
    /// is not admitted, and those that lead to an excluded node.
    pub edges: usize,
}

/// What the traversal answers.
///
/// The answer is a function of the graph, the question, the limits and the
/// filter; nothing else decides what comes out.
#[derive(Debug, Clone)]
pub struct GraphQueryAnswer {
    /// The nodes reached: the seeds first, then the nodes the walk
    /// discovered, in discovery order.
    pub nodes: Vec<GraphQueryNode>,
    /// The edges the walk followed, in the order it followed them. An edge
    /// never appears before its two endpoints are in `nodes`.
    pub edges: Vec<GraphQueryEdge>,
    /// What the walk found, in one line.
    pub explanation: String,
    /// The deepest level a returned node sits at.
    pub depth_reached: usize,
    /// How many elements (nodes plus edges) the answer holds.
    pub budget_used: usize,
    /// Whether something the walk could reach was left out, because of the
    /// budget or the depth.
    pub truncated: bool,
    /// Why: `budget` when the answer reached the budget, `max_depth` when
    /// nodes at the last depth have outgoing edges that were not followed,
    /// `None` when the answer is not cut. `budget` wins when both apply.
    pub truncation_reason: Option<TruncationReason>,
    /// How many returned nodes have outgoing edges that were not followed
    /// because they sit at the last depth.
    pub unexpanded_nodes: usize,
    /// What the filters excluded from the walk.
    pub filtered_out: FilteredOut,
    /// Whether the budget cut the answer and a next page exists.
    ///
    /// A cut by `max_depth` is not a continuation: the traversal is over,
    /// what sits beyond the depth is not in it. Only a cut by `budget`
    /// means "there is a next page".
    pub has_more: bool,
}

/// What a walk is allowed to follow and to return.
///
/// The default admits everything: it is the traversal `graph_query` runs.
/// A filtered query narrows that same traversal, so a filter restricts
/// what the walk follows (and so what it can reach through it), never what
/// the answer claims to have looked at.
#[derive(Debug, Default)]
pub struct TraversalFilter {
    /// Provenances the walk follows. `None` follows every provenance.
    pub provenance: Option<HashSet<Provenance>>,
    /// Kinds a node must have. `None` admits every kind.
    pub kinds: Option<HashSet<SymbolKind>>,
    /// Kinds no node may have. Wins over `kinds`.
    pub excluded_kinds: HashSet<SymbolKind>,
    /// The community every node must belong to.
    pub community: Option<CommunityScope>,
}

/// A community, as the detection that `graph_communities` runs numbers it.
#[derive(Debug, Clone)]
pub struct CommunityScope {
    /// The number the detection gave the community.
    pub id: u32,
    /// Community of every symbol, by symbol id.
    pub members: HashMap<String, u32>,
}

impl TraversalFilter {
    /// Whether the walk may follow a relation of this provenance.
    pub fn admits_edge(&self, provenance: Provenance) -> bool {
        self.provenance
            .as_ref()
            .is_none_or(|admitted| admitted.contains(&provenance))
    }

    /// Whether the walk may reach `id`. A relation to something the graph
    /// holds no symbol for is not the filter's to judge: the walk drops it
    /// on its own, as it does without filters.
    pub fn admits_node(&self, graph: &CallGraph, id: &SymbolId) -> bool {
        let Some(symbol) = graph.get_symbol(id) else {
            return true;
        };
        let kind = symbol.kind();
        if self.excluded_kinds.contains(kind) {
            return false;
        }
        if self
            .kinds
            .as_ref()
            .is_some_and(|kinds| !kinds.contains(kind))
        {
            return false;
        }
        self.community
            .as_ref()
            .is_none_or(|scope| scope.members.get(id.as_str()) == Some(&scope.id))
    }

    /// Whether `id` has an outgoing relation this filter lets the walk
    /// follow.
    fn has_followable_outgoing(&self, graph: &CallGraph, id: &SymbolId) -> bool {
        graph
            .dependencies_with_metadata(id)
            .any(|(target, _, provenance, _)| {
                self.admits_edge(provenance) && self.admits_node(graph, target)
            })
    }
}

/// How a walk stopped.
#[derive(Debug, Default)]
struct Walk {
    nodes: Vec<GraphQueryNode>,
    edges: Vec<GraphQueryEdge>,
    budget_reached: bool,
    unexpanded: usize,
    depth_reached: usize,
    filtered_out: FilteredOut,
    /// How many traversal elements sit before the page window: the earlier
    /// pages' items the walk walked through without holding. The cursor
    /// offset is exactly this count once the window opened.
    skipped: usize,
}

/// What the page window does with the traversal element the walk is at.
enum PageItem {
    /// The element sits before the window: earlier pages own it. The walk
    /// still walks through it — what lies behind it is reachable only
    /// through it — but this page does not hold it.
    Before,
    /// The element is kept in this page.
    Keep,
    /// The page is full and this element is the one past it: its existence
    /// is the proof that a next page has something to resume into, and the
    /// walk stops here without needing to traverse the rest of the graph.
    Proof,
}

impl Walk {
    /// How many elements this page holds.
    fn held(&self) -> usize {
        self.nodes.len() + self.edges.len()
    }

    /// Where the element at the next traversal position goes.
    ///
    /// The traversal is the sequence the unbounded walk produces — one
    /// position per seed, discovered node and followed edge, in discovery
    /// order — and the page is the window `[start, start + budget)` of it.
    /// An element past the window is the proof there is a next page: the
    /// walk stops at it instead of walking the whole graph to count what
    /// is left.
    fn page_item(&mut self, start: usize, budget: usize) -> PageItem {
        if self.skipped + self.held() < start {
            self.skipped += 1;
            PageItem::Before
        } else if self.held() < budget {
            PageItem::Keep
        } else {
            PageItem::Proof
        }
    }
}

fn node_of(graph: &CallGraph, id: &SymbolId, why_matched: Vec<String>) -> Option<GraphQueryNode> {
    let symbol = graph.get_symbol(id)?;
    Some(GraphQueryNode {
        id: id.as_str().to_string(),
        label: symbol.name().to_string(),
        kind: symbol.kind().name().to_string(),
        source_path: Some(symbol.location().file().to_string()),
        why_matched,
    })
}

/// The seeds of a question: the symbols a word of it names, each once, with
/// every word that named it.
///
/// The order is the order of the words, and within a word the order of the
/// symbol ids: it does not depend on how the graph was written.
fn seeds_of(graph: &CallGraph, keywords: &[String]) -> Vec<(SymbolId, Vec<String>)> {
    let mut seeds: Vec<(SymbolId, Vec<String>)> = Vec::new();
    let mut position: HashMap<String, usize> = HashMap::new();
    for keyword in keywords {
        for id in symbols_named(graph, keyword) {
            match position.get(id.as_str()) {
                Some(&at) => seeds[at].1.push(keyword.clone()),
                None => {
                    position.insert(id.as_str().to_string(), seeds.len());
                    seeds.push((id, vec![keyword.clone()]));
                }
            }
        }
    }
    seeds
}

/// Breadth-first walk from the seeds along the outgoing edges, windowed to
/// a page.
///
/// The traversal is the sequence the unbounded walk produces — one position
/// per seed, discovered node and followed edge, in discovery order — and it
/// depends on the question, the depth and the graph, never on the budget.
/// The page is the window `[start, start + budget)` of that sequence: the
/// walk still walks through the elements before `start` (what lies behind
/// them is reachable only through them) but holds none of them, and stops
/// at the first element past the window — that element is the proof a next
/// page has something to resume into, so the rest of the graph never has to
/// be traversed for it. With `start = 0` this is the answer CGH-084 pinned:
/// a prefix of the unbounded one whatever the budget is. The edges of a
/// node come out in the graph's canonical order, and a node is emitted
/// before the edge that discovers it. The filter decides what is followed
/// before the budget sees it: an excluded element is counted in
/// `filtered_out` and costs no budget.
fn walk(
    graph: &CallGraph,
    filter: &TraversalFilter,
    seeds: Vec<(SymbolId, Vec<String>)>,
    max_depth: usize,
    budget: usize,
    start: usize,
) -> Walk {
    let mut walk = Walk::default();
    let mut known: HashSet<SymbolId> = HashSet::new();
    let mut excluded: HashSet<SymbolId> = HashSet::new();
    // The third field says whether this queued node is held by the page:
    // the walk expands the nodes before the window as well — what lies
    // behind them is reachable only through them — but the depth answers
    // (unexpanded, depth reached) belong to the page, not to the road.
    let mut queue: VecDeque<(SymbolId, usize, bool)> = VecDeque::new();

    for (id, words) in seeds {
        let Some(node) = node_of(graph, &id, words) else {
            continue;
        };
        if !filter.admits_node(graph, &id) {
            excluded.insert(id);
            continue;
        }
        let held = match walk.page_item(start, budget) {
            PageItem::Before => false,
            PageItem::Keep => {
                walk.nodes.push(node);
                true
            }
            PageItem::Proof => {
                walk.filtered_out.nodes = excluded.len();
                return stopped_by_budget(graph, filter, walk, queue, max_depth);
            }
        };
        known.insert(id.clone());
        queue.push_back((id, 0, held));
    }

    while let Some((current, depth, held)) = queue.pop_front() {
        if depth >= max_depth {
            if held && filter.has_followable_outgoing(graph, &current) {
                walk.unexpanded += 1;
            }
            continue;
        }
        for (target, dependency, provenance, confidence) in
            graph.dependencies_with_metadata(&current)
        {
            if !filter.admits_edge(provenance) {
                walk.filtered_out.edges += 1;
                continue;
            }
            let discovers = !known.contains(target);
            if discovers {
                if !filter.admits_node(graph, target) {
                    excluded.insert(target.clone());
                    walk.filtered_out.edges += 1;
                    continue;
                }
                // A relation to something the graph holds no symbol for is
                // not a relation between two nodes.
                let Some(node) = node_of(graph, target, Vec::new()) else {
                    continue;
                };
                let node_held = match walk.page_item(start, budget) {
                    PageItem::Before => false,
                    PageItem::Keep => {
                        walk.nodes.push(node);
                        walk.depth_reached = walk.depth_reached.max(depth + 1);
                        true
                    }
                    PageItem::Proof => {
                        walk.filtered_out.nodes = excluded.len();
                        return stopped_by_budget(graph, filter, walk, queue, max_depth);
                    }
                };
                known.insert(target.clone());
                queue.push_back((target.clone(), depth + 1, node_held));
            }
            match walk.page_item(start, budget) {
                PageItem::Before => {}
                PageItem::Keep => walk.edges.push(GraphQueryEdge {
                    source: current.as_str().to_string(),
                    target: target.as_str().to_string(),
                    relation: dependency.to_string(),
                    provenance: provenance.to_string(),
                    confidence,
                    discovers,
                }),
                PageItem::Proof => {
                    walk.filtered_out.nodes = excluded.len();
                    return stopped_by_budget(graph, filter, walk, queue, max_depth);
                }
            }
        }
    }
    walk.filtered_out.nodes = excluded.len();
    walk
}

/// The walk, stopped because the next element did not fit.
///
/// The nodes still waiting at the last depth are counted as unexpanded, as
/// the ones the walk reached before the stop were: the depth is a limit of
/// the answer too, and it is reported whether or not the budget came first.
fn stopped_by_budget(
    graph: &CallGraph,
    filter: &TraversalFilter,
    mut walk: Walk,
    queue: VecDeque<(SymbolId, usize, bool)>,
    max_depth: usize,
) -> Walk {
    walk.budget_reached = true;
    walk.unexpanded += queue
        .iter()
        .filter(|(id, depth, held)| {
            *held && *depth >= max_depth && filter.has_followable_outgoing(graph, id)
        })
        .count();
    walk
}

/// The traversal a graph question walks: the seeds the question names, the
/// walk under `filter`, and the limits the answer was cut by.
///
/// The answer is a function of the graph, the question, the limits and the
/// filter; nothing else decides what comes out.
///
/// `request.start` is the offset into the canonical traversal this page
/// windows: zero for a whole answer. The answer says whether the walk met
/// an element past the window — a next page exists, even if this page held
/// nothing (a zero-budget page proves the traversal is not over without
/// continuing it).
pub fn graph_query(
    graph: &CallGraph,
    request: &GraphQueryRequest,
    filter: &TraversalFilter,
) -> GraphQueryAnswer {
    let keywords = extract_keywords(&request.question);
    let seeds = seeds_of(graph, &keywords);
    let walk = walk(
        graph,
        filter,
        seeds,
        request.max_depth,
        request.budget,
        request.start,
    );
    let more_items = walk.budget_reached;

    let truncation_reason = if walk.budget_reached {
        Some(TruncationReason::Budget)
    } else if walk.unexpanded > 0 {
        Some(TruncationReason::MaxDepth)
    } else {
        None
    };
    let explanation = if keywords.is_empty() {
        "No keywords extracted from question.".to_string()
    } else {
        format!(
            "Found {} nodes, {} edges in {} hops. Query: '{}'",
            walk.nodes.len(),
            walk.edges.len(),
            request.max_depth,
            request.question
        )
    };
    let budget_used = walk.nodes.len() + walk.edges.len();
    let nodes = walk.nodes;
    let edges = walk.edges;
    GraphQueryAnswer {
        // A page that brought nothing cannot continue: a zero-budget page,
        // or one that ran past the end of the traversal, would leave the
        // offset where it was, and a chain of pages that never advances is
        // worse than no next page at all.
        has_more: more_items && !nodes.is_empty(),
        truncated: truncation_reason.is_some(),
        truncation_reason,
        unexpanded_nodes: walk.unexpanded,
        filtered_out: walk.filtered_out,
        depth_reached: walk.depth_reached,
        nodes,
        edges,
        explanation,
        budget_used,
    }
}

/// The words of a question that can name a symbol.
///
/// The stop words are the ones that name nothing in a graph, and a word
/// shorter than two characters names nothing either.
fn extract_keywords(question: &str) -> Vec<String> {
    let words: Vec<String> = question
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|w| w.len() > 1 && !STOP_WORDS.contains(w))
        .map(|w| w.to_string())
        .collect();

    let mut seen = std::collections::HashSet::new();
    let mut unique: Vec<String> = Vec::new();
    for w in words {
        if seen.insert(w.clone()) {
            unique.push(w);
        }
    }
    unique
}

/// The words of a question that name nothing in a graph.
static STOP_WORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "is",
    "are",
    "was",
    "were",
    "does",
    "do",
    "did",
    "what",
    "how",
    "who",
    "where",
    "when",
    "why",
    "which",
    "whom",
    "connects",
    "connect",
    "connected",
    "connecting",
    "between",
    "from",
    "to",
    "in",
    "on",
    "at",
    "of",
    "for",
    "with",
    "and",
    "or",
    "but",
    "not",
    "this",
    "that",
    "these",
    "those",
    "it",
    "its",
    "they",
    "them",
    "we",
    "you",
    "i",
    "me",
    "my",
];
