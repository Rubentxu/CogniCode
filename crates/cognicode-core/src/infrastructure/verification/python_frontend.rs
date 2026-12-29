//! Python scalar frontend (AFV-14, CGH-372): tree-sitter AST →
//! typed body over the exact mathematical integer.
//!
//! This provider is *purely syntactic*: it parses revision sources
//! with the `tree-sitter-python` grammar and lowers one unambiguous
//! top-level function into the shared scalar IR. Nothing from the
//! analyzed revision is executed, imported or evaluated — no
//! interpreter, no `eval`, no decorator or default-value evaluation.
//! Native execution exists only in the test harness oracle, over
//! fixtures the tests themselves authored.
//!
//! Closed profile (`python-scalar-v1`):
//!
//! - one top-level `def` (no decorators, no `async`, no nesting)
//!   with plain parameters annotated `int` or `bool` and an optional
//!   `int`/`bool` return annotation. Annotations are published as
//!   *assumptions* about inputs (see `formula::bound_assumption`),
//!   never as runtime proofs: Python annotations do not constrain
//!   runtime types, so a verdict is conditional on exact-int /
//!   exact-bool inputs as declared. A parameter without an `int`/
//!   `bool` annotation has an undemonstrated runtime type and is
//!   refused;
//! - `int` is the exact mathematical integer
//!   ([`ScalarType::PyInt`]): `+`, `-`, `*` and unary `-` are exact
//!   operations with no wrap and no machine bounds. It is never
//!   modelled as a Rust `u32`/`i32` or any fixed width. Concrete
//!   evaluation shares the host `i128` envelope and reports beyond
//!   it as unsupported; the solver model itself is unbounded;
//! - `bool` is modelled as 0/1 distinct from `int`: Python's
//!   bool-is-int aliasing (`True + 1`, `True == 1`) is outside the
//!   profile and refused, never silently coerced;
//! - statements: assignment / augmented `+= -= *=`, `if`/`elif`/
//!   `else`, `return`, `pass`, and explicit `raise` of a plainly
//!   named exception (modelled as an exceptional path, never a
//!   return). Expressions: integer/bool literals, variables,
//!   `+ - *`, comparisons, `and`/`or`/`not`, unary `+`/`-`,
//!   parenthesized expressions and the conditional expression;
//! - everything else is `Unsupported` with its span: dynamic
//!   dispatch (attribute/subscript access), calls without a
//!   contract (including methods and builtins), undemonstrated
//!   types (unannotated parameters, `str`/`float`/`None`/collection
//!   values, unknown names, type-changing rebinding), loops,
//!   `try`, `with`, classes, division/modulo/power/bitwise/shift
//!   operators, chained comparisons, implicit `None` returns and
//!   multiple returns. A refused function produces no body and no
//!   report, so it cannot raise coverage.
//!
//! Identity: a symbol is `name` or `module.name`, where `module`
//! is the source path without `.py` (`pkg/mod.py` → `pkg.mod`,
//! `pkg/__init__.py` → `pkg`). A bare name must resolve to exactly
//! one top-level function across the revision.

use std::collections::{BTreeMap, BTreeSet};

use crate::domain::verification::outcome::sha256_hex;
use crate::domain::verification::port::{ProviderError, SourceFile, TypedBodyProvider};
use crate::domain::verification::profile::{
    PYTHON_GRAMMAR_PIN, PYTHON_PROFILE_ID, PYTHON_VERSION_PIN,
};
use crate::domain::verification::types::{
    BinOpKind, Expr as IrExpr, ScalarParam, ScalarType, SourceSpan, Stmt as IrStmt, TypedBody,
};

/// Provenance of one Python lowering, beyond what the typed body
/// carries. The version pins describe the conformance oracle and
/// the analysis grammar; the analyzer itself runs no Python.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonTranslationMeta {
    /// Qualified symbol (`module.name`).
    pub symbol: String,
    /// Module path derived from the source file (`corpus`, `pkg.mod`).
    pub module: String,
    /// Function name within the module.
    pub function: String,
    /// CPython pin of the native-execution oracle corpus.
    pub python_version: String,
    /// Tree-sitter grammar pin of this frontend.
    pub grammar: String,
    /// Snapshot files (snapshot-relative) with SHA-256 digests.
    pub files: Vec<(String, String)>,
    /// Modelled exception names raised by the function, in source order.
    pub exceptions: Vec<String>,
}

/// [`TypedBodyProvider`] for Python sources, backed by a pure
/// tree-sitter parse. Carries no configuration: there is no helper
/// binary and no interpreter to locate.
#[derive(Debug, Default)]
pub struct PythonScalarBodyProvider;

struct Candidate {
    /// Index into the `sources` slice.
    source_index: usize,
    /// Qualified `module.name` identity.
    qualified: String,
    /// Bare function name.
    name: String,
    /// Byte range of the `function_definition` node in its source.
    start_byte: usize,
    end_byte: usize,
    start_line: u32,
    start_column: u32,
    end_line: u32,
    end_column: u32,
    /// True when wrapped in a `decorated_definition`.
    decorated: bool,
}

fn unsupported(
    file: &str,
    span: Option<SourceSpan>,
    construct: impl Into<String>,
) -> ProviderError {
    ProviderError::Unsupported {
        file: file.to_string(),
        span,
        construct: construct.into(),
    }
}

/// Module path of a snapshot-relative `.py` path:
/// `corpus.py` → `corpus`, `pkg/mod.py` → `pkg.mod`,
/// `pkg/__init__.py` → `pkg`.
fn module_of(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let stem = normalized.strip_suffix(".py").unwrap_or(&normalized);
    let mut parts: Vec<&str> = stem
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.last() == Some(&"__init__") {
        parts.pop();
    }
    if parts.is_empty() {
        "module".to_string()
    } else {
        parts.join(".")
    }
}

fn parse_tree(text: &str) -> Result<tree_sitter::Tree, String> {
    let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&language)
        .map_err(|e| format!("tree-sitter-python grammar unavailable: {e}"))?;
    parser
        .parse(text, None)
        .ok_or_else(|| "tree-sitter returned no tree".to_string())
}

