use super::*;

// Not re-exported through `mod.rs`: that file is over the ratchet's
// shrink-only limit, and this handler is its only consumer (CGH-232).
use crate::interface::mcp::schemas::SafeRefactorStatus;

/// La base del refactor: el grafo del dueño del análisis, servido del
/// snapshot cuando puede responder por el árbol y calculado cuando no.
///
/// Una decisión, la misma que toman las demás tools de grafo
/// (TASK-223): lo que una calcula, la otra lo sirve. Se decide fuera del
/// runtime: construir el grafo de un árbol frío no cede el hilo.
async fn refactor_basis(
    ctx: &HandlerContext,
) -> HandlerResult<crate::application::services::refactor_service::RefactorBasis> {
    use crate::application::services::refactor_service::RefactorBasis;
    let loaded = load_graph_off_the_runtime(ctx, ctx.working_dir().to_path_buf()).await?;
    Ok(RefactorBasis {
        graph: loaded.graph,
        coverage: loaded.coverage,
        workspace_root: ctx.working_dir().to_path_buf(),
    })
}

/// The string a refactor param carries under `key`, if the caller sent one.
fn param_str<'a>(params: Option<&'a serde_json::Value>, key: &str) -> Option<&'a str> {
    params.and_then(|p| p.get(key)).and_then(|v| v.as_str())
}

/// The canonical file a refactor action works on: the param `key` when the
/// caller names one, otherwise the `target`.
///
/// The refactor service opens whatever path it is handed, so the judgment
/// happens here, once, for every action (TASK-257): the path is anchored on
/// the session and authorised by its validator, the same door every other
/// path-bearing handler uses. An absolute path or a `..` that leaves the
/// workspace is refused with a security error before any file is read.
fn refactor_file(
    ctx: &HandlerContext,
    params: Option<&serde_json::Value>,
    key: &str,
    target: &str,
) -> HandlerResult<PathBuf> {
    Ok(authorise_file_path(
        ctx,
        param_str(params, key).unwrap_or(target),
    )?)
}

/// The string param `key` an action cannot run without. A missing one is a
/// malformed request, and it is reported before any path is judged, so the
/// answer to a malformed request does not depend on the paths it carries.
fn required_param<'a>(
    params: Option<&'a serde_json::Value>,
    key: &str,
    action: &str,
) -> HandlerResult<&'a str> {
    param_str(params, key).ok_or_else(|| {
        HandlerError::InvalidInput(format!("Missing '{key}' parameter for {action}"))
    })
}

/// A `safe_refactor` answer that failed: no changes, never valid, and the
/// reason travels in `error_message` (and `validation_result.errors`).
fn failed_output(action: RefactorAction, message: String) -> SafeRefactorOutput {
    SafeRefactorOutput {
        action,
        success: false,
        changes: Vec::new(),
        validation_result: ValidationResult {
            is_valid: false,
            warnings: Vec::new(),
            errors: vec![message.clone()],
        },
        error_message: Some(message),
        status: SafeRefactorStatus::Failed,
    }
}

/// An action the service can preview but cannot turn into applicable
/// edits (CGH-232). Publishing placeholder text as a valid change was
/// the defect: the honest answer is an explicit `Unsupported` with no
/// changes, until a real edit generation exists for that action.
fn unsupported_output(
    action: RefactorAction,
    label: &str,
    preview_description: String,
) -> SafeRefactorOutput {
    let message = format!(
        "Unsupported: '{label}' does not generate applicable edits; only rename publishes a verified preview (applying any refactor goes through the plan/apply tools)"
    );
    SafeRefactorOutput {
        action,
        success: false,
        changes: Vec::new(),
        validation_result: ValidationResult {
            is_valid: false,
            warnings: vec![preview_description],
            errors: vec![message.clone()],
        },
        error_message: Some(message),
        status: SafeRefactorStatus::Unsupported,
    }
}

/// Builds the `safe_refactor` answer for a rename from the edits the
/// service generated and validated (CGH-247). The verdict arrives
/// bound to the exact bytes it was judged against
/// (`ValidatedRenameEdits`): this builder does not re-read the file,
/// does not re-check the new name, and does not re-validate — a
/// refusal (invalid name, keyword, reserved word, syntax) arrives
/// as the service error and propagates as `Failed`, and an identity
/// rename publishes NoOp with no changes (CGH-241). Each change
/// publishes the bytes actually found at the edit's range in the
/// validated source, so a range that does not contain the target
/// name fails instead of publishing.
fn rename_output(
    action: RefactorAction,
    old_name: &str,
    new_name: &str,
    validated: crate::application::error::AppResult<
        crate::application::services::refactor_service::ValidatedRenameEdits,
    >,
    symbols_affected: usize,
) -> SafeRefactorOutput {
    let validated = match validated {
        Ok(validated) => validated,
        Err(e) => return failed_output(action, e.to_string()),
    };
    if old_name == new_name {
        return SafeRefactorOutput {
            action,
            success: true,
            changes: Vec::new(),
            validation_result: ValidationResult {
                is_valid: true,
                warnings: vec![format!("No-op: '{old_name}' renamed to itself; no changes")],
                errors: Vec::new(),
            },
            error_message: None,
            status: SafeRefactorStatus::NoOp,
        };
    }
    let edits = &validated.edits;
    if edits.is_empty() {
        return failed_output(
            action,
            format!("rename of '{old_name}' produced no edits although the symbol exists"),
        );
    }
    let source = validated.source.as_str();
    let mut changes = Vec::with_capacity(edits.len());
    for edit in edits {
        if edit.new_text != new_name {
            return failed_output(
                action,
                format!(
                    "validated edit carries '{}', not the requested new name '{new_name}'",
                    edit.new_text
                ),
            );
        }
        let start = edit.range.start();
        let end = edit.range.end();
        let old_text = source
            .lines()
            .nth(start.line() as usize)
            .and_then(|line| line.get(start.column() as usize..end.column() as usize));
        let Some(old_text) = old_text else {
            return failed_output(
                action,
                format!(
                    "generated edit range {}:{} is outside the source",
                    start.line(),
                    start.column()
                ),
            );
        };
        if old_text != old_name {
            return failed_output(
                action,
                format!(
                    "generated edit at {}:{} covers '{old_text}', not '{old_name}'",
                    start.line(),
                    start.column()
                ),
            );
        }
        changes.push(ChangeEntry {
            file: start.file().to_string(),
            old_text: old_text.to_string(),
            new_text: new_name.to_string(),
            location: SourceLocation::from(start),
        });
    }
    SafeRefactorOutput {
        action,
        success: true,
        changes,
        validation_result: ValidationResult {
            is_valid: true,
            warnings: vec![format!("Impact: {symbols_affected} symbols affected")],
            errors: Vec::new(),
        },
        error_message: None,
        status: SafeRefactorStatus::Preview,
    }
}

