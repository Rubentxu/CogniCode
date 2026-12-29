//! Modular refinement checking (AFV-03) — pure domain.
//!
//! Builds on the AFV-01 scalar profile ([`super::types`],
//! [`super::contract`], [`super::formula`]) without rewriting it:
//! a callee is proved once against its contract, its postcondition
//! plus overflow path condition become a *summary*, and callers are
//! checked against summaries alone (subtyping of call arguments is
//! the solver query "caller state implies callee precondition").
//!
//! One typed contract declaration serves every engine of this slice
//! family: [`ContractDeclaration`] wraps the AFV-01 [`Contract`]
//! (the same `Expr` ASTs, never re-parsed text) with the symbol
//! identity, the parameter signature, the read-set and a digest.
//! BMC (AFV-02) consumes the same declaration through
//! [`ContractDeclaration::contract`]; neither engine owns a second
//! contract vocabulary.
//!
//! A call site in this fragment is modelled explicitly, not by
//! evaluating text: the caller body uses a fresh result variable
//! (`Var(result_var)`, bound nowhere in the caller), and a
//! [`CallApplication`] declares the callee identity, the digest the
//! caller was proved against, and the argument expressions over
//! the caller's declared variables. Checked overflow inside the
//! callee travels in the summary as its path condition, so a call
//! argument that would overflow the callee violates the call
//! obligation exactly like a precondition break.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use super::contract::{Contract, ContractError};
use super::eval::{EvalError, Value, eval_body};
use super::formula::{build_query, execute};
use super::outcome::{ConfidenceBasis, LogicalState, sha256_hex};
use super::port::{SmtSolver, SolverError, SolverOutcome};
use super::types::Expr;
use super::types::{PROFILE_ID, ScalarParam, ScalarType, Stmt, TypedBody};

/// Why a symbol string is not a usable identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityError {
    pub message: String,
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid symbol identity: {}", self.message)
    }
}

impl std::error::Error for IdentityError {}

/// Qualified symbol identity (`step`, `QueuePolicy::admits`).
/// Identity is the qualified symbol: the bare name is not identity,
/// and source lines/spans never are.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SymbolIdentity(String);

