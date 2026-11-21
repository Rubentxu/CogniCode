//! The native resolution of the native fixture, against the offline reading.
//!
//! The fixture workspace has a Git source, a feature the resolution
//! enables and edges between two packages that are not workspace members:
//! a lockfile records none of the three. The native resolution is what
//! `cargo metadata --locked --offline` published on it, produced by
//! `sandbox/fixtures/dependency-inventory/native_golden.py` outside the
//! test suite: these tests never launch cargo.
//!
//! What is compared: the resolved features of every package, the kind and
//! the target of every edge of the resolve graph, and the source of the
//! Git package — the url, the reference and the pinned commit — against
//! the native resolution, and the coverage the layer publishes about
//! itself.
//!
//! What is not compared, and why: the native resolution runs on the
//! working tree of the unit, not on a revision, so it says nothing about
//! a revision other than the one on disk; and resolving a Git source
//! offline needs the checkout of the commit in the cache of the machine,
//! so the golden can only be regenerated where that cache holds the
//! commit.

use cognicode_core::domain::dependency_inventory::native::parse as parse_native;
use cognicode_core::domain::dependency_inventory::{
    CoverageStatus, DependencyKind, GitReference, PackageSource, SourceFile, UnitInput,
    WorkspaceInventory, inventory_unit,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sandbox/fixtures/dependency-inventory"
);

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// What the tool published, with the paths of the machine replaced.
fn publication() -> Vec<u8> {
    let path = Path::new(FIXTURE).join("native-workspace.metadata.json");
    read(&path)
}

/// The facts the resolution states, normalised.
fn golden() -> Value {
    let path = Path::new(FIXTURE).join("native-workspace.metadata.golden.json");
    serde_json::from_slice(&read(&path)).expect("the golden is JSON")
}

/// The offline reading of the fixture: the lockfile and the manifests.
fn inventory() -> WorkspaceInventory {
    let root = Path::new(FIXTURE).join("native-workspace");
    let file = |relative: &str| SourceFile {
        path: relative.to_string(),
        bytes: read(&root.join(relative)),
    };
    inventory_unit(&UnitInput {
        root: String::new(),
        lock: Some(file("Cargo.lock")),
        manifests: vec![file("Cargo.toml"), file("app/Cargo.toml")],
    })
}

/// The layer of the native resolution, bound to the packages of the
/// inventory.
fn native_layer() -> cognicode_core::domain::dependency_inventory::NativeLayer {
    let found = inventory();
    parse_native(&publication(), &found.packages).expect("the publication is readable")
}

fn members() -> BTreeSet<String> {
    golden()["workspace_members"]
        .as_array()
        .expect("members")
        .iter()
        .map(|member| member.as_str().expect("a string").to_string())
        .collect()
}

fn kind_label(kind: DependencyKind) -> &'static str {
    match kind {
        DependencyKind::Normal => "normal",
        DependencyKind::Development => "dev",
        DependencyKind::Build => "build",
    }
}

#[test]
fn the_fixture_lockfile_agrees_with_its_manifests() {
    let found = inventory();

    assert_eq!(
        found.freshness,
        cognicode_core::domain::dependency_inventory::LockFreshness::Consistent,
        "{:?}",
        found.discrepancies
    );
    assert_eq!(found.lock_format_version, Some(4));
}

