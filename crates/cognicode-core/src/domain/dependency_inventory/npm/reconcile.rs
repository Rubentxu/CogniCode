//! Reconciles the declared layer (manifests) with the resolved layer
//! (lockfile) of one npm workspace unit.
//!
//! The result is a pure function of the bytes of the unit's files. It never
//! asks npm anything: a disagreement between a manifest and the lockfile is
//! reported as a [`Discrepancy`], and the freshness verdict is only
//! `Consistent` when every check could actually be made.
//!
//! The resolved layer follows the tree npm itself resolves: every package
//! depends on the packages its own entry declares, and npm's own rule picks
//! the installation of each one — the nearest `node_modules` first, the one
//! of the enclosing scope after it.

use std::collections::{BTreeMap, BTreeSet};

use crate::domain::dependency_inventory::declared::{
    DeclaredDependency, DeclaredOrigin, DependencyKind,
};
use crate::domain::dependency_inventory::model::{
    CoverageStatus, DeclaredUse, DependencyLayer, Discrepancy, DiscrepancyKind, FileAnchor,
    Integrity, LayerStatus, LockFreshness, MemberSummary, MultipleVersions, ResolvedPackage,
    WorkspaceInventory,
};
use crate::domain::dependency_inventory::npm::lock::{NpmLock, NpmLockEntry};
use crate::domain::dependency_inventory::npm::manifest::{NpmDeclaration, NpmManifest};
use crate::domain::dependency_inventory::purl::npm_purl;
use crate::domain::dependency_inventory::source::PackageSource;
use crate::domain::dependency_inventory::units::{
    SourceFile, UnitInput, directory_of, join_normalised,
};
use crate::domain::dependency_inventory::version_req::{RequirementMatch, npm_requirement_matches};
use crate::domain::scm::ContentDigest;

/// The ecosystem this module reads.
const ECOSYSTEM: &str = "npm";

/// A member of the npm workspace: a package with a name and a version.
struct Member {
    name: String,
    version: Option<String>,
    manifest: String,
    /// The directory of the member, relative to the repository root.
    directory: String,
    declarations: Vec<DeclaredDependency>,
}

/// One package of the resolved layer.
struct Node {
    name: String,
    version: String,
    source: PackageSource,
    integrity: Option<String>,
    /// Whether it is a member of the workspace.
    member: bool,
    /// The paths of the packages it depends on, sorted.
    dependencies: Vec<String>,
}

/// The parsed inputs of a unit.
struct Declared {
    members: Vec<Member>,
    anchors: Vec<FileAnchor>,
    problems: Vec<Discrepancy>,
}

/// Everything resolved about a unit that has a lockfile.
struct Resolved {
    packages: Vec<ResolvedPackage>,
    unresolved: Vec<DeclaredUse>,
    discrepancies: Vec<Discrepancy>,
}

fn anchor(file: &SourceFile) -> FileAnchor {
    FileAnchor {
        path: file.path.clone(),
        digest: ContentDigest::from_bytes(&file.bytes).as_hex().to_string(),
    }
}

fn display_root(root: &str) -> String {
    if root.is_empty() {
        ".".into()
    } else {
        root.into()
    }
}

fn discrepancy(kind: DiscrepancyKind, subject: &str, detail: String) -> Discrepancy {
    Discrepancy {
        kind,
        subject: subject.to_string(),
        detail,
    }
}

/// Reads the manifests of the unit: the members and their declarations.
fn read_manifests(unit: &UnitInput) -> Declared {
    let mut parsed: Vec<(&SourceFile, NpmManifest)> = Vec::new();
    let mut problems = Vec::new();
    for file in &unit.manifests {
        match NpmManifest::parse(&file.bytes) {
            Ok(manifest) => parsed.push((file, manifest)),
            Err(error) => problems.push(discrepancy(
                DiscrepancyKind::UnreadableFile,
                &file.path,
                error.to_string(),
            )),
        }
    }
    // The directories of the members, by name: a `workspace:` spec points at
    // one of them.
    let directories: BTreeMap<String, String> = parsed
        .iter()
        .filter_map(|(file, manifest)| {
            let name = manifest.name.clone()?;
            Some((name, directory_of(&file.path).to_string()))
        })
        .collect();
    let mut members = Vec::new();
    for (file, manifest) in &parsed {
        if !manifest.is_package() {
            continue;
        }
        let directory = directory_of(&file.path);
        members.push(Member {
            name: manifest.name.clone().unwrap_or_default(),
            version: manifest.version.clone(),
            manifest: file.path.clone(),
            directory: directory.to_string(),
            declarations: manifest
                .dependencies
                .iter()
                .map(|declaration| declare(declaration, directory, &directories))
                .collect(),
        });
    }
    members.sort_by(|a, b| a.manifest.cmp(&b.manifest));
    Declared {
        members,
        anchors: unit.manifests.iter().map(anchor).collect(),
        problems,
    }
}

