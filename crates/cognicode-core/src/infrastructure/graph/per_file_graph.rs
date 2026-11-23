//! Per-file graph cache for modular graph construction
//!
//! This module provides a cache that stores a CallGraph per file, allowing
//! for modular graph construction and merging. This is useful when you need
//! to analyze individual files and then combine them into larger graphs.

use crate::application::ingest::types::SemanticOutcome;
use crate::domain::aggregates::call_graph::{CallGraph, SymbolId};
use crate::domain::services::ExtractionContext;
use crate::domain::value_objects::file_time::epoch_seconds;
use crate::domain::value_objects::{
    DependencyType, EdgeWeight, PendingClass, PendingReference, Receiver, RejectedRelation,
    TargetResolution, WalkDecision,
};
use crate::infrastructure::graph::ManifestHole;
use crate::infrastructure::graph::call_ownership::{
    CallJudgment, ScopeVerdict, call_is_owned, judge_call_within_file, resolve_within_file,
};
use crate::infrastructure::graph::package;
use crate::infrastructure::graph::semantic_layer::{
    call_graph_from, semantic_facts, semantic_facts_of,
};
use crate::infrastructure::parser::supertype::{SupertypeSource, declaration_named};
use crate::infrastructure::parser::{Language, TreeSitterParser};
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

// =============================================================================
// PRF F2.W5 — Global symbol index for cross-file call resolution (H-R4-2).
//
// The legacy per-file lookup `name_lower → SymbolId` was correct within a
// single file but dropped edges that crossed files (caller in A, callee in B
// could never resolve because B's symbol was not in A's lookup map). It also
// silently picked the wrong homonym when two files declared the same `name`,
// which is exactly the "edge inventado hacia símbolo homónimo" hazard the
// operator flagged as unacceptable.
//
// `GlobalSymbolIndex` is a project-wide reverse index that the resolver
// queries with scope-aware rules:
//
//   * 1 candidate         → use it (no ambiguity).
//   * All candidates in
//     the caller's file    → use the caller's local one (visibility rule).
//   * Multiple in
//     different files
//     within the same
//     crate root          → use the one whose file shares the caller's
//                            project-root ancestor.
//   * Otherwise            → return None. The edge is HONESTLY DROPPED
//                            rather than invented against a wrong homonym.
//
// The lookup never picks "the last inserted" or "the first inserted"; the
// caller can rely on the rules above for audit. This is the core of the
// "preserve identity and ambiguity" requirement from F2.W5.
// =============================================================================

/// A relation whose far end lives in another file.
///
/// The cross-file buffer holds `(source_id, target_id, weight)` triples
/// whose `SymbolId` endpoints are not yet in `graph`; they must be
/// reconciled into the project-level merged graph after every file's
/// symbols are in place.
///
/// The relation carries the class the reader gave it, like every other
/// relation that travels: the merged graph publishes the class of the
/// edges it holds.
pub type CrossFileEdge = (
    crate::domain::aggregates::call_graph::SymbolId,
    crate::domain::aggregates::call_graph::SymbolId,
    EdgeWeight,
);

/// Result of building a single file's call graph.
///
/// The cross-file buffer holds the relations whose far end lives in another
/// file; the pending buffer holds the references the file states and nobody
/// declared, whose far end is not identified yet. Both are settled once
/// every file of the merge is in place.
pub type BuildFileResult = (CallGraph, Vec<CrossFileEdge>, Vec<PendingReference>);

/// Project-wide symbol index for cross-file call resolution (H-R4-2).
///
/// See module-level doc-comment for the resolution rules.
///
/// `#![allow(dead_code)]` keeps the diagnostic helpers (`candidates`,
/// `len`, `is_empty`) compiled for future test-audit and observability
/// work even though F2.W5's happy path does not exercise them. The
/// non-happy path (dropped edges, ambiguous resolutions) will need
/// them in F3/C3 diagnostics.
#[allow(dead_code)]
pub struct GlobalSymbolIndex {
    /// `name_lower → Vec<SymbolId>` in insertion order. Symbols with the
    /// same name keep their individual `SymbolId` (which is the FQN-based
    /// identity, so duplicates are distinguishable downstream).
    by_name: HashMap<String, Vec<SymbolId>>,
    /// Reverse map so the resolver can read the symbol's file path without
    /// having to walk the source `CallGraph` for every lookup.
    by_id: HashMap<SymbolId, (PathBuf, String)>,
    /// The crates each package pulls from outside the project.
    ///
    /// The manifest is read once per package: the answer is asked once per
    /// call, and the answer does not change while the build runs.
    packages: Mutex<package::Manifests>,
}

impl Default for GlobalSymbolIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl GlobalSymbolIndex {
    pub fn new() -> Self {
        Self {
            by_name: HashMap::new(),
            by_id: HashMap::new(),
            packages: Mutex::new(package::Manifests::default()),
        }
    }

    /// Adds a symbol to the index.
    pub fn insert(&mut self, symbol_id: SymbolId, file: PathBuf, name: &str) {
        let key = name.to_lowercase();
        self.by_name.entry(key).or_default().push(symbol_id.clone());
        self.by_id.insert(symbol_id, (file, name.to_string()));
    }

    /// The candidates of a name, as the language that wrote it reads it.
    ///
    /// The index keys the declarations by the folded name, but the fold is
    /// the language's property and not the index's: a language that tells
    /// `Describe` from `describe` only ever considers the declaration
    /// spelled the way the name was spelled. A language that folds keeps
    /// the whole bucket, which is what it has always answered.
    fn candidates_spelled_as(&self, name: &str, folds_case: bool) -> Vec<SymbolId> {
        let Some(bucket) = self.by_name.get(&name.to_lowercase()) else {
            return Vec::new();
        };
        bucket
            .iter()
            .filter(|id| {
                self.by_id.get(*id).is_some_and(|(_, declared)| {
                    Language::answers_to_in(declared, name, folds_case)
                })
            })
            .cloned()
            .collect()
    }

    /// The candidates of a name that the module of `directory` can see.
    ///
    /// Infrastructure code is scoped by directory, and a module sees only
    /// its own declarations: every directory with declarations in it is a
    /// module with its own namespace, and a parent module hands its values
    /// to a child by filling the child's own variables —never by exposing
    /// its own. A reference in a child that names something the child does
    /// not declare names nothing, and the graph has to say so.
    ///
    /// A declaration of a sibling module is not visible either. Two
    /// modules that happen to declare the same name are two different
    /// things, and a reference that names one of them does not name the
    /// other.
    pub fn candidates_in_module(
        &self,
        name: &str,
        directory: &Path,
        folds_case: bool,
    ) -> Vec<SymbolId> {
        self.candidates_spelled_as(name, folds_case)
            .iter()
            .filter(|id| {
                self.by_id
                    .get(*id)
                    .and_then(|(file, _)| file.parent())
                    .is_some_and(|parent| parent == directory)
            })
            .cloned()
            .collect()
    }

    /// Resolves a callee name to a target, preferring the caller-file
    /// symbol when ambiguity exists.
    ///
    /// The name is the one the call was written with, and the language of
    /// the file that wrote it says whether that spelling folds: a call
    /// written in a language that tells `Describe` from `describe` names
    /// one of them, not both.
    ///
    /// Only [`TargetResolution::Resolved`] names a target. Every other
    /// outcome means the caller MUST drop the edge — an ambiguous call
    /// is never wired to a homonym — but each says a different thing
    /// about why, and that difference is what lets a consumer report a
    /// gap instead of silently shrinking the graph.
    pub fn resolve(&self, name: &str, caller_file: Option<&Path>) -> TargetResolution {
        let candidates = self.candidates_spelled_as(name, Language::folds_case_in(caller_file));
        if candidates.is_empty() {
            return TargetResolution::Unresolved(name.to_string());
        }
        if candidates.len() == 1 {
            return TargetResolution::Resolved(candidates[0].clone());
        }

        // Multiple homonyms. Every refusal below is the SAME fact —
        // "the name exists, the target cannot be proven" — so they all
        // return the one construction that says it.
        let ambiguous = TargetResolution::Ambiguous {
            name: name.to_string(),
            candidates: candidates.clone(),
        };

        // Multiple homonyms. Try to disambiguate by caller-file proximity.
        let Some(caller) = caller_file else {
            // No caller context → nothing to disambiguate with.
            return ambiguous;
        };

        // Rule 1: exact same file path.
        let same_file: Vec<&SymbolId> = candidates
            .iter()
            .filter(|sid| {
                self.by_id
                    .get(*sid)
                    .map(|(p, _)| p == caller)
                    .unwrap_or(false)
            })
            .collect();
        if same_file.len() == 1 {
            return TargetResolution::Resolved(same_file[0].clone());
        }
        if same_file.len() > 1 {
            // Genuine intra-file duplicate (e.g. two `same_name` in
            // `dup.rs` — one top, one inside `inner`). Without module
            // context we cannot pick the right one.
            return ambiguous;
        }

        // Rule 2: shared crate root (first N path components match).
        let in_same_crate: Vec<&SymbolId> = candidates
            .iter()
            .filter(|sid| {
                self.by_id
                    .get(*sid)
                    .map(|(p, _)| shared_crate_root(p, caller).is_some())
                    .unwrap_or(false)
            })
            .collect();
        if in_same_crate.len() == 1 {
            return TargetResolution::Resolved(in_same_crate[0].clone());
        }
        // Multiple symbols across files in the same crate, no
        // further rule applies.
        ambiguous
    }

    /// Whether the project declares a symbol spelled exactly `name`.
    ///
    /// The spelling is the evidence that a capitalised qualifier names a
    /// type the project owns, and the declaration keeps it —unless the
    /// language that wrote the name folds its case, and then the name is
    /// one name whatever it is spelled.
    pub fn declares(&self, name: &str, folds_case: bool) -> bool {
        !self.candidates_spelled_as(name, folds_case).is_empty()
    }

    /// Whether a call is the project's to begin with.
    ///
    /// Two facts say it, and both are asked here so that no route decides
    /// them on its own:
    ///
    /// - A call written `Duration::from_millis(10)` names a method of
    ///   `Duration`. When the project declares no `Duration`, that method is
    ///   not one of the project's, and joining it to the project's own
    ///   `from_millis` would publish the standard library's call count as
    ///   the project's.
    /// - A call written `serde_json::to_value(1)` names a function of the
    ///   crate the package pulls. When the package declares that crate from
    ///   a registry, the call is not the project's, and joining it to the
    ///   project's own `to_value` would publish a dependency's call count
    ///   as the project's.
    ///
    /// A path that starts at a crate of this workspace is the project's:
    /// `cognicode_graph_algos::page_rank` names a crate that lives here,
    /// and the package says so with the path it declares it with.
    ///
    /// This is the rule [`Self::resolve_call`] applies, and it lives here so
    /// that every route which judges a call asks the same question. A route
    /// that writes the rule a second time is a route that answers
    /// differently one day.
    pub fn owns_call(
        &self,
        type_qualifier: Option<&str>,
        path_head: Option<&str>,
        caller_file: Option<&Path>,
        receiver: Option<&Receiver>,
    ) -> bool {
        // The rule answers WHY it refused, and this route only needs to
        // know whether the call is the project's. The motive is kept for
        // the routes that report a refusal.
        matches!(
            self.verdict_of_call(type_qualifier, path_head, caller_file, receiver),
            ScopeVerdict::Owned
        )
    }

    /// What the project could say about a call.
    ///
    /// The same rule [`Self::owns_call`] applies, asked for its answer
    /// instead of for its yes or no: the project holds every declaration
    /// it has, so a call it refuses names a declaration the project does
    /// not have anywhere, and the project PROVES it.
    pub(crate) fn verdict_of_call(
        &self,
        type_qualifier: Option<&str>,
        path_head: Option<&str>,
        caller_file: Option<&Path>,
        receiver: Option<&Receiver>,
    ) -> ScopeVerdict {
        let mut packages = self.packages.lock().unwrap();
        call_is_owned(
            self,
            &mut packages,
            caller_file,
            type_qualifier,
            // The path of the qualifier: the project scope does not judge
            // it — it knows the declarations of the project and not the
            // path a call is written through.
            None,
            // The name the call names: the project index owns nothing that
            // way.
            None,
            path_head,
            receiver,
        )
    }

    /// Resolves a call site's callee, judging its qualifier first.
    ///
    /// A call written `Duration::from_millis(10)` names a method of
    /// `Duration`. When the project declares no `Duration`, that method is
    /// not one of the project's, and joining it to the project's own
    /// `from_millis` would publish the standard library's call count as the
    /// project's. The call is refused the way every name the project does
    /// not declare is refused: `Unresolved`, which the coverage counts and
    /// which leaves no pending reference behind.
    ///
    /// A call with no qualifier to judge (`None`) resolves exactly as
    /// [`Self::resolve`] does. This is the one place the rule lives: every
    /// route that resolves a call site asks here.
    pub fn resolve_call(
        &self,
        name: &str,
        type_qualifier: Option<&str>,
        path_head: Option<&str>,
        caller_file: Option<&Path>,
        receiver: Option<&Receiver>,
    ) -> TargetResolution {
        self.judge_call(name, type_qualifier, path_head, caller_file, receiver)
            .resolution
    }

