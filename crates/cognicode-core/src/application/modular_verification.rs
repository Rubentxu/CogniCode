//! Use case: modular refinement verification (AFV-03).
//!
//! Orchestrates the AFV-01 ports and the AFV-03 domain module:
//! every callee is proved first with the existing scalar checker
//! ([`check_contract`]); only a `ProvedInModel` callee enters the
//! [`SummaryRegistry`]. The caller is then checked against those
//! summaries. A callee that is not proved therefore surfaces as
//! an `UnknownCallee` obligation — never as an assumed summary.
//!
//! The manifest is the declarative surface of the slice: bodies
//! in a small explicit JSON vocabulary ([`ManifestBody`]) that
//! converts to the AFV-01 IR, contract texts in the small AFV-01
//! property DSL (parsed to ASTs, never evaluated as text), and
//! call applications pinning callee identity + digest. (The IR's
//! own serde tagging cannot represent nested tuple variants, so
//! the manifest owns its stable shapes instead of borrowing
//! them.)

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::domain::verification::port::SmtSolver;
use crate::domain::verification::{
    BinOpKind, CallApplication, Contract, ContractDeclaration, Expr, LogicalState, ModularReport,
    PROFILE_ID, ScalarParam, ScalarType, SourceSpan, Stmt, SummaryRegistry, SymbolIdentity,
    TypedBody, VerificationReport, check_contract, check_modular_caller, parse_expr, sha256_hex,
};

/// Why the use case could not produce reports at all.
#[derive(Debug)]
pub enum ModularVerifyError {
    /// A contract or call-argument text does not parse in the DSL.
    Contract(crate::domain::verification::ContractError),
    /// Structural mismatch (identity, arity, malformed manifest).
    Invalid(String),
}

impl fmt::Display for ModularVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Contract(e) => write!(f, "{e}"),
            Self::Invalid(msg) => write!(f, "invalid modular program: {msg}"),
        }
    }
}

impl std::error::Error for ModularVerifyError {}

impl From<crate::domain::verification::ContractError> for ModularVerifyError {
    fn from(error: crate::domain::verification::ContractError) -> Self {
        Self::Contract(error)
    }
}

/// Manifest parameter: a name and a scalar type (`"i32"`,
/// `"usize"`, `"bool"`, or an enum object). Spans are synthesized
/// at conversion; the manifest carries no line identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestParam {
    pub name: String,
    pub ty: ScalarType,
}

/// Manifest integer: serde_json has no i128, so this wrapper
/// accepts a JSON number (`i64`/`u64`) or a decimal string and
/// serialises back as a number whenever one suffices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManifestInt(pub i128);

impl Serialize for ManifestInt {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Ok(v) = i64::try_from(self.0) {
            serializer.serialize_i64(v)
        } else if let Ok(v) = u64::try_from(self.0) {
            serializer.serialize_u64(v)
        } else {
            serializer.serialize_str(&self.0.to_string())
        }
    }
}

impl<'de> Deserialize<'de> for ManifestInt {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = ManifestInt;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an integer (JSON number or decimal string)")
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(ManifestInt(i128::from(v)))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(ManifestInt(i128::from(v)))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                v.parse::<i128>()
                    .map(ManifestInt)
                    .map_err(|_| E::custom(format!("invalid integer text `{v}`")))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

impl From<i128> for ManifestInt {
    fn from(value: i128) -> Self {
        Self(value)
    }
}

/// Manifest expression vocabulary (all struct variants; converts
/// losslessly to the AFV-01 `Expr`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManifestExpr {
    Int {
        value: ManifestInt,
    },
    Bool {
        value: bool,
    },
    Var {
        name: String,
    },
    Bin {
        op: BinOpKind,
        lhs: Box<ManifestExpr>,
        rhs: Box<ManifestExpr>,
        #[serde(default)]
        width: Option<ScalarType>,
    },
    Not {
        inner: Box<ManifestExpr>,
    },
    Neg {
        inner: Box<ManifestExpr>,
    },
    If {
        cond: Box<ManifestExpr>,
        then: Box<ManifestExpr>,
        else_: Box<ManifestExpr>,
    },
}

