//! Defensive reading of an SPDX 2.x JSON document.
//!
//! The document is untrusted data and is read under the same bounds and with
//! the same diagnostics as a CycloneDX one, into the same [`ParsedSbom`]. An
//! SPDX document is a claim by its producer like any other SBOM.
//!
//! Nothing is guessed. A package without a `purl` external reference is kept
//! with no identity beyond its name and is reported; a repeated `SPDXID` and
//! a relationship that names an element the document does not define are
//! reported; an external reference URL is never opened. SPDX states no
//! lifecycle stage and no component scope, so the claim carries none.

use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

use super::model::{
    ComponentScope, ParsedSbom, SbomComponent, SbomDiagnosticKind, SbomError, SbomFormat,
    SbomLimits, SbomStage, SbomSubject,
};
use super::read::{Diagnostics, bounded, ignored_sections, is_sha256, load, non_empty};
use crate::domain::dependency_inventory::purl::parse_purl;

/// The SPDX versions this reader covers, as the document writes them.
const SPEC_VERSIONS: [&str; 2] = ["SPDX-2.2", "SPDX-2.3"];
/// The top-level keys the reader uses or knowingly passes over.
const KNOWN_SECTIONS: [&str; 11] = [
    "spdxVersion",
    "dataLicense",
    "SPDXID",
    "name",
    "documentNamespace",
    "creationInfo",
    "documentDescribes",
    "packages",
    "files",
    "snippets",
    "relationships",
];
/// The id of the document element itself.
const DOCUMENT_ID: &str = "SPDXRef-DOCUMENT";
/// The most licenses read from one package.
const MAX_LICENSES: usize = 32;
/// The most tools read from `creationInfo.creators`.
const MAX_TOOLS: usize = 32;

/// The component type of a package whose identity cannot be established: it
/// is not compared by name and version.
const UNIDENTIFIED: &str = "unidentified";

struct Reader<'a> {
    limits: &'a SbomLimits,
    diagnostics: Diagnostics,
    ids: BTreeMap<String, usize>,
    components: Vec<SbomComponent>,
    rejected: usize,
}

fn is_placeholder(text: &str) -> bool {
    matches!(text, "NOASSERTION" | "NONE")
}

fn purpose_of(entry: &Map<String, Value>) -> Option<String> {
    entry
        .get("primaryPackagePurpose")
        .and_then(Value::as_str)
        .map(|purpose| purpose.to_ascii_lowercase().replace('_', "-"))
        .filter(|purpose| !purpose.is_empty() && purpose.len() <= 64)
}

fn tools_of(root: &Map<String, Value>) -> Vec<String> {
    root.get("creationInfo")
        .and_then(|info| info.get("creators"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|creator| creator.strip_prefix("Tool:"))
        .map(|tool| tool.trim().chars().take(128).collect::<String>())
        .filter(|tool| !tool.is_empty())
        .take(MAX_TOOLS)
        .collect()
}

fn strings(value: Option<&Value>) -> impl Iterator<Item = &str> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// The elements the document says it describes: `documentDescribes` and the
/// `DESCRIBES` / `DESCRIBED_BY` relationships of the document element.
fn described(root: &Map<String, Value>) -> BTreeSet<String> {
    let mut described: BTreeSet<String> = strings(root.get("documentDescribes"))
        .map(str::to_string)
        .collect();
    for relationship in root
        .get("relationships")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let text = |key: &str| relationship.get(key).and_then(Value::as_str);
        match (
            text("spdxElementId"),
            text("relationshipType"),
            text("relatedSpdxElement"),
        ) {
            (Some(DOCUMENT_ID), Some("DESCRIBES"), Some(target)) => {
                described.insert(target.to_string());
            }
            (Some(source), Some("DESCRIBED_BY"), Some(DOCUMENT_ID)) => {
                described.insert(source.to_string());
            }
            _ => {}
        }
    }
    described
}

