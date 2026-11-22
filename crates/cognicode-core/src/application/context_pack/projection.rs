//! What of a pack survives a change: the projection above the symbols.
//!
//! A pack publishes a ladder of levels above the symbols it delivered: the
//! source of the symbol, the structure of the file that declares it, its
//! consumers, the component the graph infers and the overview of the
//! project. The three lower levels are facts of the code; the two upper
//! ones are inferences of the graph, and the links that offer them say so.
//!
//! When the tree changes, the question is whether that ladder still holds
//! for the symbols a session holds. It holds when two things are proven:
//!
//! - **equivalence**: the head still declares the same symbol —the same
//!   identity and the same signature—. The signature is compared, not
//!   guessed: the state of the session holds the digest of the signature it
//!   was given, and the head's declaration is read from the tree.
//! - **provenance**: the change could be tied to the snapshot the pack was
//!   computed over. A file the snapshot does not hold, a head side that is
//!   not the version the graph describes, and a file that is gone all break
//!   it.
//!
//! Neither is proven by default. A change of signature, a rename and a
//! deletion all break the equivalence; a change that could not be tied to
//! the snapshot breaks the provenance. When the equivalence is broken the
//! projection is **recomputed** —the reason is known—; when the evidence is
//! not known the projection is **invalidated**, and nothing is ever
//! published as preserved on evidence nobody can prove.
//!
//! The decision reads what the core already owns: the delta of a session
//! says what happened to each item the session holds ([`DeltaPlan`]) and the
//! seed of the change says how every changed file could be tied to the
//! snapshot ([`ChangeSeed`]). This module keeps no state of its own and
//! decides nothing about the code the pack did not select.

use super::change::seed::ChangeSeed;
use super::delta::{
    ContextDelta, DeltaDecision, DeltaItem, DeltaOutcome, DeltaPlan, DeltaReason, signature_digest,
};

/// What happens to the projection above the symbols of a pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionOutcome {
    /// The ladder survives: it still describes the same declarations.
    Preserved,
    /// The ladder does not survive: it must be built again from the head.
    Recomputed,
    /// The evidence is not known: nothing about the ladder can be claimed.
    Invalidated,
}

impl ProjectionOutcome {
    /// The word the answer publishes.
    pub fn code(self) -> &'static str {
        match self {
            Self::Preserved => "preserved",
            Self::Recomputed => "recomputed",
            Self::Invalidated => "invalidated",
        }
    }
}

/// Why the projection is preserved, recomputed or invalidated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionReason {
    /// Nothing that the projection describes changed.
    Unchanged,
    /// Only the bodies changed: the declarations are the same.
    BodyChanged,
    /// The declaration changed: the signature the session holds is not the
    /// one the head declares.
    SignatureChanged,
    /// The declaration is gone: it was renamed or deleted.
    DeclarationRemoved,
    /// The file is gone: the snapshot holds nothing of it.
    FileRemoved,
    /// The declaration could not be compared: it was not read, or the
    /// parser that produced it is not the one that produced the one the
    /// session holds.
    NotComparable,
    /// The change could not be tied to the snapshot the pack was computed
    /// over.
    ProvenanceUnknown,
    /// The change is not known: it was not read, or it could not be
    /// attributed to a place.
    EvidenceUnknown,
}

impl ProjectionReason {
    /// The word the answer publishes.
    pub fn code(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::BodyChanged => "body_changed",
            Self::SignatureChanged => "signature_changed",
            Self::DeclarationRemoved => "declaration_removed",
            Self::FileRemoved => "file_removed",
            Self::NotComparable => "not_comparable",
            Self::ProvenanceUnknown => "provenance_unknown",
            Self::EvidenceUnknown => "evidence_unknown",
        }
    }
}

/// What the projection above the symbols of a pack does when the tree
/// changes.
///
/// The report names every symbol the session holds: the ones whose ladder
/// survives and the ones whose ladder must be built again. The outcome is
/// the worst of them, and it is what a consumer reads first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionReport {
    /// What happens to the projection.
    pub outcome: ProjectionOutcome,
    /// Why.
    pub reason: ProjectionReason,
    /// The identities of the symbols whose projection survives.
    pub preserved: Vec<String>,
    /// The identities of the symbols whose projection must be built again.
    pub recomputed: Vec<String>,
    /// What the report says, in words.
    pub detail: String,
}

