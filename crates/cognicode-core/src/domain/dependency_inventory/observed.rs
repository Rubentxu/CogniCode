//! The observed layer: what the source code of a workspace unit imports.
//!
//! The layer is a pure function of the facts the collection gathered: the
//! imports each source file makes and the member each file belongs to. It
//! crosses them with the declared layer —what the manifests ask for— and
//! reports the disagreement per workspace member.
//!
//! Two things the layer is not:
//!
//! * An import is not a package. `use serde::Serialize` says the source
//!   names `serde`; it does not say that the artifact ships `serde`, and a
//!   declared crate is not in the artifact either.
//! * A disagreement is not a stale lockfile. The declared layer and the
//!   observed layer can disagree while the lockfile is perfectly in date,
//!   so a discrepancy of this layer never proves staleness.
//!
//! What the reader sees is what the grammar of the language writes: the
//! `use` declarations of the source. An import a macro generates, a file
//! an `include!` pulls in and the exports of a `#[macro_use]` crate are not
//! `use` declarations of the source, and the layer says so instead of
//! claiming a completeness it does not have.

use std::collections::{BTreeMap, BTreeSet};

use super::declared::DependencyKind;
use super::model::{
    CoverageStatus, DeclaredUse, DependencyLayer, Discrepancy, DiscrepancyKind, LayerStatus,
    WorkspaceInventory,
};

/// One import the source of a workspace member makes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ObservedImport {
    /// The member whose source makes the import.
    pub member: String,
    /// The external package the import names.
    pub package: String,
    /// The file the import was read from, repository-relative.
    pub file: String,
}

/// A source file the collection did not read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ObservedSkip {
    /// The repository-relative path of the file.
    pub file: String,
    /// Why it was not read.
    pub reason: String,
}

/// What the collection of one unit found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ObservedFacts {
    /// The imports, one per member, package and file.
    pub imports: Vec<ObservedImport>,
    /// The members whose sources were read.
    pub covered_members: Vec<String>,
    /// The source files that were read.
    pub files_read: usize,
    /// The source files that were not read, and why.
    pub skipped: Vec<ObservedSkip>,
}

/// What the sources of one member import.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ObservedMember {
    /// The member.
    pub member: String,
    /// The external packages its sources import, sorted.
    pub packages: Vec<String>,
}

/// What the observed layer does not see, in the words of the answer.
///
/// The reader sees the `use` declarations the grammar of the language
/// writes, and it was measured what it does not see: an import a macro
/// generates, a file an `include!` pulls in and a crate brought in with
/// `#[macro_use]` are not declarations of the source, and neither is a
/// derive or an attribute, so a crate the code only names through a derive
/// looks unobserved. A `use` behind a `cfg` attribute is seen whether the
/// attribute holds or not.
pub const LIMIT: &str = "the reader sees the `use` declarations the grammar writes: an import a macro generates, a file an `include!` pulls in and a crate brought in with `#[macro_use]` are not seen, a derive or an attribute is not a declaration, so a crate the code only names through a derive looks unobserved, and a `use` behind a `cfg` attribute is seen whether the attribute holds or not";

/// What an import does not prove, in the words of the answer.
pub const NOT_A_PACKAGE: &str = "an import is not a package of the artifact: the source naming a crate says the code uses it, not that the artifact ships it, and a declared crate is not in the artifact either";

/// The state of the observed layer when no source of the unit was read.
pub fn not_collected(reason: &str) -> LayerStatus {
    LayerStatus {
        layer: DependencyLayer::Observed,
        status: CoverageStatus::NotCollected,
        note: reason.to_string(),
    }
}

/// The state of the observed layer for the facts that were collected.
///
/// The layer is collected when the sources of the unit were read, partial
/// when some of them were not, and not collected when there was nothing to
/// read: a unit with no source file has no import to observe, and saying
/// otherwise would claim a coverage nobody measured.
pub fn layer_status(facts: &ObservedFacts) -> LayerStatus {
    let (status, note) = if facts.files_read == 0 {
        (
            CoverageStatus::NotCollected,
            "the revision tracks no source file of this unit, so no import was observed"
                .to_string(),
        )
    } else if !facts.skipped.is_empty() {
        (
            CoverageStatus::Partial,
            format!(
                "the imports of {} source file(s) of this unit were read and {} file(s) were not: {LIMIT}",
                facts.files_read,
                facts.skipped.len()
            ),
        )
    } else {
        (
            CoverageStatus::Collected,
            format!(
                "the imports of {} source file(s) of this unit were read: {LIMIT}; {NOT_A_PACKAGE}",
                facts.files_read
            ),
        )
    };
    LayerStatus {
        layer: DependencyLayer::Observed,
        status,
        note,
    }
}

