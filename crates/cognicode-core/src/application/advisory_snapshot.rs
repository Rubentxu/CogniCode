//! Refreshing the pinned OSV feed the `advisories` goal reads.
//!
//! The goal never touches the network: it reads a feed file the operator
//! supplies. This module is the explicit, opt-in way to produce that file.
//! It is split so that the part that decides what leaves the machine and
//! what is kept is pure and the network is one small port:
//!
//! * [`SnapshotRequest`] is the whole request as a value. It is built from
//!   an ecosystem name and nothing else: no source, no dependency names, no
//!   workspace path or identifier can reach it, because no such input exists.
//! * [`FeedTransport`] is the port the effect lives behind. The terminal
//!   supplies an HTTP implementation only when the operator asked for the
//!   network; nothing in this crate opens a socket.
//! * [`fetch_snapshot`] turns the archive the transport returned into a feed
//!   file the goal already understands (a JSON array of OSV records), records
//!   its SHA-256 digest and the retrieval time in a sidecar
//!   ([`SnapshotMeta`]), and replaces the previous snapshot only after the
//!   new bytes were written, re-read and matched to their digest. Any
//!   failure leaves the previous snapshot and its sidecar as they were and
//!   is reported as an error, never as a clean result.

mod archive;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::domain::advisory_matching::{FeedError, FeedLimits, parse_feed};

/// Where per-ecosystem OSV archives are published.
pub const OSV_ARCHIVE_BASE: &str = "https://osv-vulnerabilities.storage.googleapis.com";

/// The most bytes of an archive the transport may hand back.
pub const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

/// The most characters of an ecosystem name.
const MAX_ECOSYSTEM_CHARS: usize = 64;

/// Why a snapshot could not be refreshed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdvisorySnapshotError {
    /// The ecosystem name is not a plain name.
    InvalidEcosystem(String),
    /// The transport could not obtain the archive.
    Transport(String),
    /// The archive is not a readable, in-limits OSV archive.
    Archive(String),
    /// The assembled feed is not a usable OSV feed.
    Feed(String),
    /// The new snapshot could not be written or did not verify.
    Store(String),
}

impl std::fmt::Display for AdvisorySnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidEcosystem(why) => write!(f, "invalid ecosystem: {why}"),
            Self::Transport(why) => write!(f, "fetch failed: {why}"),
            Self::Archive(why) => write!(f, "archive rejected: {why}"),
            Self::Feed(why) => write!(f, "feed rejected: {why}"),
            Self::Store(why) => write!(f, "snapshot not stored: {why}"),
        }
    }
}

impl std::error::Error for AdvisorySnapshotError {}

/// The request that leaves the machine, as a value.
///
/// The only input is the name of an ecosystem (for example `crates.io`), so
/// the request cannot carry source code, package names or workspace
/// identifiers. It is a plain GET of one public archive: the URL is the whole
/// of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRequest {
    ecosystem: String,
    url: String,
}

impl SnapshotRequest {
    /// Builds the request for `ecosystem`.
    ///
    /// The name must be 1 to 64 ASCII letters, digits, `.`, `-` or `_`, and
    /// must not start with `.`, so it is both safe in a URL path and in a
    /// file name.
    pub fn new(ecosystem: &str) -> Result<Self, AdvisorySnapshotError> {
        let plain = !ecosystem.is_empty()
            && ecosystem.len() <= MAX_ECOSYSTEM_CHARS
            && !ecosystem.starts_with('.')
            && ecosystem
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !plain {
            return Err(AdvisorySnapshotError::InvalidEcosystem(format!(
                "`{}` is not 1 to {MAX_ECOSYSTEM_CHARS} of letters, digits, `.`, `-`, `_`",
                ecosystem
                    .chars()
                    .take(MAX_ECOSYSTEM_CHARS)
                    .collect::<String>()
            )));
        }
        Ok(Self {
            ecosystem: ecosystem.to_string(),
            url: format!("{OSV_ARCHIVE_BASE}/{ecosystem}/all.zip"),
        })
    }

    /// The ecosystem the request names.
    pub fn ecosystem(&self) -> &str {
        &self.ecosystem
    }

    /// The URL to GET. Nothing else is sent but what the HTTP client adds
    /// by itself (user agent, host).
    pub fn url(&self) -> &str {
        &self.url
    }
}

/// The port the network effect lives behind.
pub trait FeedTransport {
    /// Returns the bytes of the archive `request` names, or says why not.
    /// An implementation must treat any non-success answer and any
    /// truncated body as an error, and must not return more than
    /// [`MAX_ARCHIVE_BYTES`].
    fn get(&self, request: &SnapshotRequest) -> Result<Vec<u8>, String>;
}

/// What is recorded next to a stored snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotMeta {
    /// The ecosystem the snapshot covers.
    pub ecosystem: String,
    /// Where the archive came from.
    pub source_url: String,
    /// `sha256:<hex>` of the feed file bytes: the digest the `advisories`
    /// goal computes and an operator pins with `expected_digest`.
    pub digest: String,
    /// The size of the feed file.
    pub bytes: usize,
    /// The records the feed carries.
    pub records: usize,
    /// When it was retrieved, in seconds since the Unix epoch.
    pub retrieved_at_unix: i64,
    /// When it was retrieved, in RFC 3339.
    pub retrieved_at: String,
}

/// Where a stored snapshot lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotPaths {
    /// The feed file the `advisories` goal reads as `feed`.
    pub feed: PathBuf,
    /// The sidecar with the digest and the retrieval time.
    pub meta: PathBuf,
}