    /// The judgment of the project about a call.
    ///
    /// The judgment carries the resolution AND the motive of the refusal:
    /// the route that reports the refusals of this scope has to know WHY
    /// the call was refused, and a motive derived again by the route is a
    /// second answer about the same call.
    pub(crate) fn judge_call(
        &self,
        name: &str,
        type_qualifier: Option<&str>,
        path_head: Option<&str>,
        caller_file: Option<&Path>,
        receiver: Option<&Receiver>,
    ) -> CallJudgment {
        let verdict = self.verdict_of_call(type_qualifier, path_head, caller_file, receiver);
        let resolution = match verdict {
            ScopeVerdict::Owned => self.resolve(name, caller_file),
            _ => TargetResolution::Unresolved(name.to_string()),
        };
        // The project's answer about the name the call names. It is asked
        // only when the call names no declaration: a call the project tied
        // to one of its declarations needs no answer.
        let declares_name = match resolution.outcome() {
            Ok(_) => true,
            Err(_) => self.declares(name, Language::folds_case_in(caller_file)),
        };
        CallJudgment {
            resolution,
            verdict,
            declares_name,
        }
    }

    /// Returns the candidate `SymbolId`s for a given name (used by callers
    /// that want to audit ambiguity, e.g. diagnostics or tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn candidates(&self, name_lower: &str) -> &[SymbolId] {
        self.by_name
            .get(name_lower)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Total number of symbols registered.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

/// The declarations of a set of files, as the resolver reads them.
///
/// One owner: every route that judges a call against the project's
/// declarations asks this index, so a call is judged the same way wherever
/// it is judged. Two constructors would be two answers.
pub fn build_global_index(file_paths: &[&Path]) -> GlobalSymbolIndex {
    let sources: Vec<(&Path, String)> = file_paths
        .iter()
        .filter_map(|path| {
            let source = std::fs::read_to_string(path).ok()?;
            Some((*path, source))
        })
        .collect();
    build_global_index_from_sources(
        sources
            .iter()
            .map(|(path, source)| (*path, source.as_str())),
    )
}

/// The declarations of a set of sources, as the resolver reads them.
///
/// PRF F2.W5 — H-R4-2: this is the global lookup that lets the resolver
/// find callees across files. Failures to parse or read individual files
/// are silently skipped here; their absence is surfaced separately by
/// `merge_with_report` (R3 from F2.W2).
/// The index keys the declarations by the lowercased name, and the
/// resolution reads the fold the way the language that wrote the call
/// reads it: a language that tells the case apart does not fold.
pub fn build_global_index_from_sources<'a, P, I>(sources: I) -> GlobalSymbolIndex
where
    P: AsRef<Path> + Copy,
    I: IntoIterator<Item = (P, &'a str)>,
{
    let mut idx = GlobalSymbolIndex::new();
    for (path, source) in sources {
        let path = path.as_ref();
        let language = match Language::from_path(path) {
            Some(l) => l,
            None => continue,
        };
        // A language with a semantic layer names its declarations the
        // way its reader named them, and those declarations are the ones
        // a reference written in another file can point at. The index
        // takes them from the same reader the graph takes them from:
        // indexing the generic symbols of the same file would be a
        // second authority saying something else.
        if crate::infrastructure::parser::language_config::LanguageConfig::for_language(language)
            .semantic_handler
            .is_some()
        {
            if let SemanticOutcome::Handled(facts) =
                semantic_facts(language, source, &path.to_string_lossy())
            {
                for symbol in facts.symbols {
                    let sid = SymbolId::new(symbol.fully_qualified_name());
                    idx.insert(sid, path.to_path_buf(), symbol.name());
                }
            }
            // A file whose reader fell over is not in the index, and the
            // reason it is missing is the one the same file's own graph
            // records: the file was not read.
            continue;
        }
        let parser = match TreeSitterParser::new(language) {
            Ok(p) => p,
            Err(_) => continue,
        };
        let tree = match parser.parse_tree(source) {
            Ok(t) => t,
            Err(_) => continue,
        };
        // A file with parse errors stays in the index with what parsed:
        // its own graph keeps the same symbols, and the two must agree.
        // The tree is already built, and the symbols are read from it:
        // asking the parser to parse the file again would cost a second
        // tree to learn what the first one already holds.
        let symbols = match parser.find_all_symbols_in_tree(&tree, source, &path.to_string_lossy())
        {
            Ok(s) => s,
            Err(_) => continue,
        };
        for symbol in symbols {
            // A declaration (a Jenkins stage) is run, never called.
            if symbol.kind() == &crate::domain::value_objects::SymbolKind::Declaration {
                continue;
            }
            let sid = SymbolId::new(symbol.fully_qualified_name());
            idx.insert(sid, path.to_path_buf(), symbol.name());
        }
    }
    idx
}

/// Shared crate root = the longest common path prefix between two files
/// (or `None` when they share no path components, which is the case for
/// files in completely different trees).
fn shared_crate_root(a: &Path, b: &Path) -> Option<PathBuf> {
    let a: Vec<_> = a.components().collect();
    let b: Vec<_> = b.components().collect();
    let mut common = 0usize;
    while common < a.len() && common < b.len() && a[common] == b[common] {
        common += 1;
    }
    if common == 0 {
        None
    } else {
        Some(a[..common].iter().collect())
    }
}

/// Cache entry for per-file graphs
struct FileGraphCacheEntry {
    /// The call graph for this file
    graph: CallGraph,
    /// The references this file states and nobody declared.
    ///
    /// They travel with the graph: a cache hit that served the graph and
    /// dropped these would answer "complete" about a file whose
    /// references are not tied.
    pending: Vec<PendingReference>,
    /// Whether this entry is valid
    valid: bool,
    /// Last-modified time of the source file at cache time (seconds since
    /// UNIX epoch). Cheap signal: catches the common case of an editor
    /// saving the file. **Not authoritative**: a same-content rewrite with
    /// identical mtime+size (e.g. `git checkout` of an unchanged-size
    /// blob, or an editor that pads to the same length) keeps the mtime
    /// and would, on its own, serve a stale graph. The `content_hash`
    /// below is the authoritative bytes-identity check.
    ///
    /// `None` when the filesystem did not report a time. A `None` here is
    /// the absence of a signal, not "written at the epoch": the bytes
    /// identity check below is what decides.
    mtime_secs: Option<i64>,
    /// Size of the source file in bytes at cache time. Secondary cheap
    /// signal: combined with `mtime_secs`, narrows the false-positive
    /// surface. Still not authoritative for the same reason as
    /// `mtime_secs` — a content edit at the same byte length keeps the
    /// size unchanged.
    size: Option<u64>,
    /// 64-bit hash of the source file's bytes at cache time. **The
    /// authoritative bytes-identity check.** Required by the H0.1 spec
    /// (`PerFileGraphCache::merge_with_report: no usar get_cached() sin
    /// validar entry.valid, identidad de bytes y ruta`): a file whose
    /// content was rewritten but whose mtime+size did not change must
    /// still produce a cache miss. The H0.5 acceptance law
    /// (`editar bytes con mtime/tamaño iguales ⇒ cambia el resultado`)
    /// is the test that pins this field.
    content_hash: Option<u64>,
}

/// Per-file graph cache that stores CallGraph per file
///
/// This cache allows for modular graph construction where each file's
/// call graph is built independently and can be merged on demand.
pub struct PerFileGraphCache {
    /// Map from file path to cached graph
    cache: RwLock<HashMap<String, FileGraphCacheEntry>>,
    /// Project directory for relative paths
    project_dir: Option<String>,
    /// What the manifests of the project declare, read once each.
    ///
    /// The route that builds a file without a project-wide index still has
    /// to judge the crates the file's package pulls, and the manifest of a
    /// package is one reading: reading it again for every file of the
    /// package is the cost this cache takes away.
    packages: Mutex<package::Manifests>,
}

impl PerFileGraphCache {
    /// Creates a new empty PerFileGraphCache
    pub fn new() -> Self {
        Self {
            cache: RwLock::new(HashMap::new()),
            project_dir: None,
            packages: Mutex::new(package::Manifests::default()),
        }
    }

    /// Creates a new PerFileGraphCache with a project directory
    pub fn with_project_dir(project_dir: impl Into<String>) -> Self {
        Self {
            cache: RwLock::new(HashMap::new()),
            project_dir: Some(project_dir.into()),
            packages: Mutex::new(package::Manifests::default()),
        }
    }

    /// Gets the graph for a file, building it if needed, **with the
    /// references the file states and nobody declared**.
    ///
    /// If the file has already been parsed and cached AND its filesystem
    /// fingerprint (mtime + size + content hash) matches what was
    /// recorded at cache time, the cached graph is returned. Otherwise
    /// the file is re-parsed and the cache entry is refreshed.
    ///
    /// The mtime+size signals are cheap (one syscall) and catch the
    /// common case of an editor saving the file. The content hash is
    /// authoritative: it catches the case where the file's bytes were
    /// rewritten but mtime+size did not change (e.g. `git checkout` of
    /// an unchanged-size blob, an editor that rewrites in place, or
    /// `cp -p` of an identical-length file). H0.1 / H0.5 require that
    /// case to invalidate the cache, not serve a stale graph.
    ///
    /// The references travel with the graph because the graph alone does
    /// not say them: a file that states a relation nobody declares is a
    /// fact about what the file says, and a consumer that gets the graph
    /// without them answers "this file states nothing" about a file that
    /// states plenty.
    pub fn get_or_build(
        &self,
        file_path: &Path,
    ) -> std::io::Result<(Arc<CallGraph>, Vec<PendingReference>)> {
        let path_str = file_path.to_string_lossy().to_string();

        // Snapshot the file fingerprint (mtime + size + content hash)
        // once, so the read-cache and write-cache branches agree on what
        // we observed. The content hash is the authoritative check;
        // mtime+size are the cheap early-out.
        let fingerprint = file_fingerprint(file_path);

        // Check cache first
        {
            let cache = self.cache.read().unwrap();
            if let Some(entry) = cache.get(&path_str)
                && entry.valid
                && entry.mtime_secs == fingerprint.as_ref().map(|f| f.mtime_secs)
                && entry.size == fingerprint.as_ref().map(|f| f.size)
                && entry.content_hash == fingerprint.as_ref().map(|f| f.content_hash)
            {
                return Ok((Arc::new(entry.graph.clone()), entry.pending.clone()));
            }
        }

        // Build the graph for this file (no global index: per-file resolution only)
        let (graph, _cross_file, pending) = self.build_file_graph(&path_str, None)?;

        // Cache it
        {
            let mut cache = self.cache.write().unwrap();
            cache.insert(
                path_str,
                FileGraphCacheEntry {
                    graph: graph.clone(),
                    pending: pending.clone(),
                    valid: true,
                    mtime_secs: fingerprint.as_ref().map(|f| f.mtime_secs),
                    size: fingerprint.as_ref().map(|f| f.size),
                    content_hash: fingerprint.as_ref().map(|f| f.content_hash),
                },
            );
        }

        Ok((Arc::new(graph), pending))
    }

    /// Gets a cached graph without building if missing
    ///
    /// Returns `None` when the entry is absent OR has been invalidated
    /// (`entry.valid == false`). Callers that need a guaranteed-fresh
    /// graph should use [`PerFileGraphCache::get_or_build`].
    pub fn get_cached(&self, file_path: &Path) -> Option<(Arc<CallGraph>, Vec<PendingReference>)> {
        let path_str = file_path.to_string_lossy().to_string();
        let cache = self.cache.read().unwrap();
        cache
            .get(&path_str)
            .filter(|entry| entry.valid)
            .map(|entry| (Arc::new(entry.graph.clone()), entry.pending.clone()))
    }

    /// Invalidates the cache entry for a specific file
    pub fn invalidate(&self, file_path: &Path) {
        let path_str = file_path.to_string_lossy().to_string();
        if let Ok(mut cache) = self.cache.write()
            && let Some(entry) = cache.get_mut(&path_str)
        {
            entry.valid = false;
        }
    }

    /// Clears all cached entries
    pub fn clear(&self) {
        if let Ok(mut cache) = self.cache.write() {
            cache.clear();
        }
    }

    /// Clears all cached entries and marks them as needing rebuild
    pub fn clear_all(&self) {
        if let Ok(mut cache) = self.cache.write() {
            for entry in cache.values_mut() {
                entry.valid = false;
            }
        }
    }

    /// Merges multiple file graphs into a single graph
    ///
    /// Takes a list of file paths and returns a merged CallGraph containing
    /// all symbols and dependencies from all the files.
    ///
    /// **Note:** Files that cannot be read or parsed are silently dropped;
    /// the resulting graph may be incomplete without indication. Prefer
    /// `PerFileGraphCache::merge_with_report` when callers need to know
    /// whether coverage is complete or partial.
    pub fn merge(&self, file_paths: &[&Path]) -> CallGraph {
        self.merge_with_report(file_paths).graph
    }

    /// Merges multiple file graphs into a single graph and reports which
    /// files were skipped (and why).
    ///
    /// This is the explicit, non-silent counterpart of `merge`. The
    /// returned [`BuildReport`] tells the caller:
    ///   - whether the resulting graph represents **Complete**, **Partial**,
    ///     or **Failed** coverage of `file_paths`;
    ///   - which specific files were skipped and the reason (read failure,
    ///     parse failure, unsupported extension, or other I/O error).
    ///
    /// Callers should treat a `Partial` result as a valid but incomplete
    /// outcome and surface the skipped list to the user, not as a clean
    /// "no findings" conclusion.
    pub fn merge_with_report(&self, file_paths: &[&Path]) -> BuildReport {
        // PRF F2.W5 — H-R4-2: build a project-wide symbol index BEFORE
        // resolving any call edges. This is the global lookup that lets
        // `caller → callee` work across files. Without it, the per-file
        // map inside `build_file_graph` drops every cross-file edge.
        let global_index = build_global_index(file_paths);

        let mut merged = CallGraph::new();
        let mut skipped: Vec<SkippedFile> = Vec::new();
        // The relations the merged graph refused to take. They are holes
        // in what the merge knows, and a hole nobody names is a relation
        // the graph does not have and nobody was told about.
        let mut rejected: Vec<RejectedRelation> = Vec::new();
        // Cross-file edges collected per file, to be reconciled into the
        // merged graph once every file's symbols are in place.
        let mut pending_cross_file_edges: Vec<CrossFileEdge> = Vec::new();
        // The references the files state and nobody declared. They are not
        // edges yet: the merge may still be able to tie them to a declaration
        // in another of the merged files.
        let mut pending_references: Vec<PendingReference> = Vec::new();

        for path in file_paths {
            let path_str = path.to_string_lossy().to_string();

            // Get from cache or build. Cache hit does not produce skipped
            // entries; only actual build failures do.
            let built: Result<(BuildFileResult, bool), std::io::Error> = match self.get_cached(path)
            {
                Some((graph, pending)) => Ok((((*graph).clone(), Vec::new(), pending), false)),
                None => self.build_file_graph_partial(&path_str, Some(&global_index)),
            };
            let ((graph, cross_file, pending), has_syntax_errors) = match built {
                Ok(parts) => parts,
                Err(e) => {
                    skipped.push(SkippedFile {
                        path: path_str,
                        reason: classify_io_error(&e),
                    });
                    continue;
                }
            };
            // The file is merged with what parsed, and named as partial: the
            // declarations beside its errors are real, the ones inside them
            // are not in the graph.
            if has_syntax_errors {
                skipped.push(SkippedFile {
                    path: path_str.clone(),
                    reason: SkipReason::Parse(format!("Syntax errors in {path_str}")),
                });
            }
            for symbol in graph.symbols() {
                // Fusionar no renombra. La identidad de un símbolo es su
                // nombre completo, y una declaración que vino de un handler
                // —`tf:{fichero}:{bloque}`, `ansible:{fichero}:play:{nombre}`—
                // tiene un nombre que no se deduce del fichero y del
                // símbolo. Reconstruirlo aquí lo convertía en uno del
                // camino genérico, y el producto lo pedía por el nombre que
                // su handler le había dado.
                merged.add_symbol(symbol.clone());
            }

            // Merge edges
            //
            // The relations of this file are collected first and offered
            // to the merged graph afterwards: the merged graph is the one
            // that decides whether it takes them, and a relation it
            // refuses is named instead of lost.
            let mut file_relations: Vec<(SymbolId, SymbolId, EdgeWeight)> = Vec::new();
            for (source_id, target_id, dep_type, provenance, confidence) in
                graph.all_dependencies_with_metadata()
            {
                let source_symbol = graph.get_symbol(source_id);
                let target_symbol = graph.get_symbol(target_id);

                if let (Some(src), Some(tgt)) = (source_symbol, target_symbol) {
                    let new_source_id = crate::domain::aggregates::call_graph::SymbolId::new(
                        src.fully_qualified_name(),
                    );
                    let new_target_id = crate::domain::aggregates::call_graph::SymbolId::new(
                        tgt.fully_qualified_name(),
                    );
                    // The class the file's graph gave the edge travels with
                    // it: the merged graph publishes the class, and a
                    // relation the reader only recognised must not arrive
                    // there as one read out of code.
                    file_relations.push((
                        new_source_id,
                        new_target_id,
                        EdgeWeight::new(
                            *dep_type,
                            ExtractionContext::from_provenance(provenance, confidence),
                        ),
                    ));
                }
            }
            rejected.extend(crate::domain::services::attach_relations(
                |source, target, weight| {
                    merged.add_dependency_with_provenance(
                        source,
                        target,
                        weight.kind,
                        weight.context,
                    )
                },
                file_relations,
            ));

            // Cross-file edges discovered while building this file are
            // deferred: their endpoints must exist in `merged` before
            // `add_dependency` can accept them, and that only becomes
            // true after this whole loop has run.
            pending_cross_file_edges.extend(cross_file);
            pending_references.extend(pending);
        }

        // Reconcile cross-file edges now that every file's symbols have
        // been merged. `merged` already contains all SymbolIds, so
        // `add_dependency` should accept every cross-file edge whose
        // resolution was unambiguous.
        //
        // A relation it refuses is a hole in the graph, and the hole is
        // named: a relation nobody names is a relation the graph does
        // not have.
        let cross_file_relations: Vec<(SymbolId, SymbolId, EdgeWeight)> =
            pending_cross_file_edges.into_iter().collect();
        rejected.extend(crate::domain::services::attach_relations(
            |source, target, weight| {
                merged.add_dependency_with_provenance(source, target, weight.kind, weight.context)
            },
            cross_file_relations,
        ));

        // The references that could not be tied to a declaration are looked
        // up once every file of the merge is known: the declaration they
        // name may live in another of the merged files. What the lookup
        // proves becomes a relation; what it cannot prove stays pending and
        // says why.
        let resolution = crate::infrastructure::graph::pending::resolve_pending_references(
            pending_references,
            &global_index,
        );
        rejected.extend(crate::domain::services::attach_relations(
            |source, target, weight| {
                merged.add_dependency_with_provenance(source, target, weight.kind, weight.context)
            },
            resolution.proven.iter().cloned(),
        ));

        // The manifests that could not be judged are holes of this
        // coverage: the call written through a crate the package pulls was
        // not judged, and the edge it may hold stays in the graph. The two
        // routes that judge keep their own reading of the manifests, so the
        // list is asked of both and joined by the manifest it names: one
        // manifest, one hole.
        let mut manifest_holes: BTreeMap<PathBuf, ManifestHole> = BTreeMap::new();
        for (manifest, hole) in self.packages.lock().unwrap().holes() {
            manifest_holes.insert(manifest.clone(), hole.clone());
        }
        for (manifest, hole) in global_index.packages.lock().unwrap().holes() {
            manifest_holes
                .entry(manifest.clone())
                .or_insert_with(|| hole.clone());
        }
        for (manifest, hole) in manifest_holes {
            skipped.push(SkippedFile {
                path: manifest.to_string_lossy().into_owned(),
                reason: SkipReason::Manifest {
                    package: package_of(&manifest, self.project_dir.as_deref()),
                    hole,
                },
            });
        }

        let status = if skipped.is_empty() && resolution.pending.is_empty() && rejected.is_empty() {
            BuildStatus::Complete
        } else {
            BuildStatus::Partial {
                skipped,
                pending: resolution.pending,
                rejected,
            }
        };

        BuildReport {
            graph: merged,
            status,
        }
    }

    /// Merges all cached file graphs into a single graph
    ///
    /// Only includes files that have been cached and are valid.
    pub fn merge_all(&self) -> CallGraph {
        let paths: Vec<String> = {
            let cache = self.cache.read().unwrap();
            cache
                .iter()
                .filter(|(_, entry)| entry.valid)
                .map(|(path, _)| path.clone())
                .collect()
        };

        let path_refs: Vec<&Path> = paths.iter().map(Path::new).collect();
        self.merge(&path_refs)
    }

    /// Builds a call graph for a single file.
    ///
    /// `global_index` is optional: when `Some`, cross-file call edges are
    /// resolved against the project-wide [`GlobalSymbolIndex`] using
    /// scope-aware rules (caller file first, then crate root). When
    /// `None`, the legacy per-file lookup is used and cross-file edges are
    /// simply lost (pre-F2.W5 behaviour). Pre-existing callers that only
    /// know one file at a time keep working unchanged.
    fn build_file_graph(
        &self,
        file_path: &str,
        global_index: Option<&GlobalSymbolIndex>,
    ) -> std::io::Result<BuildFileResult> {
        let language = Language::from_path(Path::new(file_path)).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Unsupported file type: {}", file_path),
            )
        })?;
        let config =
            crate::infrastructure::parser::language_config::LanguageConfig::for_language(language);
        self.build_file_graph_reading(file_path, global_index, config)
    }

    /// [`Self::build_file_graph`] that keeps the valid subtrees of a file
    /// with syntax errors and says it had them.
    fn build_file_graph_partial(
        &self,
        file_path: &str,
        global_index: Option<&GlobalSymbolIndex>,
    ) -> std::io::Result<(BuildFileResult, bool)> {
        let language = Language::from_path(Path::new(file_path)).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Unsupported file type: {}", file_path),
            )
        })?;
        let config =
            crate::infrastructure::parser::language_config::LanguageConfig::for_language(language);
        self.build_file_graph_tolerant(file_path, global_index, config)
    }

    /// Builds the graph of one file, read by the reader it is handed.
    ///
    /// The reader is a parameter because the reader is what decides what the
    /// file means, and a caller that holds one must be able to hand it over.
    fn build_file_graph_reading(
        &self,
        file_path: &str,
        global_index: Option<&GlobalSymbolIndex>,
        config: &crate::infrastructure::parser::language_config::LanguageConfig,
    ) -> std::io::Result<BuildFileResult> {
        let (built, has_syntax_errors) =
            self.build_file_graph_tolerant(file_path, global_index, config)?;
        if has_syntax_errors {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Syntax errors in {}", file_path),
            ));
        }
        Ok(built)
    }

    /// Builds the graph of one file and keeps what parsed, even when the
    /// file has syntax errors.
    ///
    /// The flag says whether the tree held error nodes. Tree-sitter recovers
    /// around an error, so the subtrees beside it are real declarations; the
    /// caller decides what the flag means (the merge reports the file as
    /// partial, the strict route refuses it).
    fn build_file_graph_tolerant(
        &self,
        file_path: &str,
        global_index: Option<&GlobalSymbolIndex>,
        config: &crate::infrastructure::parser::language_config::LanguageConfig,
    ) -> std::io::Result<(BuildFileResult, bool)> {
        let source = std::fs::read_to_string(file_path)?;
        let language = config.language;

        // The semantic layer leads when the language declares one. Its
        // edges stay inside the file, so `cross_file_edges` is empty by
        // construction and the global index stays out of it. The references
        // it could not tie travel with the file: the merge may still be able
        // to tie them to a declaration in another of the merged files.
        match semantic_facts_of(config, &source, file_path) {
            SemanticOutcome::Handled(facts) => {
                return Ok(((call_graph_from(&facts), Vec::new(), facts.pending), false));
            }
            // The reader does not apply to this file: the generic reader
            // answers it.
            SemanticOutcome::NotApplicable => {}
            // The reader fell over. The file was not read, and the reason
            // why is the reader's own: a file that was not read is a hole
            // in the coverage, and the report says so instead of publishing
            // whatever the generic reader made of it.
            SemanticOutcome::Failed(cause) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("{file_path}: {cause}"),
                ));
            }
        }

        let parser =
            TreeSitterParser::new(language).map_err(|e| std::io::Error::other(e.to_string()))?;

        // A tree with error nodes is syntactically invalid. What parsed
        // beside the error is kept, and the flag tells the caller the
        // coverage of this file is partial: an empty graph would
        // mis-represent it, and a complete one would lie.
        let tree = parser
            .parse_tree(&source)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let has_syntax_errors = TreeSitterParser::has_error_nodes(&tree);

        let symbols = parser
            .find_all_symbols_in_tree(&tree, &source, file_path)
            .map_err(|e| std::io::Error::other(e.to_string()))?;

        // The calls travel as the reader saw them: the file they are
        // written in is what lets the resolver apply the scope-aware
        // rules, and the line is what lets a refusal be pointed at.
        let calls = parser
            .find_call_sites_in_tree(&tree, &source, file_path)
            .map_err(|e| std::io::Error::other(e.to_string()))?;

        // The names the file's impls declare, and the owner of each one.
        //
        // A file that implements `Widget` owns the calls written
        // `Widget::new`, even when it does not declare `Widget`: the type
        // lives in another file and the impl is here. Without this the file
        // route judges the qualifier against the declarations of the file,
        // the file does not declare `Widget`, and the call is read as
        // somebody else's — while the route with the project index keeps it,
        // because the project declares the type.
        //
        // The owner keeps the path it is written with, so the ownership is
        // the ownership of a TYPE: the file that implements `a::Widget`
        // owns the calls written `a::Widget::new` and not the ones written
        // `b::Widget::new`, where `b::Widget` is another type that has the
        // same name. The path of the call's qualifier travels with the call
        // site, and the two are compared when the call is judged.
        //
        // Only the route that judges the file asks for it. With a project
        // index the scope is the project, and the project knows what every
        // file declares: walking the tree again to find an answer nobody
        // reads is a cost every file of the project would pay. The imports
        // the owners are resolved through are read here and nowhere else,
        // for the same reason.
        let impl_owners =
            if global_index.is_none() && calls.iter().any(|call| call.type_qualifier.is_some()) {
                crate::infrastructure::parser::naming::impl_item_owners_in(
                    tree.root_node(),
                    source.as_bytes(),
                )
            } else {
                HashMap::new()
            };

        // The crates the file's own package pulls from outside the project:
        // a call written through one of them is not the project's, and the
        // package that writes the call is the one that says. The manifest
        // is read once for the package and kept, and only a file a manifest
        // governs is judged by one.
        //
        // The rule is the one the index applies, and it is asked in the same
        // place: `call_is_owned` reads the two facts, whatever the scope is.

        let mut graph = CallGraph::new();
        // H4.3 — multimap keyed by lowercase name. A single-symbol
        // map overwrote homonyms (e.g. `Foo` then `foo` both
        // lowercased to `foo`): the second insert clobbered the
        // first, and a call site that should be observed as
        // "ambiguous, no edge" was silently resolved to whichever
        // symbol the parser inserted last. A list-valued entry
        // makes the homonym visible: a call site with a single
        // candidate resolves; with multiple candidates drops
        // (H4: "llamadas ambiguas quedan observadas sin una
        // dependencia falsa").
        let mut name_to_symbol: HashMap<
            String,
            Vec<crate::domain::aggregates::call_graph::SymbolId>,
        > = HashMap::new();

        // Add symbols to graph
        for symbol in &symbols {
            let symbol_id = graph.add_symbol(symbol.clone());
            if symbol.kind() == &crate::domain::value_objects::SymbolKind::Declaration {
                continue;
            }
            name_to_symbol
                .entry(symbol.name().to_lowercase())
                .or_default()
                .push(symbol_id);
        }

        // Add call relationships.
        //
        // The resolution has ONE owner, and it is the same one the
        // project-wide route uses: the scope-aware rules of the global
        // index. Two routes that answer differently about the same call
        // would be two graphs, and the corpus of the Kotlin/Java contract
        // is exactly where that difference would show.
        //
        //   * If the caller and the callee belong to this file, the edge
        //     is intra-file and the graph can hold it.
        //
        //   * If the caller is in this file but the callee resolves to
        //     a `SymbolId` in another file, the edge is CROSS-FILE.
        //     `CallGraph::add_dependency` rejects edges whose endpoints
        //     are not in `self.symbols`, so we CANNOT add it here — the
        //     `graph` only knows about this file's symbols. We stash it
        //     in `cross_file_edges` and let `merge_with_report` reconcile
        //     it after every file has been merged into the project graph
        //     (where both endpoints exist by construction).
        //
        //   * A call the resolver refuses does not become an edge: an
        //     ambiguous call is not a call to any of the candidates, and
        //     inventing one is exactly what the graph must not do. It
        //     leaves a reference behind instead, and the domain owns the
        //     rule that says which refusals are holes.
        let caller_path = Path::new(file_path);
        let mut cross_file_edges: Vec<CrossFileEdge> = Vec::new();
        // The refusals that are holes in what the graph knows: the calls
        // whose name the project declares and cannot tie to one of its
        // declarations.
        let mut pending: Vec<PendingReference> = Vec::new();

        for site in calls {
            // With a project-wide index the scope is the project; without
            // one the file IS the scope, and the file's own multimap
            // answers — a name declared once names its declaration, a
            // name declared several times is ambiguous, and a name the
            // file does not declare names nothing here.
            let qualifier = site.type_qualifier.as_deref();
            let head = site.path_head.as_deref();
            let receiver = site.receiver.as_ref();
            // The judgment carries the motive of a refusal: the route
            // reports the refusals, and a refusal the scope could not prove
            // is a hole while a refusal the scope proved is somebody else's
            // call. The route asks the judgment; it does not derive the
            // motive again.
            let judgment = match global_index {
                Some(index) => {
                    index.judge_call(&site.target, qualifier, head, Some(caller_path), receiver)
                }
                None => {
                    let mut packages = self.packages.lock().unwrap();
                    judge_call_within_file(
                        &site,
                        &mut packages,
                        &name_to_symbol,
                        &graph,
                        &impl_owners,
                    )
                }
            };

            match judgment.resolution.outcome() {
                Ok(callee_id) => {
                    if graph.get_symbol(&callee_id).is_some() {
                        // The caller and the callee are symbols of this
                        // file, and they are in the graph.
                        // The class the reader gave the call travels with
                        // the edge: the graph publishes it.
                        let attached = graph.add_dependency_with_provenance(
                            &site.source,
                            &callee_id,
                            DependencyType::Calls,
                            site.extraction_context,
                        );
                        debug_assert!(
                            attached.is_ok(),
                            "the file graph holds both ends of the edge: {attached:?}"
                        );
                    } else {
                        // The far end lives in another file: the merged
                        // graph is the one that can hold the edge.
                        cross_file_edges.push((
                            site.source.clone(),
                            callee_id,
                            EdgeWeight::new(DependencyType::Calls, site.extraction_context),
                        ));
                    }
                }
                Err(class) => {
                    // The refusal leaves a reference behind when it is a
                    // hole in what the graph knows. Whether it is one is
                    // the domain's rule, and it lives in one place; what
                    // the scope could say about the call is the
                    // judgment's, and the judgment travels with the
                    // refusal because the two scopes do not know the same
                    // thing.
                    if let Some(reference) =
                        PendingReference::of_call(&site, class, judgment.answer())
                    {
                        pending.push(reference);
                    }
                }
            }
        }

        // The parents a declaration names. The walker of the language owns
        // what a parent is; the resolution is the one the calls use, so a
        // name two declarations share is a hole and not an edge.
        if let Some(walker) = config.type_ref_walker {
            for site in parser.find_supertype_sites_in_tree(&tree, &source, file_path, walker) {
                // The declaration that owns the relation: the node the
                // walker read, or the type it named — Rust's `impl Trait
                // for Type` names the trait in a block that declares
                // nothing, so the relation belongs to the type.
                let source_id = match &site.source {
                    SupertypeSource::Declaration(id) => id.clone(),
                    SupertypeSource::Named(owner) => {
                        match declaration_named(&symbols, owner, language.folds_case()) {
                            Some(id) => id,
                            None => match global_index {
                                Some(index) => {
                                    match index.resolve(owner, Some(caller_path)).outcome() {
                                        Ok(id) => id,
                                        Err(_) => continue,
                                    }
                                }
                                None => continue,
                            },
                        }
                    }
                };
                let parent_name = site.parent;
                let line = site.line;
                let resolution = match global_index {
                    Some(index) => index.resolve(&parent_name, Some(caller_path)),
                    None => resolve_within_file(
                        &parent_name,
                        &name_to_symbol,
                        &graph,
                        language.folds_case(),
                    ),
                };
                match resolution.outcome() {
                    Ok(parent_id) if parent_id == source_id => {}
                    Ok(parent_id) => {
                        if graph.get_symbol(&parent_id).is_some() {
                            // A parent the file names is a relation read
                            // out of the code.
                            let attached = graph.add_dependency_with_provenance(
                                &source_id,
                                &parent_id,
                                DependencyType::Inherits,
                                ExtractionContext::DirectExtraction,
                            );
                            debug_assert!(
                                attached.is_ok(),
                                "the file graph holds both ends of the edge: {attached:?}"
                            );
                        } else {
                            cross_file_edges.push((
                                source_id,
                                parent_id,
                                EdgeWeight::direct(DependencyType::Inherits),
                            ));
                        }
                    }
                    Err(PendingClass::Ambiguous { candidates }) => pending.push(PendingReference {
                        origin_file: file_path.to_string(),
                        origin_line: Some(line),
                        source: source_id,
                        target: parent_name,
                        kind: DependencyType::Inherits,
                        class: PendingClass::Ambiguous { candidates },
                    }),
                    Err(PendingClass::Unresolved) => {}
                }
            }
        }

        Ok(((graph, cross_file_edges, pending), has_syntax_errors))
    }

    /// Returns the number of cached files
    pub fn cached_file_count(&self) -> usize {
        let cache = self.cache.read().unwrap();
        cache.len()
    }

    /// Returns the number of valid (non-stale) cached entries
    pub fn valid_entry_count(&self) -> usize {
        let cache = self.cache.read().unwrap();
        cache.values().filter(|e| e.valid).count()
    }
}

