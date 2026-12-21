//! Scan stage — walk the filesystem, hash files, compare against the
//! `scan_manifest` for incremental change detection.
//!
//! Three-step flow:
//! 1. Walk: `ignore::WalkBuilder` + `WalkFilter` to find source files
//! 2. Measure: the date of every file the walk found
//! 3. Read and diff: the content of the files whose date does not decide,
//!    compared against the `scan_manifest`
//!
//! A file whose content nobody could read is published with the failure
//! declared. The silence of the scan means "nothing changed", so a file
//! that could not be read cannot be one of the silent ones.
//!
//! The same is true of the walk itself: a place the walk could not
//! observe comes out as an omission, declared next to the changes, and
//! nothing behind it is published as deleted. An unreadable directory
//! used to erase its contents from the index without anybody touching
//! the disk; the omissions are what keeps that from happening.
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ignore::WalkBuilder;
use rayon::prelude::*;
use sha2::{Digest, Sha256};

use crate::application::ingest::types::{
    ChangeDecision, ChangeKind, FileChange, FileType, Freshness,
};
use crate::domain::value_objects::Language;
use crate::domain::value_objects::file_time::measured_millis;
use crate::domain::value_objects::{
    BoundaryExclusions, new_boundary_exclusions, prunes_as_nested_repository,
    take_boundary_exclusions,
};

/// One place the walk could not observe.
///
/// The inventory does not swallow the errors of the walk: a directory
/// the process cannot read is not an empty directory, and pretending
/// it is one is how the scan used to publish deletions nobody made.
/// The path is what the scan uses to keep the index from dying over a
/// subtree nobody could see; the reason is what the log says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkOmission {
    /// The path the walk could not observe, as the walk reported it.
    pub path: PathBuf,
    /// Why the walk could not observe it: the error the walk reported.
    pub reason: String,
}

/// The inventory a walk produced: the files it saw, and the places it
/// could not.
///
/// The omissions are part of the inventory, not a side channel: a walk
/// that could not see a whole subtree saw an incomplete tree, and the
/// consumer needs to know that before it decides anything about what
/// the index says.
#[derive(Debug, Clone, Default)]
pub struct FileInventory {
    /// Every file the walk observed, sorted.
    pub files: Vec<PathBuf>,
    /// Every place the walk could not observe, sorted by path.
    pub omissions: Vec<WalkOmission>,
    /// The nested repositories the workspace boundary excluded, sorted.
    ///
    /// Deliberately out of scope — not places the walk could not observe.
    /// A file behind one of these was not deleted and was not
    /// unobservable-by-failure: it was never declared inside the scope,
    /// so the deletion decision ignores it exactly as it ignores an
    /// omission, but the answer names it for what it is (CGH-316).
    pub excluded: Vec<PathBuf>,
}

/// Walk a directory and return the full inventory: files and omissions.
///
/// A walk error is not a filter: a directory whose contents the process
/// cannot read comes out as an omission with its path and its reason,
/// and the walk carries on with the rest of the tree. The omissions are
/// what the deletion decision needs — a file behind an omission is a
/// file nobody observed, and what nobody observed is not what anybody
/// deleted.
pub fn walk_inventory(root: &Path) -> FileInventory {
    let mut inventory = FileInventory::default();
    let recorder = new_boundary_exclusions();
    for entry in rules_with_boundary(root, &recorder).build() {
        match entry {
            Ok(entry) => {
                if entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                    inventory.files.push(entry.into_path());
                }
            }
            Err(error) => {
                // The `ignore` walker does not expose the path of a
                // failure, so the path is read off the error itself —
                // the same pairing `per_file_graph::ignore_walk_error`
                // uses, kept local to avoid a cross-module dependency.
                let path = match &error {
                    ignore::Error::WithPath { path, .. } => path.as_path().to_path_buf(),
                    _ => {
                        tracing::warn!(error = %error, "walk produced an error without a path");
                        continue;
                    }
                };
                tracing::warn!(
                    path = %path.display(),
                    reason = %error,
                    "the walk could not observe this path"
                );
                inventory.omissions.push(WalkOmission {
                    path,
                    reason: error.to_string(),
                });
            }
        }
    }
    inventory.files.sort();
    inventory.omissions.sort_by(|a, b| a.path.cmp(&b.path));
    inventory.excluded = take_boundary_exclusions(&recorder);
    inventory
}

