//! Aggregate for representing call graphs between symbols
//!
//! A call graph represents the dependencies and call relationships between symbols.
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(clippy::type_complexity)]

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use super::symbol::Symbol;
use crate::domain::events::GraphEvent;
use crate::domain::services::{ConfidenceRules, ExtractionContext};
use crate::domain::value_objects::{DependencyType, MermaidFormat, Provenance, SymbolCount};

/// Represents a call entry in traversal results
///
/// Loaded from the PostgreSQL `call_edges` table (see
/// `crates/cognicode-core/src/infrastructure/persistence/schema_postgres.sql`).
/// The SQLite equivalent in the retired workspace-internal persistence
/// layer is gone — the canonical store is PG-canonical since the `postgres-canonical`
/// cleanup (verify report archived as engram obs #1829).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallEntry {
    /// Symbol ID of the caller/callee
    pub symbol_id: SymbolId,
    /// Name of the symbol
    pub symbol_name: String,
    /// File location
    pub file: String,
    /// Line number
    pub line: u32,
    /// Column number
    pub column: u32,
    /// Depth from the starting symbol
    pub depth: u8,
}

/// Options for Mermaid diagram export
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MermaidOptions {
    /// Subgraph root symbol - if provided, only exports the subgraph rooted at this symbol
    pub root: Option<String>,
    /// Maximum depth for traversal when root is provided (default: 3)
    pub max_depth: u8,
    /// Theme for the rendered diagram. A theme asks for the drawing, and
    /// the format is resolved with it.
    pub theme: Option<String>,
    /// The format the diagram is published in. The vocabulary of the
    /// diagram is the domain's: a name the graph cannot publish never
    /// reaches this field, because the field does not hold names.
    pub format: Option<MermaidFormat>,
    /// Only the symbols whose file path contains this substring are
    /// exported. `None` exports every symbol.
    pub module_filter: Option<String>,
}

impl MermaidOptions {
    /// The format the diagram is published in.
    ///
    /// A theme asks for the rendered diagram, and the rule lives with the
    /// vocabulary: a surface that asks for the diagram does not have to
    /// know that a theme is what turns the source into a drawing.
    pub fn effective_format(&self) -> MermaidFormat {
        MermaidFormat::resolve(self.format, self.theme.is_some())
    }
}

/// The symbol count of every file of a graph, measured once.
///
/// Built by [`CallGraph::file_symbol_counts`]. A file is looked up the way
/// [`CallGraph::symbols_for_file`] matches it: by path suffix, component by
/// component, so a path relative to the workspace root finds the symbols
/// the graph stored under the absolute path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSymbolCounts {
    by_suffix: HashMap<PathBuf, usize>,
}

impl FileSymbolCounts {
    /// The number of symbols the graph holds for `file`; zero when none.
    pub fn for_file(&self, file: &Path) -> usize {
        // Normalise the way `Path::ends_with` does: by components.
        let key: PathBuf = file.components().collect();
        self.by_suffix.get(&key).copied().unwrap_or(0)
    }
}

/// A directed graph representing call dependencies between symbols
///
/// The graph publishes its shape in a canonical order: its symbols come
/// out ordered by symbol id, and so do its edges, the callers of a
/// symbol and its callees.
///
/// The order lives in the storage and not in the read. The maps that
/// hold the symbols and the edges are ordered ones, so a read costs
/// nothing extra and a build pays once per symbol and once per edge.
///
/// The reason is that a published order that changes between runs is
/// not an answer: a hash map iterates in an order that differs per
/// instance, so the same graph published a different list of callers on
/// every run — and a different list of hot paths, which are ordered by
/// how many callers a symbol has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallGraph {
    /// Map from symbol identifier to symbol
    ///
    /// The map is ordered: the symbols of the graph come out ordered by
    /// symbol id, and so does every list published from that walk.
    symbols: BTreeMap<SymbolId, Symbol>,
    /// Map from source symbol to a map of `(target_id, dependency_type)` edge
    /// identity to `(Provenance, confidence)`. Using a `HashMap` here (rather
    /// than a `HashSet`) keeps the identity tuple (which is `Hash + Eq`) as
    /// the key and stores the per-edge metadata as the value. `f64` has no
    /// `Hash` impl, so it can never be part of the key.
    ///
    /// The outer map is ordered: the edges of the graph come out ordered by
    /// source symbol id, and then by target id and dependency type. Every
    /// walk that publishes them — [`Self::all_dependencies`],
    /// [`Self::all_dependencies_with_metadata`] and
    /// [`Self::edges_with_metadata`] — comes out the same in every run of
    /// the same code.
    ///
    /// The inner map is ordered: the callees of a symbol come out
    /// ordered by symbol id, and then by dependency type.
    edges: BTreeMap<SymbolId, BTreeMap<(SymbolId, DependencyType), (Provenance, f64)>>,
    /// Reverse index: which symbols call this symbol (incoming edges)
    ///
    /// The set is ordered: the callers of a symbol come out ordered by
    /// symbol id.
    ///
    /// The outer map is NOT ordered, and does not have to be: this is a
    /// lookup index, and nothing publishes its order. Every walk that
    /// names the callers of a symbol asks the index for one key and
    /// reads the ordered set inside it. Giving the index an order nobody
    /// reads would put its cost on the hot path of every edge.
    reverse_edges: HashMap<SymbolId, BTreeSet<SymbolId>>,
    /// Auxiliary index: base_name (lowercase) -> list of SymbolIds
    name_index: HashMap<String, Vec<SymbolId>>,
}

impl CallGraph {
    /// Creates a new empty CallGraph
    pub fn new() -> Self {
        Self {
            symbols: BTreeMap::new(),
            edges: BTreeMap::new(),
            reverse_edges: HashMap::new(),
            name_index: HashMap::new(),
        }
    }

    /// Adds a symbol to the graph
    pub fn add_symbol(&mut self, symbol: Symbol) -> SymbolId {
        let id = SymbolId::new(symbol.fully_qualified_name());
        self.symbols.entry(id.clone()).or_insert_with(|| {
            self.edges.entry(id.clone()).or_default();
            self.reverse_edges.entry(id.clone()).or_default();
            self.name_index
                .entry(symbol.name().to_lowercase())
                .or_default()
                .push(id.clone());
            symbol
        });
        id
    }

    /// Adds a dependency edge between two symbols.
    ///
    /// The default extraction context is [`ExtractionContext::DirectExtraction`],
    /// which routes through [`ConfidenceRules`] and assigns
    /// `(Extracted, 1.0)`. Use [`Self::add_dependency_with_provenance`] for
    /// edges that come from a heuristic resolver or are unresolved.
    ///
    /// The public signature is preserved from the pre-metadata version: this
    /// method is the backward-compatible path used by every existing caller
    /// in the workspace.
    pub fn add_dependency(
        &mut self,
        source_id: &SymbolId,
        target_id: &SymbolId,
        dependency_type: DependencyType,
    ) -> Result<(), CallGraphError> {
        self.add_dependency_with_provenance(
            source_id,
            target_id,
            dependency_type,
            ExtractionContext::DirectExtraction,
        )
    }

    /// Adds a dependency edge with an explicit extraction context.
    ///
    /// The `(Provenance, confidence)` metadata is assigned by
    /// [`ConfidenceRules::assign`]. This is the **sole sanctioned path** for
    /// edge metadata assignment.
    ///
    /// # Errors
    ///
    /// * [`CallGraphError::SymbolNotFound`] if either symbol is unknown.
    /// * [`CallGraphError::InvalidConfidence`] if the rules service rejects
    ///   the `Heuristic` score (NaN, infinite, or out of `[0.0, 1.0]`).
    pub fn add_dependency_with_provenance(
        &mut self,
        source_id: &SymbolId,
        target_id: &SymbolId,
        dependency_type: DependencyType,
        ctx: ExtractionContext,
    ) -> Result<(), CallGraphError> {
        // Ensure both symbols exist
        if !self.symbols.contains_key(source_id) {
            return Err(CallGraphError::SymbolNotFound(source_id.clone()));
        }
        if !self.symbols.contains_key(target_id) {
            return Err(CallGraphError::SymbolNotFound(target_id.clone()));
        }

        // Route through the rules service. The only failure case is a bad
        // Heuristic score; the resulting (Provenance, f64) is guaranteed
        // to be in [0.0, 1.0] and finite.
        let (provenance, confidence) = ConfidenceRules::new()
            .assign(ctx)
            .map_err(CallGraphError::InvalidConfidence)?;

        // Add edge (overwrites any previous metadata for the same key).
        self.edges.entry(source_id.clone()).or_default().insert(
            (target_id.clone(), dependency_type),
            (provenance, confidence),
        );

        // Add reverse edge
        self.reverse_edges
            .entry(target_id.clone())
            .or_default()
            .insert(source_id.clone());

        Ok(())
    }

    /// Returns the symbol with the given ID
    pub fn get_symbol(&self, id: &SymbolId) -> Option<&Symbol> {
        self.symbols.get(id)
    }

    /// Returns all symbols matching the given name (case-insensitive)
    pub fn find_by_name(&self, name: &str) -> Vec<&Symbol> {
        let name_lower = name.to_lowercase();
        let mut results = Vec::new();
        if let Some(ids) = self.name_index.get(&name_lower) {
            for id in ids {
                if let Some(symbol) = self.symbols.get(id) {
                    results.push(symbol);
                }
            }
        }
        results
    }

    /// Returns all symbols in the graph, ordered by symbol id.
    ///
    /// The order is part of the contract of the aggregate: a list
    /// published from this walk comes out the same in every run of the
    /// same code.
    pub fn symbols(&self) -> impl Iterator<Item = &Symbol> {
        self.symbols.values()
    }

    /// Returns an iterator over symbol IDs and symbols, ordered by symbol
    /// id (see [`CallGraph::symbols`]).
    pub fn symbol_ids(&self) -> impl Iterator<Item = (&SymbolId, &Symbol)> {
        self.symbols.iter()
    }

    /// Returns the number of symbols in the graph
    pub fn symbol_count(&self) -> usize {
        self.symbols.len()
    }

    /// Returns the number of symbols the graph holds for one file.
    ///
    /// The file is matched by path suffix, component by component: the
    /// graph stores the paths it was built from, and a caller may hold the
    /// same file relative to the workspace root. A path therefore matches
    /// every stored path that ends with it.
    pub fn symbols_for_file(&self, file: &Path) -> usize {
        self.symbols()
            .filter(|s| Path::new(s.location().file()).ends_with(file))
            .count()
    }

    /// The number of symbols the graph holds for one file, as a count that
    /// knows whether it was measured.
    ///
    /// A graph with no symbols at all measured nothing: it is the absence
    /// of a measurement, not a measurement of zero. A caller that publishes
    /// the number can then say which of the two it is holding.
    pub fn symbol_count_for_file(&self, file: &Path) -> SymbolCount {
        if self.symbols.is_empty() {
            SymbolCount::Unmeasured
        } else {
            SymbolCount::Measured(self.symbols_for_file(file))
        }
    }

