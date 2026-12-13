//! The context delta: what a session keeps, and what changes when the tree
//! changes.
//!
//! A session that was given a pack does not receive it again when the tree
//! changes: it receives the **delta** —the items that changed, the items
//! that are gone and the declarations that are new—. The items that did not
//! change keep their identity and their digest, and they are not sent
//! again.
//!
//! ## What decides what is kept
//!
//! The delta is decided by the read scope of the session, not by guessing
//! what changed. The core already knows which places a query read
//! ([`ReadScope`]) and which facts changed ([`ChangedFacts`]), and it
//! already knows when a scope cannot be proven ([`resolve_reads`]). The
//! delta asks that same question, once per item, and obeys the answer:
//!
//! - `Invalidated`: the change touched the place the item was read from, so
//!   the item is recomputed.
//! - `Revalidate`: the scope cannot prove the item still holds —the scope
//!   was truncated, a read was unresolved, a change could not be attributed
//!   —so the item is recomputed. **Uncertainty is never reported as
//!   unchanged.**
//! - `Valid`: the item may be kept, and then the bytes are checked: the
//!   file the item was read from must still hash to what the snapshot
//!   recorded, and the body must still hash to what was delivered.
//!
//! ## What a kept item depends on
//!
//! An item is kept only when everything it was built from still holds:
//!
//! | input | what it invalidates |
//! | --- | --- |
//! | the parser that produced the symbol | every item |
//! | the expansion policy that shaped the body | the items it shaped |
//! | the focus that chose the statements of a slice | the items it shaped |
//! | the tokenizer that bounded the pack | every item |
//! | the bytes of the file | the items of that file |
//! | the body of the declaration | that item |
//!
//! ## The session
//!
//! A delta belongs to one session and to the request that session made. The
//! state keeps the identity of the items, their digests, the anchors of the
//! request and the digests of the inputs —and nothing else: no prompt, no
//! message, no path outside the request's scope. Two sessions with
//! different anchors hold different states, and a request that carries the
//! state of another session is refused.

use serde::{Deserialize, Serialize};

use super::policy::Detail;
use super::render::item_text;
use super::service::{ItemRange, PackItem};
use crate::application::change_tracking::read_scope::{
    ChangedFacts, ReadBreadth, ReadReason, ReadScope, ReadVerdict, ScopedRead, resolve_reads,
};
use crate::domain::findings::digest::sha256_hex;

/// The schema of a published context delta.
pub const DELTA_SCHEMA: &str = "cognicode.context-delta/v1";

/// How many characters of a digest the text of a delta shows.
const DIGEST_PREFIX: usize = 12;

/// The inputs a pack was built from.
///
/// They are the digests of everything the pack depends on, and the identity
/// of the session and of the request that owns it. The same shape describes
/// the base of a delta and its head: a delta is the difference between two
/// of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaInputs {
    /// The session that owns the pack. Two sessions never share one.
    pub session: String,
    /// The anchors of the request: the symbols it named.
    pub anchors: Vec<String>,
    /// The digest of the snapshot the pack was computed over.
    pub snapshot: String,
    /// The digest of the parser that produced the symbols.
    pub analyzer: String,
    /// The tokenizer the budget was measured with.
    pub measure: String,
    /// The expansion policy that shaped the bodies.
    pub policy: String,
    /// The digest of the focus that chose the statements of the slices.
    pub focus: String,
    /// The level an item is shown at when no other level was planned.
    pub detail: Detail,
}

/// One item a session holds.
///
/// The state holds identities and digests, never content: it says what the
/// session was given and what it depends on, so the next turn can say what
/// changed without reading what did not change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeltaItem {
    /// The positional locator of the symbol in the snapshot it was
    /// delivered from: `file:simple-name:line`, the grammar every
    /// producer emits today (`SymbolFqn`).
    ///
    /// A locator is not a revision-stable identity. Equality across two
    /// snapshots says only that a declaration of the same simple name
    /// stands at the same position in both; which declaration it is must
    /// be demonstrated from the census and the held items (see
    /// `match_head`), never assumed from the locator alone. A locator
    /// whose occupant cannot be demonstrated to be this declaration
    /// stays pending: no identity advances on it.
    pub id: String,
    /// The declared name: the place the item was read from.
    pub name: String,
    /// The file that declares it.
    pub file: String,
    /// The digest of the file in the snapshot it was delivered from.
    pub source_digest: String,
    /// The digest of the body that was delivered.
    pub body_digest: String,
    /// The digest of the signature the item was delivered with.
    ///
    /// The body digest covers the signature and the body together, so it
    /// cannot say which of the two changed. This one can: it separates a
    /// signature change from a body change. It is not identity evidence:
    /// homonyms routinely declare identical headers, and a body digest
    /// would be no better —neither hash says *which* declaration stands
    /// in the head, only what text it carries.
    #[serde(default)]
    pub signature_digest: String,
    /// The lines of the declaration, as they were delivered.
    pub range: ItemRange,
    /// The level the body was delivered at.
    pub detail: Detail,
    /// Why the item was in the pack.
    pub reason: String,
    /// What the reason refers to, when it refers to something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_detail: Option<String>,
    /// The score of the source that proposed it.
    pub score: f64,
    /// The expansion policy that shaped the body, when it shaped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    /// The focus that chose the statements of the body, when it chose them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
}