/// Walk a directory, returning all source files (code, documents, config).
/// Uses `ignore` crate for `.gitignore` awareness, with a WalkFilter-like
/// approach to skip noise directories.
///
/// The files are the part of [`walk_inventory`] most consumers want.
/// The consumer that decides anything about what the index says —
/// deletions, coverage, completeness — needs the omissions too.
pub fn walk_files(root: &Path) -> Vec<PathBuf> {
    walk_inventory(root).files
}

/// The rules that decide where the product looks inside a workspace.
///
/// The inventory walks with them and the watcher watches with them, so both
/// agree on the same places. The rules are declared once because a second
/// declaration is a second answer: the walk would skip a directory the watch
/// reports, or the other way round, and the difference would only show up as
/// a rebuild nobody asked for.
pub(crate) fn workspace_rules(root: &Path) -> WalkBuilder {
    rules_with_boundary(root, &new_boundary_exclusions())
}

/// [`workspace_rules`] with a boundary recorder the caller keeps.
///
/// The workspace boundary is part of the rules, not a caller option:
/// a nested repository below the selected root is pruned here exactly
/// as the graph inventory prunes it, in the same pass, before any
/// descent into it. The watcher builds matchers from these rules and
/// never walks them, so its recorder is discarded; the inventory's
/// walk keeps it and publishes the exclusions.
fn rules_with_boundary(root: &Path, recorder: &BoundaryExclusions) -> WalkBuilder {
    let recorder = recorder.clone();
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false) // don't skip dotfiles
        .git_ignore(true) // respect .gitignore
        .git_global(true) // respect global .gitignore
        .git_exclude(true) // respect .git/info/exclude
        .require_git(false) // work even if not a git repo
        .filter_entry(move |entry| {
            let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
            // Skip noise directories
            if is_dir {
                let name = entry.file_name().to_string_lossy();
                if is_noise_dir(&name) {
                    return false;
                }
            }
            // The workspace boundary: a nested repository is another
            // scope, whichever name it has (CGH-316).
            !prunes_as_nested_repository(entry.path(), entry.depth(), is_dir, &recorder)
        });
    builder
}

/// Compute the SHA256 content hash of a file, returned as a lowercase hex
/// string.
pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(format!("{:x}", hasher.finalize()))
}

/// The extensions that make a file a document.
const DOCUMENT_EXTENSIONS: &[&str] = &["md", "mdx", "qmd", "txt", "rst"];

/// The extensions that make a file a configuration.
const CONFIG_EXTENSIONS: &[&str] = &["json", "yaml", "yml", "toml", "ini"];

/// Classify a file by its extension into a `FileType` and optional
/// `LanguageConfig` (for code files).
///
/// The language comes from the registry of languages the product can read,
/// which is the only list that says so. An extension no language claims is
/// an extension the product does not read, whatever any other list says.
pub fn classify_file(path: &Path) -> (FileType, Option<&'static str>) {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_lowercase();
    // A JSON file is a configuration and not a source of declarations: the
    // registry can parse it, but nothing in the graph comes from it.
    let language = Language::from_extension(path.extension())
        .filter(|language| *language != Language::Json)
        .map(|language| language.id());
    let file_type = if DOCUMENT_EXTENSIONS.contains(&extension.as_str()) {
        FileType::Document
    } else if CONFIG_EXTENSIONS.contains(&extension.as_str()) {
        FileType::Config
    } else if language.is_some() {
        FileType::Code
    } else {
        FileType::Other
    };
    (file_type, language)
}

