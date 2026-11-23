//! The domain vocabulary of the governed-improvement loop.
//!
//! `ai` is the loop's own domain; it moved with the loop. The rest
//! is the canonical vocabulary the loop composes, re-exported from
//! `cognicode-core` so the intra-loop paths stay stable.

pub use cognicode_core::domain::{
    architecture,
    evidence_kernel,
    execution,
    findings,
    kernel_ids,
    naming,
    readset,
    value_objects,
};

pub mod ai;
