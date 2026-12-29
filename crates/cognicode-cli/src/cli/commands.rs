//! CLI Commands - Command-line interface implementations
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(clippy::map_flatten)]

use crate::cli::capabilities::{build_capabilities_doc, format_capabilities_text};
pub use crate::cli::format::{ExportFormat, Format};
use crate::cli::mermaid_format;
use crate::cli::progress::progress_line;
use crate::cli::result::{
    CommandOutput, GraphResult, IndexError, IndexResult, NavigateError, NavigateResult,
};
use clap::{Parser, Subcommand};
use cognicode_core::application::analysis_basis;
use cognicode_core::application::services::{analysis_service::AnalysisService, graph_queries};
use cognicode_core::domain::services::CallGraphAnalyzer;
use cognicode_core::domain::value_objects::{published_column, published_line};
use cognicode_core::infrastructure::graph::{
    GraphStrategy, GraphStrategyFactory, LightweightStrategy, OnDemandStrategy, PerFileStrategy,
    TraversalDirection,
};
use cognicode_core::infrastructure::parser::Language;
use cognicode_core::infrastructure::semantic::SymbolCodeService;
use cognicode_core::interface::{coverage, intent};
use std::path::PathBuf;
use std::time::Instant;
use tracing::info;

/// CLI arguments for CogniCode
#[derive(Debug, Parser)]
#[command(name = "cognicode", version)]
#[command(
    about = "Premium LSP server for AI agents with code analysis and refactoring",
    long_about = include_str!("help/long_about.txt")
)]
pub struct Cli {
    /// Enable verbose logging
    #[arg(short, long)]
    pub verbose: bool,

    /// Trust the workspace: a language server runs the workspace build, so
    /// one only starts in a workspace that was confirmed.
    #[arg(long)]
    pub trust_workspace: bool,

    /// Output format for structured commands (index, graph, and other
    /// commands that expose a `--format` flag). Sub-commands with their
    /// own per-variant `--format` (Capabilities, Doctor, FindUsages,
    /// Refactor, Graph::Full, Graph::Mermaid) keep their own flag and
    /// ignore this top-level one.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,

    /// The command to execute
    #[command(subcommand)]
    pub command: Option<CliCommand>,
}

/// Available CLI commands
#[derive(Debug, Subcommand)]
pub enum CliCommand {
    /// Analyze code in the given directory
    Analyze {
        /// Directory to analyze
        #[arg(default_value = ".")]
        path: String,
    },
    /// Start the MCP server
    Serve {
        /// Port to listen on
        #[arg(short, long, default_value = "8080")]
        port: u16,
    },
    /// Refactor a symbol
    Refactor {
        /// Symbol to refactor
        symbol: String,
        /// New name (for rename/move operations)
        new_name: Option<String>,
        /// The refactoring operation to perform
        #[arg(value_enum, long, default_value = "rename")]
        operation: RefactorOperation,
        /// PRF-CLI-05: mutation authorization. Preview (default) never
        /// writes; `--apply` is the explicit separate authorization that
        /// permits file mutation. B5.W1 keeps this refusal in place;
        /// the apply path with rollback lands in B5.W3.
        #[arg(long)]
        apply: bool,
        /// B5.W1 — path to a JSON file holding a `RefactorPlan`
        /// (`cognicode_core::refactor::plan::RefactorPlan`). When
        /// provided, the CLI parses the plan and runs the
        /// plan-based preview path. When omitted, the existing
        /// free-form text refactor preview arm remains valid for
        /// non-plan-based quick previews.
        #[arg(long)]
        plan_file: Option<PathBuf>,
        /// B5.W3 — separate-channel write authorization token.
        /// REQUIRED when `--apply` is set; refused if missing or
        /// empty (AAT-B5-03). Not derived from plan content.
        #[arg(long)]
        authorization_token: Option<String>,
        /// Preview output format: text or json
        #[arg(long, default_value = "text")]
        format: String,
    },
    /// Index commands for symbol indexing
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
    /// Graph commands for call graph operations
    Graph {
        #[command(subcommand)]
        command: GraphCommand,
    },
    /// Navigate to code locations using LSP (go to definition, hover, find references)
    Navigate {
        #[command(subcommand)]
        command: NavigateCommand,
    },
    /// Check LSP server availability and installation status
    Doctor {
        /// Output format: text or json
        #[arg(long, default_value = "text")]
        format: String,
        /// Workspace directory to detect languages and prioritize tools
        #[arg(short, long, default_value = ".")]
        cwd: String,
    },
    /// L1.4 / F0.1 — Find all usages of a symbol across the workspace
    /// (AST-based, NO LSP required). Equivalent to MCP tool `find_usages`.
    ///
    /// Calls `AnalysisService::find_symbol_usages` directly — does NOT
    /// subprocess MCP and does NOT duplicate handler logic.
    ///
    /// Name-based heuristic search: when several declarations carry the
    /// same name (homonyms), their hits are returned together — this
    /// command cannot tell which declaration a hit names. For
    /// declaration-precise relations use `find` (publishes each
    /// declaration's id) with `trace --symbol-id`.
    #[command(name = "find-usages")]
    FindUsages {
        /// Symbol name to find usages for (homonyms aggregate by name)
        symbol: String,

        /// Workspace root directory
        #[arg(short = 'C', long, default_value = ".")]
        cwd: String,

        /// Include the declaration site (default: true)
        #[arg(
            long,
            default_value_t = true,
            overrides_with = "no_include_declaration"
        )]
        include_declaration: bool,

        /// Exclude the declaration site (overrides --include-declaration)
        #[arg(long, default_value_t = false)]
        no_include_declaration: bool,

        /// Number of surrounding source lines to include per usage
        #[arg(short = 'n', long)]
        context_lines: Option<usize>,

        /// Output format: text|json (default: text)
        #[arg(short = 'f', long, default_value = "text")]
        format: String,

        /// Suppress non-essential output
        #[arg(short = 'q', long)]
        quiet: bool,
    },

    /// Export `assurance-evidence/v1` para pipelinek-assurance.
    ///
    /// Produce un envelope CBOR (canónico) o JSON (debug) que el
    /// `CogniCodeArtifactProvider` de pipelinek-assurance consume. El
    /// shape es `assurance-evidence/v1` (ver `assurance_export::envelope`).
    ///
    /// El digest M-D01-style (fail-closed) se calcula sobre los bytes
    /// CBOR con `digest = ""` placeholder; el SHA-256 hex se incluye en
    /// el campo `digest` del envelope. El consumer verifica re-codificando.
    ///
    /// Capabilities no soportadas se declaran como
    /// `CapabilityCompleteness::Unsupported { reason }` con motivo, no
    /// como `items: []` (regla C4 del workstream). Esto significa que
    /// en v1 `architecture`, `relations`, `signals` siempre seran
    /// Unsupported: todavia no se calcula el grafo de dependencias, el
    /// SCC ni los signals heuristicos.
    #[command(name = "export")]
    ExportAssurance {
        /// Subcomando unico en v1: `cognicode export assurance`. El
        /// parser de clap exige este nivel aunque el binario CLI vive
        /// en `cognicode-cli`; aqui solo se modela la variante del
        /// enum y el binario `cognicode` lo expone.
        #[command(subcommand)]
        command: ExportAssuranceCommand,
    },

    /// A-014 / CP2.4 — Machine-readable capability discovery.
    ///
    /// Emits a single JSON document on stdout (schema
    /// `cognicode.capabilities/v1`) describing the tools, profiles
    /// and runtime mutating set of the binary in front of you. The
    /// `--format json` mode is the canonical contract; the default
    /// `text` mode prints a short human summary on stdout.
    ///
    /// Pin contract: `crates/cognicode-cli/tests/a014_capabilities_json.rs`
    /// (5 strict-TDD tests).
    Capabilities {
        /// Output format: `text` (default) or `json`.
        #[arg(long, default_value = "text")]
        format: String,
        /// Documented shorthand for `--format json`, kept because
        /// the A-014 acceptance criterion in the action register is
        /// written as `cognicode capabilities --json`. Emits the
        /// identical document; never a different contract.
        #[arg(long, conflicts_with = "format")]
        json: bool,
    },
    /// B1.W2 — Print full identity: workspace version, baked-in
    /// source SHA (from `git rev-parse HEAD` at build time), compiled
    /// features, and the git remote URL. Used to verify a binary
    /// against its intended release artifact. Does NOT mutate state
    /// or print to stderr.
    Identity,
    /// AFV-01 — Verify a scalar contract (subcommand `verify-scalar`; `verify` is the snapshot goal) (`Pre`/`Post`) over one
    /// unambiguous symbol from a real revision (file or directory of
    /// `.rs` sources; with `--language go`, `.go` sources; with
    /// `--language python`, `.py` sources — AFV-14, pure AST parse,
    /// no analyzed code is executed; with `--language typescript`
    /// (alias `javascript`), `.ts`/`.tsx`/`.js`/`.jsx` sources —
    /// AFV-15, pure AST parse, no analyzed code is executed).
    /// Emits the verification report as JSON:
    /// logical state, normalized formula, spans, digests, assumptions,
    /// backend and coverage. Exit code 0 whenever a report was
    /// produced — including `unsupported`/`open`/`refuted_in_model`,
    /// which the JSON state carries; load/contract errors exit
    /// non-zero. Real verdicts need the `smt-z3` build feature;
    /// without it the report states the missing capability.
    #[command(name = "verify-scalar")]
    Verify {
        /// Rust file, or directory scanned recursively for `.rs` files.
        /// With `--language go`: Go file, or directory (module snapshot)
        /// scanned recursively for `.go` files. With `--language kotlin`:
        /// Kotlin file, or directory scanned recursively for `.kt` files
        /// (plus any `cognicode.kotlin.json` module configuration).
        /// scanned recursively for `.go` files. With `--language python`:
        /// Python file, or directory scanned recursively for `.py` files.
        /// With `--language c`: C file, or directory scanned recursively
        /// for `.c`/`.h` files (AFV-16, Clang AST candidate).
        /// With `--language typescript`/`javascript`: TypeScript/
        /// JavaScript file, or directory scanned recursively for
        /// `.ts`/`.tsx`/`.js`/`.jsx`/`.mjs`/`.cjs` files.
        #[arg(long)]
        path: PathBuf,
        /// Symbol to verify: `name` or `Type::name` (Rust);
        /// `<import-path>.<FuncName>` (Go, AFV-12);
        /// `<package>.<function>` / `<package>.<Type>.<member>` (Kotlin, AFV-13);
        /// `name` or `<module>.<FuncName>` (Python, AFV-14);
        /// `name` or `<module>.<FuncName>` (C, AFV-16);
        /// `name` or `<module>.<FuncName>` (TypeScript/JavaScript, AFV-15).
        #[arg(long)]
        symbol: String,
        /// Source language/profile: `rust` (default), `go`, `kotlin`, `python`, `c` or
        /// `typescript` (alias `javascript`).
        #[arg(long, default_value = "rust")]
        language: String,
        /// Go only (AFV-12): path to the built `go/types`+`go/ssa`
        /// frontend helper binary. Defaults to
        /// `$COGNICODE_GO_FRONTEND_BIN` or `cognicode-go-frontend`
        /// on PATH. Build it with `go build` in
        /// `crates/cognicode-core/go-frontend`.
        #[arg(long)]
        go_frontend_bin: Option<PathBuf>,
        /// Precondition over the symbol's variables (e.g. `"0 <= x && x < 10"`).
        #[arg(long)]
        pre: String,
        /// Postcondition over the variables plus `out` (the return value).
        #[arg(long)]
        post: String,
        /// Machine triple the scalar types are modelled for.
        #[arg(long, default_value = "x86_64-unknown-linux-gnu")]
        target: String,
        /// Per-query solver timeout in milliseconds.
        #[arg(long, default_value_t = 5_000)]
        timeout_ms: u64,
    },
    /// AFV-03 — Verify a modular program (subcommand
    /// `verify-modular`) from a declarative JSON manifest:
    /// caller and callee bodies in the manifest vocabulary over
    /// the AFV-01 IR, their typed
    /// contracts, and call applications pinning each callee by
    /// symbol identity + contract digest. Emits one JSON document
    /// with the per-callee reports and the modular caller report
    /// (logical state, per-call obligations, read-sets, witness).
    /// Exit code 0 whenever reports were produced — including
    /// `unsupported`/`open`/`refuted_in_model`, which the JSON
    /// states carry; manifest/contract errors exit non-zero. Real
    /// verdicts need the `smt-z3` build feature.
    #[command(name = "verify-modular")]
    VerifyModular {
        /// JSON manifest of the modular program.
        #[arg(long)]
        manifest: PathBuf,
        /// Machine triple the scalar types are modelled for.
        #[arg(long, default_value = "x86_64-unknown-linux-gnu")]
        target: String,
        /// Per-query solver timeout in milliseconds.
        #[arg(long, default_value_t = 5_000)]
        timeout_ms: u64,
    },
    /// AFV-02 — Bounded model checking (subcommand `verify-bmc`):
    /// unwind one transition symbol `step(state, inputs…)` to depth
    /// `--bound` from `--init`, assert `--invariant` at every trace
    /// state (plus optional `--step-property` per transition), check
    /// `--cover name@step:expr` obligations, and only promote a clean
    /// bounded result to `proved_in_model` after the induction
    /// (sufficiency) probe passes. Emits the BMC report as JSON with
    /// per-check verdicts, replayed witness trace and evidence
    /// (elapsed/memory/frontier). Exit code 0 whenever a report was
    /// produced; load/spec errors exit non-zero. Real verdicts need
    /// the `smt-z3` build feature.
    #[command(name = "verify-bmc")]
    VerifyBmc {
        /// Rust file, or directory scanned recursively for `.rs` files.
        #[arg(long)]
        path: PathBuf,
        /// Transition symbol to unwind: `name` or `Type::name`.
        #[arg(long)]
        symbol: String,
        /// State variable carried across steps (e.g. `used`).
        #[arg(long)]
        state_var: String,
        /// Initial-state expression over the state variable (e.g. `"used == 0"`).
        #[arg(long)]
        init: String,
        /// Assumptions over the symbolic inputs (e.g. `"1 <= limit && limit <= 255"`).
        #[arg(long)]
        assumptions: String,
        /// Invariant over state + inputs, asserted at every prefix.
        #[arg(long)]
        invariant: String,
        /// Optional per-transition property over state, `out` and inputs.
        #[arg(long)]
        step_property: Option<String>,
        /// Unwinding depth k.
        #[arg(long, default_value_t = 2)]
        bound: usize,
        /// Harness identity recorded in every check row.
        #[arg(long, default_value = "bmc")]
        harness: String,
        /// Cover obligation `name@step:expr` (repeatable).
        #[arg(long)]
        cover: Vec<String>,
        /// Skip the induction probe (result can then never be proved).
        #[arg(long)]
        no_sufficiency: bool,
        /// Machine triple the scalar types are modelled for.
        #[arg(long, default_value = "x86_64-unknown-linux-gnu")]
        target: String,
        /// Per-query solver timeout in milliseconds.
        #[arg(long, default_value_t = 5_000)]
        timeout_ms: u64,
    },
    /// AFV-10 — Loop-invariant verification (subcommand
    /// `verify-loop`): check one `while`-loop symbol (init; while;
    /// tail over pure scalar local state) against `--pre`,
    /// `--invariant`, optional `--variant` and `--post`. Without
    /// `--bound` the inductive VCs (initiation, preservation, exit)
    /// are discharged for every iteration and termination is proved
    /// only through the declared `--variant`; with `--bound k` the
    /// loop is unwound BMC-style to depth k and the report declares
    /// whether the unwinding is sufficient. Emits the loop report
    /// as JSON. Exit code 0 whenever a report was produced;
    /// load/spec errors exit non-zero. Real verdicts need the
    /// `smt-z3` build feature.
    #[command(name = "verify-loop")]
    VerifyLoop {
        /// Rust file, or directory scanned recursively for `.rs` files.
        #[arg(long)]
        path: PathBuf,
        /// Loop symbol to check (plain free-function name).
        #[arg(long)]
        symbol: String,
        /// Precondition over params/state (e.g. `"n <= 10"`).
        #[arg(long)]
        pre: String,
        /// Loop invariant over params + state, for every iteration.
        #[arg(long)]
        invariant: String,
        /// Optional termination variant expression (e.g. `"n - i"`).
        /// Without it, termination stays pending by construction.
        #[arg(long)]
        variant: Option<String>,
        /// Postcondition over params/state and `out` at loop exit.
        #[arg(long)]
        post: String,
        /// Bounded (BMC) unwinding depth k; omit for inductive mode.
        #[arg(long)]
        bound: Option<usize>,
        /// Harness identity recorded in every check row.
        #[arg(long, default_value = "loop")]
        harness: String,
        /// Machine triple the scalar types are modelled for.
        #[arg(long, default_value = "x86_64-unknown-linux-gnu")]
        target: String,
        /// Per-query solver timeout in milliseconds.
        #[arg(long, default_value_t = 5_000)]
        timeout_ms: u64,
    },
    /// B3.W2 — Progressive context routing (scaffold).
    ///
    /// PROPOSED: contract under review; see B3.W5.
    ///
    /// Best-effort parser that maps free-text arguments to an
    /// `Intent` and prints the routing chain (which tools to call,
    /// in what order). The scaffold does NOT actually invoke the
    /// routed tools; the caller (human or agent) reads the chain
    /// and issues the calls themselves. The contract is pinned by
    /// `b3_w2_progressive_context::intent_subcommand_does_not_panic_on_arbitrary_input`
    /// and `b3_w2_progressive_context::intent_tags_in_catalog_match_route_intent`.
    ///
    /// Parsing rules (best-effort, NOT a final contract): a path -> Read,
    /// a path with a range -> Read with range, `fn X` or a bare name ->
    /// Locate, `summary <scope>` -> Summarize, `verify <claim>` -> Verify,
    /// anything else -> Locate with the joined args.
    ///
    /// TASK-84 — the name moved here from `inspect`: the goal `inspect`
    /// took that published name, and the deprecation se dice en cada corrida.
    Intent {
        /// Free-text arguments the user typed after `intent`.
        /// Parsed best-effort into an `Intent`; never panics.
        intent_args: Vec<String>,
    },
    /// CAA-10 — opt-in Git hooks as thin clients of the coordinator.
    Hooks {
        #[command(subcommand)]
        command: HooksCommand,
    },
    /// Refresh the pinned OSV feed (opt-in network)
    AdvisoriesFetch(crate::cli::advisory_feed::FetchArgs),
}

