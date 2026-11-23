//! A language server only starts in a workspace that was confirmed.
//!
//! A language server is not a reader: `rust-analyzer` runs the workspace's
//! `build.rs` and its proc-macros, and the Java and Kotlin servers import
//! the Gradle build. A read-only query would therefore run the code of the
//! repository it points at, so an unconfirmed workspace gets no server at
//! all and the answer comes from the tree-sitter fallback, saying so.

use cognicode_core::domain::traits::code_intelligence::PrecisionTier;
use cognicode_core::domain::value_objects::{Location, WorkspaceTrust};
use cognicode_core::infrastructure::lsp::providers::composite::CompositeProvider;
use cognicode_core::infrastructure::parser::Language;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A language server that leaves a witness when it starts.
///
/// The witness is what makes the test falsifiable: a test whose verdict is
/// the same with and without the server it says it exercises measures
/// nothing, so the sibling test asserts that the trusted workspace does
/// leave the witness behind.
fn fake_server_that_witnesses(directory: &Path, witness: &Path) -> PathBuf {
    let binary = directory.join("rust-analyzer");
    std::fs::write(
        &binary,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", witness.display()),
    )
    .expect("the fake server is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))
            .expect("the fake server is executable");
    }
    binary
}

/// Whether the witness appeared, waiting at most `deadline` for it.
async fn witness_appeared(witness: &Path, deadline: Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < deadline {
        if witness.exists() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    witness.exists()
}

/// A workspace with one Rust file and a symbol in it.
fn workspace_with_a_symbol() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("a workspace");
    let file = directory.path().join("main.rs");
    std::fs::write(&file, "fn main() { helper(); }\nfn helper() {}\n")
        .expect("the file is written");
    (directory, file)
}

/// The position of `helper` in the file the workspace writes.
fn position_of_the_symbol(file: &Path) -> Location {
    Location::new(file.to_string_lossy().to_string(), 1, 13)
}

#[tokio::test]
async fn an_untrusted_workspace_starts_no_language_server() {
    let (workspace, file) = workspace_with_a_symbol();
    let witness = workspace.path().join("server-started");
    let binary = fake_server_that_witnesses(workspace.path(), &witness);

    let provider = CompositeProvider::new(workspace.path())
        .with_trust(WorkspaceTrust::Untrusted)
        .with_server_binary(Language::Rust, binary);

    let answer = provider
        .hover_with_note(&position_of_the_symbol(&file))
        .await
        .expect("the tree-sitter fallback answers");

    assert!(
        !witness.exists(),
        "the language server was started in an untrusted workspace: {witness:?}"
    );
    assert_eq!(
        answer.tier,
        Some(PrecisionTier::S0),
        "the answer comes from the tree-sitter fallback"
    );
    let hover = answer.value.expect("the fallback found the symbol");
    assert!(
        hover.content.contains("tree-sitter"),
        "the answer is the fallback's: {}",
        hover.content
    );
    let note = answer
        .note
        .expect("the answer says that the language server was not used");
    assert!(
        note.contains("the language server was not used"),
        "the note names what did not happen: {note}"
    );
    assert!(note.contains("not trusted"), "the note says why: {note}");
}

/// The counterpart of the test above: with a confirmed workspace the
/// server does start, so the witness of the untrusted test is a witness
/// of something that can happen.
#[tokio::test]
async fn a_trusted_workspace_starts_the_language_server() {
    let (workspace, file) = workspace_with_a_symbol();
    let witness = workspace.path().join("server-started");
    let binary = fake_server_that_witnesses(workspace.path(), &witness);

    let provider = CompositeProvider::new(workspace.path())
        .with_trust(WorkspaceTrust::Trusted)
        .with_server_binary(Language::Rust, binary);

    let _ = provider
        .hover_with_note(&position_of_the_symbol(&file))
        .await;

    assert!(
        witness_appeared(&witness, Duration::from_secs(20)).await,
        "the confirmed workspace started the language server: {witness:?}"
    );
}

/// The tool answer says it: a consumer of `hover` has to be able to tell
/// "there was no language server" from "the language server said nothing".
#[tokio::test]
async fn the_hover_tool_says_the_language_server_was_not_used() {
    use cognicode_core::interface::mcp::handlers::HandlerContext;
    use cognicode_core::interface::mcp::handlers::lsp_handlers::handle_hover;
    use cognicode_core::interface::mcp::schemas::HoverInput;

    let (workspace, file) = workspace_with_a_symbol();
    let context = HandlerContext::builder()
        .with_working_dir(workspace.path().to_path_buf())
        .build();

    let output = handle_hover(
        &context,
        HoverInput {
            file_path: file.to_string_lossy().to_string(),
            line: 1,
            column: 13,
        },
    )
    .await
    .expect("the tool answers");

    assert!(output.found, "the fallback answers with the symbol");
    let message = output
        .message
        .expect("the answer says that the language server was not used");
    assert!(
        message.contains("the language server was not used"),
        "the message names what did not happen: {message}"
    );
    assert!(
        message.contains("not trusted"),
        "the message says why: {message}"
    );
}
