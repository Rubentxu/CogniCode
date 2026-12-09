//! The goal `dependencies`: the resolved Cargo dependency inventory of a
//! revision.
//!
//! The goal reads the tracked `Cargo.toml` and `Cargo.lock` files of a Git
//! revision, offline, and answers with the packages the lockfile pins
//! (version, source, checksum, Package URL identity), the declarations that
//! asked for them, whether the lockfile agrees with the manifests, and what
//! was not collected. It is a thin shell over
//! [`crate::application::dependency_inventory`], which the terminal and the
//! wire both reach through this one function.
//!
//! The native resolution of one unit is opt-in: with `native` the package
//! manager itself is asked what it resolved — the features it enabled and
//! the kind and the target of every edge of its resolve graph, which a
//! lockfile does not record — under an explicit authorisation and an
//! isolation-capable backend. Without it nothing is launched and the
//! answer is the offline one.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

use crate::application::artifact_sbom::{
    DistributionAnswer, DistributionEvaluation, DistributionQuery, SbomStatus, SbomSupply,
};
use crate::application::dependency_inventory::{
    DependencyInventoryAnswer, InventoryLimits, InventoryQuery, UnitChange, answer as inventory,
};
use crate::application::dependency_inventory_native::CollectedNative;
use crate::domain::dependency_inventory::native::NativeLayer;
use crate::domain::dependency_inventory::{CoverageStatus, LockFreshness};
use crate::domain::scm::SourceRef;
use crate::infrastructure::git::GitScmAdapter;
use crate::interface::goals::GoalEnvironment;
use crate::interface::goals::common::{parse_sha256_digest, read_workspace_file};
use crate::refactor::apply::{ApplyError, AuthorizationToken, validate_authorization_token_at};

fn default_revision() -> String {
    "HEAD".to_string()
}

/// The opt-in native resolution of one unit.
///
/// The resolution is the package manager itself: it publishes the features
/// it enabled and the kinds and the targets of the edges of its resolve
/// graph, which a lockfile does not record. It runs only when the
/// operator authorises it and an isolation-capable backend can serve it.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct NativeAuthorisation {
    /// The unit root, relative to the workspace. An empty value or `.` is
    /// the workspace root.
    #[serde(default)]
    pub unit: String,
    /// The value of the authorisation token.
    pub token: String,
    /// When the token was issued, in RFC 3339 (`2026-11-21T12:00:00Z`). The
    /// token is judged by the same window as every other authorisation of
    /// this repository: a moment of issue that is not recent is not
    /// consent.
    pub issued_at: String,
}

/// Arguments for the `dependencies` goal.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct DependenciesInput {
    /// The Git revision to inventory. Defaults to `HEAD`.
    #[serde(default = "default_revision")]
    pub revision: String,
    /// A Git revision to compare against: adds, per workspace unit, the
    /// packages added, removed and updated in the lockfile.
    #[serde(default)]
    pub base_ref: Option<String>,
    /// A package, as `name` or `name@version`, whose transitive dependents
    /// are listed.
    #[serde(default)]
    pub dependents_of: Option<String>,
    /// Restricts the answer to the workspace units that contain or lie under
    /// this repository-relative path.
    #[serde(default)]
    pub path: Option<String>,
    /// A CycloneDX or SPDX JSON SBOM of a built artifact: a file inside the
    /// workspace, read and never fetched. The resolved inventory of the one
    /// workspace unit in scope is compared with it and the distributed layer
    /// is filled as a claim of the SBOM producer, never as verified build
    /// truth. Several units in scope are not compared: narrow with `path`.
    #[serde(default)]
    pub sbom: Option<String>,
    /// The SHA-256 digest the SBOM bytes are pinned to, as 64 lowercase hex
    /// digits or `sha256:<hex>`. An SBOM whose bytes differ is not used.
    /// Requires `sbom`.
    #[serde(default)]
    pub sbom_expected_digest: Option<String>,
    /// The SHA-256 of the artifact the SBOM is said to describe. The SBOM is
    /// bound to it only when the SBOM itself states that hash for its
    /// subject. Requires `sbom`.
    #[serde(default)]
    pub artifact_digest: Option<String>,
    /// The workspace member the SBOM describes, when its subject does not
    /// name one (for example a binary target named differently from its
    /// package). Requires `sbom`.
    #[serde(default)]
    pub sbom_member: Option<String>,
    /// The opt-in native resolution of one unit: the package manager
    /// itself, under an explicit authorisation and an isolation-capable
    /// backend. Without it nothing is launched and the inventory is read
    /// offline, as always.
    #[serde(default)]
    pub native: Option<NativeAuthorisation>,
}

