//! Phase 4A — Dual-Number Forward-Mode Automatic Differentiation (AD) Custom Device SDK.
//!
//! Allows users to define custom 2-terminal behavioral equations `I(v, state, params...)`
//! and computes exact `(I, dI/dV)` stamps for Newton-Raphson MNA without symbolic bugs.
//! Every custom device is strictly tagged `USER_DEFINED_UNVALIDATED_MODEL`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const CUSTOM_DEVICE_PROVENANCE: &str = "USER_DEFINED_UNVALIDATED_MODEL";
const MAX_TOKENS: usize = 256;
const MAX_DEPTH: usize = 32;

/// Forward-mode dual number representing `val + deriv * eps` (`eps^2 = 0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dual {
    pub val: f64,
    pub deriv: f64,
}

impl Dual {
    pub const fn constant(val: f64) -> Self {
        Self { val, deriv: 0.0 }
    }

    pub const fn variable(val: f64) -> Self {
        Self { val, deriv: 1.0 }
    }

    pub fn checked_div(self, rhs: Self) -> Result<Self, String> {
        if rhs.val == 0.0 || !rhs.val.is_finite() {
            return Err("division by zero or non-finite denominator in custom device".to_string());
        }
        let denom = rhs.val * rhs.val;
        Ok(Self {
            val: self.val / rhs.val,
            deriv: (self.deriv * rhs.val - self.val * rhs.deriv) / denom,
        })
    }

    pub fn exp(self) -> Self {
        // Clamp exponent to prevent f64 overflow during Newton-Raphson excursions
        let clamped = self.val.clamp(-80.0, 80.0);
        let e = clamped.exp();
        let d = if (self.val - clamped).abs() > 0.0 {
            0.0
        } else {
            e * self.deriv
        };
        Self { val: e, deriv: d }
    }

    pub fn ln(self) -> Result<Self, String> {
        if self.val <= 0.0 {
            return Err("ln() domain error (argument <= 0)".to_string());
        }
        Ok(Self {
            val: self.val.ln(),
            deriv: self.deriv / self.val,
        })
    }

    pub fn sqrt(self) -> Result<Self, String> {
        if self.val < 0.0 {
            return Err("sqrt() domain error (argument < 0)".to_string());
        }
        let s = self.val.sqrt();
        let d = if s == 0.0 {
            0.0
        } else {
            self.deriv / (2.0 * s)
        };
        Ok(Self { val: s, deriv: d })
    }

    pub fn sin(self) -> Self {
        Self {
            val: self.val.sin(),
            deriv: self.val.cos() * self.deriv,
        }
    }

    pub fn cos(self) -> Self {
        Self {
            val: self.val.cos(),
            deriv: -self.val.sin() * self.deriv,
        }
    }

    pub fn tanh(self) -> Self {
        let t = self.val.tanh();
        Self {
            val: t,
            deriv: (1.0 - t * t) * self.deriv,
        }
    }

    pub fn abs(self) -> Self {
        let sign = if self.val > 0.0 {
            1.0
        } else if self.val < 0.0 {
            -1.0
        } else {
            0.0
        };
        Self {
            val: self.val.abs(),
            deriv: sign * self.deriv,
        }
    }

    pub fn pow(self, exp: Self) -> Result<Self, String> {
        if self.val == 0.0 && exp.val <= 0.0 {
            return Err("pow(0, <=0) domain error".to_string());
        }
        if self.val < 0.0 && exp.deriv != 0.0 {
            return Err("pow() with negative base and variable exponent".to_string());
        }
        let val = self.val.powf(exp.val);
        let deriv = if exp.deriv == 0.0 {
            exp.val * self.val.powf(exp.val - 1.0) * self.deriv
        } else {
            val * (exp.deriv * self.val.ln() + exp.val * self.deriv / self.val)
        };
        Ok(Self { val, deriv })
    }
}

impl std::ops::Add for Dual {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self {
            val: self.val + rhs.val,
            deriv: self.deriv + rhs.deriv,
        }
    }
}

impl std::ops::Sub for Dual {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self {
            val: self.val - rhs.val,
            deriv: self.deriv - rhs.deriv,
        }
    }
}

impl std::ops::Mul for Dual {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self {
            val: self.val * rhs.val,
            deriv: self.deriv * rhs.val + self.val * rhs.deriv,
        }
    }
}

