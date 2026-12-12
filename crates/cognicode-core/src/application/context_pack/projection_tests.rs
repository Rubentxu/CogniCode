//! What of a pack survives a change: the projection above the symbols.
//!
//! Every test here is discriminating: it fails when the projection is
//! preserved without proof, when it is dropped without a reason, or when
//! evidence nobody can prove is published as preserved.

use std::collections::BTreeMap;

use super::change::seed::{ChangeSeed, ChangedFile, SeedKind, SeedSymbol};
use super::delta::{ContextDelta, DeltaInputs, HeadDeclaration, HeadEvidence};
use super::detail::{Representation, Segment};
use super::policy::Detail;
use super::projection::*;
use super::service::{ItemRange, PackItem};
use crate::application::change_tracking::read_scope::{ChangedFacts, ScopedRead};
use crate::domain::aggregates::call_graph::SymbolId;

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

/// The same item with another body: the declaration did not change.
fn with_body(item: PackItem, body: &str, source: &str) -> PackItem {
    let mut item = item;
    item.source_digest = digest(source);
    if let Some(shown) = item.representation.as_mut() {
        shown.segments = vec![Segment {
            start_line: 1,
            end_line: 3,
            text: body.to_string(),
        }];
    }
    item
}

/// The same item with another signature: the declaration changed.
fn with_signature(item: PackItem, signature: &str, source: &str) -> PackItem {
    let mut item = item;
    item.signature = signature.to_string();
    item.source_digest = digest(source);
    item
}

/// The head of a workspace: the files it holds and what they declare.
#[derive(Default)]
struct Head {
    files: BTreeMap<String, String>,
    declarations: BTreeMap<String, Vec<HeadDeclaration>>,
}

impl Head {
    fn with(mut self, path: &str, source: &str, declarations: Vec<HeadDeclaration>) -> Self {
        self.files.insert(path.to_string(), digest(source));
        self.declarations.insert(path.to_string(), declarations);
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
    fn file_digest(&self, path: &str) -> super::delta::FileDigestEvidence {
        match self.files.get(path) {
            Some(digest) => super::delta::FileDigestEvidence::Present(digest.clone()),
            None => super::delta::FileDigestEvidence::Absent,
        }
    }

    fn declarations(&self, path: &str, _detail: Detail) -> super::delta::DeclarationsEvidence {
        super::delta::DeclarationsEvidence::Known(
            self.declarations.get(path).cloned().unwrap_or_default(),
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

/// A seed that ties the change to the snapshot: the file is mapped and the
/// symbol changed in its body.
fn mapped_seed(file: &str, id: &str, kind: SeedKind) -> ChangeSeed {
    ChangeSeed {
        files: vec![ChangedFile {
            path: file.to_string(),
            change: "modified".to_string(),
            from: None,
            state: "mapped".to_string(),
            reason: None,
            detail: None,
            changed_lines: vec![ItemRange {
                start_line: 2,
                end_line: 2,
            }],
            removed_lines: 0,
            outside_symbols: 0,
            symbols: vec![id.to_string()],
            exact: true,
        }],
        seeds: vec![SeedSymbol {
            id: SymbolId::new(id),
            file: file.to_string(),
            kind,
            declaration: ItemRange {
                start_line: 1,
                end_line: 3,
            },
            changed: vec![ItemRange {
                start_line: 2,
                end_line: 2,
            }],
        }],
        files_not_read: 0,
    }
}

/// The verdict of the projection over a change, with the plan the delta
/// decided and the seed that says what the change touched.
fn verdict(
    base: &ContextDelta,
    head: &Head,
    facts: &ChangedFacts,
    seed: &ChangeSeed,
) -> ProjectionReport {
    // The turn that asks is the turn of the session: the same anchors.
    let turn = DeltaInputs {
        anchors: base.anchors.clone(),
        ..inputs("s1", &["parse"])
    };
    let plan = crate::application::context_pack::delta::plan_delta(base, &turn, facts, head)
        .expect("the delta of a session over its own change");
    decide(base, &plan, seed)
}

#[test]
fn a_body_change_without_a_signature_change_preserves_the_projection() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    // The head declares the same signature and another body.
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![Head::declaration(with_body(
            base_items[0].clone(),
            "parse body changed",
            "a-2",
        ))],
    );

    let report = verdict(
        &base,
        &head,
        &changed("src/a.rs", "parse"),
        &mapped_seed("src/a.rs", "a:parse:1", SeedKind::Body),
    );

    assert_eq!(report.outcome, ProjectionOutcome::Preserved);
    assert_eq!(report.reason, ProjectionReason::BodyChanged);
    assert_eq!(report.preserved, vec!["a:parse:1".to_string()]);
    assert!(report.recomputed.is_empty());
}

#[test]
fn a_signature_change_does_not_preserve_the_projection() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    // The head declares another signature: the contract the session holds
    // is not the one the code declares now.
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![Head::declaration(with_signature(
            base_items[0].clone(),
            "fn parse(input: u64)",
            "a-2",
        ))],
    );

