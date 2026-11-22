//! The weights of the adaptive pack and the signal of proximity, measured
//! over real trees.
//!
//! ## The question
//!
//! The pack of an adaptive selection weighs four signals —the name, the
//! PageRank of the neighbourhood, the closeness to a seed and how many symbols
//! depend on the candidate— and the weights are declared per mode
//! ([`SelectionPolicy::for_mode`]). The evaluation that ships with the
//! product measures them over a small synthetic corpus and says so: it is
//! "small, synthetic and homogeneous on purpose". A number measured on a
//! corpus of that shape says nothing about a repository.
//!
//! This measurement answers the same question over real code: three subtrees
//! of this repository, eighteen requests written by hand against them, and
//! the ground truth of each request written by hand too. The corpus is
//! [`testdata/pack_weights/corpus.json`]; each label says what a reader of the
//! request needs and does not already have.
//!
//! ## What is compared
//!
//! Three arms per mode, and one ablation:
//!
//! - **IDF only**: the name alone, the graph never walked.
//! - **PPR only**: the walk alone, the name never weighed.
//! - **hybrid**: the policy of the mode.
//! - **hybrid - proximity**: the policy of the mode with the weight of the
//!   proximity set to zero.
//!
//! The proximity is measured two ways, because a weight that never decides
//! anything is decoration: how many delivered items enter by
//! `call_proximity`, and what the page looks like without the weight.
//!
//! ## The discipline of the numbers
//!
//! - Every number carries its denominator: the number of cases of the mode
//!   and the number of symbols the ground truth of each case holds.
//! - The measure of the budget is the exact tokenizer of the product
//!   ([`LexicalV1`]), at the default budget of 2000 tokens, so the items of
//!   a page are items and not bytes.
//! - The graph of each tree is built once and the arms are read over the
//!   same graph, so the only thing that changes between arms is the policy.
//! - A request whose anchor is refused, or whose mode is not the one of the
//!   corpus, is reported and never counted as a hit.
//!
//! ## Running it
//!
//! The measurement builds three graphs of real trees and reads hundreds of
//! packs, so it is not part of the suite: it is a command asked on purpose.
//!
//! ```text
//! cargo test -p cognicode-core --test it adaptive_pack_real_tree -- --ignored --nocapture
//! ```
//!
//! The corpus of another revision can be measured with the same harness by
//! naming it: `PACK_WEIGHTS_CORPUS=<file> cargo test -p cognicode-core
//! --test it adaptive_pack_real_tree -- --ignored --nocapture`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Deserialize;

use cognicode_core::application::context_pack::{
    Adaptive, ContextPack, ContextPackService, Expansion, LexicalV1, PackRequest, Purpose, Ranked,
    Relevance, SelectionPolicy, SelectionRequest, SnapshotView, SourceReader, Weights, WorkBudget,
};
use cognicode_core::application::graph_snapshot::{load_or_build_graph, source_digest};
use cognicode_core::application::services::analysis_service::AnalysisService;
use cognicode_core::infrastructure::graph::analytics::ranking_stats::RankingStats;
use cognicode_core::infrastructure::semantic::TreeSitterDeclarations;

/// The budget the pages are measured at: the default of the product, counted
/// with the exact tokenizer.
const BUDGET: u64 = 2000;

/// The corpus of the weights, in the repository.
const CORPUS: &str = "crates/cognicode-core/testdata/pack_weights/corpus.json";

// ---- the corpus -----------------------------------------------------------

/// What the corpus holds.
#[derive(Debug, Clone, Deserialize)]
struct Corpus {
    corpus_version: String,
    description: String,
    base_revision: String,
    trees: Vec<TreeSpec>,
    cases: Vec<CaseSpec>,
}

/// A tree the corpus measures over.
#[derive(Debug, Clone, Deserialize)]
struct TreeSpec {
    id: String,
    path: String,
    label: String,
}

/// One request of the corpus.
#[derive(Debug, Clone, Deserialize)]
struct CaseSpec {
    id: String,
    tree: String,
    mode: String,
    query: String,
    #[serde(default)]
    anchor: Option<String>,
    #[serde(default)]
    negative: bool,
    #[serde(default)]
    note: String,
    ground_truth: GroundTruth,
}

