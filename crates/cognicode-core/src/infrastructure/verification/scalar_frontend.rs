//! Rust scalar frontend (AFV-01): `syn` source → typed body.
//!
//! Reads a revision's `.rs` sources and lowers exactly one unambiguous
//! symbol into the domain scalar fragment (see
//! [`crate::domain::verification::types`]). Analysis is purely
//! syntactic: nothing from the analyzed revision is compiled or
//! executed. Anything outside the declared fragment is refused as
//! `Unsupported` with its span — never guessed.

use std::collections::BTreeMap;

use syn::spanned::Spanned;
use syn::{BinOp, Block, Expr, FnArg, ImplItem, Item, Lit, Pat, ReturnType, Stmt, Type, UnOp};

use crate::domain::verification::outcome::sha256_hex;
use crate::domain::verification::port::{ProviderError, SourceFile, TypedBodyProvider};
use crate::domain::verification::types::{
    BinOpKind, Expr as IrExpr, PROFILE_ID, ScalarParam, ScalarType, SourceSpan, Stmt as IrStmt,
    TypedBody,
};

/// `TypedBodyProvider` backed by `syn` over in-memory revision sources.
#[derive(Debug, Default)]
pub struct RustScalarBodyProvider;

fn span_of(file: &str, span: proc_macro2::Span) -> SourceSpan {
    let start = span.start();
    let end = span.end();
    SourceSpan {
        file: file.to_string(),
        start_line: start.line as u32,
        start_column: start.column as u32 + 1,
        end_line: end.line as u32,
        end_column: end.column as u32 + 1,
    }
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

/// One syntactic definition of the requested name.
enum Candidate<'a> {
    Free(&'a syn::ItemFn),
    Method(&'a syn::ImplItemFn),
}

#[derive(Default)]
struct LowerCtx {
    /// Variable name → known scalar/enum type.
    types: BTreeMap<String, ScalarType>,
    /// Enum parameter name → discriminants seen in its `match`.
    enum_counts: BTreeMap<String, usize>,
}

struct Loader<'a> {
    file: &'a str,
    path: &'a str,
    ctx: LowerCtx,
}

impl<'a> Loader<'a> {
    fn err(&self, span: proc_macro2::Span, construct: impl Into<String>) -> ProviderError {
        unsupported(self.path, Some(span_of(self.path, span)), construct)
    }

    fn scalar_type(&self, ty: &Type, span: proc_macro2::Span) -> Result<ScalarType, ProviderError> {
        match ty {
            Type::Path(tp) if tp.qself.is_none() => {
                let last = tp
                    .path
                    .segments
                    .last()
                    .ok_or_else(|| self.err(span, "empty type path"))?;
                match last.ident.to_string().as_str() {
                    "i32" => Ok(ScalarType::I32),
                    "usize" => Ok(ScalarType::Usize),
                    "bool" => Ok(ScalarType::Bool),
                    other => Ok(ScalarType::Enum {
                        type_name: other.to_string(),
                        variant_count: 0,
                    }),
                }
            }
            Type::Reference(_) => Err(self.err(span, "reference type parameter")),
            _ => Err(self.err(span, "non-path parameter type")),
        }
    }

    fn ident_pat(&self, pat: &Pat, span: proc_macro2::Span) -> Result<String, ProviderError> {
        match pat {
            Pat::Ident(ident) if ident.subpat.is_none() => Ok(ident.ident.to_string()),
            _ => Err(self.err(span, "non-identifier binding pattern")),
        }
    }

    fn infer(&self, expr: &IrExpr) -> Option<ScalarType> {
        match expr {
            IrExpr::Var(name) => self.ctx.types.get(name).cloned(),
            IrExpr::Bool(_) => Some(ScalarType::Bool),
            IrExpr::BinOp {
                op,
                lhs,
                rhs: _,
                width,
            } => match op {
                BinOpKind::Add
                | BinOpKind::Sub
                | BinOpKind::Mul
                | BinOpKind::SatAdd
                | BinOpKind::SatSub => width.clone().or_else(|| self.infer(lhs)),
                BinOpKind::Eq
                | BinOpKind::Ne
                | BinOpKind::Lt
                | BinOpKind::Le
                | BinOpKind::Gt
                | BinOpKind::Ge
                | BinOpKind::And
                | BinOpKind::Or => Some(ScalarType::Bool),
            },
            IrExpr::Not(_) => Some(ScalarType::Bool),
            IrExpr::Neg(inner) => self.infer(inner),
            IrExpr::If { then, .. } => self.infer(then),
            IrExpr::Int(_) => None,
        }
    }

    fn lower_expr(&mut self, expr: &Expr) -> Result<IrExpr, ProviderError> {
        match expr {
            Expr::Lit(lit) => self.lower_lit(&lit.lit, lit.span()),
            Expr::Path(path) => {
                if path.qself.is_some() || path.path.segments.len() != 1 {
                    return Err(self.err(expr.span(), "path is not a plain variable"));
                }
                let name = path.path.segments[0].ident.to_string();
                if self.ctx.types.contains_key(&name) {
                    Ok(IrExpr::Var(name))
                } else {
                    Err(self.err(
                        expr.span(),
                        format!("`{name}` is not a scalar variable in scope"),
                    ))
                }
            }
            Expr::Field(field) => {
                let base_is_self = matches!(
                    &*field.base,
                    Expr::Path(p) if p.qself.is_none()
                        && p.path.segments.len() == 1
                        && p.path.segments[0].ident == "self"
                );
                if !base_is_self {
                    return Err(self.err(expr.span(), "field access other than `self.<field>`"));
                }
                match &field.member {
                    syn::Member::Named(name) => {
                        let field_name = name.to_string();
                        if self.ctx.types.contains_key(&field_name) {
                            Ok(IrExpr::Var(field_name))
                        } else {
                            Err(self.err(
                                expr.span(),
                                format!("`self.{field_name}` is not a scalar field"),
                            ))
                        }
                    }
                    syn::Member::Unnamed(_) => Err(self.err(expr.span(), "tuple field access")),
                }
            }
            Expr::Binary(bin) => self.lower_binary(bin),
            Expr::Unary(un) => {
                let inner = self.lower_expr(&un.expr)?;
                match &un.op {
                    UnOp::Neg(_) => Ok(IrExpr::Neg(Box::new(inner))),
                    UnOp::Not(_) => Ok(IrExpr::Not(Box::new(inner))),
                    _ => Err(self.err(expr.span(), "unsupported unary operator")),
                }
            }
            Expr::Paren(paren) => self.lower_expr(&paren.expr),
            Expr::Group(group) => self.lower_expr(&group.expr),
            Expr::If(if_expr) => self.lower_if_expr(if_expr),
            Expr::Match(match_expr) => self.lower_match(match_expr),
            Expr::Block(block) => self.lower_tail_block(&block.block, expr.span()),
            Expr::MethodCall(call) => self.lower_method_call(call),
            Expr::Call(_) => Err(self.err(expr.span(), "function call")),
            Expr::Reference(_) => Err(self.err(expr.span(), "reference expression")),
            Expr::Assign(_) => Err(self.err(expr.span(), "assignment in expression position")),
            other => Err(self.err(
                other.span(),
                format!("unsupported expression `{}`", expr_kind(other)),
            )),
        }
    }

    fn lower_lit(&self, lit: &Lit, span: proc_macro2::Span) -> Result<IrExpr, ProviderError> {
        match lit {
            Lit::Int(int) => {
                let cleaned: String = int.base10_digits().chars().filter(|c| *c != '_').collect();
                cleaned
                    .parse::<i128>()
                    .map(IrExpr::Int)
                    .map_err(|_| self.err(span, "integer literal out of range"))
            }
            Lit::Bool(b) => Ok(IrExpr::Bool(b.value)),
            _ => Err(self.err(span, "non-integer/boolean literal")),
        }
    }

    fn lower_binary(&mut self, bin: &syn::ExprBinary) -> Result<IrExpr, ProviderError> {
        let lhs = self.lower_expr(&bin.left)?;
        let rhs = self.lower_expr(&bin.right)?;
        let (op, width) = match &bin.op {
            BinOp::Add(_) => (BinOpKind::Add, self.arith_width(&lhs, &rhs)),
            BinOp::Sub(_) => (BinOpKind::Sub, self.arith_width(&lhs, &rhs)),
            BinOp::Mul(_) => (BinOpKind::Mul, self.arith_width(&lhs, &rhs)),
            BinOp::Eq(_) => (BinOpKind::Eq, None),
            BinOp::Ne(_) => (BinOpKind::Ne, None),
            BinOp::Lt(_) => (BinOpKind::Lt, None),
            BinOp::Le(_) => (BinOpKind::Le, None),
            BinOp::Gt(_) => (BinOpKind::Gt, None),
            BinOp::Ge(_) => (BinOpKind::Ge, None),
            BinOp::And(_) => (BinOpKind::And, None),
            BinOp::Or(_) => (BinOpKind::Or, None),
            _other => {
                return Err(self.err(
                    bin.span(),
                    "unsupported binary operator (only + - * == != < <= > >= && ||)",
                ));
            }
        };
        Ok(IrExpr::bin(op, lhs, rhs, width))
    }

    fn arith_width(&self, lhs: &IrExpr, rhs: &IrExpr) -> Option<ScalarType> {
        self.infer(lhs)
            .filter(|t| matches!(t, ScalarType::I32 | ScalarType::Usize))
            .or_else(|| {
                self.infer(rhs)
                    .filter(|t| matches!(t, ScalarType::I32 | ScalarType::Usize))
            })
    }

    fn lower_method_call(&mut self, call: &syn::ExprMethodCall) -> Result<IrExpr, ProviderError> {
        let method = call.method.to_string();
        let op = match method.as_str() {
            "saturating_add" => BinOpKind::SatAdd,
            "saturating_sub" => BinOpKind::SatSub,
            _ => {
                return Err(self.err(
                    call.span(),
                    format!("method call `.{method}` (only saturating_add/saturating_sub)"),
                ));
            }
        };
        if call.args.len() != 1 {
            return Err(self.err(call.span(), "saturating operation needs one argument"));
        }
        let receiver = self.lower_expr(&call.receiver)?;
        let width = self.infer(&receiver);
        let arg = self.lower_expr(&call.args[0])?;
        Ok(IrExpr::bin(op, receiver, arg, width))
    }

    fn lower_tail_block(
        &mut self,
        block: &Block,
        span: proc_macro2::Span,
    ) -> Result<IrExpr, ProviderError> {
        // Expression-position blocks in the fragment are a single tail
        // expression; statementful blocks belong to statement position
        // (`Stmt::If`), where `let` bindings are modelled.
        if block.stmts.len() == 1
            && let Stmt::Expr(expr, None) = &block.stmts[0]
        {
            match expr {
                Expr::Return(_) => Err(self.err(span, "`return` inside an expression block")),
                _ => self.lower_expr(expr),
            }
        } else {
            Err(self.err(
                span,
                "block expression with statements (use statement position)",
            ))
        }
    }

    fn lower_if_expr(&mut self, if_expr: &syn::ExprIf) -> Result<IrExpr, ProviderError> {
        let cond = self.lower_expr(&if_expr.cond)?;
        let then = self.lower_tail_block(&if_expr.then_branch, if_expr.then_branch.span())?;
        let else_expr = match &if_expr.else_branch {
            Some((_, branch)) => self.lower_expr(branch)?,
            None => {
                return Err(self.err(if_expr.span(), "`if` expression without `else`"));
            }
        };
        Ok(IrExpr::If {
            cond: Box::new(cond),
            then: Box::new(then),
            else_: Box::new(else_expr),
        })
    }

    fn lower_match(&mut self, match_expr: &syn::ExprMatch) -> Result<IrExpr, ProviderError> {
        let scrutinee = match &*match_expr.expr {
            Expr::Path(p) if p.qself.is_none() && p.path.segments.len() == 1 => {
                p.path.segments[0].ident.to_string()
            }
            _ => {
                return Err(self.err(
                    match_expr.span(),
                    "`match` scrutinee is not a plain enum parameter",
                ));
            }
        };
        if !matches!(
            self.ctx.types.get(&scrutinee),
            Some(ScalarType::Enum { .. })
        ) {
            return Err(self.err(
                match_expr.span(),
                format!("`match` scrutinee `{scrutinee}` is not an enum parameter"),
            ));
        }
        if match_expr.arms.is_empty() {
            return Err(self.err(match_expr.span(), "empty `match`"));
        }
        // Discriminants follow arm source order (documented in the
        // domain vocabulary); a trailing `_` arm becomes the else.
        self.ctx
            .enum_counts
            .insert(scrutinee.clone(), match_expr.arms.len());
        let mut lowered: Vec<IrExpr> = Vec::new();
        let mut has_wildcard = false;
        for arm in &match_expr.arms {
            match &arm.pat {
                Pat::Path(p) if p.qself.is_none() && !p.path.segments.is_empty() => {
                    lowered.push(self.lower_expr(&arm.body)?);
                }
                Pat::Wild(_) => {
                    has_wildcard = true;
                    lowered.push(self.lower_expr(&arm.body)?);
                }
                _ => {
                    return Err(self.err(
                        arm.pat.span(),
                        "match arm pattern is not a plain variant name",
                    ));
                }
            }
        }
        if has_wildcard && lowered.len() > 1 {
            // Wildcard body is only sound as the final else; the
            // chain below already uses the last body as else.
        }
        let mut result = lowered.pop().unwrap_or(IrExpr::Int(0));
        for (index, body) in lowered.into_iter().enumerate().rev() {
            let cond = IrExpr::bin(
                BinOpKind::Eq,
                IrExpr::Var(scrutinee.clone()),
                IrExpr::Int(index as i128),
                None,
            );
            result = IrExpr::If {
                cond: Box::new(cond),
                then: Box::new(body),
                else_: Box::new(result),
            };
        }
        Ok(result)
    }

    fn lower_if_stmt(&mut self, if_expr: &syn::ExprIf) -> Result<IrStmt, ProviderError> {
        let cond = self.lower_expr(&if_expr.cond)?;
        let then = self.lower_stmts(&if_expr.then_branch.stmts)?;
        let else_ = match &if_expr.else_branch {
            None => Vec::new(),
            Some((_, branch)) => match &**branch {
                Expr::If(inner) => vec![self.lower_if_stmt(inner)?],
                Expr::Block(block) => self.lower_stmts(&block.block.stmts)?,
                _ => {
                    let value = self.lower_expr(branch)?;
                    vec![IrStmt::Return(value)]
                }
            },
        };
        Ok(IrStmt::If { cond, then, else_ })
    }

    fn assign_target(&self, expr: &Expr, span: proc_macro2::Span) -> Result<String, ProviderError> {
        match expr {
            Expr::Path(p) if p.qself.is_none() && p.path.segments.len() == 1 => {
                Ok(p.path.segments[0].ident.to_string())
            }
            Expr::Field(field)
                if matches!(
                    &*field.base,
                    Expr::Path(p) if p.qself.is_none()
                        && p.path.segments.len() == 1
                        && p.path.segments[0].ident == "self"
                ) =>
            {
                match &field.member {
                    syn::Member::Named(name) => Ok(name.to_string()),
                    syn::Member::Unnamed(_) => Err(self.err(span, "tuple field assignment")),
                }
            }
            _ => Err(self.err(span, "assignment target is not a variable/`self` field")),
        }
    }

    fn lower_stmts(&mut self, stmts: &[Stmt]) -> Result<Vec<IrStmt>, ProviderError> {
        let mut out = Vec::new();
        let last = stmts.len().saturating_sub(1);
        for (index, stmt) in stmts.iter().enumerate() {
            let is_last = index == last;
            match stmt {
                Stmt::Local(local) => {
                    let name = self.ident_pat(&local.pat, local.pat.span())?;
                    let Some(init) = &local.init else {
                        return Err(self.err(stmt.span(), "`let` without initializer"));
                    };
                    let value = self.lower_expr(&init.expr)?;
                    if let Some(ty) = self.infer(&value) {
                        self.ctx.types.insert(name.clone(), ty);
                    }
                    out.push(IrStmt::Let { name, expr: value });
                }
                Stmt::Expr(expr, semi) => match expr {
                    Expr::Return(ret) => {
                        let Some(inner) = &ret.expr else {
                            return Err(self.err(expr.span(), "`return` without a value"));
                        };
                        let value = self.lower_expr(inner)?;
                        out.push(IrStmt::Return(value));
                    }
                    Expr::If(if_expr) => {
                        let lowered = self.lower_if_stmt(if_expr)?;
                        out.push(lowered);
                    }
                    Expr::Assign(assign) => {
                        let name = self.assign_target(&assign.left, expr.span())?;
                        let value = self.lower_expr(&assign.right)?;
                        out.push(IrStmt::Assign { name, expr: value });
                    }
                    _ => {
                        if !is_last || semi.is_some() {
                            return Err(self.err(
                                expr.span(),
                                "expression statement (only a tail expression may close a block)",
                            ));
                        }
                        let value = self.lower_expr(expr)?;
                        out.push(IrStmt::Return(value));
                    }
                },
                Stmt::Item(_) => {
                    return Err(self.err(stmt.span(), "item statement inside body"));
                }
                Stmt::Macro(mac) => {
                    return Err(self.err(mac.span(), "macro statement inside body"));
                }
            }
        }
        Ok(out)
    }
}

fn expr_kind(expr: &Expr) -> &'static str {
    match expr {
        Expr::Array(_) => "array",
        Expr::Await(_) => "await",
        Expr::Break(_) => "break",
        Expr::Call(_) => "call",
        Expr::Cast(_) => "cast",
        Expr::Closure(_) => "closure",
        Expr::Continue(_) => "continue",
        Expr::ForLoop(_) => "for loop",
        Expr::Index(_) => "indexing",
        Expr::Let(_) => "let-else condition",
        Expr::Loop(_) => "loop",
        Expr::Range(_) => "range",
        Expr::Struct(_) => "struct expression",
        Expr::Try(_) => "try",
        Expr::TryBlock(_) => "try block",
        Expr::Tuple(_) => "tuple",
        Expr::While(_) => "while loop",
        Expr::Yield(_) => "yield",
        _ => "other",
    }
}

