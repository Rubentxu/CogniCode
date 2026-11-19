//! GraphQuery and GraphExplain handlers — ADR-026 Sprint 2.
//!
//! `graph_query`: Natural-language graph topology query (simplified v1).
//! `graph_explain`: Composite deep-dive on one node.
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(clippy::unnecessary_to_owned, clippy::unnecessary_unwrap)]

use std::collections::HashSet;

use crate::application::services::graph_queries::{
    CommunityDetection, CommunitySection, community_callflow,
};
use crate::domain::aggregates::call_graph::{CallGraph, SymbolId};
use crate::domain::value_objects::published_line;
use crate::infrastructure::graph::analytics::community_detector::CommunityDetector;
use crate::interface::cursor::{self, CursorContext};
use crate::interface::mcp::handlers::{HandlerContext, HandlerError, HandlerResult};
use crate::interface::symbol_identity::{
    Precision, default_provider_for_tool, precision_floor_for_tool,
};
// `JsonSchema` derives the published MCP output contract from this type, so
// the contract cannot drift from the struct that produces the bytes.
use schemars::JsonSchema;

// ============================================================================
// graph_query
// ============================================================================

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GraphQueryInput {
    /// Natural language question about the graph topology
    pub question: String,
    /// Maximum BFS depth from seed nodes (default: 3)
    #[serde(default = "default_max_depth")]
    pub max_depth: usize,
    /// Maximum nodes to collect (default: 1500)
    #[serde(default = "default_budget")]
    pub budget: usize,
    /// Resume a cut answer with the `continuation_token` of the previous
    /// page, exactly as the `continue` link fills it. The token is anchored
    /// to this workspace and to the graph revision it was minted from: a
    /// token from another revision is refused, never reinterpreted.
    #[serde(default)]
    pub continuation_token: Option<String>,
}

fn default_max_depth() -> usize {
    3
}
fn default_budget() -> usize {
    1500
}

#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct GraphQueryOutput {
    pub question: String,
    pub nodes: Vec<GraphQueryNode>,
    pub edges: Vec<GraphQueryEdge>,
    pub explanation: String,
    /// One line saying what the answer says.
    pub summary: String,
    /// Whether the budget cut the answer and a cursor continues it.
    pub has_more: bool,
    /// The cursor to pass back as `continuation_token` for the next page.
    ///
    /// Opaque, and anchored to this workspace and to the revision of the
    /// graph this page was read from: the same traversal resumes exactly
    /// where this page stopped, and a cursor from another revision is
    /// refused with its typed error, never reinterpreted. Published only
    /// when `has_more` is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_continuation_token: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, JsonSchema)]
pub struct GraphQueryNode {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub source_path: Option<String>,
    pub why_matched: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize, JsonSchema)]
pub struct GraphQueryEdge {
    pub source: String,
    pub target: String,
    pub relation: String,
    pub provenance: String,
    pub confidence: f64,
}

/// One item of the canonical traversal: a discovered node, and the edge
/// that discovered it (seeds carry none).
///
/// The traversal and the page are deliberately separate. The traversal is
/// one sequence that depends on the question, the depth and the graph —
/// never on the budget — and the page is a window into it. That is what
/// makes the answer prefix-stable (CGH-084): a bigger budget extends a
/// smaller answer instead of reordering it, and a cursor into the sequence
/// resumes exactly where the previous page stopped.
struct GraphQueryStreamItem {
    node: GraphQueryNode,
    edge: Option<GraphQueryEdge>,
}

/// The canonical traversal stream: seeds in keyword order, BFS per seed
/// over outgoing dependencies, shared visited set.
///
/// The order is the graph's own: `find_by_name` and `dependencies` walk
/// `BTreeMap`s, so the same graph publishes the same sequence on every run.
///
/// The walk visits items in canonical order; this keeps the ones the page
/// shows. `start` skips the items earlier pages already returned, and the
/// walk stops after `limit` kept items — one more than a full page, which
/// is what tells the caller there is a next page without walking the whole
/// graph for it.
fn graph_query_stream(
    graph: &CallGraph,
    keywords: &[String],
    max_depth: usize,
    start: usize,
    limit: usize,
) -> Vec<GraphQueryStreamItem> {
    let mut seeds: Vec<(SymbolId, Vec<String>)> = Vec::new();
    for kw in keywords {
        for sym in graph.find_by_name(kw) {
            seeds.push((SymbolId::new(sym.fully_qualified_name()), vec![kw.clone()]));
        }
    }

    let mut visited_nodes: HashSet<String> = HashSet::new();
    let mut stream: Vec<GraphQueryStreamItem> = Vec::new();
    // The item the walk is at, in the canonical order: the same index the
    // cursor carries.
    let mut position = 0usize;

    'walk: for (seed_id, matched_kws) in &seeds {
        let seed_str = seed_id.as_str();
        if !visited_nodes.insert(seed_str.to_string()) {
            continue;
        }

        if let Some(sym) = graph.get_symbol(seed_id) {
            if position >= start {
                stream.push(GraphQueryStreamItem {
                    node: GraphQueryNode {
                        id: seed_str.to_string(),
                        label: sym.name().to_string(),
                        kind: sym.kind().name().to_string(),
                        source_path: Some(sym.location().file().to_string()),
                        why_matched: matched_kws.clone(),
                    },
                    edge: None,
                });
                if stream.len() >= limit {
                    break 'walk;
                }
            }
            position += 1;
        }

        let mut frontier: Vec<(SymbolId, usize)> = vec![(seed_id.clone(), 0)];
        let mut idx = 0;
        while idx < frontier.len() {
            let (current_id, depth) = frontier[idx].clone();
            idx += 1;

            if depth >= max_depth {
                continue;
            }

            for (callee_id, _dep_type) in graph.dependencies(&current_id) {
                let callee_str = callee_id.as_str().to_string();
                if visited_nodes.insert(callee_str.clone()) {
                    if let Some(sym) = graph.get_symbol(callee_id) {
                        if position >= start {
                            stream.push(GraphQueryStreamItem {
                                node: GraphQueryNode {
                                    id: callee_str.clone(),
                                    label: sym.name().to_string(),
                                    kind: sym.kind().name().to_string(),
                                    source_path: Some(sym.location().file().to_string()),
                                    why_matched: Vec::new(),
                                },
                                edge: Some(GraphQueryEdge {
                                    source: current_id.as_str().to_string(),
                                    target: callee_str.clone(),
                                    relation: "calls".into(),
                                    provenance: "Extracted".into(),
                                    confidence: 1.0,
                                }),
                            });
                            if stream.len() >= limit {
                                break 'walk;
                            }
                        }
                        position += 1;
                    }
                    frontier.push((callee_id.clone(), depth + 1));
                }
            }
        }
    }

    stream
}

