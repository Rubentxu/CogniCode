//! C scalar frontend (AFV-16, CGH-374): Clang AST → typed body
//! over target-fixed integer widths.
//!
//! The candidate frontend is a Clang subprocess
//! (`clang -Xclang -ast-dump=json -fsyntax-only -std=c11
//! --target=<triple>`): it parses and type-checks the snapshot
//! and prints the typed AST as JSON, which this provider lowers
//! into the shared scalar IR. Analysis never executes, links or
//! loads code from the analyzed revision — the compiler is a
//! parser/type oracle only. Native execution exists only in the
//! test harness, over fixtures the tests themselves authored and
//! only on inputs where the C behaviour is defined.
//!
//! Closed profile (`c-scalar-v1`), fixed by the `--target` data
//! model (`profile::c_target_for_triple`): plain `char`/`short`/
//! `int` are 8/16/32 bits, `long` follows the model (64-bit LP64,
//! 32-bit ILP32/LLP64), `long long` is 64 bits, `_Bool` is 0/1:
//!
//! - one function definition with scalar parameters and a scalar
//!   return; integer promotions (rank below `int` → `int`) and
//!   the usual arithmetic conversions are modelled explicitly
//!   from the operands' C types and the target model;
//! - expressions: integer/character literals, variables,
//!   `+ - *` and comparisons at the common type, `&&`/`||`/`!`,
//!   unary `-`/`+`, casts, `?:`, `if`/`else`, local declarations,
//!   statement-level assignments and compound assignments;
//! - checked arithmetic at the common type admits exactly the
//!   inputs whose execution is defined and overflow-free:
//!   signed overflow (undefined behaviour in C) is a validity
//!   guard that excludes the input from the modelled paths —
//!   it is never materialized as an arbitrary wrapped result.
//!   Unsigned wrap and value-changing conversions are likewise
//!   outside the certified subset (a cast is the identity when
//!   value-preserving for every input of the source type, and
//!   the guarded `x + 0` encoding at the target width otherwise,
//!   exactly the Go/Kotlin precedent);
//! - everything else is `Unsupported` with its span: pointers,
//!   arrays, structs/unions/enums, calls without a contract,
//!   loops, `goto`, division/modulo, shifts, bitwise operators,
//!   `++/--`, floating point, `void` returns and functions
//!   without a body. A refused function produces no body and no
//!   report, so it cannot raise coverage. C++ and any
//!   pointer/memory fragment are separate evolutions.
//!
//! Identity: a symbol is `name` or `module.name`, where `module`
//! is the source path without `.c` (`pkg/mod.c` → `pkg.mod`). A
//! bare name must resolve to exactly one definition across the
//! revision (declarations without a body are not definitions).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value as JsonValue;

use crate::domain::verification::outcome::sha256_hex;
use crate::domain::verification::port::{ProviderError, SourceFile, TypedBodyProvider};
use crate::domain::verification::profile::{C_PROFILE_ID, C_STD_PIN, c_target_for_triple};
use crate::domain::verification::types::{
    BinOpKind, Expr as IrExpr, ScalarParam, ScalarType, SourceSpan, Stmt as IrStmt, TypedBody,
};

/// Environment variable naming the Clang binary of the C frontend.
pub const C_FRONTEND_ENV: &str = "COGNICODE_CLANG";

/// Default target when the caller does not name one.
pub const C_DEFAULT_TARGET: &str = "x86_64-unknown-linux-gnu";

static SNAPSHOT_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Provenance of one C lowering, beyond what the typed body
/// carries: the frontend invocation, the fixed data model and
/// the snapshot identity evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CTranslationMeta {
    /// Qualified symbol (`module.name`).
    pub symbol: String,
    /// Module path derived from the source file (`corpus`, `pkg.mod`).
    pub module: String,
    /// Function name within the module.
    pub function: String,
    /// Clang version line the frontend binary reported.
    pub clang_version: String,
    /// Target triple the caller asked for (recorded verbatim).
    pub target: String,
    /// Clang `--target` triple actually used.
    pub clang_target: String,
    /// Modelled `long` width in bits (data-model evidence).
    pub long_width: u32,
    /// Modelled plain-`char` signedness (data-model evidence).
    pub char_signed: bool,
    /// C dialect flag used (`-std=<std>`).
    pub std: String,
    /// Snapshot files (snapshot-relative) with SHA-256 digests.
    pub files: Vec<(String, String)>,
    /// Casts/conversions lowered under the guarded encoding.
    pub guarded_conversions: usize,
    /// Operands lifted by an integer promotion to `int`.
    pub promotions: usize,
}

/// Locate the Clang binary: `$COGNICODE_CLANG` when set and
/// non-empty, otherwise `clang` on `PATH`.
#[must_use]
pub fn discover_clang_bin() -> PathBuf {
    match std::env::var(C_FRONTEND_ENV) {
        Ok(bin) if !bin.is_empty() => PathBuf::from(bin),
        _ => PathBuf::from("clang"),
    }
}

/// Fixed C data model of one target triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CTarget {
    long_width: u32,
    char_signed: bool,
}

/// A C integer type of the profile: signedness, width in bits
/// and conversion rank (`_Bool` 0 < char 1 < short 2 < int 3 <
/// long 4 < long long 5, C11 §6.3.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CType {
    signed: bool,
    width: u32,
    rank: u8,
    is_bool: bool,
}

impl CType {
    fn bool_ty() -> Self {
        Self {
            signed: false,
            width: 1,
            rank: 0,
            is_bool: true,
        }
    }

    fn int_ty() -> Self {
        Self {
            signed: true,
            width: 32,
            rank: 3,
            is_bool: false,
        }
    }

    fn of_rank(rank: u8, signed: bool, target: CTarget) -> Self {
        let width = match rank {
            1 => 8,
            2 => 16,
            3 => 32,
            4 => target.long_width,
            _ => 64,
        };
        Self {
            signed,
            width,
            rank,
            is_bool: false,
        }
    }

    fn with_signed(self, signed: bool) -> Self {
        Self { signed, ..self }
    }

