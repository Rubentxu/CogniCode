//! The adapter that answers the community-detection port.
//!
//! Label Propagation is the algorithm; this is the seam. The application
//! asks the port for the communities of a graph and for the edges that
//! cross a community boundary, and never names the algorithm that
//! answered.

use crate::domain::aggregates::CallGraph;
use crate::domain::ports::community_detection::CommunityDetectionPort;
use crate::domain::value_objects::{CommunityResult, SurprisingConnection};
use crate::infrastructure::graph::analytics::community_detector::CommunityDetector;

/// The community detection of a graph, by Label Propagation.
#[derive(Debug, Clone, Copy, Default)]
pub struct LabelPropagationDetection;

impl CommunityDetectionPort for LabelPropagationDetection {
    fn detect(&self, graph: &CallGraph, max_iterations: usize) -> CommunityResult {
        CommunityDetector::detect(graph, max_iterations)
    }

    fn surprising_connections(
        &self,
        graph: &CallGraph,
        communities: &CommunityResult,
        top_n: usize,
    ) -> Vec<SurprisingConnection> {
        CommunityDetector::surprising_connections(graph, communities, top_n)
            .into_iter()
            .map(
                |(source, target, source_community, target_community)| SurprisingConnection {
                    source,
                    target,
                    source_community,
                    target_community,
                },
            )
            .collect()
    }
}
