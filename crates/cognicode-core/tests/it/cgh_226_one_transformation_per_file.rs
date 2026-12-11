//! CGH-226 (CQA-04) — preview and apply share one transformation per file.
//!
//! Guarantee: for every file, the bytes the apply publishes are exactly
//! `preview.new_bytes`, computed from a single copy of the original with
//! all of the file's edits applied in one pass over original offsets.
//! Invalid ranges (out of bounds, `start > end`) and overlapping edits
//! are rejected before anything is written. If publishing a later file
//! fails, files already published are restored byte-for-byte to their
//! originals in reverse order; a restore that cannot complete yields an
//! explicit incomplete-recovery result naming the paths and keeping the
//! originals recoverable. The batch as a whole is never atomic and no
//! recovery after a process crash is promised.
//!
//! Counterexample (discriminating case): `hello world foo bar` with
//! two edits of different lengths (6..11 -> `Rust`, 12..16 ->
//! `extended!`). The preview, interpreting offsets over the original,
//! yields `hello Rust extended!bar`. The old apply spliced edit by
//! edit, re-reading the file after the first splice, so the second
//! range landed on the wrong bytes and the file diverged silently.
//! The old rollback also restored per-edit copies forwards, leaving
//! the intermediate state instead of the original.
//!
//! Healthy control: zero edits and one edit publish exactly the preview
//! bytes, before and after the fix.

use chrono::Utc;
use cognicode_core::application::analysis_basis::AnalysisBasis;
use cognicode_core::refactor::apply::{AuthorizationToken, apply, compute_workspace_state_digest};
use cognicode_core::refactor::plan::{PlannedEdit, RefactorPlan, build_plan};
use cognicode_core::refactor::preview::render_preview;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

fn fresh_token() -> AuthorizationToken {
    AuthorizationToken {
        value: "tk-cgh226".to_string(),
        created_at: Utc::now(),
    }
}

fn edit(file: &std::path::Path, range: std::ops::Range<usize>, replacement: &str) -> PlannedEdit {
    PlannedEdit {
        file: file.to_path_buf(),
        byte_range: range,
        replacement: replacement.to_string(),
        deterministic: true,
    }
}

fn plan_for(tmp: &TempDir, files: &[PathBuf], edits: Vec<PlannedEdit>) -> RefactorPlan {
    build_plan(
        tmp.path().to_path_buf(),
        AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
        files.to_vec(),
        edits,
        vec![],
        vec![],
    )
    .expect("build plan")
}

/// Healthy control (0 edits): nothing to transform, nothing published.
#[test]
fn preview_bytes_match_post_apply_bytes_with_zero_edits() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("a.rs");
    fs::write(&file, "hello world").unwrap();
    let plan = plan_for(&tmp, std::slice::from_ref(&file), vec![]);
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    let outcome = apply(
        &plan,
        &preview.workspace_state_digest,
        &fresh_token(),
        tmp.path(),
    )
    .expect("apply with zero edits");
    assert!(outcome.committed);
    assert!(outcome.applied_files.is_empty());
    assert_eq!(fs::read(&file).unwrap(), b"hello world");
}

/// Healthy control (1 edit): the published bytes are the preview bytes.
#[test]
fn preview_bytes_match_post_apply_bytes_with_one_edit() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("a.rs");
    fs::write(&file, "hello world").unwrap();
    let plan = plan_for(
        &tmp,
        std::slice::from_ref(&file),
        vec![edit(&file, 6..11, "safe")],
    );
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    let expected = preview.file_diffs[0].new_bytes.clone();
    apply(
        &plan,
        &preview.workspace_state_digest,
        &fresh_token(),
        tmp.path(),
    )
    .expect("apply with one edit");
    assert_eq!(fs::read(&file).unwrap(), expected);
    assert_eq!(expected, b"hello safe");
}

