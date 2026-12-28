//! CogniCode MCP Server Binary

use clap::Parser;
use cognicode_mcp::rmcp_adapter::CogniCodeHandler;
use cognicode_mcp::telemetry::{TelemetryDecision, initialize_exporter_if_enabled};
use opentelemetry::global;
use opentelemetry_otlp::MetricExporter;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use rayon::ThreadPoolBuilder;
use rmcp::transport::io::stdio;
use std::path::PathBuf;
use tracing::info;

// Declared only when this binary is built with `measure-alloc`; the shipped
// default build keeps the system allocator untouched.
#[cfg(feature = "measure-alloc")]
#[global_allocator]
static MEASURE_GLOBAL_ALLOCATOR: cognicode_core::application::measure::CountingAlloc =
    cognicode_core::application::measure::CountingAlloc;

#[derive(Parser)]
#[command(
    name = "cognicode-mcp",
    version,
    about = "CogniCode MCP Server — read-only by default; --allow-write enables the tools that mutate the workspace",
    long_about = include_str!("help/long_about.txt")
)]
struct Args {
    #[arg(short, long, default_value = ".")]
    cwd: PathBuf,
    /// Run in read-only mode. This is the default posture: the tools that
    /// mutate the workspace (`change`, `edit_file`, `reparse_on_edit`,
    /// `write_file`) are neither announced nor callable. Kept because it
    /// says what the default already is, and it cannot be combined with
    /// `--allow-write`.
    #[arg(long, default_value_t = false, conflicts_with = "allow_write")]

    /// Trust the workspace: a language server runs the workspace build, so
    /// one only starts in a workspace that was confirmed.
    #[arg(long, default_value_t = false)]
    trust_workspace: bool,
    /// PRF-SEC-02: run in read-only mode. Mutating tools (write_file,
    /// edit_file, reparse_on_edit) are hidden from tools/list and rejected.
    #[arg(long, default_value_t = false)]
    read_only: bool,
    /// Let the server run the tools that mutate the workspace (`change`,
    /// `edit_file`, `reparse_on_edit`, `write_file`). Without this flag the
    /// server is read-only, and a mutating call is refused with the typed
    /// `ReadOnly` error.
    #[arg(long, default_value_t = false)]
    allow_write: bool,
    /// TASK-84: the surface this server publishes in `tools/list`.
    ///
    /// `default` publishes the goals that answer before the analysis,
    /// `full` publishes every goal and every tool, and `legacy` publishes
    /// the tools with the notice that names the goal that replaces them.
    /// This is not the install profile (`core`, `reviewer`, ...): that one
    /// decides what the server may do, this one decides what it announces.
    /// A tool the active surface does not publish is refused when it is
    /// called.
    #[arg(long, default_value = "default")]
    profile: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    cognicode_core::application::measure::init_from_env(cfg!(feature = "measure-alloc"));
    let args = Args::parse();

    // `--trust-workspace` is the statement the process makes about the
    // workspace it was pointed at: a language server runs the workspace
    // build, so one only starts when the operator confirmed it. The
    // environment variable is the single place that says so; the flag
    // states it for this process.
    if args.trust_workspace {
        // SAFETY: called before any threads are spawned
        unsafe {
            std::env::set_var(
                cognicode_core::infrastructure::lsp::trust::TRUST_ENV_VAR,
                "1",
            )
        };
    }

    if !args.cwd.exists() {
        eprintln!("Error: Directory '{}' does not exist", args.cwd.display());
        std::process::exit(1);
    }

    // Una superficie que no se conoce no se asume: el servidor publicaría
    // algo que nadie pidió, y el que lo pidió no sabría qué recibe.
    let profile = match cognicode_core::interface::surface::SurfaceProfile::parse(&args.profile) {
        Some(profile) => profile,
        None => {
            eprintln!(
                "Error: unknown surface profile '{}'. The profiles are: {}.",
                args.profile,
                cognicode_core::interface::surface::SurfaceProfile::names().join(", ")
            );
            std::process::exit(2);
        }
    };

    let subscriber = tracing_subscriber::FmtSubscriber::builder()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .compact()
        .with_writer(std::io::stderr)
        .finish();

    tracing::subscriber::set_global_default(subscriber).expect("Failed to set subscriber");

    // PRF-SEC-03: telemetry is OPT-IN. Metrics are only exported when
    // COGNICODE_TELEMETRY=1 is set; by default no OTLP connection is
    // attempted (and no code source is ever sent). CGH-334: the filter and
    // the initialization decision live in `cognicode_mcp::telemetry`, so the
    // check does not depend on an ambient log line to observe them.
    let telemetry = TelemetryDecision::from_env();
    initialize_exporter_if_enabled(telemetry, || -> Result<(), Box<dyn std::error::Error>> {
        // Default endpoint: http://localhost:4317 (configurable via OTEL_EXPORTER_OTLP_ENDPOINT env var)
        let exporter = MetricExporter::builder().with_tonic().build()?;

        // CR-07: OTel 0.27 -> 0.29. In 0.29 `PeriodicReader` no longer takes a
        // runtime — `builder()` takes only the exporter and the reader spawns
        // its own OS thread ("OpenTelemetry.Metrics.PeriodicReader"). The
        // `rt-tokio` runtime argument and `with_runtime()` were removed, so
        // dropping the argument here is the whole migration for this call site.
        // Behaviour is preserved: the same 60s default interval applies, and
        // it is still overridable via `OTEL_METRIC_EXPORT_INTERVAL`.
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter).build();
        let meter_provider = SdkMeterProvider::builder().with_reader(reader).build();

        // Set the global meter provider
        global::set_meter_provider(meter_provider);
        Ok(())
    })?;
    info!("{}", telemetry.announcement());

    // Initialize global tool metrics
    if let Err(e) = cognicode_core::infrastructure::telemetry::init_global_metrics() {
        tracing::warn!("Failed to initialize global metrics: {}", e);
    }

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

    info!(
        "Starting CogniCode MCP Server v{}",
        env!("CARGO_PKG_VERSION")
    );

    // Standalone in-memory handler — the PG-connected Mode B was
    // removed with the full postgres removal (e29-7).
    info!("Starting standalone in-memory handler");
    // The posture is read-only unless the operator asks for the writes
    // with `--allow-write`: the default of the server is the one the
    // public contract publishes (`product/profiles.json`). `--read-only`
    // says the same thing the default says, and the two flags cannot be
    // combined, so the posture never depends on how it was phrased.
    let read_only = args.read_only || !args.allow_write;
    let handler = CogniCodeHandler::with_profile(args.cwd, read_only, profile);
    let transport = stdio();
    let server = rmcp::serve_server(handler, transport).await?;

    // Keep the server running until the transport closes or cancellation is requested
    server.waiting().await?;

    Ok(())
}
