//! The goal `pack`: the symbols that answer a request, with the evidence
//! that backs each one and a budget that holds.
//!
//! The goal is a thin adapter over [`ContextPackService`]: it loads the
//! frozen snapshot, hands the service the readers that answer for the
//! source and the ranking, and publishes what the service decided. The
//! command line and the MCP reach this same function, so they cannot
//! disagree about a pack.
//!
//! ## What the answer says about itself
//!
//! - `selection` says how much of the candidate list this page delivered.
//! - `semantic_coverage` says that nothing assessed whether the candidates
//!   are everything relevant: the selection is by identity, name weight and
//!   direct relation, and a pack that delivered every candidate is still not
//!   a statement about the code it did not select.
//! - `budget` says what the limit was, what the rendered text costs and how
//!   certain that count is. Without a configured tokenizer the count is an
//!   upper bound that is never called exact.
//!
//! ## What the budgets measure
//!
//! Two budgets, two payloads, neither derived from the other. `max_tokens`
//! bounds the rendered text the way the renderer has always bounded it.
//! `max_response_bytes` bounds the complete serialized answer, which is the
//! larger of the two: the same items carry their ids, digests and evidence
//! fields, and the envelope carries the reports around them.
//!
//! A response over its cap is refused with the size it measured. The pack
//! never answers a request by quietly lowering the caller's own token budget:
//! an answer with fewer symbols than the caller asked for, under a budget the
//! caller never named, would be a different answer wearing the old answer's
//! numbers.
//!
//! The default byte cap is measured, not chosen: the instrument that measures
//! it is `scripts/measure/pack_response_bytes.py`, and the constant below says
//! what it measured.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::application::context_pack::change::input::ChangeBytes;
#[cfg(feature = "evidence-kernel")]
use crate::application::context_pack::change::seed::derive;
#[cfg(feature = "evidence-kernel")]
use crate::application::context_pack::delta::{ContextDelta, DeltaInputs};
#[cfg(feature = "evidence-kernel")]
use crate::application::context_pack::policy::Detail;
use crate::application::context_pack::render::{RenderView, render_with_notes};
use crate::application::context_pack::selection::{focus_digest, focus_terms};
#[cfg(feature = "evidence-kernel")]
use crate::application::context_pack::{Adaptive, TokenMeasure};
use crate::application::context_pack::{
    AdaptiveReport, AmbiguousAnchor, BudgetReport, ContextPackService, ExpansionStatus,
    MeasureKind, Omission, PackItem, PackRequest, Ranked, Relevance, SelectionRequest,
    SnapshotView, SourceReader, Utf8UpperBound, measure_named,
};
use crate::application::graph_snapshot::source_digest;
use crate::domain::aggregates::call_graph::CallGraph;
#[cfg(feature = "evidence-kernel")]
use crate::domain::value_objects::snapshot_key::ANALYZER_SOURCE_DIGEST;
use crate::infrastructure::graph::analytics::ranking_stats::RankingStatsCache;
use crate::infrastructure::semantic::TreeSitterDeclarations;
use crate::interface::coverage::{
    CoverageInfo, PendingBreakdown, PendingReferenceInfo, RejectedRelationInfo, SkippedFileInfo,
};
use crate::interface::goals::GoalEnvironment;
use crate::interface::goals::common::{GoalBasis, graph_basis};
use crate::interface::project_graph::ProjectGraph;

use self::adaptive::{adaptive_of, token_scope_of};
pub use self::change::ChangeReport;
use self::change::{ChangePack, build as build_change, pending_of, read_change, scope_of};
#[cfg(feature = "evidence-kernel")]
pub use self::delta::GoalDelta;
#[cfg(feature = "evidence-kernel")]
use self::delta::build as build_delta;
pub use self::navigation::{AdvisoryGap, ItemReach, PackNavigation, StopAdvisory};
use self::navigation::{OpenGaps, navigation_of};

/// The budget a pack gets when the caller names none.
pub const DEFAULT_MAX_TOKENS: u64 = 2000;

