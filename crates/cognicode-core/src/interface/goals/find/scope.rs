//! Admission for graph-backed find on a directory with no repository marker.
//! Refuse an ambiguous scope before the graph loader can read a manifest,
//! resolve calls or publish a snapshot. Do not silently drop a nested tree.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::application::work_budget::{GraphWorkBudget, WorkPhase};
use crate::domain::value_objects::{Language, take_boundary_exclusions};
use crate::infrastructure::graph::source_files::walk_with_boundary;
use crate::infrastructure::walk_policy::repository_marker;

// These limits protect accidental parent-directory searches only. They are
// neither an RSS limit nor a deadline for the graph build itself.
pub(super) const ENTRY_LIMIT: usize = 20_000;
pub(super) const SOURCE_BYTES: u64 = 128 * 1024 * 1024;
const PREFLIGHT_LIMIT: Duration = Duration::from_secs(5);

/// The shared marker check ([`repository_marker`]): the boundary policy
/// lives in `walk_policy`, where every walk obeys it — find's admission
/// only adds its own prefix to the shared verdicts.
fn has_marker(dir: &Path) -> Result<bool, String> {
    repository_marker(dir).map_err(|error| format!("find: {error}"))
}

fn checkpoint(start: Instant, budget: &GraphWorkBudget) -> Result<(), String> {
    if let Err(cut) = budget.check(WorkPhase::Inventory) {
        return Err(format!("find: scope check {cut}"));
    }
    if start.elapsed() >= PREFLIGHT_LIMIT {
        return Err("find: scope check exceeded 5s; select a smaller directory".into());
    }
    Ok(())
}

/// Preserve the repository-root fast path. For a loose source tree, check
/// only entries visible under the product's walk policy. No Git invocation,
/// marker contents, source parsing, snapshot lookup or per-file retention.
pub(super) fn admit(root: &Path, budget: &GraphWorkBudget) -> Result<(), String> {
    let start = Instant::now();
    checkpoint(start, budget)?;
    if has_marker(root)? {
        return checkpoint(start, budget);
    }

    let mut bytes = 0_u64;
    let mut visited = 0_usize;
    // The shared walk prunes nested repositories at the boundary
    // (CGH-316) instead of yielding them: the marker check below can
    // no longer see one, so the refusal reads the boundary recorder
    // the same pass filled. One walk, both verdicts.
    let (walk, excluded) = walk_with_boundary(root);
    for item in walk {
        checkpoint(start, budget)?;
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
    if !take_boundary_exclusions(&excluded).is_empty() {
        return Err(String::from(
            "find: nested repository under an unmarked root; run from the intended repository or worktree, or use inspect --file for one file",
        ));
    }
    checkpoint(start, budget)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_rejects_an_expired_preflight_budget_and_admits_a_fresh_one() {
        let expired = Instant::now()
            .checked_sub(Duration::from_secs(6))
            .expect("an instant six seconds ago");
        let budget = GraphWorkBudget::unbounded();
        let error = checkpoint(expired, &budget).expect_err("expired budget");
        assert!(error.contains("exceeded 5s"), "{error}");
        assert!(checkpoint(Instant::now(), &budget).is_ok());
    }
}
