//! Formal context preparation (AFV-05): the portable capability a
//! consumer such as Guard composes into its own obligations.
//!
//! A preparation resolves a request —`locate`/`edit`/`impact` over
//! anchors and an intent, or a change seed— into identities, facts,
//! contracts the project already declared, and consultive candidates.
//! It reuses the context pack selection and the change selection
//! unchanged: this module annotates what they chose, adds the declared
//! contracts and reaching tests of each seed, and measures the result.
//! It owns no graph, no store and no obligation of its own.
//!
//! ## Provenance and disposition
//!
//! Every candidate and property candidate carries a [`Provenance`]:
//! `contract` when a declared contract is its source, `test` when a
//! marked test is, `docs` when the caller declared the text as
//! documentation, `caller` when the caller named the symbol, and
//! `inference` when the graph relations or the ranker proposed it.
//!
//! The disposition is only ever `declared` or `consultive`. A proposal
//! produced here never becomes a required obligation by itself: a
//! declared contract is a fact the project stated, published as such,
//! and everything inferred stays consultive until a consumer promotes
//! it under its own rules. There is deliberately no third value.
//!
//! ## What is not known is a limitation, not a contract
//!
//! A seed with no declared contract, a contract text that does not
//! parse, a homonym, an empty revision, a cancelled walk: each becomes
//! a [`ChangeGap`] next to the result. Absence of semantics is reported
//! as a limitation; no required contract is invented from a heuristic.
//!
//! ## Budget, paging and detail
//!
//! The preview page is built by the pack service, so the rendered-text
//! budget is the pack's own measurement (exact for a named tokenizer,
//! an upper bound otherwise, unknown when the measure says so). The
//! JSON size is the exact byte count of the serialized formal context,
//! measured to a fixpoint because the count lives inside the payload.
//! Counts are complete over every page; the preview names what it
//! delivered. Detail for one symbol or one property is fetched from
//! the same frozen snapshot by [`ContextPackService::formal_detail`]
//! and [`ContextPackService::property_detail`] — the graph is not
//! rebuilt, and a snapshot other than the prepared one is refused.

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::adaptive::Adaptive;
use super::change::seed::ChangeSeed;
use super::change::select::{ChangeGap, MAX_TESTS_PER_SYMBOL, PendingRef, select_change};
use super::expansion::{ExpansionStatus, Interrupt, NoInterrupt, Stop, WorkBudget};
use super::measure::{MeasureKind, Measured};
use super::policy::{Purpose, SelectionPolicy};
use super::selection::{Candidate, ContextSelection, Reason, Resolution, rank_intent, resolve};
use super::service::{AmbiguousAnchor, BudgetReport, ContextPackService, PackItem, SourceCache};
use crate::application::services::graph_operators::{Relation, Target, TypedQuery, run};
use crate::domain::aggregates::call_graph::{CallGraph, SymbolId};
use crate::domain::verification::{Contract, PROFILE_ID};

/// Where a candidate or a property candidate comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// A contract the project declared (a graph contract relation).
    Contract,
    /// A test the reader marked.
    Test,
    /// Text the caller declared as documentation.
    Docs,
    /// The caller named the symbol.
    Caller,
    /// The ranker or a graph relation proposed it.
    Inference,
}

impl Provenance {
    /// The word the answer publishes.
    pub fn code(self) -> &'static str {
        match self {
            Provenance::Contract => "contract",
            Provenance::Test => "test",
            Provenance::Docs => "docs",
            Provenance::Caller => "caller",
            Provenance::Inference => "inference",
        }
    }
}

/// How binding a candidate or property is. There is no required value:
/// promotion to an obligation is the composing consumer's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    /// Stated by the project: a declared contract or declared text.
    Declared,
    /// Proposed for the reader to weigh; evidence, not an obligation.
    Consultive,
}

impl Disposition {
    /// The word the answer publishes.
    pub fn code(self) -> &'static str {
        match self {
            Disposition::Declared => "declared",
            Disposition::Consultive => "consultive",
        }
    }
}

/// A contract text the caller declares for one symbol, with its source.
///
/// Only `contract` and `docs` sources are accepted: the caller stating
/// where the text came from is what makes it declared rather than
/// invented. A text that does not parse becomes a gap, never a property.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeclaredContractInput {
    /// A symbol id, or a bare name exactly one symbol declares.
    pub symbol: String,
    /// The precondition text, in the AFV-01 scalar contract language.
    pub pre: String,
    /// The postcondition text (`out` is the return value).
    pub post: String,
    /// `contract` or `docs`.
    pub source: Provenance,
}

/// What a preparation is given besides the request itself.
#[derive(Clone)]
pub struct FormalRequest {
    /// The revision the caller means (a commit or snapshot label). Empty
    /// is reported as `revision_unknown`: an ambiguous or unidentified
    /// worktree is a limitation of the preparation, never a guess.
    pub revision: String,
    /// Contract texts the caller declares, each with its source.
    pub declared: Vec<DeclaredContractInput>,
    /// Stops the preparation between seeds and inside the walk.
    pub interrupt: Arc<dyn Interrupt>,
    /// The most bytes the serialized context may hold. `None` sets no
    /// limit; an exceeded limit is a stated gap, not a silent cut.
    pub max_json_bytes: Option<u64>,
}

impl Default for FormalRequest {
    fn default() -> Self {
        Self {
            revision: String::new(),
            declared: Vec::new(),
            interrupt: Arc::new(NoInterrupt),
            max_json_bytes: None,
        }
    }
}