/// Maximum serialized size of a goal-pack response when the caller names none.
///
/// The default is measured, not guessed. `scripts/measure/pack_response_bytes.py`
/// measures the complete serialized answer over the repo's own fixtures and
/// over the source tree of the core crate: the envelope alone costs about
/// 3.5 KB, an ordinary default request costs about 13 KB, and the largest
/// default request measured is 67,006 bytes — the answer to a name that 354
/// symbols declare, where the ambiguity report carries one absolute-path id
/// per homonym. 128 KiB is the smallest power of two that holds that
/// measurement; 64 KiB does not.
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 131_072;

/// The largest budget a caller can ask for.
pub const MAX_TOKENS_LIMIT: u64 = 200_000;

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
/// Input for the `pack` goal
pub struct PackInput {
    /// Symbols to anchor the pack on: symbol ids (`file:name:line`, which
    /// name exactly one symbol) or bare names. A bare name that several
    /// symbols declare is reported as an ambiguity and never resolved.
    #[serde(default)]
    pub symbols: Vec<String>,
    /// What you are trying to do, in words. Symbols whose names match it are
    /// added to the pack.
    #[serde(default)]
    pub intent: Option<String>,
    /// The most tokens the rendered text may hold, under the measure the
    /// answer names. Defaults to 2000.
    #[serde(default)]
    pub max_tokens: Option<u64>,
    /// Maximum bytes of the complete serialized structured answer. Defaults
    /// to 131072. A pack that cannot fit is refused with the size it measured;
    /// the answer is never shrunk to fit a cap the selection was not asked to
    /// meet.
    #[serde(default)]
    pub max_response_bytes: Option<usize>,
    /// The tokenizer to count with. Only `lexical-v1` is shipped and its
    /// count is exact for itself; without it the count is a declared upper
    /// bound, never an exact count.
    #[serde(default)]
    pub tokenizer: Option<String>,
    /// The `continuation_token` of a previous answer, to get the next page
    /// of the same snapshot.
    #[serde(default)]
    pub continuation_token: Option<String>,
    /// Pack the lines of a change instead of named symbols: `staged`,
    /// `working_tree`, `commit`, `range` or `merge_candidate`. The seed is the
    /// changed lines, so `symbols` and `intent` are not passed with it.
    /// `staged` and `working_tree` take no reference; `commit` takes `head`;
    /// `range` and `merge_candidate` take `base` and `head`.
    #[serde(default)]
    pub change_scope: Option<String>,
    /// The branch a `range` is proposed against, or the branch that receives
    /// a `merge_candidate`.
    #[serde(default)]
    pub base: Option<String>,
    /// The commit of a `commit` scope, the branch that carries a `range`, or
    /// the branch merged in a `merge_candidate`.
    #[serde(default)]
    pub head: Option<String>,
    /// What the pack is for, which turns on the adaptive selection:
    /// `diagnose` (find a defect: the neighbours in the call chain and the
    /// code that exercises the suspect), `refactor` (change safely: who
    /// depends on it and the contract it keeps) or `architecture` (how the
    /// parts relate: the central symbols). The mode picks the weights of
    /// the signals and how much of each symbol is shown; the answer names
    /// them. Not passed with `change_scope`.
    #[serde(default)]
    pub mode: Option<String>,
    /// How much of each symbol an adaptive pack shows: `auto` (by the part
    /// the symbol plays), `signature`, `slice` (the header and the
    /// statements that matter, with the elided lines named) or `full`.
    /// Needs `mode`.
    #[serde(default)]
    pub detail: Option<String>,
    /// Whether an adaptive pack walks the graph beyond the named symbols:
    /// `auto` (not for a simple lookup the name answers), `always` or
    /// `never`. Needs `mode`.
    #[serde(default)]
    pub expansion: Option<String>,
    /// The most symbols the walk of the graph visits. Needs `mode`. A walk
    /// that hits it is reported `partial`.
    #[serde(default)]
    pub max_visits: Option<u64>,
    /// The milliseconds the walk of the graph may take. Needs `mode`. A
    /// walk that runs out is reported `partial`, and its selection depends
    /// on how far it got, so it is not reproducible.
    #[serde(default)]
    pub time_ms: Option<u64>,
    /// The context delta of a previous turn: the state the session holds.
    /// Passed back with the change it is about, the goal answers with only
    /// what changed: the items that still hold are not sent again, the ones
    /// that changed travel with the reason of the change, and the ones that
    /// are gone are named so the session forgets them. The state is the one
    /// the previous answer published in `delta.state`, and it holds no
    /// prompt and no path outside the request's scope.
    #[cfg(feature = "evidence-kernel")]
    #[serde(default)]
    pub delta: Option<ContextDelta>,
    /// The session that owns the delta. It must be the session the state
    /// was written for: a delta is never used across sessions.
    #[cfg(feature = "evidence-kernel")]
    #[serde(default)]
    pub delta_session: Option<String>,
}

