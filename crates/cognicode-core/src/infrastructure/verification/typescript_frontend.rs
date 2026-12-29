//! Common TypeScript/JavaScript scalar frontend (AFV-15, CGH-373):
//! tree-sitter AST → typed body over `bigint`, the safe-integer
//! fragment of `number`, and `boolean`.
//!
//! This provider is *purely syntactic*: it parses revision sources
//! with the `tree-sitter-typescript` / `tree-sitter-javascript`
//! grammars and lowers one unambiguous top-level function into the
//! shared scalar IR. Nothing from the analyzed revision is
//! executed, imported or evaluated — no Node, no JIT, no `eval`,
//! no decorator or default-value evaluation. Native execution and
//! the TypeScript Compiler API appear only in the test harness
//! (Node oracle; pinned `tsc` sidecar resolution), never during
//! analysis of a revision the consumer did not author.
//!
//! Closed profile (`typescript-scalar-v1`, one profile for both
//! spellings of the runtime fragment):
//!
//! - one top-level function declaration, or one top-level
//!   `const`/`let`/`var` binding of an arrow function or function
//!   expression (optionally `export`ed), with plain parameters
//!   annotated (TypeScript) or JSDoc-typed (JavaScript) as
//!   `number`, `bigint` or `boolean`, and a scalar return of one
//!   of those kinds. Annotations are published as *hypotheses*
//!   about runtime values (see `formula::bound_assumption` and
//!   `TypeScriptTranslationMeta::hypotheses`), never as runtime
//!   proofs: TypeScript types erase at runtime, so a verdict is
//!   conditional on inputs actually having the annotated kind —
//!   for `number`, additionally being a safe integer (see below).
//!   An unannotated parameter has an undemonstrated runtime type
//!   and is refused;
//! - `bigint` is the exact unbounded integer
//!   ([`ScalarType::JsBigInt`]): `+`, `-`, `*` and unary `-` are
//!   exact with no wrap and no machine bounds. It is never
//!   converted to `number`;
//! - `number` is modelled *only* in its safe-integer exact
//!   fragment ([`ScalarType::JsSafeInt`]): integer-valued doubles
//!   in `[-(2^53-1), 2^53-1]`, where `+`/`-`/`*` are exact whenever
//!   every intermediate stays in range (per-path guards in the
//!   shared backend). General `number` — fractions, exponent
//!   literals, `NaN`, `Infinity`, rounding beyond 2^53 — is
//!   outside the profile and refused or outside the modelled
//!   paths, never silently proved;
//! - mixing `number` and `bigint` operands (a runtime `TypeError`
//!   in JS), loose equality `==`/`!=`, unary `+`, string
//!   concatenation and every other coercion are refused, never
//!   modelled: the frontend proves same-kind operations only;
//! - `boolean` is modelled as 0/1 distinct from the numeric kinds;
//!   `&&`/`||` are accepted only between booleans (with boolean
//!   operands the JS value-returning short-circuit coincides with
//!   the boolean one);
//! - statements: `const`/`let`/`var` declarations, assignment and
//!   `+=`/`-=`/`*=`, `if`/`else`, blocks, `return`, and the
//!   ternary expression. Expressions: safe-integer and `bigint`
//!   literals, boolean literals, variables, `+ - *`, comparisons,
//!   `===`/`!==`, boolean `&&`/`||`/`!`, unary `-`, parentheses;
//! - everything else is `Unsupported` with its span: calls,
//!   member/subscript access (dynamic dispatch), `null` and
//!   `undefined` values, `NaN`/`Infinity` globals, loops, division
//!   and remainder, bitwise/shift operators, `async`/generators,
//!   classes/methods, optional/rest/default parameters, implicit
//!   `undefined` returns and type-changing rebinding. A refused
//!   function produces no body and no report, so it cannot raise
//!   coverage.
//!
//! Identity: a symbol is `name` or `module.name`, where `module`
//! is the source path without its extension (`pkg/mod.ts` →
//! `pkg.mod`, `pkg/index.ts` → `pkg`). A bare name must resolve
//! to exactly one top-level function across the revision.
//!
//! Compiler-API sidecar: the provider can be constructed with a
//! JSON resolution produced *outside* analysis by the pinned
//! TypeScript Compiler API (`TYPESCRIPT_VERSION_PIN`, script in
//! the conformance harness). When supplied, the picked symbol
//! must be present in it (identity joined by qualified name and
//! file), its compiler version must equal the pin, and its
//! per-parameter types must agree with the syntactic annotations;
//! any mismatch is a loud gap. When absent, identity is
//! tree-sitter-only and the meta says so — the sidecar is a
//! candidate producer being certified, not a hidden dependency.

use std::collections::BTreeMap;

use serde_json::Value as JsonValue;

use crate::domain::verification::outcome::sha256_hex;
use crate::domain::verification::port::{ProviderError, SourceFile, TypedBodyProvider};
use crate::domain::verification::profile::{
    JAVASCRIPT_GRAMMAR_PIN, NODE_VERSION_PIN, TYPESCRIPT_GRAMMAR_PIN, TYPESCRIPT_PROFILE_ID,
    TYPESCRIPT_VERSION_PIN,
};
use crate::domain::verification::types::{
    BinOpKind, Expr as IrExpr, JS_SAFE_INT_BOUND, ScalarParam, ScalarType, SourceSpan,
    Stmt as IrStmt, TypedBody,
};

/// Provenance of one JS/TS lowering, beyond what the typed body
/// carries: grammar/compiler pins, the module configuration the
/// resolution was taken under, and the runtime hypotheses the
/// verdict is conditional on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeScriptTranslationMeta {
    /// Qualified symbol (`module.name`).
    pub symbol: String,
    /// Module path derived from the source file (`corpus`, `pkg.mod`).
    pub module: String,
    /// Function name within the module.
    pub function: String,
    /// Source spelling that was parsed: `typescript` or `javascript`.
    pub source_kind: String,
    /// Tree-sitter grammar pin actually used.
    pub grammar: String,
    /// TypeScript Compiler API pin this profile is certified
    /// against (the sidecar producer version, harness-side).
    pub typescript_version: String,
    /// Node.js pin of the native-execution oracle corpus.
    pub node_version: String,
    /// Compiler-API resolution outcome: `sidecar-joined` when a
    /// pinned sidecar entry was joined for this symbol, or
    /// `not-supplied` when identity is tree-sitter-only.
    pub compiler_api_status: String,
    /// Sidecar compiler version, when a sidecar was joined.
    pub compiler_api_version: Option<String>,
    /// Module configuration recorded by the sidecar
    /// (`module` option), or `unresolved` without one: the
    /// CommonJS/ESM choice of a `.js` file is a loader decision
    /// the pure frontend does not guess.
    pub module_kind: String,
    /// Compiler target recorded by the sidecar, when joined.
    pub compiler_target: Option<String>,
    /// SHA-256 of the canonical sidecar options object, when joined.
    pub compiler_config_digest: Option<String>,
    /// Snapshot files (snapshot-relative) with SHA-256 digests.
    pub files: Vec<(String, String)>,
    /// Published runtime hypotheses: one per parameter/return,
    /// stating what the annotations were assumed to mean at
    /// runtime. Annotations guarantee nothing by themselves.
    pub hypotheses: Vec<String>,
}