impl TypedBodyProvider for RustScalarBodyProvider {
    fn load(&self, sources: &[SourceFile], symbol: &str) -> Result<TypedBody, ProviderError> {
        let parts: Vec<&str> = symbol.split("::").filter(|p| !p.is_empty()).collect();
        let (qualifier, name) = match parts.as_slice() {
            [n] => (None, *n),
            [q, n] => (Some(*q), *n),
            _ => {
                return Err(ProviderError::NotFound {
                    symbol: symbol.to_string(),
                });
            }
        };

        // Parse every source; a revision that does not parse is
        // refused rather than partially read.
        let mut parsed_files: Vec<syn::File> = Vec::with_capacity(sources.len());
        for source in sources {
            let file = syn::parse_file(&source.text).map_err(|e| ProviderError::Parse {
                file: source.path.clone(),
                message: e.to_string(),
            })?;
            parsed_files.push(file);
        }

        struct Found<'a> {
            source_index: usize,
            qualified: String,
            impl_type: Option<String>,
            candidate: Candidate<'a>,
        }
        let mut found: Vec<Found<'_>> = Vec::new();
        for (index, (file, source)) in parsed_files.iter().zip(sources.iter()).enumerate() {
            for item in &file.items {
                if let Item::Fn(func) = item
                    && func.sig.ident == name
                    && qualifier.is_none()
                {
                    found.push(Found {
                        source_index: index,
                        qualified: format!("{}:{name}", source.path),
                        impl_type: None,
                        candidate: Candidate::Free(func),
                    });
                }
                if let Item::Impl(impl_block) = item {
                    let impl_type = match &*impl_block.self_ty {
                        Type::Path(tp) => tp.path.segments.last().map(|s| s.ident.to_string()),
                        _ => None,
                    };
                    if qualifier.is_some() && impl_type.as_deref() != qualifier {
                        continue;
                    }
                    for inner in &impl_block.items {
                        if let ImplItem::Fn(method) = inner
                            && method.sig.ident == name
                        {
                            let qualified = format!(
                                "{}::{}::{name}",
                                source.path,
                                impl_type.as_deref().unwrap_or("?")
                            );
                            found.push(Found {
                                source_index: index,
                                qualified,
                                impl_type: impl_type.clone(),
                                candidate: Candidate::Method(method),
                            });
                        }
                    }
                }
            }
        }

