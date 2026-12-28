//! MCP Tool Schemas for CogniCode Interface Layer
//!
//! This module defines all input/output schemas for MCP tools following
//! the JSON-RPC 2.0 specification.

use serde::{Deserialize, Serialize};

use crate::application::dto::ReadMode;
use crate::application::reparse_cost::ReparseCost;
use crate::domain::value_objects::MermaidFormat;
use crate::domain::value_objects::NameComparison;
use crate::interface::symbol_identity::Precision;

pub use crate::schemas::view_descriptor::ViewDescriptor;

// Re-export types from dto for MCP protocol use
// These types are shared between MCP schemas and application DTOs
// They are defined in dto/common.rs with proper serde for camelCase MCP serialization
pub use crate::application::dto::AnalysisMetadata;
pub use crate::application::dto::ChangeEntry;
pub use crate::application::dto::ContentMatch;
pub use crate::application::dto::CycleInfo;
pub use crate::application::dto::EditValidation;
pub use crate::application::dto::FileEdit;
pub use crate::application::dto::FileEntry;
pub use crate::application::dto::FileMetadata;
pub use crate::application::dto::ListFilesResult;
pub use crate::application::dto::ModuleDependency;
pub use crate::application::dto::ModuleDependencyGraph;
pub use crate::application::dto::OverviewDetail;
pub use crate::application::dto::OverviewMeta;
pub use crate::application::dto::RiskLevel;
pub use crate::application::dto::SourceLocation;
pub use crate::application::dto::SyntaxIssue;
pub use crate::application::dto::ValidationResult;
pub use crate::application::dto::ViolationInfo;

/// Default depth for call hierarchy traversal
fn default_depth() -> u8 {
    1
}

/// Default value for include_external
fn default_false() -> bool {
    false
}

/// Default value for include_declaration
fn default_true() -> bool {
    true
}

/// Default value for compressed
fn default_compressed() -> bool {
    false
}

