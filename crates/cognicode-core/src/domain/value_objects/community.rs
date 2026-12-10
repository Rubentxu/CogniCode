//! The communities a call graph holds, and the edges that cross them.
//!
//! The vocabulary is the domain's: a community is a group of symbols that
//! call each other more than they call the rest, and the edges that cross
//! a community boundary are the surprising ones. Which algorithm finds
//! them is the adapter's business — the application asks for the
//! communities of a graph and gets these back.

use std::collections::HashMap;

use crate::domain::aggregates::call_graph::SymbolId;

/// A detected community of symbols.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Community {
    /// Sequential community ID (0-based, deterministic).
    pub id: u32,
    /// Human-readable label derived from the most common file prefix.
    pub label: String,
    /// Symbols in this community.
    pub nodes: Vec<SymbolId>,
    /// Number of internal edges (within community).
    pub internal_edges: usize,
    /// Number of external edges (to other communities).
    pub external_edges: usize,
    /// Cohesion score: internal / (internal + external). 1.0 = fully cohesive.
    pub cohesion: f64,
}

/// Result of community detection.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CommunityResult {
    /// Detected communities, sorted by size descending.
    pub communities: Vec<Community>,
    /// Map from SymbolId to community ID.
    pub node_communities: HashMap<String, u32>,
    /// Number of iterations until convergence.
    pub iterations: usize,
    /// Whether the algorithm converged.
    pub converged: bool,
}

/// An edge that crosses community boundaries.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SurprisingConnection {
    /// The symbol the edge starts at.
    pub source: SymbolId,
    /// The symbol the edge ends at.
    pub target: SymbolId,
    /// The community the edge starts in.
    pub source_community: u32,
    /// The community the edge ends in.
    pub target_community: u32,
}
