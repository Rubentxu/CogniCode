//! The use case behind the VEX proposal.
//!
//! It takes three things that already exist and puts them together: the
//! **resolved inventory** of a revision, the **advisories** of a pinned
//! feed, and the **call graph** of the analysed tree. It reads no lockfile
//! of its own, computes no digest with a hasher of its own, and decides
//! nothing: it publishes a candidate per (package, advisory) and says how
//! far the reach of the package could be established.
//!
//! The three states of the reach are the ones of the domain, and they are
//! reached in one way only:
//!
//! - a path in the graph was found → `reachable`, and the path is published
//!   hop by hop;
//! - no path was found and the search was complete and bounded →
//!   `no_path_with_coverage`, and the coverage says what was searched;
//! - the search could not be completed → `unknown`, and the gaps say why.
//!
//! A package whose code was never in the analysed tree is `unknown`, and a
//! package that is only a development dependency is not reachable by the
//! runtime path, and both are said so in the coverage. **Nothing here ever
//! turns the absence of a path into `not_affected`**: that status needs a
//! normative justification, sufficient evidence, an explicit authorisation
//! and a fixed artefact digest, and the use case refuses to publish it
//! without the four.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::application::advisory_correlation::{
    AdvisoryAnswer, AdvisoryQuery, FeedSupply, correlate_inventory, evaluate_feed,
};
use crate::application::dependency_inventory::{
    InventoryLimits, InventoryQuery, answer as inventory,
};
use crate::application::ports::extraction::SourceExtraction;
use crate::domain::advisory_matching::{AdvisoryHit, PackageResult, PackageState};
use crate::domain::dependency_inventory::declared::{DeclaredOrigin, DependencyKind};
use crate::domain::dependency_inventory::{ResolvedPackage, WorkspaceInventory};
use crate::domain::ports::CallGraphProjectionPort;
use crate::domain::scm::{ContentDigest, RevisionReader, ScmError, SourceRef};
use crate::domain::value_objects::snapshot_key::SnapshotKey;
use crate::domain::vex::model::{
    ApiIdentity, ArtifactFingerprint, CitationKind, DeclarationBinding, EvidenceCitation,
    NormativeJustification, OperatorAuthorization, PackageIdentity, ProposalBasis, Reachability,
    ReachabilityGap, ReachabilityHop, ReachabilityPath, SearchCoverage, VexProposal, VexStatus,
};
use crate::domain::vex::reachability::{
    ReachabilityFinding, assess, belongs_to_package, coverage_of, method_boundaries,
    normalised_crate_name, package_directories,
};
use crate::refactor::apply::{AuthorizationToken, validate_authorization_token_at};

/// How many hops the search follows.
///
/// The search is bounded, and the bound is published with the coverage: a
/// negative claim is a claim inside a named scope, never a claim about the
/// whole world.
const MAX_HOPS: usize = 12;

/// The authorisation of an operator, as it arrives.
///
/// The token is **opaque** and travels by its own channel: it is not
/// derived from the proposal and it is not copied into it. What the
/// proposal keeps is who granted it, when, and what it covers.
#[derive(Debug, Clone, PartialEq)]
pub struct VexAuthorization {
    /// The token the operator issued.
    pub token: AuthorizationToken,
    /// Who granted it.
    pub granted_by: String,
    /// What it covers.
    pub scope: String,
}

/// What the caller asks.
#[derive(Debug, Clone, PartialEq)]
pub struct VexQuery {
    /// The revision whose packages are proposed about.
    pub revision: String,
    /// Restricts the answer to the units under this repository-relative
    /// path.
    pub path: Option<String>,
    /// The advisory feed.
    pub feed: FeedSupply,
    /// The digest the feed is pinned to.
    pub expected_digest: Option<ContentDigest>,
    /// The most days the newest advisory of the feed may be older than
    /// `now_unix`.
    pub max_age_days: Option<u32>,
    /// The current time, in seconds since the Unix epoch.
    pub now_unix: i64,
    /// The authorisation of the operator, when there is one.
    pub authorization: Option<VexAuthorization>,
    /// The normative justification of a `not_affected` statement.
    pub justification: Option<NormativeJustification>,
    /// The digest of the artefact a statement is about.
    pub artifact: Option<ArtifactFingerprint>,
}