/// The answer of the goal `dependencies`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalDependencies {
    /// One line that states the result.
    pub summary: String,
    /// Version of this response contract.
    pub schema_version: String,
    /// The goal that answers.
    pub goal: String,
    /// What this answer does not establish.
    pub limits: Vec<String>,
    /// The inventory, the dependents and the comparison.
    #[serde(flatten)]
    pub inventory: DependencyInventoryAnswer,
}

/// What an offline reading of manifests and lockfiles cannot say. Published
/// with every answer so no consumer reads silence as completeness.
const LIMITS: [&str; 9] = [
    "Read offline from the tracked bytes of the ecosystems that have an adapter: Cargo, npm, build scripts and the network are never run.",
    "A lockfile does not record resolved features, nor the dev, build or target kind of an edge between two non-member packages: `reachable_via` is an upper bound, and only the native resolution says the real kind of those edges.",
    "A Package URL is an identity, not a digest and not provenance; integrity comes from the lockfile checksum or the pinned Git commit.",
    "The observed layer (the imports of the Rust sources of the revision) is collected and crossed with the declared layer per workspace member: the reader sees the `use` declarations the grammar writes, so an import a macro generates, a file an `include!` pulls in and a crate brought in with `#[macro_use]` are not seen, a derive or an attribute is not a declaration, so a crate the code only names through a derive looks unobserved, and a `use` behind a `cfg` attribute is seen whether the attribute holds or not. A disagreement between what a manifest asks for and what the source imports does not prove the lockfile is out of date. An import is not a package of the artifact: the source naming a crate says the code uses it, not that the build ships it, and a declared crate is not in the artifact either.",
    "The distributed layer (what a built artifact ships) is collected only from an SBOM the operator supplies: it is a claim by its producer, never verified build truth; the artifact is not inspected, a signature is never verified and nothing the document points at is fetched or executed. Without an SBOM the layer is not collected, and an SBOM that does not list a package does not prove the artifact lacks it.",
    "An SBOM is read as untrusted data under size, depth and count limits and compared by name, version, origin and SHA-256 with the lockfile: a package the lockfile resolves for every target and feature may legitimately be absent from an artifact, and a PURL or hash the SBOM does not state is reported as unresolved, never guessed.",
    "Only the Cargo and npm ecosystems are read, and only CycloneDX JSON 1.2 to 1.7 and SPDX JSON 2.2 and 2.3 SBOMs; other ecosystems need an adapter with validated native resolution.",
    "The integrity an npm lockfile records is a SHA-512, not the SHA-256 a Cargo lockfile records: the two are never compared as equal, and a digest of an npm package is reported as unresolved, never guessed.",
    "The native resolution is opt-in: without `native` nothing is launched. With it the package manager runs with `--locked --offline`, so no build script runs and nothing is downloaded, and only an isolation-capable backend may serve it: without one the layer is not collected and says so. A Git source the machine has not checked out cannot be resolved offline, so the resolution of such a unit fails and the layer says so too. The sandbox sees the workspace and nothing else, so no host configuration and no credential is readable inside it, and the isolation image has to carry the toolchain and the package cache the resolution needs. The native resolution describes the working tree of the unit, not the revision: a working tree that differs from the revision publishes facts about another state.",
];

fn count_packages(answer: &DependencyInventoryAnswer) -> usize {
    answer.units.iter().map(|unit| unit.packages.len()).sum()
}

fn distribution_sentence(distributed: &DistributionAnswer) -> String {
    if distributed.status != SbomStatus::Usable {
        return format!(
            " SBOM not used ({:?}): {}.",
            distributed.status,
            distributed.problem.as_deref().unwrap_or("no reason given")
        );
    }
    let compared: Vec<_> = distributed
        .units
        .iter()
        .filter_map(|unit| unit.report.as_ref())
        .collect();
    match compared.as_slice() {
        [report] => format!(
            " SBOM (a producer claim): {} of {} resolved package(s) listed, {} finding(s).",
            report.counts.listed,
            report.counts.packages,
            report.findings.len()
        ),
        _ => " SBOM read but not compared: it describes one artifact and the scope is not one workspace unit.".to_string(),
    }
}

