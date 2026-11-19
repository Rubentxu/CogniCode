//! File Operations Service - LLM-friendly file manipulation tools
//!
//! This service provides the core implementation for the 5 MCP file tools:
//! - read_file: Smart file reading with semantic modes
//! - write_file: Atomic file writes with workspace safety
//! - edit_file: String-replacement edits with tree-sitter validation
//! - search_content: Regex/literal search with .gitignore awareness
//! - list_files: Directory listing with .gitignore filtering
//!
//! Security: Path validation is delegated to InputValidator (single authority).
//!
//! Verification: Code verification is delegated to CodeVerifier trait.
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(
    clippy::len_zero,
    clippy::needless_borrows_for_generic_args,
    clippy::type_complexity,
    dead_code
)]

#[cfg(test)]
use crate::application::dto::VerificationStatus;
use crate::application::dto::{
    ContentMatch, EditFileRequest, EditFileResult, EditValidation, EditVerification, FileEntry,
    FileMetadata, ListFilesRequest, ListFilesResult, ReadFileRequest, ReadFileResult, ReadMode,
    SearchContentRequest, SearchContentResult, WriteFileRequest, WriteFileResult,
};
use crate::application::error::{AppError, AppResult};
use crate::application::ports::{PathPolicy, PathPolicyError, SyntaxAnalysis};
use crate::application::services::atomic_file_writer::AtomicFileWriter;
use crate::application::services::content_search::find_matches_in_content;
use crate::application::services::path_glob::path_matches_glob;
use crate::application::services::unread_entries::{
    budget_cut, declined_symlink, read_failure, walk_failure,
};
use crate::application::services::verification::Bound;
use crate::application::text_boundary::{floor_char_boundary, truncate_at_boundary};
use crate::domain::findings::sha256_hex;
use crate::domain::traits::code_verifier::CodeVerifier;
use crate::domain::value_objects::SymbolKind;
use crate::domain::value_objects::file_time::measured_seconds;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ignore::WalkBuilder;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// The retrieval of the candidates and their verification, with the budget
/// that bounds them.
mod retrieval;

/// The digest of the content the destination holds, if it holds any.
///
/// The digest is the one the whole product uses for content identity, so a
/// caller that read a file through any interface can name the version it
/// read without having to learn a second way of hashing.
fn current_content_hash(path: &Path) -> Option<String> {
    fs::read(path).ok().map(|bytes| sha256_hex(&bytes))
}

/// Whether two digests name the same version.
///
/// The comparison is not constant-time on purpose: the digest is not a
/// secret, it is how two parties say "we are looking at the same version".
fn same_version(expected: &str, actual: &str) -> bool {
    expected.eq_ignore_ascii_case(actual)
}

/// Refuses the request when the declared version is not the current one.
fn refuse_if_version_differs(declared: &str, actual: &str) -> AppResult<()> {
    if same_version(declared, actual) {
        return Ok(());
    }
    Err(AppError::InvalidParameter(format!(
        "The file is not the version the caller read: declared {declared}, found {actual}"
    )))
}

/// Checks that the destination is still the version the caller read.
///
/// `original` is the content this call read, when it read one; `declared`
/// is the version the caller says it read, when it says one. Either one is
/// enough to catch a file that changed underneath the request, and the
/// check happens before the content is published, not only at the start.
fn refuse_if_changed(path: &Path, original: Option<&str>, declared: Option<&str>) -> AppResult<()> {
    if declared.is_none() && original.is_none() {
        return Ok(());
    }
    let current = current_content_hash(path);
    if let Some(declared) = declared {
        let Some(current) = current.as_deref() else {
            return Err(AppError::InvalidParameter(
                "The file does not exist, so the declared version cannot match".to_string(),
            ));
        };
        return refuse_if_version_differs(declared, current);
    }
    if let (Some(original), Some(current)) = (original, current.as_deref()) {
        let original_digest = sha256_hex(original.as_bytes());
        if !same_version(&original_digest, current) {
            return Err(AppError::InvalidParameter(
                "The file changed while the request was being prepared".to_string(),
            ));
        }
    }
    Ok(())
}

/// Continuation token for chunked file reading
#[derive(Serialize, Deserialize)]
struct ContinuationToken {
    path: String,
    offset: usize,
    /// Bytes-per-chunk (legacy) OR page size in lines (H4.1 paginated mode).
    /// The semantics depend on `mode`.
    chunk_size: usize,
    /// H4.1 — discriminates between byte-chunked and line-paginated tokens.
    /// `Chunked`  (legacy): chunk_size is bytes; read_file_chunk consumes it.
    /// `Paginated` (H4.1+): chunk_size is the *line page size* (e.g. 500); the
    ///   receiver uses it to compute the next page's end_line on top of `offset`.
    /// Missing in JSON → `Chunked` (backward-compatible with any token issued
    /// before H4.1).
    #[serde(default, rename = "mode")]
    mode: ContinuationMode,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
enum ContinuationMode {
    #[default]
    Chunked,
    Paginated,
}

/// Encodes a continuation token to base64
fn encode_token(path: &str, offset: usize, chunk_size: usize) -> String {
    encode_token_with_mode(path, offset, chunk_size, ContinuationMode::Chunked)
}

/// H4.1 — same as `encode_token` but tags the token as paginated (line-based).
fn encode_paginated_token(path: &str, offset: usize, page_lines: usize) -> String {
    encode_token_with_mode(path, offset, page_lines, ContinuationMode::Paginated)
}

fn encode_token_with_mode(
    path: &str,
    offset: usize,
    chunk_size: usize,
    mode: ContinuationMode,
) -> String {
    let token = ContinuationToken {
        path: path.to_string(),
        offset,
        chunk_size,
        mode,
    };
    BASE64.encode(serde_json::to_vec(&token).unwrap_or_default())
}

/// Decodes a continuation token from base64
fn decode_token(token: &str) -> Option<ContinuationToken> {
    let bytes = BASE64.decode(token).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// H4.1 — returns the byte offset where 1-based line `n` begins.
///
/// If `n <= 1`, returns 0. If `n > total_lines`, returns `content.len()`.
/// The result points to the FIRST byte of the line (i.e. the byte right after
/// the `\n` that terminated line `n-1`, or 0 if `n == 1`).
fn byte_offset_of_line(content: &str, n: u32) -> usize {
    if n <= 1 {
        return 0;
    }
    let target = n;
    let mut current: u32 = 1;
    for (offset, ch) in content.char_indices() {
        if ch == '\n' {
            current += 1;
            if current == target {
                return offset + 1;
            }
        }
    }
    content.len()
}

/// H4.2 — Maximum allowed `chunk_size` (bytes) in a continuation token.
///
/// Bounds at 16 MiB — large enough for any reasonable pagination request
/// but small enough to keep a malformed token from triggering a multi-GiB
/// read. Tokens above this limit are rejected.
const MAX_TOKEN_CHUNK_BYTES: usize = 16 * 1024 * 1024;

/// H4.2 — Maximum allowed `offset` (bytes) in a continuation token.
///
/// Bounds at 256 MiB. Beyond this, the token is almost certainly corrupted
/// or adversarial; rejecting it before touching disk is the safe default.
const MAX_TOKEN_OFFSET_BYTES: usize = 256 * 1024 * 1024;

/// H4.2 — Validate a continuation token before it is used to read any file.
///
/// Rules:
///   - `offset` and `chunk_size` are within sane bounds.
///   - The token's `path` resolves to the same canonical file as `requested_path`.
///   - The token's path is inside the current `workspace_root`.
///   - If the token encodes `mode = Paginated`, the receiver is honoring a
///     paginated continuation (we do not silently reinterpret it as Chunked,
///     nor vice versa). The `mode` field is therefore already enforced via the
///     `ContinuationToken.mode` enum type — but the fact that this function
///     exists on the read path documents the contract.
///
/// On any mismatch, returns `AppError::InvalidParameter(...)` — the MCP layer
/// converts this to a structured JSON-RPC error, not a panic or a silent retry.
impl FileOperationsService {
    fn validate_token_binding(
        token: &ContinuationToken,
        requested_path: &str,
        workspace_root: &str,
    ) -> AppResult<()> {
        if token.offset > MAX_TOKEN_OFFSET_BYTES {
            return Err(AppError::InvalidParameter(format!(
                "Continuation token offset {} exceeds maximum {}",
                token.offset, MAX_TOKEN_OFFSET_BYTES
            )));
        }
        if token.chunk_size > MAX_TOKEN_CHUNK_BYTES {
            return Err(AppError::InvalidParameter(format!(
                "Continuation token chunk_size {} exceeds maximum {}",
                token.chunk_size, MAX_TOKEN_CHUNK_BYTES
            )));
        }

        // The token's path is whatever the encoder wrote; we canonicalize both
        // sides and compare. If the canonicalized forms differ, the token was
        // either issued for a different file or under a different workspace
        // (e.g. via symlink resolution). Either way: reject.
        let canonical_requested = canonicalize_for_compare(requested_path);
        let canonical_token = canonicalize_for_compare(&token.path);

        if canonical_token != canonical_requested {
            return Err(AppError::InvalidParameter(format!(
                "Continuation token path does not match the requested file: token={:?}, requested={:?}",
                token.path, requested_path
            )));
        }

        // Workspace boundary check: the token's path must lie under the active
        // workspace root. (validate_path already did this for the request, but
        // we re-check defensively in case the token was created in a different
        // workspace root at issuance time.)
        let canonical_root = canonicalize_for_compare(workspace_root);
        if !canonical_root.is_empty() && !canonical_requested.starts_with(&canonical_root) {
            return Err(AppError::InvalidParameter(format!(
                "Continuation token is outside the current workspace: path={:?}, workspace={:?}",
                requested_path, workspace_root
            )));
        }

        // Mode is preserved in the enum type itself. `Paginated` tokens carry
        // chunk_size as a line-page hint; `Chunked` tokens carry bytes. The
        // receiver path already branches on `ct.mode` (see read_file), so the
        // contract that Paginated is not reinterpreted as Chunked (and vice
        // versa) holds at the type level.

        Ok(())
    }
}

/// H4.2 — Canonicalize a path for comparison. Returns an empty string for
/// non-existent or unreadable paths so the comparison fails closed.
fn canonicalize_for_compare(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// FileOperationsService - Handles all file manipulation operations
///
/// This service provides safe, workspace-scoped file operations with:
/// - Path validation delegated to InputValidator (single authority)
/// - .gitignore-aware search and listing
/// - Tree-sitter syntax validation for edits
/// - Support for multiple read modes (raw, outline, symbols, compressed)
/// - Code verification delegated to CodeVerifier trait
///
/// Clonable because a published route that moves its work off the runtime
/// has to own the service it moves: the closure that carries the work
/// outlives the borrow of `&self`, and the ports it holds are shared
/// (`Arc`), so a clone is another handle to the same collaborators.
#[derive(Clone)]
pub struct FileOperationsService {
    /// Workspace root for fallback path resolution
    workspace_root: String,

    /// Path-safety policy port (ST-01): the application owns the contract;
    /// the MCP security layer implements it.
    path_policy: Arc<dyn PathPolicy>,

    /// Syntax-analysis port (ST-01): parsing, symbol extraction and
    /// cleanliness probes behind a language-keyed seam.
    syntax: Arc<dyn SyntaxAnalysis>,

    /// Code verifier for retrieve_and_verify operations (ISP-segregated)
    code_verifier: Arc<dyn CodeVerifier>,
}

impl FileOperationsService {
    /// Creates a new FileOperationsService from injected ports (ST-01).
    ///
    /// `path_policy` is the single authority for path security validation
    /// (implemented by the MCP `InputValidator` outside this layer).
    /// `code_verifier` handles compilation-based code verification.
    /// `syntax` owns parsing, symbol extraction and cleanliness probes.
    ///
    /// The constructor assembles nothing concrete itself: wiring belongs
    /// to the composition root (see ST-02).
    pub fn new(
        workspace_root: impl Into<String>,
        path_policy: Arc<dyn PathPolicy>,
        code_verifier: Arc<dyn CodeVerifier>,
        syntax: Arc<dyn SyntaxAnalysis>,
    ) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            path_policy,
            code_verifier,
            syntax,
        }
    }

    /// Validates that a path is within the workspace and safe.
    ///
    /// Delegates to the [`PathPolicy`] port for security checks:
    /// - Path traversal detection
    /// - Null byte detection
    /// - Path depth validation
    /// - Symlink detection
    /// - Workspace boundary enforcement
    ///
    /// Returns the canonical path as a string on success.
    fn validate_path(&self, path: &str) -> AppResult<String> {
        let requested = Path::new(path);

        // Resolve to absolute path for the canonical phase.
        let root = Path::new(&self.workspace_root);
        let resolved = if requested.is_absolute() {
            requested.to_path_buf()
        } else {
            root.join(requested)
        };

        self.validate_resolved_path(&resolved)
    }

    /// The canonical phase of the judgment: the path is there, or its parent
    /// is, and it resolves inside the workspace once symlinks are followed.
    ///
    /// The path arrives already resolved. This is the phase that runs once
    /// the directories exist, so it can answer with the canonical form.
    fn validate_resolved_path(&self, resolved: &Path) -> AppResult<String> {
        // Delegate security validation to the PathPolicy port
        self.path_policy
            .validate_path(resolved)
            .map_err(Self::policy_error)?;

        // Canonicalize to get the real path
        let canonical = if resolved.exists() {
            std::fs::canonicalize(resolved)
        } else if let Some(parent) = resolved.parent() {
            parent
                .canonicalize()
                .map(|p| p.join(resolved.file_name().unwrap_or_default()))
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Cannot resolve path",
            ))
        }
        .map_err(|e| AppError::InvalidParameter(format!("Failed to resolve path: {}", e)))?;

