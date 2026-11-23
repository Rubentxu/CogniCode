/// The one test of AC3: a symbol the change deletes selects the consumers
/// it had in the snapshot the change starts at, that snapshot is named, and
/// the head never presents them as its own.
#[test]
fn a_deleted_symbol_selects_its_consumers_from_the_named_base_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    write(repo, "src/lib.rs", WITH_PARSE);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "base"]);
    let base = git_out(repo, &["rev-parse", "HEAD"]);

    // The change deletes `parse` and the call that consumed it.
    write(repo, "src/lib.rs", WITHOUT_PARSE);
    git(repo, &["commit", "-q", "-am", "delete parse"]);

    let answer = run_pack(repo, json!({"change_scope": "commit", "head": "HEAD"})).unwrap();

    // The base snapshot is named: the revision the change starts at.
    let snapshot = &answer["change"]["base_snapshot"];
    assert_eq!(snapshot["revision"], base.as_str(), "{answer}");
    assert_eq!(snapshot["status"], "read", "{answer}");
    assert_eq!(snapshot["files"], 1, "{answer}");

    // The symbol the change deleted is named, with the base it is read
    // from.
    let deleted = &answer["change"]["deleted_symbols"][0];
    assert_eq!(deleted["name"], "parse", "{answer}");
    assert_eq!(deleted["file"], "src/lib.rs", "{answer}");
    assert_eq!(deleted["snapshot"], format!("base:{base}"), "{answer}");
    assert_eq!(deleted["consumers"], 1, "{answer}");

    // Its consumer is the consumer of the BASE, and it says which
    // snapshot it was read from.
    let consumer = &answer["change"]["base_items"][0];
    assert_eq!(consumer["name"], "run", "{answer}");
    assert_eq!(consumer["reason"], "consumer_of_deleted_symbol", "{answer}");
    assert_eq!(consumer["snapshot"], format!("base:{base}"), "{answer}");
    assert!(
        consumer["reason_detail"].as_str().unwrap().contains(&base),
        "the edge names the revision it comes from: {answer}"
    );

    // The head never presents a consumer of the base as one of its own.
    for item in answer["items"].as_array().unwrap() {
        assert_eq!(item["snapshot"], "head", "{answer}");
        assert_ne!(item["reason"], "consumer_of_deleted_symbol", "{answer}");
    }
    assert!(!names(&answer).contains(&"parse".to_string()), "{answer}");
    let head_item = answer["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "run")
        .unwrap();
    assert_ne!(
        head_item["source_digest"], consumer["source_digest"],
        "the item of the base was read from the bytes of the base: {answer}"
    );
}

/// The same question asked from a workspace that is a directory inside a
/// repository: the base snapshot is the one of the repository, and its
/// paths are the ones of the workspace.
#[test]
fn a_workspace_inside_a_repository_reads_the_base_snapshot_of_its_own_files() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    write(repo, "sub/src/lib.rs", WITH_PARSE);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "base"]);
    let base = git_out(repo, &["rev-parse", "HEAD"]);

    write(repo, "sub/src/lib.rs", WITHOUT_PARSE);
    git(repo, &["commit", "-q", "-am", "delete parse"]);

    let workspace = repo.join("sub");
    let answer = run_pack(
        &workspace,
        json!({"change_scope": "commit", "head": "HEAD"}),
    )
    .unwrap();

    assert_eq!(
        answer["change"]["base_snapshot"]["revision"],
        base.as_str(),
        "{answer}"
    );
    let deleted = &answer["change"]["deleted_symbols"][0];
    assert_eq!(deleted["name"], "parse", "{answer}");
    assert_eq!(deleted["file"], "src/lib.rs", "{answer}");
    let consumer = &answer["change"]["base_items"][0];
    assert_eq!(consumer["name"], "run", "{answer}");
    assert_eq!(consumer["file"], "src/lib.rs", "{answer}");
    assert_eq!(consumer["snapshot"], format!("base:{base}"), "{answer}");
}

#[test]
fn a_budget_that_cuts_the_tests_names_them_and_carries_a_gap_kind() {
    let dir = project();
    let repo = dir.path();
    let mut lib = LIB.to_string();
    for n in 0..6 {
        lib.push_str(&format!(
            "\n#[test]\nfn parse_case_{n}() {{\n    let n = parse(\"ab\");\n    assert_eq!(n, 2);\n}}\n"
        ));
    }
    write(repo, "src/lib.rs", &lib);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "tests"]);
    write(
        repo,
        "src/lib.rs",
        &lib.replace(
            "fn parse(input: &str) -> u32",
            "fn parse(input: &str) -> u64",
        ),
    );
    let full = run_pack(
        repo,
        json!({"change_scope": "working_tree", "max_tokens": 20000}),
    )
    .unwrap();
    assert_eq!(full["change"]["tests_not_delivered"], 0, "{full}");
    assert!(!gap_kinds(&full).contains(&"tests_not_delivered".to_string()));

    let cut = (60..1500)
        .step_by(20)
        .filter_map(|limit| {
            run_pack(
                repo,
                json!({"change_scope": "working_tree", "max_tokens": limit}),
            )
            .ok()
        })
        .find(|page| page["change"]["tests_not_delivered"].as_u64().unwrap_or(0) > 0)
        .expect("some budget cuts the tests");
    assert_eq!(cut["status"], "partial");
    assert!(
        gap_kinds(&cut).contains(&"tests_not_delivered".to_string()),
        "{cut}"
    );
    let listed = cut["change"]["tests_not_delivered_names"]
        .as_array()
        .unwrap();
    assert_eq!(
        listed.len() as u64,
        cut["change"]["tests_not_delivered"].as_u64().unwrap()
    );
    let delivered = ids(&cut);
    for id in listed {
        assert!(id.as_str().unwrap().contains("parse_"), "{id}");
        assert!(!delivered.contains(&id.as_str().unwrap().to_string()));
    }
}
}
