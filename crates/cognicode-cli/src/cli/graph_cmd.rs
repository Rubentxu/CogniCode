//! The graph questions, asked from the command line.
//!
//! The `cognicode graph` family lives in its own module because it is one
//! family: the questions the CLI puts to the graph, and the answers it
//! publishes. `commands.rs` is over the size the ratchet allows and may
//! only shrink, so the family has a home of its own.
//!
//! The questions themselves have an owner in the application layer — the
//! same one the MCP asks — and this module is an adapter over it: the CLI
//! and the MCP walk the same traversal, or one of them is a second answer
//! to the same question.

use std::path::PathBuf;
use std::time::Instant;

use clap::Subcommand;

use cognicode_core::application::services::analysis_service::AnalysisService;
use cognicode_core::application::services::graph_query::{GraphQueryRequest, TraversalFilter};
use cognicode_core::domain::aggregates::call_graph::{CallGraph, SymbolId};

use crate::cli::mermaid_format;
use crate::cli::result::GraphResult;

/// Graph subcommands
#[derive(Debug, Subcommand)]
pub enum GraphCommand {
    /// Build on-demand call-path subgraph: call sites only, no inheritance or construction relations
    OnDemand {
        /// Symbol to build subgraph around. Resolved by name over the
        /// strategy's own index, not over the project graph: when
        /// several declarations carry the name, the first location
        /// found is the root — homonyms are not refused here. To ask
        /// about one declaration among homonyms, use
        /// `graph hierarchy --symbol-id` instead.
        symbol: String,
        /// Traversal depth
        #[arg(short = 'd', long, default_value = "3")]
        depth: u32,
        /// Direction: in, out, both
        #[arg(long, default_value = "both")]
        direction: String,
        /// Directory to search in
        #[arg(default_value = ".")]
        path: String,
    },
    /// Get per-file graph
    PerFile {
        /// File path to get graph for
        file: String,
    },
    /// Get full project graph
    Full {
        /// Rebuild the full graph
        #[arg(long)]
        rebuild: bool,
        /// Output format: text or json (PRF-CLI-02: json mode writes
        /// schema-versioned structured data to stdout; logs stay on stderr)
        #[arg(long, default_value = "text")]
        format: String,
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
    },
    /// Find hot paths (most called functions)
    HotPaths {
        /// Maximum number of results
        #[arg(short = 'n', long, default_value = "10")]
        limit: usize,
        /// Minimum fan-in (number of callers)
        #[arg(long, default_value = "1")]
        min_fan_in: usize,
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
    },
    /// Get entry points (symbols with no incoming edges)
    EntryPoints {
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
    },
    /// Get leaf functions (symbols with no outgoing edges)
    LeafFunctions {
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
    },
    /// Trace execution path between two symbols
    TracePath {
        /// Source symbol name
        from: Option<String>,
        /// Target symbol name
        to: Option<String>,
        /// Qualified identity of the source declaration: the id
        /// `find` publishes for it (`file:name:line`). For a name
        /// several declarations carry, this is how one is asked about.
        #[arg(long)]
        from_id: Option<String>,
        /// Qualified identity of the target declaration, like
        /// `--from-id`.
        #[arg(long)]
        to_id: Option<String>,
        /// Maximum depth of the path, in the symbols of the path (0 means no limit)
        #[arg(long, default_value = "10")]
        max_depth: usize,
        /// Directory to analyze
        path: Option<String>,
    },
    /// Export graph to Mermaid format
    Mermaid {
        /// File to export (or directory for full graph)
        #[arg(default_value = ".")]
        path: String,
        /// The format the graph publishes the diagram in.
        #[arg(long, default_value = mermaid_format::DEFAULT, help = mermaid_format::help())]
        format: String,
    },
    /// Get call hierarchy for a symbol
    Hierarchy {
        /// Symbol name
        symbol: Option<String>,
        /// Qualified identity of one declaration: the id `find`
        /// publishes for it (`file:name:line`). For a name several
        /// declarations carry, this is how one is asked about.
        #[arg(long)]
        symbol_id: Option<String>,
        /// Maximum depth
        #[arg(short = 'd', long, default_value = "3")]
        depth: u32,
        /// Direction: in (callers), out (callees)
        #[arg(long, default_value = "out")]
        direction: String,
        /// Directory to analyze
        path: Option<String>,
    },
    /// Get complexity metrics
    Complexity {
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
    },
    /// Analyze impact of changing a symbol
    Impact {
        /// Symbol name to analyze
        symbol: Option<String>,
        /// Qualified identity of one declaration: the id `find`
        /// publishes for it (`file:name:line`). For a name several
        /// declarations carry, this is how one is asked about.
        #[arg(long)]
        symbol_id: Option<String>,
        /// Directory to analyze
        path: Option<String>,
    },
    /// B4.W5 — Composite impact query for agents. Aggregates
    /// impact paths + architecture observations + quality findings
    /// + suggested follow-ups / prerequisites for a symbol.
    ///
    /// INVESTIGATIVE, NOT AUTHORITATIVE: the result carries
    /// `verdict_refused: true` precisely so the agent never treats
    /// this as a verdict. Use the suggested follow-ups
    /// (`suggested_follow_ups`) and prerequisites
    /// (`suggested_prerequisites`) to investigate each piece.
    #[command(name = "impact-composite")]
    ImpactComposite {
        /// Symbol qualified name to investigate. Must match a
        /// `ToolDescriptor::name` in the catalog for follow-ups /
        /// prerequisites to surface. This is a catalog name, not a
        /// project-graph declaration: the composite does not read the
        /// graph, so it takes no `--symbol-id` — use `graph impact
        /// --symbol-id` to ask about one declaration among homonyms.
        symbol: String,
        /// Optional depth limit for the impact extractor (B4.W1).
        #[arg(short = 'd', long)]
        depth: Option<usize>,
        /// Directory to analyze (workspace root for the query).
        #[arg(default_value = ".")]
        path: String,
    },
    /// Ask the graph a question in words and get the traversal back.
    ///
    /// The same question the MCP's `graph_query` answers, over the same
    /// graph: the CLI and the MCP are adapters over one owner, so both
    /// walk the same traversal and publish the same nodes and edges.
    Query {
        /// The question, in the words a person asks it.
        question: String,
        /// Maximum BFS depth from the seed nodes (default: 3). Depth 0
        /// returns only the seeds.
        #[arg(short = 'd', long, default_value = "3")]
        max_depth: usize,
        /// Maximum elements the answer holds, counting seed nodes,
        /// discovered nodes and edges together (default: 1500).
        #[arg(long, default_value = "1500")]
        budget: usize,
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
    },
}

