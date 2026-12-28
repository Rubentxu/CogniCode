//! Lightweight symbol index for fast symbol lookups
//!
//! This module provides a fast, memory-efficient index that maps symbol names
//! to their locations without storing graph edges. It's optimized for quick
//! lookups like "find all definitions of symbol X" or "find all symbols in file Y".

use crate::application::graph_snapshot::{UNREADABLE_CONTENT, record_manifest_entry};
use crate::application::work_budget::{BudgetCut, GraphWorkBudget, WorkPhase};
use crate::domain::findings::digest::sha256_hex;
use crate::domain::graph_report::SkipReason;
use crate::domain::value_objects::file_manifest::FileManifest;
use crate::infrastructure::graph::per_file_graph::SkippedFile;
use crate::infrastructure::graph::semantic_layer::read_file_declarations;
use crate::infrastructure::graph::source_files;
use crate::infrastructure::parser::Language;
use std::collections::HashMap;
use std::path::Path;

/// Where a declaration of the project is.
///
/// The type is the domain's: it is a value object that does no I/O, and
/// the index that collects it is not the only thing that answers "where is
/// this declared?". It is re-exported here under the name this module
/// always used, so the consumers that already spelled it keep compiling.
pub use crate::domain::value_objects::SymbolLocation;

/// Lightweight index mapping symbol names to their locations
///
/// This index stores only symbol definitions (not edges/relationships).
/// It's designed for fast lookups and minimal memory usage.
#[derive(Debug, Clone)]
pub struct LightweightIndex {
    /// Map from lowercase symbol name to list of locations
    index: HashMap<String, Vec<SymbolLocation>>,
    /// Map from file path to list of lowercase symbol names in that file
    file_index: HashMap<String, Vec<String>>,
    /// What the last `build_index` could not see of its tree: the holes
    /// of the coverage, with the reason each one carries.
    holes: Vec<SkippedFile>,
}

impl LightweightIndex {
    /// Creates a new empty LightweightIndex
    pub fn new() -> Self {
        Self {
            index: HashMap::new(),
            file_index: HashMap::new(),
            holes: Vec::new(),
        }
    }

    /// What the last build did not cover.
    ///
    /// An index over a tree is only as complete as the tree it could read:
    /// a symlink the walk declined, a directory it could not open, a file
    /// it found and could not read, a file whose grammar is missing or
    /// whose tree did not parse, a source in a language that is not
    /// supported yet. An empty list is the claim "nothing was left out".
    /// An index built from sources in memory
    /// ([`build_from_sources`](Self::build_from_sources)) never walked a
    /// tree, so it has no walk to report — but a source it could not
    /// read is a hole there too.
    pub fn holes(&self) -> &[SkippedFile] {
        &self.holes
    }

