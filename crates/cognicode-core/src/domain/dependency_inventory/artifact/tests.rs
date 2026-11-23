//! What a built artifact shows, read from the bytes of the fixture.
//!
//! The fixtures are the ones of
//! `sandbox/fixtures/dependency-inventory/artifact/`, written by
//! `artifact_fixtures.py` outside the test suite.

use std::path::{Path, PathBuf};

use super::distributed::{ArtifactPresence, CorroborationState};
use super::elf::{ArtifactError, crate_of_symbol};
use super::{ArtifactLimits, corroborate_components, distributed_layer, read_elf};
use crate::domain::dependency_inventory::sbom::{SbomLimits, parse_cyclonedx};
use crate::domain::dependency_inventory::{SourceFile, UnitInput, inventory_unit};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sandbox/fixtures/dependency-inventory")
}

fn artifact(name: &str) -> Vec<u8> {
    let path = fixtures().join("artifact").join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn file(relative: &str) -> SourceFile {
    let path = fixtures().join("cargo-workspace").join(relative);
    SourceFile {
        path: relative.to_string(),
        bytes: std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display())),
    }
}

fn inventory() -> crate::domain::dependency_inventory::WorkspaceInventory {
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

#[test]
fn the_symbol_table_of_the_artifact_names_the_crates_it_links() {
    let artifact =
        read_elf(&artifact("elf-app"), &ArtifactLimits::default()).expect("the artifact");

    assert!(artifact.symbol_table);
    assert_eq!(artifact.machine, "x86-64");
    assert_eq!(artifact.symbols_read, 13);
    assert!(!artifact.symbols_truncated);
    let crates: Vec<&str> = artifact
        .crates
        .iter()
        .map(|entry| entry.crate_name.as_str())
        .collect();
    assert_eq!(
        crates,
        vec![
            "aho_corasick",
            "app",
            "core",
            "memchr",
            "serde",
            "serde_json",
            "smallvec"
        ]
    );
}

#[test]
fn a_c_symbol_and_a_cpp_symbol_name_no_crate() {
    assert_eq!(crate_of_symbol("memcpy"), None);
    assert_eq!(crate_of_symbol("_ZN3foo3barEv"), None);
    assert_eq!(
        crate_of_symbol("_ZN5serde2de11deserialize17h1122334455667788E"),
        Some("serde")
    );
}

#[test]
fn a_cpp_symbol_that_ends_with_the_marker_names_no_crate() {
    // A C++ function that returns a template type ends with the
    // template arguments' marker, so the marker alone does not tell the
    // C++ mangling from the Rust one: the hash Rust writes does.
    assert_eq!(crate_of_symbol("_ZN3foo3barSt6vectorIiSaIiEE"), None);
    assert_eq!(
        crate_of_symbol("_ZNSt8__detail30__integer_to_chars_is_unsignedIjEE"),
        None
    );
    assert_eq!(
        crate_of_symbol("_ZN3foo3bar17h0123456789abcdefE"),
        Some("foo")
    );
}

#[test]
fn a_stripped_artifact_leaves_the_distributed_layer_not_collected() {
    let artifact =
        read_elf(&artifact("elf-app-stripped"), &ArtifactLimits::default()).expect("the artifact");

    assert!(!artifact.symbol_table);
    assert_eq!(artifact.symbols_read, 0);
    assert!(artifact.crates.is_empty());

    let layer = distributed_layer(&inventory(), &artifact);

    assert_eq!(
        layer.status.layer,
        crate::domain::dependency_inventory::DependencyLayer::Distributed
    );
    assert_eq!(
        layer.status.status,
        crate::domain::dependency_inventory::CoverageStatus::NotCollected
    );
    assert!(
        layer.status.note.contains("no symbol table"),
        "{}",
        layer.status.note
    );
    assert!(
        layer
            .packages
            .iter()
            .all(|package| package.presence == ArtifactPresence::Unknown)
    );
    assert_eq!(layer.coverage.packages_unknown, layer.packages.len());
}

#[test]
fn bytes_that_are_not_an_artifact_are_refused() {
    let error = read_elf(b"not an ELF artifact", &ArtifactLimits::default()).expect_err("refused");

    assert_eq!(error, ArtifactError::NotAnElf);
}

#[test]
fn an_artifact_that_ends_before_its_symbol_table_is_truncated() {
    let bytes = artifact("elf-app");
    let error =
        read_elf(&bytes[..bytes.len() - 32], &ArtifactLimits::default()).expect_err("truncated");

    assert!(
        matches!(error, ArtifactError::Truncated { .. }),
        "{error:?}"
    );
}

#[test]
fn an_artifact_above_the_size_limit_is_refused_before_it_is_read() {
    let limits = ArtifactLimits {
        max_bytes: 16,
        max_symbols: ArtifactLimits::default().max_symbols,
    };

    let bytes = artifact("elf-app");
    let error = read_elf(&bytes, &limits).expect_err("too large");

    assert_eq!(
        error,
        ArtifactError::TooLarge {
            bytes: bytes.len(),
            limit: 16
        }
    );
}

#[test]
fn the_symbol_table_is_cut_at_the_limit_and_the_layer_says_so() {
    let limits = ArtifactLimits {
        max_bytes: ArtifactLimits::default().max_bytes,
        max_symbols: 3,
    };

    let artifact = read_elf(&artifact("elf-app"), &limits).expect("the artifact");

    assert_eq!(artifact.symbols_read, 3);
    assert!(artifact.symbols_truncated);

    let layer = distributed_layer(&inventory(), &artifact);
    assert!(
        layer.status.note.contains("cut at 3 symbol(s)"),
        "{}",
        layer.status.note
    );
}

#[test]
fn the_distributed_layer_corroborates_the_crates_the_artifact_names() {
    let artifact =
        read_elf(&artifact("elf-app"), &ArtifactLimits::default()).expect("the artifact");

    let layer = distributed_layer(&inventory(), &artifact);

    assert_eq!(
        layer.status.status,
        crate::domain::dependency_inventory::CoverageStatus::Partial
    );
    assert!(
        layer.status.note.contains("symbol table"),
        "{}",
        layer.status.note
    );
    let corroborated: Vec<&str> = layer
        .packages
        .iter()
        .filter(|package| package.presence == ArtifactPresence::Corroborated)
        .map(|package| package.name.as_str())
        .collect();
    assert_eq!(corroborated, vec!["app", "memchr", "smallvec"]);
    assert_eq!(layer.coverage.packages_corroborated, 3);
    assert_eq!(layer.coverage.packages_uncorroborated, 7);
    assert_eq!(layer.coverage.packages_unknown, 0);
    assert_eq!(layer.coverage.crates_named, 7);
    assert_eq!(layer.coverage.symbols_read, 13);
}

#[test]
fn an_sbom_is_checked_against_the_artifact_that_shipped() {
    let artifact =
        read_elf(&artifact("elf-app"), &ArtifactLimits::default()).expect("the artifact");
    let document = parse_cyclonedx(
        &std::fs::read(fixtures().join("external-image.cdx.json")).expect("the document"),
        &SbomLimits::default(),
    )
    .expect("the document");

    let checked = corroborate_components(&document, &artifact);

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
    assert_eq!(state_of("bitflags"), CorroborationState::Uncorroborated);
    assert_eq!(state_of("libc6"), CorroborationState::NotComparable);
    assert_eq!(state_of("debian"), CorroborationState::NotComparable);
}

#[test]
fn without_a_symbol_table_nothing_is_corroborated_and_it_is_said() {
    let artifact =
        read_elf(&artifact("elf-app-stripped"), &ArtifactLimits::default()).expect("the artifact");
    let document = parse_cyclonedx(
        &std::fs::read(fixtures().join("external-image.cdx.json")).expect("the document"),
        &SbomLimits::default(),
    )
    .expect("the document");

    let checked = corroborate_components(&document, &artifact);

    assert!(
        checked
            .iter()
            .all(|entry| entry.state == CorroborationState::Unknown
                || entry.state == CorroborationState::NotComparable)
    );
}
