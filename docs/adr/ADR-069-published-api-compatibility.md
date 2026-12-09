# ADR-069: The published API of `cognicode-core` stays consumable

**Status**: PROPOSED  
**Date**: 2026-11-23  
**Deciders**: User, CogniCode architecture working group  
**Task**: CGH-209 (COG-ARC-12)

## Context

`cognicode-core` is published on crates.io. A published crate has a
public API that consumers compile against, and the chain of accepted
work (CGH-203, CGH-204, CGH-196 and CGH-198) changed it:

* a producer grew a parameter (the source extractor became a port),
* a rule grew a field (the scope of a rule),
* a module changed its home (the AST extractor moved to the
  infrastructure layer),
* thirteen modules left the crate entirely.

Two consumers live outside this repository and pin the core:

| consumer | how it resolves the core | what it would need |
| --- | --- | --- |
| `cognicode-guard` | git tag `v0.107.0` | a move to the new API, at the same time as the release |
| `cognicode-explorer` | git tag `v0.102.1` | a move to the new API, at the same time as the release |

Until the chain is published, both hold the old API. The moment it is
published, both break at once. The opt-in `[patch]` mechanism of
CGH-192 — the one that makes "one compiled core" true — cannot be used
in the meantime, because `cargo check -p guard-cognicode` against the
sibling core fails.

And it cannot be fixed by adapting Guard: Guard's source cannot compile
against both versions of the core at once. A public function gained a
parameter and a public struct demands a field it did not demand before.
Guard is a read-only consumer of this decision.

So the question is not "how does Guard adapt". It is **"can the core
keep exposing the old API, so that a release of the core breaks
nobody?"**

### The constraint that decides the design

CGH-204 drove the CR-06 inventory to **zero**: the application layer
takes no production dependency on `infrastructure`. A compatibility
shim that put the default extractor back inside `application` would
reopen that edge, and the architecture gate
(`crates/cognicode-core/tests/it/architecture_self_host_e2e.rs`) would
say so. The shim has to live where the boundary allows it.

### The measured inventory

The inventory itself — every break with its route, its old and new
signature, the commit that broke it, the consumer it breaks, and the
reachability breakdown with the module list of each cause — is
[`ADR-069-published-api-break-inventory.md`](ADR-069-published-api-break-inventory.md).
This section says what the inventory says; the companion says where every
number came from.

Two inventories were measured between the tag `v0.107.0` and the tip of
the chain (`2a5ec3ea`), and they do not say the same thing.

* **By declaration**: 11 modules moved, 69 gone; 232 items moved, 461
  gone; 21 signatures changed. An extractor that reads the source sees
  a renamed module as a deletion plus an addition, and it sees a method
  as an item of the file that declares it.
* **By reachability** — the one that answers "does a consumer still
  compile?" — the **3727 published paths** of `v0.107.0` (3145
  top-level items and 582 public modules) were imported into a probe
  file, and **855 of them did not resolve**.

The second inventory is the one the decisions below are about, because
it is the one a consumer meets. The difference between the two numbers
is what a re-export buys: most of the "gone" items are still there,
under a path one level up.

The reachability inventory breaks down as follows.

| cause | paths | modules |
| --- | --- | --- |
| the module exists but is **private** now | 347 | 82 |
| the module is **gone** from the crate | 498 | 158 |
| the module is there but the **item** is gone | 10 | 1 |

(The companion document reads the same 855 paths by the compiler's own
verdict and gets 347 / 421 / 87: the two readings count the same paths
and differ only in where the unresolved-import class is attributed. The
companion carries the module list of each cause.)

The reachability probe is the instrument; it is not kept in the tree
(it does not compile on purpose), and the check below keeps the
published shape alive from then on.

## Decision

**The core keeps exposing the published API by an additive path.** The
old paths are re-exports of the new homes, and the old calls keep
meaning what they meant. A release of the core then breaks nobody, and
CGH-192's promise — one compiled core — becomes true.

The seam lives **at the crate root**, in `crates/cognicode-core/src/compat/`.
Two of the published paths need an infrastructure adapter to keep their
old behaviour (the published producer read the source with the core's
own tree-sitter extractor). Since CGH-204 that extractor is an
infrastructure adapter, and the application layer must not depend on
infrastructure. The crate root has no layer in the architecture model
(`LayerId::from_module_path("compat")` is `LayerId::Unknown`), so the
recorded dependency of the application layer is `compat`, not
`infrastructure`, and the CR-06 inventory stays at zero.

### Why the seam cannot live inside the application layer

