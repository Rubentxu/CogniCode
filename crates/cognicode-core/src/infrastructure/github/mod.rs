//! `github` — GitHub adapter for the forge (pull-request review).
//!
//! Provides:
//! - `gh_runner` — the `gh` CLI runner the review adapter drives.
//! - `review_adapter` — the `GitHubForge` adapter over the forge ports.
//! - `review_conformance_tests` — the conformance suite (`#[cfg(test)]`).
//!
//! The review adapter serves the forge ports of the pull-request review
//! and is not gated: its domain ([`crate::domain::forge`]) is not either.
//!
//! The issue-tracker stack (the `GitHubClient` trait + `RawIssue`, the
//! octocrab production client and its in-memory mock) moved to
//! `cognicode-explorer` with the multimodal ingestion (CGH-212.04.01,
//! decision comment #6 of CGH-212.03.02).

pub mod gh_runner;
pub mod review_adapter;
#[cfg(test)]
mod review_conformance_tests;

pub use gh_runner::{CommandCall, CommandOutput, CommandRunner, GhCliRunner};
pub use review_adapter::GitHubForge;
