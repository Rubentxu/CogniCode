//! The use case behind yanked status: read a pinned registry index snapshot
//! and say, for each resolved crates.io package, whether its locked release
//! is yanked.
//!
//! Yanked status is an observation kept apart from advisory matches: a
//! yanked release is not an advisory and an advisory is not a yank. The
//! snapshot is an operator-supplied file, pinned by digest and bounded in age
//! exactly like the advisory feed, and nothing is fetched.
//!
//! A package is `not_yanked` only when the snapshot was read, matches its
//! pinned digest, is recent enough and lists the version as not yanked. An
//! entry that is absent, unreadable or contradictory, a snapshot that is
//! stale or undated under a requested window, and a snapshot that is
//! unusable all yield `unknown`: silence never reads as "not yanked".

use serde::{Deserialize, Serialize};

use crate::application::advisory_correlation::{
    AdvisoryAnswer, AdvisoryQuery, FeedFreshness, FeedStatus, FeedSupply, correlate_inventory,
    evaluate_feed, freshness_at, status_of,
};
use crate::application::dependency_inventory::{
    InventoryLimits, InventoryQuery, answer as inventory,
};
use crate::application::ports::extraction::SourceExtraction;
use crate::domain::advisory_matching::FeedLimits;
use crate::domain::dependency_inventory::WorkspaceInventory;
use crate::domain::registry_index::{EntryState, ParsedIndex, parse_index};
use crate::domain::scm::{ContentDigest, RevisionReader, ScmError, SourceRef};

/// What the caller asks of the registry index snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexQuery {
    /// The snapshot, as obtained by the caller.
    pub index: FeedSupply,
    /// The digest the snapshot is pinned to. Bytes that differ are not used.
    pub expected_digest: Option<ContentDigest>,
    /// The most days the snapshot's `generated` may be older than `now_unix`.
    pub max_age_days: Option<u32>,
    /// The current time, in seconds since the Unix epoch.
    pub now_unix: i64,
}

/// What was done with the snapshot, anchored to its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexReport {
    /// Where the snapshot came from.
    pub origin: Option<String>,
    /// The SHA-256 of the snapshot bytes, when there were bytes.
    pub digest: Option<String>,
    /// Whether the caller pinned the snapshot to a digest.
    pub pinned: bool,
    /// The size of the snapshot.
    pub bytes: Option<usize>,
    /// How far the snapshot could be used.
    pub status: FeedStatus,
    /// What went wrong, when the snapshot was not usable.
    pub problem: Option<String>,
    /// Whether the snapshot is recent enough.
    pub freshness: FeedFreshness,
    /// The `generated` the snapshot states.
    pub generated: Option<String>,
    /// The entries the snapshot carries.
    pub entries_seen: usize,
    /// The entries that could not be read completely.
    pub entries_rejected: usize,
}

/// What is known about whether a locked release is yanked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YankedState {
    /// The snapshot lists this release as yanked.
    Yanked,
    /// A usable, recent snapshot lists this release as not yanked. Valid for
    /// that snapshot, at that digest, and nothing more.
    NotYanked,
    /// The snapshot could not settle it: see the reasons.
    Unknown,
    /// The package is outside what a crates.io index can speak about.
    NotEvaluated,
}

/// Why a package is `unknown` or `not_evaluated`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YankedReason {
    /// No usable snapshot: absent, unreadable, not matching its pinned digest
    /// or not parseable.
    IndexUnavailable,
    /// The snapshot is older than the accepted window, or undated under a
    /// requested window.
    IndexStale,
    /// The snapshot has no entry for this crate version.
    EntryAbsent,
    /// The snapshot names this version but the entry cannot be read.
    EntryUnparseable,
    /// The snapshot lists this version with contradicting answers.
    EntryConflict,
    /// The package is not from crates.io.
    SourceNotInRegistry,
    /// The unit has no lockfile, so no locked versions.
    NoLockfile,
}

/// The yanked observation of one resolved package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YankedPackage {
    /// The package id inside its inventory.
    pub package: String,
    /// The crate name.
    pub name: String,
    /// The locked version.
    pub version: String,
    /// What is known.
    pub state: YankedState,
    /// Why the state is not conclusive, sorted.
    pub reasons: Vec<YankedReason>,
}

/// Counts of the yanked states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct YankedCounts {
    /// Packages observed.
    pub total: usize,
    /// Packages listed as yanked.
    pub yanked: usize,
    /// Packages listed as not yanked.
    pub not_yanked: usize,
    /// Packages the snapshot could not settle.
    pub unknown: usize,
    /// Packages a crates.io index cannot speak about.
    pub not_evaluated: usize,
}

impl YankedCounts {
    fn add(&mut self, state: YankedState) {
        self.total += 1;
        match state {
            YankedState::Yanked => self.yanked += 1,
            YankedState::NotYanked => self.not_yanked += 1,
            YankedState::Unknown => self.unknown += 1,
            YankedState::NotEvaluated => self.not_evaluated += 1,
        }
    }
}

/// The yanked observations of one workspace unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitYanked {
    /// The unit root.
    pub root: String,
    /// The result for each resolved package, in inventory order.
    pub packages: Vec<YankedPackage>,
}

/// The yanked observation of a revision, separate from advisory matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YankedAnswer {
    /// What was done with the snapshot.
    pub index: IndexReport,
    /// The package states over every unit.
    pub totals: YankedCounts,
    /// One result per workspace unit.
    pub units: Vec<UnitYanked>,
}

/// The snapshot after it was read.
struct IndexEvaluation {
    report: IndexReport,
    parsed: Option<ParsedIndex>,
}

