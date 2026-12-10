//! CogniCode Core - Code intelligence library for AI agents

// B4.W2 — architecture as diagnostic (read-only surface, no gate authority).
pub mod architecture;
// B3.W4 — análisis incremental fiable (SHA-256 + CacheStore por sesión).
pub mod application;
pub mod assurance_export;
// The compatibility seam of the published API: the paths a consumer of
// the published crate still spells, kept alive so that publishing the
// new core breaks nobody (CGH-209).
pub mod compat;
// The domain layer lives inside the core tree: the vocabulary and the
// ports, with no grammar and no protocol attached. It was the
// `cognicode-domain` crate until the SDK packaging unit (CGH-219) moved
// it into the core package; the published surface
// `cognicode_core::domain::…` is the module tree itself now, so every
// consumer that spells that path keeps compiling unchanged.
pub mod domain;
// B4.W5 — Composite impact query for agents (evidence, not verdict).
pub mod impact;
pub mod incremental;
pub mod infrastructure;
pub mod interface;
// TASK-61/62 — las reglas de path del workspace: la única
// implementación de la frontera, debajo de la capa de interfaz para
// que el MCP y el pipeline de refactor pidan el mismo juicio
// (TASK-219).
pub(crate) mod paths;
pub mod product;
// B5 — Safe refactoring & authorized changes (v0.101.15).
//   B5.W1: `refactor::plan` (id, workspace_identity, basis,
//          edits, preconditions, risks + sha256 digest).
//   B5.W3: `refactor::apply` (autoridad separada, transactional
//          writes, rollback, AAT-B5-01..03).
pub mod refactor;
pub mod schemas;

// Helpers for the tests of this crate: things a test needs that the
// product does not have. They live here so that the tests of four
// modules share one way of doing them.
#[cfg(test)]
pub mod test_support;

// Re-export the main facade
pub use application::dto;
pub use application::workspace_session::{WorkspaceError, WorkspaceResult, WorkspaceSession};

// Re-export commonly used types
pub use anyhow::Context;
pub use anyhow::Result;
