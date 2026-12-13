//! The behaviour of the context delta over a change.
//!
//! Every test here is discriminating: it fails when the delta keeps an item
//! it should not keep, drops one it should not drop, mixes two sessions or
//! sends the content of another snapshot.

use std::collections::BTreeMap;

use super::delta::*;
use super::detail::{Representation, Segment};
use super::policy::Detail;
use super::service::{ItemRange, PackItem};
use crate::application::change_tracking::read_scope::{ChangedFacts, ScopedRead};
use crate::domain::evidence_kernel::SymbolFqn;

/// The digest of a file, as the snapshot records it.
fn digest(text: &str) -> String {
    format!(
        "sha256:{}",
        crate::domain::findings::digest::sha256_hex(text.as_bytes())
    )
}

/// One item of a pack, with a body of its own.
fn item(id: &str, name: &str, file: &str, body: &str, source: &str) -> PackItem {
    PackItem {
        id: id.to_string(),
        name: name.to_string(),
        kind: "function".to_string(),
        file: file.to_string(),
        range: ItemRange {
            start_line: 1,
            end_line: 3,
        },
        range_basis: "declaration".to_string(),
        signature: format!("fn {name}()"),
        source_digest: digest(source),
        reason: "anchor".to_string(),
        reason_detail: None,
        score: 1.0,
        representation: Some(Representation {
            level: Detail::Full,
            degraded_from: None,
            selected_by: None,
            segments: vec![Segment {
                start_line: 1,
                end_line: 3,
                text: body.to_string(),
            }],
            elided: Vec::new(),
        }),
        selection: None,
        snapshot: "head".to_string(),
    }
}

/// The same item without a body: a pack that delivered a signature.
fn signature_item(id: &str, name: &str, file: &str, source: &str) -> PackItem {
    let mut item = item(id, name, file, "", source);
    item.representation = None;
    item
}

/// The head of a workspace: the files it holds and what they declare.
#[derive(Default)]
struct Head {
    files: BTreeMap<String, String>,
    declarations: BTreeMap<String, Vec<HeadDeclaration>>,
    /// Files whose bytes the evidence cannot deliver: an omission, not
    /// a known absence.
    unreadable_files: std::collections::BTreeSet<String>,
    /// Files whose declarations the evidence cannot deliver, though it
    /// knows the digest of their bytes.
    unreadable_declarations: std::collections::BTreeSet<String>,
}

impl Head {
    fn with(mut self, path: &str, source: &str, declarations: Vec<HeadDeclaration>) -> Self {
        self.files.insert(path.to_string(), digest(source));
        self.declarations.insert(path.to_string(), declarations);
        self
    }

    /// The evidence cannot read or deliver the bytes of `path`.
    fn unreadable_file(mut self, path: &str) -> Self {
        self.unreadable_files.insert(path.to_string());
        self
    }

    /// The evidence knows the bytes of `path` but cannot deliver its
    /// declarations.
    fn unreadable_declarations(mut self, path: &str) -> Self {
        self.unreadable_declarations.insert(path.to_string());
        self
    }

    fn declaration(item: PackItem) -> HeadDeclaration {
        HeadDeclaration {
            name: item.name.clone(),
            item,
        }
    }
}

impl HeadEvidence for Head {
    fn file_digest(&self, path: &str) -> FileDigestEvidence {
        if self.unreadable_files.contains(path) {
            return FileDigestEvidence::Unavailable;
        }
        match self.files.get(path) {
            Some(digest) => FileDigestEvidence::Present(digest.clone()),
            None => FileDigestEvidence::Absent,
        }
    }

    fn declarations(&self, path: &str, detail: Detail) -> DeclarationsEvidence {
        if self.unreadable_files.contains(path) || self.unreadable_declarations.contains(path) {
            return DeclarationsEvidence::Unavailable;
        }
        DeclarationsEvidence::Known(
            self.declarations
                .get(path)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|mut declaration| {
                    declaration.item.representation =
                        declaration
                            .item
                            .representation
                            .as_ref()
                            .map(|shown| Representation {
                                level: detail,
                                degraded_from: None,
                                selected_by: shown.selected_by.clone(),
                                segments: shown.segments.clone(),
                                elided: shown.elided.clone(),
                            });
                    declaration
                })
                .collect(),
        )
    }
}

/// The inputs of a turn.
fn inputs(session: &str, anchors: &[&str]) -> DeltaInputs {
    DeltaInputs {
        session: session.to_string(),
        anchors: anchors.iter().map(|anchor| anchor.to_string()).collect(),
        snapshot: digest("snapshot-1"),
        analyzer: digest("parser-1"),
        measure: "exact:lexical-v1".to_string(),
        policy: "selection-policy/v1".to_string(),
        focus: digest("focus-1"),
        detail: Detail::Full,
    }
}

/// The change that touched `name` in `path`.
fn changed(path: &str, name: &str) -> ChangedFacts {
    ChangedFacts::from_changed_scopes([ScopedRead {
        path: path.to_string(),
        symbol: Some(name.to_string()),
    }])
}

/// The decision of the item named `name` in `file`.
fn decision_of<'a>(plan: &'a DeltaPlan, file: &str, name: &str) -> &'a DeltaOutcome {
    plan.outcomes
        .iter()
        .find(|outcome| outcome.file == file && outcome.name == name)
        .expect("the plan decides every item the session held")
}