/// What a session keeps between two turns.
///
/// The state is what the caller hands back to get the delta. It holds
/// identities and digests, and nothing that was said: no prompt, no
/// message, and no path outside the request's scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ContextDelta {
    /// The schema this state was written under.
    pub schema: String,
    /// The session that owns this state.
    pub session: String,
    /// The anchors of the request this state was built for.
    pub anchors: Vec<String>,
    /// The digest of the snapshot the items were delivered from.
    pub snapshot: String,
    /// The digest of the parser that produced the symbols.
    pub analyzer: String,
    /// The tokenizer the budget was measured with.
    pub measure: String,
    /// The expansion policy that shaped the bodies.
    pub policy: String,
    /// The digest of the focus that chose the statements of the slices.
    pub focus: String,
    /// The items the session holds, in delivery order.
    pub items: Vec<DeltaItem>,
}

impl ContextDelta {
    /// The state of a session that was given `items`.
    ///
    /// The state is built from what was delivered: the identity of every
    /// item, the digest of the file it was read from and the digest of the
    /// body it delivered. The body itself is not kept —the session has it—.
    pub fn from_items(inputs: &DeltaInputs, items: &[PackItem]) -> Self {
        Self {
            schema: DELTA_SCHEMA.to_string(),
            session: inputs.session.clone(),
            anchors: inputs.anchors.clone(),
            snapshot: inputs.snapshot.clone(),
            analyzer: inputs.analyzer.clone(),
            measure: inputs.measure.clone(),
            policy: inputs.policy.clone(),
            focus: inputs.focus.clone(),
            items: items
                .iter()
                .map(|item| state_item(item, &inputs.policy, &inputs.focus))
                .collect(),
        }
    }

    /// The state the session holds after `plan` was applied.
    ///
    /// The items that did not change are kept as they are, the items that
    /// changed take the identity and the digests of the head, the items that
    /// are gone are forgotten and the declarations the change added are
    /// held from now on.
    pub fn next(&self, head: &DeltaInputs, plan: &DeltaPlan) -> Self {
        let mut items = Vec::new();
        for outcome in &plan.outcomes {
            match outcome.decision {
                DeltaDecision::Reuse => {
                    if let Some(held) = self.held(outcome) {
                        items.push(held.clone());
                    }
                }
                DeltaDecision::Recompute => {
                    let Some(held) = self.held(outcome) else {
                        continue;
                    };
                    // Only a delivered body advances the held item to the
                    // head's identity (digests, policy and focus). A
                    // recompute without an item is pending: the held item
                    // keeps its old identity until content exists under
                    // the new one —invalidation is not the result.
                    if let Some(item) = &outcome.item {
                        items.push(state_item(item, &head.policy, &head.focus));
                    } else {
                        items.push(held.clone());
                    }
                }
                DeltaDecision::Drop => {}
                DeltaDecision::Add => {
                    if let Some(item) = &outcome.item {
                        items.push(state_item(item, &head.policy, &head.focus));
                    }
                }
            }
        }
        // The version (the head's identity) advances only when every
        // recomputed item was delivered. A pending recompute —an outcome
        // without an item— keeps the old identity in the state, so the
        // next turn still sees the invalidation instead of reusing the
        // old content under the new identity.
        let pending = plan
            .outcomes
            .iter()
            .any(|outcome| outcome.decision == DeltaDecision::Recompute && outcome.item.is_none());
        let keep = |head_value: &str, held_value: &str| -> String {
            if pending {
                held_value.to_string()
            } else {
                head_value.to_string()
            }
        };
        Self {
            schema: DELTA_SCHEMA.to_string(),
            session: head.session.clone(),
            anchors: head.anchors.clone(),
            snapshot: keep(&head.snapshot, &self.snapshot),
            analyzer: keep(&head.analyzer, &self.analyzer),
            measure: keep(&head.measure, &self.measure),
            policy: keep(&head.policy, &self.policy),
            focus: keep(&head.focus, &self.focus),
            items,
        }
    }

