//! In-process Z3 backend (feature `smt-z3`).
//!
//! Feeds the normalized SMT-LIB2 query produced by the pure core to
//! an in-process Z3 solver (`z3` crate) and maps the verdict back:
//! `Sat` (with a model over the requested variables), `Unsat`, or
//! `Unknown` (timeout / incomplete). A query timeout is `Unknown`,
//! never a proof.
//!
//! Build prerequisite (this workspace's machines): a system `libz3`
//! with headers discoverable by bindgen, e.g.
//! `BINDGEN_EXTRA_CLANG_ARGS="-I<brew>/include"` plus the library on
//! the linker/runtime paths. Without the feature this module does
//! not exist and the default backend refuses honestly.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::domain::verification::port::{SmtSolver, SolverError, SolverOutcome};

/// Z3 in-process solver with a per-query timeout.
#[derive(Debug, Clone)]
pub struct Z3InProcessSolver {
    pub timeout_ms: u64,
}

impl Z3InProcessSolver {
    #[must_use]
    pub fn new(timeout_ms: u64) -> Self {
        Self { timeout_ms }
    }

    /// Version/capability descriptor for fingerprints (AFV-06):
    /// a proof is a statement about the solver that produced it.
    #[must_use]
    pub fn version_descriptor(&self) -> String {
        format!("z3/{}", z3::full_version())
    }
}

impl SmtSolver for Z3InProcessSolver {
    fn name(&self) -> &str {
        "z3-in-process"
    }

    fn check(
        &self,
        smtlib: &str,
        variables: &[String],
        timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError> {
        let timeout = if timeout_ms == 0 {
            self.timeout_ms
        } else {
            timeout_ms
        };
        let smtlib = smtlib.to_string();
        let variables = variables.to_vec();
        let result = catch_unwind(AssertUnwindSafe(move || {
            let solver = z3::Solver::new();
            let mut params = z3::Params::new();
            params.set_u32("timeout", timeout.min(u32::MAX as u64) as u32);
            solver.set_params(&params);
            solver.from_string(smtlib);
            match solver.check() {
                z3::SatResult::Unsat => SolverOutcome::Unsat,
                z3::SatResult::Unknown => SolverOutcome::Unknown(
                    solver
                        .get_reason_unknown()
                        .unwrap_or_else(|| "solver returned unknown".to_string()),
                ),
                z3::SatResult::Sat => {
                    let mut model = BTreeMap::new();
                    if let Some(m) = solver.get_model() {
                        for var in &variables {
                            let constant = z3::ast::Int::new_const(var.as_str());
                            if let Some(value) = m.eval(&constant, true) {
                                let text = value
                                    .as_i64()
                                    .map(|v| v.to_string())
                                    .or_else(|| value.as_u64().map(|v| v.to_string()))
                                    .unwrap_or_else(|| value.to_string());
                                model.insert(var.clone(), text);
                            }
                        }
                    }
                    SolverOutcome::Sat(model)
                }
            }
        }));
        match result {
            Ok(outcome) => Ok(outcome),
            Err(payload) => {
                let detail = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic".to_string());
                Err(SolverError::Backend(format!(
                    "z3 query failed to run: {detail}"
                )))
            }
        }
    }
}
