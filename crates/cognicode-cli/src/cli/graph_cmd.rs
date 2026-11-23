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

use crate::cli::mermaid_format;
use crate::cli::result::GraphResult;

/// Graph subcommands
#[derive(Debug, Subcommand)]
pub enum GraphCommand {
    /// Build on-demand call-path subgraph: call sites only, no inheritance or construction relations
    OnDemand {
        /// Symbol to build subgraph around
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
        from: String,
        /// Target symbol name
        to: String,
        /// Maximum depth of the path, in the symbols of the path (0 means no limit)
        #[arg(long, default_value = "10")]
        max_depth: usize,
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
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
        symbol: String,
        /// Maximum depth
        #[arg(short = 'd', long, default_value = "3")]
        depth: u32,
        /// Direction: in (callers), out (callees)
        #[arg(long, default_value = "out")]
        direction: String,
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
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
        symbol: String,
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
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
        /// prerequisites to surface.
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
