//! The vocabulary of the graph build report.
//!
//! These types say what a build of the graph could **not** do: the files
//! the walk did not process, the references it could not tie to a
//! declaration, the relations the repository refused. They are enums and
//! structs of `String`; they do no I/O, they know nothing about
//! tree-sitter, and they do not read a single byte of the project.
//!
//! They lived in `infrastructure::graph::per_file_graph` — and, for
//! [`ManifestHole`], in `infrastructure::graph::package` — and `application`
//! imported them from there to read a build report. A build report is a
//! domain fact, not an adapter: the same move that took
//! `TraversalDirection` to `domain::value_objects` takes this vocabulary
//! to the domain. The alternative was a second copy of the report, and two
//! copies of one vocabulary drift.
//!
//! `infrastructure::graph::per_file_graph` re-exports every name here, so
//! the consumers that already spelled them keep compiling unchanged.

use crate::domain::aggregates::CallGraph;
use crate::domain::traits::ParseError;
use crate::domain::value_objects::{PendingReference, RejectedRelation};

/// Why a file was skipped when building a graph.
///
/// Distinguishing these reasons lets callers (CLI/MCP) surface an
/// actionable message instead of "the file disappeared". Adding a new
/// reason is non-breaking: existing consumers pattern-match the
/// variants they care about and a default arm treats anything new as
/// `Other`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkippedFile {
    pub path: String,
    pub reason: SkipReason,
}

/// Why a manifest could not be judged.
///
/// A manifest that cannot be read and a manifest whose text is not a
/// manifest are two different failures, and the coverage says which: the
/// first one is a file that could not be read, the second one is a file that
/// was read and is not what it says to be.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ManifestHole {
    /// The manifest could not be read.
    Unreadable(String),
    /// The manifest was read, but its text is not a manifest.
    Unparseable(String),
}

impl ManifestHole {
    /// The sentence that says what happened, naming the package.
    ///
    /// The package is named here because the manifest that could not be read
    /// is the only thing that says which package it belongs to, and a
    /// coverage that counts a hole without naming what is missing is a
    /// count the reader cannot act on.
    pub fn detail(&self, package: &str) -> String {
        match self {
            ManifestHole::Unreadable(reason) => {
                format!("the manifest of the package `{package}` could not be read: {reason}")
            }
            ManifestHole::Unparseable(reason) => {
                format!("the manifest of the package `{package}` is not a manifest: {reason}")
            }
        }
    }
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

/// Maps a `std::io::Error` to a [`SkipReason`].
///
/// A file whose reader failed is a parse hole, and it says so.
///
/// The rule lives next to the io one so that every path that drops a file
/// classifies it the same way: two rules for the same thing drift, and the
/// drift shows up as a graph that says it read files it never read.
pub fn classify_parse_error(e: &ParseError) -> SkipReason {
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