    /// The item the session holds that an outcome speaks about.
    fn held(&self, outcome: &DeltaOutcome) -> Option<&DeltaItem> {
        self.items
            .iter()
            .find(|held| held.id == outcome.id && held.file == outcome.file)
    }
}

/// What the session holds of one item it was given.
fn state_item(item: &PackItem, policy: &str, focus: &str) -> DeltaItem {
    DeltaItem {
        id: item.id.clone(),
        name: item.name.clone(),
        file: item.file.clone(),
        source_digest: item.source_digest.clone(),
        body_digest: body_digest(item),
        signature_digest: signature_digest(&item.signature),
        range: item.range.clone(),
        detail: item
            .representation
            .as_ref()
            .map_or(Detail::Signature, |shown| shown.level),
        reason: item.reason.clone(),
        reason_detail: item.reason_detail.clone(),
        score: item.score,
        policy: item.representation.as_ref().map(|_| policy.to_string()),
        focus: item
            .representation
            .as_ref()
            .filter(|shown| shown.level == Detail::Slice)
            .map(|_| focus.to_string()),
    }
}

/// A declaration the head holds, with the item it would deliver.
///
/// The name may repeat within a file: two declarations can share a name
/// (homonyms, as two types' `run` methods do) and stay distinct
/// declarations. The id its item carries (`item.id`) is a positional
/// locator (`file:simple-name:line`), never a revision-stable identity,
/// so matching a held item against the head needs more than locator
/// equality: the locator must match exactly one declaration of a known
/// census *and* no other held homonym may be missing from that census,
/// because a displaced sibling can have been recycled onto this
/// locator. The name only groups candidates, and no candidate is ever
/// attributed to a held item by name, by elimination or by order.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadDeclaration {
    /// The declared name.
    pub name: String,
    /// The item the head would deliver for it, at the level asked for.
    pub item: PackItem,
}

/// What the head evidence says about the bytes of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDigestEvidence {
    /// The head holds the file, with this digest.
    Present(String),
    /// The head snapshot does not hold the file: a known absence. Only
    /// this variant proves the file is gone.
    Absent,
    /// The evidence could not read or deliver the file. An omission is
    /// not an absence: it proves nothing either way and must never be
    /// read as a deletion.
    Unavailable,
}

/// What the head evidence says about the declarations of one file.
#[derive(Debug, Clone, PartialEq)]
pub enum DeclarationsEvidence {
    /// The declarations the head holds in the file, shown at the detail
    /// asked for, in name order: a complete census of that file. Only a
    /// known census can prove that a declaration is absent from it.
    Known(Vec<HeadDeclaration>),
    /// The evidence could not deliver the declarations of the file. A
    /// partial or failed reading proves no absence, however few
    /// declarations it managed to produce.
    Unavailable,
}

/// What the head holds, asked only about the files that changed.
///
/// The port is the border: the application decides, the adapter reads. It is
/// asked for a file only when the bytes of that file changed, so the work
/// is proportional to the change and not to the size of the project.
///
/// The port distinguishes a known absence from an omission: declaring a
/// removal requires the former. An adapter that cannot read or deliver a
/// file or its declarations answers [`FileDigestEvidence::Unavailable`] or
/// [`DeclarationsEvidence::Unavailable`], and the delta keeps the
/// uncertainty instead of reporting a deletion nobody proved.
pub trait HeadEvidence {
    /// The digest the head snapshot recorded for `path`, or the known
    /// absence or unavailability of that evidence.
    fn file_digest(&self, path: &str) -> FileDigestEvidence;

    /// The census of the declarations the head holds in `path`, shown at
    /// `detail`, in name order —or their unavailability.
    fn declarations(&self, path: &str, detail: Detail) -> DeclarationsEvidence;
}

/// What happens to one item of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeltaDecision {
    /// The item still holds: it is not sent again.
    Reuse,
    /// The item changed, or cannot be proven to hold: it is sent again.
    Recompute,
    /// The item is gone: the session must forget it.
    Drop,
    /// The declaration is new to the session: it is sent.
    Add,
}

impl DeltaDecision {
    /// The word the delta publishes.
    pub fn code(self) -> &'static str {
        match self {
            Self::Reuse => "reuse",
            Self::Recompute => "recompute",
            Self::Drop => "drop",
            Self::Add => "add",
        }
    }
}

