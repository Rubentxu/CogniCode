//! Driven ports of the scalar verification slice (AFV-01).
//!
//! - [`TypedBodyProvider`] reads one unambiguous symbol from a Rust
//!   revision and returns its typed scalar body, or refuses loudly
//!   (not found / ambiguous / outside the profile). It never executes
//!   analyzed code.
//! - [`SmtSolver`] checks a normalized SMT-LIB2 query. Implementations
//!   live in infrastructure; the honest default (no SMT feature) is a
//!   capability-missing backend, never a simulated verdict.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::types::{SourceSpan, TypedBody};

/// One Rust source file of the revision under analysis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFile {
    /// Revision-relative path, published in spans.
    pub path: String,
    /// File text.
    pub text: String,
}

/// Why a revision/symbol could not be turned into a typed body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProviderError {
    /// No definition of the symbol exists in the revision.
    NotFound { symbol: String },
    /// More than one definition matches; refusing to guess.
    Ambiguous {
        symbol: String,
        candidates: Vec<String>,
    },
    /// The file does not parse.
    Parse { file: String, message: String },
    /// The body uses a construct outside the declared fragment.
    Unsupported {
        file: String,
        span: Option<SourceSpan>,
        construct: String,
    },
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { symbol } => write!(f, "symbol `{symbol}` not found in revision"),
            Self::Ambiguous { symbol, candidates } => write!(
                f,
                "symbol `{symbol}` is ambiguous: {} definitions ({})",
                candidates.len(),
                candidates.join(", ")
            ),
            Self::Parse { file, message } => write!(f, "parse error in {file}: {message}"),
            Self::Unsupported {
                file,
                span,
                construct,
            } => match span {
                Some(span) => write!(
                    f,
                    "unsupported construct in {file}:{}:{}: {construct}",
                    span.start_line, span.start_column
                ),
                None => write!(f, "unsupported construct in {file}: {construct}"),
            },
        }
    }
}

impl std::error::Error for ProviderError {}

/// Reads typed scalar bodies from a Rust revision.
pub trait TypedBodyProvider {
    /// Load the body of `symbol` (`name` or `Type::name`) from `sources`.
    ///
    /// # Errors
    /// [`ProviderError`] when the symbol is missing, ambiguous, the
    /// file does not parse, or the body is outside the scalar profile.
    fn load(&self, sources: &[SourceFile], symbol: &str) -> Result<TypedBody, ProviderError>;
}

/// Verdict of one solver query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolverOutcome {
    /// Satisfiable; the model maps variable names to decimal values.
    Sat(BTreeMap<String, String>),
    /// Unsatisfiable: no model exists.
    Unsat,
    /// The solver gave up (timeout, incomplete logic, interruption).
    /// A timeout is never a proof.
    Unknown(String),
}

/// Why a solver query could not be answered at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolverError {
    /// No real backend is available in this build (named capability).
    CapabilityMissing(String),
    /// The backend ran and failed.
    Backend(String),
}

impl fmt::Display for SolverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CapabilityMissing(msg) => write!(f, "solver capability missing: {msg}"),
            Self::Backend(msg) => write!(f, "solver backend failure: {msg}"),
        }
    }
}

impl std::error::Error for SolverError {}

/// An SMT backend behind a port: the pure core owns formulas and
/// verdict mapping, infrastructure owns the solver process/library.
pub trait SmtSolver {
    /// Stable backend name published in reports (e.g. `z3-in-process`).
    fn name(&self) -> &str;

    /// Check one normalized SMT-LIB2 query.
    ///
    /// `variables` names the declared constants whose model values are
    /// wanted on `Sat`. `timeout_ms` bounds the query; exceeding it
    /// yields [`SolverOutcome::Unknown`], never a verdict.
    ///
    /// # Errors
    /// [`SolverError::CapabilityMissing`] when no real backend backs
    /// this implementation in the current build, or
    /// [`SolverError::Backend`] when it ran and failed.
    fn check(
        &self,
        smtlib: &str,
        variables: &[String],
        timeout_ms: u64,
    ) -> Result<SolverOutcome, SolverError>;
}
