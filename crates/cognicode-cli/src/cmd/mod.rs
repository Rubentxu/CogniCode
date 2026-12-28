//! Shared CLI command modules for `cogh`, `cognicode-release` and the
//! integration suites.
//!
//! CGH-334: every command module is declared exactly once, here, so its
//! `#[cfg(test)]` unit tests are compiled and registered once in the
//! `cognicode-cli` library instead of once per binary entry (`cogh`,
//! `cognicode-release`) that used to include the same source via
//! `#[path = "..."]`.
//!
//! The bin entries in `src/bin/` are thin wrappers over `crate::cogh` and
//! `crate::release`; a wiring contract test
//! (`tests/it/cli_entry_test_registry.rs`) fails if a binary re-declares a
//! shared module or drops its entry contract.
//!
//! Lint policy: the module keeps the bin-level allowances the old
//! `src/bin/cogh.rs` carried for helpers that only the release binary or
//! tests consume. Items still unused across both binaries and tests are
//! tracked in the dead-code ledger rather than silenced here.

#![allow(dead_code)]
#![allow(unused_imports)]
// The shared schema modules keep their existing inherent `from_str`
// constructors. Moving them from the private bin modules into the crate
// library exposes them to clippy's `should_implement_trait` lint; changing
// the public API is out of scope for the registry deduplication.
#![allow(clippy::should_implement_trait)]

pub mod bundle_manifest;
pub mod bundled;
pub mod cache;
pub mod doctor;
pub mod download;
pub mod error;
pub mod ide;
pub mod install;
pub mod install_lock;
pub mod installer_transaction;
pub mod layout;
pub mod lifecycle;
pub mod lifecycle_journal;
pub mod lifecycle_resolver;
pub mod lockfile;
pub mod manifest;
pub mod platform_adapter;
pub mod profile;
pub mod registry;
pub mod release_contract;
pub mod release_factory;
#[cfg(test)]
pub mod release_test_support;
pub mod rollback_journal;
pub mod skill;
pub mod tracker;
pub mod version;