    /// Builds an index by scanning all source files in a directory
    ///
    /// Walks the directory recursively, parses each supported source file,
    /// and extracts symbol definitions.
    pub fn build_index<P: AsRef<Path>>(&mut self, project_dir: P) -> std::io::Result<()> {
        let project_dir = project_dir.as_ref();

        // The root must exist before the walk is meaningful. The walk
        // reports a missing root as its single `Err` entry, which the
        // inventory records as a hole and then returns an empty tree —
        // so `index build /nonexistent` used to return `Ok(())` having
        // indexed nothing, and the CLI exited 0. Validating the root here
        // is what makes every strategy that walks a project agree on the
        // same answer, instead of each one deciding on its own.
        if !project_dir.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Directory does not exist: {}", project_dir.display()),
            ));
        }

        // The set of files is the inventory's: the one the graph is built
        // from. An index that walks on its own answers "which files?" with
        // a different set and nothing says so.
        let inventory = source_files::inventory(project_dir);
        let mut holes = inventory.coverage_holes();

        for file in inventory.source_files() {
            let path = file.path.as_path();
            let Some(language) = file.language else {
                continue;
            };

            let source = match std::fs::read_to_string(path) {
                Ok(s) => s,
                Err(err) => {
                    // The walk yielded this file and it cannot be read:
                    // what it declares is missing from the index, and the
                    // index says so.
                    holes.push(source_files::unreadable(path, &err));
                    continue;
                }
            };

            let file_path = path.to_string_lossy().to_string();

            self.file_index.entry(file_path.clone()).or_default();

            // The declarations are read the way the product reads the
            // file — its own reader where it has one, the generic
            // reader otherwise — so the names, identities and positions
            // this index answers with are the graph's. A grammar that
            // cannot be loaded and a tree that did not parse are holes
            // with their reason, never a silent absence and never
            // another language's grammar standing in for this one.
            match read_file_declarations(language, &source, &file_path) {
                Ok(symbols) => {
                    for symbol in &symbols {
                        let name_lower = symbol.name().to_lowercase();
                        let location = SymbolLocation::of_symbol(symbol);

                        if let Some(file_names) = self.file_index.get_mut(&file_path)
                            && !file_names.contains(&name_lower)
                        {
                            file_names.push(name_lower.clone());
                        }

                        self.index.entry(name_lower).or_default().push(location);
                    }
                }
                Err(error) => holes.push(SkippedFile {
                    path: file_path,
                    reason: SkipReason::Parse(error.to_string()),
                }),
            }
        }

        self.holes = holes;
        self.sort_locations();

        Ok(())
    }

    /// Builds an index from a list of source content
    ///
    /// This is useful for testing or when you have source content already in memory.
    pub fn build_from_sources<'a, I>(&mut self, sources: I)
    where
        I: IntoIterator<Item = (&'a str, &'a str)>, // (file_path, source)
    {
        for (file_path, source) in sources {
            let language = match Language::from_extension(Path::new(file_path).extension()) {
                Some(lang) => lang,
                None => {
                    self.holes.push(SkippedFile {
                        path: file_path.to_string(),
                        reason: SkipReason::UnsupportedExtension(
                            Path::new(file_path)
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or_default()
                                .to_string(),
                        ),
                    });
                    continue;
                }
            };

            self.file_index.entry(file_path.to_string()).or_default();

            // The same reader, and the same holes, as `build_index`:
            // in-memory sources are read the way the product reads
            // files, so the two builds cannot disagree about what a
            // source declares.
            match read_file_declarations(language, source, file_path) {
                Ok(symbols) => {
                    for symbol in &symbols {
                        let name_lower = symbol.name().to_lowercase();
                        let location = SymbolLocation::of_symbol(symbol);

                        if let Some(file_names) = self.file_index.get_mut(file_path)
                            && !file_names.contains(&name_lower)
                        {
                            file_names.push(name_lower.clone());
                        }

                        self.index.entry(name_lower).or_default().push(location);
                    }
                }
                Err(error) => self.holes.push(SkippedFile {
                    path: file_path.to_string(),
                    reason: SkipReason::Parse(error.to_string()),
                }),
            }
        }

        self.sort_locations();
    }

    /// Puts the index in path order, so it does not answer by arrival order.
    ///
    /// The index used to keep the order the sources arrived in: the order
    /// the walk handed the directory entries back, or the order the caller
    /// listed the sources. An ambiguous name resolves to its first
    /// definition, so the answer depended on the filesystem the tree was
    /// built on. Measured: the same directory of 64 files comes back in
    /// creation order from one volume and in a different order from
    /// another, and the on-demand graph answered the same query with
    /// edges on one machine and without them on the other.
    ///
    /// Sorting by path makes the index a function of the sources alone.
    /// It does not decide which of two same-named definitions is the
    /// right one — it decides that the question has the same answer
    /// everywhere.
    fn sort_locations(&mut self) {
        for locations in self.index.values_mut() {
            locations.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
        }
        for names in self.file_index.values_mut() {
            names.sort();
        }
    }

    /// Finds all locations for a symbol by name.
    ///
    /// The name is compared the way the language of each declaration
    /// reads it: a language that tells `Describe` from `describe` answers
    /// only with the declaration spelled the way the name was spelled, and
    /// a language that folds the case answers with every declaration of
    /// the folded name. The fold is the language's property, not the
    /// index's.
    ///
    /// Returns all symbols if name is empty.
    pub fn find_symbol(&self, name: &str) -> Vec<SymbolLocation> {
        let name_lower = name.to_lowercase();
        if name_lower.is_empty() {
            // Return all indexed symbols
            self.index
                .values()
                .flat_map(|v| v.iter())
                .cloned()
                .collect()
        } else {
            self.index
                .get(&name_lower)
                .map(|locations| {
                    locations
                        .iter()
                        .filter(|location| location.answers_to(name))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        }
    }

    /// Finds all symbols defined in a specific file
    pub fn find_in_file(&self, file_path: &str) -> Vec<&SymbolLocation> {
        let mut results = Vec::new();
        if let Some(names) = self.file_index.get(file_path) {
            for name in names {
                if let Some(locations) = self.index.get(name) {
                    for loc in locations {
                        if loc.file == file_path {
                            results.push(loc);
                        }
                    }
                }
            }
        }
        results.sort_by_key(|l| l.line);
        results
    }

    /// Returns the number of unique symbols in the index
    pub fn symbol_count(&self) -> usize {
        self.index.len()
    }

    /// Returns an iterator over all (name, locations) pairs in the index.
    ///
    /// Useful for converting the lightweight index into other representations
    /// such as a `CallGraph` or for serialization.
    pub fn entries(&self) -> impl Iterator<Item = (&String, &Vec<SymbolLocation>)> {
        self.index.iter()
    }

    /// Returns the total number of symbol locations (including duplicates across files)
    pub fn location_count(&self) -> usize {
        self.index.values().map(|v| v.len()).sum()
    }

    /// Returns an iterator over all symbol names in the index
    pub fn symbols(&self) -> impl Iterator<Item = &str> {
        self.index.keys().map(|k| k.as_str())
    }

    /// Returns an iterator over all (name, locations) pairs in the index
    pub fn all_entries(&self) -> impl Iterator<Item = (&str, &[SymbolLocation])> {
        self.index.iter().map(|(k, v)| (k.as_str(), v.as_slice()))
    }

    /// Clears the index
    pub fn clear(&mut self) {
        self.index.clear();
        self.file_index.clear();
        self.holes.clear();
    }

    /// Inserts a symbol location into the index
    ///
    /// The bucket is the folded name of the declaration, and the
    /// declaration carries its own name: the two come from the same
    /// place, so they cannot disagree about how a symbol is spelled.
    pub fn insert(&mut self, location: SymbolLocation) {
        let name_lower = location.name.to_lowercase();
        let file_path = location.file.clone();
        self.index
            .entry(name_lower.clone())
            .or_default()
            .push(location);
        self.file_index
            .entry(file_path)
            .or_default()
            .push(name_lower);
    }

    /// Returns a mutable reference to the underlying index
    ///
    /// # Safety
    /// This bypasses the encapsulation. Use with care.
    #[allow(dead_code)]
    pub(crate) fn index_mut(&mut self) -> &mut HashMap<String, Vec<SymbolLocation>> {
        &mut self.index
    }
}

impl Default for LightweightIndex {
    fn default() -> Self {
        Self::new()
    }
}

/// What a source-backed declaration search found, what it could not
/// see, and the immutable base the answer is dated with.
///
/// The matches are the only declarations retained: the search reads
/// each selected source once, keeps the declarations that answer to the
/// name, and drops the source before reading the next — no file body
/// outlives its file, and no graph is built to answer. What the search
/// could not cover travels as holes with their reasons, and the base
/// binds the answer to the bytes actually read: an empty `locations`
/// over a tree with holes is "not found in what was read", never "does
/// not exist".
#[derive(Debug, Clone)]
pub struct DeclarationSearch {
    /// The declarations that answer to the searched name, in path
    /// order — the same answer on every disk.
    pub locations: Vec<SymbolLocation>,
    /// The immutable base of the answer: scope, holes, unread
    /// languages and the fingerprint of the bytes that produced the
    /// declarations.
    pub base: DeclarationBase,
}

/// The immutable base of a declaration answer.
///
/// Built while reading the selected sources, once, and never touching
/// the disk again: the manifest hashes the bytes that produced the
/// declarations (or marks a source whose read failed), and the gaps
/// name the unread declaration kinds of the languages the original
/// inventory saw.
#[derive(Debug, Clone)]
pub struct DeclarationBase {
    /// The manifest of the selected sources read by this search, with
    /// the content hash of the bytes actually read for each one.
    pub manifest: FileManifest,
    /// What the search did not cover, with the reason each hole
    /// carries: a declined symlink, a directory it could not open, a
    /// source it could not read, a grammar that is missing, a tree
    /// that did not parse.
    pub holes: Vec<SkippedFile>,
    /// How many selected sources were read for this answer.
    pub files_examined: usize,
    /// How many bytes those sources held: the temporal base of the
    /// answer, tied to the bytes actually examined.
    pub bytes_examined: u64,
    /// The languages, with the declaration kinds the index does not
    /// read, that the original inventory saw. Derived from that
    /// inventory so a negative answer does not walk the tree a second
    /// time.
    pub unindexed_gaps: Vec<String>,
}

/// The languages that declare kinds the symbol index does not read.
///
/// One list, derived from the inventory the route already walked: a
/// negative answer names these gaps so it does not read as a complete
/// absence, without inventing the tree again to find them.
pub fn unindexed_language_gaps(languages: impl IntoIterator<Item = Language>) -> Vec<String> {
    let mut gaps: Vec<String> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for language in languages {
        let kinds = language.unread_class_kinds();
        if kinds.is_empty() || !seen.insert(language.name()) {
            continue;
        }
        gaps.push(format!("{} ({})", language.name(), kinds.join(", ")));
    }
    gaps
}

/// Why a source-backed declaration search did not produce an answer.
#[derive(Debug)]
pub enum DeclarationSearchError {
    /// The tree could not be read as a project.
    Io(std::io::Error),
    /// The work budget stopped the search: the caller withdrew, the
    /// deadline ran out, or an entry, byte or per-file bound was passed.
    Cut(BudgetCut),
}

impl std::fmt::Display for DeclarationSearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Cut(cut) => write!(f, "{cut}"),
        }
    }
}

