//! The port that finds the communities of a call graph.
//!
//! The algorithm that finds them is an adapter's business: the
//! application asks for the communities of a graph, and for the edges
//! that cross a community boundary, and gets the domain's vocabulary
//! back. It never names the algorithm.

use crate::domain::aggregates::CallGraph;
use crate::domain::value_objects::{CommunityResult, SurprisingConnection};

/// Finds the communities of a call graph and the edges that cross them.
///
/// Named with the `Port` suffix because the application already had a
/// `CommunityDetection` —the value a query publishes about a graph, not
/// the capability that computes it— and two names for two different
/// things are how a reader ends up trusting the wrong one.
pub trait CommunityDetectionPort: Send + Sync {
    /// The communities of `graph`.
    ///
    /// `max_iterations` bounds how long the detection may run before it
    /// gives up and publishes what it has.
    fn detect(&self, graph: &CallGraph, max_iterations: usize) -> CommunityResult;

    /// The edges of `graph` that cross a community boundary.
    ///
    /// The communities are the ones `detect` published: the edges are
    /// surprising because of where they start and where they end.
    fn surprising_connections(
        &self,
        graph: &CallGraph,
        communities: &CommunityResult,
        top_n: usize,
    ) -> Vec<SurprisingConnection>;
}
