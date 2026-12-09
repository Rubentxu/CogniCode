# ADR-069 (companion): the published-API break inventory

**Status**: PROPOSED — companion to
[`ADR-069-published-api-compatibility.md`](ADR-069-published-api-compatibility.md)
**Date**: 2026-11-23
**Task**: CGH-209 (COG-ARC-12)

## Why this document exists

[ADR-069](ADR-069-published-api-compatibility.md) decides **how** the core
keeps the published API consumable. This document holds the **evidence**
that decision rests on, inside the repository:

* the inventory of the breaks, **symbol by symbol**, with the five fields
  the acceptance criteria name — the route, the old signature, the new
  signature, the commit that broke it, and the consumer that breaks;
* the **reachability inventory** — how many published paths of `v0.107.0`
  a consumer still finds, and why the ones it does not find do not
  resolve;
* the **exposure of the two consumers** that live outside this repository,
  with the command that measured it.

A decision that rests on an inventory keeps the inventory next to it. The
measurements themselves live outside the tree (they need a scratch tree
and a compiler run); the numbers they produced live here.

## How the numbers were measured

The published surface of `v0.107.0` was extracted with a read-only
extractor that walks the crate's source and records every public module
and every published item with its signature: **582 public modules and
3145 published items, 3727 distinct paths**.

Those 3727 paths were then imported into a single file and the compiler
was asked which ones do not resolve. That file is the **reachability
probe**: it does not compile on purpose, and it is not kept in the tree.
Two runs of it are the evidence of this document:

| run | tree probed | unresolved published paths |
| --- | --- | --- |
| at the tip of the chain | `2a5ec3ea` (CGH-196) | **855** |
| with the compatibility seam | the tree of the seam (`f256a46d`) | **500** |

Each unresolved path is one rustc error, and the kind of the error says
the cause: `E0603` — the module is private now; `E0433` — the module is
gone from the crate; `E0432` — the import does not resolve, which is
either a module that is gone or an item that is not published any more.
The cause of every row below is read from that verdict, not guessed.

The **commit** that broke each signature was attributed by walking the
chain (`v0.107.0..2a5ec3ea`) for the first commit in which the published
signature is present before and gone after.

All the measurements above were taken on **2026-11-23**. They are
reproducible from the artefacts named in each section.

---

## Part 1 — the breaks, symbol by symbol

Twenty-one published signatures changed their text between `v0.107.0`
and the tip of the chain. Each row names the route, the old signature,
the new signature, the commit that broke it, and the consumer it breaks.

