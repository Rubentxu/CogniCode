//! The native layer: what the package manager itself says about a unit.
//!
//! A lockfile is a resolution *without* the features it enabled and
//! without the kind or the target of the edges between two packages that
//! are not workspace members. The package manager publishes all of it:
//! the features it enabled for every package of the resolve graph and the
//! kinds and targets of every edge of it. This module is the pure reading
//! of that publication: it takes the bytes the tool printed and returns
//! what they say, bound to the packages of the inventory they belong to.
//!
//! Three things the layer is not:
//!
//! * It is not a second resolution. The packages, the versions, the sources
//!   and the edges are the ones the resolved layer already holds; what this
//!   layer adds is what a lockfile cannot record. The resolved digest does
//!   not move because of it.
//! * It is not a substitute for the lockfile. Nothing here is read when the
//!   operator did not ask for it, and the layer says so when it was not
//!   collected.
//! * It is not a claim about the artifact. The features a resolution
//!   enabled say what the build would compile, not what an artifact ships.
//!
//! The layer is bound by identity, not by position: a package of the
//! publication is matched with a package of the inventory by its name, its
//! version and its source. A package the publication has and the inventory
//! does not is left out and the coverage says so.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::declared::DependencyKind;
use super::model::{CoverageStatus, ResolvedPackage};
use super::source::PackageSource;

/// What the native resolution says of one package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativePackage {
    /// The id of the package in the inventory this layer belongs to.
    pub id: String,
    /// The features the resolution enabled for the package: the union of
    /// what every dependent asked for, which a lockfile does not record.
    pub features: BTreeSet<String>,
    /// Where the resolution says the package comes from. A Git package
    /// carries the repository, the reference and the pinned commit.
    pub source: PackageSource,
}

/// The kind and the target of one edge of the resolve graph.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NativeEdgeKind {
    /// The kind of the edge: normal, development or build.
    pub kind: DependencyKind,
    /// The `cfg(...)` expression or the target triple the edge is
    /// conditional on, when the tool published one.
    #[serde(default)]
    pub target: Option<String>,
}

/// One edge of the resolve graph, with every kind the tool published for
/// it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NativeEdge {
    /// The id of the package the edge starts at.
    pub from: String,
    /// The id of the package the edge points at.
    pub to: String,
    /// The kinds of the edge: one entry per table the dependent declares
    /// it in, and per target it is conditional on.
    pub kinds: Vec<NativeEdgeKind>,
}

/// The native resolution of one unit, with its own coverage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeLayer {
    /// How completely the layer was collected.
    pub status: CoverageStatus,
    /// Why, in one sentence.
    pub note: String,
    /// What the resolution says of each package, by inventory id.
    pub packages: Vec<NativePackage>,
    /// The edges of the resolve graph, by inventory id.
    pub edges: Vec<NativeEdge>,
}

impl NativeLayer {
    /// The layer of a unit whose native resolution was not obtained.
    ///
    /// The reason is the one the refusal carries: an authorisation that
    /// did not hold, a host with no isolation-capable backend, a tool that
    /// failed. The layer says which, so a reader never takes the absence
    /// of the facts for their absence in the unit.
    pub fn not_collected(reason: &str) -> Self {
        Self {
            status: CoverageStatus::NotCollected,
            note: reason.to_string(),
            packages: Vec::new(),
            edges: Vec::new(),
        }
    }

    /// The edges whose two ends are packages that are not workspace
    /// members.
    ///
    /// These are the edges a lockfile cannot describe: the kind of an edge
    /// between two packages that are not members is inherited from the path
    /// that reached them, so `reachable_via` is an upper bound and the
    /// build dependency of a registry crate appears under the kind of the
    /// member edge that reached the crate.
    pub fn edges_between_non_members<'a>(
        &'a self,
        members: &BTreeSet<String>,
    ) -> Vec<&'a NativeEdge> {
        self.edges
            .iter()
            .filter(|edge| !members.contains(&edge.from) && !members.contains(&edge.to))
            .collect()
    }
}

/// Why the publication of the tool could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeError {
    /// The bytes are not the document the tool publishes.
    Unreadable(String),
}

impl std::fmt::Display for NativeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(reason) => {
                write!(f, "the native resolution is not readable: {reason}")
            }
        }
    }
}

impl std::error::Error for NativeError {}

/// The document the tool publishes.
#[derive(Debug, Deserialize)]
struct Publication {
    #[serde(default)]
    packages: Vec<PublishedPackage>,
    #[serde(default)]
    resolve: Option<PublishedResolve>,
}

/// One package of the publication.
#[derive(Debug, Deserialize)]
struct PublishedPackage {
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    source: Option<String>,
}

/// The resolve graph of the publication.
#[derive(Debug, Deserialize)]
struct PublishedResolve {
    #[serde(default)]
    nodes: Vec<PublishedNode>,
}

/// One node of the resolve graph.
#[derive(Debug, Deserialize)]
struct PublishedNode {
    id: String,
    #[serde(default)]
    features: Vec<String>,
    #[serde(default)]
    deps: Vec<PublishedDep>,
}