#[cognicode_macros::aix_tool(
    name = "safe_refactor",
    description = "Preview a safe refactoring with validation. Only rename publishes verified edits; extract, inline, move and change_signature answer Unsupported (no applicable edits are generated for them). A preview never writes files.",
    input_schema = SafeRefactorInput
)]
pub async fn handle_safe_refactor(
    ctx: &HandlerContext,
    input: SafeRefactorInput,
) -> HandlerResult<SafeRefactorOutput> {
    // Validate input
    ctx.validator.validate_query(&input.target)?;
    if let Some(params) = &input.params {
        ctx.validator.validate_query(&params.to_string())?;
    }

    // Handle different refactor actions
    match input.action {
        RefactorAction::Rename => {
            // Extract new_name from params
            let new_name = input
                .params
                .as_ref()
                .and_then(|p| p.get("new_name"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    HandlerError::InvalidInput(
                        "Missing 'new_name' parameter for rename".to_string(),
                    )
                })?
                .to_string();

            let file_path = refactor_file(ctx, input.params.as_ref(), "file_path", &input.target)?;

            let file_path_str = file_path.to_string_lossy().to_string();

            // Create rename command
            let command = RenameSymbolCommand::new(&input.target, &new_name, &file_path_str);

            // Execute rename via RefactorService
            let basis = refactor_basis(ctx).await?;
            match ctx.refactor_service.rename_symbol(command, &basis) {
                Ok(preview) => {
                    // The edits are the preview, already validated
                    // against the exact bytes they were read from
                    // (CGH-247): one reading, one bounded analysis in
                    // the service. A generation or validation refusal
                    // is a failure, never an empty successful answer
                    // (CGH-232/CGH-241) — and this handler does not
                    // re-read the file or re-validate the same content.
                    let validated = ctx.refactor_service.generate_validated_rename_edits(
                        &file_path_str,
                        &input.target,
                        &new_name,
                    );
                    Ok(rename_output(
                        input.action,
                        &input.target,
                        &new_name,
                        validated,
                        preview.symbols_affected.len(),
                    ))
                }
                Err(e) => Ok(failed_output(input.action, e.to_string())),
            }
        }
        RefactorAction::Extract => {
            // target is the existing symbol to extract from
            // new_name is the name for the extracted function
            let new_name = input
                .params
                .as_ref()
                .and_then(|p| p.get("new_name"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    HandlerError::InvalidInput(
                        "Missing 'new_name' parameter for extract".to_string(),
                    )
                })?
                .to_string();

            let file_path = refactor_file(ctx, input.params.as_ref(), "file_path", &input.target)?;

            let file_path_str = file_path.to_string_lossy().to_string();

            // Execute extract via RefactorService
            // Pass input.target (existing symbol) so extract_symbol can find it
            match ctx.refactor_service.extract_symbol_with_target(
                &file_path_str,
                &input.target,
                &new_name,
            ) {
                Ok(preview) => Ok(unsupported_output(
                    input.action,
                    "extract",
                    preview.description,
                )),
                Err(e) => Ok(failed_output(input.action, e.to_string())),
            }
        }
        RefactorAction::Inline => {
            let file_path = refactor_file(ctx, input.params.as_ref(), "file_path", &input.target)?;

            let file_path_str = file_path.to_string_lossy().to_string();

            // Execute inline via RefactorService
            match ctx
                .refactor_service
                .inline_symbol(&file_path_str, &input.target)
            {
                Ok(preview) => Ok(unsupported_output(
                    input.action,
                    "inline",
                    preview.description,
                )),
                Err(e) => Ok(failed_output(input.action, e.to_string())),
            }
        }
        RefactorAction::Move => {
            let raw_source = required_param(input.params.as_ref(), "source_path", "move")?;
            let raw_target = required_param(input.params.as_ref(), "target_path", "move")?;
            let source_path = authorise_file_path(ctx, raw_source)?
                .to_string_lossy()
                .to_string();
            let target_path = authorise_file_path(ctx, raw_target)?
                .to_string_lossy()
                .to_string();

            // Create move command
            let command = MoveSymbolCommand::new(&input.target, &source_path, &target_path);

            // Execute move via RefactorService
            let basis = refactor_basis(ctx).await?;
            match ctx.refactor_service.move_symbol(command, &basis) {
                Ok(preview) => Ok(unsupported_output(
                    input.action,
                    "move",
                    preview.description,
                )),
                Err(e) => Ok(failed_output(input.action, e.to_string())),
            }
        }
        RefactorAction::ChangeSignature => {
            // Extract new_parameters from params
            let new_parameters_json = input
                .params
                .as_ref()
                .and_then(|p| p.get("new_parameters"))
                .ok_or_else(|| {
                    HandlerError::InvalidInput(
                        "Missing 'new_parameters' parameter for change_signature".to_string(),
                    )
                })?;

            let new_parameters: Vec<ParameterDefinition> =
                serde_json::from_value(new_parameters_json.clone()).map_err(|e| {
                    HandlerError::InvalidInput(format!("Invalid new_parameters: {}", e))
                })?;

            let file_path = refactor_file(ctx, input.params.as_ref(), "file_path", &input.target)?;

            let file_path_str = file_path.to_string_lossy().to_string();

            // Create change signature command
            let command = ChangeSignatureCommand {
                function_name: input.target.clone(),
                new_parameters,
                file_path: file_path_str.clone(),
            };

            // Execute change_signature via RefactorService
            let basis = refactor_basis(ctx).await?;
            match ctx.refactor_service.change_signature(command, &basis) {
                Ok(preview) => Ok(unsupported_output(
                    input.action,
                    "change_signature",
                    preview.description,
                )),
                Err(e) => Ok(failed_output(input.action, e.to_string())),
            }
        }
    }
}