impl SymbolIdentity {
    /// Validate and wrap a qualified symbol.
    ///
    /// # Errors
    /// [`IdentityError`] on an empty symbol, whitespace, or an empty
    /// `::` segment.
    pub fn new(symbol: impl Into<String>) -> Result<Self, IdentityError> {
        let symbol = symbol.into();
        let trimmed = symbol.trim();
        if trimmed.is_empty() {
            return Err(IdentityError {
                message: "symbol is empty".to_string(),
            });
        }
        if trimmed.chars().any(char::is_whitespace) {
            return Err(IdentityError {
                message: format!("symbol `{trimmed}` contains whitespace"),
            });
        }
        if trimmed.split("::").any(|seg| seg.is_empty()) {
            return Err(IdentityError {
                message: format!("symbol `{trimmed}` has an empty `::` segment"),
            });
        }
        Ok(Self(trimmed.to_string()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SymbolIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn type_signature(ty: &ScalarType) -> String {
    match ty {
        ScalarType::Enum {
            type_name,
            variant_count,
        } => format!("enum:{type_name}#{variant_count}"),
        _ => ty.name(),
    }
}

/// The single typed contract declaration shared by the scalar,
/// modular-refinement and BMC engines: AFV-01 [`Contract`] ASTs
/// plus identity, signature, read-set and digest. Spans are
/// provenance only and are excluded from the digest, so moving a
/// function in its file never changes the declaration identity,
/// while any pre/post/signature/read-set change does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractDeclaration {
    pub identity: SymbolIdentity,
    pub params: Vec<ScalarParam>,
    pub self_fields: Vec<ScalarParam>,
    pub return_type: ScalarType,
    contract: Contract,
    pub read_set: BTreeSet<String>,
    digest: String,
}

impl ContractDeclaration {
    /// Build a declaration, computing its digest.
    #[must_use]
    pub fn new(
        identity: SymbolIdentity,
        params: Vec<ScalarParam>,
        self_fields: Vec<ScalarParam>,
        return_type: ScalarType,
        contract: Contract,
        read_set: BTreeSet<String>,
    ) -> Self {
        let digest = declaration_digest(
            &identity,
            &params,
            &self_fields,
            &return_type,
            &contract,
            &read_set,
        );
        Self {
            identity,
            params,
            self_fields,
            return_type,
            contract,
            read_set,
            digest,
        }
    }

    /// Declaration for a typed body: signature and read-set are
    /// derived from the body (symbolic output and path condition),
    /// never trusted from the caller.
    ///
    /// # Errors
    /// [`ContractError`] if the contract mentions a variable the
    /// body does not declare (positions are 0: the texts parsed
    /// fine, the mismatch is structural).
    pub fn from_body(body: &TypedBody, contract: Contract) -> Result<Self, ContractError> {
        let identity = SymbolIdentity::new(body.symbol.clone()).map_err(|e| ContractError {
            position: 0,
            message: e.message,
        })?;
        let read_set = body_read_set(body, &contract);
        Ok(Self::new(
            identity,
            body.params.clone(),
            body.self_fields.clone(),
            body.return_type.clone(),
            contract,
            read_set,
        ))
    }

    /// Parse contract texts into a declaration.
    ///
    /// # Errors
    /// [`ContractError`] from the AFV-01 contract parser.
    pub fn from_texts(
        identity: SymbolIdentity,
        params: Vec<ScalarParam>,
        self_fields: Vec<ScalarParam>,
        return_type: ScalarType,
        pre: &str,
        post: &str,
        read_set: BTreeSet<String>,
    ) -> Result<Self, ContractError> {
        let contract = Contract::parse(pre, post)?;
        Ok(Self::new(
            identity,
            params,
            self_fields,
            return_type,
            contract,
            read_set,
        ))
    }

    /// The shared typed contract (AFV-01 ASTs).
    #[must_use]
    pub fn contract(&self) -> &Contract {
        &self.contract
    }

    /// Canonical digest of identity + signature + contract texts.
    #[must_use]
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Every modelled variable, `self` fields first — the order
    /// call arguments align with.
    #[must_use]
    pub fn variables(&self) -> Vec<ScalarParam> {
        let mut vars = self.self_fields.clone();
        vars.extend(self.params.iter().cloned());
        vars
    }

    /// Key a caller pins when it is proved against this declaration.
    #[must_use]
    pub fn obligation_key(&self) -> ObligationKey {
        ObligationKey {
            symbol: self.identity.clone(),
            digest: self.digest.clone(),
        }
    }
}

/// `(symbol identity, contract digest)` — the pair that invalidation
/// is decided by. A bare name or a source line is never a key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObligationKey {
    pub symbol: SymbolIdentity,
    pub digest: String,
}

fn declaration_digest(
    identity: &SymbolIdentity,
    params: &[ScalarParam],
    self_fields: &[ScalarParam],
    return_type: &ScalarType,
    contract: &Contract,
    read_set: &BTreeSet<String>,
) -> String {
    let sig = |vars: &[ScalarParam]| {
        vars.iter()
            .map(|p| format!("{}:{}", p.name, type_signature(&p.ty)))
            .collect::<Vec<_>>()
            .join(",")
    };
    sha256_hex(&format!(
        "symbol={identity}\nprofile={PROFILE_ID}\nparams={}\nself={}\nreturn={}\npre={}\npost={}\nread={}",
        sig(params),
        sig(self_fields),
        type_signature(return_type),
        contract.pre_text,
        contract.post_text,
        read_set.iter().cloned().collect::<Vec<_>>().join(","),
    ))
}

/// Variables a body+contract actually read: symbolic output and
/// path condition, plus the contract formulas (minus `out`).
#[must_use]
pub fn body_read_set(body: &TypedBody, contract: &Contract) -> BTreeSet<String> {
    let symbolic = execute(body);
    let mut read: BTreeSet<String> = symbolic
        .output
        .variables()
        .into_iter()
        .chain(symbolic.path_condition.variables())
        .chain(contract.pre.variables())
        .chain(contract.post.variables())
        .filter(|v| v != "out")
        .collect();
    read.retain(|v| body.variables().iter().any(|p| &p.name == v));
    read
}

/// A proved callee distilled for callers: its declaration plus the
/// overflow-carrying path condition. At a call site the summary
/// reads `(pre ∧ path) ⇒ post`; the conjunction is also the call
/// obligation — an argument that overflows a checked operation in
/// the callee violates it, never silently passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalleeSummary {
    pub declaration: ContractDeclaration,
    pub path_condition: Expr,
}

impl CalleeSummary {
    /// Distil a body already proved against `declaration`. Callers
    /// must register only proved callees (the application use case
    /// enforces this); the summary itself carries no proof state.
    #[must_use]
    pub fn from_body(body: &TypedBody, declaration: ContractDeclaration) -> Self {
        Self {
            declaration,
            path_condition: execute(body).path_condition,
        }
    }

    #[must_use]
    pub fn identity(&self) -> &SymbolIdentity {
        &self.declaration.identity
    }

    #[must_use]
    pub fn digest(&self) -> &str {
        self.declaration.digest()
    }