fn span_of(file: &str, node: tree_sitter::Node<'_>) -> SourceSpan {
    let start = node.start_position();
    let end = node.end_position();
    SourceSpan {
        file: file.to_string(),
        start_line: start.row as u32 + 1,
        start_column: start.column as u32 + 1,
        end_line: end.row as u32 + 1,
        end_column: end.column as u32 + 1,
    }
}

/// First ERROR node in the tree, for a parse diagnostic with a span.
fn first_error<'tree>(node: tree_sitter::Node<'tree>) -> Option<tree_sitter::Node<'tree>> {
    if node.is_error() {
        return Some(node);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(found) = first_error(child) {
            return Some(found);
        }
    }
    None
}

/// Collect top-level function candidates of one source. Only direct
/// module children count; nested definitions appear nowhere here.
fn collect_candidates(
    source_index: usize,
    source: &SourceFile,
    root: tree_sitter::Node<'_>,
) -> Vec<Candidate> {
    let module = module_of(&source.path);
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        let (func, decorated) = match child.kind() {
            "function_definition" => (child, false),
            "decorated_definition" => {
                let mut inner = None;
                let mut c2 = child.walk();
                for grandchild in child.children(&mut c2) {
                    if grandchild.kind() == "function_definition" {
                        inner = Some(grandchild);
                    }
                }
                match inner {
                    Some(f) => (f, true),
                    None => continue,
                }
            }
            _ => continue,
        };
        let Some(name_node) = func.child_by_field_name("name") else {
            continue;
        };
        let Ok(name) = name_node.utf8_text(source.text.as_bytes()) else {
            continue;
        };
        out.push(Candidate {
            source_index,
            qualified: format!("{module}.{name}"),
            name: name.to_string(),
            start_byte: func.start_byte(),
            end_byte: func.end_byte(),
            start_line: func.start_position().row as u32 + 1,
            start_column: func.start_position().column as u32 + 1,
            end_line: func.end_position().row as u32 + 1,
            end_column: func.end_position().column as u32 + 1,
            decorated,
        });
    }
    out
}

impl PythonScalarBodyProvider {
    /// Load `symbol` (`name` or `module.name`) and also return the
    /// translation provenance (pins, snapshot digests, exceptions).
    ///
    /// # Errors
    /// [`ProviderError`] when the symbol is missing/ambiguous, a
    /// file does not parse, or the function is outside the profile.
    pub fn load_with_meta(
        &self,
        sources: &[SourceFile],
        symbol: &str,
    ) -> Result<(TypedBody, PythonTranslationMeta), ProviderError> {
        let mut trees: Vec<tree_sitter::Tree> = Vec::with_capacity(sources.len());
        let mut candidates: Vec<Candidate> = Vec::new();
        for (index, source) in sources.iter().enumerate() {
            let tree = parse_tree(&source.text).map_err(|message| ProviderError::Parse {
                file: source.path.clone(),
                message,
            })?;
            if tree.root_node().has_error() {
                let message = match first_error(tree.root_node()) {
                    Some(node) => format!(
                        "parse error at line {}, column {}",
                        node.start_position().row + 1,
                        node.start_position().column + 1
                    ),
                    None => "parse error (no ERROR node located)".to_string(),
                };
                return Err(ProviderError::Parse {
                    file: source.path.clone(),
                    message,
                });
            }
            candidates.extend(collect_candidates(index, source, tree.root_node()));
            trees.push(tree);
        }

        let picked: &Candidate = if symbol.contains('.') {
            match candidates.iter().find(|c| c.qualified == symbol) {
                Some(c) => c,
                None => {
                    return Err(ProviderError::NotFound {
                        symbol: symbol.to_string(),
                    });
                }
            }
        } else {
            let matches: Vec<&Candidate> = candidates.iter().filter(|c| c.name == symbol).collect();
            match matches.len() {
                0 => {
                    return Err(ProviderError::NotFound {
                        symbol: symbol.to_string(),
                    });
                }
                1 => matches[0],
                _ => {
                    return Err(ProviderError::Ambiguous {
                        symbol: symbol.to_string(),
                        candidates: matches.iter().map(|c| c.qualified.clone()).collect(),
                    });
                }
            }
        };

        let source = &sources[picked.source_index];
        let file_span = SourceSpan {
            file: source.path.clone(),
            start_line: picked.start_line,
            start_column: picked.start_column,
            end_line: picked.end_line,
            end_column: picked.end_column,
        };
        if picked.decorated {
            return Err(unsupported(
                &source.path,
                Some(file_span),
                format!(
                    "decorated function `{}`: decorators are not evaluated or modelled \
                     in the python profile (analysis executes no user code)",
                    picked.name
                ),
            ));
        }

        let root = trees[picked.source_index].root_node();
        let Some(func) = find_top_level_function(root, picked) else {
            return Err(ProviderError::NotFound {
                symbol: symbol.to_string(),
            });
        };
        let mut lowerer = Lowerer {
            file: source.path.clone(),
            source_bytes: source.text.as_bytes(),
            types: BTreeMap::new(),
            returns: Vec::new(),
            exceptions: Vec::new(),
        };
        let body = lowerer.lower_function(func, &picked.qualified)?;
        let meta = PythonTranslationMeta {
            symbol: picked.qualified.clone(),
            module: module_of(&source.path),
            function: picked.name.clone(),
            python_version: PYTHON_VERSION_PIN.to_string(),
            grammar: PYTHON_GRAMMAR_PIN.to_string(),
            files: sources
                .iter()
                .map(|s| (s.path.clone(), sha256_hex(&s.text)))
                .collect(),
            exceptions: lowerer.exceptions.clone(),
        };
        Ok((body, meta))
    }
}