The obvious other place for a shim is the application layer itself: the
published path re-exports the infrastructure extractor from there. It
does not work, and the reason is measured, not assumed.

A `pub use` **is** an edge. The evaluator's `use` parser wants a line
that starts with `use `, and a `pub use` does not — but the
inline-path scan of the same line finds the `crate::` path anyway, so
the dependency is recorded and the CR-06 rule fires on it. A shim that
re-exports an infrastructure adapter from inside `application` is
therefore not invisible to the gate, however innocent it looks. The
check that pins this is
`crates/cognicode-core/tests/it/compatibility_seam_is_outside_the_layer_model.rs`.

### The decision per break

| # | break | who broke it | decision | why |
| --- | --- | --- | --- | --- |
| 1 | `application::change_tracking::revision_facts::produce_revision_facts` (+1 parameter) | CGH-204 (`bdf6ad07`) | **additive** | Rust has no overloading: the published name cannot accept both arities. The published name keeps the published arity; the port-taking producer takes a new name (`produce_revision_facts_with_extraction`). The published call still reads the source with the core's own extractor, so it means the same thing. |
| 2 | `application::change_tracking::revision_facts::produce_revision_facts_rendering` (+1 parameter) | CGH-204 | **additive** | as #1 |
| 3 | `application::fact_bridge::production_grounding::ingest_rust_facts` (+1 parameter) | CGH-204 | **additive** | as #1. This is the one break `cognicode-explorer` would hit. |
| 4 | `application::findings::grounded_finding_flow::run_grounded_finding_flow` (+1 parameter) | CGH-204 | **additive** | as #1 |
| 5 | `application::change_tracking::mode_benchmark::prepare` (+1 parameter) | CGH-204 | **additive** | as #1 |
| 6 | `application::services::graph_insights::analyze`, `application::services::relation_candidates::find_candidates` (+1 parameter) | CGH-203 | **additive** | as #1 |
| 7 | `domain::architecture::constraint::LayerDependencyRule` (+1 field) | CGH-198 (`d89189e9`) | **additive** | A published struct cannot grow a field: every consumer that builds it with a struct literal stops compiling. The published struct keeps its published three fields at its published path; the scope moves to a new variant of `ArchitectureConstraintKind` (`ScopedLayerDependency`), so a consumer that builds the published rule keeps compiling **and keeps the verdict it had** (the published variant examines everything). The scope cannot simply be dropped: the CR-06 rules need "production only" to reach zero. |
| 8 | `application::ingest::extractor` (module moved to `infrastructure::ingest::extractor`) | CGH-204 | **additive** | The extractor did not change; only its home did. The published path re-exports it through the seam. |
| 9 | `application::fact_bridge::tree_sitter_facts` (renamed `extraction_facts`) | CGH-204 | **additive** | The three published items are unchanged under the new name; the published path becomes an alias module. The alias points inside the application layer, so it opens no edge at all. |
| 10 | 82 modules that were `pub` at `v0.107.0` and became private (347 published paths) | CGH-203, CGH-204, CGH-207 | **additive** | The module did not move and its contents did not change: the chain only stopped publishing it. Making it `pub` again restores the published paths and opens no edge — visibility is not a dependency. |
| 11 | type moves (`infrastructure::graph::per_file_graph::BuildReport`, `…::SkippedFile`, `…::SkipReason`, `…::ManifestHole`, `infrastructure::safety::RiskThreshold`, `infrastructure::graph::lightweight_index::SymbolLocation`, `infrastructure::graph::analytics::community_detector::Community`, …) | CGH-203 | **no break** | The type moved; the old module already re-exports its new home (`pub use crate::domain::graph_report::{…}`), so the published path still resolves. The reachability probe confirms it: these paths are not in the broken set. |
| 12 | `application::services::analysis_service::real_files` (free function → inherent method) | CGH-203 | **additive** | An inherent method and a free function of the same name can coexist: they live in different namespaces. The published free function is restored next to the method. |
| 13 | `application::services::analysis_service::shared_symbol_index` (concrete return type → trait object) | CGH-203 | **coordinated release** | The published signature returned `Arc<LightweightIndex>`; the new one returns `Arc<dyn SymbolLookup>`. Restoring the published signature means downcasting the result: that is a fork of the behaviour, not an additive shim. |
| 14 | `infrastructure::parser::tree_sitter_parser::find_supertype_sites_in_tree` (tuple → struct) | CGH-203 | **coordinated release** | The published return type `Vec<(SymbolId, String, u32)>` no longer exists, and `SupertypeSite` is not the same type. A published signature cannot name a type that is gone. |
| 15 | `application::change_tracking::detector_runs::ALL` (3 elements → 4) | CGH-203 | **coordinated release** | A name cannot hold two values, and the published type `[Self; 3]` is not the published type `[Self; 4]`. |
| 16 | `application::fact_bridge::production_grounding::…` and `application::change_tracking::revision_facts::FACTS_PRODUCER_VERSION` (value change) | CGH-204 | **coordinated release** | The producer version is the identity of the facts it writes; publishing the old value again would make two producers write the same key. |
| 17 | `RefactorService::with_safety_gate` (removed) | CGH-204 | **coordinated release** | The published constructor built a ready-to-use service whose collaborators were the core's own adapters. The service now takes its collaborators as ports and only the composition root names them. Restoring the constructor means the application builds the default parser, strategies, editor and inventory again — the infrastructure dependency CR-06 closed — and there is no way to build them without it. |
| 18 | `application::services::lsp_proxy_service` (moved into the test tree) | CGH-204 | **coordinated release** | The service is now test support: it lives in `tests/it/`, it is not compiled into the library, and the core cannot re-export what it does not contain. |
| 19 | `application::architecture::cr06_allowlist` (retired) | CGH-204 | **coordinated release** | The exception inventory was retired on purpose: the gate now demands zero. Restoring it would reopen the inventory the chain closed. |
| 20 | thirteen `application::*` modules and `domain::ai` (gone from the core — 331 published paths) | CGH-196 | **coordinated release** | The code now lives in `cognicode-governed-improvement`, which **depends on** `cognicode-core`. The core cannot depend on it back — that would be a cycle — and it cannot re-export what it does not contain. A major version of the core, the publication of `cognicode-governed-improvement`, and the consumers' move have to happen together. |
| 21 | the remaining modules the chain deleted or gated behind a feature (167 published paths: `application::ingest::analyzer`, `application::ingest::extract_stage`, `application::ingest::refresh`, `application::program_analysis::ast_lift`, `domain::services::corroboration`, `application::evidence_backend`, `domain::federation::*`, `domain::ports::federation_store`, the `multimodal` / `ownership` / `test-support` / `contract-store` paths, …) | CGH-203, CGH-204, CGH-207 | **coordinated release** | Each of them is either code the chain deleted, or a module behind an optional feature that the published crate compiled only with that feature. Restoring the deleted ones is a decision about what the core still owns; the feature-gated ones are restored by publishing the feature the consumer already asks for. |