impl std::error::Error for DeclarationSearchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Cut(_) => None,
        }
    }
}

impl From<std::io::Error> for DeclarationSearchError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<BudgetCut> for DeclarationSearchError {
    fn from(cut: BudgetCut) -> Self {
        Self::Cut(cut)
    }
}

/// Finds the declarations of `name` in a cold tree, from the sources.
///
/// One inventory of the tree, one content read per selected source, and
/// the declarations read the way the product reads them — no call graph
/// is constructed, no call is resolved, and no snapshot is written.
/// Each file's content hash is accumulated during that one read, so the
/// base returned alongside the matches dates the answer with the bytes
/// that produced the declarations; a later edit cannot slip another
/// tree's identity into the answer. A name nobody declares answers
/// empty with the same single pass: the inventory is not repeated to
/// say "nothing".
pub fn find_declarations<P: AsRef<Path>>(
    project_dir: P,
    name: &str,
) -> Result<DeclarationSearch, DeclarationSearchError> {
    find_declarations_within(project_dir, name, &GraphWorkBudget::unbounded())
}

/// [`find_declarations`] within a caller's work budget.
///
/// The budget travels with the request: the walk consults it at every
/// entry, each selected source is charged before its content is reserved,
/// and a file over the per-file bound is refused whole before it is read.
/// A cut returns the cut, never a partial list that could be read as a
/// complete absence: the answer is only assembled from a search that
/// reached its end.
pub fn find_declarations_within<P: AsRef<Path>>(
    project_dir: P,
    name: &str,
    budget: &GraphWorkBudget,
) -> Result<DeclarationSearch, DeclarationSearchError> {
    let project_dir = project_dir.as_ref();
    if !project_dir.is_dir() {
        return Err(DeclarationSearchError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Directory does not exist: {}", project_dir.display()),
        )));
    }
    budget.check(WorkPhase::Inventory)?;
    let inventory = source_files::inventory_within(project_dir, budget)?;
    budget.charge_entries(inventory.files.len() as u64, WorkPhase::Inventory)?;
    let unindexed_gaps =
        unindexed_language_gaps(inventory.source_files().filter_map(|file| file.language));
    let mut holes = inventory.coverage_holes();
    let mut locations = Vec::new();
    let mut files_examined = 0usize;
    let mut bytes_examined = 0u64;
    let mut manifest = FileManifest::new(project_dir.to_path_buf());

    for file in inventory.source_files() {
        let path = file.path.as_path();
        let Some(language) = file.language else {
            continue;
        };
        let file_path = path.to_string_lossy().to_string();
        // The next checkpoint is before this file's content is reserved:
        // no read starts after the withdrawal is recognised, and a file
        // over the per-file bound is refused before its bytes are read.
        budget.check(WorkPhase::Parsing)?;
        budget.charge_file(file.size, &file_path, WorkPhase::Parsing)?;
        let bytes = match source_files::read_content(path) {
            Ok(bytes) => bytes,
            Err(err) => {
                record_manifest_entry(
                    &mut manifest,
                    project_dir,
                    path,
                    file.mtime_millis,
                    UNREADABLE_CONTENT.to_string(),
                );
                holes.push(source_files::unreadable(path, &err));
                continue;
            }
        };
        record_manifest_entry(
            &mut manifest,
            project_dir,
            path,
            file.mtime_millis,
            sha256_hex(&bytes),
        );
        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(error) => {
                let error = std::io::Error::new(std::io::ErrorKind::InvalidData, error);
                holes.push(source_files::unreadable(path, &error));
                continue;
            }
        };
        files_examined += 1;
        crate::application::measure::record_file_read();
        bytes_examined += source.len() as u64;

        match read_file_declarations(language, &source, &file_path) {
            Ok(symbols) => {
                for symbol in &symbols {
                    let location = SymbolLocation::of_symbol(symbol);
                    if location.answers_to(name) {
                        locations.push(location);
                    }
                }
            }
            Err(error) => holes.push(SkippedFile {
                path: file_path,
                reason: SkipReason::Parse(error.to_string()),
            }),
        }
        // `source` drops here, at the end of its file's turn: the
        // search retains matches and bounded coverage, not bodies.
        budget.check(WorkPhase::Parsing)?;
    }

    budget.check(WorkPhase::Parsing)?;
    locations.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
    Ok(DeclarationSearch {
        locations,
        base: DeclarationBase {
            manifest,
            holes,
            files_examined,
            bytes_examined,
            unindexed_gaps,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::value_objects::SymbolKind;

    #[test]
    fn test_lightweight_index_empty() {
        let index = LightweightIndex::new();
        assert!(index.find_symbol("test").is_empty());
        assert_eq!(index.symbol_count(), 0);
    }

    #[test]
    fn test_lightweight_index_build_from_sources() {
        let mut index = LightweightIndex::new();
        index.build_from_sources([(
            "test.py",
            "def hello():\n    pass\n\nclass MyClass:\n    pass\n",
        )]);

        assert_eq!(index.symbol_count(), 2);
        assert!(!index.find_symbol("hello").is_empty());
        assert!(!index.find_symbol("MyClass").is_empty());
        assert!(index.find_symbol("nonexistent").is_empty());
    }

    /// TASK-262 — the comparison is the language's, not the index's.
    ///
    /// Python tells `Hello` from `hello`, so the index answers with the
    /// declaration spelled the way the name was spelled and with nothing
    /// else. A language that folds the case —PHP— answers with every
    /// declaration of the folded name, which is what it always answered.
    ///
    /// The old test pinned the fold as the index's own property: it asked
    /// for `hello` in a Python file and expected the declaration of
    /// `Hello`. That was the defect, not the contract.
    #[test]
    fn the_index_compares_the_names_the_way_the_language_does() {
        let mut index = LightweightIndex::new();
        index.build_from_sources([("test.py", "def Hello():\n    pass\n")]);

        assert!(!index.find_symbol("Hello").is_empty());
        assert!(
            index.find_symbol("hello").is_empty(),
            "Python tells `Hello` from `hello`: the index must not fold the case"
        );
        assert!(
            index.find_symbol("HELLO").is_empty(),
            "Python tells `Hello` from `HELLO`: the index must not fold the case"
        );

        let mut php = LightweightIndex::new();
        php.build_from_sources([(
            "test.php",
            "<?php\nfunction Hello() { return 1; }\nfunction hello() { return 2; }\n",
        )]);

        assert_eq!(
            php.find_symbol("hello").len(),
            2,
            "PHP folds the case: both declarations answer to the folded name"
        );
        assert_eq!(
            php.find_symbol("Hello").len(),
            2,
            "PHP folds the case: both declarations answer to the folded name"
        );
    }

    /// A file whose language the product does not know does not fold: a
    /// name nobody declared in that exact spelling is not a declaration
    /// of another name.
    #[test]
    fn a_file_whose_language_the_product_does_not_know_answers_with_the_exact_spelling() {
        let location = SymbolLocation::new("Hello", "notes.txt", 0, 0, SymbolKind::Function);

        assert!(location.answers_to("Hello"));
        assert!(
            !location.answers_to("hello"),
            "an unknown language does not fold: only the exact spelling answers"
        );
    }

    #[test]
    fn test_lightweight_index_find_in_file() {
        let mut index = LightweightIndex::new();
        index.build_from_sources([("test.py", "def a():\n    pass\ndef b():\n    pass\n")]);

        let in_file = index.find_in_file("test.py");
        assert_eq!(in_file.len(), 2);
        assert_eq!(in_file[0].line, 0); // def a() is on line 0
    }

    #[test]
    fn test_lightweight_index_real_project_benchmark() {
        use std::time::Instant;

        let mut index = LightweightIndex::new();
        let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));

        let start = Instant::now();
        index.build_index(&project_root).unwrap();
        let build_time = start.elapsed();

        println!("[LIGHTWEIGHT INDEX] Built in {} ms", build_time.as_millis());
        println!(
            "[LIGHTWEIGHT INDEX] Total symbols: {}",
            index.symbol_count()
        );
        println!(
            "[LIGHTWEIGHT INDEX] Total locations: {}",
            index.location_count()
        );

        // Find a symbol
        let find_start = Instant::now();
        let results = index.find_symbol("build_project_graph");
        let find_time = find_start.elapsed();

        println!(
            "[LIGHTWEIGHT INDEX] find_symbol('build_project_graph') in {} ms: {} locations",
            find_time.as_millis(),
            results.len()
        );

        // Re-enabled by M0.12 (#[ignore] audit 2026-09-27):
        // light benchmark (~5s on cognicode-core) that exercises the
        // LightweightIndex path end-to-end on real source. Was #[ignore]d
        // under "integration: scans entire project" — but this test is
        // bounded (scans cognicode-core only) and pin the contract that
        // build_index returns a non-empty index that can answer symbol
        // queries for known module-internal symbols. Lesson 79.
        assert!(
            index.symbol_count() > 100,
            "LightweightIndex should index >100 symbols in cognicode-core, got {}",
            index.symbol_count()
        );
        assert!(
            !results.is_empty(),
            "find_symbol('build_project_graph') should return ≥1 location"
        );
    }

    /// FSQ-04 (CGH-313): a file the reader cannot parse leaves a precise
    /// hole in the index, not silence. The declarations of the files that
    /// did parse are still indexed, and the broken file is named with the
    /// parse reason — never read as a file that declares nothing.
    #[test]
    fn a_file_that_does_not_parse_leaves_a_precise_hole_in_the_index() {
        use crate::domain::graph_report::SkipReason;

        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("good.rs"), "fn wanted() {}\n").expect("good.rs");
        std::fs::write(dir.path().join("broken.rs"), "fn broken( {\n").expect("broken.rs");

        let mut index = LightweightIndex::new();
        index.build_index(dir.path()).expect("build_index");

        assert!(
            !index.find_symbol("wanted").is_empty(),
            "the file that parsed still contributes its declarations"
        );
        let hole = index
            .holes()
            .iter()
            .find(|hole| hole.path.ends_with("broken.rs"))
            .expect("the unparseable file is a named hole, not a silent absence");
        assert!(
            matches!(hole.reason, SkipReason::Parse(_)),
            "the hole carries the parse reason: {:?}",
            hole.reason
        );
    }

    /// FSQ-04 (CGH-313): a cold tree answers a declaration lookup from
    /// the sources — one inventory, the declarations read the way the
    /// product reads them, and nothing retained but the matches and
    /// the coverage counts. No graph is built to answer where a
    /// declaration is, and a negative answer is empty over the counts
    /// of what was examined, not over silence about the tree.
    #[test]
    fn a_cold_tree_answers_a_declaration_lookup_from_the_sources() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("journey.go"),
            "package director\n\ntype Journey struct{}\n",
        )
        .expect("journey.go");
        std::fs::write(
            dir.path().join("noise.go"),
            "package director\n\nfunc unrelated() { helper(); helper() }\nfunc helper() {}\n",
        )
        .expect("noise.go");

        let found = find_declarations(dir.path(), "Journey").expect("lookup");
        assert_eq!(
            found.locations.len(),
            1,
            "one Journey is declared: {found:?}"
        );
        assert!(found.locations[0].file.ends_with("journey.go"));
        assert_eq!(found.locations[0].name, "Journey");
        assert_eq!(found.locations[0].line, 2);
        assert!(
            !found.locations[0].id.is_empty(),
            "the match carries the identity its reader gave it"
        );
        assert_eq!(found.base.files_examined, 2, "both sources were examined");
        assert!(
            found.base.bytes_examined > 0,
            "the answer is tied to bytes read"
        );
        assert!(
            found.base.holes.is_empty(),
            "nothing was left out: {:?}",
            found.base.holes
        );

        // Go tells `Journey` from `journey`: the negative answer is
        // empty, with the same examined base — read once, not twice.
        let absent = find_declarations(dir.path(), "journey").expect("lookup");
        assert!(absent.locations.is_empty());
        assert_eq!(absent.base.files_examined, 2);
        assert!(absent.base.holes.is_empty());
    }

    /// FSQ-04 (CGH-313): a declaration is named with the identity its
    /// product reader minted. A Terraform block read generically
    /// would carry a name and identity no tool that asks about
    /// Terraform ever minted; read through the semantic layer, the
    /// source-backed answer and the graph's answer are the same
    /// declaration.
    #[test]
    fn a_terraform_declaration_carries_the_identity_its_reader_minted() {
        use crate::infrastructure::graph::semantic_layer::read_file_facts;
        use crate::infrastructure::parser::Language;

        let dir = tempfile::tempdir().expect("tempdir");
        let source = "resource \"aws_s3_bucket\" \"app_bucket\" {\n}\n";
        std::fs::write(dir.path().join("main.tf"), source).expect("main.tf");

        let graph_facts = read_file_facts(
            Language::Hcl,
            source,
            &dir.path().join("main.tf").to_string_lossy(),
        )
        .expect("the product reader reads the file");
        let minted = graph_facts
            .symbols
            .iter()
            .find(|s| s.kind() == &crate::domain::value_objects::SymbolKind::Declaration)
            .expect("the reader minted a declaration");

        let found = find_declarations(dir.path(), minted.name()).expect("lookup");
        assert_eq!(found.locations.len(), 1, "the block is found: {found:?}");
        assert_eq!(found.locations[0].name, minted.name());
        assert_eq!(
            found.locations[0].id,
            minted.fully_qualified_name(),
            "the source-backed identity is the reader's, not a rebuilt one"
        );
        assert_eq!(found.locations[0].line, minted.location().line());
    }

    /// FSQ-04 (CGH-313): homonyms in different files are all retained,
    /// in path order, and an index that is already built answers a
    /// negative lookup from memory — no second walk, no second read.
    #[test]
    fn homonyms_are_all_retained_and_a_built_index_answers_without_rereading() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("b.rs"), "fn duplicated() {}\n").expect("b.rs");
        std::fs::write(dir.path().join("a.rs"), "fn duplicated() {}\n").expect("a.rs");

        let found = find_declarations(dir.path(), "duplicated").expect("lookup");
        assert_eq!(found.locations.len(), 2, "both homonyms: {found:?}");
        assert!(
            found.locations[0].file.ends_with("a.rs"),
            "path order, not arrival order"
        );
        assert!(found.locations[1].file.ends_with("b.rs"));
        assert_ne!(
            found.locations[0].id, found.locations[1].id,
            "homonyms carry distinct identities"
        );

        let mut index = LightweightIndex::new();
        index.build_index(dir.path()).expect("build_index");
        assert_eq!(index.find_symbol("duplicated").len(), 2);
        assert!(
            index.find_symbol("never_declared").is_empty(),
            "a built index answers the negative from what it holds"
        );
        assert!(index.holes().is_empty());
    }
}