#[test]
fn the_git_source_of_the_lockfile_is_the_one_the_resolution_published() {
    let found = inventory();
    let golden = golden();

    let expected = golden["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .find(|package| package["id"] == "once_cell@1.21.4")
        .expect("the Git package is in the resolution")["source"]
        .as_str()
        .expect("a source")
        .to_string();

    let read = found
        .packages
        .iter()
        .find(|package| package.id == "once_cell@1.21.4")
        .expect("the lockfile resolves the Git package");

    assert_eq!(
        read.source,
        PackageSource::Git {
            url: "https://github.com/matklad/once_cell".to_string(),
            reference: Some(GitReference::Tag("v1.21.4".to_string())),
            commit: "80fe900b21f6d76c1a2ed74d3343e8a3a88c46d0".to_string(),
        }
    );
    assert_eq!(
        read.source.lock_string().as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(read.checksum, None, "a Git commit pins the content");
    assert_eq!(
        read.integrity,
        cognicode_core::domain::dependency_inventory::Integrity::PinnedCommit
    );
}

#[test]
fn the_features_the_resolution_enabled_are_the_ones_the_layer_publishes() {
    let layer = native_layer();
    let golden = golden();

    for package in golden["packages"].as_array().expect("packages") {
        let id = package["id"].as_str().expect("id");
        let expected: BTreeSet<String> = package["features"]
            .as_array()
            .expect("features")
            .iter()
            .map(|feature| feature.as_str().expect("a string").to_string())
            .collect();
        let read = layer
            .packages
            .iter()
            .find(|candidate| candidate.id == id)
            .unwrap_or_else(|| panic!("the layer publishes {id}"));
        assert_eq!(read.features, expected, "the resolved features of {id}");
    }
}

#[test]
fn the_features_a_lockfile_does_not_record_are_the_ones_the_layer_publishes() {
    let layer = native_layer();

    let smallvec = layer
        .packages
        .iter()
        .find(|package| package.id == "smallvec@1.16.6")
        .expect("the layer publishes the package");
    assert_eq!(
        smallvec.features.iter().cloned().collect::<Vec<String>>(),
        vec!["union"]
    );
    let once_cell = layer
        .packages
        .iter()
        .find(|package| package.id == "once_cell@1.21.4")
        .expect("the layer publishes the package");
    assert_eq!(
        once_cell.features.iter().cloned().collect::<Vec<String>>(),
        vec!["alloc", "default", "race", "std"]
    );
}

#[test]
fn the_kind_and_the_target_of_every_edge_are_the_ones_the_resolution_published() {
    let layer = native_layer();
    let golden = golden();

    let expected: BTreeSet<(String, String, String, Option<String>)> = golden["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .flat_map(|edge| {
            edge["kinds"]
                .as_array()
                .expect("kinds")
                .iter()
                .map(|kind| {
                    (
                        edge["from"].as_str().expect("from").to_string(),
                        edge["to"].as_str().expect("to").to_string(),
                        kind["kind"].as_str().expect("kind").to_string(),
                        kind["target"].as_str().map(str::to_string),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();

    let read: BTreeSet<(String, String, String, Option<String>)> = layer
        .edges
        .iter()
        .flat_map(|edge| {
            edge.kinds
                .iter()
                .map(|kind| {
                    (
                        edge.from.clone(),
                        edge.to.clone(),
                        kind_label(kind.kind).to_string(),
                        kind.target.clone(),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();

    assert_eq!(read, expected);
}

#[test]
fn the_kind_of_an_edge_between_two_non_members_is_the_one_the_resolution_published() {
    let layer = native_layer();
    let golden = golden();
    let members = members();

    let expected: BTreeSet<(String, String, String, Option<String>)> = golden["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .filter(|edge| {
            !members.contains(edge["from"].as_str().expect("from"))
                && !members.contains(edge["to"].as_str().expect("to"))
        })
        .flat_map(|edge| {
            edge["kinds"]
                .as_array()
                .expect("kinds")
                .iter()
                .map(|kind| {
                    (
                        edge["from"].as_str().expect("from").to_string(),
                        edge["to"].as_str().expect("to").to_string(),
                        kind["kind"].as_str().expect("kind").to_string(),
                        kind["target"].as_str().map(str::to_string),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();

    let read: BTreeSet<(String, String, String, Option<String>)> = layer
        .edges_between_non_members(&members)
        .iter()
        .flat_map(|edge| {
            edge.kinds
                .iter()
                .map(|kind| {
                    (
                        edge.from.clone(),
                        edge.to.clone(),
                        kind_label(kind.kind).to_string(),
                        kind.target.clone(),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();

    assert!(!expected.is_empty(), "the fixture has such edges");
    assert_eq!(read, expected);
    assert!(
        read.iter().any(|(from, to, kind, _)| from == "blake3@1.8.7"
            && to == "cc@1.11.3"
            && kind == "build"),
        "the build dependency of a registry crate keeps its kind: {read:?}"
    );
}

#[test]
fn the_layer_has_a_coverage_of_its_own_and_the_resolved_layer_does_not_move() {
    let found = inventory();
    let layer = native_layer();

    assert_eq!(layer.status, CoverageStatus::Collected);
    assert!(layer.note.contains("bound to the inventory"));
    assert_eq!(
        found.native, None,
        "the offline reading has no native layer"
    );
    assert_eq!(
        found.layers.len(),
        4,
        "the layers of the offline reading are the four it always had"
    );
    assert!(
        found
            .layers
            .iter()
            .any(|row| row.note.contains("resolved features and the kind or target of edges between non-member packages are not in a lockfile")),
        "the resolved layer still says what a lockfile cannot record"
    );
}

#[test]
fn the_layer_is_an_enrichment_and_does_not_replace_the_resolved_layer() {
    let mut found = inventory();
    let digest = found.resolved_digest.clone();
    let packages = found.packages.clone();
    let layers = found.layers.clone();
    let freshness = found.freshness;

    found.native = Some(native_layer());

    assert_eq!(found.resolved_digest, digest);
    assert_eq!(found.packages, packages);
    assert_eq!(found.layers, layers);
    assert_eq!(found.freshness, freshness);
}
