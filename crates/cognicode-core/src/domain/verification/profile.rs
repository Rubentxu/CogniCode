//! Language profiles of the scalar verification backend (AFV-12).
//!
//! One backend — contract vocabulary, typed-body IR, symbolic
//! execution, SMT normalization and every engine built on them
//! (scalar AFV-01, BMC AFV-02, modular AFV-03) — serves several
//! language frontends. A *profile* names the fragment one frontend
//! accepts plus the toolchain/version pin that frontend was
//! conformance-tested against. Reports carry the profile id and the
//! [`LanguageId`] so CLI, MCP and external consultative consumers
//! (e.g. Guard) can tell a Go verdict from a Rust one without a
//! second result vocabulary.
//!
//! Registered profiles:
//!
//! - `rust-scalar-v1` ([`super::types::PROFILE_ID`]): the original
//!   Rust scalar fragment over `syn`.
//! - `go-scalar-v1` ([`GO_PROFILE_ID`]): pure scalar Go functions
//!   lowered by the `go/types` + `go/ssa` frontend in
//!   `infrastructure::verification::go_frontend`. Functions using
//!   goroutines, channels, calls, loops or any other unmodelled
//!   construct are refused as gaps by that frontend and never reach
//!   the backend, so they cannot raise coverage.

use serde::{Deserialize, Serialize};

use super::types::PROFILE_ID;

/// Profile identifier of the Go scalar fragment (AFV-12).
pub const GO_PROFILE_ID: &str = "go-scalar-v1";

/// Go toolchain pin the Go frontend conformance corpus was run
/// against (`go version` at corpus time).
pub const GO_VERSION_PIN: &str = "go1.27.5";

/// `golang.org/x/tools` pin providing `go/packages` and `go/ssa` in
/// the Go frontend module (`crates/cognicode-core/go-frontend`).
pub const GO_XTOOLS_VERSION_PIN: &str = "v0.54.0";

/// Default build tags of the Go profile: none. The frontend accepts
/// tags explicitly and records them in its translation output.
pub const GO_BUILD_TAGS: &[&str] = &[];

/// A source language whose scalar functions the backend can check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageId {
    /// Rust (`rust-scalar-v1`, the original frontend).
    #[default]
    Rust,
    /// Go (`go-scalar-v1`, AFV-12).
    Go,
}

impl LanguageId {
    /// Stable lowercase name published in reports.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Go => "go",
        }
    }

    /// Parse a CLI/API language name (`rust`/`go`, case-insensitive).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "rust" => Some(Self::Rust),
            "go" => Some(Self::Go),
            _ => None,
        }
    }

    /// The profile id this language publishes.
    #[must_use]
    pub fn profile_id(self) -> &'static str {
        match self {
            Self::Rust => PROFILE_ID,
            Self::Go => GO_PROFILE_ID,
        }
    }

    /// Language of a profile id. Unknown profiles conservatively
    /// map to Rust only when they are the Rust profile; anything
    /// else returns `None` so callers never guess.
    #[must_use]
    pub fn from_profile(profile: &str) -> Option<Self> {
        match profile {
            PROFILE_ID => Some(Self::Rust),
            GO_PROFILE_ID => Some(Self::Go),
            _ => None,
        }
    }
}

/// One registered language profile: the descriptor external
/// consumers (CLI/MCP/Guard) receive alongside coverage and witness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageProfile {
    /// Source language.
    pub language: LanguageId,
    /// Fragment profile identifier published in reports.
    pub profile_id: String,
    /// Human-readable fragment summary.
    pub description: String,
    /// Frontend toolchain name (e.g. `go/types+go/ssa`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontend: Option<String>,
    /// Pinned frontend toolchain version, when the profile has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolchain_pin: Option<String>,
}

/// Every profile the backend currently serves, in registration
/// order. This is the registry Guard/MCP consult: a language not
/// listed here has no profile and must not be assumed verifiable.
#[must_use]
pub fn registered_profiles() -> Vec<LanguageProfile> {
    vec![
        LanguageProfile {
            language: LanguageId::Rust,
            profile_id: PROFILE_ID.to_string(),
            description: "Rust scalar fragment: free functions/methods over i32/usize/bool/enum \
                          with checked arithmetic, if/match, no loops or calls"
                .to_string(),
            frontend: Some("syn".to_string()),
            toolchain_pin: None,
        },
        LanguageProfile {
            language: LanguageId::Go,
            profile_id: GO_PROFILE_ID.to_string(),
            description: "Go scalar fragment: pure free functions over bool/integer scalars \
                          (fixed widths from go/types for the target GOARCH), + - *, \
                          comparisons, &&/||/!, if/else, value-preserving or guarded \
                          conversions, single scalar result or (scalar, error) with nil \
                          error on every return. Goroutines, channels, maps/slices, \
                          calls, loops, floats and division are gaps, not modelled."
                .to_string(),
            frontend: Some("go/types+go/ssa".to_string()),
            toolchain_pin: Some(format!(
                "{GO_VERSION_PIN} + golang.org/x/tools {GO_XTOOLS_VERSION_PIN}"
            )),
        },
    ]
}

/// Map a Rust-style target triple to the `(GOOS, GOARCH)` pair the Go
/// frontend models machine widths for. Unknown components fall back
/// to `linux`/`amd64` — the recorded target in the report always
/// shows the triple the caller asked for, and the frontend output
/// records the GOOS/GOARCH it actually used.
#[must_use]
pub fn go_target_for_triple(triple: &str) -> (String, String) {
    let goos = if triple.contains("windows") {
        "windows"
    } else if triple.contains("darwin") {
        "darwin"
    } else if triple.contains("freebsd") {
        "freebsd"
    } else {
        "linux"
    };
    let goarch = if triple.contains("aarch64") || triple.contains("arm64") {
        "arm64"
    } else if triple.contains("i686") || triple.contains("i586") || triple.contains("x86_32") {
        "386"
    } else if triple.contains("riscv64") {
        "riscv64"
    } else if triple.contains("powerpc64") {
        "ppc64le"
    } else {
        "amd64"
    };
    (goos.to_string(), goarch.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_rust_and_go_with_stable_ids() {
        let profiles = registered_profiles();
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].profile_id, PROFILE_ID);
        assert_eq!(profiles[0].language, LanguageId::Rust);
        assert_eq!(profiles[1].profile_id, GO_PROFILE_ID);
        assert_eq!(profiles[1].language, LanguageId::Go);
        assert_eq!(LanguageId::from_profile(PROFILE_ID), Some(LanguageId::Rust));
        assert_eq!(
            LanguageId::from_profile(GO_PROFILE_ID),
            Some(LanguageId::Go)
        );
        assert_eq!(LanguageId::from_profile("kotlin-scalar-v1"), None);
        let pin = profiles[1].toolchain_pin.as_deref().expect("go pin");
        assert!(pin.contains(GO_VERSION_PIN), "{pin}");
        assert!(pin.contains(GO_XTOOLS_VERSION_PIN), "{pin}");
    }

    #[test]
    fn triple_mapping_records_goos_goarch() {
        assert_eq!(
            go_target_for_triple("x86_64-unknown-linux-gnu"),
            ("linux".to_string(), "amd64".to_string())
        );
        assert_eq!(
            go_target_for_triple("aarch64-apple-darwin"),
            ("darwin".to_string(), "arm64".to_string())
        );
        assert_eq!(LanguageId::parse("Go"), Some(LanguageId::Go));
        assert_eq!(LanguageId::parse("rust"), Some(LanguageId::Rust));
        assert_eq!(LanguageId::parse("python"), None);
    }
}
