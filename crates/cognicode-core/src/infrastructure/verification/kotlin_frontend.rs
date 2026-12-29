//! Kotlin scalar frontend (AFV-13): Kotlin source -> typed body.
//!
//! A pure-Rust source frontend over the certified `kotlin-scalar-v1`
//! fragment: pure free functions and `object`/`class` members over
//! `Int`/`Long`/`Boolean` (nullable only under a null check, elvis
//! or smart-cast narrowing), `+ - *`, comparisons, `&&`/`||`/`!`,
//! unary `-`, `if` and `when` branches, and `toInt()`/`toLong()`
//! conversions. It lowers into the same typed-body IR as the Rust
//! (AFV-01) and Go (AFV-12) frontends, so the same contract checker,
//! refinements and BMC engine decide Kotlin bodies. No JVM bridge is
//! executed here or by any consumer of the report: `kotlinc` is a
//! conformance oracle in tests only, and the K2/FIR analysis API is
//! the documented candidate for a future compiler-grade frontend
//! (see `docs/verification/afv13-kotlin-profile.md`).
//!
//! Identity: the symbol is the fully qualified name
//! `<package>.<function>` or `<package>.<Type>.<member>`, resolved
//! against one module snapshot (the `.kt` sources plus an optional
//! `cognicode.kotlin.json` module configuration naming the compiler
//! version, JVM target and classpath). A configuration pinning a
//! compiler version other than [`KOTLIN_VERSION_PIN`] is stale and
//! refused. Snapshot file digests travel in the translation
//! metadata so a changed snapshot cannot reuse a prior identity.
//!
//! Semantics vs native Kotlin (declared subset): JVM `Int`/`Long`
//! arithmetic wraps silently; the shared IR's checked operations
//! carry per-path overflow-freedom guards, so the model is exact on
//! the non-overflowing subset and wrapping executions are outside
//! the modelled paths (the report's `overflow_model` says so).
//! Narrowing `Long.toInt()` keeps only value-preserving inputs
//! under the same guard encoding as the Go profile. Nullable uses
//! without a narrowing check, `!!` outside a narrowed context,
//! `throw`, calls, loops, division and every other unmodelled
//! construct are gaps: [`ProviderError::Unsupported`] with the
//! construct named, no body, hence no report and no coverage
//! elevation. CogniCode type references (graph symbols) are never
//! mistaken for these semantic bodies: this frontend only accepts
//! bodies it can lower completely.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::domain::verification::port::{ProviderError, SourceFile, TypedBodyProvider};
use crate::domain::verification::profile::{
    KOTLIN_DEFAULT_JVM_TARGET, KOTLIN_PROFILE_ID, KOTLIN_VERSION_PIN,
};
use crate::domain::verification::sha256_hex;
use crate::domain::verification::types::{
    BinOpKind, Expr, ScalarParam, ScalarType, SourceSpan, Stmt, TypedBody,
};

/// Module configuration of a Kotlin snapshot, from an explicit
/// builder value and/or a `cognicode.kotlin.json` source file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KotlinModuleConfig {
    /// Module name, when the configuration names one.
    pub module: Option<String>,
    /// Compiler version pin (`kotlinc` version, e.g. `2.2.21`).
    pub compiler_version: Option<String>,
    /// JVM target (e.g. `17`).
    pub jvm_target: Option<String>,
    /// Classpath entries the snapshot was built against.
    pub classpath: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ModuleConfigFile {
    #[serde(default)]
    module: Option<String>,
    #[serde(rename = "kotlinVersion", default)]
    compiler_version: Option<String>,
    #[serde(rename = "jvmTarget", default)]
    jvm_target: Option<String>,
    #[serde(default)]
    classpath: Vec<String>,
}

/// Provenance of one Kotlin lowering, beyond what the typed body carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KotlinTranslationMeta {
    /// Fully qualified symbol (`<package>.<member>`).
    pub symbol: String,
    /// Module name from the effective configuration, if any.
    pub module: Option<String>,
    /// Package of the resolved function.
    pub package: String,
    /// Member name within its package/type.
    pub function: String,
    /// Effective compiler version pin (validated against the profile).
    pub compiler_version: String,
    /// Effective JVM target.
    pub jvm_target: String,
    /// Effective classpath entries.
    pub classpath: Vec<String>,
    /// Snapshot `.kt` files (snapshot-relative) with SHA-256 digests.
    pub files: Vec<(String, String)>,
    /// Narrowing conversions lowered under the value-preserving guard.
    pub guarded_conversions: usize,
    /// Nullable parameters, each modelled with a `<name>_is_null` flag.
    pub nullable_params: Vec<String>,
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

/// SHA-256 identity of a snapshot's `.kt` sources, in path order.
#[must_use]
pub fn kotlin_snapshot_digests(sources: &[SourceFile]) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = sources
        .iter()
        .filter(|s| s.path.ends_with(".kt"))
        .map(|s| (s.path.clone(), sha256_hex(&s.text)))
        .collect();
    files.sort();
    files
}

// ---------------------------------------------------------------------
// Lexer: tokens carry byte offsets (for the body digest) and spans.
// ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Int(String),
    Float(String),
    Str,
    Chr,
    Sym(String),
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    tok: Tok,
    line: u32,
    col: u32,
    start: usize,
    end: usize,
}

impl Token {
    fn span(&self, file: &str) -> SourceSpan {
        SourceSpan {
            file: file.to_string(),
            start_line: self.line,
            start_column: self.col,
            end_line: self.line,
            end_column: self.col,
        }
    }
    fn is_sym(&self, s: &str) -> bool {
        matches!(&self.tok, Tok::Sym(x) if x == s)
    }
    fn is_ident(&self, s: &str) -> bool {
        matches!(&self.tok, Tok::Ident(x) if x == s)
    }
    fn ident(&self) -> Option<&str> {
        match &self.tok {
            Tok::Ident(x) => Some(x),
            _ => None,
        }
    }
}

const MULTI_SYMS: [&str; 12] = [
    "->", "==", "!=", "<=", ">=", "&&", "||", "?.", "..", "!!", "?:", "::",
];

fn lex(file: &str, text: &str) -> Result<Vec<Token>, ProviderError> {
    let bytes = text.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0usize;
    let (mut line, mut col) = (1u32, 1u32);
    let adv = |i: &mut usize, line: &mut u32, col: &mut u32| {
        if *i < bytes.len() {
            if bytes[*i] == b'\n' {
                *line += 1;
                *col = 1;
            } else {
                *col += 1;
            }
            *i += 1;
        }
    };
    while i < bytes.len() {
        let b = bytes[i];
        if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
            adv(&mut i, &mut line, &mut col);
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                adv(&mut i, &mut line, &mut col);
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let (mut depth, mut closed) = (1i32, false);
            adv(&mut i, &mut line, &mut col);
            adv(&mut i, &mut line, &mut col);
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    adv(&mut i, &mut line, &mut col);
                    adv(&mut i, &mut line, &mut col);
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    closed = depth == 0;
                    adv(&mut i, &mut line, &mut col);
                    adv(&mut i, &mut line, &mut col);
                } else {
                    adv(&mut i, &mut line, &mut col);
                }
            }
            if !closed {
                return Err(ProviderError::Parse {
                    file: file.to_string(),
                    message: "unterminated block comment".to_string(),
                });
            }
            continue;
        }
        let (start, sline, scol) = (i, line, col);
        let push = |toks: &mut Vec<Token>, tok: Tok, i: usize| {
            toks.push(Token {
                tok,
                line: sline,
                col: scol,
                start,
                end: i,
            });
        };
        if b == b'"' {
            // String (incl. templates): one token; the parser refuses it.
            if bytes.get(i..i + 3) == Some(b"\"\"\"") {
                adv(&mut i, &mut line, &mut col);
                adv(&mut i, &mut line, &mut col);
                adv(&mut i, &mut line, &mut col);
                while i < bytes.len() && bytes.get(i..i + 3) != Some(b"\"\"\"") {
                    adv(&mut i, &mut line, &mut col);
                }
                for _ in 0..3 {
                    adv(&mut i, &mut line, &mut col);
                }
            } else {
                adv(&mut i, &mut line, &mut col);
                while i < bytes.len() && bytes[i] != b'"' && bytes[i] != b'\n' {
                    if bytes[i] == b'\\' {
                        adv(&mut i, &mut line, &mut col);
                    }
                    adv(&mut i, &mut line, &mut col);
                }
                adv(&mut i, &mut line, &mut col);
            }
            push(&mut toks, Tok::Str, i);
            continue;
        }
        if b == b'\'' {
            adv(&mut i, &mut line, &mut col);
            while i < bytes.len() && bytes[i] != b'\'' && bytes[i] != b'\n' {
                if bytes[i] == b'\\' {
                    adv(&mut i, &mut line, &mut col);
                }
                adv(&mut i, &mut line, &mut col);
            }
            adv(&mut i, &mut line, &mut col);
            push(&mut toks, Tok::Chr, i);
            continue;
        }
        if b.is_ascii_digit() {
            if b == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X')) {
                adv(&mut i, &mut line, &mut col);
                adv(&mut i, &mut line, &mut col);
                while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    adv(&mut i, &mut line, &mut col);
                }
                if bytes.get(i) == Some(&b'L') {
                    adv(&mut i, &mut line, &mut col);
                }
                push(&mut toks, Tok::Int(text[start..i].to_string()), i);
                continue;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                adv(&mut i, &mut line, &mut col);
            }
            let is_float =
                bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit());
            if is_float {
                adv(&mut i, &mut line, &mut col);
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    adv(&mut i, &mut line, &mut col);
                }
                push(&mut toks, Tok::Float(text[start..i].to_string()), i);
                continue;
            }
            if bytes.get(i) == Some(&b'L') {
                adv(&mut i, &mut line, &mut col);
            }
            push(&mut toks, Tok::Int(text[start..i].to_string()), i);
            continue;
        }
        if b == b'`' {
            adv(&mut i, &mut line, &mut col);
            let name_start = i;
            while i < bytes.len() && bytes[i] != b'`' && bytes[i] != b'\n' {
                adv(&mut i, &mut line, &mut col);
            }
            let name = text[name_start..i].to_string();
            adv(&mut i, &mut line, &mut col);
            push(&mut toks, Tok::Ident(name), i);
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                adv(&mut i, &mut line, &mut col);
            }
            push(&mut toks, Tok::Ident(text[start..i].to_string()), i);
            continue;
        }
        let rest = &text[i..];
        if let Some(sym) = MULTI_SYMS.iter().find(|s| rest.starts_with(**s)) {
            for _ in 0..sym.len() {
                adv(&mut i, &mut line, &mut col);
            }
            push(&mut toks, Tok::Sym((*sym).to_string()), i);
            continue;
        }
        adv(&mut i, &mut line, &mut col);
        push(&mut toks, Tok::Sym((b as char).to_string()), i);
    }
    toks.push(Token {
        tok: Tok::Eof,
        line,
        col,
        start: i,
        end: i,
    });
    Ok(toks)
}

// ---------------------------------------------------------------------
// Lowering context: variables, nullability, narrowing.
// ---------------------------------------------------------------------

/// One lowered expression with its scalar type and nullability facts.
/// `narrow_true`/`narrow_false` name nullable variables known
/// non-null when this (boolean) expression is true/false — the
/// smart-cast facts `if`/`&&`/`||` narrowing relies on.
#[derive(Debug, Clone)]
struct LExpr {
    expr: Expr,
    ty: ScalarType,
    nullable: bool,
    null_lit: bool,
    var: Option<String>,
    narrow_true: BTreeSet<String>,
    narrow_false: BTreeSet<String>,
}

