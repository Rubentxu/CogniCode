//! The adapter that reads the declarations of a source file.
//!
//! The port asks in the application's vocabulary; this is where the
//! tree-sitter walker and the language configuration live.

use std::path::Path;

use crate::application::ingest::types::SourceReading;
use crate::application::ports::extraction::SourceExtraction;
use crate::domain::value_objects::Language;
use crate::infrastructure::ingest::extractor;
use crate::infrastructure::parser::LanguageConfig;

/// The reading of a source file, by tree-sitter.
#[derive(Debug, Clone, Copy, Default)]
pub struct TreeSitterSourceExtraction;

impl SourceExtraction for TreeSitterSourceExtraction {
    fn extract(
        &self,
        language: Language,
        path: &Path,
        source: &str,
        content_hash: &str,
    ) -> SourceReading {
        let config = LanguageConfig::for_language(language);
        let (result, outcome, fault) =
            extractor::extract_file_checked(config, path, source, content_hash);
        SourceReading {
            result,
            outcome,
            fault,
        }
    }
}