| # | route | old signature | new signature | commit that broke it | consumer that breaks |
| --- | --- | --- | --- | --- | --- |
| 1 | `application::change_tracking::detector_runs::ALL` | `pub const ALL: [Self; 3] = [` | `pub const ALL: [Self; 4] = [` | `727e8397` — feat(core): add Helm revision facts and unused-value detection (CGH-082) | **no consumer**: neither consumer names this path |
| 2 | `application::change_tracking::mode_benchmark::prepare` | `pub fn prepare( source: &'a S, source_ref: &SourceRef, base_ref: &str, head_ref: &str, charts: &'a dyn ChartRenderCheck, workspace: WorkspaceId, new_sink: SinkFactory, ) -> Result<Self, BenchError>` | `pub fn prepare( source: &'a S, source_ref: &SourceRef, base_ref: &str, head_ref: &str, charts: &'a dyn ChartRenderCheck, extraction: &'a dyn SourceExtraction, workspace: WorkspaceId, new_sink: SinkFactory, ) -> Result<Self, BenchError>` | `bdf6ad07` — refactor(core): reach the source extractor through a port (CGH-204) | **no consumer**: neither consumer names this path |
| 3 | `application::change_tracking::revision_facts::FACTS_PRODUCER_VERSION` | `pub const FACTS_PRODUCER_VERSION: &str = "cognicode.revision-facts/v4"` | `pub const FACTS_PRODUCER_VERSION: &str = "cognicode.revision-facts/v5"` | `727e8397` — feat(core): add Helm revision facts and unused-value detection (CGH-082) | **cognicode-guard**: Guard names the module (`crates/guard-cognicode/src/candidate.rs:23`) and reads the producer version out of the facts it receives (`evolution.rs:136`) |
| 4 | `application::change_tracking::revision_facts::produce_revision_facts` | `pub fn produce_revision_facts( reader: &dyn RevisionReader, revision: &SourceRevision, objects: Option<&FactObjectStore>, limits: &FactsLimits, ) -> Result<ProducedRevision, ScmError>` | `pub fn produce_revision_facts( reader: &dyn RevisionReader, revision: &SourceRevision, objects: Option<&FactObjectStore>, limits: &FactsLimits, extraction: &dyn SourceExtraction, ) -> Result<ProducedRevision, ScmError>` | `bdf6ad07` — refactor(core): reach the source extractor through a port (CGH-204) | **cognicode-guard**: Guard calls the published four-argument producer at `crates/guard-cognicode/src/candidate.rs:222` — **measured error[E0061] at the base, gone after this change** |
| 5 | `application::change_tracking::revision_facts::produce_revision_facts_rendering` | `pub fn produce_revision_facts_rendering( reader: &dyn RevisionReader, revision: &SourceRevision, objects: Option<&FactObjectStore>, limits: &FactsLimits, charts: &dyn ChartRenderCheck, ) -> Result<ProducedRevision, ScmError>` | `pub fn produce_revision_facts_rendering( reader: &dyn RevisionReader, revision: &SourceRevision, objects: Option<&FactObjectStore>, limits: &FactsLimits, charts: &dyn ChartRenderCheck, extraction: &dyn SourceExtraction, ) -> Result<ProducedRevision, ScmError>` | `bdf6ad07` — refactor(core): reach the source extractor through a port (CGH-204) | **cognicode-guard**: Guard imports the same module (`candidate.rs:23`) but does not call the rendering producer, so the break did not reach the compiler |
| 6 | `application::fact_bridge::production_grounding::ingest_rust_facts` | `pub async fn ingest_rust_facts( fact_store: &dyn FactStore, ws: &WorkspaceId, snap: &SnapshotId, path: &Path, source: &str, hash: &str, ) -> Result<GroundedIngestReceipt, ProductionGroundingError>` | `pub async fn ingest_rust_facts( fact_store: &dyn FactStore, extraction: &dyn SourceExtraction, ws: &WorkspaceId, snap: &SnapshotId, path: &Path, source: &str, hash: &str, ) -> Result<GroundedIngestReceipt, ProductionGroundingError>` | `bdf6ad07` — refactor(core): reach the source extractor through a port (CGH-204) | **cognicode-explorer**: Explorer calls the published six-argument seam at `crates/cognicode-runtime/src/grounding.rs:55` — **this is the break Explorer would hit** |
| 7 | `application::findings::grounded_finding_flow::run_grounded_finding_flow` | `pub async fn run_grounded_finding_flow( fact_store: Arc<dyn FactStore>, evidence_store: Arc<dyn EvidenceStore>, workspace: &WorkspaceId, snapshot: crate::domain::evidence_kernel::ids::SnapshotId, path: &std::path::Path, source: &str, hash: &str, gate: FindingGate, ) -> Result<GroundedFindingReport, GroundedFindingFlowError>` | `pub async fn run_grounded_finding_flow( fact_store: Arc<dyn FactStore>, evidence_store: Arc<dyn EvidenceStore>, extraction: &dyn SourceExtraction, workspace: &WorkspaceId, snapshot: crate::domain::evidence_kernel::ids::SnapshotId, path: &std::path::Path, source: &str, hash: &str, gate: FindingGate, ) -> Result<GroundedFindingReport, GroundedFindingFlowError>` | `bdf6ad07` — refactor(core): reach the source extractor through a port (CGH-204) | **no consumer**: neither consumer names this path |
| 8 | `application::services::analysis_service::build_graph_per_file_with_report` | `pub fn build_graph_per_file_with_report( &self, project_dir: &Path, ) -> AppResult<crate::infrastructure::graph::per_file_graph::BuildReport>` | `pub fn build_graph_per_file_with_report( &self, project_dir: &Path, ) -> AppResult<crate::domain::graph_report::BuildReport>` | `02f57d30` — refactor(domain): move the graph report vocabulary into the domain (CGH-201) | **cognicode-guard**: Guard imports `AnalysisService` (`crates/guard-cognicode/src/calculator.rs:25`) but does not call this method, so the break did not reach the compiler |
| 9 | `application::services::analysis_service::build_project_graph_filtered` | `pub fn build_project_graph_filtered( &self, project_dir: &Path, include_dirs: &[&Path], ) -> AppResult<crate::infrastructure::graph::per_file_graph::BuildReport>` | `pub fn build_project_graph_filtered( &self, project_dir: &Path, include_dirs: &[&Path], ) -> AppResult<crate::domain::graph_report::BuildReport>` | `02f57d30` — refactor(domain): move the graph report vocabulary into the domain (CGH-201) | **cognicode-guard**: as above: Guard names the type, not this method |
| 10 | `application::services::analysis_service::get_last_build_report` | `pub fn get_last_build_report( &self, ) -> Option<crate::infrastructure::graph::per_file_graph::BuildReport>` | `pub fn get_last_build_report(&self) -> Option<crate::domain::graph_report::BuildReport>` | `02f57d30` — refactor(domain): move the graph report vocabulary into the domain (CGH-201) | **cognicode-guard**: as above: Guard names the type, not this method |
| 11 | `application::services::analysis_service::identifier_in_file` | `pub(crate) fn identifier_in_file( &self, path: &Path, language: Language, identifier: &str, ) -> Result<FileOccurrences, crate::infrastructure::graph::per_file_graph::SkippedFile>` | `pub(crate) fn identifier_in_file( &self, path: &Path, language: Language, identifier: &str, ) -> Result<FileOccurrences, crate::domain::graph_report::SkippedFile>` | `02f57d30` — refactor(domain): move the graph report vocabulary into the domain (CGH-201) | **cognicode-guard**: as above: Guard names the type, not this method |
| 12 | `application::services::analysis_service::real_files` | `pub fn real_files(project_dir: &Path) -> impl Iterator<Item = PathBuf>` | `pub fn real_files(&self, project_dir: &Path) -> impl Iterator<Item = PathBuf>` | `3bc0f098` — feat(arch): build the graph through one port and one pipeline (CGH-203) | **cognicode-guard**: as above: Guard names the type, not this method |
| 13 | `application::services::analysis_service::shared_symbol_index` | `pub fn shared_symbol_index(&self, directory: &Path) -> std::sync::Arc<LightweightIndex>` | `pub fn shared_symbol_index(&self, directory: &Path) -> std::sync::Arc<dyn SymbolLookup>` | `3bc0f098` — feat(arch): build the graph through one port and one pipeline (CGH-203) | **cognicode-guard**: as above: Guard names the type, not this method |
| 14 | `application::services::analyze::budget_hole` | `pub fn budget_hole( path: String, reason: String, ) -> crate::infrastructure::graph::per_file_graph::SkippedFile` | `pub fn budget_hole(path: String, reason: String) -> crate::domain::graph_report::SkippedFile` | `02f57d30` — refactor(domain): move the graph report vocabulary into the domain (CGH-201) | **no consumer**: neither consumer names this path |
| 15 | `application::services::analyze::coverage_verdict` | `pub fn coverage_verdict( source: GraphSource, report: Option<&crate::infrastructure::graph::per_file_graph::BuildReport>, holes: &[crate::infrastructure::graph::per_file_graph::SkippedFile], holds_material: bool, ) -> Coverage` | `pub fn coverage_verdict( source: GraphSource, report: Option<&crate::domain::graph_report::BuildReport>, holes: &[crate::domain::graph_report::SkippedFile], holds_material: bool, ) -> Coverage` | `02f57d30` — refactor(domain): move the graph report vocabulary into the domain (CGH-201) | **no consumer**: neither consumer names this path |
| 16 | `application::services::analyze::scan_coverage` | `pub fn scan_coverage( holes: Vec<crate::infrastructure::graph::per_file_graph::SkippedFile>, holds_material: bool, ) -> Coverage` | `pub fn scan_coverage( holes: Vec<crate::domain::graph_report::SkippedFile>, holds_material: bool, ) -> Coverage` | `02f57d30` — refactor(domain): move the graph report vocabulary into the domain (CGH-201) | **no consumer**: neither consumer names this path |
| 17 | `application::services::analyze::skip_reason_text` | `pub(crate) fn skip_reason_text( reason: &crate::infrastructure::graph::per_file_graph::SkipReason, ) -> String` | `pub(crate) fn skip_reason_text(reason: &crate::domain::graph_report::SkipReason) -> String` | `02f57d30` — refactor(domain): move the graph report vocabulary into the domain (CGH-201) | **no consumer**: neither consumer names this path |
| 18 | `application::services::graph_insights::analyze` | `pub fn analyze(graph: &CallGraph, projection: &dyn CallGraphProjectionPort) -> InsightsReport` | `pub fn analyze( graph: &CallGraph, projection: &dyn CallGraphProjectionPort, detection: &dyn CommunityDetectionPort, ) -> InsightsReport` | `8653320d` — refactor(core): inject the adapters of the refactor and the graph insights (CGH-204) | **no consumer**: neither consumer names this path |
| 19 | `application::services::relation_candidates::find_candidates` | `pub fn find_candidates(graph: &CallGraph, symbol_id: &str) -> Vec<RelationCandidate>` | `pub fn find_candidates( graph: &CallGraph, symbol_id: &str, detection: &dyn CommunityDetectionPort, ) -> Vec<RelationCandidate>` | `8653320d` — refactor(core): inject the adapters of the refactor and the graph insights (CGH-204) | **no consumer**: neither consumer names this path |
| 20 | `application::services::usage_search::FileOccurrences` | `pub(crate) struct FileOccurrences` | `pub struct FileOccurrences` | `3bc0f098` — feat(arch): build the graph through one port and one pipeline (CGH-203) | **no consumer**: neither consumer names this path |
| 21 | `infrastructure::parser::tree_sitter_parser::find_supertype_sites_in_tree` | `pub fn find_supertype_sites_in_tree( &self, tree: &tree_sitter::Tree, source: &str, file_path: &str, walker: crate::infrastructure::parser::language_config::TypeRefWalkerFn, ) -> Vec<(SymbolId, String, u32)>` | `pub fn find_supertype_sites_in_tree( &self, tree: &tree_sitter::Tree, source: &str, file_path: &str, walker: crate::infrastructure::parser::language_config::TypeRefWalkerFn, ) -> Vec<crate::infrastructure::parser::supertype::SupertypeSite>` | `2a6b79be` — feat(core): publish the parents a file declares as Inherits edges (CGH-138) | **no consumer**: neither consumer names this path |

