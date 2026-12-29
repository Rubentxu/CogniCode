//! Contract expression parser.
//!
//! A contract is a pair of texts (`pre`, `post`) in a small scalar
//! language over the body variables plus `out` (the return value, in
//! `post` only): integer literals, `+ - *`, comparisons, `&&`, `||`,
//! `!`, parentheses, `true`/`false`. It lowers to the same [`Expr`]
//! vocabulary as typed bodies, with mathematical (unbounded) integer
//! arithmetic — machine bounds come from the variable declarations,
//! never from the contract text.

use std::fmt;

use super::types::{BinOpKind, Expr};

/// A parsed contract: feasible-domain precondition and postcondition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub pre: Expr,
    pub post: Expr,
    pub pre_text: String,
    pub post_text: String,
}

impl Contract {
    /// Parse `pre`/`post` texts. `out` is rejected in `pre`.
    pub fn parse(pre_text: &str, post_text: &str) -> Result<Self, ContractError> {
        let pre = parse_expr(pre_text)?;
        if pre.variables().iter().any(|v| v == "out") {
            return Err(ContractError {
                position: 0,
                message: "`out` is the return value and cannot appear in the precondition"
                    .to_string(),
            });
        }
        let post = parse_expr(post_text)?;
        Ok(Self {
            pre,
            post,
            pre_text: pre_text.to_string(),
            post_text: post_text.to_string(),
        })
    }
}

/// A contract parse failure with a byte position in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractError {
    pub position: usize,
    pub message: String,
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "contract error at byte {}: {}",
            self.position, self.message
        )
    }
}

impl std::error::Error for ContractError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Int(i128),
    Ident(String),
    Plus,
    Minus,
    Star,
    Lt,
    Le,
    Gt,
    Ge,
    EqEq,
    NotEq,
    AndAnd,
    OrOr,
    Bang,
    LParen,
    RParen,
    End,
}

fn tokenize(text: &str) -> Result<Vec<(Token, usize)>, ContractError> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                let cleaned: String = text[start..i].chars().filter(|c| *c != '_').collect();
                let value: i128 = cleaned.parse().map_err(|_| ContractError {
                    position: start,
                    message: "integer literal out of range".to_string(),
                })?;
                tokens.push((Token::Int(value), start));
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                tokens.push((Token::Ident(text[start..i].to_string()), start));
            }
            b'+' => {
                tokens.push((Token::Plus, i));
                i += 1;
            }
            b'-' => {
                tokens.push((Token::Minus, i));
                i += 1;
            }
            b'*' => {
                tokens.push((Token::Star, i));
                i += 1;
            }
            b'(' => {
                tokens.push((Token::LParen, i));
                i += 1;
            }
            b')' => {
                tokens.push((Token::RParen, i));
                i += 1;
            }
            b'<' => {
                if bytes.get(i + 1) == Some(&b'=') {
                    tokens.push((Token::Le, i));
                    i += 2;
                } else {
                    tokens.push((Token::Lt, i));
                    i += 1;
                }
            }
            b'>' => {
                if bytes.get(i + 1) == Some(&b'=') {
                    tokens.push((Token::Ge, i));
                    i += 2;
                } else {
                    tokens.push((Token::Gt, i));
                    i += 1;
                }
            }
            b'=' => {
                if bytes.get(i + 1) == Some(&b'=') {
                    tokens.push((Token::EqEq, i));
                    i += 2;
                } else {
                    return Err(ContractError {
                        position: i,
                        message: "expected `==` (a single `=` is not an assignment here)"
                            .to_string(),
                    });
                }
            }
            b'!' => {
                if bytes.get(i + 1) == Some(&b'=') {
                    tokens.push((Token::NotEq, i));
                    i += 2;
                } else {
                    tokens.push((Token::Bang, i));
                    i += 1;
                }
            }
            b'&' => {
                if bytes.get(i + 1) == Some(&b'&') {
                    tokens.push((Token::AndAnd, i));
                    i += 2;
                } else {
                    return Err(ContractError {
                        position: i,
                        message: "expected `&&`".to_string(),
                    });
                }
            }
            b'|' => {
                if bytes.get(i + 1) == Some(&b'|') {
                    tokens.push((Token::OrOr, i));
                    i += 2;
                } else {
                    return Err(ContractError {
                        position: i,
                        message: "expected `||`".to_string(),
                    });
                }
            }
            _ => {
                return Err(ContractError {
                    position: i,
                    message: format!("unexpected character `{}`", b as char),
                });
            }
        }
    }
    tokens.push((Token::End, text.len()));
    Ok(tokens)
}