/// Measured boundary for the complete structured response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub struct ResponseBudgetReport {
    /// The limit this answer was measured against, in bytes.
    pub limit_bytes: usize,
    /// The size of the complete serialized answer, including this report.
    pub used_bytes: usize,
    /// What was measured: `serialized_goal_pack` is the structured answer,
    /// never the rendered text the `budget` report counts.
    pub scope: String,
}

/// How much of the candidate list a page delivered.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub struct SelectionReport {
    /// How many candidates this page delivered.
    pub delivered: usize,
    /// How many candidates the selection holds over all pages.
    pub candidates: usize,
    /// Whether anything of the selection is not in this page: candidates
    /// left for a next page, refused candidates, ambiguous or unresolved
    /// anchors.
    pub partial: bool,
    /// How the candidates were found.
    pub retrieval: String,
}

/// Whether anyone checked that the selection is everything relevant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub struct SemanticCoverage {
    /// Always `false` today: no component assesses it.
    pub assessed: bool,
    /// What that means for the reader.
    pub note: String,
}

/// The snapshot the pack was computed over.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub struct SnapshotInfo {
    /// The digest of the sources the graph describes.
    pub digest: String,
    /// How many files the snapshot hashed.
    pub files: usize,
}

/// How many entries of each list of the coverage the pack publishes.
const COVERAGE_LISTED: usize = 10;

/// The coverage of the graph, bounded.
///
/// The graph of a real project leaves thousands of references unresolved. The
/// budget of a pack bounds what an agent reads, so the answer carries the
/// exact totals and a short sample of each list, never the whole of them;
/// the tools that own those lists publish them in full.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub struct PackCoverage {
    /// The word the coverage is published with: `complete`, `partial`,
    /// `unknown` or `unsupported`.
    pub status: String,
    /// A sample of the files the walk could not read.
    pub skipped_files: Vec<SkippedFileInfo>,
    /// How many files the walk could not read.
    pub skipped_files_total: usize,
    /// A sample of the references the graph could not tie to a declaration.
    pub pending_references: Vec<PendingReferenceInfo>,
    /// How many references the graph could not tie to a declaration.
    pub pending_references_total: usize,
    /// The composition of all pending references, counted from the full
    /// list before the sample above was cut: per kind, per reason and per
    /// pair its counts add up to `pending_references_total`, and
    /// `top_targets` names the most frequent ones. The sample alone cannot
    /// say what the rest is; this can.
    #[serde(default)]
    pub pending_breakdown: PendingBreakdown,
    /// A sample of the relations the repository refused.
    pub rejected_relations: Vec<RejectedRelationInfo>,
    /// How many relations the repository refused.
    pub rejected_relations_total: usize,
}

impl PackCoverage {
    /// The first entries of each list of `coverage`, and the exact totals.
    ///
    /// The breakdown is counted from the full pending list, before the
    /// sample is cut, so its parts add up to `pending_references_total`
    /// even when the sample shows ten entries of sixty thousand.
    fn bounded(coverage: CoverageInfo) -> Self {
        let pending_breakdown = PendingBreakdown::of(&coverage.pending_references);
        Self {
            skipped_files_total: coverage.skipped_files.len(),
            pending_references_total: coverage.pending_references.len(),
            rejected_relations_total: coverage.rejected_relations.len(),
            skipped_files: coverage
                .skipped_files
                .into_iter()
                .take(COVERAGE_LISTED)
                .collect(),
            pending_references: coverage
                .pending_references
                .into_iter()
                .take(COVERAGE_LISTED)
                .collect(),
            pending_breakdown,
            rejected_relations: coverage
                .rejected_relations
                .into_iter()
                .take(COVERAGE_LISTED)
                .collect(),
            status: coverage.status,
        }
    }
}