/// One declaration of an npm manifest, in the shared model.
fn declare(
    declaration: &NpmDeclaration,
    directory: &str,
    members: &BTreeMap<String, String>,
) -> DeclaredDependency {
    let spec = declaration.spec.as_str();
    let (package, requirement, origin) = if let Some(rest) = spec.strip_prefix("file:") {
        (
            declaration.name.clone(),
            None,
            DeclaredOrigin::Path {
                path: join_normalised(directory, rest).unwrap_or_default(),
            },
        )
    } else if let Some(rest) = spec.strip_prefix("workspace:") {
        match members.get(&declaration.name) {
            Some(path) => (
                declaration.name.clone(),
                workspace_requirement(rest),
                DeclaredOrigin::Path { path: path.clone() },
            ),
            None => (
                declaration.name.clone(),
                None,
                DeclaredOrigin::Unknown {
                    raw: spec.to_string(),
                },
            ),
        }
    } else if let Some(rest) = spec.strip_prefix("npm:") {
        match rest.rsplit_once('@') {
            Some((name, range)) => (
                name.to_string(),
                Some(range.to_string()),
                DeclaredOrigin::Registry { registry: None },
            ),
            None => (
                rest.to_string(),
                None,
                DeclaredOrigin::Registry { registry: None },
            ),
        }
    } else if is_git_spec(spec) {
        (
            declaration.name.clone(),
            None,
            DeclaredOrigin::Git {
                url: spec.to_string(),
                reference: None,
            },
        )
    } else {
        (
            declaration.name.clone(),
            Some(spec.to_string()),
            DeclaredOrigin::Registry { registry: None },
        )
    };
    DeclaredDependency {
        key: declaration.name.clone(),
        package,
        kind: if declaration.development {
            DependencyKind::Development
        } else {
            DependencyKind::Normal
        },
        target: None,
        requirement,
        origin,
        features: Vec::new(),
        default_features: true,
        optional: declaration.optional,
    }
}

/// The requirement of a `workspace:` spec: `*`, `^` and `~` ask for the
/// version of the workspace itself and constrain nothing.
fn workspace_requirement(rest: &str) -> Option<String> {
    match rest {
        "" | "*" | "^" | "~" => None,
        other => Some(other.to_string()),
    }
}

/// Whether a spec names a repository.
fn is_git_spec(spec: &str) -> bool {
    ["git+", "git:", "github:", "gitlab:", "bitbucket:"]
        .iter()
        .any(|prefix| spec.starts_with(prefix))
}

/// The entry of the lockfile of a node of the tree.
fn entry_of<'a>(lock: &'a NpmLock, path: &str) -> Option<&'a NpmLockEntry> {
    lock.entries.iter().find(|entry| entry.path == path)
}

/// The installation that satisfies `name` for a package installed at `from`.
///
/// npm looks in the `node_modules` of the package itself first and walks up
/// to the scope that encloses it.
fn resolve_from(
    installations: &BTreeMap<&str, &NpmLockEntry>,
    from: &str,
    name: &str,
) -> Option<String> {
    let mut scope = from.to_string();
    loop {
        let candidate = if scope.is_empty() {
            format!("node_modules/{name}")
        } else {
            format!("{scope}/node_modules/{name}")
        };
        if installations.contains_key(candidate.as_str()) {
            return Some(candidate);
        }
        if scope.is_empty() {
            return None;
        }
        scope = scope_of(&scope);
    }
}

/// The scope an installation lives in: the directory its `node_modules`
/// belongs to.
fn scope_of(path: &str) -> String {
    match path.rfind("/node_modules/") {
        Some(index) => path[..index].to_string(),
        None => String::new(),
    }
}