fn report(status: FeedStatus, problem: Option<String>, pinned: bool) -> IndexReport {
    IndexReport {
        origin: None,
        digest: None,
        pinned,
        bytes: None,
        status,
        problem,
        freshness: FeedFreshness::Unchecked,
        generated: None,
        entries_seen: 0,
        entries_rejected: 0,
    }
}

fn unusable(report: IndexReport) -> IndexEvaluation {
    IndexEvaluation {
        report,
        parsed: None,
    }
}

fn evaluate_index(query: &IndexQuery, max_bytes: usize) -> IndexEvaluation {
    let pinned = query.expected_digest.is_some();
    let (origin, bytes) = match &query.index {
        FeedSupply::Absent => {
            return unusable(report(
                FeedStatus::Absent,
                Some("no registry index snapshot was given".to_string()),
                pinned,
            ));
        }
        FeedSupply::Unreadable { reason } => {
            return unusable(report(FeedStatus::Unreadable, Some(reason.clone()), pinned));
        }
        FeedSupply::Bytes { origin, bytes } => (origin, bytes),
    };
    let digest = ContentDigest::from_bytes(bytes);
    let mut out = report(FeedStatus::Usable, None, pinned);
    out.origin = Some(origin.clone());
    out.digest = Some(digest.as_hex().to_string());
    out.bytes = Some(bytes.len());
    if let Some(expected) = &query.expected_digest
        && *expected != digest
    {
        out.status = FeedStatus::DigestMismatch;
        out.problem = Some(format!(
            "the snapshot digest {} is not the pinned digest {}",
            digest.as_hex(),
            expected.as_hex()
        ));
        return unusable(out);
    }
    let parsed = match parse_index(bytes, max_bytes) {
        Ok(parsed) => parsed,
        Err(error) => {
            out.status = status_of(&error);
            out.problem = Some(error.to_string());
            return unusable(out);
        }
    };
    out.freshness = freshness_at(
        parsed.generated.as_ref().map(|(_, unix)| *unix),
        query.max_age_days,
        query.now_unix,
    );
    out.generated = parsed.generated.as_ref().map(|(text, _)| text.clone());
    out.entries_seen = parsed.entries_seen;
    out.entries_rejected = parsed.entries_rejected;
    IndexEvaluation {
        report: out,
        parsed: Some(parsed),
    }
}

fn unknown(reason: YankedReason) -> (YankedState, Vec<YankedReason>) {
    (YankedState::Unknown, vec![reason])
}

fn judge(
    index: &IndexEvaluation,
    name: &str,
    version: &str,
    from_registry: bool,
) -> (YankedState, Vec<YankedReason>) {
    if !from_registry {
        return (
            YankedState::NotEvaluated,
            vec![YankedReason::SourceNotInRegistry],
        );
    }
    let Some(parsed) = &index.parsed else {
        return unknown(YankedReason::IndexUnavailable);
    };
    if matches!(
        index.report.freshness,
        FeedFreshness::Stale | FeedFreshness::Undated
    ) {
        return unknown(YankedReason::IndexStale);
    }
    match parsed.state_of(name, version) {
        None => unknown(YankedReason::EntryAbsent),
        Some(EntryState::Unreadable) => unknown(YankedReason::EntryUnparseable),
        Some(EntryState::Conflicting) => unknown(YankedReason::EntryConflict),
        Some(EntryState::Yanked) => (YankedState::Yanked, Vec::new()),
        Some(EntryState::NotYanked) => (YankedState::NotYanked, Vec::new()),
    }
}

fn unit_yanked(unit: &WorkspaceInventory, index: &IndexEvaluation) -> UnitYanked {
    let packages = unit
        .packages
        .iter()
        .map(|package| {
            let (state, reasons) = if unit.lockfile.is_none() {
                (YankedState::NotEvaluated, vec![YankedReason::NoLockfile])
            } else {
                judge(
                    index,
                    &package.name,
                    &package.version,
                    package.source.is_default_registry(),
                )
            };
            YankedPackage {
                package: package.id.clone(),
                name: package.name.clone(),
                version: package.version.clone(),
                state,
                reasons,
            }
        })
        .collect();
    UnitYanked {
        root: unit.root.clone(),
        packages,
    }
}

/// The yanked observation over the units of an inventory. Pure.
pub fn observe_yanked(
    units: &[WorkspaceInventory],
    query: &IndexQuery,
    max_bytes: usize,
) -> YankedAnswer {
    let index = evaluate_index(query, max_bytes);
    let units: Vec<UnitYanked> = units.iter().map(|unit| unit_yanked(unit, &index)).collect();
    let mut totals = YankedCounts::default();
    for package in units.iter().flat_map(|unit| &unit.packages) {
        totals.add(package.state);
    }
    YankedAnswer {
        index: index.report,
        totals,
        units,
    }
}

/// Answers the advisory `query` and, from the same inventory, the yanked
/// observation `index_query`. The two stay separate values.
pub fn answer_with_yanked(
    reader: &dyn RevisionReader,
    source: &SourceRef,
    query: &AdvisoryQuery,
    index_query: &IndexQuery,
    inventory_limits: &InventoryLimits,
    feed_limits: &FeedLimits,
    extraction: &dyn SourceExtraction,
) -> Result<(AdvisoryAnswer, YankedAnswer), ScmError> {
    let packages = inventory(
        reader,
        source,
        &InventoryQuery {
            revision: query.revision.clone(),
            base: None,
            dependents: None,
            path: query.path.clone(),
            distribution: None,
        },
        inventory_limits,
        None,
        extraction,
    )?;
    let advisories = correlate_inventory(&packages, evaluate_feed(query, feed_limits));
    let yanked = observe_yanked(&packages.units, index_query, feed_limits.max_bytes);
    Ok((advisories, yanked))
}

#[cfg(test)]
mod tests;