Rows 13 to 21 are the breaks that cannot be papered over. Rows 1 to 12
are the ones the core keeps exposing.

### The check

A shim nobody checks is a shim that rots. The gate is
`crates/cognicode-core/tests/it/published_api_compatibility.rs`:

* it pins the **published signatures** by type — the arity of the
  published producers and the three fields of the published rule. The
  test fails to compile the moment a published signature changes;
* it pins the **published paths** — the modules that changed their
  home still answer to the name their consumers spell;
* it pins the **published meaning** — the published producer produces
  the same facts the port-taking producer produces with the core's own
  extractor.

The CR-06 inventory is measured by
`crates/cognicode-core/tests/it/cr06_inventory_is_zero.rs`, which
counts the dependencies the application layer takes from
`infrastructure` over the crate's own source: **0 before the change, 0
after**.

The published surface itself was measured with a **reachability
probe**: every published path of `v0.107.0` imported into a file, and
the compiler asked which ones did not resolve. **855 of 3727 published
paths did not resolve at the tip of the chain; 500 do not resolve after
this change; none of them broke because of it.**

## Consequences

* **The substantive dependency of the application layer on the
  tree-sitter adapter is reintroduced, through the seam.** The
  architecture model does not classify the crate root, so it cannot
  see that edge: the CR-06 inventory is 0 because the edge is
  *declared in a layer the model does not have*, not because it is
  gone. A follow-up must extend the model to the seam — or declare the
  seam a layer of its own — so the dependency is declared rather than
  hidden. This is the price of the answer that needs no coordinated
  release, and it is stated here rather than hidden.
* The published names of the port-taking producers change
  (`produce_revision_facts_with_extraction`,
  `produce_revision_facts_rendering_with_extraction`,
  `ingest_rust_facts_with_extraction`). Those names were never
  published, so nothing outside this repository depended on them.
* `ArchitectureConstraintKind` grows a variant. It is additive for
  deserialization: the published `layer_dependency` tag still reads.
* The seam is frozen: it answers to the published versions
  (`v0.102.1`, `v0.107.0`) and is removed only together with the major
  version that replaces it.
* **A release is still the person's decision.** Nothing here publishes
  anything, changes a published declaration, or cuts a tag.
