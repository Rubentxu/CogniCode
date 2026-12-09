//! The goal `vex`: a candidate proposal about the reach of a vulnerable
//! package.
//!
//! The goal takes three things that already exist —the resolved packages of
//! a revision, the advisories of a pinned feed and the call graph of the
//! tree— and publishes, for every package an advisory covers, **how far the
//! reach of its vulnerable code could be established**.
//!
//! It publishes three states, and only three:
//!
//! - `reachable`: a path from the runtime code to the vulnerable code was
//!   found, and the path is published hop by hop;
//! - `no_path_with_coverage`: no path was found, and the search that looked
//!   for one was complete and bounded — the coverage says what it covered;
//! - `unknown`: the search could not be completed, and the gaps say why.
//!
//! **The absence of a path is never a clean bill.** A `not_affected`
//! statement needs a normative justification, sufficient evidence, an
//! explicit authorisation and a fixed artefact digest; without the four the
//! proposal is `under_investigation`, and the documents it publishes carry
//! no signature and no mark of any agent: they are identified by the digest
//! of their own content.
//!
//! It is a thin shell over [`crate::application::vex`], which the terminal
//! and the wire both reach through this one function.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

use crate::application::advisory_correlation::FeedSupply;
use crate::application::dependency_inventory::InventoryLimits;
use crate::application::vex::{
    GraphCoverage, PendingCall, VexAnswer, VexAuthorization, VexQuery, answer as propose,
};
use crate::domain::advisory_matching::FeedLimits;
use crate::domain::scm::SourceRef;
use crate::domain::vex::model::{ArtifactFingerprint, NormativeJustification};
use crate::infrastructure::git::GitScmAdapter;
use crate::infrastructure::graph::project_call_graph;
use crate::interface::goals::GoalEnvironment;
use crate::interface::goals::common::{parse_sha256_digest, read_workspace_file};
use crate::interface::project_graph::service_with_graph;

fn default_revision() -> String {
    "HEAD".to_string()
}

/// Arguments for the `vex` goal.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct VexInput {
    /// The Git revision whose packages are proposed about. Defaults to
    /// `HEAD`.
    #[serde(default = "default_revision")]
    pub revision: String,
    /// The OSV feed: a JSON file inside the workspace holding an array of
    /// OSV records or an object with a `vulns` array. It is read, never
    /// fetched. Without it the answer proposes nothing.
    #[serde(default)]
    pub feed: Option<String>,
    /// The SHA-256 digest the feed is pinned to, as 64 lowercase hex digits
    /// or `sha256:<hex>`. A feed whose bytes differ is not used.
    #[serde(default)]
    pub expected_digest: Option<String>,
    /// The most days the newest advisory of the feed may be older than now
    /// before the feed counts as stale. Without it freshness is not checked.
    #[serde(default)]
    pub max_age_days: Option<u32>,
    /// Restricts the answer to the workspace units that contain or lie under
    /// this repository-relative path.
    #[serde(default)]
    pub path: Option<String>,
    /// The policy that supports a `not_affected` statement. It names a rule,
    /// not an opinion: without the rule and its citation there is no
    /// justification.
    #[serde(default)]
    pub justification_policy: Option<String>,
    /// The rule of that policy, in its own words.
    #[serde(default)]
    pub justification_rule: Option<String>,
    /// Where the rule is written down.
    #[serde(default)]
    pub justification_citation: Option<String>,
    /// The digest of the artefact a statement is about, as 64 lowercase hex
    /// digits or `sha256:<hex>`.
    #[serde(default)]
    pub artifact_digest: Option<String>,
    /// The authorisation token of the operator. It travels by its own
    /// channel: this goal records that it was given, and never issues one.
    #[serde(default)]
    pub authorization_token: Option<String>,
    /// Who granted the authorisation.
    #[serde(default)]
    pub authorized_by: Option<String>,
    /// When the authorisation was granted, in seconds since the Unix epoch.
    /// Without it the authorisation is read as granted now.
    #[serde(default)]
    pub authorization_issued_at: Option<i64>,
}

