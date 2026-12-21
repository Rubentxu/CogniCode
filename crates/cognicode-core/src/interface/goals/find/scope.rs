//! Admission for graph-backed find on a directory with no repository marker.
//! Refuse an ambiguous scope before the graph loader can read a manifest,
//! resolve calls or publish a snapshot. Do not silently drop a nested tree.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::domain::value_objects::Language;
use crate::infrastructure::graph::source_files::walk;

// These limits protect accidental parent-directory searches only. They are
// neither an RSS limit nor a deadline for the graph build itself.
pub(super) const ENTRY_LIMIT: usize = 20_000;
pub(super) const SOURCE_BYTES: u64 = 128 * 1024 * 1024;
const PREFLIGHT_LIMIT: Duration = Duration::from_secs(5);

fn has_marker(dir: &Path) -> Result<bool, String> {
    match dir.join(".git").symlink_metadata() {
        Ok(meta) if meta.is_file() || meta.is_dir() => Ok(true),
        Ok(_) => Err("find: unexpected .git entry; select a repository root".into()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("find: cannot check repository boundary: {error}")),
    }
}

fn checkpoint(start: Instant, cancelled: Option<&AtomicBool>) -> Result<(), String> {
    if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err("find: scope check cancelled".into());
    }
    if start.elapsed() >= PREFLIGHT_LIMIT {
        return Err("find: scope check exceeded 5s; select a smaller directory".into());
    }
    Ok(())
}

/// Preserve the repository-root fast path. For a loose source tree, check
/// only entries visible under the product's walk policy. No Git invocation,
/// marker contents, source parsing, snapshot lookup or per-file retention.
pub(super) fn admit(root: &Path, cancelled: Option<&AtomicBool>) -> Result<(), String> {
    let start = Instant::now();
    checkpoint(start, cancelled)?;
    if has_marker(root)? {
        return checkpoint(start, cancelled);
    }

    let mut bytes = 0_u64;
    let mut visited = 0_usize;
    for item in walk(root) {
        checkpoint(start, cancelled)?;
        let entry = item.map_err(|err| format!("find: cannot establish scope: {err}"))?;
        if entry.depth() == 0 {
            continue;
        }
        visited += 1;
        if visited > ENTRY_LIMIT {
            return Err(format!(
                "find: unmarked tree exceeds {ENTRY_LIMIT} entries; select a smaller directory"
            ));
        }
        let path = entry.path();
        if entry.file_type().is_some_and(|kind| kind.is_dir()) && has_marker(path)? {
            return Err(String::from(
                "find: nested repository under an unmarked root; run from the intended repository or worktree, or use inspect --file for one file",
            ));
        }
        if entry.file_type().is_some_and(|kind| kind.is_file())
            && Language::from_path(path).is_some()
        {
            let meta = path
                .symlink_metadata()
                .map_err(|err| format!("find: cannot measure a source: {err}"))?;
            if !meta.is_file() {
                return Err("find: entry changed during scope check".into());
            }
            bytes = bytes.saturating_add(meta.len());
            if bytes > SOURCE_BYTES {
                return Err(format!(
                    "find: unmarked tree exceeds {SOURCE_BYTES} source bytes; select a smaller directory"
                ));
            }
        }
    }
    checkpoint(start, cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_rejects_an_expired_preflight_budget_and_admits_a_fresh_one() {
        let expired = Instant::now()
            .checked_sub(Duration::from_secs(6))
            .expect("an instant six seconds ago");
        let error = checkpoint(expired, None).expect_err("expired budget");
        assert!(error.contains("exceeded 5s"), "{error}");
        assert!(checkpoint(Instant::now(), None).is_ok());
    }
}
