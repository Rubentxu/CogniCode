//! The pack of a change: what to read around the exact lines a change
//! touches.
//!
//! The pack is a reading aid for a review or an edit. Its seed is the set of
//! lines a change scope names; the consumers, contracts and tests it
//! selects come from the relations the graph already holds, each with the
//! edge that justifies it. It does not compute what the change affects, it
//! does not decide whether the change may land and it suggests no mutation or
//! verification: those belong to the impact kernel, the verifier and the
//! gate.
//!
//! What the change cannot say is said next to it. A file that could not be
//! tied to the snapshot, a hunk outside every symbol, a reference the graph
//! could not resolve and a changed symbol no test reaches are listed as
//! gaps, and a pack with gaps is never reported as complete.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::application::context_pack::Reason;
use crate::application::context_pack::change::base::{
    BaseSnapshot, BaseSnapshotInfo, DeletedSymbol, select_base,
};
use crate::application::context_pack::change::input::{
    ChangeBytes, ChangeScope, ChangeSource, MAX_CHANGED_FILES,
};
use crate::application::context_pack::change::seed::{ChangedFile, derive};
use crate::application::context_pack::change::select::{
    ChangeGap, ChangedSymbol, PendingRef, select_change,
};
use crate::application::context_pack::{
    ContextPack, ContextPackError, ContextPackService, PackItem,
};
use crate::infrastructure::git::{GitBaseSnapshot, GitChangeSource};
use crate::interface::coverage::{PendingReason, PendingReferenceInfo};

use super::PackInput;

/// How many changed files the answer lists; the total is always exact.
const FILES_LISTED: usize = 100;

/// How many gaps the answer lists; the total is always exact.
const GAPS_LISTED: usize = 50;

/// How many omitted tests the answer names; the count is always exact.
const TESTS_NOT_DELIVERED_LISTED: usize = 20;

/// How many digest characters of a revision the notes show.
const REVISION_PREFIX: usize = 12;

/// What the pack says about the change it is about.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
pub struct ChangeReport {
    /// The scope that was read: `staged`, `working_tree`, `commit`, `range`
    /// or `merge_candidate`.
    pub scope: String,
    /// Where the change starts: a revision, or the empty tree of an unborn
    /// branch.
    pub base: String,
    /// Where the change ends: a revision, `index` or `working_tree`.
    pub head: String,
    /// The digest of the change, bytes of both sides included. A
    /// continuation token is bound to it.
    pub digest: String,
    /// The changed files, in path order, up to a bound.
    pub files: Vec<ChangedFile>,
    /// How many files the change holds in the files read.
    pub files_total: usize,
    /// How many changed files were past the bound and were not read.
    pub files_not_read: usize,
    /// The changed symbols and how many consumers, contracts and tests were
    /// selected around each.
    pub symbols: Vec<ChangedSymbol>,
    /// What the selection cannot say, up to a bound.
    pub gaps: Vec<ChangeGap>,
    /// How many gaps there are, listed or not.
    pub gaps_total: usize,
    /// How many tests the selection chose that this page did not deliver
    /// because the budget cut it. They exist in the graph; a next page
    /// continues with them. Always exact.
    #[serde(default)]
    pub tests_not_delivered: usize,
    /// The ids of those tests, in delivery order, up to 20; the count in
    /// `tests_not_delivered` is exact when the list is shorter.
    #[serde(default)]
    pub tests_not_delivered_names: Vec<String>,
    /// The lines the text of the pack carries about the change.
    pub notes: Vec<String>,
    /// The snapshot the change starts at, read as a snapshot of its own:
    /// the revision it is, named, and what it holds.
    pub base_snapshot: BaseSnapshotInfo,
    /// The symbols the change deleted, and the consumers they had in the
    /// base snapshot.
    pub deleted_symbols: Vec<DeletedSymbol>,
    /// The items of the base snapshot: the consumers of the deleted
    /// symbols. Each of them names the revision it was read from, so none
    /// of them can be read as a symbol of the head.
    pub base_items: Vec<PackItem>,
    /// What this pack is and is not.
    pub advisory: String,
}

