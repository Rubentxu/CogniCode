//! AFV-05: formal context preparation measured against the frozen corpus.
//!
//! The labels live in `testdata/afv05/corpus.json`, frozen before the formal
//! selection existed (see that directory's README). This file builds the two
//! worlds the corpus describes, runs the selections the corpus tasks name,
//! and reports recall/precision, agent calls, rendered tokens and JSON bytes
//! against the declared base in the corpus file.

use std::collections::{BTreeSet, HashMap};

use cognicode_core::application::context_pack::change::seed::{ChangeSeed, SeedKind, SeedSymbol};
use cognicode_core::application::context_pack::change::select::select_change;
use cognicode_core::application::context_pack::service::ItemRange;
use cognicode_core::domain::aggregates::call_graph::SymbolId;
use cognicode_core::domain::value_objects::{DependencyType::*, SymbolKind::*};
use serde::Deserialize;

use super::adaptive_pack_world::{World, WorldBuilder};

const CORPUS: &str = include_str!("../../testdata/afv05/corpus.json");
const MAX_TOKENS: u64 = 1500;

#[derive(Deserialize)]
struct Corpus {
    tasks: Vec<Task>,
}

#[derive(Deserialize)]
struct Task {
    id: String,
    kind: String,
    world: String,
    intent: Option<String>,
    seed: Option<SeedGrant>,
    relevant: Vec<String>,
    excluded: Vec<String>,
    min_recall: f64,
    min_precision: f64,
}

#[derive(Deserialize)]
struct SeedGrant {
    symbol: String,
    how: String,
}

fn corpus() -> Corpus {
    serde_json::from_str(CORPUS).expect("the frozen corpus is valid JSON with the declared shape")
}

/// The QueuePolicy-shaped world: admission (CI reservation) and progress.
fn queue_world() -> World {
    let scheduling = [
        "pub struct QueuePolicy { pub capacity: usize, pub ci_reserved: usize }",
        "impl QueuePolicy {",
        "    pub fn admits(&self, class: ConsumerClass, agent_active: usize, ci_active: usize) -> bool {",
        "        let reserved = self.capacity - self.ci_reserved;",
        "        matches!(class, ConsumerClass::Ci) || agent_active < reserved",
        "    }",
        "}",
        "pub enum ConsumerClass { Agent, Ci }",
        "pub struct Coordinator { runs: u64 }",
        "impl Coordinator {",
        "    pub fn run(&mut self, policy: &QueuePolicy, metrics: &mut CostMetrics) -> bool {",
        "        let admitted = policy.admits(ConsumerClass::Agent, 0, 0);",
        "        publish_progress(metrics);",
        "        admitted",
        "    }",
        "}",
        "pub struct CostMetrics { pub physical_computations: u64 }",
        "pub fn publish_progress(metrics: &CostMetrics) {}",
        "pub fn cosmetic_format_line(line: &str) -> String { line.trim().to_string() }",
        "pub fn unrelated_invariant_check(value: i32) -> bool { value >= 0 }",
        "",
    ]
    .join("\n");
    let tests = [
        "#[test] fn test_admits_ci_reserved() {",
        "    let policy = QueuePolicy { capacity: 4, ci_reserved: 1 };",
        "    assert!(policy.admits(ConsumerClass::Ci, 3, 0));",
        "}",
        "#[test] fn test_agent_shed() {",
        "    let policy = QueuePolicy { capacity: 4, ci_reserved: 1 };",
        "    assert!(!policy.admits(ConsumerClass::Agent, 3, 0));",
        "}",
        "",
    ]
    .join("\n");
    WorldBuilder::new()
        .file("src/scheduling.rs", &scheduling)
        .file("tests/scheduling.rs", &tests)
        .symbol(
            "queue_policy",
            "src/scheduling.rs",
            "QueuePolicy",
            Struct,
            "pub struct QueuePolicy",
        )
        .symbol(
            "admits",
            "src/scheduling.rs",
            "admits",
            Method,
            "pub fn admits(",
        )
        .symbol(
            "consumer_class",
            "src/scheduling.rs",
            "ConsumerClass",
            Enum,
            "pub enum ConsumerClass",
        )
        .symbol(
            "coordinator",
            "src/scheduling.rs",
            "Coordinator",
            Struct,
            "pub struct Coordinator",
        )
        .symbol("run", "src/scheduling.rs", "run", Method, "pub fn run(")
        .symbol(
            "cost_metrics",
            "src/scheduling.rs",
            "CostMetrics",
            Struct,
            "pub struct CostMetrics",
        )
        .symbol(
            "publish_progress",
            "src/scheduling.rs",
            "publish_progress",
            Function,
            "pub fn publish_progress",
        )
        .symbol(
            "cosmetic_format",
            "src/scheduling.rs",
            "cosmetic_format_line",
            Function,
            "pub fn cosmetic_format_line",
        )
        .symbol(
            "unrelated_invariant",
            "src/scheduling.rs",
            "unrelated_invariant_check",
            Function,
            "pub fn unrelated_invariant_check",
        )
        .test(
            "test_admits_ci_reserved",
            "tests/scheduling.rs",
            "test_admits_ci_reserved",
            "fn test_admits_ci_reserved",
        )
        .test(
            "test_agent_shed",
            "tests/scheduling.rs",
            "test_agent_shed",
            "fn test_agent_shed",
        )
        .edge("queue_policy", Contains, "admits")
        .edge("coordinator", Contains, "run")
        .edge("admits", References, "consumer_class")
        .edge("admits", References, "queue_policy")
        .edge("run", Calls, "admits")
        .edge("run", References, "queue_policy")
        .edge("run", Calls, "publish_progress")
        .edge("run", References, "cost_metrics")
        .edge("publish_progress", References, "cost_metrics")
        .edge("test_admits_ci_reserved", Calls, "admits")
        .edge("test_admits_ci_reserved", References, "queue_policy")
        .edge("test_agent_shed", Calls, "admits")
        .build()
}

