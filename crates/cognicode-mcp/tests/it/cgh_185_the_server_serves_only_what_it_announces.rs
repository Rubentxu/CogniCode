//! The authority of the MCP server is what it announces and what it
//! permits.
//!
//! Two facts are measured here, against the real binary:
//!
//! - **the default posture is read-only** (AC1): a server started without
//!   flags refuses the four tools that mutate the workspace with the typed
//!   `ReadOnly` error, and `--allow-write` lifts that refusal;
//! - **a tool the active surface does not publish is refused** (AC2): the
//!   refusal is typed and it names the surface that decided, and it is
//!   checked for each of the three surfaces the server knows
//!   (`default`, `full`, `legacy`).
//!
//! The refusals are read from the raw JSON-RPC answer, not from
//! `McpSession::call_tool`: the refusal text is a plain string, and
//! `call_tool` expects the content to be JSON.

use serde_json::{Value, json};

use crate::common::McpSession;

/// The four tools that mutate the workspace, as the catalogue declares
/// them. The list is read from the catalogue at run time, so a new
/// mutating tool cannot slip past this suite.
fn mutating_tools() -> Vec<String> {
    let mut names = cognicode_mcp::rmcp_adapter::mutating_tool_names();
    names.sort();
    names
}

/// The refusal of a `tools/call`, as the client reads it: the flag that
/// says it failed and the sentence that says why.
fn refusal(response: &Value) -> (bool, String) {
    let is_error = response["result"]["isError"].as_bool().unwrap_or(false);
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (is_error, text)
}

/// The four mutating tools are the ones the catalogue declares, and the
/// server refuses all of them when it starts without flags.
#[tokio::test]
async fn without_flags_the_four_mutating_tools_are_refused() {
    let mut names = mutating_tools();
    names.sort();
    assert_eq!(
        names,
        vec![
            "change".to_string(),
            "edit_file".to_string(),
            "reparse_on_edit".to_string(),
            "write_file".to_string(),
        ],
        "the mutating set is read from the catalogue"
    );

    let ws = tempfile::tempdir().expect("workspace");
    let mut session = McpSession::spawn_with_flags(ws.path(), &[])
        .await
        .expect("spawn cognicode-mcp without flags");

    for tool in &names {
        let response = session
            .request("tools/call", json!({ "name": tool, "arguments": {} }))
            .await
            .expect("tools/call");
        let (is_error, text) = refusal(&response);
        assert!(
            is_error,
            "`{tool}` must be refused by a server that starts without flags; got: {response}"
        );
        assert!(
            text.contains("read_only_mode"),
            "the refusal of `{tool}` must be the typed read-only one; got text: {text}"
        );
    }

    session.shutdown().await;
}

/// With `--allow-write` the mutating tools are published and one of them
/// really writes.
#[tokio::test]
async fn allow_write_publishes_the_mutating_tools_and_one_of_them_writes() {
    let ws = tempfile::tempdir().expect("workspace");
    let target = ws.path().join("cgh-185-allow-write.txt");

    let mut session =
        McpSession::spawn_with_flags(ws.path(), &["--allow-write", "--profile", "full"])
            .await
            .expect("spawn cognicode-mcp --allow-write");

    let tools = session.list_tools().await.expect("tools/list");
    for tool in mutating_tools() {
        assert!(
            tools.contains(&tool),
            "`{tool}` must be published when the posture allows the writes; got {tools:?}"
        );
    }

    let response = session
        .request(
            "tools/call",
            json!({
                "name": "write_file",
                "arguments": {
                    "path": target.to_string_lossy(),
                    "content": "escrito con la escritura permitida\n",
                }
            }),
        )
        .await
        .expect("tools/call");
    let (is_error, text) = refusal(&response);
    assert!(
        !is_error,
        "`write_file` must be served when the posture allows the writes; got: {response}"
    );
    // The answer of a write is its receipt: the bytes it wrote and where.
    let receipt: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("the answer of a write must be its receipt: {e}; got: {text}"));
    assert!(
        receipt["bytes_written"].as_u64().unwrap_or_default() > 0,
        "the receipt must report the bytes written; got: {text}"
    );
    assert_eq!(
        std::fs::read_to_string(&target).expect("the file is on disk"),
        "escrito con la escritura permitida\n",
        "the file must hold what was written: the write was answered and nothing was written"
    );

    session.shutdown().await;
}

