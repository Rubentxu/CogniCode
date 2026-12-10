//! The port that lists the source files of a tree.
//!
//! The walk that finds them is the adapter's: what the tree holds, and
//! what the walk declines, is a fact about the filesystem. The port
//! publishes the files and the language each one is read in, and that is
//! all a caller needs to know.

use std::path::{Path, PathBuf};

use crate::domain::value_objects::Language;

/// One source file of a tree.
#[derive(Debug, Clone)]
pub struct SourceFileEntry {
    /// The path, as the walk found it.
    pub path: PathBuf,
    /// The language the file is read in, when one claims it.
    ///
    /// `None` means no language claims the file: it is not source code.
    pub language: Option<Language>,
}

/// The source files of a tree.
///
/// Named with the `Port` suffix because the tree already has two
/// `SourceInventory` types —the revision an SCM read produced, and the
/// walk the graph built from— and this is the capability that answers
/// for either of them, not another inventory.
pub trait SourceInventoryPort: Send + Sync {
    /// The files of the tree that hold source, with the language each
    /// one is read in.
    ///
    /// The walk is the one the graph was built from: what it declines is
    /// not a file, and a caller that asked a different walk would get a
    /// different answer about the same tree.
    fn source_files(&self, root: &Path) -> Vec<SourceFileEntry>;
}
