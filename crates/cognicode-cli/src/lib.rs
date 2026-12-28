//! T1-5.5 — CogniCode CLI library.
//!
//! `cognicode-cli` was historically a binary-only crate
//! (`autobins = false`, three bins: `cognicode`, `cogh`,
//! `cognicode-release`). This lib target exists so the bin
//! can publish its presenter module (`pub mod presenter`)
//! for integration testing from `crates/cognicode-cli/tests/`,
//! matching the standard bin+lib Rust pattern.
//!
//! Before T1-5.5 the presenter lived inside `cognicode-core`
//! (a layering violation: the lib should not format). Moving
//! it here puts the presenter on the same crate as the bin
//! that actually emits output.
//!
//! CGH-334: the shared command modules (`cmd`), and the `cogh` / `release`
//! entry logic, live in this library too. The two auxiliary binaries are thin
//! wrappers over `cogh::main` and `release::main`; no test source is compiled
//! once per entry point.
//!
//! Public surface (intentionally minimal):
//! - `presenter`: text + JSON dispatch for `CommandOutput`.
//! - `cli`: the command line (arguments, commands, results, doctor).
//! - `identity`: B1.W2 — version + source SHA + compiled features.
//! - `cmd`: shared command modules compiled once for both auxiliary binaries.
//! - `cogh`: `cogh` clap surface and dispatch.
//! - `release`: `cognicode-release` clap surface and dispatch.

pub use cognicode_core;

pub mod cli;
pub mod cmd;
pub mod cogh;
pub mod identity;
pub mod lifecycle;
pub mod presenter;
pub mod release;
pub mod skills;