/// One parsed TypeScript Compiler API sidecar (harness-produced).
/// See module docs for the JSON shape; parsing is strict about
/// the fields this profile consumes and ignores the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerApiSidecar {
    compiler_version: String,
    module_kind: Option<String>,
    target: Option<String>,
    config_digest: String,
    symbols: BTreeMap<String, SidecarSymbol>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SidecarSymbol {
    file: String,
    param_types: BTreeMap<String, String>,
    return_type: Option<String>,
}

impl CompilerApiSidecar {
    /// Parse sidecar JSON text produced by the pinned compiler-API
    /// script. Loud on malformed input: a sidecar the profile
    /// cannot read must never degrade to silent tree-sitter-only
    /// resolution when the caller asked for it.
    pub fn parse(json: &str) -> Result<Self, String> {
        let root: JsonValue =
            serde_json::from_str(json).map_err(|e| format!("compiler-api sidecar: {e}"))?;
        let compiler_version = root
            .get("compilerVersion")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| "compiler-api sidecar: missing `compilerVersion`".to_string())?
            .to_string();
        let options = root.get("options").cloned().unwrap_or(JsonValue::Null);
        let config_digest = sha256_hex(&options.to_string());
        let module_kind = options
            .get("module")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let target = options
            .get("target")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let entries = root
            .get("symbols")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| "compiler-api sidecar: missing `symbols` array".to_string())?;
        let mut symbols = BTreeMap::new();
        for entry in entries {
            let qualified = entry
                .get("qualified")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "compiler-api sidecar: symbol without `qualified`".to_string())?;
            let file = entry
                .get("file")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            let mut param_types = BTreeMap::new();
            if let Some(params) = entry.get("paramTypes").and_then(JsonValue::as_object) {
                for (name, ty) in params {
                    if let Some(text) = ty.as_str() {
                        param_types.insert(name.clone(), text.to_string());
                    }
                }
            }
            let return_type = entry
                .get("returnType")
                .and_then(JsonValue::as_str)
                .map(str::to_string);
            symbols.insert(
                qualified.to_string(),
                SidecarSymbol {
                    file,
                    param_types,
                    return_type,
                },
            );
        }
        Ok(Self {
            compiler_version,
            module_kind,
            target,
            config_digest,
            symbols,
        })
    }
}

/// [`TypedBodyProvider`] for TypeScript/JavaScript sources,
/// backed by a pure tree-sitter parse, optionally joined with a
/// pinned TypeScript Compiler API sidecar resolution.
#[derive(Debug, Default)]
pub struct TypeScriptScalarBodyProvider {
    compiler_api: Option<CompilerApiSidecar>,
}

struct Candidate {
    /// Index into the `sources` slice.
    source_index: usize,
    /// Qualified `module.name` identity.
    qualified: String,
    /// Bare function name.
    name: String,
    /// Byte range of the function/arrow node in its source.
    start_byte: usize,
    end_byte: usize,
}

