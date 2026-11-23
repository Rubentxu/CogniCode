//! The distributed layer of the dependency inventory, read from a built
//! artifact.
//!
//! An SBOM an operator supplies is a claim by its producer about what
//! an artifact contains. This use case looks at the artifact itself: it
//! reads the bytes of one artifact, never executes it, never unpacks it
//! and never reaches the network, and it writes what the artifact shows
//! into the distributed layer of the one unit the artifact can describe.
//!
//! What the artifact proves is narrow and it is said out loud. The
//! symbol table of an ELF artifact names the crates that were linked
//! into it, and a crate it names is a crate that is in the artifact. A
//! crate it does not name is not proved absent: inlining, a procedural
//! macro and a stripped binary all leave no symbols behind. The layer
//! says so rather than publishing a zero.
//!
//! An SBOM may be supplied with the artifact. It is then compared with
//! the inventory the way every SBOM is compared, and checked against
//! the artifact: the digest the document states for its subject is
//! compared with the digest of the bytes that were read, and every
//! component the document lists is looked for in the artifact.

use serde::{Deserialize, Serialize};

use crate::application::artifact_sbom::SbomSupply;
use crate::domain::dependency_inventory::artifact::{
    ArtifactError, ArtifactLayer, ArtifactLimits, ComponentCorroboration, corroborate_components,
    distributed_layer, read_elf,
};
use crate::domain::dependency_inventory::sbom::{
    ComparisonRequest, DistributionReport, SbomLimits, compare_distribution, parse_cyclonedx,
};
use crate::domain::dependency_inventory::{DependencyLayer, WorkspaceInventory};
use crate::domain::scm::ContentDigest;

/// What the caller managed to obtain of the artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactSupply {
    /// The artifact was named but could not be read.
    Unreadable {
        /// Why, in the caller's words.
        reason: String,
    },
    /// The bytes of the artifact.
    Bytes {
        /// Where the artifact came from, for the report.
        origin: String,
        /// The bytes.
        bytes: Vec<u8>,
    },
}

/// What a consumer asks about a built artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactQuery {
    /// The artifact.
    pub artifact: ArtifactSupply,
    /// An SBOM to check against the artifact.
    pub sbom: Option<SbomSupply>,
    /// The workspace member the artifact was built from, when the SBOM
    /// does not say.
    pub member: Option<String>,
}

/// The bounds of the read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArtifactInspectionLimits {
    /// The bounds of the artifact.
    pub artifact: ArtifactLimits,
    /// The bounds of the SBOM document.
    pub sbom: SbomLimits,
}

/// Whether the artifact could be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactStatus {
    /// The artifact was read.
    Usable,
    /// The artifact could not be read from where it was named.
    Unreadable,
    /// The bytes are not an artifact this reader reads.
    Refused,
}

/// The artifact as the answer anchors itself to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDocument {
    /// Where it came from.
    pub origin: String,
    /// The SHA-256 of its bytes.
    pub digest: String,
    /// Its size in bytes.
    pub bytes: usize,
}

/// What the artifact says about one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitArtifact {
    /// The unit root.
    pub root: String,
    /// Whether it was read.
    pub evaluated: bool,
    /// Why it was not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The distributed layer, read from the artifact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<ArtifactLayer>,
    /// The comparison with the SBOM, when one was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<DistributionReport>,
    /// What the artifact says about each component the SBOM lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corroboration: Option<Vec<ComponentCorroboration>>,
    /// Why the SBOM could not be read, when one was supplied and could
    /// not be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sbom_problem: Option<String>,
}

/// What the artifact and the SBOM say, with what could not be said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAnswer {
    /// Whether the artifact could be used.
    pub status: ArtifactStatus,
    /// Why not, when it could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The artifact, when its bytes were obtained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<ArtifactDocument>,
    /// One entry per unit in scope.
    pub units: Vec<UnitArtifact>,
}

fn not_evaluated(root: &str, reason: String) -> UnitArtifact {
    UnitArtifact {
        root: root.to_string(),
        evaluated: false,
        reason: Some(reason),
        layer: None,
        report: None,
        corroboration: None,
        sbom_problem: None,
    }
}

/// Reads a built artifact and fills the distributed layer with it.
///
/// Several units in scope are not read: an artifact describes one
/// artifact, and guessing which unit it belongs to would be a claim
/// nobody made.
pub fn inspect_artifact(
    units: &mut [WorkspaceInventory],
    query: &ArtifactQuery,
    limits: &ArtifactInspectionLimits,
) -> ArtifactAnswer {
    let (origin, bytes) = match &query.artifact {
        ArtifactSupply::Unreadable { reason } => {
            return ArtifactAnswer {
                status: ArtifactStatus::Unreadable,
                problem: Some(reason.clone()),
                document: None,
                units: units
                    .iter()
                    .map(|unit| not_evaluated(&unit.root, reason.clone()))
                    .collect(),
            };
        }
        ArtifactSupply::Bytes { origin, bytes } => (origin.clone(), bytes.clone()),
    };
    let digest = ContentDigest::from_bytes(&bytes);
    let document = ArtifactDocument {
        origin: origin.clone(),
        digest: digest.as_hex().to_string(),
        bytes: bytes.len(),
    };
    let artifact = match read_elf(&bytes, &limits.artifact) {
        Ok(artifact) => artifact,
        Err(error) => {
            let problem = describe_artifact_error(&error);
            return ArtifactAnswer {
                status: ArtifactStatus::Refused,
                problem: Some(problem.clone()),
                document: Some(document),
                units: units
                    .iter()
                    .map(|unit| not_evaluated(&unit.root, problem.clone()))
                    .collect(),
            };
        }
    };
    let several = units.len() > 1;
    let count = units.len();
    let sbom = match &query.sbom {
        None => None,
        Some(SbomSupply::Unreadable { reason }) => Some(Err(reason.clone())),
        Some(SbomSupply::Bytes { bytes, .. }) => match parse_cyclonedx(bytes, &limits.sbom) {
            Ok(parsed) => Some(Ok(parsed)),
            Err(error) => Some(Err(error.to_string())),
        },
    };
    let entries = units
        .iter_mut()
        .map(|unit| {
            if several {
                return not_evaluated(
                    &unit.root,
                    format!(
                        "an artifact describes one artifact and {count} workspace units are in scope: narrow the answer with `path`"
                    ),
                );
            }
            let layer = distributed_layer(unit, &artifact);
            if let Some(slot) = unit
                .layers
                .iter_mut()
                .find(|slot| slot.layer == DependencyLayer::Distributed)
            {
                *slot = layer.status.clone();
            }
            let mut entry = UnitArtifact {
                root: unit.root.clone(),
                evaluated: true,
                reason: None,
                layer: Some(layer),
                report: None,
                corroboration: None,
                sbom_problem: None,
            };
            match &sbom {
                None => {}
                Some(Err(problem)) => entry.sbom_problem = Some(problem.clone()),
                Some(Ok(parsed)) => {
                    let request = ComparisonRequest {
                        member: query.member.as_deref(),
                        artifact_digest: Some(digest.as_hex()),
                    };
                    let report = compare_distribution(unit, parsed, &request);
                    entry.corroboration = Some(corroborate_components(parsed, &artifact));
                    entry.report = Some(report);
                }
            }
            entry
        })
        .collect();
    ArtifactAnswer {
        status: ArtifactStatus::Usable,
        problem: None,
        document: Some(document),
        units: entries,
    }
}

fn describe_artifact_error(error: &ArtifactError) -> String {
    error.to_string()
}
