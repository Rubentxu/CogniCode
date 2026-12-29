//! Verification infrastructure — concrete implementations of verification traits
//!
//! This module provides the concrete implementation for code verification,
//! including the RustVerifier which uses rustc for compilation checks.
//!
//! AFV-01 additions: the `syn`-based Rust scalar frontend, the
//! in-process Z3 solver behind the `smt-z3` feature (absent by
//! default; the honest [`UnsupportedSolver`] stands in), a factory
//! selecting between them, and the detector backend that advertises
//! `SymbolicFeasibility` only over a real solver.

pub mod c_frontend;
pub mod go_frontend;
pub mod kotlin_artifact;
pub mod kotlin_frontend;
pub mod python_frontend;
pub mod rust_verifier;
pub mod scalar_backend;
pub mod scalar_frontend;
pub mod typescript_frontend;
pub mod unsupported_solver;
#[cfg(feature = "smt-z3")]
pub mod z3_solver;

pub use c_frontend::{C_FRONTEND_ENV, CScalarBodyProvider, CTranslationMeta, discover_clang_bin};
pub use go_frontend::{GO_FRONTEND_ENV, GoScalarBodyProvider, GoTranslationMeta};
pub use kotlin_artifact::{ArtifactError, KotlinArtifact, KotlinArtifactExpectation};
pub use kotlin_frontend::{
    KotlinModuleConfig, KotlinScalarBodyProvider, KotlinTranslationMeta, kotlin_snapshot_digests,
};
pub use python_frontend::{PythonScalarBodyProvider, PythonTranslationMeta};
pub use rust_verifier::RustVerifier;
pub use scalar_backend::ScalarSymbolicBackend;
pub use scalar_frontend::{RustLoopBodyProvider, RustScalarBodyProvider};
pub use typescript_frontend::{
    CompilerApiSidecar, TypeScriptScalarBodyProvider, TypeScriptTranslationMeta,
};
pub use unsupported_solver::UnsupportedSolver;
#[cfg(feature = "smt-z3")]
pub use z3_solver::Z3InProcessSolver;

use crate::domain::verification::port::SmtSolver;

/// Build the SMT solver for this build: real Z3 in-process under the
/// `smt-z3` feature, honest capability-missing backend otherwise.
#[must_use]
pub fn default_solver() -> Box<dyn SmtSolver> {
    #[cfg(feature = "smt-z3")]
    {
        Box::new(Z3InProcessSolver::new(5_000))
    }
    #[cfg(not(feature = "smt-z3"))]
    {
        Box::new(UnsupportedSolver)
    }
}

/// Whether this build carries a real SMT backend.
#[must_use]
pub fn has_real_solver() -> bool {
    cfg!(feature = "smt-z3")
}
