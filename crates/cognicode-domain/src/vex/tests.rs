//! The rules of the VEX vocabulary, said in the vocabulary's own terms.
//!
//! These tests hold the line the whole module stands on: **the absence of a
//! path is not a clean bill**. A path that was found is a proof; a path that
//! was not found is a statement about a search, and it is only a statement
//! when the search was complete and bounded. Without the four things a
//! `not_affected` statement needs, the proposal says `under_investigation`.

use super::reachability::{ReachabilityFinding, assess, coverage_of, method_boundaries};
use super::*;
use crate::domain::advisory_matching::{AdvisoryHit, Certainty};
use crate::domain::dependency_inventory::declared::DependencyKind;
use crate::domain::value_objects::snapshot_key::SnapshotKey;

/// The advisory the proposals are about.
fn advisory() -> AdvisoryHit {
    AdvisoryHit {
        id: "RUSTSEC-2099-0001".to_string(),
        aliases: vec!["CVE-2099-0001".to_string()],
        certainty: Certainty::Affected,
        fixed_in: vec!["1.0.1".to_string()],
        summary: None,
        modified: "2099-01-10T00:00:00Z".to_string(),
    }
}

/// The package the proposals are about.
fn package() -> PackageIdentity {
    PackageIdentity {
        id: "vuln-lib@1.0.0".to_string(),
        name: "vuln-lib".to_string(),
        version: "1.0.0".to_string(),
        purl: Some("pkg:cargo/vuln-lib@1.0.0".to_string()),
    }
}

/// The basis the proposals are computed over.
fn basis() -> ProposalBasis {
    ProposalBasis {
        revision: "rev-head".to_string(),
        content_digest: "a".repeat(64),
        lock_digest: Some("b".repeat(64)),
        resolved_digest: "c".repeat(64),
        feed_digest: Some("d".repeat(64)),
        snapshot: SnapshotKey::for_current_analyzer("workspace"),
    }
}

/// A proposal with the reach and the coverage the caller sets.
fn proposal(reachability: Reachability, coverage: SearchCoverage) -> VexProposal {
    VexProposal {
        package: package(),
        advisory: advisory(),
        status: VexStatus::UnderInvestigation,
        reachability,
        path: None,
        coverage,
        declaration: DeclarationBinding {
            kind: DependencyKind::Normal,
            target: None,
            members: vec!["app".to_string()],
            features: Vec::new(),
        },
        basis: basis(),
        evidence: vec![EvidenceCitation {
            kind: CitationKind::InventoryRecord,
            reference: "inventory:vuln-lib@1.0.0".to_string(),
            digest: Some("c".repeat(64)),
        }],
        justification: None,
        authorization: None,
        artifact: None,
        notes: Vec::new(),
    }
}

/// The justification, the authorisation and the digest: the three that
/// accompany the evidence.
fn the_three() -> (
    NormativeJustification,
    OperatorAuthorization,
    ArtifactFingerprint,
) {
    (
        NormativeJustification {
            policy: "release-policy/v1".to_string(),
            rule: "a package whose vulnerable code is not in the execute path".to_string(),
            citation: "docs/release-policy.md#execute-path".to_string(),
        },
        OperatorAuthorization {
            subject: "vuln-lib@1.0.0".to_string(),
            granted_by: "operator".to_string(),
            granted_at_unix: 0,
            scope: "vex/vuln-lib@1.0.0".to_string(),
        },
        ArtifactFingerprint {
            algorithm: "sha256".to_string(),
            value: "e".repeat(64),
        },
    )
}

#[test]
fn an_absent_path_over_a_complete_and_bounded_search_is_no_path_with_coverage() {
    let finding = ReachabilityFinding {
        path: None,
        coverage: coverage_of("the runtime code", 12, true, Vec::new()),
    };

    assert_eq!(assess(&finding), Reachability::NoPathWithCoverage);
}

#[test]
fn an_absent_path_over_a_search_with_a_hole_in_it_is_unknown() {
    let finding = ReachabilityFinding {
        path: None,
        coverage: coverage_of(
            "the runtime code",
            12,
            true,
            vec![ReachabilityGap::FileSkipped],
        ),
    };

    assert_eq!(assess(&finding), Reachability::Unknown);
}

#[test]
fn an_absent_path_over_an_unbounded_search_is_unknown() {
    let finding = ReachabilityFinding {
        path: None,
        coverage: coverage_of("the runtime code", 12, false, Vec::new()),
    };

    assert_eq!(assess(&finding), Reachability::Unknown);
}

#[test]
fn a_found_path_is_reachable_whatever_the_holes_of_the_search() {
    let finding = ReachabilityFinding {
        path: Some(ReachabilityPath { hops: Vec::new() }),
        coverage: coverage_of(
            "the runtime code",
            12,
            true,
            vec![ReachabilityGap::FileSkipped],
        ),
    };

    assert_eq!(assess(&finding), Reachability::Reachable);
}

