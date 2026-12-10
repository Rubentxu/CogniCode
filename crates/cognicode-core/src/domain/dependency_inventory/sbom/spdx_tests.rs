use super::*;
use crate::domain::dependency_inventory::units::{SourceFile, UnitInput};
use crate::domain::dependency_inventory::{WorkspaceInventory, inventory_unit};
use serde_json::{Value, json};

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const SUM: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn unit() -> WorkspaceInventory {
    let lock = format!(
        "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"serde\"]\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.5\"\nsource = \"{REGISTRY}\"\nchecksum = \"{SUM}\"\n"
    );
    inventory_unit(&UnitInput {
        root: String::new(),
        lock: Some(SourceFile {
            path: "Cargo.lock".into(),
            bytes: lock.into_bytes(),
        }),
        manifests: vec![SourceFile {
            path: "Cargo.toml".into(),
            bytes:
                b"[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n"
                    .to_vec(),
        }],
    })
}

fn purl_ref(locator: &str) -> Value {
    json!([{
        "referenceCategory": "PACKAGE-MANAGER",
        "referenceType": "purl",
        "referenceLocator": locator,
    }])
}

fn package(id: &str, name: &str, version: &str) -> Value {
    json!({
        "SPDXID": id,
        "name": name,
        "versionInfo": version,
        "checksums": [{"algorithm": "SHA256", "checksumValue": SUM}],
        "externalRefs": purl_ref(&format!("pkg:cargo/{name}@{version}")),
    })
}

fn document(packages: Vec<Value>, relationships: Vec<Value>) -> Value {
    json!({
        "spdxVersion": "SPDX-2.3",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": "app",
        "documentNamespace": "https://sbom.example.test/app",
        "creationInfo": {
            "created": "2024-01-01T00:00:00Z",
            "creators": ["Tool: exporter-1.0", "Organization: Example"],
        },
        "packages": packages,
        "relationships": relationships,
    })
}

fn describes(id: &str) -> Value {
    json!({"spdxElementId": "SPDXRef-DOCUMENT", "relationshipType": "DESCRIBES", "relatedSpdxElement": id})
}

fn agreeing() -> Value {
    document(
        vec![
            package("SPDXRef-app", "app", "0.1.0"),
            package("SPDXRef-serde", "serde", "1.0.5"),
        ],
        vec![describes("SPDXRef-app")],
    )
}

fn bytes(document: &Value) -> Vec<u8> {
    serde_json::to_vec(document).expect("serialisable")
}

fn parse(document: &Value) -> ParsedSbom {
    parse_sbom(&bytes(document), &SbomLimits::default()).expect("readable")
}

fn kinds(parsed: &ParsedSbom) -> Vec<SbomDiagnosticKind> {
    parsed.diagnostics.iter().map(|d| d.kind).collect()
}

#[test]
fn an_spdx_document_is_selected_by_its_spdx_version_and_read_into_the_shared_model() {
    let parsed = parse(&agreeing());

    assert_eq!(parsed.format, SbomFormat::Spdx);
    assert_eq!(parsed.claim().format, "spdx");
    assert_eq!(parsed.spec_version, "SPDX-2.3");
    assert_eq!(
        parsed.serial_number.as_deref(),
        Some("https://sbom.example.test/app")
    );
    assert_eq!(parsed.tools, ["exporter-1.0"]);
    assert_eq!(parsed.stage, SbomStage::Unstated);
    let subject = parsed.subject.as_ref().expect("the described package");
    assert_eq!((subject.name.as_str(), subject.sha256.len()), ("app", 1));
    assert_eq!(parsed.components.len(), 1, "the subject is not a component");
    assert_eq!(
        parsed.components[0].purl.as_deref(),
        Some("pkg:cargo/serde@1.0.5")
    );
    assert_eq!(parsed.components[0].sha256, [SUM]);
    assert_eq!(parsed.diagnostics_total, 0, "{:?}", parsed.diagnostics);
    assert_eq!(parsed.dependency_edges, 1);
}

#[test]
fn the_existing_comparison_runs_on_an_spdx_document() {
    let report = compare_distribution(&unit(), &parse(&agreeing()), &ComparisonRequest::default());

    assert_eq!(report.claim.format, "spdx");
    assert_eq!(
        report.findings.iter().map(|f| f.kind).collect::<Vec<_>>(),
        vec![DistributionFindingKind::EdgesNotStated],
        "the document declares no dependency edge"
    );
    assert_eq!(report.counts.listed, 1);
}

#[test]
fn an_spdx_document_with_a_relationship_that_is_not_a_dependency_states_no_edges() {
    let parsed = parse(&agreeing());
    let report = compare_distribution(&unit(), &parsed, &ComparisonRequest::default());

    assert_eq!(
        parsed.dependency_entries, 1,
        "the document has one relationship, and it is not a dependency"
    );
    assert_eq!(
        report.edges.statement,
        EdgeStatement::NotStated,
        "a DESCRIBES relationship declares no dependency edge"
    );
    assert_eq!(report.edges.compared, 0);
    assert_eq!(report.edges.only_resolved, 0, "nothing is held against it");
    let stated = report
        .findings
        .iter()
        .find(|finding| finding.kind == DistributionFindingKind::EdgesNotStated)
        .expect("the finding");
    assert!(
        stated.detail.contains("declares no dependency edges"),
        "{stated:?}"
    );
}

