//! A declaration reader that answers each position once.
//!
//! Costing a candidate and rendering it read the same declaration of the
//! same verified bytes. The pack wraps its reader in a [`MemoDeclarations`]
//! so the second read, and every smaller representation tried when a larger
//! one does not fit, reuses the first answer instead of parsing again.

use std::cell::RefCell;
use std::collections::HashMap;

use super::ports::{DeclarationReader, DeclarationSpan};

/// Where a declaration is asked for: file, line and column.
type Position = (String, u32, u32);

/// Remembers what `inner` answered for a position.
///
/// The memory is valid for one pack only: the pack checks the bytes of every
/// file against the snapshot digest, so a position always names the same
/// source while the memo lives.
pub(super) struct MemoDeclarations<'a> {
    inner: &'a dyn DeclarationReader,
    answers: RefCell<HashMap<Position, Option<DeclarationSpan>>>,
}

impl<'a> MemoDeclarations<'a> {
    /// A memo over `inner` that remembers nothing yet.
    pub(super) fn new(inner: &'a dyn DeclarationReader) -> Self {
        Self {
            inner,
            answers: RefCell::new(HashMap::new()),
        }
    }
}

impl DeclarationReader for MemoDeclarations<'_> {
    fn declaration(
        &self,
        file: &str,
        source: &str,
        line: u32,
        column: u32,
    ) -> Option<DeclarationSpan> {
        let key = (file.to_string(), line, column);
        if let Some(known) = self.answers.borrow().get(&key) {
            return known.clone();
        }
        let answer = self.inner.declaration(file, source, line, column);
        self.answers.borrow_mut().insert(key, answer.clone());
        answer
    }
}