/// The extensions of the files the product observes.
///
/// Every consumer that has to name them reads this: the watcher watches
/// them, and the endpoint that announces the watcher publishes them. A
/// second list would be a second answer to the same question, and the two
/// would drift apart without anybody noticing.
pub fn observed_extensions() -> &'static [&'static str] {
    static EXTENSIONS: OnceLock<Vec<&'static str>> = OnceLock::new();
    EXTENSIONS
        .get_or_init(|| {
            let mut extensions: Vec<&'static str> = Language::all_languages()
                .iter()
                .flat_map(|language| language.extensions().iter().copied())
                .chain(DOCUMENT_EXTENSIONS.iter().copied())
                .chain(CONFIG_EXTENSIONS.iter().copied())
                .collect();
            extensions.sort_unstable();
            extensions.dedup();
            extensions
        })
        .as_slice()
}

/// Scan a directory, returning `FileChange`s for files that have changed
/// since the last scan. `previous` is the map of `file_path → content_hash`
/// from the last scan_manifest.
///
/// Every file the walk found is scanned. A file whose date cannot be read is
/// not a file the scan may drop: it comes out with its gap declared — no
/// date — instead of a number that only looks like one.
///
/// The same is true of a file whose content cannot be read: it comes out
/// with the failure declared, because the silence of the scan means
/// "nothing changed", and a file nobody read is not a file that did not
/// change.
pub fn scan_for_changes(
    root: &Path,
    previous: &std::collections::HashMap<String, ScanEntry>,
) -> Vec<FileChange> {
    scan_for_changes_with_coverage(root, previous).0
}

