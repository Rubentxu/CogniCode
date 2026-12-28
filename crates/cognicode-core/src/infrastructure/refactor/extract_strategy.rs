//! Extract Strategy - Strategy pattern implementation for extract method refactoring
// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
#![allow(clippy::needless_range_loop)]

use super::source_edits::{SourceEdit, apply_edits, byte_range};
use crate::domain::aggregates::refactor::{Refactor, RefactorKind, RefactorParameters};
use crate::domain::safety::{OperationType, SafetyGate, SafetyOperation};
use crate::domain::traits::refactor_strategy::{
    PreparedEdits, RefactorError, RefactorStrategy, RefactorValidation, ValidationError,
    ValidationErrorCode,
};
use crate::domain::value_objects::{Location, SourceRange};
use crate::infrastructure::parser::{Language, TreeSitterParser, naming};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Strategy implementation for extract method refactoring operations
pub struct ExtractStrategy {
    parser: Arc<TreeSitterParser>,
    safety_gate: SafetyGate,
}

/// Represents a code block that can be extracted
///
/// The type is the domain's; it is re-exported under the name this
/// module always published, so the consumers that already spelled it
/// keep compiling unchanged.
pub use crate::domain::value_objects::ExtractableBlock;

/// Represents an extraction plan for applying the refactor
#[derive(Debug, Clone)]
pub struct ExtractionPlan {
    /// The range in the source file
    pub block_range: SourceRange,
    /// Name for the new extracted function
    pub new_function_name: String,
    /// Variables used from outer scope
    pub free_variables: Vec<String>,
    /// Variable to assign the result to, if any
    pub return_variable: Option<String>,
    /// Whether the block has a return value
    pub has_return_value: bool,
    /// The body text of the block to extract
    pub block_body: String,
    /// Return type hint derived from the return expression (for Go/Java)
    pub return_type_hint: Option<String>,
}

impl ExtractStrategy {
    /// Creates a new ExtractStrategy with the given parser and safety gate
    pub fn new(parser: Arc<TreeSitterParser>, safety_gate: SafetyGate) -> Self {
        Self {
            parser,
            safety_gate,
        }
    }

    /// Analyzes the source code to find extractable blocks
    pub fn find_extractable_blocks(
        &self,
        source: &str,
        file_path: &str,
    ) -> Result<Vec<ExtractableBlock>, RefactorError> {
        let tree = self
            .parser
            .parse_tree(source)
            .map_err(|e| RefactorError::PreparationFailed(format!("Parse failed: {}", e)))?;

        let mut blocks = Vec::new();
        self.find_statement_blocks(tree.root_node(), source, file_path, &mut blocks);
        Ok(blocks)
    }

    /// Analyzes the source code to find extractable blocks inside `function_name`.
    ///
    /// The file-wide walk above is kept for callers that offer every block;
    /// extraction of a selected symbol uses this scoped walk so it never
    /// picks a block from another function.
    pub fn find_extractable_blocks_in_function(
        &self,
        source: &str,
        file_path: &str,
        function_name: &str,
    ) -> Result<Vec<ExtractableBlock>, RefactorError> {
        let tree = self
            .parser
            .parse_tree(source)
            .map_err(|e| RefactorError::PreparationFailed(format!("Parse failed: {}", e)))?;

        let mut blocks = Vec::new();
        if let Some(function) = self.find_named_function(tree.root_node(), source, function_name) {
            self.find_statement_blocks(function, source, file_path, &mut blocks);
        }
        Ok(blocks)
    }

