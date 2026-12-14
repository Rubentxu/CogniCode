//! What a consumer reads when the build did not cover everything.
//!
//! A reference that the graph could not tie to a declaration is one fact
//! about the code, and it has one shape for every consumer. The MCP and the
//! CLI publish it in different transports, but they publish the same thing,
//! so the projection lives here — once — instead of twice.
//!
//! A relation the repository refused is the same kind of fact: it is not
//! part of the graph, and the consumer has to be able to say so next to
//! the count of what the graph holds.
//!
//! The facts themselves live in the domain ([`PendingReference`],
//! [`RejectedRelation`]): this module is only the way of writing them down.
use crate::domain::value_objects::{PendingClass, PendingReference, RejectedRelation};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A reference the graph could not tie to a declaration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct PendingReferenceInfo {
    /// The file that writes the reference.
    pub file: String,
    /// The line the reference is written on (1-indexed): the line a person reads.
    pub line: Option<u32>,
    /// The name the reference names.
    pub target: String,
    /// What the reference is.
    pub kind: String,
    /// Why the far end could not be identified: `unresolved` when the far
    /// end could not be identified — no declaration carries the name, or
    /// the declaration that carries it could not be tied to the call —
    /// and `ambiguous` when several declarations carry the name.
    pub reason: PendingReason,
    /// How many declarations carry the name, when there are several.
    pub candidates: Option<usize>,
}

/// Why the far end of a reference could not be identified.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PendingReason {
    /// The far end could not be identified: either no declaration
    /// carries the name, or the declaration that carries it could not be
    /// tied to the call.
    ///
    /// The two are the same answer for the consumer — the reference does
    /// not name a declaration — and they are the same answer for the
    /// wire: the class of a reference is what a consumer reads, and the
    /// shape of this enum does not change to tell them apart.
    Unresolved,
    /// More than one does, and the graph cannot prove which one.
    Ambiguous,
}

/// How many pending references carry one kind.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct PendingKindCount {
    /// What the reference is.
    pub kind: String,
    /// How many pending references carry this kind.
    pub count: usize,
}

/// How many pending references carry one reason.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct PendingReasonCount {
    /// Why the far end could not be identified.
    pub reason: PendingReason,
    /// How many pending references carry this reason.
    pub count: usize,
}

/// How many pending references carry one `(kind, reason)` pair.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct PendingKindReasonCount {
    /// What the reference is.
    pub kind: String,
    /// Why the far end could not be identified.
    pub reason: PendingReason,
    /// How many pending references carry this pair.
    pub count: usize,
}

/// How many pending references name one target.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct PendingTargetCount {
    /// The name the references name.
    pub target: String,
    /// How many pending references name this target, across kinds and reasons.
    pub count: usize,
}

/// How many entries of `top_targets` a breakdown publishes.
pub const PENDING_TOP_TARGETS: usize = 10;

/// The composition of the pending references of a coverage.
///
/// A graph of a real project leaves tens of thousands of references
/// unresolved, and a sample of them says nothing about what the rest is:
/// how much is a trait the standard library owns, how much is a call the
/// dispatch could not tie down. This breakdown is counted from the same
/// pending list the coverage publishes — never from a second walk of the
/// graph — so its parts reconcile with that list by construction: the
/// counts of `by_kind`, of `by_reason` and of `by_kind_and_reason` each
/// add up to `total`, the length of the list they were counted from.
/// `top_targets` is the one partial view: the most frequent targets, up
/// to [`PENDING_TOP_TARGETS`], ties at the cut broken by name.
///
/// Every list is ordered deterministically — count descending, then name
/// ascending — so two answers over the same snapshot read the same.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct PendingBreakdown {
    /// How many pending references the breakdown was counted over: the
    /// length of the pending list it derives from.
    pub total: usize,
    /// Pending references per kind. Adds up to `total`.
    #[serde(default)]
    pub by_kind: Vec<PendingKindCount>,
    /// Pending references per reason. Adds up to `total`.
    #[serde(default)]
    pub by_reason: Vec<PendingReasonCount>,
    /// Pending references per `(kind, reason)` pair. Adds up to `total`.
    #[serde(default)]
    pub by_kind_and_reason: Vec<PendingKindReasonCount>,
    /// The most frequent targets, up to [`PENDING_TOP_TARGETS`]. A partial
    /// view by design: it does not add up to `total`.
    #[serde(default)]
    pub top_targets: Vec<PendingTargetCount>,
}

