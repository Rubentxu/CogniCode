//! The authority of the MCP server: what it announces and what it permits.
//!
//! A server that announces a tool and then refuses it is lying to its
//! clients; a server that serves a tool it never announced is serving
//! something nobody asked for. The authority is therefore the two
//! together: **the announced surface, intersected with the permitted
//! posture**.
//!
//! The two refusals are told apart on purpose, because the caller's next
//! question differs:
//!
//! - a tool that mutates the workspace under a read-only posture is
//!   refused by the *posture* ([`InterfaceError::ReadOnly`]): the server
//!   could serve it if it were started differently;
//! - a tool the active surface does not publish is refused by the
//!   *surface* ([`InterfaceError::NotAnnounced`]): the tool is not
//!   offered, so it is not served, whatever the posture.
//!
//! Both refusals happen before any handler runs, and both are typed: the
//! client reads a kind and a sentence, never a silent success.
//!
//! The surface this module reads is the very set `tools/list` publishes —
//! [`visible_tools`] — so the list and the call cannot disagree about
//! what the server serves. The one name the list does not hold and the
//! server still serves is the retired alias, and that exception belongs
//! to the module that serves it, not to this one.

use cognicode_core::interface::mcp::error::InterfaceError;
use cognicode_core::interface::mcp::handlers::retired;
use cognicode_core::interface::surface::SurfaceProfile;

use crate::rmcp_adapter::tool_is_mutating;
use crate::surface_tools::visible_tools;

/// The refusal the *posture* gives, if it gives one.
///
/// A mutating tool under a read-only posture is refused because of what
/// it does. The authority comes from the declared `cognicode.authority`
/// field of the catalogue (the primary oracle), with no second list to
/// fall back to, and it fails closed: a tool nobody declared is treated
/// as mutating.
pub fn read_only_refusal(tool_name: &str, read_only: bool) -> Option<InterfaceError> {
    if tool_is_mutating(tool_name) && read_only {
        return Some(InterfaceError::ReadOnly {
            tool: tool_name.to_string(),
        });
    }
    None
}

/// The refusal the *surface* gives, if it gives one.
///
/// The set is the one `tools/list` publishes, so a tool that is not
/// announced is refused here for the same reason it is absent from the
/// list.
///
/// One exception, and it is the product's own decision: the retired names
/// are served although they are not advertised, because a name that
/// disappears without a word breaks the callers that still use it. The
/// alias module owns that list.
pub fn not_announced_refusal(
    tool_name: &str,
    profile: SurfaceProfile,
    read_only: bool,
) -> Option<InterfaceError> {
    if is_served_but_not_announced(tool_name) {
        return None;
    }
    if announces(tool_name, profile, read_only) {
        return None;
    }
    Some(InterfaceError::NotAnnounced {
        tool: tool_name.to_string(),
        profile: profile.as_str().to_string(),
    })
}

/// Whether the product still serves this name although it does not
/// advertise it.
///
/// The retired names left `tools/list` because they compute nothing of
/// their own, and they stay callable because their callers exist. The
/// module that serves them declares the list.
fn is_served_but_not_announced(tool_name: &str) -> bool {
    retired::RETIRED_ALIASES
        .iter()
        .any(|(name, _)| *name == tool_name)
}

/// The refusal this call gets, if it gets one.
///
/// The posture is judged first: it is the more specific reason, and it is
/// the one that names what to change to be allowed.
pub fn authority_refusal(
    tool_name: &str,
    profile: SurfaceProfile,
    read_only: bool,
) -> Option<InterfaceError> {
    read_only_refusal(tool_name, read_only)
        .or_else(|| not_announced_refusal(tool_name, profile, read_only))
}

/// Whether the server publishes this tool right now.
///
/// The answer comes from the same function `tools/list` uses, so a tool
/// that is served is a tool that was announced.
pub fn announces(tool_name: &str, profile: SurfaceProfile, read_only: bool) -> bool {
    visible_tools(profile, read_only)
        .iter()
        .any(|tool| tool.name.as_ref() == tool_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cognicode_core::interface::mcp::error::ErrorKind;

    /// The four tools that mutate the workspace, as the catalogue declares
    /// them. The list is read from the catalogue rather than written here,
    /// so a new mutating tool cannot slip past this module's tests.
    fn mutating_tools() -> Vec<String> {
        crate::rmcp_adapter::mutating_tool_names()
    }

    #[test]
    fn the_mutating_tools_are_the_four_the_catalogue_declares() {
        let mut names = mutating_tools();
        names.sort();
        assert_eq!(
            names,
            vec![
                "change".to_string(),
                "edit_file".to_string(),
                "reparse_on_edit".to_string(),
                "write_file".to_string(),
            ],
            "the mutating set is read from the catalogue"
        );
    }

    #[test]
    fn a_mutating_tool_under_the_read_only_posture_is_refused_by_the_posture() {
        for tool in mutating_tools() {
            let refusal = authority_refusal(&tool, SurfaceProfile::Full, true)
                .expect("a mutating tool is refused under the read-only posture");
            assert_eq!(refusal.kind(), ErrorKind::ReadOnly, "{tool}");
        }
    }

    #[test]
    fn a_tool_the_surface_does_not_publish_is_refused_by_the_surface() {
        // The `default` surface publishes the goals that answer before the
        // analysis; `write_file` is not one of them.
        let refusal = authority_refusal("write_file", SurfaceProfile::Default, false)
            .expect("the default surface does not publish write_file");
        assert_eq!(refusal.kind(), ErrorKind::NotAnnounced, "{refusal}");
    }

    #[test]
    fn a_published_tool_under_a_writable_posture_is_served() {
        for profile in [
            SurfaceProfile::Default,
            SurfaceProfile::Full,
            SurfaceProfile::Legacy,
        ] {
            // The tool is taken from the surface's own list, so the test
            // cannot assert a name the surface does not publish: `status`
            // is a goal, and the `legacy` surface publishes no goal.
            let published = crate::surface_tools::visible_tools(profile, false);
            assert!(!published.is_empty(), "{profile:?} publishes nothing");
            let tool = published[0].name.as_ref().to_string();
            let refusal = authority_refusal(&tool, profile, false);
            assert!(
                refusal.is_none(),
                "{profile:?} publishes {tool}: {refusal:?}"
            );
        }
    }
}