#[test]
fn a_package_without_a_purl_external_ref_is_reported_and_not_matched_by_name() {
    let mut bare = package("SPDXRef-serde", "serde", "1.0.5");
    bare["externalRefs"] = json!([{
        "referenceCategory": "OTHER",
        "referenceType": "purl",
        "referenceLocator": "pkg:cargo/serde@1.0.5",
    }]);
    let document = document(vec![bare], vec![]);

    let parsed = parse(&document);

    assert!(kinds(&parsed).contains(&SbomDiagnosticKind::MissingPurl));
    assert_eq!(parsed.components[0].purl, None);
    let report = compare_distribution(&unit(), &parsed, &ComparisonRequest::default());
    assert_eq!(report.counts.listed, 0, "{:?}", report.findings);
}

#[test]
fn an_invalid_or_ambiguous_purl_is_reported() {
    let mut bad = package("SPDXRef-a", "a", "1");
    bad["externalRefs"] = purl_ref("not a purl");
    let mut two = package("SPDXRef-b", "b", "1");
    two["externalRefs"] = json!([
        purl_ref("pkg:cargo/b@1")[0].clone(),
        purl_ref("pkg:cargo/b@2")[0].clone()
    ]);

    let parsed = parse(&document(vec![bad, two], vec![]));

    assert!(kinds(&parsed).contains(&SbomDiagnosticKind::InvalidPurl));
    assert!(kinds(&parsed).contains(&SbomDiagnosticKind::MissingPurl));
    assert!(parsed.components.iter().all(|c| c.purl.is_none()));
}

#[test]
fn a_duplicate_spdxid_and_an_unresolved_relationship_are_reported_not_resolved() {
    let document = document(
        vec![
            package("SPDXRef-app", "app", "0.1.0"),
            package("SPDXRef-serde", "serde", "1.0.5"),
            package("SPDXRef-serde", "serde", "1.0.6"),
        ],
        vec![
            describes("SPDXRef-app"),
            json!({"spdxElementId": "SPDXRef-serde", "relationshipType": "DEPENDS_ON", "relatedSpdxElement": "SPDXRef-ghost"}),
            json!({"spdxElementId": "SPDXRef-serde", "relationshipType": "DEPENDS_ON", "relatedSpdxElement": "NOASSERTION"}),
        ],
    );

    let parsed = parse(&document);

    let found = kinds(&parsed);
    assert!(found.contains(&SbomDiagnosticKind::DuplicateSpdxId));
    assert!(found.contains(&SbomDiagnosticKind::UnresolvedRelationship));
    assert_eq!(parsed.diagnostics_total, 2, "{:?}", parsed.diagnostics);
    assert_eq!(parsed.components.len(), 2, "both duplicates are kept");
}

#[test]
fn a_document_that_does_not_describe_one_package_has_no_subject() {
    let none = parse(&document(
        vec![package("SPDXRef-serde", "serde", "1.0.5")],
        vec![],
    ));
    let many = parse(&document(
        vec![
            package("SPDXRef-a", "a", "1"),
            package("SPDXRef-b", "b", "1"),
        ],
        vec![describes("SPDXRef-a"), describes("SPDXRef-b")],
    ));

    for parsed in [none, many] {
        assert!(parsed.subject.is_none());
        assert!(kinds(&parsed).contains(&SbomDiagnosticKind::MissingSubject));
    }
}

#[test]
fn the_same_bounds_refuse_an_oversized_spdx_document() {
    let large = SbomLimits {
        max_bytes: 10,
        ..SbomLimits::default()
    };
    let components = SbomLimits {
        max_components: 0,
        ..SbomLimits::default()
    };
    let edges = SbomLimits {
        max_edges: 0,
        ..SbomLimits::default()
    };
    let raw = bytes(&agreeing());

    assert!(matches!(
        parse_sbom(&raw, &large),
        Err(SbomError::TooLarge { .. })
    ));
    assert!(matches!(
        parse_sbom(&raw, &components),
        Err(SbomError::TooManyComponents { limit: 0 })
    ));
    assert!(matches!(
        parse_sbom(&raw, &edges),
        Err(SbomError::TooManyEdges { limit: 0 })
    ));
}

#[test]
fn an_unknown_spdx_version_and_a_document_of_neither_format_are_refused() {
    let limits = SbomLimits::default();

    assert!(matches!(
        parse_sbom(br#"{"spdxVersion":"SPDX-3.0"}"#, &limits),
        Err(SbomError::UnsupportedSpecVersion { .. })
    ));
    assert_eq!(parse_sbom(b"{}", &limits), Err(SbomError::NotAnSbom));
    assert!(parse_sbom(b"{", &limits).is_err());
}

#[test]
fn parse_sbom_still_reads_cyclonedx() {
    let raw = br#"{"bomFormat":"CycloneDX","specVersion":"1.5","components":[]}"#;

    let parsed = parse_sbom(raw, &SbomLimits::default()).expect("readable");

    assert_eq!(parsed.format, SbomFormat::CycloneDx);
}
