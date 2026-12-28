//! The telemetry exporter is opt-in, and the opt-in has to be observable
//! without depending on a log line.
//!
//! The mutation gate found that the decision was not asserted anywhere:
//! flipping the comparison from `==` to `!=` turned telemetry ON for every
//! server that did not ask for it, and no test in the repository noticed.
//!
//! CGH-334: the old check read the "telemetry disabled" line from stderr,
//! which made the verdict depend on the ambient `RUST_LOG` filter. The
//! decision now lives in `cognicode_mcp::telemetry` and these checks assert
//! the filter (only the exact value `"1"` opts in) and the initialization
//! (whether the exporter builder runs) directly. One binary smoke test keeps
//! the entry wired, with the ambient log variables cleared so it cannot be
//! suppressed or amplified by the caller's environment.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use cognicode_mcp::telemetry::{TelemetryDecision, initialize_exporter_if_enabled};

/// The server binary under test.
fn server_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cognicode-mcp"))
}

/// A workspace the server can be pointed at.
fn fixture_ws() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp_03_ws")
}

/// Read the server's stderr until the telemetry announcement shows up.
///
/// The read happens on its own thread because `read` blocks: the deadline
/// has to be enforced by the caller, not by the reader. The binary smoke
/// clears `RUST_LOG` before spawning so the announcement is emitted by the
/// default `info` filter, not by whatever log level the ambient shell set.
fn read_until_telemetry_announcement(stderr: impl Read + Send + 'static) -> String {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = stderr;
        let mut all = String::new();
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            all.push_str(&String::from_utf8_lossy(&buf[..n]));
            if all.contains("telemetry disabled") || all.contains("telemetry enabled") {
                break;
            }
        }
        let _ = tx.send(all);
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap_or_default()
}

#[test]
fn the_filter_accepts_only_the_exact_opt_in_and_rejects_every_other_value() {
    // An opt-in change (for example `==` -> `!=`) makes the `None` row
    // enabled, so this table fails instead of reporting a green server that
    // now exports without being asked.
    for raw in [
        None,
        Some(""),
        Some("0"),
        Some("false"),
        Some("true"),
        Some("yes"),
        Some(" 1"),
        Some("1 "),
        Some("01"),
    ] {
        let decision = TelemetryDecision::from_value(raw);
        assert!(
            !decision.enabled(),
            "COGNICODE_TELEMETRY={raw:?} must leave telemetry disabled"
        );
        assert!(
            !decision.initializes_exporter(),
            "COGNICODE_TELEMETRY={raw:?} must not initialize the exporter"
        );
    }

    let opted_in = TelemetryDecision::from_value(Some("1"));
    assert!(opted_in.enabled(), "exact value \"1\" opts in");
    assert!(
        opted_in.initializes_exporter(),
        "the opt-in initializes the exporter"
    );
}

#[test]
fn initialization_runs_only_for_the_enabled_decision() {
    let mut disabled_calls = 0;
    let disabled_invoked = initialize_exporter_if_enabled(
        TelemetryDecision::from_value(None),
        || -> Result<(), ()> {
            disabled_calls += 1;
            Ok(())
        },
    )
    .expect("a disabled decision cannot fail");
    assert!(!disabled_invoked);
    assert_eq!(
        disabled_calls, 0,
        "the exporter builder must not run when telemetry is disabled"
    );

    let mut enabled_calls = 0;
    let enabled_invoked = initialize_exporter_if_enabled(
        TelemetryDecision::from_value(Some("1")),
        || -> Result<(), ()> {
            enabled_calls += 1;
            Ok(())
        },
    )
    .expect("an enabled decision succeeds");
    assert!(enabled_invoked);
    assert_eq!(
        enabled_calls, 1,
        "the exporter builder runs exactly once when telemetry is enabled"
    );
}

#[test]
fn the_binary_entry_reads_the_filter_and_applies_the_initialization() {
    let main = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs");
    let text = std::fs::read_to_string(&main)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", main.display()));
    assert!(
        text.contains("TelemetryDecision::from_env()"),
        "main must read the opt-in through the shared decision"
    );
    assert!(
        text.contains("initialize_exporter_if_enabled"),
        "main must apply the exporter initialization through the shared decision"
    );
    assert!(
        !text.contains("var(\"COGNICODE_TELEMETRY\")"),
        "main must not compare the environment variable on its own: the          filter lives in cognicode_mcp::telemetry"
    );
}

#[test]
fn the_binary_reports_telemetry_disabled_when_no_ambient_log_is_present() {
    let mut child = Command::new(server_binary())
        .arg("--cwd")
        .arg(fixture_ws())
        .env_remove("COGNICODE_TELEMETRY")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn cognicode-mcp");

    let stderr = child.stderr.take().expect("stderr is piped");
    let announced = read_until_telemetry_announcement(stderr);
    let _ = child.kill();
    let _ = child.wait();

    assert!(
        announced.contains("telemetry disabled"),
        "the server did not report telemetry as disabled, so the opt-in is          not what the code does. stderr:\n{announced}"
    );
}