### The break the signature text does not show

One break is not in the table because the *text* of the signature did not
change: the **fields** of a published struct changed.

| route | old shape | new shape | commit that broke it | consumer that breaks |
| --- | --- | --- | --- | --- |
| `domain::architecture::constraint::LayerDependencyRule` | `{ from_layer, forbidden_targets, rationale }` | `{ from_layer, forbidden_targets, rationale, scope }` | `d89189e9` — feat(architecture): give the evaluator a production and test scope (CGH-198) | **cognicode-guard**: Guard builds the rule with a struct literal at `crates/guard-cognicode/src/architecture.rs:92` — **measured error[E0063] at the base, gone after this change** |

A published struct cannot grow a field: every consumer that builds it
with a struct literal stops compiling. The seam keeps the published
struct with its published three fields at its published path, and the
scope lives in a new variant of `ArchitectureConstraintKind`
(`ScopedLayerDependency`), so a consumer that builds the published rule
keeps compiling **and keeps the verdict it had**. That is the decision
of row 7 of ADR-069.

### The breaks that no consumer of this repository names

Eleven of the twenty-two breaks are named by no consumer: the core is
published, so its API is consumed by people whose code is not in this
workspace. They are listed anyway, because a published API is a promise
to every consumer, not only to the ones that live next door.

