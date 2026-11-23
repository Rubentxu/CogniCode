//! Collecting the observed layer: the imports the sources of a revision
//! make.
//!
//! The collection reads the source files of one revision with the reader
//! that serves it —the file set is the tracked content of the revision, not
//! a walk of a tree— and asks the same extractor that builds the symbol
//! graph what each file imports. Nothing is stored: the facts live in the
//! answer and die with it.
//!
//! The files read and their size are bounded by the same limits that bound
//! the rest of the inventory, and a file that was not read is reported as
//! such: the layer says how completely it was collected instead of claiming
//! a completeness it did not measure.

use std::collections::BTreeSet;
use std::path::Path;

use crate::application::dependency_inventory::InventoryLimits;
use crate::application::ingest::types::TargetRef;
use crate::application::ports::extraction::SourceExtraction;
use crate::domain::dependency_inventory::model::WorkspaceInventory;
use crate::domain::dependency_inventory::observed::{
    ObservedFacts, ObservedImport, ObservedSkip, cargo_packages,
};
use crate::domain::dependency_inventory::units::directory_of;
use crate::domain::scm::{
    BlobRead, ContentDigest, PathKey, RevisionReader, ScmError, SourceRevision,
};
use crate::domain::value_objects::Language;

use super::normalise_root;

/// The imports of one source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileImports {
    /// The repository-relative path of the file.
    pub file: String,
    /// The external packages the file imports, sorted.
    pub packages: Vec<String>,
}

/// What the collection of one revision found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ObservedRevision {
    /// The imports, by file.
    pub files: Vec<FileImports>,
    /// The source files that were not read, and why.
    pub skipped: Vec<ObservedSkip>,
}

/// Whether the file is a source of the language the observed layer reads.
///
/// The registry of languages is the authority: a file the registry does not
/// know is not a source this reader reads, and the extension is not a list
/// of its own.
fn is_observed_source(path: &str) -> bool {
    language_of(path) == Some(Language::Rust)
}

/// The language a path is written in, as the registry of languages says.
///
/// The registry is the authority: a file the registry does not know is
/// not a source this reader reads, and the extension is not a list of
/// its own.
fn language_of(path: &str) -> Option<Language> {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .and_then(|extension| Language::from_extension(Some(std::ffi::OsStr::new(extension))))
}

/// The external packages one source file imports.
///
/// The extractor publishes the imports of a file as the names it writes
/// them with; the crate each name is about is the head of the path, and the
/// paths that name no crate —the project's own modules and the standard
/// library— name no package.
fn packages_of(extraction: &dyn SourceExtraction, path: &str, bytes: &[u8]) -> Vec<String> {
    let Some(language) = language_of(path) else {
        return Vec::new();
    };
    let source = String::from_utf8_lossy(bytes);
    let digest = ContentDigest::from_bytes(bytes).as_hex().to_string();
    let reading = extraction.extract(language, Path::new(path), &source, &digest);
    let mut packages: BTreeSet<String> = BTreeSet::new();
    for edge in &reading.result.edges {
        if edge.kind != "dependency.imports" {
            continue;
        }
        let TargetRef::Unresolved(name) = &edge.target_ref else {
            continue;
        };
        packages.extend(cargo_packages(name));
    }
    packages.into_iter().collect()
}

/// Reads the sources of a revision and collects what they import.
///
/// The file set is the tracked content of the revision: the reader owns it,
/// and this collection never walks a tree of its own. A file that was not
/// read —too large, beyond the limit of files, or unreadable— is reported,
/// and the layer that uses these facts says it was partial.
pub fn collect(
    reader: &dyn RevisionReader,
    revision: &SourceRevision,
    limits: &InventoryLimits,
    extraction: &dyn SourceExtraction,
) -> Result<ObservedRevision, ScmError> {
    let inventory = reader.inventory(revision)?;
    let wanted: Vec<PathKey> = inventory
        .entries()
        .iter()
        .map(|entry| entry.path.clone())
        .filter(|path| is_observed_source(path.as_str()))
        .collect();
    let (wanted, beyond) = wanted.split_at(wanted.len().min(limits.max_files));
    let mut skipped: Vec<ObservedSkip> = beyond
        .iter()
        .map(|path| ObservedSkip {
            file: path.as_str().to_string(),
            reason: format!("more than {} source files are tracked", limits.max_files),
        })
        .collect();
    let answers = reader.contents(revision, wanted, limits.max_file_bytes);
    let mut files = Vec::new();
    for (path, answer) in wanted.iter().zip(answers) {
        match answer {
            Ok(BlobRead::Bytes(bytes)) => files.push(FileImports {
                file: path.as_str().to_string(),
                packages: packages_of(extraction, path.as_str(), &bytes),
            }),
            Ok(BlobRead::TooLarge { bytes }) => skipped.push(ObservedSkip {
                file: path.as_str().to_string(),
                reason: format!(
                    "{bytes} bytes exceed the {} byte limit",
                    limits.max_file_bytes
                ),
            }),
            Err(error) => skipped.push(ObservedSkip {
                file: path.as_str().to_string(),
                reason: error.to_string(),
            }),
        }
    }
    Ok(ObservedRevision { files, skipped })
}

/// Whether a directory lies under a root.
fn under(root: &str, directory: &str) -> bool {
    root.is_empty() || directory == root || directory.starts_with(&format!("{root}/"))
}