impl Default for PerFileGraphCache {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for PerFileGraphCache {
    fn clone(&self) -> Self {
        Self {
            cache: RwLock::new(HashMap::new()), // Don't clone cache
            project_dir: self.project_dir.clone(),
            packages: Mutex::new(package::Manifests::default()), // The manifests are read again
        }
    }
}

/// Filesystem fingerprint for cache invalidation.
///
/// Holds the mtime (seconds since UNIX epoch), the byte size, and a
/// 64-bit hash of the file's bytes — all three at the moment the
/// fingerprint was taken. `mtime_secs` and `size` are cheap early-out
/// signals (one metadata syscall); `content_hash` is the authoritative
/// bytes-identity check. The H0 spec requires all three: a file whose
/// bytes were rewritten but whose mtime+size did not change must
/// still produce a cache miss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileFingerprint {
    mtime_secs: i64,
    size: u64,
    content_hash: u64,
}

/// Reads the fingerprint of `path`. Returns `None` if the metadata or
/// file body cannot be read (e.g. file was deleted between cache hit
/// and re-check, or the file is unreadable). In that case the caller
/// should treat the cache as stale and rebuild.
///
/// The content hash is a 64-bit FNV-1a (`content_hash_64`): deterministic,
/// non-cryptographic and meant for this in-process cache only. It never
/// leaves the process, so it is not a content digest in the sense of
/// `domain::findings::digest`. Cryptographic collision resistance is not
/// required: a collision would only cause a cache miss (the wrong graph
/// would have to be parseable as the right one to be observable, and a
/// 64-bit space makes that overwhelmingly unlikely). The cost is one `read()` per fingerprint, which is the
/// cost of the H0.1 / H0.5 content-identity contract.
fn file_fingerprint(path: &Path) -> Option<FileFingerprint> {
    let meta = std::fs::metadata(path).ok()?;
    // Sin fecha no hay huella: el fichero se vuelve a leer. La ausencia de
    // una senal no es una senal, y el hash de los bytes es el que decide.
    let mtime_secs = epoch_seconds(meta.modified().ok()?);
    let size = meta.len();
    let bytes = std::fs::read(path).ok()?;
    let content_hash = content_hash_64(&bytes);
    Some(FileFingerprint {
        mtime_secs,
        size,
        content_hash,
    })
}

