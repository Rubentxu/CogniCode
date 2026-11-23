//! The CycloneDX **candidate** a proposal is published as.
//!
//! CycloneDX carries a vulnerability analysis where OpenVEX carries a
//! statement, and the two do not say the same thing: this document keeps
//! the same observations and the same honesty — a reach that could not be
//! established is `in_triage`, never `not_affected` — and it carries no
//! signature and no mark of any agent either. The document is identified by
//! the digest of its content.

use serde_json::{Value, json};

use crate::domain::findings::digest::sha256_hex;
use crate::domain::vex::model::{VexProposal, VexStatus};
use crate::domain::vex::openvex::{product_of, timestamp_of};

/// The CycloneDX justification of a search that finished and found no path.
///
/// The vocabulary of CycloneDX names this case; the proposal carries the
/// rule that supports it.
const CODE_NOT_REACHABLE: &str = "code_not_reachable";

/// The CycloneDX analysis state of a status.
fn analysis_state_of(status: VexStatus) -> &'static str {
    match status {
        VexStatus::Affected => "exploitable",
        VexStatus::UnderInvestigation => "in_triage",
        VexStatus::NotAffected => "not_affected",
    }
}

/// The vulnerability entry of one proposal.
pub fn vulnerability_of(proposal: &VexProposal, now_unix: i64) -> Value {
    let mut analysis = json!({
        "state": analysis_state_of(proposal.status),
        "detail": detail_of(proposal),
        "first_issued": timestamp_of(now_unix),
        "last_updated": timestamp_of(now_unix),
    });

    if proposal.status == VexStatus::NotAffected {
        analysis["justification"] = Value::String(CODE_NOT_REACHABLE.to_string());
        if let Some(justification) = &proposal.justification {
            analysis["detail"] = Value::String(format!(
                "{}: {} ({})",
                justification.policy, justification.rule, justification.citation
            ));
        }
    }

    let mut properties: Vec<Value> = proposal
        .evidence
        .iter()
        .map(|citation| {
            json!({
                "name": format!("vex:evidence:{}", citation.kind.as_str()),
                "value": citation.reference,
            })
        })
        .collect();
    for gap in proposal.coverage.gaps.iter() {
        properties.push(json!({
            "name": "vex:gap",
            "value": gap.as_str(),
        }));
    }

    json!({
        "id": proposal.advisory.id,
        "source": { "name": "advisory-feed" },
        "description": summary_of(proposal),
        "analysis": analysis,
        "affects": [{ "ref": product_of(proposal) }],
        "properties": properties,
    })
}

/// The one line that says what the analysis found.
fn summary_of(proposal: &VexProposal) -> String {
    format!(
        "{} {} is {}; the reach of its vulnerable code is {}.",
        proposal.package.name,
        proposal.package.version,
        proposal.status.as_str(),
        proposal.reachability.as_str()
    )
}

/// The detail of the analysis: the reach and the holes.
fn detail_of(proposal: &VexProposal) -> String {
    let reach = proposal.reachability.as_str();
    let gaps: Vec<&str> = proposal
        .coverage
        .gaps
        .iter()
        .map(|gap| gap.as_str())
        .collect();
    if gaps.is_empty() {
        format!("The reach of the vulnerable code is {reach}.")
    } else {
        format!(
            "The reach of the vulnerable code is {reach}; the search left these holes: {}.",
            gaps.join(", ")
        )
    }
}

/// The CycloneDX document of a set of proposals.
pub fn document(proposals: &[VexProposal], now_unix: i64) -> Value {
    let vulnerabilities: Vec<Value> = proposals
        .iter()
        .map(|proposal| vulnerability_of(proposal, now_unix))
        .collect();
    let canonical = serde_json::to_string(&vulnerabilities).unwrap_or_default();
    let digest = sha256_hex(canonical.as_bytes());
    json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "serialNumber": format!("urn:uuid:{digest}"),
        "metadata": {
            "timestamp": timestamp_of(now_unix),
        },
        "vulnerabilities": vulnerabilities,
    })
}

/// The digest of the document, as `sha256:<hex>`.
pub fn digest_of(proposals: &[VexProposal]) -> String {
    let vulnerabilities: Vec<Value> = proposals
        .iter()
        .map(|proposal| vulnerability_of(proposal, 0))
        .collect();
    let canonical = serde_json::to_string(&vulnerabilities).unwrap_or_default();
    format!("sha256:{}", sha256_hex(canonical.as_bytes()))
}