struct Parser {
    tokens: Vec<(Token, usize)>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos].0
    }

    fn bump(&mut self) -> (Token, usize) {
        let tok = self.tokens[self.pos].clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    fn error(&self, message: &str) -> ContractError {
        ContractError {
            position: self.tokens[self.pos].1,
            message: message.to_string(),
        }
    }

    fn parse_or(&mut self) -> Result<Expr, ContractError> {
        let mut lhs = self.parse_and()?;
        while *self.peek() == Token::OrOr {
            self.bump();
            let rhs = self.parse_and()?;
            lhs = Expr::bin(BinOpKind::Or, lhs, rhs, None);
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, ContractError> {
        let mut lhs = self.parse_comparison()?;
        while *self.peek() == Token::AndAnd {
            self.bump();
            let rhs = self.parse_comparison()?;
            lhs = Expr::bin(BinOpKind::And, lhs, rhs, None);
        }
        Ok(lhs)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ContractError> {
        let lhs = self.parse_additive()?;
        let op = match self.peek() {
            Token::Lt => Some(BinOpKind::Lt),
            Token::Le => Some(BinOpKind::Le),
            Token::Gt => Some(BinOpKind::Gt),
            Token::Ge => Some(BinOpKind::Ge),
            Token::EqEq => Some(BinOpKind::Eq),
            Token::NotEq => Some(BinOpKind::Ne),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let rhs = self.parse_additive()?;
            // Chained comparisons (`a < b < c`) are ambiguous in a
            // scalar contract; refuse rather than guess.
            if matches!(
                self.peek(),
                Token::Lt | Token::Le | Token::Gt | Token::Ge | Token::EqEq | Token::NotEq
            ) {
                return Err(self.error("chained comparisons are not supported"));
            }
            return Ok(Expr::bin(op, lhs, rhs, None));
        }
        Ok(lhs)
    }

    fn parse_additive(&mut self) -> Result<Expr, ContractError> {
        let mut lhs = self.parse_multiplicative()?;
        loop {
            let op = match self.peek() {
                Token::Plus => BinOpKind::Add,
                Token::Minus => BinOpKind::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_multiplicative()?;
            lhs = Expr::bin(op, lhs, rhs, None);
        }
        Ok(lhs)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ContractError> {
        let mut lhs = self.parse_unary()?;
        while *self.peek() == Token::Star {
            self.bump();
            let rhs = self.parse_unary()?;
            lhs = Expr::bin(BinOpKind::Mul, lhs, rhs, None);
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, ContractError> {
        match self.peek() {
            Token::Bang => {
                self.bump();
                Ok(Expr::Not(Box::new(self.parse_unary()?)))
            }
            Token::Minus => {
                self.bump();
                Ok(Expr::Neg(Box::new(self.parse_unary()?)))
            }
            _ => self.parse_atom(),
        }
    }

    fn parse_atom(&mut self) -> Result<Expr, ContractError> {
        let (token, at) = self.bump();
        match token {
            Token::Int(value) => Ok(Expr::Int(value)),
            Token::Ident(name) if name == "true" => Ok(Expr::Bool(true)),
            Token::Ident(name) if name == "false" => Ok(Expr::Bool(false)),
            Token::Ident(name) => Ok(Expr::Var(name)),
            Token::LParen => {
                let inner = self.parse_or()?;
                if *self.peek() != Token::RParen {
                    return Err(self.error("expected `)`"));
                }
                self.bump();
                Ok(inner)
            }
            _ => Err(ContractError {
                position: at,
                message: "expected a literal, variable, `(` or unary operator".to_string(),
            }),
        }
    }
}

/// Parse one contract formula text.
pub fn parse_expr(text: &str) -> Result<Expr, ContractError> {
    let tokens = tokenize(text)?;
    let mut parser = Parser { tokens, pos: 0 };
    let expr = parser.parse_or()?;
    if *parser.peek() != Token::End {
        return Err(parser.error("unexpected trailing input"));
    }
    Ok(expr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_and_or_comparison_additive() {
        let e = parse_expr("a + 1 < 3 && b == true || !flag").unwrap();
        // (a+1<3 && b==true) || !flag
        assert!(matches!(
            e,
            Expr::BinOp {
                op: BinOpKind::Or,
                ..
            }
        ));
    }

    #[test]
    fn unary_minus_and_parens() {
        let e = parse_expr("-(x * 2) >= -5").unwrap();
        assert!(matches!(
            e,
            Expr::BinOp {
                op: BinOpKind::Ge,
                ..
            }
        ));
    }

    #[test]
    fn rejects_chained_comparison_and_trailing() {
        assert!(parse_expr("a < b < c").is_err());
        assert!(parse_expr("a == 1 2").is_err());
        assert!(parse_expr("a = 1").is_err());
        assert!(parse_expr("").is_err());
    }

    #[test]
    fn contract_rejects_out_in_precondition() {
        assert!(Contract::parse("out > 0", "out > 0").is_err());
        assert!(Contract::parse("x > 0", "out > x").is_ok());
    }
}