/// 64-bit FNV-1a over the input bytes. Pure stdlib, no allocations,
/// constant memory; sufficient for an in-process cache key where
/// collisions only ever cost a cache miss.
pub(crate) fn content_hash_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325; // FNV offset basis
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100_0000_01b3); // FNV prime
    }
    hash
}

/// Why a file was skipped when building a graph.
///
/// Distinguishing these reasons lets callers (CLI/MCP) surface an
/// actionable message instead of "the file disappeared". Adding a new
/// reason is non-breaking: existing consumers pattern-match the
/// variants they care about and a default arm treats anything new as
/// `Other`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// `std::fs::read_to_string` failed (permission denied, broken
    /// symlink, file vanished between walk and read, …).
    Read(String),
    /// The file was read but the parser (tree-sitter) could not extract
    /// any symbols or relationships from it.
    Parse(String),
    /// The file extension is not in the supported set (rs|py|js|ts).
    UnsupportedExtension(String),
    /// A symlink, which the walk declines to follow so that it cannot
    /// leave the root the caller named.
    ///
    /// This is a skip and not a silent omission because the caller
    /// needs to know the coverage is partial: a project that
    /// symlinks its sources in from elsewhere is **not** fully
    /// described by the graph it gets back, and reporting `Complete`
    /// here would be the same class of lie as indexing the target and
    /// recording the link's path as if it were the target's.
    Symlink { target: String },
    /// The traversal failed on this path: a directory the walk could
    /// not read, an entry it could not measure.
    ///
    /// This is not a file that was left out on purpose. It is an error
    /// of the walk, and it leaves a hole in the coverage: whatever was
    /// behind that path is not in the graph, and the caller has to be
    /// able to say so. A walk that fails silently reports `Complete`
    /// over a tree it never saw.
    Walk(String),
    /// The search that was reading the tree ran out of budget.
    ///
    /// The file was not left out because it could not be read: it was
    /// not reached, because the answer had to arrive. The text says how
    /// far the search got and which bound stopped it, so that a
    /// consumer knows the answer is about a part of the tree.
    Budget(String),
    /// The manifest of a package could not be judged: it could not be
    /// read, or its text is not a manifest.
    ///
    /// A manifest that says nothing and a manifest that could not be read
    /// answer the same thing —no crate from outside the project— and they
    /// are not the same answer. The second one leaves a hole in the
    /// coverage: the judgment of the crate-path rule did not run for that
    /// package, so the call written through a crate the package pulls was
    /// not judged and the edge it may hold stays in the graph. A build
    /// that cannot say that reports `Complete` over an answer it does not
    /// have.
    Manifest {
        /// The package whose manifest could not be judged.
        package: String,
        /// What happened to the manifest.
        hole: ManifestHole,
    },
    /// Any other I/O error not covered above.
    Other(String),
}

