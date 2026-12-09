//! What every SBOM reader shares: the size bound, the JSON load, the
//! diagnostics collector and format detection.

use serde_json::{Map, Value};

use super::cyclonedx::read_cyclonedx;
use super::model::{ParsedSbom, SbomDiagnostic, SbomDiagnosticKind, SbomError, SbomLimits};
use super::spdx::read_spdx;

/// The most ignored section names listed.
const MAX_IGNORED: usize = 64;

/// Collects diagnostics up to a limit and counts the rest.
pub(super) struct Diagnostics {
    pub(super) list: Vec<SbomDiagnostic>,
    pub(super) total: usize,
    pub(super) limit: usize,
}

impl Diagnostics {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            list: Vec::new(),
            total: 0,
            limit,
        }
    }

    pub(super) fn push(
        &mut self,
        kind: SbomDiagnosticKind,
        subject: &str,
        detail: impl Into<String>,
    ) {
        self.total += 1;
        if self.list.len() < self.limit {
            self.list.push(SbomDiagnostic {
                kind,
                subject: subject.chars().take(200).collect(),
                detail: detail.into(),
            });
        }
    }
}

/// A string no longer than the limit; `Err` carries its length when over.
pub(super) fn bounded(value: Option<&Value>, max: usize) -> Result<Option<String>, usize> {
    match value.and_then(Value::as_str) {
        Some(text) if text.len() > max => Err(text.len()),
        Some(text) => Ok(Some(text.to_string())),
        None => Ok(None),
    }
}

pub(super) fn non_empty(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
}

pub(super) fn is_sha256(content: &str) -> bool {
    content.len() == 64 && content.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The top-level keys of `root` a reader neither uses nor knowingly passes
/// over, sorted and bounded.
pub(super) fn ignored_sections(root: &Map<String, Value>, known: &[&str]) -> Vec<String> {
    let mut ignored: Vec<String> = root
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .map(|key| key.chars().take(64).collect())
        .collect();
    ignored.sort();
    ignored.truncate(MAX_IGNORED);
    ignored
}

/// The document as JSON, within the size bound.
pub(super) fn load(bytes: &[u8], limits: &SbomLimits) -> Result<Value, SbomError> {
    if bytes.len() > limits.max_bytes {
        return Err(SbomError::TooLarge {
            bytes: bytes.len(),
            limit: limits.max_bytes,
        });
    }
    serde_json::from_slice(bytes).map_err(|error| SbomError::Malformed {
        line: error.line(),
        column: error.column(),
    })
}

/// Reads a CycloneDX or an SPDX JSON document under `limits`.
///
/// A document with an `spdxVersion` is read as SPDX; anything else is read as
/// CycloneDX. Both readers produce the same [`ParsedSbom`], so one comparison
/// serves both formats.
pub fn parse_sbom(bytes: &[u8], limits: &SbomLimits) -> Result<ParsedSbom, SbomError> {
    let document = load(bytes, limits)?;
    let root = document.as_object().ok_or(SbomError::NotAnSbom)?;
    if root.contains_key("spdxVersion") {
        read_spdx(root, limits)
    } else {
        read_cyclonedx(root, limits)
    }
}