/// Subcommands of `cognicode hooks`. The installed scripts are shims
/// that exec `hooks run <event>`; gate events exit non-zero to block
/// the operation, observe events always exit zero.
#[derive(clap::Subcommand, Debug)]
pub enum HooksCommand {
    /// Install the managed hook scripts into the effective hooks directory
    Install,
    /// Remove the managed scripts only, keeping third-party hooks untouched
    Uninstall,
    /// Show per-event slot ownership: managed, absent or foreign
    Status,
    /// Internal entry point invoked by the managed shim
    Run {
        /// Git event name, e.g. pre-commit
        event: String,
        /// Arguments git passes through (not interpreted yet)
        #[arg(allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

/// Subcomandos de `cognicode export`. v1 solo expone `assurance`; el
/// shape es `assurance-evidence/v1` (ver `assurance_export::envelope`).
/// Cambios incompatibles al shape bumpan a `assurance-evidence/v2`.
#[derive(clap::Subcommand, Debug)]
pub enum ExportAssuranceCommand {
    /// Produce el envelope `assurance-evidence/v1` con la forma
    /// exacta que `CogniCodeArtifactProvider` consume (ver
    /// `pipelinek-assurance/.../CogniCodeEvidenceExportDto.kt`).
    #[command(name = "assurance")]
    Assurance {
        /// Workspace raiz del que se extrae la evidencia.
        #[arg(short = 'C', long, default_value = ".")]
        workspace: String,

        /// Capabilities a incluir. Si no se pasa ninguna, se piden
        /// todas las conocidas (modo "produce lo que puedas"). Las
        /// capabilities no soportadas en v1 se declaran `Unsupported`
        /// con motivo en `gaps[]`, NO `items: []` (regla C4 del
        /// workstream).
        #[arg(short = 'c', long = "capability")]
        capability: Vec<String>,

        /// Path de salida del envelope. El sufijo determina el formato:
        /// `.cbor` produce CBOR canonical, `.json` produce JSON debug.
        #[arg(short = 'o', long)]
        output: String,

        /// Forzar formato de salida (`cbor` o `json`). Sobreescribe la
        /// decision basada en el sufijo del path.
        #[arg(long, value_enum)]
        format: Option<ExportFormat>,
    },
}

/// Index subcommands
#[derive(Debug, Subcommand)]
pub enum IndexCommand {
    /// Build a lightweight index
    Build {
        /// Directory to build index for
        #[arg(default_value = ".")]
        path: String,
        /// Strategy to use: lightweight, on_demand, full
        #[arg(long, default_value = "lightweight")]
        strategy: String,
    },
    /// Query the index for a symbol
    Query {
        /// Symbol name to query (the language of the declaration decides the comparison)
        symbol: String,
        /// Directory to search in
        #[arg(default_value = ".")]
        path: String,
    },
    /// Get hierarchical outline of a file
    Outline {
        /// File path to get outline for
        file: String,
        /// Include private symbols (starting with _)
        #[arg(long, default_value = "false")]
        include_private: bool,
        /// Include test symbols
        #[arg(long, default_value = "true")]
        include_tests: bool,
    },
    /// Get source code of a symbol
    SymbolCode {
        /// File path
        file: String,
        /// Line number (1-indexed)
        line: u32,
        /// Column number (1-indexed): the column a person reads.
        column: u32,
        /// Include docstring/comment above symbol
        #[arg(long, default_value = "true")]
        include_doc: bool,
    },
}

/// The graph subcommands, asked from the command line.
///
/// They live in their own module: they are one family, and this file is
/// over the size the ratchet allows.
pub use crate::cli::graph_cmd::GraphCommand;

/// Navigate subcommands (LSP-based)
#[derive(Debug, Subcommand)]
pub enum NavigateCommand {
    /// Go to the definition of the symbol at the given file:line:column position
    Definition {
        /// Position as file:line:column (e.g., src/main.rs:42:10).
        /// The line and the column are 1-indexed.
        position: String,
        /// Workspace root directory
        #[arg(default_value = ".")]
        path: String,
    },
    /// Show hover information (type + docs) for the symbol at the given position
    Hover {
        /// Position as file:line:column (e.g., src/main.rs:42:10).
        /// The line and the column are 1-indexed.
        position: String,
        /// Workspace root directory
        #[arg(default_value = ".")]
        path: String,
    },
    /// Find all references to the symbol at the given position
    References {
        /// Position as file:line:column (e.g., src/main.rs:42:10).
        /// The line and the column are 1-indexed.
        position: String,
        /// Include the declaration itself in results
        #[arg(long, default_value = "true")]
        include_declaration: bool,
        /// Workspace root directory
        #[arg(default_value = ".")]
        path: String,
    },
}

/// Refactoring operations
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum RefactorOperation {
    /// Rename a symbol
    Rename,
    /// Extract a function
    Extract,
    /// Inline a function
    Inline,
    /// Move a symbol
    Move,
}

/// Arguments of `verify-bmc` (AFV-02), grouped for the executor.
struct VerifyBmcArgs {
    path: PathBuf,
    symbol: String,
    state_var: String,
    init: String,
    assumptions: String,
    invariant: String,
    step_property: Option<String>,
    bound: usize,
    harness: String,
    cover: Vec<String>,
    no_sufficiency: bool,
    target: String,
    timeout_ms: u64,
}

/// Arguments of `verify-loop` (AFV-10), grouped for the executor.
struct VerifyLoopArgs {
    path: PathBuf,
    symbol: String,
    pre: String,
    invariant: String,
    variant: Option<String>,
    post: String,
    bound: Option<usize>,
    harness: String,
    target: String,
    timeout_ms: u64,
}

/// Command executor for the CLI
pub struct CommandExecutor;

impl CommandExecutor {
    /// Execute the given CLI command
    ///
    /// T1-5.5: returns `Result<CommandOutput, _>` so the bin
    /// (cognicode-cli) can dispatch `--format text|json` against
    /// the structured `*Result` without the library doing the
    /// formatting itself. Sub-commands that still emit text inline
    /// (Navigate, Analyze, Doctor, FindUsages, Capabilities,
    /// ExportAssurance, Refactor) return `CommandOutput::Other` and
    /// the bin passes them through unchanged.
    pub async fn execute(cli: Cli) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        if cli.verbose {
            // SAFETY: Setting RUST_LOG env var during CLI verbose mode is safe
            // as this runs in a single-threaded CLI context at startup.
            unsafe { std::env::set_var("RUST_LOG", "debug") };
        }

        match &cli.command {
            Some(CliCommand::Analyze { path }) => {
                // PRF-CLI-01: do NOT swallow the Analyze error.
                // "No `exit 0` if the operation was not performed":
                // a failed analyze must surface a non-zero exit code so
                // scripts and CI can detect it. The UAT that named this
                // contract was retired with the class on 2026-10-15
                // (ADR-TH-006); the exit-code contract itself lives in
                // `crates/cognicode-cli/tests/cli_exit_code_propagation.rs`.
                Ok(Self::execute_analyze(path).await?)
            }
            // B1.W2 — `cognicode identity` returns Other; the bin
            // detects the variant from a clone of cli.command (in
            // main.rs) and dispatches to identity::print before the
            // presenter runs. Identity is a read-only inspection
            // surface; no execute_* function needed here.
            Some(CliCommand::Identity) => Ok(CommandOutput::Other),
            // B3.W2 — `cognicode intent <args...>` scaffold. The
            // parser is best-effort (see the variant doc comment).
            // On any input it must (a) not panic, (b) emit the
            // PROPOSED status marker to stderr, and (c) exit 0.
            // The actual routing chain is delegated to
            // `cognicode_core::interface::intent::route_intent`. B3.W5 pins
            // the final shape; for now the contract is
            // "scaffold compiles, no panic, announces PROPOSED".
            Some(CliCommand::Intent { intent_args }) => {
                let intent = intent::parse_intent_args(intent_args);
                let chain = intent::route_intent(&intent);
                eprintln!(
                    "PROPOSED: contract under review; see B3.W5. \
                     intent={} next_steps={}",
                    intent::intent_kind_label(&intent),
                    chain.len(),
                );
                // TASK-84: the command says where it came from — the name it
                // used to have now belongs to the goal `inspect`.
                eprintln!(
                    "Deprecated: this command was `cognicode inspect` until the goal \
                     `inspect` took that name (TASK-84); `cognicode inspect --file <path>` \
                     now answers what a file declares.",
                );
                for (i, step) in chain.iter().enumerate() {
                    eprintln!("  {}. {} -> {}", i + 1, step.tool, step.args);
                }
                Ok(CommandOutput::Other)
            }
            Some(CliCommand::Serve { port }) => {
                eprintln!("Use 'cognicode-mcp' binary to start the MCP server.");
                eprintln!("The MCP server uses stdio transport, not TCP ports.");
                eprintln!("Run: cognicode-mcp --cwd <workspace>");
                let _ = port;
                Ok(CommandOutput::Other)
            }
            Some(CliCommand::Refactor {
                operation,
                symbol,
                new_name,
                apply,
                plan_file,
                authorization_token,
                format,
            }) => {
                // B5.W3: `--apply` requires both `--plan-file` and the
                // out-of-band token (R-B5-W3 / AAT-B5-03).
                if *apply {
                    let plan_path = plan_file
                        .as_deref()
                        .ok_or("--apply requires --plan-file <path> (B5.W3)")?;
                    let token_value = authorization_token.as_deref().ok_or(
                        "--apply requires --authorization-token <token> \
                         received out-of-band (B5.W3 / AAT-B5-03)",
                    )?;
                    return Self::execute_refactor_apply(plan_path, token_value, format).await;
                }
                // PRF-CLI-05 / B5.W1: without --apply this preview
                // path never mutates files; the free-form preview
                // below handles a missing `--plan-file`.
                if let Some(plan_path) = plan_file.as_deref() {
                    let plan = cognicode_core::refactor::plan::load_plan_from_file(plan_path)
                        .map_err(|e| -> Box<dyn std::error::Error> {
                            format!("failed to load --plan-file {}: {}", plan_path.display(), e)
                                .into()
                        })?;
                    // TASK-220/CGH-225: persist the proposal this
                    // preview prepared; apply never recalculates it.
                    let preview = cognicode_core::refactor::preview::render_preview(
                        &plan,
                        &std::path::PathBuf::from(&plan.workspace_identity),
                    )
                    .map_err(|e| -> Box<dyn std::error::Error> {
                        format!("failed to render the preview: {e}").into()
                    })?;
                    let proposal = cognicode_core::refactor::proposal::RefactorProposal::issue(
                        &plan, &preview,
                    );
                    let proposal_path =
                        cognicode_core::refactor::proposal::proposal_path_for(plan_path);
                    cognicode_core::refactor::proposal::save_proposal_to_file(
                        &proposal,
                        &proposal_path,
                    )
                    .map_err(|e| -> Box<dyn std::error::Error> {
                        format!(
                            "failed to write the preview proposal {}: {}",
                            proposal_path.display(),
                            e
                        )
                        .into()
                    })?;
                    // CGH-240 (CQR-05): deliver the preview just
                    // rendered and persisted — exact diff included —
                    // in the requested format, bound to its proposal.
                    let text = crate::cli::plan_preview_output::render_plan_preview_output(
                        &plan,
                        &preview,
                        &proposal,
                        &proposal_path,
                        format.as_str(),
                    )?;
                    return Ok(CommandOutput::rendered(text));
                }
                Ok(Self::execute_refactor(operation, symbol, new_name.as_deref(), format).await?)
            }
            Some(CliCommand::Index { command }) => {
                // T1-5.5d: the presenter has moved to
                // `cognicode_cli::presenter` (in the bin crate).
                // The library returns `IndexResult`; the bin
                // formats it (text or JSON per `--format`). No
                // presentation logic remains here.
                let result = Self::execute_index(command).await.map_err(Box::new)?;
                Ok(CommandOutput::Index(result))
            }
            Some(CliCommand::Graph { command }) => {
                // PRF F2.W2: do NOT swallow the Graph error here.
                // PerFileStrategy and FullGraphStrategy now surface read /
                // parse / unsupported-extension failures as `Err`, and the
                // UAT (see `w2_uat_tests` below) requires those to
                // propagate so that scripts and CI can detect them.
                // The graph commands return their data; the bin formats
                // it (text or JSON per `--format`).
                let result = Self::execute_graph(command, cli.format).await?;
                Ok(CommandOutput::Graph(result))
            }
            Some(CliCommand::FindUsages {
                symbol,
                cwd,
                include_declaration,
                no_include_declaration,
                context_lines,
                format,
                quiet,
            }) => {
                // L1.4 / F0.1 — Política de errores:
                //   - exit 0: éxito (con o sin resultados)
                //   - exit 2 (via Err): uso inválido o error de backend
                //
                // `no_include_declaration` gana sobre `include_declaration`
                // (overrides_with en clap). Si ninguno aparece,
                // include_declaration=true (default).
                let include = !no_include_declaration && *include_declaration;
                Ok(
                    Self::execute_find_usages(symbol, cwd, include, *context_lines, format, *quiet)
                        .await?,
                )
            }
            Some(CliCommand::Navigate { command }) => {
                // T1-5.6a: execute_navigate returns NavigateResult so
                // the bin can dispatch text/JSON. Pre-T1-5.6a this
                // returned Other; the bin ignored the typed result.
                let result = Self::execute_navigate(command).await.map_err(Box::new)?;
                Ok(CommandOutput::Navigate(result))
            }
            Some(CliCommand::Doctor { format, cwd }) => {
                Ok(Self::execute_doctor(format, cwd).await?)
            }
            Some(CliCommand::ExportAssurance { command }) => {
                Self::execute_export_assurance(command).await?;
                Ok(CommandOutput::Other)
            }
            Some(CliCommand::Capabilities { format, json }) => {
                let effective = if *json { "json" } else { format.as_str() };
                Ok(Self::execute_capabilities(effective).await?)
            }
            Some(CliCommand::Hooks { command }) => Self::execute_hooks(command),
            Some(CliCommand::Verify {
                path,
                symbol,
                language,
                go_frontend_bin,
                pre,
                post,
                target,
                timeout_ms,
            }) => Ok(Self::execute_verify(
                path,
                symbol,
                language,
                go_frontend_bin.as_deref(),
                pre,
                post,
                target,
                *timeout_ms,
            )?),
            Some(CliCommand::VerifyModular {
                manifest,
                target,
                timeout_ms,
            }) => Ok(Self::execute_verify_modular(manifest, target, *timeout_ms)?),
            Some(CliCommand::VerifyBmc {
                path,
                symbol,
                state_var,
                init,
                assumptions,
                invariant,
                step_property,
                bound,
                harness,
                cover,
                no_sufficiency,
                target,
                timeout_ms,
            }) => Ok(Self::execute_verify_bmc(VerifyBmcArgs {
                path: path.clone(),
                symbol: symbol.clone(),
                state_var: state_var.clone(),
                init: init.clone(),
                assumptions: assumptions.clone(),
                invariant: invariant.clone(),
                step_property: step_property.clone(),
                bound: *bound,
                harness: harness.clone(),
                cover: cover.clone(),
                no_sufficiency: *no_sufficiency,
                target: target.clone(),
                timeout_ms: *timeout_ms,
            })?),

            Some(CliCommand::VerifyLoop {
                path,
                symbol,
                pre,
                invariant,
                variant,
                post,
                bound,
                harness,
                target,
                timeout_ms,
            }) => Ok(Self::execute_verify_loop(VerifyLoopArgs {
                path: path.clone(),
                symbol: symbol.clone(),
                pre: pre.clone(),
                invariant: invariant.clone(),
                variant: variant.clone(),
                post: post.clone(),
                bound: *bound,
                harness: harness.clone(),
                target: target.clone(),
                timeout_ms: *timeout_ms,
            })?),

            Some(CliCommand::AdvisoriesFetch(args)) => Ok(args.execute()),
            None => {
                info!("CogniCode CLI initialized");
                // The help, if no command was given — the tree with the
                // goals in it, so `cognicode --help` lists them.
                let mut cmd = crate::cli::goal_command::cli_command();
                let help = cmd.render_help().to_string();
                Ok(CommandOutput::rendered(format!("{help}\n")))
            }
        }
    }

    /// AFV-01 — `cognicode verify-scalar`: read the revision at `path`
    /// (file or directory of `.rs` sources), run the scalar contract
    /// use case, and render the report as one JSON document. The
    /// analyzer never executes analyzed code; the only solver is the
    /// build-selected backend (real Z3 under `smt-z3`, otherwise an
    /// explicit capability-missing state in the report).
    #[allow(clippy::too_many_arguments)] // one flag per CLI option of verify-scalar
    fn execute_verify(
        path: &PathBuf,
        symbol: &str,
        language: &str,
        go_frontend_bin: Option<&std::path::Path>,
        pre: &str,
        post: &str,
        target: &str,
        timeout_ms: u64,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        let language = cognicode_core::domain::verification::LanguageId::parse(language)
            .ok_or_else(|| -> Box<dyn std::error::Error> {
                format!("unknown --language `{language}` (expected `rust`, `go`, `kotlin`, `python`, `c` or `typescript`)")
                    .into()
            })?;
        let solver = cognicode_core::infrastructure::verification::default_solver();
        let text = match language {
            cognicode_core::domain::verification::LanguageId::Rust => {
                let sources = Self::collect_sources(path)?;
                let report = cognicode_core::application::verification::verify_symbol(
                    &sources,
                    symbol,
                    pre,
                    post,
                    target,
                    solver.as_ref(),
                    timeout_ms,
                )?;
                serde_json::to_string_pretty(&report)?
            }
            cognicode_core::domain::verification::LanguageId::Go => {
                // AFV-12: same command, same report shape, Go profile.
                let sources = Self::collect_go_sources(path)?;
                let helper = match go_frontend_bin {
                    Some(bin) => bin.to_path_buf(),
                    None => match std::env::var_os(
                        cognicode_core::infrastructure::verification::GO_FRONTEND_ENV,
                    ) {
                        Some(bin) if !bin.is_empty() => std::path::PathBuf::from(bin),
                        _ => std::path::PathBuf::from("cognicode-go-frontend"),
                    },
                };
                let report = cognicode_core::application::verification::verify_go_symbol(
                    &sources,
                    symbol,
                    pre,
                    post,
                    target,
                    solver.as_ref(),
                    timeout_ms,
                    &helper,
                )?;
                serde_json::to_string_pretty(&report)?
            }
            cognicode_core::domain::verification::LanguageId::Kotlin => {
                // AFV-13: same command, same report shape, Kotlin profile.
                // Pure source lowering: no compiler/JVM bridge is executed.
                let sources = Self::collect_kotlin_sources(path)?;
                let report = cognicode_core::application::verification::verify_kotlin_symbol(
                    &sources,
                    symbol,
                    pre,
                    post,
                    target,
                    solver.as_ref(),
                    timeout_ms,
                )?;
                serde_json::to_string_pretty(&report)?
            }
            cognicode_core::domain::verification::LanguageId::Python => {
                // AFV-14: same command, same report shape, Python
                // profile. The frontend is a pure tree-sitter parse:
                // no analyzed Python code is executed here.
                let sources = Self::collect_python_sources(path)?;
                let report = cognicode_core::application::verification::verify_python_symbol(
                    &sources,
                    symbol,
                    pre,
                    post,
                    target,
                    solver.as_ref(),
                    timeout_ms,
                )?;
                serde_json::to_string_pretty(&report)?
            }
            cognicode_core::domain::verification::LanguageId::C => {
                // AFV-16: same command, same report shape, C
                // profile. The frontend is the Clang AST candidate
                // (clang -ast-dump=json): analysis only parses and
                // type-checks; no analyzed C code is executed.
                let sources = Self::collect_c_sources(path)?;
                let report = cognicode_core::application::verification::verify_c_symbol(
                    &sources,
                    symbol,
                    pre,
                    post,
                    target,
                    solver.as_ref(),
                    timeout_ms,
                )?;
                serde_json::to_string_pretty(&report)?
            }
            cognicode_core::domain::verification::LanguageId::TypeScript => {
                // AFV-15: same command, same report shape, common
                // TypeScript/JavaScript profile. The frontend is a
                // pure tree-sitter parse: no analyzed JS/TS code is
                // executed here (no Node, no compiler).
                let sources = Self::collect_typescript_sources(path)?;
                let report = cognicode_core::application::verification::verify_typescript_symbol(
                    &sources,
                    symbol,
                    pre,
                    post,
                    target,
                    solver.as_ref(),
                    timeout_ms,
                )?;
                serde_json::to_string_pretty(&report)?
            }
        };
        Ok(CommandOutput::Rendered {
            text,
            exit_code: Some(0),
        })
    }

    /// AFV-12 — read a Go file, or a directory snapshot scanned
    /// recursively for `.go` files (plus any `go.mod`), as
    /// verification sources. Paths are snapshot-relative so the
    /// Go frontend materializes the same module layout.
    fn collect_go_sources(
        path: &PathBuf,
    ) -> Result<Vec<cognicode_core::domain::verification::SourceFile>, Box<dyn std::error::Error>>
    {
        let mut sources = Vec::new();
        if path.is_dir() {
            fn collect(dir: &std::path::Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let entry_path = entry.path();
                    let name = entry_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if entry_path.is_dir() {
                        if name != "target" && name != ".git" && !name.starts_with('.') {
                            collect(&entry_path, out)?;
                        }
                    } else if entry_path.extension().is_some_and(|e| e == "go") || name == "go.mod"
                    {
                        out.push(entry_path);
                    }
                }
                Ok(())
            }
            let mut files = Vec::new();
            collect(path, &mut files)?;
            files.sort();
            for file in files {
                let rel = file
                    .strip_prefix(path)
                    .unwrap_or(&file)
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&file)?;
                sources.push(cognicode_core::domain::verification::SourceFile { path: rel, text });
            }
        } else {
            let text = std::fs::read_to_string(path)?;
            let base = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "source.go".to_string());
            sources.push(cognicode_core::domain::verification::SourceFile { path: base, text });
        }
        Ok(sources)
    }

    /// AFV-13 — read a Kotlin file, or a directory snapshot scanned
    /// recursively for `.kt` files (plus any `cognicode.kotlin.json`
    /// module configuration), as verification sources. Paths are
    /// snapshot-relative so spans and digests name the snapshot.
    fn collect_kotlin_sources(
        path: &PathBuf,
    ) -> Result<Vec<cognicode_core::domain::verification::SourceFile>, Box<dyn std::error::Error>>
    {
        let mut sources = Vec::new();
        if path.is_dir() {
            fn collect(dir: &std::path::Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let entry_path = entry.path();
                    let name = entry_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if entry_path.is_dir() {
                        if name != "target" && name != ".git" && !name.starts_with('.') {
                            collect(&entry_path, out)?;
                        }
                    } else if entry_path.extension().is_some_and(|e| e == "kt")
                        || name == "cognicode.kotlin.json"
                    {
                        out.push(entry_path);
                    }
                }
                Ok(())
            }
            let mut files = Vec::new();
            collect(path, &mut files)?;
            files.sort();
            for file in files {
                let rel = file
                    .strip_prefix(path)
                    .unwrap_or(&file)
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&file)?;
                sources.push(cognicode_core::domain::verification::SourceFile { path: rel, text });
            }
        } else {
            let text = std::fs::read_to_string(path)?;
            let base = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "source.kt".to_string());
            sources.push(cognicode_core::domain::verification::SourceFile { path: base, text });
        }
        Ok(sources)
    }

    /// AFV-14 — read a Python file, or a directory scanned
    /// recursively for `.py` files, as verification sources. Paths
    /// are snapshot-relative so the frontend derives the same
    /// module identity the symbol names.
    fn collect_python_sources(
        path: &PathBuf,
    ) -> Result<Vec<cognicode_core::domain::verification::SourceFile>, Box<dyn std::error::Error>>
    {
        let mut sources = Vec::new();
        if path.is_dir() {
            fn collect(dir: &std::path::Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let entry_path = entry.path();
                    let name = entry_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if entry_path.is_dir() {
                        if name != "target" && name != ".git" && !name.starts_with('.') {
                            collect(&entry_path, out)?;
                        }
                    } else if entry_path.extension().is_some_and(|e| e == "py") {
                        out.push(entry_path);
                    }
                }
                Ok(())
            }
            let mut files = Vec::new();
            collect(path, &mut files)?;
            files.sort();
            for file in files {
                let rel = file
                    .strip_prefix(path)
                    .unwrap_or(&file)
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&file)?;
                sources.push(cognicode_core::domain::verification::SourceFile { path: rel, text });
            }
        } else {
            let text = std::fs::read_to_string(path)?;
            let base = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "source.py".to_string());
            sources.push(cognicode_core::domain::verification::SourceFile { path: base, text });
        }
        Ok(sources)
    }

    /// AFV-16 — read a C file, or a directory scanned recursively
    /// for `.c`/`.h` files, as verification sources. Paths are
    /// snapshot-relative so the Clang frontend materializes the
    /// same layout (quoted includes resolve between its files).
    fn collect_c_sources(
        path: &PathBuf,
    ) -> Result<Vec<cognicode_core::domain::verification::SourceFile>, Box<dyn std::error::Error>>
    {
        let mut sources = Vec::new();
        if path.is_dir() {
            fn collect(dir: &std::path::Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let entry_path = entry.path();
                    let name = entry_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if entry_path.is_dir() {
                        if name != "target" && name != ".git" && !name.starts_with('.') {
                            collect(&entry_path, out)?;
                        }
                    } else if entry_path.extension().is_some_and(|e| e == "c")
                        || entry_path.extension().is_some_and(|e| e == "h")
                    {
                        out.push(entry_path);
                    }
                }
                Ok(())
            }
            let mut files = Vec::new();
            collect(path, &mut files)?;
            files.sort();
            for file in files {
                let rel = file
                    .strip_prefix(path)
                    .unwrap_or(&file)
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&file)?;
                sources.push(cognicode_core::domain::verification::SourceFile { path: rel, text });
            }
        } else {
            let text = std::fs::read_to_string(path)?;
            let base = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "source.c".to_string());
            sources.push(cognicode_core::domain::verification::SourceFile { path: base, text });
        }
        Ok(sources)
    }


    /// AFV-15 — read a TypeScript/JavaScript file, or a directory
    /// scanned recursively for `.ts`/`.tsx`/`.js`/`.jsx`/`.mjs`/
    /// `.cjs` files, as verification sources. Paths are
    /// snapshot-relative so the frontend derives the same module
    /// identity the symbol names, and the extension picks the
    /// grammar (TypeScript vs JavaScript) per file.
    fn collect_typescript_sources(
        path: &PathBuf,
    ) -> Result<Vec<cognicode_core::domain::verification::SourceFile>, Box<dyn std::error::Error>>
    {
        const EXTS: [&str; 6] = ["ts", "tsx", "js", "jsx", "mjs", "cjs"];
        let mut sources = Vec::new();
        if path.is_dir() {
            fn collect(
                dir: &std::path::Path,
                out: &mut Vec<PathBuf>,
                exts: &[&str; 6],
            ) -> std::io::Result<()> {
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let entry_path = entry.path();
                    let name = entry_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if entry_path.is_dir() {
                        if name != "target"
                            && name != "node_modules"
                            && name != ".git"
                            && !name.starts_with('.')
                        {
                            collect(&entry_path, out, exts)?;
                        }
                    } else if entry_path
                        .extension()
                        .is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
                    {
                        out.push(entry_path);
                    }
                }
                Ok(())
            }
            let mut files = Vec::new();
            collect(path, &mut files, &EXTS)?;
            files.sort();
            for file in files {
                let rel = file
                    .strip_prefix(path)
                    .unwrap_or(&file)
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&file)?;
                sources.push(cognicode_core::domain::verification::SourceFile { path: rel, text });
            }
        } else {
            let text = std::fs::read_to_string(path)?;
            let base = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "source.ts".to_string());
            sources.push(cognicode_core::domain::verification::SourceFile { path: base, text });
        }
        Ok(sources)
    }

            files.sort();
            for file in files {
                let rel = file
                    .strip_prefix(path)
                    .unwrap_or(&file)
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&file)?;
                sources.push(cognicode_core::domain::verification::SourceFile { path: rel, text });
            }
        } else {
            let text = std::fs::read_to_string(path)?;
            let base = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "source.c".to_string());
                .unwrap_or_else(|| "source.ts".to_string());
            sources.push(cognicode_core::domain::verification::SourceFile { path: base, text });
        }
        Ok(sources)
    }

    /// Read a Rust file, or a directory scanned recursively for
    /// `.rs` files, as verification sources (AFV-01/AFV-02 shared).
    fn collect_sources(
        path: &PathBuf,
    ) -> Result<Vec<cognicode_core::domain::verification::SourceFile>, Box<dyn std::error::Error>>
    {
        let mut sources = Vec::new();
        if path.is_dir() {
            fn collect(dir: &std::path::Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let entry_path = entry.path();
                    let name = entry_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if entry_path.is_dir() {
                        if name != "target" && name != ".git" && !name.starts_with('.') {
                            collect(&entry_path, out)?;
                        }
                    } else if entry_path.extension().is_some_and(|e| e == "rs") {
                        out.push(entry_path);
                    }
                }
                Ok(())
            }
            let mut files = Vec::new();
            collect(path, &mut files)?;
            files.sort();
            for file in files {
                let text = std::fs::read_to_string(&file)?;
                sources.push(cognicode_core::domain::verification::SourceFile {
                    path: file.display().to_string(),
                    text,
                });
            }
        } else {
            let text = std::fs::read_to_string(path)?;
            sources.push(cognicode_core::domain::verification::SourceFile {
                path: path.display().to_string(),
                text,
            });
        }
        Ok(sources)
    }

    /// AFV-02 — `cognicode verify-bmc`: bounded model checking of
    /// one transition symbol. The analyzer never executes analyzed
    /// code; witnesses are replayed only through the lowered IR
    /// inside the pure checker. The only solver is the
    /// build-selected backend (real Z3 under `smt-z3`, otherwise an
    /// explicit `unsupported` state in the report).
    fn execute_verify_bmc(
        args: VerifyBmcArgs,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        let sources = Self::collect_sources(&args.path)?;
        let mut covers = Vec::with_capacity(args.cover.len());
        for raw in &args.cover {
            let invalid = || -> Box<dyn std::error::Error> {
                format!("invalid --cover `{raw}` (expected name@step:expr)").into()
            };
            let (name, rest) = raw.split_once('@').ok_or_else(invalid)?;
            let (step, expr) = rest.split_once(':').ok_or_else(invalid)?;
            let at_step: usize = step.parse().map_err(|_| invalid())?;
            covers.push(cognicode_core::application::verification::BmcCoverText {
                name: name.to_string(),
                at_step,
                expr: expr.to_string(),
            });
        }
        let texts = cognicode_core::application::verification::BmcTexts {
            harness: args.harness,
            bound: args.bound,
            state_var: args.state_var,
            initial: args.init,
            assumptions: args.assumptions,
            invariant: args.invariant,
            step_property: args.step_property,
            covers,
            check_sufficiency: !args.no_sufficiency,
        };
        let solver = cognicode_core::infrastructure::verification::default_solver();
        let report = cognicode_core::application::verification::verify_bmc_symbol(
            &sources,
            &args.symbol,
            &texts,
            &args.target,
            solver.as_ref(),
            args.timeout_ms,
        )?;
        let text = serde_json::to_string_pretty(&report)?;
        Ok(CommandOutput::Rendered {
            text,
            exit_code: Some(0),
        })
    }

    /// AFV-10 — `cognicode verify-loop`: loop-invariant checking
    /// of one `while`-loop symbol. The analyzer never executes
    /// analyzed code; witnesses are replayed only through the
    /// lowered IR inside the pure checker. The only solver is the
    /// build-selected backend (real Z3 under `smt-z3`, otherwise an
    /// explicit `unsupported` state in the report).
    fn execute_verify_loop(
        args: VerifyLoopArgs,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        let sources = Self::collect_sources(&args.path)?;
        let texts = cognicode_core::application::verification::LoopTexts {
            harness: args.harness,
            bound: args.bound,
            pre: args.pre,
            invariant: args.invariant,
            variant: args.variant,
            post: args.post,
        };
        let solver = cognicode_core::infrastructure::verification::default_solver();
        let report = cognicode_core::application::verification::verify_loop_symbol(
            &sources,
            &args.symbol,
            &texts,
            &args.target,
            solver.as_ref(),
            args.timeout_ms,
        )?;
        let text = serde_json::to_string_pretty(&report)?;
        Ok(CommandOutput::Rendered {
            text,
            exit_code: Some(0),
        })
    }

    /// AFV-03 — `cognicode verify-modular`: read the JSON manifest,
    /// run the modular refinement use case, and render the outcome
    /// (per-callee reports + caller report) as one JSON document.
    /// Manifest/contract errors propagate as `Err`; a produced
    /// outcome exits 0 whatever its logical states say.
    fn execute_verify_modular(
        manifest_path: &PathBuf,
        target: &str,
        timeout_ms: u64,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        let text = std::fs::read_to_string(manifest_path)?;
        let manifest: cognicode_core::application::modular_verification::ModularManifest =
            serde_json::from_str(&text)?;
        let solver = cognicode_core::infrastructure::verification::default_solver();
        let outcome = cognicode_core::application::modular_verification::verify_modular_manifest(
            &manifest,
            target,
            solver.as_ref(),
            timeout_ms,
        )?;
        let text = serde_json::to_string_pretty(&outcome)?;
        Ok(CommandOutput::Rendered {
            text,
            exit_code: Some(0),
        })
    }

    /// Execute index subcommand
    ///
    /// T1-5.3c migration: returns `Result<IndexResult, IndexError>`
    /// instead of `Result<(), Box<dyn Error>>`. The function no
    /// longer prints to stdout; the caller in `execute()` invokes
    /// the presenter (T1-5.5 will move that into the bin's own
    /// module, but for T1-5.3c it lives here so the output
    /// remains byte-identical with the pre-migration version).
    async fn execute_index(command: &IndexCommand) -> Result<IndexResult, IndexError> {
        match command {
            IndexCommand::Build { path, strategy } => {
                tracing::info!(
                    target: "cli.index.build",
                    strategy = %strategy,
                    path = %path,
                    "building index"
                );
                let start = Instant::now();
                let dir = PathBuf::from(path);
                // The factory is the authority on which names index a
                // project. A name that is not offered is refused with
                // the names that are: the command must not report a
                // successful index over a strategy that indexed nothing.
                let mut strategy_box =
                    GraphStrategyFactory::create(strategy).map_err(|e| IndexError::Build {
                        path: dir.clone(),
                        strategy: strategy.to_string(),
                        source: Box::new(e),
                    })?;

                strategy_box
                    .build_index(&dir)
                    .map_err(|e| IndexError::Build {
                        path: dir.clone(),
                        strategy: strategy.to_string(),
                        source: Box::new(e),
                    })?;
                let elapsed_ms = start.elapsed().as_millis();
                Ok(IndexResult::Build {
                    path: dir,
                    strategy: strategy.to_string(),
                    elapsed_ms,
                })
            }
            IndexCommand::Query { symbol, path } => {
                tracing::info!(
                    target: "cli.index.query",
                    symbol = %symbol,
                    path = %path,
                    "querying symbol"
                );
                let mut strategy = LightweightStrategy::new();
                let dir = PathBuf::from(path);

                strategy.build_index(&dir).map_err(|e| IndexError::Query {
                    symbol: symbol.clone(),
                    path: dir.clone(),
                    source: Box::new(e),
                })?;
                let locations = strategy.query_symbols(symbol);
                if locations.is_empty() {
                    Ok(IndexResult::QueryEmpty {
                        symbol: symbol.clone(),
                        path: dir,
                    })
                } else {
                    Ok(IndexResult::published_query(
                        symbol.clone(),
                        dir,
                        &locations,
                    ))
                }
            }
            IndexCommand::Outline {
                file,
                include_private,
                include_tests,
            } => {
                tracing::info!(
                    target: "cli.index.outline",
                    file = %file,
                    "getting outline"
                );
                let source = std::fs::read_to_string(file).map_err(|e| IndexError::Outline {
                    file: PathBuf::from(file),
                    source: e,
                })?;
                let language = Language::from_extension(std::path::Path::new(file).extension())
                    .unwrap_or(Language::Rust);

                let outline = cognicode_core::infrastructure::semantic::build_outline(
                    &source,
                    file,
                    language,
                    *include_private,
                    *include_tests,
                );

                Ok(IndexResult::published_outline(
                    file.clone().into(),
                    &outline,
                ))
            }
            IndexCommand::SymbolCode {
                file,
                line,
                column,
                include_doc: _,
            } => {
                tracing::info!(
                    target: "cli.index.symbol_code",
                    file = %file,
                    line = line,
                    column = column,
                    "getting symbol code"
                );
                let service = SymbolCodeService::new();

                let code = service.get_symbol_code(file, *line, *column).map_err(|e| {
                    IndexError::SymbolCode {
                        file: file.clone().into(),
                        line: *line,
                        column: *column,
                        source: Box::<dyn std::error::Error + Send + Sync>::from(
                            std::io::Error::other(e),
                        ),
                    }
                })?;
                Ok(IndexResult::SymbolCode {
                    file: file.clone().into(),
                    line: *line,
                    column: *column,
                    start_line: code.start_line,
                    end_line: code.end_line,
                    doc: code.docstring,
                    code: code.code,
                })
            }
        }
    }

    /// Execute graph subcommand
    async fn execute_graph(
        command: &GraphCommand,
        output_format: Format,
    ) -> Result<GraphResult, Box<dyn std::error::Error>> {
        use crate::cli::result::{
            DepthBucket, DepthEntry, GraphResult as GR, HotPathEntry, PathHop, SymbolRef,
        };
        match command {
            GraphCommand::OnDemand {
                symbol,
                depth,
                direction,
                path,
            } => {
                let start = Instant::now();
                // The progress line belongs to the presenter: this
                // function returns the data and the bin formats it.

                let dir = PathBuf::from(path);
                let mut strategy = OnDemandStrategy::new();

                if let Err(e) = strategy.build_index(&dir) {
                    eprintln!("Error building index: {}", e);
                    return Err(Box::new(e));
                }

                let dir_enum = match direction.to_lowercase().as_str() {
                    "in" => TraversalDirection::Callers,
                    "out" => TraversalDirection::Callees,
                    _ => TraversalDirection::Both,
                };

                let result = strategy.build_subgraph(symbol, *depth, dir_enum);
                let elapsed = start.elapsed().as_millis();

                let final_result = GR::OnDemand {
                    symbol: symbol.clone(),
                    depth: *depth,
                    direction: direction.clone(),
                    elapsed_ms: elapsed,
                    root_name: result.root_symbol.name().to_string(),
                    root_file: result.root_symbol.location().file().to_string(),
                    root_line: published_line(result.root_symbol.location().line()),
                    root_column: published_column(result.root_symbol.location().column()),
                    entries_len: result.entries.len(),
                };
                // T1-5.4i: text formatting is in the presenter.
                Ok(final_result)
            }
            GraphCommand::PerFile { file } => {
                let strategy = PerFileStrategy::new();
                let file_path = PathBuf::from(file);

                match strategy.build_local_graph(&file_path) {
                    Ok((graph, pending)) => {
                        let symbols = graph.symbol_count();
                        let edges = graph.edge_count();
                        // The references the file states and nobody declared
                        // are part of the answer, not a footnote: the counts
                        // say how much the graph holds, and these say what the
                        // file states that the graph does not hold.
                        let pending_references: Vec<coverage::PendingReferenceInfo> = pending
                            .iter()
                            .map(coverage::PendingReferenceInfo::from_reference)
                            .collect();
                        let result = GR::PerFile {
                            file: file.clone(),
                            symbols,
                            dependencies: edges,
                            pending_references: pending_references.clone(),
                        };
                        // They go to stderr, like the pending references of
                        // the full graph do: stdout is the machine-readable
                        // stream and its byte shape is pinned. The same
                        // owner writes them, so the same bound applies to
                        // them: a file that states ten thousand references
                        // nobody declared does not write ten thousand lines
                        // to stderr.
                        let mut err = std::io::stderr();
                        let _ = crate::cli::presenter_bridge::report_graph_detail(
                            &[],
                            &pending_references,
                            &mut err,
                        );
                        // T1-5.4c: text formatting is in the
                        // presenter. The function still emits
                        // the text (T1-5.5 will move it to the
                        // bin); the snapshot test pins the
                        // byte stream.
                        Ok(result)
                    }
                    Err(e) => {
                        eprintln!("Error building per-file graph: {}", e);
                        Err(Box::new(e))
                    }
                }
            }
            GraphCommand::Full {
                rebuild,
                format: _format,
                path,
            } => {
                let _start = Instant::now();
                // T1-5.5d: the per-subcommand --format on
                // GraphCommand::Full is now ignored; the top-level
                // --format on Cli is canonical. Progress always goes
                // to stderr so stdout stays clean for `cogh ... | jq`.
                eprintln!(
                    "Building full project graph at: {}{}",
                    path,
                    if *rebuild { " (rebuild)" } else { "" }
                );

                // CU-1.3: the use case runs through the consumer facade
                // (ServiceAnalyzer implements the Analyze port); the CLI is
                // a presenter. Same AnalysisService pipeline underneath
                // (PRF-EXT-02 / H-03 constraint preserved).
                //
                // The CLI names the user's cache: what it calculates is kept
                // there, and the next run over the same tree is served. The
                // daemon's word, when there is one, is asked by the
                // analyzer the CLI builds.
                let dir = PathBuf::from(&path);
                let analyzer = crate::cli::analyzer::cli_analyzer(&dir);
                let basis =
                    analysis_basis::AnalysisBasis::for_workspace(std::path::PathBuf::from(&path));
                let outcome = analysis_basis::Analyze::execute(
                    &analyzer,
                    &basis,
                    analysis_basis::AnalysisOp::GraphFull {
                        path: dir.clone(),
                        rebuild: *rebuild,
                    },
                );

                match outcome.state() {
                    analysis_basis::OutcomeState::Failed => {
                        let msg = outcome
                            .error()
                            .map(|e| e.message.clone())
                            .unwrap_or_else(|| "unknown build failure".to_string());
                        eprintln!("Error building full graph: {}", msg);
                        Err(msg.into())
                    }
                    _ => {
                        let result = crate::cli::presenter_bridge::present_graph_full(
                            &outcome, path, *rebuild,
                        );
                        crate::cli::presenter_bridge::report_graph_full(&outcome, &result);
                        Ok(result)
                    }
                }
            }
            GraphCommand::HotPaths {
                limit,
                min_fan_in,
                path,
            } => {
                let start = Instant::now();

                let dir = PathBuf::from(path);
                // The graph comes from the same authority the MCP uses.
                let graph = project_graph_of(&dir)?.graph;

                // The question has one owner: the MCP asks it too, and both
                // publish the same table. The threshold is applied BEFORE
                // the cut — cutting first published fewer hot paths than
                // the project had.
                let entries = AnalysisService::hot_paths(&graph, *limit, *min_fan_in);

                let elapsed = start.elapsed().as_millis();
                let result = GR::HotPaths {
                    path: path.clone(),
                    limit: *limit,
                    min_fan_in: *min_fan_in,
                    entries: entries
                        .into_iter()
                        .map(|hp| HotPathEntry {
                            name: hp.name,
                            fan_in: hp.fan_in,
                            fan_out: hp.fan_out,
                            file: hp.file,
                            line: hp.line,
                        })
                        .collect(),
                    elapsed_ms: elapsed,
                };
                // T1-5.4e: text formatting is in the presenter.
                Ok(result)
            }
            GraphCommand::EntryPoints { path } => {
                let start = Instant::now();

                let dir = PathBuf::from(path);
                // The graph comes from the same authority the MCP uses.
                let graph = project_graph_of(&dir)?.graph;

                // The question has one owner: the MCP asks it too, with
                // the same default filter (executable production roots).
                // The list used to stop at twenty without saying so.
                let entry_points = graph_queries::entry_points_filtered(
                    &graph,
                    &graph_queries::EntryPointFilter::default(),
                );
                let total = entry_points.len();
                let entry_refs: Vec<SymbolRef> = entry_points
                    .iter()
                    .map(|sym| SymbolRef {
                        name: sym.name().to_string(),
                        file: sym.location().file().to_string(),
                        line: published_line(sym.location().line()),
                        column: published_column(sym.location().column()),
                    })
                    .collect();
                let elapsed = start.elapsed().as_millis();
                let result = GR::EntryPoints {
                    path: path.clone(),
                    symbols: entry_refs,
                    total,
                    elapsed_ms: elapsed,
                };
                // T1-5.4d: text formatting is in the presenter.
                Ok(result)
            }
            GraphCommand::LeafFunctions { path } => {
                let start = Instant::now();

                let dir = PathBuf::from(path);
                // The graph comes from the same authority the MCP uses.
                let graph = project_graph_of(&dir)?.graph;

                // The question has one owner: the MCP asks it too. Every
                // leaf function is published — the list used to stop at
                // twenty without saying so.
                let leaves = AnalysisService::leaf_functions(&graph);
                let total = leaves.len();
                let leaf_refs: Vec<SymbolRef> = leaves
                    .iter()
                    .map(|sym| SymbolRef {
                        name: sym.name().to_string(),
                        file: sym.location().file().to_string(),
                        line: published_line(sym.location().line()),
                        column: published_column(sym.location().column()),
                    })
                    .collect();
                let elapsed = start.elapsed().as_millis();
                let result = GR::LeafFunctions {
                    path: path.clone(),
                    symbols: leaf_refs,
                    total,
                    elapsed_ms: elapsed,
                };
                // T1-5.4d: text formatting is in the presenter.
                Ok(result)
            }
            GraphCommand::TracePath {
                from,
                from_id,
                to,
                to_id,
                max_depth,
                path,
            } => {
                let start = Instant::now();
                // Progress line: the presenter can't reproduce it (the
                // variant doesn't carry the project path), so the
                // function that calculates it writes it.
                let (from_name, to_name, path) = crate::cli::graph_cmd::trace_path_names(
                    from.as_deref(),
                    to.as_deref(),
                    path.as_deref(),
                    from_id.as_deref(),
                    to_id.as_deref(),
                );
                progress_line(
                    output_format,
                    &format!(
                        "Tracing path from '{}' to '{}' in: {}",
                        from_name.or(from_id.as_deref()).unwrap_or(""),
                        to_name.or(to_id.as_deref()).unwrap_or(""),
                        path
                    ),
                );

                let dir = PathBuf::from(path);
                // The graph comes from the same authority the MCP uses.
                let graph = project_graph_of(&dir)?.graph;

                // The question has one owner: the MCP asks it too. A name
                // means the symbol that carries it — the trace used to
                // demand a fully qualified name and answered "not found"
                // for the simple name the MCP answers. A qualified id
                // names the declaration directly, for homonyms.
                let (from_qualified, from_display) = crate::cli::graph_cmd::qualified_target(
                    &graph,
                    from_name,
                    from_id.as_deref(),
                    "graph trace-path",
                    "FROM",
                    "--from-id",
                )?;
                let (to_qualified, to_display) = crate::cli::graph_cmd::qualified_target(
                    &graph,
                    to_name,
                    to_id.as_deref(),
                    "graph trace-path",
                    "TO",
                    "--to-id",
                )?;
                let path_result = match AnalysisService::trace_path_between(
                    &graph,
                    &from_qualified,
                    &to_qualified,
                    *max_depth,
                ) {
                    Some(symbols) => {
                        let mut hops: Vec<PathHop> = Vec::new();
                        for (i, sym) in symbols.iter().enumerate() {
                            hops.push(PathHop {
                                position: (i + 1) as u32,
                                name: sym.name().to_string(),
                                file: sym.location().file().to_string(),
                                line: published_line(sym.location().line()),
                            });
                        }
                        GR::TracePathFound {
                            from: from_display,
                            to: to_display,
                            hops,
                            elapsed_ms: 0, // filled in below
                        }
                    }
                    None => GR::TracePathNotFound {
                        from: from_display,
                        to: to_display,
                        elapsed_ms: 0, // filled in below
                    },
                };
                let elapsed = start.elapsed().as_millis();
                // T1-5.4b: fill elapsed_ms in the result we just built.
                let final_result = match path_result {
                    GR::TracePathFound { from, to, hops, .. } => GR::TracePathFound {
                        from,
                        to,
                        hops,
                        elapsed_ms: elapsed,
                    },
                    GR::TracePathNotFound { from, to, .. } => GR::TracePathNotFound {
                        from,
                        to,
                        elapsed_ms: elapsed,
                    },
                    _ => unreachable!(),
                };
                // T1-5.4g: result block + summary in the
                // presenter (now lives in cognicode-cli::presenter).
                // The progress line above is NOT part of the
                // snapshot (it can't be: the variant doesn't
                // carry the project path).
                Ok(final_result)
            }
            GraphCommand::Mermaid { path, format } => {
                // A name the graph cannot publish is a refusal, and the
                // refusal names what the command does publish.
                let requested = format.as_str();
                let format = mermaid_format::resolve(requested)?;

                let start = Instant::now();
                // Progress line: the presenter can't reproduce it (the
                // variant doesn't carry the project path).
                progress_line(
                    output_format,
                    &format!("Exporting to Mermaid format from: {}", path),
                );

                let dir = PathBuf::from(path);
                // The root is checked before the walk so the failure is
                // not disguised as partial coverage — the same answer
                // `graph full` and the MCP `build_graph` handler already
                // give.
                if !dir.is_dir() {
                    return Err(format!("Directory does not exist: {}", dir.display()).into());
                }

                // The graph comes from the same authority the MCP uses.
                let graph = project_graph_of(&dir)?.graph;

                // There is one renderer and this is it: the diagram the
                // CLI publishes is the diagram the MCP publishes for the
                // same project.
                let options = cognicode_core::domain::aggregates::call_graph::MermaidOptions {
                    root: None,
                    max_depth: 0,
                    theme: None,
                    format: Some(format),
                    module_filter: None,
                };
                let diagram = AnalysisService::mermaid_diagram(&graph, &options);
                let mermaid = diagram.code;
                let diagram_len = mermaid.len();
                let elapsed = start.elapsed().as_millis();
                let truncated = format.is_source() && diagram_len > 2000;
                let result = GR::Mermaid {
                    path: path.clone(),
                    diagram: mermaid,
                    diagram_len,
                    format: requested.to_string(),
                    resolved_format: format,
                    truncated,
                    elapsed_ms: elapsed,
                };
                // T1-5.4h: text formatting is in the presenter.
                Ok(result)
            }
            GraphCommand::Hierarchy {
                symbol,
                symbol_id,
                depth,
                direction,
                path,
            } => {
                let start = Instant::now();
                // Progress line: the presenter can't reproduce it (the
                // variant doesn't carry the project path).
                let (symbol_name, path) = crate::cli::graph_cmd::name_and_path(
                    symbol.as_deref(),
                    path.as_deref(),
                    symbol_id.as_deref(),
                );
                progress_line(
                    output_format,
                    &format!(
                        "Getting call hierarchy for '{}' (depth={}, direction={}) in: {}",
                        symbol_name.or(symbol_id.as_deref()).unwrap_or(""),
                        depth,
                        direction,
                        path
                    ),
                );

                let dir = PathBuf::from(path);
                // The graph comes from the same authority the MCP uses.
                let built = project_graph_of(&dir)?;
                let graph = built.graph;

                let dir_enum = match direction.to_lowercase().as_str() {
                    "in" => graph_queries::Direction::Callers,
                    "out" => graph_queries::Direction::Callees,
                    _ => graph_queries::Direction::Both,
                };

                // The question has one owner: the MCP asks it too. A
                // qualified id names the declaration directly; a name
                // goes through the same resolution the MCP uses.
                let (root_id, display) = crate::cli::graph_cmd::qualified_target(
                    &graph,
                    symbol_name,
                    symbol_id.as_deref(),
                    "graph hierarchy",
                    "SYMBOL",
                    "--symbol-id",
                )?;
                let entries =
                    AnalysisService::call_hierarchy_by_id(&graph, &root_id, *depth, dir_enum)
                        .map_err(|e| -> Box<dyn std::error::Error> { Box::new(e) })?;

                let root =
                    graph
                        .get_symbol(&root_id)
                        .ok_or_else(|| -> Box<dyn std::error::Error> {
                            format!("Symbol '{display}' is not in the project graph").into()
                        })?;

                let elapsed = start.elapsed().as_millis();

                let mut by_depth: std::collections::HashMap<u32, Vec<_>> =
                    std::collections::HashMap::new();
                for entry in &entries {
                    by_depth.entry(entry.depth).or_default().push(entry);
                }
                let mut buckets: Vec<DepthBucket> = Vec::new();
                for depth in 1..=*depth {
                    if let Some(entries) = by_depth.get(&depth) {
                        // Every entry is published: the bucket used to stop
                        // at five without saying so.
                        let depth_entries: Vec<DepthEntry> = entries
                            .iter()
                            .map(|entry| DepthEntry {
                                name: entry.name.clone(),
                                direction: entry.direction.as_str().to_string(),
                                file: entry.file.clone(),
                                line: entry.line,
                            })
                            .collect();
                        buckets.push(DepthBucket {
                            depth,
                            entries: depth_entries,
                        });
                    }
                }
                let final_result = GR::Hierarchy {
                    symbol: display,
                    depth: *depth,
                    direction: direction.clone(),
                    root_file: root.location().file().to_string(),
                    root_line: published_line(root.location().line()),
                    root_column: published_column(root.location().column()),
                    buckets,
                    total_entries: entries.len(),
                    coverage: coverage::CoverageInfo::of(&built.coverage),
                    elapsed_ms: elapsed,
                };
                // T1-5.4j: text formatting is in the
                // presenter (the result block + summary; the
                // progress line above stays in the function).
                Ok(final_result)
            }
            GraphCommand::Complexity { path } => {
                let start = Instant::now();

                let dir = PathBuf::from(path);
                // The graph comes from the same authority the MCP uses.
                let graph = project_graph_of(&dir)?.graph;

                let analyzer = CallGraphAnalyzer::new();
                let complexity = analyzer.calculate_complexity(&graph);

                let elapsed = start.elapsed().as_millis();
                use crate::cli::result::ComplexityMetrics;
                let result = GR::Complexity {
                    path: path.clone(),
                    metrics: ComplexityMetrics {
                        total_symbols: complexity.total_symbols,
                        total_edges: complexity.total_edges,
                        max_depth: complexity.max_depth,
                        cyclomatic_complexity: complexity.cyclomatic_complexity,
                        high_fan_out_count: complexity.high_fan_out_count,
                        medium_fan_out_count: complexity.medium_fan_out_count,
                        low_fan_out_count: complexity.low_fan_out_count,
                        entry_point_count: complexity.entry_point_count,
                        leaf_function_count: complexity.leaf_function_count,
                    },
                    elapsed_ms: elapsed,
                };
                // T1-5.4f: text formatting is in the presenter.
                Ok(result)
            }
            GraphCommand::Impact {
                symbol,
                symbol_id,
                path,
            } => {
                let start = Instant::now();
                // Progress line: the presenter can't reproduce it (the
                // variant doesn't carry the project path).
                let (symbol_name, path) = crate::cli::graph_cmd::name_and_path(
                    symbol.as_deref(),
                    path.as_deref(),
                    symbol_id.as_deref(),
                );
                progress_line(
                    output_format,
                    &format!(
                        "Analyzing impact of changing '{}' in: {}",
                        symbol_name.or(symbol_id.as_deref()).unwrap_or(""),
                        path
                    ),
                );

                let dir = PathBuf::from(path);
                // The graph comes from the same authority the MCP uses.
                let built = project_graph_of(&dir)?;
                let graph = built.graph;

                // The same question, answered by the same function the MCP and
                // the workspace session call. A qualified id names the
                // declaration directly, for homonyms.
                let (qualified, display) = crate::cli::graph_cmd::qualified_target(
                    &graph,
                    symbol_name,
                    symbol_id.as_deref(),
                    "graph impact",
                    "SYMBOL",
                    "--symbol-id",
                )
                .map_err(|e| -> Box<dyn std::error::Error> {
                    // This command has always published the graph
                    // error's sentence, not its debug form.
                    match e.downcast_ref::<
                        cognicode_core::application::services::graph_queries::GraphQueryError,
                    >() {
                        Some(graph_error) => graph_error.to_string().into(),
                        None => e,
                    }
                })?;
                let impact = AnalysisService::impact_of_id(&graph, &qualified)
                    .map_err(|e| -> Box<dyn std::error::Error> { e.to_string().into() })?;

                let elapsed = start.elapsed().as_millis();

                let result = GR::impact_of(impact, display, &built.coverage, elapsed);
                // T1-5.4l: text formatting is in the
                // presenter.
                Ok(result)
            }
            GraphCommand::ImpactComposite {
                symbol,
                depth: _,
                path,
            } => {
                // B4.W5 — Composite impact query. INVESTIGATIVE,
                // NOT AUTHORITATIVE. The result carries
                // `verdict_refused: true` precisely so the caller
                // cannot treat it as a verdict (R-B4-W5). Emitted as
                // a JSON object via stdout (T1-5.4 pre-migration
                // pattern for sub-commands not yet migrated to
                // `GraphResult`).
                use cognicode_core::impact::composite::{CompositeImpactQuery, execute_composite};
                use cognicode_core::interface::symbol_identity::SymbolId;
                use std::ops::Range;
                use std::path::PathBuf;

                // Build the SymbolId the catalog will look up by
                // qualified_name. The `file_path`/`byte_range` are
                // best-effort defaults; the agent that wants precise
                // location should pass a real symbol identity via a
                // future rich input.
                let symbol_id = SymbolId {
                    qualified_name: symbol.clone(),
                    file_path: PathBuf::from(path.clone()),
                    byte_range: Range { start: 0, end: 0 },
                };
                let query = CompositeImpactQuery {
                    symbol: symbol_id,
                    workspace_root: PathBuf::from(path),
                    depth_limit: None,
                };
                let result = execute_composite(&query);

                // The composite answer has a shape of its own — it is
                // the query's own answer, not a graph summary — so it
                // travels as it is and the presenter writes it once.
                //
                // It used to be printed here AND returned as a
                // `PerFile` with nothing in it, so the command
                // published two documents: the answer, and a second
                // one that described no graph at all.
                //
                // `verdict_refused: true` travels as the JSON
                // `true` literal — the consumer can pattern-match
                // it without parsing the response.
                let body =
                    serde_json::to_string(&result).map_err(|e| -> Box<dyn std::error::Error> {
                        Box::new(std::io::Error::other(e))
                    })?;
                Ok(GR::CompositeImpact { body })
            }
            GraphCommand::Query {
                question,
                max_depth,
                budget,
                path,
            } => {
                // The question has one owner: the MCP asks it too, and
                // both walk the same traversal.
                crate::cli::graph_cmd::run_query(question, *max_depth, *budget, path)
            }
        }
    }

    /// Parse a "file:line:column" position string into parts
    fn parse_position(position: &str) -> Result<(String, u32, u32), Box<dyn std::error::Error>> {
        let parts: Vec<&str> = position.rsplitn(3, ':').collect();
        if parts.len() != 3 {
            return Err(format!(
                "Invalid position '{}': expected file:line:column (e.g. src/main.rs:42:10)",
                position
            )
            .into());
        }
        // rsplitn gives reversed order: column, line, file
        let column: u32 = parts[0]
            .parse()
            .map_err(|_| format!("Invalid column in '{}'", position))?;
        let line: u32 = parts[1]
            .parse()
            .map_err(|_| format!("Invalid line in '{}'", position))?;
        let file = parts[2].to_string();
        Ok((file, line, column))
    }

    /// Execute navigate subcommand
    ///
    /// T1-5.6a: returns `Result<NavigateResult, NavigateError>` so the
    /// bin (cognicode-cli) can dispatch text/JSON via the presenter.
    /// Before T1-5.6a this returned `Result<(), Box<dyn Error>>` and
    /// the text was emitted by ~25 inline `println!` calls; the bin
    /// had no way to choose `--format json` for navigate.
    ///
    /// El `eprintln!("Error: {}", e)` se mantiene inline en cada brazo
    /// (decisión T1-5.4: los warnings tipo partial-warning van a
    /// stderr). El error estructurado que el bin recibe sigue siendo
    /// `NavigateError::Backend { operation, file, line, column,
    /// workspace, source }` (preserva la chain vía `#[source]`).
    async fn execute_navigate(command: &NavigateCommand) -> Result<NavigateResult, NavigateError> {
        use crate::cli::result::{DefinitionLocation, HoverResult, NavigateResult, ReferenceEntry};
        use cognicode_core::domain::traits::code_intelligence::Reference as DomainReference;
        use cognicode_core::domain::value_objects::Location;
        use cognicode_core::interface::composition::code_intelligence_provider;
        use std::path::Path;

        match command {
            NavigateCommand::Definition { position, path } => {
                let (file, line, column) =
                    Self::parse_position(position).map_err(|_| NavigateError::InvalidPosition {
                        position: position.clone(),
                    })?;

                let workspace = Path::new(path);
                let provider = code_intelligence_provider(workspace);
                // The position the user typed is the line a person
                // reads, and the code-intelligence paths speak that
                // base: the line travels to the backend as it is.
                // The arithmetic that used to sit here (`line - 1` on
                // the way in) asked the backend about the line above
                // the one the user named.
                let location = Location::new(file.clone(), line, column);

                let (def_location, note) = match provider.get_definition_with_note(&location).await
                {
                    Ok(answer) => (
                        answer.value.map(|def| DefinitionLocation {
                            file: def.file().to_string(),
                            // The backend answers in the base the product
                            // publishes, so the data side carries it as it
                            // is and the presenter does no arithmetic.
                            line: def.line(),
                            column: def.column(),
                        }),
                        answer.note,
                    ),
                    Err(e) => {
                        // Decisión T1-5.4: los errores del backend
                        // van a stderr como partial-warning. El
                        // caller aún recibe el error estructurado
                        // para formatear la salida de error en el
                        // bin y propagarlo como exit code != 0.
                        eprintln!("Error: {}", e);
                        return Err(NavigateError::Backend {
                            operation: "definition",
                            file: file.clone(),
                            line,
                            column,
                            workspace: path.clone(),
                            source: Box::new(e),
                        });
                    }
                };

                Ok(NavigateResult::Definition {
                    file,
                    line,
                    column,
                    workspace: path.clone(),
                    location: def_location,
                    note,
                })
            }
            NavigateCommand::Hover { position, path } => {
                let (file, line, column) =
                    Self::parse_position(position).map_err(|_| NavigateError::InvalidPosition {
                        position: position.clone(),
                    })?;

                let workspace = Path::new(path);
                let provider = code_intelligence_provider(workspace);
                // The position the user typed is the line a person
                // reads, and the code-intelligence paths speak that
                // base: the line travels to the backend as it is.
                let location = Location::new(file.clone(), line, column);

                let (hover_info, note) = match provider.hover_with_note(&location).await {
                    Ok(answer) => (
                        answer.value.map(|info| HoverResult {
                            type_info: info.content,
                            documentation: info.documentation,
                        }),
                        answer.note,
                    ),
                    Err(e) => {
                        eprintln!("Error: {}", e);
                        return Err(NavigateError::Backend {
                            operation: "hover",
                            file: file.clone(),
                            line,
                            column,
                            workspace: path.clone(),
                            source: Box::new(e),
                        });
                    }
                };

                Ok(NavigateResult::Hover {
                    file,
                    line,
                    column,
                    workspace: path.clone(),
                    info: hover_info,
                    note,
                })
            }
            NavigateCommand::References {
                position,
                include_declaration,
                path,
            } => {
                let (file, line, column) =
                    Self::parse_position(position).map_err(|_| NavigateError::InvalidPosition {
                        position: position.clone(),
                    })?;

                let workspace = Path::new(path);
                let provider = code_intelligence_provider(workspace);
                // The position the user typed is the line a person
                // reads, and the code-intelligence paths speak that
                // base: the line travels to the backend as it is.
                let location = Location::new(file.clone(), line, column);

                let (refs, note): (Vec<DomainReference>, Option<String>) = match provider
                    .find_references_with_note(&location, *include_declaration)
                    .await
                {
                    Ok(answer) => (answer.value, answer.note),
                    Err(e) => {
                        eprintln!("Error: {}", e);
                        return Err(NavigateError::Backend {
                            operation: "references",
                            file: file.clone(),
                            line,
                            column,
                            workspace: path.clone(),
                            source: Box::new(e),
                        });
                    }
                };

                // The data side carries the container as a String
                // (not Option<String>) so the presenter doesn't have
                // to substitute "(unknown)". The substitution lives
                // here, in the function that knows what the LSP
                // returned.
                let entries: Vec<ReferenceEntry> = refs
                    .into_iter()
                    .map(|r| ReferenceEntry {
                        file: r.location.file().to_string(),
                        line: r.location.line(),
                        column: r.location.column(),
                        kind: r.reference_kind,
                        container: r.container.unwrap_or_else(|| "(unknown)".to_string()),
                    })
                    .collect();

                Ok(NavigateResult::References {
                    file,
                    line,
                    column,
                    workspace: path.clone(),
                    include_declaration: *include_declaration,
                    references: entries,
                    note,
                })
            }
        }
    }

    /// Execute doctor subcommand — check LSP server availability
    /// `cognicode export assurance` — produce un envelope
    /// `assurance-evidence/v1` para pipelinek-assurance. Ver
    /// `assurance_export::envelope` para el shape contractual.
    ///
    /// Flujo:
    /// 1. `WorkspaceInfo::detect(workspace)` resuelve la revision (git
    ///    HEAD o fallback al nombre del directorio) y el kind
    ///    (rust-workspace si hay Cargo.toml).
    /// 2. `ProducerInfo` declara id=cognicode, version=workspace
    ///    version, schemaVersion=assurance-evidence/v1.
    /// 3. `ExtractionCapabilities::from_flags(&capability)` normaliza la
    ///    lista; sin flags, se piden todas las conocidas.
    /// 4. `extract_from_workspace` produce entities/facts/anchors y
    ///    declara capabilities no soportadas como Unsupported con gaps
    ///    honestos (regla C4 del workstream).
    /// 5. `encode_to_cbor_with_digest` (o JSON) serializa con SHA-256
    ///    hex en el campo `digest` (M-D01-style, fail-closed).
    /// 6. Se escribe a `output`. Si el formato se infiere por el sufijo
    ///    y no coincide con el path, error honesto.
    async fn execute_export_assurance(
        command: &ExportAssuranceCommand,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use cognicode_core::assurance_export::{
            API_VERSION, ExtractionCapabilities, MEDIA_TYPE_CBOR as COBOR_MEDIA_TYPE, ProducerInfo,
            WorkspaceInfo, encode_to_cbor_with_digest, encode_to_json_with_digest,
            extract_from_workspace,
        };

        let (workspace, capabilities, output, format) = match command {
            ExportAssuranceCommand::Assurance {
                workspace,
                capability,
                output,
                format,
            } => (
                workspace.clone(),
                capability.clone(),
                output.clone(),
                format.clone(),
            ),
        };

        // Formato: el sufijo del path es la fuente canonica; --format
        // lo sobreescribe si se da explicitamente.
        let resolved_format = format.unwrap_or_else(|| {
            let lower = output.to_lowercase();
            if lower.ends_with(".cbor") {
                ExportFormat::Cbor
            } else if lower.ends_with(".json") {
                ExportFormat::Json
            } else {
                // Default: cbor (canonico para el consumer).
                ExportFormat::Cbor
            }
        });

        let workspace_path = std::path::PathBuf::from(&workspace);
        let info = WorkspaceInfo::detect(workspace_path);
        let caps = ExtractionCapabilities::from_flags(&capabilities);

        // Producer info: id=cognicode, version=workspace version,
        // schemaVersion=API_VERSION. Version tomada de Cargo.toml via env
        // CARGO_PKG_VERSION del binario que ejecuta el CLI. Esto
        // garantiza que el SHA-256 del golden export sea estable cuando
        // el binario viene de la misma revision del workspace.
        let producer = ProducerInfo {
            id: "cognicode".into(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            schema_version: API_VERSION.into(),
        };

        let envelope = extract_from_workspace(&info, &caps, &producer)
            .map_err(|e| -> Box<dyn std::error::Error> { format!("extract fallo: {e}").into() })?;

        let path = std::path::PathBuf::from(&output);
        match resolved_format {
            ExportFormat::Cbor => {
                let bytes = encode_to_cbor_with_digest(&envelope).map_err(
                    |e| -> Box<dyn std::error::Error> { format!("encode CBOR fallo: {e}").into() },
                )?;
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, &bytes)?;
                eprintln!(
                    "assurance-evidence/v1 escrito en {} ({} bytes, media type {}, schema {})",
                    path.display(),
                    bytes.len(),
                    COBOR_MEDIA_TYPE,
                    API_VERSION,
                );
            }
            ExportFormat::Json => {
                let text = encode_to_json_with_digest(&envelope).map_err(
                    |e| -> Box<dyn std::error::Error> { format!("encode JSON fallo: {e}").into() },
                )?;
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, text)?;
                eprintln!(
                    "assurance-evidence/v1 escrito en {} (JSON debug, schema {})",
                    path.display(),
                    API_VERSION,
                );
            }
        }
        // Imprime un resumen del envelope en stderr para inspeccion
        // humana (capabilities producidas, gaps, digest). El digest se
        // computa aqui porque `envelope.digest` es vacio hasta que
        // `encode_to_cbor_with_digest` lo asigna en una copia interna.
        use cognicode_core::assurance_export::digest_of;
        let digest_display = digest_of(&envelope);
        eprintln!(
            "schema: {} producer: {} v{} workspace: {} (rev {})",
            envelope.api_version,
            envelope.producer.id,
            envelope.producer.version,
            envelope.subject.kind,
            envelope.subject.revision,
        );
        eprintln!("digest: {}", digest_display);
        eprintln!(
            "capabilities: {} produced, {} unsupported, {} gaps",
            envelope.manifest.produced_capabilities.len(),
            envelope
                .capability_completeness
                .values()
                .filter(|c| matches!(
                    c,
                    cognicode_core::assurance_export::CapabilityCompleteness::Unsupported { .. }
                ))
                .count(),
            envelope.gaps.len(),
        );
        Ok(())
    }

    /// Execute the doctor subcommand.
    ///
    /// The core renders the report and returns it; the presenter
    /// writes it and the bin ends the process with the code the
    /// report implies. The core does not write to the standard
    /// output: the doctor is the command a script reads the exit
    /// code of, and its answer has to arrive before the process
    /// ends.
    async fn execute_doctor(
        format: &str,
        cwd: &str,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        use crate::cli::doctor::{format_doctor_json, format_doctor_text, run_doctor_checks};

        let workspace_path = std::path::Path::new(cwd);
        let workspace_path = if workspace_path.exists() && workspace_path.is_dir() {
            Some(workspace_path)
        } else {
            None
        };

        let report = run_doctor_checks(workspace_path);

        let text = match format {
            "json" => format_doctor_json(&report),
            _ => format_doctor_text(&report),
        };

        // The exit code follows the overall status.
        let exit_code = match report.overall_status() {
            crate::cli::doctor::DoctorStatus::Missing => 1,
            crate::cli::doctor::DoctorStatus::Ok
            | crate::cli::doctor::DoctorStatus::Warn
            | crate::cli::doctor::DoctorStatus::Info => 0,
        };

        Ok(CommandOutput::Rendered {
            text: format!("{text}\n"),
            exit_code: Some(exit_code),
        })
    }

    /// Execute the capabilities subcommand (A-014 / CP2.4).
    ///
    /// Emits a schema-versioned JSON document on stdout (the
    /// canonical contract for downstream skills / integration
    /// adapters). With `--format text` (default) prints a short
    /// human summary. Either way stderr stays clean unless an
    /// error is reported (the warning path for missing
    /// `product/*.json` is the one exception).
    async fn execute_capabilities(
        format: &str,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        // Build the doc in memory first so any error in construction
        // is reported as a structured envelope and never leaks a
        // partial document to stdout. JSON emission keeps stderr
        // pristine (the document is pipeable unfiltered); the missing
        // inventory warning is a text-mode diagnostic only.
        let doc = build_capabilities_doc(format == "json");

        let text = if format == "json" {
            format!("{}\n", serde_json::to_string(&doc)?)
        } else {
            format_capabilities_text(&doc)
        };
        Ok(CommandOutput::rendered(text))
    }

    /// L1.4 / F0.1 — execute `cognicode find-usages <symbol>`.
    ///
    /// Calls `AnalysisService::find_symbol_usages` directly (no MCP
    /// subprocess, no handler duplication). Validates the cwd and the
    /// symbol via `InputValidator` to mirror the MCP handler contract.
    ///
    /// Args (already resolved by clap):
    ///   - symbol: query (non-empty after clap parsing)
    ///   - cwd: workspace root (must exist as a directory)
    ///   - include: include declaration site
    ///   - context_lines: optional surrounding-line count
    ///   - format: "text" (default) | "json"
    ///   - quiet: suppress the human header in text mode
    ///
    /// Returns `Err` on:
    ///   - cwd does not exist or is not a directory (input error)
    ///   - InputValidator::validate_query fails (input error)
    ///   - AnalysisService::find_symbol_usages fails (backend error)
    ///
    /// On success prints to stdout, returns Ok.
    #[allow(clippy::too_many_arguments)]
    async fn execute_find_usages(
        symbol: &str,
        cwd: &str,
        include: bool,
        context_lines: Option<usize>,
        format: &str,
        quiet: bool,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        use cognicode_core::application::services::analysis_service::{
            AnalysisService, UsageSearchParams,
        };
        use cognicode_core::interface::mcp::schemas::FindUsagesOutput;
        use cognicode_core::interface::mcp::security::InputValidator;

        // 1) Input validation: cwd exists.
        let cwd_path = PathBuf::from(cwd);
        if !cwd_path.exists() || !cwd_path.is_dir() {
            return Err(
                format!("find-usages: cwd does not exist or is not a directory: {cwd}").into(),
            );
        }

        // 2) Input validation: query (mirrors MCP handler validation).
        //    validate_query checks max_query_length; not non-empty.
        let validator = InputValidator::new();
        validator
            .validate_query(symbol)
            .map_err(|e| format!("find-usages: invalid symbol: {e}"))?;

        // 3) Execute: AnalysisService directo. NO MCP subprocess.
        //    Mismo `first_only_definition=false` que usa el handler MCP
        //    para mantener equivalencia L1.4.W4 (CGH-260.04 AC5).
        let service = AnalysisService::new();
        let search = service
            .find_symbol_usages_with_coverage(UsageSearchParams {
                project_dir: cwd_path,
                symbol_name: symbol.to_string(),
                include_declaration: include,
                context_lines,
                first_only_definition: false,
                budget: cognicode_core::application::services::usage_search::USAGE_SEARCH_BUDGET,
            })
            .map_err(|e| format!("find-usages: backend error: {e}"))?;

        // The same constructor the MCP handler uses: the CLI and the MCP
        // ask the same question about the same tree, and their answers
        // are the same answer.
        let out = FindUsagesOutput::of_search(symbol.to_string(), search);

        // 4) Render the answer. The core does not write to the
        // standard output; the presenter writes what the core
        // returns.
        let text = match format {
            "json" => {
                let json = serde_json::to_string_pretty(&out)
                    .map_err(|e| format!("find-usages: json serialization: {e}"))?;
                format!("{json}\n")
            }
            "text" => {
                let mut text = String::new();
                if !quiet {
                    text.push_str(&format!(
                        "# find-usages symbol={symbol} total={}\n",
                        out.total
                    ));
                }
                text.push_str(&render_text(&out));
                text
            }
            other => {
                return Err(
                    format!("find-usages: unknown format '{other}' (expected: text|json)").into(),
                );
            }
        };

        Ok(CommandOutput::rendered(text))
    }

    /// Execute analyze subcommand
    async fn execute_analyze(path: &str) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        use cognicode_core::WorkspaceSession;
        use cognicode_core::interface::mcp::security::InputValidator;
        use std::sync::Arc;

        let mut text = String::new();
        text.push_str(&format!("Analyzing code at: {path}\n"));

        // ST-02: the composition that names the validator lives HERE, in the
        // interface layer, because `application` sits below it and may not
        // name `interface::mcp::security`. The session receives the port.
        let path_policy =
            Arc::new(InputValidator::new().with_workspace(vec![std::path::PathBuf::from(path)]));
        let capabilities = cognicode_core::interface::composition::default_capabilities(
            std::path::Path::new(path),
            path_policy,
        );
        let session = WorkspaceSession::with_capabilities(path, capabilities)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create session: {}", e))?;

        // Architecture check
        text.push_str("\n=== Architecture Check ===\n");
        // A valid directory with nothing to analyze is an operation that
        // ran, not a failure of the command: the exit code stays 0. But
        // the command must not publish a score about nothing — a perfect
        // score over a workspace whose material was never read is a claim
        // about a project nobody looked at. The reason is said instead.
        match session.check_architecture(None).await {
            Ok(result) => {
                text.push_str(&format!("  Score: {:.1}/100\n", result.score));
                text.push_str(&format!("  Summary: {}\n", result.summary));
                text.push_str(&format!("  Cycles: {}\n", result.cycles.len()));
                text.push_str(&format!("  Violations: {}\n", result.violations.len()));
            }
            Err(e) => {
                eprintln!("  Architecture check: {}", e);
            }
        }

        // Complexity check on key files
        text.push_str("\n=== Complexity Analysis ===\n");
        let session_ref = &session;
        let path_str = path.to_string();

        // Use spawn_blocking to avoid blocking the async runtime
        // The sample is the first five `.rs` files directly under the path, in
        // the inventory's file-name order: the same tree names the same files.
        let file_names: Vec<String> = tokio::task::spawn_blocking(move || {
            let root = std::path::Path::new(&path_str);
            let inventory = cognicode_core::infrastructure::graph::source_files::inventory(root);
            inventory
                .files
                .iter()
                .filter(|f| f.path.parent() == Some(root))
                .filter(|f| f.path.extension().is_some_and(|e| e == "rs"))
                .filter_map(|f| f.path.file_name()?.to_str().map(str::to_string))
                .take(5)
                .collect()
        })
        .await
        .unwrap_or_default();

        for name in &file_names {
            if let Ok(c) = session_ref.get_complexity(name, None).await {
                text.push_str(&format!(
                    "  {}: cyclomatic={}, cognitive={}, loc={}\n",
                    name, c.cyclomatic, c.cognitive, c.lines_of_code
                ));
            }
        }

        text.push_str("\nAnalysis complete.\n");
        Ok(CommandOutput::rendered(text))
    }

    /// Execute refactor subcommand
    async fn execute_refactor(
        operation: &RefactorOperation,
        symbol: &str,
        new_name: Option<&str>,
        format: &str,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        use cognicode_core::WorkspaceSession;
        use cognicode_core::interface::mcp::security::InputValidator;
        use std::sync::Arc;

        let path = ".";

        // ST-02: composition belongs to the interface layer. See
        // `execute_analyze` for the same shape.
        let path_policy =
            Arc::new(InputValidator::new().with_workspace(vec![std::path::PathBuf::from(path)]));
        let capabilities = cognicode_core::interface::composition::default_capabilities(
            std::path::Path::new(path),
            path_policy,
        );
        let session = WorkspaceSession::with_capabilities(path, capabilities)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create session: {}", e))?;

        // PRF-CLI-02/05: json mode emits a schema-versioned preview
        // document on stdout (preview-only: refactor never mutates files).
        let json_mode = format == "json";
        if !json_mode {
            eprintln!(
                "Preview only (read-only). File mutation requires --apply, \
                 which is not implemented until rollback exists (PRF-CLI-05)."
            );
        }

        // The core renders the answer and returns it; the presenter
        // writes it.
        let mut text = String::new();

        match operation {
            RefactorOperation::Rename => {
                let new_name =
                    new_name.ok_or_else(|| anyhow::anyhow!("Rename requires a new name"))?;
                if json_mode {
                    eprintln!("Renaming '{}' to '{}'...", symbol, new_name);
                } else {
                    text.push_str(&format!("Renaming '{symbol}' to '{new_name}'...\n"));
                }
                match session.rename_symbol(symbol, new_name, "<unknown>").await {
                    Ok(result) => {
                        if json_mode {
                            #[derive(serde::Serialize)]
                            struct RefactorPreviewJson<'a> {
                                schema_version: &'a str,
                                action: &'a str,
                                applied: bool,
                                success: bool,
                                changes: Vec<cognicode_core::application::dto::ChangeEntry>,
                                error: Option<&'a str>,
                            }
                            let doc = RefactorPreviewJson {
                                schema_version: "cognicode.refactor.preview/v1",
                                action: "rename",
                                applied: false,
                                success: result.success,
                                changes: result.changes,
                                error: result.error_message.as_deref(),
                            };
                            text.push_str(&format!("{}\n", serde_json::to_string(&doc)?));
                        } else if result.success {
                            text.push_str(&format!(
                                "  Success: {} change(s) made\n",
                                result.changes.len()
                            ));
                        } else {
                            text.push_str(&format!(
                                "  Failed: {}\n",
                                result.error_message.as_deref().unwrap_or("unknown error")
                            ));
                        }
                    }
                    Err(e) => {
                        eprintln!("  Error: {}", e);
                    }
                }
            }
            RefactorOperation::Inline => {
                text.push_str(&format!("Inlining '{symbol}'...\n"));
                match session.inline_symbol(symbol, "<unknown>").await {
                    Ok(result) => {
                        if result.success {
                            text.push_str("  Success\n");
                        } else {
                            text.push_str(&format!(
                                "  Failed: {}\n",
                                result.error_message.as_deref().unwrap_or("unknown error")
                            ));
                        }
                    }
                    Err(e) => {
                        eprintln!("  Error: {}", e);
                    }
                }
            }
            RefactorOperation::Move => {
                let target = new_name.ok_or_else(|| {
                    anyhow::anyhow!("Move requires a target path (use -- new-name)")
                })?;
                text.push_str(&format!("Moving '{symbol}' to '{target}'...\n"));
                match session.move_symbol(symbol, "<unknown>", target).await {
                    Ok(result) => {
                        if result.success {
                            text.push_str(&format!(
                                "  Success: {}\n",
                                result.validation_result.warnings.join("; ")
                            ));
                        } else {
                            text.push_str(&format!(
                                "  Failed: {}\n",
                                result.error_message.as_deref().unwrap_or("unknown error")
                            ));
                        }
                    }
                    Err(e) => {
                        eprintln!("  Error: {}", e);
                    }
                }
            }
            RefactorOperation::Extract => {
                let name = new_name.ok_or_else(|| {
                    anyhow::anyhow!("Extract requires a function name (use -- new-name)")
                })?;
                text.push_str(&format!("Extracting function '{name}'...\n"));
                match session
                    .extract_function("<unknown>", (0, 0, 0, 0), name)
                    .await
                {
                    Ok(result) => {
                        if result.success {
                            text.push_str(&format!(
                                "  Success: {}\n",
                                result.validation_result.warnings.join("; ")
                            ));
                        } else {
                            text.push_str(&format!(
                                "  Failed: {}\n",
                                result.error_message.as_deref().unwrap_or("unknown error")
                            ));
                        }
                    }
                    Err(e) => {
                        eprintln!("  Error: {}", e);
                    }
                }
            }
        }

        Ok(CommandOutput::rendered(text))
    }

    /// B5.W3 — Apply con autoridad.
    ///
    /// Lee el `RefactorPlan` de `--plan-file`, construye el
    /// `AuthorizationToken` del canal separado (`--authorization-token`;
    /// AAT-B5-03), recomputa el `workspace_state_digest` y llama a
    /// `cognicode_core::refactor::apply::apply`. Un fallo sale con
    /// código no-cero y el mensaje específico del `ApplyError` que
    /// devuelva el apply (sin enumerar variantes: la lista se
    /// desactualiza al añadir una).
    ///
    /// Tras un apply correcto publica tambien la revalidacion (B5.W4):
    /// la salida dice que se verifico y que no, en vez de callarse.
    async fn execute_refactor_apply(
        plan_file: &std::path::Path,
        authorization_token: &str,
        format: &str,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        use cognicode_core::refactor::apply::apply;

        // Carga el plan desde disco (B5.W1).
        let plan = cognicode_core::refactor::plan::load_plan_from_file(plan_file).map_err(|e| {
            format!(
                "B5.W3: failed to read --plan-file {}: {}",
                plan_file.display(),
                e
            )
        })?;

        // Workspace root: derivar del plan.workspace_identity (B5.W1
        // lo canonaliza) o del primer affected_file como fallback.
        let workspace_root = std::path::PathBuf::from(&plan.workspace_identity);
        if !workspace_root.exists() {
            return Err(format!(
                "B5.W3: workspace_identity {:?} does not exist",
                workspace_root
            )
            .into());
        }

        // TASK-220 — el digest y el token que comprueba apply son los
        // que emitió el preview, persistidos con el plan. Recalcular
        // el digest aquí — lo que hacía este comando — era comparar el
        // estado consigo mismo: la guarda nunca saltaba (H6). Y acuñar
        // el token con Utc::now() aquí hacía imposible que caducara.
        let proposal_path = cognicode_core::refactor::proposal::proposal_path_for(plan_file);
        let proposal = cognicode_core::refactor::proposal::load_proposal_from_file(&proposal_path)
            .map_err(|e| {
                format!(
                    "B5.W3: no preview proposal for this plan at {} — run the \
                     preview first (cognicode refactor --plan-file {}) and apply \
                     the token it issued: {}",
                    proposal_path.display(),
                    plan_file.display(),
                    e
                )
            })?;
        if !proposal.matches_plan(&plan) {
            return Err(format!(
                "B5.W3: the proposal at {} does not belong to this plan \
                 (different id or digest) — regenerate it with a preview",
                proposal_path.display()
            )
            .into());
        }
        let token = proposal
            .authorization_token(authorization_token)
            .map_err(|e| {
                format!(
                    "B5.W3: {e} — the --authorization-token must be the one the \
                     preview proposal issued"
                )
            })?;

        match apply(
            &plan,
            &proposal.workspace_state_digest,
            &token,
            &workspace_root,
        ) {
            Ok(outcome) => {
                // La revalidacion dice que se verifico y que no: un apply
                // que no dice nada sobre la verificacion se lee como si la
                // hubiera hecho.
                let revalidation = cognicode_core::refactor::revalidate::run_revalidation(
                    &cognicode_core::refactor::revalidate::build_revalidation_plan(&plan, &outcome),
                    &workspace_root,
                );

                // The core renders the answer and returns it; the
                // presenter writes it.
                let mut text = String::new();
                if format == "json" {
                    #[derive(serde::Serialize)]
                    struct ApplyOkJson {
                        schema_version: &'static str,
                        committed: bool,
                        plan_id: uuid::Uuid,
                        applied_files: Vec<String>,
                        revalidation: cognicode_core::refactor::revalidate::RevalidationReport,
                    }
                    let doc = ApplyOkJson {
                        schema_version: "cognicode.refactor.apply/v1",
                        committed: outcome.committed,
                        plan_id: outcome.plan_id,
                        applied_files: outcome
                            .applied_files
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect(),
                        revalidation,
                    };
                    text.push_str(&format!("{}\n", serde_json::to_string_pretty(&doc)?));
                } else {
                    eprintln!(
                        "Apply committed: {} file(s) modified",
                        outcome.applied_files.len()
                    );
                    for f in &outcome.applied_files {
                        text.push_str(&format!("  + {}\n", f.display()));
                    }
                    text.push_str(&format!("  Revalidation: {}\n", revalidation.summary()));
                }
                Ok(CommandOutput::rendered(text))
            }
            Err(e) => Err(Box::new(e) as Box<dyn std::error::Error>),
        }
    }
}