impl SkipReason {
    /// The KIND of the skip, as the wire publishes it.
    ///
    /// The word is the vocabulary of the consumer: it says what KIND of
    /// hole this is, without the consumer having to read the prose of the
    /// message to find out. It lives here, next to the variants it names,
    /// because a second copy of this list is a second answer waiting to
    /// drift from the first —and the drift would land in the published
    /// coverage, which is the one place a consumer looks to know what the
    /// product did not read.
    pub fn kind(&self) -> &'static str {
        match self {
            SkipReason::Read(_) => "read",
            SkipReason::Parse(_) => "parse",
            SkipReason::UnsupportedExtension(_) => "unsupported_extension",
            SkipReason::Symlink { .. } => "symlink",
            SkipReason::Walk(_) => "walk",
            SkipReason::Budget(_) => "budget",
            SkipReason::Manifest { .. } => "manifest",
            SkipReason::Other(_) => "other",
        }
    }
}

/// A single file that the per-file strategy could not include in the
/// merged graph, together with the reason it was skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedFile {
    pub path: String,
    pub reason: SkipReason,
}

/// Extensiones de lenguajes que el producto reconoce como relevantes
/// pero que aún no tienen gramática cableada (puente K0, línea Kotlin).
///
/// Una fuente con una de estas extensiones no se descarta en silencio:
/// el reporte la lista en `skipped` con razón `UnsupportedExtension` y
/// el estado pasa a `Partial`. Es la distinción entre «lenguaje conocido
/// sin soporte» (gap honesto) y «extensión irrelevante» como un
/// README.md (exclusión legítima, sin gap).
///
/// Cada entrada vive aquí SOLO hasta que su gramática aterriza en el
/// registro (`Language::from_extension`).
///
/// MEDIDO: la línea Kotlin aterrizó su gramática, así que
/// `kt`/`kts` salen de esta lista y entran en el registro. La lista queda
/// vacía y el mecanismo sigue en pie para el próximo lenguaje: la
/// clasificación `KnownUnsupportedGap` y la disposición
/// `UnsupportedRelevant` siguen existiendo, y lo que cambia es que hoy
/// ninguna extensión cae en ellas.
pub const KNOWN_UNSUPPORTED_EXTENSIONS: &[&str] = &[];

/// K0 — clasificación única de un archivo de walk, compartida por las
/// estrategias. Una misma semántica, un dueño: el registro
/// `Language::from_extension` decide qué se analiza; esta clasificación
/// decide qué es gap y qué es exclusión legítima.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalkClassification {
    /// Extensión en el registro: la fuente se analiza (sus fallos de
    /// lectura/parse se reportan aparte, con razón tipada).
    Analyze,
    /// Lenguaje conocido-sin-soporte: gap honesto con razón
    /// `UnsupportedExtension`.
    KnownUnsupportedGap,
    /// Extensión irrelevante para el análisis (README, imágenes, datos):
    /// exclusión legítima, no genera gap ni entrada en `skipped`.
    LegitExclusion,
}

/// H1.1 (delivery-first-radical, package integration) — unified
/// classification envelope for every file the walk encounters.
///
/// This is NOT a replacement for the existing taxonomy
/// (`WalkClassification` + `SkipReason` + presence-in-graph); it is
/// the *projection* onto the five logical states the H1.1 spec
/// names, so that "every file lands in exactly one of the five
/// states" can be expressed at the type level. AC-01 §Invariantes:
/// "FileDisposition = Parsed | ExcludedByPolicy | UnsupportedRelevant
/// | ReadFailed | ParseFailed". A sixth state ("Unknown", "Pending",
/// "Failed", …) would re-introduce the silent-discard bug the
/// envelope was created to prevent; the test
/// `h11_unified_classification_contract::file_disposition_has_exactly_the_five_spec_variants`
/// pins the count to 5.
///
/// Each variant carries the minimal payload to render an actionable
/// message in CLI/MCP. The variant names are part of the public
/// contract (AC-01 names them by name) and must remain stable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDisposition {
    /// The file was read, parsed, and contributed symbols to the
    /// graph. Only this variant can be summarised as "this
    /// contributed to the answer".
    Parsed,
    /// The path is outside the analysis scope, by policy:
    ///   - `WalkFilter` pruned it (security blocklist: `.git/HEAD`,
    ///     `id_rsa`, …), OR
    ///   - the file is a known-irrelevant asset (README, image,
    ///     lockfile), OR
    ///   - an unknown I/O error mapped to `SkipReason::Other`
    ///     (honest default: we don't claim a gap we can't name).
    ///
    /// Never affects `BuildStatus`.
    ExcludedByPolicy { reason: String },
    /// The file is a *source* in a language we know about but have
    /// not yet wired (the K0 bridge: `.kt`/`.kts` until K1 lands).
    /// Affects `BuildStatus` → `Partial`.
    UnsupportedRelevant { extension: String },
    /// `std::fs::read` failed (permission denied, broken symlink,
    /// file vanished between walk and read, …). Affects
    /// `BuildStatus` → `Partial`.
    ReadFailed { reason: String },
    /// The file was read but the parser could not extract symbols.
    /// Affects `BuildStatus` → `Partial`.
    ParseFailed { reason: String },
}

impl FileDisposition {
    /// The five H1.1 variants, in the order the spec lists them.
    /// Used by the test that pins the count and the names.
    pub fn all() -> [FileDisposition; 5] {
        [
            FileDisposition::Parsed,
            FileDisposition::ExcludedByPolicy {
                reason: "policy".to_string(),
            },
            FileDisposition::UnsupportedRelevant {
                extension: "kt".to_string(),
            },
            FileDisposition::ReadFailed {
                reason: "EACCES".to_string(),
            },
            FileDisposition::ParseFailed {
                reason: "unexpected EOF".to_string(),
            },
        ]
    }

    /// Stable name for diagnostics and the public contract.
    pub fn name(&self) -> &'static str {
        match self {
            FileDisposition::Parsed => "Parsed",
            FileDisposition::ExcludedByPolicy { .. } => "ExcludedByPolicy",
            FileDisposition::UnsupportedRelevant { .. } => "UnsupportedRelevant",
            FileDisposition::ReadFailed { .. } => "ReadFailed",
            FileDisposition::ParseFailed { .. } => "ParseFailed",
        }
    }

    /// Constructor for the happy path. A file that was read, parsed
    /// and contributed to the graph.
    pub fn parsed() -> FileDisposition {
        FileDisposition::Parsed
    }

    /// Project a `WalkClassification` onto the envelope. This is
    /// the call for files that the walk *saw* but that did not
    /// generate a `SkippedFile` (either because they were
    /// irrelevant, or because they were analyzed and merged).
    pub fn from_walk_classification(
        class: WalkClassification,
        ext: Option<&str>,
    ) -> FileDisposition {
        match class {
            WalkClassification::Analyze => FileDisposition::Parsed,
            WalkClassification::KnownUnsupportedGap => FileDisposition::UnsupportedRelevant {
                extension: ext.unwrap_or("?").to_string(),
            },
            WalkClassification::LegitExclusion => FileDisposition::ExcludedByPolicy {
                reason: format!("irrelevant extension: {}", ext.unwrap_or("?")),
            },
        }
    }

    /// Project a `WalkDecision` (the result of `WalkFilter::should_walk`)
    /// onto the envelope. A `Prune` decision means the path is
    /// outside the analysis scope; `Skip` and `Include` are not
    /// `FileDisposition` values — `Skip` means "descend but don't
    /// classify this entry" (handled at the walk level, not here)
    /// and `Include` means the entry will be classified by
    /// `from_walk_classification` once read.
    pub fn from_walk_decision(decision: WalkDecision) -> FileDisposition {
        match decision {
            WalkDecision::Prune => FileDisposition::ExcludedByPolicy {
                reason: "walk_filter_pruned".to_string(),
            },
            // `Include` and `Skip` are walk-level decisions, not
            // file dispositions; a file that survives a Skip
            // decision is handled by `from_walk_classification`
            // (the descent continues, the file is examined).
            WalkDecision::Include | WalkDecision::Skip => FileDisposition::ExcludedByPolicy {
                reason: "walk_decision_not_a_disposition".to_string(),
            },
        }
    }

    /// Project a `SkippedFile` (the result of a walk + read + parse
    /// that failed for a typed reason) onto the envelope. This is
    /// the call for paths that reached the read/parse stage and
    /// produced a `SkippedFile` row.
    pub fn from_skipped(skipped: &SkippedFile) -> FileDisposition {
        match &skipped.reason {
            SkipReason::Read(reason) => FileDisposition::ReadFailed {
                reason: reason.clone(),
            },
            SkipReason::Parse(reason) => FileDisposition::ParseFailed {
                reason: reason.clone(),
            },
            SkipReason::UnsupportedExtension(extension) => FileDisposition::UnsupportedRelevant {
                extension: extension.clone(),
            },
            // `SkipReason::Other` is the honest fallback for I/O
            // errors we can't name precisely. Mapping it to
            // UnsupportedRelevant would falsely demote BuildStatus
            // for paths we don't know about; the honest default is
            // ExcludedByPolicy (we know nothing → we don't claim a
            // gap).
            // A symlink is not a policy exclusion — the walk is
            // refusing to leave the root, which is a coverage gap the
            // caller must be able to name.
            SkipReason::Symlink { target } => FileDisposition::ExcludedByPolicy {
                reason: format!("symlink to {target}, not followed"),
            },
            // A traversal error is a read failure of the path, and it
            // is a NAMED one: we know what failed and where. That is
            // what separates it from `Other`, whose honest default is
            // "we don't claim a gap we can't name". A walk that could
            // not read a directory did not describe what was inside
            // it, so this one affects BuildStatus.
            SkipReason::Walk(reason) => FileDisposition::ReadFailed {
                reason: reason.clone(),
            },
            // The search stopped at its budget, so the file was not
            // reached: it is outside the scope of the answer by policy,
            // and it says nothing about the build (which never had this
            // file in its scope to begin with).
            SkipReason::Budget(reason) => FileDisposition::ExcludedByPolicy {
                reason: reason.clone(),
            },
            // A manifest that could not be judged is a hole of the coverage:
            // the judgment of the crate-path rule did not run for that
            // package. The manifest was not read, or was read and is not a
            // manifest — and both leave the answer incomplete, so both
            // affect `BuildStatus`.
            SkipReason::Manifest { package, hole } => match hole {
                ManifestHole::Unreadable(_) => FileDisposition::ReadFailed {
                    reason: hole.detail(package),
                },
                ManifestHole::Unparseable(_) => FileDisposition::ParseFailed {
                    reason: hole.detail(package),
                },
            },
            SkipReason::Other(reason) => FileDisposition::ExcludedByPolicy {
                reason: reason.clone(),
            },
        }
    }
}

/// Classify the entry a walk declined to index, if it declined one.
///
/// The one case that is a *decision* rather than an error is the
/// symlink: the walk can see it, understands it, and chooses not to
/// follow it. That still belongs in `skipped`, because `skipped` is
/// how a caller learns the coverage is not complete.
pub fn classify_declined_entry(entry: &walkdir::DirEntry) -> Option<SkipReason> {
    if !entry.file_type().is_symlink() {
        return None;
    }

    let target = match std::fs::read_link(entry.path()) {
        Ok(t) => t.to_string_lossy().to_string(),
        // A dangling or unreadable link: we still declined it, we
        // just cannot say where it pointed.
        Err(_) => "<unreadable>".to_string(),
    };
    Some(SkipReason::Symlink { target })
}

