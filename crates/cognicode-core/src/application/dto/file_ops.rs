//! File Operations DTOs - Transport-neutral types for file operations
//!
//! These DTOs decouple the application layer from the MCP protocol.

use serde::{Deserialize, Serialize};
use std::str::FromStr;

// Import shared types from common.rs
use super::common::{ContentMatch, EditValidation, FileEdit, FileMetadata};

// ============================================================================
// Read File
// ============================================================================

/// Read mode for file content
///
/// The modes travel in lowercase, and that is the spelling this type uses
/// everywhere: `serde` names the variants after the Rust ones, so the
/// renaming is what makes `Raw` travel as `raw` — the word the published
/// schema names and the word `Display` and `FromStr` already speak.
#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ReadMode {
    #[default]
    Raw,
    Outline,
    Symbols,
    Compressed,
}

impl std::fmt::Display for ReadMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadMode::Raw => write!(f, "raw"),
            ReadMode::Outline => write!(f, "outline"),
            ReadMode::Symbols => write!(f, "symbols"),
            ReadMode::Compressed => write!(f, "compressed"),
        }
    }
}

impl FromStr for ReadMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "raw" => Ok(ReadMode::Raw),
            "outline" => Ok(ReadMode::Outline),
            "symbols" => Ok(ReadMode::Symbols),
            "compressed" => Ok(ReadMode::Compressed),
            _ => Err(format!("Unknown read mode: {}", s)),
        }
    }
}

/// Request for reading a file
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReadFileRequest {
    pub path: String,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
    #[serde(default)]
    pub mode: Option<ReadMode>,
    #[serde(default)]
    pub chunk_size: Option<usize>,
    #[serde(default)]
    pub continuation_token: Option<String>,
}

impl ReadFileRequest {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            start_line: None,
            end_line: None,
            mode: None,
            chunk_size: None,
            continuation_token: None,
        }
    }
}

/// Result of reading a file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadFileResult {
    pub content: String,
    pub total_lines: u32,
    pub truncated: bool,
    pub metadata: FileMetadata,
    pub mode: String,
    pub start_line: u32,
    pub end_line: u32,
    pub has_more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_chunk_size: Option<usize>,
    /// The digest of the whole file, as it was when it was read.
    ///
    /// This is the version the caller can declare back when it writes, so that
    /// a write that was prepared against another version is refused instead of
    /// overwriting somebody else's work. It names the whole file, not the
    /// piece that was returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
}

// ============================================================================
// Write File
// ============================================================================

/// Request for writing a file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteFileRequest {
    pub path: String,
    pub content: String,
    #[serde(default)]
    pub create_dirs: Option<bool>,
    /// The digest of the content the caller read, when the caller declares
    /// it. If the destination no longer holds that content, the write is
    /// refused instead of replacing somebody else's work.
    #[serde(default)]
    pub expected_content_hash: Option<String>,
}

impl WriteFileRequest {
    pub fn new(path: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            content: content.into(),
            create_dirs: None,
            expected_content_hash: None,
        }
    }
}

/// Result of writing a file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteFileResult {
    pub bytes_written: u64,
    pub metadata: FileMetadata,
}

// ============================================================================
// Edit File
// ============================================================================

/// Request for editing a file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditFileRequest {
    pub path: String,
    pub edits: Vec<FileEdit>,
    /// The digest of the content the caller read, when the caller declares
    /// it. If the destination no longer holds that content, the edit is
    /// refused instead of replacing somebody else's work.
    #[serde(default)]
    pub expected_content_hash: Option<String>,
}

impl EditFileRequest {
    pub fn new(path: impl Into<String>, edits: Vec<FileEdit>) -> Self {
        Self {
            path: path.into(),
            edits,
            expected_content_hash: None,
        }
    }
}

/// Result of editing a file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditFileResult {
    pub applied: bool,
    pub validation: EditValidation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub bytes_changed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

// ============================================================================
// Search Content
// ============================================================================

