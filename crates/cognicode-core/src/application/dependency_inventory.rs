//! The use case behind the dependency inventory: read the dependency files of
//! a revision, reconcile them, and answer the three questions a consumer asks
//! of it (the inventory, who depends on a package, what changed since a base
//! revision).
//!
//! The CLI and the MCP server reach this module through one goal, so both
//! surfaces get the same answer and the same limits. Reading is offline and
//! bounded: only the bytes of the tracked files of the ecosystems that have
//! an adapter are read, through the revision reader, and no package manager
//! is ever launched.
//!
//! Every ecosystem enters through the same seam, the adapter of
//! [`crate::domain::dependency_inventory::ecosystem`], and every ecosystem
//! answers through this one function. The answer states which ecosystems it
//! covers and which it does not: a coverage is never inferred from a lockfile
//! that happens to be in the tree.
//!
//! The native resolution of a unit is the one thing here that leaves the
//! bytes of the revision: it asks the package manager itself what it
//! resolved, and only when the operator asked for it, authorised it and an
//! isolation-capable backend can serve it. It is an enrichment of the
//! resolved layer with a coverage of its own, never a replacement of it.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::application::artifact_sbom::{DistributionAnswer, DistributionQuery, distribute};
use crate::application::dependency_inventory_native::{NativeRequest, resolve as resolve_native};
use crate::application::portable_execution::ExecutionBackend;
use crate::domain::dependency_inventory::ecosystem::{self, EcosystemAdapter, EcosystemCoverage};
use crate::domain::dependency_inventory::native::parse as parse_native;
use crate::domain::dependency_inventory::observed::apply as apply_observed_layer;
use crate::domain::dependency_inventory::sbom::SbomLimits;
use crate::domain::dependency_inventory::{
    DependentsReport, Discrepancy, DiscrepancyKind, InventoryDelta, LockFreshness, NativeLayer,
    SourceFile, WorkspaceInventory, dependents_of, diff_inventories, diff_packages,
};
use crate::domain::scm::{BlobRead, PathKey, RevisionReader, ScmError, SourceRef, SourceRevision};
use crate::refactor::apply::AuthorizationToken;

mod observed;

/// How much of a repository the reader is willing to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryLimits {
    /// The largest single dependency file read, in bytes.
    pub max_file_bytes: u64,
    /// The most dependency files read from one revision.
    pub max_files: usize,
    /// The bounds of an SBOM document.
    pub sbom: SbomLimits,
}

impl Default for InventoryLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 8 * 1024 * 1024,
            max_files: 2_000,
            sbom: SbomLimits::default(),
        }
    }
}

/// What the host offers the native resolution of a unit: the backend that
/// may serve it, the workspace it runs in, the unit it applies to and the
/// authorisation of the operator.
///
/// The context is what the *host* offers; what the operator asked for is in
/// the same place, because the two cannot be separated: without an
/// authorisation the tool is never launched, and without an
/// isolation-capable backend the tool is never launched either.
pub struct NativeContext {
    /// The backend that may serve the resolution. Only an
    /// isolation-capable backend may serve it: the spec demands
    /// isolation, and a backend that cannot isolate the work answers
    /// `UnavailableCapability` instead of running it unisolated.
    pub backend: Box<dyn ExecutionBackend>,
    /// The workspace the resolution runs in. The sandbox sees this
    /// directory and nothing else.
    pub workspace: PathBuf,
    /// The unit root, relative to the workspace. An empty value or `.` is
    /// the workspace root.
    pub unit_root: String,
    /// The authorisation of the operator.
    pub authorisation: AuthorizationToken,
}

/// What a consumer asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryQuery {
    /// The revision to inventory (`HEAD`, a branch, a commit).
    pub revision: String,
    /// A revision to compare against: adds the delta of the resolved layer.
    pub base: Option<String>,
    /// A package (`name` or `name@version`) whose transitive dependents are
    /// wanted.
    pub dependents: Option<String>,
    /// Restricts the answer to the units that contain or lie under this
    /// repository-relative path.
    pub path: Option<String>,
    /// An SBOM to compare the resolved inventory with: fills the
    /// distributed layer as a claim of its producer.
    pub distribution: Option<DistributionQuery>,
}