/// Re-locate the exact top-level `function_definition` node for a
/// candidate (byte range match), descending one decorated level.
fn find_top_level_function<'tree>(
    root: tree_sitter::Node<'tree>,
    picked: &Candidate,
) -> Option<tree_sitter::Node<'tree>> {
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        let func = match child.kind() {
            "function_definition" => Some(child),
            "decorated_definition" => {
                let mut found = None;
                let mut c2 = child.walk();
                for grandchild in child.children(&mut c2) {
                    if grandchild.kind() == "function_definition" {
                        found = Some(grandchild);
                    }
                }
                found
            }
            _ => None,
        };
        if let Some(f) = func
            && f.start_byte() == picked.start_byte
            && f.end_byte() == picked.end_byte
        {
            return Some(f);
        }
    }
    None
}

impl TypedBodyProvider for PythonScalarBodyProvider {
    fn load(&self, sources: &[SourceFile], symbol: &str) -> Result<TypedBody, ProviderError> {
        Ok(self.load_with_meta(sources, symbol)?.0)
    }
}

/// Lowering state for one function: variable types definitely
/// assigned in the current flow, return types seen, raises seen.
struct Lowerer<'a> {
    file: String,
    source_bytes: &'a [u8],
    types: BTreeMap<String, ScalarType>,
    returns: Vec<ScalarType>,
    exceptions: Vec<String>,
}

impl<'a> Lowerer<'a> {
    fn err(&self, node: tree_sitter::Node<'_>, construct: impl Into<String>) -> ProviderError {
        unsupported(&self.file, Some(span_of(&self.file, node)), construct)
    }

    fn text(&self, node: tree_sitter::Node<'_>) -> String {
        node.utf8_text(self.source_bytes)
            .unwrap_or_default()
            .to_string()
    }

    /// Annotation type for the profile: bare `int`/`bool` only.
    /// Anything else (including generics, member types and unions)
    /// is an undemonstrated runtime type in this profile.
    fn annotation_type(
        &self,
        type_node: tree_sitter::Node<'_>,
        context: &str,
    ) -> Result<ScalarType, ProviderError> {
        let text = self.text(type_node);
        let trimmed = text.trim();
        match trimmed {
            "int" => Ok(ScalarType::PyInt),
            "bool" => Ok(ScalarType::Bool),
            other => Err(self.err(
                type_node,
                format!(
                    "{context} annotation `{other}` is outside the python profile \
                     (only bare `int`/`bool`); its runtime type is not demonstrated"
                ),
            )),
        }
    }

    fn lower_function(
        &mut self,
        func: tree_sitter::Node<'_>,
        qualified: &str,
    ) -> Result<TypedBody, ProviderError> {
        // Reject `async def`: first anonymous child keyword.
        let mut cursor = func.walk();
        for child in func.children(&mut cursor) {
            if !child.is_named() && self.text(child) == "async" {
                return Err(self.err(
                    func,
                    "async function: awaiting is dynamic dispatch outside the python profile",
                ));
            }
        }
        if func.child_by_field_name("type_parameters").is_some() {
            return Err(self.err(
                func,
                "generic type parameters are outside the python profile",
            ));
        }

        let params_node = func
            .child_by_field_name("parameters")
            .ok_or_else(|| self.err(func, "function without parameters node"))?;
        let mut params: Vec<ScalarParam> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut pcursor = params_node.walk();
        for child in params_node.named_children(&mut pcursor) {
            let (name, name_node, ty) = match child.kind() {
                "identifier" => {
                    let name = self.text(child);
                    return Err(self.err(
                        child,
                        format!(
                            "parameter `{name}` has no type annotation: its runtime \
                             type is not demonstrated (annotations are input \
                             assumptions in this profile, never executed or proved)"
                        ),
                    ));
                }
                "typed_parameter" => {
                    let Some(name_node) = child.named_child(0) else {
                        return Err(self.err(child, "typed parameter without a name"));
                    };
                    if name_node.kind() != "identifier" {
                        return Err(self.err(
                            child,
                            "splat/wildcard parameter is outside the python profile",
                        ));
                    }
                    let Some(type_node) = child.child_by_field_name("type") else {
                        return Err(self.err(child, "typed parameter without a type"));
                    };
                    let ty = self.annotation_type(type_node, "parameter")?;
                    (self.text(name_node), name_node, ty)
                }
                "typed_default_parameter" | "default_parameter" => {
                    return Err(self.err(
                        child,
                        "parameter defaults are outside the python profile \
                         (default expressions are never evaluated by the analyzer)",
                    ));
                }
                _ => {
                    return Err(self.err(
                        child,
                        format!(
                            "parameter form `{}` is outside the python profile \
                             (splat, keyword-only and positional-only markers \
                             are dynamic binding, not modelled)",
                            child.kind()
                        ),
                    ));
                }
            };
            if name == "out" {
                return Err(self.err(
                    name_node,
                    "parameter name `out` is reserved for the return value in contracts",
                ));
            }
            if !seen.insert(name.clone()) {
                return Err(self.err(name_node, format!("duplicate parameter `{name}`")));
            }
            self.types.insert(name.clone(), ty.clone());
            params.push(ScalarParam {
                name,
                ty,
                span: span_of(&self.file, name_node),
            });
        }

        let declared_return: Option<ScalarType> = match func.child_by_field_name("return_type") {
            Some(node) => Some(self.annotation_type(node, "return")?),
            None => None,
        };

        let body_node = func
            .child_by_field_name("body")
            .ok_or_else(|| self.err(func, "function without a body"))?;
        let body = self.lower_block(body_node)?;

        if !stmts_always_exit(&body) {
            return Err(self.err(
                func,
                "function can fall off the end (implicit `None` return): \
                 `None` is outside the python profile; every path must \
                 return an int/bool or raise a modelled exception",
            ));
        }
        if self.returns.is_empty() {
            return Err(self.err(func, "function never returns a modelled value"));
        }
        let return_type = match declared_return {
            Some(declared) => {
                if self.returns.iter().any(|t| *t != declared) {
                    return Err(self.err(
                        func,
                        format!(
                            "return type mismatch: annotation is `{}` but a return \
                             demonstrates `{}` (undemonstrated runtime type)",
                            declared.name(),
                            self.returns[0].name()
                        ),
                    ));
                }
                declared
            }
            None => {
                let first = self.returns[0].clone();
                if self.returns.iter().any(|t| *t != first) {
                    return Err(self.err(
                        func,
                        "returns demonstrate conflicting types without a return \
                         annotation: the runtime return type is not demonstrated",
                    ));
                }
                first
            }
        };

        let digest_text = func
            .utf8_text(self.source_bytes)
            .unwrap_or_default()
            .to_string();
        Ok(TypedBody {
            symbol: qualified.to_string(),
            file: self.file.clone(),
            span: span_of(&self.file, func),
            params,
            self_fields: Vec::new(),
            return_type,
            body,
            body_digest: sha256_hex(&digest_text),
            profile: PYTHON_PROFILE_ID.to_string(),
        })
    }
}

