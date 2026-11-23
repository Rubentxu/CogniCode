//! The base snapshot of a change, and the symbols the change deleted.
//!
//! A change deletes symbols as well as it changes them. When a
//! declaration is gone from the head, the graph of the head cannot say who
//! used it: the head holds no edge to a symbol it does not have, so the
//! question "who consumed the symbol that is gone" has no answer in the
//! head at all. The answer comes from the snapshot the change starts at —
//! the base revision — read with the same readers the head was read with.
//!
//! The base is a snapshot of its own and it is named. Every answer that
//! comes from it says which revision it comes from, so nothing of the base
//! is ever read as a symbol of the head: the items of the head and the
//! items of the base are two lists, and each of them says where it came
//! from.
//!
//! The port below is the whole contract between this policy and the
//! adapter that reads the revision. The adapter lives in the
//! infrastructure; this module never reads a repository.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::application::context_pack::change::seed::ChangeSeed;
use crate::application::context_pack::change::select::{ChangeGap, MAX_CONSUMERS_PER_SYMBOL};
use crate::application::context_pack::ports::{DeclarationReader, SnapshotView};
use crate::application::context_pack::selection::Reason;
use crate::application::context_pack::service::{ItemRange, PackItem, one_line};
use crate::application::services::graph_operators::{Relation, Row, Target, TypedQuery, run};
use crate::domain::aggregates::call_graph::{CallGraph, SymbolId};
use crate::domain::aggregates::symbol::Symbol;
use crate::domain::value_objects::published_line;

/// The most items the base view of a change holds.
///
/// A file that is deleted takes its symbols with it, and each of them can
/// have consumers: the base view is bounded so a change cannot answer with
/// an unbounded list. What was left out is a gap.
pub const MAX_BASE_ITEMS: usize = 100;

/// The snapshot a change starts at, read as a snapshot of its own.
///
/// The revision is named, the graph is the one the readers of the product
/// build, and the bytes of every file are read from that revision: a
/// consumer of a deleted symbol is a symbol of the base, never of the
/// head.
pub trait BaseSnapshot {
    /// The revision the base snapshot is: the sha of the base commit.
    fn revision(&self) -> &str;
    /// The digest of the sources the base snapshot holds.
    fn digest(&self) -> &str;
    /// How many files the base snapshot holds.
    fn files(&self) -> usize;
    /// How many files of the base snapshot could not be read.
    fn not_read(&self) -> usize;
    /// The graph of the base snapshot.
    fn graph(&self) -> &CallGraph;
    /// The path of a file of the base snapshot, relative to the workspace.
    fn relative_of(&self, file: &str) -> String;
    /// The bytes of a file of the base snapshot, relative to the workspace.
    fn read(&self, relative: &str) -> Result<Vec<u8>, String>;
    /// The digest of a file of the base snapshot, relative to the
    /// workspace.
    fn digest_of(&self, relative: &str) -> Option<String>;
}

/// What the base snapshot says about the symbols the change deleted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BaseSelection {
    /// The symbols the change deleted, as the base snapshot holds them.
    pub deleted: Vec<DeletedSymbol>,
    /// The consumers they had in the base snapshot, as items of the base
    /// snapshot.
    pub items: Vec<PackItem>,
    /// What the base snapshot could not say.
    pub gaps: Vec<ChangeGap>,
}

/// A symbol the change deleted, read from the base snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeletedSymbol {
    /// The identity of the symbol in the base snapshot.
    pub id: String,
    /// The declared name.
    pub name: String,
    /// The file that declared it, relative to the workspace.
    pub file: String,
    /// The snapshot it is read from: `base:<revision>`.
    pub snapshot: String,
    /// How many consumers of it the base snapshot holds and the answer
    /// lists.
    pub consumers: usize,
}

/// The snapshot the change starts at, as the answer publishes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BaseSnapshotInfo {
    /// The revision the base snapshot is: the sha of the base commit.
    pub revision: String,
    /// The digest of the sources the base snapshot holds.
    pub digest: String,
    /// How many files the base snapshot holds.
    pub files: usize,
    /// `read` when the base snapshot was read, `unavailable` when it could
    /// not be read.
    pub status: String,
    /// Why the base snapshot could not be read, when it could not be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What the base snapshot says about the symbols the change deleted.