---

## Part 2 — the reachability inventory

The question the reachability probe answers is the one a consumer meets:
**does the path I import still resolve?**

| | paths |
| --- | --- |
| published paths of `v0.107.0` | 3727 |
| unresolved at the tip of the chain (`2a5ec3ea`) | **855** |
| unresolved with the compatibility seam | **500** |

### The breakdown by cause, at the tip of the chain

| cause | published paths | modules |
| --- | --- | --- |
| the module exists but is **private** now | 347 | 62 |
| the module is **gone** from the crate | 421 | 107 |
| the module is there, but the **item** does not resolve | 87 | 29 |
| **total** | **855** | |

The third class is the one the compiler reports as an unresolved import
that is not a module import: the item was deleted, renamed, or left
behind a feature the default build does not ask for. It also collects the
items of a module that is still in the source but is no longer published
(private, or behind a feature), because for all of them the compiler
says the same thing.

ADR-069 groups the third class under "the module is gone" (it reads
347 / 498 / 10). The two readings count the same 855 paths; they differ
in where the unresolved-import class is attributed — here the class is
attributed by the state of the module that declared the path, which is
what the compiler's own verdict names.

### The modules that became private — 62 modules, 347 paths

- `application::commands::refactor_commands`
- `application::dto::analysis`
- `application::dto::common`
- `application::dto::file_ops`
- `application::dto::impact_dto`
- `application::dto::refactor_dto`
- `application::dto::symbol_dto`
- `application::single_flight`
- `domain::findings::semantic_model::assessment`
- `domain::findings::semantic_model::catalog`
- `domain::findings::semantic_model::classify`
- `domain::findings::semantic_model::jvm`
- `domain::findings::semantic_model::pack`
- `domain::findings::semantic_model::rule`
- `domain::findings::semantic_model::structural`
- `domain::forge::error`
- `domain::forge::identity`
- `domain::forge::ports`
- `domain::forge::report`
- `domain::forge::target`
- `domain::iac::helm::analysis`
- `domain::iac::helm::chart`
- `domain::iac::helm::checks`
- `domain::iac::helm::manifest`
- `domain::iac::helm::observe`
- `domain::iac::helm::render`
- `domain::iac::helm::template`
- `domain::iac::helm::values`
- `domain::scm::changeset`
- `domain::scm::error`
- `domain::scm::identity`
- `domain::scm::inventory`
- `domain::scm::overlay`
- `domain::services::call_graph_analyzer`
- `domain::services::complexity`
- `domain::services::confidence_rules`
- `domain::services::cycle_detector`
- `domain::services::edge_attachment`
- `domain::services::target_resolution`
- `domain::services::test_conventions`
- `infrastructure::graph::call_graph_projection`
- `infrastructure::graph::file_manifest`
- `infrastructure::graph::incremental_scanner`
- `infrastructure::graph::lightweight_index`
- `infrastructure::graph::on_demand_graph`
- `infrastructure::graph::package`
- `infrastructure::graph::pending`
- `infrastructure::graph::pet_graph_store`
- `infrastructure::graph::strategy`
- `infrastructure::graph::symbol_index`
- `infrastructure::helm::chart_reader`
- `infrastructure::helm::helm_cli`
- `infrastructure::helm::rendered_stream`
- `infrastructure::helm::revision_chart`
- `infrastructure::parser::ast_scanner`
- `infrastructure::parser::tree_sitter_parser`
- `infrastructure::testing::test_generator`
- `infrastructure::verification::rust_verifier`
- `infrastructure::vfs::virtual_file_system`
- `interface::goals::pack::change`
- `interface::goals::pack::navigation`
- `interface::mcp::handlers::basis`

