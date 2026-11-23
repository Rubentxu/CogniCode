//! The observed layer of the dependency inventory: the imports of the
//! sources of a revision, crossed with what the manifests declare.
//!
//! The workspace of the fixture has three members and three ways of
//! disagreeing with itself:
//!
//! * `app` declares `serde` and imports it: the two layers agree;
//! * `util` declares `memchr` and imports `itoa`, which it does not
//!   declare: one disagreement of each kind, and both of them about the
//!   member;
//! * `lonely` declares `regex` and has no source at all: nothing was read
//!   of it, so nothing is said about it.
//!
//! And one limit, measured rather than asserted: the `use` a macro
//! generates is not a `use` declaration of the source, so the reader does
//! not see it and `memchr` looks unobserved.

use cognicode_core::application::dependency_inventory::{
    DependencyInventoryAnswer, InventoryLimits, InventoryQuery, answer,
};
use cognicode_core::domain::dependency_inventory::{
    CoverageStatus, DependencyLayer, DiscrepancyKind, LockFreshness, SourceFile, UnitInput,
    WorkspaceInventory, inventory_unit,
};
use cognicode_core::domain::scm::{
    ContentDigest, InventoryEntry, PathKey, ProviderCapabilities, RevisionHandle, RevisionReader,
    ScmError, SourceInventory, SourceRef, SourceRevision,
};
use std::collections::{BTreeMap, HashMap};

const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const SUM: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const ROOT_MANIFEST: &str =
    "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"lonely\", \"util\"]\n";

const APP_MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nserde = \"1\"\n";

const LONELY_MANIFEST: &str = "[package]\nname = \"lonely\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nregex = \"1\"\n";

const UTIL_MANIFEST: &str = "[package]\nname = \"util\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nmemchr = \"2\"\n";

/// The lockfile of the fixture: every declaration of a member resolves.
fn lock() -> String {
    format!(
        "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"serde\"]\n\n[[package]]\nname = \"lonely\"\nversion = \"0.1.0\"\ndependencies = [\"regex\"]\n\n[[package]]\nname = \"memchr\"\nversion = \"2.5.0\"\nsource = \"{REGISTRY}\"\nchecksum = \"{SUM}\"\n\n[[package]]\nname = \"regex\"\nversion = \"1.10.0\"\nsource = \"{REGISTRY}\"\nchecksum = \"{SUM}\"\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.0\"\nsource = \"{REGISTRY}\"\nchecksum = \"{SUM}\"\n\n[[package]]\nname = \"util\"\nversion = \"0.1.0\"\ndependencies = [\"memchr\"]\n"
    )
}

/// The source of `app`: it imports what it declares.
const APP_SOURCE: &str = "use serde::Serialize;\n\npub fn app() {}\n";

/// The source of `util`: it imports a crate it does not declare, and the
/// `use` a macro generates is not a declaration of the source.
const UTIL_SOURCE: &str = "use itoa::Buffer;\n\nmacro_rules! imports {\n    () => {\n        use memchr::Memchr;\n    };\n}\n\nimports!();\n\npub fn util() {}\n";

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

/// The files of the fixture revision.
fn files() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("Cargo.toml".to_string(), ROOT_MANIFEST.as_bytes().to_vec()),
        ("Cargo.lock".to_string(), lock().into_bytes()),
        (
            "app/Cargo.toml".to_string(),
            APP_MANIFEST.as_bytes().to_vec(),
        ),
        ("app/src/lib.rs".to_string(), APP_SOURCE.as_bytes().to_vec()),
        (
            "lonely/Cargo.toml".to_string(),
            LONELY_MANIFEST.as_bytes().to_vec(),
        ),
        (
            "util/Cargo.toml".to_string(),
            UTIL_MANIFEST.as_bytes().to_vec(),
        ),
        (
            "util/src/lib.rs".to_string(),
            UTIL_SOURCE.as_bytes().to_vec(),
        ),
    ])
}

fn source() -> SourceRef {
    SourceRef::new("memory", "repo").expect("source")
}

fn query() -> InventoryQuery {
    InventoryQuery {
        revision: "head".into(),
        base: None,
        dependents: None,
        path: None,
        distribution: None,
    }
}