/// The symbols a request needs.
#[derive(Debug, Clone, Deserialize, Default)]
struct GroundTruth {
    #[serde(default)]
    symbols: Vec<TruthSymbol>,
}

/// One symbol of the truth.
#[derive(Debug, Clone, Deserialize)]
struct TruthSymbol {
    name: String,
    file: String,
}

// ---- the corpus, read -----------------------------------------------------

/// A case with its mode resolved.
struct Case {
    id: String,
    tree: String,
    mode: Purpose,
    query: String,
    anchor: Option<String>,
    negative: bool,
    note: String,
    relevant: Vec<(String, String)>,
}

/// Reads the corpus of `path`.
fn read_corpus(path: &Path) -> (Corpus, Vec<Case>) {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("the corpus {} is read: {error}", path.display()));
    let corpus: Corpus = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("the corpus {} is parsed: {error}", path.display()));
    let cases = corpus
        .cases
        .iter()
        .map(|spec| Case {
            id: spec.id.clone(),
            tree: spec.tree.clone(),
            mode: spec
                .mode
                .parse::<Purpose>()
                .unwrap_or_else(|error| panic!("the case {} names a mode: {error}", spec.id)),
            query: spec.query.clone(),
            anchor: spec.anchor.clone(),
            negative: spec.negative,
            note: spec.note.clone(),
            relevant: spec
                .ground_truth
                .symbols
                .iter()
                .map(|symbol| (symbol.name.clone(), symbol.file.clone()))
                .collect(),
        })
        .collect();
    (corpus, cases)
}

/// The root of this repository.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the root of the repository")
}

/// The corpus the harness measures: the one of this repository, unless
/// another one is named.
fn corpus_path() -> PathBuf {
    match std::env::var("PACK_WEIGHTS_CORPUS") {
        Ok(named) => PathBuf::from(named),
        Err(_) => repo_root().join(CORPUS),
    }
}

// ---- the tree, read -------------------------------------------------------

/// A real tree with the graph the product draws over it.
struct Tree {
    snapshot: SnapshotView,
    stats: Arc<RankingStats>,
}

/// The ranker of the product over the graph of the tree.
struct Idf<'a> {
    stats: &'a RankingStats,
}

impl Relevance for Idf<'_> {
    fn rank(&self, intent: &str, max: usize) -> Vec<Ranked> {
        self.stats
            .rank(intent, max)
            .into_iter()
            .map(|scored| Ranked {
                id: scored.symbol_id,
                score: scored.idf_score,
            })
            .collect()
    }
}

/// The sources of the tree, read from the root of the snapshot.
struct Sources<'a> {
    root: &'a Path,
}

impl SourceReader for Sources<'_> {
    fn read(&self, relative: &str) -> Result<Vec<u8>, String> {
        std::fs::read(self.root.join(relative)).map_err(|error| error.to_string())
    }
}

impl Tree {
    /// Builds the graph of the tree and freezes it.
    fn build(spec: &TreeSpec, root: &Path) -> Self {
        let directory = root.join(&spec.path);
        let service = AnalysisService::new();
        let loaded = load_or_build_graph(&service, &directory, None, None, false)
            .unwrap_or_else(|error| panic!("the graph of {} is built: {error}", spec.path));
        let manifest = loaded
            .manifest
            .as_ref()
            .unwrap_or_else(|| panic!("the graph of {} carries no manifest", spec.path));
        let snapshot = SnapshotView {
            graph: loaded.graph.clone(),
            digest: source_digest(manifest),
            graph_source: Some(spec.label.clone()),
            root: manifest.project_root.clone(),
            files: manifest
                .entries
                .iter()
                .map(|(path, entry)| {
                    (
                        path.to_string_lossy().replace('\\', "/"),
                        entry.content_hash.clone(),
                    )
                })
                .collect(),
        };
        let stats = Arc::new(RankingStats::build(&snapshot.graph));
        Tree { snapshot, stats }
    }

    /// Builds the pack of `request` over this tree.
    fn pack(&self, request: &PackRequest) -> ContextPack {
        let relevance = Idf { stats: &self.stats };
        let sources = Sources {
            root: &self.snapshot.root,
        };
        let measure = LexicalV1;
        let service = ContextPackService {
            snapshot: &self.snapshot,
            relevance: &relevance,
            sources: &sources,
            declarations: &TreeSitterDeclarations,
            measure: &measure,
            token_scope: "",
        };
        service
            .build(request)
            .unwrap_or_else(|error| panic!("the pack is built: {error}"))
    }
}