use crate::cli::find_usages_text::render_text;

#[cfg(test)]
mod w2_uat_tests {
    //! PRF F2.W2 — UAT of the CLI surface for the per-file-graph path.
    //!
    //! These tests do not spawn a subprocess: they invoke
    //! [`CommandExecutor::execute`] with a parsed [`Cli`] struct, which
    //! is exactly what the `cognicode` binary does after
    //! `Cli::parse()`. The behaviour observed here is therefore the
    //! behaviour a user gets when they type
    //! `cognicode graph per-file <path>` on the command line.
    use super::*;

    fn w2_corpus() -> std::path::PathBuf {
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        std::path::PathBuf::from(manifest_dir)
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("crates/cognicode-core/testdata/per_file_partial_corpus")
    }

    /// `cognicode graph per-file <clean.rs>` — UAT for the happy path.
    /// Must succeed and report at least one symbol.
    #[tokio::test]
    async fn uat_cli_graph_per_file_clean_file_succeeds() {
        let good = w2_corpus().join("src/good.rs");
        let cli = Cli {
            verbose: false,
            trust_workspace: false,
            format: Format::Text,
            command: Some(CliCommand::Graph {
                command: GraphCommand::PerFile {
                    file: good.to_string_lossy().to_string(),
                },
            }),
        };
        CommandExecutor::execute(cli)
            .await
            .expect("CLI graph per-file on a clean file must succeed");
    }

