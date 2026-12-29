//! Application Layer - Use cases and application services
//!
//! This module contains the application services that orchestrate
//! domain logic and provide use case implementations.

pub mod advisory_correlation;
pub mod advisory_snapshot;
pub mod architecture;
pub mod artifact_inspection;
pub mod artifact_sbom;
pub mod behaviors;
pub mod cancellation;
pub mod dependency_inventory;
pub mod yanked_status;
// The opt-in native resolution of a workspace unit: the package manager
// itself, under an explicit authorisation and an isolation-capable
// backend. Nothing here runs unless the operator asked for it.
pub mod dependency_inventory_native;
// e68 WU2 — affected-work planner over WU1 FactDelta + e66 ReadSet.
// The module declaration is ungated so the pure cost vocabulary
// (`change_tracking::cost`: WorkId, CostEstimator) compiles without the
// kernel; every kernel-dependent submodule carries its own
// `evidence-kernel` gate (CGH-218 AC6a).
pub mod change_tracking;
// B2.W1 — common execution model: AnalysisBasis + AnalysisOutcome<T> +
// AnalysisOp + Analyze trait. Un solo trait, un solo metodo; el impl
// concreto lo cubre B2.W2+. No es un service locator: el caller
// inyecta el `&dyn Analyze` que quiera, el contrato solo pinea la
// superficie.
pub mod analysis_basis;
// CU-1.2 — consumer analysis facade: CapabilityRequest → CapabilityPlan
// (resolución pura) + ejecución delegada al puerto `Analyze`. Un único
// punto de entrada para CLI/MCP/SDK-consumidor; sin segundo ADT de
// resultado (reusa `AnalysisOutcome` upstream).
pub mod consumer_analysis;
// M7.4 Behavior Runtime adapters — Clock port + SystemClock (application, not domain).
pub mod commands;
pub mod context_pack;
pub mod dto;
pub mod error;
#[cfg(feature = "evidence-cli-ladybug")]
pub mod evidence_backend;
#[cfg(feature = "evidence-cli-ladybug")]
pub mod evidence_rows;
// Opt-in measurement counters for the FSQ-09 essay; inert unless the
// process environment asks for them (COGNICODE_MEASURE_LOG).
pub mod measure;
// e69 WU3 — PolicyGate (application-layer; the only authority that
// turns an EvidenceBundle into a structured decision).
#[cfg(feature = "evidence-kernel")]
pub mod fact_bridge;
pub mod findings;
// TASK-79 AC2 — where the product keeps what it derives from a
// repository: the user's cache, keyed by the workspace, and never
// inside the tree that was analysed.
pub mod graph_cache;
// What was measured about a graph, tied to the revision it was measured for.
pub mod graph_measure;
// TASK-79 AC1 — the durable snapshot and the one decision that says
// whether it is served or calculated again. It lives in the application
// layer so that the MCP and the CLI share it.
pub mod graph_snapshot;
// The same derived work addressed by revision, so a divergent
// commit reopens as what it was and two branches share extraction by
// content. Lives beside the latest-tree snapshot because the two are
// the same question — what did we already derive — asked over a
// different key.
pub mod pull_request_review;
#[cfg(any(test, feature = "test-support"))]
pub mod pull_request_review_contract;
pub mod revision_snapshots;
// The cost of each stage of a graph answer, measured by the product: a
// baseline that cannot tell a cache hit from a cold parse cannot be
// compared with another one.
pub mod graph_timings;
// TASK-92 (slice 1) — the port that lets something that is watching the
// tree say that a manifest still describes it, so the product does not
// have to read the content of every file to find out.
pub mod freshness;
pub mod ports;
// M7 — recording causal slices into the Intelligence Event Log (application
// helper; the log itself is pure domain).
pub mod ingest;
pub mod intelligence_log;
pub mod investigation_service;
// e71 WU1 — SoftwareWorld foundation (M9). Lineage + isolation metadata,
// not a second truth store. Reuses canonical SnapshotId; never mirrors
// Facts. WU2 will add fork(); WU3 will compose with e68 SemanticFactDelta.
pub mod program_analysis;
pub mod sandbox_failure;
pub mod sandbox_resource_usage;
pub mod services;
pub mod single_flight;
// What an incremental reindex costs, and what kind of rebuild it was.
// The vocabulary lives here because the words are the product's, not the
// MCP's: the CLI, the MCP and the SDK publish the same facts about the
// same work.
pub mod reparse_cost;
pub mod workspace_session;
// Fronteras de caracter en texto UTF-8: la unica via por la que el producto
// recorta texto sin partir un caracter multibyte.
pub mod text_boundary;
// The VEX proposal: the resolved inventory, the advisories of a pinned feed
// and the call graph of the tree, put together into one candidate per
// package and advisory. It reads no lockfile of its own and decides
// nothing.
pub mod vex;
// The effective budget of a graph build —entries, bytes, files,
// scheduled batches, candidates, time— carried to the producer with
// the caller's cancellation, and the diagnostic a cut leaves behind.
/// AFV-03: modular refinement verification — proved callee
/// summaries in, caller obligations out, over the same typed
/// `ContractDeclaration` the scalar use case consumes.
pub mod modular_verification;
/// AFV-01: the scalar contract verification use case — one symbol,
/// one contract, one report. Ports in `domain::verification`,
/// adapters in `infrastructure::verification`.
pub mod verification;
pub mod work_budget;

// Re-export error types for convenience
pub use error::{AppError, AppResult};
pub use workspace_session::{WorkspaceError, WorkspaceResult, WorkspaceSession};
