//! File Operations Handlers - MCP handlers for LLM-friendly file operations
//!
//! This module provides the 5 MCP tool handlers:
//! - read_file: Smart file reading with semantic modes
//! - write_file: Atomic file writes with workspace safety
//! - edit_file: String-replacement edits with tree-sitter validation
//! - search_content: Regex/literal search with .gitignore awareness
//! - list_files: Directory listing with .gitignore filtering
//!
//! Each handler is wrapped in instrument_tool for OTel metrics collection.
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(clippy::single_char_add_str)]

use std::sync::Arc;

use crate::application::dto::EditVerification;
use crate::application::error::AppError;
use crate::application::services::analyze::read_coverage;
use crate::application::services::file_operations::FileOperationsService;
use crate::infrastructure::telemetry::{ToolError, get_global_metrics, instrument_tool};
use crate::infrastructure::verification::RustVerifier;
use crate::interface::coverage::CoverageInfo;
use crate::interface::mcp::handlers::{HandlerContext, HandlerError, HandlerResult};
use crate::interface::mcp::schemas::{
    EditFileInput, EditFileOutput, ListFilesInput, ListFilesOutput, ReadFileInput, ReadFileOutput,
    RetrieveAndVerifyInput, RetrieveAndVerifyOutput, SearchContentInput, SearchContentOutput,
    WriteFileInput, WriteFileOutput,
};

/// The name the metric gives the error.
///
/// The metric needs to know what class of failure it is counting, and that
/// is all it needs: the error itself travels on untouched, so the client
/// still receives the category the service produced. Naming the error here,
/// where the metric is recorded, is what lets the caller keep its own error
/// type instead of converting it into a telemetry type and rebuilding it
/// afterwards.
fn app_error_to_tool_error(e: &AppError) -> ToolError {
    ToolError::new(e.category(), e.to_string())
}

/// Handler for read_file tool
///
/// Smart file reader with semantic modes. Use INSTEAD of generic file reads:
/// - 'raw' mode: Returns file content as-is with line numbers
/// - 'outline' mode: Returns hierarchical structure (functions, classes)
/// - 'symbols' mode: Extracts function/class signatures only
/// - 'compressed' mode: Token-efficient summaries for large files
#[cognicode_macros::aix_tool(
    name = "read_file",
    description = "Smart file reader with semantic modes.",
    input_schema = ReadFileInput
)]
pub async fn handle_read_file(
    ctx: &HandlerContext,
    input: ReadFileInput,
) -> HandlerResult<ReadFileOutput> {
    let service = ctx.file_ops_service().clone().unwrap_or_else(|| {
        Arc::new(FileOperationsService::new(
            ctx.working_dir().to_string_lossy().as_ref(),
            ctx.validator().clone(),
            Arc::new(RustVerifier::new()),
            Arc::new(
                crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis::new(),
            ),
        ))
    });
    let metrics = match get_global_metrics() {
        Some(m) => m,
        None => {
            // No metrics available, call service directly
            let dto_input = crate::application::dto::ReadFileRequest::try_from(input)
                .map_err(HandlerError::InvalidInput)?;
            let dto_result = service.read_file(dto_input).map_err(HandlerError::App)?;
            return Ok(dto_result.into());
        }
    };
    let mode = input.mode.clone();
    let dto_input = crate::application::dto::ReadFileRequest::try_from(input)
        .map_err(HandlerError::InvalidInput)?;

    let result = instrument_tool(
        &metrics,
        "read_file",
        async { service.read_file(dto_input) },
        app_error_to_tool_error,
    )
    .await;

    match result {
        Ok(output) => {
            let mcp_output: ReadFileOutput = output.into();
            metrics.record_bytes_read(
                mcp_output.metadata.size as f64,
                mode.as_deref().unwrap_or("raw"),
            );
            Ok(mcp_output)
        }
        Err(e) => Err(HandlerError::App(e)),
    }
}

/// Handler for write_file tool
///
/// Create or overwrite files within the workspace. Validates paths and creates
/// parent directories. Returns metadata only — token-efficient.
#[cognicode_macros::aix_tool(
    name = "write_file",
    description = "Create or overwrite files within the workspace.",
    input_schema = WriteFileInput
)]
pub async fn handle_write_file(
    ctx: &HandlerContext,
    input: WriteFileInput,
) -> HandlerResult<WriteFileOutput> {
    let service = ctx.file_ops_service().clone().unwrap_or_else(|| {
        Arc::new(FileOperationsService::new(
            ctx.working_dir().to_string_lossy().as_ref(),
            ctx.validator().clone(),
            Arc::new(RustVerifier::new()),
            Arc::new(
                crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis::new(),
            ),
        ))
    });
    let metrics = match get_global_metrics() {
        Some(m) => m,
        None => {
            let dto_input: crate::application::dto::WriteFileRequest = input.into();
            let dto_result = service.write_file(dto_input).map_err(HandlerError::App)?;
            return Ok(dto_result.into());
        }
    };
    let dto_input: crate::application::dto::WriteFileRequest = input.into();

    let result = instrument_tool(
        &metrics,
        "write_file",
        async { service.write_file(dto_input) },
        app_error_to_tool_error,
    )
    .await;

    match result {
        Ok(output) => {
            let mcp_output: WriteFileOutput = output.into();
            metrics.record_bytes_written(mcp_output.bytes_written as f64);
            Ok(mcp_output)
        }
        Err(e) => Err(HandlerError::App(e)),
    }
}