/// Scan a directory and return the changes together with the coverage the
/// walk declared.
///
/// The omissions are the second half of the answer: a scan over a tree the
/// walk could not read whole is a partial scan, and the consumer decides
/// what that does to its outcome. Keeping the omissions here, next to the
/// changes, is what keeps a partial scan from being published as if it
/// were a complete one.
pub fn scan_for_changes_with_coverage(
    root: &Path,
    previous: &std::collections::HashMap<String, ScanEntry>,
) -> (Vec<FileChange>, Vec<WalkOmission>) {
    let inventory = walk_inventory(root);
    let files = &inventory.files;

    // 1. Measure the date of every file the walk found (fast — just stat).
    //
    // The measurement is not a filter: a file whose date the filesystem does
    // not publish stays in the scan with its date absent. A file the scan
    // does not know about is a file nobody can say anything about, and the
    // gap would disappear with it.
    let current_files: Vec<(String, Option<i64>, Option<&'static str>)> = files
        .par_iter()
        .map(|p| {
            let rel = relative_to(root, p);
            let (_, lang) = classify_file(p);
            let mtime_millis = measured_millis(p.metadata().ok().and_then(|m| m.modified().ok()));
            (rel, mtime_millis, lang)
        })
        .collect();

    // 2. Decide, file by file, what the scan has to read.
    //
    // The date decides when it can. A date nobody measured is not proof of
    // anything: on either side of the comparison the file is read again,
    // because the content is what decides. The tolerance is one
    // millisecond, the same one the seconds-with-fraction measure allowed
    // before.
    let mut changes: Vec<FileChange> = Vec::new();
    let mut current_paths: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (rel, mtime_millis, lang) in &current_files {
        current_paths.insert(rel.clone());
        let indexed = previous.get(rel.as_str());
        let freshness = freshness_of(indexed.and_then(|entry| entry.mtime_millis), *mtime_millis);

        let decision = if needs_content(indexed, freshness) {
            let abs = root.join(rel);
            match hash_file(&abs) {
                Ok(hash) => content_decision(indexed, hash),
                Err(error) => ChangeDecision::Unreadable {
                    reason: error.to_string(),
                },
            }
        } else {
            ChangeDecision::Unchanged
        };

        let (kind, content_hash, read_error) = match decision {
            ChangeDecision::New { content_hash } => (ChangeKind::New, Some(content_hash), None),
            ChangeDecision::Changed { content_hash } => {
                (ChangeKind::Changed, Some(content_hash), None)
            }
            ChangeDecision::Unchanged => continue,
            ChangeDecision::Unreadable { reason } => (ChangeKind::Unreadable, None, Some(reason)),
        };

        let (file_type, _) = classify_file(&root.join(rel));
        let path = root.join(rel);

        changes.push(FileChange {
            path,
            kind,
            content_hash,
            read_error,
            mtime_millis: *mtime_millis,
            file_type,
            language: *lang,
        });
    }

    // 3. Detect deleted files
    //
    // A deletion is published only when the walk could see the place the
    // file lived in. A path the walk could not observe — behind an
    // omission, or the omission itself — is a path nobody inspected, and
    // what nobody inspected is not what anybody deleted: publishing a
    // `Deleted` there is how an unreadable directory used to erase its
    // contents from the index without anybody touching the disk.
    //
    // The same guard covers the workspace boundary (CGH-316): a file
    // behind an excluded nested repository left the *scope*, not the
    // disk. Publishing its `Deleted` would confuse an exclusion with a
    // deletion — the file may be alive and well in the checkout that
    // owns it, and the index of that checkout must not hear otherwise.
    let mut unobservable_rels: Vec<String> = inventory
        .omissions
        .iter()
        .map(|omission| relative_to(root, &omission.path))
        .collect();
    unobservable_rels.extend(
        inventory
            .excluded
            .iter()
            .map(|excluded| relative_to(root, excluded)),
    );
    for (rel, prev) in previous {
        if current_paths.contains(rel) || is_unobservable(rel, &unobservable_rels) {
            continue;
        }
        changes.push(FileChange {
            path: root.join(rel),
            kind: ChangeKind::Deleted,
            content_hash: None,
            read_error: None,
            mtime_millis: prev.mtime_millis,
            file_type: FileType::Other, // unknown
            language: None,
        });
    }

    (changes, inventory.omissions)
}

/// Whether the walk's omissions cover a relative path.
///
/// The comparison is component-wise, not by string prefix:
/// `locked/inside.rs` is covered by the omission of `locked`, and
/// `locker/inside.rs` is not. A covered path is a path the scan could
/// not observe, and what nobody observed is not what anybody deleted.
fn is_unobservable(rel: &str, omission_rels: &[String]) -> bool {
    omission_rels
        .iter()
        .any(|omission| Path::new(rel).starts_with(Path::new(omission)))
}

/// What the date says about a file, compared with the date the index has.
fn freshness_of(indexed_millis: Option<i64>, current_millis: Option<i64>) -> Freshness {
    match (indexed_millis, current_millis) {
        (Some(indexed), Some(current)) if indexed.abs_diff(current) <= 1 => Freshness::Unchanged,
        (Some(_), Some(_)) => Freshness::Changed,
        _ => Freshness::Unknown,
    }
}

/// Whether the content of a file has to be read to decide.
///
/// The date decides when it is the one the index has. Two things make the
/// date decide nothing: there is no date on one of the two sides, and the
/// index has no hash to compare — which happens when the last pass could
/// not read the file either. A file nobody read is looked at again.
fn needs_content(indexed: Option<&ScanEntry>, freshness: Freshness) -> bool {
    match indexed {
        None => true,
        Some(entry) => entry.content_hash.is_none() || freshness != Freshness::Unchanged,
    }
}

/// What the content of a file says, compared with the content in the index.
fn content_decision(indexed: Option<&ScanEntry>, hash: String) -> ChangeDecision {
    match indexed.and_then(|entry| entry.content_hash.as_ref()) {
        None => ChangeDecision::New { content_hash: hash },
        Some(previous) if previous != &hash => ChangeDecision::Changed { content_hash: hash },
        Some(_) => ChangeDecision::Unchanged,
    }
}

impl FileChange {
    /// The index entry this change leaves behind.
    ///
    /// A file nobody could read leaves an entry without a hash: the next
    /// pass has to look at it again, because nobody knows what it says.
    pub fn scan_entry(&self) -> ScanEntry {
        ScanEntry {
            content_hash: self.content_hash.clone(),
            mtime_millis: self.mtime_millis,
        }
    }
}

/// Compute relative path from base to path.
fn relative_to(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

/// Lightweight manifest entry for diff comparisons (not the full row).
#[derive(Debug, Clone)]
pub struct ScanEntry {
    /// SHA256 content hash (hex), when the content could be read.
    ///
    /// `None` when it could not: an entry without a hash says that nobody
    /// read the content, instead of carrying a hash that says otherwise.
    /// A file with no hash is looked at again in the next pass.
    pub content_hash: Option<String>,
    /// Last modification time in milliseconds since the epoch, signed.
    ///
    /// `None` when the filesystem did not report a time. A file whose clock
    /// nobody read is not a file that did not change: the content hash is
    /// what decides, and the entry says that the date is missing.
    pub mtime_millis: Option<i64>,
}

/// The directories the product does not look into.
///
/// What lives in them is not the project the product describes: build
/// output, caches, dependencies and version control. The names are
/// published so that whoever asks where the watcher looks is told the
/// same thing the watcher decides.
const NOISE_DIRECTORIES: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    ".git",
    ".svn",
    ".hg",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    "venv",
    ".venv",
    "env",
    ".env",
    "coverage",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".terraform",
    "graphify-out",
    "cognicode-out",
    ".cognicode",
];

/// The directories the product does not look into.
pub fn noise_directories() -> &'static [&'static str] {
    NOISE_DIRECTORIES
}