/// What the goal needs of a change pack besides the page itself.
pub(super) struct ChangePack {
    /// The page of the pack.
    pub page: ContextPack,
    /// What the pack says about the change.
    pub report: ChangeReport,
}

/// The scope a request names, or why it names none.
///
/// A change pack takes its seed from the change, so it takes no symbols and
/// no intent; references that no scope uses are refused instead of ignored.
pub(super) fn scope_of(input: &PackInput) -> Result<Option<ChangeScope>, String> {
    let Some(scope) = input.change_scope.as_deref() else {
        if input.base.is_some() || input.head.is_some() {
            return Err("`base` and `head` name a change: pass `change_scope` too.".to_string());
        }
        return Ok(None);
    };
    // A delta answers the change of a session: the anchors it carries are
    // the ones the state was written for, not the seed of the pack.
    let named_by_the_caller = !input.symbols.is_empty() || input.intent.is_some();
    #[cfg(feature = "evidence-kernel")]
    let named_by_the_caller = named_by_the_caller && input.delta.is_none();
    if named_by_the_caller {
        return Err(
            "a pack of a change takes its seed from the change: do not pass `symbols` or \
             `intent` with `change_scope`."
                .to_string(),
        );
    }
    ChangeScope::parse(scope, input.base.as_deref(), input.head.as_deref()).map(Some)
}
/// Reads the change of `scope` from the repository at `workspace`.
pub(super) fn read_change(workspace: &Path, scope: &ChangeScope) -> Result<ChangeBytes, String> {
    GitChangeSource::new(workspace)?.read(scope)
}

/// Reads the base snapshot of the change from the repository at `workspace`,
/// or why it cannot be read.
///
/// The base is the revision the change starts at. It is read as a snapshot
/// of its own: a revision that cannot be read is an absence the answer
/// names, never a base without consumers.
fn read_base(workspace: &Path, revision: &str) -> Result<Box<dyn BaseSnapshot>, String> {
    Ok(Box::new(GitBaseSnapshot::new(workspace)?.read(revision)?))
}

/// The references of the graph that could not be tied to a declaration.
pub(super) fn pending_of(pending: &[PendingReferenceInfo]) -> Vec<PendingRef> {
    pending
        .iter()
        .map(|reference| PendingRef {
            file: reference.file.clone(),
            line: reference.line,
            target: reference.target.clone(),
            ambiguous: reference.reason == PendingReason::Ambiguous,
        })
        .collect()
}