fn pending_reason_name(reason: &PendingReason) -> &'static str {
    match reason {
        PendingReason::Unresolved => "unresolved",
        PendingReason::Ambiguous => "ambiguous",
    }
}

fn pending_reason_of(name: &str) -> PendingReason {
    match name {
        "ambiguous" => PendingReason::Ambiguous,
        _ => PendingReason::Unresolved,
    }
}

impl PendingBreakdown {
    /// The breakdown of one already-computed pending list.
    ///
    /// One pass over `pending`, counting by `(kind, reason)` and by target;
    /// the per-kind and per-reason views are marginals of the cross counts,
    /// so the three views cannot disagree with each other or with `total`.
    pub fn of(pending: &[PendingReferenceInfo]) -> Self {
        let mut cross: BTreeMap<(String, &'static str), usize> = BTreeMap::new();
        let mut targets: BTreeMap<&str, usize> = BTreeMap::new();
        for reference in pending {
            *cross
                .entry((
                    reference.kind.clone(),
                    pending_reason_name(&reference.reason),
                ))
                .or_insert(0) += 1;
            *targets.entry(reference.target.as_str()).or_insert(0) += 1;
        }

        let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
        let mut by_reason: BTreeMap<&str, usize> = BTreeMap::new();
        let mut by_kind_and_reason: Vec<PendingKindReasonCount> = cross
            .iter()
            .map(|((kind, reason), count)| {
                *by_kind.entry(kind.as_str()).or_insert(0) += count;
                *by_reason.entry(reason).or_insert(0) += count;
                PendingKindReasonCount {
                    kind: kind.clone(),
                    reason: pending_reason_of(reason),
                    count: *count,
                }
            })
            .collect();
        by_kind_and_reason.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| pending_reason_name(&a.reason).cmp(pending_reason_name(&b.reason)))
        });

        let mut by_kind: Vec<PendingKindCount> = by_kind
            .into_iter()
            .map(|(kind, count)| PendingKindCount {
                kind: kind.to_string(),
                count,
            })
            .collect();
        by_kind.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.kind.cmp(&b.kind)));

        let mut by_reason: Vec<PendingReasonCount> = by_reason
            .into_iter()
            .map(|(reason, count)| PendingReasonCount {
                reason: pending_reason_of(reason),
                count,
            })
            .collect();
        by_reason.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| pending_reason_name(&a.reason).cmp(pending_reason_name(&b.reason)))
        });

        let mut top_targets: Vec<PendingTargetCount> = targets
            .into_iter()
            .map(|(target, count)| PendingTargetCount {
                target: target.to_string(),
                count,
            })
            .collect();
        top_targets.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.target.cmp(&b.target)));
        top_targets.truncate(PENDING_TOP_TARGETS);

        Self {
            total: pending.len(),
            by_kind,
            by_reason,
            by_kind_and_reason,
            top_targets,
        }
    }
}

impl PendingReferenceInfo {
    /// The one projection of the fact, for every consumer that publishes it.
    pub fn from_reference(reference: &PendingReference) -> Self {
        let (reason, candidates) = match &reference.class {
            PendingClass::Unresolved => (PendingReason::Unresolved, None),
            PendingClass::Ambiguous { candidates } => (PendingReason::Ambiguous, Some(*candidates)),
        };
        Self {
            file: reference.origin_file.clone(),
            line: reference.origin_line,
            target: reference.target.clone(),
            kind: reference.kind.to_string(),
            reason,
            candidates,
        }
    }
}

/// A relation the repository refused to take.
///
/// The relation is not an edge of the graph: the number of relationships
/// the consumer reads counts the relations the graph *holds*. Naming the
/// refused ones is what keeps that number and the graph in agreement.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct RejectedRelationInfo {
    /// The declaration that holds the relation.
    pub source: String,
    /// The declaration the relation points at.
    pub target: String,
    /// What the relation is.
    pub kind: String,
    /// Why the repository refused it.
    pub reason: String,
}

impl RejectedRelationInfo {
    /// The one projection of the fact, for every consumer that publishes it.
    pub fn from_rejection(rejection: &RejectedRelation) -> Self {
        Self {
            source: rejection.source.as_str().to_string(),
            target: rejection.target.as_str().to_string(),
            kind: rejection.kind.to_string(),
            reason: rejection.reason.clone(),
        }
    }
}

