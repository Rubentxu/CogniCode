//! Findings handlers — the published answer to «¿por qué se reporta este
//! hallazgo?».
//!
//! One tool answers it: `explain_finding`. The answer is not a
//! re-description of a finding. It carries the finding's kind, severity,
//! status, message, causal chain and the detector that produced it, and it
//! says whether the grounding behind it could be **verified**. A finding
//! whose grounding could not be verified is published with that stated, and
//! never as if it had one.
//!
//! The findings are not invented here. They come from the grounded finding
//! flow, which is the product's only path from a source file to a
//! [`Finding`]: the same admission, the
//! same detector execution, the same assembler and the same verifier. The
//! handler runs that flow over the requested file and projects what it says.
//!
//! # Why the tool is published only in the builds that carry the kernel
//!
//! The flow grounds its findings in the canonical evidence kernel, and that
//! kernel is an opt-in part of the build. A build without it cannot produce
//! a finding at all, so publishing the tool there would advertise a
//! capability that cannot answer. The catalogue declares the gate, the
//! dispatch arm carries the same one, and the output contract is derived
//! only when the tool is actually shipped.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{HandlerContext, HandlerError, HandlerResult};

use crate::application::findings::grounded_finding_flow::run_grounded_finding_flow;
use crate::domain::evidence_kernel::bootstrap::bootstrap_registry;
use crate::domain::findings::digest::{sha256_hex, sha256_short};
use crate::domain::findings::finding::{EvidenceClass, Finding, FindingGate, RiskLevel};
use crate::domain::findings::reference::FindingReference;
use crate::domain::kernel_ids::SnapshotId;
use crate::domain::value_objects::WorkspaceId;
use crate::infrastructure::evidence_kernel::{
    InMemoryEvidenceStore, InMemoryFactStore, InMemorySchemaRegistry,
};

// ============================================================================
// The published shape
// ============================================================================

/// Input for `explain_finding`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExplainFindingInput {
    /// The source file whose findings are explained.
    ///
    /// Relative to the workspace root, or absolute inside it. The path is
    /// validated before it is read: a path that leaves the workspace is
    /// refused, and a path that cannot be read is an error, not an empty
    /// answer.
    pub path: String,

    /// Only explain this finding.
    ///
    /// Absent means "every finding the pipeline reports for the file". The
    /// ids the answer publishes are the ones to ask about.
    #[serde(default)]
    pub finding_id: Option<String>,
}

/// What the answer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExplainOutcome {
    /// The pipeline reported the finding(s) and the answer explains them.
    Explained,
    /// The pipeline ran over the file and reported nothing.
    NoFindings,
    /// The pipeline ran and reported findings, but not the one that was
    /// asked for.
    NotReported,
    /// The id that was asked for refers to an earlier revision, another path
    /// or subject of this project, or is a legacy id that carries no content
    /// revision. It no longer designates any object at the current content.
    ///
    /// Recoverable: ask again for the file's findings and use the id returned
    /// now.
    Stale,
}

/// Output of `explain_finding`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ExplainFindingOutput {
    /// What the answer is.
    pub outcome: ExplainOutcome,
    /// The file the answer is about, as it was asked for.
    pub path: String,
    /// The findings, each with its reason.
    ///
    /// Empty when `outcome` is `NoFindings` or `NotReported` — and in those
    /// cases the outcome says which of the two it is, so an empty list is
    /// never the whole answer.
    pub findings: Vec<FindingExplanation>,
    /// One line saying what the answer says.
    pub summary: String,
    /// Why the requested finding was not explained, when it was not.
    ///
    /// `None` when the answer explained the finding(s) or the file had no
    /// findings. When present, the reason says how to recover: ask again for
    /// the file's findings and use the id returned now.
    pub reason: Option<String>,
    /// What the answer verified and what it does not claim.
    pub verification: ExplanationVerification,
    /// What the run looked at, and what it could establish.
    pub coverage: FindingCoverage,
}

/// What the explanation verified, and what it does not imply.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ExplanationVerification {
    /// Whether the finding identity was recomputed from the project, path,
    /// content revision, detector and subject and matched.
    pub identity_verified: bool,
    /// Whether the grounding of every explained finding was verified.
    pub grounding_verified: bool,
    /// Whether this answer is or implies a Guard admission decision.
    ///
    /// Always `false`: explaining a finding never admits it to Guard.
    pub guard_admission: bool,
    /// One line stating what was verified and what the answer does not grant.
    pub statement: String,
}

/// The reference that identifies the finding this explanation is about.
///
/// The finding's `id` is derived from this reference; the ordinal of the
/// match is only a disambiguator, never the whole public identity.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FindingReferenceExplanation {
    /// The project (workspace root) the finding belongs to.
    pub project: String,
    /// The source path, relative to the project.
    pub path: String,
    /// The content revision that was analysed (`sha256:<hex>`).
    pub revision: String,
    /// The detector that produced the finding.
    pub detector: String,
    /// The subject the match concerns.
    pub subject: String,
}