/// Why an item was kept, recomputed, dropped or added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum DeltaReason {
    /// Nothing the item depends on changed.
    Unchanged,
    /// The change touched the place the item was read from.
    SymbolChanged {
        /// The place the item was read from.
        read: ScopedRead,
    },
    /// The body the item delivers is not the body that was delivered.
    BodyChanged,
    /// The lines of the declaration are not the lines that were delivered.
    RangeChanged,
    /// The parser that produced the symbol is not the one that produced it.
    AnalyzerChanged,
    /// The expansion policy that shaped the body is not the one that shaped
    /// it.
    PolicyChanged,
    /// The focus that chose the statements is not the one that chose them.
    FocusChanged,
    /// The tokenizer the budget was measured with is not the one it was.
    MeasureChanged,
    /// The evidence cannot prove the item still holds.
    UnknownEvidence {
        /// What the evidence could not say.
        detail: String,
    },
    /// The declaration is gone: it was renamed or deleted.
    Removed,
    /// The file is gone.
    FileRemoved,
    /// The change declares something the session did not hold.
    NewDeclaration,
}

impl DeltaReason {
    /// The word the delta publishes.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::SymbolChanged { .. } => "symbol_changed",
            Self::BodyChanged => "body_changed",
            Self::RangeChanged => "range_changed",
            Self::AnalyzerChanged => "analyzer_changed",
            Self::PolicyChanged => "policy_changed",
            Self::FocusChanged => "focus_changed",
            Self::MeasureChanged => "measure_changed",
            Self::UnknownEvidence { .. } => "unknown_evidence",
            Self::Removed => "removed",
            Self::FileRemoved => "file_removed",
            Self::NewDeclaration => "new_declaration",
        }
    }
}

/// One decision of the delta.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeltaOutcome {
    /// What happens to the item.
    pub decision: DeltaDecision,
    /// Why.
    pub reason: DeltaReason,
    /// The identity of the item, always: a dropped item is still named.
    pub id: String,
    /// The declared name of the item.
    pub name: String,
    /// The file of the item.
    pub file: String,
    /// The item to send, when there is one: the recomputed body, or the new
    /// declaration. Absent when the item is kept —the session has it— or
    /// dropped —the session must forget it—.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<PackItem>,
}

/// The delta of one session over one change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeltaPlan {
    /// The session the delta belongs to.
    pub session: String,
    /// The digest of the snapshot the session held.
    pub base_snapshot: String,
    /// The digest of the snapshot the delta was computed over.
    pub head_snapshot: String,
    /// What happens to each item the session held, in delivery order, and
    /// then the declarations the change added.
    pub outcomes: Vec<DeltaOutcome>,
}

/// Why a delta is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum DeltaRefusal {
    /// The state belongs to another session.
    SessionMismatch {
        /// The session that asks.
        expected: String,
        /// The session the state belongs to.
        found: String,
    },
    /// The state is about another request: its anchors are not the ones of
    /// this one.
    ScopeMismatch,
    /// The state was written under a schema this reader does not know.
    UnsupportedSchema {
        /// The schema the state carries.
        found: String,
    },
}

impl std::fmt::Display for DeltaRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionMismatch { expected, found } => write!(
                f,
                "the delta belongs to the session `{found}` and this request is the session \
                 `{expected}`; a delta is never used across sessions"
            ),
            Self::ScopeMismatch => write!(
                f,
                "the delta is about another request: its anchors are not the anchors of this one"
            ),
            Self::UnsupportedSchema { found } => {
                write!(f, "the delta was written under the schema `{found}`")
            }
        }
    }
}

impl std::error::Error for DeltaRefusal {}