/// The answer of the goal `vex`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalVex {
    /// One line that states the result.
    pub summary: String,
    /// Version of this response contract.
    pub schema_version: String,
    /// The goal that answers.
    pub goal: String,
    /// What this answer does not establish.
    pub limits: Vec<String>,
    /// The proposals, one per package and advisory.
    #[serde(flatten)]
    pub vex: VexAnswer,
    /// The OpenVEX candidate the proposals are published as.
    pub openvex: Value,
    /// The CycloneDX candidate the proposals are published as.
    pub cyclonedx: Value,
}

/// What a proposal cannot say, published with every answer so no consumer
/// reads a negative as a clean bill.
const LIMITS: [&str; 6] = [
    "A proposal is a candidate: the absence of a path is never a clean bill. Only a normative justification, sufficient evidence, an explicit authorisation and a fixed artefact digest can support `not_affected`; without the four the proposal is `under_investigation`.",
    "The reach is decided over the static call graph of the analysed tree, bounded to twelve hops: a reflection, a foreign function or a macro expansion is not followed, and the holes the search left are published with every proposal.",
    "A negative claim is a claim inside the scope the coverage names, not about the world: a package whose code was never observed is `unknown`, and an unknown is never read as a safe one.",
    "The documents carry no signature and no mark of any agent: they are identified by the digest of their own content.",
    "The feed is an operator-supplied input read from a file and never fetched; its content is untrusted, parsed under size and record limits, and nothing in it is executed.",
    "This goal observes: it decides nothing about a release, and it does not verify the signature or the provenance of any artifact.",
];

/// Reads the feed file under the byte limit. Any failure becomes the reason
/// the feed is unusable, so the answer says `not_evaluated`.
fn read_feed(workspace: &Path, raw: &str, limits: &FeedLimits) -> FeedSupply {
    match read_workspace_file(workspace, raw, limits.max_bytes, "feed") {
        Ok(bytes) => FeedSupply::Bytes {
            origin: raw.to_string(),
            bytes,
        },
        Err(reason) => FeedSupply::Unreadable { reason },
    }
}

/// The justification of a `not_affected` statement, when the caller gave
/// the three things a justification is made of.
fn justification_of(input: &VexInput) -> Option<NormativeJustification> {
    let policy = input.justification_policy.as_ref()?;
    let rule = input.justification_rule.as_ref()?;
    let citation = input.justification_citation.as_ref()?;
    Some(NormativeJustification {
        policy: policy.clone(),
        rule: rule.clone(),
        citation: citation.clone(),
    })
}

/// The digest of the artefact a statement is about.
fn artifact_of(input: &VexInput) -> Option<ArtifactFingerprint> {
    let raw = input.artifact_digest.as_ref()?;
    let value = raw.trim().strip_prefix("sha256:").unwrap_or(raw.trim());
    Some(ArtifactFingerprint {
        algorithm: "sha256".to_string(),
        value: value.to_lowercase(),
    })
}

/// The authorisation of the operator, when one was given.
fn authorization_of(input: &VexInput, now_unix: i64) -> Option<VexAuthorization> {
    let token = input.authorization_token.as_ref()?;
    let issued_at = input.authorization_issued_at.unwrap_or(now_unix);
    let created_at = chrono::DateTime::from_timestamp(issued_at, 0)?;
    Some(VexAuthorization {
        token: crate::refactor::apply::AuthorizationToken {
            value: token.clone(),
            created_at,
        },
        granted_by: input
            .authorized_by
            .clone()
            .unwrap_or_else(|| "operator".to_string()),
        scope: "vex".to_string(),
    })
}

/// The holes of the graph the search ran over, as the search sees them.
fn coverage_of(facts: &crate::application::services::analyze::CoverageFacts) -> GraphCoverage {
    GraphCoverage {
        skipped_files: facts.skipped.iter().map(|file| file.path.clone()).collect(),
        pending_calls: facts
            .pending
            .iter()
            .map(|reference| PendingCall {
                origin_file: reference.origin_file.clone(),
                origin_line: reference.origin_line.unwrap_or_default(),
                target: reference.target.clone(),
            })
            .collect(),
        rejected_relations: facts
            .rejected
            .iter()
            .map(|relation| relation.reason.clone())
            .collect(),
    }
}

fn summarise(answer: &VexAnswer) -> String {
    let counts = &answer.counts;
    format!(
        "Revision {}: {} proposal(s): {} reachable, {} without a path over a complete search, {} unknown, {} not affected.",
        answer.revision,
        counts.total,
        counts.affected,
        counts.no_path_with_coverage,
        counts.unknown,
        counts.not_affected
    )
}