    #[must_use]
    pub fn read_set(&self) -> &BTreeSet<String> {
        &self.declaration.read_set
    }
}

/// Why a pinned callee cannot be used for a caller obligation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookupError {
    /// No summary is registered for the symbol at all.
    UnknownCallee { symbol: String },
    /// A summary exists, but its contract digest differs from the
    /// digest the caller was proved against: the callee contract
    /// changed, so the caller's proof no longer applies.
    ContractChanged {
        symbol: String,
        expected: String,
        found: String,
    },
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCallee { symbol } => {
                write!(f, "no proved summary registered for `{symbol}`")
            }
            Self::ContractChanged {
                symbol,
                expected,
                found,
            } => write!(
                f,
                "contract of `{symbol}` changed (pinned {expected}, registered {found}); \
                 caller obligations against the old contract are invalidated"
            ),
        }
    }
}

impl std::error::Error for LookupError {}

/// Summaries of proved callees, keyed by qualified symbol identity.
/// Registering a new declaration for a symbol replaces the old
/// summary; callers pinned to the old digest then fail lookup with
/// [`LookupError::ContractChanged`] instead of reusing a stale proof.
#[derive(Debug, Clone, Default)]
pub struct SummaryRegistry {
    entries: BTreeMap<SymbolIdentity, CalleeSummary>,
}

impl SummaryRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a summary distilled from `body` + `declaration`.
    pub fn register_proved(&mut self, body: &TypedBody, declaration: ContractDeclaration) {
        let summary = CalleeSummary::from_body(body, declaration);
        self.entries.insert(summary.identity().clone(), summary);
    }

    /// Register an already-built summary.
    pub fn register(&mut self, summary: CalleeSummary) {
        self.entries.insert(summary.identity().clone(), summary);
    }

    /// Summary for `identity`, if any.
    #[must_use]
    pub fn get(&self, identity: &SymbolIdentity) -> Option<&CalleeSummary> {
        self.entries.get(identity)
    }

    /// Resolve the summary a caller pinned, by identity + digest.
    ///
    /// # Errors
    /// [`LookupError::UnknownCallee`] or
    /// [`LookupError::ContractChanged`].
    pub fn resolve(
        &self,
        identity: &SymbolIdentity,
        expected_digest: &str,
    ) -> Result<&CalleeSummary, LookupError> {
        match self.entries.get(identity) {
            None => Err(LookupError::UnknownCallee {
                symbol: identity.to_string(),
            }),
            Some(summary) if summary.digest() == expected_digest => Ok(summary),
            Some(summary) => Err(LookupError::ContractChanged {
                symbol: identity.to_string(),
                expected: expected_digest.to_string(),
                found: summary.digest().to_string(),
            }),
        }
    }
}

/// One modelled call in a caller body: the fresh variable the body
/// reads the result from, the callee identity + pinned digest, and
/// the argument expressions over the caller's declared variables
/// (aligned with the callee's `self` fields then parameters).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallApplication {
    pub result_var: String,
    pub callee: SymbolIdentity,
    pub expected_digest: String,
    pub args: Vec<Expr>,
}

/// Per-call verdict inside a [`ModularReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObligationState {
    /// Caller state was proved to establish `pre ∧ path` (Q1 Unsat).
    Established,
    /// A solver witness violates the call obligation.
    Violated,
    /// The callee contract digest changed since the caller pinned it.
    Invalidated,
    /// No proved summary is registered for the callee.
    UnknownCallee,
    /// The call application is outside the modelled fragment
    /// (arity, result-variable or argument shape).
    UnsupportedShape,
    /// Not decided (earlier query failed or another call refuted).
    Undecided,
}

impl ObligationState {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Established => "established",
            Self::Violated => "violated",
            Self::Invalidated => "invalidated",
            Self::UnknownCallee => "unknown_callee",
            Self::UnsupportedShape => "unsupported_shape",
            Self::Undecided => "undecided",
        }
    }
}

/// One call obligation with the summary read-set it rested on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallObligation {
    pub callee: String,
    pub result_var: String,
    pub expected_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found_digest: Option<String>,
    pub state: ObligationState,
    pub read_set: Vec<String>,
}

/// Modular verification result for one caller. The caller-level
/// [`LogicalState`] mirrors the AFV-01 vocabulary so existing
/// consumers read it unchanged; per-call obligations carry the
/// modular detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModularReport {
    pub caller_symbol: String,
    pub caller_digest: String,
    pub profile: String,
    pub target: String,
    pub formula: String,
    pub backend: String,
    pub logical_state: LogicalState,
    pub confidence_basis: ConfidenceBasis,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<BTreeMap<String, String>>,
    pub obligations: Vec<CallObligation>,
    pub diagnostics: Vec<String>,
    pub coverage_paths: usize,
}

// ----- checker -----

pub(crate) fn and_exprs(exprs: Vec<Expr>) -> Expr {
    let mut iter = exprs.into_iter();
    let first = iter.next().unwrap_or(Expr::Bool(true));
    iter.fold(first, |acc, e| {
        Expr::bin(super::types::BinOpKind::And, acc, e, None)
    })
}