/// Builds the page of the change over the frozen snapshot.
pub(super) fn build(
    service: &ContextPackService<'_>,
    scope: &ChangeScope,
    change: &ChangeBytes,
    pending: &[PendingRef],
    continuation: Option<&str>,
    max_tokens: u64,
) -> Result<ChangePack, ContextPackError> {
    let offset = service.offset_of(continuation)?;
    let seed = derive(change, service.snapshot, service.declarations);
    let selected = select_change(&service.snapshot.graph, &seed, pending);
    let base = read_base(service.snapshot.root.as_path(), &change.base);
    let mut notes = notes_of(
        scope,
        change,
        &seed.files,
        selected.symbols.len(),
        &selected.gaps,
    );
    let mut gaps = selected.gaps;
    let mut deleted_symbols = Vec::new();
    let mut base_items = Vec::new();
    let base_snapshot = match &base {
        Ok(base) => {
            let selection =
                select_base(service.snapshot, base.as_ref(), &seed, service.declarations);
            deleted_symbols = selection.deleted;
            base_items = selection.items;
            gaps.extend(selection.gaps);
            if base.not_read() > 0 {
                gaps.push(ChangeGap {
                    kind: "base_files_not_read".to_string(),
                    subject: base.revision().to_string(),
                    detail: format!(
                        "{} file(s) of the base snapshot could not be read",
                        base.not_read()
                    ),
                });
            }
            notes.push(format!(
                "base snapshot {}: {} deleted symbol(s), {} consumer(s) read from it",
                short(base.revision()),
                deleted_symbols.len(),
                base_items.len()
            ));
            BaseSnapshotInfo {
                revision: base.revision().to_string(),
                digest: base.digest().to_string(),
                files: base.files(),
                status: "read".to_string(),
                note: None,
            }
        }
        Err(why) => {
            gaps.push(ChangeGap {
                kind: "base_snapshot_unavailable".to_string(),
                subject: change.base.clone(),
                detail: format!(
                    "the base snapshot of the change could not be read: {why}; the consumers \
                     of a deleted symbol are not known"
                ),
            });
            notes.push(format!(
                "base snapshot {}: not read, so the consumers of a deleted symbol are not known",
                short(&change.base)
            ));
            BaseSnapshotInfo {
                revision: change.base.clone(),
                digest: String::new(),
                files: 0,
                status: "unavailable".to_string(),
                note: Some(why.clone()),
            }
        }
    };
    let page = service.pack_with_notes(&selected.selection, offset, max_tokens, &notes);
    let files_total = seed.files.len();
    let delivered: BTreeSet<&str> = page.items.iter().map(|item| item.id.as_str()).collect();
    let not_delivered: Vec<String> = selected
        .selection
        .candidates
        .iter()
        .skip(page.offset)
        .filter(|candidate| matches!(candidate.reason, Reason::TestOfChange { .. }))
        .map(|candidate| candidate.id.to_string())
        .filter(|id| !delivered.contains(id.as_str()))
        .collect();
    if !not_delivered.is_empty() {
        gaps.insert(
            0,
            ChangeGap {
                kind: "tests_not_delivered".to_string(),
                subject: "change".to_string(),
                detail: format!(
                    "{} test(s) the graph reaches the change with were cut by the budget \
                     and are not in this page: they exist, they did not fit",
                    not_delivered.len()
                ),
            },
        );
    }
    let gaps_total = gaps.len();
    let tests_not_delivered = not_delivered.len();
    Ok(ChangePack {
        page,
        report: ChangeReport {
            scope: scope.label().to_string(),
            base: change.base.clone(),
            head: change.head.clone(),
            digest: change.digest(),
            files: seed.files.into_iter().take(FILES_LISTED).collect(),
            files_total,
            files_not_read: change.files_not_read,
            symbols: selected.symbols,
            gaps: gaps.into_iter().take(GAPS_LISTED).collect(),
            gaps_total,
            base_snapshot,
            deleted_symbols,
            base_items,
            tests_not_delivered,
            tests_not_delivered_names: not_delivered
                .into_iter()
                .take(TESTS_NOT_DELIVERED_LISTED)
                .collect(),
            notes,
            advisory: "a reading selection around the changed lines, each item with the \
                       relation that justifies it; the consumers of a deleted symbol are \
                       read from the named base snapshot and are published apart from the \
                       items of the head; it is not an impact analysis, a verification or \
                       a gate decision, and what it lists under gaps is not known"
                .to_string(),
        },
    })
}

impl ChangeReport {
    /// Whether anything of the change is not known: a gap, or files that
    /// were not read.
    pub(super) fn is_partial(&self) -> bool {
        self.gaps_total > 0 || self.files_not_read > 0
    }
}

fn short(revision: &str) -> String {
    revision.chars().take(REVISION_PREFIX).collect()
}

/// The lines the text of the pack carries about the change.
fn notes_of(
    scope: &ChangeScope,
    change: &ChangeBytes,
    files: &[ChangedFile],
    symbols: usize,
    gaps: &[ChangeGap],
) -> Vec<String> {
    let mut notes = vec![format!(
        "change {} {}..{}: {} file(s), {} changed symbol(s)",
        scope.label(),
        short(&change.base),
        short(&change.head),
        files.len(),
        symbols
    )];
    if change.files_not_read > 0 {
        notes.push(format!(
            "not read: {} file(s) past the {MAX_CHANGED_FILES} file bound",
            change.files_not_read
        ));
    }
    if !gaps.is_empty() {
        let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
        for gap in gaps {
            *by_kind.entry(gap.kind.as_str()).or_default() += 1;
        }
        let listed: Vec<String> = by_kind
            .into_iter()
            .map(|(kind, count)| format!("{kind}={count}"))
            .collect();
        notes.push(format!("gaps (not known): {}", listed.join(", ")));
    }
    notes.push(
        "advisory: a reading selection, not an impact analysis or a gate decision".to_string(),
    );
    notes
}
