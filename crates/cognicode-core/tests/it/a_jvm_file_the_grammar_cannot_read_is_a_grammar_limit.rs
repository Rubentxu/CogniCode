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
//! - a reader that confirms them turns the gap into a `GrammarLimit`, never a
//!   syntax error and never a file read as if it had no fault,
//! - a reader whose compiler cannot run confirms nothing, and the same file
//!   stays a syntax error, with the reason the reader gives.
//!
//! The reader is exercised with a compiler written for this test, because
//! the compiler of the host may be a launcher shim that cannot run inside the
//! confinement the reader uses: such a compiler decides nothing, and the
//! honest answer is then the syntax error. What the real compilers of the
//! host say about the corpora is measured by
//! `scripts/measure/judge_syntax_gaps.py`, and its rates live in
//! `scripts/measure/README.md`.

use cognicode_core::application::change_tracking::helm_templates::NoChartRender;
use cognicode_core::application::change_tracking::revision_facts::{
    FactsLimits, GapReason, produce_revision_facts_judging,
};
use cognicode_core::application::ingest::extractor::extract_file_checked;
use cognicode_core::application::ingest::independent_syntax::IndependentSyntaxReader;
use cognicode_core::domain::scm::{
    ContentDigest, InventoryEntry, PathKey, ProviderCapabilities, RevisionHandle, RevisionReader,
    ScmError, SourceInventory, SourceRef, SourceRevision,
};
use cognicode_core::domain::value_objects::Language;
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

/// A compiler that behaves like the one of Java: it parses the file, and a
/// file it cannot parse is a syntax error.
const JAVAC: &str = r#"#!/bin/sh
[ "$1" = "-version" ] && { echo "javac 21.0.13"; exit 0; }
for last do :; done
case "$last" in
*Broken*) echo "$last:3:5: error: ';' expected" >&2; exit 1;;
esac
exit 0
"#;

/// A compiler that behaves like the one of Kotlin: it names the family of
/// every diagnostic, and only a `SYNTAX` one is about the syntax.
const KOTLINC: &str = r#"#!/bin/sh
[ "$1" = "-version" ] && { echo "kotlinc 2.5.0-RC"; exit 0; }
for last do :; done
case "$last" in
*Broken*) echo "$last:1:1: error: [SYNTAX] expecting a declaration" >&2; exit 1;;
esac
exit 0
"#;

/// A launcher that cannot run inside the confinement of the reader, like the
/// shim of a version manager that resolves the real binary through the
/// caller's `HOME`.
const LAUNCHER: &str = r#"#!/bin/sh
echo 'No version is set for command javac' >&2
exit 126
"#;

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

/// Writes an executable script in `dir` and returns its path.
#[cfg(unix)]
fn executable(dir: &std::path::Path, name: &str, script: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, script).expect("the script is written");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("the script is executable");
    path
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

/// The gap the revision publishes for the file, with the reader that judges it.
fn gap_of(reader: &CompilerSyntaxReader, tracked: &str, source: &str) -> (GapReason, bool) {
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
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
        reader,
    )
    .expect("the facts of the revision");

    let [gap] = produced.coverage.gaps.as_slice() else {
        panic!("exactly one gap expected: {:?}", produced.coverage.gaps);
    };
    (gap.reason.clone(), produced.coverage.is_complete())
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

/// The compiler of the language confirms them, so the gap is a grammar limit.
#[cfg(unix)]
#[test]
fn the_compiler_of_the_language_confirms_them_and_the_gap_is_a_grammar_limit() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let javac = executable(dir.path(), "javac", JAVAC);
    let kotlinc = executable(dir.path(), "kotlinc", KOTLINC);

    for (name, file, tracked) in FIXTURES {
        let (path, source) = fixture(name, file);
        let language = language_of(&path).language;
        let reader = match language {
            Language::Java => CompilerSyntaxReader::default().with_javac(javac.clone()),
            Language::Kotlin => CompilerSyntaxReader::default().with_kotlinc(kotlinc.clone()),
            _ => CompilerSyntaxReader::default(),
        };
        assert!(reader.reads(language), "{file}: the compiler must answer");

        let (reason, complete) = gap_of(&reader, tracked, &source);
        assert!(
            matches!(reason, GapReason::GrammarLimit(_)),
            "{file}: {reason:?}"
        );
        assert!(!complete, "{file} is not a Pass");
    }
}

/// A file the compiler cannot parse is not confirmed by it either.
#[cfg(unix)]
#[test]
fn a_file_the_compiler_rejects_is_not_confirmed() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let java = CompilerSyntaxReader::default().with_javac(executable(dir.path(), "javac", JAVAC));
    let kotlin =
        CompilerSyntaxReader::default().with_kotlinc(executable(dir.path(), "kotlinc", KOTLINC));

    assert!(!java.accepts(Language::Java, "src/Broken.java", "public class Broken {\n"));
    assert!(!kotlin.accepts(Language::Kotlin, "src/Broken.kt", "class Broken {\n"));
}

/// Without a compiler that can run, the file stays a syntax error.
#[cfg(unix)]
#[test]
fn without_a_compiler_that_runs_the_file_stays_a_syntax_error() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let launcher = executable(dir.path(), "javac", LAUNCHER);

    for (name, file, tracked) in FIXTURES {
        let (path, source) = fixture(name, file);
        let language = language_of(&path).language;
        let reader = match language {
            Language::Java => CompilerSyntaxReader::default().with_javac(launcher.clone()),
            Language::Kotlin => CompilerSyntaxReader::default().with_kotlinc(launcher.clone()),
            _ => CompilerSyntaxReader::default(),
        };

        assert!(!reader.reads(language), "{file}: the launcher cannot run");
        let reason = reader
            .unavailable_reason(language)
            .expect("the reason the reader gives");
        assert!(reason.contains("confined environment"), "{reason}");

        let (gap, complete) = gap_of(&reader, tracked, &source);
        assert!(matches!(gap, GapReason::SyntaxError(_)), "{file}: {gap:?}");
        assert!(!complete, "{file} is not a Pass");
    }
}
