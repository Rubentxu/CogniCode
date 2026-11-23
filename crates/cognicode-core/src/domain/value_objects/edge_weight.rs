//! `EdgeWeight` — what a graph edge carries while it travels.
//!
//! An edge is two things at once: the relation it states (`Calls`,
//! `Imports`, `Inherits`…) and the class that says **how it was
//! obtained** —read out of the code, or only recognised by the reader.
//!
//! The two travel together because they travel together in the graph: the
//! graph publishes the relation and its class side by side, and an edge
//! that lost its class on the way would arrive saying it was read out of
//! code when the reader only recognised it.
//!
//! The class itself is an [`ExtractionContext`], and the pair the graph
//! publishes is stamped by the domain's confidence rules —the only place
//! that assigns one. This type carries the class; it does not decide it.

use crate::domain::services::ExtractionContext;
use crate::domain::value_objects::DependencyType;

/// What a graph edge carries: the relation it states, and the class that
/// says how it was obtained.
///
/// `PartialEq` is derived and not `Eq` because the context carries a
/// heuristic score, and a score is an `f64`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeWeight {
    /// What the relation is.
    pub kind: DependencyType,
    /// How the edge was obtained.
    pub context: ExtractionContext,
}

impl EdgeWeight {
    /// An edge that carries a relation and the class it was obtained with.
    pub fn new(kind: DependencyType, context: ExtractionContext) -> Self {
        Self { kind, context }
    }

    /// An edge that was read out of the code.
    ///
    /// The default class of a relation a reader read: the code says it, so
    /// the edge is a direct extraction.
    pub fn direct(kind: DependencyType) -> Self {
        Self::new(kind, ExtractionContext::DirectExtraction)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direct_edge_carries_the_direct_class() {
        let weight = EdgeWeight::direct(DependencyType::Calls);
        assert_eq!(weight.kind, DependencyType::Calls);
        assert_eq!(weight.context, ExtractionContext::DirectExtraction);
    }

    #[test]
    fn an_edge_carries_the_class_it_was_given() {
        let weight = EdgeWeight::new(
            DependencyType::Calls,
            ExtractionContext::Heuristic { score: 0.6 },
        );
        assert_eq!(weight.kind, DependencyType::Calls);
        assert_eq!(weight.context, ExtractionContext::Heuristic { score: 0.6 });
    }
}
