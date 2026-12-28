//! CGH-321 — Extract and inline apply only to the selected block/symbol.
//!
//! These tests exercise the public refactor surface without writing files,
//! except where the preview service reads a fixture the test owns.

use cognicode_core::application::services::refactor_service::RefactorService;
use cognicode_core::domain::safety::SafetyGate;
use cognicode_core::domain::value_objects::{Location, SourceRange};
use cognicode_core::infrastructure::parser::{Language, TreeSitterParser};
use cognicode_core::infrastructure::refactor::extract_strategy::ExtractionPlan;
use cognicode_core::infrastructure::refactor::inline_strategy::InliningPlan;
use cognicode_core::infrastructure::refactor::{ExtractStrategy, InlineStrategy};
use std::sync::Arc;

fn extract_strategy(language: Language) -> ExtractStrategy {
    let parser = TreeSitterParser::new(language).unwrap();
    ExtractStrategy::new(Arc::new(parser), SafetyGate::new())
}

fn inline_strategy(language: Language) -> InlineStrategy {
    let parser = TreeSitterParser::new(language).unwrap();
    InlineStrategy::new(Arc::new(parser), SafetyGate::new())
}

fn plan(range: SourceRange, name: &str, body: &str) -> ExtractionPlan {
    ExtractionPlan {
        block_range: range,
        new_function_name: name.to_string(),
        free_variables: vec![],
        return_variable: None,
        has_return_value: false,
        block_body: body.to_string(),
        return_type_hint: None,
    }
}

fn range(line: u32, start_col: u32, end_col: u32) -> SourceRange {
    SourceRange::new(
        Location::new("x.rs", line, start_col),
        Location::new("x.rs", line, end_col),
    )
}

#[test]
fn extract_only_changes_the_selected_block_and_keeps_the_original_call() {
    let source = "fn first() {\n    ping();\n}\nfn second() {\n    ping();\n}\n";
    let strategy = extract_strategy(Language::Rust);

    // The first ping() body: line 1 (zero-based), columns 4..11.
    let got = strategy
        .apply_extraction(source, plan(range(1, 4, 11), "extracted", "ping();"))
        .expect("extraction must succeed");

    assert!(
        got.contains("fn second() {\n    ping();\n}"),
        "the second function must stay byte-identical, got:\n{got}"
    );
    assert_eq!(
        got.matches("ping();").count(),
        2,
        "only the selected call is replaced and the extracted body keeps the original call; got:\n{got}"
    );
    assert!(
        got.contains("fn extracted() {\n    ping();\n}"),
        "the extracted function must preserve the original call, got:\n{got}"
    );
    assert!(
        !got.contains("fn extracted() {\n    extracted();\n}"),
        "the extracted function must not call itself, got:\n{got}"
    );
}

#[test]
fn extract_does_not_touch_comment_or_second_identical_call() {
    let source = "fn first() {\n    // ping(); in a comment\n    ping();\n}\nfn second() {\n    ping();\n}\n";
    let strategy = extract_strategy(Language::Rust);

    let got = strategy
        .apply_extraction(source, plan(range(2, 4, 11), "extracted", "ping();"))
        .expect("extraction must succeed");

    assert!(
        got.contains("    // ping(); in a comment"),
        "a comment with the same text is not the selected range, got:\n{got}"
    );
    assert!(
        got.contains("fn second() {\n    ping();\n}"),
        "the second function must stay intact, got:\n{got}"
    );
    assert!(
        got.contains("fn first() {\n    // ping(); in a comment\n    extracted();\n}"),
        "only the selected call is replaced, got:\n{got}"
    );
    assert!(
        got.contains("fn extracted() {\n    ping();\n}"),
        "the extracted body preserves the original call, got:\n{got}"
    );
}

#[test]
fn extract_preserves_crlf_line_endings_and_second_function_bytes() {
    let source = "fn first() {\r\n    ping();\r\n}\r\nfn second() {\r\n    ping();\r\n}\r\n";
    let strategy = extract_strategy(Language::Rust);

    let got = strategy
        .apply_extraction(source, plan(range(1, 4, 11), "extracted", "ping();"))
        .expect("extraction must succeed");

    assert!(
        got.contains("fn second() {\r\n    ping();\r\n}\r\n"),
        "the second function must keep its CRLF bytes, got: {got:?}"
    );
    assert!(
        got.contains("fn first() {\r\n    extracted();\r\n}"),
        "the selected call is replaced preserving CRLF, got: {got:?}"
    );
    assert_eq!(
        got.matches("ping();").count(),
        2,
        "one in the second function and one in the extracted body, got: {got:?}"
    );
}