// ============================================================================
// Call Hierarchy
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GetCallHierarchyInput {
    /// Fully qualified name (e.g., 'module::function' or 'Class.method')
    pub symbol_name: String,

    /// Direction: incoming (who calls this) or outgoing (what this calls)
    #[serde(rename = "direction")]
    pub direction: CallDirection,

    /// Depth of traversal (default: 1, max: 10)
    #[serde(default = "default_depth")]
    pub depth: u8,

    /// Include external dependencies (crates/packages)
    #[serde(default = "default_false")]
    pub include_external: bool,

    /// Return compressed natural language summary instead of JSON (default: false)
    #[serde(default = "default_compressed")]
    pub compressed: bool,

    /// Page size for the published calls (default: 200, maximum: 1000).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Signed cursor from a previous page's `budget.page`.
    #[serde(default)]
    pub continuation_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CallDirection {
    Incoming,
    Outgoing,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetCallHierarchyOutput {
    pub symbol: String,
    pub calls: Vec<CallEntry>,
    pub metadata: AnalysisMetadata,
    /// B4.W1 — minimum provenance tier the tool's edges are guaranteed to carry.
    pub precision: Precision,
    /// B4.W1 — provider that produced the result.
    pub provider: String,
    /// What the graph the answer was computed from covers.
    ///
    /// The calls are what the graph holds. Over a graph that does not
    /// cover the whole tree, that is not what the tree holds, and a
    /// reader that is not told so reads an empty list as a finding.
    pub coverage: crate::interface::coverage::CoverageInfo,
    /// What this page left out and the signed cursor that resumes it.
    pub budget: crate::interface::hateoas::Budget,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_continuation_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallEntry {
    pub symbol: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub confidence: f32,
    /// The stable identity of the graph edge behind this call, minted
    /// by `CallGraph::relation_id`: the same id `build_graph` publishes
    /// for that edge.
    pub relation_id: String,
}

// ============================================================================
// File Symbols
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GetFileSymbolsInput {
    /// Path to the source file
    pub file_path: String,

    /// Return compressed natural language summary instead of JSON (default: false)
    #[serde(default = "default_compressed")]
    pub compressed: bool,

    /// If true, group symbols by nesting (parent→children tree). If false, flat list (default: false)
    #[serde(default)]
    pub hierarchical: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetFileSymbolsOutput {
    pub file_path: String,
    pub symbols: Vec<SymbolInfo>,
    /// Hierarchical symbols tree (when `hierarchical` is true). Empty when `hierarchical` is false.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub hierarchical_symbols: Vec<HierarchicalSymbolInfo>,
    /// B4.W1 — minimum provenance tier the tool's edges are guaranteed
    /// to carry. One of `lsp`, `ast-heuristic`, `index`. Required.
    pub precision: Precision,
    /// B4.W1 — provider that produced the result. Required so consumers
    /// can tell apart an LSP-backed result from an AST heuristic.
    pub provider: String,
}

/// Hierarchical symbol info with children for tree representation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HierarchicalSymbolInfo {
    pub name: String,
    pub kind: SymbolKind,
    pub location: SourceLocation,
    pub signature: Option<String>,
    pub children: Vec<HierarchicalSymbolInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolInfo {
    pub name: String,
    pub kind: SymbolKind,
    pub location: SourceLocation,
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Module,
    Class,
    Struct,
    Enum,
    Trait,
    Function,
    Method,
    Field,
    Variable,
    Constant,
    Constructor,
    Interface,
    TypeAlias,
    Parameter,
    /// A declaration of infrastructure: a Terraform resource, an Ansible
    /// play. It is not a symbol of programming, and the transport says so
    /// instead of naming it a function.
    Declaration,
}

// ============================================================================
// Get All Symbols
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
pub struct GetAllSymbolsInput {
    /// Maximum number of symbols to return (default: 100)
    #[serde(default)]
    pub limit: Option<usize>,

    /// Offset from which to start returning symbols (default: 0)
    #[serde(default)]
    pub offset: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetAllSymbolsOutput {
    pub symbols: Vec<SymbolInfo>,
    pub total: usize,
    pub has_more: bool,
}

// ============================================================================
// Find Usages
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FindUsagesInput {
    /// Symbol to search
    pub symbol_name: String,

    /// Include definition (default: true)
    #[serde(default = "default_true")]
    pub include_declaration: bool,

    /// Number of surrounding source lines to include per usage (default: none)
    #[serde(default)]
    pub context_lines: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FindUsagesOutput {
    pub symbol: String,
    pub usages: Vec<UsageEntry>,
    pub total: usize,
    /// B4.W1 — minimum provenance tier the tool's edges are guaranteed to carry.
    pub precision: Precision,
    /// B4.W1 — provider that produced the result.
    pub provider: String,
    /// What the search covered.
    ///
    /// A file the search could not read has no usages to list, and a list
    /// that says nothing about it reads as a list over the whole tree. The
    /// word and the files come from the search that ran. A payload written
    /// before this field existed reads as "unknown", never as "complete".
    #[serde(default = "crate::interface::coverage::CoverageInfo::unmeasured")]
    pub coverage: crate::interface::coverage::CoverageInfo,
    /// How many files of the tree the search did not read because its
    /// budget stopped it.
    ///
    /// `None` when the search read the whole tree. The count is what
    /// turns "the answer is partial" into "the answer is about this
    /// much of the tree".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<usize>,
    /// Why the search stopped before the end of the tree.
    ///
    /// `None` when the search read the whole tree. The reason names the
    /// bound that was reached, so a consumer can tell a tree that was
    /// too big from a machine that was too slow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncation_reason: Option<String>,
}

impl FindUsagesOutput {
    /// The answer of the usage search, in the shape the wire carries.
    ///
    /// The CLI and the MCP ask the same question about the same tree, so
    /// they build the answer the same way: one constructor, one meaning. A
    /// field that one of them filled and the other left empty is an
    /// answer that depends on who asked.
    pub fn of_search(
        symbol: String,
        search: crate::application::services::usage_search::UsageSearch,
    ) -> Self {
        let total = search.usages.len();
        let usages = search
            .usages
            .into_iter()
            .map(|u| UsageEntry {
                file: u.file,
                line: u.line,
                column: u.column,
                context: u.context,
                is_definition: u.is_definition,
                surrounding_lines: u.context_lines.map(|c| ContextLines {
                    before: c.before,
                    current: c.current,
                    after: c.after,
                }),
            })
            .collect();
        Self {
            symbol,
            usages,
            total,
            // Navigation shape: the floor is `ast-heuristic` and the
            // provider is the symbol index.
            precision: crate::interface::symbol_identity::precision_floor_for_tool("find_usages"),
            provider: crate::interface::symbol_identity::default_provider_for_tool("find_usages")
                .to_string(),
            coverage: crate::interface::coverage::CoverageInfo::of(&search.coverage),
            // What the search did not reach, and why: the consumer reads
            // the answer and this together, because an answer about a part
            // of the tree that reads as an answer about the whole tree is
            // the lie this product does not tell.
            omitted: search.omitted,
            truncation_reason: search.truncation_reason,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageEntry {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub context: String,
    pub is_definition: bool,
    /// Surrounding source lines (populated when context_lines > 0 in input)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surrounding_lines: Option<ContextLines>,
}

// ============================================================================
// Structural Search
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
pub struct StructuralSearchInput {
    pub pattern_type: PatternType,
    pub query: String,
    pub path: Option<String>,
    #[serde(default = "default_depth")]
    pub depth: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternType {
    FunctionCall,
    TypeDefinition,
    ImportStatement,
    Annotation,
    Custom,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StructuralSearchOutput {
    pub pattern: String,
    pub matches: Vec<MatchEntry>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchEntry {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub matched_text: String,
    pub context: String,
}

// ============================================================================
// Analyze Impact
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AnalyzeImpactInput {
    /// Symbol to analyze
    pub symbol_name: String,

    /// Return compressed natural language summary instead of JSON (default: false)
    #[serde(default = "default_compressed")]
    pub compressed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AnalyzeImpactOutput {
    pub symbol: String,
    pub impacted_files: Vec<String>,
    pub impacted_symbols: Vec<String>,
    pub risk_level: RiskLevel,
    pub summary: String,
    /// The tests the change reaches, and the command that runs each one.
    ///
    /// Empty when no test reaches the change, and empty is the truth then.
    pub affected_tests: Vec<crate::application::dto::AffectedTest>,
    /// What the graph the answer was computed from covers.
    ///
    /// The counts are what the graph holds. Over a graph that does not
    /// cover the whole tree, that is not what the tree holds, and a
    /// reader that is not told so reads a zero as a finding.
    pub coverage: crate::interface::coverage::CoverageInfo,
}

impl AnalyzeImpactOutput {
    /// The impact answer, as the consumer reads it.
    ///
    /// The answer is built here and not in the handler: the handler knows
    /// what to ask, and this is the shape the consumer reads. The counts
    /// in the summary are the ones the GRAPH holds — over a graph that
    /// does not cover the whole tree, that is not what the tree holds, and
    /// a summary that says "0 symbols would be affected" without saying so
    /// is a finding the product did not make.
    pub fn of(
        impact: crate::application::services::impact_of::ImpactOf,
        symbol: String,
        auto_note: &str,
        coverage_note: &str,
        coverage: crate::interface::coverage::CoverageInfo,
        elapsed_ms: u128,
    ) -> Self {
        let symbols_count = impact.symbols.len();
        let files_count = impact.files.len();
        Self {
            symbol,
            impacted_files: impact.files,
            impacted_symbols: impact.symbols,
            risk_level: impact.risk,
            summary: format!(
                "{}{}Impact analysis completed in {}ms. {} symbols across {} files would be affected.",
                auto_note, coverage_note, elapsed_ms, symbols_count, files_count
            ),
            affected_tests: impact.affected_tests,
            coverage,
        }
    }
}

// ============================================================================
// Check Architecture
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CheckArchitectureInput {
    /// Optional scope to filter analysis (e.g., module name)
    pub scope: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CheckArchitectureOutput {
    pub cycles: Vec<CycleInfo>,
    pub violations: Vec<ViolationInfo>,
    pub score: f32,
    pub summary: String,
}

// ============================================================================
// Safe Refactor
// ============================================================================

/// Read-only refactor request.
///
/// `deny_unknown_fields` is the AAT-B5-03 guarantee, and it is load-bearing:
/// this is the *preview* input, the one that crosses the read-only MCP
/// boundary, and `apply` takes its `AuthorizationToken` over a separate
/// channel. Without it, serde silently drops an `authorization_token` field
/// a caller sent — the preview would accept a write-authority field and
/// ignore it, and the caller would believe it had done something.
///
/// The test that pins this (`b5_w3_apply_with_authority::
/// read_only_mcp_tool_cannot_acquire_write_authority`) was written before the
/// attribute was here. It never reported the gap because it lives in
/// `core-unrestricted-evidence-kernel`, which had never completed a run.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SafeRefactorInput {
    /// Refactor action
    pub action: RefactorAction,
    /// Target symbol name
    pub target: String,
    /// Action-specific parameters
    pub params: Option<serde_json::Value>,
}

pub use crate::application::dto::RefactorAction;

/// `composite_impact_query` input, in the shape the catalogue published.
///
/// The name is retired from the advertised surface; the shape stays
/// because the name stays callable, and a caller that still sends
/// `qualified_name` must not get a deserialisation error for it.
///
/// `deny_unknown_fields` on purpose: a typo'd argument must be an error the
/// caller sees, not a field silently dropped into a query that then answers
/// "no findings" — which is exactly the shape of a false negative.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeImpactQueryInput {
    pub qualified_name: String,
    #[serde(default)]
    pub file_path: Option<String>,
}

/// `safe_refactor_preview` input, in the shape the catalogue publishes.
///
/// `plan_path` and `plan_json` are alternatives (the catalogue's `oneOf`), so
/// exactly one has to arrive. Resolving which one is a precondition, not a
/// default: silently preferring one would mean a caller who sent the other got
/// a preview of the wrong thing.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SafeRefactorPreviewInput {
    /// Absolute path to a RefactorPlan JSON file.
    #[serde(default)]
    pub plan_path: Option<String>,
    /// Inline RefactorPlan JSON (alternative to plan_path).
    #[serde(default)]
    pub plan_json: Option<String>,
}

pub use crate::application::dto::SafeRefactorStatus;

#[derive(Debug, Serialize, Deserialize)]
pub struct SafeRefactorOutput {
    pub action: RefactorAction,
    pub success: bool,
    pub changes: Vec<ChangeEntry>,
    pub validation_result: ValidationResult,
    pub error_message: Option<String>,
    /// Outcome discriminator (CGH-232). Additive and compatible: a
    /// consumer from before this field ignores it and reads
    /// `success`/`is_valid`/`error_message`, which carry the same
    /// verdict (`success`/`is_valid` are true only for a real preview
    /// or an acknowledged no-op; filler is never published as valid).
    /// A payload without the field deserialises as `Failed`.
    #[serde(default)]
    pub status: SafeRefactorStatus,
}

// ============================================================================
// Validate Syntax
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
pub struct ValidateSyntaxInput {
    pub file_path: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ValidateSyntaxOutput {
    pub file_path: String,
    pub is_valid: bool,
    pub errors: Vec<SyntaxIssue>,
    pub warnings: Vec<SyntaxWarning>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyntaxWarning {
    pub line: u32,
    pub column: u32,
    pub message: String,
    pub severity: String,
}

// ============================================================================
// Get Complexity
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GetComplexityInput {
    /// Path to source file
    pub file_path: String,
    /// Optional specific function
    pub function_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetComplexityOutput {
    pub file_path: String,
    pub complexity: ComplexityMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComplexityMetrics {
    pub cyclomatic: u32,
    pub cognitive: u32,
    pub lines_of_code: u32,
    pub parameter_count: u32,
    pub nesting_depth: u32,
    pub function_name: Option<String>,
}

// ============================================================================
// Get Entry Points
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GetEntryPointsInput {
    /// Answer with counts by kind instead of the list (default: false).
    /// The total still describes the filtered set; the list comes back
    /// empty and `summary` carries the counts.
    #[serde(default = "default_compressed")]
    pub compressed: bool,
    /// Keep only these symbol kinds, by display name (e.g. "function",
    /// "variable"). Unknown names are refused, not ignored.
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    /// Keep only symbols whose name contains this text (case-insensitive).
    #[serde(default)]
    pub name_contains: Option<String>,
    /// Keep only symbols whose file path contains this text.
    #[serde(default)]
    pub path_contains: Option<String>,
    /// Keep only callable roots (function, method, constructor).
    /// Default: true, so an unfiltered answer holds executable roots
    /// only. Pass false for every root, whatever its kind.
    #[serde(default)]
    pub executable_only: Option<bool>,
    /// Include roots under `.worktrees/`, `testdata/` or `fixtures/`
    /// paths. Default: false — they are excluded unless named.
    #[serde(default)]
    pub include_non_production: Option<bool>,
    /// Page size for the published entry points (default: 200, maximum: 1000
    /// — the agreed bounds `handlers::DEFAULT_PAGE_SIZE`/`MAX_PAGE_SIZE`).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Signed cursor from a previous page's `budget.page`.
    #[serde(default)]
    pub continuation_token: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetEntryPointsOutput {
    pub entry_points: Vec<SymbolInfo>,
    pub total: usize,
    pub metadata: AnalysisMetadata,
    /// One-line counts summary, present when `compressed` was requested
    /// (the list is then empty and `budget.omitted` is the total).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// What this page left out and the signed cursor that resumes it.
    pub budget: crate::interface::hateoas::Budget,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_continuation_token: Option<String>,
}

// ============================================================================
// Get Leaf Functions
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GetLeafFunctionsInput {
    /// Return compressed natural language summary instead of JSON (default: false)
    #[serde(default = "default_compressed")]
    pub compressed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetLeafFunctionsOutput {
    pub leaf_functions: Vec<SymbolInfo>,
    pub total: usize,
    pub metadata: AnalysisMetadata,
}

// ============================================================================
// Trace Path
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TracePathInput {
    /// Source symbol name (function or method)
    pub source: String,

    /// Target symbol name (function or method)
    pub target: String,

    /// Maximum depth for path search, counted in the symbols of the path (default: 10)
    #[serde(default = "default_depth")]
    pub max_depth: u8,

    /// If true, return ALL paths (BFS exhaustive). If false, return only the shortest path (default: false)
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TracePathOutput {
    pub source: String,
    pub target: String,
    pub path_found: bool,
    /// Shortest path (when `all` is false)
    pub path: Vec<PathEntry>,
    pub path_length: usize,
    pub metadata: AnalysisMetadata,
    /// All paths (when `all` is true). Empty when `all` is false.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub all_paths: Vec<Vec<PathEntry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathEntry {
    pub symbol: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
}

// ============================================================================
// Export Mermaid
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ExportMermaidInput {
    /// Subgraph root symbol (optional - if not provided, exports entire graph)
    pub root_symbol: Option<String>,

    /// Maximum depth for traversal (default: 3)
    #[serde(default = "default_depth")]
    pub max_depth: u8,

    /// Include external dependencies (crates/packages)
    #[serde(default = "default_false")]
    pub include_external: bool,

    /// Theme for SVG rendering. If provided, renders the diagram as SVG.
    /// Available: catppuccin-mocha, catppuccin-latte, dracula, tokyo-night, tokyo-night-light,
    /// tokyo-night-storm, nord, nord-light, github-light, github-dark, solarized-light,
    /// solarized-dark, one-dark, zinc-dark. Default when rendering: tokyo-night-light.
    pub theme: Option<String>,

    /// The format the diagram is published in: `code` returns the Mermaid
    /// source, `svg` renders the diagram. If omitted and a theme is
    /// provided, the rendered diagram is published.
    pub format: Option<MermaidFormat>,

    /// Filter symbols by file path substring match (case-sensitive).
    /// Only symbols whose source file path contains this substring will be included.
    /// Example: "handlers" matches "src/handlers/auth.rs". None means no filtering.
    #[serde(default)]
    pub module_filter: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ExportMermaidOutput {
    pub mermaid_code: String,
    pub node_count: usize,
    pub edge_count: usize,
    pub metadata: AnalysisMetadata,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
}

// ============================================================================
// Get Hot Paths
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GetHotPathsInput {
    /// Number of hot paths to return (default: 10)
    #[serde(default = "default_hot_paths_limit")]
    pub limit: usize,

    /// Minimum fan-in threshold (default: 2)
    #[serde(default = "default_hot_paths_min_fan_in")]
    pub min_fan_in: usize,
}

fn default_hot_paths_limit() -> usize {
    10
}

fn default_hot_paths_min_fan_in() -> usize {
    2
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetHotPathsOutput {
    pub hot_paths: Vec<HotPathEntry>,
    pub total: usize,
    pub metadata: AnalysisMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotPathEntry {
    pub symbol: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub fan_in: usize,
    pub fan_out: usize,
}

// ============================================================================
// Dead Code Detection
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
pub struct FindDeadCodeInput {
    /// Maximum number of entries to return (default: 50)
    #[serde(default = "default_dead_code_limit")]
    pub limit: usize,
}

fn default_dead_code_limit() -> usize {
    50
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FindDeadCodeOutput {
    pub dead_code: Vec<DeadCodeEntry>,
    pub total_dead: usize,
    pub total_symbols: usize,
    pub dead_code_percent: f32,
    pub metadata: AnalysisMetadata,
}

/// The published form of a dead-code entry: `kind` and `reason` travel as
/// strings. [`From`] is the only place that turns the application entry into
/// this one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeadCodeEntry {
    pub symbol: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub kind: String,
    pub reason: String,
    pub confidence: f32,
}

impl From<crate::application::dto::DeadCodeEntry> for DeadCodeEntry {
    fn from(e: crate::application::dto::DeadCodeEntry) -> Self {
        Self {
            symbol: e.symbol,
            file: e.file,
            line: e.line,
            column: e.column,
            kind: format!("{:?}", e.kind).to_lowercase(),
            reason: format!("{:?}", e.reason),
            confidence: e.confidence,
        }
    }
}

// ============================================================================
// Module Dependencies
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
pub struct GetModuleDependenciesInput {
    /// Maximum number of modules to return (default: 100)
    #[serde(default = "default_module_limit")]
    pub limit: usize,
}

fn default_module_limit() -> usize {
    100
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetModuleDependenciesOutput {
    pub graph: ModuleDependencyGraph,
    pub total_modules: usize,
    pub total_cross_module_edges: usize,
    pub cycle_count: usize,
    pub metadata: AnalysisMetadata,
}

// ============================================================================
// Graph Strategy - Build Index
// ============================================================================

/// The strategy that indexes a project.
///
/// The vocabulary belongs to the factory — `GraphStrategyFactory` is what
/// decides which names index a project — and these are the names it offers.
/// The type is what the server reads, so a strategy that does not index is
/// a refusal where the arguments arrive, not a name read in silence.
///
/// The factory's own list and this one are two lists, and the check in
/// `the_index_tool_only_offers_strategies_that_index.rs` is what says when
/// they separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IndexStrategy {
    Lightweight,
    OnDemand,
    Full,
}

impl IndexStrategy {
    /// The name the factory builds this strategy from.
    ///
    /// It is the name the wire carries, so the two cannot disagree: the
    /// check below is what keeps that promise true.
    pub fn as_str(&self) -> &'static str {
        match self {
            IndexStrategy::Lightweight => "lightweight",
            IndexStrategy::OnDemand => "on_demand",
            IndexStrategy::Full => "full",
        }
    }
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BuildIndexInput {
    /// Directory to build the index for (default: current working directory)
    pub directory: Option<String>,

    /// Strategy to use: lightweight, on_demand, full
    #[serde(default = "default_strategy")]
    pub strategy: IndexStrategy,
}

fn default_strategy() -> IndexStrategy {
    IndexStrategy::Lightweight
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BuildIndexOutput {
    pub success: bool,
    pub strategy: String,
    pub symbols_indexed: usize,
    pub locations_indexed: usize,
    pub message: String,
}

// ============================================================================
// Graph Strategy - Query Symbol Index
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct QuerySymbolInput {
    /// Symbol name to query (compared the way the language of the declaration reads it)
    pub symbol_name: String,

    /// Directory to search in (default: current working directory)
    pub directory: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct QuerySymbolOutput {
    pub symbol_name: String,
    pub locations: Vec<SymbolLocationEntry>,
    pub total: usize,
    /// How the names were compared with the declarations the answer
    /// publishes.
    ///
    /// The comparison is the language's: a language that tells `Ok` from
    /// `ok` answers only with the declaration spelled the way the name
    /// was spelled, and one that folds the case answers with every
    /// declaration of the folded name. The answer says which of the two
    /// it was, because a consumer that reads `total` has to know whether
    /// the total is the total of the name it asked for.
    pub comparison: NameComparison,
    /// B4.W1 — minimum provenance tier the tool's edges are guaranteed to carry.
    pub precision: Precision,
    /// B4.W1 — provider that produced the result.
    pub provider: String,
    /// TASK-221 — la base temporal del índice que respondió: la
    /// revisión del grafo que lo alimentó (0 cuando no hubo cabeza de
    /// grafo) y el directorio canónico que acota la respuesta. Sin
    /// esto, la respuesta se lee como «la verdad ahora», cuando
    /// describe el árbol tal como una revisión concreta lo vio.
    pub basis: SymbolIndexBasis,
}

/// La base temporal de una respuesta del índice de símbolos.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SymbolIndexBasis {
    /// La revisión del grafo que alimentó el índice. 0 = el servicio
    /// no publicó cabeza de grafo para esta respuesta.
    pub graph_revision: u64,
    /// El directorio canónico que acota lo que esta respuesta ve.
    pub directory: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolLocationEntry {
    /// The name the declaration was written with.
    ///
    /// The place does not say which declaration it is: a declaration
    /// spelled `ok` and one spelled `Ok` are at different lines, and a
    /// consumer that cannot see the spelling cannot tell them apart.
    pub name: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub symbol_kind: String,
}

impl QuerySymbolOutput {
    /// The answer of a symbol query, with the count and the comparison
    /// that its locations say.
    ///
    /// The count and the comparison are consequences of the locations: the
    /// count is how many there are, and the comparison says whether every
    /// one of them is spelled the way the name that was searched is
    /// spelled. They are computed here, so the surfaces that answer
    /// cannot disagree about them.
    pub fn of(
        symbol_name: String,
        locations: Vec<SymbolLocationEntry>,
        precision: Precision,
        provider: String,
        basis: SymbolIndexBasis,
    ) -> Self {
        let comparison = NameComparison::of(
            &symbol_name,
            locations.iter().map(|location| location.name.as_str()),
        );
        let total = locations.len();
        Self {
            symbol_name,
            locations,
            total,
            comparison,
            precision,
            provider,
            basis,
        }
    }
}

// ============================================================================
// Graph Strategy - Build Call Subgraph (On-Demand)
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BuildSubgraphInput {
    /// Symbol name to build subgraph around
    pub symbol_name: String,

    /// Traversal depth (default: 3)
    #[serde(default = "default_subgraph_depth")]
    pub depth: u32,

    /// Direction: in, out, or both (default: both)
    #[serde(default = "default_subgraph_direction")]
    pub direction: SubgraphDirection,

    /// Directory to search in (default: current working directory)
    pub directory: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SubgraphDirection {
    In,
    Out,
    Both,
}

fn default_subgraph_depth() -> u32 {
    3
}

fn default_subgraph_direction() -> SubgraphDirection {
    SubgraphDirection::Both
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BuildSubgraphOutput {
    pub symbol_name: String,
    pub root: HierarchySymbolInfo,
    pub entries: Vec<HierarchyEntryInfo>,
    pub total_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HierarchySymbolInfo {
    pub name: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub symbol_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HierarchyEntryInfo {
    pub symbol: HierarchySymbolInfo,
    pub depth: u32,
    pub direction: String,
}

// ============================================================================
// Graph Strategy - Per-File Graph
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GetPerFileGraphInput {
    /// File path to get graph for
    pub file_path: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetPerFileGraphOutput {
    pub file_path: String,
    pub symbols: Vec<SymbolLocationEntry>,
    pub symbol_count: usize,
    pub dependencies: Vec<DependencyInfo>,
    pub dependency_count: usize,
    /// The same coverage verdict and named holes published by the merged graph route.
    pub coverage: MergeCoverage,
    /// The references this file states and nobody declared.
    ///
    /// They are part of the answer, not a footnote: a file that states a
    /// relation the graph cannot tie to a declaration is a fact about the
    /// file, and a surface that publishes symbols and dependencies and
    /// stays silent about these answers "this file states nothing" about
    /// a file that states plenty.
    pub pending_references: Vec<PendingReferenceInfo>,
    pub pending_reference_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DependencyInfo {
    pub caller: String,
    pub caller_file: String,
    pub caller_line: u32,
    pub callee: String,
}

// ============================================================================
// Graph Strategy - Merge Graphs
// ============================================================================

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MergeGraphsInput {
    /// List of file paths to merge
    pub file_paths: Vec<String>,
}

/// Why a requested file did not make it into the merged graph.
///
/// A projection of [`crate::infrastructure::graph::per_file_graph::SkipReason`]
/// with the provider's message kept in a separate field, so a consumer can
/// branch on the kind without parsing prose. The conversion is exhaustive:
/// a new `SkipReason` variant fails to compile here rather than silently
/// collapsing into `Other`.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SkippedReasonKind {
    Read,
    Parse,
    UnsupportedExtension,
    /// The walk met a symlink and declined to follow it, so the
    /// content behind the link is not in the graph.
    ///
    /// Its own tag rather than `Other` because `Other` is documented
    /// as the catch-all for conditions we cannot name precisely, and a
    /// declined symlink is precisely named. The addition is additive:
    /// no value a consumer already handles disappears, and the module
    /// doc records that there is no hard-coded `v1` client to break.
    Symlink,
    /// The traversal failed on a path: a directory the walk could not
    /// read, an entry it could not measure.
    ///
    /// Its own tag rather than `Other` for the same reason `Symlink` has
    /// one: `Other` is the catch-all for conditions we cannot name
    /// precisely, and a traversal failure is precisely named — it is a
    /// hole in the coverage, not a file we chose to leave out. The
    /// addition is additive: no value a consumer already handles
    /// disappears.
    Walk,
    /// The search stopped at its budget, so the file was never
    /// reached.
    ///
    /// Its own tag rather than `Other` for the same reason `Walk` has
    /// one: the condition is precisely named — the answer does not
    /// cover the file because the answer had to arrive — and a
    /// consumer that reads `Other` as "something we cannot name" would
    /// read this as a mystery. The addition is additive: no value a
    /// consumer already handles disappears.
    Budget,
    /// The manifest of a package could not be judged: it could not be
    /// read, or its text is not a manifest.
    ///
    /// Its own tag rather than `Read`/`Parse` because those name a
    /// *source file* that could not be read or parsed, and this one names
    /// a *manifest*: the judgment of the crate-path rule could not be made
    /// for that package, so the call written through a crate the package
    /// pulls was not judged. The addition is additive: no value a consumer
    /// already handles disappears.
    Manifest,
    Other,
}

/// One requested file the merge could not include.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkippedFileInfo {
    pub path: String,
    pub reason: SkippedReasonKind,
    /// The provider's own message. Diagnostic only — never branch on it.
    pub detail: String,
}

impl SkippedFileInfo {
    /// La ficha de un fichero que la construcción no pudo incluir: el
    /// motivo y el detalle son los del propio recorrido. Un solo
    /// mapeo, aquí, para que dos handlers no lo escriban dos veces y
    /// el segundo se quede viejo.
    pub fn from_skipped(s: crate::infrastructure::graph::per_file_graph::SkippedFile) -> Self {
        use crate::infrastructure::graph::per_file_graph::SkipReason as R;
        let (reason, detail) = match s.reason {
            R::Read(d) => (SkippedReasonKind::Read, d),
            R::Parse(d) => (SkippedReasonKind::Parse, d),
            R::UnsupportedExtension(d) => (SkippedReasonKind::UnsupportedExtension, d),
            R::Symlink { target } => (
                SkippedReasonKind::Symlink,
                format!("symlink to {target}, not followed"),
            ),
            R::Walk(d) => (SkippedReasonKind::Walk, d),
            R::Budget(d) => (SkippedReasonKind::Budget, d),
            R::Manifest { package, hole } => (SkippedReasonKind::Manifest, hole.detail(&package)),
            R::Other(d) => (SkippedReasonKind::Other, d),
        };
        Self {
            path: s.path,
            reason,
            detail,
        }
    }
}

/// A reference the graph could not tie to a declaration.
///
/// A file can be read and still state a relation the project cannot prove:
/// the reference names something nobody declares, or names several things
/// and the graph cannot tell which one it means. Those are facts about the
/// code, and a consumer that asks "what do you know?" has to hear them.
///
/// The shape and the projection live in
/// [`interface::coverage`](crate::interface::coverage): the fact is one
/// fact, and every consumer reads it the same way.
pub use crate::interface::coverage::{PendingReason, PendingReferenceInfo, RejectedRelationInfo};

/// How much of what was asked for is actually in the answer.
///
/// This is an ADT on purpose: `Complete` carries no list, so "complete but
/// here are four gaps" is unrepresentable. The word is not chosen by the
/// publisher: `Complete` and `NoMaterial` are only ever produced by
/// [`MergeCoverage::from_verdict`], which translates the verdict the
/// coverage owner made — a handler that names the variant by hand is a
/// defect the `only_the_verdict_owner_publishes_complete` contract
/// catches (TASK-222).
///
/// The three lists are the three coverages: the files that could not be
/// read, the references that could not be tied to a declaration, and the
/// relations the repository refused. `NoMaterial` says the request (or
/// the tree) held nothing to cover at all.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MergeCoverage {
    Complete,
    Partial {
        skipped_files: Vec<SkippedFileInfo>,
        pending_references: Vec<PendingReferenceInfo>,
        rejected_relations: Vec<RejectedRelationInfo>,
    },
    /// TASK-222 — la petición no trajo material que cubrir (o el árbol
    /// no contenía nada legible): la palabra es «sin material», no
    /// «complete». Un Complete que nadie midió es la palabra
    /// equivocada (H8).
    NoMaterial {
        skipped_files: Vec<SkippedFileInfo>,
        pending_references: Vec<PendingReferenceInfo>,
        rejected_relations: Vec<RejectedRelationInfo>,
    },
}

impl MergeCoverage {
    /// La única puerta a `Complete` y a `NoMaterial`: el veredicto del
    /// dueño ([`coverage_verdict`](crate::application::services::analyze::coverage_verdict)). El que publica una cobertura no
    /// fabrica la palabra — la pide, y los agujeros que lista son los
    /// que el veredicto midió (TASK-222).
    pub fn from_verdict(verdict: crate::application::services::analyze::Coverage) -> Self {
        use crate::application::services::analyze::Coverage;
        // La palabra se decide antes de consumir las facts: dentro del
        // brazo `verdict` ya está parcialmente movido.
        let no_material = matches!(verdict, Coverage::NoMaterial(_));
        match verdict {
            Coverage::Complete => Self::Complete,
            Coverage::Partial(facts) | Coverage::NoMaterial(facts) => {
                let skipped_files = facts
                    .skipped
                    .into_iter()
                    .map(SkippedFileInfo::from_skipped)
                    .collect();
                let pending_references = facts
                    .pending
                    .iter()
                    .map(PendingReferenceInfo::from_reference)
                    .collect();
                let rejected_relations = facts
                    .rejected
                    .iter()
                    .map(RejectedRelationInfo::from_rejection)
                    .collect();
                if no_material {
                    Self::NoMaterial {
                        skipped_files,
                        pending_references,
                        rejected_relations,
                    }
                } else {
                    Self::Partial {
                        skipped_files,
                        pending_references,
                        rejected_relations,
                    }
                }
            }
            // La ruta de merge siempre publica Built con reporte: el
            // dueño no puede responder «nadie midió» aquí. Si algún día
            // llegara, los agujeros que nombró son ninguno — porque
            // nadie midió — y este esquema aún no tiene palabra
            // propia para eso.
            Coverage::Unmeasured => Self::Partial {
                skipped_files: Vec::new(),
                pending_references: Vec::new(),
                rejected_relations: Vec::new(),
            },
        }
    }

    /// La palabra para lo que una construcción de grafo midió: el
    /// veredicto del dueño sobre el reporte, no el del traductor.
    pub fn from_build_report(
        source: crate::application::analysis_basis::GraphSource,
        report: &crate::infrastructure::graph::per_file_graph::BuildReport,
        holds_material: bool,
    ) -> Self {
        Self::from_verdict(crate::application::services::analyze::coverage_verdict(
            source,
            Some(&report.status),
            &[],
            holds_material,
        ))
    }

    /// La palabra para «no hay nada que cubrir»: la decisión es la de
    /// [`crate::application::services::analyze::no_material_outcome`];
    /// esta puerta publica esa palabra en este esquema.
    pub fn no_material() -> Self {
        Self::NoMaterial {
            skipped_files: Vec::new(),
            pending_references: Vec::new(),
            rejected_relations: Vec::new(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MergeGraphsOutput {
    /// How many paths the caller asked for.
    pub requested_file_count: usize,
    /// How many of them actually reached the graph. Differs from the
    /// request whenever `coverage` is `Partial`.
    pub merged_file_count: usize,
    pub merged_symbol_count: usize,
    pub merged_dependency_count: usize,
    pub coverage: MergeCoverage,
    pub symbols: Vec<SymbolLocationEntry>,
    pub dependencies: Vec<DependencyInfo>,
}

// ============================================================================
// MCP Protocol Types
// ============================================================================

/// Standard JSON-RPC 2.0 request
/// Uses `Option<serde_json::Value>` for `id` to support string, number, and null IDs per the spec.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpRequest {
    pub jsonrpc: String,
    pub method: String,
    #[serde(default)]
    pub params: Option<serde_json::Value>,
    pub id: Option<serde_json::Value>,
}

/// Standard JSON-RPC 2.0 response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpResponse {
    pub jsonrpc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<McpError>,
    pub id: Option<serde_json::Value>,
}

impl McpResponse {
    /// Creates a successful response.
    pub fn success(result: serde_json::Value, id: Option<serde_json::Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            result: Some(result),
            error: None,
            id,
        }
    }

    /// Creates an error response.
    pub fn error_response(error: McpError, id: Option<serde_json::Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            result: None,
            error: Some(error),
            id,
        }
    }
}

/// JSON-RPC 2.0 error object
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpError {
    pub code: i32,
    pub message: String,
    pub data: Option<serde_json::Value>,
}

impl McpError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: serde_json::Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn invalid_request(msg: impl Into<String>) -> Self {
        Self::new(-32600, msg)
    }

    pub fn method_not_found(msg: impl Into<String>) -> Self {
        Self::new(-32601, msg)
    }

    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self::new(-32602, msg)
    }

    pub fn internal_error(msg: impl Into<String>) -> Self {
        Self::new(-32603, msg)
    }

    /// Alias for `internal_error` for backward compatibility.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::internal_error(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_call_direction_serialization() {
        let incoming = CallDirection::Incoming;
        let json = serde_json::to_string(&incoming).unwrap();
        assert_eq!(json, "\"incoming\"");

        let outgoing = CallDirection::Outgoing;
        let json = serde_json::to_string(&outgoing).unwrap();
        assert_eq!(json, "\"outgoing\"");
    }

    /// The name the factory is given is the name the wire carries.
    ///
    /// The enum names its values twice — once for the wire and once for
    /// the factory — and the two spellings are a promise: the strategy
    /// named `on_demand` on the wire has to be the one the factory builds.
    #[test]
    fn the_strategy_name_is_the_name_the_wire_carries() {
        for strategy in [
            IndexStrategy::Lightweight,
            IndexStrategy::OnDemand,
            IndexStrategy::Full,
        ] {
            assert_eq!(
                serde_json::to_string(&strategy).unwrap(),
                format!("\"{}\"", strategy.as_str()),
                "the wire name and the name the factory is given disagree: {strategy:?}"
            );
        }
    }

    #[test]
    fn test_call_hierarchy_input_defaults() {
        let json = r#"{"symbol_name": "test::func", "direction": "outgoing"}"#;
        let input: GetCallHierarchyInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.depth, 1);
        assert!(!input.include_external);
    }

    #[test]
    fn test_mcp_error_factory_methods() {
        let err = McpError::invalid_request("bad request");
        assert_eq!(err.code, -32600);

        let err = McpError::method_not_found("unknown method");
        assert_eq!(err.code, -32601);

        let err = McpError::invalid_params("wrong params");
        assert_eq!(err.code, -32602);

        let err = McpError::internal_error("oops");
        assert_eq!(err.code, -32603);
    }

    #[test]
    fn test_build_index_input_defaults() {
        let json = r#"{}"#;
        let input: BuildIndexInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.strategy, IndexStrategy::Lightweight);
        assert!(input.directory.is_none());
    }

    #[test]
    fn test_build_index_input_with_values() {
        let json = r#"{"directory": "/path/to/project", "strategy": "on_demand"}"#;
        let input: BuildIndexInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.directory, Some("/path/to/project".to_string()));
        assert_eq!(input.strategy, IndexStrategy::OnDemand);
    }

    /// A strategy the published shape does not name is refused where the
    /// arguments are read, and the refusal names the ones that do index.
    #[test]
    fn a_strategy_that_does_not_exist_is_refused() {
        let json = r#"{"strategy": "per_file"}"#;

        let error = serde_json::from_str::<BuildIndexInput>(json)
            .expect_err("a strategy that indexes nothing is not a strategy");

        let message = error.to_string();
        for name in ["lightweight", "on_demand", "full"] {
            assert!(
                message.contains(name),
                "the refusal does not name the strategies that do index: {message}"
            );
        }
    }

    #[test]
    fn test_query_symbol_input() {
        let json = r#"{"symbol_name": "my_function", "directory": "/path/to/project"}"#;
        let input: QuerySymbolInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.symbol_name, "my_function");
        assert_eq!(input.directory, Some("/path/to/project".to_string()));
    }

    #[test]
    fn test_build_subgraph_input_defaults() {
        let json = r#"{"symbol_name": "test_func"}"#;
        let input: BuildSubgraphInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.depth, 3);
        assert!(matches!(input.direction, SubgraphDirection::Both));
    }

    #[test]
    fn test_build_subgraph_input_directions() {
        let json_in = r#"{"symbol_name": "test", "direction": "in"}"#;
        let input_in: BuildSubgraphInput = serde_json::from_str(json_in).unwrap();
        assert!(matches!(input_in.direction, SubgraphDirection::In));

        let json_out = r#"{"symbol_name": "test", "direction": "out"}"#;
        let input_out: BuildSubgraphInput = serde_json::from_str(json_out).unwrap();
        assert!(matches!(input_out.direction, SubgraphDirection::Out));
    }

    #[test]
    fn test_merge_graphs_input() {
        let json = r#"{"file_paths": ["a.py", "b.py", "c.py"]}"#;
        let input: MergeGraphsInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.file_paths.len(), 3);
    }

    #[test]
    fn test_dependency_info_serialization() {
        let dep = DependencyInfo {
            caller: "func_a".to_string(),
            caller_file: "test.py".to_string(),
            caller_line: 10,
            callee: "func_b".to_string(),
        };
        let json = serde_json::to_string(&dep).unwrap();
        assert!(json.contains("func_a"));
        assert!(json.contains("func_b"));
    }

    #[test]
    fn test_hierarchy_symbol_info_serialization() {
        let info = HierarchySymbolInfo {
            name: "test_func".to_string(),
            file: "test.py".to_string(),
            line: 5,
            column: 10,
            symbol_kind: "Function".to_string(),
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("test_func"));
        assert!(json.contains("Function"));
    }

    /// CGH-335: the seven silenced private defaults removed from this module
    /// (`default_read_mode`, `default_create_dirs`, `default_regex`,
    /// `default_case_insensitive`, `default_search_context_lines`,
    /// `default_list_offset`, `default_list_limit`) were never referenced by
    /// serde or schemars. Removing them must leave the published argument
    /// shape as it was: same nullable types, same enum and required lists, and
    /// no `default` keyword anywhere.
    #[test]
    fn removing_the_silenced_private_defaults_leaves_the_argument_schema_unchanged() {
        fn contains_default(value: &serde_json::Value) -> bool {
            match value {
                serde_json::Value::Object(map) => {
                    map.contains_key("default") || map.values().any(contains_default)
                }
                serde_json::Value::Array(items) => items.iter().any(contains_default),
                _ => false,
            }
        }

        let schemas = [
            (
                "read_file",
                crate::interface::schema::schema_of::<ReadFileInput>(),
            ),
            (
                "write_file",
                crate::interface::schema::schema_of::<WriteFileInput>(),
            ),
            (
                "search_content",
                crate::interface::schema::schema_of::<SearchContentInput>(),
            ),
            (
                "list_files",
                crate::interface::schema::schema_of::<ListFilesInput>(),
            ),
        ];
        for (name, schema) in &schemas {
            let value = serde_json::Value::Object(schema.clone());
            assert!(
                !contains_default(&value),
                "{name}: removing the private defaults must not leave or add a `default` keyword"
            );
        }

        let read_file = &schemas[0].1;
        assert_eq!(
            read_file["properties"]["mode"]["type"],
            serde_json::json!(["string", "null"])
        );
        assert_eq!(
            read_file["properties"]["mode"]["enum"],
            serde_json::json!(["raw", "outline", "symbols", "compressed", null])
        );
        assert_eq!(read_file["required"], serde_json::json!(["path"]));

        let write_file = &schemas[1].1;
        assert_eq!(
            write_file["properties"]["create_dirs"]["type"],
            serde_json::json!(["boolean", "null"])
        );
        assert_eq!(
            write_file["required"],
            serde_json::json!(["path", "content"])
        );

        let search_content = &schemas[2].1;
        assert_eq!(
            search_content["properties"]["regex"]["type"],
            serde_json::json!(["boolean", "null"])
        );
        assert_eq!(
            search_content["properties"]["case_insensitive"]["type"],
            serde_json::json!(["boolean", "null"])
        );
        assert_eq!(
            search_content["properties"]["context_lines"]["type"],
            serde_json::json!(["integer", "null"])
        );
        assert_eq!(search_content["required"], serde_json::json!(["pattern"]));

        let list_files = &schemas[3].1;
        assert_eq!(
            list_files["properties"]["offset"]["type"],
            serde_json::json!(["integer", "null"])
        );
        assert_eq!(
            list_files["properties"]["limit"]["type"],
            serde_json::json!(["integer", "null"])
        );
        assert!(
            list_files.get("required").is_none(),
            "list_files declares no required argument"
        );
    }

    /// CGH-335 discriminant: omitted arguments and explicitly set arguments
    /// keep deserializing as declared after the removal. Omitted stays
    /// `None` (the handlers own the default) and an explicit value carries
    /// the value the old private helper used to return.
    #[test]
    fn omitted_and_explicit_arguments_keep_their_declared_shape() {
        let omitted: ReadFileInput = serde_json::from_str(r#"{"path":"a.rs"}"#).unwrap();
        assert!(omitted.mode.is_none());
        let explicit: ReadFileInput =
            serde_json::from_str(r#"{"path":"a.rs","mode":"raw"}"#).unwrap();
        assert_eq!(explicit.mode.as_deref(), Some("raw"));

        let omitted: WriteFileInput =
            serde_json::from_str(r#"{"path":"a.rs","content":"x"}"#).unwrap();
        assert!(omitted.create_dirs.is_none());
        let explicit: WriteFileInput =
            serde_json::from_str(r#"{"path":"a.rs","content":"x","create_dirs":false}"#).unwrap();
        assert_eq!(explicit.create_dirs, Some(false));

        let omitted: SearchContentInput = serde_json::from_str(r#"{"pattern":"needle"}"#).unwrap();
        assert!(omitted.regex.is_none());
        assert!(omitted.case_insensitive.is_none());
        assert!(omitted.context_lines.is_none());
        let explicit: SearchContentInput = serde_json::from_str(
            r#"{"pattern":"needle","regex":true,"case_insensitive":false,"context_lines":2}"#,
        )
        .unwrap();
        assert_eq!(explicit.regex, Some(true));
        assert_eq!(explicit.case_insensitive, Some(false));
        assert_eq!(explicit.context_lines, Some(2));

        let omitted: ListFilesInput = serde_json::from_str(r#"{}"#).unwrap();
        assert!(omitted.offset.is_none());
        assert!(omitted.limit.is_none());
        let explicit: ListFilesInput = serde_json::from_str(r#"{"offset":0,"limit":100}"#).unwrap();
        assert_eq!(explicit.offset, Some(0));
        assert_eq!(explicit.limit, Some(100));
    }
}

// ============================================================================
// LSP Navigation Operations
// ============================================================================

/// Input for go_to_definition tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GoToDefinitionInput {
    pub file_path: String,
    /// Line number (1-indexed): the line a person reads.
    pub line: u32,
    /// Column number (1-indexed): the character a person counts.
    pub column: u32,
}

/// Output for go_to_definition tool
#[derive(Debug, Serialize, Deserialize)]
pub struct GoToDefinitionOutput {
    pub found: bool,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub context: Option<String>,
    pub message: Option<String>,
    /// B4.W1 — minimum provenance tier the tool's edges are guaranteed to carry.
    pub precision: Precision,
    /// B4.W1 — provider that produced the result.
    pub provider: String,
}

/// Input for hover tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HoverInput {
    pub file_path: String,
    /// Line number (1-indexed): the line a person reads.
    pub line: u32,
    /// Column number (1-indexed): the character a person counts.
    pub column: u32,
}

/// Output for hover tool
#[derive(Debug, Serialize, Deserialize)]
pub struct HoverOutput {
    pub found: bool,
    pub content: Option<String>,
    pub documentation: Option<String>,
    pub kind: Option<String>,
    /// Why the language server was not used, when it was not.
    ///
    /// The answer may come from the tree-sitter fallback because the
    /// workspace was not trusted; the note says so, so the consumer can
    /// tell "there was no language server" from "the language server said
    /// nothing".
    #[serde(default)]
    pub message: Option<String>,
}

/// Input for find_references tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FindReferencesInput {
    pub file_path: String,
    /// Line number (1-indexed): the line a person reads.
    pub line: u32,
    /// Column number (1-indexed): the character a person counts.
    pub column: u32,

    #[serde(default = "default_true")]
    pub include_declaration: bool,
}

/// Output for find_references tool
#[derive(Debug, Serialize, Deserialize)]
pub struct FindReferencesOutput {
    pub symbol: String,
    pub references: Vec<ReferenceEntry>,
    pub total: usize,
    /// B4.W1 — minimum provenance tier the tool's edges are guaranteed to carry.
    pub precision: Precision,
    /// B4.W1 — provider that produced the result.
    pub provider: String,
    /// Why the language server was not used, when it was not.
    ///
    /// The references may come from the tree-sitter fallback because the
    /// workspace was not trusted; the note says so, so the consumer can
    /// tell "there was no language server" from "the language server said
    /// nothing".
    #[serde(default)]
    pub message: Option<String>,
}

/// Input for rename_preview tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RenamePreviewInput {
    pub file_path: String,
    /// Line number (1-indexed): the line a person reads.
    pub line: u32,
    /// Column number (1-indexed): the character a person counts.
    pub column: u32,

    /// Name the symbol would take. The preview never applies it.
    pub new_name: String,
}

/// One replacement a rename would make (1-based, end exclusive).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameEditEntry {
    pub file: String,
    pub start_line: u32,
    pub start_column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub new_text: String,
}

/// Output for rename_preview tool.
///
/// `renamable: false` is the server's own answer that nothing can be renamed
/// there; a missing server or an unsupported operation is an error instead.
#[derive(Debug, Serialize, Deserialize)]
pub struct RenamePreviewOutput {
    pub renamable: bool,
    /// Text the server proposes as the current name.
    pub placeholder: Option<String>,
    pub edits: Vec<RenameEditEntry>,
    pub total_edits: usize,
    /// File create/rename/delete operations the server asked for and the
    /// preview does not represent.
    pub skipped_resource_operations: usize,
    /// True when the edits are not the whole rename.
    pub partial: bool,
    pub message: Option<String>,
    /// Minimum provenance tier the answer is guaranteed to carry.
    pub precision: Precision,
    /// Provider that produced the result.
    pub provider: String,
}

/// A single reference entry
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceEntry {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub kind: String,
    pub context: String,
}

// ============================================================================
// Hierarchical Outline
// ============================================================================

/// Input for get_outline tool
#[derive(Debug, Serialize, Deserialize)]
pub struct OutlineInput {
    /// Path to the source file
    pub file_path: String,

    /// Include private symbols (starting with _) (default: true)
    #[serde(default = "default_true")]
    pub include_private: bool,

    /// Include test symbols (starting with test_) (default: true)
    #[serde(default = "default_true")]
    pub include_tests: bool,
}

/// Output for get_outline tool
#[derive(Debug, Serialize, Deserialize)]
pub struct OutlineOutput {
    pub file_path: String,
    pub nodes: Vec<OutlineNodeDto>,
    pub total_nodes: usize,
    pub generation_time_ms: u64,
}

/// DTO for outline node
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutlineNodeDto {
    pub name: String,
    pub kind: String,
    pub line: u32,
    pub column: u32,
    pub signature: Option<String>,
    pub children: Vec<OutlineNodeDto>,
    pub is_private: bool,
}

// ============================================================================
// Symbol Code Retrieval
// ============================================================================

/// Input for get_symbol_code tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SymbolCodeInput {
    /// Path to the source file
    pub file: String,

    /// Line number (1-indexed)
    pub line: u32,

    /// Column number (1-indexed): the column a person reads.
    pub col: u32,
}

/// Output for get_symbol_code tool
#[derive(Debug, Serialize, Deserialize)]
pub struct SymbolCodeOutput {
    pub file: String,
    pub code: String,
    pub docstring: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub cached: bool,
}

// ============================================================================
// Semantic Search
// ============================================================================

/// Input for semantic_search tool
#[derive(Debug, Serialize, Deserialize)]
pub struct SemanticSearchInput {
    /// Search query string
    pub query: String,

    /// Optional filter for symbol kinds
    pub kinds: Option<Vec<String>>,

    /// Maximum number of results (default: 50)
    #[serde(default = "default_search_max_results")]
    pub max_results: usize,
}

fn default_search_max_results() -> usize {
    50
}

/// Output for semantic_search tool
#[derive(Debug, Serialize, Deserialize)]
pub struct SemanticSearchOutput {
    pub query: String,
    pub results: Vec<SearchResultDto>,
    pub total: usize,
    pub search_time_ms: u64,
}

/// DTO for search result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResultDto {
    pub name: String,
    pub kind: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub score: f32,
    pub match_type: String,
}

// ============================================================================
// Find Usages with Context
// ============================================================================

/// Input for find_usages_with_context tool
#[derive(Debug, Serialize, Deserialize)]
pub struct FindUsagesWithContextInput {
    /// Symbol name to search
    pub symbol: String,

    /// Number of context lines around each reference (default: 3)
    #[serde(default = "default_context_lines")]
    pub context_lines: u32,

    /// Include the declaration (default: true)
    #[serde(default = "default_true")]
    pub include_declaration: bool,
}

fn default_context_lines() -> u32 {
    3
}

/// Output for find_usages_with_context tool
#[derive(Debug, Serialize, Deserialize)]
pub struct FindUsagesWithContextOutput {
    pub symbol: String,
    pub usages: Vec<UsageWithContextEntry>,
    pub total: usize,
    /// What the search covered; see [`FindUsagesOutput::coverage`].
    #[serde(default = "crate::interface::coverage::CoverageInfo::unmeasured")]
    pub coverage: crate::interface::coverage::CoverageInfo,
}

/// Entry with surrounding context lines
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageWithContextEntry {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub context: String,
    pub context_lines: ContextLines,
    pub is_definition: bool,
}

/// Surrounding source lines
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextLines {
    pub before: Vec<String>,
    pub current: String,
    pub after: Vec<String>,
}

// ============================================================================
// File Operations (LLM File Tools)
// ============================================================================

/// Input for read_file tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ReadFileInput {
    /// Path to the file to read (required)
    pub path: String,

    /// Start line for partial read (1-indexed, default: 1)
    pub start_line: Option<u32>,

    /// End line for partial read (1-indexed, default: last line)
    pub end_line: Option<u32>,

    /// Read mode: raw, outline, symbols, compressed (default: raw).
    /// A mode that is not one of these is refused.
    // The vocabulary is the domain's and not a copy of it: the schema
    // projects the type that decides which modes exist, so the published
    // shape and the server cannot disagree about them.
    #[schemars(with = "Option<ReadMode>")]
    pub mode: Option<String>,

    /// Chunk size for streaming reads (optional)
    pub chunk_size: Option<usize>,

    /// Continuation token for pagination (optional)
    pub continuation_token: Option<String>,
}

/// Output for read_file tool
#[derive(Debug, Serialize, Deserialize)]
pub struct ReadFileOutput {
    /// File content (may be truncated)
    pub content: String,

    /// Total number of lines in the file
    pub total_lines: u32,

    /// Whether the output was truncated
    pub truncated: bool,

    /// File metadata
    pub metadata: FileMetadata,

    /// The mode used (raw, outline, symbols, compressed)
    pub mode: String,

    /// The first line number returned (1-indexed)
    pub start_line: u32,

    /// The last line number returned (1-indexed)
    pub end_line: u32,

    /// Whether there is more content to read
    pub has_more: bool,

    /// Token for reading the next chunk (base64 encoded continuation token)
    pub next_token: Option<String>,

    /// Suggested chunk size for future reads
    pub suggested_chunk_size: Option<usize>,

    /// The digest of the whole file, as it was when it was read.
    ///
    /// This is the version a caller declares back when it writes, so that a
    /// write prepared against another version is refused instead of
    /// overwriting somebody else's work. It names the whole file, not the
    /// piece that was returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
}

/// Input for edit_file tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EditFileInput {
    /// Path to the file to edit (required)
    pub path: String,

    /// Edits to apply (required)
    pub edits: Vec<FileEdit>,

    /// The digest of the content the caller read, if it wants the edit to be
    /// conditional on the file still holding that version.
    ///
    /// When it is declared and the file has moved on, the edit is refused
    /// instead of overwriting whatever is there now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_content_hash: Option<String>,
}

/// Output for edit_file tool
#[derive(Debug, Serialize, Deserialize)]
pub struct EditFileOutput {
    /// Whether the edit was applied successfully
    pub applied: bool,

    /// Validation result
    pub validation: EditValidation,

    /// Optional preview of the change (for confirmation)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,

    /// Number of bytes changed (absolute difference)
    pub bytes_changed: u64,

    /// Reason for rejection or non-application (if not applied)
    /// Possible values: "no_match", "multiple_matches", "overlapping_edits",
    /// "no_change", "syntax_rejected", or None if applied successfully
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Input for write_file tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WriteFileInput {
    /// Path to the file to write (required)
    pub path: String,

    /// Content to write (required)
    pub content: String,

    /// Whether to create parent directories if they don't exist (default: false)
    pub create_dirs: Option<bool>,

    /// The digest of the content the caller read, if it wants the write to be
    /// conditional on the destination still holding that version.
    ///
    /// When it is declared and the destination has moved on, the write is
    /// refused instead of overwriting whatever is there now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_content_hash: Option<String>,
}

/// Output for write_file tool
#[derive(Debug, Serialize, Deserialize)]
pub struct WriteFileOutput {
    /// Number of bytes written
    pub bytes_written: u64,

    /// File metadata
    pub metadata: FileMetadata,
}

/// Input for search_content tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SearchContentInput {
    /// Search pattern (required)
    pub pattern: String,

    /// Path to search within (optional, defaults to workspace root)
    pub path: Option<String>,

    /// Glob pattern to filter files (e.g., "*.rs")
    pub file_glob: Option<String>,

    /// Whether to treat pattern as regex (default: true)
    pub regex: Option<bool>,

    /// Case insensitive search (default: false)
    pub case_insensitive: Option<bool>,

    /// Maximum number of results to return (default: 50)
    pub max_results: Option<usize>,

    /// Number of context lines around matches (default: 2)
    pub context_lines: Option<u32>,
    /// Opaque continuation cursor from a previous search page.
    pub cursor: Option<String>,

    /// Number of matches to skip when starting without a cursor.
    pub offset: Option<usize>,
}

/// Output for search_content tool
#[derive(Debug, Serialize, Deserialize)]
pub struct SearchContentOutput {
    /// Matching lines
    pub matches: Vec<ContentMatch>,

    /// Total number of matches found
    pub total: usize,

    /// Number of files scanned
    pub files_scanned: usize,

    /// What the search covered.
    ///
    /// A file it could not open and a directory it could not list have no
    /// matches to show, and a list that says nothing about them reads as a
    /// search over the whole tree. A payload written before this field
    /// existed reads as "unknown", never as "complete".
    #[serde(default = "crate::interface::coverage::CoverageInfo::unmeasured")]
    pub coverage: crate::interface::coverage::CoverageInfo,

    /// What the text index did for this search: whether it narrowed the
    /// files read, why not when it did not, and how many files it named,
    /// skipped and indexed. Absent when no text index is enabled. The
    /// matches are verified against the files whatever the index says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_index: Option<crate::application::dto::TextIndexReport>,

    /// Cursor for the next page, absent when the result is exhausted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Input for list_files tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListFilesInput {
    /// Path to list (optional, defaults to workspace root)
    pub path: Option<String>,

    /// Glob pattern to filter results (e.g., "**/*.rs")
    pub glob: Option<String>,

    /// Pagination offset (default: 0)
    pub offset: Option<usize>,

    /// Maximum number of results (default: 100)
    pub limit: Option<usize>,

    /// Whether to list files recursively (default: true)
    pub recursive: Option<bool>,

    /// Maximum depth for recursive traversal. None means unlimited.
    /// Only effective when recursive is true.
    pub max_depth: Option<usize>,
}

/// Output for list_files tool
#[derive(Debug, Serialize, Deserialize)]
pub struct ListFilesOutput {
    /// List of file entries
    pub files: Vec<FileEntry>,

    /// Total number of files (before pagination)
    pub total: usize,

    /// The maximum depth reached during traversal
    pub depth_traversed: Option<usize>,

    /// What the listing covered.
    ///
    /// A directory it could not list and an entry it could not measure are
    /// missing from `files`, and a listing that says nothing about them
    /// reads as the whole directory. A payload written before this field
    /// existed reads as "unknown", never as "complete".
    #[serde(default = "crate::interface::coverage::CoverageInfo::unmeasured")]
    pub coverage: crate::interface::coverage::CoverageInfo,
}

// ============================================================================
// AVC Tool Schemas
// ============================================================================

// AVC-1: Generate Contract

/// Input for generate_contract tool
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GenerateContractInput {
    /// Name of the function to generate a contract for
    pub function_name: String,
    /// Path to the source file containing the function
    pub file_path: String,
}

// AVC-2: Validate Contract

/// Input for validate_contract tool
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ValidateContractInput {
    /// ID of the contract to validate against
    pub contract_id: String,
    /// The code to validate
    pub generated_code: String,
    /// Source file path for audit trail (optional)
    #[serde(default)]
    pub source_file: Option<String>,
}

// ============================================================================
// AIX Tool Input Schemas
// ============================================================================

// AIX-1: Smart Overview & Ranked Symbols

/// Input for smart_overview tool
#[derive(Debug, Serialize, Deserialize)]
pub struct SmartOverviewInput {
    /// Detail level: quick (~100 tokens), medium (~400 tokens), detailed (~800 tokens)
    #[serde(default)]
    pub detail: Option<OverviewDetail>,
}

fn default_ranked_limit() -> usize {
    50
}

/// Input for ranked_symbols tool
#[derive(Debug, Serialize, Deserialize)]
pub struct RankedSymbolsInput {
    /// Search query string
    pub query: String,
    /// Maximum number of results to return
    #[serde(default = "default_ranked_limit")]
    pub limit: usize,
}

fn default_hot_symbols_limit() -> usize {
    20
}

/// Input for get_hot_symbols tool (PL3)
#[derive(Debug, Serialize, Deserialize)]
pub struct GetHotSymbolsInput {
    /// Maximum number of hot symbols to return
    #[serde(default = "default_hot_symbols_limit")]
    pub limit: usize,
}

// AIX-2: Onboarding Plan & Auto Diagnose & Refactor Plan

/// Goal for onboarding plan
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingGoalDetail {
    Understand,
    Refactor,
    Debug,
    AddFeature,
    Review,
}

fn default_onboarding_goal() -> OnboardingGoalDetail {
    OnboardingGoalDetail::Understand
}

/// Input for suggest_onboarding_plan tool
#[derive(Debug, Serialize, Deserialize)]
pub struct OnboardingPlanInput {
    /// Goal for the onboarding plan
    #[serde(default = "default_onboarding_goal")]
    pub goal: OnboardingGoalDetail,
}

fn default_diagnose_target() -> Option<String> {
    None
}

fn default_min_severity() -> String {
    "important".to_string()
}

/// Input for auto_diagnose tool
#[derive(Debug, Serialize, Deserialize)]
pub struct AutoDiagnoseInput {
    /// Optional target directory to diagnose
    #[serde(default = "default_diagnose_target")]
    pub target: Option<String>,
    /// Minimum severity level to report
    #[serde(default = "default_min_severity")]
    pub min_severity: String,
}

fn default_refactor_goal() -> String {
    "reduce_complexity".to_string()
}

fn default_max_steps() -> usize {
    5
}

/// Input for suggest_refactor_plan tool
#[derive(Debug, Serialize, Deserialize)]
pub struct SuggestRefactorPlanInput {
    /// Target symbol to refactor
    pub symbol: String,
    /// Goal for refactoring
    #[serde(default = "default_refactor_goal")]
    pub goal: String,
    /// Maximum number of steps in the plan
    #[serde(default = "default_max_steps")]
    pub max_steps: usize,
}

// AIX-3: NL to Symbol & Ask About Code & Find Pattern

fn default_nl_limit() -> usize {
    20
}

/// Input for nl_to_symbol tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NlToSymbolInput {
    /// Natural language query
    pub query: String,
    /// Maximum number of results
    #[serde(default = "default_nl_limit")]
    pub limit: usize,
}

fn default_ask_limit() -> usize {
    10
}

/// Input for ask_about_code tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AskAboutCodeInput {
    /// Question about code flow
    pub question: String,
    /// Maximum number of answers
    #[serde(default = "default_ask_limit")]
    pub limit: usize,
}

/// Input for find_pattern_by_intent tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FindPatternByIntentInput {
    /// Natural language intent description (optional when listing all patterns)
    #[serde(default)]
    pub intent: String,
    /// Whether to list all available patterns
    #[serde(default)]
    pub list_patterns: Option<bool>,
}

// AIX-4: Compare Call Graphs & Detect API Breaks

/// Input for compare_call_graphs tool
#[derive(Debug, Serialize, Deserialize)]
pub struct CompareCallGraphsInput {
    /// Optional baseline directory to compare against
    #[serde(default)]
    pub baseline_dir: Option<String>,
}

fn default_api_break_severity() -> String {
    "minor".to_string()
}

/// Input for detect_api_breaks tool
#[derive(Debug, Serialize, Deserialize)]
pub struct DetectApiBreaksInput {
    /// Optional baseline directory to compare against
    #[serde(default)]
    pub baseline_dir: Option<String>,
    /// Minimum severity to report
    #[serde(default = "default_api_break_severity")]
    pub min_severity: String,
}

/// Input for evaluate_refactor_quality tool (AIX-4.3)
/// No parameters needed - compares current graph state vs persisted baseline
#[derive(Debug, Serialize, Deserialize)]
pub struct EvaluateRefactorQualityInput {}

// AIX-5: System Prompt Context & God Functions & Long Params

/// Format detail for system prompt context
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ContextFormatDetail {
    Xml,
    Json,
    Markdown,
}

fn default_context_format() -> ContextFormatDetail {
    ContextFormatDetail::Xml
}

/// Input for generate_system_prompt_context tool
#[derive(Debug, Serialize, Deserialize)]
pub struct SystemPromptContextInput {
    /// Output format
    #[serde(default = "default_context_format")]
    pub format: ContextFormatDetail,
    /// Whether to include architecture info
    #[serde(default)]
    pub include_architecture: Option<bool>,
    /// Whether to include hot paths
    #[serde(default)]
    pub include_hot_paths: Option<bool>,
}

fn default_god_min_lines() -> usize {
    50
}

fn default_god_min_complexity() -> u32 {
    15
}

fn default_god_min_fan_in() -> usize {
    5
}

/// Input for detect_god_functions tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DetectGodFunctionsInput {
    /// Minimum size-proxy threshold (file-size estimate, not measured lines)
    #[serde(default = "default_god_min_lines")]
    pub min_lines: usize,
    /// Minimum fan-out-proxy threshold (callees plus one, not cyclomatic)
    #[serde(default = "default_god_min_complexity")]
    pub min_complexity: u32,
    /// Minimum fan-in threshold
    #[serde(default = "default_god_min_fan_in")]
    pub min_fan_in: usize,
}

fn default_max_params() -> usize {
    5
}

/// Input for detect_long_parameter_lists tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DetectLongParamsInput {
    /// Maximum number of parameters allowed
    #[serde(default = "default_max_params")]
    pub max_params: usize,
}

// ============================================================================
// Phase 3A: Proactive Tools
// ============================================================================

/// Input for suggest_context tool (Phase 3A)
#[derive(Debug, Serialize, Deserialize)]
pub struct SuggestContextInput {
    /// Maximum number of results to return (default: 10, max: 50)
    #[serde(default)]
    pub limit: Option<usize>,

    /// Project path to search within (optional, defaults to workspace root)
    #[serde(default)]
    pub project_path: Option<String>,
}

/// A single suggested context item
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuggestContextItem {
    /// Symbol or file name
    pub name: String,
    /// Kind of item (file, function, struct, etc.)
    pub kind: String,
    /// File path where this item is defined
    pub file: String,
    /// Line number
    pub line: u32,
    /// Relevance score (0.0 - 1.0)
    pub score: f32,
    /// Context snippet or description
    pub context: String,
}

/// Output for suggest_context tool (Phase 3A)
#[derive(Debug, Serialize, Deserialize)]
pub struct SuggestContextOutput {
    /// Suggested context items ranked by relevance
    pub items: Vec<SuggestContextItem>,
    /// Total number of items returned
    pub total: usize,
    /// Where the items came from: `hotpath_only` when they are the most
    /// connected symbols of the graph, `hotpath_empty` when no symbol is
    /// called by at least two others.
    pub source: String,
    /// Metadata about the generation
    pub metadata: AnalysisMetadata,
    /// Token estimate for LLM consumption
    #[serde(skip_serializing_if = "Option::is_none")]
    pub _meta: Option<OverviewMeta>,
}

/// Input for reparse_on_edit tool (Phase 3A)
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ReparseOnEditInput {
    /// File paths that were edited (required)
    pub file_paths: Vec<String>,
    /// Optional edit ranges for more precise reindexing
    #[serde(default)]
    pub edit_ranges: Option<Vec<EditRange>>,
}

/// Edit range within a file
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EditRange {
    /// File path
    pub file: String,
    /// Start line (1-indexed)
    pub start_line: u32,
    /// End line (1-indexed)
    pub end_line: u32,
}

/// Output for reparse_on_edit tool (Phase 3A)
#[derive(Debug, Serialize, Deserialize)]
pub struct ReparseOnEditOutput {
    /// Number of files that were parsed
    pub files_parsed: usize,
    /// Number of files that were skipped (unchanged)
    pub files_skipped: usize,
    /// Number of files that were removed from the graph
    pub files_removed: usize,
    /// Symbols the changed files gained, counted in the graph
    pub symbols_added: usize,
    /// Symbols the changed files lost, counted in the graph
    pub symbols_removed: usize,
    /// Files whose symbol change could not be counted.
    ///
    /// The counts above describe the files that were measured. A file
    /// listed here is one whose change is unknown: there was no graph to
    /// count against, or the graph could not be rebuilt. Its symbols are
    /// not in `symbols_added` nor in `symbols_removed`, and this field is
    /// what says so.
    pub symbols_unmeasured: usize,
    /// Whether the graph was actually updated
    pub graph_updated: bool,
    /// What the operation cost.
    ///
    /// The phases that ran, the files it acted on, the typical cost of
    /// the recent operations of this session and what kind of rebuild
    /// this was. It carries no path and no content: the cost is a fact
    /// about the work, not about the tree it was done on.
    pub cost: ReparseCost,
    /// Metadata about the operation
    pub metadata: AnalysisMetadata,
    /// Token estimate for LLM consumption
    #[serde(skip_serializing_if = "Option::is_none")]
    pub _meta: Option<OverviewMeta>,
}

// ============================================================================
// Detect Drift MCP Tool
// ============================================================================

/// Input for detect_drift tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DetectDriftInput {
    /// Path to the source file to analyze (required)
    pub file_path: String,

    /// Minimum drift score threshold (default: 0.5)
    /// Only findings with drift_score >= threshold are included
    #[serde(default = "default_drift_threshold")]
    pub threshold: f32,

    /// Optional function name to scope analysis to a single function
    pub function_name: Option<String>,
}

fn default_drift_threshold() -> f32 {
    0.5
}

/// Severity level for drift findings
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DriftSeverity {
    Info,
    Warning,
    Critical,
}

impl DriftSeverity {
    /// Derive severity from a drift score
    /// info: < 0.3, warning: 0.3–0.7, critical: > 0.7
    pub fn from_score(score: f32) -> Self {
        if score < 0.3 {
            DriftSeverity::Info
        } else if score <= 0.7 {
            DriftSeverity::Warning
        } else {
            DriftSeverity::Critical
        }
    }

    /// Convert to string for persistence
    pub fn as_str(&self) -> &str {
        match self {
            DriftSeverity::Info => "info",
            DriftSeverity::Warning => "warning",
            DriftSeverity::Critical => "critical",
        }
    }
}

/// A single drift finding
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftFinding {
    /// Name of the function where drift was detected
    pub function_name: String,

    /// Drift score (0.0–1.0, higher = more severe)
    pub drift_score: f32,

    /// Rule ID that triggered this finding (S7000, S7001, S7002, S7003)
    pub rule_id: String,

    /// Severity level
    pub severity: DriftSeverity,

    /// Line number where drift was detected (1-indexed)
    pub line: u32,

    /// Human-readable message describing the finding
    pub message: String,
}

/// Output for detect_drift tool
#[derive(Debug, Serialize, Deserialize)]
pub struct DetectDriftOutput {
    /// All drift findings above the threshold
    pub findings: Vec<DriftFinding>,

    /// Human-readable summary of the analysis
    pub summary: String,

    /// Number of findings that were persisted to the database
    pub persisted_count: usize,
}

// ============================================================================
// Retrieve and Verify (Verified RAG Sandbox)
// ============================================================================

/// Input for retrieve_and_verify tool
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RetrieveAndVerifyInput {
    /// Search query string (required)
    pub query: String,

    /// Language filter (reserved for future use, defaults to "rust")
    #[serde(default = "default_rv_language")]
    pub language: String,

    /// Maximum number of results to return (default: 20)
    #[serde(default = "default_rv_max_results")]
    pub max_results: u32,

    /// Whether to verify Rust files via rustc compilation (default: true)
    #[serde(default = "default_rv_verify")]
    pub verify: bool,
}

fn default_rv_language() -> String {
    "rust".to_string()
}

fn default_rv_max_results() -> u32 {
    20
}

fn default_rv_verify() -> bool {
    true
}

/// Verification status for a matched file.
///
/// Re-export of the canonical
/// [`crate::application::dto::VerificationStatus`]
/// (3 variants: `Verified`, `Rejected`, `Skipped`; `#[serde(rename_all =
/// "lowercase")]`; same wire format as the previous hand-rolled
/// definition).
///
/// **History**: T1-3 in `odd/tasks/v1015-consolidation-and-promote.md`.
/// Previously a byte-identical duplicate of the DTO type. The
/// explicit `From`-style match at
/// `interface/mcp/file_ops_handlers.rs:363-373` is now an identity
/// conversion (same type on both sides) and is preserved as a no-op
/// adapter pattern.
pub use crate::dto::VerificationStatus;

/// A single verified match result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifiedMatch {
    /// File path containing the match
    pub file: String,

    /// Line number (1-indexed)
    pub line: u32,

    /// Column number (1-indexed)
    pub col: u32,

    /// The matched text
    pub matched_text: String,

    /// Surrounding context lines
    pub context: Vec<String>,

    /// Verification status
    pub status: VerificationStatus,

    /// stdout from rustc (verified only)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_output: Option<String>,

    /// First 200 chars of stderr (rejected only)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_snippet: Option<String>,

    /// Skip reason (skipped only)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Output for retrieve_and_verify tool
#[derive(Debug, Serialize, Deserialize)]
pub struct RetrieveAndVerifyOutput {
    /// All verification results
    pub results: Vec<VerifiedMatch>,

    /// Total number of matches
    pub total: u32,

    /// Count of verified matches
    pub verified_count: u32,

    /// Count of rejected matches
    pub rejected_count: u32,

    /// Count of skipped matches
    pub skipped_count: u32,

    /// What the retrieval covered.
    ///
    /// The retrieval is a search over the tree, and a file it could not open
    /// or a directory it could not list has no matches to show: a list that
    /// says nothing about them reads as a retrieval over the whole tree. A
    /// payload written before this field existed reads as "unknown", never
    /// as "complete".
    #[serde(default = "crate::interface::coverage::CoverageInfo::unmeasured")]
    pub coverage: crate::interface::coverage::CoverageInfo,
}

// ============================================================================
// Agent Task Tools (Batch D - Bidirectional Interaction)
// ============================================================================

/// Input for poll_tasks tool — claim pending tasks for execution
#[derive(Debug, Serialize, Deserialize)]
pub struct PollTasksInput {
    /// Maximum number of tasks to claim (default: 10)
    #[serde(default = "default_poll_limit")]
    pub limit: usize,
}

fn default_poll_limit() -> usize {
    10
}

/// Output for poll_tasks tool
#[derive(Debug, Serialize, Deserialize)]
pub struct PollTasksOutput {
    /// List of claimed tasks
    pub tasks: Vec<AgentTaskDto>,
}

/// An agent task record (mirrors cognicode_db::agent_tasks::AgentTask)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTaskDto {
    pub id: i64,
    pub task_type: String,
    pub priority: i32,
    pub payload_json: String,
    pub status: String,
    pub created_by: String,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assigned_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_json: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

/// Input for complete_task tool — mark a task as completed
#[derive(Debug, Serialize, Deserialize)]
pub struct CompleteTaskInput {
    /// Task ID to complete
    pub task_id: i64,

    /// Completion status: "completed" or "failed"
    pub status: String,

    /// Optional JSON result data
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_json: Option<String>,

    /// Optional error message (for failed tasks)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

/// Output for complete_task tool
#[derive(Debug, Serialize, Deserialize)]
pub struct CompleteTaskOutput {
    /// Whether the completion was successful
    pub success: bool,

    /// Human-readable message
    pub message: String,
}

// ============================================================================
// Phase 4b: Graph Analytics (PageRank, paths, condensation, god nodes, ...)
// ============================================================================

/// Default damping factor for the PageRank iteration.
fn default_pagerank_alpha() -> f64 {
    0.85
}

/// Default iteration budget for the PageRank fixed-point loop.
fn default_pagerank_iterations() -> u32 {
    100
}

/// Default hop budget for `graph_all_paths`.
fn default_path_max_hops() -> u32 {
    5
}

/// Default percentile threshold for `graph_god_nodes`.
fn default_god_percentile() -> f64 {
    0.95
}

/// Input for `graph_pagerank` — PageRank importance scores for every
/// symbol in the call graph.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphPageRankInput {
    /// Damping factor (default: 0.85). Must be in (0.0, 1.0].
    #[serde(default = "default_pagerank_alpha")]
    pub alpha: f64,

    /// Maximum iterations for the fixed-point loop (default: 100).
    #[serde(default = "default_pagerank_iterations")]
    pub max_iterations: u32,
}

/// Input for `graph_all_paths` — every simple path between two symbols
/// within a hop budget.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphAllPathsInput {
    /// Source symbol name (substring match, case-insensitive).
    pub from_symbol: String,

    /// Target symbol name (substring match, case-insensitive).
    pub to_symbol: String,

    /// Maximum number of intermediate hops (default: 5).
    #[serde(default = "default_path_max_hops")]
    pub max_hops: u32,
}

/// Input for `graph_god_nodes` — symbols whose PageRank sits above
/// the requested percentile.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphGodNodesInput {
    /// Percentile threshold in [0.0, 1.0] (default: 0.95). Symbols
    /// whose PageRank is at or above this percentile are returned.
    #[serde(default = "default_god_percentile")]
    pub percentile: f64,
}

/// Input for `graph_condensed` — SCC condensation of the call graph.
/// Takes no arguments; everything is inferred from the current call graph.
#[derive(Debug, Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct GraphCondensedInput {}

/// Input for `graph_reduced` — transitive reduction of the call graph.
/// Takes no arguments; everything is inferred from the current call graph.
#[derive(Debug, Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct GraphReducedInput {}

/// Input for `graph_feedback_arcs` — find edges whose removal makes the graph acyclic.
/// Takes no arguments; everything is inferred from the current call graph.
#[derive(Debug, Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct GraphFeedbackArcsInput {}

/// Default max iterations for Label Propagation community detection.
fn default_communities_max_iterations() -> u32 {
    100
}

/// Default cap for cross-community edge lookups.
fn default_surprising_top_n() -> u32 {
    20
}

/// Input for `graph_communities` — Label Propagation community detection
/// over the call graph.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphCommunitiesInput {
    /// Max label propagation iterations (default: 100).
    #[serde(default = "default_communities_max_iterations")]
    pub max_iterations: u32,
}

/// Input for `graph_community_detail` — fetch the details of a single
/// community detected by `graph_communities`.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphCommunityDetailInput {
    /// Sequential community id (from `graph_communities` output).
    pub community_id: u32,
    /// Max iterations for the underlying Label Propagation run
    /// (default: 100). Kept in the input so the caller can control
    /// determinism on the same `CallGraph`.
    #[serde(default = "default_communities_max_iterations")]
    pub max_iterations: u32,
}

/// Input for `graph_surprising_connections` — find edges that cross
/// community boundaries (indicating unexpected coupling).
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphSurprisingConnectionsInput {
    /// Maximum number of cross-community edges to return (default: 20).
    #[serde(default = "default_surprising_top_n")]
    pub top_n: u32,
    /// Max iterations for the underlying Label Propagation run
    /// (default: 100).
    #[serde(default = "default_communities_max_iterations")]
    pub max_iterations: u32,
}

// ============================================================================
// Phase 6: IDF-weighted Search & Unified Insights
// ============================================================================

/// Default cap on IDF search results.
fn default_idf_max_results() -> u32 {
    20
}

/// Input for `graph_search_idf` — IDF-weighted symbol search.
///
/// Each symbol name is tokenised (snake/camel/path boundaries) and
/// scored against the query using the same formula as classic
/// information retrieval: rare terms count more than common ones.
/// The 95th-percentile-degree hub bypass demotes overly-connected
/// "switchboard" nodes.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GraphSearchIdfInput {
    /// Free-text search query (full or partial symbol name).
    pub query: String,

    /// Max number of results to return (default: 20).
    #[serde(default = "default_idf_max_results")]
    pub max_results: u32,
}

/// Input for `graph_insights` — unified architecture health report.
///
/// Combines: god nodes, cycles, communities, surprising connections,
/// a 0-100 health score, and natural-language questions. The tool
/// itself takes no arguments; everything is inferred from the
/// current call graph.
#[derive(Debug, Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct GraphInsightsInput {}

/// Input for `graph_suggest_questions` — natural-language prompts
/// for an AI agent to drive a refactoring conversation.
///
/// Like `graph_insights` but only returns the `suggested_questions`
/// array, so callers can ingest the questions without parsing the
/// full report.
#[derive(Debug, Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct GraphSuggestQuestionsInput {}

// ============================================================================
// SOLID Audit Tool (Quality Analysis)
// ============================================================================

/// Severity level for SOLID violations
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SolidSeverity {
    Info,
    Warning,
    Error,
}

/// SOLID principle identifier
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SolidPrinciple {
    SRP, // Single Responsibility Principle
    OCP, // Open/Closed Principle
    LSP, // Liskov Substitution Principle
    ISP, // Interface Segregation Principle
    DIP, // Dependency Inversion Principle
}

impl SolidPrinciple {
    /// Human-readable name
    pub fn name(&self) -> &'static str {
        match self {
            SolidPrinciple::SRP => "Single Responsibility Principle (SRP)",
            SolidPrinciple::OCP => "Open/Closed Principle (OCP)",
            SolidPrinciple::LSP => "Liskov Substitution Principle (LSP)",
            SolidPrinciple::ISP => "Interface Segregation Principle (ISP)",
            SolidPrinciple::DIP => "Dependency Inversion Principle (DIP)",
        }
    }
}

impl std::fmt::Display for SolidPrinciple {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name())
    }
}

/// A detected SOLID principle violation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolidViolation {
    /// The violated principle
    pub principle: SolidPrinciple,
    /// Name of the type with violation
    pub type_name: String,
    /// Severity of the violation
    pub severity: SolidSeverity,
    /// Description of the violation
    pub description: String,
    /// Suggested fix
    pub suggestion: String,
    /// Evidence supporting the violation detection
    pub evidence: Vec<String>,
}