/// The delta of `base` over `head`.
///
/// The base is the state the session holds; the head is the pack of the
/// turn that asks. The change is the evidence the read scope is resolved
/// against, and the evidence of the head is asked only about the files the
/// change touched.
///
/// # Errors
///
/// The state belongs to another session, or to another request, or was
/// written under a schema this reader does not know.
pub fn plan_delta(
    base: &ContextDelta,
    head: &DeltaInputs,
    changed: &ChangedFacts,
    evidence: &dyn HeadEvidence,
) -> Result<DeltaPlan, DeltaRefusal> {
    if base.schema != DELTA_SCHEMA {
        return Err(DeltaRefusal::UnsupportedSchema {
            found: base.schema.clone(),
        });
    }
    if base.session != head.session {
        return Err(DeltaRefusal::SessionMismatch {
            expected: head.session.clone(),
            found: base.session.clone(),
        });
    }
    if base.anchors != head.anchors {
        return Err(DeltaRefusal::ScopeMismatch);
    }
    let mut outcomes: Vec<DeltaOutcome> = base
        .items
        .iter()
        .map(|item| decide(item, base, head, changed, evidence))
        .collect();
    let consumed: std::collections::BTreeSet<String> = outcomes
        .iter()
        .filter_map(|outcome| outcome.item.as_ref().map(|item| item.id.clone()))
        .collect();
    outcomes.extend(additions(base, head, changed, evidence, &consumed));
    Ok(DeltaPlan {
        session: base.session.clone(),
        base_snapshot: base.snapshot.clone(),
        head_snapshot: head.snapshot.clone(),
        outcomes,
    })
}

/// What happens to one item the session holds.
fn decide(
    item: &DeltaItem,
    base: &ContextDelta,
    head: &DeltaInputs,
    changed: &ChangedFacts,
    evidence: &dyn HeadEvidence,
) -> DeltaOutcome {
    // The inputs every item was built from. An input change invalidates
    // the item, but the invalidation is pending until the recomputed body
    // exists under the new identity: fetch it from the head with the
    // reason of the input kept. With no deliverable body the outcome
    // stays an explicit pending recompute (no item), never an empty
    // result the state can advance on.
    if base.analyzer != head.analyzer {
        return recomputed_from_head(item, base, DeltaReason::AnalyzerChanged, evidence);
    }
    if base.measure != head.measure {
        return recomputed_from_head(item, base, DeltaReason::MeasureChanged, evidence);
    }
    if let Some(policy) = &item.policy
        && *policy != head.policy
    {
        return recomputed_from_head(item, base, DeltaReason::PolicyChanged, evidence);
    }
    if let Some(focus) = &item.focus
        && *focus != head.focus
    {
        return recomputed_from_head(item, base, DeltaReason::FocusChanged, evidence);
    }
    // The place the item was read from: what the change says about it.
    let read = ScopedRead {
        path: item.file.clone(),
        symbol: Some(item.name.clone()),
    };
    let scope = ReadScope::from_scoped_reads([read.clone()], ReadBreadth::Pointwise);
    let resolution = resolve_reads(Some(&scope), changed);
    match resolution.verdict {
        ReadVerdict::Invalidated => {
            return recomputed_from_head(item, base, DeltaReason::SymbolChanged { read }, evidence);
        }
        ReadVerdict::Revalidate => {
            let detail = resolution
                .reasons
                .iter()
                .map(read_reason_code)
                .collect::<Vec<_>>()
                .join(", ");
            return recomputed_from_head(
                item,
                base,
                DeltaReason::UnknownEvidence { detail },
                evidence,
            );
        }
        ReadVerdict::Valid => {}
    }
    // The bytes: the file must still be the one the snapshot recorded.
    // Only a known absence proves the file is gone; an omission keeps
    // the uncertainty and is never read as a deletion.
    match evidence.file_digest(&item.file) {
        FileDigestEvidence::Absent => return dropped(item, DeltaReason::FileRemoved),
        FileDigestEvidence::Unavailable => return unavailable(item),
        FileDigestEvidence::Present(digest) if digest == item.source_digest => return kept(item),
        FileDigestEvidence::Present(_) => {}
    }
    // The file changed: what does the head hold of the declaration?
    // Only a known census can prove the declaration is absent from it;
    // undeliverable declarations keep the uncertainty.
    let declarations = match evidence.declarations(&item.file, item.detail) {
        DeclarationsEvidence::Known(declarations) => declarations,
        DeclarationsEvidence::Unavailable => return unavailable(item),
    };
    let declaration = match match_head(item, &declarations, &base.items) {
        HeadMatch::Found(index) => &declarations[index],
        HeadMatch::Absent => return dropped(item, DeltaReason::Removed),
        HeadMatch::Ambiguous => return ambiguous(item),
    };
    if body_digest(&declaration.item) != item.body_digest {
        return recomputed(
            item,
            DeltaReason::BodyChanged,
            Some(declaration.item.clone()),
        );
    }
    if declaration.item.range != item.range {
        return recomputed(
            item,
            DeltaReason::RangeChanged,
            Some(declaration.item.clone()),
        );
    }
    kept(item)
}