/// A file the walk could not read.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct SkippedFileInfo {
    /// The path of the file.
    pub path: String,
    /// Why the walk could not read it.
    pub reason: String,
}

/// What an answer covers, in the shape every consumer reads it.
///
/// The word is the coverage's, not the consumer's: it is the word the
/// owner of the coverage publishes, so the CLI, the MCP and the SDK say
/// the same thing about the same tree. The three lists are the three
/// holes a build can leave open, and they travel together because a
/// consumer that reads one of them and not the others reads half the
/// truth.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct CoverageInfo {
    /// The word the coverage is published with: "complete", "partial",
    /// "unknown" or "unsupported".
    pub status: String,
    /// The files the walk could not read.
    pub skipped_files: Vec<SkippedFileInfo>,
    /// The references the graph could not tie to a declaration.
    pub pending_references: Vec<PendingReferenceInfo>,
    /// The composition of `pending_references`, counted from that same list:
    /// per kind, per reason and per pair, plus the most frequent targets.
    /// Its `total` is the length of the list, so the parts reconcile with
    /// the reported pending count by construction.
    #[serde(default)]
    pub pending_breakdown: PendingBreakdown,
    /// The relations the repository refused.
    pub rejected_relations: Vec<RejectedRelationInfo>,
}

impl CoverageInfo {
    /// The coverage of an answer nobody measured: the word is "unknown".
    ///
    /// It is what a payload written before the coverage existed reads as.
    /// Unknown is not complete, so an old answer is never promoted to a
    /// statement about the tree it never made.
    pub fn unmeasured() -> Self {
        Self::of(&crate::application::services::analyze::Coverage::Unmeasured)
    }

    /// The projection of a coverage, for every consumer that publishes it.
    ///
    /// The word comes from the state that owns it and the facts come from
    /// the coverage that was measured: this function writes them down, it
    /// does not decide anything.
    pub fn of(coverage: &crate::application::services::analyze::Coverage) -> Self {
        let facts = coverage.facts();
        let pending_references: Vec<PendingReferenceInfo> = facts
            .pending
            .iter()
            .map(PendingReferenceInfo::from_reference)
            .collect();
        // Counted from the list above, before it travels anywhere: the
        // breakdown and the list are two writings of the same facts, so
        // they reconcile by construction instead of by agreement.
        let pending_breakdown = PendingBreakdown::of(&pending_references);
        Self {
            status: coverage.published_state().published_label().to_string(),
            skipped_files: facts
                .skipped
                .iter()
                .map(|file| SkippedFileInfo {
                    path: file.path.clone(),
                    reason: crate::application::services::analyze::skip_reason_text(&file.reason),
                })
                .collect(),
            pending_references,
            pending_breakdown,
            rejected_relations: facts
                .rejected
                .iter()
                .map(RejectedRelationInfo::from_rejection)
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(target: &str, kind: &str, reason: PendingReason) -> PendingReferenceInfo {
        PendingReferenceInfo {
            file: "src/lib.rs".to_string(),
            line: Some(1),
            target: target.to_string(),
            kind: kind.to_string(),
            reason,
            candidates: None,
        }
    }

    /// A known pending list: 3 calls/unresolved to `missing`, 2 calls/
    /// ambiguous to `helper`, 2 inherits/unresolved to `MissingTrait` and
    /// 1 imports/unresolved to `std::fmt`.
    fn known_pending() -> Vec<PendingReferenceInfo> {
        vec![
            reference("missing", "calls", PendingReason::Unresolved),
            reference("missing", "calls", PendingReason::Unresolved),
            reference("missing", "calls", PendingReason::Unresolved),
            reference("helper", "calls", PendingReason::Ambiguous),
            reference("helper", "calls", PendingReason::Ambiguous),
            reference("MissingTrait", "inherits", PendingReason::Unresolved),
            reference("MissingTrait", "inherits", PendingReason::Unresolved),
            reference("std::fmt", "imports", PendingReason::Unresolved),
        ]
    }

    #[test]
    fn the_breakdown_sums_to_the_list_it_was_counted_from() {
        let breakdown = PendingBreakdown::of(&known_pending());

        assert_eq!(breakdown.total, 8);
        assert_eq!(
            breakdown
                .by_kind
                .iter()
                .map(|entry| entry.count)
                .sum::<usize>(),
            breakdown.total,
            "per kind: {breakdown:?}"
        );
        assert_eq!(
            breakdown
                .by_reason
                .iter()
                .map(|entry| entry.count)
                .sum::<usize>(),
            breakdown.total,
            "per reason: {breakdown:?}"
        );
        assert_eq!(
            breakdown
                .by_kind_and_reason
                .iter()
                .map(|entry| entry.count)
                .sum::<usize>(),
            breakdown.total,
            "per pair: {breakdown:?}"
        );
    }

    #[test]
    fn the_breakdown_orders_by_count_descending_then_name() {
        let breakdown = PendingBreakdown::of(&known_pending());

        let kinds: Vec<(&str, usize)> = breakdown
            .by_kind
            .iter()
            .map(|entry| (entry.kind.as_str(), entry.count))
            .collect();
        assert_eq!(kinds, vec![("calls", 5), ("inherits", 2), ("imports", 1)]);

        let reasons: Vec<(&PendingReason, usize)> = breakdown
            .by_reason
            .iter()
            .map(|entry| (&entry.reason, entry.count))
            .collect();
        assert_eq!(
            reasons,
            vec![
                (&PendingReason::Unresolved, 6),
                (&PendingReason::Ambiguous, 2)
            ]
        );

        let pairs: Vec<(&str, &PendingReason, usize)> = breakdown
            .by_kind_and_reason
            .iter()
            .map(|entry| (entry.kind.as_str(), &entry.reason, entry.count))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("calls", &PendingReason::Unresolved, 3),
                ("calls", &PendingReason::Ambiguous, 2),
                ("inherits", &PendingReason::Unresolved, 2),
                ("imports", &PendingReason::Unresolved, 1),
            ],
            "tied counts order by kind, then by reason name"
        );
    }

