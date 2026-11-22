//! How a workspace is confirmed as safe to run code from.

use crate::domain::value_objects::WorkspaceTrust;

/// The environment variable that grants a workspace trust.
///
/// The variable is the statement the *process* makes about the workspace it
/// was pointed at: an MCP client sets it in the server configuration, and
/// the `--trust-workspace` flag of the CLI and the MCP binary sets it for
/// the process it starts. The composition root reads it, so both binaries
/// answer the same question the same way.
pub const TRUST_ENV_VAR: &str = "COGNICODE_TRUST_WORKSPACE";

/// The trust the environment states for the workspace.
///
/// Anything but an explicit yes is a no: a workspace nobody confirmed is a
/// workspace that does not run code.
pub fn trust_from_environment() -> WorkspaceTrust {
    match std::env::var(TRUST_ENV_VAR) {
        Ok(value) => {
            let value = value.trim();
            if value.eq_ignore_ascii_case("1") || value.eq_ignore_ascii_case("true") {
                WorkspaceTrust::Trusted
            } else {
                WorkspaceTrust::Untrusted
            }
        }
        Err(_) => WorkspaceTrust::Untrusted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_variable_is_not_trust() {
        // The variable is not set in the test environment; when it is, the
        // resolver reads what the environment says and the test is skipped.
        if std::env::var_os(TRUST_ENV_VAR).is_some() {
            return;
        }
        assert_eq!(trust_from_environment(), WorkspaceTrust::Untrusted);
    }
}