/// What a member declares of one package: the kinds it declares it in, and
/// the resolved packages the declaration reaches.
struct Declared {
    kinds: BTreeSet<DependencyKind>,
    ids: BTreeSet<String>,
}

/// The packages each member declares, and the kinds it declares them in.
fn declared_by_member(
    inventory: &WorkspaceInventory,
) -> BTreeMap<String, BTreeMap<String, Declared>> {
    let mut declared: BTreeMap<String, BTreeMap<String, Declared>> = BTreeMap::new();
    let mut record = |use_: &DeclaredUse, id: Option<&str>| {
        let entry = declared
            .entry(use_.member.clone())
            .or_default()
            .entry(use_.declaration.package.clone())
            .or_insert_with(|| Declared {
                kinds: BTreeSet::new(),
                ids: BTreeSet::new(),
            });
        entry.kinds.insert(use_.declaration.kind);
        if let Some(id) = id {
            entry.ids.insert(id.to_string());
        }
    };
    for package in &inventory.packages {
        for use_ in &package.declared_by {
            record(use_, Some(package.id.as_str()));
        }
    }
    for use_ in &inventory.unresolved_declarations {
        record(use_, None);
    }
    declared
}

/// The resolved packages a declaration reaches, in the words of the answer.
fn resolved_of(ids: &BTreeSet<String>) -> String {
    if ids.is_empty() {
        return String::new();
    }
    let names: Vec<String> = ids.iter().map(|id| format!("`{id}`")).collect();
    format!(" (resolved as {})", names.join(", "))
}

/// The packages each member's sources import.
fn observed_by_member(facts: &ObservedFacts) -> BTreeMap<String, BTreeSet<String>> {
    let mut observed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for import in &facts.imports {
        observed
            .entry(import.member.clone())
            .or_default()
            .insert(import.package.clone());
    }
    observed
}

/// Crosses the declared layer with the observed one, per workspace member.
///
/// The subject of every disagreement is the member: the declaration and
/// the import belong to a member, and the member is what a reader of the
/// answer can act on.
///
/// A development dependency is not reported as unobserved: it is imported
/// by the tests, and the reader reads neither a doctest nor the difference
/// between a test import and a runtime one.
pub fn cross(inventory: &WorkspaceInventory, facts: &ObservedFacts) -> Vec<Discrepancy> {
    let declared = declared_by_member(inventory);
    let observed = observed_by_member(facts);
    let covered: BTreeSet<&str> = facts.covered_members.iter().map(String::as_str).collect();
    let mut found = Vec::new();
    for (member, packages) in &declared {
        if !covered.contains(member.as_str()) {
            continue;
        }
        let seen = observed.get(member);
        for (package, declaration) in packages {
            if declaration
                .kinds
                .iter()
                .all(|kind| *kind == DependencyKind::Development)
            {
                continue;
            }
            if seen.is_some_and(|seen| seen.contains(package)) {
                continue;
            }
            found.push(Discrepancy {
                kind: DiscrepancyKind::DeclaredNotObserved,
                subject: member.clone(),
                detail: format!(
                    "declares `{package}`{} and no source file of the member imports it",
                    resolved_of(&declaration.ids)
                ),
            });
        }
    }
    for (member, packages) in &observed {
        for package in packages {
            if declared
                .get(member)
                .is_some_and(|declared| declared.contains_key(package))
            {
                continue;
            }
            found.push(Discrepancy {
                kind: DiscrepancyKind::ObservedNotDeclared,
                subject: member.clone(),
                detail: format!("imports `{package}` and no declaration of the member names it"),
            });
        }
    }
    found.sort();
    found.dedup();
    found
}

/// The packages the sources of each member import.
fn members_of(facts: &ObservedFacts) -> Vec<ObservedMember> {
    let mut members: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for import in &facts.imports {
        members
            .entry(import.member.clone())
            .or_default()
            .insert(import.package.clone());
    }
    members
        .into_iter()
        .map(|(member, packages)| ObservedMember {
            member,
            packages: packages.into_iter().collect(),
        })
        .collect()
}

/// Applies the observed facts to an inventory: the coverage of the layer,
/// the packages each member imports and the disagreements per member.
///
/// The freshness verdict is not touched: a disagreement between what a
/// manifest asks for and what the source imports says nothing about
/// whether the lockfile is out of date.
pub fn apply(inventory: &mut WorkspaceInventory, facts: &ObservedFacts) {
    let discrepancies = cross(inventory, facts);
    inventory
        .layers
        .retain(|row| row.layer != DependencyLayer::Observed);
    inventory.layers.push(layer_status(facts));
    inventory.layers.sort_by_key(|row| row.layer);
    inventory.observed = members_of(facts);
    inventory.discrepancies.extend(discrepancies);
    inventory.discrepancies.sort();
    inventory.discrepancies.dedup();
}