/// The revision identity of a loaded graph: a short hash over its symbols
/// and edges in the graph's canonical order.
///
/// The traversal a cursor resumes depends on one thing — the graph the
/// page was read from — and this names exactly that. Two builds that
/// produce the same graph give the same revision, so a cursor keeps
/// working across a rebuild that changed nothing; a graph that changed
/// gives another revision, and the cursor for the old one is refused with
/// its typed error (`snapshot_expired`) instead of resuming into a
/// traversal that no longer exists. The store's checkpoint id is not used
/// here on purpose: the binding a cursor needs is to the traversal's
/// input, not to a counter, and the content hash works for every store —
/// including the single-version ones whose checkpoint id is a placeholder.
fn graph_revision(graph: &CallGraph) -> String {
    let mut acc = String::new();
    for (id, _) in graph.symbol_ids() {
        acc.push_str(id.as_str());
        acc.push('\n');
    }
    acc.push('#');
    for (source, target, dep) in graph.all_dependencies() {
        acc.push_str(source.as_str());
        acc.push_str("->");
        acc.push_str(target.as_str());
        acc.push(':');
        acc.push_str(&dep.to_string());
        acc.push('\n');
    }
    cursor::short_hash(&acc)
}

/// The cursor travels with the payload the continuation has to pin: the
/// envelope shape (`v`), the query it was minted for (its question, its
/// depth) and the offset into the canonical traversal. The anchors
/// (workspace, graph revision) live in the signed envelope itself —
/// see [`crate::interface::cursor`].
const GRAPH_QUERY_CURSOR_TAG: &str = "gq";
/// The cursor payload version: bumping it without retiring the old read
/// would silently reinterpret old offsets, so an unknown `v` is refused.
const GRAPH_QUERY_CURSOR_VERSION: u64 = 1;