impl SnapshotPaths {
    /// The paths of the snapshot of `ecosystem` inside `directory`.
    pub fn in_directory(directory: &Path, ecosystem: &str) -> Self {
        Self {
            feed: directory.join(format!("osv-{ecosystem}.json")),
            meta: directory.join(format!("osv-{ecosystem}.snapshot.json")),
        }
    }
}

/// The result of a refresh that succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSnapshot {
    /// Where it was stored.
    pub paths: SnapshotPaths,
    /// What was recorded about it.
    pub meta: SnapshotMeta,
}

/// The digest of `bytes` as `sha256:<hex>`.
pub fn digest_of(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// Builds the feed file from an archive: a JSON array of the archive's
/// records, in file-name order, checked to be a usable OSV feed within
/// `limits`. Returns the bytes and the number of records.
pub fn feed_from_archive(
    archive_bytes: &[u8],
    limits: &FeedLimits,
) -> Result<(Vec<u8>, usize), AdvisorySnapshotError> {
    let feed =
        archive::assemble_feed(archive_bytes, limits).map_err(AdvisorySnapshotError::Archive)?;
    let parsed = parse_feed(&feed.bytes, limits).map_err(|error| {
        AdvisorySnapshotError::Feed(match error {
            FeedError::TooLarge { bytes, limit } => {
                format!("{bytes} bytes exceed the limit of {limit}")
            }
            FeedError::TooManyRecords { limit } => format!("more than {limit} records"),
            FeedError::Malformed { line, .. } => format!("not valid JSON near line {line}"),
            FeedError::UnrecognisedShape => "not an OSV feed".to_string(),
        })
    })?;
    if parsed.records_seen == 0 || !parsed.rejected.is_empty() {
        return Err(AdvisorySnapshotError::Feed(format!(
            "{} record(s) read, {} rejected: a partial feed is not stored",
            parsed.records_seen,
            parsed.rejected.len()
        )));
    }
    Ok((feed.bytes, parsed.records_seen))
}

/// Fetches the archive of `request` through `transport` and stores it as the
/// snapshot of its ecosystem inside `directory`.
///
/// The directory must exist. The feed and its sidecar are written to
/// temporary files in it; the feed is re-read and its digest checked before
/// it is renamed over the previous snapshot, then the sidecar is renamed. A
/// failure before that point leaves the previous snapshot untouched.
pub fn fetch_snapshot(
    transport: &dyn FeedTransport,
    request: &SnapshotRequest,
    directory: &Path,
    retrieved_at_unix: i64,
    limits: &FeedLimits,
) -> Result<StoredSnapshot, AdvisorySnapshotError> {
    let archive = transport
        .get(request)
        .map_err(AdvisorySnapshotError::Transport)?;
    if archive.len() > MAX_ARCHIVE_BYTES {
        return Err(AdvisorySnapshotError::Transport(format!(
            "the archive has {} bytes, above the limit of {MAX_ARCHIVE_BYTES}",
            archive.len()
        )));
    }
    let (feed, records) = feed_from_archive(&archive, limits)?;
    let retrieved_at = chrono::DateTime::from_timestamp(retrieved_at_unix, 0)
        .ok_or_else(|| {
            AdvisorySnapshotError::Store("the retrieval time is out of range".to_string())
        })?
        .to_rfc3339();
    let meta = SnapshotMeta {
        ecosystem: request.ecosystem().to_string(),
        source_url: request.url().to_string(),
        digest: digest_of(&feed),
        bytes: feed.len(),
        records,
        retrieved_at_unix,
        retrieved_at,
    };
    let meta_bytes = serde_json::to_vec_pretty(&meta)
        .map_err(|error| AdvisorySnapshotError::Store(error.to_string()))?;
    let paths = SnapshotPaths::in_directory(directory, request.ecosystem());
    store(&paths, &feed, &meta, &meta_bytes)?;
    Ok(StoredSnapshot { paths, meta })
}

fn store(
    paths: &SnapshotPaths,
    feed: &[u8],
    meta: &SnapshotMeta,
    meta_bytes: &[u8],
) -> Result<(), AdvisorySnapshotError> {
    let fail = |what: &str, error: std::io::Error| {
        AdvisorySnapshotError::Store(format!("{what}: {error}"))
    };
    let directory = paths.feed.parent().unwrap_or_else(|| Path::new("."));
    let mut feed_tmp = tempfile::NamedTempFile::new_in(directory).map_err(|e| fail("temp", e))?;
    feed_tmp.write_all(feed).map_err(|e| fail("write", e))?;
    feed_tmp.as_file().sync_all().map_err(|e| fail("sync", e))?;
    let written = fs::read(feed_tmp.path()).map_err(|e| fail("re-read", e))?;
    if digest_of(&written) != meta.digest {
        return Err(AdvisorySnapshotError::Store(
            "the written file does not match its digest".to_string(),
        ));
    }
    let mut meta_tmp = tempfile::NamedTempFile::new_in(directory).map_err(|e| fail("temp", e))?;
    meta_tmp
        .write_all(meta_bytes)
        .map_err(|e| fail("write", e))?;
    meta_tmp.as_file().sync_all().map_err(|e| fail("sync", e))?;
    feed_tmp
        .persist(&paths.feed)
        .map_err(|e| fail("replace feed", e.error))?;
    meta_tmp
        .persist(&paths.meta)
        .map_err(|e| fail("replace sidecar", e.error))?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