    /// Inclusive mathematical range of the type.
    fn range(self) -> (i128, i128) {
        if self.is_bool {
            return (0, 1);
        }
        if self.signed {
            let half = 1i128 << (self.width - 1);
            (-half, half - 1)
        } else {
            (0, (1i128 << self.width) - 1)
        }
    }

    /// The shared-IR machine type at this width.
    fn scalar(self) -> ScalarType {
        debug_assert!(!self.is_bool && [8, 16, 32, 64].contains(&self.width));
        match (self.signed, self.width) {
            (true, 8) => ScalarType::I8,
            (true, 16) => ScalarType::I16,
            (true, 32) => ScalarType::I32,
            (true, _) => ScalarType::I64,
            (false, 8) => ScalarType::U8,
            (false, 16) => ScalarType::U16,
            (false, 32) => ScalarType::U32,
            (_, _) => ScalarType::U64,
        }
    }
}

/// Integer promotion (C11 §6.3.1.1): `_Bool` and ranks below
/// `int` promote to `int`, which represents every value of the
/// 8/16-bit types and `_Bool` on this profile's 32-bit `int`.
fn promote(ty: CType) -> CType {
    if ty.is_bool || ty.rank < 3 {
        CType::int_ty()
    } else {
        ty
    }
}

/// Usual arithmetic conversions (C11 §6.3.1.8) over the promoted
/// operand types under the fixed target model.
fn usual_conversions(lhs: CType, rhs: CType, _target: CTarget) -> CType {
    let (lhs, rhs) = (promote(lhs), promote(rhs));
    if lhs == rhs {
        return lhs;
    }
    if lhs.signed == rhs.signed {
        return if lhs.rank >= rhs.rank { lhs } else { rhs };
    }
    let (unsigned, signed) = if lhs.signed { (rhs, lhs) } else { (lhs, rhs) };
    if unsigned.rank >= signed.rank {
        unsigned
    } else if signed.width > unsigned.width {
        // The signed type represents every value of the unsigned
        // type (wider signed width), so it wins.
        signed
    } else {
        // Otherwise the unsigned counterpart of the signed type.
        signed.with_signed(false)
    }
}