/// One symbol of a formal preparation, with where it came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormalCandidate {
    /// The identity of the symbol, unique in the snapshot.
    pub id: String,
    /// The declared name.
    pub name: String,
    /// The kind, in the domain's word.
    pub kind: String,
    /// The file that declares it.
    pub file: String,
    /// Why it was proposed, in the selection's reason vocabulary.
    pub reason: Reason,
    /// What the reason refers to, when it refers to something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Where the proposal comes from.
    pub provenance: Provenance,
    /// Declared fact or consultive proposal; never an obligation.
    pub disposition: Disposition,
    /// The formal profile this symbol could be checked under when its
    /// declared signature fits it (`rust-scalar-v1`); `None` when it
    /// does not, which is a limitation, not a defect of the symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The score of the source that proposed it.
    pub score: f64,
}

/// One property a consumer such as Guard could compose into an
/// obligation. A property candidate is a claim with its provenance;
/// composing it into an obligation is not this module's decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PropertyCandidate {
    /// The identity of the symbol the property is about.
    pub symbol: String,
    /// The claim, in words: what satisfies what, or what a test reaches.
    pub claim: String,
    /// Where the claim comes from.
    pub provenance: Provenance,
    /// Declared fact or consultive proposal; never an obligation.
    pub disposition: Disposition,
    /// The formal profile the symbol could be checked under, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// What the preview page of a preparation delivered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PreviewReport {
    /// Items in the preview page.
    pub delivered: usize,
    /// Candidates left for a following page.
    pub remaining: usize,
    /// Candidates refused (changed, unreadable, not in the snapshot).
    pub refused: usize,
    /// Candidates this page did not deliver.
    pub omitted: usize,
    /// The token of the next page, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_token: Option<String>,
}

/// The preparation: identities, declared contracts, consultive
/// candidates, complete counts, and both budgets measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormalContext {
    /// The revision the caller declared; empty when they declared none.
    pub revision: String,
    /// The digest of the frozen snapshot the preparation read.
    pub snapshot_digest: String,
    /// `prepared` when nothing is open, `partial` when a gap, ambiguity,
    /// refusal, unfinished walk or budget excess is open, `cancelled`
    /// when the caller stopped the work. `prepared` never claims the
    /// selection is everything relevant.
    pub status: String,
    /// Every candidate over all pages, declared contracts first.
    pub candidates: Vec<FormalCandidate>,
    /// How many candidates there are, over all pages.
    pub candidates_total: usize,
    /// The property candidates a consumer could compose.
    pub properties: Vec<PropertyCandidate>,
    /// Bare names several symbols declare; none was resolved.
    pub ambiguities: Vec<AmbiguousAnchor>,
    /// Anchors that name no symbol of the snapshot.
    pub unresolved: Vec<String>,
    /// What the preparation could not say.
    pub gaps: Vec<ChangeGap>,
    /// What the preview page delivered.
    pub preview: PreviewReport,
    /// The rendered-text budget and its measurement certainty.
    pub text_budget: BudgetReport,
    /// The exact byte count of this serialized context.
    pub json_budget: Measured,
    /// Agent-side calls the preparation cost: one. Each detail fetch
    /// is one more, counted by the caller that makes it.
    pub calls: usize,
    /// What this preparation does not claim, in words.
    pub limitations: Vec<String>,
}

/// Why a detail fetch could not be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormalDetailError {
    /// No candidate or property names that symbol in this preparation.
    UnknownSymbol(String),
    /// No property candidate at that position.
    UnknownProperty(usize),
    /// The service now reads another snapshot than the prepared one.
    StaleSnapshot,
}

impl std::fmt::Display for FormalDetailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FormalDetailError::UnknownSymbol(symbol) => {
                write!(f, "no candidate names `{symbol}` in this preparation")
            }
            FormalDetailError::UnknownProperty(position) => {
                write!(f, "no property candidate at position {position}")
            }
            FormalDetailError::StaleSnapshot => write!(
                f,
                "the snapshot changed since the preparation; prepare the context again"
            ),
        }
    }
}

impl std::error::Error for FormalDetailError {}

/// The detail of one formal candidate: the candidate itself and the
/// pack item read from the frozen snapshot for it.
#[derive(Debug, Clone, PartialEq)]
pub struct FormalDetail {
    /// The candidate as prepared.
    pub candidate: FormalCandidate,
    /// Its evidence at the requested detail.
    pub item: PackItem,
}

/// The limits every preparation publishes about itself.
fn limitations() -> Vec<String> {
    vec![
        "semantic coverage is not assessed: nothing checked that the candidates are \
         everything relevant to the request"
            .to_string(),
        "no candidate or property candidate is a required obligation: promotion is the \
         composing consumer's decision"
            .to_string(),
        "documentation provenance comes only from contract texts the caller declared; \
         no documentation was mined for obligations"
            .to_string(),
    ]
}

/// Provenance and disposition the selection's reason already implies.
fn classify(reason: &Reason) -> (Provenance, Disposition) {
    match reason {
        Reason::ContractOfChange { .. } => (Provenance::Contract, Disposition::Declared),
        Reason::TestOfChange { .. } => (Provenance::Test, Disposition::Consultive),
        Reason::Anchor => (Provenance::Caller, Disposition::Consultive),
        _ => (Provenance::Inference, Disposition::Consultive),
    }
}