/// The trees of every corpus measured in this process, by corpus and tree.
type TreeCache = BTreeMap<(String, String), Arc<Tree>>;

/// The trees of the corpus, built once and shared by every test.
///
/// The graph of a real tree takes seconds to draw; building it again for
/// every test would make the measurement slower than it is informative.
fn trees(corpus: &Corpus, root: &Path, key: &str) -> BTreeMap<String, Arc<Tree>> {
    static CACHE: OnceLock<Mutex<TreeCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut cache = cache.lock().expect("the cache of the trees");
    corpus
        .trees
        .iter()
        .map(|spec| {
            let id = spec.id.clone();
            let tree = cache
                .entry((key.to_string(), id.clone()))
                .or_insert_with(|| Arc::new(Tree::build(spec, root)))
                .clone();
            (id, tree)
        })
        .collect()
}

// ---- the arms -------------------------------------------------------------

/// The name of an arm and the policy it measures.
struct Arm {
    name: &'static str,
    policy: SelectionPolicy,
}

/// The name alone: the graph is never walked.
fn idf_only(mode: Purpose) -> SelectionPolicy {
    let mut policy = SelectionPolicy::for_mode(mode);
    policy.weights = Weights::LEXICAL_ONLY;
    policy.expansion = Expansion::Never;
    policy.diversity = 0.0;
    policy.role_bonus = 0.0;
    policy
}

/// The walk alone: the name is never weighed.
fn ppr_only(mode: Purpose) -> SelectionPolicy {
    let mut policy = SelectionPolicy::for_mode(mode);
    policy.weights = Weights::PPR_ONLY;
    policy.expansion = Expansion::Always;
    policy.diversity = 0.0;
    policy.role_bonus = 0.0;
    policy
}

/// The policy of the mode without the weight of the proximity.
fn without_proximity(mode: Purpose) -> SelectionPolicy {
    let mut policy = SelectionPolicy::for_mode(mode);
    policy.weights.proximity = 0.0;
    policy
}

/// The arms of a mode.
fn arms(mode: Purpose) -> Vec<Arm> {
    vec![
        Arm {
            name: "IDF only",
            policy: idf_only(mode),
        },
        Arm {
            name: "PPR only",
            policy: ppr_only(mode),
        },
        Arm {
            name: "hybrid",
            policy: SelectionPolicy::for_mode(mode),
        },
        Arm {
            name: "hybrid - proximity",
            policy: without_proximity(mode),
        },
    ]
}

// ---- the measurement ------------------------------------------------------

/// What one case under one arm gave.
struct Outcome {
    /// The share of the truth the page carried.
    recall: f64,
    /// The share of the page that was of the truth.
    precision: f64,
    /// How many items the page delivered, the anchor apart.
    delivered: usize,
    /// How many items of the truth the page carried.
    hits: usize,
    /// How many symbols the truth of the case holds.
    relevant: usize,
    /// How many items of the page entered by each reason.
    reasons: BTreeMap<String, usize>,
    /// The items of the page, by name.
    items: Vec<String>,
    /// The anchor the request named.
    anchor: Option<String>,
    /// What the page cost.
    tokens: u64,
    /// Whether the page held its budget.
    within_budget: bool,
}

/// Measures one case under one arm.
fn measure(tree: &Tree, case: &Case, policy: &SelectionPolicy) -> Outcome {
    let request = PackRequest {
        selection: SelectionRequest {
            anchors: case.anchor.clone().into_iter().collect(),
            intent: Some(case.query.clone()),
            hot_paths: 0,
        },
        max_tokens: BUDGET,
        continuation: None,
        adaptive: Some(Adaptive {
            policy: policy.clone(),
            budget: WorkBudget::default(),
        }),
    };
    let pack = tree.pack(&request);
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut items: Vec<String> = Vec::new();
    let mut hits = 0usize;
    let mut delivered = 0usize;
    for item in &pack.items {
        *reasons.entry(item.reason.clone()).or_default() += 1;
        let named = case
            .anchor
            .as_ref()
            .is_some_and(|anchor| anchor == &item.name);
        if named {
            continue;
        }
        delivered += 1;
        items.push(item.name.clone());
        if case
            .relevant
            .iter()
            .any(|(name, file)| *name == item.name && *file == item.file)
        {
            hits += 1;
        }
    }
    let relevant = case.relevant.len();
    Outcome {
        recall: if relevant == 0 {
            0.0
        } else {
            hits as f64 / relevant as f64
        },
        precision: if delivered == 0 {
            0.0
        } else {
            hits as f64 / delivered as f64
        },
        delivered,
        hits,
        relevant,
        reasons,
        items,
        anchor: case.anchor.clone(),
        tokens: pack.budget.used.tokens,
        within_budget: pack.budget.used.tokens <= BUDGET,
    }
}

