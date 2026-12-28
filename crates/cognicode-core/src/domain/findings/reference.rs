//! Finding explanation reference — the identity of an explained finding.
//!
//! A match ordinal (`m0`, `m1`, …) disambiguates matches inside one run, but
//! it is not an identity: after a function is replaced by another, the new
//! match sits at the same ordinal and would inherit the old identifier. This
//! reference binds a finding to the project it was analysed in, the source
//! path, the content revision that was analysed, the detector that produced
//! it and the subject it matched; the ordinal only disambiguates two matches
//! of the same subject in one revision.
//!
//! Pure domain: no I/O.

use serde::{Deserialize, Serialize};

use super::digest::{SHORT_DIGEST_HEX_LEN, sha256_short};

/// Prefix of the published reference id format.
pub const REFERENCE_ID_PREFIX: &str = "cff1";

/// The reference that identifies a finding for explanation.
///
/// Two different objects (another project/worktree, another path, another
/// content revision, another detector or another subject) never share a
/// reference; the same bytes analysed in the same project always produce the
/// same reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FindingReference {
    /// The project (workspace root) the finding belongs to.
    pub project: String,
    /// The source path, relative to the project.
    pub path: String,
    /// The content revision that was analysed (`sha256:<hex>`).
    pub revision: String,
    /// The detector id that produced the finding.
    pub detector: String,
    /// The subject the match concerns.
    pub subject: String,
    /// Match ordinal, used only to disambiguate identical subjects in one
    /// revision; it is never the whole identity.
    pub ordinal: usize,
}

/// The components of a published reference id, parsed back.
///
/// The id carries digests of the reference fields so that an answer can tell
/// a stale id (same project, another revision/path/subject) apart from an id
/// that belongs to another project, without carrying the raw values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedReferenceId {
    /// The detector id named by the reference.
    pub detector: String,
    /// Digest key of the project (workspace root).
    pub project_key: String,
    /// Digest key of the source path.
    pub path_key: String,
    /// Digest key of the content revision.
    pub revision_key: String,
    /// Digest key of the subject.
    pub subject_key: String,
    /// Match ordinal.
    pub ordinal: usize,
}

impl FindingReference {
    /// Construct a reference from its parts.
    pub fn new(
        project: impl Into<String>,
        path: impl Into<String>,
        revision: impl Into<String>,
        detector: impl Into<String>,
        subject: impl Into<String>,
        ordinal: usize,
    ) -> Self {
        Self {
            project: project.into(),
            path: path.into(),
            revision: revision.into(),
            detector: detector.into(),
            subject: subject.into(),
            ordinal,
        }
    }

    /// The digest key of a project value, as embedded in the public id.
    pub fn project_key(project: &str) -> String {
        sha256_short(project.as_bytes())
    }

    /// The stable public id of this reference.
    ///
    /// The detector id is readable; the project, path, content revision and
    /// subject travel as digest keys; the ordinal is the final disambiguator.
    pub fn id(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}:m{}",
            REFERENCE_ID_PREFIX,
            self.detector,
            Self::project_key(&self.project),
            sha256_short(self.path.as_bytes()),
            sha256_short(self.revision.as_bytes()),
            sha256_short(self.subject.as_bytes()),
            self.ordinal,
        )
    }

    /// Parse a published id back into its components, or `None` when the id
    /// is not in the reference format.
    pub fn parse_id(id: &str) -> Option<ParsedReferenceId> {
        let mut parts = id.split(':');
        if parts.next()? != REFERENCE_ID_PREFIX {
            return None;
        }
        let detector = parts.next()?;
        if detector.trim().is_empty() {
            return None;
        }
        let project_key = parts.next()?;
        let path_key = parts.next()?;
        let revision_key = parts.next()?;
        let subject_key = parts.next()?;
        let ordinal_part = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        for key in [project_key, path_key, revision_key, subject_key] {
            if !is_digest_key(key) {
                return None;
            }
        }
        let ordinal = ordinal_part.strip_prefix('m')?.parse().ok()?;
        Some(ParsedReferenceId {
            detector: detector.to_string(),
            project_key: project_key.to_string(),
            path_key: path_key.to_string(),
            revision_key: revision_key.to_string(),
            subject_key: subject_key.to_string(),
            ordinal,
        })
    }

    /// Whether `id` uses the pre-CGH-324 legacy shape.
    ///
    /// Legacy ids (`<detector>:exec<execution>:m<ordinal>` and the
    /// intermediate `<detector>:exec<execution>:s<subject>:m<ordinal>`) carry
    /// no content revision, so they cannot be revalidated against the current
    /// bytes: they are refused with a recoverable reason instead.
    pub fn is_legacy_id(id: &str) -> bool {
        let parts: Vec<&str> = id.split(':').collect();
        match parts.as_slice() {
            [detector, exec, ordinal] => {
                is_detector_id(detector) && is_exec_label(exec) && is_match_label(ordinal)
            }
            [detector, exec, subject, ordinal] => {
                is_detector_id(detector)
                    && is_exec_label(exec)
                    && subject.starts_with('s')
                    && is_match_label(ordinal)
            }
            _ => false,
        }
    }
}

fn is_digest_key(value: &str) -> bool {
    value.len() == SHORT_DIGEST_HEX_LEN && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_detector_id(value: &str) -> bool {
    value.contains('.') && !value.chars().any(char::is_whitespace)
}

fn is_exec_label(value: &str) -> bool {
    value
        .strip_prefix("exec")
        .map(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or(false)
}

fn is_match_label(value: &str) -> bool {
    value
        .strip_prefix('m')
        .map(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference() -> FindingReference {
        FindingReference::new(
            "/work/project",
            "src/lib.rs",
            "sha256:abc",
            "structure.function_definition",
            "entity:2",
            0,
        )
    }

    #[test]
    fn the_same_object_keeps_the_same_id() {
        assert_eq!(reference().id(), reference().id());
    }

    #[test]
    fn every_component_changes_the_id() {
        let base = reference();
        let variants = [
            FindingReference {
                project: "/work/other".into(),
                ..base.clone()
            },
            FindingReference {
                path: "src/other.rs".into(),
                ..base.clone()
            },
            FindingReference {
                revision: "sha256:def".into(),
                ..base.clone()
            },
            FindingReference {
                detector: "other.detector".into(),
                ..base.clone()
            },
            FindingReference {
                subject: "entity:3".into(),
                ..base.clone()
            },
            FindingReference {
                ordinal: 1,
                ..base.clone()
            },
        ];
        for variant in variants {
            assert_ne!(variant.id(), base.id(), "{variant:?}");
        }
    }

    #[test]
    fn an_id_parses_back_to_its_component_keys() {
        let id = reference().id();
        let parsed = FindingReference::parse_id(&id).expect("a reference id parses");
        assert_eq!(parsed.detector, "structure.function_definition");
        assert_eq!(
            parsed.project_key,
            FindingReference::project_key("/work/project")
        );
        assert_eq!(parsed.ordinal, 0);
        assert!(FindingReference::parse_id("not-a-reference").is_none());
        assert!(FindingReference::parse_id("cff1:only:two").is_none());
    }

    #[test]
    fn legacy_ids_are_recognised() {
        assert!(FindingReference::is_legacy_id(
            "structure.function_definition:exec1:m0"
        ));
        assert!(FindingReference::is_legacy_id(
            "structure.function_definition:exec1:sdeadbeef:m0"
        ));
        assert!(!FindingReference::is_legacy_id(&reference().id()));
        assert!(!FindingReference::is_legacy_id("not-a-finding-id"));
    }
}
