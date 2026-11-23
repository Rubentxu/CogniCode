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
// M11 (AI Foundation, cycle e79) — read-only AI support.
// Provides `FakeLlmPort` (deterministic in-memory adapter),
// `SemanticMiner`, and `FindingCritic`. No canonical writes;
// no authority minting; no patch application. Authority is the
// e77 admission surface's job, not this module's.
pub mod ai;
// e68 WU2 — affected-work planner over WU1 FactDelta + e66 ReadSet.
#[cfg(feature = "evidence-kernel")]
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
// e69 WU1 — EvidenceBundle data types (application-layer; derived; not canonical).
// Gated by `evidence-kernel` because it consumes e66/e68 gated types.
#[cfg(feature = "evidence-kernel")]
pub mod evidence_bundle;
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
// e69 WU3 — PolicyGate (application-layer; the only authority that
// turns an EvidenceBundle into a structured decision). Gated by
// `evidence-kernel` because it consumes gated types from
// `evidence_bundle`.
#[cfg(feature = "evidence-kernel")]
pub mod policy_gate;
// M7 — recording causal slices into the Intelligence Event Log (application
// helper; the log itself is pure domain).
pub mod ingest;
pub mod intelligence_log;
pub mod investigation_service;
// e70 WU1+WU2 — Local CI vertical orchestration (in-memory WorkExecutor,
// planner → executor → bundle → gate → LocalVerticalReport). Gated by
// `evidence-kernel` because it consumes e68/e69 gated types.
#[cfg(feature = "evidence-kernel")]
pub mod local_ci;
// e75 WU1 — Portable execution seam (spec + outcome + backend trait).
// Container-free: no process spawning here. The trait surface added
// in this module is the only host-execution seam, kept distinct from
// WorkExecutor (see `crate::application::local_ci::WorkExecutor`).
// The composition that bridges both seams lives in
// `application::portable_execution::comp` and is total, pure, no-IO.
// Gated by `evidence-kernel` because `comp` consumes e70
// (`local_ci::WorkExecutor`, `evidence_bundle::Outcome`, …) and
// `evidence_translate` consumes `evidence_bundle::*` and
// `domain::evidence_kernel::ids::*`.
#[cfg(feature = "evidence-kernel")]
pub mod portable_execution;
// e71 WU1 — SoftwareWorld foundation (M9). Lineage + isolation metadata,
// not a second truth store. Reuses canonical SnapshotId; never mirrors
// Facts. WU2 will add fork(); WU3 will compose with e68 SemanticFactDelta.
pub mod program_analysis;
pub mod sandbox_failure;
pub mod sandbox_resource_usage;
pub mod services;
pub(crate) mod single_flight;
// What an incremental reindex costs, and what kind of rebuild it was.
// The vocabulary lives here because the words are the product's, not the
// MCP's: the CLI, the MCP and the SDK publish the same facts about the
// same work.
pub mod reparse_cost;
// e76 WU1 — self-hosting baseline. Composes canonical ingestion
// primitives; no parallel digest scheme; no I/O on the FS.
// Gated by `evidence-kernel` because it imports
// `portable_execution::content_digest` for SHA-256 hashing.
#[cfg(feature = "evidence-kernel")]
pub mod self_hosting;
// e81 — historical replay + immutable OPTIMIZE/CONFIRM dataset split (M13).
// Gated by `evidence-kernel` for the same reason as `self_hosting`: it imports
// `portable_execution::content_digest` (SHA-256) and the e76 replay foundation.
#[cfg(feature = "evidence-kernel")]
pub mod historical_replay;
// e82 — analyzer shadow evaluation + failure-regime diagnosis (M13 13.3/13.4).
// Measurement and diagnosis only; composes e81 and grants no authority.
#[cfg(feature = "evidence-kernel")]
pub mod shadow_evaluation;
// e83 — governed self-improvement path (M13 13.5/13.6). Composes e81/e82
// historical replay, e82.1/e73 promotion lineage and e80a external authority.
#[cfg(feature = "evidence-kernel")]
pub mod governed_improvement;
// e72 WU1 — ChangeProposal (M9). Intent-only, no authority. Creation !=
// authority. Author class (Human/Plugin/LlmAgent) is recorded for e73's
// adversarial gate; the proposal itself does not grant apply power.
#[cfg(feature = "evidence-kernel")]
pub mod change_proposal;
// e73 WU1 — PromotionEvaluation (M9). Three-way dry-run over
// base/candidate/current worlds. WU2 will add PromotionPermit +
// apply authority.
#[cfg(feature = "evidence-kernel")]
pub mod promotion_authority;
#[cfg(feature = "evidence-kernel")]
pub mod software_world;
pub mod workspace_session;
// Fronteras de caracter en texto UTF-8: la unica via por la que el producto
// recorta texto sin partir un caracter multibyte.
pub mod text_boundary;
// The VEX proposal: the resolved inventory, the advisories of a pinned feed
// and the call graph of the tree, put together into one candidate per
// package and advisory. It reads no lockfile of its own and decides
// nothing.
pub mod vex;

// Re-export error types for convenience
pub use error::{AppError, AppResult};
pub use workspace_session::{WorkspaceError, WorkspaceResult, WorkspaceSession};