    /// `cognicode graph per-file <broken_syntax.rs>` — UAT for the
    /// parse-error path. The CLI must propagate the parse error
    /// instead of silently printing an empty result.
    ///
    /// Before the fix the CLI would happily print
    /// `Symbols: 0 / Dependencies: 0`, pretending that an empty
    /// parse is a successful analysis. After the fix the CLI
    /// surfaces a non-zero error to stderr and returns Err.
    #[tokio::test]
    async fn uat_cli_graph_per_file_broken_syntax_returns_error() {
        let broken = w2_corpus().join("src/broken_syntax.rs");
        let cli = Cli {
            verbose: false,
            trust_workspace: false,
            format: Format::Text,
            command: Some(CliCommand::Graph {
                command: GraphCommand::PerFile {
                    file: broken.to_string_lossy().to_string(),
                },
            }),
        };
        let result = CommandExecutor::execute(cli).await;
        assert!(
            result.is_err(),
            "CLI graph per-file on a syntactically broken file must \
             return an error, not silently report success. Got: {:?}",
            result
        );
    }

    /// `cognicode graph per-file <missing.rs>` — UAT for the
    /// not-found path. The CLI must propagate the read error.
    #[tokio::test]
    async fn uat_cli_graph_per_file_missing_file_returns_error() {
        let missing = w2_corpus().join("src/does_not_exist.rs");
        let cli = Cli {
            verbose: false,
            trust_workspace: false,
            format: Format::Text,
            command: Some(CliCommand::Graph {
                command: GraphCommand::PerFile {
                    file: missing.to_string_lossy().to_string(),
                },
            }),
        };
        let result = CommandExecutor::execute(cli).await;
        assert!(
            result.is_err(),
            "CLI graph per-file on a missing file must return an error. \
             Got: {:?}",
            result
        );
    }
}

