//! Concrete evaluation of a typed body with Rust-checked semantics.
//!
//! This is the corpus oracle's mirror: it evaluates the *lowered IR*
//! (never the analyzed source) with checked arithmetic, so tests can
//! compare IR against native execution of the same fixture function
//! on boundary inputs. Overflow of a checked operation is a `Panic`
//! outcome, exactly as a debug Rust build would behave.

use std::collections::BTreeMap;
use std::fmt;

use super::types::{BinOpKind, Expr, ScalarType, Stmt, TypedBody};

/// A concrete value: integer (with its machine type) or boolean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Int(i128, ScalarType),
    Bool(bool),
}

impl Value {
    /// Integer payload (bool coerces to 0/1).
    #[must_use]
    pub fn as_int(&self) -> i128 {
        match self {
            Self::Int(v, _) => *v,
            Self::Bool(b) => i128::from(*b),
        }
    }

    /// Truthiness (nonzero / true).
    #[must_use]
    pub fn as_bool(&self) -> bool {
        match self {
            Self::Int(v, _) => *v != 0,
            Self::Bool(b) => *b,
        }
    }
}

/// Why concrete evaluation stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    /// A checked operation overflowed its machine type (Rust panic).
    PanicOverflow { operation: String, width: String },
    /// Execution reached a modelled `raise` (AFV-14): the named
    /// exception is raised instead of a value being returned.
    Raised { exception: String },
    /// A variable has no value in the supplied environment.
    MissingVariable(String),
    /// The IR uses a construct evaluation does not model.
    Unsupported(String),
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PanicOverflow { operation, width } => {
                write!(f, "checked `{operation}` overflowed {width}")
            }
            Self::Raised { exception } => write!(f, "modelled exception `{exception}` raised"),
            Self::MissingVariable(name) => write!(f, "no value for variable `{name}`"),
            Self::Unsupported(msg) => write!(f, "unsupported IR: {msg}"),
        }
    }
}

fn clamp(value: i128, ty: &ScalarType) -> i128 {
    let (min, max) = ty.range();
    value.clamp(min, max)
}

fn check_range(
    value: i128,
    width: &Option<ScalarType>,
    operation: &str,
) -> Result<i128, EvalError> {
    if let Some(ty) = width {
        let (min, max) = ty.range();
        if value < min || value > max {
            return Err(EvalError::PanicOverflow {
                operation: operation.to_string(),
                width: ty.name(),
            });
        }
    }
    Ok(value)
}

