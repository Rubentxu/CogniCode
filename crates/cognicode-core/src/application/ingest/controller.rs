//! Workspace resolution helpers for the ingest pipeline (ADR-017, ADR-025).
//!
//! The PG-backed `IngestController` (async scan job orchestration over
//! `PostgresRepository`) was removed with the full postgres removal
//! (e29-7). What remains is the PG-free workspace resolver used by the
//! explorer's `WorkspaceService` and the runtime's ingest wiring.
//!
//! This module does not derive workspace identities of its own. It used to
//! carry a second derivation — `workspace_id_for_path`, the `DefaultHasher`
//! of the path *as written* — next to `graph_cache::workspace_key`, the
//! hash of the *canonical* path: two criteria for one question, and the
//! same project opened through a symlink got two identities here and one
//! there. The duplicate derivation is gone; `workspace_key` is the one
//! owner of the workspace's name.
//!
//! The published name `workspace_id_for_path` still answers, and it
//! answers with the canonical derivation: a consumer that asks for the
//! identity of a workspace gets the same identity the core gives it,
//! which is what the published name meant. Restoring the old body would
//! have restored the divergence the chain closed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// Resolves a workspace_id to its root path on disk.
pub trait WorkspaceResolver: Send + Sync {
    fn resolve(&self, workspace_id: &str) -> Option<PathBuf>;
}

impl std::fmt::Debug for dyn WorkspaceResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WorkspaceResolver(..)")
    }
}

/// The identity of the workspace at `root_path`.
///
/// This is the published function, with the canonical derivation: the
/// identity of a workspace is
/// [`workspace_key`](crate::application::graph_cache::workspace_key) —
/// the hash of the canonical path — so the same project reached by two
/// routes is one workspace, and a consumer that asks here agrees with
/// the core's cache.
///
/// The published body hashed the path *as written*, which gave the same
/// project two identities. That derivation is retired (see the module
/// doc); the published name keeps answering, with the one derivation
/// there is.
pub fn workspace_id_for_path(root_path: &std::path::Path) -> String {
    crate::application::graph_cache::workspace_key(root_path)
}

/// A simple in-memory workspace resolver (for tests / standalone mode).
#[derive(Default)]
pub struct StaticWorkspaceResolver {
    paths: Mutex<HashMap<String, PathBuf>>,
}

impl StaticWorkspaceResolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a workspace: (id, path) mapping.
    pub fn register(&self, id: impl Into<String>, path: PathBuf) {
        self.paths.lock().unwrap().insert(id.into(), path);
    }
}

impl WorkspaceResolver for StaticWorkspaceResolver {
    fn resolve(&self, workspace_id: &str) -> Option<PathBuf> {
        self.paths.lock().unwrap().get(workspace_id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_static_workspace_resolver() {
        let resolver = StaticWorkspaceResolver::new();
        resolver.register("ws1", PathBuf::from("/tmp/ws1"));
        assert_eq!(resolver.resolve("ws1"), Some(PathBuf::from("/tmp/ws1")));
        assert_eq!(resolver.resolve("nonexistent"), None);
    }
}