/// The external packages an import path of the Cargo ecosystem names.
///
/// A Rust import path names the crate at its head: `serde::Serialize`
/// names `serde`. The paths that name no crate —`crate::`, `self::`,
/// `super::`— name the project itself, and `std`, `core`, `alloc`,
/// `proc_macro` and `test` name the standard library, which no manifest
/// declares. A group of paths names every crate in it.
pub fn cargo_packages(path: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for head in heads(path) {
        if matches!(head.as_str(), "crate" | "self" | "super") {
            continue;
        }
        if matches!(
            head.as_str(),
            "std" | "core" | "alloc" | "proc_macro" | "test"
        ) {
            continue;
        }
        found.push(head);
    }
    found.sort();
    found.dedup();
    found
}

/// The crate every path of an import names.
///
/// The text of an import is a use tree: `serde::Serialize`,
/// `serde::{Serialize, Deserialize}` or `{serde::Serialize, memchr::Memchr}`.
/// The head of each path of the tree is the crate it names, and the alias a
/// path is bound to (`use a::b as c;`) does not change the crate.
fn heads(path: &str) -> Vec<String> {
    let mut found = Vec::new();
    for part in paths(path) {
        let head = part.split(" as ").next().unwrap_or(part.as_str()).trim();
        let head = head.strip_prefix("::").unwrap_or(head).trim();
        let head = head.split("::").next().unwrap_or(head).trim();
        if !head.is_empty() {
            found.push(head.to_string());
        }
    }
    found
}