/// The answer of the goal `pack`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GoalPack {
    /// One line that sums the answer up.
    pub summary: String,
    /// The version of the schema of this answer.
    pub schema_version: String,
    /// The goal that answers.
    pub goal: String,
    /// `partial` when anything of the selection is not in this page, or the
    /// graph has holes; `unknown` otherwise, because semantic coverage is
    /// not assessed. Never `complete`.
    pub status: String,
    /// The symbols of this page, in order.
    pub items: Vec<PackItem>,
    /// The candidates not delivered, listed up to a bound.
    pub omissions: Vec<Omission>,
    /// How many candidates this page did not deliver.
    pub omitted: usize,
    /// How many candidates are left for a next page.
    pub remaining: usize,
    /// How many candidates were refused.
    pub refused: usize,
    /// The index of the first candidate of this page.
    pub offset: usize,
    /// Whether candidates are left that this page did not deliver.
    pub truncated: bool,
    /// Why the page was cut: `budget` when a next page continues it, and
    /// `budget_too_small` when not even the next candidate fits, so no page
    /// could progress and only a larger `max_tokens` helps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncation_reason: Option<String>,
    /// The token of the next page, to pass back as `continuation_token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_token: Option<String>,
    /// The bare names that more than one symbol declares.
    pub ambiguities: Vec<AmbiguousAnchor>,
    /// The anchors that name no symbol of the snapshot.
    pub unresolved: Vec<String>,
    /// How much of the candidate list the page delivered.
    pub selection: SelectionReport,
    /// Whether the selection was assessed against the question.
    pub semantic_coverage: SemanticCoverage,
    /// The budget and what the rendered text costs.
    pub budget: BudgetReport,
    /// The byte limit and measured size of this complete serialized response.
    pub response_budget: ResponseBudgetReport,
    /// The snapshot the pack is frozen on.
    pub snapshot: SnapshotInfo,
    /// The way on: what expanding each delivered symbol reaches, and an
    /// advisory on whether to stop. The links of the envelope are derived
    /// from it.
    pub navigation: PackNavigation,
    /// What the graph this answer was computed over covers, listed up to a
    /// bound: the totals are exact, the lists are a sample.
    pub coverage: PackCoverage,
    /// What the graph was built from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<GoalBasis>,
    /// The change the pack is about: present only for a `change_scope`
    /// request, with the changed files and symbols and what is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<ChangeReport>,
    /// How an adaptive pack chose: the policy and its weights, how the walk
    /// of the graph ended, what the selection could not use and what a score
    /// means. Present only when `mode` was passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<AdaptiveReport>,
    /// The delta of the pack the session holds: what changed since it, with
    /// the state the session holds now. Present only when the request
    /// carried a `delta`.
    #[cfg(feature = "evidence-kernel")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<GoalDelta>,
    /// The state the session holds after this pack: the context delta to
    /// pass back to get only what changed. Present when the request named a
    /// `delta_session`, so the caller can hold it.
    #[cfg(feature = "evidence-kernel")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ContextDelta>,
}

/// The ranker of the product.
///
/// The statistics belong to the snapshot, not to the call: they are asked
/// from the cache on the first intent only, and the cache builds them once
/// per published graph.
struct IdfRelevance<'a> {
    graph: &'a Arc<CallGraph>,
    stats: &'a RankingStatsCache,
}

impl Relevance for IdfRelevance<'_> {
    fn rank(&self, intent: &str, max: usize) -> Vec<Ranked> {
        self.stats
            .stats_for(self.graph)
            .rank(intent, max)
            .into_iter()
            .map(|scored| Ranked {
                id: scored.symbol_id,
                score: scored.idf_score,
            })
            .collect()
    }
}

/// Reads the sources under the root of the snapshot.
struct WorkspaceSources<'a> {
    root: &'a Path,
}

impl SourceReader for WorkspaceSources<'_> {
    fn read(&self, relative: &str) -> Result<Vec<u8>, String> {
        std::fs::read(self.root.join(relative)).map_err(|error| error.to_string())
    }
}