/// Parse a Clang `qualType` (preferring its desugared form, so
/// `size_t`/`int32_t`/… resolve to fundamental types) into a
/// profile integer type. Anything else — pointers, arrays,
/// floating point, `void`, aggregates, enums, function types —
/// is outside the profile.
fn parse_c_type(qual: &str, desugared: &str, target: CTarget) -> Result<CType, String> {
    let raw = if desugared.trim().is_empty() {
        qual
    } else {
        desugared
    };
    if raw.contains('*') || raw.contains('[') || raw.contains('(') {
        return Err(raw.trim().to_string());
    }
    let normalized: Vec<&str> = raw
        .split_whitespace()
        .filter(|tok| !matches!(*tok, "const" | "volatile" | "restrict" | "_Atomic"))
        .collect();
    let text = normalized.join(" ");
    let tt = |rank: u8, signed: bool| CType::of_rank(rank, signed, target);
    let wide_rank = if target.long_width == 64 { 4 } else { 5 };
    Ok(match text.as_str() {
        "_Bool" | "bool" => CType::bool_ty(),
        "char" => CType {
            signed: target.char_signed,
            width: 8,
            rank: 1,
            is_bool: false,
        },
        "signed char" | "int8_t" => tt(1, true),
        "unsigned char" | "uint8_t" => tt(1, false),
        "short" | "short int" | "signed short" | "signed short int" | "int16_t" => tt(2, true),
        "unsigned short" | "unsigned short int" | "uint16_t" => tt(2, false),
        "int" | "signed int" | "signed" | "int32_t" => tt(3, true),
        "unsigned" | "unsigned int" | "uint32_t" => tt(3, false),
        "long" | "long int" | "signed long" | "signed long int" => tt(4, true),
        "unsigned long" | "unsigned long int" => tt(4, false),
        "long long" | "long long int" | "signed long long" | "signed long long int" | "int64_t" => {
            if text == "int64_t" {
                tt(wide_rank, true)
            } else {
                tt(5, true)
            }
        }
        "unsigned long long" | "unsigned long long int" | "uint64_t" => {
            if text == "uint64_t" {
                tt(wide_rank, false)
            } else {
                tt(5, false)
            }
        }
        "size_t" => tt(4, false),
        "ssize_t" | "ptrdiff_t" | "intptr_t" => tt(4, true),
        "uintptr_t" => tt(4, false),
        _ => return Err(text),
    })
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

/// Module path of a snapshot-relative `.c` path:
/// `corpus.c` → `corpus`, `pkg/mod.c` → `pkg.mod`.
fn module_of(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let stem = normalized.strip_suffix(".c").unwrap_or(&normalized);
    let parts: Vec<&str> = stem
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() {
        "module".to_string()
    } else {
        parts.join(".")
    }
}

fn node_kind(node: &JsonValue) -> &str {
    node.get("kind").and_then(JsonValue::as_str).unwrap_or("")
}

fn node_children(node: &JsonValue) -> Vec<JsonValue> {
    node.get("inner")
        .and_then(JsonValue::as_array)
        .cloned()
        .unwrap_or_default()
}

fn node_types(node: &JsonValue) -> (String, String) {
    let ty = node.get("type");
    let get = |key: &str| {
        ty.and_then(|t| t.get(key))
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .to_string()
    };
    (get("qualType"), get("desugaredQualType"))
}

fn node_offset(node: &JsonValue) -> Option<usize> {
    node.get("range")
        .and_then(|r| r.get("begin"))
        .and_then(|b| b.get("offset"))
        .and_then(JsonValue::as_u64)
        .map(|v| v as usize)
        .or_else(|| {
            node.get("loc")
                .and_then(|l| l.get("offset"))
                .and_then(JsonValue::as_u64)
                .map(|v| v as usize)
        })
}

fn line_col(text: &str, offset: usize) -> (u32, u32) {
    let clamped = offset.min(text.len());
    let prefix = &text.as_bytes()[..clamped];
    let line = prefix.iter().filter(|&&b| b == b'\n').count() as u32 + 1;
    let col = match prefix.iter().rposition(|&b| b == b'\n') {
        Some(nl) => (clamped - nl) as u32,
        None => clamped as u32 + 1,
    };
    (line, col)
}

fn span_of(file: &str, text: &str, node: &JsonValue) -> SourceSpan {
    let begin = node_offset(node).unwrap_or(0);
    let (start_line, start_column) = line_col(text, begin);
    let end_info = node
        .get("range")
        .and_then(|r| r.get("end"))
        .and_then(|e| {
            Some((
                e.get("offset")?.as_u64()? as usize,
                e.get("tokLen")?.as_u64().unwrap_or(1) as usize,
            ))
        })
        .unwrap_or((begin, 0));
    let (end_line, end_column) = line_col(text, end_info.0 + end_info.1);
    SourceSpan {
        file: file.to_string(),
        start_line,
        start_column,
        end_line,
        end_column,
    }
}

/// [`TypedBodyProvider`] for C sources, backed by the Clang AST
/// candidate subprocess. Analysis only parses/type-checks: the
/// analyzed code is never compiled to an executable, linked or
/// run by this provider.
#[derive(Debug, Clone)]
pub struct CScalarBodyProvider {
    clang_bin: PathBuf,
    target: String,
}

impl CScalarBodyProvider {
    /// Provider over an explicit Clang binary, modelling the
    /// default LP64 target until [`Self::with_target`] overrides it.
    #[must_use]
    pub fn new(clang_bin: impl AsRef<Path>) -> Self {
        Self {
            clang_bin: clang_bin.as_ref().to_path_buf(),
            target: C_DEFAULT_TARGET.to_string(),
        }
    }

    /// Model machine widths for `target` (a Rust-style triple,
    /// recorded verbatim in the report and mapped through
    /// `profile::c_target_for_triple`).
    #[must_use]
    pub fn with_target(mut self, target: &str) -> Self {
        self.target = target.to_string();
        self
    }

    fn target_model(&self) -> (String, CTarget) {
        let (clang_triple, long_width, char_signed) = c_target_for_triple(&self.target);
        (
            clang_triple,
            CTarget {
                long_width,
                char_signed,
            },
        )
    }

    fn clang_version(&self, file: &str) -> Result<String, ProviderError> {
        let output = Command::new(&self.clang_bin)
            .arg("--version")
            .output()
            .map_err(|e| ProviderError::Parse {
                file: file.to_string(),
                message: format!(
                    "clang frontend `{}` could not run: {e}",
                    self.clang_bin.display()
                ),
            })?;
        if !output.status.success() {
            return Err(ProviderError::Parse {
                file: file.to_string(),
                message: format!(
                    "clang frontend `{}` --version failed",
                    self.clang_bin.display()
                ),
            });
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text.lines().next().unwrap_or_default().trim().to_string())
    }

    /// Run the Clang AST dump over one materialized snapshot
    /// file. Returns the parsed JSON AST.
    fn clang_ast(
        &self,
        clang_target: &str,
        file_path: &Path,
        snapshot_file: &str,
    ) -> Result<JsonValue, ProviderError> {
        let arg_target = format!("--target={clang_target}");
        let arg_std = format!("-std={C_STD_PIN}");
        let output = Command::new(&self.clang_bin)
            .arg(&arg_target)
            .arg(&arg_std)
            .args(["-Xclang", "-ast-dump=json", "-fsyntax-only"])
            .arg(file_path)
            .output()
            .map_err(|e| ProviderError::Parse {
                file: snapshot_file.to_string(),
                message: format!(
                    "clang frontend `{}` could not run: {e}",
                    self.clang_bin.display()
                ),
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message: String = stderr.lines().take(12).collect::<Vec<_>>().join("\n");
            let message = if message.trim().is_empty() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                stdout.lines().take(12).collect::<Vec<_>>().join("\n")
            } else {
                message
            };
            return Err(ProviderError::Parse {
                file: snapshot_file.to_string(),
                message: format!(
                    "clang rejected the snapshot (analysis only parses; nothing was executed): {}",
                    message.chars().take(800).collect::<String>()
                ),
            });
        }
        serde_json::from_slice(&output.stdout).map_err(|e| ProviderError::Parse {
            file: snapshot_file.to_string(),
            message: format!("clang AST output did not parse as JSON: {e}"),
        })
    }

    /// Load `symbol` (`name` or `module.name`) and also return
    /// the translation provenance (pins, data model, digests).
    ///
    /// # Errors
    /// [`ProviderError`] when Clang cannot run or rejects the
    /// snapshot, the symbol is missing/ambiguous, or the
    /// function is outside the profile.
    pub fn load_with_meta(
        &self,
        sources: &[SourceFile],
        symbol: &str,
    ) -> Result<(TypedBody, CTranslationMeta), ProviderError> {
        if sources.is_empty() {
            return Err(ProviderError::NotFound {
                symbol: symbol.to_string(),
            });
        }
        let (clang_target, model) = self.target_model();
        let clang_version = self.clang_version(&sources[0].path)?;

        // Materialize the snapshot so quoted includes resolve
        // between its files exactly as written. The directory is
        // removed before returning, on every path below.
        let unique = SNAPSHOT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("cognicode-c374-{}-{unique}", std::process::id()));
        let materialize = (|| -> Result<Vec<JsonValue>, ProviderError> {
            std::fs::create_dir_all(&dir).map_err(|e| ProviderError::Parse {
                file: sources[0].path.clone(),
                message: format!("could not materialize C snapshot: {e}"),
            })?;
            for source in sources {
                if source.path.split('/').any(|part| part == "..") {
                    return Err(ProviderError::Parse {
                        file: source.path.clone(),
                        message: "snapshot path escapes the materialized directory".to_string(),
                    });
                }
                let dest = dir.join(&source.path);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| ProviderError::Parse {
                        file: source.path.clone(),
                        message: format!("could not materialize C snapshot: {e}"),
                    })?;
                }
                std::fs::write(&dest, &source.text).map_err(|e| ProviderError::Parse {
                    file: source.path.clone(),
                    message: format!("could not materialize C snapshot: {e}"),
                })?;
            }
            let mut asts = Vec::with_capacity(sources.len());
            for source in sources {
                if source.path.ends_with(".c") {
                    asts.push(self.clang_ast(
                        &clang_target,
                        &dir.join(&source.path),
                        &source.path,
                    )?);
                } else {
                    asts.push(JsonValue::Null);
                }
            }
            Ok(asts)
        })();
        let _ = std::fs::remove_dir_all(&dir);
        let asts = materialize?;

        let mut candidates: Vec<Candidate> = Vec::new();
        for (index, source) in sources.iter().enumerate() {
            if asts[index].is_null() {
                continue;
            }
            candidates.extend(collect_candidates(index, source, &asts[index]));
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
        let mut lowerer = Lowerer::new(source, model);
        let body = lowerer.lower_function(&picked.func, &picked.qualified)?;
        let meta = CTranslationMeta {
            symbol: picked.qualified.clone(),
            module: module_of(&source.path),
            function: picked.name.clone(),
            clang_version,
            target: self.target.clone(),
            clang_target,
            long_width: model.long_width,
            char_signed: model.char_signed,
            std: C_STD_PIN.to_string(),
            files: sources
                .iter()
                .map(|s| (s.path.clone(), sha256_hex(&s.text)))
                .collect(),
            guarded_conversions: lowerer.guarded_conversions,
            promotions: lowerer.promotions,
        };
        Ok((body, meta))
    }
}