fn summarise(answer: &DependencyInventoryAnswer) -> String {
    let stale = answer
        .units
        .iter()
        .filter(|unit| unit.freshness == LockFreshness::Stale)
        .count();
    let coverage = if answer.coverage.complete {
        "every tracked dependency file read".to_string()
    } else {
        format!(
            "{} dependency file(s) not read: coverage is partial",
            answer.coverage.skipped.len()
        )
    };
    let units = if answer.ecosystems.len() == 1
        && answer
            .ecosystems
            .first()
            .is_some_and(|ecosystem| ecosystem == "cargo")
    {
        format!("{} Cargo unit(s)", answer.units.len())
    } else {
        format!(
            "{} unit(s) in {} ecosystem(s)",
            answer.units.len(),
            answer.ecosystems.len()
        )
    };
    let sbom = answer
        .distributed
        .as_ref()
        .map(distribution_sentence)
        .unwrap_or_default();
    format!(
        "Revision {}: {units}, {} resolved package(s), {} with a stale lockfile; {coverage}.{sbom}",
        answer.revision.revision,
        count_packages(answer),
        stale
    )
}

/// What the operator asked of an SBOM, or the refusal when the arguments
/// contradict each other.
fn distribution_query(
    root: &Path,
    input: &DependenciesInput,
    limits: &InventoryLimits,
) -> Result<Option<DistributionQuery>, String> {
    let Some(raw) = input.sbom.as_deref() else {
        let orphan = [
            ("sbom_expected_digest", input.sbom_expected_digest.is_some()),
            ("artifact_digest", input.artifact_digest.is_some()),
            ("sbom_member", input.sbom_member.is_some()),
        ]
        .into_iter()
        .find_map(|(name, given)| given.then_some(name));
        return match orphan {
            Some(name) => Err(format!(
                "`{name}` needs `sbom`: there is no SBOM to apply it to"
            )),
            None => Ok(None),
        };
    };
    let expected_digest = input
        .sbom_expected_digest
        .as_deref()
        .map(|digest| parse_sha256_digest("sbom_expected_digest", digest))
        .transpose()?;
    let artifact_digest = input
        .artifact_digest
        .as_deref()
        .map(|digest| parse_sha256_digest("artifact_digest", digest))
        .transpose()?;
    let sbom = match read_workspace_file(root, raw, limits.sbom.max_bytes, "SBOM") {
        Ok(bytes) => SbomSupply::Bytes {
            origin: raw.to_string(),
            bytes,
        },
        Err(reason) => SbomSupply::Unreadable { reason },
    };
    Ok(Some(DistributionQuery {
        sbom,
        expected_digest,
        artifact_digest,
        member: input.sbom_member.clone(),
    }))
}

/// The native resolution the operator asked for.
///
/// The resolution leaves the machine: the package manager itself is asked
/// to resolve the unit, inside a sandbox, under an authorisation. The
/// machinery that does it needs the execution seam, and that seam lives
/// in `cognicode-governed-improvement`, which is not a member of this
/// build — so this surface cannot collect the layer and says so, naming
/// the reason. The layer is published as *not collected* rather than
/// omitted, so the absence of the facts is never read as their absence
/// in the unit.
fn native_collected(input: &DependenciesInput) -> Result<Option<CollectedNative>, String> {
    let Some(authorisation) = &input.native else {
        return Ok(None);
    };
    let issued_at = chrono::DateTime::parse_from_rfc3339(&authorisation.issued_at)
        .map_err(|error| {
            format!("the authorisation of the native resolution is not a valid moment: {error}")
        })?
        .with_timezone(&chrono::Utc);
    let token = AuthorizationToken {
        value: authorisation.token.clone(),
        created_at: issued_at,
    };
    let layer = match validate_authorization_token_at(&token, chrono::Utc::now()) {
        Ok(()) => NativeLayer::not_collected(
            "the native resolution is served by cognicode-governed-improvement, \
             which is not a member of this build",
        ),
        Err(ApplyError::AuthorizationMissing) => NativeLayer::not_collected(
            "the native resolution was not authorised: no authorisation was given",
        ),
        Err(error) => NativeLayer::not_collected(&error.to_string()),
    };
    Ok(Some(CollectedNative {
        unit_root: authorisation.unit.clone(),
        layer,
    }))
}