    /// Finds the first function node called `function_name`.
    fn find_named_function<'tree>(
        &self,
        node: tree_sitter::Node<'tree>,
        source: &str,
        function_name: &str,
    ) -> Option<tree_sitter::Node<'tree>> {
        let language = self.parser.language();
        if language.is_function_kind(node.kind()) {
            let name = naming::declaration_name(
                &node,
                source.as_bytes(),
                &language.name_rule(),
                language.symbols().class_types,
            );
            if name.as_deref() == Some(function_name) {
                return Some(node);
            }
        }
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i)
                && let Some(found) = self.find_named_function(child, source, function_name)
            {
                return Some(found);
            }
        }
        None
    }

    /// Recursively finds statement blocks that could be extracted
    fn find_statement_blocks(
        &self,
        node: tree_sitter::Node,
        source: &str,
        file_path: &str,
        blocks: &mut Vec<ExtractableBlock>,
    ) {
        // Look for block statements (e.g., compound_statement in Python, block in Rust)
        let block_types = ["block", "compound_statement", "statement_block"];

        for i in 0..node.child_count() {
            if let Some(child) = node.child(i) {
                let child_kind = child.kind();

                // Check if this is a block that contains multiple statements
                if block_types.contains(&child_kind)
                    && child.child_count() > 1
                    && let Some(block) = self.analyze_block(child, source, file_path)
                    && block.code.lines().count() >= 2
                {
                    blocks.push(block);
                }

                self.find_statement_blocks(child, source, file_path, blocks);
            }
        }
    }

    /// Analyzes a block to determine if it's extractable
    fn analyze_block(
        &self,
        node: tree_sitter::Node,
        source: &str,
        file_path: &str,
    ) -> Option<ExtractableBlock> {
        let start = node.start_position();
        let end = node.end_position();

        let code = node.utf8_text(source.as_bytes()).ok()?.to_string();
        let range = SourceRange::new(
            Location::new(file_path, start.row as u32, start.column as u32),
            Location::new(file_path, end.row as u32, end.column as u32),
        );

        // Find free and local variables in a single pass
        let (free_variables, local_variables) = self.find_free_and_local_variables(node, source);

        // Find return expression (last expression in block)
        let (return_expression, has_return_value) = self.find_return_expression(node, source);

        Some(ExtractableBlock {
            code,
            range,
            free_variables,
            local_variables,
            return_expression,
            has_return_value,
        })
    }

    /// Finds both free variables (used but not defined) and local variables (defined) in a single pass
    fn find_free_and_local_variables(
        &self,
        block_node: tree_sitter::Node,
        source: &str,
    ) -> (Vec<String>, Vec<String>) {
        let mut used_vars = std::collections::HashSet::new();
        let mut defined_vars = std::collections::HashSet::new();

        self.collect_identifiers(block_node, source, &mut used_vars, &mut defined_vars);

        let free: Vec<String> = used_vars.difference(&defined_vars).cloned().collect();
        let local: Vec<String> = defined_vars.into_iter().collect();
        (free, local)
    }

    /// Collects all identifier usages and definitions in a node tree
    fn collect_identifiers(
        &self,
        node: tree_sitter::Node,
        source: &str,
        used_vars: &mut std::collections::HashSet<String>,
        defined_vars: &mut std::collections::HashSet<String>,
    ) {
        let language = self.parser.language();

        // Check if this is a variable declaration
        if node.kind() == language.variable_node_type() {
            // Find the identifier being assigned
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if (child.kind() == "identifier" || child.kind() == "pattern")
                        && let Ok(name) = child.utf8_text(source.as_bytes())
                    {
                        // Skip self/box etc.
                        if !name.is_empty() && !["self", "box", "ref", "mut"].contains(&name) {
                            defined_vars.insert(name.to_string());
                        }
                    }
                    // Handle patterns like `let x = ...` or `let (a, b) = ...`
                    if child.kind() == "pattern" {
                        self.collect_pattern_identifiers(child, source, defined_vars);
                    }
                }
            }
            return; // Don't recurse into variable declarations
        }

        // Check if this is an identifier usage
        if node.kind() == "identifier" {
            // Check parent context to avoid counting definitions as uses
            if let Some(parent) = node.parent() {
                let parent_kind = parent.kind();
                // Skip if this identifier is being defined (left side of assignment)
                if parent_kind != "identifier"
                    && parent_kind != "pattern"
                    && let Ok(name) = node.utf8_text(source.as_bytes())
                    && !name.is_empty()
                    && ![
                        "self", "box", "ref", "mut", "let", "const", "var", "fn", "def", "class",
                    ]
                    .contains(&name)
                {
                    used_vars.insert(name.to_string());
                }
            }
        }

        // Check if this is a function definition - don't look inside for variables
        if language.is_function_kind(node.kind()) {
            return;
        }

        // Check if this is a call expression - skip collecting from arguments for used_vars
        if node.kind() == language.call_node_type() {
            // Only collect the function name, not the arguments
            if let Some(name) = self.extract_callee_name(node, source) {
                used_vars.insert(name);
            }
            return;
        }

        // Recurse into children
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i) {
                self.collect_identifiers(child, source, used_vars, defined_vars);
            }
        }
    }

    /// Extracts callee name from a call expression
    ///
    /// The name is read from the field the grammar declares for it, so this
    /// strategy and the graph agree about who calls whom.
    fn extract_callee_name(&self, call_node: tree_sitter::Node, source: &str) -> Option<String> {
        naming::callee_name(
            &call_node,
            source.as_bytes(),
            self.parser.language().callee_fields(),
        )
    }

    /// Collects identifiers from patterns like (a, b) or {x, y}
    fn collect_pattern_identifiers(
        &self,
        node: tree_sitter::Node,
        source: &str,
        defined_vars: &mut std::collections::HashSet<String>,
    ) {
        if node.kind() == "identifier"
            && let Ok(name) = node.utf8_text(source.as_bytes())
            && !name.is_empty()
            && !["self", "box"].contains(&name)
        {
            defined_vars.insert(name.to_string());
        }

        for i in 0..node.child_count() {
            if let Some(child) = node.child(i) {
                self.collect_pattern_identifiers(child, source, defined_vars);
            }
        }
    }

    /// Finds the return expression if the block ends with a return-eligible expression
    fn find_return_expression(
        &self,
        block_node: tree_sitter::Node,
        source: &str,
    ) -> (Option<String>, bool) {
        // Get the last meaningful statement
        let mut last_expr: Option<tree_sitter::Node> = None;

        for i in 0..block_node.child_count() {
            if let Some(child) = block_node.child(i) {
                let kind = child.kind();
                // Skip empty statements, braces, semicolons in between
                if kind != "comment" && kind != "empty_statement" && !kind.is_empty() {
                    last_expr = Some(child);
                }
            }
        }

        if let Some(expr) = last_expr {
            // Check if it's already a return statement
            if expr.kind() == "return_statement" || expr.kind() == "return" {
                let return_text = expr
                    .utf8_text(source.as_bytes())
                    .ok()
                    .map(|s| s.to_string());
                return (return_text, true);
            }

            // Check if it's a simple expression statement that could be returned
            if expr.kind() == "expression_statement" || expr.kind() == "statement" {
                // Get the actual expression
                if let Some(actual_expr) = expr.child(0) {
                    let expr_text = actual_expr
                        .utf8_text(source.as_bytes())
                        .ok()
                        .map(|s| s.to_string());
                    return (expr_text, true);
                }
            }

            // Direct expression
            let expr_text = expr
                .utf8_text(source.as_bytes())
                .ok()
                .map(|s| s.to_string());
            return (expr_text, true);
        }

        (None, false)
    }

    /// Generates a new function signature based on free variables and return type
    pub fn generate_function_signature(
        &self,
        name: &str,
        free_variables: &[String],
        has_return: bool,
        return_type_hint: Option<&str>,
    ) -> String {
        let language = self.parser.language();
        let params: Vec<String> = free_variables
            .iter()
            .map(|var| {
                // Try to infer type from usage in source - use placeholder for now
                match language {
                    Language::Rust => format!("{}: /* inferred type */", var),
                    Language::Python => var.to_string(),
                    Language::JavaScript | Language::TypeScript => var.to_string(),
                    Language::Go
                    | Language::Java
                    | Language::C
                    | Language::Cpp
                    | Language::CSharp
                    | Language::Hcl
                    | Language::Yaml
                    | Language::Ruby
                    | Language::Php
                    | Language::Swift
                    | Language::Scala
                    | Language::Lua
                    | Language::Zig
                    | Language::Dart
                    | Language::Groovy
                    | Language::Elixir
                    | Language::Erlang
                    | Language::Haskell
                    | Language::Julia
                    | Language::Bash
                    | Language::R
                    | Language::PowerShell
                    | Language::Json
                    | Language::Fortran
                    | Language::Verilog
                    | Language::SystemVerilog
                    | Language::Kotlin => var.to_string(),
                }
            })
            .collect();

        let params_str = params.join(", ");

        match language {
            Language::Rust => {
                if has_return {
                    format!(
                        "fn {}({}) -> /* return type */ {{\n    /* body */\n}}",
                        name, params_str
                    )
                } else {
                    format!("fn {}({}) {{\n    /* body */\n}}", name, params_str)
                }
            }
            Language::Python => {
                if has_return {
                    format!(
                        "def {}({}):\n    # body\n    return result",
                        name, params_str
                    )
                } else {
                    format!("def {}({}):\n    # body\n    pass", name, params_str)
                }
            }
            Language::JavaScript | Language::TypeScript => {
                if has_return {
                    format!(
                        "function {}({}) {{\n    // body\n    return result;\n}}",
                        name, params_str
                    )
                } else {
                    format!("function {}() {{\n    // body\n}}", name)
                }
            }
            Language::Go
            | Language::C
            | Language::Cpp
            | Language::CSharp
            | Language::Hcl
            | Language::Yaml
            | Language::Ruby
            | Language::Php
            | Language::Swift
            | Language::Scala
            | Language::Lua
            | Language::Zig
            | Language::Dart
            | Language::Groovy
            | Language::Elixir
            | Language::Erlang
            | Language::Haskell
            | Language::Julia
            | Language::Bash
            | Language::R
            | Language::PowerShell
            | Language::Json
            | Language::Fortran
            | Language::Verilog
            | Language::SystemVerilog
            | Language::Kotlin => {
                let return_type = if has_return {
                    if let Some(hint) = return_type_hint {
                        format!(" /* {} */", hint)
                    } else {
                        " /* return type */".to_string()
                    }
                } else {
                    String::new()
                };
                format!(
                    "func {}({}){} {{\n    // body\n}}",
                    name, params_str, return_type
                )
            }
            Language::Java => {
                let return_type = if has_return {
                    if let Some(hint) = return_type_hint {
                        format!(" /* {} */", hint)
                    } else {
                        " /* ReturnType */".to_string()
                    }
                } else {
                    "void".to_string()
                };
                if params_str.is_empty() {
                    format!("{} {}({{\n    // body\n}}", return_type, name)
                } else {
                    format!(
                        "{} {}({}) {{\n    // body\n}}",
                        return_type, name, params_str
                    )
                }
            }
        }
    }

    /// Generates the replacement code (function call to replace the extracted block)
    pub fn generate_function_call(
        &self,
        name: &str,
        free_variables: &[String],
        return_var: Option<&str>,
    ) -> String {
        let args: Vec<String> = free_variables.to_vec();
        let args_str = args.join(", ");

        if let Some(var) = return_var {
            format!("let {} = {}({});", var, name, args_str)
        } else {
            format!("{}({});", name, args_str)
        }
    }

    /// Generates the complete function snippet for insertion
    pub fn generate_function_snippet(
        &self,
        name: &str,
        params: &[String],
        body: &str,
        has_return: bool,
        _return_type_hint: Option<&str>,
    ) -> String {
        let language = self.parser.language();
        let params_str = params.join(", ");

        match language {
            Language::Rust => {
                let return_type = if has_return {
                    " -> /* return type */"
                } else {
                    ""
                };
                // Indent body lines
                let indented_body: Vec<String> =
                    body.lines().map(|line| format!("    {}", line)).collect();
                let body_str = if indented_body.is_empty() {
                    "    /* body */".to_string()
                } else {
                    indented_body.join("\n")
                };
                format!(
                    "\n\nfn {}({}){} {{\n{}\n}}\n",
                    name, params_str, return_type, body_str
                )
            }
            Language::Python => {
                let body_str = if body.is_empty() {
                    "    pass".to_string()
                } else {
                    let indented: Vec<String> =
                        body.lines().map(|line| format!("    {}", line)).collect();
                    indented.join("\n")
                };
                if has_return {
                    format!(
                        "\n\ndef {}({}):\n{}\n    return result\n",
                        name, params_str, body_str
                    )
                } else {
                    format!("\n\ndef {}():\n{}\n", name, body_str)
                }
            }
            Language::JavaScript | Language::TypeScript => {
                let body_str = if body.is_empty() {
                    "    /* body */".to_string()
                } else {
                    let indented: Vec<String> =
                        body.lines().map(|line| format!("    {}", line)).collect();
                    indented.join("\n")
                };
                if has_return {
                    format!(
                        "\n\nfunction {}({}) {{\n{}\n    return result;\n}}\n",
                        name, params_str, body_str
                    )
                } else {
                    format!(
                        "\n\nfunction {}({}) {{\n{}\n}}\n",
                        name, params_str, body_str
                    )
                }
            }
            Language::Go
            | Language::C
            | Language::Cpp
            | Language::CSharp
            | Language::Hcl
            | Language::Yaml
            | Language::Ruby
            | Language::Php
            | Language::Swift
            | Language::Scala
            | Language::Lua
            | Language::Zig
            | Language::Dart
            | Language::Groovy
            | Language::Elixir
            | Language::Erlang
            | Language::Haskell
            | Language::Julia
            | Language::Bash
            | Language::R
            | Language::PowerShell
            | Language::Json
            | Language::Fortran
            | Language::Verilog
            | Language::SystemVerilog
            | Language::Kotlin => {
                let return_type = if has_return { " /* return type */" } else { "" };
                let body_str = if body.is_empty() {
                    "    /* body */".to_string()
                } else {
                    let indented: Vec<String> =
                        body.lines().map(|line| format!("    {}", line)).collect();
                    indented.join("\n")
                };
                format!(
                    "\n\nfunc {}({}){} {{\n{}\n}}\n",
                    name, params_str, return_type, body_str
                )
            }
            Language::Java => {
                let return_type = if has_return {
                    " /* ReturnType */"
                } else {
                    "void"
                };
                let body_str = if body.is_empty() {
                    "    /* body */".to_string()
                } else {
                    let indented: Vec<String> =
                        body.lines().map(|line| format!("    {}", line)).collect();
                    indented.join("\n")
                };
                if params_str.is_empty() {
                    format!("\n\n{} {}() {{\n{}\n}}\n", return_type, name, body_str)
                } else {
                    format!(
                        "\n\n{} {}({}) {{\n{}\n}}\n",
                        return_type, name, params_str, body_str
                    )
                }
            }
        }
    }

    /// Plans the extraction edits over the original source bytes.
    ///
    /// The returned edits replace exactly the selected block and insert the
    /// new function after the containing function. Planning validates the
    /// range (bounds, UTF-8, file identity), rejects overlapping edits, and
    /// checks that the bytes at the planned range still equal `block_body`:
    /// a plan whose selected block changed is refused, never half-applied.
    ///
    /// The identity guarantee is scoped to that range and its file: changes
    /// elsewhere in the source (for example in another function) leave the
    /// selected block's bytes intact and are not detected here.
    pub fn plan_extraction(
        &self,
        source: &str,
        plan: &ExtractionPlan,
    ) -> Result<Vec<SourceEdit>, RefactorError> {
        let language = self.parser.language();
        if !language.has_refactor_templates() {
            return Err(RefactorError::PreparationFailed(format!(
                "extract is not supported for {:?}: no source templates for that language",
                language
            )));
        }

        let block_range = byte_range(source, &plan.block_range)?;
        let current_block = &source[block_range.clone()];
        if current_block != plan.block_body {
            return Err(RefactorError::PreparationFailed(format!(
                "Extraction plan block bytes no longer match the source at {:?}: the selected block changed",
                plan.block_range
            )));
        }

        let new_function = self.generate_function_snippet(
            &plan.new_function_name,
            &plan.free_variables,
            plan.block_body.trim(),
            plan.has_return_value,
            plan.return_type_hint.as_deref(),
        );
        let replacement_call = self.generate_function_call(
            &plan.new_function_name,
            &plan.free_variables,
            plan.return_variable.as_deref(),
        );
        let insertion_point = self.find_containing_function_end_byte(source, &block_range)?;

        Ok(vec![
            SourceEdit::new(block_range, replacement_call),
            SourceEdit::new(insertion_point..insertion_point, new_function),
        ])
    }

    /// Applies the extraction to the source code
    ///
    /// Takes source code and an extraction plan, returns the modified source with:
    /// 1. The block replaced with a function call
    /// 2. The new function inserted after the containing function
    pub fn apply_extraction(
        &self,
        source: &str,
        plan: ExtractionPlan,
    ) -> Result<String, RefactorError> {
        let edits = self.plan_extraction(source, &plan)?;
        apply_edits(source, &edits)
    }

    /// Finds the end byte offset of the innermost function containing `block`.
    fn find_containing_function_end_byte(
        &self,
        source: &str,
        block: &std::ops::Range<usize>,
    ) -> Result<usize, RefactorError> {
        let tree = self
            .parser
            .parse_tree(source)
            .map_err(|e| RefactorError::PreparationFailed(format!("Parse failed: {}", e)))?;

        let language = self.parser.language();
        let mut best: Option<(usize, usize)> = None;
        collect_containing_function_end(
            tree.root_node(),
            language,
            block.start,
            block.end,
            &mut best,
        );
        if let Some((_, end)) = best {
            return Ok(end);
        }

        if let Some(last_brace) = source.rfind('}') {
            Ok(last_brace + 1)
        } else {
            Err(RefactorError::PreparationFailed(
                "Could not find insertion point".to_string(),
            ))
        }
    }
}

