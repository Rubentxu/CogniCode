//! Infrastructure Layer - Concrete implementations of domain traits
//!
//! This module implements the domain traits using concrete technologies
//! such as tree-sitter for parsing and petgraph for dependency graphs.

pub mod artifact;
pub mod avc;
pub mod complexity;
// LSI evidence kernel in-memory adapters (E36 M1, design D7). Hidden on
// default builds so the byte-level surface is unchanged (`multimodal`
// precedent). The LadybugDB adapter is deferred (D7).
#[cfg(feature = "evidence-kernel")]
pub mod evidence_kernel;
#[cfg(feature = "multimodal")]
#[cfg(feature = "multimodal")]
pub mod extraction;
pub mod findings;
pub mod git;
pub mod github;
pub mod graph;
pub mod helm;
// The readers of the languages the JVM compiles.
pub mod ingest;
pub mod jvm;
// M7 — in-memory append-only Intelligence Event Log (reference oracle).
pub mod intelligence_log;
pub mod lsp;
pub mod mermaid;
pub mod native_metrics;
pub mod parser;
pub mod persistence;
pub mod process_memory;
pub mod refactor;
pub mod safety;
pub mod scip;
pub mod scip_loader;
pub mod semantic;
pub mod telemetry;
pub mod terraform_project;
pub mod testing;
pub mod tool_catalog;
pub mod verification;
pub mod vfs;
pub mod walk_policy;
