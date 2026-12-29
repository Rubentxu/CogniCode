//! Typed Kotlin artifact publisher/loader (AFV-13, AC4).
//!
//! A published artifact pins everything a verdict's identity needs:
//! the profile, the compiler version, the JVM target, the classpath,
//! the snapshot file digests and the lowered body (in the AFV-03
//! manifest vocabulary). Loading is explicit and authorized: the
//! caller states the expectation (pinned versions, classpath and
//! snapshot digests) and the loader recomputes the snapshot identity
//! from the presented sources, refusing stale data — a different
//! compiler pin, JVM target or classpath, a changed snapshot file,
//! or a tampered body — instead of reusing a prior identity. There
//! is no ambient trust and no JVM execution on this path.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::application::modular_verification::ManifestBody;
use crate::domain::verification::port::SourceFile;
use crate::domain::verification::profile::{KOTLIN_PROFILE_ID, KOTLIN_VERSION_PIN};
use crate::domain::verification::types::TypedBody;

use super::kotlin_frontend::{KotlinTranslationMeta, kotlin_snapshot_digests};

/// A published, typed Kotlin verification artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KotlinArtifact {
    /// Fragment profile (`kotlin-scalar-v1`).
    pub profile: String,
    /// Source language id (`kotlin`).
    pub language: String,
    /// Module name from the effective configuration, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// Compiler version the body was lowered under (pinned).
    pub compiler_version: String,
    /// JVM target the snapshot was built for.
    pub jvm_target: String,
    /// Classpath entries of the snapshot.
    pub classpath: Vec<String>,
    /// Snapshot `.kt` files with SHA-256 digests.
    pub snapshot: Vec<(String, String)>,
    /// Lowered body in the manifest vocabulary.
    pub body: ManifestBody,
    /// SHA-256 (hex) of the function source text at publish time.
    pub body_digest: String,
    /// SHA-256 (hex) of the serialized manifest body (tamper evidence).
    pub manifest_digest: String,
    /// Narrowing conversions lowered under the guard encoding.
    pub guarded_conversions: usize,
    /// Nullable parameters modelled with `<name>_is_null` flags.
    pub nullable_params: Vec<String>,
}

/// The caller's explicit, authorized expectation for a load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KotlinArtifactExpectation {
    /// Compiler version the caller is authorized to accept.
    pub compiler_version: String,
    /// JVM target the caller is authorized to accept.
    pub jvm_target: String,
    /// Classpath the caller is authorized to accept.
    pub classpath: Vec<String>,
    /// Snapshot digests the caller is authorized to accept.
    pub snapshot: Vec<(String, String)>,
}

/// Why a load was refused. Every variant is a divergence between the
/// artifact, the expectation and the presented sources — stale data
/// is reported, never silently reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactError {
    /// The artifact is not a `kotlin-scalar-v1` artifact.
    ProfileMismatch { expected: String, found: String },
    /// Compiler version diverged (stale pin).
    StaleCompiler { expected: String, found: String },
    /// JVM target diverged.
    JvmTargetMismatch { expected: String, found: String },
    /// Classpath diverged.
    ClasspathMismatch {
        expected: Vec<String>,
        found: Vec<String>,
    },
    /// A snapshot file changed (or vanished) since publication.
    StaleSnapshot { path: String },
    /// The manifest body no longer matches its published digest.
    DigestMismatch { expected: String, found: String },
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProfileMismatch { expected, found } => {
                write!(
                    f,
                    "artifact profile mismatch: expected `{expected}`, found `{found}`"
                )
            }
            Self::StaleCompiler { expected, found } => write!(
                f,
                "stale Kotlin artifact: compiler version `{found}` != expected `{expected}`"
            ),
            Self::JvmTargetMismatch { expected, found } => write!(
                f,
                "Kotlin artifact JVM target mismatch: expected `{expected}`, found `{found}`"
            ),
            Self::ClasspathMismatch { expected, found } => write!(
                f,
                "Kotlin artifact classpath mismatch: expected {expected:?}, found {found:?}"
            ),
            Self::StaleSnapshot { path } => {
                write!(
                    f,
                    "stale Kotlin snapshot: `{path}` changed since publication"
                )
            }
            Self::DigestMismatch { expected, found } => write!(
                f,
                "Kotlin artifact body digest mismatch: expected `{expected}`, found `{found}`"
            ),
        }
    }
}

impl std::error::Error for ArtifactError {}

fn manifest_digest(body: &ManifestBody) -> String {
    match serde_json::to_string(body) {
        Ok(text) => crate::domain::verification::sha256_hex(&text),
        Err(_) => crate::domain::verification::sha256_hex(""),
    }
}

impl KotlinArtifact {
    /// Publish the artifact for one lowered body and its provenance.
    #[must_use]
    pub fn publish(body: &TypedBody, meta: &KotlinTranslationMeta) -> Self {
        let manifest = ManifestBody::from_typed_body(body);
        let digest = manifest_digest(&manifest);
        Self {
            profile: body.profile.clone(),
            language: "kotlin".to_string(),
            module: meta.module.clone(),
            compiler_version: meta.compiler_version.clone(),
            jvm_target: meta.jvm_target.clone(),
            classpath: meta.classpath.clone(),
            snapshot: meta.files.clone(),
            body: manifest,
            body_digest: body.body_digest.clone(),
            manifest_digest: digest,
            guarded_conversions: meta.guarded_conversions,
            nullable_params: meta.nullable_params.clone(),
        }
    }