    let report = verdict(
        &base,
        &head,
        &changed("src/a.rs", "parse"),
        &mapped_seed("src/a.rs", "a:parse:1", SeedKind::Signature),
    );

    assert_eq!(report.outcome, ProjectionOutcome::Recomputed);
    assert_eq!(report.reason, ProjectionReason::SignatureChanged);
    assert!(report.preserved.is_empty());
    assert_eq!(report.recomputed, vec!["a:parse:1".to_string()]);
}

#[test]
fn a_rename_does_not_preserve_the_projection() {
    let base_items = vec![item("a:old:1", "old", "src/a.rs", "old body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["old"]), &base_items);
    // The head declares another name: the declaration the session holds is
    // gone.
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![Head::declaration(item(
            "a:new:1", "new", "src/a.rs", "new body", "a-2",
        ))],
    );

    let report = verdict(
        &base,
        &head,
        &changed("src/a.rs", "new"),
        &mapped_seed("src/a.rs", "a:old:1", SeedKind::Signature),
    );

    assert_eq!(report.outcome, ProjectionOutcome::Recomputed);
    assert_eq!(report.reason, ProjectionReason::DeclarationRemoved);
    assert!(report.preserved.is_empty());
    assert_eq!(report.recomputed, vec!["a:old:1".to_string()]);
}

#[test]
fn a_deletion_does_not_preserve_the_projection() {
    let base_items = vec![item("b:parse:1", "parse", "src/b.rs", "parse body", "b-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    // The head holds no such file: it was deleted.
    let head = Head::default();
    let mut seed = mapped_seed("src/b.rs", "b:parse:1", SeedKind::Body);
    seed.files[0].change = "deleted".to_string();
    seed.files[0].state = "unmapped".to_string();
    seed.files[0].reason = Some("deleted".to_string());
    seed.seeds.clear();

    let report = verdict(&base, &head, &ChangedFacts::default(), &seed);

    assert_eq!(report.outcome, ProjectionOutcome::Recomputed);
    assert_eq!(report.reason, ProjectionReason::FileRemoved);
    assert!(report.preserved.is_empty());
    assert_eq!(report.recomputed, vec!["b:parse:1".to_string()]);
}

#[test]
fn a_change_that_cannot_be_tied_to_the_snapshot_is_never_preserved() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![Head::declaration(with_body(
            base_items[0].clone(),
            "parse body changed",
            "a-2",
        ))],
    );
    // The head side is not the version the graph describes: the change
    // cannot be tied to the snapshot the pack was computed over.
    let mut seed = mapped_seed("src/a.rs", "a:parse:1", SeedKind::Body);
    seed.files[0].state = "unmapped".to_string();
    seed.files[0].reason = Some("snapshot_differs".to_string());

    let report = verdict(&base, &head, &changed("src/a.rs", "parse"), &seed);

    assert_eq!(report.outcome, ProjectionOutcome::Invalidated);
    assert_eq!(report.reason, ProjectionReason::ProvenanceUnknown);
    assert!(report.preserved.is_empty());
    assert!(report.recomputed.is_empty());
    assert!(
        report.detail.contains("snapshot_differs"),
        "{}",
        report.detail
    );
}

#[test]
fn a_change_that_was_not_read_is_never_preserved() {
    let base_items = vec![item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1")];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-1",
        vec![Head::declaration(base_items[0].clone())],
    );
    let mut seed = mapped_seed("src/a.rs", "a:parse:1", SeedKind::Body);
    seed.files_not_read = 2;

    let report = verdict(&base, &head, &ChangedFacts::default(), &seed);

    assert_eq!(report.outcome, ProjectionOutcome::Invalidated);
    assert_eq!(report.reason, ProjectionReason::EvidenceUnknown);
    assert!(report.preserved.is_empty());
}

#[test]
fn the_projection_names_what_was_preserved_and_what_was_recomputed() {
    let base_items = vec![
        item("a:parse:1", "parse", "src/a.rs", "parse body", "a-1"),
        item("a:run:4", "run", "src/a.rs", "run body", "a-1"),
    ];
    let base = ContextDelta::from_items(&inputs("s1", &["parse"]), &base_items);
    let head = Head::default().with(
        "src/a.rs",
        "a-2",
        vec![
            Head::declaration(with_body(
                base_items[0].clone(),
                "parse body changed",
                "a-2",
            )),
            Head::declaration(with_body(base_items[1].clone(), "run body", "a-2")),
        ],
    );

    let report = verdict(
        &base,
        &head,
        &changed("src/a.rs", "parse"),
        &mapped_seed("src/a.rs", "a:parse:1", SeedKind::Body),
    );

    // The body of one symbol changed and the other did not: both keep
    // their ladder, and the report says which ones.
    assert_eq!(report.outcome, ProjectionOutcome::Preserved);
    assert_eq!(
        report.preserved,
        vec!["a:parse:1".to_string(), "a:run:4".to_string()]
    );
    assert!(report.recomputed.is_empty());
    assert!(!report.detail.is_empty());
}