/// Recompute an item from the head declaration that shares its identity.
///
/// When the evidence cannot determine that identity unequivocally the
/// outcome is explicitly inconclusive: the item is recomputed with the
/// unknown-evidence reason and with no item, never with the body of the
/// first declaration that shares its name. When the head holds no such
/// declaration at all, the absence is definitive only if the file is gone
/// or changed (`Drop`); with the recorded file intact it stays pending.
/// Declarations the evidence cannot deliver keep the item pending under
/// the reason that asked for the recompute: an omission is never read
/// as a deletion.
fn recomputed_from_head(
    item: &DeltaItem,
    base: &ContextDelta,
    reason: DeltaReason,
    evidence: &dyn HeadEvidence,
) -> DeltaOutcome {
    let declarations = match evidence.declarations(&item.file, item.detail) {
        DeclarationsEvidence::Known(declarations) => declarations,
        DeclarationsEvidence::Unavailable => return recomputed(item, reason, None),
    };
    match match_head(item, &declarations, &base.items) {
        HeadMatch::Found(index) => recomputed(item, reason, Some(declarations[index].item.clone())),
        HeadMatch::Absent => match evidence.file_digest(&item.file) {
            // The file is gone: the absence is definitive, so the item is
            // dropped and the identity can advance instead of pending.
            FileDigestEvidence::Absent => dropped(item, DeltaReason::FileRemoved),
            // The file changed and no longer holds the symbol: also
            // definitive — dropped, never an endless empty recompute.
            FileDigestEvidence::Present(digest) if digest != item.source_digest => {
                dropped(item, DeltaReason::Removed)
            }
            // The file is still the recorded one but the evidence under
            // the new identity delivers no declaration: legitimate
            // pending, kept as an explicit recompute without an item.
            // An unavailable file digest is the same uncertainty: it
            // proves neither presence nor absence, so it stays pending.
            FileDigestEvidence::Present(_) | FileDigestEvidence::Unavailable => {
                recomputed(item, reason, None)
            }
        },
        HeadMatch::Ambiguous => ambiguous(item),
    }
}

/// An item whose head evidence could not be read or delivered.
///
/// The outcome is inconclusive and pending: recomputed with the
/// unknown-evidence reason and no item, so the state does not advance
/// and nothing is reported as removed on the strength of an omission.
fn unavailable(item: &DeltaItem) -> DeltaOutcome {
    recomputed(
        item,
        DeltaReason::UnknownEvidence {
            detail: "head_evidence_unavailable".to_string(),
        },
        None,
    )
}

/// An item whose identity in the head cannot be determined.
fn ambiguous(item: &DeltaItem) -> DeltaOutcome {
    recomputed(
        item,
        DeltaReason::UnknownEvidence {
            detail: "ambiguous_identity".to_string(),
        },
        None,
    )
}

/// How a held item matches one declaration of the head, by positional
/// locator with demonstrated continuity.
enum HeadMatch {
    /// Index, in the declarations slice, of the one declaration the
    /// evidence determines is this item.
    Found(usize),
    /// The head holds no declaration of this name at all.
    Absent,
    /// The head holds declarations of this name, but none is determined
    /// to be this item: more than one carries its identity, or none
    /// carries it and the name alone cannot say which declaration —
    /// if any — is this item.
    Ambiguous,
}

