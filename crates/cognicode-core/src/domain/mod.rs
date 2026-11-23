//! Domain layer for CogniCode
//!
//! This module contains pure Rust domain logic with no external dependencies
//! for parsing or runtime. It defines the core entities, value objects,
//! aggregates, services, and traits that represent the business logic.

pub mod aggregates;
pub mod analytics;
pub mod error;
pub mod events;
pub mod example_block;
// M7.5 Read-Sets (e66) — execution read-dependency recorder and
// invalidation query. Pure domain (no I/O), ungated: the recorder
// admits fact IDs by reference and the query is a set-membership
// check. Mirrors the budgets (e65) precedent for additive
// incremental scope that does not touch the canonical store.
pub mod readset;
// LSI Findings & Detector IR (M6) — declarative, validated detector
// definitions. Additive pure domain (no I/O), mirroring the M5
// `analytics::program_analysis` precedent; ungated.
pub mod behaviors;
// M7.4 Behavior Budgets (e65) — budget vocabulary, authorizer, and state.
// Pure domain (no I/O, no clocks). Ungated: budgets are declarative ceilings
// and the refusal path never reaches the canonical store.
pub mod budgets;
/// Shared vocabulary of the port conformance suites.
#[cfg(any(test, feature = "test-support"))]
pub mod conformance;
pub mod execution;
pub mod findings;
// Infrastructure-as-code models (Terraform IR). Pure domain: the readers that
// turn files into this IR are adapters under `infrastructure`.
pub mod iac;
// Native code-quality metrics: vocabulary, capability matrix and stable
// evidence. Pure domain; the syntax-tree walk is an infrastructure adapter.
pub mod metrics;
// M7 (Living Software Intelligence) — the causal Intelligence Event Log.
// Additive pure domain (no I/O), ungated: the log records *what happened*,
// never canonical truth (that is the evidence kernel's job).
pub mod intelligence_log;
// Shared namespaced-name grammar (`namespace.name`) — ungated vocabulary
// (cycle e63), re-exported by `findings::namespaced` so one validator serves
// both the M6 findings surface and the M7 event log.
pub mod naming;
// Shared trust vocabulary (`AdmissionSource`) — ungated (cycle e64).
pub mod trust;
// Executable Architecture (e77, M10 first slice) — typed architecture
// constraints and a minimal `use` parser. Pure domain (no I/O, no
// `sqlx`/`tokio`); ungated. The evaluator and admission flow live in
// `application::architecture` so the domain layer stays I/O-free.
pub mod architecture;
// AI Foundation (e79, M11 first slice) — bounded immutable input
// (`InvestigationFrame`), provider-neutral `LlmPort`, advisory
// `Hypothesis` and `Critique`. Pure domain (no I/O, no HTTP, no
// provider SDK). The application layer under `application::ai`
// provides the in-memory deterministic adapter; real provider
// adapters are future work gated by DEBT-SDDK-003.
pub mod ai;
// Kernel identifiers (EntityId / FactId / EvidenceId / SnapshotId /
// OccurrenceId / StableEntityId / ExecutionId) — ungated domain
// vocabulary (cycle e56). The gated `evidence_kernel::ids` re-exports
// these so the kernel keeps one source of truth.
pub mod kernel_ids;
// LSI evidence kernel (E36 M1) — canonical `Fact`/`Evidence`/`Provenance`
// /`Snapshot` types plus the kernel store ports. The kernel SUBMODULES stay
// hidden on default builds so the byte-level surface is unchanged
// (`multimodal` precedent). E38.1 CP-1 exception: the module tree itself
// compiles unconditionally because `symbol_fqn` centralizes the identity
// grammar shared by the always-compiled legacy path (`Symbol`) and the
// fact path — `SymbolFqn` is the ONLY type visible on default builds. The
// legacy `ports::EvidenceStore` is untouched and no cross re-exports
// exist between the two (design D2).
pub mod evidence_kernel;
// Multimodal (brain-federation) primitives — `FederatedNodeId`,
// `FederatedNode`, `SpaceRegistry`, `MergeDetector`,
// `MergeCandidate`, `FederatedGraphService`. Hidden on default
// builds so the byte-level surface is unchanged.
#[cfg(feature = "multimodal")]
pub mod federation;
/// Forge-neutral pull-request review: ports and pure core.
pub mod forge;
// Hexagonal "driven" ports for the Generic Graph Layer.
// `GraphRepository` / `GraphError` / `GraphResult` / `SearchPage`
// are available in the default build (multimodal gates WRITE only).
pub mod advisory_matching;
pub mod dependency_inventory;
// The doc comment that sits above a symbol, read from the source text
// alone. Pure domain (no I/O, no parser).
pub mod docstring;
// The vocabulary of the graph build report: what a build could not do.
// Pure domain (no I/O, no parser).
pub mod graph_report;
pub mod intent;
pub mod investigation;
pub mod investigation_candidates;
pub mod investigation_store;
pub mod plan;
pub mod ports;
pub mod registry_index;
/// The safety policy of a refactor: what a change may touch, and what
/// says a change is too big. Pure domain (no I/O).
pub mod safety;
/// SCM-neutral source identity and provider ports (CAA-02).
pub mod scm;
pub mod services;
pub mod symbol_identity;
pub mod traits;
pub mod value_objects;
/// The vocabulary of the VEX proposals: the reach of a vulnerable
/// package, the observations it rests on, and the documents it is
/// published as.
pub mod vex;

pub use aggregates::{CallGraph, Refactor, Symbol};
pub use error::DomainError;
pub use events::{GraphDiffCalculator, GraphEvent};
pub use example_block::{ExampleBlock, ExampleKind};
pub use services::{ComplexityCalculator, CycleDetector};
pub use value_objects::{DependencyType, Location, SourceRange, SymbolKind};

// Graph port re-exports — `GraphRepository`, `GraphError`,
// `GraphResult`, `SearchPage` live in `ports`. Available in
// the default build (multimodal gates WRITE extraction only).
pub use ports::{GraphError, GraphRepository, GraphResult, SearchPage};

// Multimodal federation re-exports — `FederatedNodeId`,
// `FederatedNode`, `SpaceRegistry`, `MergeDetector`,
// `MergeCandidate`, `FederatedGraphService`, `FederatedSearchPage`
// live in `federation`. Hidden on default builds so the byte-level
// surface is unchanged.
#[cfg(feature = "multimodal")]
pub use federation::{
    FederatedGraphService, FederatedNode, FederatedNodeId, FederatedNodeIdError,
    FederatedSearchPage, MERGE_THRESHOLD, MergeCandidate, MergeDetector, MergeReason,
    SpaceRegistry,
};
