//! The runtime posture of a public install profile.
//!
//! # Why this exists
//!
//! `product/profiles.json` is the public truth about the profiles CogniCode
//! publishes, and it carries a `mutating` flag per profile. That flag is a
//! promise: a profile that declares `mutating: false` must not be able to
//! modify the workspace of whoever installed it.
//!
//! Until now the promise had no enforcement behind it. The read-only
//! machinery existed and was tested (`--read-only` on `cognicode-mcp`, and
//! the filtering in `cognicode_mcp::rmcp_adapter`), but nothing
//! connected the *profile* to it: `--read-only` is a flag a human types,
//! while a profile is something an installer resolves. `with_read_only` had
//! no caller at all.
//!
//! # Why the table lives here
//!
//! This is deliberately the single place that knows a profile's posture,
//! and the profile generator reads it from here rather than hard-coding a
//! second copy. A posture that exists only in a JSON file cannot be
//! enforced at runtime, and a posture duplicated in two places eventually
//! disagrees with itself.
//!
//! Unknown profiles are **not** treated as read-only here. This module is a
//! lookup table plus a predicate, and both report what they know: an
//! unclassified id has no posture, and the predicate says "not read-only"
//! because it cannot say otherwise.
//!
//! That makes [`ProfilePosture::is_profile_read_only`] the wrong tool for
//! anyone building a security posture out of a runtime string. It was used
//! that way by `CogniCodeHandler::for_profile`, which turned "I do not know
//! this profile" into "this profile may write". That caller now matches on
//! [`ProfilePosture::for_profile`] and refuses an unclassified id instead,
//! which is what this module's own doc comment on `for_profile` always
//! asked callers to do.
//!
//! A profile id is a runtime string, so an unclassified one is a runtime
//! surprise, not the compile-time concern it was previously described as.
//! The set of known profiles is closed and asserted in tests, so the risk
//! was never a bad table — it was an unknown key quietly inheriting the
//! permissive answer.

use serde::{Deserialize, Serialize};

/// What a profile is allowed to do to the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfilePosture {
    /// Reads only. Mutating tools are neither advertised nor callable.
    ReadOnly,
    /// Reads and writes.
    ReadWrite,
}

impl ProfilePosture {
    /// Whether this posture forbids workspace mutation.
    pub fn is_read_only(self) -> bool {
        matches!(self, ProfilePosture::ReadOnly)
    }
}

/// Every public profile and its posture. One row per profile, no exceptions.
///
/// `developer` is the only mutating profile: it exists to drive the
/// SDDK/OpenSpec workflow, which writes changes by design. `experimental` is
/// read-only, and `install: false`, so it is not installable in the first
/// place.
pub const PROFILE_POSTURES: &[(&str, ProfilePosture)] = &[
    ("core", ProfilePosture::ReadOnly),
    ("reviewer", ProfilePosture::ReadOnly),
    ("developer", ProfilePosture::ReadWrite),
    ("experimental", ProfilePosture::ReadOnly),
];

/// The posture the MCP server starts in when nobody asks for another one.
///
/// The server is read-only unless it is started with the write flag. This
/// is the same table the install profiles are read from, so the posture
/// the public contract publishes and the posture the server runs in are
/// the same fact and not two.
pub const MCP_DEFAULT_POSTURE: ProfilePosture = ProfilePosture::ReadOnly;

/// The flag that lifts the default posture of the MCP server.
///
/// The name is published with the posture, because a caller that wants to
/// write has to know which flag asks for it.
pub const MCP_WRITE_FLAG: &str = "--allow-write";

impl ProfilePosture {
    /// The posture of a public profile id.
    ///
    /// Returns `None` for an id that is not a public profile, so callers
    /// have to decide what an unknown profile means rather than inheriting
    /// a silent default.
    pub fn for_profile(profile_id: &str) -> Option<Self> {
        PROFILE_POSTURES
            .iter()
            .find(|(id, _)| *id == profile_id)
            .map(|(_, posture)| *posture)
    }

    /// Whether a profile must run read-only.
    ///
    /// Unclassified ids return `false` (permissive) for the reason documented
    /// on the module. Callers that want strict behaviour should match on
    /// [`ProfilePosture::for_profile`] instead.
    pub fn is_profile_read_only(profile_id: &str) -> bool {
        Self::for_profile(profile_id).is_some_and(|p| p.is_read_only())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_published_profile_has_a_posture() {
        // Mirrors `PUBLISHED_PROFILES` in the release contract. If a profile
        // is published without a posture here, the installer would fall back
        // to the permissive default without anyone noticing.
        for published in ["core", "reviewer"] {
            assert!(
                ProfilePosture::for_profile(published).is_some(),
                "published profile {published} has no posture"
            );
        }
    }

    #[test]
    fn reviewer_is_read_only() {
        assert_eq!(
            ProfilePosture::for_profile("reviewer"),
            Some(ProfilePosture::ReadOnly)
        );
        assert!(ProfilePosture::is_profile_read_only("reviewer"));
    }

    #[test]
    fn developer_is_the_only_mutating_profile() {
        let mutating: Vec<&str> = PROFILE_POSTURES
            .iter()
            .filter(|(_, posture)| !posture.is_read_only())
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(mutating, vec!["developer"]);
    }

    #[test]
    fn unknown_profile_is_reported_not_guessed() {
        assert_eq!(ProfilePosture::for_profile("nope"), None);
        assert!(!ProfilePosture::is_profile_read_only("nope"));
    }
}