/// The Storage-shaped world: a contract, one implementation, a consumer, a test.
fn storage_world() -> World {
    let storage = [
        "pub trait Storage {",
        "    fn save(&self, key: &str) -> Result<(), Error>;",
        "}",
        "pub struct FileStorage { root: PathBuf }",
        "impl FileStorage {",
        "    fn save_header(&self, key: &str) {}",
        "}",
        "impl Storage for FileStorage {",
        "    fn save(&self, key: &str) -> Result<(), Error> {",
        "        self.save_header(key)",
        "    }",
        "}",
        "pub fn backup_job(target: &FileStorage) {",
        "    let _ = target.save(\"k\");",
        "}",
        "pub fn format_bytes(bytes: &[u8]) -> String { bytes.len().to_string() }",
        "pub fn checksum_invariant(bytes: &[u8]) -> u32 { 0 }",
        "#[test] fn test_save_roundtrip() {",
        "    let target = FileStorage { root: PathBuf::from(\"/tmp/case\") };",
        "    assert!(target.save(\"k\").is_ok());",
        "}",
        "",
    ]
    .join("\n");
    WorldBuilder::new()
        .file("src/storage.rs", &storage)
        .symbol(
            "storage",
            "src/storage.rs",
            "Storage",
            Trait,
            "pub trait Storage",
        )
        .symbol(
            "file_storage",
            "src/storage.rs",
            "FileStorage",
            Struct,
            "pub struct FileStorage",
        )
        .symbol(
            "save",
            "src/storage.rs",
            "save",
            Method,
            "fn save(&self, key: &str) -> Result<(), Error> {",
        )
        .symbol(
            "save_header",
            "src/storage.rs",
            "save_header",
            Method,
            "fn save_header(",
        )
        .symbol(
            "backup_job",
            "src/storage.rs",
            "backup_job",
            Function,
            "pub fn backup_job",
        )
        .symbol(
            "format_bytes",
            "src/storage.rs",
            "format_bytes",
            Function,
            "pub fn format_bytes",
        )
        .symbol(
            "checksum_invariant",
            "src/storage.rs",
            "checksum_invariant",
            Function,
            "pub fn checksum_invariant",
        )
        .test(
            "test_save_roundtrip",
            "src/storage.rs",
            "test_save_roundtrip",
            "fn test_save_roundtrip",
        )
        .edge("file_storage", Inherits, "storage")
        .edge("file_storage", Contains, "save")
        .edge("file_storage", Contains, "save_header")
        .edge("save", Calls, "save_header")
        .edge("backup_job", Calls, "save")
        .edge("backup_job", References, "file_storage")
        .edge("test_save_roundtrip", Calls, "save")
        .edge("test_save_roundtrip", References, "file_storage")
        .build()
}

fn world_of<'a>(name: &str, worlds: &'a HashMap<String, World>) -> &'a World {
    worlds
        .get(name)
        .unwrap_or_else(|| panic!("unknown world {name}"))
}