fn answered() -> DependencyInventoryAnswer {
    let reader = Memory(HashMap::from([("head".to_string(), files())]));
    answer(
        &reader,
        &source(),
        &query(),
        &InventoryLimits::default(),
        None,
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("answer")
}

fn unit_of(answer: &DependencyInventoryAnswer) -> &WorkspaceInventory {
    &answer.units[0]
}

fn layer_of(unit: &WorkspaceInventory, layer: DependencyLayer) -> &CoverageStatus {
    &unit
        .layers
        .iter()
        .find(|row| row.layer == layer)
        .expect("the layer is published")
        .status
}

fn note_of(unit: &WorkspaceInventory, layer: DependencyLayer) -> String {
    unit.layers
        .iter()
        .find(|row| row.layer == layer)
        .expect("the layer is published")
        .note
        .clone()
}

#[test]
fn the_observed_layer_is_collected_from_the_sources_of_the_revision() {
    let answer = answered();
    let unit = unit_of(&answer);

    assert_eq!(
        *layer_of(unit, DependencyLayer::Observed),
        CoverageStatus::Collected,
        "{:?}",
        unit.layers
    );
    let note = note_of(unit, DependencyLayer::Observed);
    assert!(note.contains("macro"), "{note}");
    assert!(note.contains("include!"), "{note}");
    assert!(note.contains("not a package"), "{note}");
    assert_eq!(
        unit.observed
            .iter()
            .map(|member| (member.member.clone(), member.packages.clone()))
            .collect::<Vec<_>>(),
        vec![
            ("app".to_string(), vec!["serde".to_string()]),
            ("util".to_string(), vec!["itoa".to_string()]),
        ]
    );
}

#[test]
fn a_declaration_the_source_does_not_import_and_an_import_no_declaration_names_are_disagreements_of_the_member()
 {
    let answer = answered();
    let unit = unit_of(&answer);

    let disagreements: Vec<_> = unit
        .discrepancies
        .iter()
        .filter(|found| {
            matches!(
                found.kind,
                DiscrepancyKind::DeclaredNotObserved | DiscrepancyKind::ObservedNotDeclared
            )
        })
        .map(|found| (found.kind, found.subject.clone(), found.detail.clone()))
        .collect();

    assert_eq!(
        disagreements
            .iter()
            .filter(|(kind, subject, _)| {
                *kind == DiscrepancyKind::DeclaredNotObserved && subject == "util"
            })
            .count(),
        1,
        "{disagreements:?}"
    );
    assert_eq!(
        disagreements
            .iter()
            .filter(|(kind, subject, _)| {
                *kind == DiscrepancyKind::ObservedNotDeclared && subject == "util"
            })
            .count(),
        1,
        "{disagreements:?}"
    );
    let unobserved = disagreements
        .iter()
        .find(|(kind, _, _)| *kind == DiscrepancyKind::DeclaredNotObserved)
        .expect("the declaration nothing imports");
    assert!(unobserved.2.contains("memchr"), "{unobserved:?}");
    let undeclared = disagreements
        .iter()
        .find(|(kind, _, _)| *kind == DiscrepancyKind::ObservedNotDeclared)
        .expect("the import nothing declares");
    assert!(undeclared.2.contains("itoa"), "{undeclared:?}");

    // A disagreement of the observed layer says nothing about the lockfile.
    assert_eq!(unit.freshness, LockFreshness::Consistent);
}

#[test]
fn an_import_a_macro_generates_is_not_seen_and_a_member_without_sources_is_not_judged() {
    let answer = answered();
    let unit = unit_of(&answer);

    // The `use` the macro generates is not a declaration of the source, so
    // `memchr` is observed nowhere: the limit is visible in the answer.
    assert!(
        unit.observed
            .iter()
            .all(|member| !member.packages.contains(&"memchr".to_string())),
        "{:?}",
        unit.observed
    );
    // `lonely` has no source at all: nothing was read of it, so nothing is
    // said about what it declares.
    assert!(
        !unit.discrepancies.iter().any(|found| {
            found.kind == DiscrepancyKind::DeclaredNotObserved && found.subject == "lonely"
        }),
        "{:?}",
        unit.discrepancies
    );
    assert!(
        !unit.observed.iter().any(|member| member.member == "lonely"),
        "{:?}",
        unit.observed
    );
}

#[test]
fn the_observed_layer_does_not_touch_the_resolved_layer() {
    let answer = answered();
    let unit = unit_of(&answer);
    let file = |path: &str| SourceFile {
        path: path.to_string(),
        bytes: files().get(path).cloned().expect("the file"),
    };
    let without_observed = inventory_unit(&UnitInput {
        root: String::new(),
        lock: Some(file("Cargo.lock")),
        manifests: vec![
            file("Cargo.toml"),
            file("app/Cargo.toml"),
            file("lonely/Cargo.toml"),
            file("util/Cargo.toml"),
        ],
    });

    assert_eq!(unit.resolved_digest, without_observed.resolved_digest);
    assert_eq!(unit.packages, without_observed.packages);
    assert_eq!(unit.freshness, without_observed.freshness);
}
