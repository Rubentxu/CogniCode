//! Where a declaration of the project is.
//!
//! A location is a fact about the code, not about the index that holds it:
//! the name the declaration was written with, the file it lives in, the
//! line and the column it starts at, and the kind of thing it declares.
//!
//! It lived in `infrastructure::graph::lightweight_index`, and the
//! application named it from there to answer "where is this symbol
//! declared?". That is the same mistake the build report vocabulary made:
//! a value object that does no I/O and knows nothing about tree-sitter
//! does not belong to the adapter that happens to collect it.
//!
//! `infrastructure::graph::lightweight_index` re-exports this type under
//! the name it already had, so the consumers that already spelled it keep
//! compiling unchanged.

use crate::domain::aggregates::Symbol;
use crate::domain::evidence_kernel::SymbolFqn;
use crate::domain::value_objects::{Language, Location, SymbolKind};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Represents a location of a symbol in source code
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SymbolLocation {
    /// The name the declaration was written with.
    ///
    /// The name is part of what a location is: the lookup compares it
    /// with the name that was searched, and a declaration spelled `ok` is
    /// not the declaration spelled `Ok` in a language that tells them
    /// apart. A location that did not carry its name could not answer
    /// that question.
    pub name: String,
    /// Path to the source file
    pub file: String,
    /// Line number (0-indexed)
    pub line: u32,
    /// Column number (0-indexed)
    pub column: u32,
    /// Kind of symbol (function, class, variable, etc.)
    pub symbol_kind: SymbolKind,
    /// The identity the declaration's reader gave it.
    ///
    /// A location that only says where a declaration is cannot tell two
    /// homonyms apart from one another, nor carry the identity a reader
    /// of its own gave the declaration — a Terraform block is known to
    /// the product by the identity its reader minted, not by the
    /// `file:name:line` grammar the generic reader mints. The identity
    /// travels with the location so that an answer built without a
    /// graph names the same declaration the graph names. Locations
    /// written before this field existed decode with an empty identity:
    /// they were never asked to carry one.
    #[serde(default)]
    pub id: String,
}

impl SymbolLocation {
    /// Creates a new SymbolLocation
    pub fn new(
        name: impl Into<String>,
        file: impl Into<String>,
        line: u32,
        column: u32,
        symbol_kind: SymbolKind,
    ) -> Self {
        let name = name.into();
        let file = file.into();
        let id = SymbolFqn::from_legacy_side(file.as_str(), name.as_str(), line).assemble();
        Self {
            name,
            file,
            line,
            column,
            symbol_kind,
            id,
        }
    }

    /// Creates a SymbolLocation from the name a declaration was written
    /// with, a Location and a SymbolKind
    pub fn of(name: &str, location: &Location, symbol_kind: SymbolKind) -> Self {
        Self::new(
            name,
            location.file().to_string(),
            location.line(),
            location.column(),
            symbol_kind,
        )
    }

    /// Creates a SymbolLocation from the declaration itself.
    ///
    /// The identity is the symbol's own: the reader's when the reader
    /// minted one, the canonical grammar's otherwise.
    /// [`of`](Self::of) cannot say that, because it is never handed the
    /// symbol — and a location that rebuilds the identity from the
    /// position names a Terraform block with an identity no reader
    /// ever gave it.
    pub fn of_symbol(symbol: &Symbol) -> Self {
        let location = symbol.location();
        Self {
            name: symbol.name().to_string(),
            file: location.file().to_string(),
            line: location.line(),
            column: location.column(),
            symbol_kind: *symbol.kind(),
            id: symbol.fully_qualified_name().to_string(),
        }
    }

    /// Whether this declaration answers to a name, as the language that
    /// wrote it reads the two.
    ///
    /// The language of the file that holds the declaration is the one
    /// that says whether the spelling matters: a language that folds the
    /// case answers with the declaration however it is spelled, and a
    /// language that tells the case apart —and a file whose language the
    /// product does not know— answers only with the declaration spelled
    /// the way the name is spelled.
    pub fn answers_to(&self, name: &str) -> bool {
        match Language::from_path(Path::new(&self.file)) {
            Some(language) => language.answers_to(&self.name, name),
            None => self.name == name,
        }
    }

    /// Returns the file path
    pub fn file(&self) -> &str {
        &self.file
    }

    /// Returns the line number
    pub fn line(&self) -> u32 {
        self.line
    }

    /// Returns the column number
    pub fn column(&self) -> u32 {
        self.column
    }

    /// Returns the symbol kind
    pub fn kind(&self) -> &SymbolKind {
        &self.symbol_kind
    }
}