#[cfg(test)]
mod f0_1_find_usages_tests {
    //! L1.4 / F0.1 — Tests del comando CLI `cognicode find-usages`.
    //!
    //! Estos tests NO spawnean el binario: invocan
    //! `CommandExecutor::execute` con un `Cli` parseado, que es
    //! exactamente lo que hace el binario tras `Cli::parse()`.
    //!
    //! Cobertura:
    //!   - happy path (include_declaration=true): devuelve def+call sites
    //!   - exclude declaration: solo call sites
    //!   - include_declaration true vs no-include-declaration
    //!   - cwd inválido: error
    //!   - format inválido: error
    //!   - símbolo inexistente: resultado vacío, no error
    //!
    //! Verificación de equivalencia CLI ↔ MCP en
    //! `find_usages_mcp_handler_e2e.rs` (comparten fixtures).

    use super::*;

    /// UAT binario `cognicode find-usages <symbol> -C <corpus>`.
    /// Happy path con include_declaration=true (default).
    /// Debe imprimir def + callsites en formato texto y exit 0.
    #[tokio::test]
    async fn uat_cli_find_usages_text_format_succeeds() {
        // Construimos un corpus ad-hoc via tempfile: el fixture estático
        // es para graph per-file, no contiene exactamente lo que
        // find_usages necesita. Aquí generamos uno en tmpdir.
        let dir = tempfile::tempdir().expect("create tempdir");
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "fn alpha() -> i32 { 42 }\nfn main() { let x = alpha(); let y = alpha(); }\n",
        )
        .unwrap();