pub(crate) fn or_exprs(exprs: Vec<Expr>) -> Expr {
    let mut iter = exprs.into_iter();
    let first = iter.next().unwrap_or(Expr::Bool(false));
    iter.fold(first, |acc, e| {
        Expr::bin(super::types::BinOpKind::Or, acc, e, None)
    })
}

pub(crate) fn not_expr(expr: Expr) -> Expr {
    Expr::Not(Box::new(expr))
}

/// Names bound by `let`/assignment anywhere in a statement list.
pub(crate) fn bound_names(stmts: &[Stmt], out: &mut BTreeSet<String>) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, .. } | Stmt::Assign { name, .. } => {
                out.insert(name.clone());
            }
            Stmt::If { then, else_, .. } => {
                bound_names(then, out);
                bound_names(else_, out);
            }
            Stmt::Return(_) | Stmt::Raise { .. } => {}
        }
    }
}

/// Instantiate a callee formula (over callee variables, `out` for
/// the return) with caller argument expressions.
pub(crate) fn instantiate(
    formula: &Expr,
    callee_vars: &[ScalarParam],
    args: &[Expr],
    out_replacement: Option<Expr>,
) -> Expr {
    let arg_by_name: BTreeMap<String, Expr> = callee_vars
        .iter()
        .map(|p| p.name.clone())
        .zip(args.iter().cloned())
        .collect();
    formula.substitute(&|name| {
        if name == "out" {
            out_replacement.clone()
        } else {
            arg_by_name.get(name).cloned()
        }
    })
}

struct ResolvedCall<'a> {
    call: &'a CallApplication,
    summary: &'a CalleeSummary,
    established: Expr,
    assumption: Expr,
}

fn solver_failure_state(error: &SolverError) -> (LogicalState, String) {
    match error {
        SolverError::CapabilityMissing(msg) => (
            LogicalState::Unsupported,
            format!("solver capability missing: {msg}"),
        ),
        SolverError::Backend(msg) => (
            LogicalState::Failed,
            format!("solver backend failure: {msg}"),
        ),
    }
}

