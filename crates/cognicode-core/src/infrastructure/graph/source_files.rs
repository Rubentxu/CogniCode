//! The files a graph is built from, decided once.
//!
//! ## The drift this module closes
//!
//! A graph is built from a set of files. A manifest says whether that
//! graph is still fresh, and to answer that it has to describe the same
//! set. When two places decide the set on their own, they drift, and the
//! drift is invisible: the manifest used to list nine extensions by hand
//! while the graph read thirty, so a change in a Terraform file went
//! unnoticed and the product answered with the graph it had before the
//! edit — reporting a complete build over sources that no longer exist.
//!
//! So the rule is written once, here, and the builder and the manifest
//! both ask this module.
//!
//! ## The rule
//!
//! A file is part of the graph when the language registry recognises its
//! extension. The registry is the authority: adding a language to the
//! product adds it to the graph, and the manifest follows without anyone
//! having to remember to extend a list.
//!
//! ## What the walk obeys
//!
//! The walk is the one the graph has always used: it honours
//! `.gitignore`, it does not descend into hidden entries, and it declines
//! symlinks instead of reading through them. A file the walk declines is
//! not in the graph, so it is not in the manifest either — and the
//! decline is reported, because a project that symlinks its sources in
//! from elsewhere is not fully described by the graph it gets back.
//!
//! ## What the walk prunes by name
//!
//! `WalkFilter` compares the name of every component below the project
//! root with a fixed list (`target`, `node_modules`, `build`, `dist`,
//! `vendor`, `env`, `coverage`, `secrets`, ...) and does not read a
//! directory that matches, at the root and at any depth. The comparison is
//! by name, whole and case-sensitive, and it is blind to content: a source
//! module called `env` is pruned like a virtual environment, and the
//! inventory does not list it as declined.
//!
//! That is kept as it is, on purpose. Over the real repositories of the
//! sandbox it costs a handful of files (`clap_complete/src/env`: 2 of 330
//! Rust files; `chalk/source/vendor`: 6), while narrowing it to the root
//! would put the build output of every nested package (`packages/x/dist`)
//! back in the graph. Either way the set of files of the affected trees
//! changes, and with it the manifest digest and the identity of their
//! snapshots: a published change, not a side effect of a fix. The behaviour
//! is pinned by `the_walk_prunes_by_directory_name`.
//!
//! The answer does not say which directories it pruned, and that is a
//! documented limitation, not an oversight. Publishing each one as a
//! declined entry would turn the coverage of every tree that has such a
//! directory into `partial`: 5 of the 25 repositories of the sandbox have
//! one at their top level alone, and almost all of what the names hold is
//! build output or vendored code. A verdict that is `partial` for that much
//! of the corpus stops telling the consumer which answers to distrust. The
//! README states the limitation where consumers read it.
//!
//! ## The workspace boundary
//!
//! The selected root is the boundary of what this walk will read
//! (CGH-316, extending the admission FSQ-01 applied to find): a
//! directory below the root that carries its own `.git` marker —
//! a file or a directory — is another repository: a neighbouring
//! checkout, a submodule, a worktree of some other root. The walk does
//! not descend into it, before any inventory is materialised, and no
//! second pass pays to discover where the boundary was. The name of
//! the directory decides nothing: `wt` without a marker is read like
//! any other directory, and `packages` with one is pruned like any
//! other.
//!
//! A pruned repository is an *exclusion*, recorded on
//! [`SourceInventory::excluded_repositories`](crate::infrastructure::graph::source_files::SourceInventory::excluded_repositories).
//! It is not a hole in the
//! coverage — nothing behind the boundary was ever declared inside the
//! scope, so its absence is predicated of nothing — and it is not a
//! deletion: a file that disappears from the inventory because its
//! repository left the scope was not deleted by anybody. What the
//! boundary left out is visible as what it is, and the coverage of the
//! declared scope stays readable on its own.
//!
//! ## What the walk could not do
//!
//! A walk is not infallible: a directory the process cannot read, an
//! entry that vanishes between the read and the stat. Those are not
//! files it left out on purpose — they are failures, and they leave a
//! hole in the coverage. The inventory keeps them apart from the
//! decisions, because the two are not the same thing: one of them says
//! "there is nothing there to see" and the other says "there might
//! have been something there and we did not see it".
//!
//! A walk that failed silently used to produce a `Complete` build over
//! a tree it had never seen. That is the same lie as reporting a
//! complete build over sources that no longer exist, and it is closed
//! the same way: the failure is counted, and whoever reads the report
//! can see it.

