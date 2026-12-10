//! Resolved dependency inventory of the workspaces of a repository.
//!
//! Everything here is pure: it takes the bytes of manifests and lockfiles and
//! returns values. Reading them from a revision is the application layer's
//! job; nothing in this module runs a package manager, a build script or a
//! network call.
//!
//! * [`ecosystem`] is the seam every ecosystem enters through: an adapter
//!   says which files are its own, how they group into units and how one unit
//!   becomes an inventory.
//! * [`plan_units`] groups the files of a repository into workspace units.
//! * [`inventory_unit`] reconciles the declared layer (manifests) with the
//!   resolved layer (lockfile) of one unit and reports every disagreement.
//! * [`observed`] crosses the imports the sources of a unit make with what
//!   its manifests declare, per workspace member.
//! * [`native`] reads what the package manager itself published about a
//!   unit: the features it enabled and the kinds and the targets of the
//!   edges of its resolve graph.
//! * [`diff_inventories`] computes the change between two inventories.
//! * [`dependents_of`] answers who reaches a package.
//! * [`cargo_purl`] gives a resolved package its Package URL identity.
//! * [`sbom`] reads an artifact SBOM and compares it with the inventory.
//! * [`artifact`] reads a built artifact and fills the distributed layer
//!   with what the artifact itself shows.

pub mod artifact;
pub mod cargo_lock;
pub mod cargo_manifest;
pub mod declared;
pub mod delta;
pub mod dependents;
pub mod ecosystem;
pub mod model;
pub mod native;
pub mod npm;
pub mod observed;
pub mod purl;
pub mod reconcile;
pub mod sbom;
pub mod source;
pub mod units;
pub mod version_req;

pub use artifact::{
    ArtifactCoverage, ArtifactError, ArtifactLayer, ArtifactLimits, ArtifactPackage,
    ArtifactPresence, ComponentCorroboration, CorroborationState, ElfArtifact, ElfKind,
    corroborate_components, distributed_layer, read_elf,
};
pub use declared::{DeclaredDependency, DeclaredOrigin, DependencyKind};
pub use delta::{InventoryDelta, PackageUpdate, diff_inventories, diff_packages};
pub use dependents::{Dependent, DependentsReport, dependents_of};
pub use ecosystem::{EcosystemAdapter, EcosystemCoverage, UncoveredEcosystem, adapters, coverage};
pub use model::{
    CoverageStatus, DeclaredUse, DependencyLayer, Discrepancy, DiscrepancyKind, FileAnchor,
    Integrity, LayerStatus, LockFreshness, MemberSummary, MultipleVersions, ResolvedPackage,
    WorkspaceInventory,
};
pub use native::{NativeEdge, NativeEdgeKind, NativeError, NativeLayer, NativePackage};
pub use observed::{
    ObservedFacts, ObservedImport, ObservedMember, ObservedSkip, apply as apply_observed,
    cargo_packages,
};
pub use purl::{cargo_purl, npm_purl};
pub use reconcile::inventory_unit;
pub use source::{GitReference, PackageSource};
pub use units::{SourceFile, UnitInput, plan_units};