/// What a mode measured over its cases, per arm.
#[derive(Clone)]
struct ArmScore {
    recall: f64,
    precision: f64,
    delivered: f64,
    hits: f64,
    relevant: f64,
    tokens: f64,
    cases: usize,
    reasons: BTreeMap<String, usize>,
}

/// The measurement of every mode.
struct Report {
    corpus: Corpus,
    /// The score of every arm of every mode.
    scores: BTreeMap<(String, String), ArmScore>,
    /// The outcome of every case under every arm.
    outcomes: Vec<(String, String, String, Outcome)>,
    /// The cases whose anchor the pack refused.
    refused: Vec<String>,
    /// The negative cases: the ones whose correct answer is that the tree
    /// holds nothing about the request. They are not averaged with the rest:
    /// the truth of a negative case is empty.
    negatives: Vec<(String, usize)>,
}

impl Report {
    /// Measures the corpus.
    fn measure(corpus: &Corpus, cases: &[Case], trees: &BTreeMap<String, Arc<Tree>>) -> Self {
        let mut scores: BTreeMap<(String, String), ArmScore> = BTreeMap::new();
        let mut outcomes = Vec::new();
        let mut refused = Vec::new();
        let mut negatives = Vec::new();
        for mode in [Purpose::Diagnose, Purpose::Refactor, Purpose::Architecture] {
            let arms = arms(mode);
            for case in cases
                .iter()
                .filter(|case| case.mode == mode && !case.negative)
            {
                let tree = trees
                    .get(&case.tree)
                    .unwrap_or_else(|| panic!("the case {} names a tree", case.id));
                for arm in &arms {
                    let outcome = measure(tree, case, &arm.policy);
                    if case.anchor.is_some() && !outcome.reasons.contains_key("anchor") {
                        refused.push(format!("{}: the anchor did not resolve", case.id));
                    }
                    outcomes.push((
                        mode.code().to_string(),
                        arm.name.to_string(),
                        case.id.clone(),
                        outcome,
                    ));
                }
            }
        }
        let mut grouped: BTreeMap<(String, String), Vec<&Outcome>> = BTreeMap::new();
        for (mode, arm, _, outcome) in &outcomes {
            grouped
                .entry((mode.clone(), arm.clone()))
                .or_default()
                .push(outcome);
        }
        for ((mode, arm), outcomes) in grouped {
            let count = outcomes.len() as f64;
            let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
            for outcome in &outcomes {
                for (reason, count) in &outcome.reasons {
                    *reasons.entry(reason.clone()).or_default() += count;
                }
            }
            scores.insert(
                (mode, arm),
                ArmScore {
                    recall: outcomes.iter().map(|outcome| outcome.recall).sum::<f64>() / count,
                    precision: outcomes
                        .iter()
                        .map(|outcome| outcome.precision)
                        .sum::<f64>()
                        / count,
                    delivered: outcomes
                        .iter()
                        .map(|outcome| outcome.delivered as f64)
                        .sum::<f64>()
                        / count,
                    hits: outcomes
                        .iter()
                        .map(|outcome| outcome.hits as f64)
                        .sum::<f64>()
                        / count,
                    relevant: outcomes
                        .iter()
                        .map(|outcome| outcome.relevant as f64)
                        .sum::<f64>()
                        / count,
                    tokens: outcomes
                        .iter()
                        .map(|outcome| outcome.tokens as f64)
                        .sum::<f64>()
                        / count,
                    cases: outcomes.len(),
                    reasons,
                },
            );
        }
        for case in cases.iter().filter(|case| case.negative) {
            let tree = trees
                .get(&case.tree)
                .unwrap_or_else(|| panic!("the case {} names a tree", case.id));
            let outcome = measure(tree, case, &SelectionPolicy::for_mode(case.mode));
            negatives.push((case.id.clone(), outcome.delivered));
        }
        Report {
            corpus: corpus.clone(),
            scores,
            outcomes,
            refused,
            negatives,
        }
    }