impl Reader<'_> {
    fn note_id(&mut self, id: &str, place: &str) {
        let count = self.ids.entry(id.to_string()).or_insert(0);
        *count += 1;
        if *count == 2 {
            self.diagnostics.push(
                SbomDiagnosticKind::DuplicateSpdxId,
                id,
                format!("{place} repeats an SPDXID another element already uses"),
            );
        }
    }

    fn reject(&mut self, place: &str, detail: impl Into<String>) {
        self.rejected += 1;
        self.diagnostics
            .push(SbomDiagnosticKind::RejectedComponent, place, detail);
    }

    /// The one valid `purl` the package states, or `None` with the reason
    /// reported. The described subject is not matched by identity, so its
    /// missing `purl` is not a problem (`report_missing` is false).
    fn purl(
        &mut self,
        entry: &Map<String, Value>,
        name: &str,
        report_missing: bool,
    ) -> Option<String> {
        let max = self.limits.max_text;
        let mut found = BTreeSet::new();
        for reference in entry
            .get("externalRefs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = |key: &str| reference.get(key).and_then(Value::as_str);
            let package_manager = matches!(
                text("referenceCategory"),
                Some("PACKAGE-MANAGER" | "PACKAGE_MANAGER")
            );
            if package_manager
                && text("referenceType") == Some("purl")
                && let Ok(Some(locator)) = bounded(reference.get("referenceLocator"), max)
            {
                found.insert(locator);
            }
        }
        let (Some(raw), 1) = (found.iter().next().cloned(), found.len()) else {
            let detail = if found.is_empty() {
                "no purl external reference of category PACKAGE-MANAGER: the package cannot be matched to a resolved package"
            } else {
                "several distinct purl external references: the package identity is not guessed"
            };
            if report_missing {
                self.diagnostics
                    .push(SbomDiagnosticKind::MissingPurl, name, detail);
            }
            return None;
        };
        match parse_purl(&raw) {
            Ok(_) => Some(raw),
            Err(error) => {
                self.diagnostics.push(
                    SbomDiagnosticKind::InvalidPurl,
                    name,
                    format!("`{raw}` is not a valid Package URL ({error:?})"),
                );
                None
            }
        }
    }

    fn checksums(&mut self, entry: &Map<String, Value>, name: &str) -> (Vec<String>, Vec<String>) {
        let mut sha256 = BTreeSet::new();
        let mut others = BTreeSet::new();
        for checksum in entry
            .get("checksums")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let algorithm = checksum
                .get("algorithm")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let value = checksum
                .get("checksumValue")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if algorithm.eq_ignore_ascii_case("SHA256") || algorithm.eq_ignore_ascii_case("SHA-256")
            {
                if is_sha256(value) {
                    sha256.insert(value.to_ascii_lowercase());
                } else {
                    self.diagnostics.push(
                        SbomDiagnosticKind::InvalidHash,
                        name,
                        "a SHA256 checksum that is not 64 hex digits",
                    );
                }
            } else if !algorithm.is_empty() {
                others.insert(algorithm.chars().take(32).collect::<String>());
            }
        }
        (sha256.into_iter().collect(), others.into_iter().collect())
    }

    fn licenses(entry: &Map<String, Value>, max_text: usize) -> Vec<String> {
        let mut licenses = BTreeSet::new();
        for key in ["licenseDeclared", "licenseConcluded"] {
            if let Some(text) = entry.get(key).and_then(Value::as_str)
                && !text.is_empty()
                && !is_placeholder(text)
                && text.len() <= max_text
            {
                licenses.insert(text.to_string());
            }
        }
        licenses.into_iter().take(MAX_LICENSES).collect()
    }

    fn package(
        &mut self,
        value: &Value,
        subject: Option<&str>,
        place: &str,
    ) -> Option<SbomSubject> {
        let Some(entry) = value.as_object() else {
            self.reject(place, "the package is not an object");
            return None;
        };
        let max = self.limits.max_text;
        let read = |key: &str| bounded(entry.get(key), max);
        let (Ok(name), Ok(version), Ok(id)) = (read("name"), read("versionInfo"), read("SPDXID"))
        else {
            self.reject(place, format!("a field is longer than {max} bytes"));
            return None;
        };
        let Some(name) = non_empty(name) else {
            self.reject(place, "the package has no name");
            return None;
        };
        let id = non_empty(id);
        if let Some(id) = &id {
            self.note_id(id, "a package");
        }
        let version = non_empty(version).filter(|version| !is_placeholder(version));
        if version.is_none() {
            self.diagnostics.push(
                SbomDiagnosticKind::MissingVersion,
                &name,
                "no version: the package cannot be matched to a resolved package",
            );
        }
        let is_subject = id
            .as_ref()
            .is_some_and(|id| Some(id.as_str()) == subject && self.ids.get(id) == Some(&1));
        let purl = self.purl(entry, &name, !is_subject);
        let (sha256, other_hash_algorithms) = self.checksums(entry, &name);
        let purpose = purpose_of(entry);
        if is_subject {
            return Some(SbomSubject {
                component_type: purpose.unwrap_or_else(|| "unstated".to_string()),
                name,
                version,
                purl,
                bom_ref: id,
                sha256,
            });
        }
        let component_type = match (&purl, purpose) {
            (None, _) => UNIDENTIFIED.to_string(),
            (Some(_), Some(purpose)) => purpose,
            (Some(_), None) => "library".to_string(),
        };
        self.components.push(SbomComponent {
            bom_ref: id,
            component_type,
            group: None,
            name,
            version,
            purl,
            scope: ComponentScope::Unstated,
            sha256,
            other_hash_algorithms,
            licenses: Self::licenses(entry, max),
            depth: 0,
        });
        None
    }

    /// Checks the relationships and `documentDescribes` against the defined
    /// `SPDXID`s. Returns how many relationships there are.
    fn relationships(&mut self, root: &Map<String, Value>) -> Result<Relationships, SbomError> {
        let mut declared: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let known: BTreeSet<String> = self.ids.keys().cloned().collect();
        let mut dangling = BTreeSet::new();
        let mut check = |id: &str| {
            if id != DOCUMENT_ID && !is_placeholder(id) && !known.contains(id) {
                dangling.insert(id.to_string());
            }
        };
        strings(root.get("documentDescribes")).for_each(&mut check);
        let mut count = 0;
        for relationship in root
            .get("relationships")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            count += 1;
            if count > self.limits.max_edges {
                return Err(SbomError::TooManyEdges {
                    limit: self.limits.max_edges,
                });
            }
            declare(&mut declared, relationship);
            for key in ["spdxElementId", "relatedSpdxElement"] {
                check(
                    relationship
                        .get(key)
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
            }
        }
        for id in dangling {
            self.diagnostics.push(
                SbomDiagnosticKind::UnresolvedRelationship,
                &id,
                "a relationship names an SPDXID that no package, file or snippet defines",
            );
        }
        Ok((count, declared))
    }
}