/// What the run looked at.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FindingCoverage {
    /// Source constructs the detector observed.
    pub constructs_observed: usize,
    /// Constructs whose canonical fact was resolved.
    pub constructs_grounded: usize,
    /// Constructs with no canonical fact, or with an ambiguous one.
    pub constructs_ungrounded: usize,
}

/// One finding, with the reason it is reported.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FindingExplanation {
    /// The finding's public id, derived from its reference: project, path,
    /// content revision, detector, subject and match ordinal. The same bytes
    /// in the same project always produce the same id; another object never
    /// inherits it.
    pub id: String,
    /// The reference the id was derived from.
    pub reference: FindingReferenceExplanation,
    /// What was found.
    pub kind: String,
    /// Display severity.
    pub severity: String,
    /// Evaluated risk.
    pub risk: String,
    /// Lifecycle status.
    pub status: String,
    /// The human-readable message the detector produced.
    pub message: String,
    /// The strength of the supporting evidence.
    pub evidence_class: String,
    /// The causal chain, in order.
    pub causal_chain: Vec<CausalStepExplanation>,
    /// The detector as it was executed.
    pub detector: DetectorExplanation,
    /// The grounding behind the finding.
    pub grounding: GroundingExplanation,
    /// Whether the finding may block the gate.
    pub gateable: bool,
}

/// One step of a finding's causal chain.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CausalStepExplanation {
    /// The role the step plays in the explanation.
    pub kind: String,
    /// The human-readable detail of the step.
    pub detail: String,
    /// The canonical fact the step rests on, when it rests on one.
    pub fact: Option<u64>,
    /// The evidence handle the step rests on, when it rests on one.
    pub evidence: Option<u64>,
    /// The entity the step concerns, when it names one.
    pub subject: Option<u64>,
}

/// The detector as it was executed.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DetectorExplanation {
    /// The detector's id.
    pub id: String,
    /// The detector's version at production time.
    pub version: String,
    /// The authority the detector held when it produced the finding.
    pub authority: String,
    /// The digest of the detector's logic.
    pub logic_digest: String,
    /// The digest of the detector's finding policy.
    pub policy_digest: String,
    /// The digest of logic and policy together.
    pub semantic_digest: String,
    /// The digest of the whole definition.
    pub instance_digest: String,
}

/// The grounding behind a finding.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroundingExplanation {
    /// Whether the grounding could be verified: the evidence resolves and
    /// the causal chain agrees with it.
    ///
    /// `false` with an empty evidence list means the finding claims nothing;
    /// `false` with a reason means it claims something that could not be
    /// resolved. The two are not the same, and the reason says which.
    pub verified: bool,
    /// Why the grounding could not be verified, when it could not.
    pub reason: Option<String>,
    /// The evidence handles the finding claims.
    pub evidence: Vec<u64>,
    /// The canonical facts the causal chain rests on.
    pub facts: Vec<u64>,
}

// ============================================================================
// The handler
// ============================================================================

