//! What the graph did with the relations a build offered it.
//!
//! A build offers relations to a repository, and the repository says
//! which ones it took. The build has to say the same: a relation that
//! was refused is not a relation of the graph, and a number that counts
//! the *offers* is not the number the graph *holds*.
//!
//! One rule, one owner: every path that attaches relations attaches
//! them here, so the build paths and the merge path cannot drift into
//! different answers about what was refused.
//!
//! A relation travels with its class: the offer says what the relation
//! is and how it was obtained, and the graph publishes both.

<<<<<<< HEAD:crates/cognicode-core/src/domain/services/edge_attachment.rs
use crate::domain::aggregates::call_graph::SymbolId;
use crate::domain::traits::DependencyRepository;
use crate::domain::value_objects::{EdgeWeight, RejectedRelation};
=======
use crate::aggregates::call_graph::SymbolId;
use crate::value_objects::{DependencyType, RejectedRelation};
>>>>>>> 05a7f99da4a735c2be4921120afe26ed9de55e6b:crates/cognicode-domain/src/services/edge_attachment.rs

/// Offers every relation and returns the ones the graph refused to take.
///
/// `attach` is the one that decides: the repository on the build paths,
/// the merged graph on the merge path. Every refusal is kept, so a
/// relation that could not be attached leaves a fact behind instead of
/// a silence.
///
/// How many relations were taken is not returned on purpose: that
/// number counts the *offers*, and the number the graph holds is the
/// one that has to be published. The offers are counted by whoever
/// received them, not by the build that made them.
pub fn attach_relations<E: std::fmt::Display>(
    mut attach: impl FnMut(&SymbolId, &SymbolId, EdgeWeight) -> Result<(), E>,
    offers: impl IntoIterator<Item = (SymbolId, SymbolId, EdgeWeight)>,
) -> Vec<RejectedRelation> {
    let mut rejected = Vec::new();
    for (source, target, weight) in offers {
        if let Err(reason) = attach(&source, &target, weight) {
            rejected.push(RejectedRelation {
                source,
                target,
                kind: weight.kind,
                reason: reason.to_string(),
            });
        }
    }
    rejected
}

/// Offers every relation to a repository and returns the ones it refused.
///
/// The relation travels with its class: the repository that takes it
/// publishes the class of the edge it becomes. This is the build path's
/// way of attaching relations —the merge path has a graph and not a
/// repository, and offers its relations to the graph itself— and both
/// apply the same rule about what a refusal means.
pub fn attach_to_repository<R: DependencyRepository + ?Sized>(
    store: &mut R,
    offers: impl IntoIterator<Item = (SymbolId, SymbolId, EdgeWeight)>,
) -> Vec<RejectedRelation> {
    attach_relations(
        |source, target, weight| store.add_dependency_with_weight(source, target, weight),
        offers,
    )
}