/// Handler for edit_file tool
///
/// Edit files with syntax validation. Use INSTEAD of generic string replacement:
/// - Validates the result with tree-sitter to catch syntax errors before saving
/// - Supports multiple edits in one call
/// - Rejects edits that would cause syntax errors
#[cognicode_macros::aix_tool(
    name = "edit_file",
    description = "Edit files with syntax validation.",
    input_schema = EditFileInput
)]
pub async fn handle_edit_file(
    ctx: &HandlerContext,
    input: EditFileInput,
) -> HandlerResult<EditFileOutput> {
    let service = ctx.file_ops_service().clone().unwrap_or_else(|| {
        Arc::new(FileOperationsService::new(
            ctx.working_dir().to_string_lossy().as_ref(),
            ctx.validator().clone(),
            Arc::new(RustVerifier::new()),
            Arc::new(
                crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis::new(),
            ),
        ))
    });
    let metrics = match get_global_metrics() {
        Some(m) => m,
        None => {
            let dto_input: crate::application::dto::EditFileRequest = input.into();
            let dto_result = service.edit_file(dto_input).map_err(HandlerError::App)?;
            return Ok(dto_result.into());
        }
    };
    let dto_input: crate::application::dto::EditFileRequest = input.into();

    let result = instrument_tool(
        &metrics,
        "edit_file",
        async { service.edit_file(dto_input) },
        app_error_to_tool_error,
    )
    .await;

    match result {
        Ok(output) => {
            let mcp_output: EditFileOutput = output.into();
            if mcp_output.validation.verification == EditVerification::Rejected {
                metrics.record_edit_rejected("syntax_error");
            }
            if mcp_output.applied {
                metrics.record_bytes_written(mcp_output.bytes_changed as f64);
            }
            Ok(mcp_output)
        }
        Err(e) => Err(HandlerError::App(e)),
    }
}

/// The cursor tag of the content search: a token carrying another tag is
/// not a content-search cursor and is refused as garbled.
const SEARCH_CONTENT_CURSOR_TAG: &str = "sc";
/// The cursor payload version: bumping it without retiring the old read
/// would silently reinterpret old offsets, so an unknown `v` is refused.
const SEARCH_CONTENT_CURSOR_VERSION: u64 = 1;

/// Handler for search_content tool
///
/// Search file contents with .gitignore awareness. Use INSTEAD of grep:
/// - Automatically respects .gitignore
/// - Supports regex and literal patterns
/// - Returns matches with context lines and capped results
/// - A cut answer continues with a signed `continuation_token`, anchored
///   to the workspace and to the revision of the tree it was read from
#[cognicode_macros::aix_tool(
    name = "search_content",
    description = "Search file contents with .gitignore awareness.",
    input_schema = SearchContentInput
)]
pub async fn handle_search_content(
    ctx: &HandlerContext,
    input: SearchContentInput,
) -> HandlerResult<SearchContentOutput> {
    let continuation_token = input.continuation_token.clone();
    let dto_input: crate::application::dto::SearchContentRequest = input.into();
    let service = ctx.file_ops_service().clone().unwrap_or_else(|| {
        Arc::new(FileOperationsService::new(
            ctx.working_dir().to_string_lossy().as_ref(),
            ctx.validator().clone(),
            Arc::new(RustVerifier::new()),
            Arc::new(
                crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis::new(),
            ),
        ))
    });

    // The cursor's anchors: this workspace, and the revision of the tree
    // the page is read from. The revision is a content hash over the
    // candidate files the walk would visit, collected by walking the tree
    // and statting its files — no file is read for it — and it is the same
    // hash the page publishes, so a cursor minted against another tree
    // fails verification with its typed error: it does not resume, because
    // what it would resume into is not the stream that minted it.
    let cursor_ctx = crate::interface::cursor::CursorContext {
        workspace: ctx.working_dir().to_string_lossy().to_string(),
        snapshot: service
            .search_content_revision_off_the_runtime(&dto_input)
            .await
            .map_err(HandlerError::App)?,
    };

    // Verify the cursor BEFORE cutting the page: a refused page pays no
    // reads, and the refusal is the same typed error the rest of the
    // cursor surface speaks (`garbled`, `workspace_mismatch`,
    // `snapshot_expired`).
    let offset = match continuation_token.as_deref() {
        None => 0,
        Some(token) => {
            let refused = |reason: &str| {
                HandlerError::InvalidInput(format!(
                    "search_content continuation refused: garbled: {reason}"
                ))
            };
            let signed =
                crate::interface::cursor::verify_signed(token, &cursor_ctx).map_err(|e| {
                    HandlerError::InvalidInput(format!("search_content continuation refused: {e}"))
                })?;
            if signed.tag != SEARCH_CONTENT_CURSOR_TAG {
                return Err(refused("the token is not a search_content cursor"));
            }
            let v = signed
                .payload
                .get("v")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| refused("the cursor carries no payload version"))?;
            if v != SEARCH_CONTENT_CURSOR_VERSION {
                return Err(refused(&format!(
                    "cursor payload version {v} is not supported; this server speaks v{SEARCH_CONTENT_CURSOR_VERSION}"
                )));
            }
            // The offset indexes *this* query's stream. A token replayed
            // with another pattern would skip into a different sequence,
            // so it is refused rather than reinterpreted.
            let q = signed
                .payload
                .get("q")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            if q != crate::interface::cursor::short_hash(&dto_input.pattern) {
                return Err(HandlerError::InvalidInput(
                    "search_content continuation refused: garbled: the cursor was minted for a different query"
                        .into(),
                ));
            }
            signed
                .payload
                .get("o")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default() as usize
        }
    };

    let run = |service: Arc<FileOperationsService>,
               input: crate::application::dto::SearchContentRequest| async move {
        service
            .search_content_page_off_the_runtime(input, offset)
            .await
    };

    let result = match get_global_metrics() {
        None => run(Arc::clone(&service), dto_input.clone()).await,
        Some(metrics) => {
            instrument_tool(
                &metrics,
                "search_content",
                run(Arc::clone(&service), dto_input.clone()),
                app_error_to_tool_error,
            )
            .await
        }
    };

    match result {
        Ok(output) => {
            let coverage = crate::interface::coverage::CoverageInfo::of(
                &crate::application::services::analyze::read_coverage(&output.unread),
            );
            let total = output.total;
            let files_scanned = output.files_scanned;
            // A cut page mints the cursor that continues it; a page that
            // ended the stream publishes no token, so a chain of tokens
            // that never advances cannot exist.
            let next_continuation_token = output.has_more.then(|| {
                crate::interface::cursor::encode_signed(
                    &cursor_ctx,
                    SEARCH_CONTENT_CURSOR_TAG,
                    &serde_json::json!({
                        "v": SEARCH_CONTENT_CURSOR_VERSION,
                        "q": crate::interface::cursor::short_hash(&dto_input.pattern),
                        "o": output.next_offset,
                    }),
                )
            });
            if let Some(metrics) = get_global_metrics() {
                metrics.record_search_matches(total as f64, "mixed");
                metrics.record_files_scanned(files_scanned as f64);
            }
            Ok(SearchContentOutput {
                matches: output.matches,
                total,
                files_scanned,
                coverage,
                has_more: output.has_more,
                next_continuation_token,
            })
        }
        Err(e) => Err(HandlerError::App(e)),
    }
}