/// What supports a `not_affected` statement: the normative justification,
/// the operator's authorisation and the digest of the artefact.
///
/// The three travel together because they mean the same thing — they are
/// what a statement rests on — and because a proposal that carries one of
/// them without the others is not a statement that is nearly supported: it
/// is a statement that is not supported.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Grounds {
    /// The rule that holds the statement up.
    pub justification: Option<NormativeJustification>,
    /// The authorisation of the operator.
    pub authorization: Option<OperatorAuthorization>,
    /// The digest of the artefact the statement is about.
    pub artifact: Option<ArtifactFingerprint>,
}

/// A call the graph could not tie to a declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCall {
    /// The file the call is written in.
    pub origin_file: String,
    /// The line the call is written at.
    pub origin_line: u32,
    /// The name the call names.
    pub target: String,
}

/// What the analysis of the tree could and could not see.
///
/// The caller owns the reading of the tree and hands the facts over; the
/// use case never walks a directory of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GraphCoverage {
    /// The files the walk could not read.
    pub skipped_files: Vec<String>,
    /// The calls the graph could not tie to a declaration.
    pub pending_calls: Vec<PendingCall>,
    /// The relations the repository refused.
    pub rejected_relations: Vec<String>,
}

/// How many proposals there are in each state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct VexCounts {
    /// The proposals published.
    pub total: usize,
    /// The proposals whose package is reachable.
    pub affected: usize,
    /// The proposals whose package is not reachable, with a complete search.
    pub no_path_with_coverage: usize,
    /// The proposals whose reach could not be established.
    pub unknown: usize,
    /// The proposals that say `not_affected`.
    pub not_affected: usize,
}

/// The answer to a [`VexQuery`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VexAnswer {
    /// The revision the proposals are about.
    pub revision: String,
    /// The digest of the advisory feed the proposals were computed against.
    pub feed_digest: Option<String>,
    /// What the proposals were computed over.
    pub basis: ProposalBasis,
    /// The proposals, one per package and advisory.
    pub proposals: Vec<VexProposal>,
    /// How many proposals there are in each state.
    pub counts: VexCounts,
}

impl VexAnswer {
    /// The proposal about a package, when there is one.
    pub fn proposal_for(&self, package: &str) -> Option<&VexProposal> {
        self.proposals
            .iter()
            .find(|proposal| proposal.package.name == package)
    }
}

/// The declaration that binds a package, read from the inventory.
fn binding_of(package: &ResolvedPackage) -> DeclarationBinding {
    let mut members: Vec<String> = Vec::new();
    let mut features: BTreeSet<String> = BTreeSet::new();
    let mut target: Option<String> = None;
    let mut normal = false;
    let mut build = false;
    for declared in &package.declared_by {
        if !members.contains(&declared.member) {
            members.push(declared.member.clone());
        }
        for feature in &declared.declaration.features {
            features.insert(feature.clone());
        }
        if target.is_none() {
            target = declared.declaration.target.clone();
        }
        match declared.declaration.kind {
            DependencyKind::Normal => normal = true,
            DependencyKind::Build => build = true,
            DependencyKind::Development => {}
        }
    }
    let kind = if normal {
        DependencyKind::Normal
    } else if build {
        DependencyKind::Build
    } else {
        DependencyKind::Development
    };
    DeclarationBinding {
        kind,
        target,
        members,
        features: features.into_iter().collect(),
    }
}

/// The directories the inventory says hold the code of the package.
///
/// A path dependency names its own directory, and the inventory keeps that
/// name: a path relative to the repository root, the same shape the files
/// of the graph carry. It is a declaration, not a guess.
fn declared_directories(package: &ResolvedPackage) -> BTreeSet<PathBuf> {
    let mut directories = BTreeSet::new();
    for declared in &package.declared_by {
        if let DeclaredOrigin::Path { path } = &declared.declaration.origin {
            directories.insert(PathBuf::from(path));
        }
    }
    directories
}

/// The identity of an API, as the graph holds it.
fn api_of(
    projection: &dyn CallGraphProjectionPort,
    id: &crate::domain::aggregates::SymbolId,
) -> Option<ApiIdentity> {
    let symbol = projection.resolve_symbol(id)?;
    Some(ApiIdentity {
        symbol: id.as_str().to_string(),
        name: symbol.name().to_string(),
        kind: format!("{:?}", symbol.kind()),
        file: symbol.location().file().to_string(),
        line: symbol.location().line(),
    })
}