/// What happens to the projection above the symbols a session holds.
///
/// The base is the state the session holds, the plan is what the delta
/// decided about each item of that state, and the seed is what the change
/// says about the tree.
///
/// An unknown change is an answer, not a failure: it is published as
/// invalidated, and nothing is published as preserved.
pub fn decide(base: &ContextDelta, plan: &DeltaPlan, seed: &ChangeSeed) -> ProjectionReport {
    // The change must be known: what was not read says nothing.
    if seed.files_not_read > 0 {
        return invalidated(
            ProjectionReason::EvidenceUnknown,
            format!(
                "{} changed file(s) were past the bound and were not read: the projection of the \
                 session is not proven",
                seed.files_not_read
            ),
        );
    }
    // The provenance: every changed file must be tied to the snapshot the
    // pack was computed over. A file that is gone is a known state —the
    // symbols it held are gone with it—; the rest are not.
    let mut gone: Vec<&str> = Vec::new();
    for file in &seed.files {
        if file.state == "mapped" || file.state == "unchanged" {
            continue;
        }
        match file.reason.as_deref() {
            Some("deleted") => gone.push(file.path.as_str()),
            Some(reason) => {
                return invalidated(
                    ProjectionReason::ProvenanceUnknown,
                    format!(
                        "{}: {reason}: the change could not be tied to the snapshot the pack was \
                         computed over, so the projection of the session is not proven",
                        file.path
                    ),
                );
            }
            None => {
                return invalidated(
                    ProjectionReason::ProvenanceUnknown,
                    format!(
                        "{}: the change could not be tied to the snapshot the pack was computed \
                         over, so the projection of the session is not proven",
                        file.path
                    ),
                );
            }
        }
    }

    let mut preserved: Vec<String> = Vec::new();
    let mut recomputed: Vec<String> = Vec::new();
    let mut unknown = false;
    let mut recomputed_reason = None;
    let mut body_changed = false;
    for held in &base.items {
        let Some(outcome) = outcome_of(plan, held) else {
            continue;
        };
        match verdict_of(held, outcome, &gone) {
            Some(Verdict::Preserved(ProjectionReason::BodyChanged)) => {
                body_changed = true;
                preserved.push(held.id.clone());
            }
            Some(Verdict::Preserved(_)) => preserved.push(held.id.clone()),
            Some(Verdict::Recomputed(reason)) => {
                if reason == ProjectionReason::EvidenceUnknown {
                    unknown = true;
                }
                recomputed_reason.get_or_insert(reason);
                recomputed.push(held.id.clone());
            }
            None => {}
        }
    }

    if unknown {
        let count = recomputed.len();
        return ProjectionReport {
            outcome: ProjectionOutcome::Invalidated,
            reason: ProjectionReason::EvidenceUnknown,
            preserved: Vec::new(),
            recomputed,
            detail: format!(
                "the change could not be proven not to touch {count} symbol(s) the session holds: \
                 nothing is preserved, and the symbols that must be built again are named"
            ),
        };
    }
    if let Some(reason) = recomputed_reason {
        let count = recomputed.len();
        return ProjectionReport {
            outcome: ProjectionOutcome::Recomputed,
            reason,
            preserved: Vec::new(),
            recomputed,
            detail: format!(
                "the ladder above {count} symbol(s) the session holds does not hold any more: it \
                 must be built again from the head, and the symbols it holds are named"
            ),
        };
    }
    ProjectionReport {
        outcome: ProjectionOutcome::Preserved,
        reason: if body_changed {
            ProjectionReason::BodyChanged
        } else {
            ProjectionReason::Unchanged
        },
        preserved,
        recomputed,
        detail: if body_changed {
            "the declarations the session holds did not change: the ladder above them is the \
             same, and the levels that are facts of the code are read again from the head"
                .to_string()
        } else {
            "nothing that the ladder above the symbols describes changed: it is the same"
                .to_string()
        },
    }
}

/// What the projection of one symbol does.
enum Verdict {
    Preserved(ProjectionReason),
    Recomputed(ProjectionReason),
}

/// The decision of the plan about the item the session holds.
fn outcome_of<'a>(plan: &'a DeltaPlan, held: &DeltaItem) -> Option<&'a DeltaOutcome> {
    plan.outcomes
        .iter()
        .find(|outcome| outcome.id == held.id && outcome.file == held.file)
}

/// The verdict for one symbol the session holds.
fn verdict_of(held: &DeltaItem, outcome: &DeltaOutcome, gone: &[&str]) -> Option<Verdict> {
    // The file is gone: the symbol is gone with it.
    if gone.contains(&held.file.as_str()) {
        return Some(Verdict::Recomputed(ProjectionReason::FileRemoved));
    }
    match outcome.decision {
        // A declaration the session did not hold has no ladder to preserve.
        DeltaDecision::Add => None,
        // The declaration is gone: it was renamed or deleted.
        DeltaDecision::Drop => Some(Verdict::Recomputed(ProjectionReason::DeclarationRemoved)),
        // The plan kept the item: the declaration it was read from is the
        // one it holds now.
        DeltaDecision::Reuse => Some(Verdict::Preserved(ProjectionReason::Unchanged)),
        DeltaDecision::Recompute => {
            // The evidence could not prove the item still holds: nothing is
            // preserved for it.
            if matches!(outcome.reason, DeltaReason::UnknownEvidence { .. }) {
                return Some(Verdict::Recomputed(ProjectionReason::EvidenceUnknown));
            }
            // The head's declaration is what the equivalence is compared
            // against; without it there is nothing to compare.
            let Some(head) = &outcome.item else {
                return Some(Verdict::Recomputed(ProjectionReason::NotComparable));
            };
            if held.signature_digest.is_empty() || head.signature.is_empty() {
                return Some(Verdict::Recomputed(ProjectionReason::NotComparable));
            }
            if signature_digest(&head.signature) == held.signature_digest {
                Some(Verdict::Preserved(ProjectionReason::BodyChanged))
            } else {
                Some(Verdict::Recomputed(ProjectionReason::SignatureChanged))
            }
        }
    }
}

/// A report that preserves nothing.
fn invalidated(reason: ProjectionReason, detail: String) -> ProjectionReport {
    ProjectionReport {
        outcome: ProjectionOutcome::Invalidated,
        reason,
        preserved: Vec::new(),
        recomputed: Vec::new(),
        detail,
    }
}