/// Stable ids for the packages of the tree: `name@version`, disambiguated by
/// the source only for the packages that would otherwise collide.
fn package_ids(nodes: &BTreeMap<String, Node>) -> BTreeMap<String, String> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for node in nodes.values() {
        *seen
            .entry(format!("{}@{}", node.name, node.version))
            .or_default() += 1;
    }
    let mut counters: BTreeMap<String, usize> = BTreeMap::new();
    let mut ids = BTreeMap::new();
    for (path, node) in nodes {
        let base = format!("{}@{}", node.name, node.version);
        let id = if seen[&base] == 1 {
            base
        } else {
            let source = node
                .source
                .lock_string()
                .unwrap_or_else(|| "path".to_string());
            let candidate = format!("{base}#{source}");
            let counter = counters.entry(candidate.clone()).or_default();
            *counter += 1;
            if *counter == 1 {
                candidate
            } else {
                format!("{candidate}#{counter}")
            }
        };
        ids.insert(path.clone(), id);
    }
    ids
}

/// Everything the lockfile resolves about the unit.
fn resolve_unit(lock: &NpmLock, members: &[Member], unit_root: &str) -> Resolved {
    let installations: BTreeMap<&str, &NpmLockEntry> = lock
        .installations()
        .map(|entry| (entry.path.as_str(), entry))
        .collect();

    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    if let Some(root) = lock.root()
        && let (Some(name), Some(version)) = (&root.name, &root.version)
    {
        nodes.insert(
            String::new(),
            Node {
                name: name.clone(),
                version: version.clone(),
                source: root.source.clone(),
                integrity: root.integrity.clone(),
                member: false,
                dependencies: Vec::new(),
            },
        );
    }
    for entry in lock.installations() {
        let (Some(name), Some(version)) = (&entry.name, &entry.version) else {
            continue;
        };
        nodes.insert(
            entry.path.clone(),
            Node {
                name: name.clone(),
                version: version.clone(),
                source: entry.source.clone(),
                integrity: entry.integrity.clone(),
                member: false,
                dependencies: Vec::new(),
            },
        );
    }

    let ids = package_ids(&nodes);
    let mut discrepancies = Vec::new();

    // Where every member stands in the tree.
    let mut member_paths: BTreeMap<String, String> = BTreeMap::new();
    for member in members {
        let Some(path) = member_path(member, unit_root, &nodes) else {
            discrepancies.push(discrepancy(
                DiscrepancyKind::MemberNotLocked,
                &member.name,
                format!("`{}` has no package in the lockfile", member.manifest),
            ));
            continue;
        };
        member_paths.insert(member.name.clone(), path.clone());
        let Some(node) = nodes.get(&path) else {
            discrepancies.push(discrepancy(
                DiscrepancyKind::MemberNotLocked,
                &member.name,
                format!("`{}` has no package in the lockfile", member.manifest),
            ));
            continue;
        };
        if let Some(declared) = &member.version
            && *declared != node.version
        {
            discrepancies.push(discrepancy(
                DiscrepancyKind::MemberVersionMismatch,
                &member.name,
                format!(
                    "the manifest says {declared}, the lockfile says {}",
                    node.version
                ),
            ));
        }
    }

    // The members are the packages of the workspace.
    for path in member_paths.values() {
        if let Some(node) = nodes.get_mut(path) {
            node.member = true;
        }
    }

    // The edges of every package: the dependencies its own entry declares.
    for (path, node) in nodes.iter_mut() {
        let Some(entry) = entry_of(lock, path) else {
            continue;
        };
        let mut dependencies = Vec::new();
        for dependency in &entry.dependencies {
            match resolve_from(&installations, path, &dependency.name) {
                Some(target) => dependencies.push(target),
                None => {
                    if !dependency.optional {
                        discrepancies.push(discrepancy(
                            DiscrepancyKind::DanglingLockEdge,
                            &ids[path],
                            format!(
                                "depends on `{}` which the lockfile does not contain",
                                dependency.name
                            ),
                        ));
                    }
                }
            }
        }
        dependencies.sort();
        dependencies.dedup();
        node.dependencies = dependencies;
    }

    // The workspace members are installed at the root of the tree, so the
    // root reaches every one of them even when no manifest declares it.
    for path in member_paths.values() {
        if path.is_empty() {
            continue;
        }
        let Some(root) = nodes.get_mut("") else {
            continue;
        };
        if !root.dependencies.contains(path) {
            root.dependencies.push(path.clone());
        }
    }
    if let Some(root) = nodes.get_mut("") {
        root.dependencies.sort();
        root.dependencies.dedup();
    }

    // What the declarations of the members resolve to.
    let mut declared_by: BTreeMap<String, Vec<DeclaredUse>> = BTreeMap::new();
    let mut direct_kinds: BTreeMap<String, BTreeSet<DependencyKind>> = BTreeMap::new();
    let mut member_edges: BTreeMap<String, Vec<(DependencyKind, String)>> = BTreeMap::new();
    let mut unresolved = Vec::new();
    for member in members {
        let Some(path) = member_paths.get(&member.name).cloned() else {
            continue;
        };
        let declared_names: BTreeSet<&str> = member
            .declarations
            .iter()
            .map(|declaration| declaration.package.as_str())
            .collect();
        for declaration in &member.declarations {
            let uses = DeclaredUse {
                member: member.name.clone(),
                manifest: member.manifest.clone(),
                declaration: declaration.clone(),
            };
            let Some(target) = resolve_from(&installations, &path, &declaration.package) else {
                discrepancies.push(discrepancy(
                    DiscrepancyKind::DeclaredNotLocked,
                    &member.name,
                    format!(
                        "declares `{}` and the lockfile does not resolve it",
                        declaration.package
                    ),
                ));
                unresolved.push(uses);
                continue;
            };
            let Some(node) = nodes.get(&target) else {
                // The installation names no version: the lockfile resolves
                // nothing for this declaration.
                discrepancies.push(discrepancy(
                    DiscrepancyKind::DeclaredNotLocked,
                    &member.name,
                    format!(
                        "declares `{}` and the lockfile does not resolve it",
                        declaration.package
                    ),
                ));
                unresolved.push(uses);
                continue;
            };
            let target_id = ids[&target].clone();
            let version = node.version.clone();
            if let Some(requirement) = &declaration.requirement {
                match npm_requirement_matches(requirement, &version) {
                    RequirementMatch::Satisfied => {}
                    RequirementMatch::Unsatisfied => {
                        discrepancies.push(discrepancy(
                            DiscrepancyKind::RequirementUnsatisfied,
                            &member.name,
                            format!(
                                "`{}` requires `{requirement}` and the lockfile has {version}",
                                declaration.package
                            ),
                        ));
                        unresolved.push(uses);
                        continue;
                    }
                    RequirementMatch::Unverifiable => {
                        discrepancies.push(discrepancy(
                            DiscrepancyKind::RequirementUnverifiable,
                            &member.name,
                            format!(
                                "the requirement `{requirement}` of `{}` is not in a grammar this reader covers",
                                declaration.package
                            ),
                        ));
                    }
                }
            }
            declared_by.entry(target_id.clone()).or_default().push(uses);
            direct_kinds
                .entry(target_id.clone())
                .or_default()
                .insert(declaration.kind);
            member_edges
                .entry(path.clone())
                .or_default()
                .push((declaration.kind, target));
        }
        // What the lockfile lists for the member and no declaration names.
        if let Some(entry) = entry_of(lock, &path) {
            for dependency in &entry.dependencies {
                if !declared_names.contains(dependency.name.as_str()) {
                    discrepancies.push(discrepancy(
                        DiscrepancyKind::LockedNotDeclared,
                        &member.name,
                        format!(
                            "the lockfile lists `{}` and no declaration of the manifest names it",
                            dependency.name
                        ),
                    ));
                }
            }
        }
    }

    // The kinds the member declarations reach.
    let reachable = propagate(&nodes, &member_edges, &member_paths);
    let reached = reach_all(&nodes, &member_paths);
    for path in nodes.keys() {
        if !member_paths.values().any(|member| member == path)
            && !reached.contains(path)
            && !members.is_empty()
        {
            discrepancies.push(discrepancy(
                DiscrepancyKind::OrphanLockedPackage,
                &ids[path],
                "no workspace member reaches this locked package".to_string(),
            ));
        }
    }

    let mut packages: Vec<ResolvedPackage> = nodes
        .iter()
        .map(|(path, node)| {
            let mut dependencies: Vec<String> = node
                .dependencies
                .iter()
                .filter_map(|target| ids.get(target).cloned())
                .collect();
            dependencies.sort();
            dependencies.dedup();
            let mut uses = declared_by.remove(&ids[path]).unwrap_or_default();
            uses.sort();
            uses.dedup();
            ResolvedPackage {
                id: ids[path].clone(),
                name: node.name.clone(),
                version: node.version.clone(),
                source: node.source.clone(),
                purl: npm_purl(&node.name, &node.version, &node.source),
                checksum: node.integrity.clone(),
                integrity: integrity_of(node),
                workspace_member: node.member,
                declared_by: uses,
                direct_kinds: direct_kinds.remove(&ids[path]).unwrap_or_default(),
                reachable_via: reachable.get(path).cloned().unwrap_or_default(),
                dependencies,
            }
        })
        .collect();
    packages.sort_by(|a, b| a.id.cmp(&b.id));
    discrepancies.sort();
    discrepancies.dedup();
    unresolved.sort();
    unresolved.dedup();
    Resolved {
        packages,
        unresolved,
        discrepancies,
    }
}

