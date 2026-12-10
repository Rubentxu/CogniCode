//! The OpenVEX **candidate** a proposal is published as.
//!
//! The document is a candidate: it says what was observed, it carries the
//! observations it rests on, and it says nothing the proposal does not say.
//! It carries **no signature and no mark of any agent**: it is identified
//! by the digest of its own content, and by nothing else. A reader can
//! check that the document it holds is the document that was produced by
//! hashing it, and there is nobody behind it to appeal to.
//!
//! The `not_affected` status is the only one that needs a justification,
//! and it is only written when the proposal carries the four things it
//! needs. Every other statement is `affected` or `under_investigation`.

use serde_json::{Value, json};

use crate::domain::findings::digest::sha256_hex;
use crate::domain::vex::model::{VexProposal, VexStatus};

/// The context of the documents this module writes.
const CONTEXT: &str = "https://openvex.dev/ns/v0.2.0";

/// The OpenVEX justification of a search that finished and found no path.
///
/// The vocabulary of OpenVEX names this case; the proposal carries the
/// rule that supports it, and this is the field the vocabulary expects.
const NOT_IN_EXECUTE_PATH: &str = "vulnerable_code_not_in_execute_path";

/// The product identity a statement is about.
///
/// The Package URL of the package when it has one — it is the identity the
/// ecosystem published — and the Cargo identity when it does not.
pub fn product_of(proposal: &VexProposal) -> String {
    proposal.package.purl.clone().unwrap_or_else(|| {
        format!(
            "pkg:cargo/{}@{}",
            proposal.package.name, proposal.package.version
        )
    })
}

/// The RFC 3339 form of a moment, in seconds since the Unix epoch.
pub fn timestamp_of(now_unix: i64) -> String {
    chrono::DateTime::from_timestamp(now_unix, 0)
        .map(|moment| moment.to_rfc3339())
        .unwrap_or_else(|| "1970-01-01T00:00:00+00:00".to_string())
}

/// The statement about one proposal.
pub fn statement_of(proposal: &VexProposal, now_unix: i64) -> Value {
    let product = product_of(proposal);
    let mut statement = json!({
        "vulnerability": {
            "name": proposal.advisory.id,
            "aliases": proposal.advisory.aliases,
        },
        "products": [{
            "@id": product,
            "identifiers": { "purl": product },
        }],
        "status": proposal.status.as_str(),
        "timestamp": timestamp_of(now_unix),
        "impact_statement": impact_of(proposal),
        "action_statement": action_of(proposal),
        "external_references": references_of(proposal),
    });

    if proposal.status == VexStatus::NotAffected {
        statement["justification"] = Value::String(NOT_IN_EXECUTE_PATH.to_string());
        if let Some(justification) = &proposal.justification {
            statement["justification_statement"] = Value::String(format!(
                "{}: {} ({})",
                justification.policy, justification.rule, justification.citation
            ));
        }
    }

    statement
}

/// What the statement says the observation means.
fn impact_of(proposal: &VexProposal) -> String {
    match proposal.reachability {
        crate::domain::vex::model::Reachability::Reachable => format!(
            "The vulnerable code of {} {} is reachable from the runtime code of the analysed tree.",
            proposal.package.name, proposal.package.version
        ),
        crate::domain::vex::model::Reachability::NoPathWithCoverage => format!(
            "No path from the runtime code of the analysed tree reaches the code of {} {}, and the search that looked for one was complete and bounded.",
            proposal.package.name, proposal.package.version
        ),
        crate::domain::vex::model::Reachability::Unknown => format!(
            "The reach of the vulnerable code of {} {} could not be established: {}.",
            proposal.package.name,
            proposal.package.version,
            proposal
                .coverage
                .gaps
                .iter()
                .map(|gap| gap.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ),
    }
}

/// What the statement proposes to do.
fn action_of(proposal: &VexProposal) -> String {
    match proposal.status {
        VexStatus::Affected => {
            "Review the reachable path and the version that fixes the advisory.".to_string()
        }
        VexStatus::NotAffected => {
            "Keep the statement with the evidence it was authorised on.".to_string()
        }
        VexStatus::UnderInvestigation => {
            "Keep the proposal under investigation: the evidence does not settle the reach yet."
                .to_string()
        }
    }
}

/// The observations the statement rests on, as external references.
fn references_of(proposal: &VexProposal) -> Vec<Value> {
    let mut references: Vec<Value> = proposal
        .evidence
        .iter()
        .map(|citation| {
            let mut reference = json!({
                "type": "evidence",
                "comment": format!("{}: {}", citation.kind.as_str(), citation.reference),
            });
            if let Some(digest) = &citation.digest {
                reference["hashes"] = json!([{
                    "alg": "SHA-256",
                    "content": digest,
                }]);
            }
            reference
        })
        .collect();
    for hop in proposal.path.iter().flat_map(|path| path.hops.iter()) {
        references.push(json!({
            "type": "evidence",
            "comment": format!(
                "{} {} -> {} ({})",
                hop.from.file, hop.from.name, hop.to.name, hop.rationale
            ),
        }));
    }
    references
}

/// The OpenVEX document of a set of proposals.
///
/// The document is identified by the digest of its statements, so two
/// documents with the same statements are the same document, and a
/// document whose statements changed is a different one.
pub fn document(proposals: &[VexProposal], now_unix: i64) -> Value {
    let statements: Vec<Value> = proposals
        .iter()
        .map(|proposal| statement_of(proposal, now_unix))
        .collect();
    let canonical = serde_json::to_string(&statements).unwrap_or_default();
    let digest = sha256_hex(canonical.as_bytes());
    json!({
        "@context": CONTEXT,
        "@id": format!("urn:sha256:{digest}"),
        "timestamp": timestamp_of(now_unix),
        "version": 1,
        "statements": statements,
    })
}

/// The digest of the document, as `sha256:<hex>`.
///
/// The digest is computed over the statements and not over the whole
/// document, so the identity of the document does not depend on the
/// timestamp it carries.
pub fn digest_of(proposals: &[VexProposal]) -> String {
    let statements: Vec<Value> = proposals
        .iter()
        .map(|proposal| statement_of(proposal, 0))
        .collect();
    let canonical = serde_json::to_string(&statements).unwrap_or_default();
    format!("sha256:{}", sha256_hex(canonical.as_bytes()))
}