        if found.is_empty() {
            return Err(ProviderError::NotFound {
                symbol: symbol.to_string(),
            });
        }
        if found.len() > 1 {
            return Err(ProviderError::Ambiguous {
                symbol: symbol.to_string(),
                candidates: found.iter().map(|f| f.qualified.clone()).collect(),
            });
        }
        let picked = &found[0];
        let source = &sources[picked.source_index];
        let parsed = &parsed_files[picked.source_index];
        let (sig, block, ident) = match &picked.candidate {
            Candidate::Free(f) => (&f.sig, &*f.block, f.sig.ident.span()),
            Candidate::Method(m) => (&m.sig, &m.block, m.sig.ident.span()),
        };

        let path = source.path.as_str();
        let mut loader = Loader {
            file: &source.text,
            path,
            ctx: LowerCtx::default(),
        };
        let _ = loader.file;

        // `self` fields from the struct definition in the same file.
        let mut self_fields: Vec<ScalarParam> = Vec::new();
        if let Some(type_name) = &picked.impl_type {
            let mut struct_found = false;
            for item in &parsed.items {
                if let Item::Struct(item_struct) = item
                    && item_struct.ident == type_name.as_str()
                {
                    struct_found = true;
                    if let syn::Fields::Named(named) = &item_struct.fields {
                        for field in &named.named {
                            let Some(field_ident) = &field.ident else {
                                continue;
                            };
                            let field_name = field_ident.to_string();
                            let span = field_ident.span();
                            let ty = loader.scalar_type(&field.ty, span)?;
                            if matches!(ty, ScalarType::Enum { .. }) {
                                return Err(loader.err(
                                    span,
                                    format!("`self` field `{field_name}` is not a scalar field"),
                                ));
                            }
                            loader.ctx.types.insert(field_name.clone(), ty.clone());
                            self_fields.push(ScalarParam {
                                name: field_name,
                                ty,
                                span: span_of(path, span),
                            });
                        }
                    }
                }
            }
            if !struct_found {
                return Err(unsupported(
                    path,
                    Some(span_of(path, ident)),
                    format!("`self` type `{type_name}` has no struct definition in this file"),
                ));
            }
        }