        let cli = Cli {
            verbose: false,
            trust_workspace: false,
            format: Format::Text,
            command: Some(CliCommand::FindUsages {
                symbol: "alpha".to_string(),
                cwd: dir.path().to_string_lossy().to_string(),
                include_declaration: true,
                no_include_declaration: false,
                context_lines: None,
                format: "text".to_string(),
                quiet: true, // silencia el header para captura
            }),
        };
        CommandExecutor::execute(cli)
            .await
            .expect("CLI find-usages text format debe succeed");
    }

    /// UAT binario: `--no-include-declaration` debe omitir la def.
    /// Verifica que `overrides_with` resuelve correctamente
    /// (`no-include-declaration` gana sobre `include-declaration=true`).
    #[tokio::test]
    async fn uat_cli_find_usages_no_include_declaration_excludes_def() {
        let dir = tempfile::tempdir().expect("create tempdir");
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "fn alpha() -> i32 { 42 }\nfn main() { let x = alpha(); let y = alpha(); }\n",
        )
        .unwrap();

        let cli = Cli {
            verbose: false,
            trust_workspace: false,
            format: Format::Text,
            command: Some(CliCommand::FindUsages {
                symbol: "alpha".to_string(),
                cwd: dir.path().to_string_lossy().to_string(),
                include_declaration: true, // ignorado por no-include-declaration
                no_include_declaration: true,
                context_lines: None,
                format: "json".to_string(),
                quiet: false,
            }),
        };
        CommandExecutor::execute(cli)
            .await
            .expect("CLI find-usages con --no-include-declaration debe succeed");
        // La verificación del contenido (que NO incluye la def) la hace
        // el MCP handler test (L1.4.W1), que ya pinea el comportamiento
        // del service. Aquí sólo verificamos que el CLI se ejecuta sin
        // panic y respeta el override.
    }

    /// UAT binario: cwd inexistente debe retornar Err (exit code != 0).
    #[tokio::test]
    async fn uat_cli_find_usages_invalid_cwd_returns_error() {
        let cli = Cli {
            verbose: false,
            trust_workspace: false,
            format: Format::Text,
            command: Some(CliCommand::FindUsages {
                symbol: "alpha".to_string(),
                cwd: "/this/path/does/not/exist/anywhere_42".to_string(),
                include_declaration: true,
                no_include_declaration: false,
                context_lines: None,
                format: "text".to_string(),
                quiet: true,
            }),
        };
        let result = CommandExecutor::execute(cli).await;
        assert!(
            result.is_err(),
            "CLI find-usages con cwd inválido debe retornar Err. Got: {:?}",
            result
        );
    }

    /// UAT binario: format inválido debe retornar Err.
    #[tokio::test]
    async fn uat_cli_find_usages_invalid_format_returns_error() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let cli = Cli {
            verbose: false,
            trust_workspace: false,
            format: Format::Text,
            command: Some(CliCommand::FindUsages {
                symbol: "alpha".to_string(),
                cwd: dir.path().to_string_lossy().to_string(),
                include_declaration: true,
                no_include_declaration: false,
                context_lines: None,
                format: "yaml".to_string(), // no soportado
                quiet: true,
            }),
        };
        let result = CommandExecutor::execute(cli).await;
        assert!(
            result.is_err(),
            "CLI find-usages con format inválido debe retornar Err. Got: {:?}",
            result
        );
    }

    /// UAT binario: símbolo inexistente → exit 0 (no es error,
    /// es un resultado vacío válido).
    #[tokio::test]
    async fn uat_cli_find_usages_unknown_symbol_returns_zero() {
        let dir = tempfile::tempdir().expect("create tempdir");
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "fn alpha() -> i32 { 42 }\n").unwrap();

        let cli = Cli {
            verbose: false,
            trust_workspace: false,
            format: Format::Text,
            command: Some(CliCommand::FindUsages {
                symbol: "no_existe_este_symbol_en_ningun_lado".to_string(),
                cwd: dir.path().to_string_lossy().to_string(),
                include_declaration: true,
                no_include_declaration: false,
                context_lines: None,
                format: "text".to_string(),
                quiet: true,
            }),
        };
        CommandExecutor::execute(cli).await.expect(
            "símbolo desconocido NO debe ser error (debe imprimir '(no usages found)' y exit 0)",
        );
    }

    /// A usage as the search publishes it.
    fn usage(
        file: &str,
        line: u32,
        is_definition: bool,
    ) -> cognicode_core::interface::mcp::schemas::UsageEntry {
        cognicode_core::interface::mcp::schemas::UsageEntry {
            file: file.to_string(),
            line,
            column: 4,
            context: "alpha()".to_string(),
            is_definition,
            surrounding_lines: None,
        }
    }

    /// The answer a search over `coverage` publishes.
    fn answer(
        usages: Vec<cognicode_core::interface::mcp::schemas::UsageEntry>,
        coverage: cognicode_core::interface::coverage::CoverageInfo,
    ) -> cognicode_core::interface::mcp::schemas::FindUsagesOutput {
        cognicode_core::interface::mcp::schemas::FindUsagesOutput {
            symbol: "alpha".to_string(),
            total: usages.len(),
            usages,
            precision: cognicode_core::interface::symbol_identity::precision_floor_for_tool(
                "find_usages",
            ),
            provider: "test".to_string(),
            coverage,
            omitted: None,
            truncation_reason: None,
        }
    }

    fn coverage(
        status: &str,
        skipped: &[(&str, &str)],
    ) -> cognicode_core::interface::coverage::CoverageInfo {
        cognicode_core::interface::coverage::CoverageInfo {
            status: status.to_string(),
            skipped_files: skipped
                .iter()
                .map(
                    |(path, reason)| cognicode_core::interface::coverage::SkippedFileInfo {
                        path: path.to_string(),
                        reason: reason.to_string(),
                    },
                )
                .collect(),
            pending_references: Vec::new(),
            pending_breakdown: cognicode_core::interface::coverage::PendingBreakdown::default(),
            rejected_relations: Vec::new(),
        }
    }

    /// The answer a search that ran out of budget publishes.
    fn truncated(
        usages: Vec<cognicode_core::interface::mcp::schemas::UsageEntry>,
        coverage: cognicode_core::interface::coverage::CoverageInfo,
        omitted: usize,
        reason: &str,
    ) -> cognicode_core::interface::mcp::schemas::FindUsagesOutput {
        let mut out = answer(usages, coverage);
        out.omitted = Some(omitted);
        out.truncation_reason = Some(reason.to_string());
        out
    }

    /// The definition is marked and a complete answer adds nothing after it.
    #[test]
    fn render_text_marks_definitions_and_stays_silent_when_complete() {
        let text = render_text(&answer(
            vec![usage("a.rs", 1, true), usage("a.rs", 2, false)],
            coverage("complete", &[]),
        ));
        assert_eq!(text, "def a.rs:1:4: alpha()\n    a.rs:2:4: alpha()\n");
    }

    /// A partial answer names the status and every file it did not search,
    /// after the usages it did find.
    #[test]
    fn render_text_names_the_files_a_partial_answer_did_not_search() {
        let text = render_text(&answer(
            vec![usage("a.rs", 2, false)],
            coverage("partial", &[("b.rs", "read error: denied")]),
        ));
        assert_eq!(
            text,
            "    a.rs:2:4: alpha()\ncoverage: partial\n  not searched: b.rs (read error: denied)\n"
        );
    }

    /// Nothing found over a hole is not "no usages": it says what it searched.
    #[test]
    fn render_text_does_not_call_an_empty_partial_answer_clean() {
        let partial = render_text(&answer(
            Vec::new(),
            coverage("partial", &[("b.rs", "read error: denied")]),
        ));
        assert!(partial.starts_with("(no usages found in what could be searched)\n"));
        let clean = render_text(&answer(Vec::new(), coverage("complete", &[])));
        assert_eq!(clean, "(no usages found)\n");
    }

    /// An answer that stopped at its budget says how many files it left
    /// out: a reader of the text has to see that the answer is about a
    /// part of the tree.
    #[test]
    fn render_text_says_how_many_files_a_truncated_answer_left_out() {
        let text = render_text(&truncated(
            vec![usage("a.rs", 2, false)],
            coverage("partial", &[("b.rs", "the file budget (1) was exhausted")]),
            2,
            "the search stopped after 1 of 3 files (the file budget (1) was exhausted)",
        ));
        assert!(
            text.contains("truncated: 2 files left out"),
            "the count of the files left out is in the answer: {text}"
        );

        let complete = render_text(&answer(
            vec![usage("a.rs", 2, false)],
            coverage("complete", &[]),
        ));
        assert!(
            !complete.contains("truncated"),
            "an answer that read the whole tree says nothing about truncation: {complete}"
        );
    }
}