/// The assessment of one package: the path, the coverage, and the reach.
struct Assessment {
    /// The path, when one was found.
    path: Option<ReachabilityPath>,
    /// What the search covered.
    coverage: SearchCoverage,
}

/// The reach of one package, over the graph of the tree.
fn assess_package(
    package: &ResolvedPackage,
    projection: &dyn CallGraphProjectionPort,
    coverage: &GraphCoverage,
    binding: &DeclarationBinding,
) -> Assessment {
    let mut gaps = method_boundaries();

    // The scope of the search: the runtime code of the tree, over the
    // static call graph. It is named, so a negative claim is a claim
    // inside it and not beyond it.
    let mut scope = format!(
        "the runtime code of the analysed tree, over the static call graph, up to {MAX_HOPS} hops; \
         the reader does not follow a reflection, a foreign function or a macro expansion"
    );

    // A package that is only a development dependency is not part of the
    // runtime: the scope says so, and the search still runs. A path that
    // is found is a proof whatever the declaration says, and its absence
    // is a statement about the runtime scope, not about the package.
    let test_only = binding.is_test_only();
    if test_only {
        gaps.push(ReachabilityGap::TestOnlyDependency);
        scope = format!(
            "{scope}; the runtime scope holds no development dependency, and {} is declared as one",
            package.name
        );
    }

    // The files the graph holds: the only place the code of the tree is
    // known from.
    let files: Vec<&str> = projection
        .symbol_index()
        .keys()
        .filter_map(|id| projection.resolve_symbol(id))
        .map(|symbol| symbol.location().file())
        .collect();
    let symbols_examined = files.len();

    // The code of the package: the directories of the tree that carry its
    // name, and the ones the inventory declares.
    let observed = package_directories(&files, &package.name);
    let declared = declared_directories(package);
    let directories: BTreeSet<PathBuf> = if observed.len() == 1 {
        observed.clone()
    } else if observed.len() > 1 {
        // More than one directory carries the name: the code the proposal
        // would be about is ambiguous, and the proposal says so instead of
        // choosing one.
        let selected: BTreeSet<PathBuf> = declared
            .iter()
            .filter(|directory| observed.contains(*directory))
            .cloned()
            .collect();
        if selected.len() == 1 {
            selected
        } else {
            gaps.push(ReachabilityGap::AmbiguousSource);
            return Assessment {
                path: None,
                coverage: coverage_of(scope, symbols_examined, true, gaps),
            };
        }
    } else if test_only {
        // The tree holds no code for the package, and it is not expected
        // to: the runtime scope does not hold a development dependency, so
        // the search over that scope is complete and says so.
        return Assessment {
            path: None,
            coverage: coverage_of(scope, symbols_examined, true, gaps),
        };
    } else {
        // The tree holds no code for the package: a registry dependency
        // has none here, and nothing was read that could say whether it is
        // reached. The search could not be completed, so the reach is
        // unknown — never absent.
        gaps.push(ReachabilityGap::ExternalDependencyNotObserved);
        return Assessment {
            path: None,
            coverage: coverage_of(scope, symbols_examined, true, gaps),
        };
    };

    // The symbols of the package.
    let mut owned: Vec<&crate::domain::aggregates::SymbolId> = projection
        .symbol_index()
        .keys()
        .filter(|id| {
            projection
                .resolve_symbol(id)
                .is_some_and(|symbol| belongs_to_package(symbol.location().file(), &directories))
        })
        .collect();
    owned.sort_by(|left, right| left.as_str().cmp(right.as_str()));

    // The holes of this search: a file the walk could not read, a call the
    // graph could not tie to a declaration, a relation the repository
    // refused. Any of them could hide the path the search did not find.
    if !coverage.skipped_files.is_empty() {
        gaps.push(ReachabilityGap::FileSkipped);
    }
    if !coverage.rejected_relations.is_empty() {
        gaps.push(ReachabilityGap::RelationRefused);
    }
    let crate_name = normalised_crate_name(&package.name);
    if coverage.pending_calls.iter().any(|call| {
        let target = call.target.to_lowercase();
        target.contains(&crate_name) || target.contains(&package.name.to_lowercase())
    }) {
        gaps.push(ReachabilityGap::ReferenceWithoutDeclaration);
    }

    // The search: does anything outside the package reach it?
    for symbol in &owned {
        let predecessors = projection.find_impact_radius(symbol, MAX_HOPS);
        let mut entry_points: Vec<&crate::domain::aggregates::SymbolId> = predecessors
            .iter()
            .filter(|id| !owned.contains(id))
            .filter(|id| {
                projection
                    .resolve_symbol(id)
                    .is_some_and(|symbol| !symbol.is_test())
            })
            .collect();
        entry_points.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        let Some(entry) = entry_points.first() else {
            continue;
        };
        let Some(explanation) = projection.explain_path(entry, symbol) else {
            continue;
        };
        let hops: Vec<ReachabilityHop> = explanation
            .hops
            .iter()
            .filter_map(|hop| {
                Some(ReachabilityHop {
                    from: api_of(projection, &hop.from)?,
                    to: api_of(projection, &hop.to)?,
                    dependency_type: hop.dependency_type,
                    confidence: hop.confidence,
                    rationale: hop.rationale.clone(),
                })
            })
            .collect();
        return Assessment {
            path: Some(ReachabilityPath { hops }),
            coverage: coverage_of(scope, symbols_examined, true, gaps),
        };
    }

    Assessment {
        path: None,
        coverage: coverage_of(scope, symbols_examined, true, gaps),
    }
}

