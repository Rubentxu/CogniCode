//! What a refactor finds in a file.
//!
//! The findings are the domain's: a block that could be extracted, a
//! function that is declared, a place where it is called. Which nodes of
//! which grammar count as those is the adapter's question; what they
//! are called once they have been found is this file's.

use crate::domain::value_objects::{Location, SourceRange};

/// A code block that could be extracted into a function of its own.
#[derive(Debug, Clone)]
pub struct ExtractableBlock {
    /// The source code of the block.
    pub code: String,
    /// The range in the source file.
    pub range: SourceRange,
    /// Variables used from outer scope (free variables).
    pub free_variables: Vec<String>,
    /// Variables defined within the block (local variables).
    pub local_variables: Vec<String>,
    /// The return expression if any.
    pub return_expression: Option<String>,
    /// Whether the block has a trailing expression suitable for return.
    pub has_return_value: bool,
}

/// A place where a function is called.
#[derive(Debug, Clone)]
pub struct RefactorCallSite {
    /// The location of the call.
    pub location: Location,
    /// The source range of the call.
    pub range: SourceRange,
    /// The arguments passed at this call site.
    pub arguments: Vec<String>,
    /// Context (the line of code).
    pub context: String,
}

/// A function declared in a file.
#[derive(Debug, Clone)]
pub struct FunctionDefinition {
    /// The function name.
    pub name: String,
    /// The location of the function.
    pub location: Location,
    /// The source range.
    pub range: SourceRange,
    /// The parameter names.
    pub parameters: Vec<String>,
    /// The function body.
    pub body: Option<String>,
    /// The return type (if specified).
    pub return_type: Option<String>,
    /// The source code.
    pub source: std::sync::Arc<str>,
}