/// Whether a declared signature fits the scalar profile: every parameter
/// but `self`, and the return type when present, is an `i32`, `usize` or
/// `bool`. Anything else —no signature, a non-scalar type— fits nothing
/// this preparation can claim, and says so by absence.
fn profile_of(graph: &CallGraph, id: &SymbolId) -> Option<String> {
    let signature = graph.get_symbol(id)?.signature()?;
    let scalar = |name: &str| matches!(name.trim(), "i32" | "usize" | "bool");
    let params_fit = signature.parameters().iter().all(|param| {
        param.name() == "self"
            || param
                .type_annotation()
                .is_some_and(|kind| scalar(kind) || kind.trim().contains("self"))
    });
    let return_fits = signature.return_type().is_none_or(scalar);
    (params_fit && return_fits).then(|| PROFILE_ID.to_string())
}

fn formal_candidate(
    graph: &CallGraph,
    candidate: &Candidate,
    provenance: Provenance,
    disposition: Disposition,
    detail: Option<String>,
) -> Option<FormalCandidate> {
    let symbol = graph.get_symbol(&candidate.id)?;
    Some(FormalCandidate {
        id: candidate.id.to_string(),
        name: symbol.name().to_string(),
        kind: symbol.kind().to_string(),
        file: symbol.location().file().to_string(),
        reason: candidate.reason.clone(),
        detail: detail.or_else(|| candidate.reason.detail()),
        provenance,
        disposition,
        profile: profile_of(graph, &candidate.id),
        score: candidate.score,
    })
}

fn gap(kind: &str, subject: impl Into<String>, detail: impl Into<String>) -> ChangeGap {
    ChangeGap {
        kind: kind.to_string(),
        subject: subject.into(),
        detail: detail.into(),
    }
}

/// The gap an [`Interrupt`] stop becomes, when it fires.
fn stop_gap(stop: Stop) -> ChangeGap {
    match stop {
        Stop::Cancelled => gap(
            "cancelled",
            "preparation",
            "the caller cancelled the preparation: what was gathered is partial, \
             what was not gathered is not known",
        ),
        Stop::DeadlineExceeded => gap(
            "deadline_exceeded",
            "preparation",
            "the time the preparation was given ran out: what was gathered is \
             partial, what was not gathered is not known",
        ),
    }
}

/// The declared contracts of `seed`: the symbols it declares it satisfies.
fn contracts_of(graph: &CallGraph, seed: &SymbolId) -> Vec<(SymbolId, String)> {
    let query = TypedQuery::new(Target::Id(seed.clone()), vec![Relation::Contracts]);
    let Ok(answer) = run(graph, &query, None) else {
        return Vec::new();
    };
    let mut found: Vec<(SymbolId, String)> = answer
        .rows
        .into_iter()
        .map(|row| (row.id, row.via.to_string()))
        .collect();
    found.sort();
    found
}

/// The marked tests that reach `seed`, nearest first, up to the bound the
/// change selection already publishes.
fn tests_of(graph: &CallGraph, seed: &SymbolId) -> Vec<(SymbolId, Vec<SymbolId>)> {
    let mut found: Vec<(SymbolId, Vec<SymbolId>)> = graph
        .find_reaching_paths(seed, 0)
        .into_iter()
        .filter(|(id, _)| graph.get_symbol(id).is_some_and(|symbol| symbol.is_test()))
        .collect();
    found.sort_by(|a, b| a.1.len().cmp(&b.1.len()).then_with(|| a.0.cmp(&b.0)));
    found.truncate(MAX_TESTS_PER_SYMBOL);
    found
}

fn name_of(graph: &CallGraph, id: &SymbolId) -> String {
    graph
        .get_symbol(id)
        .map_or_else(|| id.to_string(), |symbol| symbol.name().to_string())
}

/// The revision gap, when the caller declared none.
fn revision_gap(formal: &FormalRequest, gaps: &mut Vec<ChangeGap>) {
    if formal.revision.is_empty() {
        gaps.push(gap(
            "revision_unknown",
            "preparation",
            "no revision was declared for this preparation: the worktree it refers \
             to is ambiguous, so the snapshot digest below is the only identity \
             the result can claim",
        ));
    }
}

/// Contract texts the caller declared, as property candidates. A symbol
/// several declarations carry, a missing symbol and an unparseable text
/// each become a gap and produce no property: nothing is invented.
fn declared_properties(
    graph: &CallGraph,
    declared: &[DeclaredContractInput],
    candidates: &mut Vec<FormalCandidate>,
    gaps: &mut Vec<ChangeGap>,
) -> Vec<PropertyCandidate> {
    let mut properties = Vec::new();
    for input in declared {
        if !matches!(input.source, Provenance::Contract | Provenance::Docs) {
            gaps.push(gap(
                "invalid_declared_source",
                input.symbol.clone(),
                format!(
                    "a declared contract must state a `contract` or `docs` source, \
                     not `{}`: the text is not admitted as declared",
                    input.source.code()
                ),
            ));
            continue;
        }
        let id = match resolve(graph, &input.symbol) {
            Resolution::Found(id) => id,
            Resolution::Ambiguous(names) => {
                gaps.push(gap(
                    "ambiguous_anchor",
                    input.symbol.clone(),
                    format!(
                        "{} symbols declare that name: the declared contract is not \
                         attached to any of them",
                        names.len()
                    ),
                ));
                continue;
            }
            Resolution::Missing => {
                gaps.push(gap(
                    "unresolved_anchor",
                    input.symbol.clone(),
                    "no symbol of the snapshot carries that name: the declared \
                     contract attaches to nothing",
                ));
                continue;
            }
        };
        match Contract::parse(&input.pre, &input.post) {
            Ok(_) => {
                let claim = format!(
                    "declared {}: pre `{}` post `{}`",
                    input.source.code(),
                    input.pre,
                    input.post
                );
                properties.push(PropertyCandidate {
                    symbol: id.to_string(),
                    claim: claim.clone(),
                    provenance: input.source,
                    disposition: Disposition::Declared,
                    profile: profile_of(graph, &id),
                });
                let detail = Some(claim);
                match candidates
                    .iter_mut()
                    .find(|candidate| candidate.id == id.to_string())
                {
                    Some(found) => {
                        found.provenance = input.source;
                        found.disposition = Disposition::Declared;
                        found.detail = detail;
                    }
                    None => {
                        let raw = Candidate {
                            id: id.clone(),
                            reason: Reason::Anchor,
                            score: 0.0,
                        };
                        if let Some(inserted) = formal_candidate(
                            graph,
                            &raw,
                            input.source,
                            Disposition::Declared,
                            detail,
                        ) {
                            candidates.push(inserted);
                        }
                    }
                }
            }
            Err(error) => gaps.push(gap(
                "contract_unparseable",
                id.to_string(),
                format!(
                    "the declared contract text does not parse ({error}): it is \
                     reported, not admitted as a declared contract"
                ),
            )),
        }
    }
    properties
}