/// Manifest statement vocabulary (converts to AFV-01 `Stmt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManifestStmt {
    Let {
        name: String,
        expr: ManifestExpr,
    },
    Assign {
        name: String,
        expr: ManifestExpr,
    },
    If {
        cond: ManifestExpr,
        then: Vec<ManifestStmt>,
        else_: Vec<ManifestStmt>,
    },
    Return {
        expr: ManifestExpr,
    },
    /// Modelled exception exit (AFV-14). Additive: manifests
    /// without it deserialize unchanged.
    Raise {
        exception: String,
    },
}

/// One manifest body: symbol, signature and statements in the
/// manifest vocabulary. Converts to a `TypedBody` whose spans
/// are synthesized (`file` or the symbol, line 0) and whose
/// digest is recomputed — manifest identity never comes from
/// client-supplied digests or lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestBody {
    pub symbol: String,
    #[serde(default)]
    pub file: String,
    pub params: Vec<ManifestParam>,
    #[serde(default)]
    pub self_fields: Vec<ManifestParam>,
    pub return_type: ScalarType,
    pub body: Vec<ManifestStmt>,
}

fn manifest_span(file: &str) -> SourceSpan {
    SourceSpan {
        file: file.to_string(),
        start_line: 0,
        start_column: 0,
        end_line: 0,
        end_column: 0,
    }
}

fn manifest_expr_to_expr(expr: &ManifestExpr) -> Expr {
    match expr {
        ManifestExpr::Int { value } => Expr::Int(value.0),
        ManifestExpr::Bool { value } => Expr::Bool(*value),
        ManifestExpr::Var { name } => Expr::Var(name.clone()),
        ManifestExpr::Bin {
            op,
            lhs,
            rhs,
            width,
        } => Expr::bin(
            *op,
            manifest_expr_to_expr(lhs),
            manifest_expr_to_expr(rhs),
            width.clone(),
        ),
        ManifestExpr::Not { inner } => Expr::Not(Box::new(manifest_expr_to_expr(inner))),
        ManifestExpr::Neg { inner } => Expr::Neg(Box::new(manifest_expr_to_expr(inner))),
        ManifestExpr::If { cond, then, else_ } => Expr::If {
            cond: Box::new(manifest_expr_to_expr(cond)),
            then: Box::new(manifest_expr_to_expr(then)),
            else_: Box::new(manifest_expr_to_expr(else_)),
        },
    }
}

fn manifest_stmt_to_stmt(stmt: &ManifestStmt) -> Stmt {
    match stmt {
        ManifestStmt::Let { name, expr } => Stmt::Let {
            name: name.clone(),
            expr: manifest_expr_to_expr(expr),
        },
        ManifestStmt::Assign { name, expr } => Stmt::Assign {
            name: name.clone(),
            expr: manifest_expr_to_expr(expr),
        },
        ManifestStmt::If { cond, then, else_ } => Stmt::If {
            cond: manifest_expr_to_expr(cond),
            then: then.iter().map(manifest_stmt_to_stmt).collect(),
            else_: else_.iter().map(manifest_stmt_to_stmt).collect(),
        },
        ManifestStmt::Return { expr } => Stmt::Return(manifest_expr_to_expr(expr)),
        ManifestStmt::Raise { exception } => Stmt::Raise {
            exception: exception.clone(),
        },
    }
}

fn expr_to_manifest(expr: &Expr) -> ManifestExpr {
    match expr {
        Expr::Int(value) => ManifestExpr::Int {
            value: ManifestInt(*value),
        },
        Expr::Bool(value) => ManifestExpr::Bool { value: *value },
        Expr::Var(name) => ManifestExpr::Var { name: name.clone() },
        Expr::BinOp {
            op,
            lhs,
            rhs,
            width,
        } => ManifestExpr::Bin {
            op: *op,
            lhs: Box::new(expr_to_manifest(lhs)),
            rhs: Box::new(expr_to_manifest(rhs)),
            width: width.clone(),
        },
        Expr::Not(inner) => ManifestExpr::Not {
            inner: Box::new(expr_to_manifest(inner)),
        },
        Expr::Neg(inner) => ManifestExpr::Neg {
            inner: Box::new(expr_to_manifest(inner)),
        },
        Expr::If { cond, then, else_ } => ManifestExpr::If {
            cond: Box::new(expr_to_manifest(cond)),
            then: Box::new(expr_to_manifest(then)),
            else_: Box::new(expr_to_manifest(else_)),
        },
    }
}