/// Whether every path through `stmts` ends in `return` or `raise`.
fn stmts_always_exit(stmts: &[IrStmt]) -> bool {
    match stmts.last() {
        Some(IrStmt::Return(_) | IrStmt::Raise { .. }) => true,
        Some(IrStmt::If { then, else_, .. }) => stmts_always_exit(then) && stmts_always_exit(else_),
        _ => false,
    }
}

impl<'a> Lowerer<'a> {
    /// Merge branch type environments after an if-chain: a
    /// variable is definitely typed afterwards only when it was
    /// already typed before the chain, or every branch types it
    /// identically. Conflicting branch types are dynamic
    /// rebinding and refused.
    fn merge_branches(
        &mut self,
        before: &BTreeMap<String, ScalarType>,
        branches: &[BTreeMap<String, ScalarType>],
        node: tree_sitter::Node<'_>,
    ) -> Result<(), ProviderError> {
        let mut merged: BTreeMap<String, ScalarType> = BTreeMap::new();
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for branch in branches {
            names.extend(branch.keys().map(String::as_str));
        }
        for name in names {
            let prior = before.get(name);
            let mut agreed: Option<&ScalarType> = prior;
            let mut in_every = true;
            for branch in branches {
                match branch.get(name) {
                    Some(ty) => match agreed {
                        None => agreed = Some(ty),
                        Some(prev) if prev == ty => {}
                        Some(prev) => {
                            return Err(self.err(
                                node,
                                format!(
                                    "variable `{name}` is rebound with conflicting types \
                                     ({}, {}) across branches: dynamic rebinding is \
                                     outside the python profile",
                                    prev.name(),
                                    ty.name()
                                ),
                            ));
                        }
                    },
                    None => in_every = false,
                }
            }
            // Keep the variable only when definitely assigned:
            // present before the chain, or present in every branch.
            if (prior.is_some() || in_every)
                && let Some(ty) = agreed
            {
                merged.insert(name.to_string(), ty.clone());
            }
        }
        self.types = merged;
        Ok(())
    }

    fn lower_block(&mut self, block: tree_sitter::Node<'_>) -> Result<Vec<IrStmt>, ProviderError> {
        let mut out = Vec::new();
        let mut cursor = block.walk();
        for child in block.named_children(&mut cursor) {
            if child.kind() == "comment" {
                continue;
            }
            self.lower_stmt(child, &mut out)?;
        }
        Ok(out)
    }

    fn lower_stmt(
        &mut self,
        node: tree_sitter::Node<'_>,
        out: &mut Vec<IrStmt>,
    ) -> Result<(), ProviderError> {
        match node.kind() {
            "pass_statement" => Ok(()),
            "expression_statement" => self.lower_expression_statement(node, out),
            "assignment" => {
                out.push(self.lower_assignment(node)?);
                Ok(())
            }
            "augmented_assignment" => {
                out.push(self.lower_augmented(node)?);
                Ok(())
            }
            "if_statement" => {
                out.push(self.lower_if(node)?);
                Ok(())
            }
            "return_statement" => {
                let mut cursor = node.walk();
                let children: Vec<_> = node.named_children(&mut cursor).collect();
                match children.len() {
                    0 => Err(self.err(
                        node,
                        "bare `return` (None) is outside the python profile: \
                         the return type is not demonstrated as int/bool",
                    )),
                    1 if children[0].kind() != "expression_list" => {
                        let expr = self.lower_expr(children[0])?;
                        let ty = self.infer(&expr).ok_or_else(|| {
                            self.err(children[0], "return expression type is not demonstrated")
                        })?;
                        self.returns.push(ty);
                        out.push(IrStmt::Return(expr));
                        Ok(())
                    }
                    _ => Err(self.err(
                        node,
                        "multiple/tuple returns are outside the python profile",
                    )),
                }
            }
            "raise_statement" => {
                out.push(self.lower_raise(node)?);
                Ok(())
            }
            "while_statement" | "for_statement" => Err(self.err(
                node,
                format!(
                    "`{}` loops are outside the python profile (no loop unwinding \
                     for Python bodies in this slice)",
                    node.kind()
                ),
            )),
            "try_statement" => Err(self.err(
                node,
                "`try`/`except` is outside the python profile: modelled raises \
                 are not caught here; guard the raising condition in the \
                 contract precondition instead",
            )),
            other => Err(self.err(
                node,
                format!(
                    "`{other}` statement is outside the python profile \
                     (construct is not modelled; refusing rather than guessing)"
                ),
            )),
        }
    }

    fn lower_expression_statement(
        &mut self,
        node: tree_sitter::Node<'_>,
        out: &mut Vec<IrStmt>,
    ) -> Result<(), ProviderError> {
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        if children.len() != 1 {
            return Err(self.err(
                node,
                "tuple expression statement is outside the python profile",
            ));
        }
        let child = children[0];
        match child.kind() {
            // Docstring: a bare string literal statement has no effect.
            "string" => Ok(()),
            "assignment" => {
                out.push(self.lower_assignment(child)?);
                Ok(())
            }
            "augmented_assignment" => {
                out.push(self.lower_augmented(child)?);
                Ok(())
            }
            // Any other bare expression is evaluated only for its
            // (rejected) constructs: calls and dynamic dispatch fail
            // inside `lower_expr`; pure expressions are discarded.
            _ => {
                let _ = self.lower_expr(child)?;
                Ok(())
            }
        }
    }

