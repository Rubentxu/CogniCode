//! Dataflow view for detector backends (M6, cycle e60).
//!
//! A **pure M6 DTO**: it knows nothing about `TaintPath`, `Statement`,
//! `RunOutput`, `AlgorithmId` or any M5 JSON. The translation from this view
//! into the M5 engine request lives in the application adapter
//! (`application::findings`), which keeps the domain free of analysis-engine
//! types.
//!
//! Pure domain: no I/O.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::SubjectPattern;
use super::grounding::GroundingRef;

/// Where a statement sits in the source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataflowLocation {
    /// File path.
    pub path: String,
    /// 1-based line.
    pub line: u32,
}

/// One statement in the dataflow view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataflowStatement {
    /// Stable statement id within the function.
    pub id: u64,
    /// Variables this statement defines.
    pub defs: Vec<String>,
    /// Variables this statement uses.
    pub uses: Vec<String>,
    /// Namespaced classifications observed at this statement
    /// (`security.user_input`, `security.sql_execution`, `security.sanitizer`, …).
    pub subjects: BTreeSet<SubjectPattern>,
    /// Source location (for messages and the causal chain).
    pub location: DataflowLocation,
    /// The canonical fact this statement was projected from, if the pipeline
    /// recorded one.
    ///
    /// Dataflow statements are synthesised from many observations, so this is
    /// frequently `None`. That is deliberate: a statement that cannot be
    /// grounded may still explain a path, but it cannot open the gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grounding: Option<GroundingRef>,
}

impl DataflowStatement {
    /// Whether this statement carries any of `subjects`.
    pub fn has_any_subject(&self, subjects: &[&SubjectPattern]) -> bool {
        subjects.iter().any(|s| self.subjects.contains(*s))
    }
}

/// One resolved call inside a function (CGH-259).
///
/// `callee_id` is the **contextual** identity of the callee (for Go:
/// `<pkgpath>[.<Receiver>].<Name>`, as resolved by `go/types`), never a bare
/// name: two homonyms in different contexts must not join.
///
/// Model limit (CGH-259 r2): `callee_id` carries no parameter signature.
/// That is sufficient for Go, which has no overloading; producers for
/// languages with overloaded callees must extend the identity before
/// joining by it, or those callees will fuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataflowCall {
    /// Statement that performs the call.
    pub statement_id: u64,
    /// Contextual identity of the resolved callee.
    pub callee_id: String,
    /// Variables used by each argument, in order (empty for a literal).
    /// Binding is positional: `args[i]` binds only to the callee's
    /// `params[i]`; a count mismatch binds only the zipped positions and
    /// is declared in backend diagnostics, never silently widened.
    pub args: Vec<Vec<String>>,
}

/// One function and its statements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataflowFunction {
    /// Function identity (used as the M5 `function_id`). For interprocedural
    /// joins this must be contextual, not a bare name.
    pub id: String,
    /// Parameter variables, in order; empty when not declared by the producer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
    /// Result variables the producer declares for this function, in order.
    /// Binding is positional: `returns[i]` binds to the i-th def of the
    /// call statement. Model limit (CGH-259 r2): the names are a producer
    /// convention — the Go fixture declares a single unnamed result as
    /// `ret` — and only their position, not their name, carries meaning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returns: Vec<String>,
    /// Resolved calls made by this function.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<DataflowCall>,
    /// Statements, in program order.
    pub statements: Vec<DataflowStatement>,
}

/// The dataflow view handed to a dataflow backend.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataflowInput {
    /// Functions to analyse.
    pub functions: Vec<DataflowFunction>,
}