/// A resolved revision, as the answer anchors itself to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionAnchor {
    /// The reference the caller supplied.
    pub requested_ref: String,
    /// The immutable revision handle it resolved to.
    pub revision: String,
    /// The digest of all tracked content of the revision.
    pub content_digest: String,
}

/// A dependency file the reader could not use.
///
/// This is not the graph's skipped file: that one is a source file the walk
/// left out of the graph, with a structured reason; this one is a file of
/// the ecosystems the inventory reader covers that it could not read, with
/// the reader's own message. Two facts, one name each, and no confusion
/// between them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedDependencyFile {
    /// The repository-relative path.
    pub path: String,
    /// Why it was not read.
    pub reason: String,
}

/// What of the revision was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCoverage {
    /// The Cargo files the revision tracks.
    pub cargo_files_tracked: usize,
    /// The Cargo files that were read.
    pub cargo_files_read: usize,
    /// The ones that were not, of any ecosystem.
    pub skipped: Vec<SkippedDependencyFile>,
    /// Whether every tracked file of every ecosystem was read.
    pub complete: bool,
}

/// The dependents of a package in one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitDependents {
    /// The unit root.
    pub root: String,
    /// The dependents, or `None` when the unit does not resolve the package.
    pub report: Option<DependentsReport>,
}

/// How a unit differs between the base and the head revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitChange {
    /// The unit exists only at the head.
    Added,
    /// The unit exists only at the base.
    Removed,
    /// The unit exists on both sides with a different resolved graph.
    Changed,
    /// The unit exists on both sides with the same resolved graph.
    Unchanged,
}

/// The change of one unit's resolved layer between two revisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitDelta {
    /// The ecosystem of the unit.
    #[serde(default)]
    pub ecosystem: String,
    /// The unit root.
    pub root: String,
    /// How the unit differs.
    pub change: UnitChange,
    /// The lockfile digest at the base, when the unit had one.
    pub base_lock_digest: Option<String>,
    /// The lockfile digest at the head, when the unit has one.
    pub head_lock_digest: Option<String>,
    /// Whether the lockfile agreed with the manifests at the base.
    pub base_freshness: Option<LockFreshness>,
    /// Whether the lockfile agrees with the manifests at the head.
    pub head_freshness: Option<LockFreshness>,
    /// The packages added, removed and updated.
    pub delta: InventoryDelta,
}

/// The comparison with a base revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryComparison {
    /// The base revision.
    pub base: RevisionAnchor,
    /// What was read of the base.
    pub base_coverage: SourceCoverage,
    /// One entry per unit that exists on either side.
    pub units: Vec<UnitDelta>,
}

/// The answer to an [`InventoryQuery`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyInventoryAnswer {
    /// The revision the inventory describes.
    pub revision: RevisionAnchor,
    /// What of that revision was read.
    pub coverage: SourceCoverage,
    /// The ecosystems that were inventoried.
    pub ecosystems: Vec<String>,
    /// What the answer covers of every ecosystem it knows about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ecosystem_coverage: Vec<EcosystemCoverage>,
    /// One inventory per workspace unit, by root.
    pub units: Vec<WorkspaceInventory>,
    /// The dependents of the queried package, when one was asked for.
    pub dependents: Option<Vec<UnitDependents>>,
    /// The comparison with the base revision, when one was asked for.
    pub comparison: Option<InventoryComparison>,
    /// The comparison with an SBOM, when one was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distributed: Option<DistributionAnswer>,
}

/// A revision's units with what was read to build them.
struct Collected {
    anchor: RevisionAnchor,
    coverage: SourceCoverage,
    units: Vec<WorkspaceInventory>,
    /// The files of the revision each ecosystem tracks.
    tracked: BTreeMap<String, usize>,
}

