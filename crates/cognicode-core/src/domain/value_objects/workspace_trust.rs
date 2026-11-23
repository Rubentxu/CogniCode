//! Whether the workspace may run code.

/// Whether the workspace has been confirmed as safe to execute code from.
///
/// Starting a language server is not a read: `rust-analyzer` runs the
/// workspace's `build.rs` and its proc-macros, and the Java and Kotlin
/// servers import the Gradle build. A read-only query (`hover`,
/// `go_to_definition`, `find_references`) would therefore run the code of a
/// workspace nobody confirmed.
///
/// This value is the answer to "may this workspace run code?". It carries
/// no policy: the decision not to start a server belongs to the
/// infrastructure that would start it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkspaceTrust {
    /// Nobody confirmed the workspace: no language server may be started.
    #[default]
    Untrusted,
    /// The operator confirmed the workspace: language servers may be started.
    Trusted,
}

impl WorkspaceTrust {
    /// Why a language server is not started, and how to grant trust.
    ///
    /// One sentence, owned by the value: the refusal the process manager
    /// reports and the note the answer carries are the same words, so a
    /// consumer cannot read one and be told another.
    pub const REFUSAL: &'static str = "the workspace is not trusted: no language server is started in an untrusted workspace (a language server runs the workspace build); grant trust with --trust-workspace or COGNICODE_TRUST_WORKSPACE=1";

    /// Whether the workspace may run code.
    pub const fn is_trusted(self) -> bool {
        matches!(self, WorkspaceTrust::Trusted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_is_trusted_by_default() {
        assert_eq!(WorkspaceTrust::default(), WorkspaceTrust::Untrusted);
        assert!(!WorkspaceTrust::Untrusted.is_trusted());
        assert!(WorkspaceTrust::Trusted.is_trusted());
    }

    #[test]
    fn the_refusal_names_how_to_grant_trust() {
        assert!(WorkspaceTrust::REFUSAL.contains("not trusted"));
        assert!(WorkspaceTrust::REFUSAL.contains("--trust-workspace"));
        assert!(WorkspaceTrust::REFUSAL.contains("COGNICODE_TRUST_WORKSPACE"));
    }
}