/// The name and the directory a one-target subcommand was given.
///
/// The symbol is an optional positional and the directory follows it,
/// so a single bare argument after `--symbol-id <id>` binds to the
/// symbol slot. That argument is the directory: the name slot is
/// already filled by the id. With no id, the slots mean what they
/// always meant.
pub fn name_and_path<'a>(
    symbol: Option<&'a str>,
    path: Option<&'a str>,
    symbol_id: Option<&str>,
) -> (Option<&'a str>, &'a str) {
    match (symbol, path) {
        (Some(only), None) if symbol_id.is_some() => (None, only),
        (name, directory) => (name, directory.unwrap_or(".")),
    }
}

/// The two names and the directory `trace-path` was given.
///
/// Bare arguments fill the still-open slots in order — a name slot
/// only when its id was not given, then the directory. A leftover
/// bare argument was meant for a slot an id already fills; it is
/// handed back as that name so the target refusal names both givens
/// instead of the handler guessing.
pub fn trace_path_names<'a>(
    from: Option<&'a str>,
    to: Option<&'a str>,
    path: Option<&'a str>,
    from_id: Option<&str>,
    to_id: Option<&str>,
) -> (Option<&'a str>, Option<&'a str>, &'a str) {
    let bare: Vec<&'a str> = [from, to, path].into_iter().flatten().collect();
    let mut index = 0;
    let mut from_name = None;
    let mut to_name = None;
    if from_id.is_none() {
        from_name = bare.get(index).copied();
        if from_name.is_some() {
            index += 1;
        }
    }
    if to_id.is_none() {
        to_name = bare.get(index).copied();
        if to_name.is_some() {
            index += 1;
        }
    }
    let mut directory = ".";
    if let Some(value) = bare.get(index) {
        directory = value;
        index += 1;
    }
    if let Some(leftover) = bare.get(index) {
        if from_id.is_some() && from_name.is_none() {
            from_name = Some(leftover);
        } else if to_id.is_some() && to_name.is_none() {
            to_name = Some(leftover);
        }
    }
    (from_name, to_name, directory)
}