    /// Load the typed body only when this artifact matches the
    /// caller's explicit expectation and the presented sources still
    /// hash to the published snapshot. Any divergence — compiler
    /// pin, JVM target, classpath, snapshot file or body digest —
    /// is [`ArtifactError`], never a reused identity.
    ///
    /// # Errors
    /// [`ArtifactError`] naming the divergence.
    pub fn load(
        &self,
        sources: &[SourceFile],
        expected: &KotlinArtifactExpectation,
    ) -> Result<TypedBody, ArtifactError> {
        if self.profile != KOTLIN_PROFILE_ID {
            return Err(ArtifactError::ProfileMismatch {
                expected: KOTLIN_PROFILE_ID.to_string(),
                found: self.profile.clone(),
            });
        }
        if self.compiler_version != KOTLIN_VERSION_PIN {
            return Err(ArtifactError::StaleCompiler {
                expected: KOTLIN_VERSION_PIN.to_string(),
                found: self.compiler_version.clone(),
            });
        }
        if self.compiler_version != expected.compiler_version {
            return Err(ArtifactError::StaleCompiler {
                expected: expected.compiler_version.clone(),
                found: self.compiler_version.clone(),
            });
        }
        if self.jvm_target != expected.jvm_target {
            return Err(ArtifactError::JvmTargetMismatch {
                expected: expected.jvm_target.clone(),
                found: self.jvm_target.clone(),
            });
        }
        if self.classpath != expected.classpath {
            return Err(ArtifactError::ClasspathMismatch {
                expected: expected.classpath.clone(),
                found: self.classpath.clone(),
            });
        }
        let found_digest = manifest_digest(&self.body);
        if found_digest != self.manifest_digest {
            return Err(ArtifactError::DigestMismatch {
                expected: self.manifest_digest.clone(),
                found: found_digest,
            });
        }
        let recomputed = kotlin_snapshot_digests(sources);
        for (path, digest) in &self.snapshot {
            let live = recomputed
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, d)| d.clone());
            if live.as_deref() != Some(digest.as_str()) {
                return Err(ArtifactError::StaleSnapshot { path: path.clone() });
            }
        }
        if recomputed != expected.snapshot || self.snapshot != expected.snapshot {
            let path = recomputed
                .iter()
                .chain(self.snapshot.iter())
                .map(|(p, _)| p.clone())
                .find(|p| {
                    recomputed.iter().find(|(q, _)| q == p)
                        != self.snapshot.iter().find(|(q, _)| q == p)
                        || !expected.snapshot.iter().any(|(q, _)| q == p)
                })
                .unwrap_or_else(|| "snapshot".to_string());
            return Err(ArtifactError::StaleSnapshot { path });
        }
        let mut body = self.body.to_typed_body();
        body.profile = self.profile.clone();
        body.body_digest = self.body_digest.clone();
        // Manifest conversion synthesizes spans; restore the
        // published file identity (symbol span file) for reports.
        body.file = self.body.file.clone();
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::verification::port::SourceFile;
    use crate::infrastructure::verification::kotlin_frontend::KotlinScalarBodyProvider;

    fn fixture() -> (Vec<SourceFile>, KotlinArtifact) {
        let sources = vec![SourceFile {
            path: "Corpus.kt".to_string(),
            text: "package corpus\n\nfun step(used: Int, limit: Int): Int {\n    if (used < limit) { return used + 1 }\n    return used\n}\n".to_string(),
        }];
        let (body, meta) = KotlinScalarBodyProvider::new()
            .load_with_meta(&sources, "corpus.step")
            .expect("fixture loads");
        (sources, KotlinArtifact::publish(&body, &meta))
    }

    fn expectation(artifact: &KotlinArtifact) -> KotlinArtifactExpectation {
        KotlinArtifactExpectation {
            compiler_version: artifact.compiler_version.clone(),
            jvm_target: artifact.jvm_target.clone(),
            classpath: artifact.classpath.clone(),
            snapshot: artifact.snapshot.clone(),
        }
    }

    #[test]
    fn publish_then_load_roundtrips_the_typed_body() {
        let (sources, artifact) = fixture();
        let loaded = artifact
            .load(&sources, &expectation(&artifact))
            .expect("authorized load");
        assert_eq!(loaded.symbol, "corpus.step");
        assert_eq!(loaded.profile, KOTLIN_PROFILE_ID);
        assert_eq!(loaded.params.len(), 2);
    }

    #[test]
    fn stale_snapshot_and_stale_compiler_are_refused() {
        let (sources, artifact) = fixture();
        let mut changed = sources.clone();
        changed[0].text = changed[0].text.replace("used + 1", "used + 2");
        let err = artifact
            .load(&changed, &expectation(&artifact))
            .expect_err("changed snapshot must be refused");
        assert!(
            matches!(&err, ArtifactError::StaleSnapshot { path } if path == "Corpus.kt"),
            "{err:?}"
        );

        let mut stale = artifact.clone();
        stale.compiler_version = "2.0.0".to_string();
        let mut expect = expectation(&artifact);
        expect.compiler_version = "2.0.0".to_string();
        let err = stale
            .load(&sources, &expect)
            .expect_err("stale compiler pin must be refused");
        assert!(
            matches!(&err, ArtifactError::StaleCompiler { .. }),
            "{err:?}"
        );

        let mut expect = expectation(&artifact);
        expect.classpath.push("lib/extra.jar".to_string());
        let err = artifact
            .load(&sources, &expect)
            .expect_err("classpath divergence must be refused");
        assert!(
            matches!(&err, ArtifactError::ClasspathMismatch { .. }),
            "{err:?}"
        );
    }
}