/// The project's graph, and what the build could not cover.
///
/// The graph comes from the same authority the MCP uses: a command that
/// builds its own graph answers with different facts than the MCP would
/// hand out for the same tree. And the build's skips travel with it, so a
/// command that shows one and hides the other tells half the truth.
pub(crate) fn project_graph_of(
    dir: &std::path::Path,
) -> Result<cognicode_core::interface::project_graph::ProjectGraph, Box<dyn std::error::Error>> {
    let built = cognicode_core::interface::project_graph::project_graph(dir)
        .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
    cognicode_core::interface::project_graph::warn_incomplete(&built);
    Ok(built)
}

impl CommandExecutor {
    /// CAA-10 / CGH-028 — opt-in Git hooks as thin coordinator clients.
    fn execute_hooks(command: &HooksCommand) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        use cognicode_core::application::change_tracking::hooks as git_hooks;
        use cognicode_core::infrastructure::git::SystemGit;
        let repo = std::env::current_dir()?;
        let runner = SystemGit::new();
        match command {
            HooksCommand::Install => {
                let dir = git_hooks::resolve_hooks_dir(&runner, &repo)?;
                let report = git_hooks::install(&dir, &std::env::current_exe()?)?;
                let mut text = format!("cognicode hooks managed from {}\n", dir.display());
                text.push_str(&format!(
                    "installed: {} | refreshed: {} | foreign kept: {}\n",
                    report.installed.len(),
                    report.refreshed.len(),
                    report.foreign_kept.len()
                ));
                for event in &report.foreign_kept {
                    text.push_str(&format!(
                        "kept third-party {}: not overwritten\n",
                        event.git_name()
                    ));
                }
                text.push_str(&format!(
                    "constraints: core.hooksPath is honoured, never rewritten; worktrees \
                     share the common hooks directory; only scripts marked \
                     `{}` are managed; rerun install after upgrading the binary; \
                     `cognicode hooks uninstall` reverses exactly this.\n",
                    git_hooks::MANAGED_MARKER
                ));
                Ok(CommandOutput::Rendered {
                    text,
                    exit_code: None,
                })
            }
            HooksCommand::Uninstall => {
                let dir = git_hooks::resolve_hooks_dir(&runner, &repo)?;
                let report = git_hooks::uninstall(&dir)?;
                Ok(CommandOutput::Rendered {
                    text: format!(
                        "removed: {} | foreign kept: {}\n",
                        report.removed.len(),
                        report.foreign_kept.len()
                    ),
                    exit_code: None,
                })
            }
            HooksCommand::Status => {
                let dir = git_hooks::resolve_hooks_dir(&runner, &repo)?;
                let mut text = String::new();
                for (event, state) in git_hooks::status(&dir)? {
                    text.push_str(&format!("{}: {:?}\n", event.git_name(), state));
                }
                Ok(CommandOutput::Rendered {
                    text,
                    exit_code: None,
                })
            }
            HooksCommand::Run { event, .. } => {
                let Some(event) = git_hooks::HookEvent::from_git_name(event) else {
                    // An unrecognized event must never break the git
                    // operation that triggered it.
                    return Ok(CommandOutput::Rendered {
                        text: format!(
                            "cognicode hooks: unrecognized event {event:?}; proceeding\n"
                        ),
                        exit_code: None,
                    });
                };
                let verdict = hook_verdict(event, &repo);
                let decision = git_hooks::decide(event, &verdict);
                let exit_code = decision.exit_code();
                match decision {
                    git_hooks::HookDecision::Proceed => Ok(CommandOutput::Rendered {
                        text: String::new(),
                        exit_code: None,
                    }),
                    git_hooks::HookDecision::Block { reasons } => Ok(CommandOutput::Rendered {
                        text: reasons
                            .iter()
                            .map(|reason| format!("cognicode {}: {reason}\n", event.git_name()))
                            .collect(),
                        exit_code: Some(exit_code),
                    }),
                }
            }
        }
    }
}