/// Handler for validate_syntax tool
#[cognicode_macros::aix_tool(
    name = "validate_syntax",
    description = "Validate the syntax of a source file.",
    input_schema = ValidateSyntaxInput
)]
pub async fn handle_validate_syntax(
    ctx: &HandlerContext,
    input: ValidateSyntaxInput,
) -> HandlerResult<ValidateSyntaxOutput> {
    let file_path = authorise_file_path(ctx, &input.file_path)?;

    // Use VFS-based tree-sitter validation
    match ctx
        .refactor_service
        .validate_file_syntax(&file_path.to_string_lossy())
    {
        Ok(is_valid) => {
            if is_valid {
                Ok(ValidateSyntaxOutput {
                    file_path: input.file_path,
                    is_valid: true,
                    errors: Vec::new(),
                    warnings: Vec::new(),
                })
            } else {
                Ok(ValidateSyntaxOutput {
                    file_path: input.file_path,
                    is_valid: false,
                    errors: vec![crate::interface::mcp::schemas::SyntaxIssue {
                        line: 1,
                        column: 1,
                        message: "Syntax error detected by tree-sitter parser".to_string(),
                        severity: "error".to_string(),
                    }],
                    warnings: Vec::new(),
                })
            }
        }
        Err(e) => Ok(ValidateSyntaxOutput {
            file_path: input.file_path,
            is_valid: false,
            errors: vec![crate::interface::mcp::schemas::SyntaxIssue {
                line: 1,
                column: 1,
                message: e.to_string(),
                severity: "error".to_string(),
            }],
            warnings: Vec::new(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CGH-232: an error from edit generation propagates as `Failed`,
    /// never as an empty list wrapped in success (the old
    /// `unwrap_or_default` shape).
    #[test]
    fn rename_generation_error_is_failed_not_empty_success() {
        let injected = crate::application::error::AppError::AnalysisError(
            "injected generation failure".to_string(),
        );
        let output = rename_output(RefactorAction::Rename, "foo", "bar", Err(injected), 1);
        assert_eq!(output.status, SafeRefactorStatus::Failed);
        assert!(!output.success);
        assert!(!output.validation_result.is_valid);
        assert!(output.changes.is_empty());
        assert!(
            output
                .error_message
                .as_deref()
                .unwrap_or_default()
                .contains("injected generation failure")
        );
    }

    /// CGH-232: no edits because the name does not change is an
    /// acknowledged no-op, distinct from unsupported and failed; no
    /// edits for a real rename is a failure.
    #[test]
    fn rename_without_edits_distinguishes_no_op_from_failure() {
        use crate::application::services::refactor_service::ValidatedRenameEdits;
        let empty = |source: &str| ValidatedRenameEdits {
            edits: Vec::new(),
            source: source.to_string(),
            modified_source: source.to_string(),
        };
        let noop = rename_output(
            RefactorAction::Rename,
            "foo",
            "foo",
            Ok(empty("fn foo() {}")),
            1,
        );
        assert_eq!(noop.status, SafeRefactorStatus::NoOp);
        assert!(noop.success && noop.validation_result.is_valid);
        assert!(noop.changes.is_empty());

        let failed = rename_output(
            RefactorAction::Rename,
            "foo",
            "bar",
            Ok(empty("fn foo() {}")),
            1,
        );
        assert_eq!(failed.status, SafeRefactorStatus::Failed);
        assert!(!failed.success && !failed.validation_result.is_valid);
    }

    /// CGH-232: a payload written before `status` existed still
    /// deserialises (as `Failed`, fail-closed), and new payloads keep
    /// the old fields so a previous consumer reads the same verdict.
    #[test]
    fn safe_refactor_output_without_status_deserialises_as_failed() {
        let old = r#"{"action":"rename","success":true,"changes":[],"validation_result":{"is_valid":true,"warnings":[],"errors":[]},"error_message":null}"#;
        let decoded: SafeRefactorOutput = serde_json::from_str(old).unwrap();
        assert_eq!(decoded.status, SafeRefactorStatus::Failed);
        let encoded =
            serde_json::to_string(&failed_output(RefactorAction::Rename, "x".to_string())).unwrap();
        for field in [
            "\"action\"",
            "\"success\"",
            "\"changes\"",
            "\"validation_result\"",
            "\"error_message\"",
            "\"status\":\"failed\"",
        ] {
            assert!(encoded.contains(field), "missing {field} in {encoded}");
        }
    }

    /// An action with no applicable edits must never masquerade as a valid
    /// preview: no filler changes, no success, and an explicit reason.
    fn assert_unsupported(output: &SafeRefactorOutput) {
        assert_eq!(output.status, SafeRefactorStatus::Unsupported);
        assert!(!output.success, "unsupported must not report success");
        assert!(
            !output.validation_result.is_valid,
            "unsupported must not be valid"
        );
        assert!(
            output.changes.is_empty(),
            "unsupported must publish no changes: {:?}",
            output.changes
        );
        let reason = output.error_message.clone().unwrap_or_default();
        assert!(
            reason.contains("Unsupported"),
            "reason must say Unsupported, got: {reason}"
        );
    }

    // =========================================================================
    // handle_safe_refactor Tests - Rename Action
    // =========================================================================

    #[tokio::test]
    async fn test_handle_safe_refactor_rename_with_new_name_extraction() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create a test Rust file
        let rust_file = tempdir_path.join("test.rs");
        std::fs::write(&rust_file, "fn foo() {}\nfn bar() { foo(); }").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: "foo".to_string(),
            params: Some(serde_json::json!({
                "new_name": "foo_renamed",
                "file_path": rust_file.to_str().unwrap()
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        let output = result.expect("rename of an existing symbol must answer");
        assert_eq!(output.action, RefactorAction::Rename);
        assert!(
            output.success,
            "rename preview must succeed: {:?}",
            output.error_message
        );
        assert_eq!(output.status, SafeRefactorStatus::Preview);
        assert!(output.validation_result.is_valid);
        assert_eq!(
            output.changes.len(),
            2,
            "declaration and call site: {:?}",
            output.changes
        );
        // Every published change must name the bytes actually at its range.
        let source = "fn foo() {}\nfn bar() { foo(); }";
        let mut applied = source.to_string();
        for change in output.changes.iter().rev() {
            assert_eq!(change.old_text, "foo");
            assert_eq!(change.new_text, "foo_renamed");
            let line = applied
                .lines()
                .nth(change.location.line as usize - 1)
                .expect("published line must exist");
            let bytes_at_range = &line[change.location.column as usize - 1
                ..change.location.column as usize - 1 + change.old_text.len()];
            assert_eq!(
                bytes_at_range, "foo",
                "old_text must match the bytes at the published range"
            );
        }
        for change in output.changes.iter().rev() {
            let start = change.location.column as usize - 1;
            let mut lines: Vec<String> = applied.lines().map(str::to_string).collect();
            lines[change.location.line as usize - 1]
                .replace_range(start..start + change.old_text.len(), &change.new_text);
            applied = lines.join("\n");
        }
        assert_eq!(applied, "fn foo_renamed() {}\nfn bar() { foo_renamed(); }");
        // A preview grants no write authority: the file on disk is untouched.
        assert_eq!(std::fs::read_to_string(&rust_file).unwrap(), source);
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_rename_missing_new_name() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: "foo".to_string(),
            params: None, // Missing new_name
        };

        let result = handle_safe_refactor(&ctx, input).await;
        // Should fail with InvalidInput error about missing new_name
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, HandlerError::InvalidInput(_)));
        let error_msg = match err {
            HandlerError::InvalidInput(msg) => msg,
            _ => String::new(),
        };
        assert!(error_msg.contains("new_name") || error_msg.contains("rename"));
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_rename_invalid_target() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create a test Rust file
        let rust_file = tempdir_path.join("test.rs");
        std::fs::write(&rust_file, "fn existing_func() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: "nonexistent_symbol_xyz".to_string(),
            params: Some(serde_json::json!({
                "new_name": "new_name",
                "file_path": rust_file.to_str().unwrap()
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        // Should return Ok with success=false since symbol won't be found
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(!output.success);
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_rename_invalid_new_name_is_failed_not_valid() {
        let tempdir = tempfile::tempdir().unwrap();
        let rust_file = tempdir.path().join("test.rs");
        std::fs::write(&rust_file, "fn foo() {}\nfn bar() { foo(); }").unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir.path().to_path_buf())
            .build();
        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: "foo".to_string(),
            params: Some(serde_json::json!({
                "new_name": "not valid",
                "file_path": rust_file.to_str().unwrap()
            })),
        };
        let output = handle_safe_refactor(&ctx, input)
            .await
            .expect("invalid rename must answer, not error the handler");
        assert_eq!(output.status, SafeRefactorStatus::Failed);
        assert!(!output.success);
        assert!(!output.validation_result.is_valid);
        assert!(output.changes.is_empty());
        let msg = output.error_message.clone().unwrap_or_default();
        assert!(msg.contains("invalid new name"), "{msg}");
        assert!(msg.contains("not valid"), "{msg}");
        assert!(
            !msg.contains("Syntax validation failed"),
            "invalid-name must be distinct from syntax: {msg}"
        );
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_rename_syntax_breaking_name_is_failed() {
        let tempdir = tempfile::tempdir().unwrap();
        let py_file = tempdir.path().join("test.py");
        // `lambda` passes the lexical gate; at the call site the real
        // parser refuses the result (`Ok(false)`), so this must be the
        // syntax failure, not the invalid-name one.
        std::fs::write(&py_file, "def foo():\n    foo()\n").unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir.path().to_path_buf())
            .build();
        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: "foo".to_string(),
            params: Some(serde_json::json!({
                "new_name": "lambda",
                "file_path": py_file.to_str().unwrap()
            })),
        };
        let output = handle_safe_refactor(&ctx, input)
            .await
            .expect("syntax-breaking rename must answer");
        assert_eq!(output.status, SafeRefactorStatus::Failed);
        assert!(!output.success);
        assert!(!output.validation_result.is_valid);
        assert!(output.changes.is_empty());
        let msg = output.error_message.clone().unwrap_or_default();
        assert!(msg.contains("Syntax validation failed"), "{msg}");
        assert!(msg.contains("does not parse cleanly"), "{msg}");
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_rename_identity_is_noop() {
        let tempdir = tempfile::tempdir().unwrap();
        let rust_file = tempdir.path().join("test.rs");
        std::fs::write(&rust_file, "fn foo() {}\nfn bar() { foo(); }").unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir.path().to_path_buf())
            .build();
        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: "foo".to_string(),
            params: Some(serde_json::json!({
                "new_name": "foo",
                "file_path": rust_file.to_str().unwrap()
            })),
        };
        let output = handle_safe_refactor(&ctx, input)
            .await
            .expect("identity rename must answer");
        assert_eq!(output.status, SafeRefactorStatus::NoOp);
        assert!(output.changes.is_empty(), "{:?}", output.changes);
        assert!(output.success && output.validation_result.is_valid);
    }

    /// CGH-247: a JavaScript `$bar` rename publishes a valid preview
    /// through the real handler and parser; the verdict arrives bound
    /// to the bytes the service validated, with no second MCP
    /// validation of the same content.
    #[tokio::test]
    async fn test_handle_safe_refactor_rename_dollar_name_js_is_valid() {
        let tempdir = tempfile::tempdir().unwrap();
        let js_file = tempdir.path().join("test.js");
        std::fs::write(&js_file, "function foo() {}\nfoo();\n").unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir.path().to_path_buf())
            .build();
        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: "foo".to_string(),
            params: Some(serde_json::json!({
                "new_name": "$bar",
                "file_path": js_file.to_str().unwrap()
            })),
        };
        let output = handle_safe_refactor(&ctx, input)
            .await
            .expect("legal $bar rename must answer");
        assert_eq!(output.status, SafeRefactorStatus::Preview, "{output:?}");
        assert!(output.success && output.validation_result.is_valid);
        assert_eq!(output.changes.len(), 2, "{:?}", output.changes);
        assert!(output.changes.iter().all(|c| c.new_text == "$bar"));
    }

    /// CGH-247: the invalid-name refusal is the service's verdict now
    /// (it arrives as the validated-result error, bound to the bytes);
    /// `rename_output` re-checks nothing and publishes Failed, while
    /// an identity rename still publishes NoOp with no changes.
    #[test]
    fn rename_output_identity_edits_are_noop_and_invalid_name_is_failed() {
        use crate::application::services::refactor_service::{
            ValidatedRenameEdits, invalid_new_name_error,
        };
        use crate::domain::aggregates::refactor::TextEdit;
        use crate::domain::value_objects::{Location, SourceRange};
        let identity_edit = TextEdit::new(
            SourceRange::new(
                Location::new("test.rs", 0, 3),
                Location::new("test.rs", 0, 6),
            ),
            "foo".to_string(),
        );
        let validated = ValidatedRenameEdits {
            edits: vec![identity_edit],
            source: "fn foo() {}".to_string(),
            modified_source: "fn foo() {}".to_string(),
        };
        let noop = rename_output(RefactorAction::Rename, "foo", "foo", Ok(validated), 1);
        assert_eq!(noop.status, SafeRefactorStatus::NoOp);
        assert!(noop.changes.is_empty());

        let invalid = rename_output(
            RefactorAction::Rename,
            "foo",
            "not valid",
            Err(invalid_new_name_error("not valid")),
            1,
        );
        assert_eq!(invalid.status, SafeRefactorStatus::Failed);
        assert!(!invalid.validation_result.is_valid);
        assert!(invalid.changes.is_empty());
        assert!(
            invalid
                .error_message
                .as_deref()
                .unwrap_or_default()
                .contains("invalid new name")
        );
    }

    // =========================================================================
    // handle_safe_refactor Tests - Extract Action
    // =========================================================================

    #[tokio::test]
    async fn test_handle_safe_refactor_extract_valid() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create a test Rust file
        let rust_file = tempdir_path.join("test.rs");
        std::fs::write(
            &rust_file,
            r#"
fn process() {
    let total = 10;
    let tax = total * 0.1;
    let final_total = total + tax;
    println!("{}", final_total);
}
"#,
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Extract,
            target: "process".to_string(),
            params: Some(serde_json::json!({
                "new_name": "calculate_tax",
                "file_path": rust_file.to_str().unwrap()
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        let output = result.expect("extract must answer");
        assert_eq!(output.action, RefactorAction::Extract);
        assert_unsupported(&output);
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_extract_missing_new_name() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Extract,
            target: "some_func".to_string(),
            params: None, // Missing new_name
        };

        let result = handle_safe_refactor(&ctx, input).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, HandlerError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_extract_invalid_selection() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create a minimal test file
        let rust_file = tempdir_path.join("test.rs");
        std::fs::write(&rust_file, "fn foo() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Extract,
            target: "nonexistent_func".to_string(),
            params: Some(serde_json::json!({
                "new_name": "extracted_func"
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        // Should return Ok with success=false for invalid selection
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(!output.success);
    }

    // =========================================================================
    // handle_safe_refactor Tests - Inline Action
    // =========================================================================

    #[tokio::test]
    async fn test_handle_safe_refactor_inline_valid() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create a test Rust file with a simple helper function
        let rust_file = tempdir_path.join("test.rs");
        std::fs::write(
            &rust_file,
            r#"
fn helper(x: i32) -> i32 {
    x * 2
}

fn main() {
    let y = helper(5);
}
"#,
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Inline,
            target: "helper".to_string(),
            params: Some(serde_json::json!({
                "file_path": rust_file.to_str().unwrap()
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        let output = result.expect("inline must answer");
        assert_eq!(output.action, RefactorAction::Inline);
        assert_unsupported(&output);
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_inline_invalid_target() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let rust_file = tempdir_path.join("test.rs");
        std::fs::write(&rust_file, "fn foo() {}\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Inline,
            target: "nonexistent_function".to_string(),
            params: Some(serde_json::json!({
                "file_path": rust_file.to_str().unwrap()
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(!output.success);
    }

    // =========================================================================
    // handle_safe_refactor Tests - ChangeSignature Action
    // =========================================================================

    #[tokio::test]
    async fn test_handle_safe_refactor_change_signature_valid() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let rust_file = tempdir_path.join("test.rs");
        std::fs::write(
            &rust_file,
            r#"
fn process(x: i32, y: i32) -> i32 {
    x + y
}
"#,
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::ChangeSignature,
            target: "process".to_string(),
            params: Some(serde_json::json!({
                "new_parameters": [
                    {"name": "a", "type_annotation": "i32"},
                    {"name": "b", "type_annotation": "i32"},
                    {"name": "c", "type_annotation": "i32", "default_value": "0"}
                ],
                "file_path": rust_file.to_str().unwrap()
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        let output = result.expect("change_signature must answer");
        assert_eq!(output.action, RefactorAction::ChangeSignature);
        assert_unsupported(&output);
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_change_signature_missing_params() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::ChangeSignature,
            target: "some_func".to_string(),
            params: None, // Missing new_parameters
        };

        let result = handle_safe_refactor(&ctx, input).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, HandlerError::InvalidInput(_)));
        let error_msg = match err {
            HandlerError::InvalidInput(msg) => msg,
            _ => String::new(),
        };
        assert!(error_msg.contains("new_parameters") || error_msg.contains("change_signature"));
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_change_signature_invalid_params() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::ChangeSignature,
            target: "some_func".to_string(),
            params: Some(serde_json::json!({
                "new_parameters": "not_an_array" // Should be array
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, HandlerError::InvalidInput(_)));
    }

    // =========================================================================
    // handle_safe_refactor Tests - Move Action
    // =========================================================================

    #[tokio::test]
    async fn test_handle_safe_refactor_move_valid() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        // Create source and target files
        let source_file = tempdir_path.join("source.rs");
        let target_file = tempdir_path.join("target.rs");
        std::fs::write(&source_file, "pub struct MyStruct {}\n").unwrap();
        std::fs::write(&target_file, "// target file\n").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Move,
            target: "MyStruct".to_string(),
            params: Some(serde_json::json!({
                "source_path": source_file.to_str().unwrap(),
                "target_path": target_file.to_str().unwrap()
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        let output = result.expect("move must answer");
        assert_eq!(output.action, RefactorAction::Move);
        assert_unsupported(&output);
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_move_missing_source_path() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Move,
            target: "SomeStruct".to_string(),
            params: Some(serde_json::json!({
                // Missing source_path
                "target_path": "/some/path.rs"
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, HandlerError::InvalidInput(_)));
        let error_msg = match err {
            HandlerError::InvalidInput(msg) => msg,
            _ => String::new(),
        };
        assert!(error_msg.contains("source_path"));
    }

    #[tokio::test]
    async fn test_handle_safe_refactor_move_missing_target_path() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Move,
            target: "SomeStruct".to_string(),
            params: Some(serde_json::json!({
                "source_path": "/some/source.rs"
                // Missing target_path
            })),
        };

        let result = handle_safe_refactor(&ctx, input).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, HandlerError::InvalidInput(_)));
        let error_msg = match err {
            HandlerError::InvalidInput(msg) => msg,
            _ => String::new(),
        };
        assert!(error_msg.contains("target_path"));
    }

    // =========================================================================
    // Error Cases - Validation Failures
    // =========================================================================

    /// A refactor target that is not an identifier must be refused
    /// with a reason, and must never report success or report edits.
    ///
    /// This used to assert `result.is_ok() || result.is_err()`, which
    /// is true for every `Result` — the SQL-injection probe was
    /// asserting that the function returned something. What it
    /// actually does: `ctx.validator.validate_query` only checks the
    /// query *length*, so the payload passes validation untouched; the
    /// rename then resolves `working_dir/<payload>` as a file path,
    /// fails to read it, and surfaces as `success: false` with the
    /// I/O reason. That is safe — nothing interprets the string, and
    /// CogniCode has no SQL layer — but it is safe by accident of the
    /// payload naming a nonexistent file, not by validation.
    #[tokio::test]
    async fn test_handle_safe_refactor_invalid_query() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let payload = "'; DROP TABLE users;--";
        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: payload.to_string(),
            params: Some(serde_json::json!({
                "new_name": "safe_name"
            })),
        };

        let output = handle_safe_refactor(&ctx, input)
            .await
            .expect("a SQL-injection-shaped target must be answered, not error the whole call");

        assert!(
            !output.success,
            "a refactor whose target names no existing symbol must not \
             report success; got {output:?}"
        );
        let reason = output
            .error_message
            .expect("a failed refactor must carry an error_message");
        assert!(
            reason.contains("Failed to read"),
            "the refusal must come from resolving the target, not from \
             silently accepting it; got: {reason}"
        );
        assert!(
            output.changes.is_empty(),
            "a refused refactor must not report edits; got {:?}",
            output.changes
        );
        assert!(
            !output.validation_result.is_valid && !output.validation_result.errors.is_empty(),
            "validation_result must record the failure; got {:?}",
            output.validation_result
        );

        // Nothing on disk may have been created for the payload name.
        assert!(
            !tempdir_path.join(payload).exists(),
            "the payload must never have been treated as a real path"
        );
    }

    /// An empty target is the same class of input: it must be refused
    /// with a reason, not resolved against the workspace root and
    /// reported as a successful rename of nothing.
    #[tokio::test]
    async fn test_handle_safe_refactor_empty_target() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = SafeRefactorInput {
            action: RefactorAction::Rename,
            target: "".to_string(),
            params: Some(serde_json::json!({
                "new_name": "new_name"
            })),
        };

        let output = handle_safe_refactor(&ctx, input)
            .await
            .expect("an empty target must be answered, not error the whole call");

        assert!(
            !output.success,
            "an empty refactor target must not report success; got {output:?}"
        );
        assert!(
            output.error_message.is_some(),
            "an empty target must carry an error_message; got {output:?}"
        );
        assert!(
            output.changes.is_empty(),
            "a refused refactor must not report edits; got {:?}",
            output.changes
        );
        assert!(
            !output.validation_result.is_valid,
            "validation_result must be invalid; got {:?}",
            output.validation_result
        );
    }

    // =========================================================================
    // Path confinement: every path a refactor names is judged by the session
    // =========================================================================

    /// One input per place where `safe_refactor` takes a path from the
    /// caller: the `file_path` / `source_path` / `target_path` params, and
    /// the `target` that stands in for the file when no param names one.
    fn path_bearing_inputs(file: &str) -> Vec<(&'static str, SafeRefactorInput)> {
        use serde_json::json;
        let with_target = |action, target: &str, params| SafeRefactorInput {
            action,
            target: target.to_string(),
            params: Some(params),
        };
        vec![
            (
                "rename.file_path",
                with_target(
                    RefactorAction::Rename,
                    "foo",
                    json!({"new_name": "bar", "file_path": file}),
                ),
            ),
            (
                "rename.target",
                with_target(RefactorAction::Rename, file, json!({"new_name": "bar"})),
            ),
            (
                "extract.file_path",
                with_target(
                    RefactorAction::Extract,
                    "foo",
                    json!({"new_name": "bar", "file_path": file}),
                ),
            ),
            (
                "extract.target",
                with_target(RefactorAction::Extract, file, json!({"new_name": "bar"})),
            ),
            (
                "inline.file_path",
                with_target(RefactorAction::Inline, "foo", json!({"file_path": file})),
            ),
            (
                "inline.target",
                with_target(RefactorAction::Inline, file, json!({})),
            ),
            (
                "move.source_path",
                with_target(
                    RefactorAction::Move,
                    "foo",
                    json!({"source_path": file, "target_path": "dst.rs"}),
                ),
            ),
            (
                "move.target_path",
                with_target(
                    RefactorAction::Move,
                    "foo",
                    json!({"source_path": "src.rs", "target_path": file}),
                ),
            ),
            (
                "change_signature.file_path",
                with_target(
                    RefactorAction::ChangeSignature,
                    "foo",
                    json!({"new_parameters": [], "file_path": file}),
                ),
            ),
            (
                "change_signature.target",
                with_target(
                    RefactorAction::ChangeSignature,
                    file,
                    json!({"new_parameters": []}),
                ),
            ),
        ]
    }

    /// A refactor reads the file it is pointed at. A path outside the
    /// workspace is not the session's to read, whichever param carries it:
    /// every one is refused with a security error before any file is
    /// opened. The service reads whatever it is handed, so this is the only
    /// place the boundary can be held.
    #[tokio::test]
    async fn test_safe_refactor_refuses_absolute_paths_outside_the_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.rs");
        std::fs::write(&secret, "fn foo() {}\nfn main() { foo(); }").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(workspace.path().to_path_buf())
            .build();

        let mut leaked = Vec::new();
        for (site, input) in path_bearing_inputs(secret.to_str().unwrap()) {
            match handle_safe_refactor(&ctx, input).await {
                Err(HandlerError::Security(_)) => {}
                other => leaked.push(format!("{site}: {other:?}")),
            }
        }
        assert!(
            leaked.is_empty(),
            "these sites accepted a path outside the workspace instead of \
             refusing it with a security error:\n{}",
            leaked.join("\n")
        );
    }

    /// The same sites with a `..` escape: relative, so it is joined to the
    /// workspace and must still be judged.
    #[tokio::test]
    async fn test_safe_refactor_refuses_parent_traversal() {
        let workspace = tempfile::tempdir().unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(workspace.path().to_path_buf())
            .build();

        let mut leaked = Vec::new();
        for (site, input) in path_bearing_inputs("../../../../etc/hostname") {
            match handle_safe_refactor(&ctx, input).await {
                Err(HandlerError::Security(_)) => {}
                other => leaked.push(format!("{site}: {other:?}")),
            }
        }
        assert!(
            leaked.is_empty(),
            "these sites accepted a `..` escape instead of refusing it:\n{}",
            leaked.join("\n")
        );
    }

    /// A link that lives inside the workspace but points outside it is the
    /// way a plain relative name reaches a file the session does not own:
    /// the sites must refuse it, not follow it.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_safe_refactor_refuses_a_symlink_that_leaves_the_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.rs");
        std::fs::write(&secret, "fn foo() {}\nfn main() { foo(); }").unwrap();
        std::os::unix::fs::symlink(&secret, workspace.path().join("link.rs")).unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(workspace.path().to_path_buf())
            .build();

        let mut leaked = Vec::new();
        for (site, input) in path_bearing_inputs("link.rs") {
            match handle_safe_refactor(&ctx, input).await {
                Err(HandlerError::Security(_)) => {}
                other => leaked.push(format!("{site}: {other:?}")),
            }
        }
        assert!(
            leaked.is_empty(),
            "these sites followed a symlink out of the workspace:\n{}",
            leaked.join("\n")
        );
    }

    /// The opposite sign: an absolute path that points INSIDE the workspace
    /// is still the caller's to name. It must reach the service, which
    /// answers about the file (success or a reasoned failure) and never
    /// with a security refusal.
    #[tokio::test]
    async fn test_safe_refactor_accepts_absolute_paths_inside_the_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        let inside = workspace.path().join("lib.rs");
        std::fs::write(&inside, "fn foo() {}\nfn main() { foo(); }").unwrap();
        let ctx = HandlerContext::builder()
            .with_working_dir(workspace.path().to_path_buf())
            .build();

        let mut refused = Vec::new();
        for (site, input) in path_bearing_inputs(inside.to_str().unwrap()) {
            if let Err(HandlerError::Security(e)) = handle_safe_refactor(&ctx, input).await {
                refused.push(format!("{site}: {e}"));
            }
        }
        assert!(
            refused.is_empty(),
            "a path inside the workspace must not be refused:\n{}",
            refused.join("\n")
        );
    }

    // =========================================================================
    // handle_validate_syntax Tests
    // =========================================================================

    #[tokio::test]
    async fn test_handle_validate_syntax_valid_rust_file() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let rust_file = tempdir_path.join("valid.rs");
        std::fs::write(
            &rust_file,
            r#"
fn main() {
    println!("Hello, world!");
}
"#,
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = ValidateSyntaxInput {
            file_path: rust_file.to_str().unwrap().to_string(),
        };

        let result = handle_validate_syntax(&ctx, input).await;
        assert!(result.is_ok());
        let output = result.unwrap();
        assert_eq!(output.file_path, rust_file.to_str().unwrap());
    }

    #[tokio::test]
    async fn test_handle_validate_syntax_invalid_rust_file() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let rust_file = tempdir_path.join("invalid.rs");
        // Write invalid Rust code (missing closing brace)
        std::fs::write(&rust_file, "fn main() { println!(\"Hello\"); ").unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = ValidateSyntaxInput {
            file_path: rust_file.to_str().unwrap().to_string(),
        };

        let result = handle_validate_syntax(&ctx, input).await;
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(!output.is_valid);
        assert!(!output.errors.is_empty());
    }

    #[tokio::test]
    async fn test_handle_validate_syntax_nonexistent_file() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = ValidateSyntaxInput {
            file_path: tempdir_path
                .join("nonexistent.rs")
                .to_str()
                .unwrap()
                .to_string(),
        };

        let result = handle_validate_syntax(&ctx, input).await;
        // Should return Ok with is_valid=false for nonexistent file
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(!output.is_valid);
    }

    #[tokio::test]
    async fn test_handle_validate_syntax_python_file() {
        let tempdir = tempfile::tempdir().unwrap();
        let tempdir_path = tempdir.path();

        let py_file = tempdir_path.join("valid.py");
        std::fs::write(
            &py_file,
            r#"
def main():
    print("Hello, world!")

main()
"#,
        )
        .unwrap();

        let ctx = HandlerContext::builder()
            .with_working_dir(tempdir_path.to_path_buf())
            .build();

        let input = ValidateSyntaxInput {
            file_path: py_file.to_str().unwrap().to_string(),
        };

        let result = handle_validate_syntax(&ctx, input).await;
        assert!(result.is_ok());
        let output = result.unwrap();
        // Python files should be valid
        assert!(output.is_valid);
    }
}

/// Which side of the line a preview failure falls on.
///
/// Five of `PreviewError`'s seven variants describe a plan the caller has to
/// fix: a file outside the workspace, a missing file, a symlink escape, two
/// overlapping edits, a range past end-of-file. Reporting those as `Internal`
/// tells the operator their server is broken when the request is what is —
/// and per the project contract an `Internal` answer must never stand in for
/// a clean one. The other two — no usable workspace root, and a read that
/// failed for a reason we did not classify — genuinely are this side's
/// problem, so they stay `Internal`.
///
/// The split is exhaustive on purpose: a new variant fails to compile here
/// rather than silently inheriting one of the two answers.
fn classify_preview_error(e: crate::refactor::preview::PreviewError) -> HandlerError {
    use crate::refactor::preview::PreviewError;
    match e {
        PreviewError::PathEscapesWorkspace(_)
        | PreviewError::AffectedFileMissing(_)
        | PreviewError::SymlinkEscape(_)
        | PreviewError::OverlappingEdits { .. }
        | PreviewError::RangeOutOfBounds { .. } => {
            HandlerError::InvalidInput(format!("refactor plan rejected: {e}"))
        }
        PreviewError::InvalidWorkspaceRoot(_) | PreviewError::IoError(_) => {
            HandlerError::Internal(format!("refactor preview failed: {e}"))
        }
    }
}

/// `safe_refactor_preview`: render a `RefactorPlan` as a deterministic,
/// non-mutating preview with a unified diff per file.
///
/// MEDIDO 2026-10-18. This capability has existed in `refactor::preview`
/// since B5.W2, fully implemented and tested, with no caller outside tests:
/// it was announced in `product/tools.json` and had no dispatch arm, so a
/// client that trusted `tools/list` got `ToolNotFound`. The gap was not the
/// preview — it was the wire.
///
/// The handler is read-only by construction: `render_preview` writes nothing
/// (pinned by `preview_does_not_modify_files`), and the input carries no
/// authorization field, so a `--read-only` session can serve it.
#[cognicode_macros::aix_tool(
    name = "safe_refactor_preview",
    description = "Render a deterministic, non-mutating preview of a RefactorPlan.",
    input_schema = SafeRefactorPreviewInput
)]
pub async fn handle_safe_refactor_preview(
    ctx: &HandlerContext,
    input: SafeRefactorPreviewInput,
) -> HandlerResult<crate::refactor::preview::RefactorPreview> {
    // Exactly one source for the plan. Falling back from a missing `plan_json`
    // to an empty plan, or preferring `plan_path` when the caller sent the
    // other, would answer with a preview of something nobody asked for.
    let plan = match (input.plan_path, input.plan_json) {
        (Some(_), Some(_)) => {
            return Err(HandlerError::InvalidInput(
                "safe_refactor_preview takes `plan_path` or `plan_json`, not both".to_string(),
            ));
        }
        (Some(path), None) => {
            let raw = std::path::Path::new(&path);
            let absolute = if raw.is_absolute() {
                raw.to_path_buf()
            } else {
                ctx.working_dir.join(raw)
            };
            ctx.validator.validate_path(&absolute)?;
            crate::refactor::plan::load_plan_from_file(&absolute).map_err(|e| match e {
                // Every variant here is the caller's file being wrong —
                // absent, unreadable, malformed, empty, or edited since it was
                // written. None of them is a fault of this server, and calling
                // one `Internal` would hand the caller a fault report for
                // their own typo.
                crate::refactor::plan::PlanIoError::Io(ref io)
                    if io.kind() == std::io::ErrorKind::NotFound =>
                {
                    HandlerError::NotFound(format!("no RefactorPlan at {}", absolute.display()))
                }
                other => HandlerError::InvalidInput(format!("refactor plan unusable: {other}")),
            })?
        }
        (None, Some(raw)) => serde_json::from_str::<crate::refactor::plan::RefactorPlan>(
            raw.as_str(),
        )
        .map_err(|e| HandlerError::InvalidInput(format!("invalid RefactorPlan JSON: {e}")))?,
        (None, None) => {
            return Err(HandlerError::InvalidInput(
                "safe_refactor_preview needs either `plan_path` or `plan_json`".to_string(),
            ));
        }
    };

    // The workspace is the session's anchor, not a caller-supplied path: a
    // preview reads files to render diffs, and the caller choosing which
    // directory that is would put the read boundary in the wrong hands.
    crate::refactor::preview::render_preview(&plan, &ctx.working_dir)
        .map_err(classify_preview_error)
}
