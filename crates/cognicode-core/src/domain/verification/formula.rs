//! Symbolic execution of a typed body and normalized SMT-LIB2 emission.
//!
//! Execution forks at each `if`, substitutes `let`/assignment bindings
//! (SSA by construction: every path carries its own environment), and
//! collects checked-arithmetic overflow guards per path. The result is
//! one path condition (a disjunction over paths, each conjoined with
//! its overflow-freedom guards) and one output expression (an `ite`
//! chain over the paths). Inputs that would overflow a checked
//! operation are therefore outside the modelled paths — the report
//! declares that coverage limit instead of hiding it.

use std::collections::BTreeMap;

use super::types::{BinOpKind, Expr, ScalarParam, ScalarType, Stmt, TypedBody};

/// One modelled exceptional exit (AFV-14): inputs satisfying
/// `condition` raise `exception` instead of returning a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceptionPath {
    /// Path condition conjoined with its overflow guards.
    pub condition: Expr,
    /// Exception name as written at the `raise` site.
    pub exception: String,
}

/// Symbolic execution result: path condition + output expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolicBody {
    /// Disjunction over *returning* execution paths (with overflow
    /// guards). Modelled-raise paths are excluded here and carried
    /// separately in [`SymbolicBody::exception_paths`], so a proof
    /// over this condition alone never claims anything about
    /// raising executions.
    pub path_condition: Expr,
    /// Return value as one expression over the variables.
    pub output: Expr,
    /// Number of execution paths joined (returning + raising).
    pub path_count: usize,
    /// Modelled exceptional exits, in execution order. Empty for
    /// every body without a `Stmt::Raise` (Rust and Go bodies).
    pub exception_paths: Vec<ExceptionPath>,
}

/// One execution path: condition, overflow guards, return value.
struct Path {
    condition: Expr,
    guards: Vec<Expr>,
    value: Expr,
    /// `Some(name)` when this path raises instead of returning.
    exception: Option<String>,
}

impl Path {
    /// Path condition conjoined with its overflow guards.
    fn antecedent(&self) -> Expr {
        let mut conjunct = self.condition.clone();
        for guard in &self.guards {
            conjunct = and2(conjunct, guard.clone());
        }
        conjunct
    }
}

fn and2(a: Expr, b: Expr) -> Expr {
    Expr::bin(BinOpKind::And, a, b, None)
}

fn true_expr() -> Expr {
    Expr::Bool(true)
}

/// Substitute variables through `env`, collecting overflow guards for
/// checked arithmetic when `width` is a machine type.
pub(crate) fn expand(expr: &Expr, env: &BTreeMap<String, Expr>, guards: &mut Vec<Expr>) -> Expr {
    match expr {
        Expr::Var(name) => env.get(name).cloned().unwrap_or_else(|| expr.clone()),
        Expr::BinOp {
            op,
            lhs,
            rhs,
            width,
        } => {
            let l = expand(lhs, env, guards);
            let r = expand(rhs, env, guards);
            let combined = Expr::BinOp {
                op: *op,
                lhs: Box::new(l),
                rhs: Box::new(r),
                width: width.clone(),
            };
            if matches!(op, BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul)
                && let Some(width_ty) = width
                && !width_ty.is_unbounded()
            {
                let (min, max) = width_ty.range();
                let in_range = and2(
                    Expr::bin(BinOpKind::Ge, combined.clone(), Expr::Int(min), None),
                    Expr::bin(BinOpKind::Le, combined.clone(), Expr::Int(max), None),
                );
                guards.push(in_range);
            }
            combined
        }
        Expr::Not(inner) => Expr::Not(Box::new(expand(inner, env, guards))),
        Expr::Neg(inner) => {
            let e = expand(inner, env, guards);
            Expr::Neg(Box::new(e))
        }
        Expr::If { cond, then, else_ } => Expr::If {
            cond: Box::new(expand(cond, env, guards)),
            then: Box::new(expand(then, env, guards)),
            else_: Box::new(expand(else_, env, guards)),
        },
        Expr::Int(_) | Expr::Bool(_) => expr.clone(),
    }
}