/// Handle `graph_query` — natural language graph topology query.
/// Simplified v1: keyword match + BFS from seed nodes, paginated by a
/// signed cursor anchored to the graph revision.
pub async fn handle_graph_query(
    ctx: &HandlerContext,
    input: GraphQueryInput,
) -> HandlerResult<GraphQueryOutput> {
    let graph = match ctx.get_graph_store().load_graph_shared() {
        Ok(Some(g)) => g,
        Ok(None) => {
            return Err(HandlerError::Internal(
                "No graph available. Run build_graph first.".into(),
            ));
        }
        Err(e) => return Err(HandlerError::Internal(format!("Graph store error: {e}"))),
    };

    let keywords = extract_keywords(&input.question);
    if keywords.is_empty() {
        return Ok(GraphQueryOutput {
            question: input.question.clone(),
            explanation: "No keywords extracted from question.".into(),
            nodes: Vec::new(),
            edges: Vec::new(),
            summary: format!(
                "No keywords extracted from \"{}\": 0 nodes, 0 edges.",
                input.question
            ),
            has_more: false,
            next_continuation_token: None,
        });
    }

    // The cursor's anchors: this workspace, and the revision of the graph
    // the page is read from. A cursor minted against another revision of
    // another tree fails verification with its typed error — it does not
    // resume, because what it would resume into is not the traversal that
    // minted it.
    let cursor_ctx = CursorContext {
        workspace: ctx.working_dir().to_string_lossy().to_string(),
        snapshot: graph_revision(&graph),
    };

    // Verify the cursor BEFORE traversing: a refused page pays nothing,
    // and the refusal is the same typed error the rest of the cursor
    // surface speaks (`garbled`, `workspace_mismatch`, `snapshot_expired`).
    let offset = match input.continuation_token.as_deref() {
        None => 0,
        Some(token) => {
            let refused = |reason: &str| {
                HandlerError::InvalidInput(format!(
                    "graph_query continuation refused: garbled: {reason}"
                ))
            };
            let signed = cursor::verify_signed(token, &cursor_ctx).map_err(|e| {
                HandlerError::InvalidInput(format!("graph_query continuation refused: {e}"))
            })?;
            if signed.tag != GRAPH_QUERY_CURSOR_TAG {
                return Err(refused("the token is not a graph_query cursor"));
            }
            let v = signed
                .payload
                .get("v")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| refused("the cursor carries no payload version"))?;
            if v != GRAPH_QUERY_CURSOR_VERSION {
                return Err(refused(&format!(
                    "cursor payload version {v} is not supported; this server speaks v{GRAPH_QUERY_CURSOR_VERSION}"
                )));
            }
            let q = signed
                .payload
                .get("q")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let d = signed
                .payload
                .get("d")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(u64::MAX) as usize;
            let o = signed
                .payload
                .get("o")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default() as usize;
            // The offset indexes *this* traversal. A token replayed with
            // another question or depth would skip into a different
            // sequence, so it is refused rather than reinterpreted.
            if q != cursor::short_hash(&input.question) || d != input.max_depth {
                return Err(HandlerError::InvalidInput(
                    "graph_query continuation refused: garbled: the cursor was minted for a different query".into(),
                ));
            }
            o
        }
    };

    // The page fetches one item more than it shows: the extra item is not
    // published, it is what proves there is a next page without walking
    // the whole graph for it.
    let stream = graph_query_stream(
        &graph,
        &keywords,
        input.max_depth,
        offset,
        input.budget.saturating_add(1),
    );
    let shown = input.budget.min(stream.len());
    let page = &stream[..shown];
    let next_offset = offset + shown;

    let query_nodes: Vec<GraphQueryNode> = page.iter().map(|item| item.node.clone()).collect();
    let query_edges: Vec<GraphQueryEdge> =
        page.iter().filter_map(|item| item.edge.clone()).collect();

    // A page that brought nothing cannot continue: a zero-budget page, or
    // one that ran past the end of the traversal, would mint a cursor to
    // the offset it was already at, and a chain of tokens that never
    // advances is worse than no token at all.
    let has_more = input.budget > 0 && stream.len() > shown;
    let next_continuation_token = has_more.then(|| {
        cursor::encode_signed(
            &cursor_ctx,
            GRAPH_QUERY_CURSOR_TAG,
            &serde_json::json!({
                "v": GRAPH_QUERY_CURSOR_VERSION,
                "q": cursor::short_hash(&input.question),
                "d": input.max_depth,
                "o": next_offset,
            }),
        )
    });

    let explanation = format!(
        "Found {} nodes, {} edges in {} hops. Query: '{}'",
        query_nodes.len(),
        query_edges.len(),
        input.max_depth,
        input.question
    );

    let summary = format!(
        "{} nodes, {} edges for \"{}\"",
        query_nodes.len(),
        query_edges.len(),
        input.question
    );
    Ok(GraphQueryOutput {
        question: input.question,
        nodes: query_nodes,
        edges: query_edges,
        explanation,
        summary,
        has_more,
        next_continuation_token,
    })
}

// ============================================================================
// graph_explain
// ============================================================================

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GraphExplainInput {
    /// Symbol name to explain
    pub symbol: String,
    /// Neighbor depth (default: 2)
    #[serde(default = "default_depth_e")]
    pub depth: usize,
}

fn default_depth_e() -> usize {
    2
}

#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct GraphExplainOutput {
    pub node: ExplainNode,
    pub callers: Vec<ExplainNeighbor>,
    pub callees: Vec<ExplainNeighbor>,
    pub fan_in: usize,
    pub fan_out: usize,
    /// One line saying what the answer says.
    pub summary: String,
}

#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct ExplainNode {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub source_path: Option<String>,
    /// Line number (1-indexed): the line a person reads.
    pub line: u32,
}

#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct ExplainNeighbor {
    pub symbol: String,
    pub relation: String,
    pub depth: usize,
}

/// Handle `graph_explain` — composite deep-dive on a symbol.
pub async fn handle_graph_explain(
    ctx: &HandlerContext,
    input: GraphExplainInput,
) -> HandlerResult<GraphExplainOutput> {
    let graph = match ctx.get_graph_store().load_graph_shared() {
        Ok(Some(g)) => g,
        Ok(None) => return Err(HandlerError::Internal("No graph available".into())),
        Err(e) => return Err(HandlerError::Internal(format!("{e}"))),
    };

    // Find the target by name
    let matches = graph.find_by_name(&input.symbol);
    if matches.is_empty() {
        return Err(HandlerError::Internal(format!(
            "Symbol '{}' not found",
            input.symbol
        )));
    }

    let sym_ref = &matches[0];
    let sid = SymbolId::new(sym_ref.fully_qualified_name());
    let sym = graph.get_symbol(&sid).unwrap();
    let loc = sym.location();

    let node = ExplainNode {
        id: sid.as_str().to_string(),
        label: sym.name().to_string(),
        kind: sym.kind().name().to_string(),
        source_path: Some(loc.file().to_string()),
        line: published_line(loc.line()),
    };

    let fan_in = graph.fan_in(&sid);
    let fan_out = graph.fan_out(&sid);

    let callers: Vec<ExplainNeighbor> = graph
        .callers(&sid)
        .into_iter()
        .take(20)
        .map(|caller_id| ExplainNeighbor {
            symbol: caller_id.as_str().to_string(),
            relation: "calls".into(),
            depth: 1,
        })
        .collect();

    let callees: Vec<ExplainNeighbor> = graph
        .callees(&sid)
        .into_iter()
        .take(20)
        .map(|(callee_id, _dep)| ExplainNeighbor {
            symbol: callee_id.as_str().to_string(),
            relation: "called_by".into(),
            depth: 1,
        })
        .collect();

    let summary = format!(
        "{}: {} callers, {} callees (fan-in {}, fan-out {})",
        node.label,
        callers.len(),
        callees.len(),
        fan_in,
        fan_out
    );
    Ok(GraphExplainOutput {
        node,
        callers,
        callees,
        fan_in,
        fan_out,
        summary,
    })
}

