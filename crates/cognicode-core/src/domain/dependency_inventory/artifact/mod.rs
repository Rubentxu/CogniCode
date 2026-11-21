//! What a built artifact says about itself, read from its own bytes.
//!
//! An SBOM is a claim by its producer: the document says what an
//! artifact contains, and the artifact is never looked at. This module
//! reads the artifact instead, so that the claim can be checked against
//! the thing the claim is about.
//!
//! Everything here is pure: it takes the bytes of an artifact and
//! returns values. Nothing in it executes the artifact, unpacks it or
//! reaches the network.
//!
//! * [`read_elf`] reads an ELF artifact within bounds.
//! * [`distributed_layer`] turns what was read into the distributed
//!   layer of one inventory.
//! * [`corroborate_components`] checks what an SBOM lists against what
//!   the artifact shows.

pub mod distributed;
pub mod elf;

pub use distributed::{
    ArtifactCoverage, ArtifactLayer, ArtifactPackage, ArtifactPresence, ComponentCorroboration,
    CorroborationState, corroborate_components, crate_name_of, distributed_layer,
};
pub use elf::{
    ArtifactCrate, ArtifactError, ArtifactLimits, ElfArtifact, ElfKind, crate_of_symbol, read_elf,
};

#[cfg(test)]
mod tests;
