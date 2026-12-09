//! The filtered route and the async route build the same graph.
//!
//! The two routes are the two ways a consumer reaches the graph of a tree:
//! the filtered one, which answers synchronously and restricts the tree to
//! the directories the caller names, and the async one, which answers
//! without blocking the runtime. They used to carry the *same pipeline
//! written twice* — 142 of the 231 lines of the async route were, word for
//! word and in the same order, the lines of the filtered route — and a
//! pipeline written twice is a pipeline that answers twice.
//!
//! This file is the matrix R-10 asks for before a route is retired: it says
//! what the two routes answer about the same corpus, so the day the second
//! copy of the pipeline is gone, the answer it gave is still written down.
//!
//! The law it pins: **the same corpus, the same graph, the same report.**
//! Not "the same relations" — the same symbols, the same edges and the
//! same three coverages (the files the walk could not process, the
//! references it could not tie to a declaration, the relations the
//! repository refused). A consumer that gets a different graph depending
//! on which route it asked cannot compare its answer with anything.
//!
//! The corpus carries, on purpose, the three things the two routes could
//! have disagreed about: a file the graph does not analyse (a manifest), a
//! call that crosses a file boundary (a relation only one of the routes
//! could have tied), and a name that several declarations share (the case
//! where the order the files were read in reaches the answer).

use cognicode_core::application::services::analysis_service::AnalysisService;
use cognicode_core::domain::aggregates::call_graph::CallGraph;
use cognicode_core::domain::graph_report::{BuildReport, BuildStatus};
use std::path::Path;

/// A project with a call that crosses a file boundary, a name two
/// declarations share, and two files the graph does not analyse.
///
/// The manifest and the readme are the point of the corpus: they are
/// walked, they are not sources, and a route that counts them in the
/// denominator of the coverage publishes a percentage that belongs to a
/// different question.
fn corpus(root: &Path) {
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .expect("write manifest");
    std::fs::write(root.join("README.md"), "# Fixture\n\nUn proyecto normal.\n")
        .expect("write readme");
    std::fs::write(
        root.join("src").join("main.rs"),
        "mod inside;\nmod other;\n\
         fn main() { inside::inside_fn(); other::handler(); }\n",
    )
    .expect("write main");
    std::fs::write(
        root.join("src").join("inside.rs"),
        "pub fn inside_fn() -> u32 { 1 }\n",
    )
    .expect("write inside");
    // The same name in two files: the index keeps the candidates in the
    // order it received them, so the order the files are folded in
    // reaches the answer.
    std::fs::write(
        root.join("src").join("other.rs"),
        "pub fn handler() -> u32 { 2 }\n",
    )
    .expect("write other");
    std::fs::write(
        root.join("src").join("ambiguous.rs"),
        "pub fn handler() -> u32 { 3 }\n",
    )
    .expect("write ambiguous");
    std::fs::write(
        root.join("src").join("caller.rs"),
        "pub fn calls_the_ambiguous_one() -> u32 { crate::other::handler() }\n",
    )
    .expect("write caller");
}

/// The symbols of a graph, as a sorted list.
///
/// Sorted, because the order the graph reports its symbols in is not part
/// of the answer: what has to be the same is which symbols there are.
fn symbols_of(graph: &CallGraph) -> Vec<String> {
    let mut out: Vec<String> = graph
        .symbols()
        .map(|symbol| {
            format!(
                "{}|{}|{}|{:?}",
                symbol.name(),
                symbol.location().file(),
                symbol.location().line(),
                symbol.kind()
            )
        })
        .collect();
    out.sort();
    out
}

/// The relations of a graph, as a sorted list.
fn relations_of(graph: &CallGraph) -> Vec<String> {
    let mut out: Vec<String> = graph
        .all_dependencies()
        .map(|(source, target, kind)| format!("{source} -> {target} ({kind:?})"))
        .collect();
    out.sort();
    out
}