#[test]
fn delta_sends_only_the_items_the_change_touched() {
    let base_items = vec![
        item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1"),
        item("a:run:4", "run", "src/a.rs", "run body", "a-1"),
        item("b:parse:1", "parse", "src/b.rs", "parse body", "b-1"),
    ];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default()
        .with(
            "src/a.rs",
            "a-2",
            vec![
                Head::declaration(item(
                    "a:parse:1",
                    "parse",
                    "src/a.rs",
                    "parse body changed",
                    "a-2",
                )),
                Head::declaration(item("a:run:4", "run", "src/a.rs", "run body", "a-2")),
            ],
        )
        .with(
            "src/b.rs",
            "b-1",
            vec![Head::declaration(item(
                "b:parse:1",
                "parse",
                "src/b.rs",
                "parse body",
                "b-1",
            ))],
        );
    let head_inputs = DeltaInputs {
        snapshot: digest("snapshot-2"),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &changed("src/a.rs", "parse"), &head)
        .expect("the delta of a session over its own change");

    let sent = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(sent.decision, DeltaDecision::Recompute);
    assert_eq!(
        sent.reason,
        DeltaReason::SymbolChanged {
            read: ScopedRead {
                path: "src/a.rs".to_string(),
                symbol: Some("parse".to_string()),
            }
        }
    );
    // The item that did not change keeps its identity and its digest: it is
    // not sent again, and no content of another snapshot replaces it.
    let kept = decision_of(&plan, "src/a.rs", "run");
    assert_eq!(kept.decision, DeltaDecision::Reuse);
    assert_eq!(kept.id, "a:run:4");
    assert!(kept.item.is_none());
    let base_run = base
        .items
        .iter()
        .find(|held| held.name == "run" && held.file == "src/a.rs")
        .unwrap();
    assert_eq!(base_run.body_digest, body_digest(&base_items[1]));
    // The body that is sent is the body of the head, not the one of the base.
    let body = sent.item.as_ref().unwrap();
    let base_parse = base
        .items
        .iter()
        .find(|held| held.name == "parse" && held.file == "src/a.rs")
        .unwrap();
    assert_ne!(body_digest(body), base_parse.body_digest);
    assert_eq!(body.signature, "fn parse()");
    // The file the change did not touch is kept whole.
    assert_eq!(
        decision_of(&plan, "src/b.rs", "parse").decision,
        DeltaDecision::Reuse
    );
}

#[test]
fn delta_never_reuses_an_item_it_cannot_prove() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-1",
        vec![Head::declaration(item(
            "a:parse:1",
            "parse",
            "src/a.rs",
            "parse body",
            "a-1",
        ))],
    );
    // The change could not be attributed to a path: no scope can be proven.
    let mut facts = ChangedFacts::default();
    facts.mark_unattributed(1);

    let plan = plan_delta(&base, &inputs("s1", &["parse"]), &facts, &head)
        .expect("the delta is planned over uncertain evidence");

    let outcome = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert!(matches!(
        outcome.reason,
        DeltaReason::UnknownEvidence { .. }
    ));
}

#[test]
fn delta_recomputes_every_item_when_the_facts_are_incomplete() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-1",
        vec![Head::declaration(item(
            "a:parse:1",
            "parse",
            "src/a.rs",
            "parse body",
            "a-1",
        ))],
    );
    let mut facts = ChangedFacts::default();
    facts.mark_incomplete();

    let plan = plan_delta(&base, &inputs("s1", &["parse"]), &facts, &head)
        .expect("the delta is planned over incomplete facts");

    assert_eq!(
        decision_of(&plan, "src/a.rs", "parse").decision,
        DeltaDecision::Recompute
    );
}

#[test]
fn delta_drops_a_renamed_symbol_and_sends_the_new_one() {
    let base_items = vec![item("a:old:1", "old", "src/a.rs", "old body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["old"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![Head::declaration(item(
            "a:new:1", "new", "src/a.rs", "new body", "a-2",
        ))],
    );

    let plan = plan_delta(
        &base,
        &inputs("s1", &["old"]),
        &changed("src/a.rs", "new"),
        &head,
    )
    .expect("the delta of a renamed declaration");

    // The name the session held is gone: it is not reported as unchanged.
    let gone = decision_of(&plan, "src/a.rs", "old");
    assert_eq!(gone.decision, DeltaDecision::Drop);
    assert_eq!(gone.reason, DeltaReason::Removed);
    // And the name the change declares is sent: nothing is filtered away.
    let added = plan
        .outcomes
        .iter()
        .find(|outcome| outcome.name == "new")
        .expect("the new declaration is sent");
    assert_eq!(added.decision, DeltaDecision::Add);
    assert_eq!(added.reason, DeltaReason::NewDeclaration);
    assert_eq!(added.item.as_ref().unwrap().signature, "fn new()");
}