/// Answers the goal over the repository at `workspace`, at the instant
/// `now_unix`.
pub fn vex_at(
    workspace: &Path,
    cache_root: Option<&Path>,
    input: &VexInput,
    now_unix: i64,
) -> Result<GoalVex, String> {
    let feed_limits = FeedLimits::default();
    let expected_digest = input
        .expected_digest
        .as_deref()
        .map(|raw| parse_sha256_digest("expected_digest", raw))
        .transpose()?;
    let root = workspace
        .canonicalize()
        .map_err(|error| format!("cannot resolve repository root: {error}"))?;
    let source =
        SourceRef::new("git", &root.to_string_lossy()).map_err(|error| error.to_string())?;
    let feed = match input.feed.as_deref() {
        None => FeedSupply::Absent,
        Some(raw) => read_feed(&root, raw, &feed_limits),
    };
    let scm = GitScmAdapter::new(root.clone());

    // The graph of the tree: the search runs over it, and its holes are
    // the holes of the search.
    let (_, built) = service_with_graph(workspace, cache_root)?;
    let projection = project_call_graph(&built.graph);
    let coverage = coverage_of(&built.coverage.facts());

    let query = VexQuery {
        revision: input.revision.clone(),
        path: input.path.clone(),
        feed,
        expected_digest,
        max_age_days: input.max_age_days,
        now_unix,
        authorization: authorization_of(input, now_unix),
        justification: justification_of(input),
        artifact: artifact_of(input),
    };
    let answer = propose(
        &scm,
        &source,
        &query,
        &InventoryLimits::default(),
        &feed_limits,
        projection.as_ref(),
        &coverage,
        &crate::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .map_err(|error| format!("cannot propose the reach of `{}`: {error}", input.revision))?;

    Ok(GoalVex {
        summary: summarise(&answer),
        schema_version: "cognicode.goal.vex/v1".to_string(),
        goal: "vex".to_string(),
        limits: LIMITS.iter().map(|limit| limit.to_string()).collect(),
        openvex: crate::domain::vex::openvex::document(&answer.proposals, now_unix),
        cyclonedx: crate::domain::vex::cyclonedx::document(&answer.proposals, now_unix),
        vex: answer,
    })
}

/// Answers the goal with the wall clock.
pub fn vex(
    workspace: &Path,
    cache_root: Option<&Path>,
    input: &VexInput,
) -> Result<GoalVex, String> {
    vex_at(workspace, cache_root, input, chrono::Utc::now().timestamp())
}

/// Runs the goal from a shared CLI/MCP context.
pub fn run(ctx: &GoalEnvironment, arguments: &Value) -> Result<Value, String> {
    let input: VexInput = serde_json::from_value(arguments.clone())
        .map_err(|error| format!("the arguments of the goal `vex` are not valid: {error}"))?;
    let answer = vex(ctx.workspace, ctx.cache_root, &input)?;
    serde_json::to_value(answer)
        .map_err(|error| format!("the answer of the goal `vex` is not serialisable: {error}"))
}

/// The answer as text for a terminal.
pub fn render(answer: &Value) -> String {
    let goal: GoalVex = serde_json::from_value(answer.clone())
        .expect("the answer of the goal `vex` is the answer its own type describes");
    let mut text = format!("{}\n", goal.summary);
    for proposal in &goal.vex.proposals {
        text.push_str(&format!(
            "\n{} {} — {} ({})\n",
            proposal.package.name,
            proposal.package.version,
            proposal.status.as_str(),
            proposal.reachability.as_str()
        ));
        text.push_str(&format!("  advisory: {}\n", proposal.advisory.id));
        if let Some(path) = &proposal.path {
            for hop in &path.hops {
                text.push_str(&format!(
                    "  hop: {}:{} {} -> {} ({})\n",
                    hop.from.file, hop.from.line, hop.from.name, hop.to.name, hop.dependency_type
                ));
            }
        }
        if !proposal.coverage.gaps.is_empty() {
            let gaps: Vec<&str> = proposal
                .coverage
                .gaps
                .iter()
                .map(|gap| gap.as_str())
                .collect();
            text.push_str(&format!("  holes: {}\n", gaps.join(", ")));
        }
    }
    text
}

#[cfg(test)]
mod tests;