use std::path::{Path, PathBuf};

use crate::application::work_budget::{BudgetCut, GraphWorkBudget, WorkPhase};
use crate::domain::value_objects::file_time::{measured_millis, seconds_of_millis};
use crate::domain::value_objects::lexical_path::normalize_path;
use crate::domain::value_objects::{Language, WalkFilter};
use crate::infrastructure::graph::per_file_graph::{
    SkipReason, SkippedFile, WalkClassification, classify_declined_ignore_entry,
    classify_walk_extension, ignore_walk_error, walk_error,
};
use crate::infrastructure::walk_policy::{
    BoundaryExclusions, contained_ignore_walk, ignore_is_real_file, new_boundary_exclusions,
    prunes_as_nested_repository, take_boundary_exclusions,
};

/// One file the walk found.
pub struct SourceFile {
    /// The path, as the walk found it.
    pub path: PathBuf,
    /// The language the registry assigns to the extension, if any.
    ///
    /// `None` means the file is not source code. It is still listed,
    /// because the build reports the ones that are a known gap instead of
    /// dropping them in silence.
    pub language: Option<Language>,
    /// Modification time, in milliseconds since the epoch.
    ///
    /// Milliseconds because a manifest has to tell two writes apart that
    /// a filesystem with a coarse clock would report as the same instant.
    ///
    /// `None` when the filesystem does not report a time. A `Some(0)` is a
    /// file written at the epoch, which is a measurement; a `None` is a
    /// file whose clock nobody read, which is not one.
    pub mtime_millis: Option<i64>,
    /// Size in bytes.
    pub size: u64,
}

impl SourceFile {
    /// The modification time in whole seconds.
    ///
    /// The per-file cache compares this one; the manifest compares the
    /// finer one. Both come from the same stat, so they cannot disagree
    /// about which file was read.
    pub fn mtime_secs(&self) -> Option<i64> {
        seconds_of_millis(self.mtime_millis)
    }
}

/// The files of a project, and everything the walk said about the rest.
///
/// Three buckets, so a caller can tell a failure from a decision:
///
/// - `files`: the files the walk yielded. Each one's `language` says
///   whether the graph can read it.
/// - `declined`: the entries the walk refused to follow — symlinks. A
///   decision, but one that leaves a hole: the project is not fully
///   described by the graph it gets back.
/// - `errors`: what the traversal could not do — a directory it could
///   not read, an entry it could not measure. Not a decision: a
///   failure, and it has to be counted.
///
/// Whether a file is a source, an honest gap (`.kt`, `.kts`) or a
/// legitimate exclusion (a README, a lockfile) is *not* a fourth
/// bucket: it is a property of the file, and it is decided by the one
/// classifier that owns it. [`SourceInventory::known_gaps`] and
/// [`SourceInventory::legit_exclusions`] are two views of the same
/// files, not two copies of them.
///
/// The holes of a walk —what it declined, what it could not do and what
/// it could not read yet— are composed in one place,
/// [`SourceInventory::coverage_holes`], so every route that publishes
/// them publishes the same ones.
pub struct SourceInventory {
    /// The tree this inventory describes.
    ///
    /// The walk was rooted here, and the root is what says whether the
    /// content behind a link is inside the tree or out of it.
    root: PathBuf,
    /// Every file the walk yielded and could measure.
    pub files: Vec<SourceFile>,
    /// The entries the walk declined — symlinks — with the reason.
    pub declined: Vec<SkippedFile>,
    /// The errors the traversal produced, with the reason.
    pub errors: Vec<SkippedFile>,
    /// The nested repositories the workspace boundary pruned, sorted.
    ///
    /// Each one is a directory below [`SourceInventory::root`] carrying
    /// its own `.git` marker: another repository the walk deliberately
    /// did not enter. An exclusion, not a hole and not a deletion — see
    /// the module documentation. The cache identity carries this list,
    /// so a boundary that moved is a scope that changed, even when no
    /// file inside the declared scope did.
    pub excluded_repositories: Vec<PathBuf>,
}