/// Whether a directory is one the product does not look into.
pub fn is_noise_dir(name: &str) -> bool {
    NOISE_DIRECTORIES.contains(&name)
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn setup_dir() -> TempDir {
        let dir = TempDir::new().expect("create temp dir");
        fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "pub fn add() {}").unwrap();
        fs::create_dir(dir.path().join("target")).unwrap();
        fs::write(dir.path().join("target/artifact"), "binary").unwrap();
        fs::create_dir(dir.path().join("node_modules")).unwrap();
        fs::write(dir.path().join("node_modules/pkg.json"), "{}").unwrap();
        dir
    }

    #[test]
    fn test_walk_files_finds_code() {
        let dir = setup_dir();
        let files = walk_files(dir.path());
        assert!(files.iter().any(|p| p.ends_with("main.rs")));
        assert!(files.iter().any(|p| p.ends_with("src/lib.rs")));
        // Noise dirs should be skipped
        assert!(!files.iter().any(|p| p.to_string_lossy().contains("target")));
        assert!(
            !files
                .iter()
                .any(|p| p.to_string_lossy().contains("node_modules"))
        );
    }

    #[test]
    fn the_ingest_scan_honours_the_gitignore_of_a_project_that_is_not_a_repository() {
        let dir = TempDir::new().expect("create temp dir");
        // No `.git` directory: this tree is not a repository.
        fs::write(dir.path().join(".gitignore"), "ignored_by_the_project.rs\n").unwrap();
        fs::write(
            dir.path().join("ignored_by_the_project.rs"),
            "fn hidden() {}",
        )
        .unwrap();
        fs::write(dir.path().join("kept_by_the_project.rs"), "fn kept() {}").unwrap();

        let files = walk_files(dir.path());
        assert!(
            !files
                .iter()
                .any(|p| p.ends_with("ignored_by_the_project.rs")),
            "the scan read a file the project declared out of bounds: {files:?}"
        );
        assert!(
            files.iter().any(|p| p.ends_with("kept_by_the_project.rs")),
            "the scan did not read the file the project kept: {files:?}"
        );
    }

    #[test]
    fn test_hash_file_known_value() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("f.txt");
        fs::write(&path, "hello").unwrap();
        // SHA256("hello") = 2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824
        let hash = hash_file(&path).unwrap();
        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn test_classify_file() {
        assert_eq!(
            classify_file(Path::new("foo.rs")),
            (FileType::Code, Some("rust"))
        );
        assert_eq!(
            classify_file(Path::new("foo.py")),
            (FileType::Code, Some("python"))
        );
        assert_eq!(
            classify_file(Path::new("foo.ts")),
            (FileType::Code, Some("typescript"))
        );
        assert_eq!(
            classify_file(Path::new("foo.js")),
            (FileType::Code, Some("javascript"))
        );
        assert_eq!(
            classify_file(Path::new("foo.go")),
            (FileType::Code, Some("go"))
        );
        assert_eq!(
            classify_file(Path::new("foo.java")),
            (FileType::Code, Some("java"))
        );
        assert_eq!(
            classify_file(Path::new("foo.md")),
            (FileType::Document, None)
        );
        assert_eq!(
            classify_file(Path::new("foo.json")),
            (FileType::Config, None)
        );
        assert_eq!(classify_file(Path::new("foo.xyz")), (FileType::Other, None));
    }

    #[test]
    fn test_scan_for_changes_detects_new() {
        let dir = setup_dir();
        let previous = std::collections::HashMap::new();
        let changes = scan_for_changes(dir.path(), &previous);
        // All current files should be detected as New
        assert!(changes.iter().all(|c| c.kind == ChangeKind::New));
        assert!(changes.len() >= 2);
    }

    #[test]
    fn test_scan_for_changes_detects_unchanged() {
        let dir = setup_dir();
        // Build a "previous" map with the same hashes
        let previous = walk_files(dir.path())
            .iter()
            .filter_map(|p| {
                let rel = relative_to(dir.path(), p);
                let hash = hash_file(p).ok()?;
                let mtime_millis =
                    measured_millis(p.metadata().ok().and_then(|m| m.modified().ok()));
                Some((
                    rel,
                    ScanEntry {
                        content_hash: Some(hash),
                        mtime_millis,
                    },
                ))
            })
            .collect();
        let changes = scan_for_changes(dir.path(), &previous);
        assert!(
            changes.is_empty(),
            "No changes expected, got: {:?}",
            changes
        );
    }

    #[test]
    fn test_scan_for_changes_detects_modified() {
        let dir = setup_dir();
        let path = dir.path().join("main.rs");
        let hash1 = hash_file(&path).unwrap();

        // Build previous manifest
        let mut previous = std::collections::HashMap::new();
        previous.insert(
            "main.rs".to_string(),
            ScanEntry {
                content_hash: Some(hash1.clone()),
                mtime_millis: Some(1_000),
            },
        );

        // Modify the file
        std::thread::sleep(std::time::Duration::from_millis(50));
        fs::write(&path, "fn main() { println!(\"changed\"); }").unwrap();

        let changes = scan_for_changes(dir.path(), &previous);
        let main_change = changes
            .iter()
            .find(|c| c.path.ends_with("main.rs"))
            .expect("main.rs changed");
        assert_eq!(main_change.kind, ChangeKind::Changed);
    }

    #[test]
    fn test_scan_for_changes_detects_deleted() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("existing.rs"), "// old").unwrap();
        let hash = hash_file(&dir.path().join("existing.rs")).unwrap();
        let mut previous = std::collections::HashMap::new();
        previous.insert(
            "existing.rs".to_string(),
            ScanEntry {
                content_hash: Some(hash),
                mtime_millis: Some(1_000),
            },
        );

        // Delete the file
        fs::remove_file(dir.path().join("existing.rs")).unwrap();

        let changes = scan_for_changes(dir.path(), &previous);
        let deleted = changes.iter().find(|c| c.kind == ChangeKind::Deleted);
        assert!(deleted.is_some(), "Should detect deleted file");
    }

    #[test]
    fn la_omision_cubre_por_componentes_no_por_prefijo_de_texto() {
        // `locked/inside.rs` queda cubierto por la omisión de `locked`;
        // `locker/inside.rs` no: el prefijo de texto miente y el de
        // componentes no.
        let omissions = vec!["locked".to_string()];
        assert!(is_unobservable("locked/inside.rs", &omissions));
        assert!(is_unobservable("locked", &omissions));
        assert!(!is_unobservable("locker/inside.rs", &omissions));
        assert!(!is_unobservable("src/main.rs", &omissions));
        assert!(!is_unobservable("main.rs", &omissions));
    }

    #[test]
    fn un_inventario_sin_omisiones_no_cubre_nada() {
        assert!(!is_unobservable("locked/inside.rs", &[]));
    }
}