/// JSDoc types parsed from the comment preceding a JS function:
/// the hypothesis source for unannotated JavaScript parameters.
#[derive(Debug, Default, Clone)]
struct JsDoc {
    params: BTreeMap<String, String>,
    returns: Option<String>,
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

/// Module path of a snapshot-relative JS/TS path:
/// `corpus.ts` → `corpus`, `pkg/mod.js` → `pkg.mod`,
/// `pkg/index.ts` → `pkg`.
fn module_of(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let stem = normalized
        .strip_suffix(".tsx")
        .or_else(|| normalized.strip_suffix(".mts"))
        .or_else(|| normalized.strip_suffix(".cts"))
        .or_else(|| normalized.strip_suffix(".ts"))
        .or_else(|| normalized.strip_suffix(".jsx"))
        .or_else(|| normalized.strip_suffix(".mjs"))
        .or_else(|| normalized.strip_suffix(".cjs"))
        .or_else(|| normalized.strip_suffix(".js"))
        .unwrap_or(&normalized);
    let mut parts: Vec<&str> = stem
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.last() == Some(&"index") {
        parts.pop();
    }
    if parts.is_empty() {
        "module".to_string()
    } else {
        parts.join(".")
    }
}

/// Grammar + source-kind selection by extension. Unknown
/// extensions are a loud parse refusal, never a guessed grammar.
fn grammar_for(path: &str) -> Result<(tree_sitter::Language, &'static str, &'static str), String> {
    let lower = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match lower.as_str() {
        "ts" => Ok((
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "typescript",
            TYPESCRIPT_GRAMMAR_PIN,
        )),
        "tsx" => Ok((
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            "typescript",
            TYPESCRIPT_GRAMMAR_PIN,
        )),
        "mts" | "cts" => Ok((
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "typescript",
            TYPESCRIPT_GRAMMAR_PIN,
        )),
        "js" | "jsx" | "mjs" | "cjs" => Ok((
            tree_sitter_javascript::LANGUAGE.into(),
            "javascript",
            JAVASCRIPT_GRAMMAR_PIN,
        )),
        _ => Err(format!(
            "not a TypeScript/JavaScript source (extension `.{lower}`)"
        )),
    }
}

fn parse_tree(
    path: &str,
    text: &str,
) -> Result<(tree_sitter::Tree, &'static str, &'static str), ProviderError> {
    let (language, kind, pin) = grammar_for(path).map_err(|message| ProviderError::Parse {
        file: path.to_string(),
        message,
    })?;
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&language)
        .map_err(|e| ProviderError::Parse {
            file: path.to_string(),
            message: format!("tree-sitter grammar unavailable: {e}"),
        })?;
    let tree = parser
        .parse(text, None)
        .ok_or_else(|| ProviderError::Parse {
            file: path.to_string(),
            message: "tree-sitter returned no tree".to_string(),
        })?;
    Ok((tree, kind, pin))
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

fn node_text<'a>(source: &'a [u8], node: tree_sitter::Node<'_>) -> &'a str {
    node.utf8_text(source).unwrap_or("")
}

/// Collect top-level function candidates of one source: function
/// declarations and `const`/`let`/`var` arrow/function-expression
/// bindings, each optionally under `export`. Only direct program
/// children count; nested definitions appear nowhere here.
fn collect_candidates(
    source_index: usize,
    source: &SourceFile,
    root: tree_sitter::Node<'_>,
) -> Vec<Candidate> {
    let module = module_of(&source.path);
    let mut out = Vec::new();
    let bytes = source.text.as_bytes();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        // `export function f…` / `export const f = …`: descend.
        let decl = if child.kind() == "export_statement" {
            match child.child_by_field_name("declaration") {
                Some(d) => d,
                None => continue,
            }
        } else {
            child
        };
        let mut push = |name: String, func: tree_sitter::Node<'_>| {
            out.push(Candidate {
                source_index,
                qualified: format!("{module}.{name}"),
                name,
                start_byte: func.start_byte(),
                end_byte: func.end_byte(),
            });
        };
        match decl.kind() {
            "function_declaration" => {
                if let Some(name_node) = decl.child_by_field_name("name") {
                    let name = node_text(bytes, name_node).to_string();
                    if !name.is_empty() {
                        push(name, decl);
                    }
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                let mut c2 = decl.walk();
                for declarator in decl.children(&mut c2) {
                    if declarator.kind() != "variable_declarator" {
                        continue;
                    }
                    let (Some(name_node), Some(value)) = (
                        declarator.child_by_field_name("name"),
                        declarator.child_by_field_name("value"),
                    ) else {
                        continue;
                    };
                    if !matches!(value.kind(), "arrow_function" | "function_expression") {
                        continue;
                    }
                    if name_node.kind() != "identifier" {
                        continue;
                    }
                    let name = node_text(bytes, name_node).to_string();
                    if !name.is_empty() {
                        push(name, value);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Parse JSDoc `@param {type} name` / `@returns {type}` tags out
/// of a comment's text. Only the three profile type names are
/// meaningful downstream; anything else stays a string that the
/// type mapping refuses loudly.
fn parse_jsdoc(comment: &str) -> JsDoc {
    let mut doc = JsDoc::default();
    for raw_line in comment.lines() {
        let line = raw_line.trim().trim_start_matches('*').trim();
        if let Some(rest) = line.strip_prefix("@param") {
            let rest = rest.trim();
            if let Some(close) = rest.find('}') {
                let ty = rest[1..close].trim().to_string();
                let name = rest[close + 1..]
                    .trim()
                    .trim_start_matches('[')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(']')
                    .to_string();
                if !name.is_empty() {
                    doc.params.insert(name, ty);
                }
            }
        } else if let Some(rest) = line
            .strip_prefix("@returns")
            .or_else(|| line.strip_prefix("@return"))
        {
            let rest = rest.trim();
            if let Some(close) = rest.find('}') {
                doc.returns = Some(rest[1..close].trim().to_string());
            }
        }
    }
    doc
}

/// Collect JSDoc comments of one source as `(comment_end_byte,
/// doc)` in source order. Association to a function is by
/// proximity: the nearest JSDoc ending at or before the function
/// start — the comment immediately preceding the declaration in
/// well-formed JSDoc usage. A function whose nearest preceding
/// JSDoc belongs to an earlier function still only *reads* tags
/// by parameter name, and a missing tag is refused downstream,
/// so a stale association cannot invent a type: every parameter
/// must be named by the doc it reads.
fn jsdocs_for(source_bytes: &[u8], root: tree_sitter::Node<'_>) -> Vec<(usize, JsDoc)> {
    fn walk(node: tree_sitter::Node<'_>, bytes: &[u8], out: &mut Vec<(usize, usize, String)>) {
        if node.kind() == "comment" {
            out.push((
                node.start_byte(),
                node.end_byte(),
                node_text(bytes, node).to_string(),
            ));
            return;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            walk(child, bytes, out);
        }
    }
    let mut comments: Vec<(usize, usize, String)> = Vec::new();
    walk(root, source_bytes, &mut comments);
    comments.sort_by_key(|(start, _, _)| *start);
    comments
        .into_iter()
        .filter_map(|(_, end, text)| {
            let doc = parse_jsdoc(&text);
            if doc.params.is_empty() && doc.returns.is_none() {
                None
            } else {
                Some((end, doc))
            }
        })
        .collect()
}

fn jsdoc_for(docs: &[(usize, JsDoc)], func_start: usize) -> Option<JsDoc> {
    docs.iter()
        .filter(|(end, _)| *end <= func_start)
        .max_by_key(|(end, _)| *end)
        .map(|(_, doc)| doc.clone())
}

/// Re-locate the exact function/arrow node for a candidate
/// (byte-range match), searching the whole tree.
fn find_function_node<'tree>(
    node: tree_sitter::Node<'tree>,
    start: usize,
    end: usize,
) -> Option<tree_sitter::Node<'tree>> {
    if node.start_byte() == start
        && node.end_byte() == end
        && matches!(
            node.kind(),
            "function_declaration" | "arrow_function" | "function_expression"
        )
    {
        return Some(node);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(found) = find_function_node(child, start, end) {
            return Some(found);
        }
    }
    None
}

impl TypeScriptScalarBodyProvider {
    /// Tree-sitter-only provider: identity and annotations are
    /// syntactic; `load_with_meta` records compiler-API status
    /// `not-supplied`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Provider joined with a parsed TypeScript Compiler API
    /// sidecar: symbols must resolve there or lowering refuses.
    #[must_use]
    pub fn with_compiler_api(compiler_api: CompilerApiSidecar) -> Self {
        Self {
            compiler_api: Some(compiler_api),
        }
    }

    /// Load `symbol` (`name` or `module.name`) and also return the
    /// translation provenance (pins, module configuration,
    /// hypotheses, snapshot digests).
    ///
    /// # Errors
    /// [`ProviderError`] when the symbol is missing/ambiguous, a
    /// file does not parse, the sidecar was supplied but does not
    /// resolve the symbol (or its version disagrees with the
    /// pin), or the function is outside the profile.
    pub fn load_with_meta(
        &self,
        sources: &[SourceFile],
        symbol: &str,
    ) -> Result<(TypedBody, TypeScriptTranslationMeta), ProviderError> {
        let mut trees: Vec<tree_sitter::Tree> = Vec::with_capacity(sources.len());
        let mut kinds: Vec<&'static str> = Vec::with_capacity(sources.len());
        let mut pins: Vec<&'static str> = Vec::with_capacity(sources.len());
        let mut candidates: Vec<Candidate> = Vec::new();
        for (index, source) in sources.iter().enumerate() {
            let (tree, kind, pin) = parse_tree(&source.path, &source.text)?;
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
            kinds.push(kind);
            pins.push(pin);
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
        let root = trees[picked.source_index].root_node();
        let Some(func) = find_function_node(root, picked.start_byte, picked.end_byte) else {
            return Err(ProviderError::NotFound {
                symbol: symbol.to_string(),
            });
        };

        // Sidecar join (AFV-15 AC1): when a pinned compiler-API
        // resolution was supplied, identity must resolve there —
        // silently falling back to tree-sitter-only would publish
        // a resolution nobody resolved.
        let (api_status, api_version, module_kind, api_target, api_digest, sidecar_entry) =
            match &self.compiler_api {
                None => (
                    "not-supplied".to_string(),
                    None,
                    "unresolved".to_string(),
                    None,
                    None,
                    None,
                ),
                Some(api) => {
                    if api.compiler_version != TYPESCRIPT_VERSION_PIN {
                        return Err(unsupported(
                            &source.path,
                            None,
                            format!(
                                "compiler-api sidecar version `{}` does not match the pinned \
                                 TypeScript {TYPESCRIPT_VERSION_PIN}; re-resolve with the \
                                 pinned compiler before joining",
                                api.compiler_version
                            ),
                        ));
                    }
                    let Some(entry) = api.symbols.get(&picked.qualified) else {
                        return Err(unsupported(
                            &source.path,
                            Some(span_of(&source.path, func)),
                            format!(
                                "symbol `{}` is not resolved by the supplied TypeScript \
                                 Compiler API sidecar; refusing tree-sitter-only identity \
                                 under a sidecar join",
                                picked.qualified
                            ),
                        ));
                    };
                    if !entry.file.is_empty() && entry.file != source.path {
                        return Err(unsupported(
                            &source.path,
                            Some(span_of(&source.path, func)),
                            format!(
                                "compiler-api sidecar resolves `{}` in `{}`, not in this \
                                 file; identity conflict",
                                picked.qualified, entry.file
                            ),
                        ));
                    }
                    (
                        "sidecar-joined".to_string(),
                        Some(api.compiler_version.clone()),
                        api.module_kind
                            .clone()
                            .unwrap_or_else(|| "unresolved".to_string()),
                        api.target.clone(),
                        Some(api.config_digest.clone()),
                        Some(entry.clone()),
                    )
                }
            };

        let is_ts = kinds[picked.source_index] == "typescript";
        let jsdoc = if is_ts {
            JsDoc::default()
        } else {
            jsdoc_for(&jsdocs_for(source.text.as_bytes(), root), func.start_byte())
                .unwrap_or_default()
        };
        let mut lowerer = Lowerer {
            file: source.path.clone(),
            source_bytes: source.text.as_bytes(),
            is_ts,
            jsdoc,
            sidecar: sidecar_entry.clone(),
            vars: BTreeMap::new(),
            returns: Vec::new(),
            hypotheses: Vec::new(),
        };
        let body = lowerer.lower_function(func, &picked.qualified)?;
        let meta = TypeScriptTranslationMeta {
            symbol: picked.qualified.clone(),
            module: module_of(&source.path),
            function: picked.name.clone(),
            source_kind: kinds[picked.source_index].to_string(),
            grammar: pins[picked.source_index].to_string(),
            typescript_version: TYPESCRIPT_VERSION_PIN.to_string(),
            node_version: NODE_VERSION_PIN.to_string(),
            compiler_api_status: api_status,
            compiler_api_version: api_version,
            module_kind,
            compiler_target: api_target,
            compiler_config_digest: api_digest,
            files: sources
                .iter()
                .map(|s| (s.path.clone(), sha256_hex(&s.text)))
                .collect(),
            hypotheses: lowerer.hypotheses.clone(),
        };
        Ok((body, meta))
    }
}

impl TypedBodyProvider for TypeScriptScalarBodyProvider {
    fn load(&self, sources: &[SourceFile], symbol: &str) -> Result<TypedBody, ProviderError> {
        Ok(self.load_with_meta(sources, symbol)?.0)
    }
}

/// Map one annotation/JSDoc/sidecar type name to its scalar type.
/// `number` maps to the safe-integer fragment only — the mapping
/// itself is the published hypothesis, not a runtime fact.
fn scalar_type_of(name: &str) -> Option<ScalarType> {
    match name.trim() {
        "number" => Some(ScalarType::JsSafeInt),
        "bigint" => Some(ScalarType::JsBigInt),
        "boolean" => Some(ScalarType::Bool),
        _ => None,
    }
}

/// Hypothesis text published for one annotated slot.
fn hypothesis_for(slot: &str, type_name: &str, origin: &str) -> String {
    match type_name {
        "number" => format!(
            "{slot}: {origin} `number` assumed at runtime to be a safe integer \
             (integer-valued finite double in [-(2^53-1), 2^53-1]); fractions, \
             NaN and Infinity are outside the profile"
        ),
        "bigint" => format!(
            "{slot}: {origin} `bigint` assumed at runtime; exact unbounded \
             integer, never converted to `number`"
        ),
        "boolean" => format!("{slot}: {origin} `boolean` assumed at runtime (true/false only)"),
        _ => format!("{slot}: {origin} `{type_name}`"),
    }
}

/// Lowering state for one function: variable kinds definitely
/// established in the current flow, return kinds seen, and the
/// hypotheses its annotations were read under.
struct Lowerer<'a> {
    file: String,
    source_bytes: &'a [u8],
    is_ts: bool,
    jsdoc: JsDoc,
    sidecar: Option<SidecarSymbol>,
    vars: BTreeMap<String, ScalarType>,
    returns: Vec<ScalarType>,
    hypotheses: Vec<String>,
}

impl<'a> Lowerer<'a> {
    fn err(&self, node: tree_sitter::Node<'_>, construct: impl Into<String>) -> ProviderError {
        unsupported(&self.file, Some(span_of(&self.file, node)), construct)
    }

    fn text(&self, node: tree_sitter::Node<'_>) -> String {
        node_text(self.source_bytes, node).to_string()
    }

    /// Read the single type name inside a `type_annotation` node
    /// (TS): its one named child (`predefined_type` for
    /// `number`/`boolean`/`string`…, `type_identifier` for
    /// `bigint` and named types). Anything compound (unions,
    /// arrays, generics) is refused by the caller via the text.
    fn annotation_type_name(&self, annotation: tree_sitter::Node<'_>) -> String {
        let mut cursor = annotation.walk();
        for child in annotation.children(&mut cursor) {
            if child.is_named() {
                return self.text(child);
            }
        }
        String::new()
    }

    /// Resolve one parameter slot to its scalar type, checking
    /// the syntactic source (TS annotation or JSDoc) and, when a
    /// sidecar was joined, the compiler-API type against it.
    fn param_type(
        &self,
        param_node: tree_sitter::Node<'_>,
        name: &str,
    ) -> Result<ScalarType, ProviderError> {
        let (type_name, origin) = if self.is_ts {
            let Some(annotation) = param_node.child_by_field_name("type") else {
                return Err(self.err(
                    param_node,
                    format!(
                        "parameter `{name}` has no type annotation: its runtime type is \
                         undemonstrated (implicit any in TypeScript is a hypothesis-free \
                         slot the profile refuses)"
                    ),
                ));
            };
            (self.annotation_type_name(annotation), "TS annotation")
        } else {
            match self.jsdoc.params.get(name) {
                Some(t) => (t.clone(), "JSDoc @param"),
                None => {
                    return Err(self.err(
                        param_node,
                        format!(
                            "parameter `{name}` has no JSDoc @param type: JavaScript carries \
                             no runtime type; an undocumented parameter is undemonstrated \
                             and refused"
                        ),
                    ));
                }
            }
        };
        let Some(ty) = scalar_type_of(&type_name) else {
            return Err(self.err(
                param_node,
                format!(
                    "parameter `{name}` is typed `{type_name}` ({origin}): only `number`, \
                     `bigint` and `boolean` are in the profile; annotations are runtime \
                     hypotheses, never guarantees, and this one names no modelled kind"
                ),
            ));
        };
        if let Some(entry) = &self.sidecar
            && let Some(api_type) = entry.param_types.get(name)
            && scalar_type_of(api_type) != Some(ty.clone())
        {
            return Err(self.err(
                param_node,
                format!(
                    "parameter `{name}`: TypeScript Compiler API type `{api_type}` \
                     disagrees with the syntactic {origin} `{type_name}`; refusing to \
                     pick one silently"
                ),
            ));
        }
        Ok(ty)
    }

    fn lower_function(
        &mut self,
        func: tree_sitter::Node<'_>,
        qualified: &str,
    ) -> Result<TypedBody, ProviderError> {
        // `async`/`function*` make the result a Promise/generator:
        // the value never reaches the scalar model.
        {
            let mut cursor = func.walk();
            for child in func.children(&mut cursor) {
                if !child.is_named() && self.text(child) == "async" {
                    return Err(self.err(
                        func,
                        "async function: the result is a Promise, not a scalar value; \
                         outside the profile",
                    ));
                }
            }
        }
        let Some(formal) = func.child_by_field_name("parameters") else {
            return Err(self.err(func, "function without a formal parameter list"));
        };
        let mut params: Vec<ScalarParam> = Vec::new();
        {
            let mut cursor = formal.walk();
            for param_node in formal.children(&mut cursor) {
                if !param_node.is_named() || param_node.kind() == "comment" {
                    continue;
                }
                let (name_node, name) = match param_node.kind() {
                    "required_parameter" | "optional_parameter" => {
                        if param_node.kind() == "optional_parameter" {
                            return Err(self.err(
                                param_node,
                                "optional parameter (`?`): it may be `undefined` at \
                                 runtime, which the profile does not model",
                            ));
                        }
                        if param_node.child_by_field_name("pattern").is_none()
                            || param_node.child_by_field_name("default_value").is_some()
                        {
                            return Err(self.err(
                                param_node,
                                "parameter is not a plain identifier (destructuring or \
                                 default value): outside the profile",
                            ));
                        }
                        let n = param_node.child_by_field_name("pattern").expect("checked");
                        (n, self.text(n))
                    }
                    "identifier" => (param_node, self.text(param_node)),
                    _ => {
                        return Err(self.err(
                            param_node,
                            format!(
                                "parameter form `{}` (rest/destructuring/default) is \
                                 outside the profile",
                                param_node.kind()
                            ),
                        ));
                    }
                };
                if self.vars.contains_key(&name) {
                    return Err(self.err(param_node, format!("duplicate parameter `{name}`")));
                }
                let ty = self.param_type(param_node, &name)?;
                let origin = if self.is_ts {
                    "TypeScript annotation"
                } else {
                    "JSDoc @param"
                };
                let type_name = match ty {
                    ScalarType::JsSafeInt => "number",
                    ScalarType::JsBigInt => "bigint",
                    _ => "boolean",
                };
                self.hypotheses.push(hypothesis_for(
                    &format!("parameter `{name}`"),
                    type_name,
                    origin,
                ));
                self.vars.insert(name.clone(), ty.clone());
                params.push(ScalarParam {
                    name,
                    ty,
                    span: span_of(&self.file, name_node),
                });
            }
        }

        // Declared return kind, when the spelling carries one.
        let declared_return: Option<ScalarType> = if self.is_ts {
            match func.child_by_field_name("return_type") {
                Some(annotation) => {
                    let type_name = self.annotation_type_name(annotation);
                    match scalar_type_of(&type_name) {
                        Some(ty) => {
                            self.hypotheses.push(hypothesis_for(
                                "return value",
                                &type_name,
                                "TypeScript annotation",
                            ));
                            Some(ty)
                        }
                        None => {
                            return Err(self.err(
                                annotation,
                                format!(
                                    "return annotation `{type_name}` names no modelled \
                                     kind: only `number`, `bigint` and `boolean` returns \
                                     are in the profile"
                                ),
                            ));
                        }
                    }
                }
                None => None,
            }
        } else {
            match &self.jsdoc.returns {
                Some(type_name) => match scalar_type_of(type_name) {
                    Some(ty) => {
                        self.hypotheses.push(hypothesis_for(
                            "return value",
                            type_name,
                            "JSDoc @returns",
                        ));
                        Some(ty)
                    }
                    None => {
                        return Err(self.err(
                            func,
                            format!(
                                "JSDoc @returns `{{{type_name}}}` names no modelled kind: \
                                 only `number`, `bigint` and `boolean` returns are in \
                                 the profile"
                            ),
                        ));
                    }
                },
                None => None,
            }
        };
        if let (Some(entry), Some(declared)) = (&self.sidecar, &declared_return)
            && let Some(api_type) = &entry.return_type
            && scalar_type_of(api_type).as_ref() != Some(declared)
        {
            return Err(self.err(
                func,
                format!(
                    "return: TypeScript Compiler API type `{api_type}` disagrees with \
                     the syntactic return annotation; refusing to pick one silently"
                ),
            ));
        }

        let Some(body_node) = func.child_by_field_name("body") else {
            return Err(self.err(
                func,
                "function without a body (overload/ambient declaration): no modelled \
                 execution exists",
            ));
        };
        let stmts = if body_node.kind() == "statement_block" {
            self.lower_block(body_node)?
        } else {
            // Arrow expression body: `const f = (x) => x + 1`.
            let (expr, ty) = self.lower_expr(body_node)?;
            self.returns.push(ty);
            vec![IrStmt::Return(expr)]
        };
        if !stmts_always_exit(&stmts) {
            return Err(self.err(
                func,
                "function may fall off the end without returning: the implicit \
                 `undefined` return is outside the profile",
            ));
        }
        let Some(first) = self.returns.first().cloned() else {
            return Err(self.err(func, "function never returns a modelled value"));
        };
        if !self.returns.iter().all(|t| *t == first) {
            return Err(self.err(
                func,
                "return statements disagree on the result kind (e.g. `number` on one \
                 path, `bigint` on another): the profile models one scalar result \
                 kind, and JS would happily return both",
            ));
        }
        if let Some(declared) = &declared_return
            && *declared != first
        {
            return Err(self.err(
                func,
                format!(
                    "return annotation says `{}` but returns produce `{}`: annotations \
                     are hypotheses, and this one is contradicted by the body itself",
                    declared.name(),
                    first.name()
                ),
            ));
        }
        let source_text = &self.source_bytes[func.start_byte()..func.end_byte()];
        Ok(TypedBody {
            symbol: qualified.to_string(),
            file: self.file.clone(),
            span: span_of(&self.file, func),
            params,
            self_fields: Vec::new(),
            return_type: declared_return.unwrap_or(first),
            body: stmts,
            body_digest: sha256_hex(core::str::from_utf8(source_text).unwrap_or("")),
            profile: TYPESCRIPT_PROFILE_ID.to_string(),
        })
    }

    /// Lower a `statement_block` body. Comments are skipped;
    /// every other named child must lower as a statement.
    fn lower_block(&mut self, block: tree_sitter::Node<'_>) -> Result<Vec<IrStmt>, ProviderError> {
        let mut out = Vec::new();
        let mut cursor = block.walk();
        for child in block.children(&mut cursor) {
            if !child.is_named() || child.kind() == "comment" {
                continue;
            }
            out.extend(self.lower_stmt(child)?);
        }
        Ok(out)
    }

    /// Lower one branch body (consequence/alternative): a block,
    /// or a single statement. Block-scoped declarations introduced
    /// inside the branch do not escape it.
    fn lower_branch(&mut self, node: tree_sitter::Node<'_>) -> Result<Vec<IrStmt>, ProviderError> {
        let before: Vec<String> = self.vars.keys().cloned().collect();
        let result = if node.kind() == "statement_block" {
            self.lower_block(node)
        } else {
            self.lower_stmt(node)
        };
        // Remove locals introduced inside the branch; assignments
        // to outer variables keep their (type-checked-equal) kind.
        self.vars.retain(|k, _| before.contains(k));
        result
    }

    fn lower_stmt(&mut self, node: tree_sitter::Node<'_>) -> Result<Vec<IrStmt>, ProviderError> {
        match node.kind() {
            "return_statement" => {
                let Some(expr_node) = node.named_child(0) else {
                    return Err(self.err(
                        node,
                        "bare `return`: the implicit `undefined` result is outside \
                         the profile",
                    ));
                };
                let (expr, ty) = self.lower_expr(expr_node)?;
                self.returns.push(ty);
                Ok(vec![IrStmt::Return(expr)])
            }
            "expression_statement" => {
                let Some(inner) = node.named_child(0) else {
                    return Err(self.err(node, "empty expression statement"));
                };
                self.lower_assignment_stmt(inner)
            }
            "lexical_declaration" | "variable_declaration" => {
                let mut out = Vec::new();
                let mut cursor = node.walk();
                for declarator in node.children(&mut cursor) {
                    if declarator.kind() != "variable_declarator" {
                        continue;
                    }
                    let Some(name_node) = declarator.child_by_field_name("name") else {
                        return Err(self.err(declarator, "declarator without a name"));
                    };
                    if name_node.kind() != "identifier" {
                        return Err(
                            self.err(name_node, "destructuring declaration: outside the profile")
                        );
                    }
                    let name = self.text(name_node);
                    let Some(value) = declarator.child_by_field_name("value") else {
                        return Err(self.err(
                            declarator,
                            format!(
                                "declaration of `{name}` without an initializer: its \
                                 value is `undefined` until assigned, outside the profile"
                            ),
                        ));
                    };
                    let (expr, ty) = self.lower_expr(value)?;
                    if let Some(existing) = self.vars.get(&name)
                        && *existing != ty
                    {
                        return Err(self.err(
                            declarator,
                            format!(
                                "redeclaration of `{name}` with a different kind \
                                 (was `{}`, now `{}`): type-changing rebinding is a \
                                 dynamic pattern the profile refuses",
                                existing.name(),
                                ty.name()
                            ),
                        ));
                    }
                    self.vars.insert(name.clone(), ty);
                    out.push(IrStmt::Let { name, expr });
                }
                Ok(out)
            }
            "if_statement" => {
                let cond_node = node
                    .child_by_field_name("condition")
                    .ok_or_else(|| self.err(node, "if without a condition"))?;
                let (cond_expr, cond_ty) = self.lower_expr(cond_node)?;
                if cond_ty != ScalarType::Bool {
                    return Err(self.err(
                        cond_node,
                        format!(
                            "if condition has kind `{}`: JS truthiness would coerce it \
                             to boolean; only boolean conditions are modelled",
                            cond_ty.name()
                        ),
                    ));
                }
                let consequence = node
                    .child_by_field_name("consequence")
                    .ok_or_else(|| self.err(node, "if without a consequence"))?;
                let then_stmts = self.lower_branch(consequence)?;
                let else_stmts = match node.child_by_field_name("alternative") {
                    Some(alt) => {
                        // TS/JS grammar wraps the else body in an
                        // `else_clause`; a chained `else if` puts the
                        // inner `if_statement` inside it.
                        let inner = if alt.kind() == "else_clause" {
                            alt.named_child(0)
                                .ok_or_else(|| self.err(alt, "empty else clause"))?
                        } else {
                            alt
                        };
                        self.lower_branch(inner)?
                    }
                    None => Vec::new(),
                };
                Ok(vec![IrStmt::If {
                    cond: cond_expr,
                    then: then_stmts,
                    else_: else_stmts,
                }])
            }
            "statement_block" => self.lower_branch(node),
            _ => Err(self.err(
                node,
                format!(
                    "construct `{}` is not modelled in the typescript/javascript \
                     profile (loops, calls as statements, try, switch, labels and \
                     dynamic patterns are gaps, not approximations)",
                    node.kind()
                ),
            )),
        }
    }

    fn lower_assignment_stmt(
        &mut self,
        node: tree_sitter::Node<'_>,
    ) -> Result<Vec<IrStmt>, ProviderError> {
        if !matches!(
            node.kind(),
            "assignment_expression" | "augmented_assignment_expression"
        ) {
            return Err(self.err(
                node,
                format!(
                    "expression statement `{}` is not an assignment: calls and other \
                     effectful expressions are outside the profile (analysis executes \
                     no user code, and calls without a contract cannot be modelled)",
                    node.kind()
                ),
            ));
        }
        let Some(left) = node.child_by_field_name("left") else {
            return Err(self.err(node, "assignment without a left-hand side"));
        };
        if left.kind() != "identifier" {
            return Err(self.err(
                left,
                "assignment target is not a plain variable (member/subscript/dynamic \
                 target): outside the profile",
            ));
        }
        let name = self.text(left);
        let Some(var_ty) = self.vars.get(&name).cloned() else {
            return Err(self.err(
                left,
                format!(
                    "assignment to undeclared `{name}`: implicit globals are dynamic \
                     and outside the profile"
                ),
            ));
        };
        let Some(right) = node.child_by_field_name("right") else {
            return Err(self.err(node, "assignment without a right-hand side"));
        };
        let operator = node
            .child_by_field_name("operator")
            .map(|n| self.text(n))
            .unwrap_or_else(|| "=".to_string());
        let (rhs, rhs_ty) = self.lower_expr(right)?;
        let expr = match operator.as_str() {
            "=" => {
                if rhs_ty != var_ty {
                    return Err(self.err(
                        right,
                        format!(
                            "assigning kind `{}` to `{name}` of kind `{}`: the runtime \
                             value would be a different kind than the hypothesis; \
                             type-changing assignment is refused, never coerced",
                            rhs_ty.name(),
                            var_ty.name()
                        ),
                    ));
                }
                rhs
            }
            "+=" | "-=" | "*=" => {
                if rhs_ty != var_ty || var_ty == ScalarType::Bool {
                    return Err(self.err(
                        right,
                        format!(
                            "compound assignment `{operator}` needs two operands of \
                             the same numeric kind; got `{}` into `{}`",
                            rhs_ty.name(),
                            var_ty.name()
                        ),
                    ));
                }
                let op = match operator.as_str() {
                    "+=" => BinOpKind::Add,
                    "-=" => BinOpKind::Sub,
                    _ => BinOpKind::Mul,
                };
                IrExpr::bin(op, IrExpr::Var(name.clone()), rhs, Some(var_ty.clone()))
            }
            other => {
                return Err(self.err(
                    node,
                    format!(
                        "assignment operator `{other}` (division/bitwise/shift/logical \
                         assignment…) is not modelled in the profile"
                    ),
                ));
            }
        };
        Ok(vec![IrStmt::Assign { name, expr }])
    }

    /// Lower one expression to `(IR, kind)`. Every operator is
    /// admitted only in the operand-kind combination where JS
    /// semantics coincide with the shared IR — same numeric kind
    /// for arithmetic/comparison, booleans for logicals — and
    /// refused otherwise with the runtime reason named.
    fn lower_expr(
        &mut self,
        node: tree_sitter::Node<'_>,
    ) -> Result<(IrExpr, ScalarType), ProviderError> {
        match node.kind() {
            "parenthesized_expression" => {
                let inner = node
                    .named_child(0)
                    .ok_or_else(|| self.err(node, "empty parenthesized expression"))?;
                self.lower_expr(inner)
            }
            "number" => {
                let text = self.text(node);
                match parse_number_literal(&text) {
                    Ok((value, ty)) => Ok((IrExpr::Int(value), ty)),
                    Err(reason) => Err(self.err(node, reason)),
                }
            }
            "true" => Ok((IrExpr::Bool(true), ScalarType::Bool)),
            "false" => Ok((IrExpr::Bool(false), ScalarType::Bool)),
            "null" | "undefined" => Err(self.err(
                node,
                format!(
                    "`{}` value: null/undefined participate in loose equality and \
                     coercions the exact model does not capture; refused as a value \
                     (guard the slot with an explicit kind instead)",
                    node.kind()
                ),
            )),
            "identifier" => {
                let name = self.text(node);
                match self.vars.get(&name) {
                    Some(ty) => Ok((IrExpr::Var(name), ty.clone())),
                    None => Err(self.err(
                        node,
                        format!(
                            "unknown name `{name}`: undemonstrated runtime kind \
                             (undeclared, global such as `NaN`/`Infinity`, or \
                             declared outside this function); refused rather than \
                             guessed"
                        ),
                    )),
                }
            }
            "binary_expression" => {
                let operator = node
                    .child_by_field_name("operator")
                    .map(|n| self.text(n))
                    .unwrap_or_default();
                let left = node
                    .child_by_field_name("left")
                    .ok_or_else(|| self.err(node, "binary expression without left operand"))?;
                let right = node
                    .child_by_field_name("right")
                    .ok_or_else(|| self.err(node, "binary expression without right operand"))?;
                let (l_expr, l_ty) = self.lower_expr(left)?;
                let (r_expr, r_ty) = self.lower_expr(right)?;
                let numeric =
                    |t: &ScalarType| matches!(t, ScalarType::JsSafeInt | ScalarType::JsBigInt);
                match operator.as_str() {
                    "+" | "-" | "*" => {
                        if l_ty != r_ty || !numeric(&l_ty) {
                            return Err(self.err(
                                node,
                                format!(
                                    "operator `{operator}` over kinds `{}` and `{}`: \
                                     JS would coerce or throw TypeError (number/bigint \
                                     mixing); same-kind numeric operands only",
                                    l_ty.name(),
                                    r_ty.name()
                                ),
                            ));
                        }
                        let op = match operator.as_str() {
                            "+" => BinOpKind::Add,
                            "-" => BinOpKind::Sub,
                            _ => BinOpKind::Mul,
                        };
                        Ok((IrExpr::bin(op, l_expr, r_expr, Some(l_ty.clone())), l_ty))
                    }
                    "<" | "<=" | ">" | ">=" => {
                        if l_ty != r_ty || !numeric(&l_ty) {
                            return Err(self.err(
                                node,
                                format!(
                                    "comparison `{operator}` over kinds `{}` and `{}`: \
                                     only same-kind numeric comparisons are modelled; \
                                     mixed number/bigint comparison is refused rather \
                                     than approximated",
                                    l_ty.name(),
                                    r_ty.name()
                                ),
                            ));
                        }
                        let op = match operator.as_str() {
                            "<" => BinOpKind::Lt,
                            "<=" => BinOpKind::Le,
                            ">" => BinOpKind::Gt,
                            _ => BinOpKind::Ge,
                        };
                        Ok((IrExpr::bin(op, l_expr, r_expr, None), ScalarType::Bool))
                    }
                    "===" | "!==" => {
                        if l_ty != r_ty {
                            return Err(self.err(
                                node,
                                format!(
                                    "strict equality `{operator}` over kinds `{}` and \
                                     `{}`: kinds differ, so the runtime answer is a \
                                     forall-kind fact the scalar model does not state; \
                                     refused",
                                    l_ty.name(),
                                    r_ty.name()
                                ),
                            ));
                        }
                        let op = if operator == "===" {
                            BinOpKind::Eq
                        } else {
                            BinOpKind::Ne
                        };
                        Ok((IrExpr::bin(op, l_expr, r_expr, None), ScalarType::Bool))
                    }
                    "==" | "!=" => Err(self.err(
                        node,
                        format!(
                            "loose equality `{operator}` coerces operands (null == \
                             undefined, \"1\" == 1, …): coercion semantics are outside \
                             the exact model; use `===`/`!==` between same-kind \
                             operands"
                        ),
                    )),
                    "&&" | "||" => {
                        if l_ty != ScalarType::Bool || r_ty != ScalarType::Bool {
                            return Err(self.err(
                                node,
                                format!(
                                    "logical `{operator}` over kinds `{}` and `{}`: JS \
                                     returns an operand value, not a boolean; only \
                                     boolean operands (where both readings coincide) \
                                     are modelled",
                                    l_ty.name(),
                                    r_ty.name()
                                ),
                            ));
                        }
                        let op = if operator == "&&" {
                            BinOpKind::And
                        } else {
                            BinOpKind::Or
                        };
                        Ok((IrExpr::bin(op, l_expr, r_expr, None), ScalarType::Bool))
                    }
                    other => Err(self.err(
                        node,
                        format!(
                            "operator `{other}` is not modelled: division/remainder \
                             (float or truncating semantics), bitwise and shift \
                             operators (ToInt32 coercion) are outside the exact \
                             fragment"
                        ),
                    )),
                }
            }
            "unary_expression" => {
                let operator = node
                    .child_by_field_name("operator")
                    .map(|n| self.text(n))
                    .unwrap_or_default();
                let argument = node
                    .child_by_field_name("argument")
                    .ok_or_else(|| self.err(node, "unary expression without an argument"))?;
                let (expr, ty) = self.lower_expr(argument)?;
                match operator.as_str() {
                    "!" if ty == ScalarType::Bool => {
                        Ok((IrExpr::Not(Box::new(expr)), ScalarType::Bool))
                    }
                    "!" => Err(self.err(
                        node,
                        format!(
                            "`!` over kind `{}`: JS negates truthiness (coercion); \
                             only boolean operands are modelled",
                            ty.name()
                        ),
                    )),
                    "-" if matches!(ty, ScalarType::JsSafeInt | ScalarType::JsBigInt) => {
                        Ok((IrExpr::Neg(Box::new(expr)), ty))
                    }
                    "-" => Err(self.err(
                        node,
                        format!("unary `-` over kind `{}`: numeric operands only", ty.name()),
                    )),
                    "+" => Err(self.err(
                        node,
                        "unary `+` is a coercion to number (and throws on bigint): \
                         refused, never modelled as identity",
                    )),
                    other => Err(self.err(
                        node,
                        format!(
                            "unary operator `{other}` (typeof/void/delete…) observes \
                             runtime kinds dynamically; outside the profile"
                        ),
                    )),
                }
            }
            "ternary_expression" => {
                let cond_node = node
                    .child_by_field_name("condition")
                    .ok_or_else(|| self.err(node, "ternary without a condition"))?;
                let (cond, cond_ty) = self.lower_expr(cond_node)?;
                if cond_ty != ScalarType::Bool {
                    return Err(self.err(
                        cond_node,
                        format!(
                            "ternary condition has kind `{}`: JS truthiness would \
                             coerce it; only boolean conditions are modelled",
                            cond_ty.name()
                        ),
                    ));
                }
                let then_node = node
                    .child_by_field_name("consequence")
                    .ok_or_else(|| self.err(node, "ternary without a consequence"))?;
                let else_node = node
                    .child_by_field_name("alternative")
                    .ok_or_else(|| self.err(node, "ternary without an alternative"))?;
                let (then_expr, then_ty) = self.lower_expr(then_node)?;
                let (else_expr, else_ty) = self.lower_expr(else_node)?;
                if then_ty != else_ty {
                    return Err(self.err(
                        node,
                        format!(
                            "ternary branches have kinds `{}` and `{}`: one result \
                             kind only; JS would return either kind dynamically",
                            then_ty.name(),
                            else_ty.name()
                        ),
                    ));
                }
                Ok((
                    IrExpr::If {
                        cond: Box::new(cond),
                        then: Box::new(then_expr),
                        else_: Box::new(else_expr),
                    },
                    then_ty,
                ))
            }
            other => Err(self.err(
                node,
                format!(
                    "expression `{other}` is not modelled (calls, member/subscript \
                     access, strings/templates, objects/arrays, `new`, assignment as \
                     an expression, update expressions and dynamic patterns are \
                     gaps, not approximations)"
                ),
            )),
        }
    }
}

/// Parse a JS/TS numeric literal's text into `(value, kind)`.
///
/// - `123n` / `0xFFn` → exact [`ScalarType::JsBigInt`], parsed to
///   the host `i128` envelope (beyond it: loud refusal, the solver
///   model is unbounded but concrete literals must be readable);
/// - plain integer literals → [`ScalarType::JsSafeInt`] only when
///   the denoted integer is within `±(2^53-1)`. A literal outside
///   that range has already been rounded to a double by the JS
///   parser at runtime (e.g. `9007199254740993` denotes
///   `9007199254740992`), so accepting its text would prove a
///   statement about a value the program never had;
/// - fractional/exponent forms (`1.5`, `1e3`) are refused: they
///   denote general doubles, not the exact fragment.
fn parse_number_literal(text: &str) -> Result<(i128, ScalarType), String> {
    let cleaned: String = text.chars().filter(|c| *c != '_').collect();
    let (digits, is_bigint) = match cleaned.strip_suffix('n') {
        Some(rest) => (rest, true),
        None => (cleaned.as_str(), false),
    };
    let lower = digits.to_ascii_lowercase();
    let (radix, body) = if let Some(hex) = lower.strip_prefix("0x") {
        (16, hex)
    } else if let Some(oct) = lower.strip_prefix("0o") {
        (8, oct)
    } else if let Some(bin) = lower.strip_prefix("0b") {
        (2, bin)
    } else {
        (10, lower.as_str())
    };
    if radix == 10 && body.chars().any(|c| c == '.' || c == 'e') {
        return Err(format!(
            "numeric literal `{text}` is a fractional/exponent double: general \
             `number` values are outside the exact fragment (only integer \
             literals in [-(2^53-1), 2^53-1] are modelled)"
        ));
    }
    if body.is_empty() || !body.chars().all(|c| c.is_digit(radix)) {
        return Err(format!(
            "numeric literal `{text}` is not a plain integer literal the profile \
             can read exactly"
        ));
    }
    let value = i128::from_str_radix(body, radix)
        .map_err(|_| format!("numeric literal `{text}` exceeds the host i128 reading envelope"))?;
    if is_bigint {
        Ok((value, ScalarType::JsBigInt))
    } else if (-JS_SAFE_INT_BOUND..=JS_SAFE_INT_BOUND).contains(&value) {
        Ok((value, ScalarType::JsSafeInt))
    } else {
        Err(format!(
            "numeric literal `{text}` is outside the safe-integer range \
             [-(2^53-1), 2^53-1]: as a JS `number` it denotes the nearest \
             rounded double, not the written integer, so the exact model \
             must not claim it (write a `bigint` literal instead)"
        ))
    }
}

/// Whether every path through `stmts` ends in `Return` (mirrors
/// the Python frontend's exit check over the shared IR).
fn stmts_always_exit(stmts: &[IrStmt]) -> bool {
    // A sequence exits iff its last statement exits (statements
    // before it are straight-line in this IR except nested ifs,
    // which are handled by the recursive case below).
    match stmts.last() {
        Some(IrStmt::Return(_)) => true,
        Some(IrStmt::If { then, else_, .. }) => {
            !else_.is_empty() && stmts_always_exit(then) && stmts_always_exit(else_)
        }
        _ => false,
    }
}