        // Parameters.
        let mut params: Vec<ScalarParam> = Vec::new();
        for input in &sig.inputs {
            match input {
                FnArg::Receiver(receiver) => {
                    if receiver.colon_token.is_some() {
                        return Err(loader.err(receiver.self_token.span(), "typed `self` receiver"));
                    }
                    if picked.impl_type.is_none() {
                        return Err(loader.err(
                            receiver.self_token.span(),
                            "`self` receiver outside an impl block",
                        ));
                    }
                }
                FnArg::Typed(pat_type) => {
                    let name = loader.ident_pat(&pat_type.pat, pat_type.pat.span())?;
                    let span = pat_type.pat.span();
                    let ty = loader.scalar_type(&pat_type.ty, span)?;
                    loader.ctx.types.insert(name.clone(), ty.clone());
                    params.push(ScalarParam {
                        name,
                        ty,
                        span: span_of(path, span),
                    });
                }
            }
        }

        // Return type: scalar i32/usize/bool only in this fragment.
        let return_type = match &sig.output {
            ReturnType::Default => {
                return Err(loader.err(
                    ident,
                    "function returns `()`; the fragment needs a scalar return",
                ));
            }
            ReturnType::Type(_, ty) => {
                let scalar = loader.scalar_type(ty.as_ref(), ident)?;
                if matches!(scalar, ScalarType::Enum { .. }) {
                    return Err(
                        loader.err(ident, "enum return type is outside the scalar fragment")
                    );
                }
                scalar
            }
        };