#[test]
fn extract_uses_byte_columns_for_unicode_and_leaves_other_text_alone() {
    // "á" and "é" are two bytes each: columns are byte offsets.
    let line1 = "    let s = \"áé\"; ping();";
    let start = line1.find("ping();").unwrap() as u32;
    let end = start + "ping();".len() as u32;
    let source = format!("fn first() {{\n{line1}\n}}\nfn second() {{\n    ping();\n}}\n");
    let strategy = extract_strategy(Language::Rust);

    let got = strategy
        .apply_extraction(&source, plan(range(1, start, end), "extracted", "ping();"))
        .expect("extraction must succeed");

    assert!(
        got.contains("let s = \"áé\"; extracted();"),
        "unicode before the block must be preserved and only the block replaced, got:\n{got}"
    );
    assert!(
        got.contains("fn second() {\n    ping();\n}"),
        "the second function must stay intact, got:\n{got}"
    );
    assert!(
        got.contains("fn extracted() {\n    ping();\n}"),
        "the extracted body keeps the original call, got:\n{got}"
    );
}

#[test]
fn extract_rejects_invalid_and_mid_codepoint_ranges() {
    let strategy = extract_strategy(Language::Rust);
    let source = "fn first() {\n    let s = \"á\";\n}\n";

    // Column beyond the end of the line is not clamped: it is invalid.
    let err = strategy
        .apply_extraction(source, plan(range(1, 4, 999), "extracted", "x"))
        .expect_err("an end column past the line must be rejected");
    assert!(
        err.to_string().contains("range") || err.to_string().contains("column"),
        "{err}"
    );

    // Slicing in the middle of a multi-byte character is rejected, not panicked.
    let err = strategy
        .apply_extraction(source, plan(range(1, 14, 20), "extracted", "á"))
        .expect_err("a mid-codepoint range must be rejected");
    assert!(
        err.to_string().contains("UTF-8") || err.to_string().contains("boundary"),
        "{err}"
    );
}

#[test]
fn extract_rejects_plan_when_source_no_longer_matches_the_block() {
    let strategy = extract_strategy(Language::Rust);
    let planned = plan(range(1, 4, 11), "extracted", "ping();");

    let modified = "fn first() {\n    pong();\n}\nfn second() {\n    ping();\n}\n";
    let err = strategy
        .apply_extraction(modified, planned)
        .expect_err("a plan computed on different source bytes must be rejected");
    assert!(
        err.to_string().contains("source") || err.to_string().contains("changed"),
        "{err}"
    );
}

#[test]
fn plan_guarantee_is_scoped_to_the_selected_block() {
    let strategy = extract_strategy(Language::Rust);
    let planned = plan(range(1, 4, 11), "extracted", "ping();");

    // The selected block is byte-identical; only another function changed.
    let changed_elsewhere = "fn first() {\n    ping();\n}\nfn second() {\n    pong();\n}\n";
    let got = strategy
        .apply_extraction(changed_elsewhere, planned)
        .expect("changes outside the selected block are outside the plan's guarantee");
    assert!(
        got.contains("fn second() {\n    pong();\n}"),
        "text outside the selected block stays as-is, got:\n{got}"
    );
}

