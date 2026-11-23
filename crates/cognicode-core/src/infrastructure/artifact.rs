//! Reading a built artifact from the filesystem.
//!
//! The adapter reads one file and nothing else. It does not walk a
//! directory, it does not execute the artifact, it does not unpack it
//! and it does not reach the network: the bytes it returns are the
//! whole of what crosses into the pure part of the product, and what
//! they are read as is decided there.
//!
//! The size of the artifact is checked before it is read and again
//! after, so that an artifact that grows between the two is refused
//! rather than admitted.

use std::path::Path;

/// The bounds of one artifact read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtifactFileLimits {
    /// The most bytes the file may have.
    pub max_bytes: u64,
}

impl Default for ArtifactFileLimits {
    fn default() -> Self {
        Self {
            max_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Why the artifact could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactFileError {
    /// The file could not be opened or read.
    Unreadable {
        /// The path that was named.
        path: String,
        /// Why, in the caller's words.
        reason: String,
    },
    /// The file is above the size limit.
    TooLarge {
        /// The path that was named.
        path: String,
        /// The size of the file.
        bytes: u64,
        /// The limit.
        limit: u64,
    },
}

impl std::fmt::Display for ArtifactFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable { path, reason } => write!(f, "{path}: {reason}"),
            Self::TooLarge { path, bytes, limit } => {
                write!(f, "{path}: {bytes} bytes exceed the {limit} byte limit")
            }
        }
    }
}

/// Reads the bytes of one artifact, within the limit.
///
/// The artifact is read, never run: what is returned is the file's
/// bytes and nothing else.
pub fn read_artifact_file(
    path: &Path,
    limits: &ArtifactFileLimits,
) -> Result<Vec<u8>, ArtifactFileError> {
    let named = path.display().to_string();
    let metadata = std::fs::metadata(path).map_err(|error| ArtifactFileError::Unreadable {
        path: named.clone(),
        reason: error.to_string(),
    })?;
    if metadata.len() > limits.max_bytes {
        return Err(ArtifactFileError::TooLarge {
            path: named,
            bytes: metadata.len(),
            limit: limits.max_bytes,
        });
    }
    let bytes = std::fs::read(path).map_err(|error| ArtifactFileError::Unreadable {
        path: named.clone(),
        reason: error.to_string(),
    })?;
    if bytes.len() as u64 > limits.max_bytes {
        return Err(ArtifactFileError::TooLarge {
            path: named,
            bytes: bytes.len() as u64,
            limit: limits.max_bytes,
        });
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write(directory: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = directory.join(name);
        let mut file = std::fs::File::create(&path).expect("a file");
        file.write_all(bytes).expect("the bytes");
        path
    }

    #[test]
    fn the_bytes_of_the_artifact_are_read_and_nothing_else_is_touched() {
        let directory = tempfile::tempdir().expect("a directory");
        let path = write(directory.path(), "artifact", b"\x7fELFbytes");

        let bytes = read_artifact_file(&path, &ArtifactFileLimits::default()).expect("the bytes");

        assert_eq!(bytes, b"\x7fELFbytes");
    }

    #[test]
    fn an_artifact_above_the_limit_is_refused_and_never_read() {
        let directory = tempfile::tempdir().expect("a directory");
        let path = write(directory.path(), "artifact", b"0123456789");
        let limits = ArtifactFileLimits { max_bytes: 4 };

        let error = read_artifact_file(&path, &limits).expect_err("too large");

        assert!(matches!(
            error,
            ArtifactFileError::TooLarge {
                bytes: 10,
                limit: 4,
                ..
            }
        ));
    }

    #[test]
    fn an_artifact_that_is_not_there_is_unreadable_and_not_empty() {
        let directory = tempfile::tempdir().expect("a directory");
        let path = directory.path().join("absent");

        let error =
            read_artifact_file(&path, &ArtifactFileLimits::default()).expect_err("unreadable");

        assert!(matches!(error, ArtifactFileError::Unreadable { .. }));
    }
}