/// The paths of an import, one per path of its use tree.
fn paths(text: &str) -> Vec<String> {
    let text = text.trim();
    let text = match text
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
    {
        Some(inner) => inner.trim(),
        None => text,
    };
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for character in text.chars() {
        match character {
            '{' => {
                depth += 1;
                current.push(character);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                current.push(character);
            }
            ',' if depth == 0 => {
                parts.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(character),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current.trim().to_string());
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::dependency_inventory::declared::{DeclaredDependency, DeclaredOrigin};
    use crate::domain::dependency_inventory::model::MemberSummary;
    use crate::domain::dependency_inventory::model::ResolvedPackage;
    use crate::domain::dependency_inventory::source::PackageSource;

    fn declaration(package: &str, kind: DependencyKind) -> DeclaredDependency {
        DeclaredDependency {
            key: package.to_string(),
            package: package.to_string(),
            kind,
            target: None,
            requirement: None,
            origin: DeclaredOrigin::Registry { registry: None },
            features: Vec::new(),
            default_features: true,
            optional: false,
        }
    }

    fn inventory(declarations: &[(&str, &str, DependencyKind)]) -> WorkspaceInventory {
        let mut packages: Vec<ResolvedPackage> = Vec::new();
        for (member, package, kind) in declarations {
            let use_ = DeclaredUse {
                member: (*member).to_string(),
                manifest: format!("{member}/Cargo.toml"),
                declaration: declaration(package, *kind),
            };
            match packages
                .iter_mut()
                .find(|candidate| candidate.name == *package)
            {
                Some(candidate) => candidate.declared_by.push(use_),
                None => packages.push(ResolvedPackage {
                    id: format!("{package}@1.0.0"),
                    name: (*package).to_string(),
                    version: "1.0.0".to_string(),
                    source: PackageSource::Registry {
                        url: "registry+https://github.com/rust-lang/crates.io-index".to_string(),
                    },
                    purl: None,
                    checksum: None,
                    integrity: super::super::model::Integrity::Unpinned,
                    workspace_member: false,
                    declared_by: vec![use_],
                    direct_kinds: BTreeSet::new(),
                    reachable_via: BTreeSet::new(),
                    dependencies: Vec::new(),
                }),
            }
        }
        WorkspaceInventory {
            ecosystem: "cargo".to_string(),
            root: ".".to_string(),
            lockfile: None,
            lock_format_version: None,
            manifests: Vec::new(),
            members: vec![MemberSummary {
                name: "app".to_string(),
                version: Some("0.1.0".to_string()),
                manifest: "app/Cargo.toml".to_string(),
            }],
            freshness: crate::domain::dependency_inventory::model::LockFreshness::Consistent,
            discrepancies: Vec::new(),
            multiple_versions: Vec::new(),
            packages,
            unresolved_declarations: Vec::new(),
            layers: Vec::new(),
            resolved_digest: String::new(),
            observed: Vec::new(),
            native: None,
        }
    }

    fn facts(imports: &[(&str, &str)], covered: &[&str]) -> ObservedFacts {
        ObservedFacts {
            imports: imports
                .iter()
                .map(|(member, package)| ObservedImport {
                    member: (*member).to_string(),
                    package: (*package).to_string(),
                    file: "app/src/lib.rs".to_string(),
                })
                .collect(),
            covered_members: covered.iter().map(|member| (*member).to_string()).collect(),
            files_read: 1,
            skipped: Vec::new(),
        }
    }

    #[test]
    fn an_import_path_names_the_crate_at_its_head() {
        assert_eq!(cargo_packages("serde::Serialize"), vec!["serde"]);
        assert_eq!(cargo_packages("::serde::Serialize"), vec!["serde"]);
        assert_eq!(cargo_packages("memchr::Memchr as M"), vec!["memchr"]);
        assert_eq!(
            cargo_packages("serde::{Serialize, Deserialize}"),
            vec!["serde"]
        );
    }

    #[test]
    fn a_group_of_paths_names_every_crate_in_it() {
        assert_eq!(
            cargo_packages("{serde::Serialize, memchr::Memchr}"),
            vec!["memchr", "serde"]
        );
    }

    #[test]
    fn a_path_that_names_no_crate_names_no_package() {
        assert!(cargo_packages("crate::domain::Thing").is_empty());
        assert!(cargo_packages("self::Thing").is_empty());
        assert!(cargo_packages("super::Thing").is_empty());
        assert!(cargo_packages("std::collections::HashMap").is_empty());
        assert!(cargo_packages("core::fmt").is_empty());
    }

    #[test]
    fn a_declaration_the_source_does_not_import_is_a_disagreement_of_the_member() {
        let mut found = inventory(&[("app", "serde", DependencyKind::Normal)]);
        let facts = facts(&[], &["app"]);

        let discrepancies = cross(&found, &facts);

        assert_eq!(discrepancies.len(), 1);
        assert_eq!(discrepancies[0].kind, DiscrepancyKind::DeclaredNotObserved);
        assert_eq!(discrepancies[0].subject, "app");
        assert!(discrepancies[0].detail.contains("serde"));

        found.discrepancies.extend(discrepancies);
        apply(&mut found, &facts);
        assert_eq!(found.discrepancies.len(), 1);
        assert_eq!(
            found
                .layers
                .iter()
                .find(|row| row.layer == DependencyLayer::Observed)
                .expect("the observed layer")
                .status,
            CoverageStatus::Collected
        );
    }

    #[test]
    fn an_import_no_declaration_names_is_a_disagreement_of_the_member() {
        let found = inventory(&[("app", "serde", DependencyKind::Normal)]);
        let facts = facts(&[("app", "serde"), ("app", "itoa")], &["app"]);

        let discrepancies = cross(&found, &facts);

        assert_eq!(discrepancies.len(), 1);
        assert_eq!(discrepancies[0].kind, DiscrepancyKind::ObservedNotDeclared);
        assert_eq!(discrepancies[0].subject, "app");
    }

    #[test]
    fn a_development_dependency_is_not_reported_as_unobserved() {
        let found = inventory(&[("app", "tempfile", DependencyKind::Development)]);
        let facts = facts(&[], &["app"]);

        assert!(cross(&found, &facts).is_empty());
    }

    #[test]
    fn a_member_whose_sources_were_not_read_is_not_judged() {
        let found = inventory(&[("app", "serde", DependencyKind::Normal)]);
        let facts = facts(&[], &[]);

        assert!(cross(&found, &facts).is_empty());
    }

    #[test]
    fn the_layer_is_not_collected_when_there_was_no_source_to_read() {
        let facts = ObservedFacts::default();

        let row = layer_status(&facts);

        assert_eq!(row.status, CoverageStatus::NotCollected);
        assert!(row.note.contains("no source file"));
    }

    #[test]
    fn the_layer_is_partial_when_a_source_file_was_not_read() {
        let facts = ObservedFacts {
            imports: Vec::new(),
            covered_members: vec!["app".to_string()],
            files_read: 2,
            skipped: vec![ObservedSkip {
                file: "app/src/broken.rs".to_string(),
                reason: "too large".to_string(),
            }],
        };

        let row = layer_status(&facts);

        assert_eq!(row.status, CoverageStatus::Partial);
        assert!(row.note.contains("macro"), "{}", row.note);
    }
}