/// Check a caller against proved callee summaries.
///
/// Queries mirror AFV-01's two-query pattern, extended:
/// Q0 feasibility of `caller_pre ∧ path ∧ ⋀ summaries`;
/// Q1 the call obligations (`caller_pre ∧ path ∧ summaries ∧
/// ⋁ ¬(pre_i ∧ path_i)`) — the subtyping/overflow check;
/// Q2 the caller postcondition under the summaries. Unknown,
/// solver failure and invalidation never become success.
///
/// # Panics
/// Never. Shape, identity and solver problems are report states.
#[must_use]
pub fn check_modular_caller(
    caller: &TypedBody,
    caller_decl: &ContractDeclaration,
    calls: &[CallApplication],
    registry: &SummaryRegistry,
    solver: &dyn SmtSolver,
    target: &str,
    timeout_ms: u64,
) -> ModularReport {
    let symbolic = execute(caller);
    let caller_vars = caller.variables();
    let caller_var_names: Vec<String> = caller_vars.iter().map(|p| p.name.clone()).collect();
    let mut diagnostics: Vec<String> = Vec::new();
    let mut obligations: Vec<CallObligation> = Vec::new();

    let finish = |state: LogicalState,
                  basis: ConfidenceBasis,
                  formula: String,
                  witness: Option<BTreeMap<String, String>>,
                  mut obligations: Vec<CallObligation>,
                  diagnostics: Vec<String>|
     -> ModularReport {
        for ob in &mut obligations {
            if ob.state == ObligationState::Undecided && state == LogicalState::ProvedInModel {
                ob.state = ObligationState::Established;
            }
        }
        ModularReport {
            caller_symbol: caller.symbol.clone(),
            caller_digest: caller_decl.digest().to_string(),
            profile: PROFILE_ID.to_string(),
            target: target.to_string(),
            formula,
            backend: solver.name().to_string(),
            logical_state: state,
            confidence_basis: basis,
            witness,
            obligations,
            diagnostics,
            coverage_paths: symbolic.path_count,
        }
    };

    if caller_decl.identity.as_str() != caller.symbol {
        diagnostics.push(format!(
            "caller declaration identity `{}` does not match body symbol `{}`",
            caller_decl.identity, caller.symbol
        ));
        return finish(
            LogicalState::Failed,
            ConfidenceBasis::None,
            String::new(),
            None,
            obligations,
            diagnostics,
        );
    }
    let contract = caller_decl.contract();
    let unknown_vars: Vec<String> = contract
        .pre
        .variables()
        .into_iter()
        .chain(contract.post.variables())
        .filter(|v| v != "out" && !caller_var_names.contains(v))
        .collect();
    if !unknown_vars.is_empty() {
        diagnostics.push(format!(
            "caller contract mentions unknown variable(s): {}",
            unknown_vars.join(", ")
        ));
        return finish(
            LogicalState::Failed,
            ConfidenceBasis::None,
            String::new(),
            None,
            obligations,
            diagnostics,
        );
    }

    // Resolve every call before any query: unknown/invalidated/
    // badly-shaped calls decide the report without a solver.
    let mut resolved: Vec<ResolvedCall<'_>> = Vec::new();
    let mut bound = BTreeSet::new();
    bound_names(&caller.body, &mut bound);
    let mut seen_results: BTreeSet<String> = BTreeSet::new();
    let mut shape_failed = false;
    let mut invalidated = false;
    for call in calls {
        let mut obligation = CallObligation {
            callee: call.callee.to_string(),
            result_var: call.result_var.clone(),
            expected_digest: call.expected_digest.clone(),
            found_digest: None,
            state: ObligationState::Undecided,
            read_set: Vec::new(),
        };
        let summary = match registry.get(&call.callee) {
            None => {
                obligation.state = ObligationState::UnknownCallee;
                shape_failed = true;
                obligations.push(obligation);
                continue;
            }
            Some(s) => s,
        };
        obligation.found_digest = Some(summary.digest().to_string());
        obligation.read_set = summary.read_set().iter().cloned().collect();
        if summary.digest() != call.expected_digest {
            obligation.state = ObligationState::Invalidated;
            invalidated = true;
            diagnostics.push(
                LookupError::ContractChanged {
                    symbol: call.callee.to_string(),
                    expected: call.expected_digest.clone(),
                    found: summary.digest().to_string(),
                }
                .to_string(),
            );
            obligations.push(obligation);
            continue;
        }
        let callee_vars = summary.declaration.variables();
        let bad_arg = call
            .args
            .iter()
            .flat_map(Expr::variables)
            .find(|v| !caller_var_names.contains(v));
        let shape_error: Option<String> = if call.args.len() != callee_vars.len() {
            Some(format!(
                "call to `{}` has {} argument(s); the callee summary declares {} variable(s)",
                call.callee,
                call.args.len(),
                callee_vars.len()
            ))
        } else if call.result_var.is_empty()
            || caller_var_names.contains(&call.result_var)
            || bound.contains(&call.result_var)
            || !seen_results.insert(call.result_var.clone())
        {
            Some(format!(
                "result variable `{}` is not a fresh, unbound, caller-external name",
                call.result_var
            ))
        } else {
            bad_arg.map(|bad| {
                format!("call argument mentions `{bad}`, which is not a caller variable")
            })
        };
        if let Some(msg) = shape_error {
            obligation.state = ObligationState::UnsupportedShape;
            shape_failed = true;
            diagnostics.push(msg);
            obligations.push(obligation);
            continue;
        }
        let pre_i = instantiate(
            &summary.declaration.contract().pre,
            &callee_vars,
            &call.args,
            None,
        );
        let path_i = instantiate(&summary.path_condition, &callee_vars, &call.args, None);
        let post_i = instantiate(
            &summary.declaration.contract().post,
            &callee_vars,
            &call.args,
            Some(Expr::Var(call.result_var.clone())),
        );
        let established = and_exprs(vec![pre_i.clone(), path_i.clone()]);
        let assumption = or_exprs(vec![not_expr(and_exprs(vec![pre_i, path_i])), post_i]);
        resolved.push(ResolvedCall {
            call,
            summary,
            established,
            assumption,
        });
        obligations.push(obligation);
    }
    if shape_failed {
        return finish(
            LogicalState::Unsupported,
            ConfidenceBasis::None,
            String::new(),
            None,
            obligations,
            diagnostics,
        );
    }
    if invalidated {
        return finish(
            LogicalState::Open,
            ConfidenceBasis::None,
            String::new(),
            None,
            obligations,
            diagnostics,
        );
    }

    // Declared variables: caller variables plus one fresh result
    // variable per call, bounded by the callee return type.
    let mut declared = caller_vars.clone();
    for r in &resolved {
        declared.push(ScalarParam {
            name: r.call.result_var.clone(),
            ty: r.summary.declaration.return_type.clone(),
            span: caller.span.clone(),
        });
    }
    let declared_names: Vec<String> = declared.iter().map(|p| p.name.clone()).collect();
    let assumptions: Vec<Expr> = resolved.iter().map(|r| r.assumption.clone()).collect();
    let mut base: Vec<Expr> = vec![contract.pre.clone(), symbolic.path_condition.clone()];
    base.extend(assumptions.iter().cloned());

    let feasibility_query = build_query(&declared, &base);
    match solver.check(&feasibility_query, &declared_names, timeout_ms) {
        Err(error) => {
            let (state, msg) = solver_failure_state(&error);
            diagnostics.push(msg);
            return finish(
                state,
                ConfidenceBasis::None,
                feasibility_query,
                None,
                obligations,
                diagnostics,
            );
        }
        Ok(SolverOutcome::Unknown(reason)) => {
            diagnostics.push(format!("modular feasibility undecided: {reason}"));
            return finish(
                LogicalState::Open,
                ConfidenceBasis::None,
                feasibility_query,
                None,
                obligations,
                diagnostics,
            );
        }
        Ok(SolverOutcome::Unsat) => {
            diagnostics.push(
                "caller precondition admits no modelled input under the callee \
                 summaries (empty domain); no positive verdict is claimed"
                    .to_string(),
            );
            return finish(
                LogicalState::Vacuous,
                ConfidenceBasis::ExhaustiveModel,
                feasibility_query,
                None,
                obligations,
                diagnostics,
            );
        }
        Ok(SolverOutcome::Sat(_)) => {}
    }

    if !resolved.is_empty() {
        let violated: Vec<Expr> = resolved
            .iter()
            .map(|r| not_expr(r.established.clone()))
            .collect();
        let mut q1_assertions = base.clone();
        q1_assertions.push(or_exprs(violated));
        let q1 = build_query(&declared, &q1_assertions);
        match solver.check(&q1, &declared_names, timeout_ms) {
            Err(error) => {
                let (state, msg) = solver_failure_state(&error);
                diagnostics.push(msg);
                return finish(
                    state,
                    ConfidenceBasis::None,
                    q1,
                    None,
                    obligations,
                    diagnostics,
                );
            }
            Ok(SolverOutcome::Unknown(reason)) => {
                diagnostics.push(format!("call obligation query undecided: {reason}"));
                return finish(
                    LogicalState::Open,
                    ConfidenceBasis::None,
                    q1,
                    None,
                    obligations,
                    diagnostics,
                );
            }
            Ok(SolverOutcome::Sat(model)) => {
                for (obligation, r) in obligations.iter_mut().zip(resolved.iter()) {
                    if !eval_bool_at(&r.established, &model) {
                        obligation.state = ObligationState::Violated;
                    }
                }
                diagnostics.push(
                    "a call-site obligation (callee precondition or callee \
                     overflow path) is violated; the witness publishes the caller state"
                        .to_string(),
                );
                return finish(
                    LogicalState::RefutedInModel,
                    ConfidenceBasis::SatisfyingModel,
                    q1,
                    Some(model),
                    obligations,
                    diagnostics,
                );
            }
            Ok(SolverOutcome::Unsat) => {
                for obligation in &mut obligations {
                    obligation.state = ObligationState::Established;
                }
            }
        }
    }

    let post = contract.post.substitute(&|name| {
        if name == "out" {
            Some(symbolic.output.clone())
        } else {
            None
        }
    });
    let mut q2_assertions = base;
    q2_assertions.push(not_expr(post));
    let full_query = build_query(&declared, &q2_assertions);
    match solver.check(&full_query, &declared_names, timeout_ms) {
        Err(error) => {
            let (state, msg) = solver_failure_state(&error);
            diagnostics.push(msg);
            finish(
                state,
                ConfidenceBasis::None,
                full_query,
                None,
                obligations,
                diagnostics,
            )
        }
        Ok(SolverOutcome::Unknown(reason)) => {
            diagnostics.push(format!("caller postcondition query undecided: {reason}"));
            finish(
                LogicalState::Open,
                ConfidenceBasis::None,
                full_query,
                None,
                obligations,
                diagnostics,
            )
        }
        Ok(SolverOutcome::Sat(model)) => {
            diagnostics.push(
                "caller postcondition is violated under the callee summaries; \
                 the witness publishes the caller state"
                    .to_string(),
            );
            finish(
                LogicalState::RefutedInModel,
                ConfidenceBasis::SatisfyingModel,
                full_query,
                Some(model),
                obligations,
                diagnostics,
            )
        }
        Ok(SolverOutcome::Unsat) => finish(
            LogicalState::ProvedInModel,
            ConfidenceBasis::ExhaustiveModel,
            full_query,
            None,
            obligations,
            diagnostics,
        ),
    }
}