/// Match a held item against the declarations of its file.
///
/// The id the item carries is a positional locator
/// (`file:simple-name:line`): it says where a declaration of this name
/// stood when the item was delivered, not which declaration stands
/// there now. Continuity is demonstrated only when the locator matches
/// exactly one declaration of the known census **and** the occupant has
/// exclusive ownership among the held items: no other held homonym of
/// the same file and name may be missing from the census. A missing
/// sibling is the competing explanation for the occupant —this item
/// edited and the sibling deleted, or the sibling displaced onto this
/// item's position and this item deleted— and the evidence available
/// here (locators, ranges, signature and body digests) cannot tell the
/// two apart: homonyms share headers, and a differing body is as
/// consistent with an edit as with a different declaration. Neither
/// hash is identity evidence.
///
/// The name never determines identity on its own. The pack is a
/// **partial selection**, not a census of the file: that the session
/// holds a single item of a name does not prove the file held a single
/// declaration of that name, because a homonym may exist in the file
/// without ever having been retained. A lone namesake survivor is
/// therefore indistinguishable, by name, from this item shifted to a
/// new locator — treating it as this item would deliver another
/// declaration's body, range and digest as this item's recomputation.
/// With no locator match and at least one namesake, the outcome is
/// inconclusive; only a census with no namesake at all proves absence.
///
/// Residual, declared: when the session holds a single homonym and the
/// occupant of its locator is a displaced sibling that was never
/// retained, no competing held item exists and the evidence above
/// cannot separate that case from this declaration edited. The
/// guarantee here covers every case the held state can demonstrate;
/// the rest needs a producer that emits a revision-stable identity.
fn match_head(
    item: &DeltaItem,
    declarations: &[HeadDeclaration],
    held_items: &[DeltaItem],
) -> HeadMatch {
    let mut by_id = declarations
        .iter()
        .enumerate()
        .filter(|(_, declaration)| declaration.item.id == item.id)
        .map(|(index, _)| index);
    match (by_id.next(), by_id.next()) {
        (Some(index), None) => {
            let sibling_missing = held_items.iter().any(|held| {
                held.id != item.id
                    && held.file == item.file
                    && held.name == item.name
                    && !declarations
                        .iter()
                        .any(|declaration| declaration.item.id == held.id)
            });
            return if sibling_missing {
                HeadMatch::Ambiguous
            } else {
                HeadMatch::Found(index)
            };
        }
        (Some(_), Some(_)) | (None, Some(_)) => return HeadMatch::Ambiguous,
        (None, None) => {}
    }
    if declarations
        .iter()
        .any(|declaration| declaration.name == item.name)
    {
        HeadMatch::Ambiguous
    } else {
        HeadMatch::Absent
    }
}

/// The declarations the change added: the ones the session did not hold.
///
/// The change facts name the symbols it touched, and a name may name
/// several homonyms at once. Every declaration of a touched name whose
/// positional locator the session does not hold —and that no outcome
/// already consumed, for instance a held homonym recomputed under a
/// new locator—is a distinct addition of its own: deduplication is by
/// locator, never by file and name alone. A recycled locator is held
/// by construction, so its occupant is not added either: it arrives
/// only through explicit reconstruction, never as the held item's
/// recomputation.
fn additions(
    base: &ContextDelta,
    head: &DeltaInputs,
    changed: &ChangedFacts,
    evidence: &dyn HeadEvidence,
    consumed: &std::collections::BTreeSet<String>,
) -> Vec<DeltaOutcome> {
    let held_ids: std::collections::BTreeSet<&str> =
        base.items.iter().map(|item| item.id.as_str()).collect();
    let mut added = Vec::new();
    let mut added_ids = std::collections::BTreeSet::new();
    for path in changed.paths() {
        let names = changed.symbols_at(path);
        if names.is_empty() {
            continue;
        }
        let declarations = match evidence.declarations(path, head.detail) {
            DeclarationsEvidence::Known(declarations) => declarations,
            DeclarationsEvidence::Unavailable => Vec::new(),
        };
        for declaration in declarations {
            if !names.contains(&declaration.name.as_str()) {
                continue;
            }
            if held_ids.contains(declaration.item.id.as_str())
                || consumed.contains(&declaration.item.id)
                || !added_ids.insert(declaration.item.id.clone())
            {
                continue;
            }
            let mut item = declaration.item;
            item.reason = "change".to_string();
            item.reason_detail = Some(DeltaReason::NewDeclaration.code().to_string());
            added.push(DeltaOutcome {
                decision: DeltaDecision::Add,
                reason: DeltaReason::NewDeclaration,
                id: item.id.clone(),
                name: item.name.clone(),
                file: item.file.clone(),
                item: Some(item),
            });
        }
    }
    added
}

/// An item that still holds.
fn kept(item: &DeltaItem) -> DeltaOutcome {
    DeltaOutcome {
        decision: DeltaDecision::Reuse,
        reason: DeltaReason::Unchanged,
        id: item.id.clone(),
        name: item.name.clone(),
        file: item.file.clone(),
        item: None,
    }
}

/// An item that must be sent again.
fn recomputed(item: &DeltaItem, reason: DeltaReason, head: Option<PackItem>) -> DeltaOutcome {
    let head = head.map(|head| merge(item, head));
    DeltaOutcome {
        decision: DeltaDecision::Recompute,
        reason,
        id: item.id.clone(),
        name: item.name.clone(),
        file: item.file.clone(),
        item: head,
    }
}

/// An item the session must forget.
fn dropped(item: &DeltaItem, reason: DeltaReason) -> DeltaOutcome {
    DeltaOutcome {
        decision: DeltaDecision::Drop,
        reason,
        id: item.id.clone(),
        name: item.name.clone(),
        file: item.file.clone(),
        item: None,
    }
}