#[test]
fn a_package_that_is_only_a_development_dependency_is_not_a_hole_in_the_search() {
    // The gap is published, so the reader knows the package is not part of
    // the runtime; it does not make the search unfinished.
    assert!(!ReachabilityGap::TestOnlyDependency.could_hide_a_path());

    // A hole that could hide a path does.
    assert!(ReachabilityGap::FileSkipped.could_hide_a_path());
    assert!(ReachabilityGap::ExternalDependencyNotObserved.could_hide_a_path());
    assert!(ReachabilityGap::AmbiguousSource.could_hide_a_path());
}

#[test]
fn the_boundaries_of_the_method_are_published_with_every_proposal() {
    let boundaries = method_boundaries();

    assert!(boundaries.contains(&ReachabilityGap::ReflectionNotResolved));
    assert!(boundaries.contains(&ReachabilityGap::ForeignFunctionNotResolved));
    assert!(boundaries.contains(&ReachabilityGap::MacroExpansionNotResolved));
}

#[test]
fn not_affected_needs_a_justification_an_authorisation_and_a_digest() {
    let (justification, authorization, artifact) = the_three();
    let coverage = coverage_of("the runtime code", 12, true, Vec::new());

    // Without the three, the search says nothing about the package.
    let mut without = proposal(Reachability::NoPathWithCoverage, coverage.clone());
    assert!(!without.may_say_not_affected());
    assert_eq!(without.status_of(), VexStatus::UnderInvestigation);

    without.justification = Some(justification.clone());
    assert!(!without.may_say_not_affected());

    without.authorization = Some(authorization.clone());
    assert!(!without.may_say_not_affected());

    without.artifact = Some(artifact.clone());
    assert!(without.may_say_not_affected());
    assert_eq!(without.status_of(), VexStatus::NotAffected);
}

#[test]
fn an_unknown_reach_is_never_not_affected_however_much_it_carries() {
    let (justification, authorization, artifact) = the_three();
    let mut unknown = proposal(
        Reachability::Unknown,
        coverage_of(
            "the runtime code",
            12,
            true,
            vec![ReachabilityGap::ExternalDependencyNotObserved],
        ),
    );
    unknown.justification = Some(justification);
    unknown.authorization = Some(authorization);
    unknown.artifact = Some(artifact);

    assert!(!unknown.evidence_is_sufficient());
    assert!(!unknown.may_say_not_affected());
    assert_eq!(unknown.status_of(), VexStatus::UnderInvestigation);
}

#[test]
fn a_reachable_package_is_affected_and_nothing_else() {
    let reachable = proposal(
        Reachability::Reachable,
        coverage_of("the runtime code", 12, true, Vec::new()),
    );

    assert_eq!(reachable.status_of(), VexStatus::Affected);
}

#[test]
fn the_proposal_is_stale_when_the_code_the_lock_or_the_advisory_changes() {
    let proposal = proposal(
        Reachability::NoPathWithCoverage,
        coverage_of("the runtime code", 12, true, Vec::new()),
    );

    assert!(!proposal.is_stale_against(&basis()));

    let mut code_changed = basis();
    code_changed.content_digest = "f".repeat(64);
    assert!(proposal.is_stale_against(&code_changed));

    let mut lock_changed = basis();
    lock_changed.resolved_digest = "9".repeat(64);
    assert!(proposal.is_stale_against(&lock_changed));

    let mut advisory_changed = basis();
    advisory_changed.feed_digest = Some("8".repeat(64));
    assert!(proposal.is_stale_against(&advisory_changed));
}

#[test]
fn the_document_carries_no_signature_and_is_identified_by_its_own_digest() {
    let proposal = proposal(
        Reachability::NoPathWithCoverage,
        coverage_of("the runtime code", 12, true, Vec::new()),
    );
    let document = openvex::document(std::slice::from_ref(&proposal), 0);

    // The document says what the proposal says and nothing more.
    assert_eq!(
        document["statements"].as_array().expect("statements").len(),
        1
    );
    assert_eq!(document["statements"][0]["status"], "under_investigation");
    assert!(document.get("signature").is_none());
    assert!(document.get("author").is_none());
    assert!(document.get("tool").is_none());

    // The identity of the document is the digest of its content.
    let digest = openvex::digest_of(std::slice::from_ref(&proposal));
    assert!(digest.starts_with("sha256:"));
    assert_eq!(document["@id"], format!("urn:{digest}"));

    // A different statement is a different document.
    let mut other = proposal.clone();
    other.status = VexStatus::NotAffected;
    assert_ne!(openvex::digest_of(&[other]), digest);
}

#[test]
fn the_cyclonedx_document_says_the_same_thing_and_carries_no_signature() {
    let proposal = proposal(
        Reachability::Unknown,
        coverage_of(
            "the runtime code",
            12,
            true,
            vec![ReachabilityGap::ExternalDependencyNotObserved],
        ),
    );
    let document = cyclonedx::document(std::slice::from_ref(&proposal), 0);

    assert_eq!(
        document["vulnerabilities"][0]["analysis"]["state"],
        "in_triage"
    );
    assert!(document.get("signature").is_none());
    assert!(document.get("author").is_none());

    // The hole the search left is published with the analysis.
    let properties = document["vulnerabilities"][0]["properties"]
        .as_array()
        .expect("properties");
    assert!(properties.iter().any(|property| {
        property["name"] == "vex:gap" && property["value"] == "external_dependency_not_observed"
    }));
}