/// The same classification for the `ignore` walker.
///
/// Two functions rather than a trait: a trait would ask the caller to
/// name the trait at every call site, and the whole reason this
/// classification exists is that a caller should not have to remember
/// to write it.
pub fn classify_declined_ignore_entry(entry: &ignore::DirEntry) -> Option<SkipReason> {
    if !entry.file_type().map(|ft| ft.is_symlink()).unwrap_or(false) {
        return None;
    }
    let target = match std::fs::read_link(entry.path()) {
        Ok(t) => t.to_string_lossy().to_string(),
        // A dangling or unreadable link: we still declined it, we
        // just cannot say where it pointed.
        Err(_) => "<unreadable>".to_string(),
    };
    Some(SkipReason::Symlink { target })
}

/// The record of an error the traversal produced.
///
/// The walk can fail on a path: a directory it cannot read, an entry it
/// cannot measure. That is not a file it left out on purpose — it is
/// an error of the traversal, and it leaves a hole in the coverage that
/// the caller has to be able to name.
///
/// `path` is the path the walk failed on, when it named one. The error
/// text is the walker's own: the two together are enough for a
/// consumer to say what happened without having to guess.
pub fn walk_error(path: Option<&Path>, error: &dyn std::fmt::Display) -> SkippedFile {
    SkippedFile {
        path: path
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "<walk>".to_string()),
        reason: SkipReason::Walk(error.to_string()),
    }
}

/// The record of an error the `ignore` traversal produced.
///
/// The `ignore` walker does not expose the path of a failure the way
/// `walkdir` does, so the path is read off the error itself. Two
/// functions rather than a trait, for the same reason the declined
/// entries have two: the caller should not have to remember to write
/// the pairing.
pub fn ignore_walk_error(err: &ignore::Error) -> SkippedFile {
    walk_error(
        match err {
            ignore::Error::WithPath { path, .. } => Some(path.as_path()),
            _ => None,
        },
        err,
    )
}

/// Clasifica la extensión de un archivo de walk según el contrato K0.
pub fn classify_walk_extension(ext: Option<&str>) -> WalkClassification {
    use crate::infrastructure::parser::Language;
    match ext {
        Some(e) if Language::from_extension(Some(std::ffi::OsStr::new(e))).is_some() => {
            WalkClassification::Analyze
        }
        Some(e) if KNOWN_UNSUPPORTED_EXTENSIONS.contains(&e) => {
            WalkClassification::KnownUnsupportedGap
        }
        _ => WalkClassification::LegitExclusion,
    }
}

/// Clasifica un archivo de walk por su ruta: como [`classify_walk_extension`],
/// salvo los ficheros cuyo NOMBRE es la convención (`Jenkinsfile`).
pub fn classify_walk_path(path: &Path) -> WalkClassification {
    if crate::infrastructure::parser::Language::from_path(path).is_some() {
        return WalkClassification::Analyze;
    }
    classify_walk_extension(path.extension().and_then(|e| e.to_str()))
}

/// Overall status of a `merge_with_report` operation.
///
/// Three coverages live here and they are not the same thing: the files
/// the walk could not process, the references it could not tie to a
/// declaration, and the relations the graph could not attach. A
/// "Complete" result means all of them are whole: every input file was
/// processed, every relation the build stated is a relation the graph
/// carries, and every reference the build read was tied to a declaration.
///
/// A reference that names something outside the project — a call to a
/// function of another crate, a module of Ansible — is not a hole in what
/// the project knows: the project has no way to see it, so it cannot be
/// tied, and its absence is not measured here.
///
/// A reference that names a declaration the project DOES hold, and cannot
/// tell apart from another declaration of the same name, is a hole: it is
/// published with its origin and its motive —how many candidates the name
/// has— and a build that has one is `Partial`. A "Partial" result carries
/// the list of what is missing, so the caller can say it instead of
/// concluding "no findings". There is intentionally no "Failed" state at
/// this layer: if the strategy cannot start (e.g. the project directory
/// does not exist), the surrounding method returns `Err` and never reaches
/// `merge_with_report`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildStatus {
    /// Every file was processed, every relation the build stated is a
    /// relation the graph carries, and every reference the build read was
    /// tied to a declaration — except the calls that name what lives
    /// outside the project, which the graph cannot see and does not
    /// measure.
    ///
    /// A name the project DOES declare, and cannot tell apart from
    /// another declaration of the same name, is tied to none of them:
    /// that call is a hole in what the graph knows, it is published as a
    /// pending reference with the number of candidates, and a build that
    /// has one is `Partial`. The clause that says "every reference was
    /// tied" was false before that was measured: a call to a name the
    /// project declares three times was tied to none of them, and the
    /// build said it was complete.
    Complete,
    /// Something is missing: a file the walk could not process, a
    /// reference that names something inside the project and could not be
    /// tied to a declaration, or a relation the repository refused.
    Partial {
        /// The files the walk could not process, with the reason.
        skipped: Vec<SkippedFile>,
        /// The references that could not be tied to a declaration, with
        /// their origin and the class that says why.
        pending: Vec<PendingReference>,
        /// The relations the repository refused, with the reason it gave.
        ///
        /// A relation that was refused is not a relation of the graph.
        /// Naming it is what keeps the graph and the report in agreement:
        /// a graph that silently loses an edge reads as a graph that has
        /// none.
        rejected: Vec<RejectedRelation>,
    },
}

/// The result of `PerFileGraphCache::merge_with_report`.
///
/// Carries both the resulting `CallGraph` and a [`BuildStatus`] so the
/// caller can decide how to present partial coverage.
#[derive(Clone, Debug)]
pub struct BuildReport {
    pub graph: CallGraph,
    pub status: BuildStatus,
}

/// The package a manifest belongs to, as the coverage names it.
///
/// The package is the directory that holds the manifest, said relative to
/// the project when it is inside it: `pkg` or `crates/core` name the
/// package better than the absolute path they come from, and a hole that
/// names a package is one the reader can go and look at.
fn package_of(manifest: &Path, project_dir: Option<&str>) -> String {
    let Some(directory) = manifest.parent() else {
        return manifest.to_string_lossy().into_owned();
    };
    let Some(project) = project_dir.map(Path::new) else {
        return directory.to_string_lossy().into_owned();
    };
    match directory.strip_prefix(project) {
        Ok(relative) if !relative.as_os_str().is_empty() => relative.to_string_lossy().into_owned(),
        Ok(_) => project
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| directory.to_string_lossy().into_owned()),
        Err(_) => directory.to_string_lossy().into_owned(),
    }
}

/// Maps a `std::io::Error` to a [`SkipReason`].
///
/// A file whose reader failed is a parse hole, and it says so.
///
/// The rule lives next to the io one so that every path that drops a file
/// classifies it the same way: two rules for the same thing drift, and the
/// drift shows up as a graph that says it read files it never read.
pub fn classify_parse_error(e: &crate::domain::traits::ParseError) -> SkipReason {
    SkipReason::Parse(e.to_string())
}

