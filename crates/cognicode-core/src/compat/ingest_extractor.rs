//! The published shape of the ingest extractor.
//!
//! The generic AST extractor lived in the application layer until CGH-204
//! moved it to the infrastructure layer, where the grammar and the
//! walker belong. The published path `application::ingest::extractor`
//! therefore names a module that is no longer there.
//!
//! The extractor itself did not change: the same functions, with the
//! same behaviour, now live in
//! [`crate::infrastructure::ingest::extractor`]. This module re-exports
//! the published items, and the published path re-exports this module.
//!
//! The re-export lives here, at the crate root, and not in the
//! application layer: an application module that named the
//! infrastructure extractor would reopen the CR-06 edge (see
//! [`crate::compat`]).

pub use crate::infrastructure::ingest::extractor::{
    HandlerOutcome, SyntaxFault, extract_file, extract_file_checked, extract_file_with_outcome,
};
