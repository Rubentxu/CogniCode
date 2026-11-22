//! The adapter that applies an edit to a copy of a file.
//!
//! The refactor edits a copy, in memory, to see whether the result
//! still parses. The effect is at the edge: the virtual filesystem
//! holds the copy, and the caller gets the content back.

use lsp_types::Url;

use crate::domain::ports::refactor::SourceEditor;
use crate::domain::traits::file_system::TextEdit;
use crate::domain::traits::refactor_strategy::RefactorError;
use crate::infrastructure::vfs::VirtualFileSystem;

/// Applies edits to a copy of a file, in memory.
#[derive(Debug, Clone, Copy, Default)]
pub struct VirtualFileSystemEditor;

impl SourceEditor for VirtualFileSystemEditor {
    fn apply(&self, path: &str, source: &str, edits: &[TextEdit]) -> Result<String, RefactorError> {
        let mut vfs = VirtualFileSystem::new();
        let url =
            Url::from_file_path(path).map_err(|_| RefactorError::FileNotFound(path.to_string()))?;
        vfs.set_content(url.clone(), source.to_string());
        vfs.apply_edits_to_file(&url, edits.to_vec())
            .map(|content| content.to_string())
            .map_err(|e| RefactorError::IoError(e.to_string()))
    }
}
