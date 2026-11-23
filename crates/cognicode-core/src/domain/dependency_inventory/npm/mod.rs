//! The npm ecosystem: `package.json` manifests and `package-lock.json`.
//!
//! The adapter is domain code. It reads the bytes of the manifests and of
//! the lockfile and returns an inventory; it runs npm, nothing and nobody.
//! The native resolution of npm is the oracle this reader is compared
//! against: a golden generated outside the test suite by
//! `sandbox/fixtures/dependency-inventory/npm_golden.py`, which is the only
//! place that runs npm.

pub mod lock;
pub mod manifest;
pub mod reconcile;

pub use lock::{NpmLock, NpmLockDependency, NpmLockEntry};
pub use manifest::{NpmDeclaration, NpmManifest};
pub use reconcile::inventory_unit;

use std::collections::{BTreeMap, BTreeSet};

use crate::domain::dependency_inventory::units::{
    SourceFile, UnitInput, directory_of, file_name, glob_selects, relative,
};

/// Groups the npm files into workspace units.
///
/// A `package.json` with a `workspaces` table is the root of a unit and
/// claims the packages its globs select. Every other `package.json` is a
/// unit of its own, and a directory with a `package-lock.json` and no
/// manifest is a unit too. A lockfile of a directory a workspace already
/// claims belongs to that workspace, as it does in Cargo.
pub fn plan_units(files: Vec<SourceFile>) -> Vec<UnitInput> {
    let mut manifests: BTreeMap<String, SourceFile> = BTreeMap::new();
    let mut locks: BTreeMap<String, SourceFile> = BTreeMap::new();
    for file in files {
        match file_name(&file.path) {
            "package.json" => {
                manifests.insert(directory_of(&file.path).to_string(), file);
            }
            "package-lock.json" => {
                locks.insert(directory_of(&file.path).to_string(), file);
            }
            _ => {}
        }
    }

    // The roots of the workspaces, deepest first: a nested workspace claims
    // its members before the workspace that contains its directory can.
    let mut roots: Vec<String> = manifests
        .iter()
        .filter(|(_, file)| {
            NpmManifest::parse(&file.bytes).is_ok_and(|manifest| !manifest.workspaces.is_empty())
        })
        .map(|(directory, _)| directory.clone())
        .collect();
    roots.sort_by_key(|root| {
        std::cmp::Reverse(root.split('/').filter(|part| !part.is_empty()).count())
    });

    let mut claimed: BTreeSet<String> = BTreeSet::new();
    let mut groups: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for root in &roots {
        if claimed.contains(root) {
            continue;
        }
        let Some(file) = manifests.get(root) else {
            continue;
        };
        let Ok(manifest) = NpmManifest::parse(&file.bytes) else {
            continue;
        };
        let members: BTreeSet<String> = manifests
            .iter()
            .filter(|(directory, _)| *directory != root)
            .filter(|(directory, _)| {
                manifest
                    .workspaces
                    .iter()
                    .any(|pattern| glob_selects(pattern, relative(root, directory)))
            })
            .map(|(directory, _)| directory.clone())
            .collect();
        let mut all = members;
        all.insert(root.clone());
        claimed.extend(all.iter().cloned());
        groups.insert(root.clone(), all);
    }
    for directory in manifests.keys() {
        if !claimed.contains(directory) {
            groups.insert(directory.clone(), BTreeSet::from([directory.clone()]));
        }
    }
    for directory in locks.keys() {
        if !claimed.contains(directory) {
            groups.entry(directory.clone()).or_default();
        }
    }

    groups
        .into_iter()
        .map(|(root, members)| UnitInput {
            lock: locks.get(&root).cloned(),
            manifests: members
                .iter()
                .filter_map(|member| manifests.get(member))
                .cloned()
                .collect(),
            root,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, text: &str) -> SourceFile {
        SourceFile {
            path: path.to_string(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    const ROOT: &str = r#"{"name":"root","version":"1.0.0","workspaces":["packages/*"]}"#;

    #[test]
    fn a_workspace_groups_its_members_under_the_root_lockfile() {
        let units = plan_units(vec![
            file("package.json", ROOT),
            file(
                "package-lock.json",
                "{\"lockfileVersion\":3,\"packages\":{}}",
            ),
            file(
                "packages/a/package.json",
                "{\"name\":\"a\",\"version\":\"1.0.0\"}",
            ),
            file(
                "packages/b/package.json",
                "{\"name\":\"b\",\"version\":\"1.0.0\"}",
            ),
        ]);

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].root, "");
        assert!(units[0].lock.is_some());
        let manifests: Vec<&str> = units[0]
            .manifests
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            manifests,
            vec![
                "package.json",
                "packages/a/package.json",
                "packages/b/package.json"
            ]
        );
    }

    #[test]
    fn a_package_without_a_workspace_is_a_unit_of_its_own() {
        let units = plan_units(vec![
            file(
                "apps/x/package.json",
                "{\"name\":\"x\",\"version\":\"1.0.0\"}",
            ),
            file(
                "apps/x/package-lock.json",
                "{\"lockfileVersion\":3,\"packages\":{}}",
            ),
        ]);

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].root, "apps/x");
        assert!(units[0].lock.is_some());
    }

    #[test]
    fn files_that_are_not_npm_files_are_ignored() {
        assert!(plan_units(vec![file("src/index.js", "console.log(1)")]).is_empty());
    }
}
