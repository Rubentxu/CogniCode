//! CGH-326 — the published catalogue matches the runtime, profile by profile.
//!
//! What a client sees has to be what the catalogue promises. The checks here
//! close the gaps the published document and the wire had drifted apart on:
//!
//! 1. **Authorization is per profile.** A mutating operation is published only
//!    under a profile whose posture in `product/profiles.json` can write; a
//!    read-only profile never advertises it. The variation between the
//!    read-only and the developer posture is made explicit, not left to a
//!    reader to infer from the metadata.
//! 2. **Pagination is not optional.** `tools/list` serves the catalogue in
//!    pages; comparing the first page alone hides every contract after it. The
//!    wire entries are compared against the catalogue's `input_schema` and
//!    `output_schema` after walking every cursor.
//! 3. **The `find` v1 opt-in still works over the wire.** The default call
//!    answers v2 (declaration search, no graph); `include_graph_coverage: true`
//!    answers the v1 contract with measured graph coverage.

use crate::common::McpSession;
use cognicode_core::interface::catalog::tool_feature_enabled;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn catalog_tools() -> Vec<Value> {
    let path = repo_root().join("crates/cognicode-core/product/tools.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    let document: Value = serde_json::from_str(&text).expect("tools.json is JSON");
    document["tools"]
        .as_array()
        .expect("the catalogue publishes a tools array")
        .clone()
}

fn profile_postures() -> BTreeMap<String, bool> {
    let path = repo_root().join("product/profiles.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    let document: Value = serde_json::from_str(&text).expect("profiles.json is JSON");
    document["profiles"]
        .as_array()
        .expect("profiles.json publishes a profiles array")
        .iter()
        .map(|profile| {
            (
                profile["id"].as_str().expect("profile id").to_string(),
                profile["mutating"].as_bool().expect("mutating flag"),
            )
        })
        .collect()
}

fn feature_of(tool: &Value) -> Option<String> {
    tool.get("feature")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn tool_is_mutating(tool: &Value) -> bool {
    let metadata = tool.get("runtime_metadata");
    let authority = metadata
        .and_then(|metadata| metadata.get("authority"))
        .and_then(Value::as_str)
        .or_else(|| tool.get("authority").and_then(Value::as_str));
    matches!(
        authority,
        Some("mutating") | Some("execute") | Some("network")
    ) || metadata
        .and_then(|metadata| metadata.get("mutates_workspace"))
        .and_then(Value::as_bool)
        == Some(true)
}

#[test]
fn the_catalog_publishes_mutating_operations_only_under_write_profiles() {
    let postures = profile_postures();
    let write_profiles: BTreeSet<&str> = postures
        .iter()
        .filter(|(_, mutating)| **mutating)
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(
        !write_profiles.is_empty(),
        "no profile can write; the authorization invariant would be vacuous"
    );

    let tools = catalog_tools();
    let mut mutating_tools = Vec::new();
    for tool in &tools {
        let name = tool["name"].as_str().expect("tool name");
        let listed: Vec<&str> = tool["public_profiles"]
            .as_array()
            .unwrap_or_else(|| panic!("{name} publishes no public_profiles"))
            .iter()
            .map(|profile| profile.as_str().expect("profile name"))
            .collect();
        assert!(!listed.is_empty(), "{name} is published in no profile");
        for profile in &listed {
            assert!(
                postures.contains_key(*profile),
                "{name} is published in unknown profile {profile}"
            );
        }
        if tool_is_mutating(tool) {
            mutating_tools.push(name.to_string());
            for profile in &listed {
                assert!(
                    write_profiles.contains(*profile),
                    "{name} mutates the workspace and is published in read-only profile {profile}"
                );
            }
        }
    }
    mutating_tools.sort();
    assert_eq!(
        mutating_tools,
        vec!["change", "edit_file", "reparse_on_edit", "write_file"],
        "the catalogue's mutating set changed; the profile invariant was checked against a different list"
    );
    for name in &mutating_tools {
        let tool = tools
            .iter()
            .find(|tool| tool["name"].as_str() == Some(name.as_str()))
            .unwrap_or_else(|| panic!("{name} is missing from the catalogue"));
        assert_eq!(
            tool["public_profiles"],
            json!(["developer"]),
            "{name}: the only profile that can write is `developer`"
        );
    }
}

#[tokio::test]
async fn the_read_only_surface_announces_only_the_tools_the_profiles_authorize() {
    let tools = catalog_tools();
    let active: Vec<&Value> = tools
        .iter()
        .filter(|tool| tool_feature_enabled(&feature_of(tool)))
        .collect();
    let expected: BTreeSet<String> = active
        .iter()
        .filter(|tool| !tool_is_mutating(tool))
        .map(|tool| tool["name"].as_str().expect("tool name").to_string())
        .collect();
    let mutating: BTreeSet<String> = active
        .iter()
        .filter(|tool| tool_is_mutating(tool))
        .map(|tool| tool["name"].as_str().expect("tool name").to_string())
        .collect();
    assert!(
        !mutating.is_empty(),
        "this build advertises no mutating tool; the read-only filter is vacuous"
    );

    let scratch = tempfile::tempdir().expect("scratch");
    let mut session = McpSession::spawn_with_flags(scratch.path(), &["--profile", "full"])
        .await
        .expect("spawn");
    let advertised: BTreeSet<String> = session
        .list_tools()
        .await
        .expect("tools/list")
        .into_iter()
        .collect();
    session.shutdown().await;

    for name in &mutating {
        assert!(
            !advertised.contains(name),
            "{name} mutates the workspace and the read-only surface advertised it"
        );
    }
    assert_eq!(
        advertised, expected,
        "the read-only surface is not the catalogue's non-mutating subset"
    );
}

async fn all_tool_entries(session: &mut McpSession) -> (Vec<Value>, usize) {
    let mut entries = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0usize;
    for _ in 0..64 {
        let params = match &cursor {
            Some(cursor) => json!({ "cursor": cursor }),
            None => json!({}),
        };
        let response = session
            .request("tools/list", params)
            .await
            .expect("tools/list");
        let result = response
            .get("result")
            .unwrap_or_else(|| panic!("tools/list answered without result: {response}"));
        let page = result["tools"].as_array().expect("tools array");
        pages += 1;
        entries.extend(page.iter().cloned());
        match result.get("nextCursor").and_then(Value::as_str) {
            Some(next) if !next.is_empty() => cursor = Some(next.to_string()),
            _ => break,
        }
    }
    (entries, pages)
}

#[tokio::test]
async fn the_paginated_catalog_matches_the_wire_input_and_output_contracts() {
    let active: BTreeMap<String, Value> = catalog_tools()
        .into_iter()
        .filter(|tool| tool_feature_enabled(&feature_of(tool)))
        .map(|tool| (tool["name"].as_str().expect("tool name").to_string(), tool))
        .collect();
    let scratch = tempfile::tempdir().expect("scratch");
    let mut session = McpSession::spawn_with_flags(scratch.path(), &["--profile", "full"])
        .await
        .expect("spawn");
    let (entries, pages) = all_tool_entries(&mut session).await;
    session.shutdown().await;

    assert!(
        pages > 1,
        "tools/list served {pages} page(s); the pagination walk never ran"
    );
    let mut seen = BTreeSet::new();
    for entry in &entries {
        let name = entry["name"].as_str().expect("tool name");
        assert!(
            seen.insert(name.to_string()),
            "{name} was served twice across pages"
        );
        let published = active.get(name).unwrap_or_else(|| {
            panic!("the runtime advertises {name} and the catalogue does not publish it")
        });
        assert_eq!(
            entry["inputSchema"], published["input_schema"],
            "{name}: the wire inputSchema differs from the catalogue's input_schema"
        );
        let wire_output = entry.get("outputSchema").filter(|schema| !schema.is_null());
        let catalogue_output = published
            .get("output_schema")
            .filter(|schema| !schema.is_null());
        match (wire_output, catalogue_output) {
            (Some(wire), Some(catalogue)) => assert_eq!(
                wire, catalogue,
                "{name}: the wire outputSchema differs from the catalogue's output_schema"
            ),
            (None, None) => {}
            (wire, catalogue) => panic!(
                "{name}: the wire publishes {} output contract(s) and the catalogue {}",
                wire.is_some(),
                catalogue.is_some()
            ),
        }
    }
    let expected: BTreeSet<String> = active
        .iter()
        .filter(|(_, tool)| !tool_is_mutating(tool))
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(
        seen, expected,
        "the paginated read-only surface is not the authorized subset"
    );
}

#[tokio::test]
async fn find_v1_opt_in_answers_the_previous_contract_over_the_wire() {
    let workspace = tempfile::tempdir().expect("workspace");
    std::fs::write(
        workspace.path().join("main.rs"),
        "fn helper() {}\nfn main() { helper(); }\n",
    )
    .expect("write fixture");
    let cache = tempfile::tempdir().expect("cache");
    let mut session = McpSession::spawn_with_env_and_flags(
        workspace.path(),
        &[("XDG_CACHE_HOME", cache.path())],
        &["--profile", "full"],
    )
    .await
    .expect("spawn");

    let default_answer = session
        .call_tool("find", json!({ "symbol": "helper" }))
        .await
        .expect("find answers by default");
    assert_eq!(
        default_answer["schema_version"], "cognicode.goal.find/v2",
        "default find is the declaration search: {default_answer}"
    );
    assert_eq!(default_answer["graph_coverage_evaluated"], false);
    assert_eq!(
        default_answer["locations"].as_array().map(Vec::len),
        Some(1)
    );

    let opt_in = session
        .call_tool(
            "find",
            json!({ "symbol": "helper", "include_graph_coverage": true }),
        )
        .await
        .expect("find answers the opt-in");
    assert_eq!(
        opt_in["schema_version"], "cognicode.goal.find/v1",
        "the opt-in asks for the previous contract: {opt_in}"
    );
    assert_eq!(opt_in["graph_coverage_evaluated"], true);
    assert_eq!(opt_in["locations"].as_array().map(Vec::len), Some(1));
    assert!(
        matches!(
            opt_in["basis"]["graph_source"].as_str(),
            Some("built" | "cache" | "daemon")
        ),
        "the v1 answer names where its graph came from: {opt_in}"
    );
    session.shutdown().await;
}