/// The frozen snapshot of a loaded graph.
///
/// A graph that kept no manifest has no digest per file, so nothing could be
/// verified against it: it is refused instead of served unchecked.
fn snapshot_of(built: &ProjectGraph) -> Result<SnapshotView, String> {
    let manifest = built.manifest.as_ref().ok_or_else(|| {
        "the graph carries no manifest of its sources, so a pack could not be verified \
         against a snapshot; rebuild the graph"
            .to_string()
    })?;
    Ok(SnapshotView {
        graph: built.graph.clone(),
        digest: source_digest(manifest),
        graph_source: Some(built.source.published_label().to_string()),
        root: manifest.project_root.clone(),
        files: manifest
            .entries
            .iter()
            .map(|(path, entry)| {
                (
                    path.to_string_lossy().replace('\\', "/"),
                    entry.content_hash.clone(),
                )
            })
            .collect(),
    })
}

/// The pack of a request over the project's graph.
///
/// Inside a session the graph and the ranking statistics are the ones the
/// session holds for the snapshot, for as long as the tree has not changed;
/// without one, both are decided for this call alone. The answer is the same
/// either way.
pub fn pack(environment: &GoalEnvironment, input: &PackInput) -> Result<GoalPack, String> {
    let GoalEnvironment {
        workspace,
        session,
        cancellation,
        ..
    } = *environment;
    let intent = input
        .intent
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let scope = scope_of(input)?;
    let adaptive = adaptive_of(input, scope.is_some(), cancellation.cloned())?;
    if scope.is_none() && input.symbols.is_empty() && intent.is_none() {
        return Err(
            "a pack needs at least one symbol, an intent or a change scope: pass `symbols`, \
             `intent` or `change_scope`."
                .to_string(),
        );
    }
    let max_tokens = input.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS);
    if max_tokens > MAX_TOKENS_LIMIT {
        return Err(format!(
            "`max_tokens` is {max_tokens} and the most a pack can be asked for is {MAX_TOKENS_LIMIT}."
        ));
    }
    let measure: Box<dyn crate::application::context_pack::TokenMeasure> = match input
        .tokenizer
        .as_deref()
    {
        None => Box::new(Utf8UpperBound),
        Some(name) => measure_named(name).ok_or_else(|| {
            format!(
                "`{name}` is not a tokenizer this build ships: the one it ships is `lexical-v1`."
            )
        })?,
    };

    let change = scope
        .as_ref()
        .map(|scope| read_change(workspace, scope))
        .transpose()?;
    let token_scope = match (&change, &adaptive) {
        (Some(change), _) => ChangeBytes::digest(change),
        (None, Some(adaptive)) => token_scope_of(adaptive, input),
        (None, None) => String::new(),
    };

    let built = environment.graph()?;
    let snapshot = snapshot_of(&built.graph)?;
    let one_call = RankingStatsCache::default();
    let relevance = IdfRelevance {
        graph: &snapshot.graph,
        stats: session.map_or(&one_call, |session| session.ranking_stats()),
    };
    let sources = WorkspaceSources {
        root: &snapshot.root,
    };
    let service = ContextPackService {
        snapshot: &snapshot,
        relevance: &relevance,
        sources: &sources,
        declarations: &TreeSitterDeclarations,
        measure: measure.as_ref(),
        token_scope: &token_scope,
    };
    #[cfg(feature = "evidence-kernel")]
    if let Some(base) = &input.delta {
        return pack_delta(
            &service,
            &snapshot,
            base,
            input,
            intent,
            adaptive.as_ref(),
            measure.as_ref(),
            change.as_ref(),
            max_tokens,
            workspace,
            &built.graph,
        );
    }
    #[cfg(feature = "evidence-kernel")]
    let turn_inputs = input.delta_session.as_ref().map(|session| {
        inputs_of(
            session,
            input,
            intent,
            adaptive.as_ref(),
            measure.as_ref(),
            &snapshot,
        )
    });
    let coverage = CoverageInfo::of(&built.graph.coverage);
    let pending = pending_of(&coverage.pending_references);
    let (built_pack, change_report) = match (&scope, &change) {
        (Some(scope), Some(change)) => {
            let ChangePack { page, report } = build_change(
                &service,
                scope,
                change,
                &pending,
                input.continuation_token.as_deref(),
                max_tokens,
            )
            .map_err(|error| error.to_string())?;
            (page, Some(report))
        }
        _ => {
            let page = service
                .build(&PackRequest {
                    selection: SelectionRequest {
                        anchors: input.symbols.clone(),
                        intent: intent.map(str::to_string),
                        hot_paths: 0,
                    },
                    max_tokens,
                    continuation: input.continuation_token.clone(),
                    adaptive,
                })
                .map_err(|error| error.to_string())?;
            (page, None)
        }
    };

    #[cfg(feature = "evidence-kernel")]
    let state = turn_inputs.map(|inputs| ContextDelta::from_items(&inputs, &built_pack.items));
    let coverage = PackCoverage::bounded(coverage);
    let change_partial = change_report.as_ref().is_some_and(ChangeReport::is_partial);
    let walk_unfinished = built_pack
        .adaptive
        .as_ref()
        .is_some_and(|report| !expansion_finished(report.expansion.status));
    let partial = built_pack.omitted > 0
        || !built_pack.ambiguities.is_empty()
        || !built_pack.unresolved.is_empty()
        || change_partial
        || walk_unfinished;
    let navigation = navigation_of(
        &built_pack.items,
        &snapshot.graph,
        &OpenGaps {
            remaining: built_pack.remaining,
            refused: built_pack.refused,
            ambiguous: built_pack.ambiguities.len(),
            unresolved: built_pack.unresolved.len(),
            change_partial,
            walk_unfinished,
            graph_status: coverage.status.clone(),
            graph_pending: coverage.pending_references_total,
        },
    );
    let status = if partial || coverage.status != "complete" {
        "partial"
    } else {
        "unknown"
    };
    let mut summary = format!(
        "{} of {} candidate(s) within {} token(s) ({}); {} omitted.",
        built_pack.items.len(),
        built_pack.candidates,
        built_pack.budget.limit,
        measure_label(&built_pack.budget.used.kind),
        built_pack.omitted
    );
    if let Some(change) = &change_report {
        summary = format!(
            "{} change: {} file(s), {} changed symbol(s), {} gap(s) not known; {summary}",
            change.scope,
            change.files_total,
            change.symbols.len(),
            change.gaps_total
        );
    }
    if let Some(report) = &built_pack.adaptive {
        summary = format!(
            "mode {}, expansion {}: {summary}",
            report.policy.mode.map_or("custom", |mode| mode.code()),
            report.expansion.status.code()
        );
    }
    let retrieval = match &built_pack.adaptive {
        Some(_) => "anchors, name relevance (IDF), a walk of the graph with personalized \
                    PageRank, proximity and impact, ordered by value per token without repeats"
            .to_string(),
        None => "anchors, name relevance (IDF) and direct relations".to_string(),
    };
    let truncated = built_pack.remaining > 0;
    let truncation_reason = truncated.then(|| {
        if built_pack.continuation_token.is_some() {
            "budget"
        } else {
            "budget_too_small"
        }
        .to_string()
    });
    Ok(GoalPack {
        summary,
        schema_version: "cognicode.goal.pack/v1".to_string(),
        goal: "pack".to_string(),
        status: status.to_string(),
        selection: SelectionReport {
            delivered: built_pack.items.len(),
            candidates: built_pack.candidates,
            partial,
            retrieval,
        },
        semantic_coverage: SemanticCoverage {
            assessed: false,
            note: "nothing assessed whether the selection is everything relevant to the \
                   request; it is a selection by identity, name weight and direct relation"
                .to_string(),
        },
        snapshot: SnapshotInfo {
            digest: snapshot.digest.clone(),
            files: snapshot.files.len(),
        },
        omissions: built_pack.omissions,
        omitted: built_pack.omitted,
        remaining: built_pack.remaining,
        refused: built_pack.refused,
        offset: built_pack.offset,
        truncated,
        truncation_reason,
        continuation_token: built_pack.continuation_token,
        ambiguities: built_pack.ambiguities,
        unresolved: built_pack.unresolved,
        budget: built_pack.budget,
        items: built_pack.items,
        navigation,
        coverage,
        basis: graph_basis(workspace, &built.graph),
        change: change_report,
        adaptive: built_pack.adaptive,
        response_budget: ResponseBudgetReport {
            limit_bytes: input
                .max_response_bytes
                .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES),
            used_bytes: 0,
            scope: "serialized_goal_pack".to_string(),
        },
        #[cfg(feature = "evidence-kernel")]
        delta: None,
        #[cfg(feature = "evidence-kernel")]
        state,
    })
}

