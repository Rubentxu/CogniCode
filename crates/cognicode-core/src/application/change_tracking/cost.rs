//! Change-tracking cost vocabulary: the work identity and the
//! measured-cost estimator.
//!
//! Both types are pure value types with no evidence-kernel dependency
//! (`WorkId` wraps a `NamespacedName`; `CostEstimator` is a sliding
//! window of integer unit costs), so the module is ungated: the
//! graph-query surface cites them without the kernel. `planner` and
//! `scheduling` re-export them, so the paths the gated modules spell
//! keep resolving (CGH-218 AC6a).

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::domain::naming::NamespacedName;

/// Logical identity of a piece of work.
///
/// Opaque; we do NOT yet build a job taxonomy (`enum WorkKind`).
/// e69/e70 may evolve this; e68 stays minimal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkId(NamespacedName);

impl WorkId {
    /// Construct a WorkId from a validated `namespace.name`.
    pub fn new(name: NamespacedName) -> Self {
        Self(name)
    }

    /// Borrow the underlying namespaced name.
    pub fn as_namespaced_name(&self) -> &NamespacedName {
        &self.0
    }
}

impl std::fmt::Display for WorkId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.as_str())
    }
}

/// Measure-based cost estimator: integer mean of the most recent
/// `ESTIMATOR_WINDOW` observed unit costs per `WorkId`. Cold work
/// has no estimate; callers supply a conservative default.
#[derive(Debug, Default)]
pub struct CostEstimator {
    samples: Mutex<BTreeMap<String, Vec<u64>>>,
}

/// Sliding window cap so long-lived daemons do not grow samples
/// without bound.
const ESTIMATOR_WINDOW: usize = 16;

impl CostEstimator {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one measured cost for a work item.
    pub fn observe(&self, work: &WorkId, units: u64) {
        let mut samples = self.samples.lock().expect("estimator lock");
        let values = samples
            .entry(work.as_namespaced_name().as_str().to_string())
            .or_default();
        values.push(units);
        let excess = values.len().saturating_sub(ESTIMATOR_WINDOW);
        values.drain(..excess);
    }

    /// Mean of the observed samples, or `None` when cold.
    #[must_use]
    pub fn estimate(&self, work: &WorkId) -> Option<u64> {
        let samples = self.samples.lock().expect("estimator lock");
        let values = samples.get(work.as_namespaced_name().as_str())?;
        let sum: u64 = values.iter().sum();
        Some(sum / values.len() as u64)
    }

    /// Estimate when measured, `default` when cold.
    #[must_use]
    pub fn estimate_or(&self, work: &WorkId, default: u64) -> u64 {
        self.estimate(work).unwrap_or(default)
    }
}