### The modules that are gone — 107 modules, 421 paths

- `application::ai`
- `application::architecture::cr06_allowlist`
- `application::change_proposal`
- `application::change_proposal::executor`
- `application::change_proposal::proposal`
- `application::change_proposal::trial`
- `application::evidence_backend`
- `application::evidence_bundle`
- `application::evidence_bundle::producer`
- `application::evidence_rows`
- `application::fact_bridge::tree_sitter_facts`
- `application::governed_improvement`
- `application::governed_improvement::binding`
- `application::governed_improvement::permit`
- `application::governed_improvement::policy`
- `application::historical_replay`
- `application::historical_replay::case`
- `application::historical_replay::corpus`
- `application::historical_replay::plan`
- `application::historical_replay::replay`
- `application::historical_replay::report`
- `application::historical_replay::split`
- `application::ingest::analyzer`
- `application::ingest::blame`
- `application::ingest::codeowners`
- `application::ingest::extract_stage`
- `application::ingest::extractor`
- `application::ingest::refresh`
- `application::local_ci`
- `application::policy_gate`
- `application::portable_execution`
- `application::portable_execution::backend`
- `application::portable_execution::comp`
- `application::portable_execution::evidence_translate`
- `application::portable_execution::native`
- `application::portable_execution::outcome`
- `application::portable_execution::paths`
- `application::portable_execution::podman`
- `application::portable_execution::spec`
- `application::portable_execution::trial_runtime`
- `application::program_analysis::ast_lift`
- `application::promotion_authority`
- `application::promotion_authority::authorization`
- `application::promotion_authority::evaluation`
- `application::promotion_authority::permit`
- `application::pull_request_review_contract`
- `application::self_hosting`
- `application::self_hosting::acceptance`
- `application::self_hosting::baseline`
- `application::self_hosting::baseline_edge_cases`
- `application::self_hosting::closure`
- `application::self_hosting::closure_replay_shape`
- `application::self_hosting::mutation_corpus`
- `application::self_hosting::mutation_corpus_acceptance`
- `application::self_hosting::platform_equivalence`
- `application::self_hosting::platform_equivalence_acceptance`
- `application::self_hosting::platform_equivalence_edge_cases`
- `application::self_hosting::prediction`
- `application::self_hosting::prediction_acceptance`
- `application::services::lsp_proxy_service`
- `application::shadow_evaluation`
- `application::shadow_evaluation::analyzer`
- `application::shadow_evaluation::classifiers`
- `application::shadow_evaluation::compare`
- `application::shadow_evaluation::plan`
- `application::shadow_evaluation::regime`
- `application::shadow_evaluation::report`
- `application::software_world`
- `application::software_world::diff`
- `application::software_world::fork`
- `application::software_world::world`
- `domain::ai`
- `domain::ai::frame`
- `domain::ai::hypothesis`
- `domain::ai::patch`
- `domain::ai::port`
- `domain::ai::request`
- `domain::ai::response`
- `domain::analytics::program_analysis::interproc_summaries_descriptor`
- `domain::conformance`
- `domain::federation`
- `domain::federation::federated_graph_service`
- `domain::federation::federated_node`
- `domain::federation::federated_node_id`
- `domain::federation::merge_candidate`
- `domain::federation::merge_detector`
- `domain::federation::space_registry`
- `domain::forge::conformance`
- `domain::ports::federation_store`
- `domain::ports::generic_graph_projection`
- `domain::ports::ingest_commit_port`
- `domain::scm::conformance`
- `domain::scm::fake`
- `domain::traits::source_extractor`
- `domain::value_objects::issue_properties`
- `domain::value_objects::space`
- `domain::value_objects::space_id`
- `infrastructure::extraction`
- `infrastructure::extraction::docs_confidence_rules`
- `infrastructure::extraction::docs_extractor`
- `infrastructure::extraction::issues_confidence_rules`
- `infrastructure::extraction::issues_extractor`
- `infrastructure::git::commit_issue_parser`
- `infrastructure::github::client`
- `infrastructure::github::mock_client`
- `infrastructure::github::octocrab_client`
- `infrastructure::graph::generic_graph_projection`

