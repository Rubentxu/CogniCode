//! CR-06 — Temporary exceptions for the application_no_infrastructure
//! and application_no_interface rules.
//!
//! Two new canonical constraints were added in CR-06
//! (`architecture.application_no_infrastructure`,
//! `architecture.application_no_interface`). On the current source
//! tree, the first surfaces **historical drift findings** in
//! `cognicode-core` itself (every `use crate::infrastructure::...` from
//! inside `application/`). The remediation is the ST-01..05 program
//! (composition roots + port extraction), which is out of scope for
//! this PR.
//!
//! This module is the **freeze-and-track** mechanism: every drift is
//! listed here as a [`TemporaryException`] with an **owner**
//! (`team:st-XX`), a **rationale** pointing to the remediation slice,
//! and an **expiry** (`2026-12-31`). The registry's `filter_exceptions`
//! consults this list and suppresses matching violations; once an
//! exception expires, the drift surfaces again and the build fails
//! until the slice closes.
//!
//! ## How to retire an exception
//!
//! 1. Refactor the offending `use` statement to go through a port
//!    (`domain::ports` or its successor).
//! 2. Re-run the self-host: the violation no longer fires.
//! 3. Delete the corresponding line from this file.
//! 4. Open the PR. The gate is strict again for that tuple.
//!
//! ## Inventory contract
//!
//! Each line is a single tuple
//! `(constraint_id, file_path, dependency_path)` followed by
//! `owner|rationale|expiry`. The format is greppable
//! (`git grep "architecture.application_no_infrastructure"`) and
//! reviewable: a maintainer can see the full backlog in one screen.
//!
//! Every entry is **production** drift: the evaluator tells production
//! code from test code, so an entry that forgave a dependency that only
//! exists under `#[cfg(test)]` would forgive nothing. The
//! `every_entry_is_production_debt` test in this module asks the
//! evaluator's own parser which scope each dependency lives in, so the
//! question has one answer and one owner.
//!
//! `file_path` matches what the architecture evaluator emits for the
//! `architecture_self_host_e2e` test: relative to the crate's `src/`,
//! so it begins with `application/...` (not `src/application/...`).
//!
//! ## Why this lives in the source tree (not in a config file)
//!
//! * **Visibility** — the allowlist is part of the architecture
//!   contract; hiding it in `config/` would make the contract
//!   asymmetric. Source-level visibility is the auditor's friend.
//! * **Versioning** — every PR that retires a slice retires its entry
//!   atomically, with the same code review as the refactor.
//! * **CI-friendly** — `cargo test` already exercises the list; no
//!   extra config-loading path is needed.
//!
//! Last reconciled: 2026-09-26 against `f774b89f`.

use crate::domain::architecture::TemporaryException;