/// Where a member stands in the tree: the root project for the manifest of
/// the unit root, the installation that links it for the others. `None` when
/// the lockfile resolves no package for the member.
fn member_path(member: &Member, unit_root: &str, nodes: &BTreeMap<String, Node>) -> Option<String> {
    if member.directory == unit_root && nodes.get("").is_some_and(|root| root.name == member.name) {
        return Some(String::new());
    }
    nodes
        .iter()
        .find(|(path, node)| node.name == member.name && !path.is_empty())
        .map(|(path, _)| path.clone())
}

/// What guards the bytes of a package.
fn integrity_of(node: &Node) -> Integrity {
    if node.integrity.is_some() {
        Integrity::Checksummed
    } else if matches!(node.source, PackageSource::Git { .. }) {
        Integrity::PinnedCommit
    } else {
        Integrity::Unpinned
    }
}

/// Every package reachable from the members through the edges of the tree.
fn reach_all(
    nodes: &BTreeMap<String, Node>,
    members: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = members.values().cloned().collect();
    while let Some(node) = stack.pop() {
        let Some(node) = nodes.get(&node) else {
            continue;
        };
        for next in &node.dependencies {
            if seen.insert(next.clone()) {
                stack.push(next.clone());
            }
        }
    }
    seen
}

/// For each package, the kinds of the member declarations that reach it.
fn propagate(
    nodes: &BTreeMap<String, Node>,
    member_edges: &BTreeMap<String, Vec<(DependencyKind, String)>>,
    members: &BTreeMap<String, String>,
) -> BTreeMap<String, BTreeSet<DependencyKind>> {
    let mut reachable: BTreeMap<String, BTreeSet<DependencyKind>> = BTreeMap::new();
    let mut stack: Vec<(String, DependencyKind)> = member_edges
        .values()
        .flatten()
        .map(|&(kind, ref target)| (target.clone(), kind))
        .collect();
    while let Some((node, carried)) = stack.pop() {
        if !reachable.entry(node.clone()).or_default().insert(carried) {
            continue;
        }
        let Some(entry) = nodes.get(&node) else {
            continue;
        };
        let is_member = members.values().any(|member| *member == node);
        if is_member {
            for &(kind, ref next) in member_edges.get(&node).into_iter().flatten() {
                match kind {
                    DependencyKind::Development => {}
                    DependencyKind::Build => stack.push((next.clone(), DependencyKind::Build)),
                    DependencyKind::Normal => stack.push((next.clone(), carried)),
                }
            }
        } else {
            for next in &entry.dependencies {
                stack.push((next.clone(), carried));
            }
        }
    }
    reachable
}

