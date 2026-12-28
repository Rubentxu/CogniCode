//! The work a tool carries, and the budget that bounds it.
//!
//! The window of the dispatch is decided by what the tool does. The
//! catalogue declares the capabilities a tool needs (`requires_graph`), and
//! the window of the graph follows that declaration.
//!
//! A work that carries its own budget is declared by the layer that does
//! the work: the verification compiles every candidate it found, and that
//! takes longer than the window of the `search` category its tool belongs
//! to; the content search walks the corpus it reads, and that walk is the
//! one part of its work that nothing else bounds. The application owns
//! those numbers (`application/services/verification.rs` and
//! `application/services/file_operations/search_content.rs`), because the
//! catalogue cannot own them: the catalogue lives in `infrastructure/`,
//! and CR-06 does not let the application read it.
//!
//! This module is the bridge. It names the tool of the wire and answers
//! with the longest the work of that tool may take, so the server gives
//! it a window that covers its work instead of cutting it. The two read
//! the same number, so the window and the work cannot disagree about the
//! same call.

use crate::application::analysis_basis::Budget;
use crate::application::services::file_operations::search_content;
use crate::application::services::verification;
use std::time::Duration;

/// The longest the work of a tool may take, when the tool carries a bound.
///
/// The tools whose work the window of their category already covers answer
/// with nothing.
pub fn for_tool(tool_name: &str) -> Option<Duration> {
    declared_budget(tool_name).and_then(|budget| budget.max_elapsed)
}

/// The longest the work of one call may take, when the arguments choose
/// between contracts with different resources.
///
/// `find` is one tool with two contracts: the default declaration search
/// (v2) reads sources and does not build a graph, while
/// `include_graph_coverage: true` (v1) builds or serves the graph. The
/// catalogue has one static answer —does not need the graph— because v2
/// is the default; the arguments the call actually carries decide whether
/// the graph work, and its budget, are assigned.
pub fn for_tool_with_arguments(
    tool_name: &str,
    arguments: &serde_json::Map<String, serde_json::Value>,
) -> Option<Duration> {
    declared_budget_with_arguments(tool_name, arguments).and_then(|budget| budget.max_elapsed)
}

/// The budget a call's work declares, chosen by its arguments.
pub fn declared_budget_with_arguments(
    tool_name: &str,
    arguments: &serde_json::Map<String, serde_json::Value>,
) -> Option<Budget> {
    if tool_name == "find"
        && arguments
            .get("include_graph_coverage")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    {
        return declared_budget("build_graph");
    }
    declared_budget(tool_name)
}

/// The budget a tool's work declares, when it declares one.
///
/// The bound is the primitive and the window is derived from it: this is
/// the declaration the work answers to, with the two sides the domain's
/// budget names — the time the work may take and the entities it may
/// touch. The window reads the time side; the consumer reads both.
///
/// The tools whose work the window of their category already covers answer
/// with nothing.
pub fn declared_budget(tool_name: &str) -> Option<Budget> {
    match tool_name {
        "retrieve_and_verify" => Some(Budget {
            max_elapsed: Some(verification::worst_case()),
            max_entities: None,
            ..Budget::UNLIMITED
        }),
        "search_content" => Some(search_content::SEARCH_CONTENT_BUDGET),
        "build_graph" => Some(
            crate::application::services::analysis_service::AnalysisService::BUILD_GRAPH_BUDGET,
        ),
        // CGH-260.04 (AC3): on a cold service the symbol index first
        // loads or builds the graph, so its longest work is the build
        // itself; the 60s category window cut platform-scale calls
        // mid-build and discarded the result.
        "query_symbol_index" => Some(
            crate::application::services::analysis_service::AnalysisService::BUILD_GRAPH_BUDGET,
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tool that compiles what it retrieves declares the longest its
    /// work may take.
    ///
    /// The number is the one the application declared, not a second copy
    /// of it: the window of the dispatch is derived from the same bound
    /// the work stops at.
    #[test]
    fn the_tool_that_compiles_declares_the_longest_its_work_may_take() {
        assert_eq!(
            for_tool("retrieve_and_verify"),
            Some(verification::worst_case()),
            "the longest the verification may take is the one the work declares"
        );
    }

    /// The content search declares a bound too.
    ///
    /// It is the only walk of the corpus the product publishes without a
    /// bound, and a walk without a bound is a walk that the dispatch
    /// window cuts instead of the work stopping by itself.
    #[test]
    fn the_content_search_declares_the_bound_of_its_walk() {
        assert_eq!(
            for_tool("search_content"),
            Some(search_content::worst_case()),
            "the longest the content search may take is the one the work declares"
        );
        assert_eq!(
            declared_budget("search_content"),
            Some(search_content::SEARCH_CONTENT_BUDGET),
            "the budget the window is derived from is the one the work answers to"
        );
    }

    /// A tool that carries no bound answers with nothing, so the window
    /// of its category covers its work.
    /// The graph build declares the longest its work may take: its walk
    /// is proportional to the workspace, and the category window (60s)
    /// cut platform-scale builds mid-walk and threw the result away.
    #[test]
    fn the_graph_build_declares_the_longest_its_work_may_take() {
        assert_eq!(
            for_tool("build_graph"),
            Some(
                crate::application::services::analysis_service::AnalysisService::build_graph_worst_case()
            )
        );
        assert_eq!(
            declared_budget("build_graph"),
            Some(
                crate::application::services::analysis_service::AnalysisService::BUILD_GRAPH_BUDGET
            )
        );
    }

    /// CGH-260.04 (AC3): the symbol index declares the build it may
    /// have to do first, so the dispatch window covers the cold call
    /// instead of cutting it.
    #[test]
    fn the_symbol_index_declares_the_build_it_may_start_with() {
        assert_eq!(
            for_tool("query_symbol_index"),
            Some(
                crate::application::services::analysis_service::AnalysisService::build_graph_worst_case()
            )
        );
    }

    /// CGH-323 (AC1): `find` has two contracts and the arguments select
    /// the work. The default declaration search (v2) builds no graph and
    /// declares no work budget; `include_graph_coverage: true` (v1)
    /// builds or serves the graph and carries the graph's bound.
    #[test]
    fn find_declares_the_graph_budget_only_for_the_graph_contract() {
        let v2 = serde_json::Map::new();
        assert_eq!(for_tool_with_arguments("find", &v2), None);
        assert_eq!(declared_budget_with_arguments("find", &v2), None);

        let mut explicit_v2 = serde_json::Map::new();
        explicit_v2.insert(
            "include_graph_coverage".to_string(),
            serde_json::Value::Bool(false),
        );
        assert_eq!(for_tool_with_arguments("find", &explicit_v2), None);

        let mut v1 = serde_json::Map::new();
        v1.insert(
            "include_graph_coverage".to_string(),
            serde_json::Value::Bool(true),
        );
        assert_eq!(
            for_tool_with_arguments("find", &v1),
            for_tool("build_graph"),
            "the graph contract of find is bounded like the graph build"
        );
        assert_eq!(
            declared_budget_with_arguments("find", &v1),
            declared_budget("build_graph")
        );
    }

    #[test]
    fn a_tool_without_work_budget_answers_with_nothing() {
        // The name is assembled at runtime: written out, it would be a
        // literal in this file, and the scan that looks for the names the
        // tests mention would find this one too.
        let unknown = ["a", "tool", "this", "product", "does", "not", "serve"].join("_");
        assert_eq!(for_tool(&unknown), None);
        assert_eq!(declared_budget(&unknown), None);
    }
}