#[test]
fn delta_drops_the_items_of_a_deleted_file() {
    let base_items = vec![item("b:parse:1", "parse", "src/b.rs", "parse body", "b-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    // The head holds no such file: it was deleted.
    let head = Head::default();

    let plan = plan_delta(
        &base,
        &inputs("s1", &["parse"]),
        &ChangedFacts::default(),
        &head,
    )
    .expect("the delta of a deleted file");

    let outcome = decision_of(&plan, "src/b.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Drop);
    assert_eq!(outcome.reason, DeltaReason::FileRemoved);
}

#[test]
fn delta_recomputes_every_item_when_the_parser_changed() {
    let base_items = vec![
        item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1"),
        item("b:parse:1", "parse", "src/b.rs", "parse body", "b-1"),
    ];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default()
        .with(
            "src/a.rs",
            "a-1",
            vec![Head::declaration(item(
                "a:parse:1",
                "parse",
                "src/a.rs",
                "parse body",
                "a-1",
            ))],
        )
        .with(
            "src/b.rs",
            "b-1",
            vec![Head::declaration(item(
                "b:parse:1",
                "parse",
                "src/b.rs",
                "parse body",
                "b-1",
            ))],
        );
    let head_inputs = DeltaInputs {
        analyzer: digest("parser-2"),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new parser");

    for outcome in &plan.outcomes {
        assert_eq!(outcome.decision, DeltaDecision::Recompute);
        assert_eq!(outcome.reason, DeltaReason::AnalyzerChanged);
    }
}

#[test]
fn delta_recomputes_the_items_the_expansion_policy_shaped() {
    let shaped = item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1");
    let plain = signature_item("a:run:4", "run", "src/a.rs", "a-1");
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &[shaped, plain]);
    let head = Head::default().with(
        "src/a.rs",
        "a-1",
        vec![
            Head::declaration(item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")),
            Head::declaration(signature_item("a:run:4", "run", "src/a.rs", "a-1")),
        ],
    );
    let head_inputs = DeltaInputs {
        policy: "selection-policy/v2".to_string(),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new policy");

    assert_eq!(
        decision_of(&plan, "src/a.rs", "parse").decision,
        DeltaDecision::Recompute
    );
    assert_eq!(
        decision_of(&plan, "src/a.rs", "parse").reason,
        DeltaReason::PolicyChanged
    );
    // A signature is not shaped by the expansion policy: it is kept.
    assert_eq!(
        decision_of(&plan, "src/a.rs", "run").decision,
        DeltaDecision::Reuse
    );
}

#[test]
fn delta_recomputes_every_item_when_the_tokenizer_changed() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-1",
        vec![Head::declaration(item(
            "a:parse:1",
            "parse",
            "src/a.rs",
            "parse body",
            "a-1",
        ))],
    );
    let head_inputs = DeltaInputs {
        measure: "upper_bound:utf8".to_string(),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new tokenizer");

    assert_eq!(
        decision_of(&plan, "src/a.rs", "parse").decision,
        DeltaDecision::Recompute
    );
    assert_eq!(
        decision_of(&plan, "src/a.rs", "parse").reason,
        DeltaReason::MeasureChanged
    );
}

#[test]
fn delta_refuses_the_state_of_another_session() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default();

    let refused = plan_delta(
        &base,
        &inputs("s2", &["parse"]),
        &ChangedFacts::default(),
        &head,
    )
    .expect_err("a delta is never used across sessions");

    assert_eq!(
        refused,
        DeltaRefusal::SessionMismatch {
            expected: "s2".to_string(),
            found: "s1".to_string(),
        }
    );
}

#[test]
fn delta_refuses_the_state_of_another_request() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default();

    let refused = plan_delta(
        &base,
        &inputs("s1", &["other"]),
        &ChangedFacts::default(),
        &head,
    )
    .expect_err("a delta is never used across requests");

    assert_eq!(refused, DeltaRefusal::ScopeMismatch);
}

#[test]
fn delta_state_holds_no_prompt_and_no_path_outside_the_request() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let published = serde_json::to_value(&base).expect("the state is serialisable");
    let state = published.as_object().expect("the state is an object");

    // The state holds the identity of the session, the digests it depends
    // on and the items it holds. It holds no field that could carry what
    // the caller said.
    let mut keys: Vec<&str> = state.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "analyzer", "anchors", "focus", "items", "measure", "policy", "schema", "session",
            "snapshot",
        ]
    );
    let held = state["items"][0]
        .as_object()
        .expect("the item is an object");
    let mut keys: Vec<&str> = held.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "body_digest",
            "detail",
            "file",
            "id",
            "name",
            "policy",
            "range",
            "reason",
            "score",
            "signature_digest",
            "source_digest",
        ]
    );
    // The only path the state names is the file of the item it holds.
    assert_eq!(held["file"], "src/a.rs");
}

#[test]
fn delta_text_separates_the_cacheable_prefix_from_the_volatile_delta() {
    let base_items = vec![
        item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1"),
        item("a:run:4", "run", "src/a.rs", "run body", "a-1"),
    ];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![
            Head::declaration(item(
                "a:parse:1",
                "parse",
                "src/a.rs",
                "parse body changed",
                "a-2",
            )),
            Head::declaration(item("a:run:4", "run", "src/a.rs", "run body", "a-2")),
        ],
    );

    let plan = plan_delta(
        &base,
        &inputs("s1", &["parse"]),
        &changed("src/a.rs", "parse"),
        &head,
    )
    .expect("the delta of a session over its own change");
    let text = render_delta(&plan);

    assert!(text.contains("cacheable prefix: 1 item(s) unchanged over 1 file(s)"));
    assert!(text.contains("volatile delta: 1 item(s)"));
    // The item that did not change is not sent again: its body is not in
    // the text of the delta.
    assert!(!text.contains("run body"));
    // The item that changed travels with its reason.
    assert!(text.contains("parse body changed"));
    assert!(text.contains("reason=symbol_changed"));
    // The order is deterministic: the same plan renders the same text.
    assert_eq!(text, render_delta(&plan));
}