/// The answer of a pack that carries a delta: what changed since the pack
/// the session holds.
///
/// The pack is not built again: the session holds what it was given, and
/// the delta says which of those items still hold, which travel again and
/// which are gone. The items that travel are read from the tree as it is
/// now, and only the files the change touched are read.
#[cfg(feature = "evidence-kernel")]
#[allow(clippy::too_many_arguments)]
fn pack_delta(
    service: &ContextPackService<'_>,
    snapshot: &SnapshotView,
    base: &ContextDelta,
    input: &PackInput,
    intent: Option<&str>,
    adaptive: Option<&Adaptive>,
    measure: &dyn TokenMeasure,
    change: Option<&ChangeBytes>,
    max_tokens: u64,
    workspace: &Path,
    built: &ProjectGraph,
) -> Result<GoalPack, String> {
    let Some(change) = change else {
        return Err(
            "a delta answers the change it is about: pass `change_scope` with it.".to_string(),
        );
    };
    let seed = derive(change, snapshot, service.declarations);
    let session = input
        .delta_session
        .clone()
        .unwrap_or_else(|| base.session.clone());
    let head = inputs_of(&session, input, intent, adaptive, measure, snapshot);
    let (report, items) = build_delta(service, base, &head, &seed, &focus_terms(intent))?;
    let used = measure.measure(&report.text);
    let verified = used.kind.bounds_the_real_count() && used.tokens <= max_tokens;
    let coverage = CoverageInfo::of(&built.coverage);
    let navigation = navigation_of(
        &items,
        &snapshot.graph,
        &OpenGaps {
            remaining: 0,
            refused: 0,
            ambiguous: 0,
            unresolved: 0,
            change_partial: !report.notes.is_empty(),
            walk_unfinished: false,
            graph_status: coverage.status.clone(),
            graph_pending: coverage.pending_references.len(),
        },
    );
    Ok(GoalPack {
        summary: report.summary.clone(),
        schema_version: "cognicode.goal.pack/v1".to_string(),
        goal: "pack".to_string(),
        status: report.status.clone(),
        selection: SelectionReport {
            delivered: items.len(),
            candidates: report.state.items.len(),
            partial: !report.notes.is_empty(),
            retrieval: "the read scope of the session, resolved against the facts the change \
                        holds"
                .to_string(),
        },
        semantic_coverage: SemanticCoverage {
            assessed: false,
            note: "nothing assessed whether the items of the session are everything relevant; \
                   the delta says what changed for the items the session holds"
                .to_string(),
        },
        snapshot: SnapshotInfo {
            digest: snapshot.digest.clone(),
            files: snapshot.files.len(),
        },
        omissions: Vec::new(),
        omitted: 0,
        remaining: 0,
        refused: 0,
        offset: 0,
        truncated: false,
        truncation_reason: None,
        continuation_token: None,
        ambiguities: Vec::new(),
        unresolved: Vec::new(),
        budget: BudgetReport {
            limit: max_tokens,
            used,
            scope: "rendered_text".to_string(),
            verified,
        },
        items,
        navigation,
        coverage: PackCoverage::bounded(coverage),
        basis: graph_basis(workspace, built),
        change: None,
        adaptive: None,
        response_budget: ResponseBudgetReport {
            limit_bytes: input
                .max_response_bytes
                .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES),
            used_bytes: 0,
            scope: "serialized_goal_pack".to_string(),
        },
        delta: Some(report),
        state: None,
    })
}

