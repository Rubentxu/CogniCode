//! The delta of a pack: what a session receives when the tree changed.
//!
//! The adapter is the border of the delta: it reads the change, resolves it
//! against the read scope of the session and hands the decision to the
//! application layer, which owns it. Nothing here decides what is kept: the
//! decision is the one the application layer takes from the read scope, and
//! the evidence of the head is asked only about the files the change
//! touched.
//!
//! ## What the answer says
//!
//! - `unchanged` names the items that still hold: the **cacheable prefix**
//!   the session already has.
//! - `changed` and `added` name the items that travel again, with the
//!   reason of each: the **volatile delta**.
//! - `removed` names the items the session must forget.
//! - `state` is what the session holds now, and it is what the caller passes
//!   back to ask for the next delta.
//!
//! The state holds identities and digests. It holds no prompt, no message
//! and no path outside the request's scope.

use std::cell::RefCell;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::application::change_tracking::read_scope::{ChangedFacts, ScopedRead};
use crate::application::context_pack::change::seed::ChangeSeed;
use crate::application::context_pack::delta::{
    ContextDelta, DeclarationsEvidence, DeltaDecision, DeltaInputs, DeltaPlan, FileDigestEvidence,
    HeadDeclaration, HeadEvidence, plan_delta, render_delta,
};
use crate::application::context_pack::policy::Detail;
use crate::application::context_pack::projection::{ProjectionOutcome, decide};
use crate::application::context_pack::selection::{Candidate, Reason};
use crate::application::context_pack::service::{ContextPackService, PackItem, SourceCache};
use crate::domain::aggregates::call_graph::CallGraph;
use crate::interface::hateoas::{FACT_LEVELS, INFERRED_LEVELS, LEVELS};

/// The schema of the answer of a delta.
pub const DELTA_ANSWER_SCHEMA: &str = "cognicode.goal.delta/v1";

/// The reasons of a changed file that mean the change there is not known.
///
/// A file that was deleted, or that the snapshot does not hold, is a known
/// state: the session holds nothing of it, or the head does not hold it
/// any more. A file whose change could not be read is not known, and the
/// scopes cannot be proven against it.
const UNKNOWN_CHANGE: [&str; 3] = ["snapshot_differs", "unknown_change", "unreadable"];

/// One item of a delta, as the answer names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeltaItemRef {
    /// The identity of the symbol.
    pub id: String,
    /// The declared name.
    pub name: String,
    /// The file that declares it.
    pub file: String,
    /// Why the delta says what it says about the item.
    pub reason: String,
}

/// What of the pack the session holds survives the change: the projection
/// above the symbols.
///
/// A pack publishes a ladder of levels above the symbols it delivered. This
/// report says what happens to that ladder when the tree changes: it is
/// **preserved** when the declarations the session holds did not change and
/// the change could be tied to the snapshot the pack was computed over, it
/// is **recomputed** when a declaration changed, was renamed or is gone,
/// and it is **invalidated** when the evidence is not known —nothing is
/// ever published as preserved on evidence nobody can prove.
///
/// The report names what was preserved and what was recomputed, and it
/// names the levels: the two upper ones are inferences of the graph and
/// keep saying so, and the three lower ones are facts of the code and are
/// read again from the head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GoalProjection {
    /// `preserved`, `recomputed` or `invalidated`.
    pub outcome: String,
    /// Why: `unchanged`, `body_changed`, `signature_changed`,
    /// `declaration_removed`, `file_removed`, `not_comparable`,
    /// `provenance_unknown` or `evidence_unknown`.
    pub reason: String,
    /// The identities of the symbols whose projection survives.
    pub preserved: Vec<String>,
    /// The identities of the symbols whose projection must be built again.
    pub recomputed: Vec<String>,
    /// The levels that survive: the two upper ones, which are inferences of
    /// the graph and not facts of the code.
    pub preserved_levels: Vec<String>,
    /// The levels that are read again from the head: the three lower ones,
    /// which are facts of the code.
    pub recomputed_levels: Vec<String>,
    /// Whether the projection describes another snapshot: it is a result of
    /// the snapshot the session held, so it is stale until the session is
    /// revalidated against the head.
    pub stale: bool,
    /// What the answer says about it, in words.
    pub detail: String,
}