#[test]
fn execute_refusal_leaves_the_file_bytes_untouched() {
    use cognicode_core::domain::aggregates::Symbol;
    use cognicode_core::domain::aggregates::refactor::{
        Refactor, RefactorKind, RefactorParameters,
    };
    use cognicode_core::domain::traits::refactor_strategy::RefactorStrategy;
    use cognicode_core::domain::value_objects::SymbolKind;

    let path =
        std::env::temp_dir().join(format!("cgh-321-exec-no-write-{}.rs", std::process::id()));
    let source = "fn first() {\n    ping();\n}\n";
    std::fs::write(&path, source).unwrap();
    let strategy = extract_strategy(Language::Rust);
    let symbol = Symbol::new(
        "first",
        SymbolKind::Function,
        Location::new(path.to_str().unwrap(), 0, 0),
    );
    // The writing path (`execute`) refuses an invalid extraction target
    // before writing. There is no stale-plan window in this path: it reads
    // the source once and derives the plan from those same bytes.
    let refactor = Refactor::new(
        RefactorKind::Extract,
        symbol,
        RefactorParameters::new().with_extraction_target("bad name"),
    );
    let err = strategy
        .execute(&refactor)
        .expect_err("an invalid extraction target must be refused");
    assert!(err.to_string().contains("Validation failed"), "{err}");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        source,
        "a refused execute writes nothing to the file"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn inline_rejects_invalid_call_range_without_replacement() {
    let strategy = inline_strategy(Language::Rust);
    let source =
        "fn helper(x: i32) -> i32 {\n    x * 2\n}\nfn main() {\n    let y = helper(5);\n}\n";
    let def = strategy
        .find_function_definition(source, "helper")
        .unwrap()
        .expect("helper definition");
    let mut call = strategy
        .find_call_sites(source, "helper")
        .unwrap()
        .remove(0);
    call.range = range(4, 0, 999);
    let plan = InliningPlan {
        function_range: def.range.clone(),
        function_body: def.body.clone().expect("body"),
        call_sites: vec![call],
        return_type: def.return_type.clone(),
    };
    let err = strategy
        .apply_inlining(source, plan)
        .expect_err("an out-of-bounds call range must be rejected");
    assert!(
        err.to_string().contains("column") || err.to_string().contains("out of bounds"),
        "{err}"
    );
}

#[test]
fn extract_preview_of_first_symbol_is_independent_of_a_second_function() {
    let path = std::env::temp_dir().join(format!("preview-cgh-321-{}.rs", std::process::id()));
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, "").unwrap();
    let service = RefactorService::new();
    let file = path.to_str().unwrap();

    let preview = |source: &str| {
        std::fs::write(&path, source).unwrap();
        let response = service
            .extract_symbol_with_target(file, "first", "extract_first")
            .expect("preview must succeed");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            source,
            "the preview path must not write the file"
        );
        (response.description, response.change_count)
    };

    let before = preview("fn first() {}\n");
    let after = preview("fn first() {}\nfn second() {\n    let x = 1;\n    let y = x + 1;\n}\n");
    let _ = std::fs::remove_file(&path);

    assert_eq!(
        before, after,
        "adding an unrelated second() must not change first()'s preview"
    );
}

#[test]
fn extract_plan_matches_the_transformation_byte_for_byte() {
    let source = "fn first() {\n    ping();\n}\nfn second() {\n    ping();\n}\n";
    let strategy = extract_strategy(Language::Rust);
    let extraction = plan(range(1, 4, 11), "extracted", "ping();");

    let edits = strategy
        .plan_extraction(source, &extraction)
        .expect("plan must be produced");
    assert_eq!(edits.len(), 2, "one replacement and one insertion");
    assert_eq!(
        edits[0].range,
        17..24,
        "the edit targets the selected block"
    );

    let transformed = strategy
        .apply_extraction(source, extraction)
        .expect("transformation must succeed");
    let from_plan =
        cognicode_core::infrastructure::refactor::source_edits::apply_edits(source, &edits)
            .expect("the planned edits must apply");
    assert_eq!(
        transformed.as_bytes(),
        from_plan.as_bytes(),
        "the approved plan must match the transformation byte for byte"
    );
}

#[test]
fn inline_replaces_only_the_call_range_and_keeps_foreign_text() {
    let strategy = inline_strategy(Language::Rust);
    let source = "fn helper(x: i32) -> i32 {\n    x * 2\n}\n\nfn main() {\n    // helper(5) mentioned in a comment\n    let y = helper(5);\n}\n";

    let def = strategy
        .find_function_definition(source, "helper")
        .unwrap()
        .expect("helper definition");
    let calls = strategy.find_call_sites(source, "helper").unwrap();
    assert_eq!(calls.len(), 1, "only the real call is a call site");

    let plan = InliningPlan {
        function_range: def.range.clone(),
        function_body: def.body.clone().expect("body"),
        call_sites: calls,
        return_type: def.return_type.clone(),
    };
    let got = strategy
        .apply_inlining(source, plan)
        .expect("inlining must succeed");

    assert!(
        got.contains("    // helper(5) mentioned in a comment"),
        "the comment is not the call site and must not be rewritten, got:\n{got}"
    );
    assert!(
        got.contains("    let y = {") && got.contains("5 * 2"),
        "the actual call is replaced by the inlined body, got:\n{got}"
    );
    assert!(
        !got.contains("let y = helper(5)"),
        "the selected call range is replaced, got:\n{got}"
    );
    assert!(
        !got.contains("fn helper("),
        "the function definition is removed, got:\n{got}"
    );
}