impl LExpr {
    fn plain(expr: Expr, ty: ScalarType) -> Self {
        Self {
            expr,
            ty,
            nullable: false,
            null_lit: false,
            var: None,
            narrow_true: BTreeSet::new(),
            narrow_false: BTreeSet::new(),
        }
    }
    fn bool_expr(expr: Expr) -> Self {
        Self::plain(expr, ScalarType::Bool)
    }
}

#[derive(Debug, Clone)]
struct VarInfo {
    ty: ScalarType,
    nullable: bool,
    null_flag: Option<String>,
    mutable: bool,
}

/// Lowering state for one function body.
#[derive(Debug)]
struct FnCtx {
    vars: BTreeMap<String, VarInfo>,
    /// Locals of an expression block, substituted into later reads.
    subst: BTreeMap<String, LExpr>,
    guarded_conversions: usize,
    discards: usize,
    returns: Vec<ScalarType>,
}

impl FnCtx {
    fn new() -> Self {
        Self {
            vars: BTreeMap::new(),
            subst: BTreeMap::new(),
            guarded_conversions: 0,
            discards: 0,
            returns: Vec::new(),
        }
    }
}

/// One function declaration lowered from a file.
#[derive(Debug)]
struct RawFn {
    fq_name: String,
    package: String,
    member: String,
    file: String,
    span: SourceSpan,
    byte_range: (usize, usize),
    params: Vec<ScalarParam>,
    self_fields: Vec<ScalarParam>,
    return_type: ScalarType,
    body: Vec<Stmt>,
    guarded_conversions: usize,
    nullable_params: Vec<String>,
}

type PResult<T> = Result<T, ProviderError>;

/// Functions lowered from one declaration scope, plus the gaps
/// attributed to the declarations that could not be lowered.
type ParseOutcome = PResult<(Vec<RawFn>, Vec<(String, ProviderError)>)>;

struct Parser<'a> {
    file: &'a str,
    toks: Vec<Token>,
    pos: usize,
}

const MODIFIERS: [&str; 12] = [
    "public",
    "private",
    "internal",
    "protected",
    "open",
    "final",
    "abstract",
    "override",
    "inline",
    "tailrec",
    "operator",
    "external",
];

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }
    fn peek_at(&self, n: usize) -> &Token {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)]
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos.min(self.toks.len() - 1)].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn at_eof(&self) -> bool {
        matches!(self.peek().tok, Tok::Eof)
    }
    fn at_sym(&self, s: &str) -> bool {
        self.peek().is_sym(s)
    }
    fn at_ident(&self, s: &str) -> bool {
        self.peek().is_ident(s)
    }
    fn eat_sym_mut(&mut self, s: &str) -> bool {
        if self.at_sym(s) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn eat_ident_mut(&mut self, s: &str) -> bool {
        if self.at_ident(s) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn unsupported_at(&self, tok: &Token, construct: impl Into<String>) -> ProviderError {
        unsupported(self.file, Some(tok.span(self.file)), construct)
    }
    fn parse_err(&self, tok: &Token, message: impl Into<String>) -> ProviderError {
        ProviderError::Parse {
            file: self.file.to_string(),
            message: format!("{}:{}: {}", tok.line, tok.col, message.into()),
        }
    }
    fn expect_sym(&mut self, s: &str) -> PResult<Token> {
        if self.at_sym(s) {
            Ok(self.bump())
        } else {
            let t = self.peek().clone();
            Err(self.parse_err(&t, format!("expected `{s}`")))
        }
    }
    fn expect_ident(&mut self) -> PResult<(Token, String)> {
        let t = self.peek().clone();
        match t.ident() {
            Some(name) => {
                let name = name.to_string();
                self.bump();
                Ok((t, name))
            }
            None => Err(self.parse_err(&t, "expected an identifier")),
        }
    }
    fn skip_balanced(&mut self, open: &str, close: &str) -> PResult<()> {
        self.expect_sym(open)?;
        let mut depth = 1i32;
        while depth > 0 {
            if self.at_eof() {
                return Err(self.parse_err(self.peek(), "unterminated block"));
            }
            let t = self.bump();
            if t.is_sym(open) {
                depth += 1;
            } else if t.is_sym(close) {
                depth -= 1;
            }
        }
        Ok(())
    }
    /// Skip annotations and modifiers. Returns a named gap construct
    /// when a modifier outside the fragment (`suspend`, `data`, ...)
    /// is present; the caller decides how loudly to refuse.
    fn skip_modifiers(&mut self) -> Option<String> {
        let mut flagged: Option<String> = None;
        loop {
            if self.eat_sym_mut("@") {
                let _ = self.expect_ident();
                while self.eat_sym_mut(".") {
                    let _ = self.expect_ident();
                }
                if self.at_sym("(") {
                    let _ = self.skip_balanced("(", ")");
                }
                continue;
            }
            if let Some(name) = self.peek().ident().map(str::to_string) {
                if MODIFIERS.contains(&name.as_str()) {
                    self.bump();
                    continue;
                }
                if matches!(name.as_str(), "suspend" | "data" | "sealed" | "value") {
                    flagged = Some(format!(
                        "`{name}` declarations are outside the certified fragment"
                    ));
                    self.bump();
                    continue;
                }
            }
            break;
        }
        flagged
    }
    fn parse_qualname(&mut self) -> PResult<Vec<String>> {
        let (_, first) = self.expect_ident()?;
        let mut parts = vec![first];
        while self.eat_sym_mut(".") {
            let (_, part) = self.expect_ident()?;
            parts.push(part);
        }
        Ok(parts)
    }
    /// Kotlin type -> (scalar type, nullable). Non-scalar types are gaps.
    fn parse_type(&mut self) -> PResult<(ScalarType, bool)> {
        let tok = self.peek().clone();
        if self.at_sym("(") {
            return Err(self.unsupported_at(&tok, "function types are outside the fragment"));
        }
        let parts = self.parse_qualname()?;
        let nullable = self.eat_sym_mut("?");
        if self.at_sym("<") {
            return Err(self.unsupported_at(
                &tok,
                format!(
                    "generic type `{}` is outside the certified fragment",
                    parts.join(".")
                ),
            ));
        }
        let last = parts.last().cloned().unwrap_or_default();
        let ty = match last.as_str() {
            "Int" => ScalarType::I32,
            "Long" => ScalarType::I64,
            "Boolean" => ScalarType::Bool,
            other => {
                return Err(self.unsupported_at(
                    &tok,
                    format!("type `{other}` is outside the kotlin-scalar-v1 fragment"),
                ));
            }
        };
        Ok((ty, nullable))
    }
}

// ---------------------------------------------------------------------
// Expression lowering.
// ---------------------------------------------------------------------

fn is_int_ty(ty: &ScalarType) -> bool {
    matches!(ty, ScalarType::I32 | ScalarType::I64)
}

fn parse_int_literal(raw: &str) -> Option<(i128, ScalarType)> {
    let (digits, long) = match raw.strip_suffix('L') {
        Some(d) => (d, true),
        None => (raw, false),
    };
    let cleaned: String = digits.chars().filter(|c| *c != '_').collect();
    let value: i128 = if let Some(hex) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        i128::from_str_radix(hex, 16).ok()?
    } else {
        cleaned.parse().ok()?
    };
    if !(i64::MIN as i128..=i64::MAX as i128).contains(&value) {
        return None;
    }
    let ty = if long || value < i32::MIN as i128 || value > i32::MAX as i128 {
        ScalarType::I64
    } else {
        ScalarType::I32
    };
    Some((value, ty))
}

impl<'a> Parser<'a> {
    fn require_non_null(
        &self,
        ctx: &FnCtx,
        le: &LExpr,
        narrowed: &BTreeSet<String>,
        tok: &Token,
    ) -> PResult<Expr> {
        if le.null_lit {
            return Err(self.unsupported_at(
                tok,
                "null used where a non-null scalar is required (NPE path unmodelled)",
            ));
        }
        if !le.nullable {
            return Ok(le.expr.clone());
        }
        match &le.var {
            Some(name) if narrowed.contains(name) => {
                let _ = ctx;
                Ok(Expr::Var(name.clone()))
            }
            Some(name) => Err(self.unsupported_at(
                tok,
                format!(
                    "nullable value `{name}` used without a null check (would throw NPE); narrowing or elvis required"
                ),
            )),
            None => Err(self.unsupported_at(
                tok,
                "nullable expression used without a null check (would throw NPE)",
            )),
        }
    }
    fn require_bool(
        &self,
        ctx: &FnCtx,
        le: &LExpr,
        narrowed: &BTreeSet<String>,
        tok: &Token,
    ) -> PResult<Expr> {
        let e = self.require_non_null(ctx, le, narrowed, tok)?;
        if le.ty != ScalarType::Bool {
            return Err(self.unsupported_at(
                tok,
                format!("expected Boolean condition, found {}", le.ty.name()),
            ));
        }
        Ok(e)
    }
    fn arith(
        &self,
        ctx: &FnCtx,
        op: BinOpKind,
        lhs: &LExpr,
        rhs: &LExpr,
        narrowed: &BTreeSet<String>,
        tok: &Token,
    ) -> PResult<LExpr> {
        let l = self.require_non_null(ctx, lhs, narrowed, tok)?;
        let r = self.require_non_null(ctx, rhs, narrowed, tok)?;
        if !is_int_ty(&lhs.ty) || lhs.ty != rhs.ty {
            return Err(self.unsupported_at(
                tok,
                format!(
                    "arithmetic operands must share Int/Long type (found {} and {}); explicit toInt()/toLong() required",
                    lhs.ty.name(),
                    rhs.ty.name()
                ),
            ));
        }
        Ok(LExpr::plain(
            Expr::bin(op, l, r, Some(lhs.ty.clone())),
            lhs.ty.clone(),
        ))
    }
    fn with_narrowed(base: &BTreeSet<String>, extra: &BTreeSet<String>) -> BTreeSet<String> {
        base.union(extra).cloned().collect()
    }

    fn parse_expr(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        self.parse_elvis(ctx, narrowed)
    }

    fn parse_elvis(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let lhs = self.parse_or(ctx, narrowed)?;
        if !self.at_sym("?:") {
            return Ok(lhs);
        }
        let tok = self.bump();
        let rhs = self.parse_elvis(ctx, narrowed)?;
        if lhs.null_lit {
            return Ok(rhs);
        }
        let Some(name) = &lhs.var else {
            return Err(self.unsupported_at(
                &tok,
                "elvis `?:` on a non-variable nullable is outside the fragment",
            ));
        };
        if narrowed.contains(name) {
            let mut out = lhs;
            out.nullable = false;
            return Ok(out);
        }
        let info = ctx.vars.get(name).cloned();
        let Some(info) = info.filter(|i| i.nullable) else {
            return Err(self.unsupported_at(
                &tok,
                "elvis `?:` on a non-nullable value is outside the fragment",
            ));
        };
        let flag = info.null_flag.clone().unwrap_or_default();
        let r = self.require_non_null(ctx, &rhs, narrowed, &tok)?;
        if rhs.ty != info.ty {
            return Err(self.unsupported_at(
                &tok,
                format!(
                    "elvis branches must share a type (found {} and {})",
                    info.ty.name(),
                    rhs.ty.name()
                ),
            ));
        }
        Ok(LExpr::plain(
            Expr::If {
                cond: Box::new(Expr::Var(flag)),
                then: Box::new(r),
                else_: Box::new(Expr::Var(name.clone())),
            },
            info.ty,
        ))
    }