/// Handler for `explain_finding` — why a finding is reported.
///
/// The tool answers for one source file at a time, because that is the unit
/// the findings pipeline runs over. It returns every finding the pipeline
/// reports for that file, each with the message, the causal chain and the
/// detector that produced it, plus whether the grounding behind it could be
/// verified.
#[cognicode_macros::aix_tool(
    name = "explain_finding",
    description = "Explain why a finding is reported. Takes the path of a source file; the findings pipeline runs over that file and the answer names each finding's kind, severity, status, message, causal chain and detector, and states whether the grounding behind it could be verified. Each finding's id is bound to its project, path, content revision, detector and subject, so an id from another revision, path or worktree is never accepted as the current object; a stale or legacy id is refused with a recoverable reason. The answer states what it verified and does not imply a Guard admission. A file with no findings says so instead of returning an empty list.",
    input_schema = ExplainFindingInput
)]
pub async fn handle_explain_finding(
    ctx: &HandlerContext,
    input: ExplainFindingInput,
) -> HandlerResult<ExplainFindingOutput> {
    let path = super::authorise_file_path(ctx, &input.path)?;
    let source = std::fs::read_to_string(&path)
        .map_err(|e| HandlerError::NotFound(format!("{} could not be read: {e}", input.path)))?;

    // The content hash is the file's own, so the provenance of the facts
    // the run commits points at the bytes that were analysed.
    let hash = format!("sha256:{}", sha256_hex(source.as_bytes()));

    // The reference binds every finding to the project it was analysed in,
    // the workspace-relative path and the content revision. The same bytes in
    // another worktree, at another path or under another revision are another
    // object and never share an identity.
    let project_root = std::fs::canonicalize(ctx.working_dir())
        .unwrap_or_else(|_| ctx.working_dir().to_path_buf());
    let project = project_root.to_string_lossy().into_owned();
    let relative_path = relative_source_path(&project_root, &path, &input.path);

    let facts = fresh_fact_store()?;
    let evidence = Arc::new(InMemoryEvidenceStore::new());
    let workspace = WorkspaceId::default();
    let snapshot = SnapshotId::new(1);

    let report = run_grounded_finding_flow(
        facts,
        evidence,
        &crate::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
        &workspace,
        snapshot,
        &path,
        &source,
        &hash,
        findings_gate(),
    )
    .await
    .map_err(|e| HandlerError::Internal(format!("the findings pipeline failed: {e}")))?;

    let explanations: Vec<FindingExplanation> = report
        .findings
        .iter()
        .enumerate()
        .map(|(index, finding)| {
            let reference = FindingReference::new(
                project.clone(),
                relative_path.clone(),
                hash.clone(),
                finding.detector.id.as_str(),
                reference_subject(finding),
                index,
            );
            explain(
                finding,
                report.grounding.get(index),
                report.gateable.get(index),
                &reference,
            )
        })
        .collect();

    let coverage = FindingCoverage {
        constructs_observed: report.construct_count,
        constructs_grounded: report.grounded_count,
        constructs_ungrounded: report.ungrounded_count,
    };

    let (outcome, findings, summary, reason) = match input.finding_id.as_deref() {
        Some(wanted) => {
            if let Some(selected) = explanations.iter().find(|f| f.id == wanted) {
                (
                    ExplainOutcome::Explained,
                    vec![selected.clone()],
                    format!(
                        "the pipeline reported {} finding(s) for {}; `{}` is explained below",
                        explanations.len(),
                        input.path,
                        wanted
                    ),
                    None,
                )
            } else if let Some(parsed) = FindingReference::parse_id(wanted) {
                if parsed.project_key == FindingReference::project_key(&project) {
                    let reason = format!(
                        "the finding id `{wanted}` does not match any finding at the current path `{relative_path}` and content revision `{hash}`: it refers to an earlier revision, path or subject; re-read the findings for {} and use the id returned now",
                        input.path
                    );
                    (
                        ExplainOutcome::Stale,
                        Vec::new(),
                        format!(
                            "the pipeline reported {} finding(s) for {}, and `{}` is stale for the current content",
                            explanations.len(),
                            input.path,
                            wanted
                        ),
                        Some(reason),
                    )
                } else {
                    let reason = format!(
                        "the finding id `{wanted}` belongs to another project or worktree; re-read the findings for {} in this workspace and use the id returned now",
                        input.path
                    );
                    (
                        ExplainOutcome::NotReported,
                        Vec::new(),
                        format!(
                            "the pipeline reported {} finding(s) for {} in this project, and none of them is `{}`",
                            explanations.len(),
                            input.path,
                            wanted
                        ),
                        Some(reason),
                    )
                }
            } else if FindingReference::is_legacy_id(wanted) {
                let reason = format!(
                    "the legacy finding id `{wanted}` carries no content revision and cannot be revalidated against the current bytes; re-read the findings for {} and use the id returned now",
                    input.path
                );
                (
                    ExplainOutcome::Stale,
                    Vec::new(),
                    format!(
                        "the legacy finding id `{}` is stale; re-read the findings for {}",
                        wanted, input.path
                    ),
                    Some(reason),
                )
            } else {
                let reason = format!(
                    "no finding with id `{wanted}` was reported for {}; re-read the findings and use one of the ids returned now",
                    input.path
                );
                (
                    ExplainOutcome::NotReported,
                    Vec::new(),
                    format!(
                        "the pipeline reported {} finding(s) for {}, and none of them is `{}`",
                        explanations.len(),
                        input.path,
                        wanted
                    ),
                    Some(reason),
                )
            }
        }
        None if explanations.is_empty() => (
            ExplainOutcome::NoFindings,
            Vec::new(),
            format!(
                "the findings pipeline ran over {} and reported no findings: the detector matched nothing in that file",
                input.path
            ),
            None,
        ),
        None => {
            let count = explanations.len();
            (
                ExplainOutcome::Explained,
                explanations,
                format!(
                    "the pipeline reported {} finding(s) for {}; each one is explained below",
                    count, input.path
                ),
                None,
            )
        }
    };

    let explained_any = outcome == ExplainOutcome::Explained && !findings.is_empty();
    let grounding_verified = explained_any && findings.iter().all(|f| f.grounding.verified);
    let statement = if explained_any {
        format!(
            "verified: the finding identity matched the current project, path, content revision, detector and subject, and grounding verified: {grounding_verified}; this explanation is not a Guard admission decision"
        )
    } else if outcome == ExplainOutcome::NoFindings {
        "verified: the findings pipeline ran over the current content revision and reported no findings; this explanation is not a Guard admission decision".to_string()
    } else {
        "not verified: no finding with the requested identity was explained for the current content; this explanation is not a Guard admission decision".to_string()
    };
    let verification = ExplanationVerification {
        identity_verified: explained_any,
        grounding_verified,
        guard_admission: false,
        statement,
    };

    Ok(ExplainFindingOutput {
        outcome,
        path: input.path,
        findings,
        summary,
        reason,
        verification,
        coverage,
    })
}

