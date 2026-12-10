//! The ecosystem seam: how the files of one ecosystem become an inventory.
//!
//! An ecosystem enters this module as an adapter. The adapter says which
//! tracked files are its own, how those files group into units, and how one
//! unit becomes a [`WorkspaceInventory`]. It is domain code: it takes bytes
//! and returns values, it runs no package manager, no build script and no
//! network call.
//!
//! Two facts live here and nowhere else:
//!
//! * which ecosystems have an adapter, and
//! * which ecosystems have none, so the answer can state that they are not
//!   covered instead of leaving the reader to infer it from a lockfile that
//!   happens to be in the tree.
//!
//! An adapter is not a second use case. The inventory of every ecosystem
//! reaches the consumer through the one sanctioned path,
//! [`crate::domain::application::dependency_inventory::answer`], so the terminal and
//! the wire answer the same thing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::model::{CoverageStatus, WorkspaceInventory};
use super::units::{SourceFile, UnitInput};

/// What an ecosystem's adapter must know to read that ecosystem offline.
pub trait EcosystemAdapter {
    /// The identity of the ecosystem, as the answer names it.
    fn id(&self) -> &'static str;

    /// Whether a tracked file belongs to this ecosystem.
    ///
    /// The files of an ecosystem are chosen by name. No adapter walks a
    /// directory: the reader owns the file set of a revision.
    fn owns_file(&self, path: &str) -> bool;

    /// The name of the lockfile of this ecosystem.
    fn lock_file_name(&self) -> &'static str;

    /// Groups the ecosystem's files into units.
    fn plan_units(&self, files: Vec<SourceFile>) -> Vec<UnitInput>;

    /// Builds the inventory of one unit.
    fn inventory_unit(&self, unit: &UnitInput) -> WorkspaceInventory;
}

/// The adapter of the Cargo ecosystem.
pub struct CargoAdapter;

/// The adapter of the npm ecosystem.
pub struct NpmAdapter;

/// The Cargo adapter.
pub static CARGO_ADAPTER: CargoAdapter = CargoAdapter;

/// The npm adapter.
pub static NPM_ADAPTER: NpmAdapter = NpmAdapter;

/// The adapters this inventory reads, in the order it reads them.
pub fn adapters() -> Vec<&'static dyn EcosystemAdapter> {
    vec![
        &CARGO_ADAPTER as &dyn EcosystemAdapter,
        &NPM_ADAPTER as &dyn EcosystemAdapter,
    ]
}

impl EcosystemAdapter for CargoAdapter {
    fn id(&self) -> &'static str {
        "cargo"
    }

    fn owns_file(&self, path: &str) -> bool {
        matches!(path.rsplit('/').next(), Some("Cargo.toml" | "Cargo.lock"))
    }

    fn lock_file_name(&self) -> &'static str {
        "Cargo.lock"
    }

    fn plan_units(&self, files: Vec<SourceFile>) -> Vec<UnitInput> {
        super::units::plan_units(files)
    }

    fn inventory_unit(&self, unit: &UnitInput) -> WorkspaceInventory {
        super::reconcile::inventory_unit(unit)
    }
}

impl EcosystemAdapter for NpmAdapter {
    fn id(&self) -> &'static str {
        "npm"
    }

    fn owns_file(&self, path: &str) -> bool {
        matches!(
            path.rsplit('/').next(),
            Some("package.json" | "package-lock.json")
        )
    }

    fn lock_file_name(&self) -> &'static str {
        "package-lock.json"
    }

    fn plan_units(&self, files: Vec<SourceFile>) -> Vec<UnitInput> {
        super::npm::plan_units(files)
    }

    fn inventory_unit(&self, unit: &UnitInput) -> WorkspaceInventory {
        super::npm::inventory_unit(unit)
    }
}

/// An ecosystem this inventory knows about and does not cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UncoveredEcosystem {
    /// The identity of the ecosystem.
    pub id: &'static str,
    /// The file that gives the ecosystem away in a revision.
    pub marker: &'static str,
    /// Why the ecosystem is not covered.
    pub reason: &'static str,
}