/// The answer of a delta: what changed since the pack the session holds.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GoalDelta {
    /// One line that sums the answer up.
    pub summary: String,
    /// The version of the schema of this answer.
    pub schema_version: String,
    /// The goal that answers.
    pub goal: String,
    /// `partial` when something of the change is not known, `unknown`
    /// otherwise: the delta never claims that the change was fully
    /// understood.
    pub status: String,
    /// The session the delta belongs to.
    pub session: String,
    /// The digest of the snapshot the session held.
    pub base_snapshot: String,
    /// The digest of the snapshot the delta was computed over.
    pub head_snapshot: String,
    /// The items that did not change: the prefix the session already holds.
    pub unchanged: Vec<DeltaItemRef>,
    /// The items that changed and travel again.
    pub changed: Vec<DeltaItemRef>,
    /// The declarations the change added.
    pub added: Vec<DeltaItemRef>,
    /// The items the session must forget.
    pub removed: Vec<DeltaItemRef>,
    /// What of the projection above the symbols survives the change: what
    /// was preserved, what was recomputed and why. Present when the delta
    /// was computed over a change; absent in an answer written before the
    /// projection was published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<GoalProjection>,
    /// The state the session holds now: the state to pass back.
    pub state: ContextDelta,
    /// What is not known.
    pub notes: Vec<String>,
    /// The text of the delta: the cacheable prefix and the volatile delta
    /// apart.
    pub text: String,
    /// What this answer is and is not.
    pub advisory: String,
}

/// What the head holds: the files of the snapshot and what they declare.
///
/// The files are read once, and only the ones the change touched: the work
/// is proportional to the change and not to the size of the project.
struct Head<'a> {
    service: &'a ContextPackService<'a>,
    focus: Vec<String>,
    sources: RefCell<SourceCache>,
    declarations: RefCell<HashMap<(String, Detail), DeclarationsEvidence>>,
}

impl HeadEvidence for Head<'_> {
    fn file_digest(&self, path: &str) -> FileDigestEvidence {
        // The snapshot is the census of the head's files: a path it does
        // not hold is a known absence, not an omission.
        match self.service.snapshot.files.get(path) {
            Some(digest) => FileDigestEvidence::Present(format!("sha256:{digest}")),
            None => FileDigestEvidence::Absent,
        }
    }

    fn declarations(&self, path: &str, detail: Detail) -> DeclarationsEvidence {
        let key = (path.to_string(), detail);
        if let Some(found) = self.declarations.borrow().get(&key) {
            return found.clone();
        }
        let mut found = Vec::new();
        // A symbol of this file that cannot be delivered makes the whole
        // reading unavailable: what was delivered is a partial census,
        // and a partial census proves no absence.
        let mut complete = true;
        for (id, symbol) in self.service.snapshot.graph.symbol_ids() {
            let relative = self.service.snapshot.relative(symbol.location().file());
            if relative != path {
                continue;
            }
            let candidate = Candidate {
                id: id.clone(),
                reason: Reason::Anchor,
                score: 0.0,
            };
            match self.service.item_at(
                &candidate,
                detail,
                &self.focus,
                &mut self.sources.borrow_mut(),
            ) {
                Ok(item) => found.push(HeadDeclaration {
                    name: symbol.name().to_string(),
                    item,
                }),
                Err(_) => complete = false,
            }
        }
        if !complete {
            let evidence = DeclarationsEvidence::Unavailable;
            self.declarations.borrow_mut().insert(key, evidence.clone());
            return evidence;
        }
        // Homonyms share a name: the positional locator breaks the tie
        // for ordering only, so the order the core matches over is the
        // same on every run. The locator never proves which declaration
        // stands in the head; that is the core's continuity question.
        found.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.item.id.cmp(&right.item.id))
        });
        let evidence = DeclarationsEvidence::Known(found);
        self.declarations.borrow_mut().insert(key, evidence.clone());
        evidence
    }
}

/// The facts the change holds, at the granularity the read scope speaks.
///
/// A change the facts cannot express is escalated: the scope of every item
/// is then unprovable, and nothing is reported as unchanged.
fn facts_of(seed: &ChangeSeed, graph: &CallGraph) -> ChangedFacts {
    let scopes = seed.seeds.iter().map(|symbol| ScopedRead {
        path: symbol.file.clone(),
        symbol: graph
            .get_symbol(&symbol.id)
            .map(|symbol| symbol.name().to_string()),
    });
    let mut facts = ChangedFacts::from_changed_scopes(scopes);
    for file in &seed.files {
        let reason = file.reason.as_deref().unwrap_or("");
        if file.state != "mapped" && UNKNOWN_CHANGE.contains(&reason) {
            facts.escalate(&file.path);
        }
    }
    if seed.files_not_read > 0 {
        facts.mark_incomplete();
    }
    facts
}

