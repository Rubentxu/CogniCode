//! The offline npm reader against `npm ls --all --json --package-lock-only`.
//!
//! The fixture workspace has a scoped workspace member, a member that depends
//! on another member, a production and a development dependency of the root,
//! and two versions of one package. The golden is the normalised output of
//! `npm ls` on it, produced by `sandbox/fixtures/dependency-inventory/
//! npm_golden.py` outside the test suite: these tests never launch npm.
//!
//! What is compared: the members, the packages with their versions and
//! sources, and the edges of the tree npm resolves.
//!
//! What is not compared, and why: `npm ls` publishes no integrity, so the
//! integrity the lockfile records is asserted separately; it does not say
//! whether a package is a development-only one, so the kinds of the
//! declarations are asserted from the manifests instead.

use cognicode_core::domain::dependency_inventory::ecosystem::{EcosystemAdapter, NpmAdapter};
use cognicode_core::domain::dependency_inventory::{LockFreshness, PackageSource, SourceFile};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sandbox/fixtures/dependency-inventory"
);

/// The files of the fixture, as the reader receives them.
const FILES: [&str; 4] = [
    "package.json",
    "package-lock.json",
    "packages/a/package.json",
    "packages/b/package.json",
];

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn golden() -> Value {
    let path = Path::new(FIXTURE).join("npm-workspace.metadata.golden.json");
    serde_json::from_slice(&read(&path)).expect("the golden is JSON")
}

/// The inventory of the fixture, read through the adapter of the ecosystem.
fn inventory() -> cognicode_core::domain::dependency_inventory::WorkspaceInventory {
    let root = Path::new(FIXTURE).join("npm-workspace");
    let files: Vec<SourceFile> = FILES
        .iter()
        .map(|relative| SourceFile {
            path: (*relative).to_string(),
            bytes: read(&root.join(relative)),
        })
        .collect();
    let adapter = NpmAdapter;
    let units = adapter.plan_units(files);
    assert_eq!(units.len(), 1, "the fixture is one workspace unit");
    adapter.inventory_unit(&units[0])
}

fn source_label(source: &PackageSource) -> String {
    source.lock_string().unwrap_or_else(|| "path".to_string())
}

/// The Package URL of a package of npm: the scope, when there is one, is a
/// namespace and its `@` is percent-encoded.
fn expected_purl(name: &str, version: &str) -> String {
    match name.split_once('/') {
        Some((scope, rest)) if scope.starts_with('@') => {
            format!("pkg:npm/%40{}/{rest}@{version}", &scope[1..])
        }
        _ => format!("pkg:npm/{name}@{version}"),
    }
}

#[test]
fn the_fixture_lockfile_agrees_with_its_manifests() {
    let found = inventory();

    assert_eq!(
        found.freshness,
        LockFreshness::Consistent,
        "{:?}",
        found.discrepancies
    );
    assert_eq!(found.lock_format_version, Some(3));
    assert_eq!(found.ecosystem, "npm");
}

#[test]
fn the_members_are_the_workspace_members_of_npm_ls() {
    let found = inventory();

    let mut members: Vec<String> = found
        .members
        .iter()
        .map(|member| {
            format!(
                "{}@{}",
                member.name,
                member.version.as_deref().unwrap_or("?")
            )
        })
        .collect();
    members.sort();
    let mut expected: Vec<String> = golden()["workspace_members"]
        .as_array()
        .expect("workspace members")
        .iter()
        .map(|member| member.as_str().expect("a string").to_string())
        .collect();
    expected.sort();
    assert_eq!(members, expected);
}

#[test]
fn the_packages_have_the_versions_and_sources_npm_ls_resolves() {
    let found = inventory();
    let golden = golden();

    let expected: BTreeSet<(String, String)> = golden["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .map(|package| {
            (
                package["id"].as_str().expect("id").to_string(),
                package["source"].as_str().expect("source").to_string(),
            )
        })
        .collect();
    let read: BTreeSet<(String, String)> = found
        .packages
        .iter()
        .map(|package| (package.id.clone(), source_label(&package.source)))
        .collect();
    assert_eq!(read, expected);
}

#[test]
fn the_edges_are_the_edges_of_the_npm_ls_tree() {
    let found = inventory();
    let golden = golden();

    let expected: BTreeSet<(String, String)> = golden["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .map(|edge| {
            (
                edge["from"].as_str().expect("from").to_string(),
                edge["to"].as_str().expect("to").to_string(),
            )
        })
        .collect();
    let read: BTreeSet<(String, String)> = found
        .packages
        .iter()
        .flat_map(|package| {
            package
                .dependencies
                .iter()
                .map(|to| (package.id.clone(), to.clone()))
        })
        .collect();
    assert_eq!(read, expected);
}

#[test]
fn every_registry_package_carries_the_integrity_and_a_package_url_of_its_ecosystem() {
    let found = inventory();

    for package in &found.packages {
        match package.source {
            PackageSource::Registry { .. } => {
                assert!(
                    package
                        .checksum
                        .as_ref()
                        .is_some_and(|sum| sum.starts_with("sha512-")),
                    "{}",
                    package.id
                );
                assert_eq!(
                    package.purl.as_deref(),
                    Some(expected_purl(&package.name, &package.version).as_str())
                );
            }
            _ => assert!(package.purl.is_none() && package.checksum.is_none()),
        }
    }
}

#[test]
fn a_scoped_package_keeps_its_scope_in_the_package_url() {
    let found = inventory();

    let scoped = found
        .packages
        .iter()
        .find(|package| package.name == "@sindresorhus/is")
        .expect("the scoped package");
    assert_eq!(
        scoped.purl.as_deref(),
        Some("pkg:npm/%40sindresorhus/is@8.1.0")
    );
}

#[test]
fn a_package_of_the_tree_has_no_package_url_because_it_has_no_published_identity() {
    let found = inventory();

    let member = found
        .packages
        .iter()
        .find(|package| package.name == "@fixture/a")
        .expect("the scoped member");
    assert_eq!(member.purl, None);
    assert!(member.workspace_member);
}

#[test]
fn both_versions_of_a_package_are_kept_apart() {
    let found = inventory();

    let versions: Vec<&str> = found
        .multiple_versions
        .iter()
        .flat_map(|package| package.versions.iter().map(String::as_str))
        .collect();
    assert_eq!(found.multiple_versions[0].name, "is-number");
    assert_eq!(versions, vec!["6.0.0", "7.0.0"]);
}

#[test]
fn the_declarations_of_the_members_carry_the_kind_the_manifest_gives_them() {
    let found = inventory();

    let is_odd = found
        .packages
        .iter()
        .find(|package| package.name == "is-odd")
        .expect("the development dependency");
    assert!(
        is_odd
            .direct_kinds
            .contains(&cognicode_core::domain::dependency_inventory::DependencyKind::Development),
        "{:?}",
        is_odd.direct_kinds
    );
    let is_number = found
        .packages
        .iter()
        .find(|package| package.version == "7.0.0")
        .expect("the production dependency");
    assert!(
        is_number
            .direct_kinds
            .contains(&cognicode_core::domain::dependency_inventory::DependencyKind::Normal),
        "{:?}",
        is_number.direct_kinds
    );
}