/// One dependency edge of a node.
#[derive(Debug, Deserialize)]
struct PublishedDep {
    pkg: String,
    #[serde(default)]
    dep_kinds: Vec<PublishedDepKind>,
}

/// One kind of a dependency edge.
#[derive(Debug, Deserialize)]
struct PublishedDepKind {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    target: Option<String>,
}

/// The kind the tool publishes for an edge. A `null` kind is a normal
/// dependency: the tool leaves the common case empty.
fn kind_of(published: Option<&str>) -> DependencyKind {
    match published {
        Some("dev") => DependencyKind::Development,
        Some("build") => DependencyKind::Build,
        _ => DependencyKind::Normal,
    }
}

/// The identity a package is matched with: its name, its version and the
/// source the lockfile would write for it.
fn identity(name: &str, version: &str, source: &PackageSource) -> String {
    format!(
        "{name}@{version}#{}",
        source.lock_string().unwrap_or_else(|| "path".to_string())
    )
}

/// The identities of the packages of an inventory, by their identity.
fn identities(packages: &[ResolvedPackage]) -> BTreeMap<String, String> {
    packages
        .iter()
        .map(|package| {
            (
                identity(&package.name, &package.version, &package.source),
                package.id.clone(),
            )
        })
        .collect()
}

/// Reads the publication of the tool and binds it to the packages of an
/// inventory.
///
/// The coverage of the layer is `Collected` when every package of the
/// publication is a package of the inventory, and `Partial` when some of
/// them are not: a package the lockfile does not resolve cannot be given
/// the id of the inventory, so it is left out rather than guessed.
pub fn parse(bytes: &[u8], packages: &[ResolvedPackage]) -> Result<NativeLayer, NativeError> {
    let publication: Publication = serde_json::from_slice(bytes)
        .map_err(|error| NativeError::Unreadable(error.to_string()))?;
    let known = identities(packages);

    let mut published: BTreeMap<&str, &PublishedPackage> = BTreeMap::new();
    for package in &publication.packages {
        published.insert(package.id.as_str(), package);
    }

    let mut bound: BTreeMap<&str, String> = BTreeMap::new();
    for package in &publication.packages {
        let source = PackageSource::from_lock(package.source.as_deref());
        let id = known.get(&identity(&package.name, &package.version, &source));
        if let Some(id) = id {
            bound.insert(package.id.as_str(), id.clone());
        }
    }

    let mut found: Vec<NativePackage> = Vec::new();
    let mut edges: Vec<NativeEdge> = Vec::new();
    let resolve = publication.resolve.as_ref();
    for node in resolve.map(|resolve| &resolve.nodes).into_iter().flatten() {
        let Some(package) = published.get(node.id.as_str()) else {
            continue;
        };
        let Some(id) = bound.get(node.id.as_str()) else {
            continue;
        };
        found.push(NativePackage {
            id: id.clone(),
            features: node.features.iter().cloned().collect(),
            source: PackageSource::from_lock(package.source.as_deref()),
        });
        for dep in &node.deps {
            let Some(to) = bound.get(dep.pkg.as_str()) else {
                continue;
            };
            edges.push(NativeEdge {
                from: id.clone(),
                to: to.clone(),
                kinds: dep
                    .dep_kinds
                    .iter()
                    .map(|kind| NativeEdgeKind {
                        kind: kind_of(kind.kind.as_deref()),
                        target: kind.target.clone(),
                    })
                    .collect(),
            });
        }
    }
    found.sort_by(|left, right| left.id.cmp(&right.id));
    edges.sort();

    let unbound = publication.packages.len().saturating_sub(found.len());
    let (status, note) = if unbound == 0 {
        (
            CoverageStatus::Collected,
            format!(
                "the native resolution of {} package(s) and {} edge(s) was read and bound to the inventory; it describes the working tree of the unit, not a revision",
                found.len(),
                edges.len()
            ),
        )
    } else {
        (
            CoverageStatus::Partial,
            format!(
                "the native resolution was read and bound to {} of {} package(s): the other {unbound} are not packages of this inventory",
                found.len(),
                publication.packages.len()
            ),
        )
    };
    Ok(NativeLayer {
        status,
        note,
        packages: found,
        edges,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::dependency_inventory::source::GitReference;

    const PUBLICATION: &str = r#"{
      "packages": [
        {"id": "path+file:///w/app#0.4.0", "name": "app", "version": "0.4.0", "source": null},
        {"id": "registry+https://github.com/rust-lang/crates.io-index#blake3@1.8.7", "name": "blake3", "version": "1.8.7", "source": "registry+https://github.com/rust-lang/crates.io-index"},
        {"id": "git+https://example.test/once_cell?tag=v1.21.4#1.21.4", "name": "once_cell", "version": "1.21.4", "source": "git+https://example.test/once_cell?tag=v1.21.4#0123456789abcdef0123456789abcdef01234567"}
      ],
      "resolve": {
        "nodes": [
          {"id": "path+file:///w/app#0.4.0", "features": [], "deps": [
            {"pkg": "registry+https://github.com/rust-lang/crates.io-index#blake3@1.8.7", "dep_kinds": [{"kind": null, "target": null}]},
            {"pkg": "git+https://example.test/once_cell?tag=v1.21.4#1.21.4", "dep_kinds": [{"kind": null, "target": null}]}
          ]},
          {"id": "registry+https://github.com/rust-lang/crates.io-index#blake3@1.8.7", "features": ["default", "std"], "deps": [
            {"pkg": "git+https://example.test/once_cell?tag=v1.21.4#1.21.4", "dep_kinds": [{"kind": "build", "target": null}]}
          ]},
          {"id": "git+https://example.test/once_cell?tag=v1.21.4#1.21.4", "features": ["alloc", "default"], "deps": []}
        ]
      }
    }"#;

    fn package(id: &str, name: &str, version: &str, source: PackageSource) -> ResolvedPackage {
        ResolvedPackage {
            id: id.to_string(),
            name: name.to_string(),
            version: version.to_string(),
            source,
            purl: None,
            checksum: None,
            integrity: crate::domain::dependency_inventory::model::Integrity::Unpinned,
            workspace_member: false,
            declared_by: Vec::new(),
            direct_kinds: BTreeSet::new(),
            reachable_via: BTreeSet::new(),
            dependencies: Vec::new(),
        }
    }

    fn registry() -> PackageSource {
        PackageSource::Registry {
            url: "registry+https://github.com/rust-lang/crates.io-index".to_string(),
        }
    }

    fn git() -> PackageSource {
        PackageSource::Git {
            url: "https://example.test/once_cell".to_string(),
            reference: Some(GitReference::Tag("v1.21.4".to_string())),
            commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
        }
    }

    fn inventory() -> Vec<ResolvedPackage> {
        vec![
            package("app@0.4.0", "app", "0.4.0", PackageSource::Path),
            package("blake3@1.8.7", "blake3", "1.8.7", registry()),
            package("once_cell@1.21.4", "once_cell", "1.21.4", git()),
        ]
    }

    #[test]
    fn the_publication_binds_to_the_packages_of_the_inventory() {
        let layer =
            parse(PUBLICATION.as_bytes(), &inventory()).expect("the publication is readable");

        assert_eq!(layer.status, CoverageStatus::Collected);
        let ids: Vec<&str> = layer
            .packages
            .iter()
            .map(|package| package.id.as_str())
            .collect();
        assert_eq!(ids, vec!["app@0.4.0", "blake3@1.8.7", "once_cell@1.21.4"]);
    }

    #[test]
    fn the_features_the_resolution_enabled_are_the_ones_the_layer_publishes() {
        let layer =
            parse(PUBLICATION.as_bytes(), &inventory()).expect("the publication is readable");

        let features = |id: &str| {
            layer
                .packages
                .iter()
                .find(|package| package.id == id)
                .expect("the package is bound")
                .features
                .iter()
                .cloned()
                .collect::<Vec<String>>()
        };
        assert_eq!(features("blake3@1.8.7"), vec!["default", "std"]);
        assert_eq!(features("once_cell@1.21.4"), vec!["alloc", "default"]);
        assert!(features("app@0.4.0").is_empty());
    }

    #[test]
    fn the_git_source_of_the_publication_is_the_source_of_the_package() {
        let layer =
            parse(PUBLICATION.as_bytes(), &inventory()).expect("the publication is readable");

        let once_cell = layer
            .packages
            .iter()
            .find(|package| package.id == "once_cell@1.21.4")
            .expect("the package is bound");
        assert_eq!(once_cell.source, git());
    }

    #[test]
    fn the_kind_of_an_edge_between_two_non_members_is_the_one_the_tool_published() {
        let layer =
            parse(PUBLICATION.as_bytes(), &inventory()).expect("the publication is readable");

        let members: BTreeSet<String> = ["app@0.4.0".to_string()].into_iter().collect();
        let edges = layer.edges_between_non_members(&members);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].from, "blake3@1.8.7");
        assert_eq!(edges[0].to, "once_cell@1.21.4");
        assert_eq!(edges[0].kinds[0].kind, DependencyKind::Build);
        assert_eq!(edges[0].kinds[0].target, None);
    }

    #[test]
    fn a_package_the_inventory_does_not_hold_leaves_the_layer_partial() {
        let mut packages = inventory();
        packages.retain(|package| package.id != "once_cell@1.21.4");

        let layer = parse(PUBLICATION.as_bytes(), &packages).expect("the publication is readable");

        assert_eq!(layer.status, CoverageStatus::Partial);
        assert!(layer.note.contains("2 of 3"));
    }

    #[test]
    fn bytes_that_are_not_the_publication_are_refused() {
        let error =
            parse(b"not json", &inventory()).expect_err("the bytes are not the publication");

        assert!(matches!(error, NativeError::Unreadable(_)));
    }
}
