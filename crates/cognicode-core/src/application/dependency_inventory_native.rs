//! The native resolution of a workspace unit: what the operator asks for
//! and what the host collected.
//!
//! The native resolution of a unit is the one thing in the inventory that
//! leaves the machine: the package manager itself is asked to resolve the
//! unit, under an authorisation, inside an isolation-capable sandbox. It
//! is opt-in in three ways at once: the operator asks for it explicitly,
//! the operator authorises it with a token, and the execution is served
//! by a backend that can isolate the work.
//!
//! This module holds the **contract** of that resolution, not its
//! machinery: the request the operator makes, and the layer the host
//! collected. The machinery needs the execution seam — the spec, the
//! outcome and the backend trait — and that seam lives in
//! `cognicode-governed-improvement`, which is not a member of the
//! default build of this crate and depends on this crate, so this crate
//! cannot depend on it back.
//!
//! The consequence is deliberate and stated here: the core answers the
//! inventory with the native layer **not collected**, naming the reason,
//! and the host that can serve the resolution collects it and hands the
//! layer over. The absence of the facts is never read as their absence
//! in the unit, because the layer says which it is.

use crate::domain::dependency_inventory::native::NativeLayer;
use crate::refactor::apply::AuthorizationToken;

/// What the operator authorised, and which unit it applies to.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeRequest {
    /// The unit root, relative to the workspace. An empty value or `.` is
    /// the workspace root.
    pub unit_root: String,
    /// The authorisation of the operator. It is judged by the same rule as
    /// every other authorisation of this repository: a non-empty value and
    /// a moment of issue inside the window.
    pub authorisation: AuthorizationToken,
}

/// The native resolution of a unit, already collected by the host.
///
/// The core applies the layer to the unit it names and keeps it as it
/// came: the coverage the host measured, the note that says why the
/// facts are missing when they are, and the packages and edges the
/// resolution published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedNative {
    /// The unit root, relative to the workspace. An empty value or `.` is
    /// the workspace root.
    pub unit_root: String,
    /// The layer of the unit.
    pub layer: NativeLayer,
}

impl CollectedNative {
    /// The layer of a unit whose native resolution was not obtained.
    ///
    /// The reason is the one the refusal carries, so a reader never takes
    /// the absence of the facts for their absence in the unit.
    #[must_use]
    pub fn not_collected(unit_root: &str, reason: &str) -> Self {
        Self {
            unit_root: unit_root.to_string(),
            layer: NativeLayer::not_collected(reason),
        }
    }
}