    /// The score of an arm of a mode.
    fn score(&self, mode: &str, arm: &str) -> &ArmScore {
        self.scores
            .get(&(mode.to_string(), arm.to_string()))
            .unwrap_or_else(|| panic!("the mode {mode} has no arm {arm}"))
    }

    /// The table of the arms of every mode.
    fn table(&self) -> String {
        let mut out = String::new();
        if !self.negatives.is_empty() {
            let _ = writeln!(
                out,
                "== negative case(s): the truth is empty, so they are not averaged with the rest"
            );
            for (case, delivered) in &self.negatives {
                let _ = writeln!(out, "   {case:<28}{delivered} item(s) delivered");
            }
        }
        for mode in ["diagnose", "refactor", "architecture"] {
            if !self
                .outcomes
                .iter()
                .any(|(measured, _, _, _)| measured == mode)
            {
                continue;
            }
            let cases = self.score(mode, "hybrid").cases;
            let symbols: f64 = self
                .outcomes
                .iter()
                .filter(|(measured, _, _, _)| measured == mode)
                .map(|(_, _, _, outcome)| outcome.relevant as f64)
                .sum();
            let _ = writeln!(
                out,
                "== mode {mode}: {cases} case(s), {symbols} symbol(s) of truth, budget {BUDGET} token(s)"
            );
            let _ = writeln!(
                out,
                "{:<20}{:>8}{:>11}{:>10}{:>8}{:>7}{:>8}",
                "arm", "recall", "precision", "delivered", "tokens", "hits", "truth"
            );
            for arm in ["IDF only", "PPR only", "hybrid", "hybrid - proximity"] {
                let score = self.score(mode, arm);
                let _ = writeln!(
                    out,
                    "{:<20}{:>8.3}{:>11.3}{:>10.1}{:>8.0}{:>7.1}{:>8.1}",
                    arm,
                    score.recall,
                    score.precision,
                    score.delivered,
                    score.tokens,
                    score.hits,
                    score.relevant
                );
            }
            let hybrid = self.score(mode, "hybrid");
            let without = self.score(mode, "hybrid - proximity");
            let proximity = hybrid.reasons.get("call_proximity").copied().unwrap_or(0);
            let _ = writeln!(
                out,
                "   proximity: {proximity} item(s) of the pages entered by call_proximity; \
                 without the weight the recall moves {recall_delta:+.3} and the precision {precision_delta:+.3}",
                recall_delta = without.recall - hybrid.recall,
                precision_delta = without.precision - hybrid.precision,
            );
            let _ = writeln!(
                out,
                "   reasons of the hybrid arm: {}",
                hybrid
                    .reasons
                    .iter()
                    .map(|(reason, count)| format!("{reason}={count}"))
                    .collect::<Vec<String>>()
                    .join(" ")
            );
        }
        out
    }

    /// The table of every case under every arm.
    fn cases_table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{:<10}{:<28}{:<20}{:>8}{:>11}{:>10}{:>7}{:>7}",
            "mode", "case", "arm", "recall", "precision", "delivered", "hits", "truth"
        );
        for (mode, arm, case, outcome) in &self.outcomes {
            let _ = writeln!(
                out,
                "{mode:<10}{case:<28}{arm:<20}{:>8.3}{:>11.3}{:>10}{:>7}{:>7}",
                outcome.recall,
                outcome.precision,
                outcome.delivered,
                outcome.hits,
                outcome.relevant
            );
        }
        out
    }

    /// The items every page delivered, with the label of each case.
    fn items_table(&self, cases: &[Case]) -> String {
        let mut out = String::new();
        let notes: BTreeMap<&str, &str> = cases
            .iter()
            .map(|case| (case.id.as_str(), case.note.as_str()))
            .collect();
        for (mode, arm, case, outcome) in &self.outcomes {
            let _ = writeln!(
                out,
                "{mode:<10}{case:<28}{arm:<20}{}",
                outcome
                    .items
                    .iter()
                    .map(|name| format!("{name} "))
                    .collect::<String>()
            );
        }
        let _ = writeln!(out, "\n== the label of every case");
        for (case, note) in &notes {
            let _ = writeln!(out, "{case:<28}{note}");
        }
        out
    }
}