/// One qualified target: the declaration a name or an id identifies,
/// and the name the answer publishes for it.
///
/// A name several declarations carry is refused by the resolution, with
/// the candidates named; an id needs no resolution — it is the identity
/// the graph itself publishes. Both given or neither is refused here
/// too, in the goals' words: the handler asks about exactly one
/// declaration, and this helper is where that decision is enforced.
pub fn qualified_target(
    graph: &CallGraph,
    name: Option<&str>,
    id: Option<&str>,
    command: &str,
    name_arg: &str,
    id_arg: &str,
) -> Result<(SymbolId, String), Box<dyn std::error::Error>> {
    match (name, id) {
        (Some(name), None) => {
            let resolved = AnalysisService::resolve_symbol(graph, name)
                .map_err(|e| -> Box<dyn std::error::Error> { Box::new(e) })?;
            Ok((resolved, name.to_string()))
        }
        (None, Some(id)) => {
            let qualified = SymbolId::new(id);
            let display = graph
                .get_symbol(&qualified)
                .map(|found| found.name().to_string())
                .unwrap_or_else(|| id.to_string());
            Ok((qualified, display))
        }
        (Some(_), Some(_)) => Err(format!(
            "the command `{command}` takes one target: give {name_arg} or {id_arg}, not both"
        )
        .into()),
        (None, None) => Err(format!(
            "the command `{command}` takes one target: give {name_arg} or {id_arg}"
        )
        .into()),
    }
}

/// The traversal a question walked, published as the CLI's answer.
///
/// The walk has one owner — the application use case the MCP asks too —
/// so the CLI does not decide what the answer holds: it asks, and it
/// publishes what it was told.
pub fn run_query(
    question: &str,
    max_depth: usize,
    budget: usize,
    path: &str,
) -> Result<GraphResult, Box<dyn std::error::Error>> {
    let start = Instant::now();

    let dir = PathBuf::from(path);
    // The graph comes from the same authority the MCP uses.
    let graph = crate::cli::commands::project_graph_of(&dir)?.graph;

    let request = GraphQueryRequest {
        question: question.to_string(),
        max_depth,
        budget,
        // The CLI answers a whole traversal: the cursor that windows it
        // belongs to the MCP surface, which owns the workspace and the
        // revision a cursor is anchored to.
        start: 0,
    };
    // The question has one owner: the MCP asks it too, and both walk the
    // same traversal.
    let answer = AnalysisService::graph_query(&graph, &request, &TraversalFilter::default());

    let elapsed = start.elapsed().as_millis();
    Ok(GraphResult::GraphQuery {
        question: question.to_string(),
        max_depth,
        budget,
        nodes: answer.nodes,
        edges: answer.edges,
        truncated: answer.truncated,
        truncation_reason: answer
            .truncation_reason
            .map(|reason| reason.as_str().to_string()),
        has_more: answer.has_more,
        budget_used: answer.budget_used,
        elapsed_ms: elapsed,
    })
}
