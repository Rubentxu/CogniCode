//! The application layer of the governed-improvement loop.
//!
//! The modules that have not moved yet are re-exported from
//! `cognicode-core`, so `crate::application::…` means the same thing
//! before and after the move. Each re-export is replaced by a local
//! module as its module moves.

pub use cognicode_core::application::change_tracking;

pub mod ai;
pub mod change_proposal;
pub mod dependency_inventory_native;
pub mod evidence_bundle;
pub mod governed_improvement;
pub mod historical_replay;
pub mod local_ci;
pub mod policy_gate;
pub mod portable_execution;
pub mod promotion_authority;
pub mod self_hosting;
pub mod shadow_evaluation;
pub mod software_world;