impl SourceInventory {
    /// The tree this inventory describes: the root every exclusion and
    /// every file in it is relative to.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The files the graph can read: those the registry recognises.
    ///
    /// A file whose extension no language claims is not part of the
    /// graph, so it is not part of the manifest that describes it.
    pub fn source_files(&self) -> impl Iterator<Item = &SourceFile> {
        self.files.iter().filter(|f| f.language.is_some())
    }

    /// The sources in a language we know about but do not support yet
    /// (`.kt`, `.kts`): an honest gap, with the reason that names it.
    ///
    /// A gap travels with its reason so that whoever publishes it does
    /// not have to rebuild it — and so that a gap cannot be read as a
    /// decision.
    pub fn known_gaps(&self) -> Vec<SkippedFile> {
        self.files
            .iter()
            .filter(|f| matches!(classify(f), WalkClassification::KnownUnsupportedGap))
            .map(|f| SkippedFile {
                path: f.path.to_string_lossy().into_owned(),
                reason: SkipReason::UnsupportedExtension(extension_of(&f.path)),
            })
            .collect()
    }

    /// The holes in the coverage of this tree, in one list.
    ///
    /// Three things leave the graph incomplete: what the walk DECLINED
    /// (a symlink it refused to follow) and did not cover anyway, what it
    /// could not DO (a directory it could not read, an entry it could not
    /// measure), and what it could not READ yet (a language nobody
    /// supports yet).
    ///
    /// They are one list because a consumer cannot act on three lists:
    /// what it has to know is whether the graph it holds describes the
    /// whole tree. Three routes that compose this list on their own are
    /// three answers waiting to drift apart, so the composition lives
    /// here and the routes call it.
    pub fn coverage_holes(&self) -> Vec<SkippedFile> {
        let mut holes = Vec::with_capacity(self.declined.len() + self.errors.len());
        holes.extend(
            self.declined
                .iter()
                .filter(|declined| self.leaves_a_hole(declined))
                .cloned(),
        );
        holes.extend(self.errors.iter().cloned());
        holes.extend(self.known_gaps());
        holes
    }

    /// Whether a decline leaves content that this walk does not describe.
    ///
    /// The walk never follows a link —that is the law and it does not
    /// change here—. What this decides is whether the decline COSTS the
    /// coverage:
    ///
    /// - a link that points inside the workspace describes content the
    ///   walk reads under its real name (a source), or content the graph
    ///   never claimed (a licence): declining it leaves nothing out, and
    ///   counting it as a hole trains the reader to ignore `partial`;
    /// - a link that points outside describes content the walk cannot
    ///   reach: that content is a hole, and it is named as one.
    ///
    /// A decline that is not a link is a hole: the walk said it could not
    /// read what was there.
    fn leaves_a_hole(&self, declined: &SkippedFile) -> bool {
        let SkipReason::Symlink { target } = &declined.reason else {
            return true;
        };
        !self.points_inside(&declined.path, Path::new(target))
    }

    /// Whether the target of a link stays inside the workspace.
    ///
    /// The target is read as the link spells it —relative to the link's
    /// own directory— and then compared with the root by the path the
    /// disk says: the canonical one resolves the `..` of a relative target
    /// AND the components that are themselves links. A target that does
    /// not exist cannot be canonicalized, so it is normalized lexically:
    /// its `..` still has to be resolved for the comparison to mean
    /// anything.
    fn points_inside(&self, link: &str, target: &Path) -> bool {
        let link = Path::new(link);
        let resolved = if target.is_absolute() {
            target.to_path_buf()
        } else {
            link.parent().unwrap_or(Path::new("")).join(target)
        };
        let resolved =
            std::fs::canonicalize(&resolved).unwrap_or_else(|_| normalize_path(&resolved));
        let root = std::fs::canonicalize(&self.root).unwrap_or_else(|_| normalize_path(&self.root));
        resolved.starts_with(&root)
    }

