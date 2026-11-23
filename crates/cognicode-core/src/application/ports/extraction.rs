//! The port that reads the declarations of a source file.
//!
//! The walker that reads a file is an adapter's: it knows the grammar,
//! the node kinds and the language rules. The application asks the port
//! for the reading of a file and gets the application's own vocabulary
//! back — the declarations, what happened to the reader, and the fault
//! when the tree had one.

use std::path::Path;

use crate::application::ingest::types::SourceReading;
use crate::domain::value_objects::Language;

/// Reads the structural facts of a source file.
pub trait SourceExtraction: Send + Sync {
    /// The reading of `source`, read with the reader of `language`.
    ///
    /// The language is the caller's: the caller knows which file it is
    /// reading and the extension says which language that is.
    fn extract(
        &self,
        language: Language,
        path: &Path,
        source: &str,
        content_hash: &str,
    ) -> SourceReading;
}