/// The evidence the proposal rests on.
fn evidence_of(
    package: &ResolvedPackage,
    unit: &WorkspaceInventory,
    advisory: &AdvisoryHit,
) -> Vec<EvidenceCitation> {
    let mut evidence = vec![EvidenceCitation {
        kind: CitationKind::InventoryRecord,
        reference: format!("inventory:{}@{}", package.name, package.version),
        digest: Some(unit.resolved_digest.clone()),
    }];
    if let Some(lockfile) = &unit.lockfile {
        evidence.push(EvidenceCitation {
            kind: CitationKind::Lockfile,
            reference: format!("lockfile:{}", lockfile.path),
            digest: Some(lockfile.digest.clone()),
        });
    }
    evidence.push(EvidenceCitation {
        kind: CitationKind::AdvisoryRecord,
        reference: format!("advisory:{}", advisory.id),
        digest: None,
    });
    evidence
}

/// The proposals of one unit.
fn proposals_of(
    unit: &WorkspaceInventory,
    packages: &[PackageResult],
    basis: &ProposalBasis,
    projection: &dyn CallGraphProjectionPort,
    coverage: &GraphCoverage,
    grounds: &Grounds,
) -> Vec<VexProposal> {
    let mut proposals = Vec::new();
    for package in &unit.packages {
        let Some(result) = packages.iter().find(|result| result.package == package.id) else {
            continue;
        };
        if result.state != PackageState::Affected {
            continue;
        }
        let binding = binding_of(package);
        let assessment = assess_package(package, projection, coverage, &binding);
        let finding = ReachabilityFinding {
            path: assessment.path.clone(),
            coverage: assessment.coverage.clone(),
        };
        let reachability = assess(&finding);
        for advisory in &result.advisories {
            let mut proposal = VexProposal {
                package: PackageIdentity {
                    id: package.id.clone(),
                    name: package.name.clone(),
                    version: package.version.clone(),
                    purl: package.purl.clone(),
                },
                advisory: advisory.clone(),
                status: VexStatus::UnderInvestigation,
                reachability,
                path: assessment.path.clone(),
                coverage: assessment.coverage.clone(),
                declaration: binding.clone(),
                basis: basis.clone(),
                evidence: evidence_of(package, unit, advisory),
                justification: grounds.justification.clone(),
                authorization: grounds.authorization.clone(),
                artifact: grounds.artifact.clone(),
                notes: Vec::new(),
            };
            proposal.status = proposal.status_of();
            proposals.push(proposal);
        }
    }
    proposals
}

