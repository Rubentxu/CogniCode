//! The application layer of the governed-improvement loop.
//!
//! The modules that have not moved yet are re-exported from
//! `cognicode-core`, so `crate::application::…` means the same thing
//! before and after the move. Each re-export is replaced by a local
//! module as its module moves.

pub use cognicode_core::application::{
    change_proposal, change_tracking, evidence_bundle, local_ci, policy_gate, portable_execution,
    promotion_authority, software_world,
};

pub mod ai;
pub mod governed_improvement;
pub mod historical_replay;
pub mod self_hosting;
pub mod shadow_evaluation;