impl std::ops::Neg for Dual {
    type Output = Self;
    fn neg(self) -> Self {
        Self {
            val: -self.val,
            deriv: -self.deriv,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    LParen,
    RParen,
    Comma,
}

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Num(f64),
    Var(String),
    Neg(Box<Expr>),
    BinOp(BinOp, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
}

fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if out.len() >= MAX_TOKENS {
            return Err(format!("expression exceeds {MAX_TOKENS} token cap"));
        }
        match b {
            b'+' => {
                out.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                out.push(Token::Minus);
                i += 1;
            }
            b'*' => {
                out.push(Token::Star);
                i += 1;
            }
            b'/' => {
                out.push(Token::Slash);
                i += 1;
            }
            b'^' => {
                out.push(Token::Caret);
                i += 1;
            }
            b'(' => {
                out.push(Token::LParen);
                i += 1;
            }
            b')' => {
                out.push(Token::RParen);
                i += 1;
            }
            b',' => {
                out.push(Token::Comma);
                i += 1;
            }
            b'0'..=b'9' | b'.' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                        i += 1;
                    }
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let s = &src[start..i];
                let v: f64 = s
                    .parse()
                    .map_err(|_| format!("invalid numeric literal '{s}'"))?;
                if !v.is_finite() {
                    return Err(format!("non-finite literal '{s}'"));
                }
                out.push(Token::Num(v));
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push(Token::Ident(src[start..i].to_ascii_lowercase()));
            }
            other => {
                return Err(format!(
                    "unexpected character '{}' in expression",
                    other as char
                ));
            }
        }
    }
    if out.is_empty() {
        return Err("empty custom device expression".to_string());
    }
    Ok(out)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(format!("expression nesting exceeds {MAX_DEPTH} levels"));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_add_sub(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let mut lhs = self.parse_mul_div()?;
        while let Some(tok) = self.peek() {
            let op = match tok {
                Token::Plus => BinOp::Add,
                Token::Minus => BinOp::Sub,
                _ => break,
            };
            self.next();
            let rhs = self.parse_mul_div()?;
            lhs = Expr::BinOp(op, Box::new(lhs), Box::new(rhs));
        }
        self.leave();
        Ok(lhs)
    }

    fn parse_mul_div(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let mut lhs = self.parse_pow()?;
        while let Some(tok) = self.peek() {
            let op = match tok {
                Token::Star => BinOp::Mul,
                Token::Slash => BinOp::Div,
                _ => break,
            };
            self.next();
            let rhs = self.parse_pow()?;
            lhs = Expr::BinOp(op, Box::new(lhs), Box::new(rhs));
        }
        self.leave();
        Ok(lhs)
    }

    fn parse_pow(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let base = self.parse_unary()?;
        let res = if matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            let exp = self.parse_pow()?;
            Expr::BinOp(BinOp::Pow, Box::new(base), Box::new(exp))
        } else {
            base
        };
        self.leave();
        Ok(res)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let res = match self.peek() {
            Some(Token::Plus) => {
                self.next();
                self.parse_unary()?
            }
            Some(Token::Minus) => {
                self.next();
                Expr::Neg(Box::new(self.parse_unary()?))
            }
            _ => self.parse_primary()?,
        };
        self.leave();
        Ok(res)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Token::Num(v)) => Ok(Expr::Num(v)),
            Some(Token::Ident(name)) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.next();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Some(Token::RParen)) {
                        loop {
                            args.push(self.parse_add_sub()?);
                            if matches!(self.peek(), Some(Token::Comma)) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                    }
                    if !matches!(self.next(), Some(Token::RParen)) {
                        return Err(format!("missing ')' after call to '{name}'"));
                    }
                    Ok(Expr::Call(name, args))
                } else {
                    Ok(Expr::Var(name))
                }
            }
            Some(Token::LParen) => {
                let inner = self.parse_add_sub()?;
                if !matches!(self.next(), Some(Token::RParen)) {
                    return Err("unclosed '(' in expression".to_string());
                }
                Ok(inner)
            }
            other => Err(format!("unexpected token {other:?} in expression")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomDeviceStamp {
    pub current_a: f64,
    pub conductance_s: f64,
    pub norton_i_eq_a: f64,
    pub provenance: String,
}

/// Compiled 2-terminal behavioral device equation `I(v, state, params...)`.
#[derive(Debug, Clone)]
pub struct CustomDeviceExpr {
    pub name: String,
    pub equation: String,
    ast: Expr,
}

impl CustomDeviceExpr {
    pub fn compile(name: impl Into<String>, equation: impl Into<String>) -> Result<Self, String> {
        let eq = equation.into();
        let tokens = tokenize(&eq)?;
        let mut parser = Parser {
            tokens: &tokens,
            pos: 0,
            depth: 0,
        };
        let ast = parser.parse_add_sub()?;
        if parser.pos != tokens.len() {
            return Err("unexpected trailing tokens in custom device expression".to_string());
        }
        Ok(Self {
            name: name.into(),
            equation: eq,
            ast,
        })
    }

    /// Evaluate `(I, dI/dV)` at terminal voltage `v_ab` and internal `state` using Forward-Mode AD.
    pub fn eval_stamp(
        &self,
        v_ab: f64,
        state: f64,
        params: &BTreeMap<String, f64>,
    ) -> Result<CustomDeviceStamp, String> {
        if !v_ab.is_finite() || !state.is_finite() {
            return Err("non-finite v_ab or state".to_string());
        }
        let d = eval_ast(&self.ast, v_ab, state, params)?;
        if !d.val.is_finite() || !d.deriv.is_finite() {
            return Err(format!(
                "custom device '{}' produced non-finite (I, dI/dV)",
                self.name
            ));
        }
        // Companion Norton equivalent for Newton-Raphson MNA: I(v) ~ g * v + i_eq
        let norton_i_eq_a = d.val - d.deriv * v_ab;
        Ok(CustomDeviceStamp {
            current_a: d.val,
            conductance_s: d.deriv,
            norton_i_eq_a,
            provenance: CUSTOM_DEVICE_PROVENANCE.to_string(),
        })
    }
}

fn eval_ast(
    expr: &Expr,
    v_ab: f64,
    state: f64,
    params: &BTreeMap<String, f64>,
) -> Result<Dual, String> {
    match expr {
        Expr::Num(v) => Ok(Dual::constant(*v)),
        Expr::Var(name) => match name.as_str() {
            "v" | "v_ab" => Ok(Dual::variable(v_ab)),
            "state" | "x" => Ok(Dual::constant(state)),
            "pi" => Ok(Dual::constant(std::f64::consts::PI)),
            other => params
                .get(other)
                .copied()
                .map(Dual::constant)
                .ok_or_else(|| format!("unknown variable or parameter '{other}'")),
        },
        Expr::Neg(inner) => Ok(-eval_ast(inner, v_ab, state, params)?),
        Expr::BinOp(op, l, r) => {
            let a = eval_ast(l, v_ab, state, params)?;
            let b = eval_ast(r, v_ab, state, params)?;
            match op {
                BinOp::Add => Ok(a + b),
                BinOp::Sub => Ok(a - b),
                BinOp::Mul => Ok(a * b),
                BinOp::Div => a.checked_div(b),
                BinOp::Pow => a.pow(b),
            }
        }
        Expr::Call(name, args) => {
            let mut vals = Vec::with_capacity(args.len());
            for arg in args {
                vals.push(eval_ast(arg, v_ab, state, params)?);
            }
            match (name.as_str(), vals.as_slice()) {
                ("exp", [a]) => Ok(a.exp()),
                ("ln", [a]) => a.ln(),
                ("sqrt", [a]) => a.sqrt(),
                ("sin", [a]) => Ok(a.sin()),
                ("cos", [a]) => Ok(a.cos()),
                ("tanh", [a]) => Ok(a.tanh()),
                ("abs", [a]) => Ok(a.abs()),
                ("pow", [a, b]) => a.pow(*b),
                ("min", [a, b]) => Ok(if a.val <= b.val { *a } else { *b }),
                ("max", [a, b]) => Ok(if a.val >= b.val { *a } else { *b }),
                _ => Err(format!(
                    "unsupported function '{name}' with {} argument(s)",
                    vals.len()
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shockley_diode_forward_mode_ad_matches_exact_derivative() {
        let dev =
            CustomDeviceExpr::compile("shockley_d", "is * (exp(v / (n * vt)) - 1.0)").unwrap();
        let mut params = BTreeMap::new();
        params.insert("is".to_string(), 1e-12);
        params.insert("n".to_string(), 1.0);
        params.insert("vt".to_string(), 0.02585);

        let v = 0.65;
        let stamp = dev.eval_stamp(v, 0.0, &params).unwrap();
        let expected_i = 1e-12 * ((v / 0.02585_f64).exp() - 1.0);
        let expected_g = (1e-12 / 0.02585) * (v / 0.02585_f64).exp();

        assert!((stamp.current_a - expected_i).abs() / expected_i < 1e-12);
        assert!((stamp.conductance_s - expected_g).abs() / expected_g < 1e-12);
        assert_eq!(stamp.provenance, CUSTOM_DEVICE_PROVENANCE);
    }

    #[test]
    fn memristor_state_dependent_conductance_is_exact() {
        let dev =
            CustomDeviceExpr::compile("memristor", "(g_on * state + g_off * (1.0 - state)) * v")
                .unwrap();
        let mut params = BTreeMap::new();
        params.insert("g_on".to_string(), 1e-2);
        params.insert("g_off".to_string(), 1e-5);

        let stamp = dev.eval_stamp(1.2, 0.4, &params).unwrap();
        let expected_g = 1e-2 * 0.4 + 1e-5 * 0.6;
        assert!((stamp.conductance_s - expected_g).abs() < 1e-15);
        assert!((stamp.current_a - expected_g * 1.2).abs() < 1e-15);
        assert!(stamp.norton_i_eq_a.abs() < 1e-15);
    }

    #[test]
    fn malformed_and_unknown_expressions_fail_closed() {
        assert!(CustomDeviceExpr::compile("bad1", "").is_err());
        assert!(CustomDeviceExpr::compile("bad2", "v + * 2").is_err());
        let unknown = CustomDeviceExpr::compile("bad3", "unknown_param * v").unwrap();
        assert!(unknown.eval_stamp(1.0, 0.0, &BTreeMap::new()).is_err());

        let div0 = CustomDeviceExpr::compile("bad4", "1.0 / v").unwrap();
        assert!(div0.eval_stamp(0.0, 0.0, &BTreeMap::new()).is_err());
    }
}
