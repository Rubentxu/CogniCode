//! The dependency edges an SBOM states, against the resolved graph.
//!
//! Three states have to stay apart: the edges the document states and the
//! resolved graph also has, the edges only one of the two has, and the
//! document that says nothing about edges at all. The last one is not a
//! document that states there are none, and the report says so.

use super::*;
use crate::domain::dependency_inventory::units::{SourceFile, UnitInput};
use crate::domain::dependency_inventory::{WorkspaceInventory, inventory_unit};
use serde_json::{Value, json};

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const SUM: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// app -> serde -> serde_derive, and app -> itoa.
fn unit() -> WorkspaceInventory {
    let lock = format!(
        "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"serde\", \"itoa\"]\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.5\"\nsource = \"{REGISTRY}\"\nchecksum = \"{SUM}\"\ndependencies = [\"serde_derive\"]\n\n[[package]]\nname = \"serde_derive\"\nversion = \"1.0.5\"\nsource = \"{REGISTRY}\"\nchecksum = \"{SUM}\"\n\n[[package]]\nname = \"itoa\"\nversion = \"1.0.0\"\nsource = \"{REGISTRY}\"\nchecksum = \"{SUM}\"\n"
    );
    inventory_unit(&UnitInput {
        root: String::new(),
        lock: Some(SourceFile {
            path: "Cargo.lock".into(),
            bytes: lock.into_bytes(),
        }),
        manifests: vec![SourceFile {
            path: "Cargo.toml".into(),
            bytes: b"[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\nitoa = \"1\"\n".to_vec(),
        }],
    })
}

fn component(name: &str, version: &str) -> Value {
    json!({
        "type": "library",
        "bom-ref": format!("{name}@{version}"),
        "name": name,
        "version": version,
        "purl": format!("pkg:cargo/{name}@{version}"),
        "scope": "required",
        "hashes": [{"alg": "SHA-256", "content": SUM}],
    })
}

/// A document about `app`, with the dependency entries it states.
fn document(components: Vec<Value>, dependencies: Option<Value>) -> Value {
    let mut document = json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": "urn:uuid:3e671687-395b-41f5-a30f-a58921a69b79",
        "version": 1,
        "metadata": {
            "timestamp": "2024-01-01T00:00:00Z",
            "lifecycles": [{"phase": "build"}],
            "tools": {"components": [{"type": "application", "name": "exporter", "version": "1.0"}]},
            "component": {
                "type": "application",
                "bom-ref": "app@0.1.0",
                "name": "app",
                "version": "0.1.0",
                "purl": "pkg:cargo/app@0.1.0",
            },
        },
        "components": components,
    });
    if let Some(dependencies) = dependencies {
        document["dependencies"] = dependencies;
    }
    document
}

fn report_of(unit: &WorkspaceInventory, document: &Value) -> DistributionReport {
    let bytes = serde_json::to_vec(document).expect("serialisable");
    let parsed = parse_cyclonedx(&bytes, &SbomLimits::default()).expect("readable");
    compare_distribution(unit, &parsed, &ComparisonRequest::default())
}

fn subjects(report: &DistributionReport, kind: DistributionFindingKind) -> Vec<&str> {
    report
        .findings
        .iter()
        .filter(|finding| finding.kind == kind)
        .map(|finding| finding.subject.as_str())
        .collect()
}

fn details(report: &DistributionReport, kind: DistributionFindingKind) -> Vec<&str> {
    report
        .findings
        .iter()
        .filter(|finding| finding.kind == kind)
        .map(|finding| finding.detail.as_str())
        .collect()
}

#[test]
fn an_edge_on_one_side_only_is_reported_by_name() {
    let document = document(
        vec![
            component("serde", "1.0.5"),
            component("serde_derive", "1.0.5"),
            component("itoa", "1.0.0"),
            component("ghost", "9.9.9"),
        ],
        Some(json!([
            {"ref": "app@0.1.0", "dependsOn": ["serde@1.0.5", "ghost@9.9.9"]},
            {"ref": "serde@1.0.5", "dependsOn": ["serde_derive@1.0.5"]},
            {"ref": "serde_derive@1.0.5", "dependsOn": ["itoa@1.0.0"]},
        ])),
    );
    let report = report_of(&unit(), &document);

    assert_eq!(report.edges.statement, EdgeStatement::Stated);
    assert_eq!(
        report.edges.compared, 3,
        "the edges whose two endpoints resolve"
    );
    assert_eq!(report.edges.agreeing, 2);
    assert_eq!(report.edges.only_in_sbom, 1);
    assert_eq!(report.edges.only_resolved, 1);
    assert_eq!(
        report.edges.unresolved, 1,
        "an endpoint that is not a resolved package"
    );
    assert_eq!(
        subjects(&report, DistributionFindingKind::EdgeOnlyInSbom),
        vec!["serde_derive@1.0.5 -> itoa@1.0.0"],
        "the edge the document states and the resolved graph does not have"
    );
    assert_eq!(
        subjects(&report, DistributionFindingKind::EdgeOnlyResolved),
        vec!["app@0.1.0 -> itoa@1.0.0"],
        "the edge the resolved graph has and the document does not state"
    );
    assert_eq!(
        subjects(&report, DistributionFindingKind::EdgeUnresolved),
        vec!["app@0.1.0 -> ghost@9.9.9"],
        "the edge that could not be placed"
    );
}

#[test]
fn a_document_without_dependency_entries_states_nothing_about_edges() {
    let document = document(
        vec![
            component("serde", "1.0.5"),
            component("serde_derive", "1.0.5"),
        ],
        None,
    );
    let report = report_of(&unit(), &document);

    assert_eq!(report.edges.statement, EdgeStatement::NotStated);
    assert_eq!(report.edges.compared, 0);
    assert_eq!(
        report.edges.only_resolved, 0,
        "nothing is held against a document that states nothing"
    );
    assert_eq!(report.edges.only_in_sbom, 0);
    assert!(subjects(&report, DistributionFindingKind::EdgeOnlyResolved).is_empty());
    let stated = details(&report, DistributionFindingKind::EdgesNotStated);
    assert_eq!(stated.len(), 1);
    assert!(
        stated[0].contains("not the same as stating that nothing does"),
        "{stated:?}"
    );
}

#[test]
fn a_document_that_states_no_dependency_of_a_package_is_not_one_that_states_nothing() {
    let document = document(
        vec![
            component("serde", "1.0.5"),
            component("serde_derive", "1.0.5"),
            component("itoa", "1.0.0"),
        ],
        Some(json!([{"ref": "app@0.1.0"}])),
    );
    let report = report_of(&unit(), &document);

    assert_eq!(
        report.edges.statement,
        EdgeStatement::Stated,
        "an entry with no targets states that the element has no dependencies"
    );
    assert!(
        subjects(&report, DistributionFindingKind::EdgesNotStated).is_empty(),
        "this document does state edges: it states that app has none"
    );
    assert_eq!(report.edges.compared, 0);
    assert_eq!(
        subjects(&report, DistributionFindingKind::EdgeOnlyResolved),
        vec!["app@0.1.0 -> itoa@1.0.0", "app@0.1.0 -> serde@1.0.5"],
        "the resolved graph has these dependencies of app and the document states none"
    );
}
