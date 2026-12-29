//! Use case: verify one scalar contract from a Rust revision (AFV-01).
//!
//! Orchestrates the ports: the typed-body provider lowers one
//! unambiguous symbol, the contract parser reads `Pre`/`Post`, and
//! the pure checker decides `Pre ∧ body ⇒ Post` behind the SMT port.
//! Provider and contract failures are errors; every decided or
//! undecided verification is a [`VerificationReport`] whose logical
//! state says exactly how far the evidence goes.

use std::fmt;

use crate::domain::verification::port::{ProviderError, SmtSolver, SourceFile, TypedBodyProvider};
use crate::domain::verification::{Contract, ContractError, VerificationReport, check_contract};
use crate::infrastructure::verification::RustScalarBodyProvider;

/// Why the use case could not produce a report at all.
#[derive(Debug)]
pub enum VerifyError {
    /// The symbol is missing, ambiguous, unparseable, or outside the
    /// scalar profile.
    Provider(ProviderError),
    /// The contract text does not parse.
    Contract(ContractError),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider(e) => write!(f, "{e}"),
            Self::Contract(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for VerifyError {}

impl From<ProviderError> for VerifyError {
    fn from(error: ProviderError) -> Self {
        Self::Provider(error)
    }
}

impl From<ContractError> for VerifyError {
    fn from(error: ContractError) -> Self {
        Self::Contract(error)
    }
}

/// Verify `symbol` in `sources` against the contract `pre`/`post`.
///
/// `target` is the machine triple the scalar types are modelled for
/// (recorded in the report). `timeout_ms` bounds each solver query.
///
/// # Errors
/// [`VerifyError`] if the symbol cannot be loaded unambiguously
/// within the profile, or the contract does not parse. Solver
/// incapacity/timeout/failure are *states in the report*, not errors.
pub fn verify_symbol(
    sources: &[SourceFile],
    symbol: &str,
    pre: &str,
    post: &str,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<VerificationReport, VerifyError> {
    let contract = Contract::parse(pre, post)?;
    let provider = RustScalarBodyProvider;
    let body = provider.load(sources, symbol)?;
    Ok(check_contract(&body, &contract, solver, target, timeout_ms))
}
