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
use crate::infrastructure::parser::tree_sitter_parser::TsLanguage;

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

    fn is_keyword(&self, language: Language, word: &str) -> Result<bool, ParseError> {
        // The grammar enumerates its own token kinds: a keyword is a
        // visible anonymous (unnamed, non-supertype) kind whose text
        // is the word. Hidden rules and supertypes (`expression`,
        // `_type`, …) are grammar internals, not source tokens.
        let ts_language = language.to_ts_language();
        Ok((0..ts_language.node_kind_count()).any(|id| {
            let Some(id) = u16::try_from(id).ok() else {
                return false;
            };
            !ts_language.node_kind_is_named(id)
                && ts_language.node_kind_is_visible(id)
                && !ts_language.node_kind_is_supertype(id)
                && ts_language.node_kind_for_id(id) == Some(word)
        }))
    }

    fn node_kind_at(
        &self,
        language: Language,
        source: &str,
        start_byte: usize,
        end_byte: usize,
    ) -> Result<Option<String>, ParseError> {
        // Deepest node whose byte range is exactly the asked range:
        // nested grammar wrappers can share a range, so depth breaks
        // the tie toward the most specific node at that position.
        let parser = self.parser_for(language)?;
        let tree = parser.parse_tree(source)?;
        let mut best: Option<(usize, String)> = None;
        let mut stack: Vec<(tree_sitter::Node<'_>, usize)> = vec![(tree.root_node(), 0)];
        while let Some((node, depth)) = stack.pop() {
            if node.start_byte() == start_byte
                && node.end_byte() == end_byte
                && best
                    .as_ref()
                    .is_none_or(|(best_depth, _)| depth > *best_depth)
            {
                best = Some((depth, node.kind().to_string()));
            }
            if node.start_byte() <= start_byte && end_byte <= node.end_byte() {
                stack.extend(
                    node.children(&mut node.walk())
                        .map(|child| (child, depth + 1)),
                );
            }
        }
        Ok(best.map(|(_, kind)| kind))
    }

    fn is_reserved_word(&self, language: Language, word: &str) -> Result<bool, ParseError> {
        // Grammar-declared token kinds denoting the word: an exact
        // kind (`self`, `true`, …), the case-folded kind for
        // capitalized literals (`None` → `none`, `Self` → `self`),
        // or a word-headed token kind of the type/pattern/specifier
        // families (`void_type`, `mut_pattern`, …). Identifier
        // family kinds name valid identifiers, never reservations;
        // hidden rules and supertypes are grammar internals.
        let ts_language = language.to_ts_language();
        let folded = word.to_lowercase();
        let folded_applies = !(word.len() > 1 && word.chars().all(|c| c.is_uppercase()));
        let declared = (0..ts_language.node_kind_count()).any(|id| {
            let Some(id) = u16::try_from(id).ok() else {
                return false;
            };
            let Some(kind) = ts_language.node_kind_for_id(id) else {
                return false;
            };
            ts_language.node_kind_is_visible(id)
                && !ts_language.node_kind_is_supertype(id)
                && !kind.contains("identifier")
                && (kind == word
                    || (folded_applies && kind == folded)
                    || ((kind.starts_with(word) && kind[word.len()..].starts_with('_'))
                        && (kind.ends_with("_type")
                            || kind.ends_with("_pattern")
                            || kind.ends_with("_specifier"))))
        });
        if declared {
            return Ok(true);
        }
        // The word alone, lexed by the grammar: a reserved token
        // (`primitive_type` for C `int`/`void`, `none` for Python
        // `None`, `void_type` for Java `void`) occupies the whole
        // input as a non-identifier node, while a plain identifier
        // lexes as one. The deepest exact-range kind decides, the
        // same question `node_kind_at` answers at a renamed site.
        Ok(match self.node_kind_at(language, word, 0, word.len())? {
            Some(kind) => kind != "ERROR" && !kind.contains("identifier"),
            None => false,
        })
    }
}