///
/// A symbol is deleted when the base snapshot holds it and the head does
/// not: the change took it away. Only the files of the change whose head
/// side is the version the snapshot holds are looked at, plus the files
/// the change deleted outright, so a symbol that the workspace lost for
/// another reason is never reported as deleted by this change.
///
/// The consumers of a deleted symbol are the ones the base snapshot holds:
/// they are read with the same operator and the same bound the consumers
/// of a changed symbol are read with, so both sides of the answer are
/// judged by one rule.
pub fn select_base(
    head: &SnapshotView,
    base: &dyn BaseSnapshot,
    seed: &ChangeSeed,
    declarations: &dyn DeclarationReader,
) -> BaseSelection {
    let label = format!("base:{}", base.revision());
    let mut selection = BaseSelection::default();
    let head_names = head_names(head);
    let base_files = base_files(base);
    let mut deleted: BTreeSet<SymbolId> = BTreeSet::new();

    for file in &seed.files {
        let base_path = file.from.as_deref().unwrap_or(file.path.as_str());
        let head_path = match file.state.as_str() {
            // The head side of the file is the version the snapshot holds:
            // what the head declares under this path can be compared with
            // what the base declared.
            "mapped" | "unchanged" => Some(file.path.as_str()),
            // The file is gone: everything the base declared in it is
            // deleted.
            "unmapped" if file.reason.as_deref() == Some("deleted") => None,
            // The head side of the file is not the version the snapshot
            // holds: the snapshot says nothing about what the head
            // declares there, and the seed already says so.
            _ => continue,
        };
        let Some(symbols) = base_files.get(base_path) else {
            continue;
        };
        for (id, symbol) in symbols {
            let name = symbol.name();
            if let Some(head_path) = head_path
                && head_names.contains(&(head_path.to_string(), name.to_string()))
            {
                continue;
            }
            if !deleted.insert(id.clone()) {
                continue;
            }
            let (rows, gap) = consumers_of(base, id);
            if let Some(gap) = gap {
                selection.gaps.push(gap);
            }
            selection.deleted.push(DeletedSymbol {
                id: id.to_string(),
                name: name.to_string(),
                file: base.relative_of(symbol.location().file()),
                snapshot: label.clone(),
                consumers: rows.len(),
            });
            for row in rows {
                if selection.items.len() == MAX_BASE_ITEMS {
                    selection.gaps.push(ChangeGap {
                        kind: "base_items_truncated".to_string(),
                        subject: "base".to_string(),
                        detail: format!(
                            "more consumers than the {MAX_BASE_ITEMS} an item list holds are left \
                             out of the base view"
                        ),
                    });
                    break;
                }
                match item_of(base, declarations, &row, id, &label) {
                    Some(item) => selection.items.push(item),
                    None => selection.gaps.push(ChangeGap {
                        kind: "base_source_unreadable".to_string(),
                        subject: row.id.to_string(),
                        detail: "the base snapshot holds no readable bytes for this consumer: \
                         it is a consumer of the deleted symbol, and its text is not known"
                            .to_string(),
                    }),
                }
            }
        }
    }
    selection
}

/// The names the head declares, by file: a symbol the head still declares
/// is not a symbol the change deleted.
fn head_names(head: &SnapshotView) -> BTreeSet<(String, String)> {
    head.graph
        .symbols()
        .map(|symbol| {
            (
                head.relative(symbol.location().file()),
                symbol.name().to_string(),
            )
        })
        .collect()
}

/// The symbols of the base snapshot, by the file that declares them.
fn base_files(base: &dyn BaseSnapshot) -> BTreeMap<String, Vec<(SymbolId, &Symbol)>> {
    let mut by_file: BTreeMap<String, Vec<(SymbolId, &Symbol)>> = BTreeMap::new();
    for (id, symbol) in base.graph().symbol_ids() {
        by_file
            .entry(base.relative_of(symbol.location().file()))
            .or_default()
            .push((id.clone(), symbol));
    }
    by_file
}

/// The consumers a deleted symbol had in the base snapshot, and the gap
/// when there are more than the bound.
///
/// The query is the one the head uses for a changed symbol: the same
/// relation, the same exclusion of tests and the same bound. A consumer
/// of the base is a consumer by the rule of the head.
fn consumers_of(base: &dyn BaseSnapshot, id: &SymbolId) -> (Vec<Row>, Option<ChangeGap>) {
    let query = TypedQuery::new(Target::Id(id.clone()), vec![Relation::Dependents])
        .without_tests()
        .with_top_k(MAX_CONSUMERS_PER_SYMBOL);
    let Ok(answer) = run(base.graph(), &query, None) else {
        return (Vec::new(), None);
    };
    let total = answer.explain.matched;
    let listed = answer.rows.len();
    let gap = (total > listed).then(|| ChangeGap {
        kind: "base_consumers_truncated".to_string(),
        subject: id.as_str().to_string(),
        detail: format!(
            "{total} consumers depend on it in the base snapshot and {listed} are listed"
        ),
    });
    (answer.rows, gap)
}

/// The item of a base consumer: the symbol the base snapshot holds, read
/// from the bytes of the base snapshot.
///
/// The item names the snapshot it was read from, so it can never be read
/// as a symbol of the head.
fn item_of(
    base: &dyn BaseSnapshot,
    declarations: &dyn DeclarationReader,
    row: &Row,
    deleted: &SymbolId,
    label: &str,
) -> Option<PackItem> {
    let symbol = base.graph().get_symbol(&row.id)?;
    let file = base.relative_of(symbol.location().file());
    let bytes = base.read(&file).ok()?;
    let source = String::from_utf8(bytes).ok()?;
    let line = symbol.location().line();
    let column = symbol.location().column();
    let (range, range_basis, signature) =
        match declarations.declaration(&file, &source, line, column) {
            Some(span) => (
                ItemRange {
                    start_line: span.start_line,
                    end_line: span.end_line,
                },
                "declaration",
                one_line(&span.header),
            ),
            None => {
                let published = published_line(line);
                let text = source.lines().nth(line as usize).unwrap_or_default();
                (
                    ItemRange {
                        start_line: published,
                        end_line: published,
                    },
                    "line",
                    one_line(text),
                )
            }
        };
    let reason = Reason::ConsumerOfDeleted {
        deleted: deleted.clone(),
        edge: row.via.to_string(),
        provenance: row.provenance.to_string(),
        confidence: row.confidence,
        snapshot: label.to_string(),
    };
    let source_digest = format!("sha256:{}", base.digest_of(&file).unwrap_or_default());
    Some(PackItem {
        id: row.id.to_string(),
        name: symbol.name().to_string(),
        kind: symbol.kind().to_string(),
        file,
        range,
        range_basis: range_basis.to_string(),
        signature,
        source_digest,
        reason: reason.code().to_string(),
        reason_detail: reason.detail(),
        score: row.confidence,
        representation: None,
        selection: None,
        snapshot: label.to_string(),
    })
}