    fn parse_or(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let mut lhs = self.parse_and(ctx, narrowed)?;
        while self.at_sym("||") {
            let tok = self.bump();
            let rhs_narrowed = Self::with_narrowed(narrowed, &lhs.narrow_false);
            let rhs = self.parse_and(ctx, &rhs_narrowed)?;
            let l = self.require_bool(ctx, &lhs, narrowed, &tok)?;
            let r = self.require_bool(ctx, &rhs, &rhs_narrowed, &tok)?;
            let mut narrow_false = lhs.narrow_false.clone();
            narrow_false.extend(rhs.narrow_false.iter().cloned());
            lhs = LExpr {
                expr: Expr::bin(BinOpKind::Or, l, r, None),
                ty: ScalarType::Bool,
                nullable: false,
                null_lit: false,
                var: None,
                narrow_true: BTreeSet::new(),
                narrow_false,
            };
        }
        Ok(lhs)
    }

    fn parse_and(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let mut lhs = self.parse_equality(ctx, narrowed)?;
        while self.at_sym("&&") {
            let tok = self.bump();
            let rhs_narrowed = Self::with_narrowed(narrowed, &lhs.narrow_true);
            let rhs = self.parse_equality(ctx, &rhs_narrowed)?;
            let l = self.require_bool(ctx, &lhs, narrowed, &tok)?;
            let r = self.require_bool(ctx, &rhs, &rhs_narrowed, &tok)?;
            let mut narrow_true = lhs.narrow_true.clone();
            narrow_true.extend(rhs.narrow_true.iter().cloned());
            lhs = LExpr {
                expr: Expr::bin(BinOpKind::And, l, r, None),
                ty: ScalarType::Bool,
                nullable: false,
                null_lit: false,
                var: None,
                narrow_true,
                narrow_false: BTreeSet::new(),
            };
        }
        Ok(lhs)
    }

    /// `x == null` / `x != null` against a nullable variable.
    fn null_comparison(
        &self,
        ctx: &FnCtx,
        lhs: &LExpr,
        rhs: &LExpr,
        negate: bool,
        tok: &Token,
    ) -> PResult<Option<LExpr>> {
        let (var_side, other) = if rhs.null_lit {
            (lhs, rhs)
        } else if lhs.null_lit {
            (rhs, lhs)
        } else {
            return Ok(None);
        };
        let _ = other;
        let Some(name) = &var_side.var else {
            return Err(self.unsupported_at(
                tok,
                "null comparison against a non-variable is outside the fragment",
            ));
        };
        let info = ctx.vars.get(name).cloned();
        match info {
            Some(info) if info.nullable => {
                let flag = Expr::Var(info.null_flag.clone().unwrap_or_default());
                let (expr, narrow_true, narrow_false) = if negate {
                    (
                        Expr::Not(Box::new(flag)),
                        BTreeSet::from([name.clone()]),
                        BTreeSet::new(),
                    )
                } else {
                    (flag, BTreeSet::new(), BTreeSet::from([name.clone()]))
                };
                Ok(Some(LExpr {
                    expr,
                    ty: ScalarType::Bool,
                    nullable: false,
                    null_lit: false,
                    var: None,
                    narrow_true,
                    narrow_false,
                }))
            }
            _ => {
                // Non-nullable compared to null: a compile-time constant in Kotlin.
                Ok(Some(LExpr::bool_expr(Expr::Bool(negate))))
            }
        }
    }

    fn parse_equality(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let mut lhs = self.parse_comparison(ctx, narrowed)?;
        while self.at_sym("==") || self.at_sym("!=") {
            let tok = self.bump();
            let negate = matches!(&tok.tok, Tok::Sym(s) if s == "!=");
            let rhs = self.parse_comparison(ctx, narrowed)?;
            if let Some(cmp) = self.null_comparison(ctx, &lhs, &rhs, negate, &tok)? {
                lhs = cmp;
                continue;
            }
            let l = self.require_non_null(ctx, &lhs, narrowed, &tok)?;
            let r = self.require_non_null(ctx, &rhs, narrowed, &tok)?;
            if lhs.ty != rhs.ty {
                return Err(self.unsupported_at(
                    &tok,
                    format!(
                        "equality operands must share a type (found {} and {})",
                        lhs.ty.name(),
                        rhs.ty.name()
                    ),
                ));
            }
            lhs = LExpr::bool_expr(Expr::bin(
                if negate { BinOpKind::Ne } else { BinOpKind::Eq },
                l,
                r,
                None,
            ));
        }
        Ok(lhs)
    }

    fn parse_comparison(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let mut lhs = self.parse_additive(ctx, narrowed)?;
        loop {
            let tok = self.peek().clone();
            let op = match &tok.tok {
                Tok::Sym(s) if ["<", "<=", ">", ">="].contains(&s.as_str()) => Some(s.clone()),
                _ => None,
            };
            if let Some(op) = op {
                self.bump();
                let rhs = self.parse_additive(ctx, narrowed)?;
                let l = self.require_non_null(ctx, &lhs, narrowed, &tok)?;
                let r = self.require_non_null(ctx, &rhs, narrowed, &tok)?;
                if !is_int_ty(&lhs.ty) || lhs.ty != rhs.ty {
                    return Err(self.unsupported_at(
                        &tok,
                        format!(
                            "comparison operands must share Int/Long type (found {} and {})",
                            lhs.ty.name(),
                            rhs.ty.name()
                        ),
                    ));
                }
                let kind = match op.as_str() {
                    "<" => BinOpKind::Lt,
                    "<=" => BinOpKind::Le,
                    ">" => BinOpKind::Gt,
                    _ => BinOpKind::Ge,
                };
                lhs = LExpr::bool_expr(Expr::bin(kind, l, r, None));
                continue;
            }
            // `x in a..b` / `x !in a..b` range membership.
            let negate = self.at_sym("!") && self.peek_at(1).is_ident("in");
            if self.at_ident("in") || negate {
                let tok2 = self.bump();
                if negate {
                    self.bump();
                }
                let lo = self.parse_additive(ctx, narrowed)?;
                self.expect_sym("..")?;
                let hi = self.parse_additive(ctx, narrowed)?;
                let subj = self.require_non_null(ctx, &lhs, narrowed, &tok2)?;
                let l = self.require_non_null(ctx, &lo, narrowed, &tok2)?;
                let h = self.require_non_null(ctx, &hi, narrowed, &tok2)?;
                if !is_int_ty(&lhs.ty) || lhs.ty != lo.ty || lhs.ty != hi.ty {
                    return Err(self.unsupported_at(
                        &tok2,
                        "range membership operands must share Int/Long type",
                    ));
                }
                let inside = Expr::bin(
                    BinOpKind::And,
                    Expr::bin(BinOpKind::Ge, subj.clone(), l, None),
                    Expr::bin(BinOpKind::Le, subj, h, None),
                    None,
                );
                lhs = LExpr::bool_expr(if negate {
                    Expr::Not(Box::new(inside))
                } else {
                    inside
                });
                continue;
            }
            break;
        }
        Ok(lhs)
    }

    fn parse_additive(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let mut lhs = self.parse_multiplicative(ctx, narrowed)?;
        while self.at_sym("+") || self.at_sym("-") {
            let tok = self.bump();
            let op = if tok.is_sym("+") {
                BinOpKind::Add
            } else {
                BinOpKind::Sub
            };
            let rhs = self.parse_multiplicative(ctx, narrowed)?;
            lhs = self.arith(ctx, op, &lhs, &rhs, narrowed, &tok)?;
        }
        Ok(lhs)
    }

