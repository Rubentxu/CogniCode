//! The published async port for reading node properties.
//!
//! The capability — reading the properties of a node — did not leave the
//! core: it is the synchronous
//! [`node_properties`](crate::domain::traits::graph_query_port::GraphQueryPort::node_properties)
//! of the graph query port. What changed is the *name* of the async port
//! that carried it for the consumers that had one.
//!
//! The published port is kept here, with the published shape, so that a
//! consumer that implements it keeps compiling. The port is a name and a
//! contract: the method it declares, its signature and its
//! [`async_trait`](async_trait) form are the published ones.

use async_trait::async_trait;

use crate::domain::aggregates::SymbolId;
use std::collections::HashMap;

/// Async port for reading node properties (ownership attribution).
///
/// Methods return `Option<HashMap>` so that callers can degrade
/// gracefully when the underlying repository has no data for the given
/// id (or when no repository is wired).
#[async_trait]
pub trait NodePropertyRepository: Send + Sync {
    /// Return the JSONB properties map for `id`, or `None` if not present.
    async fn node_properties(&self, id: &SymbolId) -> Option<HashMap<String, String>>;
}
