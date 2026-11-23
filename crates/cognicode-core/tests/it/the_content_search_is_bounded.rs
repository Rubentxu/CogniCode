//! The content search declares a bound, and a corpus bigger than it gets a
//! bounded answer.
//!
//! ## The defect
//!
//! The content search walked the whole tree with no bound: its cost
//! depended on the tree and not on the question. The tool was the only one
//! of its family that declared no bound — `retrieve_and_verify` declares
//! the longest its work may take, and the window of the dispatch is
//! derived from that declaration, so the window and the work read the same
//! number. The content search declared nothing, so nothing stopped its
//! walk: the dispatch window was the only thing that could cut it, and a
//! cut is a timeout, not an answer.
//!
//! ## What is measured
//!
//! - A corpus bigger than the bound the search declares gets a **bounded
//!   answer**: the answer arrives, it says `partial`, and the reason names
//!   the bound that stopped it. It is not a timeout.
//! - The corpus is above the index threshold, so the cold build of the
//!   index is paid inside the call — the case the bound exists for.
//! - A search that fits inside the bound is unchanged: it is `complete`
//!   and it publishes the same answer it published before the bound
//!   existed.
//!
//! ## The bound is the sibling's
//!
//! The numbers are the ones the usage search declares for the same family
//! of work (`USAGE_SEARCH_BUDGET`): ten seconds and fifty thousand files.
//! One job, one number: two numbers for the same walk over the corpus
//! would be two answers to the same question.

use cognicode_core::application::services::file_operations::FileOperationsService;
use cognicode_core::application::services::text_index_policy::TextIndexPolicy;
use cognicode_core::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis;
use cognicode_core::infrastructure::verification::RustVerifier;
use cognicode_core::interface::mcp::handlers::{HandlerContext, handle_search_content};
use cognicode_core::interface::mcp::schemas::SearchContentInput;
use cognicode_core::interface::mcp::security::InputValidator;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How long the test waits for an answer before it gives up on it.
///
/// The rule is the hard one: a test that waits without a deadline is a
/// test that can never finish, and a test that never finishes holds the
/// whole suite.
const DEADLINE: Duration = Duration::from_secs(120);

/// The pattern no file of the corpus names.
///
/// A pattern that matched would stop the search at `max_results` and the
/// walk would never reach the bound: the test would measure the limit of
/// the matches instead of the bound of the work.
const ABSENT: &str = "ZZZ_NO_SUCH_TOKEN_ZZZ";

/// The body of every file of the corpus.
///
/// Sixty-five bytes a file: fifty thousand of them are above the two
/// mebibytes the index policy measures, so the corpus gets the index and
/// the cold build of the index is paid inside the call.
const BODY: &str = "let value = compute(alpha, beta, gamma) + delta_epsilon * foxtrot;\n";

/// A workspace with `count` files that do not name the absent pattern.
fn workspace(count: usize) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_path_buf();
    for index in 0..count {
        std::fs::write(root.join(format!("f{index:06}.rs")), BODY).expect("written");
    }
    (dir, root)
}

/// The service the product gives this workspace, with the index the policy
/// grants it.
fn service_over(root: &Path) -> Arc<FileOperationsService> {
    let service = FileOperationsService::new(
        root.to_string_lossy().to_string(),
        Arc::new(InputValidator::new().with_workspace(vec![root.to_path_buf()])),
        Arc::new(RustVerifier::new()),
        Arc::new(TreeSitterSyntaxAnalysis::new()),
    );
    match TextIndexPolicy::default().config_for(root) {
        Some(config) => Arc::new(service.with_text_index(config)),
        None => Arc::new(service),
    }
}

/// The search of the absent pattern over the whole workspace.
fn search_input() -> SearchContentInput {
    SearchContentInput {
        pattern: ABSENT.to_string(),
        path: None,
        file_glob: None,
        regex: Some(true),
        case_insensitive: Some(false),
        max_results: Some(1),
        context_lines: Some(0),
        cursor: None,
        offset: None,
    }
}

