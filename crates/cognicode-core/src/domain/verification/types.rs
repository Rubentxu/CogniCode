//! Typed scalar body vocabulary (AFV-01).
//!
//! The initial Rust scalar fragment — exactly what it accepts:
//!
//! - one function (free or a method on `&self`) with scalar parameters
//!   (`i32`, `usize`, `bool`, or a fieldless enum used as a match
//!   scrutinee) and a scalar return (`i32`, `usize`, `bool`);
//! - `&self` fields of scalar type, read as plain variables;
//! - statements: `let`, assignment to a variable/field, `if`/`else`, tail
//!   expression and `return`;
//! - expressions: literals, variables, `+ - *` (checked: panic on
//!   overflow, modelled explicitly), `saturating_add`/`saturating_sub`,
//!   comparisons, `&&`/`||`/`!`, unary `-`, `if` expressions and `match`
//!   over a fieldless enum parameter;
//! - everything else (loops, calls, references, closures, indexing,
//!   non-scalar types, …) is `Unsupported` with the offending span.
//!
//! No analyzed code is ever executed here: this module is the pure
//! vocabulary the frontend lowers source into and the formula builder
//! and evaluator consume.

use serde::{Deserialize, Serialize};

/// Profile identifier published with every result of this slice.
pub const PROFILE_ID: &str = "rust-scalar-v1";

/// A source span in one file of the revision under analysis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSpan {
    /// Revision-relative file path.
    pub file: String,
    pub start_line: u32,
    pub start_column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

/// A scalar parameter (or `self` field) of a typed body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScalarParam {
    pub name: String,
    pub ty: ScalarType,
    pub span: SourceSpan,
}

/// Machine scalar types in the fragment. `usize` is modelled over the
/// target's 64-bit range (`0..=u64::MAX`); the target is recorded in the
/// report, not silently assumed elsewhere.
///
/// AFV-12 (CGH-370) adds the fixed-width integer types of the Go
/// profile (`go-scalar-v1`): `i8`/`i16`/`i64`/`u8`/`u16`/`u32`/`u64`.
/// They are additive — the Rust frontend never produces them and
/// previously published JSON still deserializes unchanged — and they
/// share the existing range/bounds machinery, so the backend decides
/// Go bodies with the same solver path as Rust bodies.
///
/// AFV-14 (CGH-372) adds [`ScalarType::PyInt`], the mathematical
/// integer of the Python profile (`python-scalar-v1`). It is *not* a
/// machine width: it has no wrap, no overflow and no bounds
/// assertion in the SMT query (the solver's `Int` sort is already
/// unbounded). It must never be conflated with a Rust `u32`/`i32`:
/// the report publishes it under its own name with an explicit
/// assumption string (see `formula::bound_assumption`). The
/// `(i128, i128)` pair [`ScalarType::range`] returns for it is only
/// the host-side literal/concrete-evaluation envelope, never an
/// assertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalarType {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    Usize,
    /// Python `int`: exact mathematical integer, unbounded. Only
    /// the Python frontend produces it (AFV-14).
    PyInt,
    Bool,
    /// Fieldless enum parameter. Discriminants follow the source order
    /// of the `match` arms over this parameter, starting at 0.
    Enum {
        type_name: String,
        variant_count: usize,
    },
}

impl ScalarType {
    /// Whether this type is the unbounded mathematical integer
    /// (AFV-14): no machine bounds exist to assert, and checked
    /// operations over it carry no overflow guard.
    #[must_use]
    pub fn is_unbounded(&self) -> bool {
        matches!(self, Self::PyInt)
    }

    /// Inclusive `(min, max)` mathematical range used by the model.
    ///
    /// For [`ScalarType::PyInt`] this is the host `i128` envelope
    /// only; the SMT query asserts no bounds for it (see
    /// `formula::build_query`), so the pair never constrains the
    /// solver.
    #[must_use]
    pub fn range(&self) -> (i128, i128) {
        match self {
            Self::I8 => (i8::MIN as i128, i8::MAX as i128),
            Self::I16 => (i16::MIN as i128, i16::MAX as i128),
            Self::I32 => (i32::MIN as i128, i32::MAX as i128),
            Self::I64 => (i64::MIN as i128, i64::MAX as i128),
            Self::U8 => (0, u8::MAX as i128),
            Self::U16 => (0, u16::MAX as i128),
            Self::U32 => (0, u32::MAX as i128),
            Self::U64 => (0, u64::MAX as i128),
            Self::Usize => (0, u64::MAX as i128),
            Self::PyInt => (i128::MIN, i128::MAX),
            Self::Bool => (0, 1),
            Self::Enum { variant_count, .. } => (0, variant_count.saturating_sub(1) as i128),
        }
    }