    /// The symbol count of every file, in one pass over the symbols.
    ///
    /// Asking [`CallGraph::symbols_for_file`] once per file walks every
    /// symbol once per file: files × symbols. A caller that needs the
    /// count of many files asks here instead, and the answer to each file
    /// is the same number `symbols_for_file` gives.
    pub fn file_symbol_counts(&self) -> FileSymbolCounts {
        let mut per_stored_file: HashMap<&str, usize> = HashMap::new();
        for symbol in self.symbols() {
            *per_stored_file.entry(symbol.location().file()).or_default() += 1;
        }

        // A path matches every stored path that ends with it, component by
        // component. Every suffix of a stored path is therefore a key that
        // counts that path's symbols, and the lookup is a single probe.
        let mut by_suffix: HashMap<PathBuf, usize> = HashMap::new();
        for (stored, count) in per_stored_file {
            let components: Vec<_> = Path::new(stored).components().collect();
            for start in 0..components.len() {
                let suffix: PathBuf = components[start..].iter().collect();
                *by_suffix.entry(suffix).or_default() += count;
            }
        }
        FileSymbolCounts { by_suffix }
    }

    /// Returns the number of edges in the graph
    pub fn edge_count(&self) -> usize {
        self.edges.values().map(|e| e.len()).sum()
    }

    /// Returns an iterator over all dependencies (edges) in the graph
    ///
    /// The edges come out ordered by source symbol id, then by target id
    /// and dependency type. The order is part of the contract of the
    /// aggregate: the same graph publishes the same list of edges on
    /// every run.
    /// The stable identity of one graph edge.
    ///
    /// An edge is its ordered endpoints and its dependency type: the same
    /// triple always yields the same id, in every process and every build
    /// over the same snapshot, and any change to an endpoint or to the
    /// type yields a different one. This is the single place that mints
    /// the id; `build_graph` and the call hierarchy both publish it, so
    /// the same edge carries the same id on every surface.
    pub fn relation_id(source: &SymbolId, target: &SymbolId, kind: DependencyType) -> String {
        let canonical = format!("{}\u{1f}{}\u{1f}{}", source.as_str(), target.as_str(), kind);
        let digest = Sha256::digest(canonical.as_bytes());
        let mut id = String::with_capacity(4 + 32);
        id.push_str("rel:");
        for byte in &digest[..16] {
            id.push_str(&format!("{byte:02x}"));
        }
        id
    }

    pub fn all_dependencies(
        &self,
    ) -> impl Iterator<Item = (&SymbolId, &SymbolId, &DependencyType)> {
        self.edges.iter().flat_map(|(source, targets)| {
            targets
                .iter()
                .map(move |((target, dep_type), _)| (source, target, dep_type))
        })
    }

    /// Returns an iterator over all dependencies with full metadata
    /// `(source, target, dep_type, provenance, confidence)`. Used by the
    /// snapshot executor to populate `EdgeResult.properties` so the
    /// conformance harness sees the same shape as the PG executor
    /// (e28-2-pr4-conformance).
    ///
    /// The edges come out in the same canonical order as
    /// [`Self::all_dependencies`].
    pub fn all_dependencies_with_metadata(
        &self,
    ) -> impl Iterator<Item = (&SymbolId, &SymbolId, &DependencyType, Provenance, f64)> {
        self.edges.iter().flat_map(|(source, targets)| {
            targets
                .iter()
                .map(move |((target, dep_type), (provenance, confidence))| {
                    (source, target, dep_type, *provenance, *confidence)
                })
        })
    }

    /// Returns all dependencies (outgoing edges) for a symbol
    pub fn dependencies(
        &self,
        id: &SymbolId,
    ) -> impl Iterator<Item = (&SymbolId, &DependencyType)> {
        self.edges
            .get(id)
            .map(|e| e.iter())
            .into_iter()
            .flatten()
            .map(|((target, dep_type), _)| (target, dep_type))
    }

    /// Returns the outgoing edges for a symbol along with their metadata.
    ///
    /// This is the additive metadata-aware counterpart of [`Self::dependencies`]
    /// and is the new API used by consumers that need to differentiate
    /// AST-extracted from heuristic edges.
    pub fn dependencies_with_metadata(
        &self,
        id: &SymbolId,
    ) -> impl Iterator<Item = (&SymbolId, &DependencyType, Provenance, f64)> {
        self.edges
            .get(id)
            .map(|e| e.iter())
            .into_iter()
            .flatten()
            .map(|((target, dep_type), (provenance, confidence))| {
                (target, dep_type, *provenance, *confidence)
            })
    }

    /// Returns the incoming edges of a symbol along with their metadata.
    ///
    /// The reverse index answers *who* points at a symbol; this answers
    /// *how*: the type of the dependency and the confidence the edge
    /// really carries. The metadata lives in the forward edges — the
    /// reverse index is a set of identifiers and carries nothing else —
    /// so it is looked up there.
    pub fn incoming_dependencies_with_metadata(
        &self,
        id: &SymbolId,
    ) -> Vec<(&SymbolId, &DependencyType, Provenance, f64)> {
        self.edges
            .iter()
            .flat_map(|(source, targets)| {
                targets
                    .iter()
                    .filter_map(move |((target, dep_type), (provenance, confidence))| {
                        if target == id {
                            Some((source, dep_type, *provenance, *confidence))
                        } else {
                            None
                        }
                    })
            })
            .collect()
    }

    /// The edges that leave a symbol, and the edges of everything it
    /// reaches, up to `depth` hops away.
    ///
    /// The depth is a distance and not a quota: a depth of one is the
    /// edges that touch the symbol, and a depth of two also brings the
    /// edges that touch what the first ones touch. Each edge is
    /// published once, with the metadata the edge really carries.
    pub fn dependencies_within_depth(
        &self,
        id: &SymbolId,
        depth: usize,
    ) -> Vec<(SymbolId, DependencyType, Provenance, f64)> {
        self.within_depth(id, depth, |graph, node| {
            graph
                .dependencies_with_metadata(node)
                .map(|(target, dep_type, provenance, confidence)| {
                    (target.clone(), *dep_type, provenance, confidence)
                })
                .collect()
        })
    }

    /// The edges that arrive at a symbol, and the edges of everything
    /// that reaches it, up to `depth` hops away.
    ///
    /// The counterpart of [`Self::dependencies_within_depth`]: the walk
    /// goes the other way and the metadata comes from the same edges.
    pub fn dependents_within_depth(
        &self,
        id: &SymbolId,
        depth: usize,
    ) -> Vec<(SymbolId, DependencyType, Provenance, f64)> {
        self.within_depth(id, depth, |graph, node| {
            graph
                .incoming_dependencies_with_metadata(node)
                .into_iter()
                .map(|(source, dep_type, provenance, confidence)| {
                    (source.clone(), *dep_type, provenance, confidence)
                })
                .collect()
        })
    }