/// The declared name behind a corpus key, per world.
fn name_of(world_name: &str, key: &str) -> &'static str {
    match (world_name, key) {
        ("queue", "queue_policy") => "QueuePolicy",
        ("queue", "admits") => "admits",
        ("queue", "consumer_class") => "ConsumerClass",
        ("queue", "coordinator") => "Coordinator",
        ("queue", "run") => "run",
        ("queue", "cost_metrics") => "CostMetrics",
        ("queue", "publish_progress") => "publish_progress",
        ("queue", "cosmetic_format") => "cosmetic_format_line",
        ("queue", "unrelated_invariant") => "unrelated_invariant_check",
        ("queue", "test_admits_ci_reserved") => "test_admits_ci_reserved",
        ("queue", "test_agent_shed") => "test_agent_shed",
        ("storage", "storage") => "Storage",
        ("storage", "file_storage") => "FileStorage",
        ("storage", "save") => "save",
        ("storage", "save_header") => "save_header",
        ("storage", "backup_job") => "backup_job",
        ("storage", "format_bytes") => "format_bytes",
        ("storage", "checksum_invariant") => "checksum_invariant",
        ("storage", "test_save_roundtrip") => "test_save_roundtrip",
        other => panic!("unknown corpus key {other:?}"),
    }
}

fn id_of(world: &World, world_name: &str, key: &str) -> SymbolId {
    let name = name_of(world_name, key);
    world
        .snapshot
        .graph
        .find_by_name(name)
        .into_iter()
        .find(|symbol| symbol.name() == name)
        .map(|symbol| SymbolId::new(symbol.fully_qualified_name()))
        .unwrap_or_else(|| panic!("no symbol named {name} for key {key}"))
}

fn seed_of(world: &World, world_name: &str, grant: &SeedGrant) -> ChangeSeed {
    let id = id_of(world, world_name, &grant.symbol);
    let symbol = world
        .snapshot
        .graph
        .get_symbol(&id)
        .unwrap_or_else(|| panic!("seed {} missing", grant.symbol));
    let line = symbol.location().line() + 1;
    ChangeSeed {
        files: Vec::new(),
        seeds: vec![SeedSymbol {
            id,
            file: symbol.location().file().to_string(),
            kind: match grant.how.as_str() {
                "signature" => SeedKind::Signature,
                "body" => SeedKind::Body,
                "added" => SeedKind::Added,
                other => panic!("unknown seed kind {other}"),
            },
            declaration: ItemRange {
                start_line: line,
                end_line: line,
            },
            changed: Vec::new(),
        }],
        files_not_read: 0,
    }
}

/// Recall and precision of delivered keys against one frozen task.
fn score(task: &Task, delivered: &[String]) -> (f64, f64) {
    let relevant: BTreeSet<&str> = task.relevant.iter().map(String::as_str).collect();
    let hits = delivered
        .iter()
        .filter(|key| relevant.contains(key.as_str()))
        .count();
    let recall = hits as f64 / relevant.len().max(1) as f64;
    let precision = if delivered.is_empty() {
        0.0
    } else {
        hits as f64 / delivered.len() as f64
    };
    (recall, precision)
}

fn worlds() -> HashMap<String, World> {
    HashMap::from([
        ("queue".to_string(), queue_world()),
        ("storage".to_string(), storage_world()),
    ])
}

/// The frozen file is internally coherent: no key is both relevant and
/// excluded, thresholds are declared, and every key names a symbol of its
/// world. This is the part of the corpus protocol that must hold before any
/// selection runs.
#[test]
fn the_frozen_corpus_labels_are_disjoint_and_resolve() {
    let corpus = corpus();
    let worlds = worlds();
    assert!(!corpus.tasks.is_empty());
    for task in &corpus.tasks {
        let relevant: BTreeSet<&str> = task.relevant.iter().map(String::as_str).collect();
        let excluded: BTreeSet<&str> = task.excluded.iter().map(String::as_str).collect();
        assert!(
            relevant.is_disjoint(&excluded),
            "task {} labels a symbol both relevant and excluded",
            task.id
        );
        assert!(
            task.min_recall > 0.0 && task.min_recall <= 1.0,
            "task {}",
            task.id
        );
        assert!(
            task.min_precision > 0.0 && task.min_precision <= 1.0,
            "task {}",
            task.id
        );
        let world = world_of(&task.world, &worlds);
        for key in task.relevant.iter().chain(&task.excluded) {
            let _ = id_of(world, &task.world, key);
        }
        if let Some(grant) = &task.seed {
            let _ = id_of(world, &task.world, &grant.symbol);
        }
    }
}

