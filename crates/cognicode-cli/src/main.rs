//! CogniCode CLI Entry Point
//!
//! This binary provides the command-line interface for CogniCode.

use cognicode_cli::cli::CommandExecutor;
use cognicode_cli::cli::commands::{CliCommand, HooksCommand};
use cognicode_cli::cli::{ParsedCli, parse_cli};
use rayon::ThreadPoolBuilder;
use tracing::info;

// Declared only when this binary is built with `measure-alloc`; the shipped
// default build keeps the system allocator untouched.
#[cfg(feature = "measure-alloc")]
#[global_allocator]
static MEASURE_GLOBAL_ALLOCATOR: cognicode_core::application::measure::CountingAlloc =
    cognicode_core::application::measure::CountingAlloc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    cognicode_core::application::measure::init_from_env(cfg!(feature = "measure-alloc"));
    // Parse command line arguments.
    //
    // The goals of the registry live next to the commands of the enum, and
    // the parse is the one that knows it: a goal is not a variant of the
    // enum, it is a declaration the registry builds into the command tree.
    let parsed = match parse_cli() {
        Ok(parsed) => parsed,
        Err(error) => error.exit(),
    };

    let cli = match parsed {
        ParsedCli::Command(cli) => cli,
        ParsedCli::Goal {
            goal,
            arguments,
            format,
            verbose,
        } => {
            if verbose {
                // SAFETY: called before any threads are spawned
                unsafe { std::env::set_var("RUST_LOG", "debug") };
            }
            let workspace = std::env::current_dir()?;
            let request = cognicode_core::application::measure::begin_request(None, goal.name);
            let output =
                match CommandExecutor::execute_goal(goal, &arguments, &workspace, format).await {
                    Ok(output) => output,
                    Err(error) => {
                        request.finish("error", false);
                        return Err(error);
                    }
                };
            let mut stdout = std::io::stdout();
            cognicode_cli::presenter::present_output(&output, format, &mut stdout)?;
            use std::io::Write;
            stdout.flush()?;
            request.finish("ok", false);
            return Ok(());
        }
    };

    // Initialize logging based on verbosity
    if cli.verbose {
        // SAFETY: called before any threads are spawned
        unsafe { std::env::set_var("RUST_LOG", "debug") };
    }

    // `--trust-workspace` is the statement the process makes about the
    // workspace it was pointed at: a language server runs the workspace
    // build, so one only starts when the operator confirmed it. The
    // environment variable is the single place that says so; the flag
    // states it for this process.
    if cli.trust_workspace {
        // SAFETY: called before any threads are spawned
        unsafe {
            std::env::set_var(
                cognicode_core::infrastructure::lsp::trust::TRUST_ENV_VAR,
                "1",
            )
        };
    }

    let json_capabilities = matches!(
        &cli.command,
        Some(CliCommand::Capabilities { format, json }) if *json || format == "json"
    );
    // CAA-10: `hooks run` is the managed shim's internal entry point.
    // Its only channel to the user is the block reason it prints, so
    // startup tracing must stay silent on every git operation.
    let hooks_run = matches!(
        &cli.command,
        Some(CliCommand::Hooks {
            command: HooksCommand::Run { .. }
        })
    );
    let max_level = if json_capabilities || hooks_run {
        tracing_subscriber::filter::LevelFilter::OFF
    } else if cli.verbose {
        tracing_subscriber::filter::LevelFilter::DEBUG
    } else {
        tracing_subscriber::filter::LevelFilter::INFO
    };
    let subscriber = tracing_subscriber::FmtSubscriber::builder()
        .with_max_level(max_level)
        .with_target(false)
        // PRF-F1.W1 (H6): route tracing events to stderr so stdout
        // stays clean for pipelines (`cognicode analyze | jq`).
        .with_writer(std::io::stderr)
        .compact()
        .finish();

    tracing::subscriber::set_global_default(subscriber)?;

    info!("Starting CogniCode CLI v{}", env!("CARGO_PKG_VERSION"));

    // Initialize Rayon global thread pool with 8 MB stack size
    match ThreadPoolBuilder::new()
        .stack_size(8 * 1024 * 1024) // 8 MB per thread
        .build_global()
    {
        Ok(_) => info!("Rayon global thread pool initialized with 8 MB stack size"),
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("already been initialized") {
                tracing::warn!(
                    "Rayon global thread pool already initialized; using existing configuration"
                );
            } else {
                panic!("Failed to initialize Rayon global thread pool: {}", e);
            }
        }
    }

    // T1-5.5e: the lib's executor returns `CommandOutput` (an
    // `IndexResult`, `GraphResult`, or `Other`). The bin is now
    // responsible for picking text vs JSON and dispatching to the
    // presenter.
    //
    // `CommandOutput::Other` covers every sub-command that still
    // emits text inline (Capabilities, Doctor, FindUsages,
    // Refactor, Navigate, Analyze, ExportAssurance). For those,
    // `execute_*` has already written stdout; the bin is a no-op.
    //
    // For `Index` and `Graph` (including `Graph::Full` and
    // `Graph::Mermaid` — their per-subcommand --format flag is
    // now ignored; top-level --format is canonical), the bin
    // calls `presenter::present_output` with the user-chosen
    // `cli.format`.
    //
    // B1.W2 — `cognicode identity` short-circuits before the executor
    // because it does not need CommandOutput dispatch (the identity
    // envelope comes from `cognicode_cli::identity::print` reading
    // env vars baked by build.rs). Avoiding the executor also avoids
    // cloning `CliCommand` (which is not Clone-derived).
    let cli_format = cli.format;
    if matches!(&cli.command, Some(CliCommand::Identity)) {
        let mut stdout = std::io::stdout();
        cognicode_cli::identity::print(&mut stdout)?;
        return Ok(());
    }
    let output = CommandExecutor::execute(cli).await?;

    use cognicode_cli::cli::result::CommandOutput;
    if !matches!(output, CommandOutput::Other) {
        let mut stdout = std::io::stdout();
        cognicode_cli::presenter::present_output(&output, cli_format, &mut stdout)?;
        // The answer is on the wire before the process ends with the
        // code the command implies: the doctor is the case, and its
        // report is what the consumer reads.
        use std::io::Write;
        stdout.flush()?;
    }
    if let Some(code) = output.exit_code() {
        std::process::exit(code);
    }

    Ok(())
}