/// Evaluate a boolean contract formula at a solver witness
/// (variable → decimal text). Used only to attribute a Q1
/// refutation to the violated call(s); a missing/unparseable
/// binding reads as false (the obligation is not blamed on a
/// value nobody published).
fn eval_bool_at(expr: &Expr, model: &BTreeMap<String, String>) -> bool {
    fn value_of(expr: &Expr, model: &BTreeMap<String, String>) -> i128 {
        match expr {
            Expr::Int(v) => *v,
            Expr::Bool(b) => i128::from(*b),
            Expr::Var(name) => model
                .get(name)
                .and_then(|s| s.parse::<i128>().ok())
                .unwrap_or(0),
            Expr::Not(inner) => i128::from(value_of(inner, model) == 0),
            Expr::Neg(inner) => -value_of(inner, model),
            Expr::If { cond, then, else_ } => {
                if value_of(cond, model) != 0 {
                    value_of(then, model)
                } else {
                    value_of(else_, model)
                }
            }
            Expr::BinOp { op, lhs, rhs, .. } => {
                use super::types::BinOpKind;
                let (l, r) = (value_of(lhs, model), value_of(rhs, model));
                match op {
                    BinOpKind::Add | BinOpKind::SatAdd => l + r,
                    BinOpKind::Sub | BinOpKind::SatSub => l - r,
                    BinOpKind::Mul => l * r,
                    BinOpKind::Eq => i128::from(l == r),
                    BinOpKind::Ne => i128::from(l != r),
                    BinOpKind::Lt => i128::from(l < r),
                    BinOpKind::Le => i128::from(l <= r),
                    BinOpKind::Gt => i128::from(l > r),
                    BinOpKind::Ge => i128::from(l >= r),
                    BinOpKind::And => i128::from(l != 0 && r != 0),
                    BinOpKind::Or => i128::from(l != 0 || r != 0),
                }
            }
        }
    }
    value_of(expr, model) != 0
}