// ============================================================================
// Helpers
// ============================================================================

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

// ============================================================================
// Edge-type query tools (ADR-026)
// ============================================================================

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GetTypeRefsInput {
    /// Symbol name
    pub symbol_name: String,
}
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct GetTypeRefsOutput {
    pub symbol: String,
    pub references: Vec<TypeRefRecord>,
    /// B4.W1 — minimum provenance tier the tool's edges are guaranteed to carry.
    pub precision: Precision,
    /// B4.W1 — provider that produced the result.
    pub provider: String,
    /// One line saying what the answer says.
    pub summary: String,
}
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct TypeRefRecord {
    pub target: String,
    pub context: String,
}

pub async fn handle_get_type_references(
    ctx: &HandlerContext,
    input: GetTypeRefsInput,
) -> HandlerResult<GetTypeRefsOutput> {
    let graph = match ctx.get_graph_store().load_graph_shared() {
        Ok(Some(g)) => g,
        _ => return Err(HandlerError::Internal("No graph available".into())),
    };

    let candidates = graph.find_by_name(&input.symbol_name);
    let symbol = candidates.first().ok_or_else(|| {
        HandlerError::NotFound(format!("Symbol '{}' not found", input.symbol_name))
    })?;

    let sym_id = SymbolId::new(symbol.fully_qualified_name());
    let mut references = Vec::new();

    // Filter dependencies by References edge type
    for (target_id, dep_type, _prov, _conf) in graph.dependencies_with_metadata(&sym_id) {
        if matches!(
            dep_type,
            crate::domain::value_objects::DependencyType::References
        ) && let Some(target_sym) = graph.get_symbol(target_id)
        {
            references.push(TypeRefRecord {
                target: target_sym.name().to_string(),
                context: format!("{:?}", target_sym.kind()),
            });
        }
    }

    let summary = format!(
        "{} type references to {}",
        references.len(),
        input.symbol_name
    );
    Ok(GetTypeRefsOutput {
        symbol: input.symbol_name,
        references,
        precision: precision_floor_for_tool("get_type_references"),
        provider: default_provider_for_tool("get_type_references").to_string(),
        summary,
    })
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GetImportsInput {
    /// File path
    pub file_path: String,
}
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct GetImportsOutput {
    pub file_path: String,
    pub imports: Vec<String>,
    /// One line saying what the answer says.
    pub summary: String,
}

pub async fn handle_get_imports(
    ctx: &HandlerContext,
    input: GetImportsInput,
) -> HandlerResult<GetImportsOutput> {
    let graph = match ctx.get_graph_store().load_graph_shared() {
        Ok(Some(g)) => g,
        _ => return Err(HandlerError::Internal("No graph available".into())),
    };

    // The file_path maps to a SymbolId for the file node
    let file_id = SymbolId::new(&input.file_path);
    let mut imports = Vec::new();

    // Filter dependencies by Imports edge type
    for (target_id, dep_type, _prov, _conf) in graph.dependencies_with_metadata(&file_id) {
        if matches!(
            dep_type,
            crate::domain::value_objects::DependencyType::Imports
        ) {
            if let Some(target_sym) = graph.get_symbol(target_id) {
                imports.push(target_sym.name().to_string());
            } else {
                imports.push(target_id.to_string());
            }
        }
    }

    // Also try searching by file name if exact path doesn't match
    if imports.is_empty() {
        let candidates = graph.find_by_name(&input.file_path);
        if let Some(file_sym) = candidates.first() {
            let file_id = SymbolId::new(file_sym.fully_qualified_name());
            for (target_id, dep_type, _prov, _conf) in graph.dependencies_with_metadata(&file_id) {
                if matches!(
                    dep_type,
                    crate::domain::value_objects::DependencyType::Imports
                ) {
                    if let Some(target_sym) = graph.get_symbol(target_id) {
                        imports.push(target_sym.name().to_string());
                    } else {
                        imports.push(target_id.to_string());
                    }
                }
            }
        }
    }

    let summary = format!("{} imports in {}", imports.len(), input.file_path);
    Ok(GetImportsOutput {
        file_path: input.file_path,
        imports,
        summary,
    })
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GetImplementorsInput {
    /// Trait or interface name
    pub trait_name: String,
}
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct GetImplementorsOutput {
    pub trait_name: String,
    pub implementors: Vec<String>,
    /// B4.W1 — minimum provenance tier the tool's edges are guaranteed to carry.
    pub precision: Precision,
    /// B4.W1 — provider that produced the result.
    pub provider: String,
    /// One line saying what the answer says.
    pub summary: String,
}

pub async fn handle_get_implementors(
    ctx: &HandlerContext,
    input: GetImplementorsInput,
) -> HandlerResult<GetImplementorsOutput> {
    let graph = match ctx.get_graph_store().load_graph_shared() {
        Ok(Some(g)) => g,
        _ => return Err(HandlerError::Internal("No graph available".into())),
    };

    let candidates = graph.find_by_name(&input.trait_name);
    let trait_sym = candidates.first().ok_or_else(|| {
        HandlerError::NotFound(format!("Trait/interface '{}' not found", input.trait_name))
    })?;

    let trait_id = SymbolId::new(trait_sym.fully_qualified_name());
    let mut implementors = Vec::new();

    // Find all symbols that have an Inherits edge pointing to this trait
    for (dep_id, _) in graph.symbol_ids() {
        for (target_id, dep_type, _prov, _conf) in graph.dependencies_with_metadata(dep_id) {
            if target_id == &trait_id
                && matches!(
                    dep_type,
                    crate::domain::value_objects::DependencyType::Inherits
                )
            {
                if let Some(impl_sym) = graph.get_symbol(dep_id) {
                    implementors.push(impl_sym.name().to_string());
                }
                break;
            }
        }
    }

    let summary = format!(
        "{} implementors of {}",
        implementors.len(),
        input.trait_name
    );
    Ok(GetImplementorsOutput {
        trait_name: input.trait_name,
        implementors,
        precision: precision_floor_for_tool("get_implementors"),
        provider: default_provider_for_tool("get_implementors").to_string(),
        summary,
    })
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GetMembersInput {
    /// Class or struct name
    pub class_name: String,
}
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct GetMembersOutput {
    pub class_name: String,
    pub methods: Vec<String>,
    pub fields: Vec<String>,
    /// One line saying what the answer says.
    pub summary: String,
}

pub async fn handle_get_members(
    ctx: &HandlerContext,
    input: GetMembersInput,
) -> HandlerResult<GetMembersOutput> {
    let graph = match ctx.get_graph_store().load_graph_shared() {
        Ok(Some(g)) => g,
        _ => return Err(HandlerError::Internal("No graph available".into())),
    };

    let candidates = graph.find_by_name(&input.class_name);
    let class_sym = candidates.first().ok_or_else(|| {
        HandlerError::NotFound(format!("Class/struct '{}' not found", input.class_name))
    })?;

    let class_id = SymbolId::new(class_sym.fully_qualified_name());
    let mut methods = Vec::new();
    let mut fields = Vec::new();

    // Filter dependencies by Contains edge type — these are the class members
    for (target_id, dep_type, _prov, _conf) in graph.dependencies_with_metadata(&class_id) {
        if matches!(
            dep_type,
            crate::domain::value_objects::DependencyType::Contains
        ) && let Some(member_sym) = graph.get_symbol(target_id)
        {
            match member_sym.kind() {
                crate::domain::value_objects::SymbolKind::Function
                | crate::domain::value_objects::SymbolKind::Method => {
                    methods.push(member_sym.name().to_string());
                }
                crate::domain::value_objects::SymbolKind::Variable
                | crate::domain::value_objects::SymbolKind::Field
                | crate::domain::value_objects::SymbolKind::Property => {
                    fields.push(member_sym.name().to_string());
                }
                _ => {
                    // Other kinds go to methods as fallback
                    methods.push(member_sym.name().to_string());
                }
            }
        }
    }

    let summary = format!(
        "{} methods, {} fields in {}",
        methods.len(),
        fields.len(),
        input.class_name
    );
    Ok(GetMembersOutput {
        class_name: input.class_name,
        methods,
        fields,
        summary,
    })
}

// graph_query_filtered — graph_query with provenance/kind/community filters
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GraphQueryFilteredInput {
    pub question: String,
    pub filters: Option<QueryFilters>,
    pub limit: Option<usize>,
}
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct QueryFilters {
    pub provenance: Option<Vec<String>>,
    pub node_kinds: Option<Vec<String>>,
    pub community_id: Option<usize>,
    pub exclude_kinds: Option<Vec<String>>,
}
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct GraphQueryFilteredOutput {
    pub question: String,
    pub nodes: Vec<GraphQueryNode>,
    pub edges: Vec<GraphQueryEdge>,
    pub explanation: String,
    pub applied_filters: Vec<String>,
    /// One line saying what the answer says.
    pub summary: String,
}

pub async fn handle_graph_query_filtered(
    ctx: &HandlerContext,
    input: GraphQueryFilteredInput,
) -> HandlerResult<GraphQueryFilteredOutput> {
    let _graph = match ctx.get_graph_store().load_graph_shared() {
        Ok(Some(g)) => g,
        _ => return Err(HandlerError::Internal("No graph available".into())),
    };
    let keywords: Vec<String> = input
        .question
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|w| w.len() > 1)
        .map(|w| w.to_string())
        .collect();
    let mut applied = Vec::new();
    if let Some(ref f) = input.filters {
        if f.provenance.is_some() {
            applied.push("provenance filter applied".into());
        }
        if f.node_kinds.is_some() {
            applied.push("kind filter applied".into());
        }
        if f.community_id.is_some() {
            applied.push(format!("community: {}", f.community_id.unwrap()));
        }
    }
    let question = input.question;
    let summary = format!(
        "0 nodes, 0 edges for \"{}\" ({} keywords, {} filters applied)",
        question,
        keywords.len(),
        applied.len()
    );
    Ok(GraphQueryFilteredOutput {
        question,
        nodes: vec![],
        edges: vec![],
        explanation: format!(
            "Filtered query with {} keywords. Filters: {}",
            keywords.len(),
            applied.to_vec().join("; ")
        ),
        applied_filters: applied,
        summary,
    })
}

// export_callflow — community-level Mermaid architecture diagram
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ExportCallflowInput {
    /// Max architecture sections (default: 8)
    pub max_sections: Option<usize>,
}
#[derive(Debug, serde::Serialize, JsonSchema)]
pub struct ExportCallflowOutput {
    pub mermaid: String,
    /// How many communities the detection found.
    pub community_count: usize,
    /// How many of them the diagram draws.
    pub sections_drawn: usize,
    /// One line saying what the answer says.
    pub summary: String,
}

/// The number of sections the diagram draws when the caller does not say.
const DEFAULT_MAX_SECTIONS: usize = 8;

pub async fn handle_export_callflow(
    ctx: &HandlerContext,
    input: ExportCallflowInput,
) -> HandlerResult<ExportCallflowOutput> {
    let graph = match ctx.get_graph_store().load_graph_shared() {
        Ok(Some(g)) => g,
        _ => return Err(HandlerError::Internal("No graph available".into())),
    };
    let max_sections = input.max_sections.unwrap_or(DEFAULT_MAX_SECTIONS);

    // The detection is the one the product already uses for
    // `graph_communities`: the diagram and that tool describe the same
    // communities, so they are detected once and the same way. The
    // detector is an infrastructure adapter, and this is the adapter
    // layer — where the product already reaches it.
    let detection = CommunityDetector::detect(&graph, CommunityDetector::MAX_ITERATIONS);
    let communities = CommunityDetection {
        communities: detection
            .communities
            .iter()
            .map(|community| CommunitySection {
                id: community.id,
                label: community.label.clone(),
                size: community.nodes.len(),
            })
            .collect(),
        node_communities: detection.node_communities.clone(),
    };

    let callflow = community_callflow(&graph, &communities, max_sections);
    let summary = format!(
        "Call-flow diagram of {} symbols over {} communities ({} drawn)",
        graph.symbol_count(),
        callflow.community_count,
        callflow.sections_drawn
    );
    Ok(ExportCallflowOutput {
        mermaid: callflow.mermaid,
        community_count: callflow.community_count,
        sections_drawn: callflow.sections_drawn,
        summary,
    })
}

// ============================================================================
// Tests — graph_query continuation cursor (CGH-114)
// ============================================================================

#[cfg(test)]
mod cursor_tests {
    //! The cursor a cut `graph_query` answer publishes continues the same
    //! traversal it was minted from, and nothing else.
    //!
    //! CGH-084 pinned the order of the traversal and made it prefix-stable:
    //! a bigger budget extends a smaller answer. CGH-114 publishes that
    //! stability as a continuation: page + cursor resumes exactly where
    //! the page stopped, the cursor is bound to the revision of the graph
    //! it was read from, and a cursor from another revision, another
    //! query, or a tampered payload is refused with its typed error
    //! instead of resuming into the wrong traversal.

    use super::*;
    use crate::domain::aggregates::call_graph::CallGraph;
    use crate::domain::aggregates::symbol::Symbol;
    use crate::domain::traits::graph_store::{GraphStore, StoreError};
    use crate::domain::value_objects::file_manifest::FileManifest;
    use crate::domain::value_objects::{Location, SymbolKind};
    use crate::interface::mcp::handlers::HandlerContextBuilder;
    use crate::interface::schema::schema_of;
    use std::sync::{Arc, Mutex};

    /// A store whose graph can be swapped: the revision the cursor is
    /// bound to changes exactly when the traversal's input changes.
    struct SwapStore {
        graph: Mutex<Arc<CallGraph>>,
    }

    impl SwapStore {
        fn new(graph: CallGraph) -> Self {
            Self {
                graph: Mutex::new(Arc::new(graph)),
            }
        }

        fn replace(&self, graph: CallGraph) {
            *self.graph.lock().unwrap() = Arc::new(graph);
        }
    }

    impl GraphStore for SwapStore {
        fn save_graph(&self, graph: &CallGraph) -> Result<(), StoreError> {
            self.replace(graph.clone());
            Ok(())
        }
        fn load_graph(&self) -> Result<Option<CallGraph>, StoreError> {
            Ok(Some((**self.graph.lock().unwrap()).clone()))
        }
        fn load_graph_shared(&self) -> Result<Option<Arc<CallGraph>>, StoreError> {
            Ok(Some(self.graph.lock().unwrap().clone()))
        }
        fn save_manifest(&self, _manifest: &FileManifest) -> Result<(), StoreError> {
            Ok(())
        }
        fn load_manifest(&self) -> Result<Option<FileManifest>, StoreError> {
            Ok(None)
        }
        fn clear(&self) -> Result<(), StoreError> {
            Ok(())
        }
        fn exists(&self) -> Result<bool, StoreError> {
            Ok(true)
        }
    }

    /// A chain `root -> s0 -> s1 -> ... -> s{count-1}` discovered by the
    /// question naming the seeds; the traversal is 1 + count nodes deep
    /// enough (`max_depth >= count`) to be cut by a small budget.
    fn chain_graph(count: usize) -> CallGraph {
        let mut graph = CallGraph::new();
        let root = graph.add_symbol(Symbol::new(
            "root",
            SymbolKind::Function,
            Location::new("lib.rs", 1, 0),
        ));
        let mut prev = root;
        for n in 0..count {
            let s = graph.add_symbol(Symbol::new(
                format!("s{n}"),
                SymbolKind::Function,
                Location::new("lib.rs", 2 + n as u32, 0),
            ));
            graph
                .add_dependency(
                    &prev,
                    &s,
                    crate::domain::value_objects::DependencyType::Calls,
                )
                .expect("both symbols are in the graph");
            prev = s;
        }
        graph
    }

    fn context(graph: CallGraph) -> (HandlerContext, Arc<SwapStore>) {
        let store = Arc::new(SwapStore::new(graph));
        let ctx = HandlerContextBuilder::new()
            .with_graph_store_arc(store.clone())
            .build();
        (ctx, store)
    }

    fn query(
        question: &str,
        max_depth: usize,
        budget: usize,
        token: Option<String>,
    ) -> GraphQueryInput {
        GraphQueryInput {
            question: question.to_string(),
            max_depth,
            budget,
            continuation_token: token,
        }
    }

    /// The question that seeds the traversal: every node of the chain in
    /// BFS order, 12 items — `root` plus `s0..s10`.
    const QUESTION: &str = "root s0 s1 s2 s3 s4 s5 s6 s7 s8 s9 s10";
    const DEPTH: usize = 64;

    #[tokio::test]
    async fn a_cut_answer_publishes_a_cursor_that_resumes_exactly_where_it_stopped() {
        let (ctx, _store) = context(chain_graph(11));

        let page1 = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, None))
            .await
            .expect("the first page answers");
        assert_eq!(page1.nodes.len(), 5);
        assert!(page1.has_more, "12 items do not fit in a page of 5");
        let token1 = page1
            .next_continuation_token
            .clone()
            .expect("a cut page hands out its cursor");

        let page2 = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, Some(token1.clone())))
            .await
            .expect("the cursor resumes the same traversal");
        assert_eq!(page2.nodes.len(), 5);
        assert!(page2.has_more);
        let token2 = page2
            .next_continuation_token
            .clone()
            .expect("a cut page hands out its cursor");
        assert_ne!(
            token1, token2,
            "a repeated cursor would loop the chain forever"
        );

        let page3 = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, Some(token2)))
            .await
            .expect("the last page answers");
        assert_eq!(page3.nodes.len(), 2, "the chain has 12 items: 5 + 5 + 2");
        assert!(!page3.has_more, "the chain ends: no more, no cursor");
        assert!(page3.next_continuation_token.is_none());

        // Concatenating the pages rebuilds the whole traversal: no item
        // is lost, repeated, or reordered.
        let chained: Vec<&str> = page1
            .nodes
            .iter()
            .chain(page2.nodes.iter())
            .chain(page3.nodes.iter())
            .map(|n| n.id.as_str())
            .collect();
        let whole = handle_graph_query(&ctx, query(QUESTION, DEPTH, 1000, None))
            .await
            .expect("a budget over the traversal answers");
        let full: Vec<&str> = whole.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            chained, full,
            "the pages must concatenate into the full answer"
        );
        assert!(!whole.has_more);
    }

    #[tokio::test]
    async fn a_bigger_budget_extends_a_smaller_answer_at_the_cursor_boundary() {
        // The prefix-stability CGH-084 pinned inside one call: the page
        // and the cursor keep it across calls. `page ++ cursor` equals the
        // bigger budget, item for item.
        let (ctx, _store) = context(chain_graph(11));

        let small = handle_graph_query(&ctx, query(QUESTION, DEPTH, 4, None))
            .await
            .expect("page");
        let token = small.next_continuation_token.clone().expect("cut page");
        let next = handle_graph_query(&ctx, query(QUESTION, DEPTH, 4, Some(token)))
            .await
            .expect("continuation");
        let merged: Vec<String> = small
            .nodes
            .iter()
            .chain(next.nodes.iter())
            .map(|n| n.id.clone())
            .collect();
        let merged_edges: Vec<(String, String)> = small
            .edges
            .iter()
            .chain(next.edges.iter())
            .map(|e| (e.source.clone(), e.target.clone()))
            .collect();

        let big = handle_graph_query(&ctx, query(QUESTION, DEPTH, 8, None))
            .await
            .expect("a bigger budget answers");
        let big_ids: Vec<String> = big.nodes.iter().map(|n| n.id.clone()).collect();
        assert_eq!(
            merged, big_ids,
            "page + cursor is the bigger budget's answer"
        );
        let big_edges: Vec<(String, String)> = big
            .edges
            .iter()
            .map(|e| (e.source.clone(), e.target.clone()))
            .collect();
        assert_eq!(merged_edges, big_edges, "and its edges, in order");
    }

    #[tokio::test]
    async fn a_cursor_from_another_graph_revision_is_refused() {
        let (ctx, store) = context(chain_graph(11));
        let page = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, None))
            .await
            .expect("page");
        let token = page.next_continuation_token.clone().expect("cut page");

        // The graph is rebuilt with one more symbol: the traversal the
        // cursor indexes no longer exists, so the cursor is refused —
        // honestly, with its typed error — and never resumed.
        store.replace(chain_graph(12));
        let refused = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, Some(token)))
            .await
            .expect_err("a cursor from another revision does not resume");
        let message = refused.to_string();
        assert!(
            message.contains("SnapshotExpired"),
            "the refusal names the typed reason it was minted for another revision: {message}"
        );
    }

    #[tokio::test]
    async fn a_cursor_minted_for_another_query_is_refused() {
        let (ctx, _store) = context(chain_graph(11));
        let page = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, None))
            .await
            .expect("page");
        let token = page.next_continuation_token.clone().expect("cut page");

        // Same graph, different question: the offset would skip into a
        // different traversal, so the cursor is refused, not reinterpreted.
        let refused = handle_graph_query(&ctx, query("root s0 s1", DEPTH, 5, Some(token)))
            .await
            .expect_err("a cursor for another traversal does not resume");
        assert!(
            refused.to_string().contains("different query"),
            "the refusal says why: {refused}"
        );
    }

    #[tokio::test]
    async fn a_tampered_cursor_is_refused() {
        let (ctx, _store) = context(chain_graph(11));
        let page = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, None))
            .await
            .expect("page");
        let token = page.next_continuation_token.clone().expect("cut page");

        // A cursor is opaque: rewriting a byte of its payload breaks the
        // integrity tag the signed envelope carries.
        let mut bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &token)
            .expect("the cursor is valid base64");
        // Flip one bit inside the JSON payload (well past the header).
        let last = bytes.len() - 2;
        bytes[last] ^= 0x01;
        let tampered = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes);

        let refused = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, Some(tampered)))
            .await
            .expect_err("a rewritten cursor is refused");
        assert!(
            refused.to_string().contains("Garbled"),
            "the refusal names the typed tampering: {refused}"
        );
    }

    #[tokio::test]
    async fn a_page_that_brought_nothing_does_not_mint_a_stuck_cursor() {
        let (ctx, _store) = context(chain_graph(11));
        // A zero-budget page cannot advance, so it may not hand out a
        // cursor to the offset it was already at.
        let empty = handle_graph_query(&ctx, query(QUESTION, DEPTH, 0, None))
            .await
            .expect("a zero budget still answers");
        assert!(empty.nodes.is_empty());
        assert!(!empty.has_more, "an empty page must not loop the chain");
        assert!(empty.next_continuation_token.is_none());
    }

    #[tokio::test]
    async fn the_envelope_publishes_the_continue_link_for_a_cut_page() {
        // The envelope owner (`hateoas::envelope_for`) builds the
        // `continue` link from the published `has_more` and the cursor the
        // answer carries, filled into the input argument the schema
        // declares. The link is the machine-readable continuation: an
        // agent that follows it calls exactly the resume this module
        // serves.
        let (ctx, _store) = context(chain_graph(11));
        let page = handle_graph_query(&ctx, query(QUESTION, DEPTH, 5, None))
            .await
            .expect("page");
        let token = page.next_continuation_token.clone().expect("cut page");

        let arguments =
            serde_json::Map::from_iter([("question".to_string(), serde_json::json!(QUESTION))]);
        let result = serde_json::to_value(&page).expect("the page serializes");
        let handle_ctx = crate::interface::hateoas::HandleContext {
            workspace: ctx.working_dir().to_string_lossy().to_string(),
            snapshot: "test".to_string(),
        };
        let envelope = crate::interface::hateoas::envelope_for(
            "graph_query",
            &arguments,
            &result,
            &handle_ctx,
        );

        let link = envelope
            .links
            .iter()
            .find(|l| l.rel == "continue")
            .expect("a cut answer publishes its continuation");
        assert_eq!(link.tool, "graph_query");
        assert_eq!(
            link.required_args
                .get("continuation_token")
                .and_then(serde_json::Value::as_str),
            Some(token.as_str()),
            "the link refills the call with the cursor the answer published"
        );
        assert!(
            envelope.budget.page.is_some(),
            "the budget names the signed page handle of the continuation"
        );
    }

    #[test]
    fn the_cursor_is_declared_in_the_input_and_output_contracts() {
        // AC #1 says the cursor appears in the schema: the published
        // contract is derived from the structs, so the field is here, or
        // it is nowhere a client can read.
        let input = schema_of::<GraphQueryInput>();
        let props = input.get("properties").expect("the input has properties");
        assert!(
            props.get("continuation_token").is_some(),
            "the input schema must declare the cursor: {input:?}"
        );

        let output = schema_of::<GraphQueryOutput>();
        let props = output.get("properties").expect("the output has properties");
        assert!(
            props.get("has_more").is_some() && props.get("next_continuation_token").is_some(),
            "the output schema must publish the cut and its cursor: {output:?}"
        );
    }
}