    fn lower_if(&mut self, node: tree_sitter::Node<'_>) -> Result<IrStmt, ProviderError> {
        // Collect the whole if/elif/else chain first: every branch
        // starts from the pre-chain environment, and the chain folds
        // back into nested `IrStmt::If` nodes.
        let mut branches: Vec<(tree_sitter::Node<'_>, tree_sitter::Node<'_>)> = Vec::new();
        let first_cond = node
            .child_by_field_name("condition")
            .ok_or_else(|| self.err(node, "if without a condition"))?;
        let first_block = node
            .child_by_field_name("consequence")
            .ok_or_else(|| self.err(node, "if without a consequence block"))?;
        branches.push((first_cond, first_block));
        let mut else_block: Option<tree_sitter::Node<'_>> = None;
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "elif_clause" => {
                    let cond = child
                        .child_by_field_name("condition")
                        .ok_or_else(|| self.err(child, "elif without a condition"))?;
                    let block = child
                        .child_by_field_name("consequence")
                        .ok_or_else(|| self.err(child, "elif without a consequence block"))?;
                    branches.push((cond, block));
                }
                "else_clause" => {
                    else_block = Some(
                        child
                            .child_by_field_name("body")
                            .ok_or_else(|| self.err(child, "else without a body block"))?,
                    );
                }
                _ => {}
            }
        }

        let before = self.types.clone();
        let mut lowered: Vec<(IrExpr, Vec<IrStmt>)> = Vec::new();
        let mut branch_types: Vec<BTreeMap<String, ScalarType>> = Vec::new();
        for (cond_node, block) in &branches {
            self.types = before.clone();
            let cond = self.lower_expr(*cond_node)?;
            if self.infer(&cond) != Some(ScalarType::Bool) {
                return Err(self.err(
                    *cond_node,
                    "`if`/`elif` condition must demonstrate `bool`: Python \
                     truthiness of int/other values is outside the python \
                     profile (write the comparison explicitly)",
                ));
            }
            let stmts = self.lower_block(*block)?;
            branch_types.push(self.types.clone());
            lowered.push((cond, stmts));
        }
        let mut else_stmts: Vec<IrStmt> = Vec::new();
        match else_block {
            Some(block) => {
                self.types = before.clone();
                else_stmts = self.lower_block(block)?;
                branch_types.push(self.types.clone());
            }
            None => branch_types.push(before.clone()),
        }
        self.merge_branches(&before, &branch_types, node)?;

        let mut folded = else_stmts;
        for (cond, stmts) in lowered.into_iter().rev() {
            folded = vec![IrStmt::If {
                cond,
                then: stmts,
                else_: folded,
            }];
        }
        Ok(folded
            .into_iter()
            .next()
            .unwrap_or(IrStmt::Return(IrExpr::Int(0))))
    }
}

impl<'a> Lowerer<'a> {
    fn lower_assignment(&mut self, node: tree_sitter::Node<'_>) -> Result<IrStmt, ProviderError> {
        let left = node
            .child_by_field_name("left")
            .ok_or_else(|| self.err(node, "assignment without a left-hand side"))?;
        if left.kind() != "identifier" {
            return Err(self.err(
                left,
                format!(
                    "assignment target `{}` is outside the python profile \
                     (unpacking, subscript and attribute targets are dynamic \
                     binding/dispatch, not modelled)",
                    left.kind()
                ),
            ));
        }
        let name = self.text(left);
        if name == "out" {
            return Err(self.err(
                left,
                "variable name `out` is reserved for the return value in contracts",
            ));
        }
        let Some(right) = node.child_by_field_name("right") else {
            return Err(self.err(
                node,
                format!(
                    "variable `{name}` is only annotated, never assigned a \
                     demonstrated value in this flow (undemonstrated type)"
                ),
            ));
        };
        if right.kind() == "expression_list" {
            return Err(self.err(right, "tuple assignment is outside the python profile"));
        }
        let expr = self.lower_expr(right)?;
        let ty = self
            .infer(&expr)
            .ok_or_else(|| self.err(right, "assigned expression type is not demonstrated"))?;
        if let Some(type_node) = node.child_by_field_name("type") {
            let declared = self.annotation_type(type_node, "variable")?;
            if declared != ty {
                return Err(self.err(
                    node,
                    format!(
                        "variable `{name}` annotation `{}` disagrees with the \
                         assigned demonstrated type `{}`",
                        declared.name(),
                        ty.name()
                    ),
                ));
            }
        }
        match self.types.get(&name).cloned() {
            Some(existing) if existing != ty => Err(self.err(
                left,
                format!(
                    "variable `{name}` is rebound from `{}` to `{}`: dynamic \
                     rebinding across types is outside the python profile",
                    existing.name(),
                    ty.name()
                ),
            )),
            Some(_) => Ok(IrStmt::Assign { name, expr }),
            None => {
                self.types.insert(name.clone(), ty);
                Ok(IrStmt::Let { name, expr })
            }
        }
    }