/// The name of a tracked file.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The files the revision tracks, and how many of them each ecosystem owns.
fn tracked_by_ecosystem(paths: &[PathKey]) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for adapter in ecosystem::adapters() {
        let count = paths
            .iter()
            .filter(|path| adapter.owns_file(path.as_str()))
            .count();
        counts.insert(adapter.id().to_string(), count);
    }
    for gap in ecosystem::UNCOVERED_ECOSYSTEMS {
        let count = paths
            .iter()
            .filter(|path| file_name(path.as_str()) == gap.marker)
            .count();
        counts.insert(gap.id.to_string(), count);
    }
    counts
}

/// What was read of a revision: the files of the ecosystems that have an
/// adapter, what was read of them, and how many files each ecosystem
/// tracks.
struct Read {
    files: Vec<SourceFile>,
    coverage: SourceCoverage,
    tracked: BTreeMap<String, usize>,
}

fn read_ecosystem_files(
    reader: &dyn RevisionReader,
    revision: &SourceRevision,
    limits: &InventoryLimits,
) -> Result<Read, ScmError> {
    let inventory = reader.inventory(revision)?;
    let adapters = ecosystem::adapters();
    let every: Vec<PathKey> = inventory
        .entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    let tracked: Vec<PathKey> = every
        .iter()
        .filter(|path| {
            adapters
                .iter()
                .any(|adapter| adapter.owns_file(path.as_str()))
        })
        .cloned()
        .collect();
    // The files of an ecosystem without an adapter are counted too: the
    // answer says the ecosystem is there and is not covered.
    let tracked_counts = tracked_by_ecosystem(&every);
    let mut skipped = Vec::new();
    let (wanted, beyond) = tracked.split_at(tracked.len().min(limits.max_files));
    skipped.extend(beyond.iter().map(|path| SkippedDependencyFile {
        path: path.as_str().to_string(),
        reason: format!(
            "more than {} dependency files are tracked",
            limits.max_files
        ),
    }));
    let answers = reader.contents(revision, wanted, limits.max_file_bytes);
    let mut files = Vec::new();
    for (path, answer) in wanted.iter().zip(answers) {
        match answer {
            Ok(BlobRead::Bytes(bytes)) => files.push(SourceFile {
                path: path.as_str().to_string(),
                bytes,
            }),
            Ok(BlobRead::TooLarge { bytes }) => skipped.push(SkippedDependencyFile {
                path: path.as_str().to_string(),
                reason: format!(
                    "{bytes} bytes exceed the {} byte limit",
                    limits.max_file_bytes
                ),
            }),
            Err(error) => skipped.push(SkippedDependencyFile {
                path: path.as_str().to_string(),
                reason: error.to_string(),
            }),
        }
    }
    let cargo_files_read = files
        .iter()
        .filter(|file| {
            ecosystem::adapters()
                .iter()
                .find(|adapter| adapter.id() == "cargo")
                .is_some_and(|adapter| adapter.owns_file(&file.path))
        })
        .count();
    let coverage = SourceCoverage {
        cargo_files_tracked: tracked_counts.get("cargo").copied().unwrap_or(0),
        cargo_files_read,
        complete: skipped.is_empty(),
        skipped,
    };
    Ok(Read {
        files,
        coverage,
        tracked: tracked_counts,
    })
}

/// A lockfile that could not be read must not look like a missing one.
fn account_for_skipped(
    unit: &mut WorkspaceInventory,
    root: &str,
    adapter: &dyn EcosystemAdapter,
    skipped: &[SkippedDependencyFile],
) {
    let lock_path = if root.is_empty() {
        adapter.lock_file_name().to_string()
    } else {
        format!("{}/{}", root, adapter.lock_file_name())
    };
    let Some(skip) = skipped.iter().find(|skip| skip.path == lock_path) else {
        return;
    };
    unit.discrepancies.push(Discrepancy {
        kind: DiscrepancyKind::UnreadableFile,
        subject: lock_path,
        detail: skip.reason.clone(),
    });
    if unit.freshness == LockFreshness::NoLockfile {
        unit.freshness = LockFreshness::Partial;
    }
}