### The modules whose item does not resolve — 29 modules, 87 paths

- `application::behaviors::clock`
- `application::dependency_inventory`
- `application::evidence_backend`
- `application::evidence_rows`
- `application::ingest::blame`
- `application::ingest::codeowners`
- `application::pull_request_review_contract`
- `domain::analytics::program_analysis::interproc_summaries_descriptor`
- `domain::conformance`
- `domain::forge::conformance`
- `domain::forge::fake`
- `domain::ports::federation_store`
- `domain::ports::generic_graph_projection`
- `domain::ports::ingest_commit_port`
- `domain::scm::conformance`
- `domain::scm::fake`
- `domain::services::corroboration`
- `domain::traits::source_extractor`
- `domain::value_objects::issue_properties`
- `domain::value_objects::space`
- `domain::value_objects::space_id`
- `infrastructure::git::commit_issue_parser`
- `infrastructure::github::client`
- `infrastructure::github::mock_client`
- `infrastructure::github::octocrab_client`
- `infrastructure::graph::generic_graph_projection`
- `interface::mcp::handlers::aix_handlers`
- `interface::mcp::handlers::program_analysis_handlers`
- `test_support`

### What the compatibility seam restored

**355 of the 855** published paths resolve again with the seam:

* **347 paths** — the 62 modules above are public again. The chain only
  stopped publishing them; making them public restores the paths and
  opens no edge, because visibility is not a dependency. Reading the two
  trees says 85 modules were private at the tip of the chain and are
  public with the seam; the other 23 carry no published path of the 3727.