/// The full CR-06 allowlist.
///
/// Every entry is a real drift finding on the current source tree
/// (see `crates/cognicode-core/tests/architecture_self_host_e2e.rs`
/// for the gate that emits them). The list is exhaustive: every
/// drift the evaluator produces against the current source must
/// either be fixed in code or appear here. If a future commit
/// produces a new drift that is not in this list, the self-host
/// test fails — the allowlist is not a permission to drift, it is
/// an inventory of work.
///
/// The `dependency_path` has two forms (see
/// [`TemporaryException::matches`]). A path without a trailing `::` names
/// **exactly that path**; a path with one names **a module and everything
/// below it**. The evaluator reports one violation per resolvable leaf of an
/// import group and the bare module path for a group it cannot resolve, so a
/// module imported in several spellings carries one entry per spelling.
/// That is on purpose: the entry for `infrastructure::graph::reuse::` covers
/// the items `reuse` has today and tomorrow, and a new module next to it
/// (`infrastructure::graph::brand_new_module`) fails the gate instead of
/// riding along under a broader entry.
pub fn exceptions() -> Vec<TemporaryException> {
    vec![
        // ====================================================================
        // application_no_infrastructure — ST-01 and ST-02
        // ====================================================================
        // The four entries these two slices carried are gone. ST-01's three
        // (`file_operations.rs`) survived only because the `#[cfg(test)]`
        // module composed the real adapters — behaviour tests wire the
        // actual tree-sitter and verifier implementations by design — and
        // ST-02's one (`workspace_session.rs :: infrastructure::persistence::`)
        // was that file's last test-only import.
        //
        // The evaluator now tells production code from test code, so a rule
        // that asks for production only does not report them, and an
        // exception that forgives a test-only dependency has nothing left
        // to forgive. The regression they used to guard is now the
        // evaluator's own: a production import of any of those paths fails
        // the self-host.
        //
        // What each entry cost is written down in the inventory test, because
        // a deleted entry with no record of why is indistinguishable from one
        // deleted by accident.
        // ====================================================================
        // application_no_infrastructure — ST-03 (AnalysisService mega-split)
        // ====================================================================
        // `analysis_service.rs` used to carry two entries, `infrastructure::graph`
        // and `infrastructure::parser`, which prefix-matched: every module
        // that would ever appear under either was already allowed, and the
        // coupling could grow without the inventory noticing. They are now
        // the modules and items the file names today, and nothing else.
        //
        // The bare paths (`infrastructure::graph`,
        // `infrastructure::graph::per_file_graph`) are the spelling of an
        // import GROUP the evaluator cannot resolve to a leaf; a module path
        // with a trailing `::` is the same module reached through its items.
        // `Language` is not here: it is a domain value object and the file
        // imports it from there.
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph",
            "team:st-03",
            "ST-03: the import group `infrastructure::graph::{GraphCache, LightweightIndex, PetGraphStore, SymbolLocation}`, which the evaluator reports as the bare module path.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::per_file_graph",
            "team:st-03",
            "ST-03: the import groups `per_file_graph::{..}`, which the evaluator reports as the bare module path.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::per_file_graph::",
            "team:st-03",
            "ST-03: the build report vocabulary (BuildReport, BuildStatus, SkippedFile) and the walk classifiers live in the infrastructure module; they move behind the port the service consumes.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::reuse::",
            "team:st-03",
            "ST-03: the reuse ledger (ReuseLedger, DeclaredFile, Resolution, resolve) of the per-file graph.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::source_files::",
            "team:st-03",
            "ST-03: the source inventory walk of the per-file graph.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::pending::",
            "team:st-03",
            "ST-03: pending-reference resolution of the per-file graph.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::semantic_layer::",
            "team:st-03",
            "ST-03: the semantic facts reader of the per-file graph.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::SymbolLocation",
            "team:st-03",
            "ST-03: graph types behind a port (SymbolLocation).",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::LightweightIndex",
            "team:st-03",
            "ST-03: graph types behind a port (LightweightIndex).",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::graph::PerFileGraphCache",
            "team:st-03",
            "ST-03: graph types behind a port (PerFileGraphCache).",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/analysis_service.rs",
            "infrastructure::parser::TreeSitterParser",
            "team:st-03",
            "ST-03: the parser behind a port (TreeSitterParser).",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/refactor_service.rs",
            "infrastructure::graph::",
            "team:st-03",
            "ST-03: PetGraphStore behind a port.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/refactor_service.rs",
            "infrastructure::parser",
            "team:st-03",
            "ST-03: parser types behind a port (refactor_service).",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/refactor_service.rs",
            "infrastructure::safety",
            "team:st-03",
            "ST-03: safety module behind a port.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/refactor_service.rs",
            "infrastructure::refactor::",
            "team:st-03",
            "ST-03: refactor strategies (ExtractStrategy, InlineStrategy) behind a port.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/refactor_service.rs",
            "infrastructure::vfs::",
            "team:st-03",
            "ST-03: filesystem port (VirtualFileSystem).",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/graph_insights.rs",
            "infrastructure::graph::analytics::community_detector::",
            "team:st-03",
            "ST-03: CommunityDetector behind a port.",
        ),
        ex(
            "application_no_infrastructure",
            "application/services/relation_candidates.rs",
            "infrastructure::graph::analytics::community_detector::",
            "team:st-03",
            "ST-03: CommunityDetector behind a port (relation_candidates).",
        ),
        ex(
            "application_no_infrastructure",
            "application/dto/symbol_dto.rs",
            "infrastructure::semantic::symbol_code::",
            "team:st-03",
            "ST-03: extract_docstring is pure-domain; move into domain::semantic.",
        ),
        // ====================================================================
        // application_no_infrastructure — ST-04 (HandlerContext refactor)
        // ====================================================================
        ex(
            "application_no_infrastructure",
            "application/fact_bridge/production_grounding.rs",
            "infrastructure::parser::language_config::",
            "team:st-04",
            "ST-04: parser config injection.",
        ),
        ex(
            "application_no_infrastructure",
            "application/findings/grounded_finding_flow.rs",
            "infrastructure::parser::language_config::",
            "team:st-04",
            "ST-04: parser config injection.",
        ),
        ex(
            "application_no_infrastructure",
            "application/ingest/extractor.rs",
            "infrastructure::parser::",
            "team:st-04",
            "ST-04: parser types via port (LanguageConfig).",
        ),
        // ====================================================================
        // application_no_infrastructure — dependencies written INLINE
        // ====================================================================
        //
        // These drifts existed all along and the evaluator could not see
        // them: it read `use` statements only, and a dependency written
        // inline (`crate::infrastructure::walk_policy::is_real_file(..)`) is
        // just as binding as one written in an import. The parser now
        // reads both spellings, so this inventory is complete instead of
        // partial.
        //
        // The remediation does not change: the ST program moves them
        // behind ports. What changes is that the guard can now see them,
        // so a new dependency of the same shape fails the build instead
        // of waiting to be discovered by a human.
        ex(
            "application_no_infrastructure",
            "application/services/analyze.rs",
            "infrastructure::graph::per_file_graph::",
            "team:st-03",
            "The graph report types (`BuildStatus`, `SkippedFile`, `SkipReason`) live in the infrastructure module. ST-03 splits the analysis service and moves those types behind the port the service consumes.",
        ),
        // ====================================================================
        // application_no_interface — no entries left
        // ====================================================================
        //
        // This rule has no entry in the inventory: there is no PRODUCTION
        // `application -> interface` coupling in the codebase.
        //
        // It had one until the evaluator learned to tell production code
        // from test code. `LayerId` did not model `interface` at first, so
        // `crate::interface::...` imports resolved to `Unknown` and this
        // constraint could never fire; the audit of 2026-09-30 disproved the
        // "zero drifts" the previous revision of this section documented. With
        // `LayerId::Interface` the evaluator saw them, and the only one left
        // in the `application` layer was the `#[cfg(test)]` convenience
        // constructor that composes the REAL validator for the behavioural
        // tests in `workspace_session.rs`.
        //
        // That import is test code, so a rule that examines production code
        // only does not report it, and the exception that forgave it has
        // nothing left to forgive. A production import of any interface path
        // in the `application` layer now fails the self-host on its own.
        // ====================================================================
    ]
}

