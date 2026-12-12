//! CGH-240 (CQR-05) — what the operator receives from
//! `refactor --plan-file`.
//!
//! The preview rendered for consent is the preview delivered here:
//! the exact unified diff per file, in text or as one JSON document
//! (`--format json`), together with the plan and workspace digests
//! and the token of the proposal issued from that same preview.
//! Nothing is re-rendered or re-read: the caller passes the preview
//! and proposal it already persisted.

use std::path::Path;

use cognicode_core::refactor::plan::RefactorPlan;
use cognicode_core::refactor::preview::RefactorPreview;
use cognicode_core::refactor::proposal::RefactorProposal;

/// Renders the plan-file preview answer (and keeps the stderr
/// diagnostics the branch has always emitted).
pub(crate) fn render_plan_preview_output(
    plan: &RefactorPlan,
    preview: &RefactorPreview,
    proposal: &RefactorProposal,
    proposal_path: &Path,
    format: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    eprintln!(
        "B5.W1 plan preview: id={} files={} edits={} \
         risks={} digest={}",
        plan.id,
        plan.affected_files.len(),
        plan.edits.len(),
        plan.risks.len(),
        plan.digest
    );
    eprintln!(
        "B5.W3 proposal: {} (token {} issued {}; pass the \
         token via --authorization-token)",
        proposal_path.display(),
        proposal.token.value,
        proposal.token.created_at
    );

    let mut text = String::new();
    if format == "json" {
        #[derive(serde::Serialize)]
        struct FileDiffJson<'a> {
            path: String,
            unified_diff: &'a str,
        }
        #[derive(serde::Serialize)]
        struct TokenJson<'a> {
            value: &'a str,
            created_at: &'a chrono::DateTime<chrono::Utc>,
        }
        #[derive(serde::Serialize)]
        struct PlanPreviewJson<'a> {
            schema_version: &'static str,
            plan_id: uuid::Uuid,
            plan_digest: &'a str,
            workspace_state_digest: &'a str,
            workspace_identity: &'a str,
            files: usize,
            edits: usize,
            risks: usize,
            proposal_path: String,
            token: TokenJson<'a>,
            diffs: Vec<FileDiffJson<'a>>,
        }
        let doc = PlanPreviewJson {
            schema_version: "cognicode.refactor.plan-preview/v1",
            plan_id: plan.id,
            plan_digest: &plan.digest,
            workspace_state_digest: &preview.workspace_state_digest,
            workspace_identity: &preview.workspace_identity,
            files: plan.affected_files.len(),
            edits: plan.edits.len(),
            risks: plan.risks.len(),
            proposal_path: proposal_path.to_string_lossy().to_string(),
            token: TokenJson {
                value: &proposal.token.value,
                created_at: &proposal.token.created_at,
            },
            diffs: preview
                .file_diffs
                .iter()
                .map(|d| FileDiffJson {
                    path: d.path.to_string_lossy().to_string(),
                    unified_diff: &d.unified_diff,
                })
                .collect(),
        };
        text.push_str(&serde_json::to_string_pretty(&doc)?);
        text.push('\n');
    } else {
        text.push_str(&format!(
            "B5.W1 plan preview: id={} files={} edits={} \
             risks={} digest={}\n",
            plan.id,
            plan.affected_files.len(),
            plan.edits.len(),
            plan.risks.len(),
            plan.digest
        ));
        text.push_str(&format!(
            "workspace_state_digest={}\n",
            preview.workspace_state_digest
        ));
        for diff in &preview.file_diffs {
            if !diff.unified_diff.is_empty() {
                text.push_str(&diff.unified_diff);
                if !diff.unified_diff.ends_with('\n') {
                    text.push('\n');
                }
            }
        }
        text.push_str(&format!(
            "B5.W3 proposal: {} (token {} issued {}; pass the \
             token via --authorization-token)\n",
            proposal_path.display(),
            proposal.token.value,
            proposal.token.created_at
        ));
    }
    Ok(text)
}