/// Handler for list_files tool
///
/// List project files with .gitignore awareness. Use INSTEAD of glob:
/// - Automatically respects .gitignore
/// - Returns metadata (size, modified time, language detection)
/// - Supports pagination
#[cognicode_macros::aix_tool(
    name = "list_files",
    description = "List project files with .gitignore awareness.",
    input_schema = ListFilesInput
)]
pub async fn handle_list_files(
    ctx: &HandlerContext,
    input: ListFilesInput,
) -> HandlerResult<ListFilesOutput> {
    let service = ctx.file_ops_service().clone().unwrap_or_else(|| {
        Arc::new(FileOperationsService::new(
            ctx.working_dir().to_string_lossy().as_ref(),
            ctx.validator().clone(),
            Arc::new(RustVerifier::new()),
            Arc::new(
                crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis::new(),
            ),
        ))
    });
    let metrics = match get_global_metrics() {
        Some(m) => m,
        None => {
            let dto_input: crate::application::dto::ListFilesRequest = input.into();
            let dto_result = service
                .list_files_off_the_runtime(dto_input)
                .await
                .map_err(HandlerError::App)?;
            return Ok(dto_result.into());
        }
    };
    let dto_input: crate::application::dto::ListFilesRequest = input.into();

    let result = instrument_tool(
        &metrics,
        "list_files",
        async { service.list_files_off_the_runtime(dto_input).await },
        app_error_to_tool_error,
    )
    .await;

    match result {
        Ok(output) => {
            let mcp_output: ListFilesOutput = output.into();
            metrics.record_files_scanned(mcp_output.total as f64);
            Ok(mcp_output)
        }
        Err(e) => Err(HandlerError::App(e)),
    }
}

/// Handler for retrieve_and_verify tool
///
/// Combines lexical search with sandboxed rustc verification:
/// - Uses existing search_content for retrieval (respects .gitignore)
/// - Verifies each .rs candidate via `rustc --edition 2021 --crate-type lib`
/// - The per-candidate timeout and the total budget of the call are the
///   ones the application declares (`application/services/verification.rs`);
///   they are not written here, because a second copy of a number in
///   prose is a number that drifts
/// - The walk of the tree happens off the runtime that serves the call
/// - Returns verified/rejected/skipped status per match; a candidate the
///   budget did not reach comes out `skipped`, with the reason that names
///   the bound that was reached, and a walk the budget cut is a hole in
///   the coverage
#[cognicode_macros::aix_tool(
    name = "retrieve_and_verify",
    description = "Search for code matching a query and verify Rust files via sandboxed rustc compilation.",
    input_schema = RetrieveAndVerifyInput
)]
pub async fn handle_retrieve_and_verify(
    ctx: &HandlerContext,
    input: RetrieveAndVerifyInput,
) -> HandlerResult<RetrieveAndVerifyOutput> {
    // Validate query is not empty
    if input.query.trim().is_empty() {
        return Err(HandlerError::InvalidInput(
            "Empty query not allowed".to_string(),
        ));
    }

    let service = ctx.file_ops_service().clone().unwrap_or_else(|| {
        Arc::new(FileOperationsService::new(
            ctx.working_dir().to_string_lossy().as_ref(),
            ctx.validator().clone(),
            Arc::new(RustVerifier::new()),
            Arc::new(
                crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis::new(),
            ),
        ))
    });

    // Convert MCP input to DTO
    let dto_input = crate::application::dto::RetrieveAndVerifyRequest {
        query: input.query,
        language: input.language,
        max_results: input.max_results,
        verify: input.verify,
    };

    // The walk of the tree runs off the runtime that serves the call, and
    // the verification is bounded by the budget of the tool.
    let dto_result = service
        .retrieve_and_verify(dto_input)
        .await
        .map_err(HandlerError::App)?;

    // Convert DTO result to MCP output. After T1-3, the dto and the
    // schema share a single canonical `VerificationStatus` (re-export);
    // the previous match was a no-op identity conversion.
    let coverage = CoverageInfo::of(&read_coverage(&dto_result.unread));
    let output = RetrieveAndVerifyOutput {
        results: dto_result
            .results
            .into_iter()
            .map(|r| crate::interface::mcp::schemas::VerifiedMatch {
                file: r.file,
                line: r.line,
                col: r.col,
                matched_text: r.matched_text,
                context: r.context,
                status: r.status,
                check_output: r.check_output,
                error_snippet: r.error_snippet,
                reason: r.reason,
            })
            .collect(),
        total: dto_result.total,
        verified_count: dto_result.verified_count,
        rejected_count: dto_result.rejected_count,
        skipped_count: dto_result.skipped_count,
        coverage,
    };

    Ok(output)
}

