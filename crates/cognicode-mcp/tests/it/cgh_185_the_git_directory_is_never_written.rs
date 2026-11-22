//! The repository's own directory is not a file this product writes.
//!
//! A hook runs on the next commit, and a file under `.git/` decides what
//! that hook does. The veto is measured here against the real binary with
//! the writes **enabled** (`--allow-write`): the posture is not what keeps
//! the repository safe, and a test that only proved the read-only refusal
//! would prove nothing about this one.
//!
//! Three shapes of path are measured, because they are three different
//! paths to the same directory:
//!
//! - `.git/config` — the file inside the directory;
//! - `sub/.git/HEAD` — a nested repository, whose `.git` is not the first
//!   component of the path;
//! - `.git` — the file a worktree keeps instead of a directory.
//!
//! Both writing tools are measured: `write_file` and `edit_file`.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::common::McpSession;

/// The refusal of a `tools/call`, as the client reads it.
fn refusal(response: &Value) -> (bool, String) {
    let is_error = response["result"]["isError"].as_bool().unwrap_or(false);
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (is_error, text)
}

/// One workspace with one path under the repository's own directory.
///
/// Each shape needs its own workspace: `.git` cannot be a directory and a
/// file at the same time.
fn workspace_with(path: impl Fn(&std::path::Path) -> PathBuf) -> (tempfile::TempDir, PathBuf) {
    let workspace = tempfile::tempdir().expect("workspace");
    let target = path(workspace.path());
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).expect("the parent directories");
    }
    std::fs::write(&target, "original\n").expect("the file under .git");
    (workspace, target)
}

/// The three paths that reach the repository's own directory.
fn workspaces() -> Vec<(tempfile::TempDir, PathBuf)> {
    vec![
        workspace_with(|ws| ws.join(".git").join("config")),
        workspace_with(|ws| ws.join("sub").join(".git").join("HEAD")),
        workspace_with(|ws| ws.join(".git")),
    ]
}

/// Every path under `.git/` is refused by `write_file`, and nothing is
/// written.
#[tokio::test]
async fn write_file_refuses_every_path_under_the_git_directory() {
    for (workspace, target) in workspaces() {
        let mut session =
            McpSession::spawn_with_flags(workspace.path(), &["--allow-write", "--profile", "full"])
                .await
                .expect("spawn cognicode-mcp --allow-write");

        let response = session
            .request(
                "tools/call",
                json!({
                    "name": "write_file",
                    "arguments": {
                        "path": target.to_string_lossy(),
                        "content": "must not be written\n",
                    }
                }),
            )
            .await
            .expect("tools/call");
        let (is_error, text) = refusal(&response);
        assert!(
            is_error,
            "a write under .git/ must be refused; `{}` got: {response}",
            target.display()
        );
        assert!(
            text.contains(".git"),
            "the refusal must say which path is refused; `{}` got text: {text}",
            target.display()
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("the file"),
            "original\n",
            "a refused write must leave the file exactly as it was: {}",
            target.display()
        );

        session.shutdown().await;
    }
}

/// The same paths are refused by `edit_file`: an edit is a write.
#[tokio::test]
async fn edit_file_refuses_every_path_under_the_git_directory() {
    for (workspace, target) in workspaces() {
        let mut session =
            McpSession::spawn_with_flags(workspace.path(), &["--allow-write", "--profile", "full"])
                .await
                .expect("spawn cognicode-mcp --allow-write");

        let response = session
            .request(
                "tools/call",
                json!({
                    "name": "edit_file",
                    "arguments": {
                        "path": target.to_string_lossy(),
                        "edits": [{ "oldString": "original", "newString": "changed" }],
                    }
                }),
            )
            .await
            .expect("tools/call");
        let (is_error, text) = refusal(&response);
        assert!(
            is_error,
            "an edit under .git/ must be refused; `{}` got: {response}",
            target.display()
        );
        assert!(
            text.contains(".git"),
            "the refusal must say which path is refused; `{}` got text: {text}",
            target.display()
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("the file"),
            "original\n",
            "a refused edit must leave the file exactly as it was: {}",
            target.display()
        );

        session.shutdown().await;
    }
}
