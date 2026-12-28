//! Compatibility alias for the extraction facts adapter.
//!
//! The adapter was renamed to
//! [`extraction_facts`](crate::application::fact_bridge::extraction_facts)
//! in CGH-204, when the extractor it read from became a port and the
//! name that said "tree-sitter" stopped describing it. The published
//! name is kept here so the consumers that still spell it keep
//! compiling: it is the same adapter, and it re-exports the one public
//! item the canonical module publishes today: [`collect`].
//!
//! This module is a compatibility alias and carries no items of its own.
//! New code should name
//! [`extraction_facts`](crate::application::fact_bridge::extraction_facts),
//! the substitute for this obsolete path, and call [`collect`].
//!
//! The alias points inside the application layer, so it opens no edge
//! at all.
//!
//! # Example
//!
//! ```rust
//! use std::path::PathBuf;
//!
//! use cognicode_core::application::fact_bridge::FactBatchBuilder;
//! use cognicode_core::application::fact_bridge::tree_sitter_facts::collect;
//! use cognicode_core::application::ingest::types::ExtractionResult;
//! use cognicode_core::domain::aggregates::{GraphNode, NodeId};
//! use cognicode_core::domain::evidence_kernel::ids::SnapshotId;
//! use cognicode_core::domain::value_objects::{NodeKind, SymbolKind};
//!
//! let node = GraphNode::builder(
//!     NodeId::new("src/lib.rs:helper:1"),
//!     NodeKind::Symbol(SymbolKind::Function),
//! )
//! .label("helper")
//! .build();
//! let result = ExtractionResult::ok(
//!     PathBuf::from("src/lib.rs"),
//!     "content-hash".to_string(),
//!     vec![node],
//!     vec![],
//! );
//!
//! let mut builder = FactBatchBuilder::new(SnapshotId::new(1));
//! collect(&mut builder, &result);
//! let facts = builder.finish();
//!
//! assert_eq!(facts.len(), 1);
//! ```

pub use crate::application::fact_bridge::extraction_facts::*;
