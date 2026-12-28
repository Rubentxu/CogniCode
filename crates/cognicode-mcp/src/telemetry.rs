//! Telemetry opt-in decision for the MCP server.
//!
//! `COGNICODE_TELEMETRY=1` is the only value that enables the OTLP metrics
//! exporter: the comparison is exact, and every other value (unset, empty,
//! `"0"`, `"true"`, `"yes"`, `" 1"`) keeps telemetry off.
//!
//! CGH-334: the decision is a pure value so a check can assert both the
//! filter (which values opt in) and the initialization side effect (whether
//! the exporter builder runs) without reading a log line. A log line is not
//! a contract: an ambient `RUST_LOG` can suppress it and make the check look
//! at the log configuration instead of at the server's decision.

/// Environment variable that carries the opt-in.
pub const TELEMETRY_ENV: &str = "COGNICODE_TELEMETRY";
/// The single value that opts in.
pub const TELEMETRY_ENABLED_VALUE: &str = "1";

/// The telemetry decision derived from the environment value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetryDecision {
    enabled: bool,
}

impl TelemetryDecision {
    /// Filter one raw environment value. Only an exact `"1"` opts in.
    pub fn from_value(raw: Option<&str>) -> Self {
        Self {
            enabled: raw == Some(TELEMETRY_ENABLED_VALUE),
        }
    }

    /// Read the opt-in from the process environment.
    pub fn from_env() -> Self {
        Self::from_value(std::env::var(TELEMETRY_ENV).ok().as_deref())
    }

    /// Whether telemetry is enabled.
    pub fn enabled(self) -> bool {
        self.enabled
    }

    /// Whether the OTLP exporter must be built and installed.
    pub fn initializes_exporter(self) -> bool {
        self.enabled
    }

    /// The announcement written once the decision has been applied.
    pub fn announcement(self) -> &'static str {
        if self.enabled {
            "telemetry enabled via COGNICODE_TELEMETRY=1"
        } else {
            "telemetry disabled (opt-in via COGNICODE_TELEMETRY=1)"
        }
    }
}

/// Apply the initialization step only when the decision asks for it.
///
/// Returns whether `initialize` was invoked. The closure is never called for
/// a disabled decision, so a flipped opt-in filter is observable as a call
/// that should not have happened.
pub fn initialize_exporter_if_enabled<E, F>(
    decision: TelemetryDecision,
    initialize: F,
) -> Result<bool, E>
where
    F: FnOnce() -> Result<(), E>,
{
    if decision.initializes_exporter() {
        initialize()?;
        Ok(true)
    } else {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_accepts_only_the_exact_one_value() {
        assert!(TelemetryDecision::from_value(Some("1")).enabled());
        assert!(TelemetryDecision::from_value(Some("1")).initializes_exporter());

        for raw in [
            None,
            Some(""),
            Some("0"),
            Some("true"),
            Some("yes"),
            Some(" 1"),
            Some("1 "),
            Some("01"),
        ] {
            let decision = TelemetryDecision::from_value(raw);
            assert!(
                !decision.enabled(),
                "value {raw:?} must not opt into telemetry"
            );
            assert!(
                !decision.initializes_exporter(),
                "value {raw:?} must not initialize the exporter"
            );
        }
    }

    #[test]
    fn disabled_decision_does_not_run_the_initializer() {
        let mut calls = 0;
        let invoked = initialize_exporter_if_enabled(
            TelemetryDecision::from_value(None),
            || -> Result<(), ()> {
                calls += 1;
                Ok(())
            },
        )
        .expect("disabled initialization cannot fail");
        assert!(!invoked, "disabled telemetry must not initialize");
        assert_eq!(calls, 0, "the initializer must not be called at all");
    }

    #[test]
    fn enabled_decision_runs_the_initializer_once() {
        let mut calls = 0;
        let invoked = initialize_exporter_if_enabled(
            TelemetryDecision::from_value(Some("1")),
            || -> Result<(), ()> {
                calls += 1;
                Ok(())
            },
        )
        .expect("enabled initialization succeeds");
        assert!(invoked, "enabled telemetry must initialize");
        assert_eq!(calls, 1, "the initializer runs exactly once");
    }

    #[test]
    fn initialization_error_propagates_only_when_enabled() {
        let err = initialize_exporter_if_enabled(
            TelemetryDecision::from_value(Some("1")),
            || -> Result<(), &'static str> { Err("no endpoint") },
        )
        .expect_err("enabled initialization error must propagate");
        assert_eq!(err, "no endpoint");

        let ok = initialize_exporter_if_enabled(
            TelemetryDecision::from_value(Some("0")),
            || -> Result<(), &'static str> { Err("never called") },
        )
        .expect("disabled telemetry never calls the initializer");
        assert!(!ok);
    }

    #[test]
    fn announcement_names_the_decision_it_was_applied_to() {
        let disabled = TelemetryDecision::from_value(None);
        assert!(disabled.announcement().contains("telemetry disabled"));
        let enabled = TelemetryDecision::from_value(Some("1"));
        assert!(enabled.announcement().contains("telemetry enabled"));
    }
}