/// - `PermissionDenied` and `NotFound` (file vanished mid-walk) are
///   classified as `Read`.
/// - `InvalidData` and `InvalidInput` (with a "Syntax errors" or
///   "Unsupported file type" message) are classified as `Parse`.
/// - Any other error keeps the OS-provided message under `Other`.
pub fn classify_io_error(e: &std::io::Error) -> SkipReason {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::PermissionDenied | ErrorKind::NotFound => SkipReason::Read(e.to_string()),
        ErrorKind::InvalidData => SkipReason::Parse(e.to_string()),
        ErrorKind::InvalidInput => {
            // TreeSitterParser::new failure is reported as
            // `Error::other`, but unsupported file types come through
            // `InvalidInput` from the `Language::from_extension` arm.
            if e.to_string().contains("Unsupported file type") {
                SkipReason::UnsupportedExtension(e.to_string())
            } else {
                SkipReason::Parse(e.to_string())
            }
        }
        _ => SkipReason::Other(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn the_impact_of_a_shared_library_step_lists_the_pipelines_that_run_it() {
        let dir = tempfile::tempdir().unwrap();
        let write = |rel: &str, body: &str| {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, body).unwrap();
            path
        };
        let step = write("vars/deploy.groovy", "def call(Map config = [:]) {\n}\n");
        let other = write("vars/notify.groovy", "def call(String text) {\n}\n");
        let ci = write(
            "ci/Jenkinsfile",
            "pipeline {\n  stages {\n    stage('Deploy') {\n      steps {\n        deploy(manifest: 'a')\n        notify('x')\n      }\n    }\n  }\n}\n",
        );
        let release = write(
            "release/Jenkinsfile",
            "pipeline {\n  stages {\n    stage('Ship') {\n      steps {\n        deploy(manifest: 'b')\n      }\n    }\n  }\n}\n",
        );
        let unrelated = write(
            "docs/Jenkinsfile",
            "pipeline {\n  stages {\n    stage('Lint') {\n      steps {\n        sh 'make lint'\n      }\n    }\n  }\n}\n",
        );

        let graph = PerFileGraphCache::new().merge(&[
            step.as_path(),
            other.as_path(),
            ci.as_path(),
            release.as_path(),
            unrelated.as_path(),
        ]);

        let step_id = graph
            .symbol_ids()
            .find(|(_, s)| {
                s.name() == "deploy" && s.location().file().ends_with("vars/deploy.groovy")
            })
            .map(|(id, _)| id.clone())
            .expect("the step is published under its name");
        let mut users: Vec<String> = graph
            .find_all_dependents(&step_id)
            .iter()
            .filter_map(|id| graph.get_symbol(id))
            .map(|s| {
                format!(
                    "{}@{}",
                    s.name(),
                    s.location().file().rsplit('/').nth(1).unwrap_or("")
                )
            })
            .collect();
        users.sort();
        assert_eq!(
            users,
            vec!["Deploy@ci".to_string(), "Ship@release".to_string()]
        );

        // A stage is never the target of a call: `deploy(...)` inside the
        // stage `Deploy` is the step, not a call from the stage to itself.
        let stage_id = graph
            .symbol_ids()
            .find(|(_, s)| s.name() == "Deploy")
            .map(|(id, _)| id.clone())
            .unwrap();
        assert!(
            graph.callers(&stage_id).is_empty(),
            "{:?}",
            graph.callers(&stage_id)
        );
    }

    #[test]
    fn test_per_file_graph_cache_empty() {
        let cache = PerFileGraphCache::new();
        assert_eq!(cache.cached_file_count(), 0);
        assert_eq!(cache.valid_entry_count(), 0);
    }

    #[test]
    fn test_per_file_graph_cache_build() {
        let mut file = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(file, "def hello():").unwrap();
        writeln!(file, "    pass").unwrap();
        writeln!(file).unwrap();
        writeln!(file, "class MyClass:").unwrap();
        writeln!(file, "    def method(self):").unwrap();
        writeln!(file, "        pass").unwrap();

        let cache = PerFileGraphCache::new();
        let (graph, _pending) = cache.get_or_build(file.path()).unwrap();

        assert!(graph.symbol_count() >= 2);
    }

    #[test]
    fn test_per_file_graph_cache_cached() {
        let mut file = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(file, "def hello():").unwrap();
        writeln!(file, "    pass").unwrap();

        let cache = PerFileGraphCache::new();

        // First call builds
        let (graph1, _pending) = cache.get_or_build(file.path()).unwrap();

        // Second call should return cached
        let (graph2, _pending) = cache.get_or_build(file.path()).unwrap();

        assert_eq!(graph1.symbol_count(), graph2.symbol_count());
        assert_eq!(cache.cached_file_count(), 1);
    }

    #[test]
    fn test_per_file_graph_cache_invalidate() {
        let mut file = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(file, "def hello():").unwrap();
        writeln!(file, "    pass").unwrap();

        let cache = PerFileGraphCache::new();
        cache.get_or_build(file.path()).unwrap();

        assert_eq!(cache.valid_entry_count(), 1);

        cache.invalidate(file.path());

        assert_eq!(cache.valid_entry_count(), 0);
    }

    #[test]
    fn test_per_file_graph_cache_merge() {
        let mut file1 = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(file1, "def a():").unwrap();
        writeln!(file1, "    b()").unwrap();
        writeln!(file1).unwrap();
        writeln!(file1, "def b():").unwrap();
        writeln!(file1, "    pass").unwrap();

        let mut file2 = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(file2, "def c():").unwrap();
        writeln!(file2, "    pass").unwrap();

        let cache = PerFileGraphCache::new();
        let merged = cache.merge(&[file1.path(), file2.path()]);

        // Should have symbols from both files
        assert!(merged.symbol_count() >= 3);
    }

    // --- PRF F2.W1: regression test for content-change invalidation ---
    //
    // Pre-condition: a file is parsed and cached.
    // Action: the file's content changes (size also changes).
    // Expected: the next get_or_build returns the NEW graph, not the stale one.
    //
    // This is a characterization test that should FAIL on the current code
    // (cache has no mtime/size check) and PASS after the fix.
    #[test]
    fn test_per_file_graph_cache_detects_content_change() {
        use std::io::{Seek as _, Write as _};

        let mut file = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(file, "def original():").unwrap();
        writeln!(file, "    pass").unwrap();
        file.flush().unwrap();

        let cache = PerFileGraphCache::new();
        let (graph1, _pending) = cache.get_or_build(file.path()).unwrap();
        let original_symbol_count = graph1.symbol_count();
        assert!(
            original_symbol_count >= 1,
            "first parse should yield at least one symbol (sanity)"
        );

        // Overwrite with different, larger content.
        {
            let mut f = file.as_file();
            f.set_len(0).unwrap();
            f.seek(std::io::SeekFrom::Start(0)).unwrap();
            writeln!(f, "def alpha():").unwrap();
            writeln!(f, "    pass").unwrap();
            writeln!(f, "def beta():").unwrap();
            writeln!(f, "    pass").unwrap();
            f.flush().unwrap();
        }

        // The cache compares the time it recorded with the one on disk,
        // and filesystems with coarse-grained mtime resolution can
        // collapse two writes into the same tick. A test does not wait
        // for the clock to make them differ.
        crate::test_support::bump_mtime(file.path());

        // Re-build via cache.
        let (graph2, _pending) = cache.get_or_build(file.path()).unwrap();
        let new_symbol_count = graph2.symbol_count();

        // Oracle: new content has 2 functions (alpha, beta), original had 1.
        assert!(
            new_symbol_count > original_symbol_count,
            "after content change, get_or_build should return a graph \
             reflecting the new content (more symbols than the original \
             one). Got {} (was {}). If equal, the cache is returning \
             stale results.",
            new_symbol_count,
            original_symbol_count
        );
    }

    // --- PRF F2.W1: nested-traversal integration test on a real corpus ---
    //
    // The fixture lives at crates/cognicode-core/testdata/per_file_correctness/ and is
    // described in CORPUS.md. The oracle (3 functions: top_level,
    // mid_level, leaf) was written by reading the .rs files directly.
    //
    // This test exercises the per-file route end-to-end on
    // the corpus and asserts that nested subdirectories are walked.
    #[test]
    fn test_the_per_file_route_reaches_the_nested_corpus() {
        use crate::application::services::analysis_service::AnalysisService;
        use std::path::PathBuf;

        // Resolve corpus path relative to CARGO_MANIFEST_DIR so the test
        // works from any clone.
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let corpus_dir = PathBuf::from(manifest_dir)
            .parent() // crates/
            .unwrap()
            .parent() // repo root
            .unwrap()
            .join("crates/cognicode-core/testdata/per_file_correctness");

        assert!(
            corpus_dir.is_dir(),
            "fixture corpus must exist at {:?}",
            corpus_dir
        );

        let service = AnalysisService::new();
        let report = service
            .build_graph_per_file_with_report(&corpus_dir)
            .expect("the per-file route builds");

        let symbol_count = report.graph.symbol_count();

        // Oracle: 3 functions across 3 files in 2 nested subdirectories.
        // The strategy must reach every .rs file regardless of depth.
        assert!(
            symbol_count >= 3,
            "the per-file route should reach all 3 \
             nested .rs files. Got {} symbols (expected >= 3). If < 3, \
             the walk is not descending into subdirectories.",
            symbol_count
        );
    }

    // --- PRF F2.W2: silent read/parse error reporting (R3) ---

    /// Test fixture for F2.W2: the corpus is at
    /// crates/cognicode-core/testdata/per_file_partial_corpus/. It contains a clean
    /// file (`good.rs`) and two files that must be reported as skipped
    /// (broken_syntax.rs and, on Unix, unreadable.rs after chmod 000).
    fn w2_corpus() -> std::path::PathBuf {
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        std::path::PathBuf::from(manifest_dir)
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("crates/cognicode-core/testdata/per_file_partial_corpus")
    }

    /// `merge_with_report` must surface a parse failure as a skipped
    /// entry, NOT silently swallow it.
    #[test]
    fn test_merge_with_report_surfaces_parse_error() {
        let corpus = w2_corpus();
        assert!(
            corpus.join("src/good.rs").exists(),
            "W2 corpus missing good.rs"
        );
        assert!(
            corpus.join("src/broken_syntax.rs").exists(),
            "W2 corpus missing broken_syntax.rs"
        );

        let cache = PerFileGraphCache::new();
        let good = corpus.join("src/good.rs");
        let broken = corpus.join("src/broken_syntax.rs");
        let report = cache.merge_with_report(&[good.as_path(), broken.as_path()]);

        // The good file must have produced symbols.
        assert!(
            report.graph.symbol_count() >= 1,
            "good.rs should contribute at least one symbol"
        );

        // The broken file must have been reported as skipped with
        // a Parse reason.
        match &report.status {
            BuildStatus::Partial { skipped, .. } => {
                let broken_skipped = skipped
                    .iter()
                    .find(|s| s.path.ends_with("broken_syntax.rs"))
                    .unwrap_or_else(|| {
                        panic!(
                            "broken_syntax.rs must appear in skipped list. Got: {:?}",
                            skipped
                        )
                    });
                assert!(
                    matches!(broken_skipped.reason, SkipReason::Parse(_)),
                    "broken_syntax.rs must be classified as Parse, got: {:?}",
                    broken_skipped.reason
                );
            }
            BuildStatus::Complete => {
                panic!(
                    "broken_syntax.rs was silently dropped — the strategy \
                     claimed Complete coverage but skipped a file. This \
                     is the R3 defect: coverage was incomplete but the \
                     caller was not told."
                );
            }
        }
    }

    /// `merge_with_report` must classify `std::io::ErrorKind::PermissionDenied`
    /// and `NotFound` as `SkipReason::Read`, not as `Parse`.
    #[test]
    fn test_classify_io_error_read_vs_parse() {
        let perm = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        match classify_io_error(&perm) {
            SkipReason::Read(_) => {}
            other => panic!("PermissionDenied must classify as Read, got {:?}", other),
        }

        let not_found = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        match classify_io_error(&not_found) {
            SkipReason::Read(_) => {}
            other => panic!("NotFound must classify as Read, got {:?}", other),
        }

        let other_err = std::io::Error::other("weird");
        match classify_io_error(&other_err) {
            SkipReason::Other(_) => {}
            other => panic!("Other must classify as Other, got {:?}", other),
        }
    }

    /// On Unix, a file chmod'd to 0 must be reported as skipped with a
    /// Read reason (not silently dropped, not classified as Parse).
    /// On non-Unix platforms the test gracefully reports as skipped.
    #[cfg(unix)]
    #[test]
    fn test_merge_with_report_surfaces_unreadable_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let corpus = w2_corpus();

        // Create the unreadable file in the corpus, restoring perms
        // unconditionally after the assertion phase.
        let path = corpus.join("src/unreadable.rs");
        std::fs::write(&path, "pub fn unreadable_fn() -> u32 { 99 }\n")
            .expect("write unreadable.rs");

        let original_perms = std::fs::metadata(&path).unwrap().permissions();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000))
            .expect("chmod 0o000");

        // Run the assertion; capture the outcome so we always restore
        // permissions before propagating any failure.
        let outcome: Result<(), String> = {
            let cache = PerFileGraphCache::new();
            let report = cache.merge_with_report(&[path.as_path()]);

            assert_eq!(
                report.graph.symbol_count(),
                0,
                "an unreadable file should contribute 0 symbols"
            );
            match &report.status {
                BuildStatus::Partial { skipped, .. } => {
                    let s = skipped
                        .iter()
                        .find(|s| s.path.ends_with("unreadable.rs"))
                        .expect("unreadable.rs must appear in skipped list");
                    assert!(
                        matches!(s.reason, SkipReason::Read(_)),
                        "unreadable.rs must be classified as Read, got: {:?}",
                        s.reason
                    );
                    Ok(())
                }
                BuildStatus::Complete => {
                    Err("unreadable.rs was silently dropped (R3 defect)".to_string())
                }
            }
        };

        let _ = std::fs::set_permissions(&path, original_perms);
        if let Err(msg) = outcome {
            panic!("{}", msg);
        }
    }
}

#[cfg(test)]
mod reader_failure_tests {
    //! Un lector que revienta deja el fichero sin leer.
    //!
    //! El consumidor no cae al lector generico: un fichero cuyo lector
    //! revanto no se leyo, y decirlo es lo que mantiene el hueco visible
    //! en la cobertura en vez de publicar medio fichero.

    use super::PerFileGraphCache;
    use crate::application::ingest::types::ExtractionResult;
    use crate::infrastructure::parser::Language;
    use crate::infrastructure::parser::language_config::{HCL_CONFIG, LanguageConfig};

    /// Un lector que no puede leer.
    fn a_reader_that_falls_over(
        _source_path: &str,
        _source_hash: &str,
        _source: &str,
        _tree: &tree_sitter::Tree,
        _result: &ExtractionResult,
    ) -> ExtractionResult {
        panic!("this reader cannot read what it was handed");
    }

    /// El fallo llega con su causa, y el fichero no entra al grafo.
    #[test]
    fn a_reader_that_falls_over_leaves_the_file_unread() {
        let directory = tempfile::tempdir().expect("a temporary directory");
        let file = directory.path().join("main.tf");
        std::fs::write(&file, "resource \"aws_s3_bucket\" \"b\" {}\n")
            .expect("the file is written");

        let config = LanguageConfig {
            language: Language::Hcl,
            ts_language: HCL_CONFIG.ts_language,
            type_ref_walker: HCL_CONFIG.type_ref_walker,
            semantic_handler: Some(a_reader_that_falls_over),
        };

        let cache = PerFileGraphCache::new();
        let outcome = cache.build_file_graph_reading(
            file.to_str().expect("a path that is text"),
            None,
            &config,
        );

        match outcome {
            Err(error) => assert!(
                error
                    .to_string()
                    .contains("this reader cannot read what it was handed"),
                "the failure carries the reason the reader gave: {error}"
            ),
            Ok((graph, _, _)) => panic!(
                "a file whose reader fell over was published with {} symbols",
                graph.symbol_count()
            ),
        }
    }
}

#[cfg(test)]
mod semantic_seam_tests {
    //! El seam se atribuye un fichero SOLO si produjo un símbolo.
    //!
    //! Es la contraparte interna de la ley que el test del API público
    //! prueba por fuera. Allí se ve que un bloque HCL llega al grafo; aquí
    //! se ve la regla que hace que un handler mudo NO se lleve el mérito,
    //! porque esa regla es privada y no hay forma de observarla desde el
    //! API público.
    //!
    //! La regla se prueba con un fichero que no es un playbook, y no con un
    //! playbook mudo: un playbook que el handler interpreta tiene que
    //! reclamar su fichero, y esa es la otra mitad de la misma ley.
    use super::*;

    #[test]
    fn a_handler_that_produced_nothing_does_not_claim_the_file() {
        // Un fichero YAML que no declara ni un play ni una tarea no es un
        // playbook, el handler no tiene nada que decir sobre él y el
        // camino genérico sigue teniendo la última palabra.
        let plain = "version: 3\nservices:\n  web:\n    image: nginx\n";
        assert!(
            matches!(
                semantic_facts(Language::Yaml, plain, "/tmp/plain.yml"),
                SemanticOutcome::NotApplicable
            ),
            "un handler que no interpretaba nada no puede reclamar el fichero; \
             devolver un grafo vacío haría que la capa semántica se atribuyera \
             un fichero que no miró"
        );
    }

    /// La otra mitad de la misma ley: un playbook declara un play, y el
    /// fichero donde vive queda atribuido a la capa semántica.
    #[test]
    fn a_playbook_is_claimed_by_the_semantic_layer() {
        let playbook =
            "- hosts: all\n  tasks:\n    - name: install\n      apt:\n        name: nginx\n";
        let facts = match semantic_facts(Language::Yaml, playbook, "/tmp/playbook.yml") {
            SemanticOutcome::Handled(facts) => facts,
            _ => panic!("un playbook declara un play, y el seam tiene algo que decir"),
        };
        assert!(
            !facts.symbols.is_empty(),
            "el playbook se atribuye al seam, y con él van sus símbolos"
        );
    }

    #[test]
    fn a_language_without_a_handler_is_never_routed_here() {
        assert!(
            matches!(
                semantic_facts(Language::Rust, "pub fn a() {}\n", "/tmp/lib.rs"),
                SemanticOutcome::NotApplicable
            ),
            "sin handler no hay seam: la función debe retirarse antes de \
             construir nada"
        );
    }
}

#[cfg(test)]
mod global_index_tests {
    //! PRF F2.W5 — coverage for the scope-aware resolver rules in
    //! [`GlobalSymbolIndex`]. These tests pin down the four documented
    //! cases so that any future change that re-introduces "pick the
    //! last inserted" or similar shortcuts fails RED.
    use super::*;
    use crate::domain::aggregates::call_graph::SymbolId;
    use std::path::PathBuf;

    fn sid(fqn: &str) -> SymbolId {
        SymbolId::new(fqn)
    }