/// The state of the four layers of an npm unit.
fn layers(declared_complete: bool, has_members: bool, lock: Option<&NpmLock>) -> Vec<LayerStatus> {
    let declared = match (has_members, declared_complete) {
        (true, true) => (
            CoverageStatus::Collected,
            "every manifest of the unit was read",
        ),
        (true, false) => (
            CoverageStatus::Partial,
            "some manifest of the unit could not be parsed",
        ),
        (false, _) => (
            CoverageStatus::NotCollected,
            "the unit has no readable package manifest",
        ),
    };
    let resolved = match lock {
        Some(_) => (
            CoverageStatus::Collected,
            "read from package-lock.json: versions, sources, integrity and edges; the features of a package and the kind of an edge between two packages that are not members are not in a lockfile",
        ),
        None => (
            CoverageStatus::NotCollected,
            "the revision tracks no package-lock.json for this unit",
        ),
    };
    vec![
        LayerStatus {
            layer: DependencyLayer::Declared,
            status: declared.0,
            note: declared.1.to_string(),
        },
        LayerStatus {
            layer: DependencyLayer::Resolved,
            status: resolved.0,
            note: resolved.1.to_string(),
        },
        crate::domain::dependency_inventory::observed::not_collected(
            "the sources of this unit were not read, so no import was observed",
        ),
        LayerStatus {
            layer: DependencyLayer::Distributed,
            status: CoverageStatus::NotCollected,
            note: "what a build ships needs the built artifact or an SBOM of it; a repository revision holds neither and no SBOM was supplied".to_string(),
        },
    ]
}

