//! Detector backend advertising `SymbolicFeasibility` (AFV-01 AC3).
//!
//! Planning honesty: this backend advertises `SymbolicFeasibility`
//! only when constructed over a real solver. With the default
//! [`UnsupportedSolver`] it advertises nothing, so detector planning
//! keeps failing loud exactly as before AFV-01.
//!
//! Execution gap (named, not hidden): `AnalysisInput` has no
//! scalar-verification view yet, so `run` fails loud with
//! `MissingInput` instead of fabricating findings. Selection by the
//! planner is demonstrated; detector execution over a verification
//! view is future work.

use std::collections::BTreeSet;

use crate::domain::findings::admission::AdmittedDetector;
use crate::domain::findings::detector_ir::AnalysisCapability;
use crate::domain::findings::execution::{AnalysisInput, BackendError, DetectorBackend};
use crate::domain::findings::finding::EvidenceClass;
use crate::domain::findings::outcome::DetectorOutcome;
use crate::domain::verification::port::SmtSolver;

use super::UnsupportedSolver;

/// Backend that provides symbolic feasibility when backed by a real
/// solver.
pub struct ScalarSymbolicBackend {
    solver: Box<dyn SmtSolver>,
    provides_symbolic: bool,
}

impl ScalarSymbolicBackend {
    /// Backend over `solver`. `provides_symbolic` must be true only
    /// for a real SMT backend; the capability advertisement follows
    /// this flag, never a claim inside `run`.
    #[must_use]
    pub fn with_solver(solver: Box<dyn SmtSolver>, provides_symbolic: bool) -> Self {
        Self {
            solver,
            provides_symbolic,
        }
    }

    /// Backend with no solver: advertises no capability.
    #[must_use]
    pub fn without_solver() -> Self {
        Self {
            solver: Box::new(UnsupportedSolver),
            provides_symbolic: false,
        }
    }

    /// Name of the backing solver (`none` without one).
    #[must_use]
    pub fn solver_name(&self) -> &str {
        self.solver.name()
    }
}

impl DetectorBackend for ScalarSymbolicBackend {
    fn name(&self) -> &'static str {
        "scalar-symbolic"
    }

    fn capabilities(&self) -> BTreeSet<AnalysisCapability> {
        if self.provides_symbolic {
            [AnalysisCapability::SymbolicFeasibility]
                .into_iter()
                .collect()
        } else {
            BTreeSet::new()
        }
    }

    fn evidence_ceiling(&self) -> EvidenceClass {
        EvidenceClass::A
    }

    fn run(
        &self,
        _admitted: &AdmittedDetector,
        _input: &AnalysisInput,
    ) -> Result<DetectorOutcome, BackendError> {
        Err(BackendError::MissingInput("scalar-verification-view"))
    }
}