// ============================================================================
// Inline Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interface::mcp::handlers::HandlerContext;
    use crate::interface::mcp::schemas::{
        EditFileInput, FileEdit, ListFilesInput, ReadFileInput, SearchContentInput, WriteFileInput,
    };

    /// Helper to create a HandlerContext with workspace scoping
    fn create_test_context(temp_dir: &tempfile::TempDir) -> HandlerContext {
        HandlerContext::builder()
            .with_working_dir(temp_dir.path().to_path_buf())
            .build()
    }

    // ========================================================================
    // Security Boundary Enforcement Tests
    // ========================================================================

    mod security_boundary_tests {
        use super::*;

        #[tokio::test]
        async fn test_read_file_rejects_path_traversal() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            // Attempt path traversal to escape workspace
            let input = ReadFileInput {
                path: "../../etc/passwd".to_string(),
                start_line: None,
                end_line: None,
                mode: None,
                chunk_size: None,
                continuation_token: None,
            };

            let result = handle_read_file(&ctx, input).await;
            assert!(result.is_err(), "read_file should reject path traversal");
        }

        #[tokio::test]
        async fn test_read_file_rejects_directory_traversal() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            // Create a subdirectory and try to escape via ../
            std::fs::create_dir_all(temp_dir.path().join("subdir")).unwrap();

            let input = ReadFileInput {
                path: "../outside".to_string(),
                start_line: None,
                end_line: None,
                mode: None,
                chunk_size: None,
                continuation_token: None,
            };

            let result = handle_read_file(&ctx, input).await;
            assert!(
                result.is_err(),
                "read_file should reject directory traversal via ../"
            );
        }

        #[tokio::test]
        async fn test_read_file_rejects_absolute_path_outside_workspace() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let input = ReadFileInput {
                path: "/etc/passwd".to_string(),
                start_line: None,
                end_line: None,
                mode: None,
                chunk_size: None,
                continuation_token: None,
            };

            let result = handle_read_file(&ctx, input).await;
            assert!(
                result.is_err(),
                "read_file should reject absolute paths outside workspace"
            );
        }

        #[tokio::test]
        async fn test_read_file_rejects_symlink_to_outside() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            // Create a file outside workspace
            let outside_path = std::env::temp_dir().join("cognicode_test_outside.txt");
            std::fs::write(&outside_path, "outside content").unwrap();

            // Create a symlink inside workspace pointing to outside
            let symlink_path = temp_dir.path().join("link_to_outside");
            #[cfg(unix)]
            std::os::unix::fs::symlink(&outside_path, &symlink_path).unwrap();

            let input = ReadFileInput {
                path: symlink_path.to_string_lossy().to_string(),
                start_line: None,
                end_line: None,
                mode: None,
                chunk_size: None,
                continuation_token: None,
            };

            let result = handle_read_file(&ctx, input).await;
            // Symlink following should be blocked
            assert!(result.is_err(), "read_file should reject symlink following");

            // Cleanup
            let _ = std::fs::remove_file(outside_path);
        }

        #[tokio::test]
        async fn test_write_file_rejects_path_traversal() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let input = WriteFileInput {
                path: "../../evil.txt".to_string(),
                content: "malicious content".to_string(),
                create_dirs: Some(false),
                expected_content_hash: None,
            };

            let result = handle_write_file(&ctx, input).await;
            assert!(result.is_err(), "write_file should reject path traversal");
        }

        #[tokio::test]
        async fn test_write_file_rejects_absolute_path_outside_workspace() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let input = WriteFileInput {
                path: "/tmp/evil.txt".to_string(),
                content: "malicious content".to_string(),
                create_dirs: Some(false),
                expected_content_hash: None,
            };

            let result = handle_write_file(&ctx, input).await;
            assert!(
                result.is_err(),
                "write_file should reject absolute paths outside workspace"
            );
        }

        #[tokio::test]
        async fn test_edit_file_rejects_path_traversal() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let input = EditFileInput {
                path: "../../etc/passwd".to_string(),
                edits: vec![FileEdit {
                    old_string: "something".to_string(),
                    new_string: "replacement".to_string(),
                }],
                expected_content_hash: None,
            };

            let result = handle_edit_file(&ctx, input).await;
            assert!(result.is_err(), "edit_file should reject path traversal");
        }

        #[tokio::test]
        async fn test_search_content_rejects_path_traversal() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let input = SearchContentInput {
                continuation_token: None,
                pattern: "test".to_string(),
                path: Some("../../secrets".to_string()),
                file_glob: None,
                regex: Some(true),
                case_insensitive: Some(false),
                max_results: Some(50),
                context_lines: Some(2),
            };

            let result = handle_search_content(&ctx, input).await;
            assert!(
                result.is_err(),
                "search_content should reject path traversal"
            );
        }

        #[tokio::test]
        async fn test_list_files_rejects_path_traversal() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let input = ListFilesInput {
                path: Some("../../secrets".to_string()),
                glob: None,
                offset: None,
                limit: None,
                recursive: None,
                max_depth: None,
            };

            let result = handle_list_files(&ctx, input).await;
            assert!(result.is_err(), "list_files should reject path traversal");
        }
    }

    // ========================================================================
    // Read Modes Tests
    // ========================================================================

    mod read_modes_tests {
        use super::*;

        #[tokio::test]
        async fn test_read_file_raw_mode() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("test.txt");
            std::fs::write(&file_path, "line 1\nline 2\nline 3\n").unwrap();

            let input = ReadFileInput {
                path: file_path.to_str().unwrap().to_string(),
                start_line: None,
                end_line: None,
                mode: Some("raw".to_string()),
                chunk_size: None,
                continuation_token: None,
            };

            let result = handle_read_file(&ctx, input).await;
            assert!(result.is_ok(), "read_file raw mode should succeed");
            let output = result.unwrap();
            assert!(output.content.contains("line 1"));
            assert_eq!(output.mode, "raw");
        }

        #[tokio::test]
        async fn test_read_file_outline_mode() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("test.rs");
            std::fs::write(
                &file_path,
                "struct MyStruct { field: i32 }\nfn my_function() {}",
            )
            .unwrap();

            let input = ReadFileInput {
                path: file_path.to_str().unwrap().to_string(),
                start_line: None,
                end_line: None,
                mode: Some("outline".to_string()),
                chunk_size: None,
                continuation_token: None,
            };

            let result = handle_read_file(&ctx, input).await;
            assert!(result.is_ok(), "read_file outline mode should succeed");
            let output = result.unwrap();
            assert!(output.total_lines > 0);
        }

        #[tokio::test]
        async fn test_read_file_symbols_mode() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("test.rs");
            std::fs::write(
                &file_path,
                "struct MyStruct {}\nfn my_function() {}\nconst MY_CONST: i32 = 42;",
            )
            .unwrap();

            let input = ReadFileInput {
                path: file_path.to_str().unwrap().to_string(),
                start_line: None,
                end_line: None,
                mode: Some("symbols".to_string()),
                chunk_size: None,
                continuation_token: None,
            };

            let result = handle_read_file(&ctx, input).await;
            assert!(result.is_ok(), "read_file symbols mode should succeed");
            let output = result.unwrap();
            // Symbols mode should extract function/struct signatures
            assert!(
                output.content.contains("struct") || output.content.contains("fn"),
                "symbols mode should contain struct or fn"
            );
        }

        #[tokio::test]
        async fn test_read_file_compressed_mode() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("test.txt");
            // Create a file with many lines
            let mut content = String::from("// Header\n");
            for i in 0..100 {
                content.push_str(&format!("// Comment line {}\n", i));
                content.push_str(&format!("function_{}();\n", i));
                content.push_str("\n"); // blank line
            }
            std::fs::write(&file_path, &content).unwrap();

            let input = ReadFileInput {
                path: file_path.to_str().unwrap().to_string(),
                start_line: None,
                end_line: None,
                mode: Some("compressed".to_string()),
                chunk_size: None,
                continuation_token: None,
            };

            let result = handle_read_file(&ctx, input).await;
            assert!(result.is_ok(), "read_file compressed mode should succeed");
            let output = result.unwrap();
            // Compressed mode should significantly reduce content
            assert!(
                output.content.len() < content.len(),
                "compressed mode should reduce content size"
            );
        }
    }

    // ========================================================================
    // Write Operations Tests
    // ========================================================================

    mod write_operations_tests {
        use super::*;

        #[tokio::test]
        async fn test_write_file_atomic_write() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("new_file.txt");

            let input = WriteFileInput {
                path: file_path.to_str().unwrap().to_string(),
                content: "atomic content".to_string(),
                create_dirs: Some(false),
                expected_content_hash: None,
            };

            let result = handle_write_file(&ctx, input).await;
            assert!(result.is_ok(), "write_file should succeed for new file");

            let output = result.unwrap();
            assert_eq!(output.bytes_written, "atomic content".len() as u64);
            assert!(std::path::Path::new(&output.metadata.path).exists());
        }

        #[tokio::test]
        async fn test_write_file_creates_parent_dirs() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir
                .path()
                .join("deep")
                .join("nested")
                .join("dir")
                .join("file.txt");

            let input = WriteFileInput {
                path: file_path.to_str().unwrap().to_string(),
                content: "content with parent dirs".to_string(),
                create_dirs: Some(true),
                expected_content_hash: None,
            };

            let result = handle_write_file(&ctx, input).await;
            assert!(
                result.is_ok(),
                "write_file with create_dirs=true should succeed"
            );
            assert!(file_path.exists());
        }

        #[tokio::test]
        async fn test_write_file_overwrites_existing() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("existing.txt");
            std::fs::write(&file_path, "original content").unwrap();

            let input = WriteFileInput {
                path: file_path.to_str().unwrap().to_string(),
                content: "new content".to_string(),
                create_dirs: Some(false),
                expected_content_hash: None,
            };

            let result = handle_write_file(&ctx, input).await;
            assert!(
                result.is_ok(),
                "write_file should succeed for existing file"
            );

            let content = std::fs::read_to_string(&file_path).unwrap();
            assert_eq!(content, "new content");
        }
    }

    // ========================================================================
    // Edit Operations Tests
    // ========================================================================

    mod edit_operations_tests {
        use super::*;

        #[tokio::test]
        async fn test_edit_file_valid_tree_sitter_edit() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("test.rs");
            std::fs::write(&file_path, "fn old_name() {}").unwrap();

            let input = EditFileInput {
                path: file_path.to_str().unwrap().to_string(),
                edits: vec![FileEdit {
                    old_string: "old_name".to_string(),
                    new_string: "new_name".to_string(),
                }],
                expected_content_hash: None,
            };

            let result = handle_edit_file(&ctx, input).await;
            assert!(result.is_ok(), "edit_file should succeed for valid edit");

            let output = result.unwrap();
            assert!(output.applied || output.validation.passed);
        }

        #[tokio::test]
        async fn test_edit_file_validation() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("test.rs");
            std::fs::write(&file_path, "fn test() {}").unwrap();

            let input = EditFileInput {
                path: file_path.to_str().unwrap().to_string(),
                edits: vec![FileEdit {
                    old_string: "fn test() {}".to_string(),
                    new_string: "fn test() { ".to_string(), // Missing closing brace
                }],
                expected_content_hash: None,
            };

            let result = handle_edit_file(&ctx, input).await;
            assert!(
                result.is_ok(),
                "edit_file should return result even for invalid"
            );

            let output = result.unwrap();
            // Validation should fail for syntax error
            assert!(
                !output.validation.passed || !output.applied,
                "invalid edit should fail validation"
            );
        }

        #[tokio::test]
        async fn test_edit_file_handles_no_match_gracefully() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("test.txt");
            std::fs::write(&file_path, "Hello World").unwrap();

            let input = EditFileInput {
                path: file_path.to_str().unwrap().to_string(),
                edits: vec![FileEdit {
                    old_string: "nonexistent_string".to_string(),
                    new_string: "replacement".to_string(),
                }],
                expected_content_hash: None,
            };

            let result = handle_edit_file(&ctx, input).await;
            assert!(
                result.is_ok(),
                "edit_file should handle no match gracefully"
            );

            let output = result.unwrap();
            assert!(!output.applied, "edit should not be applied when no match");
            assert!(output.preview.is_some() || output.reason.is_some());
        }

        #[tokio::test]
        async fn test_edit_file_multiple_edits() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            let file_path = temp_dir.path().join("test.txt");
            std::fs::write(&file_path, "foo bar baz").unwrap();

            let input = EditFileInput {
                path: file_path.to_str().unwrap().to_string(),
                edits: vec![
                    FileEdit {
                        old_string: "foo".to_string(),
                        new_string: "qux".to_string(),
                    },
                    FileEdit {
                        old_string: "bar".to_string(),
                        new_string: "quux".to_string(),
                    },
                ],
                expected_content_hash: None,
            };

            let result = handle_edit_file(&ctx, input).await;
            assert!(
                result.is_ok(),
                "edit_file with multiple edits should succeed"
            );
        }
    }

    // ========================================================================
    // Search Operations Tests
    // ========================================================================

    mod search_operations_tests {
        use super::*;

        #[tokio::test]
        async fn test_search_content_regex_search() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            std::fs::write(
                temp_dir.path().join("test.txt"),
                "item_one: value1\nitem_two: value2\nitem_ten: value10",
            )
            .unwrap();

            let input = SearchContentInput {
                continuation_token: None,
                pattern: r"item_\w+".to_string(),
                path: None,
                file_glob: Some("*.txt".to_string()),
                regex: Some(true),
                case_insensitive: Some(false),
                max_results: Some(50),
                context_lines: Some(0),
            };

            let result = handle_search_content(&ctx, input).await;
            assert!(result.is_ok(), "search_content regex should succeed");

            let output = result.unwrap();
            assert_eq!(output.total, 3, "should find all 3 items with regex");
        }

        #[tokio::test]
        async fn test_search_content_literal_search() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            std::fs::write(
                temp_dir.path().join("test.txt"),
                "item_one: value1\nitem_two: value2\nitem_ten: value10",
            )
            .unwrap();

            // Use literal search (regex = false)
            let input = SearchContentInput {
                continuation_token: None,
                pattern: "item_one".to_string(),
                path: None,
                file_glob: Some("*.txt".to_string()),
                regex: Some(false),
                case_insensitive: Some(false),
                max_results: Some(50),
                context_lines: Some(0),
            };

            let result = handle_search_content(&ctx, input).await;
            assert!(result.is_ok(), "search_content literal should succeed");

            let output = result.unwrap();
            assert_eq!(
                output.total, 1,
                "should find exactly 1 match for literal 'item_one'"
            );
        }

        #[tokio::test]
        async fn test_search_content_respects_gitignore() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            // Initialize a git repo so .gitignore is respected
            let git_dir = temp_dir.path().join(".git");
            std::fs::create_dir_all(&git_dir).unwrap();
            std::fs::write(git_dir.join("config"), "[core]\n").unwrap();
            std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();

            // Create .gitignore that ignores *.secret files
            std::fs::write(temp_dir.path().join(".gitignore"), "*.secret\n").unwrap();

            // Create files - one should be ignored
            std::fs::write(temp_dir.path().join("main.rs"), "let password = \"hello\";").unwrap();
            std::fs::write(temp_dir.path().join("secret.secret"), "API_KEY=supersecret").unwrap();

            let input = SearchContentInput {
                continuation_token: None,
                pattern: "password".to_string(),
                path: None,
                file_glob: None,
                regex: Some(false),
                case_insensitive: Some(false),
                max_results: Some(50),
                context_lines: Some(0),
            };

            let result = handle_search_content(&ctx, input).await;
            assert!(result.is_ok(), "search_content should succeed");

            let output = result.unwrap();
            // Should find password in main.rs but not in secret.secret
            assert!(
                output.matches.iter().any(|m| m.file.contains("main.rs")),
                "should find match in main.rs"
            );
            assert!(
                !output
                    .matches
                    .iter()
                    .any(|m| m.file.contains("secret.secret")),
                "should not find matches in gitignored files"
            );
        }
    }

    // ========================================================================
    // List Operations Tests
    // ========================================================================

    mod list_operations_tests {
        use super::*;

        #[tokio::test]
        async fn test_list_files_with_gitignore_filtering() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            // Initialize a git repo so .gitignore is respected
            let git_dir = temp_dir.path().join(".git");
            std::fs::create_dir_all(&git_dir).unwrap();
            std::fs::write(git_dir.join("config"), "[core]\n").unwrap();
            std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();

            // Create .gitignore that ignores *.log files
            std::fs::write(temp_dir.path().join(".gitignore"), "*.log\n").unwrap();

            // Create files - one should be ignored
            std::fs::write(temp_dir.path().join("main.rs"), "fn main() {}").unwrap();
            std::fs::write(temp_dir.path().join("debug.log"), "DEBUG: starting").unwrap();

            let input = ListFilesInput {
                path: None,
                glob: Some("**/*".to_string()),
                offset: None,
                limit: None,
                recursive: None,
                max_depth: None,
            };

            let result = handle_list_files(&ctx, input).await;
            assert!(result.is_ok(), "list_files should succeed");

            let output = result.unwrap();
            let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();

            assert!(
                paths.iter().any(|p| p.contains("main.rs")),
                "should find main.rs"
            );
            assert!(
                !paths.iter().any(|p| p.contains("debug.log")),
                "should not find debug.log (gitignored)"
            );
        }

        #[tokio::test]
        async fn test_list_files_without_gitignore_filtering() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            // Initialize a git repo so .gitignore is honored only inside
            // the workspace. The .gitignore below adds a NEGATION rule
            // (!*.log) so debug.log is NOT filtered regardless of any
            // parent .gitignore the walker might inherit from a higher
            // directory (WalkBuilder::parents(true) is the documented
            // contract; the workspace-local rule takes precedence per
            // gitignore semantics).
            let git_dir = temp_dir.path().join(".git");
            std::fs::create_dir_all(&git_dir).unwrap();
            std::fs::write(git_dir.join("config"), "[core]\n").unwrap();
            std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            std::fs::write(temp_dir.path().join(".gitignore"), "*.log\n!*.log\n").unwrap();

            // Create files - both should be listed (the negation un-ignores *.log)
            std::fs::write(temp_dir.path().join("main.rs"), "fn main() {}").unwrap();
            std::fs::write(temp_dir.path().join("debug.log"), "DEBUG: starting").unwrap();

            let input = ListFilesInput {
                path: None,
                glob: Some("**/*".to_string()),
                offset: None,
                limit: None,
                recursive: None,
                max_depth: None,
            };

            let result = handle_list_files(&ctx, input).await;
            assert!(result.is_ok(), "list_files should succeed");

            let output = result.unwrap();
            let paths: Vec<&str> = output.files.iter().map(|f| f.path.as_str()).collect();

            // Both files should be listed because the workspace-local
            // .gitignore explicitly un-ignores *.log.
            assert!(
                paths.iter().any(|p| p.contains("main.rs")),
                "should find main.rs"
            );
            assert!(
                paths.iter().any(|p| p.contains("debug.log")),
                "should find debug.log (workspace .gitignore has !*.log)"
            );
        }

        #[tokio::test]
        async fn test_list_files_returns_metadata() {
            let temp_dir = tempfile::tempdir().unwrap();
            let ctx = create_test_context(&temp_dir);

            std::fs::write(temp_dir.path().join("test.txt"), "test content").unwrap();

            let input = ListFilesInput {
                path: None,
                glob: Some("*.txt".to_string()),
                offset: None,
                limit: None,
                recursive: None,
                max_depth: None,
            };

            let result = handle_list_files(&ctx, input).await;
            assert!(result.is_ok(), "list_files should succeed");

            let output = result.unwrap();
            assert!(output.total >= 1);

            if let Some(file_entry) = output.files.first() {
                assert!(file_entry.size > 0, "file should have size");
                assert!(
                    file_entry.modified.is_some_and(|modified| modified > 0),
                    "file should have modified timestamp"
                );
            }
        }
    }

    // ========================================================================
    // search_content continuation cursor (CGH-154)
    // ========================================================================

    mod search_content_cursor_tests {
        use super::*;

        /// A workspace of `n` files, each holding one literal marker, plus
        /// a tail file that holds none: the stream is `n` matches long and
        /// the pages cut inside it.
        fn workspace_with(n: usize) -> (tempfile::TempDir, std::path::PathBuf) {
            let dir = tempfile::tempdir().expect("tempdir");
            for i in 0..n {
                std::fs::write(
                    dir.path().join(format!("f{i:03}.txt")),
                    format!("before\nMARKER {i}\nafter\n"),
                )
                .expect("written");
            }
            std::fs::write(dir.path().join("zzz-tail.txt"), "no match here\n").expect("written");
            let ctx_dir = dir.path().to_path_buf();
            (dir, ctx_dir)
        }

        fn search(max_results: usize, token: Option<String>) -> SearchContentInput {
            SearchContentInput {
                pattern: "MARKER".to_string(),
                path: None,
                file_glob: None,
                regex: Some(false),
                case_insensitive: Some(false),
                max_results: Some(max_results),
                context_lines: Some(0),
                continuation_token: token,
            }
        }

        /// The pages of a cut search rejoin into the unpaged answer: the
        /// cursor resumes exactly where the page stopped, the order is the
        /// canonical one, and the last page ends the chain.
        #[tokio::test]
        async fn pages_concatenated_equal_the_unpaged_search() {
            let (_tmp, root) = workspace_with(7);
            let ctx = HandlerContext::builder().with_working_dir(root).build();

            let whole = handle_search_content(&ctx, search(50, None))
                .await
                .expect("the unpaged search answers");
            assert_eq!(whole.total, 7, "the tree holds 7 markers: {whole:?}");
            assert!(!whole.has_more, "a search that fits is not cut");
            assert!(whole.next_continuation_token.is_none());

            let mut paged: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0;
            loop {
                let page = handle_search_content(&ctx, search(3, token))
                    .await
                    .expect("a page answers");
                pages += 1;
                paged.extend(
                    page.matches
                        .iter()
                        .map(|m| format!("{}:{}", m.file, m.line)),
                );
                assert_eq!(page.has_more, page.next_continuation_token.is_some());
                token = page.next_continuation_token;
                if token.is_none() {
                    break;
                }
                assert!(pages < 10, "the chain must end, not loop");
            }
            assert_eq!(pages, 3, "7 matches in pages of 3: 3+3+1");
            let unpaged: Vec<String> = whole
                .matches
                .iter()
                .map(|m| format!("{}:{}", m.file, m.line))
                .collect();
            assert_eq!(
                paged, unpaged,
                "the pages concatenated are exactly the unpaged answer"
            );
        }

        /// The page order is the canonical one — sorted paths, then
        /// line/column — and it does not move between pages: the second
        /// page starts exactly where the first one stopped.
        #[tokio::test]
        async fn the_page_resumes_exactly_where_the_cut_page_stopped() {
            let (_tmp, root) = workspace_with(5);
            let ctx = HandlerContext::builder().with_working_dir(root).build();

            let first = handle_search_content(&ctx, search(2, None))
                .await
                .expect("page one answers");
            assert_eq!(first.matches.len(), 2);
            assert!(first.has_more, "5 markers do not fit in a page of 2");
            let token = first
                .next_continuation_token
                .clone()
                .expect("a cut page publishes its cursor");

            let second = handle_search_content(&ctx, search(2, Some(token)))
                .await
                .expect("the cursor resumes");
            assert_eq!(second.matches.len(), 2);
            assert!(second.has_more);
            // Canonical order: f000, f001, f002, f003, f004 — the second
            // page holds f002 and f003, and no match repeats or skips.
            let files: Vec<&str> = second.matches.iter().map(|m| m.file.as_str()).collect();
            assert!(
                files.iter().any(|f| f.ends_with("f002.txt"))
                    && files.iter().any(|f| f.ends_with("f003.txt")),
                "the resume page holds the next two files of the canonical order: {files:?}"
            );
            let first_files: Vec<&str> = first.matches.iter().map(|m| m.file.as_str()).collect();
            for f in &first_files {
                assert!(
                    !files.contains(f),
                    "the pages do not overlap: {f} is in both"
                );
            }
        }

        /// A cursor minted before the tree changed is refused with its
        /// typed error instead of resuming into a stream that no longer
        /// exists: the pages of one revision never mix with the pages of
        /// another.
        #[tokio::test]
        async fn a_cursor_from_another_tree_revision_is_refused() {
            let (_tmp, root) = workspace_with(5);
            let ctx = HandlerContext::builder()
                .with_working_dir(root.clone())
                .build();

            let page = handle_search_content(&ctx, search(2, None))
                .await
                .expect("page one answers");
            let token = page
                .next_continuation_token
                .clone()
                .expect("a cut page publishes its cursor");

            // The tree changes: one more file with one more marker. The
            // stream the cursor indexes is no longer the tree's stream.
            std::fs::write(root.join("f005.txt"), "MARKER 5\n").expect("the tree grew");
            let refused = handle_search_content(&ctx, search(2, Some(token)))
                .await
                .expect_err("a cursor from another revision does not resume");
            let message = refused.to_string();
            assert!(
                message.contains("SnapshotExpired"),
                "the refusal names the typed reason it was minted for another revision: {message}"
            );
        }

        /// A token replayed against another query would skip into a
        /// different stream, so it is refused, not reinterpreted; and a
        /// page that ended the stream mints no stuck cursor.
        #[tokio::test]
        async fn a_cursor_for_another_query_is_refused_and_a_full_chain_ends() {
            let (_tmp, root) = workspace_with(4);
            let ctx = HandlerContext::builder()
                .with_working_dir(root.clone())
                .build();

            let page = handle_search_content(&ctx, search(2, None))
                .await
                .expect("page one answers");
            let token = page
                .next_continuation_token
                .clone()
                .expect("a cut page publishes its cursor");

            let other = SearchContentInput {
                pattern: "before".to_string(),
                ..search(2, Some(token.clone()))
            };
            let refused = handle_search_content(&ctx, other)
                .await
                .expect_err("a cursor for another stream does not resume");
            assert!(
                refused.to_string().contains("different query"),
                "the refusal says why: {refused}"
            );

            // The chain over the original query ends: the tail page that
            // brings the last matches publishes no cursor, so no token
            // ever points at the offset it was already at.
            let second = handle_search_content(
                &ctx,
                SearchContentInput {
                    continuation_token: Some(token),
                    ..search(2, None)
                },
            )
            .await
            .expect("the second page answers");
            assert_eq!(second.matches.len(), 2, "4 markers, 2 per page");
            assert!(
                !second.has_more && second.next_continuation_token.is_none(),
                "a page that ends exactly at the stream end must not cut: {second:?}"
            );
        }
    }
}