/// The root of a unit, as the answer writes it: the repository root is
/// `.`, and the paths of the tree are relative to it.
fn normalise_root(root: &str) -> &str {
    if root == "." { "" } else { root }
}

/// The observed layer of every unit of the answer.
///
/// The facts are read once per revision and assigned to the unit and the
/// member each source file belongs to: the deepest unit root wins, and
/// inside the unit the deepest member directory wins. The layer is then
/// crossed with the declared one by the domain, which owns what a
/// disagreement means.
fn fill_observed_layers(units: &mut [WorkspaceInventory], observed: &observed::ObservedRevision) {
    let roots: Vec<String> = units
        .iter()
        .map(|unit| normalise_root(&unit.root).to_string())
        .collect();
    for unit in units.iter_mut() {
        // The sources this inventory reads are the Rust ones, and the
        // ecosystem that declares Rust packages is Cargo: a unit of another
        // ecosystem has no source this collection read, and its layer says
        // so instead of claiming a coverage nobody measured.
        if unit.ecosystem != "cargo" {
            continue;
        }
        let facts = observed::facts_for_unit(unit, &roots, observed);
        apply_observed_layer(unit, &facts);
    }
}

fn collect(
    reader: &dyn RevisionReader,
    source: &SourceRef,
    reference: &str,
    limits: &InventoryLimits,
    with_observed: bool,
) -> Result<Collected, ScmError> {
    let revision = reader.resolve(source, reference)?;
    let read = read_ecosystem_files(reader, &revision, limits)?;
    let observed = if with_observed {
        observed::collect(reader, &revision, limits)?
    } else {
        observed::ObservedRevision::default()
    };
    let mut units: Vec<WorkspaceInventory> = Vec::new();
    for adapter in ecosystem::adapters() {
        let owned: Vec<SourceFile> = read
            .files
            .iter()
            .filter(|file| adapter.owns_file(&file.path))
            .cloned()
            .collect();
        for unit in adapter.plan_units(owned) {
            let mut inventory = adapter.inventory_unit(&unit);
            account_for_skipped(&mut inventory, &unit.root, adapter, &read.coverage.skipped);
            units.push(inventory);
        }
    }
    fill_observed_layers(&mut units, &observed);
    units.sort_by(|a, b| {
        (a.ecosystem.as_str(), a.root.as_str()).cmp(&(b.ecosystem.as_str(), b.root.as_str()))
    });
    Ok(Collected {
        anchor: RevisionAnchor {
            requested_ref: reference.to_string(),
            revision: revision.handle().as_str().to_string(),
            content_digest: revision.content().as_hex().to_string(),
        },
        coverage: read.coverage,
        units,
        tracked: read.tracked,
    })
}

/// Whether a unit rooted at `root` is in the scope of the repository path
/// `scope`: the unit contains the path or lies under it.
fn in_scope(root: &str, scope: &str) -> bool {
    let scope = scope.trim_start_matches("./").trim_end_matches('/');
    if scope.is_empty() || scope == "." || root == "." {
        return true;
    }
    scope == root
        || scope.starts_with(&format!("{root}/"))
        || root.starts_with(&format!("{scope}/"))
}