/// Request for searching file content.
///
/// Each page walks the search tree and reads the files it has to match in.
/// The revision that binds a cursor to a tree is computed from the metadata
/// of the files, so no file is read a second time for it, and a page that
/// publishes no cursor computes no revision at all. Reads within a search
/// are sequential; concurrent requests can multiply this cost. Revision
/// checks detect changes between their observations but do not provide an
/// atomic filesystem snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchContentRequest {
    pub pattern: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub file_glob: Option<String>,
    #[serde(default)]
    pub regex: Option<bool>,
    #[serde(default)]
    pub case_insensitive: Option<bool>,
    #[serde(default)]
    pub max_results: Option<usize>,
    #[serde(default)]
    pub context_lines: Option<u32>,
    /// Opaque continuation returned by a previous page. Reuse it unchanged with
    /// the same search definition; a changed definition or content-sensitive
    /// tree revision is rejected. Cannot be combined with `offset`.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Number of matches to skip in deterministic path, line and column order
    /// when starting without a cursor. Unlike a cursor, an offset does not
    /// bind the request to an earlier tree revision. Cannot be combined with
    /// `cursor`.
    #[serde(default)]
    pub offset: Option<usize>,
}

impl SearchContentRequest {
    pub fn new(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            path: None,
            file_glob: None,
            regex: None,
            case_insensitive: None,
            max_results: None,
            context_lines: None,
            cursor: None,
            offset: None,
        }
    }
}

/// Result of searching content
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchContentResult {
    pub matches: Vec<ContentMatch>,
    pub total: usize,
    pub files_scanned: usize,
    /// The entries the search could not read: a file it could not open and
    /// a directory it could not list. A file that opens and is not text is
    /// not here: like one with a binary extension, it has nothing to search.
    /// Empty when the search read everything it reached, and then absent
    /// from the serialized result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<super::UnreadEntry>,
    /// What the text index did for this search; absent when the service has
    /// no text index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_index: Option<TextIndexReport>,
    /// Opaque continuation for the next page in path, line and column order.
    /// It binds the search definition and content-sensitive tree revision;
    /// continuation is rejected if either changes. Absent if no results remain
    /// or a reliable continuation cannot be produced; its absence does not by
    /// itself imply complete tree coverage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// What a text index did for one content search.
///
/// The index only decides which files are read; whatever it decides, every
/// match in the answer was verified against the file as it was read during
/// the search. The counters say how much of the tree was read and how much
/// was not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextIndexReport {
    /// The version of the tokenizer the index was built with. An index of
    /// another version is not read by this one.
    pub tokenizer_version: u32,
    /// Whether the index narrowed this search. When it did not, every file
    /// was read, exactly as without an index, and `reason` says why.
    pub used: bool,
    /// Why the index could not narrow the search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Files the index named as possible matches, which were read and
    /// verified.
    pub candidates: usize,
    /// Files the index vouched for and the search did not read.
    pub skipped: usize,
    /// Files the index could not vouch for (new or changed), which were read
    /// and indexed.
    pub indexed_now: usize,
    /// Files read without the index: ones kept out of it by the exclusion
    /// policy or by size, and ones changed too recently to vouch for.
    pub read_directly: usize,
}

// ============================================================================
// List Files
// ============================================================================

/// Request for listing files
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ListFilesRequest {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub glob: Option<String>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub recursive: Option<bool>,
    #[serde(default)]
    pub max_depth: Option<usize>,
}

// ============================================================================
// Retrieve and Verify
// ============================================================================

/// Verification status for a matched file
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum VerificationStatus {
    Verified,
    Rejected,
    Skipped,
}

/// Request for retrieve_and_verify operation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrieveAndVerifyRequest {
    /// Search query string (required)
    pub query: String,
    /// Language filter (reserved, defaults to "rust")
    #[serde(default = "default_rv_language")]
    pub language: String,
    /// Maximum number of results (default: 20)
    #[serde(default = "default_rv_max_results")]
    pub max_results: u32,
    /// Whether to verify via rustc (default: true)
    #[serde(default = "default_rv_verify")]
    pub verify: bool,
}

fn default_rv_language() -> String {
    "rust".to_string()
}

fn default_rv_max_results() -> u32 {
    20
}

fn default_rv_verify() -> bool {
    true
}

/// A single verified match DTO
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifiedMatchDto {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub matched_text: String,
    pub context: Vec<String>,
    pub status: VerificationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_snippet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Result of retrieve_and_verify operation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrieveAndVerifyResult {
    pub results: Vec<VerifiedMatchDto>,
    pub total: u32,
    pub verified_count: u32,
    pub rejected_count: u32,
    pub skipped_count: u32,
    /// The entries the retrieval could not read, the ones its search
    /// reported. Empty when it read everything it reached, and then absent
    /// from the serialized result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<super::UnreadEntry>,
}