/// The gate analysis a hook event needs, computed from Git truth only.
/// Failures of the read itself become `Inconclusive`, which gates treat
/// as refusal (fail closed) and observe events ignore.
fn hook_verdict(
    event: cognicode_core::application::change_tracking::hooks::HookEvent,
    repo: &std::path::Path,
) -> cognicode_core::application::change_tracking::hooks::Verdict {
    use cognicode_core::application::change_tracking::hooks::{
        HookEvent, Verdict, verdict_from_staged,
    };
    use cognicode_core::domain::scm::{ChangeReader, RevisionReader, SourceRef, WorkingCopyReader};
    use cognicode_core::infrastructure::git::GitScmAdapter;
    if !event.is_gate() {
        return Verdict::Pass;
    }
    let source = match SourceRef::new("git", "cognicode-hooks") {
        Ok(source) => source,
        Err(error) => return Verdict::Inconclusive(error.to_string()),
    };
    let adapter = GitScmAdapter::new(repo);
    match event {
        HookEvent::PreCommit => match adapter.staged_changes(&source) {
            Ok(staged) => verdict_from_staged(&staged),
            Err(error) => Verdict::Inconclusive(error.to_string()),
        },
        HookEvent::PrePush => {
            // git feeds `<local_ref> <local_oid> <remote_ref> <remote_oid>`
            // per pushed ref on stdin. Deletions (zero local oid) carry
            // nothing this push adds. New remote refs (zero remote oid)
            // have no base to diff against, but the pushed tip must
            // still be a recorded revision — an unresolvable tip is
            // Inconclusive, never a silent skip. Refs with ancestry are
            // checked end to end: an unrecorded rewind fails closed.
            let mut stdin = String::new();
            if std::io::Read::read_to_string(&mut std::io::stdin(), &mut stdin).is_err() {
                return Verdict::Inconclusive("cannot read pre-push stdin".to_string());
            }
            for line in stdin.lines().filter(|line| !line.trim().is_empty()) {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields.len() != 4 {
                    return Verdict::Inconclusive(format!("malformed pre-push line {line:?}"));
                }
                let is_zero = |oid: &str| oid.chars().all(|c| c == '0');
                if is_zero(fields[1]) {
                    continue;
                }
                let head = match adapter.resolve(&source, fields[1]) {
                    Ok(head) => head,
                    Err(error) => return Verdict::Inconclusive(error.to_string()),
                };
                if is_zero(fields[3]) {
                    continue;
                }
                let base = match adapter.resolve(&source, fields[3]) {
                    Ok(base) => base,
                    Err(error) => return Verdict::Inconclusive(error.to_string()),
                };
                match adapter.changes_between(&base, &head) {
                    Ok(changes) => {
                        let verdict = verdict_from_staged(&changes);
                        if verdict != Verdict::Pass {
                            return verdict;
                        }
                    }
                    Err(error) => return Verdict::Inconclusive(error.to_string()),
                }
            }
            Verdict::Pass
        }
        _ => Verdict::Pass,
    }
}

#[cfg(test)]
mod on_demand_help_contract {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn graph_on_demand_help_says_it_is_a_call_path_route() {
        let mut cmd = Cli::command();
        let graph = cmd.find_subcommand_mut("graph").expect("graph command");
        let on_demand = graph
            .find_subcommand_mut("on-demand")
            .expect("on-demand command");
        let help = on_demand.render_long_help().to_string();
        let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("call-path subgraph"), "{flat}");
        assert!(
            flat.contains("no inheritance or construction relations"),
            "{flat}"
        );
    }
}
