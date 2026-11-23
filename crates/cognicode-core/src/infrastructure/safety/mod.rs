//! The safety policy of a refactor.
//!
//! The safety of a refactor is a decision, and a decision belongs to the
//! domain: what counts as too many files, how much complexity a change
//! may add, and what a violation says. The module used to live under
//! `infrastructure`, which was a lie — nothing in it does I/O.
//!
//! It is re-exported under the old path so the consumers that already
//! spelled it keep compiling unchanged; the definition lives here, and
//! there is exactly one of it.

pub use crate::domain::safety::*;