    /// The files the analysis leaves out on purpose: a README, a
    /// lockfile, an image. A decision, not a gap — the coverage is
    /// complete without them, and nothing has to be reported about
    /// them.
    pub fn legit_exclusions(&self) -> Vec<&SourceFile> {
        self.files
            .iter()
            .filter(|f| matches!(classify(f), WalkClassification::LegitExclusion))
            .collect()
    }
}

/// The classification of a file, decided by the classifier that owns it.
///
/// The registry is the same one `SourceFile::language` is read from, so
/// "is this a source?" and "is this a gap?" cannot disagree.
fn classify(file: &SourceFile) -> WalkClassification {
    classify_walk_extension(file.path.extension().and_then(|e| e.to_str()))
}

/// The extension of a path, spelled the way the registry spells it.
fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_string()
}

/// The walk every route over the tree uses.
///
/// This is the only place that says which entries of a project tree a
/// route may look at: it honours `.gitignore`, it skips hidden entries,
/// it never follows a symlink, it does not descend into the names
/// [`WalkFilter`] declares (`target`, `node_modules`, the secrets, ...),
/// and it stops at the workspace boundary — a nested repository below
/// the selected root is never entered (see the module documentation).
///
/// The pruning happens BEFORE the descent. A directory the filter
/// excludes is not read, so a failure inside it is not a hole in the
/// coverage — nothing there was ever going to be covered — and a tree
/// full of build output costs no more than its top-level entry.
///
/// Every route that reads files of a project (the graph, the light
/// index, the search index, the usage search, the fallback provider)
/// takes its entries from here or from [`inventory`], which is built on
/// it. A route that opens its own walk decides the set of files on its
/// own, and two routes that decide it on their own drift: the same
/// question then gets two answers, and neither says it is partial.
pub fn walk(project_dir: &Path) -> ignore::Walk {
    walk_with_boundary(project_dir).0
}

/// [`walk`], recording the nested repositories it pruned at the
/// workspace boundary.
///
/// The pruning happens in the same pass that yields the entries —
/// BEFORE the descent into a pruned directory, so nothing behind the
/// boundary is ever read to decide that it is behind it — and the
/// recorder is filled as the iterator advances. A caller that needs
/// the exclusions ([`inventory`]) consumes the walk it was handed;
/// one that only reads files ([`real_files`]) discards the recorder
/// and keeps the boundary. The find admission is the other consumer:
/// it refuses an unmarked root precisely when this recorder fills.
pub(crate) fn walk_with_boundary(project_dir: &Path) -> (ignore::Walk, BoundaryExclusions) {
    let filter = WalkFilter::default();
    let root = project_dir.to_path_buf();
    let excluded = new_boundary_exclusions();
    let recorder = excluded.clone();
    let walk = contained_ignore_walk(project_dir)
        .hidden(true)
        .git_ignore(true)
        .git_exclude(true)
        // The order is the names' order, not the disk's: two disks (or two
        // runs) that hold the same tree yield the same files in the same
        // order, so whatever a route keeps "first" is the same thing
        // everywhere.
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |entry| {
            if filter.matches_any_component(entry.path(), &root) {
                return false;
            }
            let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
            !prunes_as_nested_repository(entry.path(), entry.depth(), is_dir, &recorder)
        })
        .build();
    (walk, excluded)
}

/// The nested repositories a walk of `project_dir` prunes at the
/// workspace boundary, without measuring any file.
///
/// The boundary is decided while walking the names only: the caller
/// that holds a snapshot key to compare ([`crate::application::graph_snapshot`])
/// learns the current scope without paying for a second inventory.
/// Consuming the walk is what fills the recorder.
pub fn boundary_exclusions(project_dir: &Path) -> Vec<PathBuf> {
    let (walk, excluded) = walk_with_boundary(project_dir);
    for _entry in walk {}
    take_boundary_exclusions(&excluded)
}

/// The real files [`walk`] yields, for a route that only needs to look at
/// them and has nothing to say about an entry it could not stat.
///
/// An entry the walk failed on is dropped here; a route that must publish
/// such an entry as a hole takes [`inventory`] instead. The probe that
/// asks "is there anything to analyse at all" is the case this is for: it
/// stops at the first source and never reports coverage.
pub fn real_files(project_dir: &Path) -> impl Iterator<Item = PathBuf> {
    walk(project_dir)
        .filter_map(|entry| entry.ok())
        .filter(ignore_is_real_file)
        .map(|entry| entry.into_path())
}