    /// The walk both directions share: one hop at a time, until the
    /// depth runs out or the frontier runs dry.
    ///
    /// A symbol that the walk comes back to is not published twice: the
    /// first time it is reached is the edge that counts.
    fn within_depth(
        &self,
        root: &SymbolId,
        depth: usize,
        step: impl Fn(&Self, &SymbolId) -> Vec<(SymbolId, DependencyType, Provenance, f64)>,
    ) -> Vec<(SymbolId, DependencyType, Provenance, f64)> {
        let mut seen: HashSet<SymbolId> = HashSet::new();
        seen.insert(root.clone());
        let mut frontier = vec![root.clone()];
        let mut collected = Vec::new();
        for _ in 0..depth {
            let mut next = Vec::new();
            for node in &frontier {
                for (target, dep_type, provenance, confidence) in step(self, node) {
                    if seen.insert(target.clone()) {
                        collected.push((target.clone(), dep_type, provenance, confidence));
                        next.push(target);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        collected
    }

    /// Returns an iterator over every edge in the graph with full metadata.
    ///
    /// Used by the persistence layer (PostgreSQL via
    /// `cognicode-core::infrastructure::persistence`) and the explorer
    /// adapter.
    ///
    /// The edges come out in the same canonical order as
    /// [`Self::all_dependencies`]: by source symbol id, then by target id
    /// and dependency type.
    pub fn edges_with_metadata(
        &self,
    ) -> impl Iterator<Item = (SymbolId, SymbolId, DependencyType, Provenance, f64)> {
        self.edges
            .iter()
            .flat_map(|(source, targets)| {
                targets
                    .iter()
                    .map(move |((target, dep_type), (provenance, confidence))| {
                        (
                            source.clone(),
                            target.clone(),
                            *dep_type,
                            *provenance,
                            *confidence,
                        )
                    })
            })
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// Returns all dependents (incoming edges) for a symbol
    ///
    /// The dependents come out ordered by symbol id: the graph
    /// publishes its shape in a canonical order, so the same graph
    /// gives the same list on every run.
    pub fn dependents(&self, id: &SymbolId) -> impl Iterator<Item = &SymbolId> + '_ {
        self.reverse_edges
            .get(id)
            .map(|deps| deps.iter())
            .into_iter()
            .flatten()
    }

    /// Returns true if there's a path from source to target
    pub fn has_path(&self, source: &SymbolId, target: &SymbolId) -> bool {
        self.find_path(source, target).is_some()
    }

    /// Finds the shortest path from source to target if one exists (BFS)
    ///
    /// The path is made of edges the graph holds: every two consecutive
    /// symbols of it are joined by one, and no symbol appears twice. It
    /// starts at `source` and ends at `target`.
    ///
    /// This is the core's answer to the question of the shortest path
    /// between two symbols: the surfaces that publish the question ask
    /// here, and the limit they publish is counted in edges.
    pub fn find_path(&self, source: &SymbolId, target: &SymbolId) -> Option<Vec<SymbolId>> {
        self.find_path_with_max_depth(source, target, 0)
    }

    /// Finds the shortest path from source to target if one exists, limited by max_depth (BFS)
    ///
    /// If max_depth is 0, no depth limit is applied. A path of exactly
    /// `max_depth` edges is found; a longer one is not.
    ///
    /// The limit is counted in EDGES. A surface that counts its limit in
    /// the symbols of the path converts it at its own boundary: a path of
    /// `D` symbols has `D - 1` edges.
    // TODO(Phase 4b): Delegate to petgraph::algo::astar when CallGraph migrates to StableGraph internally
    pub fn find_path_with_max_depth(
        &self,
        source: &SymbolId,
        target: &SymbolId,
        max_depth: usize,
    ) -> Option<Vec<SymbolId>> {
        if source == target {
            return Some(vec![source.clone()]);
        }
        let mut visited = HashSet::new();
        let mut predecessor: HashMap<SymbolId, SymbolId> = HashMap::new();
        // A breadth-first frontier: the first time the walk meets the target
        // is at the smallest number of hops, so the path that comes out is
        // the shortest one the graph holds.
        let mut frontier = VecDeque::from([(source.clone(), 0usize)]);
        visited.insert(source.clone());

        while let Some((current, depth)) = frontier.pop_front() {
            if max_depth > 0 && depth >= max_depth {
                continue;
            }
            let Some(dependencies) = self.edges.get(&current) else {
                continue;
            };
            for (next, _) in dependencies.keys() {
                if next == target {
                    return Some(path_to_target(&predecessor, &current, target));
                }
                if visited.insert(next.clone()) {
                    predecessor.insert(next.clone(), current.clone());
                    frontier.push_back((next.clone(), depth + 1));
                }
            }
        }
        None
    }

    /// Returns all symbols that depend on the given symbol (transitively).
    ///
    /// The traversal follows the edges of the exact id and nothing else: a
    /// symbol that merely shares the NAME of `id` is another symbol, and its
    /// callers are not dependents of this one. Resolving a name to an id is
    /// [`crate::domain::services::resolve_target`]'s job, before this call.
    pub fn find_all_dependents(&self, id: &SymbolId) -> HashSet<SymbolId> {
        let mut result = HashSet::new();
        let mut to_visit: Vec<SymbolId> = vec![id.clone()];

        while let Some(current) = to_visit.pop() {
            for dependent in self.dependents(&current) {
                if result.insert(dependent.clone()) {
                    to_visit.push(dependent.clone());
                }
            }
        }

        result
    }

    /// Returns all symbols that this symbol depends on (transitively)
    pub fn find_all_dependencies(&self, id: &SymbolId) -> HashSet<SymbolId> {
        let mut result = HashSet::new();
        let mut to_visit: Vec<SymbolId> = vec![id.clone()];

        while let Some(current) = to_visit.pop() {
            for (dependency, _) in self.dependencies(&current) {
                if result.insert(dependency.clone()) {
                    to_visit.push(dependency.clone());
                }
            }
        }

        result
    }

    /// Returns the direct callers of a symbol
    ///
    /// The callers come out ordered by symbol id: the graph publishes
    /// its shape in a canonical order, so the same graph gives the same
    /// list on every run.
    pub fn callers(&self, id: &SymbolId) -> Vec<SymbolId> {
        self.reverse_edges
            .get(id)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Returns the direct callers of a symbol with each relation's metadata.
    ///
    /// Parallel relations from one source to this symbol remain separate, in
    /// the same canonical order as [`Self::callees_with_metadata`].
    pub fn callers_with_metadata(
        &self,
        id: &SymbolId,
    ) -> Vec<(SymbolId, DependencyType, Provenance, f64)> {
        self.reverse_edges
            .get(id)
            .into_iter()
            .flatten()
            .flat_map(|source| {
                self.edges
                    .get(source)
                    .into_iter()
                    .flat_map(|outgoing| outgoing.iter())
                    .filter(|((target, _), _)| target == id)
                    .map(move |((_, kind), (provenance, confidence))| {
                        (source.clone(), *kind, *provenance, *confidence)
                    })
            })
            .collect()
    }

    /// Returns the direct callees of a symbol
    ///
    /// The callees come out ordered by symbol id and then by dependency
    /// type, the same canonical order the callers come out in.
    pub fn callees(&self, id: &SymbolId) -> Vec<(SymbolId, DependencyType)> {
        self.edges
            .get(id)
            .map(|e| e.iter().map(|((id, dep), _)| (id.clone(), *dep)).collect())
            .unwrap_or_default()
    }

    /// Returns the direct callees of a symbol along with their metadata.
    ///
    /// Mirrors [`Self::callees`] but also returns `Provenance` and
    /// `confidence` for every edge. Used by the explorer adapter when it
    /// needs to surface edge trust information to downstream consumers.
    pub fn callees_with_metadata(
        &self,
        id: &SymbolId,
    ) -> Vec<(SymbolId, DependencyType, Provenance, f64)> {
        self.edges
            .get(id)
            .map(|e| {
                e.iter()
                    .map(|((target, dep), (provenance, confidence))| {
                        (target.clone(), *dep, *provenance, *confidence)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Traverses callees (outgoing edges) up to max_depth
    ///
    /// Returns a list of CallEntry for each callee found at each depth level.
    /// Uses MAX_DEPTH as the default maximum if not specified.
    pub fn traverse_callees(&self, id: &SymbolId, max_depth: u8) -> Vec<CallEntry> {
        self.traverse_callees_impl(id, max_depth, 0)
    }

    fn traverse_callees_impl(
        &self,
        id: &SymbolId,
        max_depth: u8,
        current_depth: u8,
    ) -> Vec<CallEntry> {
        let mut result = Vec::new();
        if current_depth >= max_depth {
            return result;
        }
        if let Some(edges) = self.edges.get(id) {
            for ((callee_id, _), _) in edges.iter() {
                if let Some(symbol) = self.get_symbol(callee_id) {
                    let location = symbol.location();
                    result.push(CallEntry {
                        symbol_id: callee_id.clone(),
                        symbol_name: symbol.name().to_string(),
                        file: location.file().to_string(),
                        line: location.line(),
                        column: location.column(),
                        depth: current_depth + 1,
                    });
                    if current_depth + 1 < max_depth {
                        let sub_entries =
                            self.traverse_callees_impl(callee_id, max_depth, current_depth + 1);
                        result.extend(sub_entries);
                    }
                }
            }
        }
        result
    }

    /// Traverses callers (incoming edges) up to max_depth
    ///
    /// Returns a list of CallEntry for each caller found at each depth level.
    /// Uses MAX_DEPTH as the default maximum if not specified.
    pub fn traverse_callers(&self, id: &SymbolId, max_depth: u8) -> Vec<CallEntry> {
        self.traverse_callers_impl(id, max_depth, 0)
    }

    fn traverse_callers_impl(
        &self,
        id: &SymbolId,
        max_depth: u8,
        current_depth: u8,
    ) -> Vec<CallEntry> {
        let mut result = Vec::new();
        if current_depth >= max_depth {
            return result;
        }
        if let Some(callers_set) = self.reverse_edges.get(id) {
            for caller_id in callers_set.iter() {
                if let Some(symbol) = self.get_symbol(caller_id) {
                    let location = symbol.location();
                    result.push(CallEntry {
                        symbol_id: caller_id.clone(),
                        symbol_name: symbol.name().to_string(),
                        file: location.file().to_string(),
                        line: location.line(),
                        column: location.column(),
                        depth: current_depth + 1,
                    });
                    if current_depth + 1 < max_depth {
                        let sub_entries =
                            self.traverse_callers_impl(caller_id, max_depth, current_depth + 1);
                        result.extend(sub_entries);
                    }
                }
            }
        }
        result
    }

    /// Returns the fan-in (number of direct callers) for a symbol
    pub fn fan_in(&self, id: &SymbolId) -> usize {
        self.reverse_edges.get(id).map(|s| s.len()).unwrap_or(0)
    }

    /// Returns the fan-out (number of direct callees) for a symbol
    pub fn fan_out(&self, id: &SymbolId) -> usize {
        self.edges.get(id).map(|e| e.len()).unwrap_or(0)
    }

    /// Exports the call graph as a Mermaid flowchart with options
    ///
    /// When root is provided, exports only the subgraph rooted at that symbol.
    /// When max_depth is provided, limits the traversal depth.
    pub fn to_mermaid_with_options(&self, title: &str, options: &MermaidOptions) -> String {
        let mut mermaid = String::new();

        // Determine which symbols to include
        let symbols_to_export: Vec<Symbol> = if let Some(ref root_name) = options.root {
            let root_symbols = self.find_by_name(root_name);
            if root_symbols.is_empty() {
                // Root not found, return empty graph
                return "flowchart TD\n    %% Root symbol not found".to_string();
            }
            // Get the FQN of the root symbol to filter descendants
            let root_fqn = root_symbols[0].fully_qualified_name().to_lowercase();
            self.symbols
                .values()
                .filter(|s| {
                    let fqn = s.fully_qualified_name().to_lowercase();
                    fqn == root_fqn || fqn.starts_with(&format!("{}::", root_fqn))
                })
                .cloned()
                .collect()
        } else {
            self.symbols.values().cloned().collect()
        };

        // The diagram is published, so its order has to be a promise: the
        // graph holds its symbols in a map, and a map's order is not one.
        // The symbols are sorted by their identity, and the filter (when
        // there is one) decides which of them the diagram holds.
        let module_filter = options.module_filter.as_deref().filter(|f| !f.is_empty());
        let mut symbols_to_export: Vec<Symbol> = symbols_to_export
            .into_iter()
            .filter(|symbol| match module_filter {
                Some(filter) => symbol.location().file().contains(filter),
                None => true,
            })
            .collect();
        symbols_to_export.sort_by(|a, b| a.fully_qualified_name().cmp(b.fully_qualified_name()));

        // Build node declarations
        mermaid.push_str("flowchart TD\n");
        mermaid.push_str(&format!("    %% {}\n", title));

        // Add node declarations for selected symbols
        for symbol in &symbols_to_export {
            let id = SymbolId::new(symbol.fully_qualified_name());
            let safe_id = id
                .as_str()
                .replace([':', '(', ')', '<', '>', '{', '}'], "_");
            let name = symbol.name();
            let kind = format!("{:?}", symbol.kind());
            mermaid.push_str(&format!("    {}[{} ({})]\n", safe_id, name, kind));
        }

        // Create a set of symbol IDs for quick lookup
        let symbol_ids: std::collections::HashSet<_> = symbols_to_export
            .iter()
            .map(|s| SymbolId::new(s.fully_qualified_name()))
            .collect();

        // Add edges based on whether we have a root or not
        if options.root.is_some() {
            // For subgraph with root, traverse up to max_depth
            let max_depth = if options.max_depth > 0 {
                options.max_depth
            } else {
                3
            };
            let mut visited = std::collections::HashSet::new();
            for symbol_id in &symbol_ids {
                self.collect_mermaid_edges_recursive(
                    symbol_id,
                    max_depth,
                    0,
                    &symbol_ids,
                    &mut visited,
                    &mut mermaid,
                );
            }
        } else {
            // For full graph, add all edges between exported symbols.
            // The edges are sorted for the same reason the symbols are:
            // the document is published, and its order has to be a
            // promise rather than an accident of the map.
            let mut edges_to_draw: Vec<(String, String, &'static str)> = Vec::new();
            for (source_id, edges) in &self.edges {
                if !symbol_ids.contains(source_id) {
                    continue;
                }
                let safe_source = source_id
                    .as_str()
                    .replace([':', '(', ')', '<', '>', '{', '}'], "_");
                for (target_id, dep_type) in edges.keys() {
                    if !symbol_ids.contains(target_id) {
                        continue;
                    }
                    let safe_target = target_id
                        .as_str()
                        .replace([':', '(', ')', '<', '>', '{', '}'], "_");
                    edges_to_draw.push((
                        safe_source.clone(),
                        safe_target.clone(),
                        mermaid_edge_label(dep_type),
                    ));
                }
            }
            edges_to_draw.sort();
            for (source, target, label) in edges_to_draw {
                mermaid.push_str(&format!("    {} -->|{}| {}\n", source, label, target));
            }
        }

        mermaid
    }

    /// Helper to collect Mermaid edges recursively for a subgraph
    fn collect_mermaid_edges_recursive(
        &self,
        symbol_id: &SymbolId,
        max_depth: u8,
        current_depth: u8,
        allowed_symbols: &std::collections::HashSet<SymbolId>,
        visited: &mut std::collections::HashSet<SymbolId>,
        mermaid: &mut String,
    ) {
        if current_depth >= max_depth || visited.contains(symbol_id) {
            return;
        }
        visited.insert(symbol_id.clone());

        if let Some(dependencies) = self.edges.get(symbol_id) {
            let safe_source = symbol_id
                .as_str()
                .replace([':', '(', ')', '<', '>', '{', '}'], "_");
            let mut targets: Vec<&(SymbolId, DependencyType)> = dependencies.keys().collect();
            targets.sort_by_key(|(target_id, _)| target_id.clone());
            for (target_id, dep_type) in targets {
                if !allowed_symbols.contains(target_id) {
                    continue;
                }
                let safe_target = target_id
                    .as_str()
                    .replace([':', '(', ')', '<', '>', '{', '}'], "_");
                mermaid.push_str(&format!(
                    "    {} -->|{}| {}\n",
                    safe_source,
                    mermaid_edge_label(dep_type),
                    safe_target
                ));
                self.collect_mermaid_edges_recursive(
                    target_id,
                    max_depth,
                    current_depth + 1,
                    allowed_symbols,
                    visited,
                    mermaid,
                );
            }
        }
    }

    /// Returns all root symbols (symbols with no incoming edges).
    ///
    /// UAT-U10 (JOURNAL §88): the result is canonically ordered so that
    /// consumers printing this list (CLI `graph entry-points`, MCP
    /// handlers) are deterministic run-over-run and across versions;
    /// the underlying HashMap iteration order must not leak.
    pub fn roots(&self) -> Vec<SymbolId> {
        let mut roots: Vec<SymbolId> = self
            .symbols
            .keys()
            .filter(|id| !self.reverse_edges.contains_key(id) || self.reverse_edges[id].is_empty())
            .cloned()
            .collect();
        roots.sort();
        roots
    }

    /// Returns all leaf symbols (symbols with no outgoing edges),
    /// canonically ordered (see [`CallGraph::roots`]).
    pub fn leaves(&self) -> Vec<SymbolId> {
        let mut leaves: Vec<SymbolId> = self
            .symbols
            .keys()
            .filter(|id| !self.edges.contains_key(id) || self.edges[id].is_empty())
            .cloned()
            .collect();
        leaves.sort();
        leaves
    }

    /// Returns all dead code symbols (not reachable from any entry point).
    ///
    /// Dead code = callable or type definition symbols that are NOT reachable
    /// from any entry point via outgoing edges.
    ///
    /// Entry points are symbols with no incoming edges (roots).
    pub fn find_dead_code(&self) -> Vec<SymbolId> {
        // BFS from all roots to find reachable symbols
        let mut live = HashSet::new();
        let mut queue: Vec<SymbolId> = self.roots();

        while let Some(id) = queue.pop() {
            if live.insert(id.clone()) {
                // Add all callees to the queue
                for (target, _) in self.dependencies(&id) {
                    if !live.contains(target) {
                        queue.push(target.clone());
                    }
                }
            }
        }

        // Dead code = callable or type_def symbols NOT in live set
        self.symbols
            .keys()
            .filter(|id| {
                !live.contains(id)
                    && self
                        .get_symbol(id)
                        .map(|s| {
                            let kind = s.kind();
                            kind.is_callable() || kind.is_type_definition()
                        })
                        .unwrap_or(false)
            })
            .cloned()
            .collect()
    }

    /// Extracts the module path from a file path (parent directory).
    fn module_from_file(file: &str) -> String {
        std::path::Path::new(file)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| file.to_string())
    }

    /// Returns all modules in the graph (unique parent directories of symbol files).
    pub fn modules(&self) -> HashSet<String> {
        self.symbols
            .values()
            .map(|s| Self::module_from_file(s.location().file()))
            .collect()
    }

    /// Finds module dependencies using Tarjan SCC for cycle detection.
    ///
    /// Returns a tuple of:
    /// - modules: Vec of (module, depends_on, depended_by, coupling_score)
    /// - cycles: Vec of cycles (each cycle is a Vec of module names)
    /// - coupling_matrix: Map of (from, to) -> edge count
    ///
    /// The three lists come out in a canonical order, and that is part of
    /// the contract: the modules by name, the ones each module depends on
    /// and the ones that depend on it by name, the coupling matrix by
    /// (from, to), and the cycles with their members by name and the
    /// cycles among themselves in that same order.
    ///
    /// The reason is that a hash map iterates in an order that differs
    /// per instance, and the answer is published: the same project
    /// published its modules in a different order on every run.
    pub fn find_module_dependencies(
        &self,
    ) -> (
        Vec<(String, Vec<String>, Vec<String>, usize)>,
        Vec<Vec<String>>,
        BTreeMap<(String, String), usize>,
    ) {
        // Step 1: Build module-level edges from symbol edges
        //
        // The accumulators are ordered ones, so the lists they hold come
        // out in a canonical order, and so do the edges of the graph of
        // modules below.
        let mut module_edges: BTreeMap<(String, String), usize> = BTreeMap::new();
        let mut module_outgoing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut module_incoming: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for (source_id, targets) in &self.edges {
            let source_module = self
                .get_symbol(source_id)
                .map(|s| Self::module_from_file(s.location().file()))
                .unwrap_or_default();

            for (target_id, _) in targets.keys() {
                let target_module = self
                    .get_symbol(target_id)
                    .map(|s| Self::module_from_file(s.location().file()))
                    .unwrap_or_default();

                if source_module != target_module
                    && !source_module.is_empty()
                    && !target_module.is_empty()
                {
                    *module_edges
                        .entry((source_module.clone(), target_module.clone()))
                        .or_insert(0) += 1;
                    module_outgoing
                        .entry(source_module.clone())
                        .or_default()
                        .insert(target_module.clone());
                    module_incoming
                        .entry(target_module.clone())
                        .or_default()
                        .insert(source_module.clone());
                }
            }
        }

        // Step 2: Get all modules
        //
        // The set is ordered, so the list of modules comes out by name —
        // and the indices of the graph of modules below come with it, so
        // the traversal that finds the cycles walks the graph the same
        // way every time.
        let all_modules: BTreeSet<String> = module_outgoing
            .keys()
            .cloned()
            .chain(module_incoming.keys().cloned())
            .collect();

        // Step 3: Build module graph for Tarjan SCC
        // Map module name to index for petgraph
        let module_list: Vec<String> = all_modules.into_iter().collect();
        let module_index: HashMap<&String, usize> = module_list
            .iter()
            .enumerate()
            .map(|(i, m)| (m, i))
            .collect();

        use petgraph::graph::{DiGraph, NodeIndex};
        let mut graph: DiGraph<(), ()> = DiGraph::new();
        // Add nodes
        for _ in &module_list {
            graph.add_node(());
        }
        // Add edges
        for (src, dst) in module_edges.keys() {
            if let (Some(&si), Some(&di)) = (module_index.get(src), module_index.get(dst)) {
                graph.add_edge(NodeIndex::new(si), NodeIndex::new(di), ());
            }
        }

        // Step 4: Run Tarjan SCC to find cycles
        use petgraph::algo::tarjan_scc;
        let sccs = tarjan_scc(&graph);
        // The members of a cycle are a set, and the set is published in
        // name order; the cycles are published in that same order among
        // themselves. The traversal hands them over in the order it
        // pops them, which is canonical but arbitrary — and a published
        // answer is better when it can be compared with another one.
        let mut cycles: Vec<Vec<String>> = sccs
            .into_iter()
            .filter(|scc| scc.len() > 1)
            .map(|scc| {
                let mut members: Vec<String> = scc
                    .iter()
                    .map(|&idx| module_list[idx.index()].clone())
                    .collect();
                members.sort();
                members
            })
            .collect();
        cycles.sort();

        // Step 5: Build result
        let modules: Vec<(String, Vec<String>, Vec<String>, usize)> = module_list
            .into_iter()
            .map(|module| {
                let depends_on: Vec<String> = module_outgoing
                    .get(&module)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                let depended_by: Vec<String> = module_incoming
                    .get(&module)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                let coupling_score: usize = depends_on
                    .iter()
                    .map(|m| {
                        module_edges
                            .get(&(module.clone(), m.clone()))
                            .copied()
                            .unwrap_or(0)
                    })
                    .sum();
                (module, depends_on, depended_by, coupling_score)
            })
            .collect();

        (modules, cycles, module_edges)
    }

    /// Removes a symbol and all its edges from the graph
    pub fn remove_symbol(&mut self, id: &SymbolId) -> Option<Symbol> {
        if let Some(symbol) = self.symbols.remove(id) {
            // Remove all outgoing edges
            if let Some(deps) = self.edges.remove(id) {
                for ((target, _), _) in deps {
                    if let Some(rev) = self.reverse_edges.get_mut(&target) {
                        rev.remove(id);
                    }
                }
            }
            // Remove all incoming edges
            if let Some(callers) = self.reverse_edges.remove(id) {
                for caller in callers {
                    if let Some(edges) = self.edges.get_mut(&caller) {
                        edges.retain(|(t, _), _| t != id);
                    }
                }
            }
            // Clean up name_index
            let base_name = symbol.name().to_lowercase();
            if let Some(ids) = self.name_index.get_mut(&base_name) {
                ids.retain(|sid| sid != id);
                if ids.is_empty() {
                    self.name_index.remove(&base_name);
                }
            }
            Some(symbol)
        } else {
            None
        }
    }

    /// Applies a batch of graph events incrementally
    ///
    /// This allows for efficient updates when files change, rather than
    /// rebuilding the entire graph from scratch.
    pub fn apply_events(&mut self, events: &[GraphEvent]) -> Result<(), CallGraphError> {
        for event in events {
            match event {
                GraphEvent::SymbolAdded(e) => {
                    let symbol = Symbol::new(e.name.clone(), e.kind, e.location.clone());
                    self.add_symbol(symbol);
                }
                GraphEvent::SymbolRemoved(e) => {
                    let id = SymbolId::new(e.location.fully_qualified_name());
                    self.remove_symbol(&id);
                }
                GraphEvent::SymbolModified(e) => {
                    // For modifications, we update the symbol's location and signature
                    let old_id = SymbolId::new(e.old_location.fully_qualified_name());
                    if let Some(symbol) = self.symbols.remove(&old_id) {
                        // Create updated symbol
                        let new_symbol =
                            Symbol::new(e.name.clone(), *symbol.kind(), e.new_location.clone());
                        let new_id = SymbolId::new(e.new_location.fully_qualified_name());

                        // Re-add with new ID, preserving edges if possible
                        let old_edges = self.edges.remove(&old_id);
                        let old_callers = self.reverse_edges.remove(&old_id);

                        self.symbols.insert(new_id.clone(), new_symbol);
                        self.edges
                            .insert(new_id.clone(), old_edges.unwrap_or_default());
                        if let Some(callers) = old_callers {
                            self.reverse_edges.insert(new_id.clone(), callers);
                        }

                        // Update references in callers' edges
                        for caller_id in
                            self.reverse_edges.get(&new_id).cloned().unwrap_or_default()
                        {
                            if let Some(edges) = self.edges.get_mut(&caller_id) {
                                let old_target = (old_id.clone(), DependencyType::Calls);
                                let new_target = (new_id.clone(), DependencyType::Calls);
                                // Preserve the metadata (Provenance, confidence)
                                // when remapping the key from old to new id.
                                if let Some(meta) = edges.remove(&old_target) {
                                    edges.insert(new_target, meta);
                                }
                            }
                        }
                    }
                }
                GraphEvent::DependencyAdded(e) => {
                    let source_id = SymbolId::new(format!("{}:0:0", e.source_name));
                    let target_id = SymbolId::new(format!("{}:0:0", e.target_name));
                    let _ = self.add_dependency(&source_id, &target_id, e.dependency_type);
                }
                GraphEvent::DependencyRemoved(e) => {
                    let source_id = SymbolId::new(format!("{}:0:0", e.source_name));
                    let target_id = SymbolId::new(format!("{}:0:0", e.target_name));
                    if let Some(edges) = self.edges.get_mut(&source_id) {
                        edges.retain(|(t, dt), _| t != &target_id || dt != &e.dependency_type);
                    }
                    if let Some(callers) = self.reverse_edges.get_mut(&target_id) {
                        callers.remove(&source_id);
                    }
                }
                // Graph-level events are not applicable to symbol-level apply_events
                GraphEvent::GraphReplaced
                | GraphEvent::GraphCleared
                | GraphEvent::GraphModified => {
                    // No-op: these events are handled at the GraphCache level
                }
            }
        }
        Ok(())
    }
}

impl Default for CallGraph {
    fn default() -> Self {
        Self::new()
    }
}

/// Unique identifier for a symbol in the call graph
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SymbolId(String);

impl SymbolId {
    /// Creates a new SymbolId
    pub fn new(id: impl AsRef<str>) -> Self {
        Self(id.as_ref().to_string())
    }

    /// Returns the identifier as a string
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SymbolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Error type for CallGraph operations
#[derive(Debug, thiserror::Error)]
pub enum CallGraphError {
    #[error("Symbol not found: {0}")]
    SymbolNotFound(SymbolId),

    #[error("Symbol already exists: {0}")]
    SymbolAlreadyExists(SymbolId),

    /// The extraction context (typically a `Heuristic` score) was rejected
    /// by [`crate::domain::services::ConfidenceRules`].
    #[error("invalid confidence: {0}")]
    InvalidConfidence(#[source] crate::domain::services::ConfidenceError),
}

// ---------------------------------------------------------------------------
// CallGraphV1 — legacy bincode shadow type.
//
// The pre-metadata `CallGraph` stored edges as a `HashSet<(SymbolId, DependencyType)>`
// without any provenance or confidence. The bincode wire-format of the old
// `CallGraph` is therefore *not* the same as the new one (HashSet vs
// HashMap, missing metadata tuple). To keep existing on-disk blobs loadable
// across the upgrade, this shadow struct mirrors the **old** shape so that
// `bincode` can decode legacy blobs into it. [`CallGraphV1::into_v2`] then
// lifts the data into a v2 `CallGraph` with `(Extracted, 1.0)` defaults
// applied to every edge.
//
// This type is `#[deprecated]` and only exists to support the one-time
// migration from v1 to v2 blobs. It will be removed after one release
// cycle.
// ---------------------------------------------------------------------------
/// Pre-metadata shape of `CallGraph` used by the v1 bincode blob format.
///
/// **Deprecated** — only used to decode legacy v1 blobs. Use [`CallGraph`]
/// for all new code.
#[allow(deprecated)] // allow the deprecated attribute below to apply cleanly
#[deprecated(
    since = "0.0.0",
    note = "CallGraphV1 is a one-time migration shim; remove after one release cycle"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallGraphV1 {
    // `pub` because the only consumer is migration code (e.g.
    // `VersionedBlob::decode` from the retired workspace-internal
    // SQLite-backed persistence layer) plus integration tests that
    // need to hand-craft v1 blobs. Keeping the fields public lets those
    // tests build a v1 graph directly without exposing a builder
    // API that will be deleted in one release cycle anyway.
    pub symbols: HashMap<SymbolId, Symbol>,
    pub edges: HashMap<SymbolId, HashSet<(SymbolId, DependencyType)>>,
    pub reverse_edges: HashMap<SymbolId, HashSet<SymbolId>>,
    pub name_index: HashMap<String, Vec<SymbolId>>,
}

#[allow(deprecated)]
impl CallGraphV1 {
    /// Construct an empty `CallGraphV1`. Visible so migration tests
    /// (in the persistence layer and `cognicode-core`) can hand-craft a v1
    /// graph and roundtrip it through the v2 read path.
    pub fn new() -> Self {
        Self {
            symbols: HashMap::new(),
            edges: HashMap::new(),
            reverse_edges: HashMap::new(),
            name_index: HashMap::new(),
        }
    }
}

#[allow(deprecated)]
impl Default for CallGraphV1 {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(deprecated)]
impl CallGraphV1 {
    /// Lift a legacy v1 graph into the current v2 shape, assigning
    /// `(Provenance::Extracted, 1.0)` to every edge. The metadata is
    /// always `Extracted` because pre-metadata v1 graphs had no notion
    /// of confidence — they were all produced by direct AST extraction.
    pub fn into_v2(self) -> CallGraph {
        let mut out = CallGraph::new();
        // Copy symbols verbatim.
        for (id, sym) in self.symbols.into_iter() {
            // We have to bypass `add_symbol` (which derives an id from
            // the symbol's fully-qualified name) to preserve the
            // original id exactly.
            out.symbols.insert(id.clone(), sym);
            out.edges.entry(id.clone()).or_default();
            out.reverse_edges.entry(id).or_default();
        }
        // Copy name_index. We do best-effort: if a name was already
        // added by `out.symbols.insert` we would have lost it, so we
        // re-derive it by walking the symbols map.
        for (id, sym) in out.symbols.iter() {
            out.name_index
                .entry(sym.name().to_lowercase())
                .or_default()
                .push(id.clone());
        }
        // Copy edges, attaching (Extracted, 1.0) to each.
        for (source, deps) in self.edges.into_iter() {
            for (target, dep) in deps.into_iter() {
                out.edges
                    .entry(source.clone())
                    .or_default()
                    .insert((target.clone(), dep), (Provenance::Extracted, 1.0));
                out.reverse_edges
                    .entry(target)
                    .or_default()
                    .insert(source.clone());
            }
        }
        out
    }
}

use std::fmt;

/// The label a Mermaid edge carries.
///
/// One table for the three renderers that used to carry their own: a
/// diagram whose edges say "calls" in one place and "Calls" in another
/// is two diagrams.
fn mermaid_edge_label(dep_type: &DependencyType) -> &'static str {
    match dep_type {
        DependencyType::Calls => "calls",
        DependencyType::Imports => "imports",
        DependencyType::Inherits => "inherits",
        DependencyType::UsesGeneric => "uses_generic",
        DependencyType::References => "references",
        DependencyType::Defines => "defines",
        DependencyType::AnnotatedBy => "annotated_by",
        DependencyType::Contains => "contains",
    }
}

/// The path a breadth-first walk took to reach `target`.
///
/// The walk says which symbol every discovered symbol came from, so the
/// path is read backwards from the last hop: the symbol whose edge reaches
/// the target, and every symbol before it. The walk starts at a symbol
/// that has no predecessor, so the path ends where the walk started.
fn path_to_target(
    predecessor: &HashMap<SymbolId, SymbolId>,
    last: &SymbolId,
    target: &SymbolId,
) -> Vec<SymbolId> {
    let mut path = vec![target.clone(), last.clone()];
    let mut step = last.clone();
    while let Some(previous) = predecessor.get(&step) {
        path.push(previous.clone());
        step = previous.clone();
    }
    path.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relation_ids_are_stable_and_keyed_by_endpoints_and_type() {
        let a = SymbolId::new("a@src/one.rs:1");
        let b = SymbolId::new("b@src/one.rs:10");
        let id = CallGraph::relation_id(&a, &b, DependencyType::Calls);
        assert!(id.starts_with("rel:"), "el id nombra su clase: {id}");
        assert_eq!(
            id,
            CallGraph::relation_id(&a, &b, DependencyType::Calls),
            "misma arista, mismo id en cada ejecucion"
        );
        assert_ne!(
            id,
            CallGraph::relation_id(&b, &a, DependencyType::Calls),
            "la direccion es parte de la arista"
        );
        assert_ne!(
            id,
            CallGraph::relation_id(&a, &b, DependencyType::Imports),
            "el tipo de dependencia es parte de la arista"
        );
    }

    /// The count of every file, measured in one pass, is the number the
    /// per-file question gives — for a path relative to the root, for the
    /// stored absolute path, for a name that is the tail of two files and
    /// for a name that only ends with the same letters.
    #[test]
    fn the_counts_of_all_files_match_the_count_of_each_file() {
        let mut graph = CallGraph::new();
        let stored = [
            ("/w/a/mod.rs", 3),
            ("/w/b/mod.rs", 2),
            ("/w/src/bar.rs", 4),
            ("/w/src/r.rs", 1),
        ];
        for (file, count) in stored {
            for i in 0..count {
                graph.add_symbol(Symbol::new(
                    format!("sym{i}"),
                    SymbolKind::Function,
                    Location::new(file, (i + 1) as u32, 1),
                ));
            }
        }

        let counts = graph.file_symbol_counts();
        for query in [
            "mod.rs",
            "a/mod.rs",
            "b/mod.rs",
            "xa/mod.rs",
            "src/bar.rs",
            "bar.rs",
            "r.rs",
            "src/r.rs",
            "/w/src/bar.rs",
            "missing.rs",
        ] {
            assert_eq!(
                counts.for_file(Path::new(query)),
                graph.symbols_for_file(Path::new(query)),
                "the count of {query} must not depend on how it is asked"
            );
        }
        assert_eq!(counts.for_file(Path::new("mod.rs")), 5);
        assert_eq!(
            counts.for_file(Path::new("r.rs")),
            1,
            "`r.rs` is a file name, not the tail of `bar.rs`"
        );
    }

    /// UAT-U10 finding (JOURNAL §88): roots()/leaves() iterated a HashMap,
    /// so CLI `graph entry-points` / `graph leaf-functions` printed the
    /// same set in a different order on every run. Both consumers print
    /// these lists; the published order must be canonical (sorted by
    /// SymbolId) so the same graph yields the same output run-over-run
    /// and across binary versions.
    #[test]
    fn roots_and_leaves_are_canonically_ordered() {
        let mut graph = CallGraph::new();
        let names = ["zeta", "alpha", "mid", "beta", "omega"];
        for (i, n) in names.iter().enumerate() {
            let sym = Symbol::new(
                *n,
                SymbolKind::Function,
                Location::new("t.rs", (i + 1) as u32, 1),
            );
            graph.add_symbol(sym);
        }
        let mut rounds = Vec::new();
        for _ in 0..16 {
            let r: Vec<_> = graph
                .roots()
                .iter()
                .map(|id| graph.get_symbol(id).unwrap().name().to_string())
                .collect();
            let l: Vec<_> = graph
                .leaves()
                .iter()
                .map(|id| graph.get_symbol(id).unwrap().name().to_string())
                .collect();
            rounds.push((r, l));
        }
        let (first_r, first_l) = &rounds[0];
        assert_eq!(
            *first_r,
            vec!["alpha", "beta", "mid", "omega", "zeta"],
            "roots must be canonically ordered"
        );
        assert_eq!(*first_l, *first_r, "all symbols are roots and leaves here");
        for (r, l) in &rounds {
            assert_eq!(r, first_r, "roots order must be stable across iterations");
            assert_eq!(l, first_l, "leaves order must be stable across iterations");
        }
    }

    /// The aggregate publishes its own symbols in a canonical order: by
    /// symbol id.
    ///
    /// The map that holds the symbols used to be a hash map, and a hash
    /// map iterates in an order that differs per instance. Every surface
    /// that walks the symbols of the graph published what it found in
    /// that order, so the same project published a different project map,
    /// a different list of affected symbols and a different list of long
    /// parameter lists on every run.
    ///
    /// The witness is ten symbols: the chance that a hash map of ten
    /// symbols happens to iterate in the sorted order is one in 3,6
    /// million, so this is a check and not a lottery. The symbols are
    /// added in an order that is not the published one, because the order
    /// of a hash map does not depend on the order of insertion — but the
    /// witness must not look like it does.
    #[test]
    fn symbols_and_symbol_ids_are_canonically_ordered() {
        // Each symbol with the line it is declared on: the identity of a
        // symbol carries its line, so the pairs have to travel together.
        let pairs = [
            ("delta", 1u32),
            ("charlie", 2),
            ("bravo", 3),
            ("alpha", 4),
            ("echo", 5),
            ("foxtrot", 6),
            ("golf", 7),
            ("hotel", 8),
            ("india", 9),
            ("juliet", 10),
        ];

        let mut graph = CallGraph::new();
        for (name, line) in pairs.iter() {
            graph.add_symbol(Symbol::new(
                *name,
                SymbolKind::Function,
                Location::new("t.rs", *line, 0),
            ));
        }

        let expected = [
            "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india",
            "juliet",
        ];

        let ids: Vec<String> = graph
            .symbol_ids()
            .map(|(id, _)| id.as_str().to_string())
            .collect();
        let names_out: Vec<String> = graph.symbols().map(|s| s.name().to_string()).collect();

        assert_eq!(
            names_out,
            expected.to_vec(),
            "the symbols of the graph come out ordered by symbol id"
        );
        assert_eq!(
            ids.len(),
            expected.len(),
            "every symbol is published: the walk does not drop any"
        );
        for (id, name) in ids.iter().zip(expected.iter()) {
            assert!(
                id.contains(&format!(":{name}:")),
                "the id of a symbol carries its name: {id} does not name {name}"
            );
        }

        // The order does not depend on the order the symbols were added:
        // a graph filled in the published order publishes the same walk.
        let mut straight = CallGraph::new();
        for name in expected.iter() {
            let line = pairs
                .iter()
                .find(|(declared, _)| declared == name)
                .map(|(_, line)| *line)
                .expect("every published name was declared");
            straight.add_symbol(Symbol::new(
                *name,
                SymbolKind::Function,
                Location::new("t.rs", line, 0),
            ));
        }
        let straight_ids: Vec<String> = straight
            .symbol_ids()
            .map(|(id, _)| id.as_str().to_string())
            .collect();
        assert_eq!(
            straight_ids, ids,
            "the published order is the same however the graph was filled"
        );
    }

    /// The aggregate publishes its edges in a canonical order: by source
    /// symbol id, then by target id and dependency type.
    ///
    /// The map that holds the edges used to be a hash map, and a hash map
    /// iterates in an order that differs per instance. Every walk that
    /// publishes the edges inherited that order, so the same project
    /// published a different list of edges on every run — and the relations
    /// that a merge refused were named in a different order every time.
    ///
    /// The witness is ten edges with ten different sources: the chance that
    /// a hash map of ten sources happens to iterate in the sorted order is
    /// one in 3,6 million, so this is a check and not a lottery. The check
    /// is total — it compares the published list against its own sorted
    /// copy — because comparing two builds would only say that two hash
    /// maps disagree, not that the published order is the canonical one.
    #[test]
    fn the_walk_over_the_edges_is_canonically_ordered() {
        let names = [
            "delta", "charlie", "bravo", "alpha", "echo", "foxtrot", "golf", "hotel", "india",
            "juliet",
        ];

        let mut graph = CallGraph::new();
        let mut sources = Vec::new();
        for (index, name) in names.iter().enumerate() {
            sources.push(graph.add_symbol(Symbol::new(
                *name,
                SymbolKind::Function,
                Location::new("t.rs", index as u32 + 1, 0),
            )));
        }
        let target = graph.add_symbol(Symbol::new(
            "target",
            SymbolKind::Function,
            Location::new("t.rs", 99, 0),
        ));

        // The edges are added in an order that is not the published one:
        // the order of the walk is a property of the graph, not of the
        // order the edges arrived in.
        for source in sources.iter().rev() {
            graph
                .add_dependency(source, &target, DependencyType::Calls)
                .expect("both symbols are in the graph");
        }

        let published: Vec<(String, String, DependencyType)> = graph
            .all_dependencies()
            .map(|(source, target, kind)| {
                (
                    source.as_str().to_string(),
                    target.as_str().to_string(),
                    *kind,
                )
            })
            .collect();

        assert_eq!(
            published.len(),
            names.len(),
            "every edge is published: the walk does not drop any"
        );

        let mut canonical = published.clone();
        canonical.sort();
        assert_eq!(
            published, canonical,
            "the edges come out ordered by source id, then target id and dependency type"
        );

        // The walk that carries the metadata publishes the same edges in
        // the same order.
        let with_metadata: Vec<(String, String)> = graph
            .edges_with_metadata()
            .map(|(source, target, _, _, _)| {
                (source.as_str().to_string(), target.as_str().to_string())
            })
            .collect();
        let without_metadata: Vec<(String, String)> = published
            .iter()
            .map(|(source, target, _)| (source.clone(), target.clone()))
            .collect();
        assert_eq!(
            with_metadata, without_metadata,
            "both walks over the edges publish them in the same order"
        );

        // The order does not depend on the order the edges were added: a
        // graph filled in the published order publishes the same walk.
        let mut straight = CallGraph::new();
        let mut straight_sources = Vec::new();
        for (index, name) in names.iter().enumerate() {
            straight_sources.push(straight.add_symbol(Symbol::new(
                *name,
                SymbolKind::Function,
                Location::new("t.rs", index as u32 + 1, 0),
            )));
        }
        let straight_target = straight.add_symbol(Symbol::new(
            "target",
            SymbolKind::Function,
            Location::new("t.rs", 99, 0),
        ));
        let mut in_published_order = straight_sources.clone();
        in_published_order.sort();
        for source in in_published_order.iter() {
            straight
                .add_dependency(source, &straight_target, DependencyType::Calls)
                .expect("both symbols are in the graph");
        }
        let straight_published: Vec<(String, String, DependencyType)> = straight
            .all_dependencies()
            .map(|(source, target, kind)| {
                (
                    source.as_str().to_string(),
                    target.as_str().to_string(),
                    *kind,
                )
            })
            .collect();
        assert_eq!(
            straight_published, published,
            "the published order is the same however the graph was filled"
        );
    }

    /// The aggregate publishes its callers and its callees in a canonical
    /// order: by symbol id.
    ///
    /// A hash set iterates in an order that differs per instance, so the
    /// same graph published a different list of callers on every run.
    /// The hot paths, which are ordered by the number of callers, inherit
    /// that order wherever the number ties — and ties are the common
    /// case, not the exception.
    ///
    /// The witness is ten callers and ten callees: the chance that a hash
    /// set of ten symbols happens to iterate in the sorted order is one
    /// in 3,6 million, so this is a check and not a lottery.
    #[test]
    fn callers_and_callees_are_canonically_ordered() {
        let mut graph = CallGraph::new();
        let target = graph.add_symbol(Symbol::new(
            "target",
            SymbolKind::Function,
            Location::new("t.rs", 1, 0),
        ));
        let source = graph.add_symbol(Symbol::new(
            "source",
            SymbolKind::Function,
            Location::new("t.rs", 2, 0),
        ));

        // The callers are added in the OPPOSITE order of the one they are
        // published in: the order of a hash set does not depend on the
        // order of insertion, but the witness must not look like it does.
        let mut callers = Vec::new();
        for name in [
            "caller_j", "caller_i", "caller_h", "caller_g", "caller_f", "caller_e", "caller_d",
            "caller_c", "caller_b", "caller_a",
        ] {
            let id = graph.add_symbol(Symbol::new(
                name,
                SymbolKind::Function,
                Location::new("t.rs", 10, 0),
            ));
            graph
                .add_dependency(&id, &target, DependencyType::Calls)
                .expect("direct call");
            callers.push(id);
        }
        callers.reverse();

        let published: Vec<String> = graph
            .callers(&target)
            .iter()
            .map(|id| id.as_str().to_string())
            .collect();
        let expected: Vec<String> = callers.iter().map(|id| id.as_str().to_string()).collect();
        assert_eq!(published, expected, "callers are published by symbol id");

        let iterated: Vec<String> = graph
            .dependents(&target)
            .map(|id| id.as_str().to_string())
            .collect();
        assert_eq!(
            iterated, expected,
            "dependents are published by symbol id, the same order as the callers"
        );

        // The callees, the other side of the same aggregate.
        let mut callees = Vec::new();
        for name in [
            "callee_j", "callee_i", "callee_h", "callee_g", "callee_f", "callee_e", "callee_d",
            "callee_c", "callee_b", "callee_a",
        ] {
            let id = graph.add_symbol(Symbol::new(
                name,
                SymbolKind::Function,
                Location::new("t.rs", 20, 0),
            ));
            graph
                .add_dependency(&source, &id, DependencyType::Calls)
                .expect("direct call");
            callees.push(id);
        }
        callees.reverse();

        let published_callees: Vec<String> = graph
            .callees(&source)
            .iter()
            .map(|(id, _)| id.as_str().to_string())
            .collect();
        let expected_callees: Vec<String> =
            callees.iter().map(|id| id.as_str().to_string()).collect();
        assert_eq!(
            published_callees, expected_callees,
            "callees are published by symbol id"
        );
    }

    /// The module dependencies come out in a canonical order.
    ///
    /// A module is a directory, and the graph of modules is published:
    /// the modules, the ones each one depends on, the ones that depend on
    /// it, the coupling between them and the cycles they form. A hash map
    /// iterates in an order that differs per instance, so the published
    /// lists came out different on every run.
    ///
    /// The witness is eight modules, three of them in a cycle: the chance
    /// that a hash map of eight modules happens to iterate in the name
    /// order is one in 40.320, so this is a check and not a lottery.
    #[test]
    fn the_module_dependencies_are_canonically_ordered() {
        let mut graph = CallGraph::new();
        let mut ids = Vec::new();
        for index in 0..8 {
            let module = format!("m{index}");
            let id = graph.add_symbol(Symbol::new(
                format!("symbol_{module}"),
                SymbolKind::Function,
                Location::new(format!("{module}/file.rs"), 1, 0),
            ));
            ids.push(id);
        }

        // The edges, in the opposite order of the one they are published
        // in: a cycle of three (m0, m1, m2) and a chain that hangs off
        // it (m0 -> m3 -> m4 -> m5 -> m6 -> m7).
        let edges = [
            (6usize, 7usize),
            (5, 6),
            (4, 5),
            (3, 4),
            (0, 3),
            (2, 0),
            (1, 2),
            (0, 1),
        ];
        for (from, to) in edges {
            graph
                .add_dependency(&ids[from], &ids[to], DependencyType::Calls)
                .expect("direct call");
        }

        let (modules, cycles, coupling) = graph.find_module_dependencies();

        let published: Vec<(&str, Vec<&str>, Vec<&str>, usize)> = modules
            .iter()
            .map(|m| {
                (
                    m.0.as_str(),
                    m.1.iter().map(|d| d.as_str()).collect(),
                    m.2.iter().map(|d| d.as_str()).collect(),
                    m.3,
                )
            })
            .collect();
        assert_eq!(
            published,
            vec![
                ("m0", vec!["m1", "m3"], vec!["m2"], 2),
                ("m1", vec!["m2"], vec!["m0"], 1),
                ("m2", vec!["m0"], vec!["m1"], 1),
                ("m3", vec!["m4"], vec!["m0"], 1),
                ("m4", vec!["m5"], vec!["m3"], 1),
                ("m5", vec!["m6"], vec!["m4"], 1),
                ("m6", vec!["m7"], vec!["m5"], 1),
                ("m7", vec![], vec!["m6"], 0),
            ],
            "the modules are published by name, with their dependencies by name"
        );

        assert_eq!(
            cycles,
            vec![vec!["m0".to_string(), "m1".to_string(), "m2".to_string()]],
            "the cycle is published with its members in name order"
        );

        let coupling_pairs: Vec<(&str, &str, usize)> = coupling
            .iter()
            .map(|((from, to), count)| (from.as_str(), to.as_str(), *count))
            .collect();
        assert_eq!(
            coupling_pairs,
            vec![
                ("m0", "m1", 1),
                ("m0", "m3", 1),
                ("m1", "m2", 1),
                ("m2", "m0", 1),
                ("m3", "m4", 1),
                ("m4", "m5", 1),
                ("m5", "m6", 1),
                ("m6", "m7", 1),
            ],
            "the coupling matrix is published by (from, to)"
        );
    }

    #[test]
    fn test_call_graph_add_symbol() {
        let mut graph = CallGraph::new();
        let symbol = Symbol::new("test", SymbolKind::Function, Location::new("test.rs", 1, 1));
        let id = graph.add_symbol(symbol);
        assert_eq!(graph.symbol_count(), 1);
        assert_eq!(graph.get_symbol(&id).unwrap().name(), "test");
    }

    #[test]
    fn test_call_graph_add_dependency() {
        let mut graph = CallGraph::new();
        let symbol1 = Symbol::new(
            "caller",
            SymbolKind::Function,
            Location::new("test.rs", 1, 1),
        );
        let symbol2 = Symbol::new(
            "callee",
            SymbolKind::Function,
            Location::new("test.rs", 10, 1),
        );

        let id1 = graph.add_symbol(symbol1);
        let id2 = graph.add_symbol(symbol2);

        graph
            .add_dependency(&id1, &id2, DependencyType::Calls)
            .unwrap();

        assert_eq!(graph.edge_count(), 1);
        assert!(graph.has_path(&id1, &id2));
    }

    #[test]
    fn test_call_graph_dependents() {
        let mut graph = CallGraph::new();
        let symbol1 = Symbol::new(
            "caller",
            SymbolKind::Function,
            Location::new("test.rs", 1, 1),
        );
        let symbol2 = Symbol::new(
            "callee",
            SymbolKind::Function,
            Location::new("test.rs", 10, 1),
        );

        let id1 = graph.add_symbol(symbol1);
        let id2 = graph.add_symbol(symbol2);

        graph
            .add_dependency(&id1, &id2, DependencyType::Calls)
            .unwrap();

        let callers = graph.callers(&id2);
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0], id1);
    }

    #[test]
    fn test_call_graph_find_path() {
        let mut graph = CallGraph::new();
        let symbol1 = Symbol::new("a", SymbolKind::Function, Location::new("test.rs", 1, 1));
        let symbol2 = Symbol::new("b", SymbolKind::Function, Location::new("test.rs", 2, 1));
        let symbol3 = Symbol::new("c", SymbolKind::Function, Location::new("test.rs", 3, 1));

        let id1 = graph.add_symbol(symbol1);
        let id2 = graph.add_symbol(symbol2);
        let id3 = graph.add_symbol(symbol3);

        graph
            .add_dependency(&id1, &id2, DependencyType::Calls)
            .unwrap();
        graph
            .add_dependency(&id2, &id3, DependencyType::Calls)
            .unwrap();

        let path = graph.find_path(&id1, &id3);
        assert!(path.is_some());
        assert_eq!(path.unwrap().len(), 3);
    }

    /// A graph with two routes from `a` to `c`: the short one (`a -> b -> c`)
    /// and the long one (`a -> d -> e -> c`). The path that comes out is the
    /// short one, every two consecutive symbols of it are joined by an edge
    /// the graph holds, and no symbol appears twice.
    #[test]
    fn the_path_is_the_shortest_one_and_holds_only_edges_of_the_graph() {
        let mut graph = CallGraph::new();
        let ids: Vec<SymbolId> = ["a", "b", "c", "d", "e"]
            .iter()
            .enumerate()
            .map(|(index, name)| {
                graph.add_symbol(Symbol::new(
                    *name,
                    SymbolKind::Function,
                    Location::new("test.rs", index as u32 + 1, 1),
                ))
            })
            .collect();
        let (a, b, c, d, e) = (&ids[0], &ids[1], &ids[2], &ids[3], &ids[4]);
        for (from, to) in [(a, b), (b, c), (a, d), (d, e), (e, c)] {
            graph
                .add_dependency(from, to, DependencyType::Calls)
                .unwrap();
        }

        let path = graph
            .find_path(a, c)
            .expect("the graph holds a path from a to c");

        assert_eq!(
            path,
            vec![a.clone(), b.clone(), c.clone()],
            "the shortest path, not the first one the walk meets"
        );
        for pair in path.windows(2) {
            assert!(
                graph
                    .dependencies(&pair[0])
                    .any(|(dependency, _)| dependency == &pair[1]),
                "{:?} -> {:?} is not an edge the graph holds",
                pair[0],
                pair[1]
            );
        }
        let mut seen = HashSet::new();
        assert!(
            path.iter().all(|symbol| seen.insert(symbol.clone())),
            "a path repeats a symbol: {path:?}"
        );
    }

    /// The depth limit counts hops: a path of exactly `max_depth` edges is
    /// found, a longer one is not, and a limit of zero bounds nothing.
    #[test]
    fn the_depth_limit_counts_the_hops_of_the_path() {
        let mut graph = CallGraph::new();
        let ids: Vec<SymbolId> = ["a", "b", "c"]
            .iter()
            .enumerate()
            .map(|(index, name)| {
                graph.add_symbol(Symbol::new(
                    *name,
                    SymbolKind::Function,
                    Location::new("test.rs", index as u32 + 1, 1),
                ))
            })
            .collect();
        let (a, b, c) = (&ids[0], &ids[1], &ids[2]);
        for (from, to) in [(a, b), (b, c)] {
            graph
                .add_dependency(from, to, DependencyType::Calls)
                .unwrap();
        }

        assert_eq!(
            graph.find_path_with_max_depth(a, c, 1),
            None,
            "one hop does not reach a symbol two hops away"
        );
        assert_eq!(
            graph.find_path_with_max_depth(a, c, 2),
            Some(vec![a.clone(), b.clone(), c.clone()]),
            "two hops reach it"
        );
        assert_eq!(
            graph.find_path_with_max_depth(a, c, 0),
            Some(vec![a.clone(), b.clone(), c.clone()]),
            "a limit of zero bounds nothing"
        );
    }

    /// A symbol the graph does not hold is not reachable, and a symbol
    /// reaches itself with a path of one.
    #[test]
    fn a_path_to_a_symbol_the_graph_does_not_hold_is_no_path() {
        let mut graph = CallGraph::new();
        let id = graph.add_symbol(Symbol::new(
            "a",
            SymbolKind::Function,
            Location::new("test.rs", 1, 1),
        ));
        let missing = SymbolId::new("test.rs:missing:1:1");

        assert_eq!(graph.find_path(&id, &missing), None);
        assert_eq!(graph.find_path(&missing, &id), None);
        assert_eq!(graph.find_path(&id, &id), Some(vec![id.clone()]));
    }

    #[test]
    fn test_call_graph_transitive_dependents() {
        let mut graph = CallGraph::new();
        let symbol1 = Symbol::new("a", SymbolKind::Function, Location::new("test.rs", 1, 1));
        let symbol2 = Symbol::new("b", SymbolKind::Function, Location::new("test.rs", 2, 1));
        let symbol3 = Symbol::new("c", SymbolKind::Function, Location::new("test.rs", 3, 1));

        let id1 = graph.add_symbol(symbol1);
        let id2 = graph.add_symbol(symbol2);
        let id3 = graph.add_symbol(symbol3);

        graph
            .add_dependency(&id1, &id2, DependencyType::Calls)
            .unwrap();
        graph
            .add_dependency(&id2, &id3, DependencyType::Calls)
            .unwrap();

        let all_dependents = graph.find_all_dependents(&id3);
        assert!(all_dependents.contains(&id2));
        assert!(all_dependents.contains(&id1));
    }

    /// Two functions called `helper`, one per file. Only the one in `a.rs`
    /// has a caller.
    fn homonyms_with_one_caller() -> (CallGraph, SymbolId, SymbolId, SymbolId) {
        let mut graph = CallGraph::new();
        let helper_a = graph.add_symbol(Symbol::new(
            "helper",
            SymbolKind::Function,
            Location::new("a.rs", 1, 1),
        ));
        let helper_b = graph.add_symbol(Symbol::new(
            "helper",
            SymbolKind::Function,
            Location::new("b.rs", 1, 1),
        ));
        let caller = graph.add_symbol(Symbol::new(
            "caller",
            SymbolKind::Function,
            Location::new("c.rs", 1, 1),
        ));
        graph
            .add_dependency(&caller, &helper_a, DependencyType::Calls)
            .unwrap();
        (graph, helper_a, helper_b, caller)
    }

    #[test]
    fn an_id_the_graph_does_not_hold_has_no_dependents_even_if_a_name_matches() {
        let (graph, _helper_a, _helper_b, _caller) = homonyms_with_one_caller();

        // `helper:0:0` is the placeholder shape of a call whose callee was
        // never attributed: it names no symbol, so nothing depends on it.
        // The traversal does not borrow the callers of the symbols whose
        // NAME is `helper`.
        assert!(
            graph
                .find_all_dependents(&SymbolId::new("helper:0:0"))
                .is_empty()
        );
    }

    #[test]
    fn a_symbol_nobody_calls_has_no_dependents_even_if_a_homonym_has() {
        let (graph, _helper_a, helper_b, _caller) = homonyms_with_one_caller();

        assert!(
            graph.find_all_dependents(&helper_b).is_empty(),
            "the callers of the `helper` in a.rs are not the callers of the one in b.rs"
        );
    }

    #[test]
    fn the_dependents_of_a_symbol_are_the_ones_its_own_edges_reach() {
        let (graph, helper_a, _helper_b, caller) = homonyms_with_one_caller();

        assert_eq!(
            graph.find_all_dependents(&helper_a),
            HashSet::from([caller])
        );
    }

    #[test]
    fn test_call_graph_remove_symbol() {
        let mut graph = CallGraph::new();
        let symbol1 = Symbol::new(
            "caller",
            SymbolKind::Function,
            Location::new("test.rs", 1, 1),
        );
        let symbol2 = Symbol::new(
            "callee",
            SymbolKind::Function,
            Location::new("test.rs", 10, 1),
        );

        let id1 = graph.add_symbol(symbol1);
        let id2 = graph.add_symbol(symbol2);

        graph
            .add_dependency(&id1, &id2, DependencyType::Calls)
            .unwrap();
        graph.remove_symbol(&id2).unwrap();

        assert_eq!(graph.symbol_count(), 1);
        assert!(!graph.has_path(&id1, &id2));
    }

    use crate::domain::value_objects::{Location, SymbolKind};

    #[test]
    fn test_call_graph_roots_and_leaves() {
        let mut graph = CallGraph::new();
        let symbol1 = Symbol::new("root", SymbolKind::Function, Location::new("test.rs", 1, 1));
        let symbol2 = Symbol::new(
            "leaf",
            SymbolKind::Function,
            Location::new("test.rs", 10, 1),
        );

        let id1 = graph.add_symbol(symbol1);
        let id2 = graph.add_symbol(symbol2);

        graph
            .add_dependency(&id1, &id2, DependencyType::Calls)
            .unwrap();

        let roots = graph.roots();
        assert!(roots.contains(&id1));

        let leaves = graph.leaves();
        assert!(leaves.contains(&id2));
    }

    #[cfg(feature = "persistence")]
    #[test]
    fn test_call_graph_bincode_roundtrip() {
        use bincode::config::standard;
        use bincode::serde::{decode_from_slice, encode_to_vec};

        let mut graph = CallGraph::new();
        let symbol1 = Symbol::new(
            "func_a",
            SymbolKind::Function,
            Location::new("test.rs", 10, 1),
        );
        let symbol2 = Symbol::new(
            "func_b",
            SymbolKind::Function,
            Location::new("test.rs", 20, 1),
        );

        let id1 = graph.add_symbol(symbol1);
        let id2 = graph.add_symbol(symbol2);

        graph
            .add_dependency(&id1, &id2, DependencyType::Calls)
            .unwrap();

        // Serialize
        let bytes = encode_to_vec(&graph, standard()).expect("Failed to serialize CallGraph");

        // Deserialize
        let (deserialized_graph, _): (CallGraph, usize) =
            decode_from_slice(&bytes, standard()).expect("Failed to deserialize CallGraph");

        // Assert equality
        assert_eq!(graph.symbol_count(), deserialized_graph.symbol_count());
        assert_eq!(graph.edge_count(), deserialized_graph.edge_count());
    }

    // -------------------------------------------------------------------------
    // New metadata-aware tests (Phase 2 of the explorer-graph-foundation slice)
    // -------------------------------------------------------------------------

    use crate::domain::services::ExtractionContext;
    use crate::domain::value_objects::Provenance;

    fn build_three_node_graph() -> (CallGraph, SymbolId, SymbolId, SymbolId) {
        let mut graph = CallGraph::new();
        let a = graph.add_symbol(Symbol::new(
            "a",
            SymbolKind::Function,
            Location::new("a.rs", 1, 0),
        ));
        let b = graph.add_symbol(Symbol::new(
            "b",
            SymbolKind::Function,
            Location::new("b.rs", 1, 0),
        ));
        let c = graph.add_symbol(Symbol::new(
            "c",
            SymbolKind::Function,
            Location::new("c.rs", 1, 0),
        ));
        (graph, a, b, c)
    }

    #[test]
    fn add_dependency_defaults_to_extracted_one() {
        let (mut graph, a, b, _) = build_three_node_graph();
        graph
            .add_dependency(&a, &b, DependencyType::Calls)
            .expect("direct call");

        let metas = graph.callees_with_metadata(&a);
        assert_eq!(metas.len(), 1);
        let (_target, dep, prov, conf) = &metas[0];
        assert_eq!(*dep, DependencyType::Calls);
        assert_eq!(*prov, Provenance::Extracted);
        assert_eq!(*conf, 1.0_f64);
    }

    #[test]
    fn add_dependency_with_provenance_direct_extraction() {
        let (mut graph, a, b, _) = build_three_node_graph();
        graph
            .add_dependency_with_provenance(
                &a,
                &b,
                DependencyType::Calls,
                ExtractionContext::DirectExtraction,
            )
            .expect("direct extraction");

        let metas = graph.callees_with_metadata(&a);
        assert_eq!(metas.len(), 1);
        let (_, _, prov, conf) = &metas[0];
        assert_eq!(*prov, Provenance::Extracted);
        assert_eq!(*conf, 1.0_f64);
    }

    #[test]
    fn add_dependency_with_provenance_heuristic_clamps_into_band() {
        let (mut graph, a, _, c) = build_three_node_graph();
        // Score above the band (0.5, 0.9) must clamp to 0.9.
        graph
            .add_dependency_with_provenance(
                &a,
                &c,
                DependencyType::Calls,
                ExtractionContext::Heuristic { score: 0.99 },
            )
            .expect("in-range heuristic");
        let metas = graph.callees_with_metadata(&a);
        assert_eq!(metas[0].2, Provenance::Inferred);
        assert_eq!(metas[0].3, 0.9_f64);
    }

    #[test]
    fn add_dependency_with_provenance_heuristic_clamps_below_band() {
        let (mut graph, a, b, _) = build_three_node_graph();
        // Score inside the band must pass through unchanged.
        graph
            .add_dependency_with_provenance(
                &a,
                &b,
                DependencyType::Imports,
                ExtractionContext::Heuristic { score: 0.7 },
            )
            .expect("in-range heuristic");
        let metas = graph.callees_with_metadata(&a);
        assert_eq!(metas[0].2, Provenance::Inferred);
        assert_eq!(metas[0].3, 0.7_f64);
    }

    #[test]
    fn add_dependency_with_provenance_unresolved() {
        let (mut graph, a, b, _) = build_three_node_graph();
        graph
            .add_dependency_with_provenance(
                &a,
                &b,
                DependencyType::References,
                ExtractionContext::Unresolved,
            )
            .expect("unresolved");
        let metas = graph.callees_with_metadata(&a);
        assert_eq!(metas[0].2, Provenance::Ambiguous);
        assert_eq!(metas[0].3, 0.3_f64);
    }

    #[test]
    fn add_dependency_with_provenance_rejects_nan() {
        let (mut graph, a, b, _) = build_three_node_graph();
        let result = graph.add_dependency_with_provenance(
            &a,
            &b,
            DependencyType::Calls,
            ExtractionContext::Heuristic { score: f64::NAN },
        );
        assert!(matches!(
            result,
            Err(CallGraphError::InvalidConfidence(
                crate::domain::services::ConfidenceError::NotANumber
            ))
        ));
        // The edge must not be inserted.
        assert!(graph.callees(&a).is_empty());
    }

    #[test]
    fn add_dependency_with_provenance_rejects_out_of_range() {
        let (mut graph, a, b, _) = build_three_node_graph();
        let result = graph.add_dependency_with_provenance(
            &a,
            &b,
            DependencyType::Calls,
            ExtractionContext::Heuristic { score: 1.5 },
        );
        assert!(matches!(
            result,
            Err(CallGraphError::InvalidConfidence(
                crate::domain::services::ConfidenceError::OutOfRange(_)
            ))
        ));
        assert!(graph.callees(&a).is_empty());
    }

    #[test]
    fn callees_with_metadata_returns_empty_for_unknown_symbol() {
        let (graph, _, _, _) = build_three_node_graph();
        let unknown = SymbolId::new("ghost.rs:ghost:1");
        assert!(graph.callees_with_metadata(&unknown).is_empty());
    }

    #[test]
    fn edges_with_metadata_yields_one_per_edge() {
        let (mut graph, a, b, c) = build_three_node_graph();
        graph
            .add_dependency_with_provenance(
                &a,
                &b,
                DependencyType::Calls,
                ExtractionContext::DirectExtraction,
            )
            .unwrap();
        graph
            .add_dependency_with_provenance(
                &a,
                &c,
                DependencyType::Imports,
                ExtractionContext::Heuristic { score: 0.6 },
            )
            .unwrap();

        let all: Vec<_> = graph.edges_with_metadata().collect();
        assert_eq!(all.len(), 2);
        // Every entry must have a finite confidence in [0.0, 1.0].
        for (src, tgt, _dep, prov, conf) in &all {
            assert!(!src.as_str().is_empty());
            assert!(!tgt.as_str().is_empty());
            assert!(!prov.to_string().is_empty());
            assert!(
                (0.0..=1.0).contains(conf),
                "conf {conf} out of range for {src}->{tgt}"
            );
            assert!(!conf.is_nan());
            assert!(conf.is_finite());
        }
    }

    /// Spec post-condition: every edge in the graph must satisfy
    /// `confidence ∈ [0.0, 1.0] && !is_nan() && is_finite()`.
    /// This is the invariant test from spec requirement "Testability".
    #[test]
    fn invariant_every_edge_has_finite_in_range_confidence() {
        let (mut graph, a, b, c) = build_three_node_graph();

        // Add a mix of edges covering all three contexts.
        graph
            .add_dependency_with_provenance(
                &a,
                &b,
                DependencyType::Calls,
                ExtractionContext::DirectExtraction,
            )
            .unwrap();
        graph
            .add_dependency_with_provenance(
                &a,
                &c,
                DependencyType::Imports,
                ExtractionContext::Heuristic { score: 0.55 },
            )
            .unwrap();
        graph
            .add_dependency_with_provenance(
                &b,
                &c,
                DependencyType::References,
                ExtractionContext::Unresolved,
            )
            .unwrap();

        for (_src, _tgt, _dep, _prov, conf) in graph.edges_with_metadata() {
            assert!(
                (0.0..=1.0).contains(&conf),
                "confidence {conf} out of [0.0, 1.0]"
            );
            assert!(!conf.is_nan(), "NaN confidence leaked into edge");
            assert!(conf.is_finite(), "non-finite confidence leaked into edge");
        }
    }

    #[test]
    fn pre_existing_api_dependencies_still_works() {
        // Backward-compat: dependencies()/callees()/callers() must work as
        // before, without exposing metadata. The signature is unchanged.
        let (mut graph, a, b, _) = build_three_node_graph();
        graph.add_dependency(&a, &b, DependencyType::Calls).unwrap();
        let deps: Vec<_> = graph
            .dependencies(&a)
            .map(|(t, d)| (t.clone(), *d))
            .collect();
        assert_eq!(deps, vec![(b.clone(), DependencyType::Calls)]);
        assert_eq!(graph.callees(&a), vec![(b.clone(), DependencyType::Calls)]);
        assert!(graph.callers(&b).contains(&a));
    }

    // -------------------------------------------------------------------------
    // CallGraphV1 → CallGraph migration tests (Phase 3 of the foundation slice)
    // -------------------------------------------------------------------------

    #[test]
    #[allow(deprecated)]
    fn callgraph_v1_into_v2_assigns_extracted_one_to_every_edge() {
        // Build a v1 graph (legacy shape) and lift it.
        let mut v1 = CallGraphV1::new();
        let sa = Symbol::new("alpha", SymbolKind::Function, Location::new("a.rs", 1, 0));
        let sb = Symbol::new("beta", SymbolKind::Function, Location::new("b.rs", 1, 0));
        let id_a = SymbolId::new(sa.fully_qualified_name());
        let id_b = SymbolId::new(sb.fully_qualified_name());
        v1.symbols.insert(id_a.clone(), sa);
        v1.symbols.insert(id_b.clone(), sb);
        v1.edges.insert(
            id_a.clone(),
            std::iter::once((id_b.clone(), DependencyType::Calls)).collect(),
        );

        let v2 = v1.into_v2();

        assert_eq!(v2.symbol_count(), 2);
        assert_eq!(v2.edge_count(), 1);

        // Every edge must carry (Extracted, 1.0).
        for (_src, _tgt, _dep, prov, conf) in v2.edges_with_metadata() {
            assert_eq!(prov, Provenance::Extracted);
            assert_eq!(conf, 1.0_f64);
        }
    }

    #[test]
    #[allow(deprecated)]
    fn callgraph_v1_into_v2_bincode_roundtrip() {
        // A v1 graph encoded with bincode must decode into a v2 graph
        // with all edges tagged (Extracted, 1.0).
        let mut v1 = CallGraphV1::new();
        let sa = Symbol::new("alpha", SymbolKind::Function, Location::new("a.rs", 1, 0));
        let sb = Symbol::new("beta", SymbolKind::Function, Location::new("b.rs", 1, 0));
        let id_a = SymbolId::new(sa.fully_qualified_name());
        let id_b = SymbolId::new(sb.fully_qualified_name());
        v1.symbols.insert(id_a.clone(), sa);
        v1.symbols.insert(id_b.clone(), sb);
        v1.edges.insert(
            id_a.clone(),
            std::iter::once((id_b.clone(), DependencyType::Calls)).collect(),
        );

        let bytes =
            bincode::serde::encode_to_vec(&v1, bincode::config::standard()).expect("encode v1");
        let (decoded, _): (CallGraphV1, usize) =
            bincode::serde::decode_from_slice(&bytes, bincode::config::standard())
                .expect("decode v1");
        let v2 = decoded.into_v2();
        assert_eq!(v2.symbol_count(), 2);
        assert_eq!(v2.edge_count(), 1);
    }
}
