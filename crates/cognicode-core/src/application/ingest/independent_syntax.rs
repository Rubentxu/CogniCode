//! A second opinion on whether a source file is well-formed.
//!
//! The bundled tree-sitter grammars lag behind their languages: some valid
//! constructs end in `ERROR` nodes. A fault of the grammar and a fault of the
//! file look the same in the tree, and only a reader that is not the grammar
//! can tell them apart. Where such a reader exists it is asked here; where it
//! does not, the answer is "not known to be well-formed", which keeps the file
//! a syntax error rather than excusing it.
//!
//! Two readers live here. The core reads Rust with `syn`, in process. The
//! languages whose reader is a toolchain — Java and Kotlin, whose compiler is
//! the authority on their own syntax — arrive through
//! [`IndependentSyntaxReader`], so the core never starts a process itself.

use crate::domain::value_objects::Language;

/// Whether an independent parser of `language` accepts `source` as well-formed.
///
/// `true` only when a reader other than the bundled grammar parsed the whole
/// file; it never means the file was read by the extractor. `false` covers
/// both a file that is really broken and a language with no independent
/// reader, so a caller must treat it as "unconfirmed", never as "broken".
/// Pure: no I/O.
pub(crate) fn is_independently_well_formed(language: Language, source: &str) -> bool {
    match language {
        Language::Rust => syn::parse_file(source).is_ok(),
        _ => false,
    }
}

/// A reader that decides whether a file the bundled grammar could not read is
/// well-formed code.
///
/// The reader is not the grammar: it is another reader of the language, and
/// only its verdict on well-formedness counts. The core reads Rust itself
/// (see [`is_independently_well_formed`]); this port carries the readers of
/// the languages whose reader is a toolchain.
///
/// `accepts` answers `true` only when the reader parsed the whole file. It
/// never means the file was read by the extractor, and `false` covers both a
/// file that is really broken and a language with no reader at hand, so a
/// caller must treat it as "unconfirmed", never as "broken".
pub trait IndependentSyntaxReader {
    /// Whether `source`, which had `path` in the revision, is well-formed
    /// code of `language`.
    ///
    /// `path` names the file to a reader that works on files.
    fn accepts(&self, language: Language, path: &str, source: &str) -> bool;
}

/// The reader of a build that has no reader for the language: it confirms
/// nothing, so a file the bundled grammar could not read stays a syntax error.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoIndependentSyntax;

impl IndependentSyntaxReader for NoIndependentSyntax {
    fn accepts(&self, _language: Language, _path: &str, _source: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_the_independent_parser_accepts_is_well_formed() {
        assert!(is_independently_well_formed(
            Language::Rust,
            "pub fn run<T>() where (): Marker<T> {}\n"
        ));
    }

    #[test]
    fn rust_with_an_unclosed_delimiter_is_not_well_formed() {
        assert!(!is_independently_well_formed(
            Language::Rust,
            "pub fn lost( {{{\n"
        ));
    }

    #[test]
    fn a_language_without_an_independent_reader_is_never_confirmed() {
        assert!(!is_independently_well_formed(
            Language::Go,
            "package demo\nfunc Run() {}\n"
        ));
    }

    #[test]
    fn the_reader_of_a_build_with_none_confirms_nothing() {
        let reader = NoIndependentSyntax;
        assert!(!reader.accepts(Language::Java, "Demo.java", "class Demo {}\n"));
        assert!(!reader.accepts(Language::Kotlin, "Demo.kt", "class Demo\n"));
    }
}
