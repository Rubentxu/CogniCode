//! The adapter that lists the source files of a tree.
//!
//! The walk is the one the graph is built from, so a caller that asks
//! this port and the graph ask the same question get the same answer
//! about the same tree.

use std::path::Path;

use crate::domain::ports::source_inventory::{SourceFileEntry, SourceInventoryPort};
use crate::infrastructure::graph::source_files;

/// The source files of a tree, as the graph's own walk finds them.
#[derive(Debug, Clone, Copy, Default)]
pub struct TreeSourceInventory;

impl SourceInventoryPort for TreeSourceInventory {
    fn source_files(&self, root: &Path) -> Vec<SourceFileEntry> {
        source_files::inventory(root)
            .source_files()
            .map(|file| SourceFileEntry {
                path: file.path.clone(),
                language: file.language,
            })
            .collect()
    }
}