/// The relationship count and the dependency graph the relationships state.
type Relationships = (usize, BTreeMap<String, BTreeSet<String>>);

/// Records a `DEPENDS_ON` or `DEPENDENCY_OF` relationship as an edge from
/// the dependent. `NONE` as the target states that the element has no
/// dependencies; `NOASSERTION` states nothing.
fn declare(declared: &mut BTreeMap<String, BTreeSet<String>>, relationship: &Value) {
    let text = |key: &str| relationship.get(key).and_then(Value::as_str);
    let (Some(source), Some(kind), Some(related)) = (
        text("spdxElementId"),
        text("relationshipType"),
        text("relatedSpdxElement"),
    ) else {
        return;
    };
    let (dependent, target) = match kind {
        "DEPENDS_ON" => (source, related),
        "DEPENDENCY_OF" => (related, source),
        _ => return,
    };
    if dependent == DOCUMENT_ID || is_placeholder(dependent) {
        return;
    }
    let slot = declared.entry(dependent.to_string()).or_default();
    match target {
        "NOASSERTION" | "NONE" => {}
        _ => {
            slot.insert(target.to_string());
        }
    }
}

fn recognise(root: &Map<String, Value>) -> Result<String, SbomError> {
    let version = root
        .get("spdxVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if SPEC_VERSIONS.contains(&version) {
        Ok(version.to_string())
    } else {
        Err(SbomError::UnsupportedSpecVersion {
            found: version.chars().take(32).collect(),
        })
    }
}

/// Reads an SPDX JSON document under `limits`.
pub fn parse_spdx(bytes: &[u8], limits: &SbomLimits) -> Result<ParsedSbom, SbomError> {
    let document = load(bytes, limits)?;
    let root = document.as_object().ok_or(SbomError::NotAnSbom)?;
    read_spdx(root, limits)
}

/// Reads an already loaded SPDX document.
pub(super) fn read_spdx(
    root: &Map<String, Value>,
    limits: &SbomLimits,
) -> Result<ParsedSbom, SbomError> {
    let spec_version = recognise(root)?;
    let mut reader = Reader {
        limits,
        diagnostics: Diagnostics::new(limits.max_diagnostics),
        ids: BTreeMap::new(),
        components: Vec::new(),
        rejected: 0,
    };
    reader.ids.insert(DOCUMENT_ID.to_string(), 0);
    // Files and snippets are not read as components, but a relationship may
    // legitimately point at them.
    for key in ["files", "snippets"] {
        for id in root
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("SPDXID").and_then(Value::as_str))
        {
            reader.note_id(id, "a file or snippet");
        }
    }
    let described = described(root);
    let subject_id = match described.iter().collect::<Vec<_>>().as_slice() {
        [only] => Some((*only).clone()),
        _ => None,
    };
    let mut subject = None;
    for (index, item) in root
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if reader.components.len() + reader.rejected >= limits.max_components {
            return Err(SbomError::TooManyComponents {
                limit: limits.max_components,
            });
        }
        let found = reader.package(item, subject_id.as_deref(), &format!("packages[{index}]"));
        subject = subject.or(found);
    }
    if subject.is_none() {
        let detail = match described.len() {
            0 => "the document does not say what it describes".to_string(),
            1 => "the described element is not a package of the document".to_string(),
            count => format!("the document describes {count} elements, not one"),
        };
        reader.diagnostics.push(
            SbomDiagnosticKind::MissingSubject,
            "documentDescribes",
            detail,
        );
    }
    let (relationships, declared_dependencies) = reader.relationships(root)?;
    let info = root.get("creationInfo");
    let text = |value: Option<&Value>| {
        bounded(value, limits.max_text)
            .ok()
            .flatten()
            .filter(|text| !text.is_empty())
    };
    Ok(ParsedSbom {
        format: SbomFormat::Spdx,
        spec_version,
        serial_number: text(root.get("documentNamespace")),
        version: None,
        timestamp: bounded(info.and_then(|info| info.get("created")), 64)
            .ok()
            .flatten(),
        tools: tools_of(root),
        lifecycle_phases: Vec::new(),
        stage: SbomStage::Unstated,
        subject,
        components: reader.components,
        dependency_entries: relationships,
        dependency_edges: relationships,
        declared_dependencies,
        signature_present: false,
        ignored_sections: ignored_sections(root, &KNOWN_SECTIONS),
        rejected_components: reader.rejected,
        diagnostics: reader.diagnostics.list,
        diagnostics_total: reader.diagnostics.total,
    })
}