/// The hole a file leaves when the walk found it and a route could not
/// read it.
///
/// The walk yields the file, the route opens it, and the open fails
/// (permissions, a race with a delete). That is not a file the route
/// left out on purpose: whatever it declares is missing from the answer,
/// so the failure is kept, with its cause, next to the other holes of the
/// tree instead of vanishing in a `continue`.
pub fn unreadable(path: &Path, error: &std::io::Error) -> SkippedFile {
    SkippedFile {
        path: path.to_string_lossy().into_owned(),
        reason: SkipReason::Read(error.to_string()),
    }
}

/// Test-only observation of how many inventories and content openings a
/// route performed on this thread. Lets a contract test pin "one
/// inventory, one open per selected source" without a filesystem race or
/// a timing barrier.
#[cfg(test)]
pub(crate) mod probe {
    use std::cell::{Cell, RefCell};
    use std::path::{Path, PathBuf};

    thread_local! {
        static INVENTORIES: Cell<usize> = const { Cell::new(0) };
        static CONTENT_READS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn record_inventory() {
        INVENTORIES.with(|count| count.set(count.get() + 1));
    }

    pub(crate) fn record_content_read(path: &Path) {
        CONTENT_READS.with(|reads| reads.borrow_mut().push(path.to_path_buf()));
    }

    pub(crate) fn reset() {
        INVENTORIES.with(|count| count.set(0));
        CONTENT_READS.with(|reads| reads.borrow_mut().clear());
    }

    pub(crate) fn inventories() -> usize {
        INVENTORIES.with(|count| count.get())
    }

    pub(crate) fn content_reads() -> Vec<PathBuf> {
        CONTENT_READS.with(|reads| reads.borrow().clone())
    }

    pub(crate) fn content_reads_of(path: &Path) -> usize {
        CONTENT_READS.with(|reads| {
            reads
                .borrow()
                .iter()
                .filter(|read| read.as_path() == path)
                .count()
        })
    }
}

/// Opens one selected source for its content.
///
/// The single place a tree route reads a file body, so a route that reads
/// a source once cannot leave another reading hidden behind a second
/// helper. Tests observe the openings through the probe above.
pub fn read_content(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(test)]
    probe::record_content_read(path);
    std::fs::read(path)
}

/// Walks `project_dir` and decides which files the graph is built from.
pub fn inventory(project_dir: &Path) -> SourceInventory {
    collect_inventory(project_dir, None).expect("a walk without a budget never cuts")
}

/// [`inventory`] within a caller's work budget.
///
/// The budget is consulted before the walk and at every entry the walk
/// yields, so a withdrawal or a spent deadline stops the walk at its
/// next step instead of after the whole tree. The entries are charged by
/// the caller against the inventory it received, as the graph producer
/// already does; this function only makes the walk stoppable.
pub fn inventory_within(
    project_dir: &Path,
    budget: &GraphWorkBudget,
) -> Result<SourceInventory, BudgetCut> {
    collect_inventory(project_dir, Some(budget))
}

fn collect_inventory(
    project_dir: &Path,
    budget: Option<&GraphWorkBudget>,
) -> Result<SourceInventory, BudgetCut> {
    #[cfg(test)]
    probe::record_inventory();
    if let Some(budget) = budget {
        budget.check(WorkPhase::Inventory)?;
    }
    let mut files = Vec::new();
    let mut declined = Vec::new();
    let mut errors = Vec::new();

    let (walk, excluded) = walk_with_boundary(project_dir);
    for entry in walk {
        if let Some(budget) = budget {
            budget.check(WorkPhase::Inventory)?;
        }
        // An error of the walk is not a file it left out: it is a
        // failure of the traversal, and it leaves a hole. It is kept
        // apart from the decisions so that the caller can count it.
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                errors.push(ignore_walk_error(&err));
                continue;
            }
        };

        let path = entry.path();
        if !ignore_is_real_file(&entry) {
            // A symlink is declined, not forgotten: the caller has to
            // know that the graph does not describe what is behind it.
            if let Some(reason) = classify_declined_ignore_entry(&entry) {
                declined.push(SkippedFile {
                    path: path.to_string_lossy().to_string(),
                    reason,
                });
            }
            continue;
        }

        // A file the walk yields but cannot measure is not a measured
        // file. Publishing it with `mtime 0, size 0` would say "this
        // file was last written at the epoch", which is a fact we do
        // not know; the failure stays a failure.
        match measure(path, std::fs::metadata(path)) {
            Ok(file) => files.push(file),
            Err(err) => {
                errors.push(walk_error(Some(path), &err));
                continue;
            }
        }
    }

    Ok(SourceInventory {
        root: project_dir.to_path_buf(),
        files,
        declined,
        errors,
        excluded_repositories: take_boundary_exclusions(&excluded),
    })
}