/// The inputs of a turn: the session, the request and the digests of
/// everything the turn depends on.
///
/// The same shape describes the turn that holds a pack and the turn that
/// asks for a delta: a delta is the difference between two of them.
#[cfg(feature = "evidence-kernel")]
fn inputs_of(
    session: &str,
    input: &PackInput,
    intent: Option<&str>,
    adaptive: Option<&Adaptive>,
    measure: &dyn TokenMeasure,
    snapshot: &SnapshotView,
) -> DeltaInputs {
    DeltaInputs {
        session: session.to_string(),
        anchors: input.symbols.clone(),
        snapshot: snapshot.digest.clone(),
        analyzer: ANALYZER_SOURCE_DIGEST.to_string(),
        measure: measure_label(&measure.measure("").kind),
        policy: policy_of(adaptive),
        focus: focus_digest(intent),
        detail: detail_of(input, adaptive),
    }
}

/// The identity of the expansion policy a turn was built with.
///
/// The policy decides how much of each symbol is shown, so a pack built
/// under another policy shows other things: the delta compares the two and
/// invalidates what the policy shaped.
#[cfg(feature = "evidence-kernel")]
fn policy_of(adaptive: Option<&Adaptive>) -> String {
    match adaptive {
        Some(adaptive) => format!(
            "{}:{}:{}",
            adaptive.policy.version,
            adaptive.policy.mode.map_or("custom", |mode| mode.code()),
            adaptive
                .policy
                .detail_override
                .map_or("auto", |detail| detail.code())
        ),
        None => format!("{}:plain", crate::application::context_pack::POLICY_VERSION),
    }
}