/// The three coverages of a report, as sorted lists of lines.
///
/// Sorted because the order the files were read in is the machine's, not
/// the project's: the two routes read the files in parallel and the order
/// their failures arrive in is not the same. What has to be the same is
/// WHICH files were left out, not the order they were found in.
fn coverages_of(report: &BuildReport) -> Vec<String> {
    match &report.status {
        BuildStatus::Complete => vec!["complete".to_string()],
        BuildStatus::Partial {
            skipped,
            pending,
            rejected,
        } => {
            let mut out: Vec<String> = Vec::new();
            for file in skipped {
                out.push(format!("skipped|{}|{}", file.path, file.reason.kind()));
            }
            for reference in pending {
                out.push(format!(
                    "pending|{}|{}|{}|{:?}",
                    reference.origin_file, reference.source, reference.target, reference.class
                ));
            }
            for relation in rejected {
                out.push(format!(
                    "rejected|{}|{}|{}|{}",
                    relation.source, relation.target, relation.kind, relation.reason
                ));
            }
            out.sort();
            out
        }
    }
}

/// What a route answered.
struct Answer {
    name: &'static str,
    report: BuildReport,
}

impl Answer {
    fn symbols(&self) -> Vec<String> {
        symbols_of(&self.report.graph)
    }

    fn relations(&self) -> Vec<String> {
        relations_of(&self.report.graph)
    }

    fn coverages(&self) -> Vec<String> {
        coverages_of(&self.report)
    }
}

/// The two routes, each with a service of its own, over the same root.
async fn answer_from_both(root: &Path) -> Vec<Answer> {
    let filtered = {
        let service = AnalysisService::new();
        let report = service
            .build_project_graph_filtered(root, &[root])
            .expect("the filtered graph builds");
        Answer {
            name: "filtered",
            report,
        }
    };

    let asynchronous = {
        let service = AnalysisService::new();
        service
            .build_project_graph_async(root)
            .await
            .expect("the async graph builds");
        let report = service
            .get_last_build_report()
            .expect("the async route publishes its report");
        Answer {
            name: "async",
            report,
        }
    };

    vec![filtered, asynchronous]
}

/// The symbols are the answer the consumer asked for. Two routes that
/// report different symbols are two graphs.
#[tokio::test]
async fn the_two_routes_report_the_same_symbols() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("project");
    corpus(&root);

    let answers = answer_from_both(&root).await;
    let filtered = answers[0].symbols();
    let asynchronous = answers[1].symbols();

    assert!(
        !filtered.is_empty(),
        "the corpus declares symbols and the filtered route did not report \
         any: a test that compares empty answers proves nothing"
    );
    assert_eq!(
        filtered, asynchronous,
        "the {} route and the {} route reported different symbols \
         for the same tree: {filtered:?} vs {asynchronous:?}",
        answers[0].name, answers[1].name
    );
}

/// The relations are the answer the consumer asked for. Two routes that
/// report different relations are two graphs.
#[tokio::test]
async fn the_two_routes_report_the_same_relations() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("project");
    corpus(&root);

    let answers = answer_from_both(&root).await;
    let filtered = answers[0].relations();
    let asynchronous = answers[1].relations();

    assert!(
        !filtered.is_empty(),
        "the corpus declares a call and the filtered route did not report \
         it: {filtered:?} — a test that compares empty answers proves nothing"
    );
    assert_eq!(
        filtered, asynchronous,
        "the {} route and the {} route reported different relations \
         for the same tree: {filtered:?} vs {asynchronous:?}",
        answers[0].name, answers[1].name
    );
}

/// The report is what the build says about what it could not cover. Two
/// routes that report different holes are two coverages.
#[tokio::test]
async fn the_two_routes_report_the_same_coverage() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("project");
    corpus(&root);

    let answers = answer_from_both(&root).await;
    let filtered = answers[0].coverages();
    let asynchronous = answers[1].coverages();

    assert_eq!(
        filtered, asynchronous,
        "the {} route and the {} route reported different coverage \
         for the same tree: {filtered:?} vs {asynchronous:?}",
        answers[0].name, answers[1].name
    );
}
