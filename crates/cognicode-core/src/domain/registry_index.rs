//! Defensive reading of a registry index snapshot.
//!
//! Neither a lockfile nor an OSV record says whether a locked release was
//! yanked; the registry index does. The operator supplies a snapshot of it as
//! a file. It is untrusted input read as data: bounded in size, never
//! fetched, and an entry it cannot read is remembered as unreadable instead
//! of being skipped, so the package it names is `unknown` and never "not
//! yanked".
//!
//! The accepted shapes are an array of index entries and an object
//! `{"generated": <RFC 3339>, "versions": [...]}`. An entry is an object of
//! the registry index line format with a string `name`, a string `vers` and a
//! boolean `yanked`; other keys are ignored. `generated` states when the
//! snapshot was taken and is what freshness is judged against.

use serde_json::Value;
use std::collections::BTreeMap;

use crate::domain::advisory_matching::{FeedError, canonical_crate_name};

/// The longest crate name or version string read, in bytes.
const MAX_TEXT: usize = 4_096;
/// The most entries a snapshot may carry.
pub const MAX_ENTRIES: usize = 5_000_000;

/// What a snapshot says about one crate version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryState {
    /// The index lists the version as yanked.
    Yanked,
    /// The index lists the version as not yanked.
    NotYanked,
    /// The index names the version but the entry cannot be read.
    Unreadable,
    /// The index lists the version more than once with different answers.
    Conflicting,
}

/// A snapshot read into what yanked lookup needs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedIndex {
    /// When the snapshot says it was generated: the text and epoch seconds.
    pub generated: Option<(String, i64)>,
    /// The state of each `(canonical crate name, version)`.
    pub entries: BTreeMap<(String, String), EntryState>,
    /// The entries the snapshot carries.
    pub entries_seen: usize,
    /// The entries that could not be read at all or not completely.
    pub entries_rejected: usize,
}

impl ParsedIndex {
    /// The state of a crate version, `None` when the snapshot has no entry.
    pub fn state_of(&self, name: &str, version: &str) -> Option<EntryState> {
        self.entries
            .get(&(canonical_crate_name(name), version.to_string()))
            .copied()
    }
}

fn clean(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| {
        !text.is_empty() && text.len() <= MAX_TEXT && !text.chars().any(char::is_control)
    })
}

fn record(parsed: &mut ParsedIndex, entry: &Value) {
    parsed.entries_seen += 1;
    let (Some(name), Some(version)) = (clean(entry.get("name")), clean(entry.get("vers"))) else {
        parsed.entries_rejected += 1;
        return;
    };
    let state = match entry.get("yanked") {
        Some(Value::Bool(true)) => EntryState::Yanked,
        Some(Value::Bool(false)) => EntryState::NotYanked,
        _ => {
            parsed.entries_rejected += 1;
            EntryState::Unreadable
        }
    };
    let key = (canonical_crate_name(name), version.to_string());
    let merged = merge(parsed.entries.get(&key).copied(), state);
    parsed.entries.insert(key, merged);
}

/// Two readings of one version: equal readings agree, an unreadable one makes
/// the whole unreadable, and different answers are a conflict.
fn merge(previous: Option<EntryState>, state: EntryState) -> EntryState {
    match (previous, state) {
        (None, state) => state,
        (Some(previous), state) if previous == state => state,
        (Some(EntryState::Unreadable), _) | (_, EntryState::Unreadable) => EntryState::Unreadable,
        _ => EntryState::Conflicting,
    }
}

fn generated_of(value: &Value) -> Result<Option<(String, i64)>, FeedError> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => chrono::DateTime::parse_from_rfc3339(text)
            .map(|parsed| Some((text.clone(), parsed.timestamp())))
            .map_err(|_| FeedError::UnrecognisedShape),
        _ => Err(FeedError::UnrecognisedShape),
    }
}

/// Reads `bytes` as a registry index snapshot, bounded by `max_bytes`.
///
/// A snapshot that cannot be read at all is a [`FeedError`]; an entry that
/// cannot be read is kept as [`EntryState::Unreadable`] and counted.
pub fn parse_index(bytes: &[u8], max_bytes: usize) -> Result<ParsedIndex, FeedError> {
    if bytes.len() > max_bytes {
        return Err(FeedError::TooLarge {
            bytes: bytes.len(),
            limit: max_bytes,
        });
    }
    let document: Value = serde_json::from_slice(bytes).map_err(|error| FeedError::Malformed {
        line: error.line(),
        column: error.column(),
    })?;
    let mut parsed = ParsedIndex::default();
    let entries = match &document {
        Value::Array(entries) => entries,
        Value::Object(object) => {
            if let Some(generated) = object.get("generated") {
                parsed.generated = generated_of(generated)?;
            }
            match object.get("versions") {
                Some(Value::Array(entries)) => entries,
                _ => return Err(FeedError::UnrecognisedShape),
            }
        }
        _ => return Err(FeedError::UnrecognisedShape),
    };
    if entries.len() > MAX_ENTRIES {
        return Err(FeedError::TooManyRecords { limit: MAX_ENTRIES });
    }
    for entry in entries {
        record(&mut parsed, entry);
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests;
