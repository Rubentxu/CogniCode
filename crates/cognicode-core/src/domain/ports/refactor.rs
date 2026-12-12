//! The ports a refactor answers through.
//!
//! A refactor asks two kinds of question about a file. The first is
//! "what does this file say?": the symbols it declares, the places a
//! name occurs, whether it parses. The second is "what would this
//! refactor do here?": the blocks that could be extracted, the function
//! that is declared, the places it is called.
//!
//! Both are questions about the file's **language**, and the language is
//! the adapter's business. The ports therefore carry the language and
//! answer in the domain's vocabulary: the caller never learns which
//! parser technology read the file, and never learns which grammar says
//! what a statement is.
//!
//! The three ports are three capabilities, not three adapters: the
//! parser reads, the strategies decide what a refactor would do, and
//! the editor applies an edit to a copy of a file and says what came
//! out.

use crate::domain::aggregates::Symbol;
use crate::domain::traits::file_system::TextEdit;
use crate::domain::traits::parser::ParseError;
use crate::domain::traits::refactor_strategy::RefactorError;
use crate::domain::value_objects::{
    ExtractableBlock, FunctionDefinition, IdentifierOccurrence, Language, RefactorCallSite,
};

/// Reads a file and says what it declares.
pub trait RefactorParser: Send + Sync {
    /// The symbols `source` declares, published at `file_path`.
    ///
    /// The path is the one the symbols are located at: a symbol read
    /// from `a.rs` is located in `a.rs`, not in a file called `source`.
    fn symbols(
        &self,
        language: Language,
        source: &str,
        file_path: &str,
    ) -> Result<Vec<Symbol>, ParseError>;

    /// Every place `identifier` occurs in `source`.
    fn occurrences(
        &self,
        language: Language,
        source: &str,
        identifier: &str,
    ) -> Result<Vec<IdentifierOccurrence>, ParseError>;

    /// Whether `source` parses without syntax errors.
    ///
    /// A file that does not parse is not a file with no syntax errors:
    /// the port says which of the two it is, by refusing.
    fn parses_cleanly(&self, language: Language, source: &str) -> Result<bool, ParseError>;

    /// Whether `word` is a keyword token of `language`'s grammar
    /// (CGH-241 r2): the grammar itself decides, from its own token
    /// kinds, never from a hand-kept list in this layer.
    ///
    /// A keyword used as a definition name can parse without errors
    /// (tree-sitter lexes it back as an identifier in that position),
    /// so "parses cleanly" does not prove the new name is an
    /// identifier at the renamed site; this says whether the word
    /// could only ever be that keyword in this language.
    fn is_keyword(&self, language: Language, word: &str) -> Result<bool, ParseError>;

    /// The kind of the deepest node in `source` whose byte range is
    /// exactly `[start_byte, end_byte)`, or `None` when no node sits
    /// exactly there (CGH-241 r3).
    ///
    /// This is the positional question behind the rename gate: a
    /// reserved word whose grammar kind is a named token (`self`,
    /// `none`, `true`, `primitive_type`, …) is invisible to
    /// `is_keyword`, but at a renamed site the node occupying the
    /// new name is no longer the identifier kind the old name had.
    /// Comparing the kind at the same position before and after the
    /// edit decides validity without a hand-kept word list.
    fn node_kind_at(
        &self,
        language: Language,
        source: &str,
        start_byte: usize,
        end_byte: usize,
    ) -> Result<Option<String>, ParseError>;

    /// Whether `word` is a reserved token of `language`'s grammar
    /// beyond the anonymous keywords of `is_keyword` (CGH-241 r3):
    /// the grammar itself decides, never a hand-kept list.
    ///
    /// Reserved words whose token kind is NAMED (`self`, `none`,
    /// `true`, `void_type`, `primitive_type`, …) are invisible to
    /// `is_keyword`, and at a definition site tree-sitter lexes even
    /// those back as `identifier`, so neither a clean parse nor the
    /// kind at the renamed site distinguishes them. This asks the
    /// grammar two positional questions instead: does it declare a
    /// visible non-identifier token kind denoting this word, and
    /// does the word alone lex as a non-identifier token?
    fn is_reserved_word(&self, language: Language, word: &str) -> Result<bool, ParseError>;
}

/// Says what a refactor would do to a file.
pub trait RefactorStrategies: Send + Sync {
    /// The blocks `source` could be extracted into.
    fn extractable_blocks(
        &self,
        language: Language,
        source: &str,
        file_path: &str,
    ) -> Result<Vec<ExtractableBlock>, RefactorError>;

    /// The definition of `name` in `source`, when it declares one.
    fn function_definition(
        &self,
        language: Language,
        source: &str,
        name: &str,
    ) -> Result<Option<FunctionDefinition>, RefactorError>;

    /// The places `source` calls `name`.
    fn call_sites(
        &self,
        language: Language,
        source: &str,
        name: &str,
    ) -> Result<Vec<RefactorCallSite>, RefactorError>;
}

/// Applies text edits to a copy of a file and says what came out.
///
/// The refactor does not edit the workspace: it edits a copy of one
/// file, in memory, to see whether the result still parses. The port is
/// that question, and the effect stays at the edge.
pub trait SourceEditor: Send + Sync {
    /// The source with `edits` applied.
    ///
    /// The edits are byte ranges, and they are applied to `source` in
    /// the order they are given.
    fn apply(&self, path: &str, source: &str, edits: &[TextEdit]) -> Result<String, RefactorError>;
}