fn compare_units(base: &[WorkspaceInventory], head: &[WorkspaceInventory]) -> Vec<UnitDelta> {
    let before: BTreeMap<(&str, &str), &WorkspaceInventory> = base
        .iter()
        .map(|unit| ((unit.ecosystem.as_str(), unit.root.as_str()), unit))
        .collect();
    let after: BTreeMap<(&str, &str), &WorkspaceInventory> = head
        .iter()
        .map(|unit| ((unit.ecosystem.as_str(), unit.root.as_str()), unit))
        .collect();
    let roots: BTreeSet<(&str, &str)> = before.keys().chain(after.keys()).copied().collect();
    roots
        .into_iter()
        .map(|key| {
            let (old, new) = (before.get(&key), after.get(&key));
            let (ecosystem, root) = key;
            let (change, delta) = match (old, new) {
                (Some(old), Some(new)) => {
                    let delta = diff_inventories(old, new);
                    let change = if delta.unchanged {
                        UnitChange::Unchanged
                    } else {
                        UnitChange::Changed
                    };
                    (change, delta)
                }
                (None, Some(new)) => (UnitChange::Added, diff_packages(&[], &new.packages)),
                (Some(old), None) => (UnitChange::Removed, diff_packages(&old.packages, &[])),
                (None, None) => unreachable!("a root comes from one of the two sides"),
            };
            UnitDelta {
                ecosystem: ecosystem.to_string(),
                root: root.to_string(),
                change,
                base_lock_digest: old
                    .and_then(|unit| unit.lockfile.as_ref())
                    .map(|f| f.digest.clone()),
                head_lock_digest: new
                    .and_then(|unit| unit.lockfile.as_ref())
                    .map(|f| f.digest.clone()),
                base_freshness: old.map(|unit| unit.freshness),
                head_freshness: new.map(|unit| unit.freshness),
                delta,
            }
        })
        .collect()
}

/// The native resolution of the unit the operator named.
///
/// The resolution belongs to the unit it was run in: the packages of the
/// publication are matched with the packages of the inventory by name,
/// version and source. The layer is the one of the unit, with its own
/// coverage: it says when it was not collected and why, so the absence of
/// the facts is never read as their absence in the unit.
fn fill_native_layer(units: &mut [WorkspaceInventory], context: &NativeContext) {
    let root = normalise_root(&context.unit_root);
    let Some(unit) = units
        .iter_mut()
        .find(|unit| normalise_root(&unit.root) == root)
    else {
        return;
    };
    let request = NativeRequest {
        unit_root: root.to_string(),
        authorisation: context.authorisation.clone(),
    };
    let layer = match resolve_native(
        context.backend.as_ref(),
        &context.workspace,
        &request,
        chrono::Utc::now(),
    ) {
        Ok(bytes) => match parse_native(&bytes, &unit.packages) {
            Ok(layer) => layer,
            Err(error) => NativeLayer::not_collected(&error.to_string()),
        },
        Err(failure) => NativeLayer::not_collected(&failure.reason()),
    };
    unit.native = Some(layer);
}