/// Answers the goal over the repository at `workspace`.
pub fn dependencies(
    workspace: &Path,
    input: &DependenciesInput,
) -> Result<GoalDependencies, String> {
    let root = workspace
        .canonicalize()
        .map_err(|error| format!("cannot resolve repository root: {error}"))?;
    let source =
        SourceRef::new("git", &root.to_string_lossy()).map_err(|error| error.to_string())?;
    let limits = InventoryLimits::default();
    let distribution = distribution_query(&root, input, &limits)?;
    let native = native_collected(input)?;
    let scm = GitScmAdapter::new(root);
    let query = InventoryQuery {
        revision: input.revision.clone(),
        base: input.base_ref.clone(),
        dependents: input.dependents_of.clone(),
        path: input.path.clone(),
        distribution,
    };
    let answer = inventory(
        &scm,
        &source,
        &query,
        &limits,
        native.as_ref(),
        &crate::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .map_err(|error| {
        format!(
            "cannot inventory the dependencies of `{}`: {error}",
            input.revision
        )
    })?;
    if native.is_some() && !answer.units.iter().any(|unit| unit.native.is_some()) {
        // The operator asked for the resolution of a unit the answer does
        // not carry: a silent answer without the layer would read as a
        // resolution that found nothing.
        return Err(format!(
            "`{}` is not a unit of this answer, so it has no native resolution",
            input
                .native
                .as_ref()
                .expect("the operator asked for it")
                .unit
        ));
    }
    Ok(GoalDependencies {
        summary: summarise(&answer),
        schema_version: "cognicode.goal.dependencies/v1".to_string(),
        goal: "dependencies".to_string(),
        limits: LIMITS.iter().map(|limit| limit.to_string()).collect(),
        inventory: answer,
    })
}

/// Runs the goal from a shared CLI/MCP context.
pub fn run(ctx: &GoalEnvironment, arguments: &Value) -> Result<Value, String> {
    let input: DependenciesInput = serde_json::from_value(arguments.clone()).map_err(|error| {
        format!("the arguments of the goal `dependencies` are not valid: {error}")
    })?;
    let answer = dependencies(ctx.workspace, &input)?;
    serde_json::to_value(answer).map_err(|error| {
        format!("the answer of the goal `dependencies` is not serialisable: {error}")
    })
}

fn layer_line(unit: &crate::domain::dependency_inventory::WorkspaceInventory) -> String {
    let uncollected: Vec<String> = unit
        .layers
        .iter()
        .filter(|layer| layer.status != CoverageStatus::Collected)
        .map(|layer| format!("{:?}={:?}", layer.layer, layer.status).to_lowercase())
        .collect();
    uncollected.join(", ")
}

fn render_distribution(text: &mut String, distributed: &DistributionAnswer) {
    match &distributed.document {
        Some(document) => text.push_str(&format!(
            "\nSBOM {} digest {} ({:?}, pinned: {})\n",
            document.origin, document.digest, distributed.status, document.pinned
        )),
        None => text.push_str(&format!("\nSBOM ({:?})\n", distributed.status)),
    }
    if let Some(problem) = &distributed.problem {
        text.push_str(&format!("  problem: {problem}\n"));
    }
    for unit in &distributed.units {
        let Some(report) = &unit.report else {
            if unit.evaluation == DistributionEvaluation::NotEvaluated {
                text.push_str(&format!(
                    "  unit {}: not evaluated ({})\n",
                    unit.root,
                    unit.reason.as_deref().unwrap_or("no reason given")
                ));
            }
            continue;
        };
        let counts = &report.counts;
        text.push_str(&format!(
            "  unit {}: stage {:?}, {} of {} package(s) listed, {} not listed, {} ambiguous; origin {}/{}/{} (agrees/differs/unresolved), digest {}/{}/{}; {} component(s) match no package, {} not comparable\n",
            unit.root,
            report.claim.stage,
            counts.listed,
            counts.packages,
            counts.not_listed,
            counts.ambiguous,
            counts.origin_agrees,
            counts.origin_differs,
            counts.origin_unresolved,
            counts.digest_agrees,
            counts.digest_differs,
            counts.digest_unresolved,
            counts.unmatched_components,
            counts.not_comparable_components
        ));
        if report.claim.diagnostics_total > 0 {
            text.push_str(&format!(
                "  {} structural problem(s) in the document\n",
                report.claim.diagnostics_total
            ));
        }
        for finding in &report.findings {
            text.push_str(&format!(
                "  {:?}: {} ({})\n",
                finding.kind, finding.subject, finding.detail
            ));
        }
    }
}

/// The answer as text for a terminal.
pub fn render(answer: &Value) -> String {
    let goal: GoalDependencies = serde_json::from_value(answer.clone())
        .expect("the answer of the goal `dependencies` is the answer its own type describes");
    let mut text = format!("{}\n", goal.summary);
    for skipped in &goal.inventory.coverage.skipped {
        text.push_str(&format!(
            "  not read: {} ({})\n",
            skipped.path, skipped.reason
        ));
    }
    for row in &goal.inventory.ecosystem_coverage {
        text.push_str(&format!(
            "  ecosystem {}: {:?} ({} tracked file(s), {} unit(s)) {}\n",
            row.ecosystem, row.status, row.tracked_files, row.units, row.note
        ));
    }
    for unit in &goal.inventory.units {
        text.push_str(&format!(
            "\nunit {} ({} unit, {} member(s), {} package(s)), lockfile {:?}\n",
            unit.root,
            unit.ecosystem,
            unit.members.len(),
            unit.packages.len(),
            unit.freshness
        ));
        if let Some(lock) = &unit.lockfile {
            text.push_str(&format!("  lock digest {}\n", lock.digest));
        }
        for found in &unit.discrepancies {
            text.push_str(&format!(
                "  {:?}: {} ({})\n",
                found.kind, found.subject, found.detail
            ));
        }
        for versions in &unit.multiple_versions {
            text.push_str(&format!(
                "  several versions of {}: {}\n",
                versions.name,
                versions.versions.join(", ")
            ));
        }
        for member in &unit.observed {
            text.push_str(&format!(
                "  observed {}: {}\n",
                member.member,
                if member.packages.is_empty() {
                    "no external package".to_string()
                } else {
                    member.packages.join(", ")
                }
            ));
        }
        if let Some(native) = &unit.native {
            text.push_str(&format!(
                "  native resolution: {:?} ({})\n",
                native.status, native.note
            ));
            for package in &native.packages {
                let features = if package.features.is_empty() {
                    "no feature".to_string()
                } else {
                    package
                        .features
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                text.push_str(&format!(
                    "    {} [{}] features: {}\n",
                    package.id,
                    package.source.kind(),
                    features
                ));
            }
        }
        for package in &unit.packages {
            let identity = package.purl.as_deref().unwrap_or("(no PURL)");
            text.push_str(&format!(
                "  {} {} [{:?}] {identity}\n",
                package.id,
                package.source.kind(),
                package.integrity
            ));
        }
        text.push_str(&format!("  not collected: {}\n", layer_line(unit)));
    }
    if let Some(dependents) = &goal.inventory.dependents {
        for unit in dependents {
            match &unit.report {
                None => text.push_str(&format!(
                    "\n{}: the package is not resolved here\n",
                    unit.root
                )),
                Some(report) => {
                    text.push_str(&format!(
                        "\n{}: dependents of {} ({} affected member(s))\n",
                        unit.root,
                        report.targets.join(", "),
                        report.affected_members.len()
                    ));
                    for dependent in &report.dependents {
                        text.push_str(&format!("  {} (depth {})\n", dependent.id, dependent.depth));
                    }
                }
            }
        }
    }
    if let Some(distributed) = &goal.inventory.distributed {
        render_distribution(&mut text, distributed);
    }
    if let Some(comparison) = &goal.inventory.comparison {
        text.push_str(&format!("\ncompared with {}\n", comparison.base.revision));
        for unit in &comparison.units {
            if unit.change == UnitChange::Unchanged {
                continue;
            }
            text.push_str(&format!(
                "  unit {}: {:?}, +{} -{} ~{}\n",
                unit.root,
                unit.change,
                unit.delta.added.len(),
                unit.delta.removed.len(),
                unit.delta.updated.len()
            ));
        }
    }
    text
}

#[cfg(test)]
mod tests;
