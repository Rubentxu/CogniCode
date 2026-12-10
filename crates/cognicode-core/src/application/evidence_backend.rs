// E1.W3 — Evidence backend registry (the `evidence_backend` seam).
//
// The seam feeds the MCP tools `list_evidence` / `search_evidence`
// (see `cognicode-mcp`'s dispatch, gated behind the
// `evidence-cli-ladybug` feature). To keep `cognicode-core` free of
// the store's native dependency, the actual query implementation is
// provided by an `EvidenceBackend` registered at startup by the
// runtime that owns the store.
//
// Rationale (PRF / Hexagonal):
//   * `cognicode-core` defines the *port* (`EvidenceBackend` trait +
//     `register_evidence_backend` hook + the factory lookup).
//   * The store adapter lives downstream: the `cognicode evidence
//     <list|search>` subcommand and its in-CLI Ladybug adapter were
//     retired in CGH-212.04.01, and the evidence store now lives in
//     cognicode-explorer, which registers the factory from its own
//     runtime.
//   * This mirrors how the rest of the workspace already splits domain
//     ports from infrastructure adapters.
//
// The registry exposes a factory closure rather than a single
// `Arc<dyn EvidenceBackend>` so a runtime can open the backend for a
// requested path (or `None` for "use the backend's default").
//
// Default-build behaviour:
//   * When `cognicode-core` is compiled without `evidence-cli-ladybug`,
//     the entire module is `cfg`-stripped — including the trait and
//     the registry. No dead code, no dangling symbols.
//   * When compiled with `evidence-cli-ladybug` but no backend
//     registered (e.g. a downstream consumer forgets to call
//     `register_evidence_backend`), the MCP tools return an error
//     pointing at the missing registration. This is the failure mode
//     documented in ADR-009 §3.

use crate::domain::ports::evidence_store::{EvidenceKind, EvidenceSummary};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// E1.W3 — Backend trait for the `cognicode evidence` family.
///
/// Implementations live downstream, in the runtime that owns the evidence
/// store (cognicode-explorer since CGH-212.04.01; the CLI's
/// `LadybugEvidenceBackend` went with the retired `evidence` surface) and
/// are registered once at startup via [`register_evidence_backend`].
///
/// The trait is intentionally narrow: only the two read operations
/// surfaced in E1.W3. Writing evidence rows stays out of scope (the
/// writer port is the next E1 slice — E1.W4 — and will use the same
/// factory pattern when it lands).
pub trait EvidenceBackend: Send + Sync {
    /// List evidence rows for a workspace, optionally filtered by kind.
    fn list(
        &self,
        workspace: &str,
        kind: Option<EvidenceKind>,
    ) -> Result<Vec<EvidenceSummary>, String>;

    /// Full-text search across evidence titles and excerpts.
    fn search(
        &self,
        workspace: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<EvidenceSummary>, String>;
}

/// Factory that opens a backend for a specific DB path. The runtime
/// that owns the evidence store registers one factory at startup; the
/// MCP tools `list_evidence` / `search_evidence` fetch it through
/// `evidence_backend_factory` and call it on every invocation (they
/// pass `None`, the store's default path).
///
/// The returned backend is wrapped in an `Arc` so the caller can
/// keep it alive for the duration of the query without re-opening.
pub type EvidenceBackendFactory =
    Arc<dyn Fn(Option<&PathBuf>) -> Result<Arc<dyn EvidenceBackend>, String> + Send + Sync>;

static EVIDENCE_BACKEND_FACTORY: OnceLock<EvidenceBackendFactory> = OnceLock::new();

/// Register the global evidence backend factory. Called by the runtime
/// that owns the evidence store (cognicode-explorer since CGH-212.04.01)
/// under `#[cfg(feature = "evidence-cli-ladybug")]`.
///
/// Returns `Ok(())` on first successful registration. Subsequent calls
/// are ignored (logged to stderr) — this prevents accidental
/// double-registration from blowing up the host process.
pub fn register_evidence_backend(factory: EvidenceBackendFactory) -> Result<(), String> {
    match EVIDENCE_BACKEND_FACTORY.set(factory) {
        Ok(()) => Ok(()),
        Err(_) => {
            eprintln!(
                "cognicode-core: evidence backend factory already registered; \
                 second register_evidence_backend call ignored"
            );
            Ok(())
        }
    }
}

/// Look up the registered factory, if any.
pub fn evidence_backend_factory() -> Option<EvidenceBackendFactory> {
    EVIDENCE_BACKEND_FACTORY.get().cloned()
}