/// A corpus bigger than the bound gets a bounded answer, not a timeout.
///
/// The corpus is above the index threshold and above the file budget the
/// search declares, so the walk stops at the bound. The answer says so:
/// it arrives, it is `partial`, and the reason names the bound that
/// stopped it.
#[tokio::test]
async fn a_corpus_bigger_than_the_bound_gets_a_bounded_answer() {
    // One file more than the bound allows: the walk reaches the bound and
    // stops there, and the tree still holds a file it did not read. The
    // bound is read through the interface — the same place the consumer
    // reads it.
    let files = cognicode_core::interface::mcp::work_budget::declared_budget("search_content")
        .expect("the content search declares a budget")
        .max_entities
        .expect("the search declares a file budget")
        + 1;
    let (_tmp, root) = workspace(files);
    let ctx = HandlerContext::builder()
        .with_working_dir(root.clone())
        .with_file_ops_service(service_over(&root))
        .build();

    let answer = tokio::time::timeout(DEADLINE, handle_search_content(&ctx, search_input()))
        .await
        .expect("the search answers within its deadline")
        .expect("the search answers: the bound stops the walk, it does not fail the call");

    assert_eq!(
        answer.coverage.status, "partial",
        "a search that stopped at the bound does not say it covered the tree: {answer:?}"
    );
    let reason = answer
        .coverage
        .skipped_files
        .iter()
        .find(|file| file.reason.contains("file budget"))
        .unwrap_or_else(|| panic!("the answer names the bound that stopped it: {answer:?}"));
    assert!(
        reason.reason.contains("50000"),
        "the answer names the bound with its number: {reason:?}"
    );
    assert_eq!(
        answer.total, 0,
        "the pattern is in no file of the corpus: {answer:?}"
    );
}

/// The catalogue publishes the bound the search declares.
///
/// The bound is declared once, in the layer that does the work, and it
/// reaches the consumer twice: in the answer and in the published
/// catalogue. The two read the same number, so this test compares the
/// published one with the declared one — a catalogue that drifted from
/// the code would publish a promise the product does not keep.
#[test]
fn the_catalogue_publishes_the_bound_the_search_declares() {
    use cognicode_core::interface::catalog::load_tool_catalog;
    use cognicode_core::interface::mcp::work_budget::declared_budget;

    let budget = declared_budget("search_content").expect("the search declares a budget");
    let descriptor = load_tool_catalog()
        .into_iter()
        .find(|descriptor| descriptor.name == "search_content")
        .expect("the catalogue publishes the content search");
    let metadata = &descriptor.runtime_metadata;

    assert_eq!(
        metadata
            .get("work_budget_ms")
            .and_then(serde_json::Value::as_u64),
        budget.max_elapsed.map(|limit| limit.as_millis() as u64),
        "the catalogue publishes the time bound the search declares"
    );
    assert_eq!(
        metadata
            .get("work_budget_files")
            .and_then(serde_json::Value::as_u64),
        budget.max_entities.map(|files| files as u64),
        "the catalogue publishes the file bound the search declares"
    );
}

/// The control: a search that fits inside the bound is unchanged.
///
/// The bound must not turn every answer into a partial one: a search that
/// read the whole tree and found what it was looking for covers it.
#[tokio::test]
async fn a_search_that_fits_inside_the_bound_is_complete() {
    let (_tmp, root) = workspace(3);
    let ctx = HandlerContext::builder()
        .with_working_dir(root.clone())
        .with_file_ops_service(service_over(&root))
        .build();

    let answer = tokio::time::timeout(DEADLINE, handle_search_content(&ctx, search_input()))
        .await
        .expect("the search answers within its deadline")
        .expect("the search answers");

    assert_eq!(
        answer.coverage.status, "complete",
        "a search that read the whole tree covers it: {answer:?}"
    );
    assert_eq!(
        answer.files_scanned, 3,
        "the search read every file of the tree: {answer:?}"
    );
}