    /// Rule: 1 candidate → resolver returns it directly.
    #[test]
    fn w5_resolve_single_candidate_returns_it() {
        let mut idx = GlobalSymbolIndex::new();
        idx.insert(sid("src/lib.rs:foo:1"), PathBuf::from("src/lib.rs"), "foo");
        let r = idx.resolve("foo", Some(&PathBuf::from("src/lib.rs")));
        assert_eq!(r, TargetResolution::Resolved(sid("src/lib.rs:foo:1")));
        assert!(!idx.is_empty());
        assert_eq!(idx.len(), 1);
        assert_eq!(idx.candidates("foo").len(), 1);
    }

    /// The fold is the language's property, not the index's.
    ///
    /// A language that tells `Describe` from `describe` only considers the
    /// declaration spelled the way the name was spelled; a language that
    /// does not keeps the whole bucket, which is what it has always
    /// answered.
    #[test]
    fn the_candidates_of_a_name_are_decided_by_the_language_that_wrote_it() {
        let mut idx = GlobalSymbolIndex::new();
        idx.insert(
            sid("src/lib.rs:Describe:1"),
            PathBuf::from("src/lib.rs"),
            "Describe",
        );
        idx.insert(
            sid("src/lib.rs:describe:5"),
            PathBuf::from("src/lib.rs"),
            "describe",
        );

        let rust = idx.resolve("describe", Some(&PathBuf::from("src/lib.rs")));
        assert_eq!(
            rust,
            TargetResolution::Resolved(sid("src/lib.rs:describe:5")),
            "a language that tells the case apart names one declaration: {rust:?}"
        );

        let php = idx.resolve("describe", Some(&PathBuf::from("script.php")));
        assert!(
            matches!(php, TargetResolution::Ambiguous { .. }),
            "a language that folds names both: {php:?}"
        );
    }

    /// Rule: 0 candidates → the name exists nowhere in the project.
    #[test]
    fn w5_resolve_no_candidates_is_unresolved() {
        let idx = GlobalSymbolIndex::new();
        assert_eq!(
            idx.resolve("does_not_exist", None),
            TargetResolution::Unresolved("does_not_exist".into())
        );
        assert_eq!(idx.len(), 0);
        assert!(idx.is_empty());
    }

    /// Rule: multiple candidates in different files → the name is known
    /// but its target cannot be proven. That is a *different* fact from
    /// "no such name", and the resolver must say so.
    #[test]
    fn w5_resolve_ambiguous_without_caller_is_ambiguous() {
        let mut idx = GlobalSymbolIndex::new();
        idx.insert(sid("a.rs:foo:1"), PathBuf::from("a.rs"), "foo");
        idx.insert(sid("b.rs:foo:1"), PathBuf::from("b.rs"), "foo");
        let r = idx.resolve("foo", None);
        assert_eq!(
            r,
            TargetResolution::Ambiguous {
                name: "foo".into(),
                candidates: vec![sid("a.rs:foo:1"), sid("b.rs:foo:1")],
            },
            "two homonyms must read as Ambiguous, not as a missing name"
        );
    }

    /// Rule: multiple candidates in different files with caller context
    /// but NO shared crate root → still ambiguous, still not "missing".
    #[test]
    fn w5_resolve_no_shared_root_is_ambiguous() {
        let mut idx = GlobalSymbolIndex::new();
        idx.insert(sid("a.rs:foo:1"), PathBuf::from("a.rs"), "foo");
        idx.insert(sid("b.rs:foo:1"), PathBuf::from("b.rs"), "foo");
        let r = idx.resolve("foo", Some(&PathBuf::from("caller.rs")));
        assert!(
            matches!(r, TargetResolution::Ambiguous { .. }),
            "candidates exist but no rule disambiguates: that is Ambiguous, \
             not Unresolved. Got {r:?}"
        );
    }

    /// The guarantee that must survive the retype: an ambiguous call is
    /// still never wired to a homonym. `Resolved` is the only variant
    /// that names a target, so no other code path can invent one.
    #[test]
    fn w5_ambiguity_still_produces_no_target() {
        let mut idx = GlobalSymbolIndex::new();
        idx.insert(sid("a.rs:foo:1"), PathBuf::from("a.rs"), "foo");
        idx.insert(sid("b.rs:foo:1"), PathBuf::from("b.rs"), "foo");
        let r = idx.resolve("foo", Some(&PathBuf::from("caller.rs")));
        assert!(
            !matches!(r, TargetResolution::Resolved(_)),
            "an unresolved-by-ambiguity call must never become an edge"
        );
    }

    /// Anti-vacuity: ambiguity and absence are not the same observation.
    /// If both collapse to one variant this fails, which is the whole
    /// point of the change — the previous `Option<SymbolId>` merged them.
    #[test]
    fn w5_ambiguity_and_absence_are_distinguishable() {
        let mut idx = GlobalSymbolIndex::new();
        idx.insert(sid("a.rs:foo:1"), PathBuf::from("a.rs"), "foo");
        idx.insert(sid("b.rs:foo:1"), PathBuf::from("b.rs"), "foo");
        let ambiguous = idx.resolve("foo", Some(&PathBuf::from("caller.rs")));
        let absent = idx.resolve("nothing_here", None);
        assert_ne!(
            ambiguous, absent,
            "a known-but-unprovable name must not read like a missing one"
        );
    }
}

#[cfg(test)]
mod one_tree_per_file_tests {
    //! The index reads every file once.

    use super::*;
    use std::path::PathBuf;

    /// Every file the index reads costs one tree, no matter which reader
    /// reads it.
    ///
    /// The index used to parse each file twice: once to know whether the
    /// file was sound, and once more to learn its symbols. The second parse
    /// paid for an answer the first tree already held.
    #[test]
    fn the_index_reads_each_file_once() {
        let directory = tempfile::tempdir().expect("a temporary directory");
        let rust = directory.path().join("main.rs");
        std::fs::write(&rust, "fn main() {}\n").expect("the file is written");
        let terraform = directory.path().join("main.tf");
        std::fs::write(&terraform, "resource \"aws_s3_bucket\" \"b\" {}\n")
            .expect("the file is written");

        let paths: Vec<PathBuf> = vec![rust, terraform];
        let refs: Vec<&Path> = paths.iter().map(Path::new).collect();

        crate::infrastructure::parser::tree::reset_trees_built_here();
        let index = build_global_index(&refs);

        assert!(
            !index.is_empty(),
            "the index holds the symbols of the files it read"
        );
        assert_eq!(
            crate::infrastructure::parser::tree::trees_built_here(),
            paths.len(),
            "each file is read into one tree, no matter which reader reads it"
        );
    }
}

#[cfg(test)]
mod jenkinsfile_tests {
    use super::*;

    #[test]
    fn the_walk_analyzes_a_jenkinsfile_and_still_excludes_a_readme() {
        assert_eq!(
            classify_walk_path(Path::new("ci/Jenkinsfile")),
            WalkClassification::Analyze
        );
        assert_eq!(
            classify_walk_path(Path::new("Jenkinsfile.prod")),
            WalkClassification::Analyze
        );
        assert_eq!(
            classify_walk_path(Path::new("README.md")),
            WalkClassification::LegitExclusion
        );
    }

    #[test]
    fn a_jenkinsfile_builds_a_graph_owned_by_its_script_symbol() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Jenkinsfile");
        std::fs::write(&path, "def helper() { inner() }\nbuild()\n").unwrap();

        let cache = PerFileGraphCache::new();
        let (graph, _pending) = cache.get_or_build(&path).unwrap();

        let names: Vec<String> = graph.symbols().map(|s| s.name().to_string()).collect();
        assert!(names.iter().any(|n| n == "<script>"), "{names:?}");
        assert!(names.iter().any(|n| n == "helper"), "{names:?}");
    }
}

#[cfg(test)]
mod partial_parse_tests {
    //! A file with syntax errors keeps the subtrees that parsed and is
    //! reported as partial; it is neither dropped whole nor called complete.
    use super::*;

    fn within_deadline<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("the merge did not return within 5s")
    }

    #[test]
    fn a_groovy_file_with_errors_keeps_its_valid_symbols_and_is_partial() {
        let (names, status) = within_deadline(|| {
            let dir = tempfile::tempdir().expect("a temporary directory");
            let file = dir.path().join("broken.groovy");
            std::fs::write(&file, "def ok() { 1 }\ndef broken( {\ndef ok2() { 2 }\n")
                .expect("the file is written");
            let report = PerFileGraphCache::new().merge_with_report(&[file.as_path()]);
            let names: Vec<String> = report
                .graph
                .symbols()
                .map(|s| s.name().to_string())
                .collect();
            (names, report.status)
        });

        assert!(
            names.iter().any(|n| n == "ok"),
            "the valid subtree must survive the error next to it: {names:?}"
        );
        match status {
            BuildStatus::Partial { skipped, .. } => {
                let entry = skipped
                    .iter()
                    .find(|s| s.path.ends_with("broken.groovy"))
                    .unwrap_or_else(|| panic!("the file must be named as partial: {skipped:?}"));
                assert!(
                    matches!(entry.reason, SkipReason::Parse(_)),
                    "the reason is a parse failure, got {:?}",
                    entry.reason
                );
            }
            BuildStatus::Complete => panic!("a file with syntax errors was called complete"),
        }
    }
}

#[cfg(test)]
mod crate_path_rule_tests {
    //! The rule that judges a call through a crate path is written once, and
    //! the manifest it asks is read once per package.
    //!
    //! Two routes judge a call: the project-wide one, which has an index of
    //! the project's declarations, and the per-file one, which has the file
    //! as its whole scope. They used to write the rule between them, and the
    //! per-file one read the manifest of the package again for every file.

    use super::*;

    /// A package that pulls `serde_json` from a registry, and two files that
    /// call through it.
    fn package_with_crate_path_calls() -> (tempfile::TempDir, Vec<PathBuf>) {
        let dir = tempfile::tempdir().expect("a temporary package");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"fixture\"\n\n[dependencies]\nserde_json = \"1\"\n",
        )
        .expect("the manifest is written");
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).expect("the source directory is created");
        let files = ["lib.rs", "other.rs"].map(|name| {
            let path = src.join(name);
            std::fs::write(
                &path,
                "pub fn to_value() -> String {\n    String::new()\n}\n\n\
                 pub fn from_the_crate() -> String {\n    \
                 serde_json::to_value(1).to_string()\n}\n",
            )
            .expect("the source is written");
            path
        });
        (dir, files.to_vec())
    }

    /// The names of the symbols that call the declarations of `name`.
    fn callers_of(graph: &CallGraph, name: &str) -> Vec<String> {
        let mut callers: Vec<String> = Vec::new();
        for (id, symbol) in graph.symbol_ids() {
            if symbol.name() != name {
                continue;
            }
            for caller in graph.callers(id) {
                callers.push(
                    graph
                        .get_symbol(&caller)
                        .map(|symbol| symbol.name().to_string())
                        .unwrap_or_else(|| caller.as_str().to_string()),
                );
            }
        }
        callers.sort();
        callers
    }

    /// The manifest of a package is read once and kept: the second file of
    /// the package answers like the first, even when the manifest changed
    /// in between.
    #[test]
    fn the_per_file_route_keeps_the_manifest_of_the_package() {
        let (dir, files) = package_with_crate_path_calls();
        let cache = PerFileGraphCache::new();

        let (first, _pending) = cache.get_or_build(&files[0]).expect("the file is built");
        assert_eq!(
            callers_of(&first, "to_value"),
            Vec::<String>::new(),
            "the package pulls `serde_json` from a registry: `serde_json::to_value` is not a \
             call to the project's own `to_value`"
        );

        // The manifest stops declaring the crate.
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"fixture\"\n",
        )
        .expect("the manifest is written");

        let (second, _pending) = cache.get_or_build(&files[1]).expect("the file is built");
        assert_eq!(
            callers_of(&second, "to_value"),
            Vec::<String>::new(),
            "the manifest of a package is read once and kept: the second file of the package \
             answers like the first"
        );
        assert_eq!(
            cache.packages.lock().unwrap().manifests_read(),
            1,
            "two files of one package read one manifest"
        );
    }

    /// The two routes judge the crate path the same way: the rule is one,
    /// and the scope is the only thing that differs.
    #[test]
    fn the_two_routes_judge_the_crate_path_the_same_way() {
        let (_dir, files) = package_with_crate_path_calls();

        let service = crate::application::services::analysis_service::AnalysisService::new();
        service
            .build_project_graph(_dir.path())
            .expect("the project graph is built");
        let project = service.get_project_graph().clone();
        assert_eq!(
            callers_of(&project, "to_value"),
            Vec::<String>::new(),
            "the project route: the package pulls `serde_json` from a registry"
        );

        let cache = PerFileGraphCache::new();
        let (per_file, _pending) = cache.get_or_build(&files[0]).expect("the file is built");
        assert_eq!(
            callers_of(&per_file, "to_value"),
            Vec::<String>::new(),
            "the per-file route answers the same"
        );
    }
}
