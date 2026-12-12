//! CGH-240 (CQR-05) — `refactor --plan-file` must deliver the exact
//! diff it consents to, in text and in JSON, bound to the proposal
//! token it issues.
//!
//! Before CGH-240 the plan-file branch rendered and persisted a
//! preview but returned `CommandOutput::Other`: stdout carried
//! nothing, and only counters plus a token reached the operator on
//! stderr. The operator authorized a diff they never saw.

use std::fs;
use std::path::PathBuf;

use clap::Parser;

use cognicode_cli::cli::Cli;
use cognicode_cli::cli::commands::CommandExecutor;
use cognicode_cli::cli::result::CommandOutput;
use cognicode_core::application::analysis_basis::AnalysisBasis;
use cognicode_core::refactor::plan::{
    PlannedEdit, build_plan, load_plan_from_file, save_plan_to_file,
};
use cognicode_core::refactor::preview::render_preview;

use tempfile::TempDir;

fn workspace_with_plan() -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().expect("tempdir");
    let target = tmp.path().join("a.rs");
    fs::write(&target, "hello world\n").expect("write target");
    let plan = build_plan(
        tmp.path().to_path_buf(),
        AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
        vec![target.clone()],
        vec![PlannedEdit {
            file: target.clone(),
            byte_range: 6..11,
            replacement: "safe".to_string(),
            deterministic: true,
        }],
        vec![],
        vec![],
    )
    .expect("build plan");
    let plan_path = tmp.path().join("plan.json");
    save_plan_to_file(&plan, &plan_path).expect("save plan");
    (tmp, plan_path, target)
}

fn refactor_cli(plan_path: &std::path::Path, format: &str) -> Cli {
    let args = vec![
        "cognicode".to_string(),
        "refactor".to_string(),
        "--plan-file".to_string(),
        plan_path.to_string_lossy().to_string(),
        "--format".to_string(),
        format.to_string(),
        "foo".to_string(),
    ];
    Cli::try_parse_from(args).expect("clap parses the refactor invocation")
}

async fn rendered_preview_text(plan_path: &std::path::Path, format: &str) -> String {
    match CommandExecutor::execute(refactor_cli(plan_path, format))
        .await
        .expect("plan preview succeeds")
    {
        CommandOutput::Rendered { text, .. } => text,
        other => {
            panic!("the plan-file preview must deliver its diff as rendered output, got {other:?}")
        }
    }
}

fn proposal_doc(plan_path: &std::path::Path) -> serde_json::Value {
    let raw = fs::read(plan_path.with_extension("proposal.json")).expect("read proposal");
    serde_json::from_slice(&raw).expect("valid proposal JSON")
}

#[tokio::test]
async fn plan_file_preview_text_shows_the_exact_diff_and_the_issued_token() {
    let (tmp, plan_path, _target) = workspace_with_plan();
    let plan = load_plan_from_file(&plan_path).expect("load plan");
    let expected = render_preview(&plan, tmp.path()).expect("render preview");
    let expected_diff = expected.file_diffs[0].unified_diff.clone();
    assert!(
        expected_diff.contains("-hello world") && expected_diff.contains("+hello safe"),
        "fixture diff must show the real edit: {expected_diff:?}"
    );

    let text = rendered_preview_text(&plan_path, "text").await;
    assert!(
        text.contains(&expected_diff),
        "the preview output must carry the exact unified diff; got:\n{text}"
    );

    let proposal = proposal_doc(&plan_path);
    let token = proposal["token"]["value"].as_str().expect("proposal token");
    assert!(
        text.contains(token),
        "the output must carry the token the proposal issued; got:\n{text}"
    );
    assert_eq!(
        proposal["workspace_state_digest"].as_str(),
        Some(expected.workspace_state_digest.as_str()),
        "the proposal digest is the digest of the preview shown"
    );
    assert!(
        text.contains(&expected.workspace_state_digest),
        "the output must name the workspace digest it refers to; got:\n{text}"
    );
    assert!(
        text.contains(&plan.digest),
        "the output must name the plan digest it refers to; got:\n{text}"
    );
}

#[tokio::test]
async fn plan_file_preview_json_carries_the_same_diff_token_and_digests() {
    let (tmp, plan_path, _target) = workspace_with_plan();
    let plan = load_plan_from_file(&plan_path).expect("load plan");
    let expected = render_preview(&plan, tmp.path()).expect("render preview");

    let text = rendered_preview_text(&plan_path, "json").await;
    let doc: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("json preview output must be one JSON document ({e}):\n{text}"));

    assert_eq!(doc["schema_version"], "cognicode.refactor.plan-preview/v1");
    assert_eq!(doc["plan_id"], plan.id.to_string());
    assert_eq!(doc["plan_digest"], plan.digest);
    assert_eq!(
        doc["workspace_state_digest"],
        expected.workspace_state_digest
    );
    assert_eq!(doc["diffs"][0]["path"], "a.rs");
    assert_eq!(
        doc["diffs"][0]["unified_diff"], expected.file_diffs[0].unified_diff,
        "the JSON diff is byte-identical to the preview diff"
    );

    let proposal = proposal_doc(&plan_path);
    assert_eq!(
        doc["workspace_state_digest"], proposal["workspace_state_digest"],
        "token and proposal refer to the same preview the operator received"
    );
    assert_eq!(doc["token"]["value"], proposal["token"]["value"]);
    assert_eq!(doc["token"]["created_at"], proposal["token"]["created_at"]);
    let proposal_path = doc["proposal_path"].as_str().expect("proposal_path field");
    assert!(
        proposal_path.ends_with("plan.proposal.json"),
        "proposal_path names the persisted proposal: {proposal_path}"
    );
}
