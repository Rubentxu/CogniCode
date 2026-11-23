//! The published name of the extraction facts adapter.
//!
//! The adapter was renamed to [`extraction_facts`](crate::application::fact_bridge::extraction_facts)
//! in CGH-204, when the extractor it read from became a port and the
//! name that said "tree-sitter" stopped describing it. The published
//! name is kept here so the consumers that still spell it keep
//! compiling: it is the same adapter, with the same three items
//! ([`collect`](crate::application::fact_bridge::extraction_facts::collect),
//! [`Widget`](crate::application::fact_bridge::extraction_facts::Widget) and
//! [`build`](crate::application::fact_bridge::extraction_facts::build)).
//!
//! The alias points inside the application layer, so it opens no edge
//! at all.

pub use crate::application::fact_bridge::extraction_facts::*;