fn run(
    stmts: &[Stmt],
    env: &BTreeMap<String, Expr>,
    condition: Expr,
    guards: Vec<Expr>,
    out: &mut Vec<Path>,
) {
    if stmts.is_empty() {
        // Falling off the end: no return value on this path. Modelled
        // as an impossible path; a typed body from the frontend always
        // returns, so this only guards hand-built bodies.
        out.push(Path {
            condition: and2(condition, Expr::Bool(false)),
            guards,
            value: Expr::Int(0),
            exception: None,
        });
        return;
    }
    match &stmts[0] {
        Stmt::Let { name, expr } | Stmt::Assign { name, expr } => {
            let mut next_guards = guards.clone();
            let value = expand(expr, env, &mut next_guards);
            let mut next_env = env.clone();
            next_env.insert(name.clone(), value);
            run(&stmts[1..], &next_env, condition, next_guards, out);
        }
        Stmt::Return(expr) => {
            let mut next_guards = guards.clone();
            let value = expand(expr, env, &mut next_guards);
            out.push(Path {
                condition,
                guards: next_guards,
                value,
                exception: None,
            });
        }
        Stmt::Raise { exception } => {
            out.push(Path {
                condition,
                guards,
                value: Expr::Int(0),
                exception: Some(exception.clone()),
            });
        }
        Stmt::If { cond, then, else_ } => {
            let mut then_guards = guards.clone();
            let c = expand(cond, env, &mut then_guards);
            let mut rest = then.to_vec();
            rest.extend_from_slice(&stmts[1..]);
            run(
                &rest,
                env,
                and2(condition.clone(), c.clone()),
                then_guards,
                out,
            );
            let else_guards = guards;
            let mut rest = else_.to_vec();
            rest.extend_from_slice(&stmts[1..]);
            run(
                &rest,
                env,
                and2(condition, Expr::Not(Box::new(c))),
                else_guards,
                out,
            );
        }
    }
}

/// Symbolically execute a typed body into path condition + output.
#[must_use]
pub fn execute(body: &TypedBody) -> SymbolicBody {
    let mut env: BTreeMap<String, Expr> = BTreeMap::new();
    for param in body.variables() {
        env.insert(param.name.clone(), Expr::Var(param.name.clone()));
    }
    let mut paths = Vec::new();
    run(&body.body, &env, true_expr(), Vec::new(), &mut paths);
    let path_count = paths.len();

    // Returning paths feed the path condition and the output;
    // raising paths are published separately and never joined into
    // either (AFV-14). Bodies without `Stmt::Raise` are unchanged.
    let returning: Vec<&Path> = paths.iter().filter(|p| p.exception.is_none()).collect();
    let exception_paths: Vec<ExceptionPath> = paths
        .iter()
        .filter_map(|p| {
            p.exception.as_ref().map(|exception| ExceptionPath {
                condition: p.antecedent(),
                exception: exception.clone(),
            })
        })
        .collect();

    let mut condition: Option<Expr> = None;
    for path in &returning {
        let conjunct = path.antecedent();
        condition = Some(match condition {
            None => conjunct,
            Some(prev) => Expr::bin(BinOpKind::Or, prev, conjunct, None),
        });
    }

    // Output as an ite chain over guarded path conditions.
    let mut output = returning
        .last()
        .map(|p| p.value.clone())
        .unwrap_or_else(|| Expr::Int(0));
    for path in returning.iter().rev().skip(1) {
        output = Expr::If {
            cond: Box::new(path.antecedent()),
            then: Box::new(path.value.clone()),
            else_: Box::new(output),
        };
    }

    SymbolicBody {
        path_condition: condition.unwrap_or(Expr::Bool(false)),
        output,
        path_count,
        exception_paths,
    }
}

/// Machine-bound assumption text for one variable (also published in
/// the report so the model's assumptions are inspectable).
///
/// The Python mathematical integer (AFV-14) gets its explicit
/// unbounded assumption instead of a bracketed machine range: this
/// is where the report states that no wrap and no machine bound
/// apply, so a Python `int` is never read as a Rust `u32`.
#[must_use]
pub fn bound_assumption(param: &ScalarParam) -> String {
    let (min, max) = param.ty.range();
    match &param.ty {
        ScalarType::PyInt => format!(
            "int `{}`: mathematical integer, unbounded (exact Python int assumed; \
             no wrap, no machine bounds)",
            param.name
        ),
        ScalarType::JsBigInt => format!(
            "bigint `{}`: exact unbounded integer (TypeScript/JavaScript bigint \
             assumed at runtime; no wrap, no machine bounds, never converted \
             to `number`)",
            param.name
        ),
        ScalarType::JsSafeInt => format!(
            "number `{}` in [{}, {}] (safe-integer exact fragment assumed: an \
             integer-valued finite double; fractional, NaN and infinite values \
             are outside the profile, and every intermediate must also stay \
             in range — see the coverage overflow model)",
            param.name, min, max
        ),
        ScalarType::Enum { type_name, .. } => format!(
            "{} `{}` in [0, {}] (enum discriminants by match-arm order)",
            type_name, param.name, max
        ),
        _ => format!("{} `{}` in [{}, {}]", param.ty.name(), param.name, min, max),
    }
}

fn smt_int_literal(value: i128) -> String {
    if value < 0 {
        format!("(- {})", -value)
    } else {
        value.to_string()
    }
}