/// Evaluate one expression through the AFV-01 concrete evaluator
/// (single semantics source) by wrapping it in a synthetic body
/// whose parameters are exactly the environment keys.
fn eval_with_env(
    expr: &Expr,
    env: &BTreeMap<String, Value>,
    file: &str,
    span: &super::types::SourceSpan,
) -> Result<Value, EvalError> {
    let params: Vec<ScalarParam> = env
        .iter()
        .map(|(name, value)| ScalarParam {
            name: name.clone(),
            ty: match value {
                Value::Int(_, ty) => ty.clone(),
                Value::Bool(_) => ScalarType::Bool,
            },
            span: span.clone(),
        })
        .collect();
    let synthetic = TypedBody {
        symbol: "__expr".to_string(),
        file: file.to_string(),
        span: span.clone(),
        params,
        self_fields: Vec::new(),
        return_type: ScalarType::I32,
        body: vec![Stmt::Return(expr.clone())],
        body_digest: String::new(),
        profile: PROFILE_ID.to_string(),
    };
    eval_body(&synthetic, env)
}

fn exec_modular_block(
    stmts: &[Stmt],
    env: &mut BTreeMap<String, Value>,
    results: &BTreeSet<String>,
    file: &str,
    span: &super::types::SourceSpan,
) -> Result<Option<Value>, EvalError> {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, expr } | Stmt::Assign { name, expr } => {
                if results.contains(name) {
                    // Modelling idiom: `let r = r` for a call result
                    // already bound from the callee evaluation.
                    if matches!(expr, Expr::Var(v) if v == name) {
                        continue;
                    }
                    return Err(EvalError::Unsupported(format!(
                        "call result `{name}` is reassigned in the caller body"
                    )));
                }
                let value = eval_with_env(expr, env, file, span)?;
                env.insert(name.clone(), value);
            }
            Stmt::Return(expr) => return Ok(Some(eval_with_env(expr, env, file, span)?)),
            Stmt::Raise { exception } => {
                return Err(EvalError::Raised {
                    exception: exception.clone(),
                });
            }
            Stmt::If { cond, then, else_ } => {
                let taken = if eval_with_env(cond, env, file, span)?.as_bool() {
                    then
                } else {
                    else_
                };
                if let Some(value) = exec_modular_block(taken, env, results, file, span)? {
                    return Ok(Some(value));
                }
            }
        }
    }
    Ok(None)
}

