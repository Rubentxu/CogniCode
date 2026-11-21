//! A built artifact read against the inventory and against an SBOM.
//!
//! The artifact is the ELF fixture of
//! `sandbox/fixtures/dependency-inventory/artifact/`, written by
//! `artifact_fixtures.py` outside the test suite. The SBOM is the
//! external artifact SBOM next to it. The artifact is read from disk
//! through the filesystem adapter, and nothing here executes it.

use cognicode_core::application::artifact_inspection::{
    ArtifactAnswer, ArtifactInspectionLimits, ArtifactQuery, ArtifactStatus, ArtifactSupply,
    inspect_artifact,
};
use cognicode_core::application::artifact_sbom::SbomSupply;
use cognicode_core::domain::dependency_inventory::artifact::CorroborationState;
use cognicode_core::domain::dependency_inventory::sbom::DistributionFindingKind;
use cognicode_core::domain::dependency_inventory::{
    CoverageStatus, DependencyLayer, SourceFile, UnitInput, WorkspaceInventory, inventory_unit,
};
use cognicode_core::infrastructure::artifact::{ArtifactFileLimits, read_artifact_file};
use std::path::Path;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sandbox/fixtures/dependency-inventory"
);

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn inventory() -> WorkspaceInventory {
    let root = Path::new(FIXTURE).join("cargo-workspace");
    let file = |relative: &str| SourceFile {
        path: relative.to_string(),
        bytes: read(&root.join(relative)),
    };
    inventory_unit(&UnitInput {
        root: String::new(),
        lock: Some(file("Cargo.lock")),
        manifests: vec![
            file("Cargo.toml"),
            file("app/Cargo.toml"),
            file("util/Cargo.toml"),
        ],
    })
}

fn artifact_bytes(name: &str) -> Vec<u8> {
    let path = Path::new(FIXTURE).join("artifact").join(name);
    read_artifact_file(&path, &ArtifactFileLimits::default())
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn query(name: &str, sbom: Option<&str>) -> ArtifactQuery {
    ArtifactQuery {
        artifact: ArtifactSupply::Bytes {
            origin: name.to_string(),
            bytes: artifact_bytes(name),
        },
        sbom: sbom.map(|document| SbomSupply::Bytes {
            origin: document.to_string(),
            bytes: read(&Path::new(FIXTURE).join(document)),
        }),
        member: Some("app".to_string()),
    }
}

fn run(asked: &ArtifactQuery) -> (ArtifactAnswer, WorkspaceInventory) {
    let mut units = vec![inventory()];
    let answer = inspect_artifact(&mut units, asked, &ArtifactInspectionLimits::default());
    (answer, units.remove(0))
}

#[test]
fn the_artifact_fills_the_distributed_layer_with_what_its_own_bytes_show() {
    let (answer, unit) = run(&query("elf-app", None));

    assert_eq!(
        answer.status,
        ArtifactStatus::Usable,
        "{:?}",
        answer.problem
    );
    let entry = &answer.units[0];
    assert!(entry.evaluated);
    let layer = entry.layer.as_ref().expect("a layer");
    assert_eq!(layer.status.layer, DependencyLayer::Distributed);
    assert_eq!(layer.status.status, CoverageStatus::Partial);
    assert!(
        layer.status.note.contains("symbol table"),
        "{}",
        layer.status.note
    );

    let corroborated: Vec<&str> = layer
        .packages
        .iter()
        .filter(|package| {
            package.presence
                == cognicode_core::domain::dependency_inventory::ArtifactPresence::Corroborated
        })
        .map(|package| package.name.as_str())
        .collect();
    assert_eq!(corroborated, vec!["app", "memchr", "smallvec"]);
    assert_eq!(layer.coverage.packages_uncorroborated, 7);

    let published = unit
        .layers
        .iter()
        .find(|slot| slot.layer == DependencyLayer::Distributed)
        .expect("a distributed layer");
    assert_eq!(published.status, CoverageStatus::Partial);
    assert_eq!(published.note, layer.status.note);
}

#[test]
fn a_stripped_artifact_leaves_the_layer_not_collected_and_says_why() {
    let (answer, unit) = run(&query("elf-app-stripped", None));

    assert_eq!(answer.status, ArtifactStatus::Usable);
    let layer = answer.units[0].layer.as_ref().expect("a layer");
    assert_eq!(layer.status.status, CoverageStatus::NotCollected);
    assert!(
        layer.status.note.contains("no symbol table"),
        "{}",
        layer.status.note
    );
    assert_eq!(layer.coverage.packages_unknown, 10);

    let published = unit
        .layers
        .iter()
        .find(|slot| slot.layer == DependencyLayer::Distributed)
        .expect("a distributed layer");
    assert_eq!(published.status, CoverageStatus::NotCollected);
}

#[test]
fn the_sbom_is_checked_against_the_artifact_and_the_digest_of_its_subject_against_the_bytes() {
    let (answer, _) = run(&query("elf-app", Some("external-image.cdx.json")));

    assert_eq!(answer.status, ArtifactStatus::Usable);
    let entry = &answer.units[0];
    let checked = entry.corroboration.as_ref().expect("a corroboration");
    let state_of = |name: &str| {
        checked
            .iter()
            .find(|entry| entry.component == name)
            .unwrap_or_else(|| panic!("{name} in {checked:?}"))
            .state
    };
    assert_eq!(state_of("smallvec"), CorroborationState::Corroborated);
    assert_eq!(state_of("memchr"), CorroborationState::Corroborated);
    assert_eq!(state_of("ghost"), CorroborationState::Uncorroborated);
    assert_eq!(state_of("libc6"), CorroborationState::NotComparable);

    let report = entry.report.as_ref().expect("a report");
    let kinds: Vec<DistributionFindingKind> =
        report.findings.iter().map(|finding| finding.kind).collect();
    assert!(
        kinds.contains(&DistributionFindingKind::ArtifactDigestMismatch),
        "the SBOM states a digest for its subject and it is not the digest of the bytes: {kinds:?}"
    );
}

#[test]
fn bytes_that_are_not_an_artifact_are_refused_and_nothing_is_published() {
    let asked = ArtifactQuery {
        artifact: ArtifactSupply::Bytes {
            origin: "not-an-artifact".to_string(),
            bytes: b"this is not an ELF artifact".to_vec(),
        },
        sbom: None,
        member: None,
    };

    let (answer, unit) = run(&asked);

    assert_eq!(answer.status, ArtifactStatus::Refused);
    assert!(answer.problem.is_some());
    assert!(!answer.units[0].evaluated);
    let published = unit
        .layers
        .iter()
        .find(|slot| slot.layer == DependencyLayer::Distributed)
        .expect("a distributed layer");
    assert_ne!(
        published.status,
        CoverageStatus::Collected,
        "an artifact that could not be read never publishes a layer"
    );
}