/// The source path relative to the project root, with forward slashes.
fn relative_source_path(project_root: &Path, path: &Path, requested: &str) -> String {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let relative: PathBuf = canonical
        .strip_prefix(project_root)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| PathBuf::from(requested));
    relative.to_string_lossy().replace('\\', "/")
}

/// A stable discriminator of the subject a finding matched inside one
/// revision: the kernel entity when grounded, otherwise the digest of the
/// causal anchor.
fn reference_subject(finding: &Finding) -> String {
    if let Some(entity) = finding.causal_chain.iter().find_map(|step| step.subject) {
        return format!("entity:{}", entity.get());
    }
    let anchor = finding
        .causal_chain
        .first()
        .map(|step| step.detail.as_str())
        .unwrap_or(finding.message.as_str());
    format!("anchor:{}", sha256_short(anchor.as_bytes()))
}

/// The gate the findings are judged against.
///
/// The gate decides whether a finding may *block*. It does not decide
/// whether the finding is reported, and it is not part of the reason: the
/// reason is the message and the causal chain, and the gate verdict travels
/// beside them.
fn findings_gate() -> FindingGate {
    FindingGate::new(EvidenceClass::C, RiskLevel::Low)
}

/// A fact store with the canonical vocabulary registered.
///
/// The registry is the schema the kernel validates facts against, and the
/// canonical `core:*` relations are part of it. Registering them is what
/// lets the run commit facts at all.
fn fresh_fact_store() -> Result<Arc<InMemoryFactStore>, HandlerError> {
    let registry = InMemorySchemaRegistry::new();
    bootstrap_registry(&registry).map_err(|e| {
        HandlerError::Internal(format!(
            "the canonical fact vocabulary did not register: {e:?}"
        ))
    })?;
    Ok(Arc::new(InMemoryFactStore::new(Arc::new(registry))))
}

/// Project one finding, with its grounding, into the published shape.
fn explain(
    finding: &Finding,
    grounding: Option<&crate::application::findings::grounded_finding_flow::FindingGrounding>,
    gateable: Option<&bool>,
    reference: &FindingReference,
) -> FindingExplanation {
    let grounding = grounding.cloned().unwrap_or_else(|| {
        crate::application::findings::grounded_finding_flow::FindingGrounding {
            verified: false,
            reason: Some(
                "the pipeline reported this finding without a grounding verdict".to_string(),
            ),
            evidence: Vec::new(),
            facts: Vec::new(),
        }
    });

    FindingExplanation {
        id: reference.id(),
        reference: FindingReferenceExplanation {
            project: reference.project.clone(),
            path: reference.path.clone(),
            revision: reference.revision.clone(),
            detector: reference.detector.clone(),
            subject: reference.subject.clone(),
        },
        kind: finding.kind.as_str().to_string(),
        severity: finding.severity.to_string(),
        risk: finding.risk.to_string(),
        status: finding.status.to_string(),
        message: finding.message.clone(),
        evidence_class: finding.evidence_class.name().to_string(),
        causal_chain: finding
            .causal_chain
            .iter()
            .map(|step| CausalStepExplanation {
                kind: step.kind.name().to_string(),
                detail: step.detail.clone(),
                fact: step.fact.map(|f| f.get()),
                evidence: step.evidence.map(|e| e.get()),
                subject: step.subject.map(|s| s.get()),
            })
            .collect(),
        detector: DetectorExplanation {
            id: finding.detector.id.as_str().to_string(),
            version: finding.detector.version.clone(),
            authority: format!("{:?}", finding.detector.authority_at_execution).to_lowercase(),
            logic_digest: finding.detector.digests.logic.as_str().to_string(),
            policy_digest: finding.detector.digests.policy.as_str().to_string(),
            semantic_digest: finding.detector.digests.semantic.as_str().to_string(),
            instance_digest: finding.detector.digests.instance.as_str().to_string(),
        },
        grounding: GroundingExplanation {
            verified: grounding.verified,
            reason: grounding.reason,
            evidence: grounding.evidence.iter().map(|e| e.get()).collect(),
            facts: grounding.facts.iter().map(|f| f.get()).collect(),
        },
        gateable: gateable.copied().unwrap_or(false),
    }
}
