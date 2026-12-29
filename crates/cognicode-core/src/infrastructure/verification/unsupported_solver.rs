//! Honest no-backend solver: the default when the `smt-z3` feature
//! is off. Reports the missing capability explicitly; it never
//! fabricates a verdict.

use crate::domain::verification::port::{SmtSolver, SolverError, SolverOutcome};

/// Solver that always refuses with `CapabilityMissing`.
#[derive(Debug, Default)]
pub struct UnsupportedSolver;

impl SmtSolver for UnsupportedSolver {
    fn name(&self) -> &str {
        "none"
    }

    fn check(
        &self,
        _smtlib: &str,
        _variables: &[String],
        _timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        Err(SolverError::CapabilityMissing(
            "no SMT backend in this build (enable the `smt-z3` feature \
             with a system libz3 to get real verdicts)"
                .to_string(),
        ))
    }
}