impl TypedBodyProvider for CScalarBodyProvider {
    fn load(&self, sources: &[SourceFile], symbol: &str) -> Result<TypedBody, ProviderError> {
        Ok(self.load_with_meta(sources, symbol)?.0)
    }
}

/// One top-level function definition found in a Clang AST.
struct Candidate {
    source_index: usize,
    qualified: String,
    name: String,
    func: JsonValue,
}

/// Collect definitions (FunctionDecl with a body) among the
/// direct children of the translation unit.
fn collect_candidates(source_index: usize, source: &SourceFile, ast: &JsonValue) -> Vec<Candidate> {
    let module = module_of(&source.path);
    let mut out = Vec::new();
    for child in node_children(ast) {
        if node_kind(&child) != "FunctionDecl" {
            continue;
        }
        let Some(name) = child.get("name").and_then(JsonValue::as_str) else {
            continue;
        };
        let has_body = node_children(&child)
            .iter()
            .any(|c| node_kind(c) == "CompoundStmt");
        if !has_body {
            continue;
        }
        out.push(Candidate {
            source_index,
            qualified: format!("{module}.{name}"),
            name: name.to_string(),
            func: child,
        });
    }
    out
}

/// Lowering state for one function: C variable types in scope,
/// possibly-uninitialized names, the return type, and the
/// profile counters published in the translation meta.
struct Lowerer {
    file: String,
    text: String,
    model: CTarget,
    vars: BTreeMap<String, CType>,
    uninit: BTreeSet<String>,
    return_type: CType,
    guarded_conversions: usize,
    promotions: usize,
}

impl Lowerer {
    fn new(source: &SourceFile, model: CTarget) -> Self {
        Self {
            file: source.path.clone(),
            text: source.text.clone(),
            model,
            vars: BTreeMap::new(),
            uninit: BTreeSet::new(),
            return_type: CType::int_ty(),
            guarded_conversions: 0,
            promotions: 0,
        }
    }

    fn err(&self, node: &JsonValue, construct: impl Into<String>) -> ProviderError {
        unsupported(
            &self.file,
            Some(span_of(&self.file, &self.text, node)),
            construct,
        )
    }

    fn ctype_of(&self, node: &JsonValue) -> Result<CType, ProviderError> {
        let (qual, desugared) = node_types(node);
        parse_c_type(&qual, &desugared, self.model).map_err(|bad| {
            self.err(
                node,
                format!(
                    "type `{bad}` is outside the c scalar profile \
                     (only _Bool/integer scalars at target widths are modelled)"
                ),
            )
        })
    }

    /// Model one C conversion `from -> to` (cast, promotion to a
    /// common type, assignment/return conversion). Value-
    /// preserving conversions are the identity; `_Bool`
    /// conversion is `!= 0`; every other conversion uses the
    /// guarded encoding at the target width, admitting exactly
    /// the inputs whose value survives the conversion.
    fn convert(&mut self, expr: IrExpr, from: CType, to: CType) -> IrExpr {
        if to.is_bool {
            return IrExpr::If {
                cond: Box::new(IrExpr::bin(BinOpKind::Ne, expr, IrExpr::Int(0), None)),
                then: Box::new(IrExpr::Int(1)),
                else_: Box::new(IrExpr::Int(0)),
            };
        }
        if from.is_bool {
            return expr;
        }
        let (from_min, from_max) = from.range();
        let (to_min, to_max) = to.range();
        if from_min >= to_min && from_max <= to_max {
            return expr;
        }
        self.guarded_conversions += 1;
        IrExpr::bin(BinOpKind::Add, expr, IrExpr::Int(0), Some(to.scalar()))
    }

    /// Convert with integer promotion counted when the source
    /// rank is lifted to `int` (or to the common type above it).
    fn promote_convert(&mut self, expr: IrExpr, from: CType, to: CType) -> IrExpr {
        if promote(from) != from && to.rank > from.rank {
            self.promotions += 1;
        }
        self.convert(expr, from, to)
    }