/// Answers the query over the revisions the reader serves.
///
/// The use case reads the inventory once and correlates it with the feed
/// once; the proposals are built from what those two say and from the
/// graph, and nothing else is read.
#[allow(clippy::too_many_arguments)] // the facts of the answer, one by one
pub fn answer(
    reader: &dyn RevisionReader,
    source: &SourceRef,
    query: &VexQuery,
    inventory_limits: &InventoryLimits,
    feed_limits: &crate::domain::advisory_matching::FeedLimits,
    projection: &dyn CallGraphProjectionPort,
    coverage: &GraphCoverage,
    extraction: &dyn SourceExtraction,
) -> Result<VexAnswer, ScmError> {
    let inventory_query = InventoryQuery {
        revision: query.revision.clone(),
        base: None,
        dependents: None,
        path: query.path.clone(),
        distribution: None,
    };
    let packages = inventory(
        reader,
        source,
        &inventory_query,
        inventory_limits,
        None,
        extraction,
    )?;
    let advisory_query = AdvisoryQuery {
        revision: query.revision.clone(),
        path: query.path.clone(),
        feed: query.feed.clone(),
        expected_digest: query.expected_digest.clone(),
        max_age_days: query.max_age_days,
        now_unix: query.now_unix,
    };
    let feed = evaluate_feed(&advisory_query, feed_limits);
    let advisories: AdvisoryAnswer = correlate_inventory(&packages, feed);

    // The authorisation is validated before anything is published: a token
    // that is empty or stale authorises nothing, and the answer says so
    // by carrying no authorisation at all.
    let authorization = query.authorization.as_ref().and_then(|authorization| {
        let now = chrono::DateTime::from_timestamp(query.now_unix, 0)?;
        validate_authorization_token_at(&authorization.token, now).ok()?;
        Some(OperatorAuthorization {
            subject: authorization.scope.clone(),
            granted_by: authorization.granted_by.clone(),
            granted_at_unix: authorization.token.created_at.timestamp(),
            scope: authorization.scope.clone(),
        })
    });

    let grounds = Grounds {
        justification: query.justification.clone(),
        authorization: authorization.clone(),
        artifact: query.artifact.clone(),
    };

    let root = PathBuf::from(source.project());
    let mut proposals: Vec<VexProposal> = Vec::new();
    for unit in &packages.units {
        // The unit is matched by its root, not by its position: a proposal
        // that names the packages of another unit would say something true
        // about the wrong workspace.
        let unit_packages = advisories
            .units
            .iter()
            .find(|advisories| advisories.root == unit.root)
            .map(|advisories| advisories.packages.as_slice())
            .unwrap_or(&[]);
        let basis = ProposalBasis {
            revision: packages.revision.revision.clone(),
            content_digest: packages.revision.content_digest.clone(),
            lock_digest: unit
                .lockfile
                .as_ref()
                .map(|lockfile| lockfile.digest.clone()),
            resolved_digest: unit.resolved_digest.clone(),
            feed_digest: advisories.feed.digest.clone(),
            snapshot: SnapshotKey::for_current_analyzer(root.to_string_lossy().into_owned()),
        };
        proposals.extend(proposals_of(
            unit,
            unit_packages,
            &basis,
            projection,
            coverage,
            &grounds,
        ));
    }

    let mut counts = VexCounts::default();
    for proposal in &proposals {
        counts.total += 1;
        match proposal.reachability {
            Reachability::Reachable => counts.affected += 1,
            Reachability::NoPathWithCoverage => counts.no_path_with_coverage += 1,
            Reachability::Unknown => counts.unknown += 1,
        }
        if proposal.status == VexStatus::NotAffected {
            counts.not_affected += 1;
        }
    }

    let basis = proposals
        .first()
        .map(|proposal| proposal.basis.clone())
        .unwrap_or_else(|| ProposalBasis {
            revision: packages.revision.revision.clone(),
            content_digest: packages.revision.content_digest.clone(),
            lock_digest: None,
            resolved_digest: String::new(),
            feed_digest: advisories.feed.digest.clone(),
            snapshot: SnapshotKey::for_current_analyzer(root.to_string_lossy().into_owned()),
        });

    Ok(VexAnswer {
        revision: packages.revision.revision.clone(),
        feed_digest: advisories.feed.digest.clone(),
        basis,
        proposals,
        counts,
    })
}