// ---- the tests ------------------------------------------------------------

/// The measurement of the corpus that ships with the repository.
fn measure_the_corpus() -> Report {
    let path = corpus_path();
    let (corpus, cases) = read_corpus(&path);
    let root = repo_root();
    let trees = trees(&corpus, &root, &path.to_string_lossy());
    Report::measure(&corpus, &cases, &trees)
}

/// The corpus is read and every case names a mode and a tree that exist.
#[test]
fn the_corpus_of_the_weights_is_read_and_holds_the_three_modes() {
    let path = corpus_path();
    let (corpus, cases) = read_corpus(&path);
    let in_repo = path == repo_root().join(CORPUS);

    assert!(!corpus.description.is_empty());
    assert_eq!(
        corpus.base_revision.len(),
        40,
        "the revision is named whole"
    );
    assert!(
        corpus.trees.len() >= 2,
        "the corpus is measured over at least two trees"
    );
    let modes: BTreeMap<&str, usize> = cases.iter().fold(BTreeMap::new(), |mut counted, case| {
        *counted.entry(case.mode.code()).or_default() += 1;
        counted
    });
    if in_repo {
        assert_eq!(corpus.corpus_version, "pack-weights-corpus/v1");
        for mode in ["diagnose", "refactor", "architecture"] {
            assert!(
                modes.get(mode).copied().unwrap_or(0) >= 2,
                "the mode {mode} holds at least two cases: {:?}",
                modes
            );
        }
    } else {
        assert!(
            !corpus.corpus_version.is_empty(),
            "the named corpus says which version it is"
        );
    }
    for case in &cases {
        assert!(
            corpus.trees.iter().any(|tree| tree.id == case.tree),
            "the case {} names a tree of the corpus",
            case.id
        );
        assert!(
            !case.query.is_empty(),
            "the case {} asks something",
            case.id
        );
        if !case.negative {
            assert!(
                !case.relevant.is_empty(),
                "the case {} holds a truth to measure",
                case.id
            );
        }
    }
}

/// The measurement of the real trees, with the table the report quotes.
///
/// It is not part of the suite: it builds three graphs of real trees and
/// reads hundreds of packs, and a measurement asked once belongs outside a
/// suite that runs on every change. The command is in the module header.
#[test]
#[ignore = "a measurement over real trees: it is a command asked on purpose"]
fn the_measurement_over_the_real_trees() {
    let report = measure_the_corpus();

    let path = corpus_path();
    let (_, cases) = read_corpus(&path);
    println!(
        "corpus {} of the revision {}",
        report.corpus.corpus_version, report.corpus.base_revision
    );
    println!("{}", report.table());
    println!("{}", report.cases_table());
    println!("{}", report.items_table(&cases));

    // Every arm answers every case of its mode: an arm that delivers
    // nothing measures nothing.
    for (mode, arm, case, outcome) in &report.outcomes {
        assert!(
            !outcome.items.is_empty(),
            "{mode} {arm} {case}: the page is empty"
        );
        assert!(
            outcome.anchor.is_none() || outcome.reasons.contains_key("anchor"),
            "{mode} {arm} {case}: the anchor did not resolve"
        );
        assert!(
            outcome.within_budget,
            "{mode} {arm} {case}: the page costs {} token(s) over the budget of {BUDGET}",
            outcome.tokens
        );
    }
    if path == repo_root().join(CORPUS) {
        assert!(
            report.refused.is_empty(),
            "no case of the corpus of this repository was refused: {:?}",
            report.refused
        );
    } else {
        println!(
            "the cases the named corpus anchors that did not resolve: {:?}",
            report.refused
        );
    }
}

