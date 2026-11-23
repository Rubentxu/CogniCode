//! The adapter that reads a file for a refactor.
//!
//! The port asks in the domain's vocabulary; this is where the parser
//! technology lives. The parser is built per call, because the language
//! of a file is only known once the file is: a refactor reads files of
//! different languages in the same session.

use crate::domain::aggregates::Symbol;
use crate::domain::ports::refactor::RefactorParser;
use crate::domain::traits::parser::{ParseError, ParseResult};
use crate::domain::value_objects::{IdentifierOccurrence, Language};
use crate::infrastructure::parser::TreeSitterParser;

/// Reads a file with tree-sitter.
#[derive(Debug, Clone, Copy, Default)]
pub struct TreeSitterRefactorParser;

impl TreeSitterRefactorParser {
    /// The parser for `language`.
    fn parser_for(&self, language: Language) -> ParseResult<TreeSitterParser> {
        TreeSitterParser::new(language)
    }
}

impl RefactorParser for TreeSitterRefactorParser {
    fn symbols(
        &self,
        language: Language,
        source: &str,
        file_path: &str,
    ) -> Result<Vec<Symbol>, ParseError> {
        let parser = self.parser_for(language)?;
        parser.find_all_symbols_with_path(source, file_path)
    }

    fn occurrences(
        &self,
        language: Language,
        source: &str,
        identifier: &str,
    ) -> Result<Vec<IdentifierOccurrence>, ParseError> {
        let parser = self.parser_for(language)?;
        parser.find_all_occurrences_of_identifier(source, identifier)
    }

    fn parses_cleanly(&self, language: Language, source: &str) -> Result<bool, ParseError> {
        let parser = self.parser_for(language)?;
        let tree = parser.parse_tree(source)?;
        Ok(!tree.root_node().has_error())
    }
}