/// Builds the delta of a session over a change.
///
/// The base is the state the session holds, the head is the turn that asks
/// and the seed is what the change says about the tree. The answer carries
/// the items that travel again, so the caller can deliver them.
pub(super) fn build(
    service: &ContextPackService<'_>,
    base: &ContextDelta,
    head: &DeltaInputs,
    seed: &ChangeSeed,
    focus: &[String],
) -> Result<(GoalDelta, Vec<PackItem>), String> {
    let facts = facts_of(seed, &service.snapshot.graph);
    let evidence = Head {
        service,
        focus: focus.to_vec(),
        sources: RefCell::new(SourceCache::default()),
        declarations: RefCell::new(HashMap::new()),
    };
    let plan = plan_delta(base, head, &facts, &evidence).map_err(|error| error.to_string())?;
    let state = base.next(head, &plan);
    let text = render_delta(&plan);
    let mut unchanged = Vec::new();
    let mut changed = Vec::new();
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut items = Vec::new();
    for outcome in &plan.outcomes {
        let reference = DeltaItemRef {
            id: outcome.id.clone(),
            name: outcome.name.clone(),
            file: outcome.file.clone(),
            reason: outcome.reason.code().to_string(),
        };
        match outcome.decision {
            DeltaDecision::Reuse => unchanged.push(reference),
            DeltaDecision::Recompute => {
                // Only a delivered body is changed content. A recompute
                // without an item is pending: it is named in the notes,
                // not counted as changed, and the state keeps the old
                // identity (`next` does not advance on it).
                if let Some(item) = &outcome.item {
                    changed.push(reference);
                    items.push(item.clone());
                }
            }
            DeltaDecision::Add => {
                added.push(reference);
                if let Some(item) = &outcome.item {
                    items.push(item.clone());
                }
            }
            DeltaDecision::Drop => removed.push(reference),
        }
    }
    let notes = notes_of(seed, &plan);
    let status = if notes.is_empty() {
        "unknown"
    } else {
        "partial"
    };
    let summary = format!(
        "{} item(s) unchanged, {} changed, {} added, {} removed over {} file(s).",
        unchanged.len(),
        changed.len(),
        added.len(),
        removed.len(),
        seed.files.len()
    );
    let projection = projection_of(base, &plan, seed);
    Ok((
        GoalDelta {
            summary,
            schema_version: DELTA_ANSWER_SCHEMA.to_string(),
            goal: "pack".to_string(),
            status: status.to_string(),
            session: plan.session.clone(),
            base_snapshot: plan.base_snapshot.clone(),
            head_snapshot: plan.head_snapshot.clone(),
            unchanged,
            changed,
            added,
            removed,
            projection: Some(projection),
            state,
            notes,
            text,
            advisory: "the difference between the pack the session holds and the tree as it is \
                       now: the items that still hold are not sent again, the items that changed \
                       are sent with the reason of the change, and the declarations that are new \
                       are sent; it is not an impact analysis, a verification or a gate decision, \
                       and what it lists as not known is not known"
                .to_string(),
        },
        items,
    ))
}

/// What the projection above the symbols does over the change.
///
/// The decision is the one the application owns; this only says it in the
/// words of the answer: the levels that survive, the levels that are read
/// again from the head, and the fact that the projection describes the
/// snapshot the session held, so it is stale until the session is
/// revalidated against the head.
fn projection_of(base: &ContextDelta, plan: &DeltaPlan, seed: &ChangeSeed) -> GoalProjection {
    let report = decide(base, plan, seed);
    let (preserved_levels, recomputed_levels) = if report.outcome == ProjectionOutcome::Preserved {
        (
            INFERRED_LEVELS
                .iter()
                .map(|level| level.to_string())
                .collect(),
            FACT_LEVELS.iter().map(|level| level.to_string()).collect(),
        )
    } else {
        (
            Vec::new(),
            LEVELS.iter().map(|level| level.to_string()).collect(),
        )
    };
    GoalProjection {
        outcome: report.outcome.code().to_string(),
        reason: report.reason.code().to_string(),
        preserved: report.preserved,
        recomputed: report.recomputed,
        preserved_levels,
        recomputed_levels,
        stale: plan.base_snapshot != plan.head_snapshot,
        detail: report.detail,
    }
}

/// What the change could not say.
fn notes_of(
    seed: &ChangeSeed,
    plan: &crate::application::context_pack::delta::DeltaPlan,
) -> Vec<String> {
    let mut notes = Vec::new();
    if seed.files_not_read > 0 {
        notes.push(format!(
            "{} changed file(s) were past the bound and were not read",
            seed.files_not_read
        ));
    }
    for file in &seed.files {
        if file.state != "mapped" {
            notes.push(format!(
                "{}: {} ({})",
                file.path,
                file.reason.as_deref().unwrap_or("unknown"),
                file.change
            ));
        }
    }
    let unknown = plan
        .outcomes
        .iter()
        .filter(|outcome| {
            matches!(
                outcome.reason,
                crate::application::context_pack::delta::DeltaReason::UnknownEvidence { .. }
            )
        })
        .count();
    if unknown > 0 {
        notes.push(format!(
            "{unknown} item(s) were recomputed because the change could not be proven not to \
             touch them"
        ));
    }
    let pending = plan
        .outcomes
        .iter()
        .filter(|outcome| outcome.decision == DeltaDecision::Recompute && outcome.item.is_none())
        .count();
    if pending > 0 {
        notes.push(format!(
            "{pending} item(s) are pending recompute without a delivered body: the state keeps \
             the previous identity until the content is delivered under the new one"
        ));
    }
    notes
}