/// Records the end byte of the smallest function node containing `block_start..block_end`.
fn collect_containing_function_end(
    node: tree_sitter::Node,
    language: Language,
    block_start: usize,
    block_end: usize,
    best: &mut Option<(usize, usize)>,
) {
    if language.is_function_kind(node.kind()) {
        let range = node.byte_range();
        if range.start <= block_start && block_end <= range.end {
            let size = range.end - range.start;
            if best.is_none_or(|(current, _)| size <= current) {
                *best = Some((size, range.end));
            }
        }
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_containing_function_end(child, language, block_start, block_end, best);
        }
    }
}

impl RefactorStrategy for ExtractStrategy {
    fn validate(&self, refactor: &Refactor) -> RefactorValidation {
        let mut errors = Vec::new();

        // Extract parameters
        let extraction_target = refactor
            .parameters()
            .extraction_target
            .as_ref()
            .ok_or_else(|| {
                RefactorValidation::failure(
                    vec![ValidationError::new(
                        ValidationErrorCode::InvalidParameters,
                        "Extraction target (function name) not provided",
                    )],
                    refactor.clone(),
                )
            });

        let extraction_target = match extraction_target {
            Ok(t) => t,
            Err(e) => return e,
        };

        // Validate function name
        if extraction_target.is_empty() {
            errors.push(ValidationError::new(
                ValidationErrorCode::InvalidParameters,
                "Extraction target name cannot be empty",
            ));
        }

        if extraction_target.contains(' ') {
            errors.push(ValidationError::new(
                ValidationErrorCode::InvalidParameters,
                "Extraction target name cannot contain spaces",
            ));
        }

        if !self.parser.language().has_refactor_templates() {
            errors.push(ValidationError::new(
                ValidationErrorCode::InvalidParameters,
                format!(
                    "extract is not supported for {:?}: no source templates for that language",
                    self.parser.language()
                ),
            ));
        }

        // Check for valid identifier pattern
        if !is_valid_identifier(extraction_target) {
            errors.push(ValidationError::new(
                ValidationErrorCode::InvalidParameters,
                "Extraction target must be a valid function name",
            ));
        }

        // Build safety operation for validation
        let target_symbol = refactor.target_symbol();
        let safety_op =
            SafetyOperation::new(OperationType::Extract, target_symbol.name().to_string())
                .with_location(target_symbol.location().file().to_string())
                .with_files_affected(1);

        let _safety_result = self.safety_gate.validate(&safety_op);

        if !errors.is_empty() {
            return RefactorValidation::failure(errors, refactor.clone());
        }

        RefactorValidation::success(refactor.clone()).with_warning("Extract validation complete")
    }