/// The level an item is shown at when no other level was planned.
#[cfg(feature = "evidence-kernel")]
fn detail_of(input: &PackInput, adaptive: Option<&Adaptive>) -> Detail {
    match input.detail.as_deref() {
        Some(word) => word.parse().unwrap_or(Detail::Signature),
        None => adaptive
            .and_then(|adaptive| adaptive.policy.detail_override)
            .unwrap_or(Detail::Signature),
    }
}

/// Whether the walk of the graph did what it was asked: it went all the way,
/// or the request did not need it. A walk that a bound stopped, that was
/// cancelled or that found no relation to follow leaves the selection short
/// of what the graph could have said.
fn expansion_finished(status: ExpansionStatus) -> bool {
    matches!(
        status,
        ExpansionStatus::Expanded | ExpansionStatus::Abstained
    )
}

fn measure_label(kind: &MeasureKind) -> String {
    crate::application::context_pack::service::measure_label(kind)
}

/// The implementation of the goal: reads its arguments and returns its answer.
pub fn run(ctx: &GoalEnvironment, arguments: &Value) -> Result<Value, String> {
    let input: PackInput = serde_json::from_value(arguments.clone())
        .map_err(|error| format!("the arguments of the goal `pack` are not valid: {error}"))?;
    let limit = input
        .max_response_bytes
        .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
    let answer = pack(ctx, &input)?;
    let value = serde_json::to_value(answer)
        .map_err(|error| format!("the answer of the goal `pack` is not serialisable: {error}"))?;
    bounded_response(value, limit)
}

/// The answer bounded by its own measured size.
///
/// `used_bytes` is part of the payload it measures, so the size is written
/// and re-measured until the number describes the bytes it lives in.
fn bounded_response(mut value: Value, limit: usize) -> Result<Value, String> {
    loop {
        let serialized = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
        let used = serialized.len();
        if value["response_budget"]["used_bytes"].as_u64() == Some(used as u64) {
            if used > limit {
                return Err(format!(
                    "the pack response is {used} bytes, over its max_response_bytes of {limit}: \
                     raise `max_response_bytes` or lower `max_tokens`; no response is returned"
                ));
            }
            return Ok(value);
        }
        value["response_budget"]["used_bytes"] = Value::from(used);
    }
}

/// The answer of the goal `pack` as text.
///
/// The text is the one the budget was measured on: the same renderer, over
/// the same items.
pub fn render(answer: &Value) -> String {
    let pack: GoalPack = serde_json::from_value(answer.clone())
        .expect("the answer of the goal `pack` is the answer its own type describes");
    #[cfg(feature = "evidence-kernel")]
    if let Some(delta) = &pack.delta {
        // The text of a delta is the text the budget was measured on.
        return delta.text.clone();
    }
    let notes: Vec<String> = pack
        .adaptive
        .iter()
        .flat_map(AdaptiveReport::notes)
        .chain(pack.change.iter().flat_map(|change| change.notes.clone()))
        .collect();
    render_with_notes(
        &RenderView {
            snapshot_digest: &pack.snapshot.digest,
            items: &pack.items,
            remaining: pack.remaining,
            refused: pack.refused,
            continuation: pack.continuation_token.as_deref(),
        },
        &notes,
    )
}

pub mod adaptive;
pub mod change;
#[cfg(feature = "evidence-kernel")]
mod delta;
pub mod navigation;

#[cfg(test)]
mod change_tests;
#[cfg(all(test, feature = "evidence-kernel"))]
mod delta_tests;
#[cfg(test)]
mod navigation_tests;
#[cfg(test)]
pub mod tests;
