//! The governed-improvement loop, outside `cognicode-core`.
//!
//! Decision-004 (*El bucle de mejora gobernada no vive en cognicode-core:
//! CogniCode aporta hechos y Guard decide*) moved the governed-improvement
//! modules out of the core. They live here instead: this crate is a
//! workspace member but not a default member, so the default build of the
//! product does not compile it and `cognicode-core` does not publish it.
//!
//! The crate depends on `cognicode-core` for the canonical vocabulary it
//! composes — the evidence kernel, the kernel identifiers, the domain value
//! objects — and for nothing else. The loop reads facts and derives
//! proposals; the authority to decide and to apply lives elsewhere.

pub mod application;
pub mod domain;