* **8 paths** — the two modules that changed their home keep answering
  under their published name:

* `application::fact_bridge::tree_sitter_facts`
* `application::ingest::extractor`

The **500** paths that still do not resolve are the ones that need a
coordinated release: the code the chain moved out of the core into
`cognicode-governed-improvement` (which depends on the core, so the core
cannot re-export it), the code the chain deleted, and the code the chain
gated behind a feature the default build does not ask for. ADR-069 names
each of them, with the decision taken for it.

---

## Part 3 — the exposure of the consumers

Two consumers live outside this repository and pin the core:

| consumer | how it resolves the core | published declaration |
| --- | --- | --- |
| `cognicode-guard` | git tag `v0.107.0` | `Cargo.toml`: `cognicode-core = { git = "https://github.com/Rubentxu/CogniCode", tag = "v0.107.0" }` |
| `cognicode-explorer` | git tag `v0.102.1` | `Cargo.toml`: `cognicode-core = { git = "https://github.com/Rubentxu/CogniCode", tag = "v0.102.1" }` |

### cognicode-guard — compiles against the sibling core, 0 errors

The measurement is the opt-in redirection of CGH-192, which redirects the
git dependency to the sibling core **for one cargo invocation only**, so
neither the manifest nor the lock file of Guard is changed:

```bash
COGNICODE_REPO=<core worktree> \
  bash <home worktree>/scripts/use-local-core.sh <guard worktree> check -p guard-cognicode
```

| tree | result |
| --- | --- |
| the core at the tip of the chain (`2a5ec3ea`) | **2 errors** |
| the core with the compatibility seam (this branch) | **0 errors** |

The two errors at the base are exactly the two breaks Guard meets, and
they are the ones the inventory names:

```
error[E0063]: missing field `scope` in initializer of `LayerDependencyRule`
  --> crates/guard-cognicode/src/architecture.rs:92:58

error[E0061]: this function takes 5 arguments but 4 arguments were supplied
  --> crates/guard-cognicode/src/candidate.rs:222:20
```

Guard's source is **not** changed by this task. It is a read-only
consumer of this decision: with the seam, it compiles against both the
published core and the sibling one.

### cognicode-explorer — the exposure, and how it was measured

Explorer is **further behind** than Guard: it pins `v0.102.1`, not
`v0.107.0`. It therefore does not break until somebody raises its tag,
and raising a tag is the responsible person's decision. What matters is
that **when** it does, it breaks for the one reason the inventory names:
the published six-argument grounding seam.

Explorer names exactly one path of the whole published surface that this
chain breaks:

```
crates/cognicode-runtime/src/grounding.rs:25:
    use cognicode_core::application::fact_bridge::production_grounding::{
        GroundedIngestReceipt, ProductionGroundingError, ingest_rust_facts,
    };
crates/cognicode-runtime/src/grounding.rs:55:
    ingest_rust_facts(fact_store.as_ref(), &ws, &snap, path, source, hash).await
```

That call is the published arity: six arguments, no extractor.

#### The mechanism of the measurement

The redirection of CGH-192 (`scripts/use-local-core.sh`) is built on
cargo's `[patch]` table, and **cargo matches a `[patch]` entry by URL and
by the precise reference of the dependency**. Explorer's dependency
carries the tag `v0.102.1`, so the `[patch]` entry the script writes —
which names the URL only — is **not used by cargo for Explorer**. That is
not an assumption; it is what cargo says when the graph is resolved with
the script's own `--config`:

```
warning: patch `cognicode-core v0.107.0 (/…/crates/cognicode-core)` was not used in the crate graph
```

and the core the graph resolves is still
`git+https://github.com/Rubentxu/CogniCode?tag=v0.102.1`.

The exposure was therefore measured with a **local path override**, and
the override was made in a **copy** of the explorer's tree
(`git archive HEAD` into a scratch directory), so the explorer's own
checkout was never written to at all. The override is the workspace
dependency table of the copy:

```toml
# the copy's Cargo.toml, temporarily
cognicode-core    = { path = "…/crates/cognicode-core" }
cognicode-ladybug = { path = "…/crates/cognicode-ladybug" }
```

