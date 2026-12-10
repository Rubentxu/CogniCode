//! The dependency edges an SBOM states, against the resolved graph.
//!
//! An SBOM states edges as a claim by its producer. Edges are compared by
//! the same identity the component comparison uses (package name and
//! version, from the PURL), and only when both endpoints resolve to a
//! package of the inventory; an endpoint that does not resolve is reported
//! as unresolved, never guessed. A document that declares no dependency
//! edge states nothing about them, which is different from stating that there
//! are none: an element with an entry and no targets states that it has no
//! dependencies, an element with no entry is not described at all, so the
//! resolved graph is only held against elements the document describes.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use super::compare::{
    DistributionFinding, DistributionFindingKind, Identified, Identity, Key, SubjectResolution,
    identify,
};
use super::model::ParsedSbom;
use crate::domain::dependency_inventory::model::WorkspaceInventory;

/// The most edges listed individually per kind; the totals are always given.
const MAX_LISTED_EDGES: usize = 200;

/// Whether the document says anything about dependency edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeStatement {
    /// The document declares no dependency edge: it states nothing about who
    /// depends on whom.
    #[default]
    NotStated,
    /// The document has dependency entries (possibly with no targets).
    Stated,
}

/// The dependency edges of the SBOM against the resolved graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EdgeComparison {
    /// Whether the document states edges at all.
    pub statement: EdgeStatement,
    /// Edges the document states whose endpoints both resolve to packages.
    pub compared: usize,
    /// Compared edges the resolved graph has too.
    pub agreeing: usize,
    /// Compared edges the resolved graph does not have.
    pub only_in_sbom: usize,
    /// Resolved edges from a described package to a listed one that the
    /// document does not state.
    pub only_resolved: usize,
    /// Stated edges with an endpoint that is not a resolved package.
    pub unresolved: usize,
}

fn label(key: &Key) -> String {
    format!("{}@{}", key.0, key.1)
}

fn edge_label(from: &Key, to: &Key) -> String {
    format!("{} -> {}", label(from), label(to))
}

/// The package identity each document-local reference stands for.
fn reference_keys(
    sbom: &ParsedSbom,
    subject: &SubjectResolution,
    items: &[Identified<'_>],
) -> BTreeMap<String, Key> {
    let mut keys = BTreeMap::new();
    for item in items {
        if let (Some(reference), Identity::Cargo(key)) = (&item.component.bom_ref, identify(item)) {
            keys.insert(reference.clone(), key);
        }
    }
    if let (Some(claimed), SubjectResolution::Member { name, version }) =
        (sbom.subject.as_ref(), subject)
        && let Some(reference) = &claimed.bom_ref
    {
        keys.insert(
            reference.clone(),
            (name.clone(), version.clone().unwrap_or_default()),
        );
    }
    keys
}

/// The edges of the resolved graph, by package identity.
fn resolved_graph(unit: &WorkspaceInventory) -> BTreeMap<Key, BTreeSet<Key>> {
    let key_of: BTreeMap<&str, Key> = unit
        .packages
        .iter()
        .map(|package| {
            (
                package.id.as_str(),
                (package.name.clone(), package.version.clone()),
            )
        })
        .collect();
    let mut graph: BTreeMap<Key, BTreeSet<Key>> = BTreeMap::new();
    for package in &unit.packages {
        let slot = graph
            .entry((package.name.clone(), package.version.clone()))
            .or_default();
        slot.extend(
            package
                .dependencies
                .iter()
                .filter_map(|id| key_of.get(id.as_str()).cloned()),
        );
    }
    graph
}

fn finding(kind: DistributionFindingKind, subject: String, detail: &str) -> DistributionFinding {
    DistributionFinding {
        kind,
        subject,
        detail: detail.to_string(),
    }
}

/// Compares the edges `sbom` states with the resolved graph of `unit`.
pub(super) fn compare_edges(
    unit: &WorkspaceInventory,
    sbom: &ParsedSbom,
    subject: &SubjectResolution,
    items: &[Identified<'_>],
) -> (EdgeComparison, Vec<DistributionFinding>) {
    if sbom.declared_dependencies.is_empty() {
        let document = sbom
            .serial_number
            .clone()
            .unwrap_or_else(|| "the document".to_string());
        return (
            EdgeComparison::default(),
            vec![finding(
                DistributionFindingKind::EdgesNotStated,
                document,
                "the document declares no dependency edges: it does not state who depends on whom, which is not the same as stating that nothing does",
            )],
        );
    }
    let keys = reference_keys(sbom, subject, items);
    let graph = resolved_graph(unit);
    let resolve = |reference: &str| keys.get(reference).filter(|key| graph.contains_key(*key));

    let mut stated: BTreeSet<(&Key, &Key)> = BTreeSet::new();
    let mut described: BTreeSet<&Key> = BTreeSet::new();
    let mut findings = Vec::new();
    let mut comparison = EdgeComparison {
        statement: EdgeStatement::Stated,
        ..EdgeComparison::default()
    };
    for (from, targets) in &sbom.declared_dependencies {
        let from_key = resolve(from);
        described.extend(from_key);
        for target in targets {
            match (from_key, resolve(target)) {
                (Some(a), Some(b)) => {
                    stated.insert((a, b));
                }
                _ => {
                    comparison.unresolved += 1;
                    if comparison.unresolved <= MAX_LISTED_EDGES {
                        findings.push(finding(
                            DistributionFindingKind::EdgeUnresolved,
                            format!("{from} -> {target}"),
                            "an endpoint of this dependency entry is not a resolved package, so the edge is not compared",
                        ));
                    }
                }
            }
        }
    }
    comparison.compared = stated.len();
    let listed: BTreeSet<&Key> = keys
        .values()
        .filter(|key| graph.contains_key(*key))
        .collect();
    for &(from, to) in &stated {
        if graph[from].contains(to) {
            comparison.agreeing += 1;
            continue;
        }
        comparison.only_in_sbom += 1;
        if comparison.only_in_sbom <= MAX_LISTED_EDGES {
            findings.push(finding(
                DistributionFindingKind::EdgeOnlyInSbom,
                edge_label(from, to),
                "the SBOM states this dependency and the resolved graph has no such edge",
            ));
        }
    }
    for &from in &described {
        for to in graph[from].iter().filter(|to| listed.contains(to)) {
            if stated.contains(&(from, to)) {
                continue;
            }
            comparison.only_resolved += 1;
            if comparison.only_resolved <= MAX_LISTED_EDGES {
                findings.push(finding(
                    DistributionFindingKind::EdgeOnlyResolved,
                    edge_label(from, to),
                    "the resolved graph has this dependency of a package the SBOM describes and the SBOM does not state it",
                ));
            }
        }
    }
    (comparison, findings)
}