    fn lower_augmented(&mut self, node: tree_sitter::Node<'_>) -> Result<IrStmt, ProviderError> {
        let left = node
            .child_by_field_name("left")
            .ok_or_else(|| self.err(node, "augmented assignment without a target"))?;
        if left.kind() != "identifier" {
            return Err(self.err(
                left,
                "augmented assignment target is outside the python profile \
                 (only plain variables are modelled)",
            ));
        }
        let name = self.text(left);
        let operator = node
            .child_by_field_name("operator")
            .map(|n| self.text(n))
            .unwrap_or_default();
        let op = match operator.as_str() {
            "+=" => BinOpKind::Add,
            "-=" => BinOpKind::Sub,
            "*=" => BinOpKind::Mul,
            other => {
                return Err(self.err(
                    node,
                    format!(
                        "augmented operator `{other}` is outside the python \
                         profile (only `+=`, `-=` and `*=` over exact int)"
                    ),
                ));
            }
        };
        let Some(ty) = self.types.get(&name).cloned() else {
            return Err(self.err(
                left,
                format!(
                    "augmented assignment to `{name}` whose type is not \
                     demonstrated in this flow (undemonstrated type)"
                ),
            ));
        };
        if ty != ScalarType::PyInt {
            return Err(self.err(
                left,
                format!(
                    "augmented assignment to `{name}` of type `{}` is outside \
                     the python profile (only exact int supports `+=`/`-=`/`*=`)",
                    ty.name()
                ),
            ));
        }
        let right = node
            .child_by_field_name("right")
            .ok_or_else(|| self.err(node, "augmented assignment without a value"))?;
        let rhs = self.lower_expr(right)?;
        if self.infer(&rhs) != Some(ScalarType::PyInt) {
            return Err(self.err(
                right,
                "augmented assignment value must demonstrate exact `int`",
            ));
        }
        Ok(IrStmt::Assign {
            name: name.clone(),
            expr: IrExpr::bin(op, IrExpr::Var(name), rhs, None),
        })
    }