/// SOLID principle scores (0.0 = compliant, 1.0 = problematic)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolidScores {
    /// SRP violation ratio
    pub srp_score: f64,
    /// OCP violation ratio
    pub ocp_score: f64,
    /// LSP violation ratio
    pub lsp_score: f64,
    /// ISP violation ratio
    pub isp_score: f64,
    /// DIP violation ratio
    pub dip_score: f64,
    /// Overall SOLID compliance score
    pub overall: f64,
}

// ============================================================================
// Smart Search — Composite search tool (ADR-027)
// ============================================================================

/// Input for smart_search tool
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SmartSearchInput {
    /// Search query string
    pub query: String,

    /// Maximum number of results to return (default: 20)
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Output for smart_search tool
#[derive(Debug, Serialize, Deserialize)]
pub struct SmartSearchOutput {
    /// Merged, deduplicated, and ranked search results
    pub results: Vec<SmartSearchResult>,
    /// Total results returned
    pub total: usize,
    /// Which sources contributed results
    pub sources: Vec<String>,
    /// PRF-F5.W4: `true` when at least one sub-handler (semantic /
    /// ranked / idf) was skipped due to a timeout or error and the
    /// remaining backends could not fully cover the query. `false`
    /// means either all backends answered cleanly or the corpus
    /// genuinely had no matches for the query.
    ///
    /// `#[serde(default)]` keeps backward compatibility: existing
    /// consumers that pre-date this field treat `partial` as `false`
    /// (the optimistic default), and the new fields never appear in
    /// older persisted payloads. New consumers can use `partial` +
    /// `degraded_sources` to distinguish "no matches" from "backend
    /// timed out — query was not fully answered".
    #[serde(default)]
    pub partial: bool,
    /// PRF-F5.W4: names of sub-handlers that timed out or errored
    /// during this call. Empty when all backends answered cleanly.
    /// When non-empty, `partial` is `true`.
    #[serde(default)]
    pub degraded_sources: Vec<String>,
}

/// Single search result from the smart_search composite
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartSearchResult {
    /// Symbol name
    pub name: String,
    /// Symbol kind (function, struct, etc.)
    pub kind: String,
    /// File path where the symbol is defined
    pub file: Option<String>,
    /// Relevance score (0.0–1.0, higher is better)
    pub score: f64,
    /// Source that produced this result: "semantic", "ranked", or "idf"
    pub source: String,
}

// ============================================================================
// Compare Graph — Graph snapshot comparison (ADR-028)
// ============================================================================

/// Input for compare_graph tool
#[derive(Debug, Serialize, Deserialize)]
pub struct CompareGraphInput {
    /// Baseline reference: "latest" (compare against latest PG report)
    /// or a specific date string (YYYY-MM-DD).
    #[serde(default = "default_compare_mode")]
    pub baseline: String,
}

fn default_compare_mode() -> String {
    "latest".into()
}

/// Output for compare_graph tool
#[derive(Debug, Serialize, Deserialize)]
pub struct CompareGraphOutput {
    /// When the baseline was captured
    pub baseline_date: String,
    /// Symbols that exist now but not in the baseline
    pub added_symbols: Vec<String>,
    /// Symbols that existed in the baseline but not now
    pub removed_symbols: Vec<String>,
    /// Current total symbol count
    pub current_symbol_count: usize,
    /// Baseline total symbol count
    pub baseline_symbol_count: usize,
    /// Per-metric deltas between current and baseline
    pub metric_deltas: MetricDeltas,
}

/// Per-metric deltas for graph comparison
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct MetricDeltas {
    /// Health score delta (current - baseline)
    pub health_score_delta: Option<f64>,
}

/// Complete SOLID analysis report
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolidReport {
    /// Total types analyzed
    pub total_types: usize,
    /// All detected violations
    pub violations: Vec<SolidViolation>,
    /// Principle scores
    pub scores: SolidScores,
    /// Human-readable summary
    pub summary: String,
}

// ============================================================================
// ViewSpec Tools (ADR-008)
// ============================================================================

/// Full ViewSpec with all 13 fields.
/// Mirrors cognicode_explorer::dto::ViewSpec (with String timestamps).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViewSpec {
    pub id: String,
    pub title: String,
    pub applies_to: String,
    pub view_kind: String,
    pub data_source: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<serde_json::Value>,
    pub renderer_kind: String,
    #[serde(default)]
    pub props: serde_json::Value,
    /// ISO-8601 UTC timestamp.
    pub created_at: String,
    /// ISO-8601 UTC timestamp.
    pub updated_at: String,
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_view_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applies_when: Option<String>,
}

/// Input for list_view_specs (empty for v1).
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct ListViewSpecsInput {}

/// Output for list_view_specs.
#[derive(Debug, Serialize)]
pub struct ListViewSpecsOutput {
    pub count: usize,
    pub views: Vec<ViewDescriptor>,
}

/// Input for read_view_spec.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ReadViewSpecInput {
    /// ViewSpec id (built-in kebab id or UUID)
    pub id: String,
}

/// Output for read_view_spec.
#[derive(Debug, Serialize)]
pub struct ReadViewSpecOutput {
    pub view: ViewSpec,
}