/// The selection the preview page is built over, rebuilt from the final
/// candidates so counts, pages and references describe the same list the
/// preparation publishes.
fn preview_selection(candidates: &[FormalCandidate], base: &ContextSelection) -> ContextSelection {
    ContextSelection {
        candidates: candidates
            .iter()
            .map(|candidate| Candidate {
                id: SymbolId::new(&candidate.id),
                reason: candidate.reason.clone(),
                score: candidate.score,
            })
            .collect(),
        ambiguities: base.ambiguities.clone(),
        unresolved: base.unresolved.clone(),
        plan: base.plan.clone(),
        adaptive: base.adaptive.clone(),
    }
}

/// The ambiguity report of a selection, in published words.
fn ambiguities_of(selection: &ContextSelection) -> Vec<AmbiguousAnchor> {
    selection
        .ambiguities
        .iter()
        .map(|ambiguity| AmbiguousAnchor {
            query: ambiguity.query.clone(),
            candidates: ambiguity
                .candidates
                .iter()
                .map(SymbolId::to_string)
                .collect(),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn finish(
    service: &ContextPackService<'_>,
    formal: &FormalRequest,
    cancelled: bool,
    candidates: Vec<FormalCandidate>,
    properties: Vec<PropertyCandidate>,
    ambiguities: Vec<AmbiguousAnchor>,
    unresolved: Vec<String>,
    gaps: Vec<ChangeGap>,
    base_selection: &ContextSelection,
    max_tokens: u64,
) -> FormalContext {
    let total = candidates.len();
    let preview = service.pack_of(
        &preview_selection(&candidates, base_selection),
        0,
        max_tokens,
    );
    let mut context = FormalContext {
        revision: formal.revision.clone(),
        snapshot_digest: service.snapshot.digest.clone(),
        status: String::new(),
        candidates_total: total,
        candidates,
        properties,
        ambiguities,
        unresolved,
        gaps,
        preview: PreviewReport {
            delivered: preview.items.len(),
            remaining: preview.remaining,
            refused: preview.refused,
            omitted: preview.omitted,
            continuation_token: preview.continuation_token.clone(),
        },
        text_budget: preview.budget.clone(),
        json_budget: Measured {
            tokens: 0,
            kind: MeasureKind::Exact {
                tokenizer: "utf8-bytes-serialized-json".to_string(),
            },
        },
        calls: 1,
        limitations: limitations(),
    };
    // The JSON count lives inside the payload it measures: write it and
    // re-measure until the number describes the bytes it is written in.
    for _ in 0..5 {
        let used = serde_json::to_vec(&context).map_or(0, |bytes| bytes.len() as u64);
        if context.json_budget.tokens == used {
            break;
        }
        context.json_budget.tokens = used;
    }
    if let Some(limit) = formal.max_json_bytes
        && context.json_budget.tokens > limit
    {
        context.gaps.push(gap(
            "json_budget_exceeded",
            "preparation",
            format!(
                "the serialized context is {} bytes, over the declared limit of \
                 {limit}: the budget is reported exceeded, never silently met",
                context.json_budget.tokens
            ),
        ));
        for _ in 0..5 {
            let used = serde_json::to_vec(&context).map_or(0, |bytes| bytes.len() as u64);
            if context.json_budget.tokens == used {
                break;
            }
            context.json_budget.tokens = used;
        }
    }
    let open = !context.gaps.is_empty()
        || !context.ambiguities.is_empty()
        || !context.unresolved.is_empty()
        || context.preview.remaining > 0
        || context.preview.refused > 0;
    context.status = if cancelled {
        "cancelled".to_string()
    } else if open {
        "partial".to_string()
    } else {
        "prepared".to_string()
    };
    context
}

impl ContextPackService<'_> {
    /// Prepares the formal context of a locate request: anchors and an
    /// intent over the frozen snapshot, with the declared contracts and
    /// reaching tests of every seed attached as properties.
    pub fn prepare_formal(
        &self,
        anchors: &[String],
        intent: Option<&str>,
        formal: &FormalRequest,
        max_tokens: u64,
    ) -> FormalContext {
        let graph = &self.snapshot.graph;
        let mut gaps = Vec::new();
        revision_gap(formal, &mut gaps);
        let stopped = formal.interrupt.poll();
        if let Some(stop) = stopped {
            gaps.push(stop_gap(stop));
        }

        let mut anchor_seeds: Vec<SymbolId> = Vec::new();
        for anchor in anchors {
            if let Resolution::Found(id) = resolve(graph, anchor)
                && !anchor_seeds.contains(&id)
            {
                anchor_seeds.push(id);
            }
        }
        let seeds: Vec<SymbolId> = if anchor_seeds.is_empty() {
            intent.map_or_else(Vec::new, |text| {
                rank_intent(graph, self.relevance, text)
                    .into_iter()
                    .take(3)
                    .map(|candidate| candidate.id)
                    .collect()
            })
        } else {
            anchor_seeds.clone()
        };

        let mut policy = SelectionPolicy::for_mode(Purpose::Refactor);
        policy.expansion = super::policy::Expansion::Always;
        let adaptive = Adaptive {
            policy,
            budget: WorkBudget {
                max_visits: super::expansion::DEFAULT_MAX_VISITS,
                interrupt: formal.interrupt.clone(),
            },
        };
        let selection = self.adaptive_selection(
            &super::selection::SelectionRequest {
                anchors: anchors.to_vec(),
                intent: intent.map(str::to_string),
                hot_paths: 0,
            },
            &adaptive,
        );
        let walk_cancelled = selection
            .adaptive
            .as_ref()
            .is_some_and(|report| report.expansion.status == ExpansionStatus::Cancelled);

        let mut candidates: Vec<FormalCandidate> = selection
            .candidates
            .iter()
            .filter_map(|candidate| {
                let (provenance, disposition) = classify(&candidate.reason);
                formal_candidate(graph, candidate, provenance, disposition, None)
            })
            .collect();
        let mut properties =
            declared_properties(graph, &formal.declared, &mut candidates, &mut gaps);
        let declared_for: HashSet<String> = properties
            .iter()
            .map(|property| property.symbol.clone())
            .collect();

        let mut stop_seen = stopped.is_some();
        for seed in &seeds {
            if let Some(stop) = formal.interrupt.poll() {
                if !stop_seen {
                    gaps.push(stop_gap(stop));
                    stop_seen = true;
                }
                break;
            }
            let contracts = contracts_of(graph, seed);
            if anchor_seeds.contains(seed)
                && contracts.is_empty()
                && !declared_for.contains(&seed.to_string())
            {
                gaps.push(gap(
                    "no_declared_contract",
                    seed.as_str(),
                    format!(
                        "no contract is declared for `{}` in the graph or the inputs: \
                         the absence of semantics is a limitation, not a contract",
                        name_of(graph, seed)
                    ),
                ));
            }
            for (contract_id, via) in contracts {
                properties.push(PropertyCandidate {
                    symbol: seed.to_string(),
                    claim: format!(
                        "{} satisfies declared contract {} via {via}",
                        name_of(graph, seed),
                        name_of(graph, &contract_id)
                    ),
                    provenance: Provenance::Contract,
                    disposition: Disposition::Declared,
                    profile: profile_of(graph, seed),
                });
                let detail = Some(format!(
                    "declared contract of {} via {via}",
                    name_of(graph, seed)
                ));
                match candidates
                    .iter_mut()
                    .find(|c| c.id == contract_id.to_string())
                {
                    Some(found) => {
                        found.provenance = Provenance::Contract;
                        found.disposition = Disposition::Declared;
                        found.detail = detail;
                    }
                    None => {
                        let raw = Candidate {
                            id: contract_id,
                            reason: Reason::Proximity {
                                seed: seed.clone(),
                                hops: 1,
                            },
                            score: 0.0,
                        };
                        if let Some(inserted) = formal_candidate(
                            graph,
                            &raw,
                            Provenance::Contract,
                            Disposition::Declared,
                            detail,
                        ) {
                            candidates.push(inserted);
                        }
                    }
                }
            }
            for (test_id, path) in tests_of(graph, seed) {
                properties.push(PropertyCandidate {
                    symbol: seed.to_string(),
                    claim: format!(
                        "test {} reaches {}",
                        name_of(graph, &test_id),
                        name_of(graph, seed)
                    ),
                    provenance: Provenance::Test,
                    disposition: Disposition::Consultive,
                    profile: profile_of(graph, seed),
                });
                match candidates.iter_mut().find(|c| c.id == test_id.to_string()) {
                    Some(found) => {
                        found.reason = Reason::TestOfChange {
                            changed: seed.clone(),
                            path,
                        };
                        found.provenance = Provenance::Test;
                        found.detail = found.reason.detail();
                    }
                    None => {
                        let raw = Candidate {
                            id: test_id,
                            reason: Reason::TestOfChange {
                                changed: seed.clone(),
                                path,
                            },
                            score: 0.0,
                        };
                        if let Some(inserted) = formal_candidate(
                            graph,
                            &raw,
                            Provenance::Test,
                            Disposition::Consultive,
                            None,
                        ) {
                            candidates.push(inserted);
                        }
                    }
                }
            }
        }

        // Declared contracts of the project come first; the relative
        // order inside either group is the selection's own.
        candidates.sort_by_key(|candidate| candidate.disposition != Disposition::Declared);
        let ambiguities = ambiguities_of(&selection);
        let unresolved = selection.unresolved.clone();
        finish(
            self,
            formal,
            stop_seen || walk_cancelled,
            candidates,
            properties,
            ambiguities,
            unresolved,
            gaps,
            &selection,
            max_tokens,
        )
    }

    /// Prepares the formal context of a change: the existing change
    /// selection (changed symbols, their declared contracts, their
    /// consumers when the change is material, and the tests that reach
    /// them), annotated with provenance and measured.
    pub fn prepare_formal_change(
        &self,
        seed: &ChangeSeed,
        pending: &[PendingRef],
        formal: &FormalRequest,
        max_tokens: u64,
    ) -> FormalContext {
        let graph = &self.snapshot.graph;
        let mut gaps = Vec::new();
        revision_gap(formal, &mut gaps);
        let stopped = formal.interrupt.poll();
        if let Some(stop) = stopped {
            gaps.push(stop_gap(stop));
        }
        let selected = select_change(graph, seed, pending);
        gaps.extend(selected.gaps.iter().cloned());

        let mut candidates: Vec<FormalCandidate> = selected
            .selection
            .candidates
            .iter()
            .filter_map(|candidate| {
                let (provenance, disposition) = classify(&candidate.reason);
                formal_candidate(graph, candidate, provenance, disposition, None)
            })
            .collect();

        let mut properties = Vec::new();
        for candidate in &candidates {
            match &candidate.reason {
                Reason::ContractOfChange { changed, edge } => properties.push(PropertyCandidate {
                    symbol: changed.to_string(),
                    claim: format!(
                        "{} satisfies declared contract {} via {edge}",
                        name_of(graph, changed),
                        candidate.name
                    ),
                    provenance: Provenance::Contract,
                    disposition: Disposition::Declared,
                    profile: profile_of(graph, changed),
                }),
                Reason::TestOfChange { changed, .. } => properties.push(PropertyCandidate {
                    symbol: changed.to_string(),
                    claim: format!(
                        "test {} reaches {}",
                        candidate.name,
                        name_of(graph, changed)
                    ),
                    provenance: Provenance::Test,
                    disposition: Disposition::Consultive,
                    profile: profile_of(graph, changed),
                }),
                _ => {}
            }
        }
        let mut declared = declared_properties(graph, &formal.declared, &mut candidates, &mut gaps);
        properties.append(&mut declared);

        for symbol in &selected.symbols {
            if symbol.contracts == 0 && symbol.how != "body" {
                gaps.push(gap(
                    "no_declared_contract",
                    symbol.id.clone(),
                    format!(
                        "no contract is declared for `{}` in the graph or the inputs: \
                         the absence of semantics is a limitation, not a contract",
                        symbol.id
                    ),
                ));
            }
        }

        let ambiguities = ambiguities_of(&selected.selection);
        let unresolved = selected.selection.unresolved.clone();
        finish(
            self,
            formal,
            stopped.is_some(),
            candidates,
            properties,
            ambiguities,
            unresolved,
            gaps,
            &selected.selection,
            max_tokens,
        )
    }

    /// The detail of one prepared candidate, read from the same frozen
    /// snapshot the preparation used. The graph is not rebuilt; a
    /// service over another snapshot is refused.
    pub fn formal_detail(
        &self,
        context: &FormalContext,
        symbol: &str,
        detail: super::policy::Detail,
        cache: &mut SourceCache,
    ) -> Result<FormalDetail, FormalDetailError> {
        if context.snapshot_digest != self.snapshot.digest {
            return Err(FormalDetailError::StaleSnapshot);
        }
        let candidate = context
            .candidates
            .iter()
            .find(|candidate| candidate.id == symbol)
            .ok_or_else(|| FormalDetailError::UnknownSymbol(symbol.to_string()))?;
        let raw = Candidate {
            id: SymbolId::new(&candidate.id),
            reason: candidate.reason.clone(),
            score: candidate.score,
        };
        let item = self.item_at(&raw, detail, &[], cache).map_err(|omission| {
            FormalDetailError::UnknownSymbol(format!("{} ({})", symbol, omission.reason))
        })?;
        Ok(FormalDetail {
            candidate: candidate.clone(),
            item,
        })
    }

    /// The detail of the symbol one property candidate is about.
    pub fn property_detail(
        &self,
        context: &FormalContext,
        property: usize,
        detail: super::policy::Detail,
        cache: &mut SourceCache,
    ) -> Result<FormalDetail, FormalDetailError> {
        let property = context
            .properties
            .get(property)
            .ok_or(FormalDetailError::UnknownProperty(property))?;
        self.formal_detail(context, &property.symbol.clone(), detail, cache)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::context_pack::measure::Utf8UpperBound;
    use crate::application::context_pack::policy::Detail;
    use crate::application::context_pack::ports::{
        DeclarationSpan, NoRelevance, SnapshotView, SourceReader,
    };
    use crate::domain::aggregates::symbol::{FunctionSignature, Parameter, Symbol};
    use crate::domain::findings::digest::sha256_hex;
    use crate::domain::value_objects::{DependencyType, Location, SymbolKind};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    struct StubSources;
    impl SourceReader for StubSources {
        fn read(&self, _relative: &str) -> Result<Vec<u8>, String> {
            Ok(b"fn stub() {}\n".to_vec())
        }
    }

    struct NoDeclarations;
    impl super::super::ports::DeclarationReader for NoDeclarations {
        fn declaration(
            &self,
            _file: &str,
            _source: &str,
            _line: u32,
            _column: u32,
        ) -> Option<DeclarationSpan> {
            None
        }
    }

    #[derive(Debug)]
    struct AlwaysStop;
    impl Interrupt for AlwaysStop {
        fn poll(&self) -> Option<Stop> {
            Some(Stop::Cancelled)
        }
    }

    struct World {
        snapshot: SnapshotView,
        sources: StubSources,
        declarations: NoDeclarations,
        relevance: NoRelevance,
    }

    impl World {
        fn service(&self) -> ContextPackService<'_> {
            ContextPackService {
                snapshot: &self.snapshot,
                relevance: &self.relevance,
                sources: &self.sources,
                declarations: &self.declarations,
                measure: &Utf8UpperBound,
                token_scope: "",
            }
        }

        fn id(&self, name: &str, line: u32) -> SymbolId {
            self.snapshot
                .graph
                .find_by_name(name)
                .into_iter()
                .find(|symbol| symbol.name() == name && symbol.location().line() == line)
                .map(|symbol| SymbolId::new(symbol.fully_qualified_name()))
                .unwrap_or_else(|| panic!("no {name} at line {line}"))
        }
    }

    fn scalar_signature() -> FunctionSignature {
        FunctionSignature::new(
            vec![
                Parameter::new("x", Some("i32".to_string())),
                Parameter::new("flag", Some("bool".to_string())),
            ],
            Some("i32".to_string()),
            false,
        )
    }

    fn world() -> World {
        let mut graph = CallGraph::new();
        let parse = graph.add_symbol(Symbol::new(
            "parse",
            SymbolKind::Function,
            Location::new("src/a.rs", 0, 0),
        ));
        let run = graph.add_symbol(Symbol::new(
            "run",
            SymbolKind::Function,
            Location::new("src/a.rs", 10, 0),
        ));
        let step = graph.add_symbol(
            Symbol::new(
                "step",
                SymbolKind::Function,
                Location::new("src/a.rs", 20, 0),
            )
            .with_signature(scalar_signature()),
        );
        let parse_all = graph.add_symbol(
            Symbol::new(
                "parse_all",
                SymbolKind::Function,
                Location::new("src/c.rs", 0, 0),
            )
            .with_signature(FunctionSignature::new(
                vec![Parameter::new("n", Some("usize".to_string()))],
                Some("usize".to_string()),
                false,
            )),
        );
        let contract = graph.add_symbol(Symbol::new(
            "Parse",
            SymbolKind::Trait,
            Location::new("src/c.rs", 30, 0),
        ));
        let test_run = graph.add_symbol(
            Symbol::new(
                "test_run",
                SymbolKind::Function,
                Location::new("tests/a.rs", 0, 0),
            )
            .mark_as_test(),
        );
        graph.add_symbol(Symbol::new(
            "dup",
            SymbolKind::Function,
            Location::new("src/a.rs", 40, 0),
        ));
        graph.add_symbol(Symbol::new(
            "dup",
            SymbolKind::Function,
            Location::new("src/b.rs", 0, 0),
        ));
        for (from, to) in [(&run, &parse), (&test_run, &run)] {
            graph
                .add_dependency(from, to, DependencyType::Calls)
                .unwrap();
        }
        graph
            .add_dependency(&parse_all, &contract, DependencyType::Inherits)
            .unwrap();
        let _ = step;
        let content = b"fn stub() {}\n".to_vec();
        let hash = sha256_hex(&content);
        let files: BTreeMap<String, String> = ["src/a.rs", "src/b.rs", "src/c.rs", "tests/a.rs"]
            .into_iter()
            .map(|path| (path.to_string(), hash.clone()))
            .collect();
        World {
            snapshot: SnapshotView {
                graph: Arc::new(graph),
                digest: "test-snapshot".to_string(),
                graph_source: Some("test".to_string()),
                root: PathBuf::from("/"),
                files,
            },
            sources: StubSources,
            declarations: NoDeclarations,
            relevance: NoRelevance,
        }
    }

    fn request() -> FormalRequest {
        FormalRequest {
            revision: "rev-1".to_string(),
            ..FormalRequest::default()
        }
    }

    #[test]
    fn a_homonym_is_reported_and_never_resolved() {
        let world = world();
        let context = world
            .service()
            .prepare_formal(&["dup".to_string()], None, &request(), 1500);

        assert_eq!(context.ambiguities.len(), 1);
        assert_eq!(context.ambiguities[0].query, "dup");
        assert_eq!(context.ambiguities[0].candidates.len(), 2);
        assert!(
            context
                .candidates
                .iter()
                .all(|candidate| candidate.name != "dup"),
            "a homonym must not be resolved into a candidate: {:?}",
            context.candidates
        );
        assert_eq!(context.status, "partial");
    }

    #[test]
    fn a_declared_contract_relation_is_declared_and_comes_first() {
        let world = world();
        let seed = world.id("parse_all", 0).to_string();
        let context = world
            .service()
            .prepare_formal(&[seed], None, &request(), 1500);

        let property = context
            .properties
            .iter()
            .find(|property| property.provenance == Provenance::Contract)
            .expect("parse_all declares the Parse contract");
        assert_eq!(property.disposition, Disposition::Declared);
        assert!(property.claim.contains("Parse"), "{}", property.claim);
        let first = &context.candidates[0];
        assert_eq!(first.name, "Parse");
        assert_eq!(first.disposition, Disposition::Declared);
        assert_eq!(first.provenance, Provenance::Contract);
        // Nothing in the preparation is published as a required obligation.
        for candidate in &context.candidates {
            assert!(matches!(
                candidate.disposition,
                Disposition::Declared | Disposition::Consultive
            ));
        }
        for property in &context.properties {
            assert!(matches!(
                property.disposition,
                Disposition::Declared | Disposition::Consultive
            ));
        }
    }

    #[test]
    fn a_docs_declared_contract_parses_into_a_declared_property() {
        let world = world();
        let step = world.id("step", 20).to_string();
        let mut formal = request();
        formal.declared = vec![DeclaredContractInput {
            symbol: "step".to_string(),
            pre: "x > 0".to_string(),
            post: "out >= x".to_string(),
            source: Provenance::Docs,
        }];
        let context = world
            .service()
            .prepare_formal(&[step.clone()], None, &formal, 1500);

        let property = context
            .properties
            .iter()
            .find(|property| property.provenance == Provenance::Docs)
            .expect("the docs-declared text is a declared property");
        assert_eq!(property.symbol, step);
        assert_eq!(property.disposition, Disposition::Declared);
        assert_eq!(property.profile.as_deref(), Some(PROFILE_ID));
        let candidate = context
            .candidates
            .iter()
            .find(|candidate| candidate.id == step)
            .expect("step is a candidate");
        assert_eq!(candidate.provenance, Provenance::Docs);
        assert_eq!(candidate.profile.as_deref(), Some(PROFILE_ID));
        // No seed without a declared contract stays silent.
        assert!(
            context
                .gaps
                .iter()
                .all(|gap| gap.kind != "no_declared_contract")
        );
    }

    #[test]
    fn an_unparseable_declared_contract_is_a_gap_not_a_property() {
        let world = world();
        let step = world.id("step", 20).to_string();
        let mut formal = request();
        formal.declared = vec![DeclaredContractInput {
            symbol: "step".to_string(),
            pre: "x >".to_string(),
            post: "out >= x".to_string(),
            source: Provenance::Docs,
        }];
        let context = world.service().prepare_formal(&[step], None, &formal, 1500);

        assert!(
            context
                .gaps
                .iter()
                .any(|gap| gap.kind == "contract_unparseable")
        );
        assert!(
            context
                .properties
                .iter()
                .all(|p| p.provenance != Provenance::Docs)
        );
        assert!(
            context
                .gaps
                .iter()
                .any(|gap| gap.kind == "no_declared_contract")
        );
    }

    #[test]
    fn cancellation_stops_the_preparation_and_is_named() {
        let world = world();
        let step = world.id("step", 20).to_string();
        let formal = FormalRequest {
            revision: "rev-1".to_string(),
            interrupt: Arc::new(AlwaysStop),
            ..FormalRequest::default()
        };
        let context = world.service().prepare_formal(&[step], None, &formal, 1500);

        assert_eq!(context.status, "cancelled");
        assert!(context.gaps.iter().any(|gap| gap.kind == "cancelled"));
    }

    #[test]
    fn an_undeclared_revision_is_a_partial_context() {
        let world = world();
        let step = world.id("step", 20).to_string();
        let context =
            world
                .service()
                .prepare_formal(&[step], None, &FormalRequest::default(), 1500);

        assert!(
            context
                .gaps
                .iter()
                .any(|gap| gap.kind == "revision_unknown")
        );
        assert_eq!(context.status, "partial");
    }

    #[test]
    fn an_exceeded_json_budget_is_stated_with_both_measures() {
        let world = world();
        let step = world.id("step", 20).to_string();
        let formal = FormalRequest {
            max_json_bytes: Some(10),
            ..request()
        };
        let context = world.service().prepare_formal(&[step], None, &formal, 1500);

        assert!(
            context
                .gaps
                .iter()
                .any(|gap| gap.kind == "json_budget_exceeded")
        );
        assert!(context.json_budget.tokens > 10);
        assert!(context.json_budget.kind.is_exact());
        // The rendered-text measure names its own certainty: the UTF-8
        // upper bound is never published as exact.
        assert!(!context.text_budget.used.kind.is_exact());
        assert!(context.text_budget.used.kind.bounds_the_real_count());
    }

    #[test]
    fn detail_comes_from_the_same_snapshot_by_symbol_and_by_property() {
        let world = world();
        let service = world.service();
        let step = world.id("step", 20).to_string();
        let mut formal = request();
        formal.declared = vec![DeclaredContractInput {
            symbol: "step".to_string(),
            pre: "x > 0".to_string(),
            post: "out >= x".to_string(),
            source: Provenance::Docs,
        }];
        let context = service.prepare_formal(&[step.clone()], None, &formal, 1500);
        let mut cache = SourceCache::default();

        let by_symbol = service
            .formal_detail(&context, &step, Detail::Full, &mut cache)
            .expect("step detail");
        assert_eq!(by_symbol.candidate.id, step);
        assert_eq!(by_symbol.item.id, step);
        assert_eq!(by_symbol.candidate.provenance, Provenance::Docs);

        let position = context
            .properties
            .iter()
            .position(|property| property.provenance == Provenance::Docs)
            .expect("docs property");
        let by_property = service
            .property_detail(&context, position, Detail::Signature, &mut cache)
            .expect("property detail");
        assert_eq!(by_property.item.id, step);

        assert!(matches!(
            service.formal_detail(&context, "src/nope.rs:nope:0", Detail::Full, &mut cache),
            Err(FormalDetailError::UnknownSymbol(_))
        ));
        assert!(matches!(
            service.property_detail(&context, 999, Detail::Full, &mut cache),
            Err(FormalDetailError::UnknownProperty(999))
        ));
    }

    #[test]
    fn detail_on_another_snapshot_is_refused() {
        let world = world();
        let step = world.id("step", 20).to_string();
        let context = world
            .service()
            .prepare_formal(&[step], None, &request(), 1500);
        let mut other_snapshot = world.snapshot.clone();
        other_snapshot.digest = "another-snapshot".to_string();
        let other = ContextPackService {
            snapshot: &other_snapshot,
            relevance: &world.relevance,
            sources: &world.sources,
            declarations: &world.declarations,
            measure: &Utf8UpperBound,
            token_scope: "",
        };
        let mut cache = SourceCache::default();

        assert!(matches!(
            other.formal_detail(
                &context,
                &context.candidates[0].id.clone(),
                Detail::Full,
                &mut cache
            ),
            Err(FormalDetailError::StaleSnapshot)
        ));
    }
}
