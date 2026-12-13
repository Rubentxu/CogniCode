//! The adapter that reads a file for a refactor.
//!
//! The port asks in the domain's vocabulary; this is where the parser
//! technology lives. The parser is built per call, because the language
//! of a file is only known once the file is: a refactor reads files of
//! different languages in the same session.

use crate::domain::aggregates::Symbol;
use crate::domain::ports::refactor::{RefactorParser, RenameAnalysis, RenameSite};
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

    /// The kind of the deepest node in `tree` whose byte range is
    /// exactly `[start_byte, end_byte)`: nested grammar wrappers can
    /// share a range, so depth breaks the tie toward the most
    /// specific node at that position. Pure tree walk: no new parse.
    fn deepest_kind_at(
        tree: &tree_sitter::Tree,
        start_byte: usize,
        end_byte: usize,
    ) -> Option<String> {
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
        best.map(|(_, kind)| kind)
    }

    /// How the grammar lexes `word` alone: the deepest kind over the
    /// whole word-sized input. This is the spelling question the
    /// catalogue cannot answer (CGH-247, probed with the real
    /// parsers): Rust `block` and Python `module` lex as
    /// `identifier` alone although grammar rules bear those names,
    /// while `match`, `class`, `none` (`None`), `primitive_type`
    /// (C `int`) and `void_type` (Java `void`) lex as themselves.
    fn lexed_kind(parser: &TreeSitterParser, word: &str) -> Result<Option<String>, ParseError> {
        let tree = parser.parse_tree(word)?;
        Ok(Self::deepest_kind_at(&tree, 0, word.len()))
    }

    /// Whether the grammar catalogues an anonymous (keyword-token)
    /// kind whose text is exactly `word`, case included.
    fn catalogues_anonymous_kind(language: Language, word: &str) -> bool {
        let ts_language = language.to_ts_language();
        (0..ts_language.node_kind_count()).any(|id| {
            let Some(id) = u16::try_from(id).ok() else {
                return false;
            };
            !ts_language.node_kind_is_named(id)
                && ts_language.node_kind_is_visible(id)
                && !ts_language.node_kind_is_supertype(id)
                && ts_language.node_kind_for_id(id) == Some(word)
        })
    }

    /// Whether `word` is a reserved token of `language`, given how
    /// the grammar lexed the word alone (CGH-247). Three grammar
    /// questions, none of them a node-kind name:
    /// (a) the word alone lexes as a non-identifier token
    /// (`match`, `None` → `none`, C `int` → `primitive_type`);
    /// (b) a visible kind of the type/pattern/specifier families
    /// is headed by the exact word (`void_type`, `mut_pattern`),
    /// but the heading alone never reserves the word (CGH-252):
    /// a structural kind such as `tuple_type` contains no `tuple`
    /// token at all, so admission is contextual — the word is
    /// reserved only if the grammar lexes it as a non-identifier
    /// token in a binding context (`let {word} x = 1;`, probed
    /// with the real parsers: Rust `mut` → `mutable_specifier`
    /// and `ref` → `ref`, while `tuple` stays an identifier);
    /// (c) the capitalized spelling of a named token whose
    /// lowercase spelling lexes as that token (`Self` over `self`).
    /// A capitalized spelling whose lowercase is a keyword token
    /// (`Match`, `Class`) or an internal rule name (`Block`,
    /// `Module`) fails (c) because those lowercase words lex as
    /// plain identifiers, so case alone never reserves a name.
    fn is_reserved_with_lexed(
        &self,
        parser: &TreeSitterParser,
        language: Language,
        word: &str,
        lexed: &Option<String>,
    ) -> Result<bool, ParseError> {
        if let Some(kind) = lexed
            && kind != "ERROR"
            && !kind.contains("identifier")
        {
            return Ok(true);
        }
        let ts_language = language.to_ts_language();
        let word_headed = (0..ts_language.node_kind_count()).any(|id| {
            let Some(id) = u16::try_from(id).ok() else {
                return false;
            };
            let Some(kind) = ts_language.node_kind_for_id(id) else {
                return false;
            };
            ts_language.node_kind_is_visible(id)
                && !ts_language.node_kind_is_supertype(id)
                && !kind.contains("identifier")
                && kind.len() > word.len()
                && kind.starts_with(word)
                && kind[word.len()..].starts_with('_')
                && (kind.ends_with("_type")
                    || kind.ends_with("_pattern")
                    || kind.ends_with("_specifier"))
        });
        if word_headed {
            // Contextual admission (CGH-252): the headed kind name
            // alone does not reserve the word — `tuple_type`,
            // `tuple_pattern` and `tuple_struct_pattern` are
            // structural kinds whose children are punctuation and
            // nested types/patterns, never a `tuple` token. Ask
            // the grammar in a binding context instead: a real
            // modifier token (`mut`, `ref`) lexes there as itself
            // in a clean parse; a merely structural head stays an
            // identifier and the word is not reserved by (b).
            let probe = format!("let {word} x = 1;\n");
            let tree = parser.parse_tree(&probe)?;
            if !tree.root_node().has_error() {
                let lexed_in_context = Self::deepest_kind_at(&tree, 0, word.len());
                if lexed_in_context
                    .as_deref()
                    .is_some_and(|kind| kind != "ERROR" && !kind.contains("identifier"))
                {
                    return Ok(true);
                }
            }
        }
        // (c) Capitalized spelling over a named token: `Self`.
        let folded = word.to_lowercase();
        let capitalized = {
            let mut chars = word.chars();
            match (chars.next(), chars.next()) {
                (Some(first), _) if first.is_uppercase() => {
                    let rest = &word[first.len_utf8()..];
                    let folded_rest = folded
                        .char_indices()
                        .nth(1)
                        .map(|(index, _)| &folded[index..])
                        .unwrap_or("");
                    folded != word && rest == folded_rest
                }
                _ => false,
            }
        };
        if !capitalized {
            return Ok(false);
        }
        let named_token = (0..ts_language.node_kind_count()).any(|id| {
            let Some(id) = u16::try_from(id).ok() else {
                return false;
            };
            ts_language.node_kind_is_named(id)
                && ts_language.node_kind_is_visible(id)
                && !ts_language.node_kind_is_supertype(id)
                && !ts_language
                    .node_kind_for_id(id)
                    .is_some_and(|kind| kind.contains("identifier"))
                && ts_language.node_kind_for_id(id) == Some(folded.as_str())
        });
        if !named_token {
            return Ok(false);
        }
        Ok(match Self::lexed_kind(parser, &folded)? {
            Some(kind) => {
                kind == folded
                    || (kind.starts_with(&folded) && kind[folded.len()..].starts_with('_'))
            }
            None => false,
        })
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
        // `_type`, …) are grammar internals, not source tokens. This
        // is the catalogue question alone; `analyze_rename` also
        // asks how the word lexes alone before refusing on it, so an
        // anonymous kind name that lexes as an identifier (Rust
        // `block`) never refuses a rename by itself (CGH-247).
        Ok(Self::catalogues_anonymous_kind(language, word))
    }

    fn node_kind_at(
        &self,
        language: Language,
        source: &str,
        start_byte: usize,
        end_byte: usize,
    ) -> Result<Option<String>, ParseError> {
        let parser = self.parser_for(language)?;
        let tree = parser.parse_tree(source)?;
        Ok(Self::deepest_kind_at(&tree, start_byte, end_byte))
    }

    fn is_reserved_word(&self, language: Language, word: &str) -> Result<bool, ParseError> {
        let parser = self.parser_for(language)?;
        let lexed = Self::lexed_kind(&parser, word)?;
        self.is_reserved_with_lexed(&parser, language, word, &lexed)
    }

    fn analyze_rename(
        &self,
        language: Language,
        source: &str,
        modified: &str,
        sites: &[RenameSite],
        new_text: &str,
    ) -> Result<RenameAnalysis, ParseError> {
        // Bounded parses (CGH-247): the transformed source, the
        // original source, and one word-sized lexing of the new name
        // (plus, only for a capitalized spelling, one of its folded
        // form). Every site is judged from the same two trees.
        let parser = self.parser_for(language)?;
        let modified_tree = parser.parse_tree(modified)?;
        if modified_tree.root_node().has_error() {
            return Ok(RenameAnalysis::ModifiedDoesNotParse);
        }
        let lexed = Self::lexed_kind(&parser, new_text)?;
        let lexed_as_identifier = lexed
            .as_deref()
            .is_some_and(|kind| kind.contains("identifier"));
        // A keyword-token catalogue hit that lexes as a plain
        // identifier alone is an internal kind name, not a keyword
        // of the language (Rust `block`); the lexing decides.
        if Self::catalogues_anonymous_kind(language, new_text) && !lexed_as_identifier {
            return Ok(RenameAnalysis::Keyword);
        }
        if self.is_reserved_with_lexed(&parser, language, new_text, &lexed)? {
            return Ok(RenameAnalysis::Reserved);
        }
        let source_tree = parser.parse_tree(source)?;
        for site in sites {
            let (new_start, new_end) = site.edited;
            if modified.get(new_start..new_end) != Some(new_text) {
                return Ok(RenameAnalysis::NotIdentifierAtSite);
            }
            let original_kind =
                Self::deepest_kind_at(&source_tree, site.original.0, site.original.1);
            let edited_kind = Self::deepest_kind_at(&modified_tree, new_start, new_end);
            if original_kind.is_none() || edited_kind != original_kind {
                return Ok(RenameAnalysis::NotIdentifierAtSite);
            }
        }
        Ok(RenameAnalysis::Valid)
    }
}