/// Emit an integer-valued expression.
fn emit_int(expr: &Expr) -> String {
    match expr {
        Expr::Int(v) => smt_int_literal(*v),
        Expr::Bool(b) => {
            if *b {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        Expr::Var(name) => name.clone(),
        Expr::Not(inner) => format!("(ite {} 0 1)", emit_bool(inner)),
        Expr::Neg(inner) => format!("(- 0 {})", emit_int(inner)),
        Expr::If { cond, then, else_ } => format!(
            "(ite {} {} {})",
            emit_bool(cond),
            emit_int(then),
            emit_int(else_)
        ),
        Expr::BinOp {
            op,
            lhs,
            rhs,
            width,
        } => match op {
            BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul => {
                let sym = match op {
                    BinOpKind::Add => "+",
                    BinOpKind::Sub => "-",
                    _ => "*",
                };
                format!("({} {} {})", sym, emit_int(lhs), emit_int(rhs))
            }
            BinOpKind::SatAdd | BinOpKind::SatSub => {
                let (min, max) = width
                    .as_ref()
                    .map(ScalarType::range)
                    .unwrap_or((i128::MIN, i128::MAX));
                let sym = if *op == BinOpKind::SatAdd { "+" } else { "-" };
                let raw = format!("({} {} {})", sym, emit_int(lhs), emit_int(rhs));
                format!(
                    "(ite (> {raw} {max}) {max} (ite (< {raw} {min}) {min} {raw}))",
                    max = smt_int_literal(max),
                    min = smt_int_literal(min),
                )
            }
            BinOpKind::Eq
            | BinOpKind::Ne
            | BinOpKind::Lt
            | BinOpKind::Le
            | BinOpKind::Gt
            | BinOpKind::Ge
            | BinOpKind::And
            | BinOpKind::Or => format!("(ite {} 1 0)", emit_bool(expr)),
        },
    }
}

/// Emit a boolean-valued expression.
fn emit_bool(expr: &Expr) -> String {
    match expr {
        Expr::Bool(b) => {
            if *b {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Expr::Var(_) | Expr::Int(_) => {
            // A bare integer used as a condition means `!= 0` (bool
            // variables are modelled as 0/1 integers).
            format!("(not (= {} 0))", emit_int(expr))
        }
        Expr::Not(inner) => format!("(not {})", emit_bool(inner)),
        Expr::Neg(_) => format!("(not (= {} 0))", emit_int(expr)),
        Expr::If { .. } => format!("(not (= {} 0))", emit_int(expr)),
        Expr::BinOp { op, lhs, rhs, .. } => match op {
            BinOpKind::And => format!("(and {} {})", emit_bool(lhs), emit_bool(rhs)),
            BinOpKind::Or => format!("(or {} {})", emit_bool(lhs), emit_bool(rhs)),
            BinOpKind::Eq
            | BinOpKind::Ne
            | BinOpKind::Lt
            | BinOpKind::Le
            | BinOpKind::Gt
            | BinOpKind::Ge => {
                let sym = match op {
                    BinOpKind::Eq => "=",
                    BinOpKind::Ne => "distinct",
                    BinOpKind::Lt => "<",
                    BinOpKind::Le => "<=",
                    BinOpKind::Gt => ">",
                    _ => ">=",
                };
                format!("({} {} {})", sym, emit_int(lhs), emit_int(rhs))
            }
            _ => format!("(not (= {} 0))", emit_int(expr)),
        },
    }
}

/// Build one normalized SMT-LIB2 query: sorted declarations, machine
/// bounds, then the given assertions in order. Normalization is purely
/// syntactic and deterministic for a given body+contract.
///
/// Unbounded variables ([`ScalarType::PyInt`], AFV-14) get no bounds
/// assertion: the solver's `Int` sort is already unbounded, and
/// asserting the host `i128` envelope would silently turn a Python
/// `int` into a machine integer.
#[must_use]
pub fn build_query(vars: &[ScalarParam], assertions: &[Expr]) -> String {
    let mut sorted: Vec<&ScalarParam> = vars.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    sorted.dedup_by(|a, b| a.name == b.name);
    let mut out = String::from("(set-logic QF_LIA)\n");
    for var in &sorted {
        out.push_str(&format!("(declare-const {} Int)\n", var.name));
    }
    for var in &sorted {
        if var.ty.is_unbounded() {
            continue;
        }
        let (min, max) = var.ty.range();
        out.push_str(&format!(
            "(assert (and (>= {} {}) (<= {} {})))\n",
            var.name,
            smt_int_literal(min),
            var.name,
            smt_int_literal(max)
        ));
    }
    for assertion in assertions {
        out.push_str(&format!("(assert {})\n", emit_bool(assertion)));
    }
    out.push_str("(check-sat)\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::verification::types::{ScalarParam, SourceSpan};

    fn span() -> SourceSpan {
        SourceSpan {
            file: "fixture.rs".to_string(),
            start_line: 1,
            start_column: 1,
            end_line: 1,
            end_column: 2,
        }
    }

    #[test]
    fn query_declares_bounds_and_assertions() {
        let vars = vec![ScalarParam {
            name: "x".to_string(),
            ty: ScalarType::I32,
            span: span(),
        }];
        let q = build_query(&vars, &[Expr::Bool(true)]);
        assert!(q.contains("(declare-const x Int)"));
        assert!(q.contains("2147483647"));
        assert!(q.contains("(assert true)"));
        assert!(q.trim_end().ends_with("(check-sat)"));
    }
}