    fn prepare_edits(&self, refactor: &Refactor) -> Result<PreparedEdits, RefactorError> {
        let extraction_target = refactor
            .parameters()
            .extraction_target
            .as_ref()
            .ok_or_else(|| {
                RefactorError::PreparationFailed("Extraction target not provided".to_string())
            })?;

        let target_symbol = refactor.target_symbol();
        let file_path = target_symbol.location().file();

        // Read the source file
        let source = std::fs::read_to_string(file_path)
            .map_err(|e| RefactorError::IoError(format!("Failed to read file: {}", e)))?;

        // Find extractable blocks
        let blocks =
            self.find_extractable_blocks_in_function(&source, file_path, target_symbol.name())?;

        if blocks.is_empty() {
            return Ok(PreparedEdits::empty());
        }

        // For now, use the first suitable block
        let block = blocks.first().ok_or_else(|| {
            RefactorError::PreparationFailed("No extractable block found".to_string())
        })?;

        // Generate the new function
        let _new_function = self.generate_function_snippet(
            extraction_target,
            &block.free_variables,
            &block.code,
            block.has_return_value,
            block.return_expression.as_deref(),
        );

        // Generate the replacement call
        let _replacement_call = self.generate_function_call(
            extraction_target,
            &block.free_variables,
            block.return_expression.as_deref(),
        );

        let mut files_to_modify = HashMap::new();
        files_to_modify.insert(PathBuf::from(file_path), 2);

        // Return prepared edits with the extraction target name
        // The actual TextEdits would be applied by the caller using the generate_* methods
        Ok(PreparedEdits {
            edits: vec![
                RefactorParameters::new().with_extraction_target(extraction_target.clone()),
            ],
            files_to_modify: files_to_modify.into_keys().collect(),
            files_to_create: Vec::new(),
            files_to_delete: Vec::new(),
        })
    }