/// The measurement of a file the walk yielded.
///
/// A file the walk delivers and that cannot be measured is not a
/// measured file. Publishing it with `mtime 0, size 0` would say "this
/// file was last written at the epoch", which is a fact we do not
/// know; so the failure is returned as a failure, with its cause, and
/// whoever walks decides what to do with it.
fn measure(
    path: &Path,
    meta: std::io::Result<std::fs::Metadata>,
) -> Result<SourceFile, std::io::Error> {
    let meta = meta?;
    Ok(SourceFile {
        path: path.to_path_buf(),
        language: Language::from_extension(path.extension()),
        // La fecha que el sistema de ficheros publica, o ninguna si no la
        // publica. El fichero se midio; lo que puede faltar es su reloj.
        mtime_millis: measured_millis(meta.modified().ok()),
        size: meta.len(),
    })
}

/// The measurement of one file, the way the walk measures the files it
/// yields.
///
/// A caller that reads a file ahead of a build and wants the build to
/// recognise it has to describe it the way the build will: the same
/// clock, the same size. This is the walk's own measurement, so the two
/// cannot drift.
pub fn measured(path: &Path) -> Result<SourceFile, std::io::Error> {
    measure(path, std::fs::metadata(path))
}

/// The tree as the walk found it: the files it read and the holes it
/// declares.
///
/// The walk is the owner of "which files are the project", and the
/// tree is the answer to that question in the vocabulary the
/// application speaks: the files, and the holes. One walk says both,
/// and a second walk would be paying twice for the same tree.
pub fn tree_state(
    inventory: &SourceInventory,
) -> crate::application::services::analysis_service::TreeState {
    crate::application::services::analysis_service::TreeState {
        files: inventory
            .source_files()
            .filter_map(|file| {
                Some(crate::application::graph_snapshot::TreeFile {
                    path: file.path.clone(),
                    language: file.language?,
                    mtime_millis: file.mtime_millis,
                })
            })
            .collect(),
        holes: inventory.coverage_holes(),
        excluded_repositories: inventory.excluded_repositories.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The decision, not the race.
    ///
    /// The filesystem can only fail to measure a file by removing it
    /// between the read and the stat, and that is not reproducible
    /// without a race. What IS reproducible — and what the contract
    /// asks for — is the decision: a file that could not be measured
    /// does not come out as a measured file with a zeroed timestamp.
    #[test]
    fn a_file_that_cannot_be_measured_is_not_a_measured_file() {
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "EACCES");
        let out = measure(Path::new("src/main.rs"), Err(denied));
        assert!(
            out.is_err(),
            "un fichero que no se puede medir no se publica como medido: {:?}",
            out.map(|f| f.mtime_millis)
        );
    }

    /// The other side of the same decision: a file that CAN be measured
    /// is published with the facts of its measurement, and not with
    /// zeroes.
    #[test]
    fn a_measured_file_publishes_its_measurement() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "fn main() {}\n").expect("main.rs");
        let expected_size = std::fs::metadata(&path).expect("metadata").len();

        let file = measure(&path, std::fs::metadata(&path)).expect("the file is measurable");

        assert_eq!(file.size, expected_size);
        assert!(
            file.mtime_millis.is_some_and(|mtime| mtime > 0),
            "una medida real no es cero"
        );
        assert!(
            file.language.is_some(),
            "una fuente que el registro reconoce se publica con su lenguaje"
        );
    }
}