    /// Stable lowercase name for diagnostics and assumptions.
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::I8 => "i8".to_string(),
            Self::I16 => "i16".to_string(),
            Self::I32 => "i32".to_string(),
            Self::I64 => "i64".to_string(),
            Self::U8 => "u8".to_string(),
            Self::U16 => "u16".to_string(),
            Self::U32 => "u32".to_string(),
            Self::U64 => "u64".to_string(),
            Self::Usize => "usize".to_string(),
            Self::PyInt => "py_int".to_string(),
            Self::Bool => "bool".to_string(),
            Self::Enum { type_name, .. } => type_name.clone(),
        }
    }
}

/// Binary operators of the fragment. Arithmetic is Rust-exact:
/// `Add`/`Sub`/`Mul` are checked (panic on overflow in a debug build),
/// `SatAdd`/`SatSub` saturate at the type bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinOpKind {
    Add,
    Sub,
    Mul,
    SatAdd,
    SatSub,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

/// Scalar expression (typed body IR).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Expr {
    Int(i128),
    Bool(bool),
    Var(String),
    BinOp {
        op: BinOpKind,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        /// Operand machine type for arithmetic (checked/saturating
        /// bounds). `None` in contract expressions, which are pure
        /// mathematical integer formulas over the body variables.
        width: Option<ScalarType>,
    },
    Not(Box<Expr>),
    Neg(Box<Expr>),
    If {
        cond: Box<Expr>,
        then: Box<Expr>,
        else_: Box<Expr>,
    },
}

impl Expr {
    /// Convenience constructor for a contract/body binary operation.
    #[must_use]
    pub fn bin(op: BinOpKind, lhs: Expr, rhs: Expr, width: Option<ScalarType>) -> Self {
        Self::BinOp {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            width,
        }
    }

    /// Variable names read by this expression.
    #[must_use]
    pub fn variables(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.collect_variables(&mut out);
        out
    }

    fn collect_variables(&self, out: &mut Vec<String>) {
        match self {
            Self::Int(_) | Self::Bool(_) => {}
            Self::Var(name) => {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
            Self::BinOp { lhs, rhs, .. } => {
                lhs.collect_variables(out);
                rhs.collect_variables(out);
            }
            Self::Not(inner) | Self::Neg(inner) => inner.collect_variables(out),
            Self::If { cond, then, else_ } => {
                cond.collect_variables(out);
                then.collect_variables(out);
                else_.collect_variables(out);
            }
        }
    }

    /// Copy with every `Var(name)` replaced by `replacement(name)` when present.
    #[must_use]
    pub fn substitute(&self, replacement: &dyn Fn(&str) -> Option<Expr>) -> Self {
        match self {
            Self::Var(name) => replacement(name).unwrap_or_else(|| self.clone()),
            Self::BinOp {
                op,
                lhs,
                rhs,
                width,
            } => Self::BinOp {
                op: *op,
                lhs: Box::new(lhs.substitute(replacement)),
                rhs: Box::new(rhs.substitute(replacement)),
                width: width.clone(),
            },
            Self::Not(inner) => Self::Not(Box::new(inner.substitute(replacement))),
            Self::Neg(inner) => Self::Neg(Box::new(inner.substitute(replacement))),
            Self::If { cond, then, else_ } => Self::If {
                cond: Box::new(cond.substitute(replacement)),
                then: Box::new(then.substitute(replacement)),
                else_: Box::new(else_.substitute(replacement)),
            },
            Self::Int(_) | Self::Bool(_) => self.clone(),
        }
    }
}

/// Statement of a typed body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Stmt {
    Let {
        name: String,
        expr: Expr,
    },
    Assign {
        name: String,
        expr: Expr,
    },
    If {
        cond: Expr,
        then: Vec<Stmt>,
        else_: Vec<Stmt>,
    },
    Return(Expr),
    /// Modelled exception exit (AFV-14): the path raises the named
    /// exception instead of returning. Only the Python frontend
    /// produces it, and only for explicit `raise` statements whose
    /// exception identity is a plain name in the source. Symbolic
    /// execution keeps these paths separate from returning paths;
    /// see `formula::ExceptionPath`.
    Raise {
        exception: String,
    },
}

/// A function body lowered to the scalar fragment, with provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedBody {
    /// Qualified symbol, e.g. `step` or `QueuePolicy::admits`.
    pub symbol: String,
    /// File of the revision the body was read from.
    pub file: String,
    /// Span of the whole function item.
    pub span: SourceSpan,
    /// Scalar parameters, in declaration order.
    pub params: Vec<ScalarParam>,
    /// Scalar `self` fields, read as variables named after the field.
    pub self_fields: Vec<ScalarParam>,
    pub return_type: ScalarType,
    pub body: Vec<Stmt>,
    /// SHA-256 (hex) of the function source text.
    pub body_digest: String,
    /// Fragment profile this body was accepted under.
    pub profile: String,
}

impl TypedBody {
    /// Every modelled variable: `self` fields first, then parameters.
    #[must_use]
    pub fn variables(&self) -> Vec<ScalarParam> {
        let mut vars = self.self_fields.clone();
        vars.extend(self.params.iter().cloned());
        vars
    }
}
