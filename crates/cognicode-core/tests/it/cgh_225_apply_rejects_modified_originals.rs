//! CGH-225 (CQA-03) — apply rejects an original modified after the preview.
//!
//! Guarantee: the approved state is a hash of the *originals* the preview
//! prepared and showed (full bytes, per file), carried from preview to
//! proposal to apply. A change inside the replaced range therefore breaks
//! the consent exactly like a change outside it.
//!
//! Counterexample (discriminating case): `hello world` -> preview with
//! replacement `safe` for range 6..11 -> human edit to `hello other`
//! *inside* that range -> apply must be refused with
//! `WorkspaceStateMismatch`, zero writes, source intact. The old digest
//! hashed the post-replacement bytes, so the in-range edit vanished
//! before the hash and the apply went through.
//!
//! Healthy control: with no intervening change, the apply publishes
//! `hello safe`. Existing guard control: a change *outside* the range was
//! already a mismatch before this fix and stays one.

use cognicode_core::application::analysis_basis::AnalysisBasis;
use cognicode_core::refactor::apply::{ApplyError, apply};
use cognicode_core::refactor::plan::{PlannedEdit, RefactorPlan, build_plan};
use cognicode_core::refactor::preview::render_preview;
use cognicode_core::refactor::proposal::{
    RefactorProposal, load_proposal_from_file, save_proposal_to_file,
};
use std::fs;
use tempfile::TempDir;

fn scene(tmp: &TempDir) -> (RefactorPlan, std::path::PathBuf) {
    let file = tmp.path().join("a.rs");
    fs::write(&file, "hello world").expect("the source");
    let plan = build_plan(
        tmp.path().to_path_buf(),
        AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
        vec![file.clone()],
        vec![PlannedEdit {
            file: file.clone(),
            byte_range: 6..11,
            replacement: "safe".to_string(),
            deterministic: true,
        }],
        vec![],
        vec![],
    )
    .expect("build plan");
    (plan, file)
}

/// The discriminating case of the card.
#[test]
fn a_change_inside_the_replaced_range_after_the_preview_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let (plan, file) = scene(&tmp);
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    let proposal = RefactorProposal::issue(&plan, &preview);
    assert_eq!(
        proposal.workspace_state_digest,
        preview.workspace_state_digest
    );

    fs::write(&file, "hello other").expect("the human edit inside the range");

    let token = proposal
        .authorization_token(&proposal.token.value)
        .expect("the issued token");
    let res = apply(&plan, &proposal.workspace_state_digest, &token, tmp.path());
    assert!(
        matches!(res, Err(ApplyError::WorkspaceStateMismatch { .. })),
        "an in-range change after the preview must refuse the apply, got {res:?}"
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "hello other",
        "a refused apply writes nothing and leaves the source intact"
    );
}

/// Control of the pre-existing guard: a change outside the replaced
/// range was already a mismatch and must stay one.
#[test]
fn a_change_outside_the_replaced_range_after_the_preview_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let (plan, file) = scene(&tmp);
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    let proposal = RefactorProposal::issue(&plan, &preview);
    assert_eq!(
        proposal.workspace_state_digest,
        preview.workspace_state_digest
    );

    fs::write(&file, "hallo world").expect("the human edit outside the range");

    let token = proposal
        .authorization_token(&proposal.token.value)
        .expect("the issued token");
    let res = apply(&plan, &proposal.workspace_state_digest, &token, tmp.path());
    assert!(
        matches!(res, Err(ApplyError::WorkspaceStateMismatch { .. })),
        "an out-of-range change after the preview must refuse the apply, got {res:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "hallo world");
}

/// Healthy control: unchanged originals apply as planned.
#[test]
fn an_unchanged_original_is_applied_as_planned() {
    let tmp = TempDir::new().unwrap();
    let (plan, file) = scene(&tmp);
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    let proposal = RefactorProposal::issue(&plan, &preview);
    assert_eq!(
        proposal.workspace_state_digest,
        preview.workspace_state_digest
    );

    let token = proposal
        .authorization_token(&proposal.token.value)
        .expect("the issued token");
    let outcome = apply(&plan, &proposal.workspace_state_digest, &token, tmp.path())
        .expect("an unchanged workspace applies");
    assert!(outcome.committed);
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello safe");
}

/// An original that cannot be read at preview time is an explicit
/// error, never empty bytes behind a digest.
#[test]
fn an_unreadable_original_at_preview_is_an_explicit_error() {
    let tmp = TempDir::new().unwrap();
    let (plan, file) = scene(&tmp);
    fs::remove_file(&file).expect("remove the source");
    fs::create_dir(&file).expect("a directory where the source was");

    let res = render_preview(&plan, tmp.path());
    assert!(
        res.is_err(),
        "an unreadable original must not produce a preview, got {res:?}"
    );
}

/// A persisted proposal from another schema version is rejected at
/// load: it cannot keep authorizing after the digest contract changed.
#[test]
fn a_persisted_proposal_with_another_schema_version_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let (plan, _file) = scene(&tmp);
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    let mut proposal = RefactorProposal::issue(&plan, &preview);
    proposal.schema_version = "cognicode.refactor.proposal/v999".to_string();

    let path = tmp.path().join("plan.proposal.json");
    save_proposal_to_file(&proposal, &path).expect("save");
    let loaded = load_proposal_from_file(&path);
    assert!(
        loaded.is_err(),
        "an unknown schema version must be rejected, got {loaded:?}"
    );
}

/// Apply never regenerates authorization: a persisted proposal whose
/// digest does not match the current originals is refused as-is, and
/// the workspace stays untouched.
#[test]
fn a_persisted_proposal_with_a_foreign_digest_does_not_authorize() {
    let tmp = TempDir::new().unwrap();
    let (plan, file) = scene(&tmp);
    let preview = render_preview(&plan, tmp.path()).expect("preview");
    let mut proposal = RefactorProposal::issue(&plan, &preview);
    assert_eq!(
        proposal.workspace_state_digest,
        preview.workspace_state_digest
    );
    proposal.workspace_state_digest = "0000000000000000".to_string();

    let path = tmp.path().join("plan.proposal.json");
    save_proposal_to_file(&proposal, &path).expect("save");
    let loaded = load_proposal_from_file(&path).expect("the current schema loads");
    assert!(loaded.matches_plan(&plan), "same plan, foreign digest");

    let token = loaded
        .authorization_token(&loaded.token.value)
        .expect("the issued token");
    let res = apply(&plan, &loaded.workspace_state_digest, &token, tmp.path());
    assert!(
        matches!(res, Err(ApplyError::WorkspaceStateMismatch { .. })),
        "a foreign digest must refuse the apply without regenerating it, got {res:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello world");
}