    #[test]
    fn the_top_targets_are_the_most_frequent_in_deterministic_order() {
        let breakdown = PendingBreakdown::of(&known_pending());

        let targets: Vec<(&str, usize)> = breakdown
            .top_targets
            .iter()
            .map(|entry| (entry.target.as_str(), entry.count))
            .collect();
        assert_eq!(
            targets,
            vec![
                ("missing", 3),
                ("MissingTrait", 2),
                ("helper", 2),
                ("std::fmt", 1)
            ],
            "tied counts order by target name"
        );
    }

    #[test]
    fn the_top_targets_stop_at_the_bound() {
        let pending: Vec<PendingReferenceInfo> = (0..25)
            .map(|n| reference(&format!("t{n:02}"), "calls", PendingReason::Unresolved))
            .collect();

        let breakdown = PendingBreakdown::of(&pending);

        assert_eq!(breakdown.total, 25);
        assert_eq!(breakdown.top_targets.len(), PENDING_TOP_TARGETS);
        assert_eq!(breakdown.top_targets[0].target, "t00");
        assert_eq!(
            breakdown.top_targets[PENDING_TOP_TARGETS - 1].target,
            "t09",
            "every count ties at one, so the cut is by name"
        );
    }

    #[test]
    fn an_empty_list_breaks_down_to_zero() {
        let breakdown = PendingBreakdown::of(&[]);

        assert_eq!(breakdown.total, 0);
        assert!(breakdown.by_kind.is_empty());
        assert!(breakdown.by_reason.is_empty());
        assert!(breakdown.by_kind_and_reason.is_empty());
        assert!(breakdown.top_targets.is_empty());
    }

    #[test]
    fn a_coverage_written_before_the_breakdown_still_reads() {
        let written_before = serde_json::json!({
            "status": "partial",
            "skipped_files": [],
            "pending_references": [
                { "file": "a.rs", "line": 3, "target": "x", "kind": "calls",
                  "reason": "unresolved", "candidates": null },
            ],
            "rejected_relations": [],
        });

        let coverage: CoverageInfo =
            serde_json::from_value(written_before).expect("the old shape still reads");

        assert_eq!(coverage.pending_references.len(), 1);
        assert_eq!(
            coverage.pending_breakdown,
            PendingBreakdown::default(),
            "an absent breakdown reads as unmeasured, never as a counted zero"
        );
    }

    #[test]
    fn an_unmeasured_coverage_breaks_down_to_zero() {
        let coverage = CoverageInfo::unmeasured();

        assert_eq!(coverage.pending_breakdown.total, 0);
        assert_eq!(
            coverage.pending_breakdown.total,
            coverage.pending_references.len()
        );
    }
}
