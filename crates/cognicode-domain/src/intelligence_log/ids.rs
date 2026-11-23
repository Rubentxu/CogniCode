//! Re-export shim (cycle e64).
//!
//! [`CorrelationId`] identifies one logical operation across actors, which makes
//! it execution vocabulary rather than event-log vocabulary. The canonical
//! definition lives in [`crate::execution::correlation`].

pub use crate::execution::correlation::{CorrelationError, CorrelationId};
