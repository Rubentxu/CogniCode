//! Overwriting a file says which version it replaces.
//!
//! A write that replaces a whole file is how one agent's work disappears
//! under another's: nothing in the request says what was there before, so
//! nothing can tell that it was replaced. The declared version is what
//! makes the two comparable, so a write over a file that exists has to
//! declare it — and a declared version that does not match is refused.
//!
//! The rule lives in the application layer, so it holds for every
//! consumer: the MCP server, the CLI and the SDK go through the same
//! service.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use cognicode_core::application::dto::WriteFileRequest;
use cognicode_core::application::services::file_operations::FileOperationsService;
use cognicode_core::domain::findings::sha256_hex as digest;
use cognicode_core::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis;
use cognicode_core::infrastructure::verification::RustVerifier;
use cognicode_core::interface::mcp::security::InputValidator;
use tempfile::TempDir;

fn service(root: &Path) -> FileOperationsService {
    FileOperationsService::new(
        root.to_string_lossy().to_string(),
        Arc::new(InputValidator::new().with_workspace(vec![root.to_path_buf()])),
        Arc::new(RustVerifier::new()),
        Arc::new(TreeSitterSyntaxAnalysis::new()),
    )
}

/// A write over a file that exists, with no declared version, is refused
/// and the file keeps what it had.
#[test]
fn a_write_over_an_existing_file_without_a_version_is_refused() {
    let dir = TempDir::new().expect("a temporary directory");
    let file = dir.path().join("notas.txt");
    fs::write(&file, "primera\n").expect("the file is written");

    let request =
        WriteFileRequest::new(file.to_string_lossy().to_string(), "segunda\n".to_string());

    let outcome = service(dir.path()).write_file(request);

    assert!(
        outcome.is_err(),
        "a write over a file that exists has to declare the version it replaces"
    );
    assert_eq!(
        fs::read_to_string(&file).expect("the file is readable"),
        "primera\n",
        "a refused write must leave the file exactly as it was"
    );
}

/// A write that declares a version the file does not have is refused, and
/// the file keeps what it had.
#[test]
fn a_write_over_an_existing_file_with_a_stale_version_is_refused() {
    let dir = TempDir::new().expect("a temporary directory");
    let file = dir.path().join("notas.txt");
    fs::write(&file, "primera\n").expect("the file is written");

    let mut request =
        WriteFileRequest::new(file.to_string_lossy().to_string(), "segunda\n".to_string());
    request.expected_content_hash = Some(digest(b"otra version"));

    let outcome = service(dir.path()).write_file(request);

    assert!(
        outcome.is_err(),
        "a write that declares a version the file no longer has must be refused"
    );
    assert_eq!(
        fs::read_to_string(&file).expect("the file is readable"),
        "primera\n",
        "the work of another writer must still be there"
    );
}

/// A write that declares the version the file has is applied.
#[test]
fn a_write_over_an_existing_file_with_the_current_version_is_applied() {
    let dir = TempDir::new().expect("a temporary directory");
    let file = dir.path().join("notas.txt");
    fs::write(&file, "primera\n").expect("the file is written");

    let version = digest(&fs::read(&file).expect("the file is readable"));
    let mut request =
        WriteFileRequest::new(file.to_string_lossy().to_string(), "segunda\n".to_string());
    request.expected_content_hash = Some(version);

    service(dir.path())
        .write_file(request)
        .expect("a write that declares the current version is applied");

    assert_eq!(
        fs::read_to_string(&file).expect("the file is readable"),
        "segunda\n",
        "the content written is the one that was asked for"
    );
}

/// A file that does not exist yet is not an overwrite: the write creates
/// it, and there is no version to declare.
#[test]
fn a_write_over_a_file_that_does_not_exist_needs_no_version() {
    let dir = TempDir::new().expect("a temporary directory");
    let file = dir.path().join("nuevo.txt");

    let request =
        WriteFileRequest::new(file.to_string_lossy().to_string(), "primera\n".to_string());

    service(dir.path())
        .write_file(request)
        .expect("a write that creates a file is applied");

    assert_eq!(
        fs::read_to_string(&file).expect("the file is readable"),
        "primera\n",
        "the file holds what was written"
    );
}