/// The discriminating case: two edits of different lengths on one file.
/// Offsets are over the original, so the result must be the preview's
/// `new_bytes` exactly.
#[test]
fn preview_bytes_match_post_apply_bytes_with_two_edits_of_different_lengths() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("a.rs");
    fs::write(&file, "hello world foo bar").unwrap();
    let plan = plan_for(
        &tmp,
        std::slice::from_ref(&file),
        vec![edit(&file, 6..11, "Rust"), edit(&file, 12..16, "extended!")],
    );
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    let expected = preview.file_diffs[0].new_bytes.clone();
    assert_eq!(expected, b"hello Rust extended!bar");
    apply(
        &plan,
        &preview.workspace_state_digest,
        &fresh_token(),
        tmp.path(),
    )
    .expect("apply with two edits");
    assert_eq!(
        fs::read(&file).unwrap(),
        expected,
        "post-apply bytes must equal preview.new_bytes byte for byte"
    );
}

/// Overlapping edits on the second file are rejected before anything is
/// written: the first file keeps its original bytes.
#[test]
fn overlapping_edits_are_rejected_before_any_write() {
    let tmp = TempDir::new().unwrap();
    let dir_a = tmp.path().join("a");
    let dir_b = tmp.path().join("b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let file_a = dir_a.join("a.rs");
    let file_b = dir_b.join("b.rs");
    fs::write(&file_a, "hello world").unwrap();
    fs::write(&file_b, "0123456789").unwrap();
    let plan = plan_for(
        &tmp,
        &[file_a.clone(), file_b.clone()],
        vec![
            edit(&file_a, 6..11, "safe"),
            edit(&file_b, 0..5, "xxxxx"),
            edit(&file_b, 3..8, "yyyyy"),
        ],
    );
    let digest = compute_workspace_state_digest(&plan).expect("digest of the originals");
    let res = apply(&plan, &digest, &fresh_token(), tmp.path());
    let err_dbg = format!("{res:?}");
    assert!(res.is_err(), "overlapping edits must be rejected, got Ok");
    assert!(
        err_dbg.contains("OverlappingEdits"),
        "the rejection must name the overlap, got {err_dbg}"
    );
    assert_eq!(
        fs::read(&file_a).unwrap(),
        b"hello world",
        "a rejection before publication writes nothing"
    );
    assert_eq!(fs::read(&file_b).unwrap(), b"0123456789");
}

/// Out-of-bounds and inverted (`start > end`) ranges are rejected before
/// anything is written.
#[test]
fn invalid_ranges_are_rejected_before_any_write() {
    for (start, end) in [(0usize, 999usize), (8, 3), (50, 60)] {
        let bad = start..end;
        let tmp = TempDir::new().unwrap();
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let file_a = dir_a.join("a.rs");
        let file_b = dir_b.join("b.rs");
        fs::write(&file_a, "hello world").unwrap();
        fs::write(&file_b, "0123456789").unwrap();
        let plan = plan_for(
            &tmp,
            &[file_a.clone(), file_b.clone()],
            vec![
                edit(&file_a, 6..11, "safe"),
                edit(&file_b, bad.clone(), "zz"),
            ],
        );
        let digest = compute_workspace_state_digest(&plan).expect("digest of the originals");
        let res = apply(&plan, &digest, &fresh_token(), tmp.path());
        let err_dbg = format!("{res:?}");
        assert!(
            res.is_err(),
            "range {bad:?} must be rejected before writing, got Ok"
        );
        assert!(
            err_dbg.contains("InvalidRange") || err_dbg.contains("RangeOutOfBounds"),
            "the rejection must name the invalid range, got {err_dbg}"
        );
        assert_eq!(
            fs::read(&file_a).unwrap(),
            b"hello world",
            "range {bad:?}: a rejection before publication writes nothing"
        );
        assert_eq!(fs::read(&file_b).unwrap(), b"0123456789");
    }
}

/// Two spellings of the same file (`a.rs` and `sub/../a.rs`, same
/// canonical path) are one file for preview and for the digest, so apply
/// must also prepare and publish them as one transformation: both edits
/// land, exactly the preview bytes.
#[test]
fn mixed_spellings_of_one_file_publish_one_transformation() {
    let tmp = TempDir::new().unwrap();
    let sub = tmp.path().join("sub");
    fs::create_dir_all(&sub).unwrap();
    let file = tmp.path().join("a.rs");
    let alias = sub.join("..").join("a.rs");
    assert_ne!(file, alias, "the two spellings must differ as paths");
    fs::write(&file, "hello world foo bar").unwrap();
    let plan = plan_for(
        &tmp,
        std::slice::from_ref(&file),
        vec![
            edit(&file, 6..11, "Rust"),
            edit(&alias, 12..16, "extended!"),
        ],
    );
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    assert_eq!(preview.file_diffs.len(), 1, "preview sees one file");
    let expected = preview.file_diffs[0].new_bytes.clone();
    assert_eq!(expected, b"hello Rust extended!bar");
    let outcome = apply(
        &plan,
        &preview.workspace_state_digest,
        &fresh_token(),
        tmp.path(),
    )
    .expect("apply with mixed spellings");
    assert!(outcome.committed);
    assert_eq!(
        fs::read(&file).unwrap(),
        expected,
        "both spellings' edits must land in one publication"
    );
}

/// Control: overlapping ranges across the two spellings of one file are
/// rejected like an overlap within one spelling, before any write.
#[test]
fn overlapping_edits_across_spellings_are_rejected_before_any_write() {
    let tmp = TempDir::new().unwrap();
    let sub = tmp.path().join("sub");
    fs::create_dir_all(&sub).unwrap();
    let file = tmp.path().join("a.rs");
    let alias = sub.join("..").join("a.rs");
    fs::write(&file, "hello world foo bar").unwrap();
    let plan = plan_for(
        &tmp,
        std::slice::from_ref(&file),
        vec![
            edit(&file, 6..12, "Rust"),
            edit(&alias, 10..16, "extended!"),
        ],
    );
    let digest = compute_workspace_state_digest(&plan).expect("digest of the original");
    let res = apply(&plan, &digest, &fresh_token(), tmp.path());
    let err_dbg = format!("{res:?}");
    assert!(
        res.is_err(),
        "cross-spelling overlap must be rejected, got Ok"
    );
    assert!(
        err_dbg.contains("OverlappingEdits"),
        "the rejection must name the overlap, got {err_dbg}"
    );
    assert_eq!(
        fs::read(&file).unwrap(),
        b"hello world foo bar",
        "a rejection before publication writes nothing"
    );
}

/// If publishing the second file fails, the first file — which carries
/// two edits of different lengths — is restored byte-for-byte to its
/// original, not to an intermediate state.
#[cfg(unix)]
#[test]
fn a_failed_publication_restores_earlier_files_byte_for_byte() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let dir_a = tmp.path().join("a");
    let dir_b = tmp.path().join("b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let file_a = dir_a.join("a.rs");
    let file_b = dir_b.join("b.rs");
    fs::write(&file_a, "hello world foo bar").unwrap();
    fs::write(&file_b, "untouched").unwrap();
    let plan = plan_for(
        &tmp,
        &[file_a.clone(), file_b.clone()],
        vec![
            edit(&file_a, 6..11, "Rust"),
            edit(&file_a, 12..16, "extended!"),
            edit(&file_b, 0..9, "changed"),
        ],
    );
    let preview = render_preview(&plan, tmp.path()).expect("preview");

    // Publishing file_b fails: its directory is not writable, so the
    // exclusive temporary cannot be created next to it.
    let readonly = fs::metadata(&dir_b).unwrap().permissions();
    fs::set_permissions(&dir_b, fs::Permissions::from_mode(0o500)).unwrap();
    let res = apply(
        &plan,
        &preview.workspace_state_digest,
        &fresh_token(),
        tmp.path(),
    );
    fs::set_permissions(&dir_b, readonly).unwrap();

    assert!(
        res.is_err(),
        "publishing into a read-only directory must fail, got {res:?}"
    );
    assert_eq!(
        fs::read(&file_a).unwrap(),
        b"hello world foo bar",
        "the already-published file must be back to its exact original bytes"
    );
    assert_eq!(fs::read(&file_b).unwrap(), b"untouched");
}