/// Answers `query` over the revisions the reader serves.
pub fn answer(
    reader: &dyn RevisionReader,
    source: &SourceRef,
    query: &InventoryQuery,
    limits: &InventoryLimits,
    native: Option<&NativeContext>,
) -> Result<DependencyInventoryAnswer, ScmError> {
    let head = collect(reader, source, &query.revision, limits, true)?;
    let base = query
        .base
        .as_deref()
        .map(|reference| collect(reader, source, reference, limits, false))
        .transpose()?;
    let keep = |unit: &WorkspaceInventory| {
        query
            .path
            .as_deref()
            .is_none_or(|scope| in_scope(&unit.root, scope))
    };
    let comparison = base.map(|base| {
        let base_units: Vec<_> = base.units.iter().filter(|u| keep(u)).cloned().collect();
        let head_units: Vec<_> = head.units.iter().filter(|u| keep(u)).cloned().collect();
        InventoryComparison {
            base: base.anchor,
            base_coverage: base.coverage,
            units: compare_units(&base_units, &head_units),
        }
    });
    let mut units: Vec<WorkspaceInventory> = head.units.into_iter().filter(|u| keep(u)).collect();
    if let Some(context) = native {
        fill_native_layer(&mut units, context);
    }
    let distributed = query
        .distribution
        .as_ref()
        .map(|asked| distribute(&mut units, asked, &limits.sbom));
    let dependents = query.dependents.as_deref().map(|package| {
        units
            .iter()
            .map(|unit| UnitDependents {
                root: unit.root.clone(),
                report: dependents_of(unit, package),
            })
            .collect()
    });
    let adapters = ecosystem::adapters();
    let ecosystems: Vec<String> = units
        .iter()
        .map(|unit| unit.ecosystem.clone())
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect();
    let ecosystem_coverage = ecosystem::coverage(&adapters, &units, &head.tracked);
    Ok(DependencyInventoryAnswer {
        revision: head.anchor,
        coverage: head.coverage,
        ecosystems,
        ecosystem_coverage,
        units,
        dependents,
        comparison,
        distributed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::scm::{
        ContentDigest, InventoryEntry, ProviderCapabilities, RevisionHandle, SourceInventory,
    };
    use std::collections::HashMap;

    /// Revisions held in memory: reference -> (path -> bytes).
    struct Memory(HashMap<String, BTreeMap<String, Vec<u8>>>);

    impl Memory {
        fn revision(&self, source: &SourceRef, reference: &str) -> Option<SourceRevision> {
            let files = self.0.get(reference)?;
            let handle = RevisionHandle::new(&format!("rev-{reference}")).expect("handle");
            let entries = self.entries(&handle, files);
            Some(SourceRevision::new(
                source.clone(),
                handle,
                entries.content_digest(),
            ))
        }

        fn entries(
            &self,
            handle: &RevisionHandle,
            files: &BTreeMap<String, Vec<u8>>,
        ) -> SourceInventory {
            let entries = files
                .iter()
                .map(|(path, bytes)| InventoryEntry {
                    path: PathKey::new(path).expect("path"),
                    content: ContentDigest::from_bytes(bytes),
                })
                .collect();
            SourceInventory::new(handle, entries).expect("inventory")
        }
    }

    impl RevisionReader for Memory {
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::NONE
        }
        fn resolve(&self, source: &SourceRef, reference: &str) -> Result<SourceRevision, ScmError> {
            self.revision(source, reference)
                .ok_or_else(|| ScmError::ReferenceNotFound {
                    provider: "memory".into(),
                    reference: reference.into(),
                })
        }
        fn inventory(&self, revision: &SourceRevision) -> Result<SourceInventory, ScmError> {
            let reference = revision.handle().as_str().trim_start_matches("rev-");
            Ok(self.entries(revision.handle(), &self.0[reference]))
        }
        fn content(&self, revision: &SourceRevision, path: &PathKey) -> Result<Vec<u8>, ScmError> {
            let reference = revision.handle().as_str().trim_start_matches("rev-");
            self.0[reference]
                .get(path.as_str())
                .cloned()
                .ok_or_else(|| ScmError::ContentUnavailable {
                    path: path.as_str().into(),
                })
        }
    }

    const MANIFEST: &str =
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n";

    fn lock(version: &str) -> String {
        format!(
            "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"serde\"]\n\n[[package]]\nname = \"serde\"\nversion = \"{version}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{}\"\n",
            "a".repeat(64)
        )
    }

    fn files(version: &str) -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            ("Cargo.toml".to_string(), MANIFEST.as_bytes().to_vec()),
            ("Cargo.lock".to_string(), lock(version).into_bytes()),
            ("README.md".to_string(), b"not a cargo file".to_vec()),
        ])
    }

    fn source() -> SourceRef {
        SourceRef::new("memory", "repo").expect("source")
    }

    fn query(revision: &str) -> InventoryQuery {
        InventoryQuery {
            revision: revision.into(),
            base: None,
            dependents: None,
            path: None,
            distribution: None,
        }
    }

    #[test]
    fn the_inventory_is_anchored_to_the_revision_and_to_the_lock_digest() {
        let reader = Memory(HashMap::from([("head".to_string(), files("1.0.1"))]));

        let answer = answer(
            &reader,
            &source(),
            &query("head"),
            &InventoryLimits::default(),
            None,
        )
        .expect("answer");

        assert_eq!(answer.revision.revision, "rev-head");
        assert_eq!(answer.coverage.cargo_files_tracked, 2);
        assert!(answer.coverage.complete);
        let lock_digest = &answer.units[0].lockfile.as_ref().expect("lock").digest;
        assert_eq!(
            *lock_digest,
            ContentDigest::from_bytes(lock("1.0.1").as_bytes()).as_hex()
        );
    }

    #[test]
    fn an_oversized_lockfile_is_reported_and_never_read_as_a_missing_one() {
        let reader = Memory(HashMap::from([("head".to_string(), files("1.0.1"))]));
        let limits = InventoryLimits {
            max_file_bytes: 100,
            max_files: 10,
            ..InventoryLimits::default()
        };

        let answer = answer(&reader, &source(), &query("head"), &limits, None).expect("answer");

        assert!(!answer.coverage.complete);
        assert_eq!(answer.coverage.skipped[0].path, "Cargo.lock");
        assert_ne!(answer.units[0].freshness, LockFreshness::NoLockfile);
        assert!(
            answer.units[0]
                .discrepancies
                .iter()
                .any(|d| d.kind == DiscrepancyKind::UnreadableFile)
        );
    }

    #[test]
    fn a_base_revision_adds_the_delta_of_the_resolved_layer() {
        let reader = Memory(HashMap::from([
            ("base".to_string(), files("1.0.1")),
            ("head".to_string(), files("1.0.2")),
        ]));
        let ask = InventoryQuery {
            base: Some("base".into()),
            ..query("head")
        };

        let answer =
            answer(&reader, &source(), &ask, &InventoryLimits::default(), None).expect("answer");

        let comparison = answer.comparison.expect("comparison");
        assert_eq!(comparison.base.revision, "rev-base");
        assert_eq!(comparison.units[0].change, UnitChange::Changed);
        assert_ne!(
            comparison.units[0].base_lock_digest,
            comparison.units[0].head_lock_digest
        );
        assert_eq!(comparison.units[0].delta.updated[0].name, "serde");
    }

    #[test]
    fn a_unit_that_appears_at_the_head_is_added_with_all_its_packages() {
        let reader = Memory(HashMap::from([
            ("base".to_string(), BTreeMap::new()),
            ("head".to_string(), files("1.0.1")),
        ]));
        let ask = InventoryQuery {
            base: Some("base".into()),
            ..query("head")
        };

        let answer =
            answer(&reader, &source(), &ask, &InventoryLimits::default(), None).expect("answer");

        let unit = &answer.comparison.expect("comparison").units[0];
        assert_eq!(unit.change, UnitChange::Added);
        assert_eq!(unit.delta.added.len(), 2);
    }

    #[test]
    fn dependents_are_asked_per_unit_and_an_unknown_package_is_not_an_empty_list() {
        let reader = Memory(HashMap::from([("head".to_string(), files("1.0.1"))]));
        let ask = InventoryQuery {
            dependents: Some("serde".into()),
            ..query("head")
        };
        let known =
            answer(&reader, &source(), &ask, &InventoryLimits::default(), None).expect("answer");
        let unknown = answer(
            &reader,
            &source(),
            &InventoryQuery {
                dependents: Some("missing".into()),
                ..query("head")
            },
            &InventoryLimits::default(),
            None,
        )
        .expect("answer");

        let report = known.dependents.expect("asked")[0]
            .report
            .clone()
            .expect("known");
        assert_eq!(report.affected_members, vec!["app@0.1.0"]);
        assert!(unknown.dependents.expect("asked")[0].report.is_none());
    }

    #[test]
    fn a_path_scope_keeps_the_units_that_contain_or_lie_under_it() {
        assert!(in_scope(".", "any/where"));
        assert!(in_scope("tools/a", "tools/a/src"));
        assert!(in_scope("tools/a", "tools"));
        assert!(!in_scope("tools/a", "tools/b"));
    }

    #[test]
    fn an_unknown_reference_is_an_error_not_an_empty_inventory() {
        let reader = Memory(HashMap::new());

        let result = answer(
            &reader,
            &source(),
            &query("nope"),
            &InventoryLimits::default(),
            None,
        );

        assert!(matches!(result, Err(ScmError::ReferenceNotFound { .. })));
    }

    const NPM_MANIFEST: &str =
        r#"{"name":"npm-workspace","version":"1.0.0","dependencies":{"is-number":"^7.0.0"}}"#;

    const NPM_LOCK: &str = r#"{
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

    fn npm_files() -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            ("package.json".to_string(), NPM_MANIFEST.as_bytes().to_vec()),
            (
                "package-lock.json".to_string(),
                NPM_LOCK.as_bytes().to_vec(),
            ),
        ])
    }

    fn coverage_of<'a>(
        answer: &'a DependencyInventoryAnswer,
        ecosystem: &str,
    ) -> &'a crate::domain::dependency_inventory::EcosystemCoverage {
        answer
            .ecosystem_coverage
            .iter()
            .find(|row| row.ecosystem == ecosystem)
            .unwrap_or_else(|| panic!("{ecosystem} is in the coverage"))
    }

    #[test]
    fn an_ecosystem_without_a_validated_adapter_is_declared_as_not_covered() {
        let reader = Memory(HashMap::from([("head".to_string(), files("1.0.1"))]));

        let answer = answer(
            &reader,
            &source(),
            &query("head"),
            &InventoryLimits::default(),
            None,
        )
        .expect("answer");

        assert_eq!(
            coverage_of(&answer, "cargo").status,
            crate::domain::dependency_inventory::CoverageStatus::Collected
        );
        let pnpm = coverage_of(&answer, "pnpm");
        assert_eq!(
            pnpm.status,
            crate::domain::dependency_inventory::CoverageStatus::NotCollected
        );
        assert!(pnpm.note.contains("not covered"), "{}", pnpm.note);
        assert_eq!(pnpm.units, 0);
    }

    #[test]
    fn the_lockfile_of_an_ecosystem_without_an_adapter_never_claims_coverage() {
        let mut tracked = files("1.0.1");
        tracked.insert(
            "pnpm-lock.yaml".to_string(),
            b"lockfileVersion: '9.0'".to_vec(),
        );
        let reader = Memory(HashMap::from([("head".to_string(), tracked)]));

        let answer = answer(
            &reader,
            &source(),
            &query("head"),
            &InventoryLimits::default(),
            None,
        )
        .expect("answer");

        let pnpm = coverage_of(&answer, "pnpm");
        assert_eq!(
            pnpm.status,
            crate::domain::dependency_inventory::CoverageStatus::NotCollected
        );
        assert_eq!(pnpm.tracked_files, 1, "the lockfile is there");
        assert!(
            !answer.ecosystems.contains(&"pnpm".to_string()),
            "{:?}",
            answer.ecosystems
        );
    }

    #[test]
    fn an_npm_workspace_enters_the_answer_as_its_own_ecosystem() {
        let reader = Memory(HashMap::from([("head".to_string(), npm_files())]));

        let answer = answer(
            &reader,
            &source(),
            &query("head"),
            &InventoryLimits::default(),
            None,
        )
        .expect("answer");

        assert_eq!(answer.ecosystems, vec!["npm".to_string()]);
        assert_eq!(answer.units.len(), 1);
        let unit = &answer.units[0];
        assert_eq!(unit.ecosystem, "npm");
        assert_eq!(
            unit.packages
                .iter()
                .find(|package| package.name == "is-number")
                .and_then(|package| package.purl.as_deref()),
            Some("pkg:npm/is-number@7.0.0")
        );
        assert_eq!(
            coverage_of(&answer, "npm").status,
            crate::domain::dependency_inventory::CoverageStatus::Collected
        );
    }

    #[test]
    fn a_repository_with_two_ecosystems_answers_with_a_unit_of_each() {
        let mut tracked = files("1.0.1");
        tracked.extend(npm_files());
        let reader = Memory(HashMap::from([("head".to_string(), tracked)]));

        let answer = answer(
            &reader,
            &source(),
            &query("head"),
            &InventoryLimits::default(),
            None,
        )
        .expect("answer");

        assert_eq!(
            answer.ecosystems,
            vec!["cargo".to_string(), "npm".to_string()]
        );
        assert_eq!(answer.units.len(), 2);
        assert_eq!(answer.units[0].ecosystem, "cargo");
        assert_eq!(answer.units[1].ecosystem, "npm");
    }
}