/// Baseline measured with the selections that existed before AFV-05: the
/// plain pack for locate tasks and `select_change` for edit/impact tasks.
/// Printed, not asserted against the frozen thresholds: the thresholds bind
/// the formal selection, and this baseline is the contrast it is read
/// against (`--nocapture` shows the table).
#[test]
fn baseline_selection_is_measured_against_the_frozen_labels() {
    let corpus = corpus();
    let worlds = worlds();
    for task in &corpus.tasks {
        let world = world_of(&task.world, &worlds);
        let (delivered, tokens) = if task.kind == "locate" {
            let pack = world.pack(&[], task.intent.as_deref(), None, MAX_TOKENS);
            (world.keys(&pack), pack.budget.used.tokens)
        } else {
            let grant = task.seed.as_ref().expect("edit/impact tasks name a seed");
            let seed = seed_of(world, &task.world, grant);
            let selected = select_change(&world.snapshot.graph, &seed, &[]);
            let service = world.service();
            let pack = service.pack_of(&selected.selection, 0, MAX_TOKENS);
            (
                pack.items
                    .iter()
                    .map(|item| world.key_of(&item.id))
                    .collect::<Vec<_>>(),
                pack.budget.used.tokens,
            )
        };
        let (recall, precision) = score(task, &delivered);
        eprintln!(
            "AFV05-BASELINE task={} kind={} recall={recall:.2} precision={precision:.2} \
             delivered={} tokens={tokens} budget_tokens={MAX_TOKENS} measure=utf8_upper_bound",
            task.id,
            task.kind,
            delivered.len()
        );
    }
}

/// The formal preparation measured against the same frozen labels and the
/// thresholds the corpus declared before the formal selection existed.
/// Base: `max_tokens = 1500` under `Utf8UpperBound` over rendered text;
/// JSON bytes are the exact serialized size; calls are agent-side.
#[test]
fn formal_preparation_meets_the_frozen_thresholds() {
    let corpus = corpus();
    let worlds = worlds();
    for task in &corpus.tasks {
        let world = world_of(&task.world, &worlds);
        let service = world.service();
        let formal = cognicode_core::application::context_pack::FormalRequest {
            revision: "afv05-corpus".to_string(),
            ..Default::default()
        };
        let context = if task.kind == "locate" {
            service.prepare_formal(&[], task.intent.as_deref(), &formal, MAX_TOKENS)
        } else {
            let grant = task.seed.as_ref().expect("edit/impact tasks name a seed");
            let seed = seed_of(world, &task.world, grant);
            service.prepare_formal_change(&seed, &[], &formal, MAX_TOKENS)
        };
        let delivered: Vec<String> = context
            .candidates
            .iter()
            .map(|candidate| world.key_of(&candidate.id))
            .filter(|key| {
                // `key_of` falls back to the raw id for symbols the world
                // did not register; candidates always come from the world.
                !key.contains(':')
            })
            .collect();
        let (recall, precision) = score(task, &delivered);
        eprintln!(
            "AFV05-FORMAL task={} kind={} recall={recall:.2} precision={precision:.2} \
             candidates={} preview_delivered={} calls={} text_tokens={} \
             text_measure={:?} json_bytes={} status={}",
            task.id,
            task.kind,
            context.candidates_total,
            context.preview.delivered,
            context.calls,
            context.text_budget.used.tokens,
            context.text_budget.used.kind,
            context.json_budget.tokens,
            context.status,
        );
        assert!(
            recall >= task.min_recall,
            "task {} recall {recall:.2} below frozen {} (delivered: {delivered:?})",
            task.id,
            task.min_recall
        );
        assert!(
            precision >= task.min_precision,
            "task {} precision {precision:.2} below frozen {} (delivered: {delivered:?})",
            task.id,
            task.min_precision
        );
        for excluded_key in &task.excluded {
            assert!(
                !delivered.contains(excluded_key),
                "task {} selected excluded `{excluded_key}`",
                task.id
            );
        }
        // Counts are complete over all pages and the rendered budget holds.
        assert_eq!(context.candidates_total, context.candidates.len());
        assert!(context.text_budget.used.tokens <= MAX_TOKENS);
        assert_eq!(context.calls, 1);
        assert!(context.json_budget.kind.is_exact());
    }
}
