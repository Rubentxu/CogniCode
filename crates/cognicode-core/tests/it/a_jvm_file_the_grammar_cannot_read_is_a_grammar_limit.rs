//! A valid JVM file the bundled grammar cannot read is a grammar limit.
//!
//! The bundled grammars lag behind Java and Kotlin: some valid code ends in
//! an `ERROR` node. A file like that used to be reported as a plain syntax
//! error, which says the file is broken — and it is not. The compiler of the
//! language accepts it.
//!
//! What this file pins:
//!
//! - the two fixtures really are files the bundled grammar cannot read,
//! - the compiler of the language really accepts them, so the gap the product
//!   publishes for them is a `GrammarLimit`, never a syntax error and never a
//!   file read as if it had no fault.
//!
//! The second half needs the compiler of the language. When it is not
//! installed, that half does not run and says so: a reader that is not there
//! confirms nothing, and the file stays a syntax error, which is the honest
//! answer without a second reader.

use cognicode_core::application::change_tracking::helm_templates::NoChartRender;
use cognicode_core::application::change_tracking::revision_facts::{
    FactsLimits, GapReason, produce_revision_facts_judging,
};
use cognicode_core::application::ingest::extractor::extract_file_checked;
use cognicode_core::domain::scm::{
    ContentDigest, InventoryEntry, PathKey, ProviderCapabilities, RevisionHandle, RevisionReader,
    ScmError, SourceInventory, SourceRef, SourceRevision,
};
use cognicode_core::infrastructure::jvm::CompilerSyntaxReader;
use cognicode_core::infrastructure::parser::LanguageConfig;

use crate::fixtures;

/// The fixture of each language, and the file it holds.
const FIXTURES: [(&str, &str, &str); 2] = [
    (
        "kotlin-grammar-limit",
        "ExpectConstructor.kt",
        "src/ExpectConstructor.kt",
    ),
    ("java-grammar-limit", "NulByte.java", "src/NulByte.java"),
];

/// The path of a fixture, and its text.
fn fixture(name: &str, file: &str) -> (std::path::PathBuf, String) {
    let path = fixtures::fixtures_root().join(name).join(file);
    let source = std::fs::read_to_string(&path).expect("the fixture is readable");
    (path, source)
}

/// The language the file is written in.
fn language_of(path: &std::path::Path) -> &'static LanguageConfig {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .expect("the fixture has an extension");
    LanguageConfig::from_extension(extension).expect("a language the product reads")
}

/// A provider that holds one revision with one file.
struct OneFile {
    handle: RevisionHandle,
    inventory: SourceInventory,
    content: Vec<u8>,
}

impl RevisionReader for OneFile {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::NONE
    }

    fn resolve(&self, source: &SourceRef, _reference: &str) -> Result<SourceRevision, ScmError> {
        Ok(SourceRevision::new(
            source.clone(),
            self.handle.clone(),
            self.inventory.content_digest(),
        ))
    }

    fn inventory(&self, _revision: &SourceRevision) -> Result<SourceInventory, ScmError> {
        Ok(self.inventory.clone())
    }

    fn content(&self, _revision: &SourceRevision, _path: &PathKey) -> Result<Vec<u8>, ScmError> {
        Ok(self.content.clone())
    }
}

/// A provider that holds the fixture as the only tracked file.
fn provider_of(path: &str, content: &[u8]) -> OneFile {
    let handle = RevisionHandle::new("rev-fixture").expect("handle");
    let entry = InventoryEntry {
        path: PathKey::new(path).expect("path"),
        content: ContentDigest::from_bytes(content),
    };
    let inventory = SourceInventory::new(&handle, vec![entry]).expect("inventory");
    OneFile {
        handle,
        inventory,
        content: content.to_vec(),
    }
}

/// The bundled grammar cannot read either fixture.
#[test]
fn the_bundled_grammar_cannot_read_the_fixtures() {
    for (name, file, _) in FIXTURES {
        let (path, source) = fixture(name, file);
        let config = language_of(&path);

        let (_, _, fault) = extract_file_checked(config, &path, &source, "fixture");

        assert!(
            fault.is_some(),
            "{file}: the bundled grammar must not read it, or the fixture proves nothing"
        );
    }
}

/// The compiler of the language accepts them, so the gap is a grammar limit.
#[test]
fn the_compiler_of_the_language_confirms_them_and_the_gap_is_a_grammar_limit() {
    let reader = CompilerSyntaxReader::from_path();

    for (name, file, tracked) in FIXTURES {
        let (path, source) = fixture(name, file);
        let language = language_of(&path).language;
        if !reader.reads(language) {
            println!(
                "skipped: the compiler of {language:?} is not on PATH; \
                 the file stays a syntax error without a second reader"
            );
            continue;
        }

        let provider = provider_of(tracked, source.as_bytes());
        let source_ref = SourceRef::new("fake", "demo").expect("source");
        let revision = provider
            .resolve(&source_ref, "main")
            .expect("the revision of the provider");

        let produced = produce_revision_facts_judging(
            &provider,
            &revision,
            None,
            &FactsLimits::default(),
            &NoChartRender,
            &reader,
        )
        .expect("the facts of the revision");

        let [gap] = produced.coverage.gaps.as_slice() else {
            panic!(
                "{file}: exactly one gap expected: {:?}",
                produced.coverage.gaps
            );
        };
        assert!(
            matches!(gap.reason, GapReason::GrammarLimit(_)),
            "{file}: {:?}",
            gap.reason
        );
        assert!(!produced.coverage.is_complete(), "{file} is not a Pass");
    }
}