fn stmt_to_manifest(stmt: &Stmt) -> ManifestStmt {
    match stmt {
        Stmt::Let { name, expr } => ManifestStmt::Let {
            name: name.clone(),
            expr: expr_to_manifest(expr),
        },
        Stmt::Assign { name, expr } => ManifestStmt::Assign {
            name: name.clone(),
            expr: expr_to_manifest(expr),
        },
        Stmt::If { cond, then, else_ } => ManifestStmt::If {
            cond: expr_to_manifest(cond),
            then: then.iter().map(stmt_to_manifest).collect(),
            else_: else_.iter().map(stmt_to_manifest).collect(),
        },
        Stmt::Return(expr) => ManifestStmt::Return {
            expr: expr_to_manifest(expr),
        },
        Stmt::Raise { exception } => ManifestStmt::Raise {
            exception: exception.clone(),
        },
    }
}

impl ManifestBody {
    /// Convert to the AFV-01 typed body (spans synthesized,
    /// digest recomputed from the converted statements).
    #[must_use]
    pub fn to_typed_body(&self) -> TypedBody {
        let file = if self.file.is_empty() {
            self.symbol.clone()
        } else {
            self.file.clone()
        };
        let span = manifest_span(&file);
        let params: Vec<ScalarParam> = self
            .params
            .iter()
            .map(|p| ScalarParam {
                name: p.name.clone(),
                ty: p.ty.clone(),
                span: span.clone(),
            })
            .collect();
        let self_fields: Vec<ScalarParam> = self
            .self_fields
            .iter()
            .map(|p| ScalarParam {
                name: p.name.clone(),
                ty: p.ty.clone(),
                span: span.clone(),
            })
            .collect();
        let body: Vec<Stmt> = self.body.iter().map(manifest_stmt_to_stmt).collect();
        let body_digest = sha256_hex(&format!("{:?}", body));
        TypedBody {
            symbol: self.symbol.clone(),
            file: file.clone(),
            span,
            params,
            self_fields,
            return_type: self.return_type.clone(),
            body,
            body_digest,
            profile: PROFILE_ID.to_string(),
        }
    }

    /// Convert a typed body into the manifest vocabulary
    /// (spans dropped — they are not manifest identity).
    #[must_use]
    pub fn from_typed_body(body: &TypedBody) -> Self {
        let param = |p: &ScalarParam| ManifestParam {
            name: p.name.clone(),
            ty: p.ty.clone(),
        };
        Self {
            symbol: body.symbol.clone(),
            file: body.file.clone(),
            params: body.params.iter().map(param).collect(),
            self_fields: body.self_fields.iter().map(param).collect(),
            return_type: body.return_type.clone(),
            body: body.body.iter().map(stmt_to_manifest).collect(),
        }
    }
}

/// One manifest function: a manifest body plus its contract
/// texts (parsed by the DSL at verification time).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFunction {
    pub body: ManifestBody,
    pub pre: String,
    pub post: String,
}

impl ManifestFunction {
    /// Build from a typed body and contract texts.
    #[must_use]
    pub fn new(body: &TypedBody, pre: &str, post: &str) -> Self {
        Self {
            body: ManifestBody::from_typed_body(body),
            pre: pre.to_string(),
            post: post.to_string(),
        }
    }

    /// Convert the body to the AFV-01 typed body.
    #[must_use]
    pub fn typed_body(&self) -> TypedBody {
        self.body.to_typed_body()
    }
}

/// One manifest call: result variable, callee identity, optional
/// pinned digest (filled from the proved callee when absent), and
/// argument texts in the contract DSL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestCall {
    pub result: String,
    pub callee: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_digest: Option<String>,
    pub args: Vec<String>,
}

/// A whole modular program in the declarative manifest format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModularManifest {
    pub caller: ManifestFunction,
    pub callees: Vec<ManifestFunction>,
    pub calls: Vec<ManifestCall>,
}

/// Outcome: one AFV-01 report per callee (in manifest order) plus
/// the modular caller report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModularOutcome {
    pub callees: Vec<VerificationReport>,
    pub caller: ModularReport,
}