pub(crate) fn eval_expr(expr: &Expr, env: &BTreeMap<String, Value>) -> Result<Value, EvalError> {
    match expr {
        Expr::Int(v) => Ok(Value::Int(*v, ScalarType::I32)),
        Expr::Bool(b) => Ok(Value::Bool(*b)),
        Expr::Var(name) => env
            .get(name)
            .cloned()
            .ok_or_else(|| EvalError::MissingVariable(name.clone())),
        Expr::Not(inner) => Ok(Value::Bool(!eval_expr(inner, env)?.as_bool())),
        Expr::Neg(inner) => {
            let value = eval_expr(inner, env)?;
            let v = value.as_int();
            // Unary negation overflow is only possible at the signed
            // minimum of the operand type; the corpus compares this
            // against native behaviour. The operand's own type rules
            // (AFV-12 fixed-width types included); a boolean operand
            // keeps the historical i32 check.
            let ty = match &value {
                Value::Int(_, ty) => ty.clone(),
                Value::Bool(_) => ScalarType::I32,
            };
            if ty.is_unbounded() {
                let result = v.checked_neg().ok_or_else(|| {
                    EvalError::Unsupported(
                        "mathematical integer negation exceeds the host i128 envelope \
                     (concrete evaluation only; the solver model is unbounded)"
                            .to_string(),
                    )
                })?;
                return Ok(Value::Int(result, ty));
            }
            let result = check_range(-v, &Some(ty.clone()), "neg")?;
            Ok(Value::Int(result, ty))
        }
        Expr::If { cond, then, else_ } => {
            if eval_expr(cond, env)?.as_bool() {
                eval_expr(then, env)
            } else {
                eval_expr(else_, env)
            }
        }
        Expr::BinOp {
            op,
            lhs,
            rhs,
            width,
        } => {
            let l = eval_expr(lhs, env)?;
            let r = eval_expr(rhs, env)?;
            let (li, ri) = (l.as_int(), r.as_int());
            // Result type: the operation width when present; else an
            // unbounded operand keeps the result unbounded (AFV-14
            // mathematical arithmetic carries `width: None`), and
            // anything else keeps the historical i32 label.
            let result_ty = width.clone().unwrap_or_else(|| {
                [l.clone(), r.clone()]
                    .into_iter()
                    .find_map(|v| match v {
                        Value::Int(_, ty) if ty.is_unbounded() => Some(ty),
                        _ => None,
                    })
                    .unwrap_or(ScalarType::I32)
            });
            if width.is_none() && matches!(op, BinOpKind::Add | BinOpKind::Sub | BinOpKind::Mul) {
                // Mathematical (unbounded) arithmetic: exact in the
                // solver; concrete evaluation can only report the
                // host i128 envelope as unsupported, never panic.
                let raw = match op {
                    BinOpKind::Add => li.checked_add(ri),
                    BinOpKind::Sub => li.checked_sub(ri),
                    _ => li.checked_mul(ri),
                };
                let value = raw.ok_or_else(|| {
                    EvalError::Unsupported(
                        "mathematical integer arithmetic exceeds the host i128 envelope \
                     (concrete evaluation only; the solver model is unbounded)"
                            .to_string(),
                    )
                })?;
                return Ok(Value::Int(value, result_ty));
            }
            match op {
                BinOpKind::Add => Ok(Value::Int(check_range(li + ri, width, "+")?, result_ty)),
                BinOpKind::Sub => Ok(Value::Int(check_range(li - ri, width, "-")?, result_ty)),
                BinOpKind::Mul => Ok(Value::Int(check_range(li * ri, width, "*")?, result_ty)),
                BinOpKind::SatAdd => Ok(Value::Int(clamp(li + ri, &result_ty), result_ty)),
                BinOpKind::SatSub => Ok(Value::Int(clamp(li - ri, &result_ty), result_ty)),
                BinOpKind::Eq => Ok(Value::Bool(li == ri)),
                BinOpKind::Ne => Ok(Value::Bool(li != ri)),
                BinOpKind::Lt => Ok(Value::Bool(li < ri)),
                BinOpKind::Le => Ok(Value::Bool(li <= ri)),
                BinOpKind::Gt => Ok(Value::Bool(li > ri)),
                BinOpKind::Ge => Ok(Value::Bool(li >= ri)),
                BinOpKind::And => Ok(Value::Bool(l.as_bool() && r.as_bool())),
                BinOpKind::Or => Ok(Value::Bool(l.as_bool() || r.as_bool())),
            }
        }
    }
}

pub(crate) enum Flow {
    Continue,
    Return(Value),
    Raise(String),
}

pub(crate) fn exec_block(
    stmts: &[Stmt],
    env: &mut BTreeMap<String, Value>,
) -> Result<Flow, EvalError> {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, expr } | Stmt::Assign { name, expr } => {
                let value = eval_expr(expr, env)?;
                env.insert(name.clone(), value);
            }
            Stmt::Return(expr) => return Ok(Flow::Return(eval_expr(expr, env)?)),
            Stmt::Raise { exception } => return Ok(Flow::Raise(exception.clone())),
            Stmt::If { cond, then, else_ } => {
                let branch = if eval_expr(cond, env)?.as_bool() {
                    then
                } else {
                    else_
                };
                match exec_block(branch, env)? {
                    Flow::Return(value) => return Ok(Flow::Return(value)),
                    Flow::Raise(exception) => return Ok(Flow::Raise(exception)),
                    Flow::Continue => {}
                }
            }
        }
    }
    Ok(Flow::Continue)
}

/// Evaluate a typed body on concrete inputs (name → value).
///
/// # Errors
/// [`EvalError`] on checked overflow (panic), a missing input, or an
/// unmodelled construct.
pub fn eval_body(body: &TypedBody, inputs: &BTreeMap<String, Value>) -> Result<Value, EvalError> {
    let mut env: BTreeMap<String, Value> = BTreeMap::new();
    for param in body.variables() {
        let value = inputs
            .get(&param.name)
            .ok_or_else(|| EvalError::MissingVariable(param.name.clone()))?;
        // Seed booleans as 0/1 ints for enum/bool params so comparisons
        // against discriminants and literals behave uniformly.
        let seeded = match (&param.ty, value) {
            (ScalarType::Bool, Value::Bool(b)) => Value::Int(i128::from(*b), ScalarType::Bool),
            (_, Value::Bool(b)) => Value::Int(i128::from(*b), param.ty.clone()),
            (_, other) => other.clone(),
        };
        env.insert(param.name.clone(), seeded);
    }
    match exec_block(&body.body, &mut env)? {
        Flow::Return(value) => Ok(value),
        Flow::Raise(exception) => Err(EvalError::Raised { exception }),
        Flow::Continue => Err(EvalError::Unsupported(
            "body falls off the end without returning".to_string(),
        )),
    }
}