/// The item the head holds, with the evidence of the turn the session holds.
///
/// The body comes from the head: it is the only thing that changed. The
/// reason the item was selected comes from the base: the delta does not
/// select again, and a score is not comparable across turns.
fn merge(base: &DeltaItem, head: PackItem) -> PackItem {
    PackItem {
        id: head.id,
        name: head.name,
        kind: head.kind,
        file: head.file,
        range: head.range,
        range_basis: head.range_basis,
        signature: head.signature,
        source_digest: head.source_digest,
        reason: base.reason.clone(),
        reason_detail: base.reason_detail.clone(),
        score: base.score,
        representation: head.representation,
        selection: None,
        snapshot: head.snapshot,
    }
}

/// The digest of the body an item delivers.
///
/// The digest covers what the item shows —its signature and the lines of
/// its representation— and not the file it lives in: the file has a digest
/// of its own, and the lines of the declaration are compared on their own.
/// The level is not part of it either: a body delivered as a signature and
/// the same body delivered as an empty signature are the same body.
pub fn body_digest(item: &PackItem) -> String {
    let mut text = item.signature.clone();
    if let Some(shown) = &item.representation {
        for segment in &shown.segments {
            text.push('\n');
            text.push_str(&segment.text);
        }
    }
    format!("sha256:{}", sha256_hex(text.as_bytes()))
}

/// The digest of the signature an item declares.
///
/// The body digest covers the signature and the lines of the body
/// together, so it cannot say which of the two changed. This one covers
/// the signature alone: it is what tells a body that changed from a
/// declaration that changed.
pub fn signature_digest(signature: &str) -> String {
    format!("sha256:{}", sha256_hex(signature.as_bytes()))
}

/// The word a read reason is published with.
fn read_reason_code(reason: &ReadReason) -> &'static str {
    match reason {
        ReadReason::ScopeAbsent => "scope_absent",
        ReadReason::UnsupportedSchema { .. } => "unsupported_schema",
        ReadReason::ScopeTruncated => "scope_truncated",
        ReadReason::UnresolvedReads { .. } => "unresolved_reads",
        ReadReason::UnattributedChanges { .. } => "unattributed_changes",
        ReadReason::EscalatedPath { .. } => "escalated_path",
        ReadReason::IncompleteFacts => "incomplete_facts",
        ReadReason::AggregateAddition => "aggregate_addition",
        ReadReason::ReadChanged { .. } => "read_changed",
    }
}

/// The text of a delta.
///
/// The text has the two parts a session sends apart: the **cacheable
/// prefix**, the items that did not change and that the session already
/// holds, and the **volatile delta**, the items that changed with the
/// reason of each. The order is the delivery order of the session, so two
/// runs over the same state and the same change give the same text.
pub fn render_delta(plan: &DeltaPlan) -> String {
    let mut text = format!(
        "context delta @ {} -> {} session={}\n",
        short(&plan.base_snapshot),
        short(&plan.head_snapshot),
        plan.session
    );
    let kept: Vec<&DeltaOutcome> = plan
        .outcomes
        .iter()
        .filter(|outcome| outcome.decision == DeltaDecision::Reuse)
        .collect();
    let sent: Vec<&DeltaOutcome> = plan
        .outcomes
        .iter()
        .filter(|outcome| {
            matches!(
                outcome.decision,
                DeltaDecision::Recompute | DeltaDecision::Add
            )
        })
        .collect();
    let gone: Vec<&DeltaOutcome> = plan
        .outcomes
        .iter()
        .filter(|outcome| outcome.decision == DeltaDecision::Drop)
        .collect();
    text.push_str(&format!(
        "cacheable prefix: {} item(s) unchanged over {} file(s)\n",
        kept.len(),
        kept.iter()
            .map(|outcome| outcome.file.as_str())
            .collect::<std::collections::BTreeSet<&str>>()
            .len()
    ));
    text.push_str(&format!("volatile delta: {} item(s)\n", sent.len()));
    for outcome in &sent {
        if let Some(item) = &outcome.item {
            text.push_str(&item_text(item));
        }
        text.push_str(&format!("  reason={}\n", outcome.reason.code()));
    }
    if !gone.is_empty() {
        text.push_str(&format!("removed: {} item(s)\n", gone.len()));
        for outcome in &gone {
            text.push_str(&format!(
                "  {} reason={}\n",
                outcome.id,
                outcome.reason.code()
            ));
        }
    }
    text
}

/// How many characters of a digest the text shows.
fn short(digest: &str) -> String {
    digest.chars().take(DIGEST_PREFIX).collect()
}