    fn parse_multiplicative(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
    ) -> PResult<LExpr> {
        let mut lhs = self.parse_unary(ctx, narrowed)?;
        loop {
            if self.at_sym("*") {
                let tok = self.bump();
                let rhs = self.parse_unary(ctx, narrowed)?;
                lhs = self.arith(ctx, BinOpKind::Mul, &lhs, &rhs, narrowed, &tok)?;
            } else if self.at_sym("/") || self.at_sym("%") {
                let tok = self.peek().clone();
                return Err(self.unsupported_at(
                    &tok,
                    "division/remainder is outside the certified fragment (zero and overflow semantics unmodelled)",
                ));
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        if self.at_sym("-") {
            let tok = self.bump();
            let inner = self.parse_unary(ctx, narrowed)?;
            let e = self.require_non_null(ctx, &inner, narrowed, &tok)?;
            if !is_int_ty(&inner.ty) {
                return Err(self.unsupported_at(
                    &tok,
                    format!("unary `-` requires Int/Long, found {}", inner.ty.name()),
                ));
            }
            return Ok(LExpr::plain(Expr::Neg(Box::new(e)), inner.ty.clone()));
        }
        if self.at_sym("!") && !self.peek_at(1).is_sym("=") {
            let tok = self.bump();
            let inner = self.parse_unary(ctx, narrowed)?;
            let e = self.require_bool(ctx, &inner, narrowed, &tok)?;
            return Ok(LExpr::bool_expr(Expr::Not(Box::new(e))));
        }
        if self.at_sym("+") {
            self.bump();
            return self.parse_unary(ctx, narrowed);
        }
        self.parse_postfix(ctx, narrowed)
    }

    fn parse_postfix(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let mut le = self.parse_primary(ctx, narrowed)?;
        loop {
            let tok = self.peek().clone();
            if self.at_sym("!!") {
                self.bump();
                match (&le.var, le.nullable) {
                    (Some(name), true) if narrowed.contains(name) => {
                        le = LExpr::plain(Expr::Var(name.clone()), le.ty.clone());
                    }
                    _ => return Err(self.unsupported_at(
                        &tok,
                        "non-null assertion `!!` outside a narrowed context (NPE path unmodelled)",
                    )),
                }
            } else if self.at_sym("?.") {
                return Err(self.unsupported_at(
                    &tok,
                    "safe call `?.` is outside the certified fragment; use a null check or elvis",
                ));
            } else if self.at_sym(".") {
                self.bump();
                let (mtok, member) = self.expect_ident()?;
                if (member == "toInt" || member == "toLong") && self.at_sym("(") {
                    self.bump();
                    self.expect_sym(")")?;
                    le = self.conversion(ctx, &le, &member, narrowed, &mtok)?;
                } else {
                    return Err(self.unsupported_at(
                        &mtok,
                        format!(
                            "member access `.{member}` is outside the certified fragment (no calls or fields in this fragment)"
                        ),
                    ));
                }
            } else if self.at_sym("(") {
                return Err(self.unsupported_at(
                    &tok,
                    "function calls are outside the certified fragment (no summaries in this fragment)",
                ));
            } else if self.at_sym("[") {
                return Err(self.unsupported_at(&tok, "indexing is outside the certified fragment"));
            } else if self.at_sym("::") {
                return Err(self.unsupported_at(
                    &tok,
                    "callable references `::` are outside the certified fragment",
                ));
            } else {
                break;
            }
        }
        Ok(le)
    }

    fn conversion(
        &self,
        ctx: &mut FnCtx,
        le: &LExpr,
        member: &str,
        narrowed: &BTreeSet<String>,
        tok: &Token,
    ) -> PResult<LExpr> {
        let base = self.require_non_null(ctx, le, narrowed, tok)?;
        if !is_int_ty(&le.ty) {
            return Err(self.unsupported_at(
                tok,
                format!("{member}() requires Int/Long, found {}", le.ty.name()),
            ));
        }
        let target = if member == "toInt" {
            ScalarType::I32
        } else {
            ScalarType::I64
        };
        if le.ty == ScalarType::I64 && target == ScalarType::I32 {
            // Narrowing: guarded encoding at the target width (as AFV-12):
            // `x + 0` checked at I32 admits exactly value-preserving inputs.
            ctx.guarded_conversions += 1;
            return Ok(LExpr::plain(
                Expr::bin(BinOpKind::Add, base, Expr::Int(0), Some(ScalarType::I32)),
                ScalarType::I32,
            ));
        }
        Ok(LExpr::plain(base, target))
    }
}

impl<'a> Parser<'a> {
    fn parse_primary(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let tok = self.peek().clone();
        match &tok.tok {
            Tok::Int(raw) => {
                let raw = raw.clone();
                self.bump();
                match parse_int_literal(&raw) {
                    Some((value, ty)) => Ok(LExpr::plain(Expr::Int(value), ty)),
                    None => {
                        Err(self
                            .unsupported_at(&tok, format!("integer literal `{raw}` out of range")))
                    }
                }
            }
            Tok::Float(_) => Err(self.unsupported_at(
                &tok,
                "floating-point literals are outside the certified fragment",
            )),
            Tok::Str => Err(self.unsupported_at(
                &tok,
                "string literals/templates are outside the certified fragment",
            )),
            Tok::Chr => Err(self.unsupported_at(
                &tok,
                "character literals are outside the certified fragment",
            )),
            Tok::Sym(s) if s == "(" => {
                self.bump();
                let inner = self.parse_expr(ctx, narrowed)?;
                self.expect_sym(")")?;
                Ok(inner)
            }
            Tok::Sym(s) if s == "{" => self.parse_block_expr(ctx, narrowed),
            Tok::Ident(name) => {
                let name = name.clone();
                match name.as_str() {
                    "true" => {
                        self.bump();
                        Ok(LExpr::bool_expr(Expr::Bool(true)))
                    }
                    "false" => {
                        self.bump();
                        Ok(LExpr::bool_expr(Expr::Bool(false)))
                    }
                    "null" => {
                        self.bump();
                        Ok(LExpr {
                            expr: Expr::Int(0),
                            ty: ScalarType::I32,
                            nullable: true,
                            null_lit: true,
                            var: None,
                            narrow_true: BTreeSet::new(),
                            narrow_false: BTreeSet::new(),
                        })
                    }
                    "if" => self.parse_if_expr(ctx, narrowed),
                    "when" => {
                        let (le, _) = self.parse_when_common(ctx, narrowed, true)?;
                        match le {
                            Some(le) => Ok(le),
                            None => Err(self.unsupported_at(
                                &tok,
                                "when expression without branches is outside the fragment",
                            )),
                        }
                    }
                    "throw" => Err(self.unsupported_at(
                        &tok,
                        "exceptions (`throw`) are outside the certified fragment",
                    )),
                    "while" | "for" | "do" => Err(self.unsupported_at(
                        &tok,
                        format!("loops (`{name}`) are outside the certified fragment"),
                    )),
                    "try" => {
                        Err(self
                            .unsupported_at(&tok, "try/catch is outside the certified fragment"))
                    }
                    "return" | "break" | "continue" | "this" | "super" => Err(self.unsupported_at(
                        &tok,
                        format!("`{name}` is outside the certified fragment"),
                    )),
                    _ => {
                        self.bump();
                        if self.at_sym("(") {
                            return Err(self.unsupported_at(
                                &tok,
                                "function calls are outside the certified fragment (no summaries in this fragment)",
                            ));
                        }
                        if let Some(sub) = ctx.subst.get(&name).cloned() {
                            return Ok(sub);
                        }
                        match ctx.vars.get(&name).cloned() {
                            Some(info) => Ok(LExpr {
                                expr: Expr::Var(name.clone()),
                                ty: info.ty,
                                nullable: info.nullable,
                                null_lit: false,
                                var: Some(name),
                                narrow_true: BTreeSet::new(),
                                narrow_false: BTreeSet::new(),
                            }),
                            None => Err(self.unsupported_at(
                                &tok,
                                format!(
                                    "unresolved reference `{name}` outside the certified fragment (a CogniCode type reference is not a semantic body)"
                                ),
                            )),
                        }
                    }
                }
            }
            _ => Err(self.unsupported_at(&tok, "unexpected token outside the certified fragment")),
        }
    }

    fn parse_branch_expr(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
    ) -> PResult<LExpr> {
        if self.at_sym("{") {
            self.parse_block_expr(ctx, narrowed)
        } else {
            self.parse_expr(ctx, narrowed)
        }
    }

    fn parse_if_expr(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let tok = self.peek().clone();
        self.bump(); // if
        self.expect_sym("(")?;
        let cond = self.parse_expr(ctx, narrowed)?;
        self.expect_sym(")")?;
        let cond_expr = self.require_bool(ctx, &cond, narrowed, &tok)?;
        let then_narrowed = Self::with_narrowed(narrowed, &cond.narrow_true);
        let then_le = self.parse_branch_expr(ctx, &then_narrowed)?;
        if !self.eat_ident_mut("else") {
            return Err(
                self.unsupported_at(&tok, "if expression without else is outside the fragment")
            );
        }
        let else_narrowed = Self::with_narrowed(narrowed, &cond.narrow_false);
        let else_le = self.parse_branch_expr(ctx, &else_narrowed)?;
        let t = self.require_non_null(ctx, &then_le, &then_narrowed, &tok)?;
        let e = self.require_non_null(ctx, &else_le, &else_narrowed, &tok)?;
        if then_le.ty != else_le.ty {
            return Err(self.unsupported_at(
                &tok,
                format!(
                    "if branches must share a type (found {} and {})",
                    then_le.ty.name(),
                    else_le.ty.name()
                ),
            ));
        }
        Ok(LExpr::plain(
            Expr::If {
                cond: Box::new(cond_expr),
                then: Box::new(t),
                else_: Box::new(e),
            },
            then_le.ty.clone(),
        ))
    }

    /// Block used as an expression: local `val`/`var` definitions are
    /// substituted; the block value is a `return` or its final
    /// expression. Statements (`if`, assignments to outer variables)
    /// inside are named gaps.
    fn parse_block_expr(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<LExpr> {
        let tok = self.peek().clone();
        self.expect_sym("{")?;
        let saved_subst = ctx.subst.clone();
        let result = self.parse_block_expr_inner(ctx, narrowed, &tok);
        ctx.subst = saved_subst;
        result
    }

    fn parse_block_expr_inner(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
        tok: &Token,
    ) -> PResult<LExpr> {
        loop {
            while self.eat_sym_mut(";") {}
            if self.eat_sym_mut("}") {
                return Err(self.unsupported_at(
                    tok,
                    "empty block used as an expression is outside the fragment",
                ));
            }
            if self.at_ident("val") || self.at_ident("var") {
                self.parse_subst_decl(ctx, narrowed)?;
                continue;
            }
            if self.at_ident("return") {
                self.bump();
                let le = self.parse_expr(ctx, narrowed)?;
                self.expect_sym("}")?;
                let e = self.require_non_null(ctx, &le, narrowed, tok)?;
                return Ok(LExpr::plain(e, le.ty.clone()));
            }
            // Assignment to a block local updates its substitution.
            if let Some(name) = self.peek().ident().map(str::to_string)
                && (self.peek_at(1).is_sym("=")
                    || (self.peek_at(1).is_sym("+") && self.peek_at(2).is_sym("="))
                    || (self.peek_at(1).is_sym("-") && self.peek_at(2).is_sym("="))
                    || (self.peek_at(1).is_sym("*") && self.peek_at(2).is_sym("=")))
                && ctx.subst.contains_key(&name)
            {
                self.bump();
                let plain = self.eat_sym_mut("=");
                let op = if plain {
                    None
                } else {
                    let t = self.bump();
                    self.expect_sym("=")?;
                    Some(if t.is_sym("+") {
                        BinOpKind::Add
                    } else if t.is_sym("-") {
                        BinOpKind::Sub
                    } else {
                        BinOpKind::Mul
                    })
                };
                let rhs = self.parse_expr(ctx, narrowed)?;
                let cur = ctx
                    .subst
                    .get(&name)
                    .cloned()
                    .unwrap_or(LExpr::plain(Expr::Int(0), ScalarType::I32));
                let value = match op {
                    None => {
                        let e = self.require_non_null(ctx, &rhs, narrowed, tok)?;
                        LExpr::plain(e, rhs.ty.clone())
                    }
                    Some(op) => self.arith(ctx, op, &cur, &rhs, narrowed, tok)?,
                };
                if value.ty != cur.ty {
                    return Err(
                        self.unsupported_at(tok, "assignment changes the type of a block local")
                    );
                }
                ctx.subst.insert(name, value);
                continue;
            }
            let le = self.parse_expr(ctx, narrowed)?;
            if self.eat_sym_mut("}") {
                let e = self.require_non_null(ctx, &le, narrowed, tok)?;
                return Ok(LExpr::plain(e, le.ty.clone()));
            }
            return Err(self.unsupported_at(
                tok,
                "statements before the final expression of a block are outside the fragment",
            ));
        }
    }

    fn parse_subst_decl(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<()> {
        let tok = self.peek().clone();
        self.bump(); // val/var
        let (_, name) = self.expect_ident()?;
        let declared = if self.eat_sym_mut(":") {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect_sym("=")?;
        let le = self.parse_expr(ctx, narrowed)?;
        if le.nullable || le.null_lit {
            return Err(self.unsupported_at(
                &tok,
                "nullable locals inside expression blocks are outside the fragment",
            ));
        }
        if let Some((ty, nullable)) = declared
            && (nullable || ty != le.ty)
        {
            return Err(self.unsupported_at(
                &tok,
                format!(
                    "declared type {} does not match the initializer type {}",
                    ty.name(),
                    le.ty.name()
                ),
            ));
        }
        if ctx.subst.contains_key(&name) || ctx.vars.contains_key(&name) {
            return Err(self.unsupported_at(
                &tok,
                format!("redeclaration of `{name}` in the same function"),
            ));
        }
        ctx.subst.insert(
            name,
            LExpr {
                expr: le.expr.clone(),
                ty: le.ty.clone(),
                nullable: false,
                null_lit: false,
                var: None,
                narrow_true: BTreeSet::new(),
                narrow_false: BTreeSet::new(),
            },
        );
        Ok(())
    }

    /// One `when` condition -> (condition expr, narrow-true facts).
    fn parse_when_condition(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
        subject: &Option<LExpr>,
    ) -> PResult<(Expr, BTreeSet<String>)> {
        let tok = self.peek().clone();
        if self.at_ident("is") {
            return Err(self.unsupported_at(
                &tok,
                "`is` type checks in `when` are outside the certified fragment",
            ));
        }
        let negate = self.at_sym("!") && self.peek_at(1).is_ident("in");
        if let Some(subj) = subject
            && (self.at_ident("in") || negate)
        {
            self.bump();
            if negate {
                self.bump();
            }
            let lo = self.parse_additive(ctx, narrowed)?;
            self.expect_sym("..")?;
            let hi = self.parse_additive(ctx, narrowed)?;
            let s = self.require_non_null(ctx, subj, narrowed, &tok)?;
            let l = self.require_non_null(ctx, &lo, narrowed, &tok)?;
            let h = self.require_non_null(ctx, &hi, narrowed, &tok)?;
            if !is_int_ty(&subj.ty) || subj.ty != lo.ty || subj.ty != hi.ty {
                return Err(
                    self.unsupported_at(&tok, "range membership operands must share Int/Long type")
                );
            }
            let inside = Expr::bin(
                BinOpKind::And,
                Expr::bin(BinOpKind::Ge, s.clone(), l, None),
                Expr::bin(BinOpKind::Le, s, h, None),
                None,
            );
            return Ok((
                if negate {
                    Expr::Not(Box::new(inside))
                } else {
                    inside
                },
                BTreeSet::new(),
            ));
        }
        let value = self.parse_expr(ctx, narrowed)?;
        match subject {
            Some(subj) => {
                let s = self.require_non_null(ctx, subj, narrowed, &tok)?;
                let v = self.require_non_null(ctx, &value, narrowed, &tok)?;
                if subj.ty != value.ty {
                    return Err(self.unsupported_at(
                        &tok,
                        format!(
                            "when subject ({}) and branch value ({}) types differ",
                            subj.ty.name(),
                            value.ty.name()
                        ),
                    ));
                }
                Ok((Expr::bin(BinOpKind::Eq, s, v, None), BTreeSet::new()))
            }
            None => {
                let e = self.require_bool(ctx, &value, narrowed, &tok)?;
                Ok((e, value.narrow_true.clone()))
            }
        }
    }

    /// Shared `when` lowering. Exactly one of the returns is populated:
    /// expression mode yields the value, statement mode the statements.
    fn parse_when_common(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
        as_expr: bool,
    ) -> PResult<(Option<LExpr>, Vec<Stmt>)> {
        let tok = self.peek().clone();
        self.bump(); // when
        let subject = if self.eat_sym_mut("(") {
            let s = self.parse_expr(ctx, narrowed)?;
            self.expect_sym(")")?;
            Some(s)
        } else {
            None
        };
        self.expect_sym("{")?;
        let mut expr_branches: Vec<(Option<Expr>, LExpr)> = Vec::new();
        let mut stmt_branches: Vec<(Option<Expr>, Vec<Stmt>)> = Vec::new();
        let mut has_else = false;
        loop {
            while self.eat_sym_mut(";") {}
            if self.eat_sym_mut("}") {
                break;
            }
            if self.at_eof() {
                return Err(self.parse_err(self.peek(), "unterminated `when`"));
            }
            let (cond, narrow_true) = if self.eat_ident_mut("else") {
                has_else = true;
                (None, BTreeSet::new())
            } else {
                let mut combined: Option<Expr> = None;
                let mut narrow = BTreeSet::new();
                loop {
                    let (c, nt) = self.parse_when_condition(ctx, narrowed, &subject)?;
                    narrow.extend(nt);
                    combined = Some(match combined {
                        None => c,
                        Some(prev) => Expr::bin(BinOpKind::Or, prev, c, None),
                    });
                    if !self.eat_sym_mut(",") {
                        break;
                    }
                }
                (combined, narrow)
            };
            self.expect_sym("->")?;
            let branch_narrowed = Self::with_narrowed(narrowed, &narrow_true);
            if as_expr {
                let le = self.parse_branch_expr(ctx, &branch_narrowed)?;
                let e = self.require_non_null(ctx, &le, &branch_narrowed, &tok)?;
                expr_branches.push((cond, LExpr::plain(e, le.ty.clone())));
            } else {
                let stmts = self.parse_stmt_or_block(ctx, &branch_narrowed)?;
                stmt_branches.push((cond, stmts));
            }
            while self.eat_sym_mut(";") {}
        }
        if as_expr {
            if !has_else {
                return Err(self.unsupported_at(
                    &tok,
                    "when expression without else is outside the fragment (exhaustiveness is not assumed)",
                ));
            }
            let mut result_ty: Option<ScalarType> = None;
            for (_, le) in &expr_branches {
                match &result_ty {
                    None => result_ty = Some(le.ty.clone()),
                    Some(ty) if *ty != le.ty => {
                        return Err(self.unsupported_at(&tok, "when branches must share a type"));
                    }
                    _ => {}
                }
            }
            let mut acc = expr_branches
                .last()
                .map(|(_, le)| le.expr.clone())
                .unwrap_or_else(|| Expr::Int(0));
            for (cond, le) in expr_branches.iter().rev().skip(1) {
                if let Some(c) = cond {
                    acc = Expr::If {
                        cond: Box::new(c.clone()),
                        then: Box::new(le.expr.clone()),
                        else_: Box::new(acc),
                    };
                }
            }
            // A trailing else branch is the initial acc; an else in any
            // other position was already folded by position above.
            Ok((
                Some(LExpr::plain(acc, result_ty.unwrap_or(ScalarType::I32))),
                Vec::new(),
            ))
        } else {
            let mut acc: Vec<Stmt> = Vec::new();
            for (cond, stmts) in stmt_branches.iter().rev() {
                acc = match cond {
                    None => stmts.clone(),
                    Some(c) => vec![Stmt::If {
                        cond: c.clone(),
                        then: stmts.clone(),
                        else_: acc,
                    }],
                };
            }
            Ok((None, acc))
        }
    }
}

// ---------------------------------------------------------------------
// Statement lowering.
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum AssignKind {
    Plain,
    Add,
    Sub,
    Mul,
    Div,
}

impl<'a> Parser<'a> {
    fn assignment_at(&self) -> Option<(String, AssignKind, Token)> {
        let name = self.peek().ident()?.to_string();
        let tok = self.peek().clone();
        let kind = if self.peek_at(1).is_sym("=") {
            AssignKind::Plain
        } else if self.peek_at(1).is_sym("+") && self.peek_at(2).is_sym("=") {
            AssignKind::Add
        } else if self.peek_at(1).is_sym("-") && self.peek_at(2).is_sym("=") {
            AssignKind::Sub
        } else if self.peek_at(1).is_sym("*") && self.peek_at(2).is_sym("=") {
            AssignKind::Mul
        } else if self.peek_at(1).is_sym("/") && self.peek_at(2).is_sym("=") {
            AssignKind::Div
        } else {
            return None;
        };
        Some((name, kind, tok))
    }

    fn parse_stmt_list(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
    ) -> PResult<Vec<Stmt>> {
        let mut out = Vec::new();
        while !self.at_sym("}") && !self.at_eof() {
            while self.eat_sym_mut(";") {}
            if self.at_sym("}") || self.at_eof() {
                break;
            }
            out.extend(self.parse_stmt(ctx, narrowed)?);
        }
        Ok(out)
    }

    fn parse_stmt_or_block(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
    ) -> PResult<Vec<Stmt>> {
        if self.at_sym("{") {
            self.bump();
            let stmts = self.parse_stmt_list(ctx, narrowed)?;
            self.expect_sym("}")?;
            Ok(stmts)
        } else {
            self.parse_stmt(ctx, narrowed)
        }
    }

    fn parse_stmt(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<Vec<Stmt>> {
        let tok = self.peek().clone();
        if let Some(word) = tok.ident().map(str::to_string) {
            match word.as_str() {
                "val" => return self.parse_local_decl(ctx, narrowed, false),
                "var" => return self.parse_local_decl(ctx, narrowed, true),
                "return" => return self.parse_return(ctx, narrowed),
                "if" => return self.parse_if_stmt(ctx, narrowed),
                "when" => {
                    let (_, stmts) = self.parse_when_common(ctx, narrowed, false)?;
                    return Ok(stmts);
                }
                "throw" => {
                    return Err(self.unsupported_at(
                        &tok,
                        "exceptions (`throw`) are outside the certified fragment",
                    ));
                }
                "while" | "for" | "do" => {
                    return Err(self.unsupported_at(
                        &tok,
                        format!("loops (`{word}`) are outside the certified fragment"),
                    ));
                }
                "try" => {
                    return Err(
                        self.unsupported_at(&tok, "try/catch is outside the certified fragment")
                    );
                }
                "break" | "continue" => {
                    return Err(self.unsupported_at(
                        &tok,
                        format!("`{word}` is outside the certified fragment"),
                    ));
                }
                "else" => return Err(self.parse_err(&tok, "unexpected `else`")),
                _ => {}
            }
        }
        if let Some((name, kind, atok)) = self.assignment_at() {
            return self.parse_assignment(ctx, narrowed, &name, kind, &atok);
        }
        let le = self.parse_expr(ctx, narrowed)?;
        let e = self.require_non_null(ctx, &le, narrowed, &tok)?;
        ctx.discards += 1;
        let name = format!("__discard{}", ctx.discards);
        Ok(vec![Stmt::Let { name, expr: e }])
    }

    fn parse_local_decl(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
        mutable: bool,
    ) -> PResult<Vec<Stmt>> {
        let tok = self.peek().clone();
        self.bump(); // val/var
        let (_, name) = self.expect_ident()?;
        if name == "_" {
            return Err(self.unsupported_at(&tok, "`_` locals are outside the certified fragment"));
        }
        let declared = if self.eat_sym_mut(":") {
            Some(self.parse_type()?)
        } else {
            None
        };
        if self.at_sym(",") {
            return Err(self.unsupported_at(
                &tok,
                "destructuring declarations are outside the certified fragment",
            ));
        }
        self.expect_sym("=")?;
        let le = self.parse_expr(ctx, narrowed)?;
        if ctx.vars.contains_key(&name) || ctx.subst.contains_key(&name) {
            return Err(self.unsupported_at(
                &tok,
                format!("redeclaration of `{name}` in the same function"),
            ));
        }
        let nullable_decl = matches!(declared, Some((_, true)));
        if le.nullable || le.null_lit || nullable_decl {
            return self.finish_nullable_local(ctx, &tok, &name, mutable, declared, &le);
        }
        let ty = match declared {
            Some((ty, false)) => {
                if ty != le.ty {
                    return Err(self.unsupported_at(
                        &tok,
                        format!(
                            "declared type {} does not match the initializer type {}",
                            ty.name(),
                            le.ty.name()
                        ),
                    ));
                }
                ty
            }
            _ => le.ty.clone(),
        };
        ctx.vars.insert(
            name.clone(),
            VarInfo {
                ty,
                nullable: false,
                null_flag: None,
                mutable,
            },
        );
        Ok(vec![Stmt::Let {
            name,
            expr: le.expr.clone(),
        }])
    }

    fn finish_nullable_local(
        &mut self,
        ctx: &mut FnCtx,
        tok: &Token,
        name: &str,
        mutable: bool,
        declared: Option<(ScalarType, bool)>,
        le: &LExpr,
    ) -> PResult<Vec<Stmt>> {
        let flag_name = format!("{name}_is_null");
        if let Some((ty, false)) = declared {
            let _ = ty;
            return Err(self.unsupported_at(
                tok,
                format!("initializer of `{name}` is nullable but the declared type is not"),
            ));
        }
        let (ty, value_expr, flag_expr) = if le.null_lit {
            let Some((dty, true)) = declared else {
                return Err(self.unsupported_at(
                    tok,
                    "nullable local initialized with `null` needs a nullable type annotation",
                ));
            };
            (dty, Expr::Int(0), Expr::Bool(true))
        } else if let Some(src) = &le.var {
            let src_info = ctx.vars.get(src).cloned();
            let Some(src_info) = src_info.filter(|i| i.nullable) else {
                return Err(self.unsupported_at(
                    tok,
                    "nullable local initializer is outside the certified fragment",
                ));
            };
            if let Some((dty, _)) = declared
                && dty != src_info.ty
            {
                return Err(
                    self.unsupported_at(tok, "declared type does not match the initializer type")
                );
            }
            (
                src_info.ty.clone(),
                Expr::Var(src.to_string()),
                Expr::Var(src_info.null_flag.clone().unwrap_or_default()),
            )
        } else {
            return Err(self.unsupported_at(
                tok,
                "nullable local initializer is outside the certified fragment",
            ));
        };
        ctx.vars.insert(
            name.to_string(),
            VarInfo {
                ty,
                nullable: true,
                null_flag: Some(flag_name.clone()),
                mutable,
            },
        );
        Ok(vec![
            Stmt::Let {
                name: name.to_string(),
                expr: value_expr,
            },
            Stmt::Let {
                name: flag_name,
                expr: flag_expr,
            },
        ])
    }

    fn parse_assignment(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
        name: &str,
        kind: AssignKind,
        tok: &Token,
    ) -> PResult<Vec<Stmt>> {
        self.bump(); // target name
        match kind {
            AssignKind::Plain => {
                self.expect_sym("=")?;
            }
            AssignKind::Div => {
                return Err(self
                    .unsupported_at(tok, "division assignment is outside the certified fragment"));
            }
            _ => {
                self.bump();
                self.expect_sym("=")?;
            }
        }
        let Some(info) = ctx.vars.get(name).cloned() else {
            return Err(self.unsupported_at(
                tok,
                format!("assignment to unknown or block-local `{name}` is outside the fragment"),
            ));
        };
        if !info.mutable {
            return Err(self.unsupported_at(
                tok,
                format!("assignment to immutable `{name}` is outside the fragment"),
            ));
        }
        let rhs = self.parse_expr(ctx, narrowed)?;
        if kind == AssignKind::Plain {
            if info.nullable && (rhs.nullable || rhs.null_lit) {
                if rhs.null_lit {
                    return Ok(vec![
                        Stmt::Assign {
                            name: name.to_string(),
                            expr: Expr::Int(0),
                        },
                        Stmt::Assign {
                            name: info.null_flag.clone().unwrap_or_default(),
                            expr: Expr::Bool(true),
                        },
                    ]);
                }
                let flag = match (
                    &rhs.var,
                    ctx.vars
                        .get(rhs.var.as_deref().unwrap_or_default())
                        .cloned(),
                ) {
                    (Some(src), Some(src_info)) if src_info.nullable => {
                        src_info.null_flag.clone().unwrap_or_default()
                    }
                    _ => {
                        return Err(self.unsupported_at(
                            tok,
                            "nullable assignment copies are outside the certified fragment",
                        ));
                    }
                };
                return Ok(vec![
                    Stmt::Assign {
                        name: name.to_string(),
                        expr: rhs.expr.clone(),
                    },
                    Stmt::Assign {
                        name: info.null_flag.clone().unwrap_or_default(),
                        expr: Expr::Var(flag),
                    },
                ]);
            }
            let e = self.require_non_null(ctx, &rhs, narrowed, tok)?;
            if rhs.ty != info.ty {
                return Err(self.unsupported_at(
                    tok,
                    format!(
                        "assignment type {} does not match `{name}` ({})",
                        rhs.ty.name(),
                        info.ty.name()
                    ),
                ));
            }
            let mut stmts = vec![Stmt::Assign {
                name: name.to_string(),
                expr: e,
            }];
            if info.nullable {
                stmts.push(Stmt::Assign {
                    name: info.null_flag.clone().unwrap_or_default(),
                    expr: Expr::Bool(false),
                });
            }
            return Ok(stmts);
        }
        let op = match kind {
            AssignKind::Add => BinOpKind::Add,
            AssignKind::Sub => BinOpKind::Sub,
            _ => BinOpKind::Mul,
        };
        let cur = LExpr {
            expr: Expr::Var(name.to_string()),
            ty: info.ty.clone(),
            nullable: info.nullable,
            null_lit: false,
            var: Some(name.to_string()),
            narrow_true: BTreeSet::new(),
            narrow_false: BTreeSet::new(),
        };
        let combined = self.arith(ctx, op, &cur, &rhs, narrowed, tok)?;
        let mut stmts = vec![Stmt::Assign {
            name: name.to_string(),
            expr: combined.expr,
        }];
        if info.nullable {
            stmts.push(Stmt::Assign {
                name: info.null_flag.clone().unwrap_or_default(),
                expr: Expr::Bool(false),
            });
        }
        Ok(stmts)
    }

    fn parse_return(&mut self, ctx: &mut FnCtx, narrowed: &BTreeSet<String>) -> PResult<Vec<Stmt>> {
        let tok = self.peek().clone();
        self.bump(); // return
        if self.at_sym("}") || self.at_sym(";") || self.at_eof() {
            return Err(self.unsupported_at(
                &tok,
                "Unit `return` is outside the certified fragment (scalar result required)",
            ));
        }
        if self.at_sym("@") {
            return Err(
                self.unsupported_at(&tok, "labelled returns are outside the certified fragment")
            );
        }
        let le = self.parse_expr(ctx, narrowed)?;
        let e = self.require_non_null(ctx, &le, narrowed, &tok)?;
        ctx.returns.push(le.ty.clone());
        Ok(vec![Stmt::Return(e)])
    }

    fn parse_if_stmt(
        &mut self,
        ctx: &mut FnCtx,
        narrowed: &BTreeSet<String>,
    ) -> PResult<Vec<Stmt>> {
        let tok = self.peek().clone();
        self.bump(); // if
        self.expect_sym("(")?;
        let cond = self.parse_expr(ctx, narrowed)?;
        self.expect_sym(")")?;
        let cond_expr = self.require_bool(ctx, &cond, narrowed, &tok)?;
        let then_narrowed = Self::with_narrowed(narrowed, &cond.narrow_true);
        let then_stmts = self.parse_stmt_or_block(ctx, &then_narrowed)?;
        let else_stmts = if self.eat_ident_mut("else") {
            let else_narrowed = Self::with_narrowed(narrowed, &cond.narrow_false);
            self.parse_stmt_or_block(ctx, &else_narrowed)?
        } else {
            Vec::new()
        };
        Ok(vec![Stmt::If {
            cond: cond_expr,
            then: then_stmts,
            else_: else_stmts,
        }])
    }
}

// ---------------------------------------------------------------------
// Declarations: functions, object/class members, files.
// ---------------------------------------------------------------------

struct ParamDecl {
    name: String,
    ty: ScalarType,
    nullable: bool,
    span: SourceSpan,
}

impl<'a> Parser<'a> {
    fn skip_annotations(&mut self) -> PResult<()> {
        while self.eat_sym_mut("@") {
            let _ = self.expect_ident()?;
            while self.eat_sym_mut(".") {
                let _ = self.expect_ident()?;
            }
            if self.at_sym("(") {
                self.skip_balanced("(", ")")?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_function(
        &mut self,
        prefix: &str,
        package: &str,
        seed_fields: &[(ScalarParam, bool)],
        flagged: Option<String>,
        start_pos: usize,
    ) -> PResult<RawFn> {
        let fun_tok = self.peek().clone();
        // A flagged modifier (`suspend`, `data`, ...) is deferred to
        // the end of the declaration: returning here would leave the
        // cursor on `fun` and recovery would reparse the declaration
        // without its modifier.
        let deferred_flag = flagged;
        self.bump(); // fun
        if self.at_sym("<") {
            return Err(self.unsupported_at(
                &fun_tok,
                "generic functions are outside the certified fragment",
            ));
        }
        let (name_tok, name) = self.expect_ident()?;
        if self.at_sym(".") {
            return Err(self.unsupported_at(
                &name_tok,
                "extension functions with receivers are outside the certified fragment",
            ));
        }
        if self.at_sym("<") {
            return Err(self.unsupported_at(
                &fun_tok,
                "generic functions are outside the certified fragment",
            ));
        }
        self.expect_sym("(")?;
        let mut decls: Vec<ParamDecl> = Vec::new();
        loop {
            self.skip_annotations()?;
            if self.eat_sym_mut(")") {
                break;
            }
            if self.at_ident("vararg") {
                return Err(self.unsupported_at(
                    &fun_tok,
                    "`vararg` parameters are outside the certified fragment",
                ));
            }
            let (ptok, pname) = self.expect_ident()?;
            if pname == "_" {
                return Err(
                    self.unsupported_at(&ptok, "`_` parameters are outside the certified fragment")
                );
            }
            self.expect_sym(":")?;
            let (pty, pnull) = self.parse_type()?;
            if self.at_sym("=") {
                return Err(self.unsupported_at(
                    &ptok,
                    "default parameter values are outside the certified fragment",
                ));
            }
            decls.push(ParamDecl {
                name: pname,
                ty: pty,
                nullable: pnull,
                span: ptok.span(self.file),
            });
            if self.eat_sym_mut(")") {
                break;
            }
            self.expect_sym(",")?;
        }
        let explicit_ret = if self.eat_sym_mut(":") {
            let (rtok, (ty, nullable)) = (self.peek().clone(), self.parse_type()?);
            if nullable {
                return Err(self.unsupported_at(
                    &rtok,
                    "nullable return types are outside the certified fragment (single scalar `out` required)",
                ));
            }
            Some(ty)
        } else {
            None
        };
        // Build the lowering context: seed fields, then parameters
        // (nullable parameters gain a `<name>_is_null` Boolean flag).
        let mut ctx = FnCtx::new();
        let mut self_fields_ir: Vec<ScalarParam> = Vec::new();
        for (field, mutable) in seed_fields {
            self_fields_ir.push(field.clone());
            ctx.vars.insert(
                field.name.clone(),
                VarInfo {
                    ty: field.ty.clone(),
                    nullable: false,
                    null_flag: None,
                    mutable: *mutable,
                },
            );
        }
        let mut params_ir: Vec<ScalarParam> = Vec::new();
        let mut nullable_params: Vec<String> = Vec::new();
        for decl in &decls {
            if ctx.vars.contains_key(&decl.name) {
                return Err(self.unsupported_at(
                    &name_tok,
                    format!(
                        "duplicate parameter or field name `{}` in `{name}`",
                        decl.name
                    ),
                ));
            }
            params_ir.push(ScalarParam {
                name: decl.name.clone(),
                ty: decl.ty.clone(),
                span: decl.span.clone(),
            });
            ctx.vars.insert(
                decl.name.clone(),
                VarInfo {
                    ty: decl.ty.clone(),
                    nullable: decl.nullable,
                    null_flag: None,
                    mutable: false,
                },
            );
            if decl.nullable {
                let flag = format!("{}_is_null", decl.name);
                if ctx.vars.contains_key(&flag) {
                    return Err(self.unsupported_at(
                        &name_tok,
                        format!("null flag `{flag}` collides with a parameter name"),
                    ));
                }
                params_ir.push(ScalarParam {
                    name: flag.clone(),
                    ty: ScalarType::Bool,
                    span: decl.span.clone(),
                });
                if let Some(info) = ctx.vars.get_mut(&decl.name) {
                    info.null_flag = Some(flag);
                }
                nullable_params.push(decl.name.clone());
            }
        }
        let narrowed: BTreeSet<String> = BTreeSet::new();
        let (body, inferred) = if self.eat_sym_mut("=") {
            let le = self.parse_expr(&mut ctx, &narrowed)?;
            let e = self.require_non_null(&ctx, &le, &narrowed, &fun_tok)?;
            (vec![Stmt::Return(e)], le.ty.clone())
        } else if self.at_sym("{") {
            self.bump();
            let stmts = self.parse_stmt_list(&mut ctx, &narrowed)?;
            self.expect_sym("}")?;
            if stmts.is_empty() {
                return Err(self.unsupported_at(
                    &fun_tok,
                    "empty function body (Unit) is outside the certified fragment",
                ));
            }
            let first = ctx.returns.first().cloned();
            let Some(first) = first else {
                return Err(self.unsupported_at(
                    &fun_tok,
                    "function without a scalar return (Unit) is outside the certified fragment",
                ));
            };
            if ctx.returns.iter().any(|t| *t != first) {
                return Err(self.unsupported_at(
                    &fun_tok,
                    "inconsistent return types are outside the certified fragment",
                ));
            }
            (stmts, first)
        } else {
            return Err(self.unsupported_at(
                &fun_tok,
                "functions without a body (abstract/interface) are outside the certified fragment",
            ));
        };
        if let Some(expected) = &explicit_ret
            && *expected != inferred
        {
            return Err(self.unsupported_at(
                &fun_tok,
                format!(
                    "declared return type {} does not match the body type {}",
                    expected.name(),
                    inferred.name()
                ),
            ));
        }
        if let Some(construct) = deferred_flag {
            return Err(self.unsupported_at(&fun_tok, construct));
        }
        let end_tok = self.toks[(self.pos - 1).min(self.toks.len() - 1)].clone();
        let start_tok = self.toks[start_pos.min(self.toks.len() - 1)].clone();
        let span = SourceSpan {
            file: self.file.to_string(),
            start_line: start_tok.line,
            start_column: start_tok.col,
            end_line: end_tok.line,
            end_column: end_tok.col,
        };
        Ok(RawFn {
            fq_name: if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}.{name}")
            },
            package: package.to_string(),
            member: name,
            file: self.file.to_string(),
            span,
            byte_range: (start_tok.start, end_tok.end),
            params: params_ir,
            self_fields: self_fields_ir,
            return_type: explicit_ret.unwrap_or(inferred),
            body,
            guarded_conversions: ctx.guarded_conversions,
            nullable_params,
        })
    }

    fn parse_prop_into(
        &mut self,
        seed: &mut Vec<(ScalarParam, bool)>,
        mutable: bool,
    ) -> PResult<()> {
        let tok = self.peek().clone();
        self.bump(); // val/var
        let (ntok, name) = self.expect_ident()?;
        let declared = if self.eat_sym_mut(":") {
            Some(self.parse_type()?)
        } else {
            None
        };
        if let Some((_, true)) = declared {
            return Err(self.unsupported_at(
                &tok,
                "nullable properties are outside the certified fragment",
            ));
        }
        self.expect_sym("=")?;
        let neg = self.eat_sym_mut("-");
        let lit_tok = self.peek().clone();
        let lit_ty = match &lit_tok.tok {
            Tok::Int(raw) => {
                if raw.ends_with('L') {
                    ScalarType::I64
                } else {
                    ScalarType::I32
                }
            }
            Tok::Ident(w) if w == "true" || w == "false" => ScalarType::Bool,
            _ => {
                return Err(self.unsupported_at(
                    &tok,
                    "property initializers must be scalar literals in this fragment",
                ));
            }
        };
        self.bump();
        if neg && lit_ty == ScalarType::Bool {
            return Err(self.unsupported_at(&tok, "cannot negate a Boolean property"));
        }
        if let Some((dty, _)) = declared
            && dty != lit_ty
        {
            return Err(
                self.unsupported_at(&tok, "property type does not match its literal initializer")
            );
        }
        if seed.iter().any(|(f, _)| f.name == name) {
            return Err(self.unsupported_at(&ntok, format!("duplicate property `{name}`")));
        }
        seed.push((
            ScalarParam {
                name,
                ty: lit_ty,
                span: ntok.span(self.file),
            },
            mutable,
        ));
        Ok(())
    }

    /// Fully qualified name of the `fun` at the cursor (pre-scan for
    /// gap attribution; `None` when the shape is not a plain function).
    fn peek_fun_fq(&self, prefix: &str) -> Option<String> {
        if !self.at_ident("fun") {
            return None;
        }
        let name = self.peek_at(1).ident()?;
        Some(if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        })
    }

    /// Skip the remainder of a failed declaration, stopping at the
    /// next declaration keyword (and, inside a type body, at `}`).
    /// Depth is seeded from the net brackets of the failed
    /// declaration prefix (`decl_start..pos`), so keywords inside
    /// the failed body never stop the scan early.
    fn recover_to_decl(&mut self, decl_start: usize, stop_at_close: bool) {
        let mut depth: i32 = 0;
        for tok in &self.toks[decl_start.min(self.pos)..self.pos] {
            match &tok.tok {
                Tok::Sym(s) if matches!(s.as_str(), "{" | "(" | "[") => depth += 1,
                Tok::Sym(s) if matches!(s.as_str(), "}" | ")" | "]") => depth -= 1,
                _ => {}
            }
        }
        loop {
            if self.at_eof() {
                return;
            }
            let tok = self.peek().clone();
            if depth <= 0 {
                if stop_at_close && tok.is_sym("}") {
                    return;
                }
                if tok.is_sym("@")
                    || matches!(
                        tok.ident(),
                        Some(
                            "fun"
                                | "object"
                                | "class"
                                | "val"
                                | "var"
                                | "package"
                                | "import"
                                | "public"
                                | "private"
                                | "internal"
                                | "protected"
                                | "open"
                                | "final"
                                | "abstract"
                                | "override"
                                | "inline"
                                | "tailrec"
                                | "operator"
                                | "external"
                                | "suspend"
                                | "data"
                                | "sealed"
                                | "value"
                        )
                    )
                {
                    return;
                }
            }
            match &tok.tok {
                Tok::Sym(s) if matches!(s.as_str(), "{" | "(" | "[") => depth += 1,
                Tok::Sym(s) if matches!(s.as_str(), "}" | ")" | "]") => depth -= 1,
                _ => {}
            }
            self.bump();
        }
    }

    fn parse_type_decl(
        &mut self,
        package: &str,
        is_object: bool,
        flagged: Option<String>,
        start_pos: usize,
    ) -> ParseOutcome {
        let dtok = self.peek().clone();
        let deferred_flag = flagged;
        self.bump(); // object/class
        let (_, type_name) = self.expect_ident()?;
        if self.at_sym("<") {
            return Err(self.unsupported_at(
                &dtok,
                "generic classes/objects are outside the certified fragment",
            ));
        }
        let mut seed: Vec<(ScalarParam, bool)> = Vec::new();
        if !is_object && self.eat_sym_mut("(") {
            loop {
                self.skip_annotations()?;
                if self.eat_sym_mut(")") {
                    break;
                }
                let mutable = if self.eat_ident_mut("var") {
                    true
                } else if self.eat_ident_mut("val") {
                    false
                } else {
                    return Err(self.unsupported_at(
                        &dtok,
                        "non-property constructor parameters are outside the certified fragment",
                    ));
                };
                let (ptok, pname) = self.expect_ident()?;
                self.expect_sym(":")?;
                let (pty, pnull) = self.parse_type()?;
                if pnull {
                    return Err(self.unsupported_at(
                        &dtok,
                        "nullable constructor properties are outside the certified fragment",
                    ));
                }
                if self.at_sym("=") {
                    return Err(self.unsupported_at(
                        &dtok,
                        "default constructor values are outside the certified fragment",
                    ));
                }
                if seed.iter().any(|(f, _)| f.name == pname) {
                    return Err(self.unsupported_at(
                        &ptok,
                        format!("duplicate constructor property `{pname}`"),
                    ));
                }
                seed.push((
                    ScalarParam {
                        name: pname,
                        ty: pty,
                        span: ptok.span(self.file),
                    },
                    mutable,
                ));
                if self.eat_sym_mut(")") {
                    break;
                }
                self.expect_sym(",")?;
            }
        }
        if self.at_sym(":") {
            return Err(self.unsupported_at(
                &dtok,
                "supertype declarations are outside the certified fragment",
            ));
        }
        let prefix = if package.is_empty() {
            type_name.clone()
        } else {
            format!("{package}.{type_name}")
        };
        let mut fns = Vec::new();
        let mut gaps: Vec<(String, ProviderError)> = Vec::new();
        if self.eat_sym_mut("{") {
            loop {
                while self.eat_sym_mut(";") {}
                if self.eat_sym_mut("}") || self.at_eof() {
                    break;
                }
                let mstart = self.pos;
                let mflagged = self.skip_modifiers();
                if self.at_ident("fun") {
                    let guess = self.peek_fun_fq(&prefix);
                    match self.parse_function(&prefix, package, &seed, mflagged, mstart) {
                        Ok(raw) => fns.push(raw),
                        Err(e) => {
                            gaps.push((guess.unwrap_or_default(), e));
                            self.recover_to_decl(mstart, true);
                        }
                    }
                } else if self.at_ident("val") {
                    if let Err(e) = self.parse_prop_into(&mut seed, false) {
                        gaps.push((prefix.clone(), e));
                        self.recover_to_decl(mstart, true);
                    }
                } else if self.at_ident("var") {
                    if let Err(e) = self.parse_prop_into(&mut seed, true) {
                        gaps.push((prefix.clone(), e));
                        self.recover_to_decl(mstart, true);
                    }
                } else if self.at_ident("class") || self.at_ident("object") {
                    return Err(self
                        .unsupported_at(&dtok, "nested types are outside the certified fragment"));
                } else {
                    let t = self.peek().clone();
                    return Err(self.unsupported_at(&t, "member outside the certified fragment"));
                }
            }
        }
        let _ = start_pos;
        if let Some(construct) = deferred_flag {
            return Err(self.unsupported_at(&dtok, construct));
        }
        Ok((fns, gaps))
    }

    /// Parse one file. Each function is lowered independently: a
    /// gap in one declaration is collected under its fully
    /// qualified name and never poisons sibling declarations
    /// (mirroring the per-symbol Rust/Go providers). File-level
    /// constructs outside the fragment still fail the file.
    fn parse_file(&mut self) -> ParseOutcome {
        let mut package = String::new();
        let mut fns = Vec::new();
        let mut gaps: Vec<(String, ProviderError)> = Vec::new();
        loop {
            while self.eat_sym_mut(";") {}
            if self.at_eof() {
                break;
            }
            if self.eat_ident_mut("package") {
                let parts = self.parse_qualname()?;
                package = parts.join(".");
                continue;
            }
            if self.eat_ident_mut("import") {
                let _ = self.expect_ident()?;
                loop {
                    if self.eat_sym_mut("*") {
                        break;
                    }
                    if !self.eat_sym_mut(".") {
                        break;
                    }
                    if self.eat_sym_mut("*") {
                        break;
                    }
                    let _ = self.expect_ident()?;
                }
                continue;
            }
            let start = self.pos;
            let flagged = self.skip_modifiers();
            let tok = self.peek().clone();
            if self.at_ident("fun") {
                let guess = self.peek_fun_fq(&package);
                match self.parse_function(&package.clone(), &package.clone(), &[], flagged, start) {
                    Ok(raw) => fns.push(raw),
                    Err(e) => {
                        gaps.push((guess.unwrap_or_default(), e));
                        self.recover_to_decl(start, false);
                    }
                }
            } else if self.at_ident("object") {
                match self.parse_type_decl(&package.clone(), true, flagged, start) {
                    Ok((fs, gs)) => {
                        fns.extend(fs);
                        gaps.extend(gs);
                    }
                    Err(e) => {
                        gaps.push((package.clone(), e));
                        self.recover_to_decl(start, false);
                    }
                }
            } else if self.at_ident("class") {
                match self.parse_type_decl(&package.clone(), false, flagged, start) {
                    Ok((fs, gs)) => {
                        fns.extend(fs);
                        gaps.extend(gs);
                    }
                    Err(e) => {
                        gaps.push((package.clone(), e));
                        self.recover_to_decl(start, false);
                    }
                }
            } else if self.at_ident("val") || self.at_ident("var") {
                return Err(self.unsupported_at(
                    &tok,
                    "top-level properties are outside the certified fragment",
                ));
            } else if self.at_ident("interface")
                || self.at_ident("enum")
                || self.at_ident("annotation")
                || self.at_ident("typealias")
            {
                return Err(self.unsupported_at(
                    &tok,
                    "interfaces, enums, annotations and typealiases are outside the certified fragment",
                ));
            } else {
                let what = tok
                    .ident()
                    .map(str::to_string)
                    .unwrap_or_else(|| "token".to_string());
                return Err(self.unsupported_at(
                    &tok,
                    format!("top-level construct `{what}` is outside the certified fragment"),
                ));
            }
        }
        Ok((fns, gaps))
    }
}

// ---------------------------------------------------------------------
// Provider: module configuration, resolution, snapshot identity.
// ---------------------------------------------------------------------

/// [`TypedBodyProvider`] for Kotlin sources (AFV-13). Pure source
/// lowering: no compiler process is run, so consumers (Guard
/// included) never execute a JVM bridge to obtain a verdict.
#[derive(Debug, Clone, Default)]
pub struct KotlinScalarBodyProvider {
    config: KotlinModuleConfig,
}

impl KotlinScalarBodyProvider {
    /// Provider with default module configuration (pinned compiler).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder: explicit module configuration (overrides the
    /// snapshot's `cognicode.kotlin.json` where set).
    #[must_use]
    pub fn with_config(mut self, config: KotlinModuleConfig) -> Self {
        self.config = config;
        self
    }

    fn effective_config(
        &self,
        sources: &[SourceFile],
        symbol: &str,
    ) -> Result<(KotlinModuleConfig, String), ProviderError> {
        let mut file_config = KotlinModuleConfig::default();
        let mut config_path = symbol.to_string();
        for source in sources {
            if source.path == "cognicode.kotlin.json"
                || source.path.ends_with("/cognicode.kotlin.json")
            {
                config_path = source.path.clone();
                let parsed: ModuleConfigFile =
                    serde_json::from_str(&source.text).map_err(|e| ProviderError::Parse {
                        file: source.path.clone(),
                        message: format!("invalid Kotlin module configuration: {e}"),
                    })?;
                file_config = KotlinModuleConfig {
                    module: parsed.module,
                    compiler_version: parsed.compiler_version,
                    jvm_target: parsed.jvm_target,
                    classpath: parsed.classpath,
                };
            }
        }
        let version = self
            .config
            .compiler_version
            .clone()
            .or_else(|| file_config.compiler_version.clone())
            .unwrap_or_else(|| KOTLIN_VERSION_PIN.to_string());
        if version != KOTLIN_VERSION_PIN {
            return Err(unsupported(
                &config_path,
                None,
                format!(
                    "stale Kotlin module configuration: compiler version `{version}` does not match the pinned `{KOTLIN_VERSION_PIN}`"
                ),
            ));
        }
        let effective = KotlinModuleConfig {
            module: self.config.module.clone().or(file_config.module),
            compiler_version: Some(version),
            jvm_target: Some(
                self.config
                    .jvm_target
                    .clone()
                    .or(file_config.jvm_target)
                    .unwrap_or_else(|| KOTLIN_DEFAULT_JVM_TARGET.to_string()),
            ),
            classpath: if self.config.classpath.is_empty() {
                file_config.classpath
            } else {
                self.config.classpath.clone()
            },
        };
        Ok((effective, config_path))
    }

    /// Load `symbol` (fully qualified Kotlin name) and also return
    /// the translation provenance (module, pinned versions,
    /// classpath, snapshot digests, guard counts).
    ///
    /// # Errors
    /// [`ProviderError`] when the module configuration is stale or
    /// malformed, a file does not parse, the symbol is missing or
    /// ambiguous, or the function is outside the profile.
    pub fn load_with_meta(
        &self,
        sources: &[SourceFile],
        symbol: &str,
    ) -> Result<(TypedBody, KotlinTranslationMeta), ProviderError> {
        let (config, _) = self.effective_config(sources, symbol)?;
        let mut matches: Vec<(RawFn, String)> = Vec::new();
        let mut gaps: Vec<(String, ProviderError)> = Vec::new();
        for source in sources {
            if !source.path.ends_with(".kt") {
                continue;
            }
            let toks = lex(&source.path, &source.text)?;
            let mut parser = Parser {
                file: &source.path,
                toks,
                pos: 0,
            };
            let (fns, file_gaps) = parser.parse_file()?;
            gaps.extend(file_gaps);
            for raw in fns {
                if raw.fq_name == symbol {
                    matches.push((raw, source.text.clone()));
                }
            }
        }
        let (raw, text) = match matches.len() {
            0 => {
                // A gap attributed to this symbol (or its enclosing
                // type/package) is the honest answer, not NotFound.
                if let Some((_, err)) = gaps.iter().find(|(key, _)| {
                    !key.is_empty()
                        && (symbol == key.as_str() || symbol.starts_with(&format!("{key}.")))
                }) {
                    return Err(err.clone());
                }
                return Err(ProviderError::NotFound {
                    symbol: symbol.to_string(),
                });
            }
            1 => match matches.into_iter().next() {
                Some(pair) => pair,
                None => {
                    return Err(ProviderError::NotFound {
                        symbol: symbol.to_string(),
                    });
                }
            },
            _ => {
                return Err(ProviderError::Ambiguous {
                    symbol: symbol.to_string(),
                    candidates: matches.iter().map(|(r, _)| r.file.clone()).collect(),
                });
            }
        };
        let (lo, hi) = raw.byte_range;
        let slice = text.get(lo..hi).unwrap_or(&text);
        let body = TypedBody {
            symbol: raw.fq_name.clone(),
            file: raw.file.clone(),
            span: raw.span.clone(),
            params: raw.params.clone(),
            self_fields: raw.self_fields.clone(),
            return_type: raw.return_type.clone(),
            body: raw.body.clone(),
            body_digest: sha256_hex(slice),
            profile: KOTLIN_PROFILE_ID.to_string(),
        };
        let meta = KotlinTranslationMeta {
            symbol: raw.fq_name.clone(),
            module: config.module.clone(),
            package: raw.package.clone(),
            function: raw.member.clone(),
            compiler_version: config
                .compiler_version
                .clone()
                .unwrap_or_else(|| KOTLIN_VERSION_PIN.to_string()),
            jvm_target: config
                .jvm_target
                .clone()
                .unwrap_or_else(|| KOTLIN_DEFAULT_JVM_TARGET.to_string()),
            classpath: config.classpath.clone(),
            files: kotlin_snapshot_digests(sources),
            guarded_conversions: raw.guarded_conversions,
            nullable_params: raw.nullable_params.clone(),
        };
        Ok((body, meta))
    }
}

impl TypedBodyProvider for KotlinScalarBodyProvider {
    fn load(&self, sources: &[SourceFile], symbol: &str) -> Result<TypedBody, ProviderError> {
        Ok(self.load_with_meta(sources, symbol)?.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(text: &str) -> Vec<SourceFile> {
        vec![SourceFile {
            path: "Corpus.kt".to_string(),
            text: text.to_string(),
        }]
    }

    fn load_ok(text: &str, symbol: &str) -> (TypedBody, KotlinTranslationMeta) {
        KotlinScalarBodyProvider::new()
            .load_with_meta(&src(text), symbol)
            .unwrap_or_else(|e| panic!("{symbol} must load: {e}"))
    }

    #[test]
    fn step_function_lowers_with_real_spans_and_digest() {
        let text = "package corpus\n\nfun step(used: Int, limit: Int): Int {\n    if (used < limit) { return used + 1 }\n    return used\n}\n";
        let (body, meta) = load_ok(text, "corpus.step");
        assert_eq!(body.profile, KOTLIN_PROFILE_ID);
        assert_eq!(body.params.len(), 2);
        assert_eq!(body.params[0].ty, ScalarType::I32);
        assert_eq!(body.return_type, ScalarType::I32);
        assert!(body.span.start_line >= 3, "real span: {:?}", body.span);
        assert_eq!(body.body_digest.len(), 64);
        assert_eq!(meta.compiler_version, KOTLIN_VERSION_PIN);
        assert_eq!(meta.jvm_target, KOTLIN_DEFAULT_JVM_TARGET);
        assert_eq!(meta.guarded_conversions, 0);
        assert!(meta.files.iter().any(|(p, _)| p == "Corpus.kt"));
        // Same text, same identity.
        let (again, _) = load_ok(text, "corpus.step");
        assert_eq!(again.body_digest, body.body_digest);
    }

    #[test]
    fn when_and_nullable_lowering_are_modelled() {
        let text = "package corpus\n\nfun classify(x: Int): Int = when (x) { 0 -> 10; in 1..9 -> 20; else -> 30 }\n\nfun fallback(x: Int?): Int = x ?: 7\n\nfun narrowed(x: Int?): Int { if (x != null) { return x + 1 }; return 0 }\n";
        let (body, _) = load_ok(text, "corpus.classify");
        assert_eq!(body.params[0].name, "x");
        let (body, meta) = load_ok(text, "corpus.fallback");
        assert_eq!(meta.nullable_params, vec!["x".to_string()]);
        assert!(
            body.params
                .iter()
                .any(|p| p.name == "x_is_null" && p.ty == ScalarType::Bool),
            "nullable param gains its flag: {:?}",
            body.params
        );
        let (body, _) = load_ok(text, "corpus.narrowed");
        assert_eq!(body.params.len(), 2);
    }

    #[test]
    fn long_widening_and_guarded_narrowing() {
        let text = "package corpus\n\nfun widen(x: Int): Long = x.toLong()\n\nfun narrow(x: Long): Int = x.toInt()\n";
        let (_, meta) = load_ok(text, "corpus.widen");
        assert_eq!(meta.guarded_conversions, 0);
        let (body, meta) = load_ok(text, "corpus.narrow");
        assert_eq!(body.return_type, ScalarType::I32);
        assert_eq!(meta.guarded_conversions, 1);
    }

    #[test]
    fn gaps_are_unsupported_not_bodies() {
        let provider = KotlinScalarBodyProvider::new();
        for (name, text, needle) in [
            (
                "loop",
                "package c\n\nfun f(x: Int): Int { while (x > 0) { return x }; return 0 }\n",
                "loop",
            ),
            (
                "call",
                "package c\n\nfun g(x: Int): Int = x + 1\nfun f(x: Int): Int = g(x)\n",
                "call",
            ),
            (
                "div",
                "package c\n\nfun f(x: Int, y: Int): Int = x / y\n",
                "division",
            ),
            (
                "throw",
                "package c\n\nfun f(x: Int): Int { throw IllegalStateException() }\n",
                "exception",
            ),
            (
                "nullable-use",
                "package c\n\nfun f(x: Int?): Int = x + 1\n",
                "nullable",
            ),
            ("uint", "package c\n\nfun f(x: UInt): Int = 1\n", "uint"),
            (
                "suspend",
                "package c\n\nsuspend fun f(x: Int): Int = x\n",
                "suspend",
            ),
        ] {
            // Every gap fixture names its broken function `f`.
            let err = provider
                .load(&src(text), "c.f")
                .expect_err("gap must not produce a body");
            match &err {
                ProviderError::Unsupported { construct, .. } => assert!(
                    construct.to_lowercase().contains(needle),
                    "{name}: `{construct}` must mention `{needle}`"
                ),
                other => panic!("{name}: expected Unsupported, got {other:?}"),
            }
        }
    }

    #[test]
    fn stale_module_configuration_is_refused() {
        let mut sources = src("package c\n\nfun f(x: Int): Int = x\n");
        sources.push(SourceFile {
            path: "cognicode.kotlin.json".to_string(),
            text: "{\"module\":\"m\",\"kotlinVersion\":\"9.9.9\",\"jvmTarget\":\"17\",\"classpath\":[]}".to_string(),
        });
        let err = KotlinScalarBodyProvider::new()
            .load(&sources, "c.f")
            .expect_err("stale pin must be refused");
        assert!(
            matches!(&err, ProviderError::Unsupported { construct, .. } if construct.contains("stale")),
            "{err:?}"
        );
    }

    #[test]
    fn identity_requires_fully_qualified_name() {
        let provider = KotlinScalarBodyProvider::new();
        let sources =
            src("package corpus\n\nobject Steps { fun step(used: Int): Int = used + 1 }\n");
        assert!(provider.load(&sources, "corpus.Steps.step").is_ok());
        assert!(matches!(
            provider.load(&sources, "step"),
            Err(ProviderError::NotFound { .. })
        ));
        assert!(matches!(
            provider.load(&sources, "corpus.step"),
            Err(ProviderError::NotFound { .. })
        ));
    }
}