/// The search of the weights of a mode over the real trees.
///
/// It trains on four requests of the mode and is checked on the two it
/// never saw, the way the evaluation of the synthetic corpus splits its
/// families. The question it answers is not "which weights win" but "does a
/// grid of weights win over the corpus at all": when the best on the train
/// does not win on the held-out, the corpus cannot sustain a search, and
/// the weights of the mode stay declared.
#[test]
#[ignore = "a search over real trees: it is a command asked on purpose"]
fn the_search_of_the_weights_over_the_real_trees() {
    let path = corpus_path();
    let (corpus, cases) = read_corpus(&path);
    let root = repo_root();
    let trees = trees(&corpus, &root, &path.to_string_lossy());
    let grid: [&[f64]; 3] = [&[0.0, 0.15, 0.30], &[0.0, 0.20, 0.40], &[0.0, 0.25, 0.40]];

    for mode in [Purpose::Refactor, Purpose::Architecture] {
        let of_mode: Vec<&Case> = cases
            .iter()
            .filter(|case| case.mode == mode && !case.negative)
            .collect();
        if of_mode.len() < 4 {
            println!(
                "the mode {} holds {} case(s): it cannot be searched",
                mode.code(),
                of_mode.len()
            );
            continue;
        }
        let (train, held_out) = of_mode.split_at(of_mode.len() - 2);
        let mut rows: Vec<(f64, Weights)> = Vec::new();
        for &lexical in grid[0] {
            for &ppr in grid[1] {
                for &impact in grid[2] {
                    let mut policy = SelectionPolicy::for_mode(mode);
                    policy.weights = Weights {
                        lexical,
                        ppr,
                        proximity: 0.0,
                        impact,
                    };
                    rows.push((mean_f1(train, &policy, &trees), policy.weights));
                }
            }
        }
        rows.sort_by(|left, right| right.0.total_cmp(&left.0));
        let default = SelectionPolicy::for_mode(mode);
        let default_train = mean_f1(train, &default, &trees);
        let default_held = mean_f1(held_out, &default, &trees);
        let tied = rows.iter().filter(|row| row.0 == rows[0].0).count();
        println!("== search of the mode {}", mode.code());
        println!(
            "   train: {} case(s), held-out: {} case(s), grid: {} polic(ies), \
             {tied} tied at the best train score",
            train.len(),
            held_out.len(),
            rows.len()
        );
        println!("   the declared weights: train {default_train:.3}  held-out {default_held:.3}");
        for (score, weights) in rows.iter().take(5) {
            let mut policy = default.clone();
            policy.weights = *weights;
            println!(
                "   lex {:.2} ppr {:.2} prox {:.2} imp {:.2}  train {score:.3}  held-out {:.3}",
                weights.lexical,
                weights.ppr,
                weights.proximity,
                weights.impact,
                mean_f1(held_out, &policy, &trees)
            );
        }
    }
}

/// The mean F1 of a policy over some cases.
fn mean_f1(cases: &[&Case], policy: &SelectionPolicy, trees: &BTreeMap<String, Arc<Tree>>) -> f64 {
    if cases.is_empty() {
        return 0.0;
    }
    let total: f64 = cases
        .iter()
        .map(|case| {
            let tree = trees
                .get(&case.tree)
                .unwrap_or_else(|| panic!("the case {} names a tree", case.id));
            let outcome = measure(tree, case, policy);
            if outcome.recall + outcome.precision == 0.0 {
                0.0
            } else {
                2.0 * outcome.recall * outcome.precision / (outcome.recall + outcome.precision)
            }
        })
        .sum();
    total / cases.len() as f64
}

/// The measurement is the same when it is taken again: the same snapshot,
/// the same policy and the same request give the same page.
#[test]
#[ignore = "a measurement over real trees: it is a command asked on purpose"]
fn the_measurement_over_the_real_trees_is_reproducible() {
    let path = corpus_path();
    let (corpus, cases) = read_corpus(&path);
    let root = repo_root();
    let trees = trees(&corpus, &root, &path.to_string_lossy());
    let case = cases
        .iter()
        .find(|case| case.mode == Purpose::Diagnose)
        .expect("the corpus holds a diagnose case");
    let tree = trees
        .get(&case.tree)
        .expect("the case names a tree of the corpus");
    for arm in arms(case.mode) {
        let first = measure(tree, case, &arm.policy);
        let second = measure(tree, case, &arm.policy);
        assert_eq!(
            (first.recall, first.precision, first.delivered, first.tokens),
            (
                second.recall,
                second.precision,
                second.delivered,
                second.tokens
            ),
            "{} {}",
            case.id,
            arm.name
        );
    }
}