/// One homonym: a `run` of its own, at its own lines, with its own body.
fn homonym(id: &str, start: u32, end: u32, body: &str, source: &str) -> PackItem {
    let mut item = item(id, "run", "src/a.rs", body, source);
    item.range = ItemRange {
        start_line: start,
        end_line: end,
    };
    item
}

/// The two homonyms of the reproduction: `A::run` and `B::run` in one file.
fn homonym_base() -> Vec<PackItem> {
    vec![
        homonym("src/a.rs:run:1", 1, 3, "a run body", "a-1"),
        homonym("src/a.rs:run:10", 10, 12, "b run body", "a-1"),
    ]
}

/// The outcome of the held item whose stable identity is `id`.
fn outcome_by_id<'a>(plan: &'a DeltaPlan, id: &str) -> &'a DeltaOutcome {
    plan.outcomes
        .iter()
        .find(|outcome| outcome.id == id)
        .unwrap_or_else(|| panic!("the plan decides the held item {id}"))
}

#[test]
fn homonyms_change_only_one_keeps_both_identities() {
    let base_items = homonym_base();
    let base = ContextDelta::from_items(&inputs("s1", &["run"]), &base_items);
    let head_inputs = DeltaInputs {
        snapshot: digest("snapshot-2"),
        ..inputs("s1", &["run"])
    };
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![
            Head::declaration(homonym("src/a.rs:run:1", 1, 3, "a run body", "a-2")),
            Head::declaration(homonym(
                "src/a.rs:run:10",
                10,
                14,
                "b run body changed",
                "a-2",
            )),
        ],
    );

    let plan =
        plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head).expect("homonym delta");

    // The homonym that did not change is kept whole, under its own id.
    let kept = outcome_by_id(&plan, "src/a.rs:run:1");
    assert_eq!(kept.decision, DeltaDecision::Reuse);
    assert!(kept.item.is_none());
    // The homonym that changed is recomputed with its own body, its own
    // range and its own digests: never with the first `run` of the file.
    let changed = outcome_by_id(&plan, "src/a.rs:run:10");
    assert_eq!(changed.decision, DeltaDecision::Recompute);
    assert_eq!(changed.reason, DeltaReason::BodyChanged);
    let sent = changed.item.as_ref().expect("the changed homonym is sent");
    assert_eq!(sent.id, "src/a.rs:run:10");
    assert_eq!(sent.range.start_line, 10);
    assert_eq!(sent.range.end_line, 14);
    assert_ne!(
        body_digest(sent),
        body_digest(&base_items[0]),
        "not the other homonym"
    );
    // The next state holds both identities, distinct.
    let next = base.next(&head_inputs, &plan);
    let ids: Vec<&str> = next.items.iter().map(|held| held.id.as_str()).collect();
    assert_eq!(ids, vec!["src/a.rs:run:1", "src/a.rs:run:10"]);
    let held_b = &next.items[1];
    assert_eq!(held_b.range.end_line, 14);
    assert_eq!(held_b.body_digest, body_digest(sent));
    assert_eq!(held_b.source_digest, sent.source_digest);
}

#[test]
fn homonyms_invalidated_by_name_do_not_collapse_to_the_first() {
    let base_items = homonym_base();
    let base = ContextDelta::from_items(&inputs("s1", &["run"]), &base_items);
    let head_inputs = DeltaInputs {
        snapshot: digest("snapshot-2"),
        ..inputs("s1", &["run"])
    };
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![
            Head::declaration(homonym("src/a.rs:run:1", 1, 3, "a run body", "a-2")),
            Head::declaration(homonym(
                "src/a.rs:run:10",
                10,
                12,
                "b run body changed",
                "a-2",
            )),
        ],
    );

    // The change facts name only `run`: both reads are invalidated, and
    // each must be recomputed from its own declaration, not the first.
    let plan = plan_delta(&base, &head_inputs, &changed("src/a.rs", "run"), &head)
        .expect("homonym delta over an invalidating change");

    let a = outcome_by_id(&plan, "src/a.rs:run:1");
    let b = outcome_by_id(&plan, "src/a.rs:run:10");
    assert_eq!(a.decision, DeltaDecision::Recompute);
    assert_eq!(b.decision, DeltaDecision::Recompute);
    assert_eq!(a.item.as_ref().unwrap().id, "src/a.rs:run:1");
    assert_eq!(b.item.as_ref().unwrap().id, "src/a.rs:run:10");
    let next = base.next(&head_inputs, &plan);
    let ids: Vec<&str> = next.items.iter().map(|held| held.id.as_str()).collect();
    assert_eq!(ids, vec!["src/a.rs:run:1", "src/a.rs:run:10"]);
}