/// Concrete modular evaluation: the independent oracle mirror for
/// witnesses. Call arguments (over caller variables) are evaluated
/// in the input environment, each callee runs through the AFV-01
/// evaluator, and the caller runs with the result variables bound.
/// Checked overflow in a callee surfaces as the AFV-01 panic
/// outcome, exactly as native execution would.
///
/// # Errors
/// [`EvalError`] on callee overflow, a missing callee body, or a
/// caller shape outside the modelled fragment.
pub fn eval_modular(
    caller: &TypedBody,
    calls: &[CallApplication],
    callees: &BTreeMap<String, TypedBody>,
    inputs: &BTreeMap<String, Value>,
) -> Result<Value, EvalError> {
    let mut env: BTreeMap<String, Value> = BTreeMap::new();
    for param in caller.variables() {
        let value = inputs
            .get(&param.name)
            .ok_or_else(|| EvalError::MissingVariable(param.name.clone()))?;
        env.insert(param.name.clone(), value.clone());
    }
    let mut results: BTreeSet<String> = BTreeSet::new();
    for call in calls {
        let callee_body = callees.get(call.callee.as_str()).ok_or_else(|| {
            EvalError::Unsupported(format!(
                "no callee body for `{}` in concrete evaluation",
                call.callee
            ))
        })?;
        let callee_vars = callee_body.variables();
        if call.args.len() != callee_vars.len() {
            return Err(EvalError::Unsupported(format!(
                "call to `{}` has {} argument(s); callee declares {}",
                call.callee,
                call.args.len(),
                callee_vars.len()
            )));
        }
        let mut callee_inputs: BTreeMap<String, Value> = BTreeMap::new();
        for (param, arg) in callee_vars.iter().zip(call.args.iter()) {
            let value = eval_with_env(arg, &env, &caller.file, &caller.span)?;
            callee_inputs.insert(param.name.clone(), value);
        }
        let result = eval_body(callee_body, &callee_inputs)?;
        env.insert(call.result_var.clone(), result);
        results.insert(call.result_var.clone());
    }
    match exec_modular_block(&caller.body, &mut env, &results, &caller.file, &caller.span)? {
        Some(value) => Ok(value),
        None => Err(EvalError::Unsupported(
            "caller falls off the end without returning".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::verification::types::SourceSpan;

    fn span(line: u32) -> SourceSpan {
        SourceSpan {
            file: "fixture.rs".to_string(),
            start_line: line,
            start_column: 1,
            end_line: line,
            end_column: 2,
        }
    }

    fn param(name: &str, ty: ScalarType, line: u32) -> ScalarParam {
        ScalarParam {
            name: name.to_string(),
            ty,
            span: span(line),
        }
    }

    fn decl(symbol: &str, pre: &str, post: &str, line: u32) -> ContractDeclaration {
        ContractDeclaration::from_texts(
            SymbolIdentity::new(symbol).unwrap(),
            vec![
                param("used", ScalarType::I32, line),
                param("limit", ScalarType::I32, line),
            ],
            Vec::new(),
            ScalarType::I32,
            pre,
            post,
            BTreeSet::from(["limit".to_string(), "used".to_string()]),
        )
        .unwrap()
    }

    #[test]
    fn digest_uses_qualified_identity_not_bare_name_or_line() {
        let alpha = decl("Alpha::step", "0 <= used", "out >= 0", 1);
        let beta = decl("Beta::step", "0 <= used", "out >= 0", 1);
        assert_ne!(alpha.digest(), beta.digest(), "qualified identity differs");
        let moved = decl("Alpha::step", "0 <= used", "out >= 0", 99);
        assert_eq!(
            alpha.digest(),
            moved.digest(),
            "line moves never change identity"
        );
        let changed = decl("Alpha::step", "0 <= used", "out > 0", 1);
        assert_ne!(
            alpha.digest(),
            changed.digest(),
            "contract change changes digest"
        );
    }

    #[test]
    fn registry_resolves_by_identity_and_digest() {
        let body = TypedBody {
            symbol: "step".to_string(),
            file: "fixture.rs".to_string(),
            span: span(1),
            params: vec![
                param("used", ScalarType::I32, 1),
                param("limit", ScalarType::I32, 1),
            ],
            self_fields: Vec::new(),
            return_type: ScalarType::I32,
            body: vec![Stmt::Return(Expr::Var("used".to_string()))],
            body_digest: "d".to_string(),
            profile: PROFILE_ID.to_string(),
        };
        let decl = ContractDeclaration::from_body(
            &body,
            Contract::parse("0 <= used", "out == used").unwrap(),
        )
        .unwrap();
        let pinned = decl.digest().to_string();
        let mut registry = SummaryRegistry::new();
        registry.register_proved(&body, decl);
        assert!(
            registry
                .resolve(&SymbolIdentity::new("step").unwrap(), &pinned)
                .is_ok()
        );
        assert!(matches!(
            registry
                .resolve(
                    &SymbolIdentity::new("step").unwrap(),
                    "0".repeat(64).as_str()
                )
                .unwrap_err(),
            LookupError::ContractChanged { .. }
        ));
        assert!(matches!(
            registry
                .resolve(&SymbolIdentity::new("Beta::step").unwrap(), &pinned)
                .unwrap_err(),
            LookupError::UnknownCallee { .. }
        ));
    }

    #[test]
    fn identity_rejects_empty_segments_and_whitespace() {
        assert!(SymbolIdentity::new("").is_err());
        assert!(SymbolIdentity::new("A::").is_err());
        assert!(SymbolIdentity::new("a b").is_err());
        assert!(SymbolIdentity::new("QueuePolicy::admits").is_ok());
    }
}
