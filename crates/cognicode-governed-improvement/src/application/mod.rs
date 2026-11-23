//! The application layer of the governed-improvement loop.
//!
//! The modules that have not moved yet are re-exported from
//! `cognicode-core`, so `crate::application::…` means the same thing
//! before and after the move. Each re-export is replaced by a local
//! module as its module moves.

pub use cognicode_core::application::{
    change_tracking,
    historical_replay,
    self_hosting,
    shadow_evaluation,
    evidence_bundle,
    policy_gate,
    local_ci,
    software_world,
    portable_execution,
    change_proposal,
    promotion_authority,
};

pub mod ai;
pub mod governed_improvement;