#[test]
fn a_third_homonym_is_a_distinct_addition() {
    let base_items = homonym_base();
    let base = ContextDelta::from_items(&inputs("s1", &["run"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![
            Head::declaration(homonym("src/a.rs:run:1", 1, 3, "a run body", "a-2")),
            Head::declaration(homonym("src/a.rs:run:10", 10, 12, "b run body", "a-2")),
            Head::declaration(homonym("src/a.rs:run:20", 20, 22, "c run body", "a-2")),
        ],
    );

    let plan = plan_delta(
        &base,
        &inputs("s1", &["run"]),
        &changed("src/a.rs", "run"),
        &head,
    )
    .expect("delta with a third homonym");

    // Dedup is by stable id, not file+name: `run` being held does not hide
    // a new homonym, and no held homonym is added twice.
    let added: Vec<&DeltaOutcome> = plan
        .outcomes
        .iter()
        .filter(|outcome| outcome.decision == DeltaDecision::Add)
        .collect();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].id, "src/a.rs:run:20");
    assert_eq!(added[0].item.as_ref().unwrap().id, "src/a.rs:run:20");
    assert_eq!(added[0].item.as_ref().unwrap().range.start_line, 20);
}

#[test]
fn an_ambiguous_identity_is_inconclusive_never_the_first_declaration() {
    let base_items = vec![homonym("src/a.rs:run:10", 10, 12, "b run body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["run"]), &base_items);
    // The head holds two `run` declarations and neither carries the held
    // identity: the provider cannot say which one the session held.
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![
            Head::declaration(homonym("src/a.rs:run:1", 1, 3, "a run body", "a-2")),
            Head::declaration(homonym("src/a.rs:run:3", 3, 5, "other run body", "a-2")),
        ],
    );

    let plan = plan_delta(
        &base,
        &inputs("s1", &["run"]),
        &ChangedFacts::default(),
        &head,
    )
    .expect("delta over ambiguous identity");

    let outcome = outcome_by_id(&plan, "src/a.rs:run:10");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert!(matches!(
        outcome.reason,
        DeltaReason::UnknownEvidence { .. }
    ));
    // No declaration of another identity is attributed to the held item.
    assert!(outcome.item.is_none());
}

#[test]
fn deleting_one_homonym_never_attributes_the_shifted_survivor_to_both() {
    // Held: `A::run` (run:1) and `B::run` (run:10). Head: `A::run` is
    // deleted and `B::run` shifts to run:3, so its stable id changes and
    // it is the only `run` declaration left. By name alone B looks like
    // the match for both held items; with no exclusive owner among the
    // held homonyms, neither may claim it by elimination.
    let base = ContextDelta::from_items(&inputs("s1", &["run"]), &homonym_base());
    let head_inputs = DeltaInputs {
        snapshot: digest("snapshot-2"),
        ..inputs("s1", &["run"])
    };
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![Head::declaration(homonym(
            "src/a.rs:run:3",
            3,
            5,
            "b run body",
            "a-2",
        ))],
    );

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("delta over one deleted and one shifted homonym");

    for id in ["src/a.rs:run:1", "src/a.rs:run:10"] {
        let outcome = outcome_by_id(&plan, id);
        assert_eq!(outcome.decision, DeltaDecision::Recompute, "{id}");
        assert_eq!(
            outcome.reason,
            DeltaReason::UnknownEvidence {
                detail: "ambiguous_identity".to_string()
            },
            "{id}"
        );
        assert!(outcome.item.is_none(), "{id} claims no declaration");
    }
    // The survivor is attributed to nobody in silence: no outcome carries
    // its item, so A's disappearance is inconclusive, never a silent reuse
    // of B's body under A's identity (or the reverse).
    assert!(!plan.outcomes.iter().any(|outcome| {
        outcome
            .item
            .as_ref()
            .is_some_and(|item| item.id == "src/a.rs:run:3")
    }));
    // No duplicated ids in the next state. The held old ids stay because a
    // recompute without an item delivers no content (pending state,
    // CGH-243); that ghost retention is the declared residual.
    let next = base.next(&head_inputs, &plan);
    let ids: Vec<&str> = next.items.iter().map(|held| held.id.as_str()).collect();
    let unique: std::collections::BTreeSet<&&str> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "next() ids: {ids:?}");
    assert_eq!(ids, vec!["src/a.rs:run:1", "src/a.rs:run:10"]);
}