    fn lower_raise(&mut self, node: tree_sitter::Node<'_>) -> Result<IrStmt, ProviderError> {
        if node.child_by_field_name("cause").is_some() {
            return Err(self.err(
                node,
                "exception chaining (`raise ... from ...`) is outside the \
                 python profile; only the raised identity is modelled",
            ));
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        let exception = match children.len() {
            0 => {
                return Err(self.err(
                    node,
                    "bare `raise` (re-raise) is outside the python profile: \
                     no exception identity is demonstrated at this site",
                ));
            }
            1 => {
                let child = children[0];
                match child.kind() {
                    "identifier" => self.text(child),
                    "call" => self.raise_call_name(node, child)?,
                    other => {
                        return Err(self.err(
                            child,
                            format!(
                                "raised value form `{other}` is outside the \
                                 python profile: the modelled exception \
                                 identity must be a plain exception name \
                                 (dynamic dispatch is not modelled)"
                            ),
                        ));
                    }
                }
            }
            _ => {
                return Err(self.err(
                    node,
                    "raise with multiple values is outside the python profile",
                ));
            }
        };
        if !self.exceptions.contains(&exception) {
            self.exceptions.push(exception.clone());
        }
        Ok(IrStmt::Raise { exception })
    }

    /// Exception name of `raise Name(...)`: the callee must be a
    /// plain identifier and the only modelled argument is an
    /// optional string-literal message (messages are not modelled;
    /// any other argument could raise differently when evaluated
    /// and is refused).
    fn raise_call_name(
        &self,
        raise_node: tree_sitter::Node<'_>,
        call: tree_sitter::Node<'_>,
    ) -> Result<String, ProviderError> {
        let func = call
            .child_by_field_name("function")
            .ok_or_else(|| self.err(call, "raise call without a callee"))?;
        if func.kind() != "identifier" {
            return Err(self.err(
                func,
                "raised exception via attribute/call dispatch is outside \
                 the python profile (dynamic dispatch is not modelled)",
            ));
        }
        if let Some(args) = call.child_by_field_name("arguments") {
            let mut acursor = args.walk();
            let arg_nodes: Vec<_> = args.named_children(&mut acursor).collect();
            match arg_nodes.len() {
                0 => {}
                1 if arg_nodes[0].kind() == "string" => {}
                _ => {
                    let _ = raise_node;
                    return Err(self.err(
                        call,
                        "only `raise Name` or `raise Name(\"message\")` is \
                         modelled; other exception-constructor arguments \
                         are not demonstrated to be side-effect-free",
                    ));
                }
            }
        }
        Ok(self.text(func))
    }

    /// Demonstrated type of a lowered expression under the current
    /// environment. `None` only for shapes the profile never
    /// produces; callers refuse those as undemonstrated.
    fn infer(&self, expr: &IrExpr) -> Option<ScalarType> {
        match expr {
            IrExpr::Var(name) => self.types.get(name).cloned(),
            IrExpr::Int(_) => Some(ScalarType::PyInt),
            IrExpr::Bool(_) => Some(ScalarType::Bool),
            IrExpr::BinOp { op, lhs, .. } => match op {
                BinOpKind::Add
                | BinOpKind::Sub
                | BinOpKind::Mul
                | BinOpKind::SatAdd
                | BinOpKind::SatSub => self.infer(lhs),
                _ => Some(ScalarType::Bool),
            },
            IrExpr::Not(_) => Some(ScalarType::Bool),
            IrExpr::Neg(inner) => self.infer(inner),
            IrExpr::If { then, .. } => self.infer(then),
        }
    }
}

impl<'a> Lowerer<'a> {
    fn lower_expr(&mut self, node: tree_sitter::Node<'_>) -> Result<IrExpr, ProviderError> {
        match node.kind() {
            "integer" => Ok(IrExpr::Int(self.parse_int_literal(node)?)),
            "true" => Ok(IrExpr::Bool(true)),
            "false" => Ok(IrExpr::Bool(false)),
            "identifier" | "keyword_identifier" => {
                let name = self.text(node);
                if self.types.contains_key(&name) {
                    Ok(IrExpr::Var(name))
                } else {
                    Err(self.err(
                        node,
                        format!(
                            "`{name}` is not a demonstrated int/bool variable in \
                             scope (unknown name: could be a global, builtin or \
                             callable resolved by dynamic dispatch; \
                             undemonstrated type)"
                        ),
                    ))
                }
            }
            "parenthesized_expression" => {
                let inner = node
                    .named_child(0)
                    .ok_or_else(|| self.err(node, "empty parenthesized expression"))?;
                self.lower_expr(inner)
            }
            "binary_operator" => self.lower_binary(node),
            "comparison_operator" => self.lower_comparison(node),
            "boolean_operator" => {
                let op_text = node
                    .child_by_field_name("operator")
                    .map(|n| self.text(n))
                    .unwrap_or_default();
                let op = match op_text.as_str() {
                    "and" => BinOpKind::And,
                    "or" => BinOpKind::Or,
                    other => {
                        return Err(self.err(
                            node,
                            format!("boolean operator `{other}` is outside the python profile"),
                        ));
                    }
                };
                let lhs_node = node
                    .child_by_field_name("left")
                    .ok_or_else(|| self.err(node, "boolean expression without a left operand"))?;
                let rhs_node = node
                    .child_by_field_name("right")
                    .ok_or_else(|| self.err(node, "boolean expression without a right operand"))?;
                let lhs = self.lower_expr(lhs_node)?;
                let rhs = self.lower_expr(rhs_node)?;
                if self.infer(&lhs) != Some(ScalarType::Bool)
                    || self.infer(&rhs) != Some(ScalarType::Bool)
                {
                    return Err(self.err(
                        node,
                        "`and`/`or` operands must demonstrate `bool` in this \
                         profile (Python operand-returning truthiness over \
                         int/other values is not modelled)",
                    ));
                }
                Ok(IrExpr::bin(op, lhs, rhs, None))
            }
            "not_operator" => {
                let arg = node
                    .child_by_field_name("argument")
                    .ok_or_else(|| self.err(node, "`not` without an argument"))?;
                let inner = self.lower_expr(arg)?;
                if self.infer(&inner) != Some(ScalarType::Bool) {
                    return Err(self.err(
                        arg,
                        "`not` argument must demonstrate `bool` in this profile",
                    ));
                }
                Ok(IrExpr::Not(Box::new(inner)))
            }
            "unary_operator" => {
                let op_text = node
                    .child_by_field_name("operator")
                    .map(|n| self.text(n))
                    .unwrap_or_default();
                let arg = node
                    .child_by_field_name("argument")
                    .ok_or_else(|| self.err(node, "unary expression without an argument"))?;
                let inner = self.lower_expr(arg)?;
                match op_text.as_str() {
                    "-" => Ok(IrExpr::Neg(Box::new(inner))),
                    "+" => Ok(inner),
                    other => Err(self.err(
                        node,
                        format!("unary operator `{other}` is outside the python profile"),
                    )),
                }
            }
            "conditional_expression" => {
                let cond_node = node
                    .child_by_field_name("condition")
                    .ok_or_else(|| self.err(node, "conditional expression without a condition"))?;
                let then_node = node
                    .child_by_field_name("consequence")
                    .ok_or_else(|| self.err(node, "conditional expression without a then value"))?;
                let else_node = node.child_by_field_name("alternative").ok_or_else(|| {
                    self.err(node, "conditional expression without an else value")
                })?;
                let cond = self.lower_expr(cond_node)?;
                if self.infer(&cond) != Some(ScalarType::Bool) {
                    return Err(self.err(
                        cond_node,
                        "conditional expression condition must demonstrate `bool`",
                    ));
                }
                let then_expr = self.lower_expr(then_node)?;
                let else_expr = self.lower_expr(else_node)?;
                match (self.infer(&then_expr), self.infer(&else_expr)) {
                    (Some(t), Some(e)) if t == e => Ok(IrExpr::If {
                        cond: Box::new(cond),
                        then: Box::new(then_expr),
                        else_: Box::new(else_expr),
                    }),
                    _ => Err(self.err(
                        node,
                        "conditional expression branches must demonstrate the \
                         same type (undemonstrated runtime type)",
                    )),
                }
            }
            "call" => Err(self.err(
                node,
                "call without a contract is outside the python profile: \
                 callee resolution is dynamic dispatch (including methods \
                 and builtins) and no summary is modelled",
            )),
            "attribute" => Err(self.err(
                node,
                "attribute access is dynamic dispatch outside the python \
                 profile (the receiver type and attribute resolution are \
                 not demonstrated)",
            )),
            "subscript" => Err(self.err(
                node,
                "subscript access is outside the python profile \
                 (container type and indexing semantics not demonstrated)",
            )),
            "none" => Err(self.err(
                node,
                "`None` is outside the python profile (undemonstrated \
                 non-int/bool runtime type)",
            )),
            "float" => Err(self.err(
                node,
                "float literal is outside the python profile \
                 (only exact int/bool are modelled)",
            )),
            "string" | "concatenated_string" => Err(self.err(
                node,
                "string value is outside the python profile \
                 (undemonstrated non-int/bool runtime type)",
            )),
            other => Err(self.err(
                node,
                format!(
                    "expression form `{other}` is outside the python profile \
                     (not modelled; refusing rather than guessing)"
                ),
            )),
        }
    }

    fn lower_binary(&mut self, node: tree_sitter::Node<'_>) -> Result<IrExpr, ProviderError> {
        let op_text = node
            .child_by_field_name("operator")
            .map(|n| self.text(n))
            .unwrap_or_default();
        let op = match op_text.as_str() {
            "+" => BinOpKind::Add,
            "-" => BinOpKind::Sub,
            "*" => BinOpKind::Mul,
            other => {
                return Err(self.err(
                    node,
                    format!(
                        "operator `{other}` is outside the python profile \
                         (only exact `+`, `-`, `*` over int; division, \
                         modulo, power, bitwise and shift operators are \
                         gaps in this slice)"
                    ),
                ));
            }
        };
        let lhs_node = node
            .child_by_field_name("left")
            .ok_or_else(|| self.err(node, "binary expression without a left operand"))?;
        let rhs_node = node
            .child_by_field_name("right")
            .ok_or_else(|| self.err(node, "binary expression without a right operand"))?;
        let lhs = self.lower_expr(lhs_node)?;
        let rhs = self.lower_expr(rhs_node)?;
        if self.infer(&lhs) != Some(ScalarType::PyInt)
            || self.infer(&rhs) != Some(ScalarType::PyInt)
        {
            return Err(self.err(
                node,
                "arithmetic operands must demonstrate exact `int` in this \
                 profile (`bool` is never mixed into int arithmetic)",
            ));
        }
        // Mathematical arithmetic: `width: None`, so symbolic
        // execution adds no overflow guard and the SMT `Int`
        // operations are exact and unbounded.
        Ok(IrExpr::bin(op, lhs, rhs, None))
    }