/// Whether a directory belongs to the unit rooted at `root`.
///
/// The deepest unit root wins: the sources of a nested unit belong to that
/// unit, and counting them in the unit that contains it would charge a
/// member with the sources of its sibling.
fn belongs_to(root: &str, roots: &[String], directory: &str) -> bool {
    if !under(root, directory) {
        return false;
    }
    !roots
        .iter()
        .any(|other| other.len() > root.len() && other != root && under(other, directory))
}

/// The facts of the observed layer of one unit.
///
/// A file belongs to the member whose directory contains it, the deepest
/// one: a member of a workspace is not charged with the sources of its
/// siblings, and the sources of a member that has none are attributed to
/// nobody, because no member of the unit says they are its own.
pub fn facts_for_unit(
    unit: &WorkspaceInventory,
    roots: &[String],
    observed: &ObservedRevision,
) -> ObservedFacts {
    let root = normalise_root(&unit.root).to_string();
    let members: Vec<(String, String)> = unit
        .members
        .iter()
        .map(|member| {
            (
                member.name.clone(),
                directory_of(&member.manifest).to_string(),
            )
        })
        .collect();
    let mut imports = Vec::new();
    let mut covered: BTreeSet<String> = BTreeSet::new();
    let mut files_read = 0usize;
    let mut skipped = Vec::new();
    for file in &observed.files {
        let directory = directory_of(&file.file);
        if !belongs_to(&root, roots, directory) {
            continue;
        }
        files_read += 1;
        let Some((member, _)) = members
            .iter()
            .filter(|(_, member_directory)| under(member_directory, directory))
            .max_by_key(|(_, member_directory)| member_directory.len())
        else {
            continue;
        };
        covered.insert(member.clone());
        for package in &file.packages {
            imports.push(ObservedImport {
                member: member.clone(),
                package: package.clone(),
                file: file.file.clone(),
            });
        }
    }
    for skip in &observed.skipped {
        let directory = directory_of(&skip.file);
        if !belongs_to(&root, roots, directory) {
            continue;
        }
        skipped.push(skip.clone());
    }
    ObservedFacts {
        imports,
        covered_members: covered.into_iter().collect(),
        files_read,
        skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The adapter the tests read the sources with.
    fn extraction() -> crate::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction
    {
        crate::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction
    }

    /// The imports the extractor publishes for one Rust source.
    fn extracted(source: &str) -> Vec<String> {
        let result = extraction().extract(Language::Rust, Path::new("src/lib.rs"), source, "hash");
        result
            .result
            .edges
            .iter()
            .filter(|edge| edge.kind == "dependency.imports")
            .map(|edge| match &edge.target_ref {
                TargetRef::Unresolved(name) => name.clone(),
                TargetRef::Resolved(id) => id.clone(),
            })
            .collect()
    }

    /// The packages the observed layer reads out of one Rust source.
    fn packages(source: &str) -> Vec<String> {
        packages_of(&extraction(), "src/lib.rs", source.as_bytes())
    }

    #[test]
    fn the_reader_sees_the_use_declarations_of_the_source() {
        assert_eq!(packages("use serde::Serialize;\n"), vec!["serde"]);
        assert_eq!(
            packages("use serde::{Serialize, Deserialize};\n"),
            vec!["serde"]
        );
        assert_eq!(
            packages("use {serde::Serialize, memchr::Memchr};\n"),
            vec!["memchr", "serde"]
        );
    }

    #[test]
    fn the_reader_does_not_name_the_project_or_the_standard_library() {
        assert!(packages("use crate::domain::Thing;\n").is_empty());
        assert!(packages("use std::collections::HashMap;\n").is_empty());
    }

    #[test]
    fn what_the_reader_does_not_see_is_measured_not_asserted() {
        // A `use` written inside a function body.
        let in_body = extracted("fn f() { use serde::Serialize; }\n");
        // An import a macro generates.
        let generated =
            extracted("macro_rules! imports { () => { use serde::Serialize; } }\nimports!();\n");
        // A file an `include!` pulls in.
        let included = extracted("include!(\"generated.rs\");\n");
        // A derive.
        let derived = extracted("#[derive(Serialize)]\npub struct S;\n");
        // A crate brought in with `#[macro_use]`.
        let macro_use = extracted("#[macro_use]\nextern crate serde;\n");
        // A `use` behind a `cfg` attribute.
        let configured = extracted("#[cfg(feature = \"x\")]\nuse serde::Serialize;\n");

        assert_eq!(
            in_body,
            vec!["serde::Serialize"],
            "the reader sees the `use` of a function body"
        );
        assert!(
            generated.is_empty(),
            "the reader does not see the import a macro generates: {generated:?}"
        );
        assert!(
            included.is_empty(),
            "the reader does not see the file an `include!` pulls in: {included:?}"
        );
        assert!(
            derived.is_empty(),
            "a derive is not a declaration of the source: {derived:?}"
        );
        assert!(
            macro_use.is_empty(),
            "a crate brought in with `#[macro_use]` is not a declaration: {macro_use:?}"
        );
        assert_eq!(
            configured,
            vec!["serde::Serialize"],
            "a `use` behind a `cfg` attribute is seen whether the attribute holds or not"
        );
    }
}