#[test]
fn a_duplicated_id_in_the_head_is_ambiguous_never_the_first_match() {
    let base_items = vec![homonym("src/a.rs:run:1", 1, 3, "a run body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["run"]), &base_items);
    // The head carries the held id twice: even an exact id match does not
    // determine which declaration the session held.
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![
            Head::declaration(homonym("src/a.rs:run:1", 1, 3, "a run body", "a-2")),
            Head::declaration(homonym("src/a.rs:run:1", 5, 7, "other run body", "a-2")),
        ],
    );

    let plan = plan_delta(
        &base,
        &inputs("s1", &["run"]),
        &ChangedFacts::default(),
        &head,
    )
    .expect("delta over a duplicated id in the head");

    let outcome = outcome_by_id(&plan, "src/a.rs:run:1");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert_eq!(
        outcome.reason,
        DeltaReason::UnknownEvidence {
            detail: "ambiguous_identity".to_string()
        }
    );
    assert!(outcome.item.is_none());
}

/// A slice item: shaped by the focus, unlike a full body.
fn slice_item(id: &str, name: &str, file: &str, body: &str, source: &str) -> PackItem {
    let mut item = item(id, name, file, body, source);
    if let Some(shown) = &mut item.representation {
        shown.level = Detail::Slice;
    }
    item
}

#[test]
fn policy_change_delivers_under_the_new_policy_then_reuses() {
    let shaped = item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1");
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &[shaped]);
    let head = Head::default().with(
        "src/a.rs",
        "a-1",
        vec![Head::declaration(item(
            "a:parse:1",
            "parse",
            "src/a.rs",
            "parse body reshaped",
            "a-1",
        ))],
    );
    let head_inputs = DeltaInputs {
        policy: "selection-policy/v2".to_string(),
        ..inputs("s1", &["parse"])
    };

    // Turn 1: the policy change invalidates the shaped item AND delivers
    // its recomputed body under the new policy.
    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new policy");
    let outcome = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert_eq!(outcome.reason, DeltaReason::PolicyChanged);
    let delivered = outcome
        .item
        .as_ref()
        .expect("the recomputed body is delivered, not an empty recompute");
    let next = base.next(&head_inputs, &plan);
    assert_eq!(next.policy, head_inputs.policy);
    let held = next
        .items
        .iter()
        .find(|held| held.name == "parse")
        .expect("the session still holds the item");
    assert_eq!(held.policy.as_deref(), Some("selection-policy/v2"));
    assert_eq!(held.body_digest, body_digest(delivered));

    // Turn 2 (unchanged control): the delivered item is reused, not
    // recomputed again.
    let plan2 = plan_delta(&next, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta of the following turn");
    let outcome2 = decision_of(&plan2, "src/a.rs", "parse");
    assert_eq!(outcome2.decision, DeltaDecision::Reuse);
    assert_eq!(outcome2.id, "a:parse:1");
}

#[test]
fn focus_change_delivers_under_the_new_focus_then_reuses() {
    let shaped = slice_item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1");
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &[shaped]);
    let head = Head::default().with(
        "src/a.rs",
        "a-1",
        vec![Head::declaration(slice_item(
            "a:parse:1",
            "parse",
            "src/a.rs",
            "parse body refocused",
            "a-1",
        ))],
    );
    let head_inputs = DeltaInputs {
        focus: digest("focus-2"),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new focus");
    let outcome = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert_eq!(outcome.reason, DeltaReason::FocusChanged);
    let delivered = outcome
        .item
        .as_ref()
        .expect("the refocused body is delivered, not an empty recompute");
    let next = base.next(&head_inputs, &plan);
    assert_eq!(next.focus, head_inputs.focus);
    let held = next
        .items
        .iter()
        .find(|held| held.name == "parse")
        .expect("the session still holds the item");
    assert_eq!(held.focus.as_deref(), Some(head_inputs.focus.as_str()));
    assert_eq!(held.body_digest, body_digest(delivered));

    let plan2 = plan_delta(&next, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta of the following turn");
    assert_eq!(
        decision_of(&plan2, "src/a.rs", "parse").decision,
        DeltaDecision::Reuse
    );
}

#[test]
fn analyzer_change_delivers_then_reuses_over_two_turns() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-1",
        vec![Head::declaration(item(
            "a:parse:1",
            "parse",
            "src/a.rs",
            "parse body",
            "a-1",
        ))],
    );
    let head_inputs = DeltaInputs {
        analyzer: digest("parser-2"),
        ..inputs("s1", &["parse"])
    };

    // Turn 1: recomputed content exists under the new analyzer and is
    // delivered with the outcome.
    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new parser");
    let outcome = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert_eq!(outcome.reason, DeltaReason::AnalyzerChanged);
    let delivered = outcome
        .item
        .as_ref()
        .expect("the body is recomputed under the new analyzer, not left empty");
    let next = base.next(&head_inputs, &plan);
    assert_eq!(next.analyzer, head_inputs.analyzer);
    let held = next
        .items
        .iter()
        .find(|held| held.name == "parse")
        .expect("the session still holds the item");
    assert_eq!(held.body_digest, body_digest(delivered));

    // Turn 2: only now may the item be reused, under the new identity.
    let plan2 = plan_delta(&next, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta of the following turn");
    assert_eq!(
        decision_of(&plan2, "src/a.rs", "parse").decision,
        DeltaDecision::Reuse
    );
}

#[test]
fn analyzer_change_without_a_deliverable_body_stays_pending() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    // The head holds the file but no declaration the evidence can deliver.
    let head = Head::default().with("src/a.rs", "a-1", vec![]);
    let head_inputs = DeltaInputs {
        analyzer: digest("parser-2"),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new parser with no deliverable body");
    let outcome = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert_eq!(outcome.reason, DeltaReason::AnalyzerChanged);
    assert!(outcome.item.is_none(), "nothing deliverable was produced");

    // The version does not advance: the state still names the old analyzer,
    // so the invalidation stays pending instead of being consumed.
    let next = base.next(&head_inputs, &plan);
    assert_eq!(next.analyzer, base.analyzer);
    assert_eq!(
        next.items.len(),
        1,
        "the held item is pending, not forgotten"
    );

    // Turn 2: still pending — never a Reuse of the old-analyzer body.
    let plan2 = plan_delta(&next, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta of the following turn");
    let outcome2 = decision_of(&plan2, "src/a.rs", "parse");
    assert_eq!(outcome2.decision, DeltaDecision::Recompute);
    assert_eq!(outcome2.reason, DeltaReason::AnalyzerChanged);
}

#[test]
fn measure_change_without_a_deliverable_body_stays_pending() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with("src/a.rs", "a-1", vec![]);
    let head_inputs = DeltaInputs {
        measure: "upper_bound:utf8".to_string(),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new tokenizer with no deliverable body");
    let outcome = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert_eq!(outcome.reason, DeltaReason::MeasureChanged);
    assert!(outcome.item.is_none());

    let next = base.next(&head_inputs, &plan);
    assert_eq!(next.measure, base.measure);

    let plan2 = plan_delta(&next, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta of the following turn");
    assert_eq!(
        decision_of(&plan2, "src/a.rs", "parse").decision,
        DeltaDecision::Recompute
    );
}

#[test]
fn analyzer_change_and_file_removed_drops_instead_of_pending_forever() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    // The head holds no such file: it was deleted in the same turn the
    // analyzer changed. The absence is definitive, not pending.
    let head = Head::default();
    let head_inputs = DeltaInputs {
        analyzer: digest("parser-2"),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new parser and a deleted file");
    let outcome = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Drop);
    assert_eq!(outcome.reason, DeltaReason::FileRemoved);
    assert!(outcome.item.is_none());

    // No pending remains, so the identity advances and the item is forgotten.
    let next = base.next(&head_inputs, &plan);
    assert_eq!(next.analyzer, head_inputs.analyzer);
    assert!(next.items.is_empty(), "the dropped item is forgotten");

    // Turn 2: the gone item is not decided (or pending) again.
    let plan2 = plan_delta(&next, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta of the following turn");
    assert!(
        plan2
            .outcomes
            .iter()
            .all(|outcome| outcome.file != "src/a.rs"),
        "turn 2 must not repeat the gone item: {plan2:?}"
    );
}

#[test]
fn policy_change_and_removed_symbol_drops_instead_of_pending_forever() {
    let shaped = item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1");
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &[shaped]);
    // The file changed (a-2) and no longer declares `parse`: the symbol
    // is definitively gone under the new policy, not pending.
    let head = Head::default().with("src/a.rs", "a-2", vec![]);
    let head_inputs = DeltaInputs {
        policy: "selection-policy/v2".to_string(),
        ..inputs("s1", &["parse"])
    };

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta over a new policy and a removed symbol");
    let outcome = decision_of(&plan, "src/a.rs", "parse");
    assert_eq!(outcome.decision, DeltaDecision::Drop);
    assert_eq!(outcome.reason, DeltaReason::Removed);
    assert!(outcome.item.is_none());

    // No pending remains, so the identity advances and the item is forgotten.
    let next = base.next(&head_inputs, &plan);
    assert_eq!(next.policy, head_inputs.policy);
    assert!(next.items.is_empty(), "the dropped item is forgotten");

    // Turn 2: the gone item is not decided (or pending) again.
    let plan2 = plan_delta(&next, &head_inputs, &ChangedFacts::default(), &head)
        .expect("the delta of the following turn");
    assert!(
        plan2
            .outcomes
            .iter()
            .all(|outcome| outcome.file != "src/a.rs"),
        "turn 2 must not repeat the gone item: {plan2:?}"
    );
}

#[test]
fn a_partial_pack_never_delivers_the_unretained_homonym_survivor() {
    // The pack retained only `A::run` (run:1), although the file also
    // held `B::run` (run:10), which was never delivered to the session.
    // `A::run` is deleted and `B::run` survives alone. The pack's
    // selection is not a census of the file: that the session holds one
    // `run` does not prove the file held one, so the lone survivor has
    // no exclusive owner among the file's homonyms and must never be
    // delivered as the recomputation of `A::run`.
    let base_items = vec![homonym("src/a.rs:run:1", 1, 3, "a run body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["run"]), &base_items);
    let head_inputs = DeltaInputs {
        snapshot: digest("snapshot-2"),
        ..inputs("s1", &["run"])
    };
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![Head::declaration(homonym(
            "src/a.rs:run:10",
            10,
            12,
            "b run body",
            "a-2",
        ))],
    );

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("delta over a partial pack and a deleted homonym");

    // Without an unequivocal identity the result is inconclusive: an
    // explicit recompute with no item, never `B::run` under `A::run`.
    let outcome = outcome_by_id(&plan, "src/a.rs:run:1");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert_eq!(
        outcome.reason,
        DeltaReason::UnknownEvidence {
            detail: "ambiguous_identity".to_string()
        }
    );
    assert!(outcome.item.is_none(), "no survivor is attributed to A");
    assert!(!plan.outcomes.iter().any(|outcome| {
        outcome
            .item
            .as_ref()
            .is_some_and(|item| item.id == "src/a.rs:run:10")
    }));
}

#[test]
fn an_unreadable_file_is_uncertainty_never_a_removal() {
    // Port/oracle partition (not an end-to-end reader failure): the
    // head evidence cannot deliver the bytes of the file at all. An
    // omission is not evidence of absence, so it must never produce
    // `FileRemoved`; the item stays inconclusive and pending.
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().unreadable_file("src/a.rs");

    let plan = plan_delta(
        &base,
        &inputs("s1", &["parse"]),
        &ChangedFacts::default(),
        &head,
    )
    .expect("delta over an unreadable head file");

    let outcome = outcome_by_id(&plan, "a:parse:1");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert!(matches!(
        outcome.reason,
        DeltaReason::UnknownEvidence { .. }
    ));
    assert!(outcome.item.is_none());
    assert!(
        !plan
            .outcomes
            .iter()
            .any(|outcome| outcome.reason == DeltaReason::FileRemoved
                || outcome.reason == DeltaReason::Removed),
        "an omission is never reported as a deletion"
    );
    // Nothing advances on an omission: the held item stays pending.
    let next = base.next(&inputs("s1", &["parse"]), &plan);
    assert_eq!(
        next.items.len(),
        1,
        "the held item is pending, not forgotten"
    );
}

#[test]
fn a_positional_id_recycled_by_a_displaced_homonym_is_never_delivered_as_the_deleted_one() {
    // The real legacy producer (`SymbolFqn` via `Symbol::new`): the id is
    // the positional locator `file:simple-name:line`, not a stable
    // identity. The session holds `A::run` (line 1) and `B::run` (line
    // 10). `A::run` is deleted and `B::run` is displaced onto A's lines,
    // so the producer stamps it with A's very locator. Equality of that
    // locator does not prove the occupant is `A::run` edited: it may be
    // `B::run` shifted, and the held `B::run` has no locator of its own
    // left in the census to claim it. Continuity is undemonstrated, so
    // neither held item may receive the occupant's body.
    let a_id = SymbolFqn::from_legacy_side("src/a.rs", "run", 1).assemble();
    let b_id = SymbolFqn::from_legacy_side("src/a.rs", "run", 10).assemble();
    assert_eq!(a_id, "src/a.rs:run:1");
    assert_eq!(b_id, "src/a.rs:run:10");
    let base_items = vec![
        homonym(&a_id.clone(), 1, 3, "a run body", "a-1"),
        homonym(&b_id.clone(), 10, 12, "b run body", "a-1"),
    ];
    let base = ContextDelta::from_items(&inputs("s1", &["run"]), &base_items);
    let head_inputs = DeltaInputs {
        snapshot: digest("snapshot-2"),
        ..inputs("s1", &["run"])
    };
    // B displaced onto A's position: same positional id A carried, A's
    // lines, B's body.
    let occupant = homonym(&a_id.clone(), 1, 3, "b run body", "a-2");
    let occupant_body = body_digest(&occupant);
    let head = Head::default().with("src/a.rs", "a-2", vec![Head::declaration(occupant)]);

    let plan = plan_delta(&base, &head_inputs, &ChangedFacts::default(), &head)
        .expect("delta over a recycled positional id");

    for held_id in [&a_id, &b_id] {
        let outcome = outcome_by_id(&plan, held_id);
        assert_eq!(outcome.decision, DeltaDecision::Recompute, "{held_id}");
        assert_eq!(
            outcome.reason,
            DeltaReason::UnknownEvidence {
                detail: "ambiguous_identity".to_string()
            },
            "{held_id}"
        );
        assert!(outcome.item.is_none(), "{held_id} claims no declaration");
    }
    // B's body is never delivered as the recomputation of any held item.
    assert!(!plan.outcomes.iter().any(|outcome| {
        outcome
            .item
            .as_ref()
            .is_some_and(|item| body_digest(item) == occupant_body)
    }));
    // No identity advances on undemonstrated continuity: the next state
    // keeps the old snapshot and both held locators, pending explicit
    // reconstruction of the context.
    let next = base.next(&head_inputs, &plan);
    assert_eq!(next.snapshot, base.snapshot);
    let ids: Vec<&str> = next.items.iter().map(|held| held.id.as_str()).collect();
    assert_eq!(ids, vec![a_id.as_str(), b_id.as_str()]);
}

#[test]
fn undeliverable_declarations_are_uncertainty_never_a_removal() {
    // Port/oracle partition: the evidence knows the file changed but
    // cannot deliver its declarations. A failed or partial reading of
    // the declarations proves no absence, so it must never produce
    // `Removed` —declaring one needs a known census of the file.
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default()
        .with("src/a.rs", "a-2", vec![])
        .unreadable_declarations("src/a.rs");

    let plan = plan_delta(
        &base,
        &inputs("s1", &["parse"]),
        &ChangedFacts::default(),
        &head,
    )
    .expect("delta over undeliverable head declarations");

    let outcome = outcome_by_id(&plan, "a:parse:1");
    assert_eq!(outcome.decision, DeltaDecision::Recompute);
    assert!(matches!(
        outcome.reason,
        DeltaReason::UnknownEvidence { .. }
    ));
    assert!(outcome.item.is_none());
    assert!(
        !plan
            .outcomes
            .iter()
            .any(|outcome| outcome.reason == DeltaReason::Removed
                || outcome.reason == DeltaReason::FileRemoved),
        "an omission is never reported as a deletion"
    );
}
