//! The published home of the generic AST extractor.
//!
//! The extractor moved to the infrastructure layer in CGH-204, where the
//! grammar and the walker belong. Its published path did not move with
//! it, so this module keeps the published path alive: it is the same
//! extractor, with the same behaviour, under the name its consumers
//! still spell.
//!
//! The re-export lives in the compatibility seam (at the crate root)
//! rather than in the application layer: an application module that
//! named the infrastructure extractor would reopen the CR-06 edge (see
//! [`crate::compat`]).

pub use crate::compat::ingest_extractor::{
    HandlerOutcome, SyntaxFault, extract_file, extract_file_checked, extract_file_with_outcome,
};