    fn lower_comparison(&mut self, node: tree_sitter::Node<'_>) -> Result<IrExpr, ProviderError> {
        // Named children: operand, operand, ... with anonymous
        // operator tokens between them (field `operators`, repeated).
        let mut cursor = node.walk();
        let operands: Vec<_> = node.named_children(&mut cursor).collect();
        let mut op_cursor = node.walk();
        let operators: Vec<String> = node
            .children_by_field_name("operators", &mut op_cursor)
            .map(|n| self.text(n))
            .collect();
        if operands.len() != 2 || operators.len() != 1 {
            return Err(self.err(
                node,
                "chained comparisons are outside the python profile \
                 (write explicit `and` of pairwise comparisons)",
            ));
        }
        let op = match operators[0].as_str() {
            "==" => BinOpKind::Eq,
            "!=" => BinOpKind::Ne,
            "<" => BinOpKind::Lt,
            "<=" => BinOpKind::Le,
            ">" => BinOpKind::Gt,
            ">=" => BinOpKind::Ge,
            other => {
                return Err(self.err(
                    node,
                    format!(
                        "comparison `{other}` is outside the python profile \
                         (membership/identity tests are dynamic)"
                    ),
                ));
            }
        };
        let lhs = self.lower_expr(operands[0])?;
        let rhs = self.lower_expr(operands[1])?;
        let (lt, rt) = (self.infer(&lhs), self.infer(&rhs));
        // Equality needs identical demonstrated types (int with int,
        // bool with bool); ordering needs exact int on both sides.
        // Mixed int/bool comparison is refused: Python would coerce
        // via bool-is-int, which this profile explicitly excludes.
        let valid = (lt == Some(ScalarType::PyInt) && rt == Some(ScalarType::PyInt))
            || (lt == Some(ScalarType::Bool)
                && rt == Some(ScalarType::Bool)
                && matches!(op, BinOpKind::Eq | BinOpKind::Ne));
        if !valid {
            return Err(self.err(
                node,
                "comparison operands must demonstrate identical exact types \
                 (`int` with `int` for ordering/equality, `bool` with \
                 `bool` for equality only); mixed or undemonstrated \
                 comparisons are outside the python profile",
            ));
        }
        Ok(IrExpr::bin(op, lhs, rhs, None))
    }

    /// Python integer literal (decimal/hex/octal/binary, `_`
    /// separators, optional `L` suffix) into the host `i128`
    /// envelope. Beyond the envelope the literal is refused:
    /// concrete evaluation could not represent it, and silently
    /// truncating a mathematical integer would be unsound.
    fn parse_int_literal(&self, node: tree_sitter::Node<'_>) -> Result<i128, ProviderError> {
        let raw = self.text(node);
        let cleaned: String = raw.chars().filter(|c| *c != '_').collect();
        let unsigned = cleaned.strip_suffix(['L', 'l']).unwrap_or(&cleaned);
        let (radix, digits) = if let Some(rest) = unsigned
            .strip_prefix("0x")
            .or_else(|| unsigned.strip_prefix("0X"))
        {
            (16, rest)
        } else if let Some(rest) = unsigned
            .strip_prefix("0o")
            .or_else(|| unsigned.strip_prefix("0O"))
        {
            (8, rest)
        } else if let Some(rest) = unsigned
            .strip_prefix("0b")
            .or_else(|| unsigned.strip_prefix("0B"))
        {
            (2, rest)
        } else {
            (10, unsigned)
        };
        i128::from_str_radix(digits, radix).map_err(|_| {
            self.err(
                node,
                format!(
                    "integer literal `{raw}` exceeds the host i128 envelope \
                     for concrete evaluation (the solver model is unbounded; \
                     the literal is refused rather than truncated)"
                ),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_paths_derive_from_snapshot_paths() {
        assert_eq!(module_of("corpus.py"), "corpus");
        assert_eq!(module_of("pkg/mod.py"), "pkg.mod");
        assert_eq!(module_of("pkg/__init__.py"), "pkg");
        assert_eq!(module_of("a/b/c.py"), "a.b.c");
    }

    fn provider_load(text: &str, symbol: &str) -> Result<TypedBody, ProviderError> {
        PythonScalarBodyProvider.load(
            &[SourceFile {
                path: "corpus.py".to_string(),
                text: text.to_string(),
            }],
            symbol,
        )
    }

    #[test]
    fn lowers_typed_body_with_mathematical_int() {
        let body = provider_load("def inc(x: int) -> int:\n    return x + 1\n", "corpus.inc")
            .expect("inc lowers");
        assert_eq!(body.profile, PYTHON_PROFILE_ID);
        assert_eq!(body.params.len(), 1);
        assert_eq!(body.params[0].ty, ScalarType::PyInt);
        assert!(body.params[0].ty.is_unbounded());
        assert_eq!(body.return_type, ScalarType::PyInt);
        assert_eq!(body.span.start_line, 1);
        assert_eq!(body.body_digest.len(), 64);
    }

    #[test]
    fn unannotated_parameter_is_undemonstrated_type() {
        let err = provider_load("def f(x):\n    return x + 1\n", "f")
            .expect_err("unannotated parameter must be refused");
        match err {
            ProviderError::Unsupported { construct, .. } => {
                assert!(construct.contains("not demonstrated"), "{construct}");
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn opaque_call_is_refused_without_execution() {
        let err = provider_load("def f(x: int) -> int:\n    return helper(x)\n", "f")
            .expect_err("opaque call must be refused");
        match err {
            ProviderError::Unsupported { construct, .. } => {
                assert!(construct.contains("without a contract"), "{construct}");
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }
}