fn declaration_for(
    body: &TypedBody,
    pre: &str,
    post: &str,
) -> Result<ContractDeclaration, ModularVerifyError> {
    let contract = Contract::parse(pre, post)?;
    Ok(ContractDeclaration::from_body(body, contract)?)
}

/// Verify already-loaded typed bodies and contracts.
///
/// Callee proofs run first; only `ProvedInModel` callees are
/// registered as summaries. The caller report then decides by
/// identity + digest, call obligations and postcondition.
///
/// # Errors
/// [`ModularVerifyError::Contract`] if a contract fails to parse;
/// [`ModularVerifyError::Invalid`] if a call names a callee with
/// no body in `callees` (the *digest* mismatch case is not an
/// error: it is an invalidated obligation in the report).
pub fn verify_modular_bodies(
    caller: &TypedBody,
    caller_contract: &Contract,
    callees: &[(TypedBody, Contract)],
    calls: &[CallApplication],
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<ModularOutcome, ModularVerifyError> {
    let mut registry = SummaryRegistry::new();
    let mut callee_reports = Vec::new();
    for (body, contract) in callees {
        let declaration = ContractDeclaration::from_body(body, contract.clone())?;
        let report = check_contract(body, contract, solver, target, timeout_ms);
        if report.logical_state == LogicalState::ProvedInModel {
            registry.register_proved(body, declaration);
        }
        callee_reports.push(report);
    }
    for call in calls {
        if !callees
            .iter()
            .any(|(body, _)| body.symbol == call.callee.as_str())
        {
            return Err(ModularVerifyError::Invalid(format!(
                "call to `{}` has no callee body in the program",
                call.callee
            )));
        }
    }
    let caller_declaration = ContractDeclaration::from_body(caller, caller_contract.clone())?;
    let caller_report = check_modular_caller(
        caller,
        &caller_declaration,
        calls,
        &registry,
        solver,
        target,
        timeout_ms,
    );
    Ok(ModularOutcome {
        callees: callee_reports,
        caller: caller_report,
    })
}

/// Verify a declarative manifest (the CLI surface).
///
/// # Errors
/// [`ModularVerifyError`] when a contract/argument text does not
/// parse, or the manifest is structurally invalid. Solver and
/// invalidation outcomes are states in the reports, not errors.
pub fn verify_modular_manifest(
    manifest: &ModularManifest,
    target: &str,
    solver: &dyn SmtSolver,
    timeout_ms: u64,
) -> Result<ModularOutcome, ModularVerifyError> {
    let mut callees: Vec<(TypedBody, Contract)> = Vec::new();
    for callee in &manifest.callees {
        let contract = Contract::parse(&callee.pre, &callee.post)?;
        callees.push((callee.typed_body(), contract));
    }
    let caller_contract = Contract::parse(&manifest.caller.pre, &manifest.caller.post)?;
    // Provisional registry digests for calls that do not pin one:
    // the digest of the manifest declaration (registration inside
    // `verify_modular_bodies` recomputes the same value from the
    // same body+contract, so pinned and registered agree unless
    // the callee fails to prove, which surfaces as unknown).
    let mut calls: Vec<CallApplication> = Vec::new();
    for call in &manifest.calls {
        let callee_identity = SymbolIdentity::new(call.callee.clone())
            .map_err(|e| ModularVerifyError::Invalid(format!("call callee: {e}")))?;
        let expected_digest = match &call.expected_digest {
            Some(digest) => digest.clone(),
            None => {
                let found = callees
                    .iter()
                    .find(|(body, _)| body.symbol == call.callee)
                    .ok_or_else(|| {
                        ModularVerifyError::Invalid(format!(
                            "call to `{}` has no callee body in the manifest",
                            call.callee
                        ))
                    })?;
                declaration_for(&found.0, &found.1.pre_text, &found.1.post_text)?
                    .digest()
                    .to_string()
            }
        };
        let mut args = Vec::new();
        for text in &call.args {
            args.push(parse_expr(text)?);
        }
        calls.push(CallApplication {
            result_var: call.result.clone(),
            callee: callee_identity,
            expected_digest,
            args,
        });
    }
    let caller_body = manifest.caller.typed_body();
    verify_modular_bodies(
        &caller_body,
        &caller_contract,
        &callees,
        &calls,
        target,
        solver,
        timeout_ms,
    )
}