        let body_stmts = loader.lower_stmts(&block.stmts)?;

        // Enum parameters must be matched at least once so their
        // discriminant domain is known.
        for param in &mut params {
            if let ScalarType::Enum { variant_count, .. } = &mut param.ty {
                let count = loader
                    .ctx
                    .enum_counts
                    .get(&param.name)
                    .copied()
                    .unwrap_or(0);
                if count == 0 {
                    return Err(loader.err(
                        ident,
                        format!(
                            "enum parameter `{}` is never matched; variant domain unknown",
                            param.name
                        ),
                    ));
                }
                *variant_count = count;
            }
        }

        let span = span_of(path, ident);
        let end_span = span_of(path, block.span());
        let body_span = SourceSpan {
            file: path.to_string(),
            start_line: span.start_line,
            start_column: span.start_column,
            end_line: end_span.end_line,
            end_column: end_span.end_column,
        };
        let body_text: Vec<&str> = source
            .text
            .lines()
            .skip((body_span.start_line.saturating_sub(1)) as usize)
            .take((body_span.end_line - body_span.start_line + 1) as usize)
            .collect();
        let qualified_symbol = match &picked.impl_type {
            Some(t) => format!("{t}::{name}"),
            None => name.to_string(),
        };
        Ok(TypedBody {
            symbol: qualified_symbol,
            file: path.to_string(),
            span: body_span,
            params,
            self_fields,
            return_type,
            body: body_stmts,
            body_digest: sha256_hex(&body_text.join("\n")),
            profile: PROFILE_ID.to_string(),
        })
    }
}

