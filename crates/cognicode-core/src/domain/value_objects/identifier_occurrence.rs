//! One place where an identifier occurs in a file.
//!
//! An occurrence is a fact about the text of a file, not about the reader
//! that found it: where the identifier is, how long it is, the line of code
//! it is on, and whether that line is the name a declaration declares.
//!
//! It lived in `infrastructure::parser::tree_sitter_parser`, and the
//! application named its own copy from there to answer "where is this
//! symbol used?". Two types with the same name and the same meaning is
//! the same mistake the build report vocabulary made: a record that does
//! no I/O and knows nothing about tree-sitter does not belong to the
//! adapter that happens to collect it.
//!
//! `infrastructure::parser` re-exports this type under the name it
//! already had, so the consumers that already spelled it keep compiling
//! unchanged.

/// One place where an identifier occurs in a file.
#[derive(Debug, Clone)]
pub struct IdentifierOccurrence {
    /// Line number (0-indexed)
    pub line: u32,
    /// Column number (0-indexed)
    pub column: u32,
    /// Length of the identifier
    pub length: u32,
    /// Context (the line of code)
    pub context: String,
    /// Whether this occurrence is the name a declaration declares.
    ///
    /// The answer is the syntax's, not a guess about the text around it: an
    /// occurrence is a declaration when it is the node a declaration writes
    /// its name in. A line that mentions `fn` is not a declaration, and a
    /// name that nothing declares is not one either.
    pub is_declaration: bool,
}
