//! The distributed layer of an inventory, read from a built artifact.
//!
//! An SBOM says what an artifact contains. These functions say what the
//! artifact itself shows, and then check the SBOM against it. The two
//! are not the same claim: the SBOM is a document its producer wrote,
//! and the artifact is the bytes that were built.
//!
//! What the artifact can prove here is narrow, and it is stated rather
//! than implied. A crate the symbol table names is a crate that is in
//! the artifact. A crate the symbol table does not name is *not* proved
//! absent: inlining, a procedural macro and a stripped binary all leave
//! no symbols behind, so the absence of a name is not a measurement.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use super::elf::{ArtifactCrate, ElfArtifact};
use crate::domain::dependency_inventory::model::{
    CoverageStatus, DependencyLayer, LayerStatus, WorkspaceInventory,
};
use crate::domain::dependency_inventory::sbom::ParsedSbom;
use crate::domain::dependency_inventory::sbom::compare::cargo_crate_of;

/// The crate name a package or a component name spells in a symbol.
///
/// Cargo writes the library target of a package with the hyphens of the
/// package name turned into underscores: the package `aho-corasick` is
/// the crate `aho_corasick`. A package whose library target has a name
/// of its own is not spelled by its package name, and the reader does
/// not guess it.
pub fn crate_name_of(name: &str) -> String {
    name.replace('-', "_")
}

/// What the artifact says about one package of the inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactPresence {
    /// The artifact's symbols name this crate.
    Corroborated,
    /// The artifact's symbols do not name it. This is not proof that
    /// the package is absent: a crate whose symbols were inlined, or
    /// that only contributed a procedural macro, leaves none behind.
    Uncorroborated,
    /// The artifact carries no symbol table: nothing could be said.
    Unknown,
}

/// What one package of the inventory looks like in the artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactPackage {
    /// The package id of the inventory.
    pub package: String,
    /// The package name.
    pub name: String,
    /// What the artifact says about it.
    pub presence: ArtifactPresence,
}

/// What was read of the artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactCoverage {
    /// The bytes read.
    pub bytes: usize,
    /// The symbols read.
    pub symbols_read: usize,
    /// Whether the symbol table was cut at the limit, so that the
    /// crates it would have named are unknown.
    pub symbols_truncated: bool,
    /// The crates the symbols named.
    pub crates_named: usize,
    /// The resolved packages the artifact corroborates.
    pub packages_corroborated: usize,
    /// The resolved packages the artifact does not corroborate.
    pub packages_uncorroborated: usize,
    /// The resolved packages nothing could be said about.
    pub packages_unknown: usize,
}

/// The distributed layer of one unit, read from a built artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactLayer {
    /// The state of the layer.
    pub status: LayerStatus,
    /// The crates the artifact names.
    pub crates: Vec<ArtifactCrate>,
    /// One entry per resolved package.
    pub packages: Vec<ArtifactPackage>,
    /// What was read.
    pub coverage: ArtifactCoverage,
}

/// The crates the artifact names.
fn named_crates(artifact: &ElfArtifact) -> BTreeSet<String> {
    artifact
        .crates
        .iter()
        .map(|entry| entry.crate_name.clone())
        .collect()
}

/// Reads the distributed layer of one unit from a built artifact.
///
/// The layer is `partial` whenever the artifact could be read: the
/// symbol table names crates, and it does not name versions, and a
/// crate it does not name is not proved absent. An artifact without a
/// symbol table leaves the layer `not collected`, because nothing was
/// read about the crates it ships.
pub fn distributed_layer(unit: &WorkspaceInventory, artifact: &ElfArtifact) -> ArtifactLayer {
    let named = named_crates(artifact);
    let mut packages = Vec::with_capacity(unit.packages.len());
    let (mut corroborated, mut uncorroborated, mut unknown) = (0, 0, 0);
    for package in &unit.packages {
        let presence = if !artifact.symbol_table {
            ArtifactPresence::Unknown
        } else if named.contains(&crate_name_of(&package.name)) {
            ArtifactPresence::Corroborated
        } else {
            ArtifactPresence::Uncorroborated
        };
        match presence {
            ArtifactPresence::Corroborated => corroborated += 1,
            ArtifactPresence::Uncorroborated => uncorroborated += 1,
            ArtifactPresence::Unknown => unknown += 1,
        }
        packages.push(ArtifactPackage {
            package: package.id.clone(),
            name: package.name.clone(),
            presence,
        });
    }
    let status = if artifact.symbol_table {
        let truncated = if artifact.symbols_truncated {
            format!(
                "; the symbol table was cut at {} symbol(s), so the crates it would have named are unknown",
                artifact.symbols_read
            )
        } else {
            String::new()
        };
        LayerStatus {
            layer: DependencyLayer::Distributed,
            status: CoverageStatus::Partial,
            note: format!(
                "read from the artifact's symbol table: {} crate(s) named, {corroborated} of {} resolved package(s) corroborated; names only, no versions, and a crate whose symbols were inlined leaves none behind{truncated}",
                artifact.crates.len(),
                unit.packages.len()
            ),
        }
    } else {
        LayerStatus {
            layer: DependencyLayer::Distributed,
            status: CoverageStatus::NotCollected,
            note: "the artifact carries no symbol table: nothing about the crates it ships could be read".to_string(),
        }
    };
    ArtifactLayer {
        status,
        crates: artifact.crates.clone(),
        packages,
        coverage: ArtifactCoverage {
            bytes: artifact.bytes,
            symbols_read: artifact.symbols_read,
            symbols_truncated: artifact.symbols_truncated,
            crates_named: artifact.crates.len(),
            packages_corroborated: corroborated,
            packages_uncorroborated: uncorroborated,
            packages_unknown: unknown,
        },
    }
}

/// What the artifact says about one component an SBOM lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorroborationState {
    /// The artifact's symbols name the component's crate.
    Corroborated,
    /// The artifact's symbols do not name it. This is not proof that
    /// the component is absent from the artifact.
    Uncorroborated,
    /// The component is not a Cargo component, so the artifact's
    /// symbols say nothing about it.
    NotComparable,
    /// The artifact carries no symbol table: nothing could be said.
    Unknown,
}

/// What the artifact says about one component an SBOM lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentCorroboration {
    /// The component, as the SBOM names it.
    pub component: String,
    /// The crate the component stands for, when it stands for one.
    pub crate_name: Option<String>,
    /// What the artifact says about it.
    pub state: CorroborationState,
}

/// Checks what an SBOM lists against what a built artifact shows.
///
/// One entry per component of the document. A component that stands for
/// a crate the artifact names is corroborated by the artifact's own
/// bytes; one that stands for a crate the artifact does not name is
/// uncorroborated, which is a statement about the evidence and not a
/// verdict on the component.
pub fn corroborate_components(
    sbom: &ParsedSbom,
    artifact: &ElfArtifact,
) -> Vec<ComponentCorroboration> {
    let named = named_crates(artifact);
    sbom.components
        .iter()
        .map(|component| {
            let crate_name = cargo_crate_of(component).map(|name| crate_name_of(&name));
            let state = match &crate_name {
                None => CorroborationState::NotComparable,
                Some(name) if !artifact.symbol_table => CorroborationState::Unknown,
                Some(name) if named.contains(name) => CorroborationState::Corroborated,
                Some(_) => CorroborationState::Uncorroborated,
            };
            ComponentCorroboration {
                component: component.name.clone(),
                crate_name,
                state,
            }
        })
        .collect()
}