fn ex(
    constraint_short: &str,
    file_path: &str,
    dependency_path: &str,
    owner: &str,
    rationale: &str,
) -> TemporaryException {
    TemporaryException {
        constraint_id: format!("architecture.{constraint_short}"),
        file_path: file_path.into(),
        dependency_path: dependency_path.into(),
        owner: owner.into(),
        rationale: rationale.into(),
        // Hard expiry: the gate stops suppressing on 2026-12-31.
        // After that, every entry here becomes a build failure until
        // the corresponding ST-XX slice closes.
        expiry: "2026-12-31".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pin the inventory size so a future audit can compare
    /// "violations found" against "exceptions declared" without
    /// grepping. The size is recomputed at audit time and asserted
    /// here; if the count drifts, the auditor must update both the
    /// allowlist and this test, in the same commit.
    #[test]
    fn inventory_size_is_pinned_at_current_baseline() {
        let list = exceptions();
        // application_no_infrastructure tuples cover the unique
        // (file, dependency_path) combinations observed by the
        // self-host evaluator against `f774b89f`.
        // 38 -> 40 (2026-09-30): the two application_no_interface
        // drifts became visible once `LayerId::Interface` existed; the
        // previous baseline of 38 counted a constraint whose gate
        // could not fire.
        // 40 -> 39 (2026-09-30, ST-01). One entry is genuinely DELETED:
        // `infrastructure::vfs::` on file_operations.rs, because the
        // `vfs: VirtualFileSystem` field it covered is gone — the field was
        // constructed per service and never read. The other three entries
        // for that file are NOT new: they already existed and are still
        // there because the `#[cfg(test)]` module composes the real
        // adapters. They survive as the regression guard, with their
        // rationales rewritten, not as fresh debt.
        //
        // An earlier revision of this commit claimed 42, having counted
        // those three as additions. It was arithmetic, not measurement;
        // the test below caught it, which is the only reason this file
        // still has a number worth trusting.
        //
        // 39 -> 38 -> 37 (ST-02 slices 1 and 2). Both are genuinely DELETED.
        //
        // Slice 1 removed `infrastructure::verification::`: `RustVerifier` was
        // the one type only ever named to call `::new()` on it, and the choice
        // moved to `interface/composition.rs`.
        //
        // Slice 2 removed `infrastructure::parser::`, which needed more than
        // moving an enum. `Language` became a domain value object — a closed
        // enumeration, the extensions that select it, the AST node kinds each
        // one uses — with the single method that names a `tree_sitter_*` crate
        // left behind as an inherent impl in the parser. But the entry could
        // not be retired on that alone: `get_complexity` was still calling
        // `TreeSitterParser::new` and then walking `tree_sitter::Node`s from
        // application. A `dyn Parser` would have hidden the import and kept the
        // coupling, so the walk itself moved behind a `ComplexityAnalysis` port
        // and `get_complexity` shrank from 60 lines to 20.
        //
        // The two neighbours of the deleted pair stayed after slice 2, and
        // saying why is the point: `infrastructure::lsp` is still reachable
        // through the lazily built `lsp` field. Slice 3 retired
        // `infrastructure::graph::` as well, so `infrastructure::semantic` is
        // the last production neighbour this file has left.
        //
        // 39 -> 38 -> 37 -> 36. Slice 3 deleted `infrastructure::graph::`,
        // and it was not a matter of moving two types. `TraversalDirection` —
        // a three-variant enum with no methods, asked for by a query string —
        // moved to `domain::value_objects` beside `NodeKind` and `EdgeKind`.
        // `GraphCache` could not: it is an `ArcSwap` over a versioned ring with
        // a pluggable snapshot provider, so it stayed in infrastructure and
        // `application` reached it through a new `SharedGraph` port.
        //
        // The port has five methods because five is what the call sites use,
        // counted rather than mirrored: `get`/`replace` in `AnalysisService`,
        // `current_id`/`get_at` in `CachedGraphStore`, `subscribe` in the
        // session. The concrete cache has seventeen; the other twelve belong to
        // callers that are allowed to name the concrete type, and re-exporting
        // all of them would have been a second copy of the class.
        // 39 -> 38 -> 37 -> 36 -> 35. Slice 4 deleted
        // `infrastructure::semantic`, and it was two problems wearing one
        // name. `SemanticSearchService` and `SymbolCodeService` were built and
        // held by the session, so both went behind ports (`SymbolSearch`,
        // `SymbolSource`). And `SearchSymbolKind` was nine of `SymbolKind`'s
        // twenty-four variants with a `to_symbol_kind()` that mapped each to
        // itself — a second vocabulary kept in step by hand, now deleted in
        // favour of the domain enum.
        //
        // The query type moved to `domain::value_objects::SymbolSearchQuery`
        // rather than keeping its name: `domain::traits::search_provider`
        // already defines a `SearchQuery` for text and regex search, and two
        // types with one name and different meanings is a trap. The label
        // table moved with it, because `"function" => Function` had been
        // written out twice — once in this session's `map_kind_string` and
        // again verbatim in the MCP handler.
        //
        // `infrastructure::lsp` is the last production entry this file has,
        // and `infrastructure::persistence::` the last test-only one.
        // 39 -> 34, and ST-02 is closed. Slice 5 deleted
        // `infrastructure::lsp`, the last production entry, and it was smaller
        // than the other four: `CodeIntelligenceProvider` already declared
        // `find_references`, `get_definition` and `hover`, `CompositeProvider`
        // already implemented it, and the session was already holding one
        // injected as `intelligence`. The lazy `lsp` field existed to build a
        // second provider on demand; with the first one arriving from the
        // composition root there was nothing left to defer, so the field and
        // `ensure_lsp` went rather than becoming a second handle to the same
        // object.
        //
        // `workspace_session.rs` now imports nothing from `infrastructure` on
        // any production line. `infrastructure::persistence::` stays as the
        // file's one test-only entry: its only import is inside `mod tests`.
        //
        // 34 -> 33, and the entry was not debt at all.
        // `application/ingest/scan.rs` carried an exception for
        // `infrastructure::parser::` and imported `LanguageConfig` for it —
        // but never used the type. `classify_file` returns
        // `Option<&'static str>` (a language *name*), not a config. The dead
        // import was invisible because the module carries a module-level
        // `#![allow(unused_imports)]` from an "e30.1 clippy baseline reset":
        // a blanket suppression added to make clippy green rather than to fix
        // what it reported. So the allowlist was counting a dependency the
        // production build does not have. Both the import and the exception
        // are gone, and the blanket allow went with the import it was
        // hiding — the module now compiles warning-free without it.
        // 33 -> 41. The eight new entries are not new debt: five of them
        // are drifts that were already in the code and that the guard
        // could not see, because it only read `use` statements and these
        // are written inline where they are used. The other three are the
        // test-only imports that the unit tests of the analytics services
        // carry, now that those tests compose the real projection.
        //
        // 41 -> 40. `workspace_session.rs` named `infrastructure::walk_policy::`
        // inline because the session walked the tree with its own copy of the
        // policy. It now asks `AnalysisService::tree_state` for the files, the
        // same walk the snapshot freshness check uses, and the file names no
        // `infrastructure` path any more: the entry covered nothing.
        //
        // 40 -> 52 (TASK-231). Not new debt: the same coupling, named. The
        // two entries on `analysis_service.rs`, `infrastructure::graph` and
        // `infrastructure::parser`, prefix-matched, so any module added under
        // either was allowed before anyone looked at it. A measurement of the
        // file found 29 distinct concrete paths behind them, 22 under
        // `infrastructure::graph`, and 4 of the 29 were `Language`, which is a
        // domain value object the file was importing through the parser's
        // re-export: those left with the import, not with an entry. What is
        // left is 13 entries, one per module of the per-file graph that the
        // file reaches (a trailing `::`, so a new item in a module the file
        // already uses is not a new coupling) and one per root-level item
        // (exact, so a new sibling is). The other three entries that the
        // exact reading exposed were 1:1 renames on `file_operations.rs` (two
        // test-only guards), plus one new entry on `lsp_proxy_service.rs`: its
        // `infrastructure::lsp` entry covered both a leaf import and a group
        // import, and an exact path covers one of them.
        //
        // 52 -> 51 (TASK-225). `consumer_analysis.rs` named
        // `infrastructure::walk_policy::` because its workspace-material probe
        // opened a walk of its own, with its own copy of the policy and
        // without the names `WalkFilter` excludes. It now asks
        // `AnalysisService::real_files`, the window to the one file set, and
        // the file names no `infrastructure` path any more: the entry covered
        // nothing. The pair is retired, not swapped: swapping would have been
        // a new coupling under a new name.
        //
        // 51 -> 48. Three entries retired, none added:
        //
        // * `lsp_facts.rs` named the fallback and the LSP providers only to
        //   pin the identity each one exports. Those identities live in the
        //   port now, so the application reads the port's vocabulary and the
        //   adapters export it; the pinning moved to the integration suite,
        //   which is the only place where both sides are visible at once.
        // * `lsp_proxy_service.rs` named the concrete composite provider.
        //   The service holds the port it asks for its questions, and the
        //   provider is injected by the caller that composed it.
        //
        // 48 -> 32 (CGH-198). Sixteen entries retired, none added. Every one
        // of them forgave a dependency that only exists under `cfg(test)`, so
        // none of them forgave anything now: the evaluator tells production
        // code from test code, and the canonical layer rules examine
        // production code only. The sixteen were the three `file_operations.rs`
        // entries (the behaviour tests compose the real adapters), the
        // `workspace_session.rs :: infrastructure::persistence::` entry (the
        // file's last test-only import), the `workspace_session.rs ::
        // interface::` entry (the `#[cfg(test)]` constructor that composes the
        // real validator), the three `project_call_graph` entries and the
        // `PetGraphStore::new` one (unit tests that run the real projection),
        // the three `language_config::` entries, the three
        // `infrastructure::evidence_kernel` entries, and the
        // `intelligence_log::` one.
        //
        // 32 -> 29 (CGH-199). Three entries retired, none added. The three
        // were the ones that named a dependency no file imports any more
        // (`analysis_service.rs :: infrastructure::parser::language_config::`,
        // `analysis_service.rs :: infrastructure::walk_policy::` and
        // `refactor_service.rs :: infrastructure::walk_policy::`): they
        // forgive nothing because the dependency is gone, not because it is
        // test code. The audit that reconciles the inventory with the source
        // is now a test instead of a promise — every entry has to suppress
        // at least one violation, measured by the evaluator itself.
        //
        // 29 -> 23. Six entries retired, none added. All six forgave a
        // dependency of a file that no production path calls, so the
        // exception was not debt: it was the inventory's way of describing
        // code that nothing shipped. The five files were the extract stage,
        // the refresh stage, the analyze stage, the AST lift and the LSP
        // proxy; the caller search in the five repositories of the workspace
        // found no production caller for any of them. Four are gone
        // (`extract_stage.rs`, `refresh.rs`, `analyzer.rs` and `ast_lift.rs`
        // with its test file), and the fifth — the LSP proxy — moved to the
        // integration-test tree, where the suite that is the only thing that
        // exercises it still finds it: a test-scoped dependency is not a
        // production one, so the entry has nothing left to forgive.
        //
        // What each of the four deletions cost is written down here, because
        // a deleted entry with no record of why is indistinguishable from one
        // deleted by accident. `extract_stage.rs` carried the language table
        // that had fallen behind `ALL_LANGUAGES` (30 rows against 31:
        // Kotlin was missing) without anything noticing, because nothing
        // ran it. `refresh.rs` and `analyzer.rs` were stages of a pipeline
        // whose later stages never ran: `analyzer.rs` even hard-coded
        // `community_count` to zero for a cluster stage that does not exist.
        // `ast_lift.rs` was gated behind the `program-analysis-server`
        // feature, which no crate in the workspace enables, so neither the
        // module nor its 664 lines of tests were ever compiled.
        assert_eq!(
            list.len(),
            23,
            "expected exactly 23 entries; if you removed/added a drift \
             without updating this counter, the allowlist is out of sync \
             with the source. Update both the allowlist and this test in \
             the same commit."
        );
    }

    /// A blanket lint suppression in `application/` is a hole in the
    /// inventory, not a style preference.
    ///
    /// Four `application/ingest/` modules carried
    /// `#![allow(unused_imports)]`, introduced under the banner of an
    /// "e30.1 clippy baseline reset" — a suppression added to make clippy
    /// pass rather than to fix what it reported. It was hiding a dead
    /// `use crate::infrastructure::parser::LanguageConfig` in `scan.rs`,
    /// which the allowlist above was counting as a production CR-06
    /// exception. The production build has no such dependency; the
    /// inventory said otherwise because nothing could see the import was
    /// unused.
    ///
    /// All of them are gone and the modules compile warning-free without
    /// them. Lifting the other two file-wide blankets found in
    /// `application/` — `services/analytics_oracle_harness.rs` and
    /// `investigation_service.rs` — surfaced two more dead imports, neither
    /// of them an `infrastructure` one, and both are now removed too.
    ///
    /// One of the four ingest imports was moved into its `mod tests`,
    /// because the test used the file-level one — which is the other way
    /// this blanket hides things, by making a test-only dependency look
    /// like a production one.
    ///
    /// The check matches the inner attribute only. An item-scoped
    /// `#[allow(unused_imports)]` is a local decision about one item and
    /// does not hide the rest of the file from the inventory; one exists
    /// in `application/local_ci/mod.rs` and is deliberately left alone.
    ///
    /// The check reads the lint **list**, not one spelling: an
    /// attribute that carries `unused_imports` next to another lint
    /// (`#![allow(clippy::len_zero, unused_imports)]`) is the same
    /// blanket. Three modules carried the combined form — the three
    /// remaining "e30.1 clippy baseline reset" attributes in
    /// `ingest/extract_stage.rs`, `services/impact_analysis.rs` and
    /// `services/graph_analytics.rs` — and the `unused_imports` half of
    /// each one is gone; the clippy half is a separate question and
    /// stays as it is.
    ///
    /// The check is scoped to `application/` on purpose: `infrastructure/`
    /// legitimately has places where an import is feature-gated, and a
    /// blanket `allow` there is a different question.
    #[test]
    fn no_application_module_carries_a_blanket_unused_imports_allow() {
        fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    collect(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }

        let cargo_manifest =
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
        let mut files = Vec::new();
        collect(
            &std::path::Path::new(&cargo_manifest).join("src/application"),
            &mut files,
        );
        assert!(
            !files.is_empty(),
            "walked no Rust sources under application; the check would pass \
             vacuously"
        );

        let mut offenders = Vec::new();
        for f in &files {
            let Ok(text) = std::fs::read_to_string(f) else {
                continue;
            };
            for (i, line) in text.lines().enumerate() {
                let t = line.trim();
                // Only the inner attribute — a file-wide blanket. An
                // item-scoped `#[allow(unused_imports)]` is a deliberate,
                // local decision about one item and does not hide the
                // rest of the file's imports from the inventory.
                if silences_unused_imports(t) {
                    offenders.push(format!("{}:{}: {}", f.display(), i + 1, t));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "application/ modules must not silence unused_imports; each one \
             hides a dead import from the CR-06 inventory:\n{}",
            offenders.join("\n")
        );
    }

    /// Whether an inner attribute silences `unused_imports`.
    ///
    /// The lint may travel alone or next to other lints; either way the
    /// blanket is the same hole, so the attribute is read as a list of
    /// lints rather than as one exact string.
    fn silences_unused_imports(line: &str) -> bool {
        let Some(rest) = line.trim().strip_prefix("#![allow(") else {
            return false;
        };
        let Some(lints) = rest.strip_suffix(")]") else {
            return false;
        };
        lints
            .split(',')
            .map(|lint| lint.trim())
            .any(|lint| lint == "unused_imports")
    }

    /// The guard has to see the blanket in every spelling it can take.
    #[test]
    fn the_unused_imports_guard_sees_the_combined_attributes() {
        assert!(silences_unused_imports("#![allow(unused_imports)]"));
        assert!(silences_unused_imports(
            "#![allow(clippy::len_zero, unused_imports)]"
        ));
        assert!(silences_unused_imports(
            "#![allow(clippy::for_kv_map, clippy::items_after_test_module, unused_imports)]"
        ));
        // An attribute that does not silence this lint is not an offence.
        assert!(!silences_unused_imports("#![allow(clippy::len_zero)]"));
        assert!(!silences_unused_imports(
            "#![allow(clippy::wildcard_in_or_patterns, clippy::needless_borrow)]"
        ));
        // An item-scoped attribute is a local decision, not a blanket.
        assert!(!silences_unused_imports("#[allow(unused_imports)]"));
    }

    /// Every entry must point at a real file in the source tree.
    /// If a file is renamed/moved without updating the allowlist, the
    /// exception becomes a silent no-op (it never matches because the
    /// `file_path` no longer exists) — this test surfaces that
    /// situation before the gate does.
    #[test]
    fn every_entry_points_at_an_existing_file() {
        let list = exceptions();
        let cargo_manifest =
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
        let src_root = std::path::Path::new(&cargo_manifest).join("src");
        for entry in &list {
            let p = src_root.join(&entry.file_path);
            assert!(
                p.exists(),
                "CR-06 allowlist entry points at missing file: {} \
                 (entry: constraint={}, dep={}). Either refactor the file \
                 or rename the entry.",
                p.display(),
                entry.constraint_id,
                entry.dependency_path,
            );
        }
    }

    /// No expiry may be in the past relative to the test's clock
    /// baseline. If an exception has already expired, the test
    /// fails loudly — the drift will surface in production and the
    /// build will break. Better to catch it here.
    #[test]
    fn no_entry_is_already_expired() {
        let list = exceptions();
        for entry in &list {
            // Baseline: 2026-09-26. Tests run on or after this date.
            assert!(
                !entry.is_expired("2026-09-26"),
                "CR-06 allowlist entry has expired: {} @ {} → {} \
                 (expiry={}). Refactor or extend with a documented ADR.",
                entry.constraint_id,
                entry.file_path,
                entry.dependency_path,
                entry.expiry,
            );
        }
    }

    /// Every entry must carry an owner and a rationale (the
    /// contract is owner+rationale+expiry; a missing rationale is a
    /// signal that the entry was added without review).
    #[test]
    fn every_entry_has_owner_rationale_expiry() {
        let list = exceptions();
        for entry in &list {
            assert!(!entry.owner.is_empty(), "owner must be set on every entry");
            assert!(
                !entry.rationale.is_empty(),
                "rationale must be set on every entry: {} @ {}",
                entry.constraint_id,
                entry.file_path
            );
            assert!(
                !entry.expiry.is_empty(),
                "expiry must be set on every entry"
            );
        }
    }

    /// Every entry must forgive **production** debt.
    ///
    /// The inventory forgives a dependency in a file. A dependency that
    /// only exists under `#[cfg(test)]` is not architecture debt: it does
    /// not ship, and a rule that examines production code does not report
    /// it. An entry that forgave one would forgive nothing — and it would
    /// hide the case the inventory exists to hide, because
    /// `TemporaryException::matches` ignores line numbers: one entry
    /// forgives every occurrence of the path in that file.
    ///
    /// That hole was measured on 2026-10-01: reintroducing
    /// `use crate::interface::mcp::security::InputValidator;` at the top of
    /// `workspace_session.rs` left the self-host green, because the entry
    /// that forgave the test import forgave the production one too. The
    /// sixteen entries that only covered test code are gone, and this test
    /// is what keeps them gone.
    ///
    /// The question "is this dependency test code?" has one owner: the
    /// parser. This test asks it, instead of re-implementing the answer
    /// in a second place.
    #[test]
    fn every_entry_is_production_debt() {
        use crate::domain::architecture::{DependencyScope, parse_dependency_paths};

        let cargo_manifest =
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
        let src_root = std::path::Path::new(&cargo_manifest).join("src");

        for entry in exceptions() {
            let path = src_root.join(&entry.file_path);
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
            let dependencies = parse_dependency_paths(&source, &entry.file_path)
                .unwrap_or_else(|e| panic!("cannot parse {}: {e}", path.display()));

            let mut production = 0usize;
            let mut test_only = 0usize;
            for dependency in &dependencies {
                let covered = if entry.dependency_path.ends_with("::") {
                    dependency.path.starts_with(&entry.dependency_path)
                } else {
                    dependency.path == entry.dependency_path
                };
                if !covered {
                    continue;
                }
                match dependency.scope {
                    DependencyScope::Production => production += 1,
                    DependencyScope::Test => test_only += 1,
                }
            }
            assert!(
                !(test_only > 0 && production == 0),
                "the CR-06 entry {} @ {} forgives a dependency that is only \
                 imported under `cfg(test)`: {test_only} test-scoped \
                 dependency(ies) and no production one. The evaluator does \
                 not report test code, so this entry forgives nothing — and \
                 it hides a production import of the same path, because a \
                 temporary exception forgives every occurrence in the file. \
                 Remove the entry instead.",
                entry.constraint_id,
                entry.dependency_path,
            );
        }
    }
}
