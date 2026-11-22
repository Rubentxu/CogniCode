//! The adapters of the ingest stage.
//!
//! The extract stage reads a source file and publishes what it
//! declares. The walker that reads it is tree-sitter's business, so it
//! lives here, with the language configuration it reads the file with.

pub mod extractor;
pub mod source_extraction;