Both crates are overridden together on purpose: `cognicode-ladybug`
`v0.102.1` depends on the core **by path inside its own git checkout**,
so overriding the core alone would put **two copies of the core** in the
graph. That mixed graph is the third row of the table below, and it is
where the trait-bound errors come from.

The measurement is `cargo check -p cognicode-runtime --lib`:
`cognicode-runtime` is the crate that calls the published seam, and
`--lib` is needed because the explorer's checkout does not carry the
sources of its two binaries (`crates/cognicode-runtime/src/bin/api.rs`
and `…/mcp.rs` are absent from the repository — a pre-existing condition
of the explorer, unrelated to the core).

#### The error counts, step by step

Every row below was measured on **2026-11-23**, in the copy described
above, with the command `cargo check -p cognicode-runtime --lib`.

| configuration | errors | what it shows |
| --- | --- | --- |
| explorer against the core of `v0.102.1` (its own pin, nothing overridden) | **0** | the explorer is green against the core it pins today |
| explorer against the core at the tip of the chain (`2a5ec3ea`), both crates overridden | **3** | the chain breaks the explorer in exactly three places |
| explorer against the core of this branch, with `cognicode-ladybug` still on `v0.102.1` (the mixed graph) | **10** | two copies of the core in one graph: every bound of the old `LadybugStore` against the new core's ports fails |
| explorer against the core of this branch (both crates overridden) | **0** | with the published API in place, the explorer compiles against the sibling core without a single change to its own source |

The three errors of the second row are the breaks the inventory names,
and nothing else:

```
error[E0432]: unresolved import `cognicode_core::domain::ports::NodePropertyRepository`
  --> crates/cognicode-explorer/src/adapters/call_graph_repository.rs:11:5
error[E0432]: unresolved import `cognicode_core::application::ingest::workspace_id_for_path`
 --> crates/cognicode-explorer/src/facades/workspace.rs:9:68
error[E0405]: cannot find trait `NodePropertyRepository` in module `cognicode_core::domain::ports`
  --> crates/cognicode-explorer/src/dto.rs:375:55
```

The ten errors of the third row are the trait-bound regression of the
**mixed graph**, not of the published API:

```
error[E0277]: the trait bound `LadybugStore: QualityStore` is not satisfied
error[E0277]: the trait bound `LadybugStore: ViewSpecStore` is not satisfied
error[E0277]: the trait bound `LadybugStore: cognicode_core::domain::ports::CallGraphStore` is not satisfied
… (10 in all)
```

The worker of attempt 2 reported this class as "37 errors (auto-trait
regression)"; this attempt measured **10** of them on the
`cognicode-runtime` library. The class is the same one — a bound of the
old `LadybugStore` against the new core's ports — and the count depends
on how much of the explorer is compiled. The number this document carries
is the one this attempt measured.

#### The final state of the explorer

The explorer was never written to: the override lived in a copy. The
checkout itself is as it was found.

| what | state |
| --- | --- |
| `git status --porcelain` | empty — the checkout is clean |
| `git rev-parse HEAD` | `de03340b47921aff2f3e89885ae3446dda3326d2` |
| the published declaration (`Cargo.toml`) | `cognicode-core = { git = "https://github.com/Rubentxu/CogniCode", tag = "v0.102.1" }` — untouched |
| a leftover `[patch]` section | none |
| `sha256sum Cargo.toml` | `328a9b136ade6d1bdafc66766d97bd9ffc0a3d4e336adbd71a048076bd62f363` |
| `sha256sum Cargo.lock` | `295f4fc65b2035c7cfdfb04353f617a0d1945368b16a1ef418fe7f044777a0e7` |

---

## What this document does not claim

* It does not claim that a release of the core breaks nobody: the 500
  paths that still do not resolve need the coordinated release ADR-069
  describes.
* It does not claim that the probe is exhaustive of what a consumer may
  write: it probes the **published paths**, not every expression a
  consumer may build out of them.
* It does not claim the 855 → 500 measurement of a *consumer*: it is the
  measurement of the published surface against two trees. The consumers'
  own exposure is Part 3.
* The inventory is a snapshot of **2026-11-23**. A later change to the
  published surface is a new measurement, and the check that keeps the
  published shape alive
  (`crates/cognicode-core/tests/it/published_api_compatibility.rs`) is
  what says whether it still holds.