    fn lower_function(
        &mut self,
        func: &JsonValue,
        qualified: &str,
    ) -> Result<TypedBody, ProviderError> {
        let (qual, desugared) = node_types(func);
        let fn_type = if desugared.trim().is_empty() {
            qual.as_str()
        } else {
            desugared.as_str()
        };
        if fn_type.contains("...") {
            return Err(self.err(
                func,
                "variadic function: ellipsis parameters are outside the c scalar profile",
            ));
        }
        let return_text = fn_type
            .split(" (")
            .next()
            .unwrap_or(fn_type)
            .trim()
            .to_string();
        let return_type = parse_c_type(&return_text, "", self.model).map_err(|bad| {
            self.err(
                func,
                format!(
                    "return type `{bad}` is outside the c scalar profile \
                     (only _Bool/integer scalar returns are modelled; \
                     void/pointer/float returns are gaps)"
                ),
            )
        })?;
        self.return_type = return_type;

        let children = node_children(func);
        let mut params: Vec<ScalarParam> = Vec::new();
        let mut compound: Option<JsonValue> = None;
        for child in &children {
            match node_kind(child) {
                "ParmVarDecl" => {
                    let name = child
                        .get("name")
                        .and_then(JsonValue::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if name.is_empty() {
                        return Err(self.err(
                            child,
                            "unnamed parameter: a definition parameter must be named",
                        ));
                    }
                    if name == "out" {
                        return Err(self.err(
                            child,
                            "parameter named `out` collides with the contract \
                             result name and is refused",
                        ));
                    }
                    if params.iter().any(|p: &ScalarParam| p.name == name) {
                        return Err(self.err(child, format!("duplicate parameter `{name}`")));
                    }
                    let ty = self.ctype_of(child)?;
                    self.vars.insert(name.clone(), ty);
                    params.push(ScalarParam {
                        name,
                        ty: if ty.is_bool {
                            ScalarType::Bool
                        } else {
                            ty.scalar()
                        },
                        span: span_of(&self.file, &self.text, child),
                    });
                }
                "CompoundStmt" => compound = Some(child.clone()),
                _ => {}
            }
        }
        let Some(compound) = compound else {
            return Err(self.err(
                func,
                "function declaration without a body is outside the c scalar profile",
            ));
        };
        let body = self.lower_block(&compound)?;
        if !stmts_always_exit(&body) {
            return Err(self.err(
                func,
                "function may fall off the end without returning: \
                 reaching the closing brace of a non-void function is \
                 undefined behaviour in C and is not modelled",
            ));
        }
        let begin = node_offset(func).unwrap_or(0);
        let end = func
            .get("range")
            .and_then(|r| r.get("end"))
            .and_then(|e| {
                Some((
                    e.get("offset")?.as_u64()? as usize,
                    e.get("tokLen")?.as_u64().unwrap_or(1) as usize,
                ))
            })
            .unwrap_or((begin, 0));
        let slice_end = (end.0 + end.1).min(self.text.len());
        let digest_text = &self.text[begin.min(self.text.len())..slice_end];
        Ok(TypedBody {
            symbol: qualified.to_string(),
            file: self.file.clone(),
            span: span_of(&self.file, &self.text, func),
            params,
            self_fields: Vec::new(),
            return_type: if return_type.is_bool {
                ScalarType::Bool
            } else {
                return_type.scalar()
            },
            body,
            body_digest: sha256_hex(digest_text),
            profile: C_PROFILE_ID.to_string(),
        })
    }
}

/// Whether every path through `stmts` ends in `return`.
fn stmts_always_exit(stmts: &[IrStmt]) -> bool {
    match stmts.last() {
        Some(IrStmt::Return(_)) => true,
        Some(IrStmt::If { then, else_, .. }) => stmts_always_exit(then) && stmts_always_exit(else_),
        _ => false,
    }
}

impl Lowerer {
    /// Lower a compound statement with block scoping: names
    /// declared inside do not leak, and outer types never change.
    fn lower_block(&mut self, node: &JsonValue) -> Result<Vec<IrStmt>, ProviderError> {
        let saved_vars = self.vars.clone();
        let saved_uninit = self.uninit.clone();
        let mut out = Vec::new();
        let mut result: Result<(), ProviderError> = Ok(());
        for child in node_children(node) {
            match self.lower_stmt(&child) {
                Ok(mut stmts) => out.append(&mut stmts),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        self.vars = saved_vars;
        self.uninit = saved_uninit;
        result?;
        Ok(out)
    }

    /// Lower one branch of an `if` (a block or a single statement),
    /// restoring the pre-branch scope afterwards.
    fn lower_branch(&mut self, node: &JsonValue) -> Result<Vec<IrStmt>, ProviderError> {
        if node_kind(node) == "CompoundStmt" {
            return self.lower_block(node);
        }
        let saved_vars = self.vars.clone();
        let saved_uninit = self.uninit.clone();
        let result = self.lower_stmt(node);
        self.vars = saved_vars;
        self.uninit = saved_uninit;
        result
    }

    fn lower_stmt(&mut self, node: &JsonValue) -> Result<Vec<IrStmt>, ProviderError> {
        match node_kind(node) {
            "CompoundStmt" => self.lower_block(node),
            "NullStmt" => Ok(Vec::new()),
            "ReturnStmt" => {
                let children = node_children(node);
                let Some(expr_node) = children.first() else {
                    return Err(self.err(
                        node,
                        "return without a value is outside the c scalar profile",
                    ));
                };
                let (expr, ty) = self.lower_expr(expr_node)?;
                let value = self.convert(expr, ty, self.return_type);
                Ok(vec![IrStmt::Return(value)])
            }
            "IfStmt" => {
                let children = node_children(node);
                if children.len() < 2 {
                    return Err(self.err(node, "malformed if statement in clang AST"));
                }
                let (cond, _cond_ty) = self.lower_expr(&children[0])?;
                let then = self.lower_branch(&children[1])?;
                let else_ = if children.len() > 2 {
                    self.lower_branch(&children[2])?
                } else {
                    Vec::new()
                };
                Ok(vec![IrStmt::If { cond, then, else_ }])
            }
            "DeclStmt" => {
                let mut out = Vec::new();
                for decl in node_children(node) {
                    out.extend(self.lower_decl(&decl)?);
                }
                Ok(out)
            }
            "BinaryOperator" => {
                let opcode = node
                    .get("opcode")
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default();
                if opcode == "=" {
                    Ok(vec![self.lower_assignment(node)?])
                } else {
                    // Pure expression statement: evaluate for gaps
                    // (calls, unsupported operators), discard value.
                    let _ = self.lower_expr(node)?;
                    Ok(Vec::new())
                }
            }
            "CompoundAssignOperator" => Ok(vec![self.lower_compound_assignment(node)?]),
            "ForStmt" | "WhileStmt" | "DoStmt" => Err(self.err(
                node,
                "loops are outside the c scalar profile \
                 (unbounded iteration is not modelled; use BMC over a step function)",
            )),
            "SwitchStmt" => Err(self.err(
                node,
                "switch statements are outside the c scalar profile (use if/else)",
            )),
            "GotoStmt" | "IndirectGotoStmt" | "BreakStmt" | "ContinueStmt" | "AttributedStmt"
            | "LabelStmt" => Err(self.err(
                node,
                format!(
                    "statement `{}` is outside the c scalar profile",
                    node_kind(node)
                ),
            )),
            _ => {
                // Expression statement (possibly a call): lowering
                // refuses calls and other unsupported expressions.
                let _ = self.lower_expr(node)?;
                Ok(Vec::new())
            }
        }
    }

    fn lower_decl(&mut self, decl: &JsonValue) -> Result<Vec<IrStmt>, ProviderError> {
        if node_kind(decl) != "VarDecl" {
            return Err(self.err(
                decl,
                format!(
                    "declaration `{}` is outside the c scalar profile \
                     (only scalar local variables are modelled)",
                    node_kind(decl)
                ),
            ));
        }
        let name = decl
            .get("name")
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .to_string();
        if name.is_empty() || name == "out" {
            return Err(self.err(
                decl,
                "local declaration without a usable name is outside the c scalar profile",
            ));
        }
        let ty = self.ctype_of(decl)?;
        let children = node_children(decl);
        self.vars.insert(name.clone(), ty);
        if let Some(init) = children.first() {
            if node_kind(init) == "InitListExpr" {
                return Err(self.err(
                    init,
                    "initializer lists are outside the c scalar profile (no aggregates)",
                ));
            }
            let (expr, from) = self.lower_expr(init)?;
            let value = self.convert(expr, from, ty);
            self.uninit.remove(&name);
            Ok(vec![IrStmt::Let { name, expr: value }])
        } else {
            // Declared without an initializer: reading it before
            // an assignment is undefined behaviour in C, so any
            // such use is refused below instead of modelled.
            self.uninit.insert(name);
            Ok(Vec::new())
        }
    }

    /// Variable name targeted by an assignment lhs (through
    /// parens and lvalue casts), if it is a plain local/parameter.
    fn lhs_name(&self, node: &JsonValue) -> Option<String> {
        match node_kind(node) {
            "DeclRefExpr" => node
                .get("referencedDecl")
                .and_then(|d| d.get("name"))
                .and_then(JsonValue::as_str)
                .map(str::to_string),
            "ParenExpr" => node_children(node).first().and_then(|c| self.lhs_name(c)),
            "ImplicitCastExpr" => node_children(node).first().and_then(|c| self.lhs_name(c)),
            _ => None,
        }
    }

    fn lower_assignment(&mut self, node: &JsonValue) -> Result<IrStmt, ProviderError> {
        let children = node_children(node);
        if children.len() != 2 {
            return Err(self.err(node, "malformed assignment in clang AST"));
        }
        let Some(name) = self.lhs_name(&children[0]) else {
            return Err(self.err(
                &children[0],
                "assignment target is outside the c scalar profile \
                 (only plain scalar variables are modelled; no dereference/index/member stores)",
            ));
        };
        let Some(var_ty) = self.vars.get(&name).copied() else {
            return Err(self.err(
                &children[0],
                format!("assignment to undeclared or non-scalar variable `{name}`"),
            ));
        };
        let (expr, from) = self.lower_expr(&children[1])?;
        let value = self.convert(expr, from, var_ty);
        self.uninit.remove(&name);
        Ok(IrStmt::Assign { name, expr: value })
    }

    fn lower_compound_assignment(&mut self, node: &JsonValue) -> Result<IrStmt, ProviderError> {
        let opcode = node
            .get("opcode")
            .and_then(JsonValue::as_str)
            .unwrap_or_default();
        let op = match opcode {
            "+=" => BinOpKind::Add,
            "-=" => BinOpKind::Sub,
            "*=" => BinOpKind::Mul,
            _ => {
                return Err(self.err(
                    node,
                    format!(
                        "compound assignment `{opcode}` is outside the c scalar profile \
                         (only +=, -= and *= are modelled)"
                    ),
                ));
            }
        };
        let children = node_children(node);
        if children.len() != 2 {
            return Err(self.err(node, "malformed compound assignment in clang AST"));
        }
        let Some(name) = self.lhs_name(&children[0]) else {
            return Err(self.err(
                &children[0],
                "compound assignment target is outside the c scalar profile \
                 (only plain scalar variables are modelled)",
            ));
        };
        let Some(var_ty) = self.vars.get(&name).copied() else {
            return Err(self.err(
                &children[0],
                format!("compound assignment to undeclared or non-scalar variable `{name}`"),
            ));
        };
        if self.uninit.contains(&name) {
            return Err(self.err(
                node,
                format!(
                    "compound assignment reads `{name}` before any assignment: \
                     its value is indeterminate (undefined behaviour in C)"
                ),
            ));
        }
        let (rhs, rhs_ty) = self.lower_binary_operand(&children[1])?;
        let common = usual_conversions(var_ty, rhs_ty, self.model);
        let lhs = self.promote_convert(IrExpr::Var(name.clone()), var_ty, common);
        let rhs = self.promote_convert(rhs, rhs_ty, common);
        let combined = IrExpr::bin(op, lhs, rhs, Some(common.scalar()));
        let value = self.convert(combined, common, var_ty);
        Ok(IrStmt::Assign { name, expr: value })
    }
}

impl Lowerer {
    /// Lower a binary operand, seeing through Clang's implicit
    /// conversion wrappers so this frontend applies the usual
    /// arithmetic conversions itself from the operand types.
    fn lower_binary_operand(&mut self, node: &JsonValue) -> Result<(IrExpr, CType), ProviderError> {
        if node_kind(node) == "ImplicitCastExpr" {
            let cast = node
                .get("castKind")
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            if matches!(cast, "IntegralCast" | "IntegralToBoolean") {
                let children = node_children(node);
                let Some(inner) = children.first() else {
                    return Err(self.err(node, "malformed implicit cast in clang AST"));
                };
                // Peel one wrapper per recursion level.
                let inner = inner.clone();
                return self.lower_binary_operand(&inner);
            }
        }
        self.lower_expr(node)
    }

    fn cast_kind(node: &JsonValue) -> &str {
        node.get("castKind")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
    }

    fn lower_cast(&mut self, node: &JsonValue) -> Result<(IrExpr, CType), ProviderError> {
        let cast = Self::cast_kind(node).to_string();
        let children = node_children(node);
        let Some(inner) = children.first() else {
            return Err(self.err(node, "malformed cast in clang AST"));
        };
        match cast.as_str() {
            "LValueToRValue" => {
                let (expr, _from) = self.lower_expr(inner)?;
                let to = self.ctype_of(node)?;
                Ok((expr, to))
            }
            "IntegralCast"
            | "IntegralToBoolean"
            | "BooleanToSignedIntegral"
            | "BooleanToUnsignedIntegral" => {
                let (expr, from) = self.lower_expr(inner)?;
                let to = self.ctype_of(node)?;
                Ok((self.convert(expr, from, to), to))
            }
            _ => Err(self.err(
                node,
                format!(
                    "cast `{cast}` is outside the c scalar profile \
                     (only integer-to-integer and integer-to-_Bool casts are modelled; \
                     no pointer/memory casts)"
                ),
            )),
        }
    }

    fn lower_expr(&mut self, node: &JsonValue) -> Result<(IrExpr, CType), ProviderError> {
        match node_kind(node) {
            "ImplicitCastExpr" | "CStyleCastExpr" | "CXXStaticCastExpr" => self.lower_cast(node),
            "ParenExpr" | "ConstantExpr" => {
                let children = node_children(node);
                let Some(inner) = children.first() else {
                    return Err(self.err(node, "malformed parenthesized expression"));
                };
                self.lower_expr(inner)
            }
            "IntegerLiteral" | "CharacterLiteral" => {
                let raw = node
                    .get("value")
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default();
                let value: i128 = raw.parse().map_err(|_| {
                    self.err(
                        node,
                        format!("integer literal `{raw}` is outside the host i128 envelope"),
                    )
                })?;
                let ty = self.ctype_of(node)?;
                Ok((IrExpr::Int(value), ty))
            }
            "DeclRefExpr" => {
                let name = node
                    .get("referencedDecl")
                    .and_then(|d| d.get("name"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default()
                    .to_string();
                if self.uninit.contains(&name) {
                    return Err(self.err(
                        node,
                        format!(
                            "variable `{name}` may be read before assignment: \
                             its value is indeterminate (undefined behaviour in C)"
                        ),
                    ));
                }
                match self.vars.get(&name) {
                    Some(ty) => Ok((IrExpr::Var(name), *ty)),
                    None => Err(self.err(
                        node,
                        format!(
                            "name `{name}` is not a demonstrated scalar variable of this function \
                             (undeclared, global, enum constant or member access is outside the profile)"
                        ),
                    )),
                }
            }
            "BinaryOperator" => self.lower_binary_operator(node),
            "UnaryOperator" => self.lower_unary_operator(node),
            "ConditionalOperator" => self.lower_conditional(node),
            "CallExpr" => Err(self.err(
                node,
                "call without a contract is outside the c scalar profile \
                 (callee summaries are not modelled; the call cannot be verified)",
            )),
            "ArraySubscriptExpr" => Err(self.err(
                node,
                "array subscript is outside the c scalar profile (no memory is modelled)",
            )),
            "MemberExpr" => Err(self.err(
                node,
                "member access is outside the c scalar profile (no aggregates are modelled)",
            )),
            "FloatingLiteral" => Err(self.err(
                node,
                "floating-point literals are outside the c scalar profile",
            )),
            "StringLiteral" => {
                Err(self.err(node, "string literals are outside the c scalar profile"))
            }
            "InitListExpr" => Err(self.err(
                node,
                "initializer lists are outside the c scalar profile (no aggregates)",
            )),
            "CompoundAssignOperator" => Err(self.err(
                node,
                "compound assignment as a subexpression is outside the c scalar profile \
                 (use it as a statement)",
            )),
            other => Err(self.err(
                node,
                format!(
                    "expression `{other}` is outside the c scalar profile \
                     (pointers, memory and unmodelled constructs are refused, never guessed)"
                ),
            )),
        }
    }

    fn lower_binary_operator(
        &mut self,
        node: &JsonValue,
    ) -> Result<(IrExpr, CType), ProviderError> {
        let opcode = node
            .get("opcode")
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .to_string();
        let children = node_children(node);
        if children.len() != 2 {
            return Err(self.err(node, "malformed binary operator in clang AST"));
        }
        match opcode.as_str() {
            "&&" | "||" => {
                let (lhs, _lt) = self.lower_expr(&children[0])?;
                let (rhs, _rt) = self.lower_expr(&children[1])?;
                let op = if opcode == "&&" {
                    BinOpKind::And
                } else {
                    BinOpKind::Or
                };
                Ok((IrExpr::bin(op, lhs, rhs, None), CType::int_ty()))
            }
            "+" | "-" | "*" | "<" | "<=" | ">" | ">=" | "==" | "!=" => {
                let (lhs, lhs_ty) = self.lower_binary_operand(&children[0])?;
                let (rhs, rhs_ty) = self.lower_binary_operand(&children[1])?;
                let common = usual_conversions(lhs_ty, rhs_ty, self.model);
                let lhs = self.promote_convert(lhs, lhs_ty, common);
                let rhs = self.promote_convert(rhs, rhs_ty, common);
                let (op, width, result_ty) = match opcode.as_str() {
                    "+" => (BinOpKind::Add, Some(common.scalar()), common),
                    "-" => (BinOpKind::Sub, Some(common.scalar()), common),
                    "*" => (BinOpKind::Mul, Some(common.scalar()), common),
                    "<" => (BinOpKind::Lt, None, CType::int_ty()),
                    "<=" => (BinOpKind::Le, None, CType::int_ty()),
                    ">" => (BinOpKind::Gt, None, CType::int_ty()),
                    ">=" => (BinOpKind::Ge, None, CType::int_ty()),
                    "==" => (BinOpKind::Eq, None, CType::int_ty()),
                    _ => (BinOpKind::Ne, None, CType::int_ty()),
                };
                Ok((IrExpr::bin(op, lhs, rhs, width), result_ty))
            }
            "=" => Err(self.err(
                node,
                "assignment as a subexpression is outside the c scalar profile \
                 (use it as a statement)",
            )),
            _ => Err(self.err(
                node,
                format!(
                    "operator `{opcode}` is outside the c scalar profile \
                     (division/modulo by zero and INT_MIN / -1 are undefined behaviour in C; \
                     shifts and bitwise operators are not modelled)"
                ),
            )),
        }
    }

    fn lower_unary_operator(&mut self, node: &JsonValue) -> Result<(IrExpr, CType), ProviderError> {
        let opcode = node
            .get("opcode")
            .and_then(JsonValue::as_str)
            .unwrap_or_default();
        let children = node_children(node);
        let Some(inner) = children.first() else {
            return Err(self.err(node, "malformed unary operator in clang AST"));
        };
        match opcode {
            "-" => {
                let (expr, ty) = self.lower_binary_operand(inner)?;
                let promoted = promote(ty);
                let value = self.promote_convert(expr, ty, promoted);
                // `0 - x` at the promoted width: the shared
                // checked-subtraction guard excludes INT_MIN
                // negation, which is undefined behaviour in C.
                Ok((
                    IrExpr::bin(
                        BinOpKind::Sub,
                        IrExpr::Int(0),
                        value,
                        Some(promoted.scalar()),
                    ),
                    promoted,
                ))
            }
            "+" => {
                let (expr, ty) = self.lower_binary_operand(inner)?;
                let promoted = promote(ty);
                Ok((self.promote_convert(expr, ty, promoted), promoted))
            }
            "!" => {
                let (expr, _ty) = self.lower_expr(inner)?;
                Ok((IrExpr::Not(Box::new(expr)), CType::int_ty()))
            }
            _ => Err(self.err(
                node,
                format!(
                    "unary operator `{opcode}` is outside the c scalar profile \
                     (bitwise complement, ++/--, address-of and dereference are not modelled)"
                ),
            )),
        }
    }

    fn lower_conditional(&mut self, node: &JsonValue) -> Result<(IrExpr, CType), ProviderError> {
        let children = node_children(node);
        if children.len() != 3 {
            return Err(self.err(
                node,
                "conditional with an omitted middle operand is outside the c scalar profile",
            ));
        }
        let (cond, _cond_ty) = self.lower_expr(&children[0])?;
        let (then_expr, then_ty) = self.lower_binary_operand(&children[1])?;
        let (else_expr, else_ty) = self.lower_binary_operand(&children[2])?;
        let common = usual_conversions(then_ty, else_ty, self.model);
        let then_expr = self.promote_convert(then_expr, then_ty, common);
        let else_expr = self.promote_convert(else_expr, else_ty, common);
        Ok((
            IrExpr::If {
                cond: Box::new(cond),
                then: Box::new(then_expr),
                else_: Box::new(else_expr),
            },
            common,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lp64() -> CTarget {
        CTarget {
            long_width: 64,
            char_signed: true,
        }
    }

    fn llp64() -> CTarget {
        CTarget {
            long_width: 32,
            char_signed: true,
        }
    }

    #[test]
    fn promotions_lift_small_types_to_int() {
        let uchar = parse_c_type("unsigned char", "", lp64()).expect("uchar");
        assert_eq!(promote(uchar), CType::int_ty());
        let schar = parse_c_type("signed char", "", lp64()).expect("schar");
        assert_eq!(promote(schar), CType::int_ty());
        assert_eq!(promote(CType::bool_ty()), CType::int_ty());
        let uint = parse_c_type("unsigned int", "", lp64()).expect("uint");
        assert_eq!(promote(uint), uint);
    }

    #[test]
    fn usual_conversions_follow_rank_signedness_and_model() {
        let int = parse_c_type("int", "", lp64()).expect("int");
        let uint = parse_c_type("unsigned int", "", lp64()).expect("uint");
        let long = parse_c_type("long", "", lp64()).expect("long");
        let ulong = parse_c_type("unsigned long", "", lp64()).expect("ulong");
        let llong = parse_c_type("long long", "", lp64()).expect("llong");
        // LP64: int + unsigned int -> unsigned int.
        assert_eq!(usual_conversions(int, uint, lp64()), uint);
        // LP64: unsigned int + long -> long (long represents all uint).
        assert_eq!(usual_conversions(uint, long, lp64()), long);
        // LP64: long + unsigned long -> unsigned long.
        assert_eq!(usual_conversions(long, ulong, lp64()), ulong);
        // LP64: unsigned int + long long -> long long.
        assert_eq!(usual_conversions(uint, llong, lp64()), llong);
        // LLP64/ILP32: long is 32 bits, so unsigned int + long ->
        // unsigned long (signed rank wins the comparison but a
        // 32-bit long cannot represent every unsigned int, so the
        // unsigned counterpart of the signed type applies).
        let long32 = parse_c_type("long", "", llp64()).expect("long32");
        let ulong32 = parse_c_type("unsigned long", "", llp64()).expect("ulong32");
        assert_eq!(usual_conversions(uint, long32, llp64()), ulong32);
        assert_eq!(usual_conversions(int, long32, llp64()), long32);
    }

    #[test]
    fn type_parsing_rejects_non_scalars() {
        for bad in [
            "int *", "double", "void", "float", "struct S", "enum E", "int [4]",
        ] {
            assert!(parse_c_type(bad, "", lp64()).is_err(), "{bad}");
        }
        // Desugared typedefs resolve to fundamental types.
        let ty = parse_c_type("size_t", "unsigned long", lp64()).expect("size_t");
        assert_eq!(ty.scalar(), ScalarType::U64);
        let ty = parse_c_type("myint", "int", lp64()).expect("typedef");
        assert_eq!(ty.scalar(), ScalarType::I32);
    }
}