/// The ecosystems this inventory knows about and does not cover.
///
/// Each one has no adapter whose native resolution was validated against a
/// golden generated outside the test suite. They are listed so that the
/// answer states the gap: their presence is never read as coverage, and
/// coverage is never inferred from the lockfile of an ecosystem nobody reads.
pub static UNCOVERED_ECOSYSTEMS: &[UncoveredEcosystem] = &[
    UncoveredEcosystem {
        id: "pnpm",
        marker: "pnpm-lock.yaml",
        reason: "not covered: no adapter with validated native resolution reads the pnpm lockfile",
    },
    UncoveredEcosystem {
        id: "yarn",
        marker: "yarn.lock",
        reason: "not covered: no adapter with validated native resolution reads the yarn lockfile",
    },
    UncoveredEcosystem {
        id: "maven",
        marker: "pom.xml",
        reason: "not covered: no adapter with validated native resolution reads the maven resolution",
    },
    UncoveredEcosystem {
        id: "gradle",
        marker: "build.gradle",
        reason: "not covered: no adapter with validated native resolution reads the gradle resolution",
    },
    UncoveredEcosystem {
        id: "go",
        marker: "go.mod",
        reason: "not covered: no adapter with validated native resolution reads the go resolution",
    },
    UncoveredEcosystem {
        id: "pip",
        marker: "requirements.txt",
        reason: "not covered: no adapter with validated native resolution reads the pip resolution",
    },
    UncoveredEcosystem {
        id: "nuget",
        marker: "packages.lock.json",
        reason: "not covered: no adapter with validated native resolution reads the nuget resolution",
    },
];

/// What the answer covers of one ecosystem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcosystemCoverage {
    /// The ecosystem.
    pub ecosystem: String,
    /// How completely it was covered.
    pub status: CoverageStatus,
    /// Why, in one sentence.
    pub note: String,
    /// The units the ecosystem produced.
    pub units: usize,
    /// The files of the ecosystem the revision tracks.
    pub tracked_files: usize,
}

/// What the answer covers of every ecosystem it knows about.
///
/// An ecosystem with an adapter is covered when its adapter read it; an
/// ecosystem without one is not covered, and says why. Coverage is a fact
/// about the adapters of this crate, never an inference from a lockfile
/// found in the tree.
pub fn coverage(
    adapters: &[&'static dyn EcosystemAdapter],
    units: &[WorkspaceInventory],
    tracked: &BTreeMap<String, usize>,
) -> Vec<EcosystemCoverage> {
    let mut rows: Vec<EcosystemCoverage> = adapters
        .iter()
        .map(|adapter| {
            let id = adapter.id();
            let units = units.iter().filter(|unit| unit.ecosystem == id).count();
            let files = tracked.get(id).copied().unwrap_or(0);
            let note = if files == 0 {
                format!(
                    "covered by the {id} adapter, whose native resolution was validated against a golden generated outside the test suite; the revision tracks no file of this ecosystem"
                )
            } else {
                format!(
                    "covered by the {id} adapter, whose native resolution was validated against a golden generated outside the test suite"
                )
            };
            EcosystemCoverage {
                ecosystem: id.to_string(),
                status: CoverageStatus::Collected,
                note,
                units,
                tracked_files: files,
            }
        })
        .collect();
    rows.extend(UNCOVERED_ECOSYSTEMS.iter().map(|gap| EcosystemCoverage {
        ecosystem: gap.id.to_string(),
        status: CoverageStatus::NotCollected,
        note: gap.reason.to_string(),
        units: 0,
        tracked_files: tracked.get(gap.id).copied().unwrap_or(0),
    }));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_adapter_owns_only_its_own_files() {
        for adapter in adapters() {
            for path in [
                "Cargo.toml",
                "Cargo.lock",
                "package.json",
                "package-lock.json",
            ] {
                let owned = adapter.owns_file(path);
                assert_eq!(
                    owned,
                    adapter.id() == "cargo" && matches!(path, "Cargo.toml" | "Cargo.lock")
                        || adapter.id() == "npm"
                            && matches!(path, "package.json" | "package-lock.json"),
                    "{} owns {path}",
                    adapter.id()
                );
            }
        }
    }

    #[test]
    fn an_ecosystem_without_an_adapter_is_not_covered() {
        let covered: Vec<&str> = adapters().iter().map(|adapter| adapter.id()).collect();
        for gap in UNCOVERED_ECOSYSTEMS {
            assert!(
                !covered.contains(&gap.id),
                "{} has an adapter and is not a gap",
                gap.id
            );
            assert!(!gap.reason.is_empty());
        }
    }

    #[test]
    fn coverage_states_the_gaps_instead_of_inferring_them() {
        let rows = coverage(&adapters(), &[], &BTreeMap::new());

        let cargo = rows
            .iter()
            .find(|row| row.ecosystem == "cargo")
            .expect("cargo");
        assert_eq!(cargo.status, CoverageStatus::Collected);
        assert_eq!(cargo.units, 0);
        for gap in UNCOVERED_ECOSYSTEMS {
            let row = rows
                .iter()
                .find(|row| row.ecosystem == gap.id)
                .expect("the gap is stated");
            assert_eq!(row.status, CoverageStatus::NotCollected);
            assert_eq!(row.note, gap.reason);
        }
    }
}