/// The crates present in more than one version.
fn multiple_versions(packages: &[ResolvedPackage]) -> Vec<MultipleVersions> {
    let mut by_name: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for package in packages {
        by_name
            .entry(&package.name)
            .or_default()
            .insert(&package.version);
    }
    by_name
        .into_iter()
        .filter(|(_, versions)| versions.len() > 1)
        .map(|(name, versions)| MultipleVersions {
            name: name.to_string(),
            versions: versions.into_iter().map(str::to_string).collect(),
        })
        .collect()
}

/// A digest of the resolved packages and their edges.
fn resolved_digest(packages: &[ResolvedPackage]) -> String {
    let essence: Vec<_> = packages
        .iter()
        .map(|package| {
            (
                &package.id,
                package.source.lock_string(),
                &package.checksum,
                &package.dependencies,
            )
        })
        .collect();
    let bytes = serde_json::to_vec(&essence).expect("plain strings always serialise");
    ContentDigest::from_bytes(&bytes).as_hex().to_string()
}

/// Builds the inventory of one npm workspace unit from the bytes of its
/// files.
pub fn inventory_unit(unit: &UnitInput) -> WorkspaceInventory {
    let declared = read_manifests(unit);
    let mut discrepancies = declared.problems.clone();
    let (lock, lock_unreadable) = match &unit.lock {
        Some(file) => match NpmLock::parse(&file.bytes) {
            Ok(lock) => (Some(lock), false),
            Err(error) => {
                discrepancies.push(discrepancy(
                    DiscrepancyKind::UnreadableFile,
                    &file.path,
                    error.to_string(),
                ));
                (None, true)
            }
        },
        None => (None, false),
    };

    let (packages, unresolved, mut resolved_discrepancies) = match &lock {
        Some(lock) => {
            let resolved = resolve_unit(lock, &declared.members, &unit.root);
            (
                resolved.packages,
                resolved.unresolved,
                resolved.discrepancies,
            )
        }
        None => {
            let uses = declared
                .members
                .iter()
                .flat_map(|member| {
                    member.declarations.iter().map(|declaration| DeclaredUse {
                        member: member.name.clone(),
                        manifest: member.manifest.clone(),
                        declaration: declaration.clone(),
                    })
                })
                .collect();
            (Vec::new(), uses, Vec::new())
        }
    };
    discrepancies.append(&mut resolved_discrepancies);
    discrepancies.sort();
    discrepancies.dedup();

    let freshness = if unit.lock.is_none() {
        LockFreshness::NoLockfile
    } else if declared.members.is_empty() && declared.problems.is_empty() {
        LockFreshness::NoManifest
    } else if discrepancies.iter().any(|found| found.kind.proves_stale()) {
        LockFreshness::Stale
    } else if lock_unreadable || !discrepancies.is_empty() {
        LockFreshness::Partial
    } else {
        LockFreshness::Consistent
    };
    let layer_rows = layers(
        declared.problems.is_empty(),
        !declared.members.is_empty(),
        lock.as_ref(),
    );
    WorkspaceInventory {
        ecosystem: ECOSYSTEM.to_string(),
        root: display_root(&unit.root),
        lockfile: unit.lock.as_ref().map(anchor),
        lock_format_version: lock.as_ref().and_then(|lock| lock.format_version),
        manifests: declared.anchors,
        members: declared
            .members
            .iter()
            .map(|member| MemberSummary {
                name: member.name.clone(),
                version: member.version.clone(),
                manifest: member.manifest.clone(),
            })
            .collect(),
        freshness,
        discrepancies,
        multiple_versions: multiple_versions(&packages),
        resolved_digest: resolved_digest(&packages),
        observed: Vec::new(),
        native: None,
        packages,
        unresolved_declarations: unresolved,
        layers: layer_rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = r#"{
        "name": "npm-workspace",
        "version": "1.0.0",
        "private": true,
        "workspaces": ["packages/*"],
        "dependencies": { "is-number": "^7.0.0" }
    }"#;

    const LOCK: &str = r#"{
        "name": "npm-workspace",
        "version": "1.0.0",
        "lockfileVersion": 3,
        "packages": {
            "": {
                "name": "npm-workspace",
                "version": "1.0.0",
                "dependencies": { "is-number": "^7.0.0" }
            },
            "node_modules/is-number": {
                "version": "7.0.0",
                "resolved": "https://registry.npmjs.org/is-number/-/is-number-7.0.0.tgz",
                "integrity": "sha512-abc"
            }
        }
    }"#;

    fn file(path: &str, text: &str) -> SourceFile {
        SourceFile {
            path: path.to_string(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    fn unit() -> UnitInput {
        UnitInput {
            root: String::new(),
            lock: Some(file("package-lock.json", LOCK)),
            manifests: vec![file("package.json", ROOT)],
        }
    }

    #[test]
    fn the_resolved_layer_states_the_version_the_source_and_the_integrity() {
        let inventory = inventory_unit(&unit());

        assert_eq!(inventory.ecosystem, "npm");
        assert_eq!(inventory.freshness, LockFreshness::Consistent);
        assert_eq!(inventory.packages.len(), 2);
        let is_number = inventory
            .packages
            .iter()
            .find(|package| package.name == "is-number")
            .expect("is-number");
        assert_eq!(is_number.version, "7.0.0");
        assert_eq!(is_number.checksum.as_deref(), Some("sha512-abc"));
        assert_eq!(is_number.purl.as_deref(), Some("pkg:npm/is-number@7.0.0"));
        assert_eq!(is_number.integrity, Integrity::Checksummed);
    }

    #[test]
    fn a_declaration_that_the_lockfile_does_not_resolve_is_reported() {
        let mut unit = unit();
        unit.manifests = vec![file(
            "package.json",
            r#"{"name":"npm-workspace","version":"1.0.0","dependencies":{"ghost":"^1.0.0"}}"#,
        )];

        let inventory = inventory_unit(&unit);

        assert_eq!(inventory.freshness, LockFreshness::Stale);
        assert!(
            inventory
                .discrepancies
                .iter()
                .any(|found| found.kind == DiscrepancyKind::DeclaredNotLocked)
        );
        assert_eq!(inventory.unresolved_declarations.len(), 1);
    }

    #[test]
    fn a_requirement_the_lockfile_does_not_satisfy_is_reported() {
        let mut unit = unit();
        unit.manifests = vec![file(
            "package.json",
            r#"{"name":"npm-workspace","version":"1.0.0","dependencies":{"is-number":"^8.0.0"}}"#,
        )];

        let inventory = inventory_unit(&unit);

        assert_eq!(inventory.freshness, LockFreshness::Stale);
        assert!(
            inventory
                .discrepancies
                .iter()
                .any(|found| found.kind == DiscrepancyKind::RequirementUnsatisfied)
        );
    }

    #[test]
    fn a_unit_without_a_lockfile_says_so_instead_of_claiming_an_empty_resolution() {
        let mut unit = unit();
        unit.lock = None;

        let inventory = inventory_unit(&unit);

        assert_eq!(inventory.freshness, LockFreshness::NoLockfile);
        assert!(inventory.packages.is_empty());
        assert_eq!(inventory.unresolved_declarations.len(), 1);
    }

    #[test]
    fn an_unreadable_lockfile_is_reported_and_never_read_as_a_missing_one() {
        let mut unit = unit();
        unit.lock = Some(file("package-lock.json", "{ not json"));

        let inventory = inventory_unit(&unit);

        assert_eq!(inventory.freshness, LockFreshness::Partial);
        assert!(
            inventory
                .discrepancies
                .iter()
                .any(|found| found.kind == DiscrepancyKind::UnreadableFile)
        );
    }
}