        Ok(canonical.to_string_lossy().to_string())
    }

    /// The port's error, in the vocabulary this service reports.
    fn policy_error(error: PathPolicyError) -> AppError {
        match error {
            PathPolicyError::PathTraversalAttempt { path } => {
                AppError::InvalidParameter(format!("Path traversal attempt detected: {}", path))
            }
            PathPolicyError::PathNotAccessible { path } => {
                AppError::InvalidParameter(format!("Path not accessible: {}", path))
            }
            PathPolicyError::PathOutsideWorkspace => {
                AppError::InvalidParameter("Path outside workspace".to_string())
            }
            PathPolicyError::PathTooDeep { depth, max } => AppError::InvalidParameter(format!(
                "Path too deep: {} components (max: {})",
                depth, max
            )),
            PathPolicyError::InvalidPathCharacters { path } => {
                AppError::InvalidParameter(format!("Invalid characters in path: {}", path))
            }
            PathPolicyError::SymlinkDetected { path } => {
                AppError::InvalidParameter(format!("Symlink detected in path: {}", path))
            }
        }
    }

    /// Reads a file from disk with optional line range and mode
    ///
    /// Modes:
    /// - `raw`: Returns file content as-is with line numbers, respects start_line/end_line
    /// - `outline`: Returns hierarchical structure of the file (functions, classes, etc.)
    /// - `symbols`: Extracts function/class signatures only (name, kind, line, signature)
    /// - `compressed`: Summarizes content to reduce tokens for large files
    ///
    /// Chunked Reading (raw mode only):
    /// - If continuation_token is provided, decode it to resume from offset
    /// - If chunk_size is provided, read that many bytes (extend to line boundary)
    /// - has_more and next_token indicate if there's more content
    pub fn read_file(&self, input: ReadFileRequest) -> AppResult<ReadFileResult> {
        // Reject empty path
        if input.path.trim().is_empty() || input.path == "." {
            return Err(AppError::InvalidParameter(
                "Empty path not allowed".to_string(),
            ));
        }

        let validated_path = self.validate_path(&input.path)?;

        // Check for binary file
        if Self::is_binary_file(Path::new(&validated_path)) {
            return Err(AppError::InvalidParameter(
                "Cannot read binary file in text mode".to_string(),
            ));
        }

        let mode = input.mode.unwrap_or(ReadMode::Raw);

        // H4.2 — Validate continuation token binding BEFORE any decoding.
        //
        // A continuation token encodes (path, offset, chunk_size, mode). The token's
        // path must match the canonicalized requested path; otherwise a token issued
        // for file A would be silently accepted by file B (read at file B's offset
        // 0 = its own first byte), leaking state across files. Same for cross-workspace
        // tokens: a token issued under workspace W1 must not be honored under W2.
        //
        // We also enforce sane bounds on offset/chunk_size to keep malformed tokens
        // from causing pathological reads.
        if let Some(ref token) = input.continuation_token {
            let ct = decode_token(token).ok_or_else(|| {
                AppError::InvalidParameter("Invalid continuation token".to_string())
            })?;
            Self::validate_token_binding(&ct, &validated_path, &self.workspace_root)?;
        }
        let metadata = self.build_file_metadata(&validated_path)?;
        // The digest is taken from the same read that counts the lines, and
        // that happens before the content is read. If the file changes in
        // between, the digest still names the older version, so a write that
        // declares it is refused rather than accepted over newer content.
        let (total_lines, content_hash) = self.count_lines_and_hash(&validated_path)?;

        // Handle different modes using static enum dispatch
        let (content, start_line, end_line, has_more, next_token, suggested_chunk_size) = match mode
        {
            ReadMode::Outline | ReadMode::Symbols | ReadMode::Compressed => {
                // Non-raw modes ignore chunk_size and continuation_token
                let content = match mode {
                    ReadMode::Outline => self.read_file_outline(&validated_path, &input)?,
                    ReadMode::Symbols => self.read_file_symbols(&validated_path, &input)?,
                    ReadMode::Compressed => self.read_file_compressed(&validated_path, &input)?,
                    ReadMode::Raw => unreachable!(),
                };
                let start = input.start_line.unwrap_or(1);
                let end = input.end_line.unwrap_or(total_lines);
                (content, start, end, false, None, None)
            }
            ReadMode::Raw => {
                // Raw mode with optional chunked reading
                let file_size = metadata.size as usize;
                let is_large_file = file_size > 1_000_000; // 1MB threshold

                // H4.1 — Maximum lines per default page (only applies when the caller
                // did NOT pass an explicit end_line). The old code used `.min(500)` and
                // reported end_line=500 even for files shorter than 500 lines, breaking
                // the contract on `end_line`. The fix distinguishes four cases:
                //   1. explicit `end_line`                       → honor it.
                //   2. no `end_line`, no `chunk_size`            → default page = DEFAULT_PAGE_LINES,
                //                                                  truncated if the file is larger.
                //   3. `chunk_size > 0`                          → byte-chunked read.
                //   4. `continuation_token` present              → resume (Paginated or Chunked).
                const DEFAULT_PAGE_LINES: u32 = 500;

                // Decode continuation token (if any) and route to the right path.
                let decoded_token: Option<ContinuationToken> = input
                    .continuation_token
                    .as_ref()
                    .map(|t| {
                        decode_token(t).ok_or_else(|| {
                            AppError::InvalidParameter("Invalid continuation token".to_string())
                        })
                    })
                    .transpose()?;

                let start = input.start_line.unwrap_or(1);
                let requested_chunk_size = input.chunk_size.unwrap_or(0);

                let (content, page_start, page_end, page_more, page_token) =
                    match (&decoded_token, requested_chunk_size) {
                        // ── Path 4a: paginated continuation — line-paginated, page = chunk_size lines.
                        (Some(ct), _) if ct.mode == ContinuationMode::Paginated => {
                            let page_lines = ct.chunk_size.max(1) as u32;
                            // The token's offset is the byte offset of the line we left off at.
                            let resume_start_line = self
                                .line_at_offset(&validated_path, ct.offset)
                                .unwrap_or(start);
                            let resume_end_line = resume_start_line
                                .saturating_add(page_lines - 1)
                                .min(total_lines);
                            let content = self.read_file_range(
                                &validated_path,
                                resume_start_line,
                                resume_end_line,
                            )?;
                            let has_more = resume_end_line < total_lines;
                            let next_token = if has_more {
                                let next_offset = self
                                    .read_file_raw_at_line(&validated_path, resume_end_line + 1)?;
                                Some(encode_paginated_token(
                                    &validated_path,
                                    next_offset,
                                    page_lines as usize,
                                ))
                            } else {
                                None
                            };
                            (
                                content,
                                resume_start_line,
                                resume_end_line,
                                has_more,
                                next_token,
                            )
                        }
                        // ── Path 3: byte-chunked read (legacy semantics preserved).
                        (None, cs) if cs > 0 => {
                            let offset = if start <= 1 {
                                0
                            } else {
                                self.read_file_raw_at_line(&validated_path, start)?
                            };
                            let (chunk, new_offset, reached_end) =
                                self.read_file_chunk(&validated_path, offset, cs)?;
                            let has_more = !reached_end;
                            let next_token = if has_more {
                                Some(encode_token(&validated_path, new_offset, cs))
                            } else {
                                None
                            };
                            let lines_in_chunk: Vec<&str> = chunk.lines().collect();
                            let chunk_start_line = if offset == 0 {
                                1
                            } else {
                                let content = fs::read_to_string(&validated_path).map_err(|e| {
                                    AppError::InvalidParameter(format!(
                                        "Failed to read file: {}",
                                        e
                                    ))
                                })?;
                                content
                                    .get(..floor_char_boundary(&content, offset))
                                    .unwrap_or_default()
                                    .lines()
                                    .count() as u32
                                    + 1
                            };
                            let chunk_end_line = chunk_start_line + lines_in_chunk.len() as u32 - 1;
                            (
                                chunk,
                                chunk_start_line,
                                chunk_end_line,
                                has_more,
                                next_token,
                            )
                        }
                        // ── Path 4b: byte-chunked continuation (legacy tokens issued before H4.1).
                        (Some(ct), _) if ct.mode == ContinuationMode::Chunked => {
                            let (chunk, new_offset, reached_end) =
                                self.read_file_chunk(&validated_path, ct.offset, ct.chunk_size)?;
                            let has_more = !reached_end;
                            let next_token = if has_more {
                                Some(encode_token(&validated_path, new_offset, ct.chunk_size))
                            } else {
                                None
                            };
                            let lines_in_chunk: Vec<&str> = chunk.lines().collect();
                            let chunk_start_line = if ct.offset == 0 {
                                1
                            } else {
                                let content = fs::read_to_string(&validated_path).map_err(|e| {
                                    AppError::InvalidParameter(format!(
                                        "Failed to read file: {}",
                                        e
                                    ))
                                })?;
                                content
                                    .get(..floor_char_boundary(&content, ct.offset))
                                    .unwrap_or_default()
                                    .lines()
                                    .count() as u32
                                    + 1
                            };
                            let chunk_end_line = chunk_start_line + lines_in_chunk.len() as u32 - 1;
                            (
                                chunk,
                                chunk_start_line,
                                chunk_end_line,
                                has_more,
                                next_token,
                            )
                        }
                        // ── Path 1+2: no chunk_size, no continuation (or chunk_size=0).
                        // Honors explicit end_line if present (case 1), else default page (case 2).
                        (None, _) => {
                            let end = match input.end_line {
                                Some(explicit) => explicit.min(total_lines),
                                None => {
                                    let requested = start.saturating_add(DEFAULT_PAGE_LINES - 1);
                                    requested.min(total_lines)
                                }
                            };
                            let content = self.read_file_range(&validated_path, start, end)?;

                            let (has_more, next_token) = match input.end_line {
                                // Explicit range: caller asked for that exact slice.
                                // Reaching EOF is part of honoring it; no continuation.
                                Some(_) => (false, None),
                                // Default page: emit paginated continuation when there is more.
                                None => {
                                    if end < total_lines {
                                        let next_offset =
                                            self.read_file_raw_at_line(&validated_path, end + 1)?;
                                        (
                                            true,
                                            Some(encode_paginated_token(
                                                &validated_path,
                                                next_offset,
                                                DEFAULT_PAGE_LINES as usize,
                                            )),
                                        )
                                    } else {
                                        (false, None)
                                    }
                                }
                            };
                            (content, start, end, has_more, next_token)
                        }
                        // ── Wildcard: unreachable in practice because all (Some(_), _) cases
                        // are covered by guards above; the explicit branch documents that.
                        (Some(_), _) => {
                            // Fallback: treat as a paginated token with default page size.
                            let page_lines = DEFAULT_PAGE_LINES;
                            let resume_start_line = start;
                            let resume_end_line = resume_start_line
                                .saturating_add(page_lines - 1)
                                .min(total_lines);
                            let content = self.read_file_range(
                                &validated_path,
                                resume_start_line,
                                resume_end_line,
                            )?;
                            let has_more = resume_end_line < total_lines;
                            let next_token = if has_more {
                                let next_offset = self
                                    .read_file_raw_at_line(&validated_path, resume_end_line + 1)?;
                                Some(encode_paginated_token(
                                    &validated_path,
                                    next_offset,
                                    page_lines as usize,
                                ))
                            } else {
                                None
                            };
                            (
                                content,
                                resume_start_line,
                                resume_end_line,
                                has_more,
                                next_token,
                            )
                        }
                    };

                // Auto-suggest for large files in raw mode without chunk_size
                let auto_suggest = is_large_file
                    && requested_chunk_size == 0
                    && input.continuation_token.is_none()
                    && input.end_line.is_none();

                let suggested = if auto_suggest {
                    Some(65536) // 64KB suggested chunk size
                } else {
                    None
                };

                // The page declares the lines it brings, and those are the lines
                // it brings — not the ones the request asked for. A
                // continuation resumes where the previous page stopped, so the
                // first line of a continuation page is not the first line of
                // the file: publishing the request's start line there told the
                // client that a page starting at line 501 started at line 1.
                (
                    content,
                    page_start,
                    page_end,
                    page_more || auto_suggest,
                    page_token,
                    suggested,
                )
            }
        };

        // H4.1 — Truncation is now driven by whether the response reached the file's
        // last line (range-vs-total). The old byte-based flag (`content.len() > 100_000`)
        // conflated "large file" with "incomplete read" — a 200KB file in the middle of
        // a 1MB file is not truncated, it's just a partial page.
        //
        // Rule:
        //   - If the caller asked for an explicit `end_line`, that range was the request;
        //     truncated = false (we honored it; if end_line > total_lines the response
        //     just stops at EOF and that's the contract).
        //   - Otherwise (default page read), truncated = (end_line < total_lines).
        let truncated = match input.end_line {
            Some(_) => false,
            None => end_line < total_lines,
        };

        Ok(ReadFileResult {
            content,
            total_lines,
            truncated,
            metadata,
            mode: mode.to_string(),
            start_line,
            end_line,
            has_more,
            next_token,
            suggested_chunk_size,
            content_hash: Some(content_hash),
        })
    }

    /// Reads file in outline mode - returns hierarchical structure
    fn read_file_outline(&self, path: &str, input: &ReadFileRequest) -> AppResult<String> {
        let content = fs::read_to_string(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;

        let Some(lang_key) = Self::detect_language(path) else {
            // Fall back to raw content for unsupported languages
            let start = input.start_line.unwrap_or(1);
            let end = input.end_line.unwrap_or(u32::MAX);
            return self.read_file_range(path, start, end);
        };

        let symbols = self.syntax.find_all_symbols(&lang_key, &content)?;

        // Format as outline
        let mut outline = String::new();
        for symbol in symbols {
            let kind_str = match symbol.kind() {
                SymbolKind::Function => "function",
                SymbolKind::Class => "class",
                SymbolKind::Variable => "variable",
                _ => "unknown",
            };
            let location = symbol.location();
            outline.push_str(&format!(
                "{}:{}:{}:{}:{}\n",
                location.line(),
                location.column(),
                kind_str,
                symbol.name(),
                location.file()
            ));
        }

        Ok(outline)
    }

    /// Reads file in symbols mode - extracts function/class signatures only
    fn read_file_symbols(&self, path: &str, input: &ReadFileRequest) -> AppResult<String> {
        let content = fs::read_to_string(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;

        let Some(lang_key) = Self::detect_language(path) else {
            let start = input.start_line.unwrap_or(1);
            let end = input.end_line.unwrap_or(u32::MAX);
            return self.read_file_range(path, start, end);
        };

        let symbols = self.syntax.find_all_symbols(&lang_key, &content)?;

        // Format as compressed symbol list
        let mut symbols_output = String::new();
        for symbol in symbols {
            let kind_str = match symbol.kind() {
                SymbolKind::Function => "fn",
                SymbolKind::Class => "struct",
                SymbolKind::Variable => "let",
                _ => "???",
            };
            let location = symbol.location();
            symbols_output.push_str(&format!(
                "{} @ {}:{} in {}\n",
                kind_str,
                location.line(),
                location.column(),
                symbol.name()
            ));
        }

        Ok(symbols_output)
    }

    /// Reads file in compressed mode - summarizes content to reduce tokens
    /// Achieves ≤30% token efficiency by:
    /// - Stripping all comments (// and /* */)
    /// - Stripping doc comments (///, //!)
    /// - Removing blank/empty lines
    /// - Removing import/use statements
    /// - Showing only first/last N symbols with ellipsis for omitted
    /// - Using tree-sitter for signature extraction when available
    fn read_file_compressed(&self, path: &str, input: &ReadFileRequest) -> AppResult<String> {
        let content = fs::read_to_string(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;

        let lines: Vec<&str> = content.lines().collect();
        let _total_lines = lines.len();
        let start = (input.start_line.unwrap_or(1) as usize)
            .saturating_sub(1)
            .min(lines.len());
        let end = (input.end_line.unwrap_or(lines.len() as u32) as usize).min(lines.len());

        if start >= end {
            return Ok(String::new());
        }

        let lines_slice = &lines[start..end];

        // Try to use tree-sitter for better compression if language is supported
        if let Some(lang_key) = Self::detect_language(path) {
            // Use tree-sitter to extract symbols and compress (best effort:
            // unsupported or unparsable content falls through to plain text)
            if let Ok(symbols) = self
                .syntax
                .find_all_symbols(&lang_key, &lines_slice.join("\n"))
            {
                let mut compressed = String::new();
                let total_symbols = symbols.len();

                // Limit symbols shown to first 10 and last 5
                const MAX_SHOW_FIRST: usize = 10;
                const MAX_SHOW_LAST: usize = 5;

                compressed.push_str(&format!(
                    "// File: {} ({} lines, {} symbols)\n",
                    path,
                    lines_slice.len(),
                    total_symbols
                ));
                compressed.push_str("// SIGNATURES:\n");

                if total_symbols > MAX_SHOW_FIRST + MAX_SHOW_LAST {
                    // Show first N symbols
                    for symbol in symbols.iter().take(MAX_SHOW_FIRST) {
                        let kind_str = match symbol.kind() {
                            SymbolKind::Function => "fn",
                            SymbolKind::Class => "class",
                            SymbolKind::Struct => "struct",
                            SymbolKind::Enum => "enum",
                            SymbolKind::Trait => "trait",
                            SymbolKind::Method => "method",
                            SymbolKind::Module => "mod",
                            _ => "item",
                        };
                        let location = symbol.location();
                        compressed.push_str(&format!(
                            "// {:5} @ {}:{} - {}\n",
                            kind_str,
                            location.line(),
                            location.column(),
                            symbol.name()
                        ));
                    }

                    // Ellipsis for omitted symbols
                    compressed.push_str(&format!(
                        "// ... {} symbols omitted ...\n",
                        total_symbols - MAX_SHOW_FIRST - MAX_SHOW_LAST
                    ));

                    // Show last N symbols
                    for symbol in symbols.iter().skip(total_symbols - MAX_SHOW_LAST) {
                        let kind_str = match symbol.kind() {
                            SymbolKind::Function => "fn",
                            SymbolKind::Class => "class",
                            SymbolKind::Struct => "struct",
                            SymbolKind::Enum => "enum",
                            SymbolKind::Trait => "trait",
                            SymbolKind::Method => "method",
                            SymbolKind::Module => "mod",
                            _ => "item",
                        };
                        let location = symbol.location();
                        compressed.push_str(&format!(
                            "// {:5} @ {}:{} - {}\n",
                            kind_str,
                            location.line(),
                            location.column(),
                            symbol.name()
                        ));
                    }
                } else {
                    // Show all symbols if few enough
                    for symbol in symbols {
                        let kind_str = match symbol.kind() {
                            SymbolKind::Function => "fn",
                            SymbolKind::Class => "class",
                            SymbolKind::Struct => "struct",
                            SymbolKind::Enum => "enum",
                            SymbolKind::Trait => "trait",
                            SymbolKind::Method => "method",
                            SymbolKind::Module => "mod",
                            _ => "item",
                        };
                        let location = symbol.location();
                        compressed.push_str(&format!(
                            "// {:5} @ {}:{} - {}\n",
                            kind_str,
                            location.line(),
                            location.column(),
                            symbol.name()
                        ));
                    }
                }

                // Add body summary with compression info
                compressed.push_str("// BODY SUMMARY:\n");
                let body_summary = Self::compress_content_basic(&lines_slice.join("\n"), &lang_key);
                compressed.push_str(&body_summary);
                return Ok(compressed);
            }
        }

        // Fallback: basic compression without tree-sitter
        let lang_str = Self::detect_language(path).unwrap_or_default();
        Ok(Self::compress_content_basic(
            &lines_slice.join("\n"),
            &lang_str,
        ))
    }

    /// Basic content compression without tree-sitter
    fn compress_content_basic(content: &str, language: &str) -> String {
        let mut result = Vec::new();
        let mut in_block_comment = false;
        let mut blank_line_count = 0;

        for line in content.lines() {
            let trimmed = line.trim();

            // Handle block comments
            if in_block_comment {
                if trimmed.contains("*/") {
                    in_block_comment = false;
                }
                continue;
            }

            if trimmed.starts_with("/*") {
                if !trimmed.contains("*/") {
                    in_block_comment = true;
                }
                continue;
            }

            // Skip line comments
            if trimmed.starts_with("//") || trimmed.starts_with("///") || trimmed.starts_with("//!")
            {
                continue;
            }

            // Skip import/use statements (aggressive for all languages)
            let is_import = matches!(language, "rust" | "python" | "javascript" | "typescript")
                && (trimmed.starts_with("use ")
                    || trimmed.starts_with("import ")
                    || trimmed.starts_with("from "));
            if is_import {
                continue;
            }

            // Skip blank lines (but compress multiple blanks to one)
            if trimmed.is_empty() {
                blank_line_count += 1;
                if blank_line_count <= 1 {
                    result.push(line.to_string());
                }
                continue;
            }
            blank_line_count = 0;

            // For function bodies in Rust-like languages, replace with `...`
            // This is a simple heuristic
            if trimmed.ends_with('{')
                && !trimmed.contains(" fn ")
                && !trimmed.contains("struct ")
                && !trimmed.contains("enum ")
            {
                // Likely a function body start, keep the signature but mark body
                result.push(format!("{} {{ ... }}", trimmed.trim_end_matches('{')));
                continue;
            }

            result.push(line.to_string());
        }

        // Calculate compression ratio
        let original_len = content.len();
        let compressed_len = result.join("\n").len();
        let ratio = if original_len > 0 {
            (compressed_len as f64 / original_len as f64 * 100.0).round() as i32
        } else {
            100
        };

        format!(
            "// Compression: {}% of original ({} -> {} chars)\n{}\n",
            ratio,
            original_len,
            compressed_len,
            result.join("\n")
        )
    }

    /// Returns the byte offset where line `target_line` begins.
    ///
    /// H4.1 — replaced by an implementation built on `byte_offset_of_line`.
    /// The previous version had two bugs (returned before counting newlines;
    /// evaluated `starts_with('\n')` against the file head, not the cursor).
    fn read_file_raw_at_line(&self, path: &str, target_line: u32) -> AppResult<usize> {
        let content = fs::read_to_string(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;
        Ok(byte_offset_of_line(&content, target_line))
    }

    /// Inverse of `read_file_raw_at_line`: returns the 1-based line number that
    /// starts at the given byte offset. If the offset lies inside a line, returns
    /// the line that *contains* the offset.
    fn line_at_offset(&self, path: &str, byte_offset: usize) -> AppResult<u32> {
        let content = fs::read_to_string(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;
        let cap = byte_offset.min(content.len());
        // Count the newlines before the offset without slicing: the offset can
        // land inside a multibyte character, and slicing there aborts.
        let mut line: u32 = 1;
        for (index, ch) in content.char_indices() {
            if index >= cap {
                break;
            }
            if ch == '\n' {
                line += 1;
            }
        }
        Ok(line)
    }

    /// Reads a chunk of bytes from a file, extending to the next line boundary
    /// Returns (content, new_offset, reached_end)
    fn read_file_chunk(
        &self,
        path: &str,
        offset: usize,
        chunk_size: usize,
    ) -> AppResult<(String, usize, bool)> {
        let content = fs::read_to_string(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;

        let total_size = content.len();

        if offset >= total_size {
            return Ok((String::new(), offset, true));
        }

        // `get` yields None when the range does not land on character
        // boundaries, so a read can never split a character: the type carries
        // the guarantee, not a validation that a later change could forget.
        let remaining = content.get(offset..).ok_or_else(|| {
            AppError::InvalidParameter(format!(
                "Offset {} is not a character boundary in the file.",
                offset
            ))
        })?;

        // Read from offset, limited to chunk_size
        // A cut that ends inside a multibyte character would split it, so the
        // chunk ends on the last whole character that fits.
        let read_size = floor_char_boundary(remaining, chunk_size.min(remaining.len()));
        if read_size == 0 && !remaining.is_empty() {
            return Err(AppError::InvalidParameter(format!(
                "Chunk size {} is smaller than the first character at offset {}.",
                chunk_size, offset
            )));
        }

        // Find the appropriate end position:
        // 1. If chunk ends at a newline, use chunk_size as-is
        // 2. If chunk doesn't end at newline, extend to next newline (or end of file)
        let (end_offset, reached_end) = if offset + read_size >= total_size {
            // At or past end of file
            (total_size, true)
        } else {
            // Check if there's a newline within the bytes we read
            let chunk_bytes = &remaining.as_bytes()[..read_size];
            if let Some(newline_pos) = chunk_bytes.iter().rposition(|&b| b == b'\n') {
                // Found newline within the chunk - extend to include the full line
                (offset + newline_pos + 1, false)
            } else {
                // No newline in our chunk - look ahead for next newline
                let lookahead = remaining.get(read_size..).ok_or_else(|| {
                    AppError::InvalidParameter(format!(
                        "Chunk size {} does not land on a character boundary.",
                        chunk_size
                    ))
                })?;
                if let Some(next_newline) = lookahead.find('\n') {
                    (offset + read_size + next_newline + 1, false)
                } else {
                    // No more newlines, return rest of file
                    (total_size, true)
                }
            }
        };

        let chunk = String::from(content.get(offset..end_offset).ok_or_else(|| {
            AppError::InvalidParameter(format!(
                "The chunk range {}..{} does not land on character boundaries.",
                offset, end_offset
            ))
        })?);
        Ok((chunk, end_offset, reached_end))
    }

    /// Reads a range of lines from a file, preserving the trailing `\n` of the
    /// last line in the slice when the slice does not extend to EOF.
    ///
    /// H4.1 — the previous implementation joined `lines()` with `\n`, dropping
    /// the original trailing newline. That made concatenated continuation pages
    /// stick together at the boundary (`"line 500line 501"`) when reconstructed.
    /// The new implementation returns the original byte slice, so callers can
    /// concatenate pages without losing content.
    fn read_file_range(&self, path: &str, start_line: u32, end_line: u32) -> AppResult<String> {
        let content = fs::read_to_string(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;

        let total = content.lines().count() as u32;
        if start_line > total || start_line > end_line {
            return Ok(String::new());
        }
        let last_line = end_line.min(total);

        // Compute the byte offset where line `start_line` begins.
        let start_byte = byte_offset_of_line(&content, start_line);

        // Compute the byte offset just past the `\n` terminating line `last_line`.
        // If `last_line == total`, the line is the last in the file and has no
        // trailing `\n` (or has one only if the file ends with `\n`); in either
        // case we go to EOF.
        let end_byte = if last_line >= total {
            content.len()
        } else {
            byte_offset_of_line(&content, last_line + 1)
        };

        if end_byte <= start_byte {
            return Ok(String::new());
        }

        Ok(String::from(content.get(start_byte..end_byte).ok_or_else(
            || {
                AppError::InvalidParameter(format!(
                    "The range {}..{} does not land on character boundaries.",
                    start_byte, end_byte
                ))
            },
        )?))
    }

    /// Counts the lines of a file and returns the digest of its content.
    ///
    /// Both come from the same read, so the digest names exactly the bytes the
    /// file had when it was counted: no extra pass over the file, and no window
    /// in which the file could change between the two numbers.
    fn count_lines_and_hash(&self, path: &str) -> AppResult<(u32, String)> {
        let content = fs::read_to_string(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;
        Ok((
            content.lines().count() as u32,
            sha256_hex(content.as_bytes()),
        ))
    }

    /// Builds file metadata
    fn build_file_metadata(&self, path: &str) -> AppResult<FileMetadata> {
        let metadata = fs::metadata(path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read metadata: {}", e)))?;

        // La fecha que el sistema de ficheros publica, o ninguna si no la
        // publica. El fichero se midio; lo que puede faltar es su reloj.
        let modified = measured_seconds(metadata.modified().ok());

        let language = Self::detect_language(path);

        Ok(FileMetadata {
            path: path.to_string(),
            size: metadata.len(),
            modified,
            language,
        })
    }

    /// Detects programming language from file extension
    fn detect_language(path: &str) -> Option<String> {
        let ext = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase());

        match ext.as_deref() {
            Some("rs") => Some("rust".to_string()),
            Some("py") => Some("python".to_string()),
            Some("js") | Some("jsx") => Some("javascript".to_string()),
            Some("ts") | Some("tsx") => Some("typescript".to_string()),
            Some("go") => Some("go".to_string()),
            Some("java") => Some("java".to_string()),
            Some("c") | Some("h") => Some("c".to_string()),
            Some("cpp") | Some("cc") | Some("cxx") | Some("hpp") => Some("cpp".to_string()),
            Some("rb") => Some("ruby".to_string()),
            Some("php") => Some("php".to_string()),
            Some("swift") => Some("swift".to_string()),
            Some("kt") | Some("kts") => Some("kotlin".to_string()),
            Some("cs") => Some("csharp".to_string()),
            Some("scala") => Some("scala".to_string()),
            Some("md") | Some("markdown") => Some("markdown".to_string()),
            Some("json") => Some("json".to_string()),
            Some("yaml") | Some("yml") => Some("yaml".to_string()),
            Some("toml") => Some("toml".to_string()),
            Some("xml") => Some("xml".to_string()),
            Some("html") | Some("htm") => Some("html".to_string()),
            Some("css") => Some("css".to_string()),
            Some("scss") | Some("sass") => Some("scss".to_string()),
            Some("sql") => Some("sql".to_string()),
            Some("sh") | Some("bash") => Some("shell".to_string()),
            _ => None,
        }
    }

    /// Writes content to a file atomically
    ///
    /// Uses a temporary file and rename to ensure atomic writes.
    /// If create_dirs is true, creates parent directories if they don't exist.
    pub fn write_file(&self, input: WriteFileRequest) -> AppResult<WriteFileResult> {
        // The path is judged before anything is created. The judgment is
        // the one that can be made when the directories are not there yet,
        // and the directories are only created once the policy has said
        // yes — so a request that is refused leaves nothing behind.
        let resolved = self
            .path_policy
            .resolve_for_creation(Path::new(&input.path))
            .map_err(Self::policy_error)?;

        // FW-5: Enforce size limit (10MB default). The limit is judged
        // before any effect on the filesystem: it is the one control that
        // depends on the request alone, so it cannot arrive after the
        // directories are already on disk. A write refused for its size
        // leaves nothing behind.
        const DEFAULT_MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;
        let content_size = input.content.len() as u64;
        if content_size > DEFAULT_MAX_FILE_SIZE {
            return Err(AppError::InvalidParameter(
                "File content exceeds maximum allowed size (10MB)".to_string(),
            ));
        }

        // The version the caller declares is judged before anything is
        // created: a request that is refused leaves the file as it was, and
        // not even the directories it asked for.
        refuse_if_changed(&resolved, None, input.expected_content_hash.as_deref())?;

        if input.create_dirs.unwrap_or(false)
            && let Some(parent) = resolved.parent()
            && !parent.exists()
        {
            fs::create_dir_all(parent).map_err(|e| {
                AppError::InvalidParameter(format!("Failed to create directories: {}", e))
            })?;
        }

        let validated_path = self.validate_resolved_path(&resolved)?;

        let bytes_written = input.content.len() as u64;

        // The content is written whole or not at all: the temporary file is
        // created in exclusive mode, made durable, and only then published
        // with a rename.
        let mut writer = AtomicFileWriter::create(Path::new(&validated_path)).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to create temp file: {}", e))
        })?;
        writer.write(input.content.as_bytes()).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to write to temp file: {}", e))
        })?;

        // The version is judged again right before the content is published:
        // a file that changed while the request was being prepared must not
        // be replaced.
        refuse_if_changed(
            Path::new(&validated_path),
            None,
            input.expected_content_hash.as_deref(),
        )?;

        writer.commit().map_err(|e| {
            AppError::InvalidParameter(format!("Failed to write file atomically: {}", e))
        })?;

        Ok(WriteFileResult {
            bytes_written,
            metadata: self.build_file_metadata(&validated_path)?,
        })
    }

    /// Applies edits to a file with syntax validation
    ///
    /// Each edit must match exactly one occurrence in the original content.
    /// The edits are applied together on that original, so none of them sees
    /// the result of another; two edits that cover the same region are
    /// refused as ambiguous. After applying all edits, the modified content
    /// is validated with tree-sitter for syntax errors.
    pub fn edit_file(&self, input: EditFileRequest) -> AppResult<EditFileResult> {
        let validated_path = self.validate_path(&input.path)?;

        // Read current content
        let original_content = fs::read_to_string(&validated_path)
            .map_err(|e| AppError::InvalidParameter(format!("Failed to read file: {}", e)))?;

        // The version the caller declares is judged against the content
        // this call read: if it is not the same, the caller is working on a
        // version that is already gone.
        if let Some(declared) = input.expected_content_hash.as_deref() {
            refuse_if_version_differs(declared, &sha256_hex(original_content.as_bytes()))?;
        }

        // Each edit is located once, in the original content. The
        // positions are computed on the original, and the changes are
        // applied from the end, so an earlier position keeps its meaning
        // and two edits do not tread on each other.
        let mut spans: Vec<(usize, usize, &str)> = Vec::with_capacity(input.edits.len());

        for edit in &input.edits {
            let matches: Vec<_> = original_content.match_indices(&edit.old_string).collect();
            if matches.is_empty() {
                return Ok(EditFileResult {
                    applied: false,
                    validation: EditValidation {
                        passed: false,
                        verification: EditVerification::Unverified,
                        syntax_issues: vec![],
                    },
                    preview: Some(format!(
                        "No matches found for old_string: {}",
                        Self::truncate_string(&edit.old_string, 50)
                    )),
                    bytes_changed: 0,
                    reason: Some("no_match".to_string()),
                });
            }
            if matches.len() > 1 {
                return Ok(EditFileResult {
                    applied: false,
                    validation: EditValidation {
                        passed: false,
                        verification: EditVerification::Unverified,
                        syntax_issues: vec![],
                    },
                    preview: Some(format!(
                        "Multiple matches ({}) found for old_string: {}",
                        matches.len(),
                        Self::truncate_string(&edit.old_string, 50)
                    )),
                    bytes_changed: 0,
                    reason: Some("multiple_matches".to_string()),
                });
            }

            let start = matches[0].0;
            let end = start + edit.old_string.len();

            // Two identical edits are the same edit, and count once.
            if spans
                .iter()
                .any(|(s, e, new)| *s == start && *e == end && *new == edit.new_string.as_str())
            {
                continue;
            }

            spans.push((start, end, edit.new_string.as_str()));
        }

        // Two edits that cover the same region are an ambiguous request:
        // there is no single result. It is refused, and the reason says
        // so, instead of one edit silently disappearing.
        let mut ordered = spans;
        ordered.sort_by_key(|(start, end, _)| (*start, *end));
        for pair in ordered.windows(2) {
            let previous_end = pair[0].1;
            let next_start = pair[1].0;
            if next_start < previous_end {
                return Ok(EditFileResult {
                    applied: false,
                    validation: EditValidation {
                        passed: false,
                        verification: EditVerification::Unverified,
                        syntax_issues: vec![],
                    },
                    preview: Some(
                        "Overlapping edits: two edits cover the same region of the file"
                            .to_string(),
                    ),
                    bytes_changed: 0,
                    reason: Some("overlapping_edits".to_string()),
                });
            }
        }

        // Apply the edits to the original content, from the end backwards.
        let mut new_content = original_content.clone();
        for (start, end, new_text) in ordered.iter().rev() {
            new_content.replace_range(*start..*end, new_text);
        }

        // If content unchanged, return early
        if new_content == original_content {
            return Ok(EditFileResult {
                applied: false,
                validation: EditValidation {
                    passed: false,
                    verification: EditVerification::Unverified,
                    syntax_issues: vec![],
                },
                preview: Some("No changes made".to_string()),
                bytes_changed: 0,
                reason: Some("no_change".to_string()),
            });
        }

        // Validate syntax using tree-sitter if possible
        let lang = Self::detect_language(&validated_path);
        let verification = if let Some(lang_key) = lang {
            match self.syntax.parses_cleanly(&lang_key, &new_content) {
                Ok(report) if report.clean => EditVerification::Verified,
                Ok(_) => EditVerification::Rejected,
                // No parser could be created: the content was not checked.
                Err(_) => EditVerification::Unverified,
            }
        } else {
            // No parser for this language: the content was not checked.
            EditVerification::Unverified
        };
        let validation = EditValidation {
            passed: verification == EditVerification::Verified,
            verification,
            syntax_issues: vec![],
        };

        // The content is written unless a parser rejected it. Not being able
        // to check it is not a reason to refuse the edit — it is a reason to
        // say that it was not checked.
        let written = if validation.verification != EditVerification::Rejected {
            // The destination must still be the version this call read:
            // replacing a file that changed meanwhile would throw away
            // somebody else's work.
            refuse_if_changed(
                Path::new(&validated_path),
                Some(&original_content),
                input.expected_content_hash.as_deref(),
            )?;

            // The content is written whole or not at all: the temporary file
            // is created in exclusive mode, made durable, and only then
            // published with a rename.
            let mut writer = AtomicFileWriter::create(Path::new(&validated_path)).map_err(|e| {
                AppError::InvalidParameter(format!("Failed to create temp file: {}", e))
            })?;
            writer.write(new_content.as_bytes()).map_err(|e| {
                AppError::InvalidParameter(format!("Failed to write to temp file: {}", e))
            })?;

            refuse_if_changed(
                Path::new(&validated_path),
                Some(&original_content),
                input.expected_content_hash.as_deref(),
            )?;

            writer.commit().map_err(|e| {
                AppError::InvalidParameter(format!("Failed to write file atomically: {}", e))
            })?;
            true
        } else {
            false
        };

        // bytes_changed is only meaningful when the file was actually written
        let bytes_changed = if written {
            (new_content.len() as i64 - original_content.len() as i64).unsigned_abs()
        } else {
            0
        };

        // Determine if edit was applied and set rejection reason if syntax was rejected
        let applied = written && new_content != original_content;
        let reason = if validation.verification == EditVerification::Rejected {
            Some("syntax_rejected".to_string())
        } else {
            None
        };

        Ok(EditFileResult {
            applied,
            validation,
            preview: Some(format!("Changed {} bytes", bytes_changed)),
            bytes_changed,
            reason,
        })
    }

    /// Truncates a string for display purposes
    fn truncate_string(s: &str, max_len: usize) -> String {
        if s.len() <= max_len {
            s.to_string()
        } else {
            format!("{}...", truncate_at_boundary(s, max_len))
        }
    }

    /// Searches for content within files using .gitignore-aware traversal
    ///
    /// Supports literal and regex patterns, case-insensitive search,
    /// and returns matches with surrounding context lines.
    pub fn search_content(&self, input: SearchContentRequest) -> AppResult<SearchContentResult> {
        self.search_content_until(input, None)
    }

    /// The same search, with a bound the walk answers to.
    ///
    /// The walk stops when the bound passes, and the answer says that it
    /// stopped: a walk that was cut is not a walk that read everything, and
    /// the answer must not publish it as one. The hole it leaves says which
    /// bound was reached.
    pub(crate) fn search_content_until(
        &self,
        input: SearchContentRequest,
        bound: Option<Bound>,
    ) -> AppResult<SearchContentResult> {
        self.search_content_page(input, 0, bound)
    }

    /// The revision of the tree the content search would read.
    ///
    /// Cheap: it walks the tree and stats the files, it does not read them.
    /// The cursor is verified against this revision before any file is
    /// opened, so a refused page pays no reads.
    pub(crate) fn search_content_revision(
        &self,
        input: &SearchContentRequest,
    ) -> AppResult<String> {
        let search_path = self.search_root(input.path.as_deref())?;
        let (_candidates, _holes, revision) =
            Self::collect_search_candidates(Path::new(&search_path), input.file_glob.as_deref());
        Ok(revision)
    }

    /// One page of the content search over the canonical stream.
    ///
    /// The stream is the same sequence every page sees: the candidate
    /// files in sorted path order, the matches within a file in
    /// line/column order. The page is the window `[offset,
    /// offset + max_results)` of that stream, and the walk fetches one
    /// match past the window so the cut is proven without reading the
    /// rest of the tree. `has_more` says the stream did not end with this
    /// page, and `next_offset` says where the next page resumes; the
    /// concatenation of the pages is exactly the unpaged search.
    ///
    /// The tree revision — a deterministic hash over the candidate files'
    /// paths, sizes and mtimes — travels with the answer so the cursor can
    /// be anchored to the tree this page was read from: a page taken after
    /// the tree changed is refused, never mixed.
    pub(crate) fn search_content_page(
        &self,
        input: SearchContentRequest,
        offset: usize,
        bound: Option<Bound>,
    ) -> AppResult<SearchContentResult> {
        let search_path = self.search_root(input.path.as_deref())?;

        let max_results = input.max_results.unwrap_or(50);
        let context_lines = input.context_lines.unwrap_or(2) as usize;
        let case_insensitive = input.case_insensitive.unwrap_or(false);
        let is_regex = input.regex.unwrap_or(true);

        // Validate regex pattern if regex mode is enabled
        if is_regex && let Err(msg) = Self::validate_regex_pattern(&input.pattern) {
            return Err(AppError::InvalidParameter(format!(
                "Invalid regex pattern: {}",
                msg
            )));
        }

        // The candidate list is collected by walking the whole tree before
        // any file is read, and then sorted. The walk of `ignore` answers
        // in the order the entries come off the disk — an order no two
        // builds of the same tree promise to share — and a cursor indexes
        // a position in the stream: an order that moves between pages
        // would make the cursor resume into the middle of a sequence that
        // no longer exists. Sorting is what makes the stream canonical.
        //
        // `require_git(false)`: the `.gitignore` of a project is the
        // project's own declaration of what is out of bounds, and
        // whether somebody has run `git init` is not the project's
        // business. `ignore` applies the git rules only inside a
        // repository by default, so a tree that nobody has committed
        // yet was read whole. The law lives in
        // `infrastructure::walk_policy`; the application cannot name
        // that module (CR-06), so the setting whose default is the
        // wrong way round is written here.
        let (candidates, holes, revision) =
            Self::collect_search_candidates(Path::new(&search_path), input.file_glob.as_deref());

        // The page fetches one match more than it shows: the extra match
        // is not published, it is what proves there is a next page without
        // reading the rest of the tree for it.
        let cap = offset.saturating_add(max_results).saturating_add(1);

        let mut stream: Vec<ContentMatch> = Vec::new();
        let mut files_scanned = 0;
        // The holes the collection walk found travel first: a directory it
        // could not list and a symlink it declined are holes of the tree
        // the page is cut from, whether or not the page reached them.
        let mut unread = holes;

        for (path, readable) in &candidates {
            if stream.len() >= cap {
                break;
            }

            // The walk answers to a bound: when it passes, the walk stops
            // and the answer says that it stopped. A walk that reads the
            // whole tree of a big repository is the one part of this work
            // that nothing else bounds.
            if let Some(bound) = &bound
                && bound.reached()
            {
                unread.push(budget_cut(bound.detail()));
                break;
            }

            files_scanned += 1;

            // Binary files are scanned and not read: they are in the count
            // of the walk and out of the revision of the matches, because
            // the stream never holds a match from them.
            if !readable {
                continue;
            }

            let content = match fs::read_to_string(path) {
                Ok(c) => c,
                // A file that opens and is not text is the binary the
                // extension list did not know: it has nothing to search, and
                // it is not a hole. One that does not open is a hole.
                Err(error) if error.kind() == std::io::ErrorKind::InvalidData => continue,
                Err(error) => {
                    unread.push(read_failure(path, &error));
                    continue;
                }
            };

            // Search for pattern
            let search_matches = find_matches_in_content(
                &content,
                &input.pattern,
                is_regex,
                case_insensitive,
                context_lines,
            );

            for (line_num, col, text, context) in search_matches {
                if stream.len() >= cap {
                    break;
                }
                stream.push(ContentMatch {
                    file: path.to_string_lossy().to_string(),
                    line: line_num,
                    col,
                    text,
                    context,
                });
            }
        }

        // The window: the page shows `[offset, offset + max_results)` of
        // the stream it generated, and the extra match — the one past the
        // window, if the stream reached it — is what the cut is proven by.
        let start = offset.min(stream.len());
        // The extra match is only proven to exist when the stream actually
        // reached the cap: a stream that ends exactly at the page boundary
        // is a stream that ended, and the page must not mint a cursor past
        // its end.
        let reached_cap = stream.len() == cap;
        let rest = stream.split_off(start);
        let mut matches: Vec<ContentMatch> = rest.into_iter().take(max_results).collect();
        matches.shrink_to_fit();
        let next_offset = start + matches.len();
        // A page that brought nothing cannot continue: a zero-budget page,
        // or one that ran past the end of the stream, would mint a cursor
        // to the offset it was already at, and a chain of tokens that never
        // advances is worse than no token at all.
        let has_more = max_results > 0 && reached_cap;
        // The cut: the stream holds the match past the window. `has_more`
        // says so, and the hole says which limit stopped the walk — the
        // same sentence the unpaged search published before pagination
        // existed, so a cut answer names its limit wherever it was stopped.
        if has_more {
            unread.push(budget_cut(&format!(
                "the search stopped at max_results={max_results}: the tree may hold more matches"
            )));
        }

        let total = matches.len();

        Ok(SearchContentResult {
            matches,
            total,
            files_scanned,
            unread,
            has_more,
            next_offset,
            tree_revision: revision,
        })
    }

    /// The root a content search walks: the requested path inside the
    /// workspace, or the workspace root itself.
    fn search_root(&self, path: Option<&str>) -> AppResult<String> {
        path.map(|p| self.validate_path(p))
            .unwrap_or_else(|| Ok(self.workspace_root.clone()))
    }

    /// The candidate files of a search, in canonical order, with the holes
    /// the collection walk found, and the revision of the tree they were
    /// collected from.
    ///
    /// The revision is a deterministic hash over the path, size and mtime
    /// of every readable candidate: two walks of the same tree agree on it,
    /// a tree that gained, lost or changed a file does not.
    fn collect_search_candidates(
        search_path: &Path,
        file_glob: Option<&str>,
    ) -> (
        Vec<(std::path::PathBuf, bool)>,
        Vec<crate::application::dto::UnreadEntry>,
        String,
    ) {
        let mut walker = WalkBuilder::new(search_path);
        walker
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .parents(true)
            .require_git(false);

        let mut found: Vec<(std::path::PathBuf, bool, u64, i64)> = Vec::new();
        let mut holes: Vec<crate::application::dto::UnreadEntry> = Vec::new();
        for result in walker.build() {
            let entry = match result {
                Ok(e) => e,
                Err(error) => {
                    holes.push(walk_failure(&error));
                    continue;
                }
            };
            if let Some(hole) = declined_symlink(&entry) {
                holes.push(hole);
                continue;
            }
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Some(glob) = file_glob
                && !path_matches_glob(path, glob)
            {
                continue;
            }
            let readable = !Self::is_binary_file(path);
            // The stat is the walk's own: no second syscall racing the
            // tree, and a file that will not stat contributes zeroes —
            // a later read of it will be the page's hole to report.
            let (len, mtime) = match entry.metadata() {
                Ok(m) => {
                    let secs = m
                        .modified()
                        .map(|t| {
                            t.duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0)
                        })
                        .unwrap_or(0);
                    (m.len(), secs)
                }
                Err(_) => (0, 0),
            };
            found.push((path.to_path_buf(), readable, len, mtime));
        }
        found.sort();
        let mut acc = String::new();
        for (path, readable, len, mtime) in &found {
            if !readable {
                continue;
            }
            acc.push_str(&path.to_string_lossy());
            acc.push('\u{1}');
            acc.push_str(&len.to_string());
            acc.push('\u{1}');
            acc.push_str(&mtime.to_string());
            acc.push('\n');
        }
        let revision = crate::domain::findings::digest::sha256_short(acc.as_bytes());
        (
            found
                .into_iter()
                .map(|(path, readable, _, _)| (path, readable))
                .collect(),
            holes,
            revision,
        )
    }

    /// Validates a regex pattern before processing
    /// Returns Err with description if pattern is invalid
    fn validate_regex_pattern(pattern: &str) -> Result<(), String> {
        // The reason, not a sentence about it: the caller says which
        // parameter failed, and the error's own category says what kind of
        // failure it is. Naming it here too made the client read the same
        // words twice.
        Regex::new(pattern).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Checks if a file is binary
    fn is_binary_file(path: &Path) -> bool {
        let binary_extensions = [
            "png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "svg", "pdf", "zip", "tar", "gz",
            "bz2", "xz", "7z", "rar", "exe", "dll", "so", "dylib", "bin", "mp3", "mp4", "avi",
            "mov", "wmv", "flac", "wav", "ttf", "otf", "woff", "woff2", "eot",
        ];

        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| binary_extensions.contains(&e.to_lowercase().as_str()))
            .unwrap_or(false)
    }

    /// Lists files in a directory with .gitignore-aware traversal
    ///
    /// Returns file entries with metadata, supporting pagination and glob filtering.
    pub fn list_files(&self, input: ListFilesRequest) -> AppResult<ListFilesResult> {
        let search_path = input
            .path
            .as_ref()
            .map(|p| self.validate_path(p))
            .unwrap_or_else(|| Ok(self.workspace_root.clone()))?;

        // Check if path exists and is a directory
        let path = Path::new(&search_path);
        if !path.exists() {
            return Err(AppError::InvalidParameter(format!(
                "Directory not found: {}",
                search_path
            )));
        }
        if !path.is_dir() {
            return Err(AppError::InvalidParameter(format!(
                "Path is not a directory: {}",
                search_path
            )));
        }

        let offset = input.offset.unwrap_or(0);
        let limit = input.limit.unwrap_or(100);

        // Determine max_depth based on recursive and max_depth parameters
        // WalkBuilder default behavior is unlimited depth (None)
        // - recursive=false → max_depth(1) - immediate children only
        // - recursive=true + max_depth=None → max_depth(None) - unlimited
        // - recursive=true + max_depth=Some(n) → max_depth(Some(n))
        // - max_depth takes precedence if explicitly specified
        let max_depth = if let Some(explicit_depth) = input.max_depth {
            Some(explicit_depth)
        } else if input.recursive == Some(false) {
            Some(1)
        } else {
            None // Default: recursive=true behavior (unlimited)
        };

        let mut entries = Vec::new();
        let mut max_depth_reached: usize = 0;
        let mut unread = Vec::new();

        // Build walker with gitignore awareness
        //
        // `require_git(false)`: the `.gitignore` of a project is the
        // project's own declaration of what is out of bounds, and
        // whether somebody has run `git init` is not the project's
        // business. `ignore` applies the git rules only inside a
        // repository by default, so a tree that nobody has committed
        // yet was read whole. The law lives in
        // `infrastructure::walk_policy`; the application cannot name
        // that module (CR-06), so the setting whose default is the
        // wrong way round is written here.
        let mut walker = WalkBuilder::new(&search_path);
        walker
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .parents(true)
            .require_git(false);

        // Apply max_depth if specified
        if let Some(depth) = max_depth {
            walker.max_depth(Some(depth));
        }

        // Issue 1 fix: When recursive=false (max_depth=1), exclude root entry (depth 0)
        // by setting min_depth(1) so only immediate children are returned
        if max_depth == Some(1) {
            walker.min_depth(Some(1));
        }

        for result in walker.build() {
            let entry = match result {
                Ok(e) => e,
                Err(error) => {
                    unread.push(walk_failure(&error));
                    continue;
                }
            };

            if let Some(hole) = declined_symlink(&entry) {
                unread.push(hole);
                continue;
            }

            let path = entry.path();

            // Issue 2 fix: Use WalkBuilder's depth() method instead of path component counting
            // WalkBuilder depth model: 0=root, 1=immediate children, 2=one level below, etc.
            let depth = entry.depth();
            max_depth_reached = max_depth_reached.max(depth);

            // Apply glob filter if provided
            if let Some(glob) = &input.glob
                && !path_matches_glob(path, glob)
            {
                continue;
            }

            let metadata = match fs::metadata(path) {
                Ok(m) => m,
                Err(error) => {
                    unread.push(read_failure(path, &error));
                    continue;
                }
            };

            // La fecha que el sistema de ficheros publica, o ninguna si no
            // la publica. El fichero se midio; lo que puede faltar es su
            // reloj.
            let modified = measured_seconds(metadata.modified().ok());

            entries.push(FileEntry {
                path: path.to_string_lossy().to_string(),
                size: metadata.len(),
                modified,
                is_dir: metadata.is_dir(),
                language: Self::detect_language(&path.to_string_lossy()),
            });
        }

        let total = entries.len();

        // Sort by path and apply pagination
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries.truncate(offset.saturating_add(limit));
        let files = entries.into_iter().skip(offset).take(limit).collect();

        Ok(ListFilesResult {
            files,
            total,
            depth_traversed: Some(max_depth_reached),
            unread,
        })
    }

    /// Sets up a temporary file for rustc verification.
    /// Creates a TempDir with prefix `cognicode_rust_verify_`, writes content to a temp file,
    /// and returns both the TempDir (for lifetime management) and the temp file path.
    /// Verifies a Rust file by compiling it with rustc in a sandboxed temp directory.
    ///
    /// Returns the verification status, stdout (if verified), and error snippet (if rejected).
    ///
    /// NOTE: This method delegates to `code_verifier` for the actual verification.
    ///
    /// The verification of a retrieved candidate does not come through here
    /// any more: it belongs to `application/services/verification.rs`, with
    /// the budget that bounds it. What is left is the seam the tests of
    /// this module use to reach the verifier.
    #[cfg(test)]
    fn verify_rust_file(
        &self,
        file_path: &str,
        _timeout_secs: u64,
    ) -> AppResult<(
        VerificationStatus,
        Option<String>,
        Option<String>,
        Option<String>,
    )> {
        use crate::application::dto::VerificationStatus as Vs;
        use crate::domain::traits::code_verifier::CompilationResult;

        let result = self.code_verifier.verify(file_path)?;
        Ok(match result {
            CompilationResult::Verified { stdout } => (Vs::Verified, Some(stdout), None, None),
            CompilationResult::Rejected { error } => (Vs::Rejected, None, Some(error), None),
            CompilationResult::Skipped { reason } => (Vs::Skipped, None, None, Some(reason)),
        })
    }

    /// Verifies a Rust file with a timeout (async wrapper).
    ///
    /// Uses tokio::process::Command with kill_on_drop(true) so that when the
    /// timeout fires and the future is dropped, the rustc subprocess is killed.
    ///
    /// NOTE: This method delegates to `code_verifier` for the actual verification.
    ///
    /// The verification of a retrieved candidate does not come through here
    /// any more: it belongs to `application/services/verification.rs`, with
    /// the budget that bounds it. What is left is the seam the tests of
    /// this module use to reach the verifier.
    #[cfg(test)]
    async fn verify_rust_file_with_timeout(
        &self,
        file_path: &str,
        timeout_secs: u64,
    ) -> AppResult<(
        VerificationStatus,
        Option<String>,
        Option<String>,
        Option<String>,
    )> {
        use crate::application::dto::VerificationStatus as Vs;
        use crate::domain::traits::code_verifier::CompilationResult;

        let result = self
            .code_verifier
            .verify_with_timeout(file_path, timeout_secs)
            .await?;
        Ok(match result {
            CompilationResult::Verified { stdout } => (Vs::Verified, Some(stdout), None, None),
            CompilationResult::Rejected { error } => (Vs::Rejected, None, Some(error), None),
            CompilationResult::Skipped { reason } => (Vs::Skipped, None, None, Some(reason)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::dto::{
        FileEdit, ReadMode, RetrieveAndVerifyRequest, UnreadKind, VerificationStatus,
    };
    use crate::domain::traits::code_verifier::{
        CodeVerifier, CodeVerifierError, CompilationResult,
    };
    use crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis;
    use crate::infrastructure::verification::RustVerifier;
    use crate::interface::mcp::security::InputValidator;
    use serial_test::serial;
    use std::io::Write;
    use std::time::Duration;
    use tempfile::{NamedTempFile, TempDir};

    fn test_service_with_workspace(path: std::path::PathBuf) -> FileOperationsService {
        FileOperationsService::new(
            path.to_string_lossy().to_string(),
            Arc::new(InputValidator::new().with_workspace(vec![path])),
            Arc::new(RustVerifier::new()),
            Arc::new(TreeSitterSyntaxAnalysis::new()),
        )
    }

    fn test_service_in_temp_dir(temp_dir: &TempDir) -> FileOperationsService {
        test_service_with_workspace(temp_dir.path().to_path_buf())
    }

    /// Regression pin for the CI failure in `test_retrieve_and_verify_deterministic`.
    ///
    /// That test asserted `result2.is_ok()` and failed in `merge-gate` on
    /// `cognicode-core --lib` while passing in isolation, with 2230 siblings
    /// green. `#[serial]` explains it: it orders the three `#[serial]` tests in
    /// this module against each other, but a lib test binary runs every *other*
    /// test concurrently, and `test_retrieve_and_verify_rustc_not_found` in
    /// this same module strips `rustc` out of `PATH` process-wide. Any sibling
    /// whose verification path calls `which::which("rustc")` while that window
    /// is open gets `rustc not found` back as an application error, so an
    /// `assert!(result.is_ok())` fails for a reason that has nothing to do with
    /// the code under test.
    ///
    /// The bug is not the race itself, it is the mechanism: `PATH` is
    /// process-global state and this module reaches for it to arrange one
    /// test's precondition. `GitRenameEvidenceAdapter` in this crate already
    /// documents the alternative — inject the program name so the "tool absent"
    /// case is reproducible without touching the environment.
    ///
    /// This is a source-level check on purpose. A mutation that is not present
    /// cannot be observed by running the suite, which is precisely why the
    /// original defect survived every local run.
    #[test]
    fn test_lib_tests_do_not_mutate_process_wide_environment() {
        let source_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/application/services/file_operations.rs"
        );
        let text = std::fs::read_to_string(source_path).unwrap_or_else(|error| {
            panic!("could not read {source_path}: {error}; the check is source-based by design")
        });

        let mut offenders: Vec<String> = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            // This test carries the pattern it looks for, as a string literal
            // in its own detector. Skip the detector so it does not report
            // itself; any other occurrence is a real mutation.
            if trimmed.contains("env::set_var(") && !trimmed.contains("contains(") {
                offenders.push(format!("{}: {trimmed}", index + 1));
            }
        }

        assert!(
            offenders.is_empty(),
            "lib tests must not mutate the process-wide environment; a sibling test running \
             concurrently observes the mutation and fails for an unrelated reason (this is how \
             test_retrieve_and_verify_deterministic failed in CI while passing in isolation). \
             Inject the program name instead, as GitRenameEvidenceAdapter::with_git_program does.\n\
             Offending lines:\n  {}",
            offenders.join("\n  ")
        );
    }

    fn test_service_with_temp_file(file: &NamedTempFile) -> FileOperationsService {
        let parent = file.path().parent().unwrap();
        test_service_with_workspace(parent.to_path_buf())
    }

    #[test]
    fn test_read_file_raw_mode() {
        let mut file = NamedTempFile::with_suffix(".rs").unwrap();
        writeln!(file, "fn main() {{").unwrap();
        writeln!(file, "    println!(\"hello\");").unwrap();
        writeln!(file, "}}").unwrap();

        let service = test_service_with_workspace(file.path().parent().unwrap().to_path_buf());
        let input = ReadFileRequest {
            path: file.path().to_str().unwrap().to_string(),
            start_line: None,
            end_line: None,
            mode: Some(ReadMode::Raw),
            continuation_token: None,
            chunk_size: None,
        };

        let result = service.read_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(output.content.contains("fn main"));
        assert!(!output.truncated);
        assert_eq!(output.metadata.language, Some("rust".to_string()));
        assert!(!output.has_more);
        assert!(output.next_token.is_none());
    }

    #[test]
    fn test_read_file_with_line_range() {
        let mut file = NamedTempFile::with_suffix(".txt").unwrap();
        writeln!(file, "line 1").unwrap();
        writeln!(file, "line 2").unwrap();
        writeln!(file, "line 3").unwrap();

        let service = test_service_with_temp_file(&file);
        let input = ReadFileRequest {
            path: file.path().to_str().unwrap().to_string(),
            start_line: Some(2),
            end_line: Some(3),
            mode: Some(ReadMode::Raw),
            continuation_token: None,
            chunk_size: None,
        };

        let result = service.read_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(output.content.contains("line 2"));
        assert!(!output.content.contains("line 1"));
    }

    #[test]
    fn test_read_file_symbols_mode() {
        let mut file = NamedTempFile::with_suffix(".rs").unwrap();
        writeln!(file, "fn hello() {{}}").unwrap();
        writeln!(file, "struct MyStruct {{}}").unwrap();

        let service = test_service_with_temp_file(&file);
        let input = ReadFileRequest {
            path: file.path().to_str().unwrap().to_string(),
            start_line: None,
            end_line: None,
            mode: Some(ReadMode::Symbols),
            continuation_token: None,
            chunk_size: None,
        };

        let result = service.read_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        // Should contain function/struct markers
        assert!(output.content.contains("fn") || output.content.contains("struct"));
        assert!(!output.has_more);
    }

    #[test]
    fn test_read_file_binary_rejection() {
        let temp_dir = TempDir::new().unwrap();
        let binary_path = temp_dir.path().join("test.png");
        std::fs::write(&binary_path, &[0x89, 0x50, 0x4E, 0x47]).unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = ReadFileRequest {
            path: binary_path.to_string_lossy().to_string(),
            start_line: None,
            end_line: None,
            mode: Some(ReadMode::Raw),
            continuation_token: None,
            chunk_size: None,
        };

        let result = service.read_file(input);
        assert!(result.is_err());
    }

    #[test]
    fn test_write_file_atomic() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");

        let service = test_service_in_temp_dir(&temp_dir);
        let input = WriteFileRequest {
            path: file_path.to_str().unwrap().to_string(),
            content: "Hello, atomic world!".to_string(),
            create_dirs: Some(false),
            expected_content_hash: None,
        };

        let result = service.write_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert_eq!(output.bytes_written, 20); // "Hello, atomic world!" is 20 bytes

        // Verify file was written correctly
        let content = fs::read_to_string(&file_path).unwrap();
        assert_eq!(content, "Hello, atomic world!");
    }

    #[test]
    fn test_write_file_create_dirs() {
        let temp_dir = TempDir::new().unwrap();
        let nested_path = temp_dir
            .path()
            .join("a")
            .join("b")
            .join("c")
            .join("test.txt");

        let service = test_service_in_temp_dir(&temp_dir);
        let input = WriteFileRequest {
            path: nested_path.to_str().unwrap().to_string(),
            content: "nested content".to_string(),
            create_dirs: Some(true),
            expected_content_hash: None,
        };

        let result = service.write_file(input);
        assert!(result.is_ok());
        assert!(nested_path.exists());
    }

    #[test]
    fn test_path_traversal_prevention() {
        let temp_dir = TempDir::new().unwrap();
        let service = test_service_in_temp_dir(&temp_dir);

        // Try to access a path outside workspace
        let input = ReadFileRequest {
            path: "/etc/passwd".to_string(),
            start_line: None,
            end_line: None,
            mode: None,
            continuation_token: None,
            chunk_size: None,
        };

        let result = service.read_file(input);
        assert!(result.is_err());
    }

    #[test]
    fn test_edit_file_single_match() {
        let mut file = NamedTempFile::with_suffix(".rs").unwrap();
        writeln!(file, "fn old_name() {{}}").unwrap();
        let file_path = file.path().to_str().unwrap().to_string();

        let service = test_service_with_temp_file(&file);
        let input = EditFileRequest {
            path: file_path.clone(),
            edits: vec![FileEdit {
                old_string: "old_name".to_string(),
                new_string: "new_name".to_string(),
            }],
            expected_content_hash: None,
        };

        let result = service.edit_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(output.applied);
        assert!(output.validation.passed);

        // Verify the file was modified
        let content = fs::read_to_string(&file_path).unwrap();
        assert!(content.contains("new_name"));
        assert!(!content.contains("old_name"));
    }

    #[test]
    fn test_edit_file_multiple_matches_rejected() {
        let mut file = NamedTempFile::with_suffix(".rs").unwrap();
        writeln!(file, "let x = foo;").unwrap();
        writeln!(file, "let y = foo;").unwrap();
        let file_path = file.path().to_str().unwrap().to_string();

        let service = test_service_with_temp_file(&file);
        let input = EditFileRequest {
            path: file_path.clone(),
            edits: vec![FileEdit {
                old_string: "foo".to_string(),
                new_string: "bar".to_string(),
            }],
            expected_content_hash: None,
        };

        let result = service.edit_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(!output.applied);
        assert!(
            output
                .preview
                .as_ref()
                .unwrap()
                .contains("Multiple matches")
        );
    }

    #[test]
    fn test_edit_file_no_match_rejected() {
        let mut file = NamedTempFile::with_suffix(".rs").unwrap();
        writeln!(file, "fn test() {{}}").unwrap();
        let file_path = file.path().to_str().unwrap().to_string();

        let service = test_service_with_temp_file(&file);
        let input = EditFileRequest {
            path: file_path.clone(),
            edits: vec![FileEdit {
                old_string: "nonexistent".to_string(),
                new_string: "something".to_string(),
            }],
            expected_content_hash: None,
        };

        let result = service.edit_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(!output.applied);
        assert!(output.preview.as_ref().unwrap().contains("No matches"));
    }

    #[test]
    fn test_search_content_literal() {
        let temp_dir = TempDir::new().unwrap();
        let file1_path = temp_dir.path().join("a.rs");
        fs::write(&file1_path, "fn hello() {\n    println!(\"hi\");\n}").unwrap();

        let file2_path = temp_dir.path().join("b.rs");
        fs::write(&file2_path, "fn world() {\n    println!(\"bye\");\n}").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = SearchContentRequest {
            pattern: "println".to_string(),
            path: None,
            file_glob: Some("*.rs".to_string()),
            regex: Some(false),
            case_insensitive: Some(false),
            max_results: Some(50),
            context_lines: Some(1),
        };

        let result = service.search_content(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert_eq!(output.total, 2); // Both files have println
        assert!(output.files_scanned >= 2);
    }

    #[test]
    fn test_search_content_regex() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.py");
        fs::write(
            &file_path,
            "def foo_handler():\n    pass\ndef bar_handler():\n    pass",
        )
        .unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = SearchContentRequest {
            pattern: r"\w+_handler".to_string(),
            path: None,
            file_glob: Some("*.py".to_string()),
            regex: Some(true),
            case_insensitive: Some(false),
            max_results: Some(50),
            context_lines: Some(1),
        };

        let result = service.search_content(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(output.total >= 2);
    }

    #[test]
    fn test_search_content_case_insensitive() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.rs");
        fs::write(&file_path, "fn HELLO() {}\nfn hello() {}").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = SearchContentRequest {
            pattern: "hello".to_string(),
            path: None,
            file_glob: None,
            regex: Some(false),
            case_insensitive: Some(true),
            max_results: Some(50),
            context_lines: Some(0),
        };

        let result = service.search_content(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert_eq!(output.total, 2); // Both HELLO and hello match
    }

    /// A workspace with one real file and a symlink inside it that points at a
    /// file outside it. The outside file carries a marker no honest search of
    /// the workspace may ever return.
    #[cfg(unix)]
    fn workspace_with_a_link_to_a_file_outside() -> (TempDir, TempDir) {
        let workspace = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        fs::write(workspace.path().join("real.txt"), "inside MARKER\n").unwrap();
        fs::write(outside.path().join("secret.txt"), "outside MARKER\n").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            workspace.path().join("link.txt"),
        )
        .unwrap();
        (workspace, outside)
    }

    #[cfg(unix)]
    #[test]
    fn search_content_does_not_read_through_a_symlink_that_leaves_the_workspace() {
        let (workspace, outside) = workspace_with_a_link_to_a_file_outside();
        let service = test_service_in_temp_dir(&workspace);

        let output = service
            .search_content(SearchContentRequest {
                pattern: "MARKER".to_string(),
                path: None,
                file_glob: None,
                regex: Some(false),
                case_insensitive: Some(false),
                max_results: Some(50),
                context_lines: Some(0),
            })
            .unwrap();

        let leaked: Vec<&str> = output.matches.iter().map(|m| m.text.as_str()).collect();
        assert!(
            output.matches.iter().all(|m| !m.file.ends_with("link.txt")),
            "the search read the outside file through the link: {leaked:?} (outside at {})",
            outside.path().display()
        );
        assert_eq!(output.total, 1, "only the real file may match: {leaked:?}");
        assert_eq!(
            output.files_scanned, 1,
            "a declined link is not a scanned file"
        );
        let declined = output
            .unread
            .iter()
            .find(|entry| entry.path.ends_with("link.txt"))
            .expect("the declined link is published as a hole, not dropped silently");
        assert_eq!(declined.kind, UnreadKind::Symlink);
        assert!(
            declined.detail.ends_with("secret.txt"),
            "the hole names where the link pointed: {}",
            declined.detail
        );
    }

    #[cfg(unix)]
    #[test]
    fn search_content_declines_a_symlink_whose_target_stays_inside_too() {
        let workspace = TempDir::new().unwrap();
        fs::write(workspace.path().join("real.txt"), "MARKER\n").unwrap();
        std::os::unix::fs::symlink("real.txt", workspace.path().join("alias.txt")).unwrap();
        let service = test_service_in_temp_dir(&workspace);

        let output = service
            .search_content(SearchContentRequest {
                pattern: "MARKER".to_string(),
                path: None,
                file_glob: None,
                regex: Some(false),
                case_insensitive: Some(false),
                max_results: Some(50),
                context_lines: Some(0),
            })
            .unwrap();

        assert_eq!(output.total, 1, "the alias is the same file counted twice");
        assert!(
            output
                .unread
                .iter()
                .any(|entry| entry.path.ends_with("alias.txt") && entry.detail == "real.txt"),
            "one rule for every symlink, whatever its target: {:?}",
            output.unread
        );
    }

    #[cfg(unix)]
    #[test]
    fn list_files_does_not_measure_through_a_symlink_that_leaves_the_workspace() {
        let (workspace, _outside) = workspace_with_a_link_to_a_file_outside();
        let service = test_service_in_temp_dir(&workspace);

        let output = service
            .list_files(ListFilesRequest {
                path: None,
                glob: None,
                offset: None,
                limit: None,
                recursive: None,
                max_depth: None,
            })
            .unwrap();

        assert!(
            output.files.iter().all(|f| !f.path.ends_with("link.txt")),
            "the listing published the size and mtime of the outside file: {:?}",
            output.files
        );
        let declined = output
            .unread
            .iter()
            .find(|entry| entry.path.ends_with("link.txt"))
            .expect("the declined link is published as a hole, not dropped silently");
        assert_eq!(declined.kind, UnreadKind::Symlink);
    }

    #[cfg(unix)]
    #[test]
    fn list_files_declines_a_symlinked_directory_without_descending() {
        let workspace = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("hidden.txt"), "x").unwrap();
        std::os::unix::fs::symlink(outside.path(), workspace.path().join("linked")).unwrap();
        let service = test_service_in_temp_dir(&workspace);

        let output = service
            .list_files(ListFilesRequest {
                path: None,
                glob: None,
                offset: None,
                limit: None,
                recursive: None,
                max_depth: None,
            })
            .unwrap();

        assert!(
            output
                .files
                .iter()
                .all(|f| !f.path.contains("linked") && !f.path.ends_with("hidden.txt")),
            "a symlinked directory is neither listed nor entered: {:?}",
            output.files
        );
        assert!(
            output
                .unread
                .iter()
                .any(|entry| entry.path.ends_with("linked")),
            "{:?}",
            output.unread
        );
    }

    #[test]
    fn test_list_files_pagination() {
        let temp_dir = TempDir::new().unwrap();

        // Create 10 files
        for i in 0..10 {
            let file_path = temp_dir.path().join(format!("file{}.txt", i));
            fs::write(&file_path, format!("content {}", i)).unwrap();
        }

        let service = test_service_in_temp_dir(&temp_dir);

        // Get first 5
        let input = ListFilesRequest {
            path: None,
            glob: Some("*.txt".to_string()),
            offset: Some(0),
            limit: Some(5),
            recursive: None,
            max_depth: None,
        };

        let result = service.list_files(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert_eq!(output.files.len(), 5);
        assert_eq!(output.total, 10);
    }

    /// The listing of the tree does not read the files it lists.
    ///
    /// The listing collects the entries of the tree and their metadata;
    /// the content search is the one that reads the files. A tree with
    /// a file the product cannot decode is listed without trouble,
    /// because the listing never decodes what it lists — and it reports
    /// the size the file system publishes, which is metadata, not
    /// content.
    ///
    /// The doc of the module that moves the walks off the runtime says
    /// the same thing, and this is what keeps it true.
    #[test]
    fn the_listing_of_the_tree_does_not_read_the_files_it_lists() {
        let temp_dir = TempDir::new().unwrap();
        let path = temp_dir.path().join("binary.bin");
        // Bytes that are not text: a reader of this file has to decide
        // what to do with them, and the listing never gets there.
        fs::write(&path, [0xff, 0xfe, 0x00, 0x01]).unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let result = service.list_files(ListFilesRequest {
            path: None,
            glob: None,
            offset: None,
            limit: None,
            recursive: None,
            max_depth: None,
        });

        let output = result.expect("the listing of a tree with a binary file succeeds");
        assert_eq!(
            output.unread.len(),
            0,
            "the listing read a file it was not asked to read: {:?}",
            output.unread
        );
        let entry = output
            .files
            .iter()
            .find(|entry| entry.path.ends_with("binary.bin"))
            .expect("the listing contains the file it walked to");
        assert_eq!(
            entry.size, 4,
            "the listing publishes the size the file system reports, not the length of a \
             decoded content"
        );
    }

    /// The listing honours the `.gitignore` of a project that is not a
    /// repository yet.
    ///
    /// The `.gitignore` is the project's own declaration of what is out
    /// of bounds, and whether somebody has run `git init` is not the
    /// project's business. The walk used to read the tree whole unless
    /// the tree happened to be a repository: the same tree was read
    /// whole or read as the project wrote it, depending on a fact that
    /// has nothing to do with the project.
    ///
    /// The law lives in `infrastructure::walk_policy`, and the
    /// application cannot name that module (CR-06), so the walk repeats
    /// here the one setting whose default is the wrong way round.
    #[test]
    fn the_listing_honours_the_gitignore_of_a_project_that_is_not_a_repository() {
        let temp_dir = TempDir::new().unwrap();
        // No `.git` directory: this tree is not a repository.
        fs::write(
            temp_dir.path().join(".gitignore"),
            "ignored_by_the_project.txt\n",
        )
        .unwrap();
        fs::write(
            temp_dir.path().join("ignored_by_the_project.txt"),
            "out of bounds\n",
        )
        .unwrap();
        fs::write(
            temp_dir.path().join("kept_by_the_project.txt"),
            "in bounds\n",
        )
        .unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let result = service.list_files(ListFilesRequest {
            path: None,
            glob: None,
            offset: None,
            limit: None,
            recursive: None,
            max_depth: None,
        });

        let output = result.expect("the listing succeeds");
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();
        assert!(
            !paths
                .iter()
                .any(|p| p.ends_with("ignored_by_the_project.txt")),
            "the listing read a file the project declared out of bounds: {paths:?}"
        );
        assert!(
            paths.iter().any(|p| p.ends_with("kept_by_the_project.txt")),
            "the listing did not read the file the project kept: {paths:?}"
        );
    }

    /// The content search honours the `.gitignore` of a project that is
    /// not a repository yet.
    ///
    /// The search reads the files it finds, so honouring the
    /// `.gitignore` is not a matter of skipping a name: it is the
    /// difference between reading a file the project left out of bounds
    /// and not reading it.
    #[test]
    fn the_content_search_honours_the_gitignore_of_a_project_that_is_not_a_repository() {
        let temp_dir = TempDir::new().unwrap();
        // No `.git` directory: this tree is not a repository.
        fs::write(
            temp_dir.path().join(".gitignore"),
            "ignored_by_the_project.txt\n",
        )
        .unwrap();
        fs::write(
            temp_dir.path().join("ignored_by_the_project.txt"),
            "the marker\n",
        )
        .unwrap();
        fs::write(
            temp_dir.path().join("kept_by_the_project.txt"),
            "the marker\n",
        )
        .unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let result = service.search_content(SearchContentRequest {
            pattern: "the marker".to_string(),
            path: None,
            file_glob: None,
            regex: Some(false),
            case_insensitive: Some(false),
            max_results: Some(50),
            context_lines: Some(0),
        });

        let output = result.expect("the search succeeds");
        let files: Vec<&str> = output.matches.iter().map(|m| m.file.as_str()).collect();
        assert!(
            files.iter().any(|f| f.ends_with("kept_by_the_project.txt")),
            "the search did not read the file the project kept: {files:?}"
        );
        assert!(
            !files
                .iter()
                .any(|f| f.ends_with("ignored_by_the_project.txt")),
            "the search read a file the project declared out of bounds: {files:?}"
        );
    }

    #[test]
    fn test_list_files_glob_filter() {
        let temp_dir = TempDir::new().unwrap();

        let rust_path = temp_dir.path().join("test.rs");
        fs::write(&rust_path, "fn main() {}").unwrap();

        let py_path = temp_dir.path().join("test.py");
        fs::write(&py_path, "def main(): pass").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = ListFilesRequest {
            path: None,
            glob: Some("*.rs".to_string()),
            offset: None,
            limit: None,
            recursive: None,
            max_depth: None,
        };

        let result = service.list_files(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert_eq!(output.files.len(), 1);
        assert!(output.files[0].path.ends_with(".rs"));
    }

    #[test]
    fn test_detect_language() {
        assert_eq!(
            FileOperationsService::detect_language("test.rs"),
            Some("rust".to_string())
        );
        assert_eq!(
            FileOperationsService::detect_language("test.py"),
            Some("python".to_string())
        );
        assert_eq!(
            FileOperationsService::detect_language("test.js"),
            Some("javascript".to_string())
        );
        assert_eq!(
            FileOperationsService::detect_language("test.ts"),
            Some("typescript".to_string())
        );
        assert_eq!(FileOperationsService::detect_language("test"), None);
    }

    #[test]
    fn test_is_binary_file() {
        assert!(FileOperationsService::is_binary_file(Path::new("test.png")));
        assert!(FileOperationsService::is_binary_file(Path::new("test.jpg")));
        assert!(FileOperationsService::is_binary_file(Path::new("test.pdf")));
        assert!(!FileOperationsService::is_binary_file(Path::new("test.rs")));
        assert!(!FileOperationsService::is_binary_file(Path::new("test.py")));
    }

    #[test]
    fn test_list_files_recursive_false_returns_only_immediate_children() {
        let temp_dir = TempDir::new().unwrap();

        // Create nested directory structure
        std::fs::create_dir_all(temp_dir.path().join("subdir")).unwrap();
        std::fs::write(temp_dir.path().join("file1.txt"), "content1").unwrap();
        std::fs::write(temp_dir.path().join("subdir").join("file2.txt"), "content2").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = ListFilesRequest {
            path: None,
            glob: None,
            offset: None,
            limit: None,
            recursive: Some(false),
            max_depth: None,
        };

        let result = service.list_files(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        // Should only get immediate children (file1.txt and subdir), not file2.txt
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();
        assert!(
            paths.iter().any(|p| p.contains("file1.txt")),
            "Should find file1.txt"
        );
        assert!(
            paths.iter().any(|p| p.contains("subdir")),
            "Should find subdir"
        );
        // file2.txt should NOT appear since it's in a subdirectory
        assert!(
            !paths.iter().any(|p| p.contains("file2.txt")),
            "Should not find file2.txt (not immediate child)"
        );
    }

    #[test]
    fn test_list_files_max_depth_1() {
        let temp_dir = TempDir::new().unwrap();

        // Create nested directory structure
        std::fs::create_dir_all(temp_dir.path().join("level1").join("level2")).unwrap();
        std::fs::write(temp_dir.path().join("root.txt"), "root").unwrap();
        std::fs::write(temp_dir.path().join("level1").join("l1.txt"), "level1").unwrap();
        std::fs::write(
            temp_dir.path().join("level1").join("level2").join("l2.txt"),
            "level2",
        )
        .unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = ListFilesRequest {
            path: None,
            glob: None,
            offset: None,
            limit: None,
            recursive: Some(true),
            max_depth: Some(1),
        };

        let result = service.list_files(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();

        // depth 1 means: root + immediate children of root
        // So we get root.txt and level1/ (the directory), but NOT files inside level1/
        assert!(
            paths.iter().any(|p| p.contains("root.txt")),
            "Should find root.txt"
        );
        assert!(
            paths
                .iter()
                .any(|p| p.ends_with("level1") || p.contains("level1")),
            "Should find level1 directory"
        );
        assert!(
            !paths.iter().any(|p| p.contains("l1.txt")),
            "Should not find l1.txt (depth 2)"
        );
        assert!(
            !paths.iter().any(|p| p.contains("l2.txt")),
            "Should not find l2.txt (depth 3)"
        );
    }

    #[test]
    fn test_list_files_max_depth_0_returns_root_only() {
        let temp_dir = TempDir::new().unwrap();

        // Create nested structure
        std::fs::create_dir_all(temp_dir.path().join("subdir")).unwrap();
        std::fs::write(temp_dir.path().join("file1.txt"), "content1").unwrap();
        std::fs::write(temp_dir.path().join("subdir").join("file2.txt"), "content2").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = ListFilesRequest {
            path: None,
            glob: None,
            offset: None,
            limit: None,
            recursive: Some(true),
            max_depth: Some(0),
        };

        let result = service.list_files(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        // max_depth 0 means only the root directory itself
        // WalkBuilder returns the starting directory as depth 0
        // Since we search from temp_dir, it returns temp_dir (as directory entry)
        // But our files are inside temp_dir, so we shouldn't see them
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();
        // Should not find any of the actual files
        assert!(
            !paths.iter().any(|p| p.contains("file1.txt")),
            "Should not find file1.txt with max_depth 0"
        );
        assert!(
            !paths.iter().any(|p| p.contains("file2.txt")),
            "Should not find file2.txt with max_depth 0"
        );
    }

    #[test]
    fn test_list_files_default_recursive_true() {
        let temp_dir = TempDir::new().unwrap();

        // Create nested structure
        std::fs::create_dir_all(temp_dir.path().join("subdir")).unwrap();
        std::fs::write(temp_dir.path().join("file1.txt"), "content1").unwrap();
        std::fs::write(temp_dir.path().join("subdir").join("file2.txt"), "content2").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        // Default: no recursive or max_depth specified
        let input = ListFilesRequest {
            path: None,
            glob: Some("*.txt".to_string()),
            offset: None,
            limit: None,
            recursive: None,
            max_depth: None,
        };

        let result = service.list_files(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();

        // Default behavior should be recursive (unlimited depth)
        assert!(
            paths.iter().any(|p| p.contains("file1.txt")),
            "Should find file1.txt"
        );
        assert!(
            paths.iter().any(|p| p.contains("file2.txt")),
            "Should find file2.txt (recursive)"
        );
    }

    #[test]
    fn test_edit_file_bytes_changed_on_success() {
        let mut file = NamedTempFile::with_suffix(".txt").unwrap();
        writeln!(file, "Hello World").unwrap();
        let file_path = file.path().to_str().unwrap().to_string();

        let service = test_service_with_temp_file(&file);
        let input = EditFileRequest {
            path: file_path.clone(),
            edits: vec![FileEdit {
                old_string: "World".to_string(),
                new_string: "Rust".to_string(),
            }],
            expected_content_hash: None,
        };

        let result = service.edit_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(output.applied);
        // "World" is 5 chars, "Rust" is 4 chars, so bytes_changed = 1
        assert_eq!(output.bytes_changed, 1);
    }

    #[test]
    fn test_edit_file_bytes_changed_zero_on_rejection() {
        let mut file = NamedTempFile::with_suffix(".txt").unwrap();
        writeln!(file, "Hello World").unwrap();
        let file_path = file.path().to_str().unwrap().to_string();

        let service = test_service_with_temp_file(&file);

        // Try to edit something that doesn't exist
        let input = EditFileRequest {
            path: file_path.clone(),
            edits: vec![FileEdit {
                old_string: "NonExistent".to_string(),
                new_string: "Something".to_string(),
            }],
            expected_content_hash: None,
        };

        let result = service.edit_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(!output.applied);
        assert_eq!(
            output.bytes_changed, 0,
            "bytes_changed should be 0 on rejection"
        );
    }

    // ========================================================================
    // Phase 4: Regex crate tests
    // ========================================================================

    #[test]
    fn test_search_regex_anchored_pattern() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.rs");
        fs::write(&file_path, "fn foo() {}\nfn bar() {}\n  fn indented() {}").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = SearchContentRequest {
            pattern: r"^fn".to_string(),
            path: None,
            file_glob: Some("*.rs".to_string()),
            regex: Some(true),
            case_insensitive: Some(false),
            max_results: Some(50),
            context_lines: Some(0),
        };

        let result = service.search_content(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        // Should match 2 lines: "fn foo()" and "fn bar()" but NOT "  fn indented()"
        assert_eq!(output.total, 2, "Should match 2 lines starting with ^fn");
        for m in &output.matches {
            assert!(
                m.text.starts_with("fn"),
                "Match should start with 'fn': {}",
                m.text
            );
        }
    }

    #[test]
    fn test_search_regex_group_alternation() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        fs::write(&file_path, "foo bar baz\nfoo qux foo").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = SearchContentRequest {
            pattern: r"(foo|bar)".to_string(),
            path: None,
            file_glob: Some("*.txt".to_string()),
            regex: Some(true),
            case_insensitive: Some(false),
            max_results: Some(50),
            context_lines: Some(0),
        };

        let result = service.search_content(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        // Should find "foo", "bar", "foo", "foo" - but with unique matches count
        assert!(
            output.total >= 3,
            "Should find at least 3 matches for (foo|bar)"
        );
    }

    #[test]
    fn test_search_regex_real_column_position() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        // "  hello world" - "hello" starts at column 3 (1-indexed)
        fs::write(&file_path, "  hello world\nanother line").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = SearchContentRequest {
            pattern: r"hello".to_string(),
            path: None,
            file_glob: Some("*.txt".to_string()),
            regex: Some(true),
            case_insensitive: Some(false),
            max_results: Some(50),
            context_lines: Some(0),
        };

        let result = service.search_content(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert_eq!(output.total, 1);
        assert_eq!(
            output.matches[0].col, 3,
            "Column should be 3 (1-indexed position of 'hello')"
        );
    }

    #[test]
    fn test_search_regex_character_class() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        fs::write(&file_path, "Hello World\nanother word\n123 Numbers").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = SearchContentRequest {
            pattern: r"[A-Z][a-z]+".to_string(),
            path: None,
            file_glob: Some("*.txt".to_string()),
            regex: Some(true),
            case_insensitive: Some(false),
            max_results: Some(50),
            context_lines: Some(0),
        };

        let result = service.search_content(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        // Should match "Hello" and "World"
        assert!(output.total >= 2, "Should match CamelCase words");
    }

    // ========================================================================
    // Phase 5: Chunked reading tests
    // ========================================================================

    #[test]
    fn test_continuation_token_encode_decode() {
        let path = "/some/path/file.txt";
        let offset = 1000;
        let chunk_size = 4096;

        let encoded = encode_token(path, offset, chunk_size);
        assert!(!encoded.is_empty());

        let decoded = decode_token(&encoded).unwrap();
        assert_eq!(decoded.path, path);
        assert_eq!(decoded.offset, offset);
        assert_eq!(decoded.chunk_size, chunk_size);
    }

    #[test]
    fn test_read_file_chunked_basic() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        // Create a file with 10 lines
        let content: String = (0..10).map(|i| format!("line {}\n", i)).collect();
        fs::write(&file_path, &content).unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let input = ReadFileRequest {
            path: file_path.to_str().unwrap().to_string(),
            start_line: None,
            end_line: None,
            mode: Some(ReadMode::Raw),
            continuation_token: None,
            chunk_size: Some(50), // Small chunk size
        };

        let result = service.read_file(input);
        assert!(result.is_ok());

        let output = result.unwrap();
        assert!(
            output.has_more || output.content.len() < content.len(),
            "With chunk_size, should indicate more content or return partial"
        );
    }

    #[test]
    fn test_read_file_chunked_continuation() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        let content: String = (0..20).map(|i| format!("line {}\n", i)).collect();
        fs::write(&file_path, &content).unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        // First read with small chunk
        let input1 = ReadFileRequest {
            path: file_path.to_str().unwrap().to_string(),
            start_line: None,
            end_line: None,
            mode: Some(ReadMode::Raw),
            continuation_token: None,
            chunk_size: Some(50),
        };

        let result1 = service.read_file(input1).unwrap();
        let first_content_len = result1.content.len();

        // If there's more content, use the continuation token
        if let Some(token) = &result1.next_token {
            let input2 = ReadFileRequest {
                path: file_path.to_str().unwrap().to_string(),
                start_line: None,
                end_line: None,
                mode: Some(ReadMode::Raw),
                continuation_token: Some(token.clone()),
                chunk_size: Some(50),
            };

            let result2 = service.read_file(input2).unwrap();
            let combined_len = result1.content.len() + result2.content.len();

            // Combined should be longer than first chunk alone
            assert!(combined_len > first_content_len);
        }
    }

    #[test]
    fn test_read_file_chunked_line_boundary() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        // Create a file where chunk would cut mid-line without adjustment
        let content = "aaaaaaaaaa\nbbbbbbbbbb\ncccccccccc\n";
        fs::write(&file_path, content).unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        // Request a chunk size that would cut a line (but not at newline boundary)
        let input = ReadFileRequest {
            path: file_path.to_str().unwrap().to_string(),
            start_line: None,
            end_line: None,
            mode: Some(ReadMode::Raw),
            continuation_token: None,
            chunk_size: Some(15), // Would cut "aaaaaaaaaa\nbbbb" if not adjusted
        };

        let result = service.read_file(input).unwrap();

        // Content should not be truncated mid-line - should end at newline
        if !result.has_more || result.next_token.is_some() {
            // If it's a partial chunk, it should end at a newline
            if let Some(_last_line) = result.content.lines().last() {
                // The last line might be incomplete only if it's the very last line
                // But since we have 3 full lines, it should be complete
                assert!(
                    result.content.ends_with('\n') || !result.has_more,
                    "Chunk should end at newline boundary when has_more is true"
                );
            }
        }
    }

    #[test]
    fn test_read_file_non_raw_ignores_chunk_size() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.rs");
        fs::write(&file_path, "fn foo() {}\nfn bar() {}").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        // Even with chunk_size, outline mode should ignore it and return full outline
        let input = ReadFileRequest {
            path: file_path.to_str().unwrap().to_string(),
            start_line: None,
            end_line: None,
            mode: Some(ReadMode::Outline),
            continuation_token: None,
            chunk_size: Some(10), // Small chunk that would truncate if applied
        };

        let result = service.read_file(input).unwrap();

        // Non-raw mode should ignore chunk_size and return complete result
        assert!(!result.has_more, "Non-raw mode should not set has_more");
        assert!(
            result.next_token.is_none(),
            "Non-raw mode should not return next_token"
        );
        assert!(
            result.content.len() > 0,
            "Non-raw mode should return content"
        );
    }

    // ========================================================================
    // Retrieve and Verify Tests
    // ========================================================================

    // #[serial]: this test spawns a real `rustc`. Without it, it can run
    // concurrently with test_verify_rust_file_subprocess_killed_on_timeout,
    // whose `pgrep rustc` sampling is machine-global and would count this
    // test's subprocess as an orphan. Same rule as the two retrieve_and_verify
    // rust tests below.
    #[test]
    #[serial]
    fn test_verify_rust_file_compilable_rust() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("valid.rs");
        fs::write(&file_path, "pub fn add(a: i32, b: i32) -> i32 { a + b }").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let result = service.verify_rust_file(file_path.to_str().unwrap(), 10);

        assert!(result.is_ok(), "Verification should succeed");
        let (status, check_output, error_snippet, reason) = result.unwrap();
        assert_eq!(
            status,
            VerificationStatus::Verified,
            "Status should be Verified"
        );
        assert!(check_output.is_some(), "check_output should be present");
        assert!(error_snippet.is_none(), "error_snippet should be None");
        assert!(reason.is_none(), "reason should be None");
    }

    // #[serial]: spawns a real `rustc`; see test_verify_rust_file_compilable_rust.
    #[test]
    #[serial]
    fn test_verify_rust_file_broken_rust() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("broken.rs");
        // Missing closing brace
        fs::write(&file_path, "pub fn add(a: i32, b: i32) -> i32 { a + b").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let result = service.verify_rust_file(file_path.to_str().unwrap(), 10);

        assert!(result.is_ok(), "Verification should return result");
        let (status, check_output, error_snippet, reason) = result.unwrap();
        assert_eq!(
            status,
            VerificationStatus::Rejected,
            "Status should be Rejected"
        );
        assert!(check_output.is_none(), "check_output should be None");
        assert!(error_snippet.is_some(), "error_snippet should be present");
        // Error snippet should be truncated to 200 chars
        assert!(
            error_snippet.unwrap().len() <= 200,
            "error_snippet should be <= 200 chars"
        );
        assert!(reason.is_none(), "reason should be None");
    }

    #[test]
    fn test_verify_rust_file_non_rust_file() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("script.py");
        fs::write(&file_path, "def hello():\n    print('world')").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);
        let result = service.verify_rust_file(file_path.to_str().unwrap(), 10);

        assert!(result.is_ok(), "Verification should return result");
        let (status, check_output, error_snippet, reason) = result.unwrap();
        assert_eq!(
            status,
            VerificationStatus::Skipped,
            "Status should be Skipped"
        );
        assert!(check_output.is_none(), "check_output should be None");
        assert!(error_snippet.is_none(), "error_snippet should be None");
        assert_eq!(
            reason,
            Some("not-rust".to_string()),
            "reason should be 'not-rust'"
        );
    }

    #[tokio::test]
    async fn test_retrieve_and_verify_empty_query() {
        let temp_dir = TempDir::new().unwrap();
        let service = test_service_in_temp_dir(&temp_dir);

        let input = RetrieveAndVerifyRequest {
            query: "".to_string(),
            language: "rust".to_string(),
            max_results: 20,
            verify: true,
        };

        let result = service.retrieve_and_verify(input).await;
        assert!(result.is_err(), "Empty query should return error");
    }

    #[tokio::test]
    async fn test_retrieve_and_verify_no_matches() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.rs");
        fs::write(&file_path, "fn main() {}").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = RetrieveAndVerifyRequest {
            query: "nonexistent_pattern_xyz123".to_string(),
            language: "rust".to_string(),
            max_results: 20,
            verify: true,
        };

        let result = service.retrieve_and_verify(input).await;
        assert!(result.is_ok(), "Should return ok result");
        let output = result.unwrap();
        assert_eq!(output.total, 0, "Total should be 0");
        assert_eq!(output.verified_count, 0, "Verified count should be 0");
        assert_eq!(output.rejected_count, 0, "Rejected count should be 0");
        assert_eq!(output.skipped_count, 0, "Skipped count should be 0");
    }

    #[tokio::test]
    async fn test_retrieve_and_verify_verify_disabled() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.rs");
        fs::write(&file_path, "fn hello() { println!(\"hi\"); }").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = RetrieveAndVerifyRequest {
            query: "hello".to_string(),
            language: "rust".to_string(),
            max_results: 20,
            verify: false, // Verification disabled
        };

        let result = service.retrieve_and_verify(input).await;
        assert!(result.is_ok(), "Should return ok result");
        let output = result.unwrap();
        assert_eq!(output.total, 1, "Should have 1 result");
        assert_eq!(output.verified_count, 0, "Verified count should be 0");
        assert_eq!(output.rejected_count, 0, "Rejected count should be 0");
        assert_eq!(output.skipped_count, 1, "Skipped count should be 1");
        assert_eq!(
            output.results[0].status,
            VerificationStatus::Skipped,
            "Status should be Skipped"
        );
        assert_eq!(
            output.results[0].reason,
            Some("verify-disabled".to_string()),
            "Reason should be 'verify-disabled'"
        );
    }

    /// The budget stops the verification, and the answer says what it
    /// did not cover.
    ///
    /// The doc of the handler promised a total timeout that nothing
    /// executed: the only limit was the one of ten seconds per candidate,
    /// and twenty candidates are two hundred seconds of work. Here the
    /// budget is a parameter of the work, so the test can give it a bound
    /// that is already gone and see what the answer says about the
    /// candidate it did not verify.
    #[tokio::test]
    async fn test_retrieve_and_verify_budget_says_what_it_did_not_cover() {
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("a.rs"), "fn hello() {}").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = RetrieveAndVerifyRequest {
            query: "hello".to_string(),
            language: "rust".to_string(),
            max_results: 20,
            verify: true,
        };

        let output = service
            .retrieve_and_verify_within(input, Duration::ZERO)
            .await
            .expect("the answer arrives even when the budget is gone");

        // The budget is the budget of the whole call, and the walk of the
        // tree is part of it: a budget that is already gone stops the walk
        // before it finds anything, and the answer says that it stopped
        // instead of publishing a walk that read the tree.
        assert_eq!(output.total, 0, "the walk stopped before it found anything");
        assert_eq!(
            output.unread.len(),
            1,
            "the answer says that the walk stopped: {output:?}"
        );
        assert_eq!(output.unread[0].path, "<walk>");
        assert!(
            output.unread[0].detail.contains("the budget of the call"),
            "the hole names the bound that was reached: {output:?}"
        );
    }

    /// The budget of the product verifies the candidates of a real
    /// workspace: the budget bounds the work, it does not cancel it.
    #[tokio::test]
    async fn test_retrieve_and_verify_the_budget_of_the_product_verifies() {
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("a.rs"), "fn hello() {}").unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = RetrieveAndVerifyRequest {
            query: "hello".to_string(),
            language: "rust".to_string(),
            max_results: 20,
            verify: true,
        };

        let output = service
            .retrieve_and_verify(input)
            .await
            .expect("the answer arrives");

        assert_eq!(output.total, 1, "the candidate is in the answer");
        assert_eq!(
            output.verified_count, 1,
            "the budget of the product verifies the candidate: {output:?}"
        );
        assert_eq!(output.skipped_count, 0, "nothing was left out");
    }

    #[tokio::test]
    async fn test_retrieve_and_verify_deterministic() {
        let temp_dir = TempDir::new().unwrap();
        // Create multiple files with different match counts
        // Note: Each function must have a unique name for valid Rust
        let file_a = temp_dir.path().join("a.rs");
        fs::write(&file_a, "fn hello1() {}\nfn hello2() {}\nfn hello3() {}").unwrap(); // 3 distinct functions

        let file_b = temp_dir.path().join("b.rs");
        fs::write(&file_b, "fn hello() {}").unwrap(); // 1 function

        let service = test_service_in_temp_dir(&temp_dir);

        let input = RetrieveAndVerifyRequest {
            query: "fn hello".to_string(), // Search for function definitions
            language: "rust".to_string(),
            max_results: 20,
            verify: true,
        };

        // Call twice to verify determinism
        let result1 = service.retrieve_and_verify(input.clone()).await;
        let result2 = service.retrieve_and_verify(input).await;

        assert!(result1.is_ok(), "Should return ok result");
        assert!(result2.is_ok(), "Should return ok result");

        let output1 = result1.unwrap();
        let output2 = result2.unwrap();

        // Results should be identical across calls (deterministic)
        assert_eq!(output1.total, output2.total, "Total should be same");
        assert_eq!(
            output1.verified_count, output2.verified_count,
            "Verified count should be same"
        );
        assert_eq!(
            output1.results.len(),
            output2.results.len(),
            "Results count should be same"
        );

        // All individual results should match in order
        for (r1, r2) in output1.results.iter().zip(output2.results.iter()) {
            assert_eq!(r1.file, r2.file, "Files should match in order");
            assert_eq!(r1.line, r2.line, "Lines should match in order");
            assert_eq!(r1.status, r2.status, "Status should match in order");
        }

        // Verify we have exactly 4 total results (3 from a.rs, 1 from b.rs)
        assert_eq!(output1.total, 4, "Should have 4 total matches");
        assert_eq!(output1.verified_count, 4, "All should be verified");
    }

    #[tokio::test]
    #[serial]
    async fn test_retrieve_and_verify_rust_file_verified() {
        let temp_dir = TempDir::new().unwrap();
        let rs_file = temp_dir.path().join("test.rs");
        // Write to file and sync to ensure it's visible to search
        let mut file = std::fs::File::create(&rs_file).unwrap();
        use std::io::Write;
        writeln!(
            file,
            "pub fn greet() -> String {{ String::from(\"hello\") }}"
        )
        .unwrap();
        file.sync_all().unwrap();
        drop(file);

        let service = test_service_in_temp_dir(&temp_dir);

        let input = RetrieveAndVerifyRequest {
            query: "fn greet".to_string(),
            language: "rust".to_string(),
            max_results: 20,
            verify: true,
        };

        let result = service.retrieve_and_verify(input).await;
        assert!(result.is_ok(), "Should return ok result: {:?}", result);
        let output = result.unwrap();

        assert_eq!(
            output.total, 1,
            "Should have 1 result, got total={}",
            output.total
        );
        assert_eq!(
            output.verified_count, 1,
            "Should be verified; the result says: status={:?}, error={:?}, reason={:?}",
            output.results[0].status, output.results[0].error_snippet, output.results[0].reason,
        );
        assert_eq!(output.rejected_count, 0, "Should have no rejected");
        assert_eq!(output.skipped_count, 0, "Should have no skipped");
        assert_eq!(
            output.results[0].status,
            VerificationStatus::Verified,
            "Status should be Verified"
        );
        assert!(
            output.results[0].check_output.is_some(),
            "Should have check_output"
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_retrieve_and_verify_rust_file_rejected() {
        let temp_dir = TempDir::new().unwrap();
        let rs_file = temp_dir.path().join("broken.rs");
        // Missing closing brace - syntax error
        fs::write(
            &rs_file,
            "pub fn greet() -> String { String::from(\"hello\")",
        )
        .unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        let input = RetrieveAndVerifyRequest {
            query: "fn greet".to_string(),
            language: "rust".to_string(),
            max_results: 20,
            verify: true,
        };

        let result = service.retrieve_and_verify(input).await;
        assert!(result.is_ok(), "Should return ok result");
        let output = result.unwrap();

        assert_eq!(output.total, 1, "Should have 1 result");
        assert_eq!(output.verified_count, 0, "Should have no verified");
        assert_eq!(output.rejected_count, 1, "Should be rejected");
        assert_eq!(output.skipped_count, 0, "Should have no skipped");
        assert_eq!(
            output.results[0].status,
            VerificationStatus::Rejected,
            "Status should be Rejected"
        );
        assert!(
            output.results[0].error_snippet.is_some(),
            "Should have error_snippet"
        );
    }

    /// Test that a compilation that takes longer than the timeout is rejected with reason "timeout".
    /// Uses a 1ms timeout on a normal file (should complete fast) vs using a deliberately
    /// slow compilation. Since we can't easily make rustc hang, we test the timeout wrapper
    /// behavior by verifying that a file that would take >1ms is rejected when timeout is 0.
    /// Actually, we test with a file that exists and is valid, but verify the timeout path
    /// is exercised by using an impossibly short timeout (0s = immediate timeout).
    // #[serial]: spawns a real `rustc` before killing it on the 0s timeout.
    #[tokio::test]
    #[serial]
    async fn test_verify_rust_file_timeout_rejected() {
        let temp_dir = TempDir::new().unwrap();
        let rs_file = temp_dir.path().join("slow.rs");
        fs::write(
            &rs_file,
            "pub fn greet() -> String { String::from(\"hello\") }",
        )
        .unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        // Use 0 second timeout - should always trigger timeout for any actual work
        let result = service
            .verify_rust_file_with_timeout(rs_file.to_str().unwrap(), 0)
            .await;

        assert!(result.is_err(), "Timeout should cause error");
        let err = result.unwrap_err();
        // The error should indicate timeout
        let err_msg = format!("{}", err);
        assert!(
            err_msg.contains("timed out") || err_msg.contains("timeout"),
            "Error should mention timeout, got: {}",
            err_msg
        );
    }

    /// A `CodeVerifier` whose toolchain probe always reports the toolchain
    /// missing. Used to exercise the absent-toolchain contract without
    /// touching the process-wide environment.
    struct ToolchainUnavailableVerifier;

    #[async_trait::async_trait]
    impl CodeVerifier for ToolchainUnavailableVerifier {
        fn toolchain_available(&self) -> Result<(), String> {
            Err("rustc not found".to_string())
        }

        fn verify(&self, _path: &str) -> Result<CompilationResult, CodeVerifierError> {
            Err(CodeVerifierError::ToolchainUnavailable("rustc".to_string()))
        }

        async fn verify_with_timeout(
            &self,
            _path: &str,
            _timeout_secs: u64,
        ) -> Result<CompilationResult, CodeVerifierError> {
            Err(CodeVerifierError::ToolchainUnavailable("rustc".to_string()))
        }
    }

    /// Test that a missing toolchain results in an error with the expected message.
    ///
    /// This used to strip `rustc` out of `PATH` and restore it afterwards,
    /// which made it the one test in this module that mutated process-global
    /// state. `#[serial]` only orders the three `#[serial]` tests in this
    /// module against each other, not against the other ~2200 lib tests
    /// running concurrently, so the window while `PATH` lacked rustc was
    /// visible to any sibling that reached the availability check. A sibling
    /// then received `rustc not found` for a request that should have
    /// succeeded, and failed for a reason unrelated to its own subject — that
    /// is how `test_retrieve_and_verify_deterministic` failed in merge-gate
    /// while passing in isolation.
    ///
    /// The precondition is now injected through the port, which is where it
    /// belongs: the service already depends on a `CodeVerifier`, so the
    /// toolchain state is the verifier's to report. No environment is touched,
    /// and the test is deterministic instead of timing-dependent.
    #[tokio::test]
    async fn test_retrieve_and_verify_rustc_not_found() {
        let temp_dir = TempDir::new().unwrap();
        let rs_file = temp_dir.path().join("test.rs");
        fs::write(
            &rs_file,
            "pub fn greet() -> String { String::from(\"hello\") }",
        )
        .unwrap();

        let service = FileOperationsService::new(
            temp_dir.path().to_string_lossy().to_string(),
            Arc::new(InputValidator::new().with_workspace(vec![temp_dir.path().to_path_buf()])),
            Arc::new(ToolchainUnavailableVerifier),
            Arc::new(TreeSitterSyntaxAnalysis::new()),
        );

        let input = RetrieveAndVerifyRequest {
            query: "fn greet".to_string(),
            language: "rust".to_string(),
            max_results: 20,
            verify: true,
        };

        let result = service.retrieve_and_verify(input).await;

        // Should get an error about rustc not found
        assert!(result.is_err(), "Should error when rustc not found");
        let err_msg = format!("{}", result.unwrap_err());
        assert!(
            err_msg.to_lowercase().contains("rustc")
                && err_msg.to_lowercase().contains("not found"),
            "Error should mention 'rustc not found', got: {}",
            err_msg
        );
    }

    /// Test that verifies the kill-on-drop semantics for rustc subprocess.
    /// When verify_rust_file_with_timeout times out, the rustc subprocess must be killed
    /// and not linger as an orphan process.
    ///
    /// This test runs multiple timeout-triggered verifications and ensures that
    /// rustc processes do not accumulate (which would indicate orphans).
    // #[serial] is no longer load-bearing here, and that is the point. This
    // used to sample machine-wide `pgrep rustc` and fail if more than two new
    // PIDs appeared, which meant any `rustc` anywhere on the box — a parallel
    // cargo in another checkout, the integration lane compiling the next
    // feature-matrix arm — could trip it. It failed at `core-no-default` with
    // three new PIDs and passed minutes later on an idle machine, unchanged.
    //
    // The guard now samples only this process's own children, which is what
    // "no orphaned rustc from this test" actually means. `RustVerifier` spawns
    // through `tokio::process::Command`, so its rustc is a direct child here,
    // and `pgrep -P <self>` names it without naming anyone else's.
    #[tokio::test]
    #[serial]
    async fn test_verify_rust_file_subprocess_killed_on_timeout() {
        use std::process::Command;

        let temp_dir = TempDir::new().unwrap();
        let rs_file = temp_dir.path().join("deep.rs");
        // Source that triggers actual compilation work
        let source = r#"
            pub const DEPTH: usize = 100;
            pub fn recursive_deep(n: usize) -> usize {
                if n == 0 { 0 } else { 1 + recursive_deep(n - 1) }
            }
            pub struct DeepTree { pub left: Box<DeepTree>, pub right: Box<DeepTree> }
        "#;
        fs::write(&rs_file, source).unwrap();

        let service = test_service_in_temp_dir(&temp_dir);

        // The rustc processes this test can possibly have orphaned: our own
        // children. Scoping the sample to them is what turns this from a
        // machine-wide count into a guard with teeth.
        let own_rustc_pids = || -> Vec<i32> {
            Command::new("pgrep")
                .args(["-P", &std::process::id().to_string(), "rustc"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        };

        // Run multiple timeout iterations - if kill_on_drop works, process count
        // should remain stable. If orphans occur, count will grow with each iteration.
        let iterations = 5;
        let rustc_pids_before = own_rustc_pids();

        for i in 0..iterations {
            // Use 0 timeout to trigger immediate timeout
            let result = service
                .verify_rust_file_with_timeout(rs_file.to_str().unwrap(), 0)
                .await;
            assert!(
                result.is_err(),
                "Iteration {}: Timeout should cause error",
                i
            );

            // Small delay to allow OS to reap any killed processes
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }

        // Give extra time for any orphans to be reaped
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;

        let rustc_pids_after = own_rustc_pids();

        // Check that no NEW rustc PIDs appear (orphans would create new PIDs not in baseline)
        let new_pids: Vec<i32> = rustc_pids_after
            .iter()
            .filter(|pid| !rustc_pids_before.contains(pid))
            .copied()
            .collect();

        // These are our own children, so there is no allowance and no
        // "could be somebody else's process" escape hatch: `kill_on_drop`
        // either reaped every rustc this test started or it did not.
        assert!(
            new_pids.is_empty(),
            "orphaned rustc processes from this test: {:?}. kill_on_drop is \
             not reaping every child it spawned.",
            new_pids
        );
    }

    // ─────────────────────────────────────────────────────────────────────
    // H4.0 — RED characterization tests for read_file contract.
    //
    // Each test pins ONE expected behavior. After H4.1 fixes the contract,
    // these tests must STILL pass (they characterize the desired behavior,
    // not the broken behavior). Tests that currently pass reflect the
    // accidentally-correct path; tests that currently fail pin the defect.
    //
    // Run with:
    //   cargo test -p cognicode-core --lib \
    //       application::services::file_operations::tests::h4_red
    // ─────────────────────────────────────────────────────────────────────

    /// Helper: write a file with exactly `n` lines (each line is its 1-based index).
    fn write_n_line_file(dir: &TempDir, name: &str, n: usize) -> std::path::PathBuf {
        let path = dir.path().join(name);
        let mut f = std::fs::File::create(&path).unwrap();
        for i in 1..=n {
            writeln!(f, "line {:06}", i).unwrap();
        }
        path
    }

    mod h4_red {
        use super::*;

        /// File < 500 lines: full content returned, no truncation, no continuation.
        #[test]
        fn small_file_full_content_no_truncation() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "small.txt", 100);
            let service = test_service_in_temp_dir(&dir);

            let result = service
                .read_file(ReadFileRequest {
                    path: path.to_str().unwrap().to_string(),
                    mode: Some(ReadMode::Raw),

                    ..Default::default()
                })
                .unwrap();

            assert_eq!(result.total_lines, 100);
            assert_eq!(result.start_line, 1);
            assert_eq!(result.end_line, 100);
            assert!(
                !result.truncated,
                "100-line file must NOT be reported as truncated"
            );
            assert!(
                !result.has_more,
                "100-line file must NOT advertise has_more"
            );
            assert!(result.next_token.is_none(), "no continuation expected");
            assert_eq!(result.content.lines().count(), 100);
        }

        /// File of exactly 500 lines: full content, NOT clamped (file fits the cap).
        #[test]
        fn file_exactly_500_lines_complete() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "exactly500.txt", 500);
            let service = test_service_in_temp_dir(&dir);

            let result = service
                .read_file(ReadFileRequest {
                    path: path.to_str().unwrap().to_string(),
                    mode: Some(ReadMode::Raw),

                    ..Default::default()
                })
                .unwrap();

            assert_eq!(result.total_lines, 500);
            assert_eq!(result.start_line, 1);
            assert_eq!(result.end_line, 500);
            assert!(
                !result.truncated,
                "exactly-500-line file must NOT be truncated"
            );
            assert!(!result.has_more);
            assert!(result.next_token.is_none());
            assert_eq!(result.content.lines().count(), 500);
        }

        /// File of 501 lines: PIN. The current implementation silently clamps
        /// to end_line=500, returns only 500 lines, sets truncated=false (because
        /// content < 100k bytes) and does NOT advertise has_more/next_token.
        /// After H4.1: truncated=true AND has_more=true AND next_token=Some(...)
        /// so the caller can recover the remaining 1 line.
        #[test]
        fn file_501_lines_must_advertise_continuation() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "five_hundred_one.txt", 501);
            let service = test_service_in_temp_dir(&dir);

            let result = service
                .read_file(ReadFileRequest {
                    path: path.to_str().unwrap().to_string(),
                    mode: Some(ReadMode::Raw),

                    ..Default::default()
                })
                .unwrap();

            assert_eq!(result.total_lines, 501);
            assert!(result.end_line <= 501);
            // PIN: after fix, truncated must be true because we did NOT return
            // everything the file contains (501 > 500 in a default read).
            assert!(
                result.truncated,
                "501-line file read without explicit chunk_size must report truncated=true"
            );
            // PIN: after fix, has_more must be true so the caller knows there
            // is more content recoverable via the continuation token.
            assert!(
                result.has_more,
                "501-line file must advertise has_more=true (caller needs the missing line 501)"
            );
            // PIN: after fix, next_token must be Some so the caller can fetch it.
            assert!(
                result.next_token.is_some(),
                "501-line file must ship a next_token when has_more=true"
            );
        }

        /// File > 1000 lines: same contract — truncated=true, has_more=true, next_token=Some.
        /// The 500-line silent clamp must be replaced by an honest continuation contract.
        #[test]
        fn file_over_1000_lines_must_advertise_continuation() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "big.txt", 1500);
            let service = test_service_in_temp_dir(&dir);

            let result = service
                .read_file(ReadFileRequest {
                    path: path.to_str().unwrap().to_string(),
                    mode: Some(ReadMode::Raw),

                    ..Default::default()
                })
                .unwrap();

            assert_eq!(result.total_lines, 1500);
            assert!(
                result.truncated,
                "1500-line file must report truncated=true"
            );
            assert!(
                result.has_more,
                "1500-line file must advertise has_more=true"
            );
            assert!(
                result.next_token.is_some(),
                "1500-line file must ship a next_token"
            );
        }

        /// Explicit end_line > 500: PIN. Today this is silently clamped to 500.
        /// After H4.1: the explicit range is honored end-to-end (the contract
        /// says: explicit end_line is the user's intent — don't second-guess).
        #[test]
        fn explicit_end_line_above_500_must_be_honored() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "rng.txt", 800);
            let service = test_service_in_temp_dir(&dir);

            let result = service
                .read_file(ReadFileRequest {
                    path: path.to_str().unwrap().to_string(),
                    start_line: Some(1),
                    end_line: Some(700),
                    mode: Some(ReadMode::Raw),

                    ..Default::default()
                })
                .unwrap();

            assert_eq!(result.total_lines, 800);
            assert_eq!(
                result.end_line, 700,
                "explicit end_line=700 must be honored, not silently clamped to 500"
            );
            assert!(
                !result.truncated,
                "explicit end_line=700 < total=800 must NOT be reported as truncated"
            );
            assert!(!result.has_more);
            assert_eq!(result.content.lines().count(), 700);
        }

        /// Range starting after line 500: must succeed and return only that slice.
        #[test]
        fn range_starting_after_500_returns_that_slice() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "rng.txt", 800);
            let service = test_service_in_temp_dir(&dir);

            let result = service
                .read_file(ReadFileRequest {
                    path: path.to_str().unwrap().to_string(),
                    start_line: Some(600),
                    end_line: Some(700),
                    mode: Some(ReadMode::Raw),

                    ..Default::default()
                })
                .unwrap();

            assert_eq!(result.start_line, 600);
            assert_eq!(result.end_line, 700);
            assert!(!result.truncated);
            assert_eq!(result.content.lines().count(), 101);
            assert!(result.content.starts_with("line 000600"));
            assert!(result.content.contains("line 000700"));
            assert!(!result.content.contains("line 000599"));
            assert!(!result.content.contains("line 000701"));
        }

        /// Last fragment and real end of file: caller asks for end_line > total_lines.
        /// The response must report end_line=total_lines and NOT mark truncated.
        #[test]
        fn range_past_eof_returns_eof_not_truncated() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "rng.txt", 100);
            let service = test_service_in_temp_dir(&dir);

            let result = service
                .read_file(ReadFileRequest {
                    path: path.to_str().unwrap().to_string(),
                    start_line: Some(50),
                    end_line: Some(700),
                    mode: Some(ReadMode::Raw),

                    ..Default::default()
                })
                .unwrap();

            assert_eq!(result.total_lines, 100);
            assert_eq!(result.end_line, 100, "response must stop at the real EOF");
            assert!(
                !result.truncated,
                "EOF reached on an explicit range must NOT be reported as truncated"
            );
            assert!(!result.has_more);
            assert_eq!(result.content.lines().count(), 51);
        }

        /// Continuation round-trip: read chunk, follow token, recover full file.
        /// After H4.1: this must reconstruct exactly the original bytes.
        #[test]
        fn continuation_roundtrip_recovers_full_file() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "cont.txt", 1200);
            let service = test_service_in_temp_dir(&dir);
            let expected = std::fs::read_to_string(&path).unwrap();

            let mut acc = String::new();
            let mut token: Option<String> = None;
            let mut pages = 0;
            loop {
                pages += 1;
                let r = service
                    .read_file(ReadFileRequest {
                        path: path.to_str().unwrap().to_string(),
                        mode: Some(ReadMode::Raw),
                        continuation_token: token.clone(),

                        ..Default::default()
                    })
                    .unwrap();
                acc.push_str(&r.content);
                if !r.has_more {
                    assert!(
                        r.next_token.is_none(),
                        "has_more=false → next_token must be None"
                    );
                    break;
                }
                assert!(
                    r.next_token.is_some(),
                    "has_more=true requires a next_token (cannot advertise continuation we cannot serve)"
                );
                token = r.next_token.clone();
                if pages > 50 {
                    panic!("runaway pagination (>50 pages)");
                }
            }

            assert_eq!(
                acc, expected,
                "after {} pages the reconstructed content must equal the original file",
                pages
            );
        }

        /// UTF-8 content: characters must survive the read unmodified, even when
        /// the file exceeds 500 lines and requires continuation.
        #[test]
        fn utf8_content_survives_continuation() {
            let dir = TempDir::new().unwrap();
            let path = dir.path().join("utf8.txt");
            {
                let mut f = std::fs::File::create(&path).unwrap();
                for i in 1..=800 {
                    writeln!(f, "café — línea {}", i).unwrap();
                }
            }
            let service = test_service_in_temp_dir(&dir);
            let expected = std::fs::read_to_string(&path).unwrap();

            let mut acc = String::new();
            let mut token: Option<String> = None;
            loop {
                let r = service
                    .read_file(ReadFileRequest {
                        path: path.to_str().unwrap().to_string(),
                        mode: Some(ReadMode::Raw),
                        continuation_token: token.clone(),

                        ..Default::default()
                    })
                    .unwrap();
                acc.push_str(&r.content);
                if !r.has_more {
                    break;
                }
                token = r.next_token.clone();
            }
            assert_eq!(acc, expected, "UTF-8 must survive multi-page reads");
        }

        /// Stale or fake continuation token must be rejected, not silently
        /// misread. The current decoder path already does this; H4.1 keeps it.
        #[test]
        fn invalid_continuation_token_is_rejected() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "fake.txt", 100);
            let service = test_service_in_temp_dir(&dir);

            let r = service.read_file(ReadFileRequest {
                path: path.to_str().unwrap().to_string(),
                mode: Some(ReadMode::Raw),
                continuation_token: Some("not-a-real-token".to_string()),

                ..Default::default()
            });
            assert!(r.is_err(), "invalid continuation_token must yield an error");
        }

        // ---- H4.2 — token binding hardening ---------------------------

        /// Helper: read the first page of a file, returning the issued continuation
        /// token. Used by the cross-file and cross-workspace regression tests below.
        fn first_page_token(service: &FileOperationsService, path: &str) -> String {
            let r = service
                .read_file(ReadFileRequest {
                    path: path.to_string(),
                    mode: Some(ReadMode::Raw),
                    ..Default::default()
                })
                .expect("first-page read should succeed");
            r.next_token.expect("truncated file must emit a token")
        }

        #[test]
        fn h42_token_for_other_file_is_rejected() {
            let dir = TempDir::new().unwrap();
            let path_a = write_n_line_file(&dir, "a.txt", 800);
            let path_b = write_n_line_file(&dir, "b.txt", 800);
            let service = test_service_in_temp_dir(&dir);

            // Token issued for a.txt ...
            let tok = first_page_token(&service, path_a.to_str().unwrap());
            // ... used to read b.txt → must be rejected.
            let r = service.read_file(ReadFileRequest {
                path: path_b.to_str().unwrap().to_string(),
                mode: Some(ReadMode::Raw),
                continuation_token: Some(tok),
                ..Default::default()
            });
            assert!(r.is_err(), "cross-file token must be rejected");
        }

        #[test]
        fn h42_token_with_oversize_offset_is_rejected() {
            // Hand-craft a token with offset above MAX_TOKEN_OFFSET_BYTES (256 MiB).
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "fake.txt", 100);
            let service = test_service_in_temp_dir(&dir);

            // We can't easily reach the private encode_token from outside the
            // module, so we go through the public decode path: build a base64
            // JSON envelope with an over-limit offset and supply it directly.
            use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
            let payload = serde_json::json!({
                "mode": "Paginated",
                "path": path.to_str().unwrap(),
                "offset": 300 * 1024 * 1024,
                "chunk_size": 500
            });
            let bytes = serde_json::to_vec(&payload).unwrap();
            let tok = BASE64.encode(bytes);

            let r = service.read_file(ReadFileRequest {
                path: path.to_str().unwrap().to_string(),
                mode: Some(ReadMode::Raw),
                continuation_token: Some(tok),
                ..Default::default()
            });
            assert!(r.is_err(), "oversize offset token must be rejected");
        }

        #[test]
        fn h42_token_with_oversize_chunk_is_rejected() {
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "fake.txt", 100);
            let service = test_service_in_temp_dir(&dir);

            use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
            let payload = serde_json::json!({
                "mode": "Paginated",
                "path": path.to_str().unwrap(),
                "offset": 0,
                "chunk_size": 32 * 1024 * 1024
            });
            let bytes = serde_json::to_vec(&payload).unwrap();
            let tok = BASE64.encode(bytes);

            let r = service.read_file(ReadFileRequest {
                path: path.to_str().unwrap().to_string(),
                mode: Some(ReadMode::Raw),
                continuation_token: Some(tok),
                ..Default::default()
            });
            assert!(r.is_err(), "oversize chunk_size token must be rejected");
        }

        #[test]
        fn h42_legacy_chunked_token_still_accepted() {
            // A pre-H4.2 client might emit a token WITHOUT the `mode` field.
            // `#[serde(default)]` on ContinuationToken.mode defaults to
            // Chunked, and validate_token_binding does not refuse on mode —
            // so a valid Chunked token must still be honored.
            let dir = TempDir::new().unwrap();
            let path = write_n_line_file(&dir, "fake.txt", 600);
            let service = test_service_in_temp_dir(&dir);

            use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
            // Note: no `mode` field. This is the legacy shape.
            let payload = serde_json::json!({
                "path": path.to_str().unwrap(),
                "offset": 0,
                "chunk_size": 4096
            });
            let bytes = serde_json::to_vec(&payload).unwrap();
            let tok = BASE64.encode(bytes);

            let r = service.read_file(ReadFileRequest {
                path: path.to_str().unwrap().to_string(),
                mode: Some(ReadMode::Raw),
                continuation_token: Some(tok),
                ..Default::default()
            });
            assert!(r.is_ok(), "legacy Chunked token must still decode and read");
        }
    }
}