/// The `default` surface publishes the goals that answer before the
/// analysis. `write_file` is not one of them, so the call is refused by
/// the surface — even with the posture that would allow it.
#[tokio::test]
async fn the_default_surface_refuses_a_tool_it_does_not_publish() {
    let ws = tempfile::tempdir().expect("workspace");
    let mut session = McpSession::spawn_with_flags(ws.path(), &["--allow-write"])
        .await
        .expect("spawn cognicode-mcp --allow-write");

    let tools = session.list_tools().await.expect("tools/list");
    assert!(
        !tools.iter().any(|t| t == "write_file"),
        "the default surface does not publish write_file; got {tools:?}"
    );

    let response = session
        .request(
            "tools/call",
            json!({
                "name": "write_file",
                "arguments": { "path": "cgh-185-not-published.txt", "content": "x" },
            }),
        )
        .await
        .expect("tools/call");
    let (is_error, text) = refusal(&response);
    assert!(
        is_error,
        "a tool the surface does not publish must be refused; got: {response}"
    );
    assert!(
        text.contains("not_announced"),
        "the refusal must be the typed not-announced one; got text: {text}"
    );
    assert!(
        text.contains("default"),
        "the refusal must name the surface that decided; got text: {text}"
    );

    session.shutdown().await;
}

/// The `full` surface publishes every tool the catalogue holds. A name
/// the catalogue does not hold is not published by it either, and calling
/// it is refused instead of executed.
#[tokio::test]
async fn the_full_surface_refuses_a_tool_it_does_not_publish() {
    let ws = tempfile::tempdir().expect("workspace");
    let mut session =
        McpSession::spawn_with_flags(ws.path(), &["--allow-write", "--profile", "full"])
            .await
            .expect("spawn cognicode-mcp --profile full");

    let tools = session.list_tools().await.expect("tools/list");
    assert!(
        !tools.iter().any(|t| t == "find_dead_code"),
        "the full surface publishes the catalogue, and the catalogue does not \
         hold this name; got {tools:?}"
    );

    let response = session
        .request(
            "tools/call",
            json!({ "name": "find_dead_code", "arguments": {} }),
        )
        .await
        .expect("tools/call");
    let (is_error, text) = refusal(&response);
    assert!(
        is_error,
        "a tool the surface does not publish must be refused; got: {response}"
    );
    assert!(
        text.contains("not_announced"),
        "the refusal must be the typed not-announced one; got text: {text}"
    );
    assert!(
        text.contains("full"),
        "the refusal must name the surface that decided; got text: {text}"
    );

    session.shutdown().await;
}

/// The `legacy` surface publishes the tools with the notice that names
/// the goal that replaces them. `change` is a goal, so the legacy surface
/// does not publish it, and calling it is refused.
#[tokio::test]
async fn the_legacy_surface_refuses_a_tool_it_does_not_publish() {
    let ws = tempfile::tempdir().expect("workspace");
    let mut session =
        McpSession::spawn_with_flags(ws.path(), &["--allow-write", "--profile", "legacy"])
            .await
            .expect("spawn cognicode-mcp --profile legacy");

    let tools = session.list_tools().await.expect("tools/list");
    assert!(
        !tools.iter().any(|t| t == "change"),
        "the legacy surface publishes the tools, and `change` is a goal; got {tools:?}"
    );

    let response = session
        .request("tools/call", json!({ "name": "change", "arguments": {} }))
        .await
        .expect("tools/call");
    let (is_error, text) = refusal(&response);
    assert!(
        is_error,
        "a tool the surface does not publish must be refused; got: {response}"
    );
    assert!(
        text.contains("not_announced"),
        "the refusal must be the typed not-announced one; got text: {text}"
    );
    assert!(
        text.contains("legacy"),
        "the refusal must name the surface that decided; got text: {text}"
    );

    session.shutdown().await;
}