// ----- AFV-10 loop frontend (rust-loop-v1) -----
//
// Lowers exactly one free function of the shape
// `init*; while guard { body } tail` into a domain `LoopProgram`.
// Everything outside that shape (methods, nested or multiple loops,
// `for`, `return` inside init/body, missing tail) is `Unsupported`
// with its span — never guessed. The scalar provider above is
// untouched: loops stay unsupported under `rust-scalar-v1`.
//
// Statement lowering here additionally accepts `+=`/`-=` on a
// scalar local (lowered to the equivalent checked assignment).
// A `let` needs a known scalar type: an explicit `: T` annotation,
// the type inferred from its initializer, or — for a bare integer
// literal initializer only — `usize` when the literal is
// non-negative and `i32` otherwise (the same mathematical literal
// the scalar frontend already accepts; fixtures annotate locals).

/// Provider of typed loop programs (AFV-10).
#[derive(Debug, Default)]
pub struct RustLoopBodyProvider;

fn collect_written(stmts: &[IrStmt], out: &mut Vec<String>) {
    for stmt in stmts {
        match stmt {
            IrStmt::Let { name, .. } | IrStmt::Assign { name, .. } => {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
            IrStmt::If { then, else_, .. } => {
                collect_written(then, out);
                collect_written(else_, out);
            }
            IrStmt::Return(_) | IrStmt::Raise { .. } => {}
        }
    }
}

fn collect_lets(stmts: &[IrStmt], out: &mut Vec<String>) {
    for stmt in stmts {
        match stmt {
            IrStmt::Let { name, .. } => {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
            IrStmt::If { then, else_, .. } => {
                collect_lets(then, out);
                collect_lets(else_, out);
            }
            IrStmt::Assign { .. } | IrStmt::Return(_) | IrStmt::Raise { .. } => {}
        }
    }
}

impl<'a> Loader<'a> {
    fn lower_loop_stmts(&mut self, stmts: &[Stmt]) -> Result<Vec<IrStmt>, ProviderError> {
        let mut out = Vec::new();
        for stmt in stmts {
            match stmt {
                Stmt::Local(local) => {
                    let (name, annotated) = match &local.pat {
                        Pat::Type(pt) => {
                            let name = self.ident_pat(&pt.pat, pt.pat.span())?;
                            let ty = self.scalar_type(&pt.ty, pt.ty.span())?;
                            self.ctx.types.insert(name.clone(), ty);
                            (name, true)
                        }
                        pat => (self.ident_pat(pat, pat.span())?, false),
                    };
                    let Some(init) = &local.init else {
                        return Err(self.err(stmt.span(), "`let` without initializer"));
                    };
                    let value = self.lower_expr(&init.expr)?;
                    if !annotated && !self.ctx.types.contains_key(&name) {
                        let fallback = match self.infer(&value) {
                            Some(ty) => Some(ty),
                            None => match &value {
                                IrExpr::Int(v) if *v >= 0 => Some(ScalarType::Usize),
                                IrExpr::Int(_) => Some(ScalarType::I32),
                                _ => None,
                            },
                        };
                        if let Some(ty) = fallback {
                            self.ctx.types.insert(name.clone(), ty);
                        }
                    }
                    out.push(IrStmt::Let { name, expr: value });
                }
                Stmt::Expr(expr, _semi) => match expr {
                    Expr::Return(_) => {
                        return Err(self.err(
                            expr.span(),
                            "`return` inside loop init/body is outside the loop profile",
                        ));
                    }
                    Expr::While(_) => {
                        return Err(self.err(expr.span(), "nested `while` loop"));
                    }
                    Expr::If(if_expr) => {
                        let lowered = self.lower_loop_if_stmt(if_expr)?;
                        out.push(lowered);
                    }
                    Expr::Assign(assign) => {
                        let name = self.assign_target(&assign.left, expr.span())?;
                        let value = self.lower_expr(&assign.right)?;
                        out.push(IrStmt::Assign { name, expr: value });
                    }
                    Expr::Binary(op)
                        if matches!(op.op, BinOp::AddAssign(_) | BinOp::SubAssign(_)) =>
                    {
                        let name = self.assign_target(&op.left, expr.span())?;
                        let width = self.ctx.types.get(&name).cloned();
                        let rhs = self.lower_expr(&op.right)?;
                        let kind = match &op.op {
                            BinOp::AddAssign(_) => BinOpKind::Add,
                            _ => BinOpKind::Sub,
                        };
                        let value = IrExpr::bin(
                            kind,
                            IrExpr::Var(name.clone()),
                            rhs,
                            width.filter(|t| matches!(t, ScalarType::I32 | ScalarType::Usize)),
                        );
                        out.push(IrStmt::Assign { name, expr: value });
                    }
                    _ => {
                        return Err(self.err(
                            expr.span(),
                            "expression statement inside loop (only assignments and `if`)",
                        ));
                    }
                },
                Stmt::Item(_) => {
                    return Err(self.err(stmt.span(), "item statement inside body"));
                }
                Stmt::Macro(mac) => {
                    return Err(self.err(mac.span(), "macro statement inside body"));
                }
            }
        }
        Ok(out)
    }

    fn lower_loop_if_stmt(&mut self, if_expr: &syn::ExprIf) -> Result<IrStmt, ProviderError> {
        let cond = self.lower_expr(&if_expr.cond)?;
        let then = self.lower_loop_stmts(&if_expr.then_branch.stmts)?;
        let else_ = match &if_expr.else_branch {
            None => Vec::new(),
            Some((_, branch)) => match &**branch {
                Expr::If(inner) => vec![self.lower_loop_if_stmt(inner)?],
                Expr::Block(block) => self.lower_loop_stmts(&block.block.stmts)?,
                _ => {
                    return Err(self.err(
                        if_expr.span(),
                        "`if` with expression branches inside a loop body; use statements",
                    ));
                }
            },
        };
        Ok(IrStmt::If { cond, then, else_ })
    }
}

impl RustLoopBodyProvider {
    /// Load the loop program of `symbol` (a plain free-function name)
    /// from `sources`, or refuse loudly.
    ///
    /// # Errors
    /// [`ProviderError`] when the symbol is missing/ambiguous, the
    /// file does not parse, or the function is outside the
    /// `rust-loop-v1` shape (see module notes above).
    pub fn load_loop(
        &self,
        sources: &[SourceFile],
        symbol: &str,
    ) -> Result<crate::domain::verification::LoopProgram, ProviderError> {
        use crate::domain::verification::loops::LOOP_PROFILE_ID;
        let parts: Vec<&str> = symbol.split("::").filter(|p| !p.is_empty()).collect();
        let name = match parts.as_slice() {
            [n] => *n,
            [_, n] => *n,
            _ => {
                return Err(ProviderError::NotFound {
                    symbol: symbol.to_string(),
                });
            }
        };
        let mut parsed_files: Vec<syn::File> = Vec::with_capacity(sources.len());
        for source in sources {
            let file = syn::parse_file(&source.text).map_err(|e| ProviderError::Parse {
                file: source.path.clone(),
                message: e.to_string(),
            })?;
            parsed_files.push(file);
        }
        let mut found: Vec<(usize, &syn::ItemFn)> = Vec::new();
        for (index, file) in parsed_files.iter().enumerate() {
            for item in &file.items {
                if let Item::Fn(func) = item
                    && func.sig.ident == name
                {
                    found.push((index, func));
                }
            }
        }
        if found.is_empty() {
            return Err(ProviderError::NotFound {
                symbol: symbol.to_string(),
            });
        }
        if found.len() > 1 {
            return Err(ProviderError::Ambiguous {
                symbol: symbol.to_string(),
                candidates: found
                    .iter()
                    .map(|(i, _)| sources[*i].path.clone())
                    .collect(),
            });
        }
        let (source_index, func) = found[0];
        let source = &sources[source_index];
        let path = source.path.as_str();
        let mut loader = Loader {
            file: &source.text,
            path,
            ctx: LowerCtx::default(),
        };
        let ident = func.sig.ident.span();

        let mut params: Vec<ScalarParam> = Vec::new();
        for input in &func.sig.inputs {
            match input {
                FnArg::Receiver(receiver) => {
                    return Err(loader.err(
                        receiver.self_token.span(),
                        "loop profile supports free functions, not methods",
                    ));
                }
                FnArg::Typed(pat_type) => {
                    let name = loader.ident_pat(&pat_type.pat, pat_type.pat.span())?;
                    let span = pat_type.pat.span();
                    let ty = loader.scalar_type(&pat_type.ty, span)?;
                    loader.ctx.types.insert(name.clone(), ty.clone());
                    params.push(ScalarParam {
                        name,
                        ty,
                        span: span_of(path, span),
                    });
                }
            }
        }
        let return_type = match &func.sig.output {
            ReturnType::Default => {
                return Err(loader.err(
                    ident,
                    "function returns `()`; the loop fragment needs a scalar return",
                ));
            }
            ReturnType::Type(_, ty) => {
                let scalar = loader.scalar_type(ty.as_ref(), ident)?;
                if matches!(scalar, ScalarType::Enum { .. }) {
                    return Err(loader.err(ident, "enum return type is outside the loop fragment"));
                }
                scalar
            }
        };

        // Split init* / while / tail at the top level.
        let stmts = &func.block.stmts;
        let mut while_at: Option<usize> = None;
        for (index, stmt) in stmts.iter().enumerate() {
            if let Stmt::Expr(Expr::While(_), _) = stmt {
                if while_at.is_some() {
                    return Err(loader.err(stmt.span(), "more than one top-level `while` loop"));
                }
                while_at = Some(index);
            }
        }
        let Some(while_at) = while_at else {
            return Err(loader.err(
                ident,
                "function has no top-level `while` loop (rust-loop-v1 shape is init; while; tail)",
            ));
        };
        let Stmt::Expr(Expr::While(while_expr), _) = &stmts[while_at] else {
            unreachable!("while_at indexes a While statement by construction");
        };
        let after: &[Stmt] = &stmts[while_at + 1..];
        if after.len() != 1 {
            return Err(loader.err(
                ident,
                "loop function must end with exactly one tail expression after the loop",
            ));
        }
        let init = loader.lower_loop_stmts(&stmts[..while_at])?;
        let guard = loader.lower_expr(&while_expr.cond)?;
        let body = loader.lower_loop_stmts(&while_expr.body.stmts)?;

        // Tail lowers last: it reads init-declared locals.
        let tail_expr: IrExpr = match &after[0] {
            Stmt::Expr(Expr::Return(ret), _) => {
                let Some(inner) = &ret.expr else {
                    return Err(loader.err(after[0].span(), "`return` without a value"));
                };
                loader.lower_expr(inner)?
            }
            Stmt::Expr(expr, semi) if semi.is_none() => loader.lower_expr(expr)?,
            other => {
                return Err(loader.err(
                    other.span(),
                    "tail after the loop must be one return/tail expression",
                ));
            }
        };

        // Loop-carried state: params and init-declared locals that
        // the body writes OR the guard reads (a guard-read local
        // persists across iterations even when never assigned),
        // in declaration order. A body assignment to anything else
        // is refused.
        let mut written: Vec<String> = Vec::new();
        collect_written(&body, &mut written);
        let mut declared: Vec<String> = Vec::new();
        collect_lets(&init, &mut declared);
        // Guard-read init locals persist across iterations even when
        // never assigned (stuck loops); guard-read params stay inputs.
        for name in guard.variables() {
            if declared.contains(&name) && !written.contains(&name) {
                written.push(name);
            }
        }
        let mut state_vars: Vec<ScalarParam> = Vec::new();
        for param in &params {
            if written.contains(&param.name) {
                state_vars.push(param.clone());
            }
        }
        for local in &declared {
            if written.contains(local) {
                let Some(ty) = loader.ctx.types.get(local).cloned() else {
                    return Err(loader.err(
                        ident,
                        format!("loop local `{local}` has no known scalar type"),
                    ));
                };
                state_vars.push(ScalarParam {
                    name: local.clone(),
                    ty,
                    span: span_of(path, ident),
                });
            }
        }
        for name in &written {
            if !state_vars.iter().any(|v| &v.name == name) {
                return Err(loader.err(
                    ident,
                    format!(
                        "loop body assigns `{name}`, which is neither a parameter nor an init-local"
                    ),
                ));
            }
        }
        if state_vars.is_empty() {
            return Err(loader.err(ident, "loop has no loop-carried state variable"));
        }

        let start_span = span_of(path, ident);
        let end_span = span_of(path, func.block.span());
        let body_span = SourceSpan {
            file: path.to_string(),
            start_line: start_span.start_line,
            start_column: start_span.start_column,
            end_line: end_span.end_line,
            end_column: end_span.end_column,
        };
        let body_text: Vec<&str> = source
            .text
            .lines()
            .skip((body_span.start_line.saturating_sub(1)) as usize)
            .take((body_span.end_line - body_span.start_line + 1) as usize)
            .collect();
        Ok(crate::domain::verification::LoopProgram {
            symbol: name.to_string(),
            file: path.to_string(),
            span: body_span,
            params,
            state_vars,
            init,
            guard,
            body,
            tail: tail_expr,
            return_type,
            body_digest: sha256_hex(&body_text.join("\n")),
            profile: LOOP_PROFILE_ID.to_string(),
        })
    }
}