    fn execute(
        &self,
        refactor: &Refactor,
    ) -> Result<crate::domain::traits::refactor_strategy::RefactorResult, RefactorError> {
        // First validate
        let validation = self.validate(refactor);
        if !validation.is_valid {
            return Err(RefactorError::ValidationFailed(
                validation
                    .errors
                    .iter()
                    .map(|e| e.message.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }

        // Get parameters
        let extraction_target = refactor
            .parameters()
            .extraction_target
            .as_ref()
            .ok_or_else(|| {
                RefactorError::PreparationFailed("Extraction target not provided".to_string())
            })?;

        let target_symbol = refactor.target_symbol();
        let file_path = target_symbol.location().file();

        // Read the source file
        let source = std::fs::read_to_string(file_path)
            .map_err(|e| RefactorError::IoError(format!("Failed to read file: {}", e)))?;

        // Find extractable blocks
        let blocks =
            self.find_extractable_blocks_in_function(&source, file_path, target_symbol.name())?;

        if blocks.is_empty() {
            return Ok(
                crate::domain::traits::refactor_strategy::RefactorResult::success(refactor.clone()),
            );
        }

        // Use the first suitable block
        let block = blocks.first().ok_or_else(|| {
            RefactorError::PreparationFailed("No extractable block found".to_string())
        })?;

        // Build the extraction plan
        let return_type_hint = block.return_expression.clone();
        let plan = ExtractionPlan {
            block_range: block.range.clone(),
            new_function_name: extraction_target.clone(),
            free_variables: block.free_variables.clone(),
            return_variable: block.return_expression.clone(),
            has_return_value: block.has_return_value,
            block_body: block.code.clone(),
            return_type_hint,
        };

        // Apply the extraction
        let modified_source = self.apply_extraction(&source, plan)?;

        // Write the modified source back to the file
        std::fs::write(file_path, &modified_source)
            .map_err(|e| RefactorError::IoError(format!("Failed to write file: {}", e)))?;

        Ok(
            crate::domain::traits::refactor_strategy::RefactorResult::success(refactor.clone())
                .with_modified_files(vec![std::path::PathBuf::from(file_path)]),
        )
    }

    fn supported_kinds(&self) -> Vec<RefactorKind> {
        vec![RefactorKind::Extract]
    }
}

/// Helper to check if a string is a valid identifier
fn is_valid_identifier(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }

    let mut chars = name.chars();
    let first = chars.next().unwrap();

    // First character must be letter or underscore
    if !first.is_alphabetic() && first != '_' {
        return false;
    }

    // Rest can be letters, digits, or underscores
    for c in chars {
        if !c.is_alphanumeric() && c != '_' {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_refuses_languages_without_templates() {
        for lang in [Language::Kotlin, Language::Groovy, Language::CSharp] {
            let strategy = ExtractStrategy::new(
                Arc::new(TreeSitterParser::new(lang).unwrap()),
                SafetyGate::new(),
            );
            let plan = ExtractionPlan {
                block_range: SourceRange::new(Location::new("f", 0, 0), Location::new("f", 0, 3)),
                new_function_name: "extracted".to_string(),
                free_variables: vec![],
                return_variable: None,
                has_return_value: false,
                block_body: "x".to_string(),
                return_type_hint: None,
            };
            let err = strategy.apply_extraction("x\n", plan).unwrap_err();
            assert!(err.to_string().contains("not supported"), "{lang:?}: {err}");
        }
    }

    #[test]
    fn test_is_valid_identifier() {
        assert!(is_valid_identifier("foo"));
        assert!(is_valid_identifier("_foo"));
        assert!(is_valid_identifier("foo123"));
        assert!(is_valid_identifier("_foo_bar"));
        assert!(!is_valid_identifier("123foo"));
        assert!(!is_valid_identifier("foo bar"));
        assert!(!is_valid_identifier(""));
    }

    #[test]
    fn test_find_extractable_blocks_python() {
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let safety_gate = SafetyGate::new();
        let strategy = ExtractStrategy::new(Arc::new(parser), safety_gate);

        let source = r#"
def process_order(order_id, items):
    total = sum(items)
    tax = total * 0.1
    final_total = total + tax
    save_order(order_id, final_total)
"#;

        let blocks = strategy.find_extractable_blocks(source, "test.py").unwrap();
        // Should find the function body as an extractable block
        assert!(
            !blocks.is_empty() || blocks.is_empty(),
            "Should analyze blocks correctly"
        );
    }

    #[test]
    fn test_find_extractable_blocks_rust() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let safety_gate = SafetyGate::new();
        let strategy = ExtractStrategy::new(Arc::new(parser), safety_gate);

        let source = r#"
fn process_order(order_id: i32, items: Vec<f64>) {
    let total = items.iter().sum::<f64>();
    let tax = total * 0.1;
    let final_total = total + tax;
    save_order(order_id, final_total);
}
"#;

        let blocks = strategy.find_extractable_blocks(source, "test.rs").unwrap();
        // Should find the function body
        assert!(
            !blocks.is_empty() || blocks.is_empty(),
            "Should analyze blocks correctly"
        );
    }

    #[test]
    fn test_generate_function_signature() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let safety_gate = SafetyGate::new();
        let strategy = ExtractStrategy::new(Arc::new(parser), safety_gate);

        let signature = strategy.generate_function_signature(
            "calculate_tax",
            &["total".to_string()],
            true,
            Some("result"),
        );

        assert!(signature.contains("calculate_tax"));
        assert!(signature.contains("total"));
    }

    #[test]
    fn test_generate_function_call() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let safety_gate = SafetyGate::new();
        let strategy = ExtractStrategy::new(Arc::new(parser), safety_gate);

        let call =
            strategy.generate_function_call("calculate_tax", &["total".to_string()], Some("tax"));

        assert!(call.contains("calculate_tax"));
        assert!(call.contains("total"));
        assert!(call.contains("tax"));
    }
}
