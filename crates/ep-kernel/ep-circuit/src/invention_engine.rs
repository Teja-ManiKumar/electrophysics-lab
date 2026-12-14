//! Wave 7A (#179 / audit Sec. 9 & Sec. 10) — Controlled Multi-Terminal Component Invention,
//! Piecewise/ODE/DAE Solver, SI Dimensional Unit-Checking & Forward-Mode AD Engine.
//!
//! Every user-authored component model is strictly badged `USER_DEFINED_UNVALIDATED_MODEL`
//! and fails closed on syntax errors, dimensional mismatches, domain violations, singular
//! Jacobians, or non-finite solver excursions.

use crate::expr_device::{Dual, CUSTOM_DEVICE_PROVENANCE};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_TOKENS: usize = 512;
const MAX_DEPTH: usize = 36;
const MAX_TERMINALS: usize = 8;
const MAX_STATES: usize = 12;
const MAX_ALGEBRAIC: usize = 12;
const MAX_SWEEP_POINTS: usize = 2_000;
const MAX_TRAN_STEPS: usize = 5_000;

/// SI base-dimension exponent vector: `[kg^m, m^l, s^t, A^i, K^theta]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dim {
    pub m: i8,
    pub l: i8,
    pub t: i8,
    pub i: i8,
    pub theta: i8,
}

impl Dim {
    pub const DIMENSIONLESS: Self = Self {
        m: 0,
        l: 0,
        t: 0,
        i: 0,
        theta: 0,
    };
    pub const VOLT: Self = Self {
        m: 1,
        l: 2,
        t: -3,
        i: -1,
        theta: 0,
    };
    pub const AMP: Self = Self {
        m: 0,
        l: 0,
        t: 0,
        i: 1,
        theta: 0,
    };
    pub const OHM: Self = Self {
        m: 1,
        l: 2,
        t: -3,
        i: -2,
        theta: 0,
    };
    pub const SIEMENS: Self = Self {
        m: -1,
        l: -2,
        t: 3,
        i: 2,
        theta: 0,
    };
    pub const WATT: Self = Self {
        m: 1,
        l: 2,
        t: -3,
        i: 0,
        theta: 0,
    };
    pub const JOULE: Self = Self {
        m: 1,
        l: 2,
        t: -2,
        i: 0,
        theta: 0,
    };
    pub const SECOND: Self = Self {
        m: 0,
        l: 0,
        t: 1,
        i: 0,
        theta: 0,
    };
    pub const HERTZ: Self = Self {
        m: 0,
        l: 0,
        t: -1,
        i: 0,
        theta: 0,
    };
    pub const FARAD: Self = Self {
        m: -1,
        l: -2,
        t: 4,
        i: 2,
        theta: 0,
    };
    pub const HENRY: Self = Self {
        m: 1,
        l: 2,
        t: -2,
        i: -2,
        theta: 0,
    };
    pub const COULOMB: Self = Self {
        m: 0,
        l: 0,
        t: 1,
        i: 1,
        theta: 0,
    };
    pub const KELVIN: Self = Self {
        m: 0,
        l: 0,
        t: 0,
        i: 0,
        theta: 1,
    };

    pub fn mul_dim(self, rhs: Self) -> Self {
        Self {
            m: self.m + rhs.m,
            l: self.l + rhs.l,
            t: self.t + rhs.t,
            i: self.i + rhs.i,
            theta: self.theta + rhs.theta,
        }
    }

    pub fn div_dim(self, rhs: Self) -> Self {
        Self {
            m: self.m - rhs.m,
            l: self.l - rhs.l,
            t: self.t - rhs.t,
            i: self.i - rhs.i,
            theta: self.theta - rhs.theta,
        }
    }

    pub fn pow_int(self, n: i8) -> Self {
        Self {
            m: self.m.saturating_mul(n),
            l: self.l.saturating_mul(n),
            t: self.t.saturating_mul(n),
            i: self.i.saturating_mul(n),
            theta: self.theta.saturating_mul(n),
        }
    }

    pub fn sqrt_checked(self) -> Result<Self, String> {
        if self.m % 2 != 0
            || self.l % 2 != 0
            || self.t % 2 != 0
            || self.i % 2 != 0
            || self.theta % 2 != 0
        {
            return Err(format!(
                "sqrt() requires even SI dimension exponents, got {}",
                self.label()
            ));
        }
        Ok(Self {
            m: self.m / 2,
            l: self.l / 2,
            t: self.t / 2,
            i: self.i / 2,
            theta: self.theta / 2,
        })
    }

    pub fn parse(unit: &str) -> Result<Self, String> {
        match unit.trim() {
            "" | "1" | "dimless" | "dimensionless" => Ok(Self::DIMENSIONLESS),
            "V" | "volt" | "volts" => Ok(Self::VOLT),
            "A" | "amp" | "amps" => Ok(Self::AMP),
            "Ohm" | "ohm" | "R" => Ok(Self::OHM),
            "S" | "siemens" | "A/V" => Ok(Self::SIEMENS),
            "W" | "watt" => Ok(Self::WATT),
            "J" | "joule" => Ok(Self::JOULE),
            "s" | "sec" => Ok(Self::SECOND),
            "Hz" | "1/s" => Ok(Self::HERTZ),
            "F" | "farad" => Ok(Self::FARAD),
            "H" | "henry" => Ok(Self::HENRY),
            "C" | "coulomb" => Ok(Self::COULOMB),
            "K" | "kelvin" | "degC" => Ok(Self::KELVIN),
            "1/V" => Ok(Self::DIMENSIONLESS.div_dim(Self::VOLT)),
            "1/K" => Ok(Self::DIMENSIONLESS.div_dim(Self::KELVIN)),
            "1/A" => Ok(Self::DIMENSIONLESS.div_dim(Self::AMP)),
            "V/s" => Ok(Self::VOLT.div_dim(Self::SECOND)),
            "A/s" => Ok(Self::AMP.div_dim(Self::SECOND)),
            "A/V^2" => Ok(Self::AMP.div_dim(Self::VOLT.pow_int(2))),
            "A/V^3" => Ok(Self::AMP.div_dim(Self::VOLT.pow_int(3))),
            "1/(V*s)" | "1/(s*V)" => Ok(Self::DIMENSIONLESS.div_dim(Self::VOLT.mul_dim(Self::SECOND))),
            "1/(A*s)" | "1/C" => Ok(Self::DIMENSIONLESS.div_dim(Self::COULOMB)),
            "K/W" => Ok(Self::KELVIN.div_dim(Self::WATT)),
            "W/K" => Ok(Self::WATT.div_dim(Self::KELVIN)),
            "J/K" => Ok(Self::JOULE.div_dim(Self::KELVIN)),
            "V/K" => Ok(Self::VOLT.div_dim(Self::KELVIN)),
            "A/K" => Ok(Self::AMP.div_dim(Self::KELVIN)),
            other => Err(format!(
                "unsupported SI unit '{other}' (supported: 1, V, A, Ohm, S, W, J, s, Hz, F, H, C, K, 1/V, 1/s, 1/K, V/s, A/s, A/V, A/V^2, 1/(V*s), K/W, W/K, J/K)"
            )),
        }
    }

    pub fn label(self) -> String {
        if self == Self::DIMENSIONLESS {
            return "1".to_string();
        }
        if self == Self::VOLT {
            return "V".to_string();
        }
        if self == Self::AMP {
            return "A".to_string();
        }
        if self == Self::OHM {
            return "Ohm".to_string();
        }
        if self == Self::SIEMENS {
            return "S".to_string();
        }
        if self == Self::WATT {
            return "W".to_string();
        }
        if self == Self::SECOND {
            return "s".to_string();
        }
        if self == Self::HERTZ {
            return "1/s".to_string();
        }
        if self == Self::KELVIN {
            return "K".to_string();
        }
        let mut parts = Vec::new();
        for (sym, exp) in [
            ("kg", self.m),
            ("m", self.l),
            ("s", self.t),
            ("A", self.i),
            ("K", self.theta),
        ] {
            if exp == 1 {
                parts.push(sym.to_string());
            } else if exp != 0 {
                parts.push(format!("{sym}^{exp}"));
            }
        }
        parts.join("*")
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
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
    Lt,
    Le,
    Gt,
    Ge,
    EqEq,
    Ne,
    AndAnd,
    OrOr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InvExpr {
    Num(f64),
    Var(String),
    Neg(Box<InvExpr>),
    BinOp(BinOp, Box<InvExpr>, Box<InvExpr>),
    Call(String, Vec<InvExpr>),
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let b = src.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if out.len() >= MAX_TOKENS {
            return Err(format!("expression exceeds {MAX_TOKENS} token limit"));
        }
        let next = b.get(i + 1).copied();
        match (b[i], next) {
            (b'<', Some(b'=')) => {
                out.push(Tok::Le);
                i += 2;
            }
            (b'>', Some(b'=')) => {
                out.push(Tok::Ge);
                i += 2;
            }
            (b'=', Some(b'=')) => {
                out.push(Tok::EqEq);
                i += 2;
            }
            (b'!', Some(b'=')) => {
                out.push(Tok::Ne);
                i += 2;
            }
            (b'&', Some(b'&')) => {
                out.push(Tok::AndAnd);
                i += 2;
            }
            (b'|', Some(b'|')) => {
                out.push(Tok::OrOr);
                i += 2;
            }
            (b'+', _) => {
                out.push(Tok::Plus);
                i += 1;
            }
            (b'-', _) => {
                out.push(Tok::Minus);
                i += 1;
            }
            (b'*', _) => {
                out.push(Tok::Star);
                i += 1;
            }
            (b'/', _) => {
                out.push(Tok::Slash);
                i += 1;
            }
            (b'^', _) => {
                out.push(Tok::Caret);
                i += 1;
            }
            (b'(', _) => {
                out.push(Tok::LParen);
                i += 1;
            }
            (b')', _) => {
                out.push(Tok::RParen);
                i += 1;
            }
            (b',', _) => {
                out.push(Tok::Comma);
                i += 1;
            }
            (b'<', _) => {
                out.push(Tok::Lt);
                i += 1;
            }
            (b'>', _) => {
                out.push(Tok::Gt);
                i += 1;
            }
            (c, _) if c.is_ascii_digit() || c == b'.' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                    i += 1;
                }
                if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                    i += 1;
                    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                        i += 1;
                    }
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let s = &src[start..i];
                let val: f64 = s
                    .parse()
                    .map_err(|_| format!("invalid numeric literal '{s}'"))?;
                if !val.is_finite() {
                    return Err(format!("non-finite literal '{s}'"));
                }
                out.push(Tok::Num(val));
            }
            (c, _) if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                out.push(Tok::Ident(src[start..i].to_string()));
            }
            (c, _) => {
                return Err(format!("unexpected character '{}' at byte {i}", c as char));
            }
        }
    }
    Ok(out)
}

struct Parser<'a> {
    toks: &'a [Tok],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(format!("expression nesting exceeds depth cap {MAX_DEPTH}"));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_or(&mut self) -> Result<InvExpr, String> {
        self.enter()?;
        let mut lhs = self.parse_and()?;
        while matches!(self.peek(), Some(Tok::OrOr)) {
            self.next();
            let rhs = self.parse_and()?;
            lhs = InvExpr::BinOp(BinOp::Or, Box::new(lhs), Box::new(rhs));
        }
        self.leave();
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<InvExpr, String> {
        self.enter()?;
        let mut lhs = self.parse_cmp()?;
        while matches!(self.peek(), Some(Tok::AndAnd)) {
            self.next();
            let rhs = self.parse_cmp()?;
            lhs = InvExpr::BinOp(BinOp::And, Box::new(lhs), Box::new(rhs));
        }
        self.leave();
        Ok(lhs)
    }

    fn parse_cmp(&mut self) -> Result<InvExpr, String> {
        self.enter()?;
        let mut lhs = self.parse_add()?;
        let op = match self.peek() {
            Some(Tok::Lt) => Some(BinOp::Lt),
            Some(Tok::Le) => Some(BinOp::Le),
            Some(Tok::Gt) => Some(BinOp::Gt),
            Some(Tok::Ge) => Some(BinOp::Ge),
            Some(Tok::EqEq) => Some(BinOp::Eq),
            Some(Tok::Ne) => Some(BinOp::Ne),
            _ => None,
        };
        if let Some(op) = op {
            self.next();
            let rhs = self.parse_add()?;
            lhs = InvExpr::BinOp(op, Box::new(lhs), Box::new(rhs));
        }
        self.leave();
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<InvExpr, String> {
        self.enter()?;
        let mut lhs = self.parse_mul()?;
        loop {
            match self.peek() {
                Some(Tok::Plus) => {
                    self.next();
                    let rhs = self.parse_mul()?;
                    lhs = InvExpr::BinOp(BinOp::Add, Box::new(lhs), Box::new(rhs));
                }
                Some(Tok::Minus) => {
                    self.next();
                    let rhs = self.parse_mul()?;
                    lhs = InvExpr::BinOp(BinOp::Sub, Box::new(lhs), Box::new(rhs));
                }
                _ => break,
            }
        }
        self.leave();
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<InvExpr, String> {
        self.enter()?;
        let mut lhs = self.parse_unary()?;
        loop {
            match self.peek() {
                Some(Tok::Star) => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    lhs = InvExpr::BinOp(BinOp::Mul, Box::new(lhs), Box::new(rhs));
                }
                Some(Tok::Slash) => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    lhs = InvExpr::BinOp(BinOp::Div, Box::new(lhs), Box::new(rhs));
                }
                _ => break,
            }
        }
        self.leave();
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<InvExpr, String> {
        self.enter()?;
        let res = match self.peek() {
            Some(Tok::Minus) => {
                self.next();
                let inner = self.parse_unary()?;
                InvExpr::Neg(Box::new(inner))
            }
            Some(Tok::Plus) => {
                self.next();
                self.parse_unary()?
            }
            _ => self.parse_pow()?,
        };
        self.leave();
        Ok(res)
    }

    fn parse_pow(&mut self) -> Result<InvExpr, String> {
        self.enter()?;
        let base = self.parse_primary()?;
        let res = if matches!(self.peek(), Some(Tok::Caret)) {
            self.next();
            let exp = self.parse_unary()?;
            InvExpr::BinOp(BinOp::Pow, Box::new(base), Box::new(exp))
        } else {
            base
        };
        self.leave();
        Ok(res)
    }

    fn parse_primary(&mut self) -> Result<InvExpr, String> {
        self.enter()?;
        let res = match self.next() {
            Some(Tok::Num(v)) => InvExpr::Num(v),
            Some(Tok::Ident(name)) => {
                if matches!(self.peek(), Some(Tok::LParen)) {
                    self.next();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Some(Tok::RParen)) {
                        loop {
                            args.push(self.parse_or()?);
                            if matches!(self.peek(), Some(Tok::Comma)) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                    }
                    if !matches!(self.next(), Some(Tok::RParen)) {
                        return Err(format!("missing ')' after call to '{name}'"));
                    }
                    InvExpr::Call(name, args)
                } else {
                    InvExpr::Var(name)
                }
            }
            Some(Tok::LParen) => {
                let inner = self.parse_or()?;
                if !matches!(self.next(), Some(Tok::RParen)) {
                    return Err("unmatched '(' in expression".to_string());
                }
                inner
            }
            other => return Err(format!("unexpected token {other:?}")),
        };
        self.leave();
        Ok(res)
    }
}

pub fn parse_inv_expr(src: &str) -> Result<InvExpr, String> {
    if src.trim().is_empty() {
        return Err("empty equation".to_string());
    }
    let toks = tokenize(src)?;
    let mut p = Parser {
        toks: &toks,
        pos: 0,
        depth: 0,
    };
    let expr = p.parse_or()?;
    if p.pos != toks.len() {
        return Err(format!(
            "unexpected trailing token {:?} in expression '{src}'",
            toks[p.pos]
        ));
    }
    Ok(expr)
}

fn dual_pow(base: Dual, exp: Dual) -> Result<Dual, String> {
    if exp.deriv == 0.0 {
        let n = exp.val;
        let val = base.val.powf(n);
        if !val.is_finite() {
            return Err("non-finite power evaluation".to_string());
        }
        let deriv = if n == 0.0 || base.deriv == 0.0 {
            0.0
        } else {
            n * base.val.powf(n - 1.0) * base.deriv
        };
        if !deriv.is_finite() {
            return Err("non-finite power derivative".to_string());
        }
        Ok(Dual { val, deriv })
    } else {
        if base.val <= 0.0 {
            return Err("variable-exponent power requires base > 0".to_string());
        }
        let val = base.val.powf(exp.val);
        let deriv = val * (exp.deriv * base.val.ln() + exp.val * base.deriv / base.val);
        if !val.is_finite() || !deriv.is_finite() {
            return Err("non-finite variable-exponent power".to_string());
        }
        Ok(Dual { val, deriv })
    }
}

/// Evaluate an `InvExpr` using forward-mode Dual AD over arbitrary variable environments.
pub fn eval_dual(expr: &InvExpr, env: &BTreeMap<String, Dual>) -> Result<Dual, String> {
    let out = match expr {
        InvExpr::Num(v) => Dual::constant(*v),
        InvExpr::Var(name) => env
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown identifier '{name}' in equation"))?,
        InvExpr::Neg(inner) => -eval_dual(inner, env)?,
        InvExpr::BinOp(op, l, r) => {
            let a = eval_dual(l, env)?;
            let b = eval_dual(r, env)?;
            match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => a.checked_div(b)?,
                BinOp::Pow => dual_pow(a, b)?,
                BinOp::Lt => Dual::constant(if a.val < b.val { 1.0 } else { 0.0 }),
                BinOp::Le => Dual::constant(if a.val <= b.val { 1.0 } else { 0.0 }),
                BinOp::Gt => Dual::constant(if a.val > b.val { 1.0 } else { 0.0 }),
                BinOp::Ge => Dual::constant(if a.val >= b.val { 1.0 } else { 0.0 }),
                BinOp::Eq => Dual::constant(if (a.val - b.val).abs() <= 1e-12 {
                    1.0
                } else {
                    0.0
                }),
                BinOp::Ne => Dual::constant(if (a.val - b.val).abs() > 1e-12 {
                    1.0
                } else {
                    0.0
                }),
                BinOp::And => Dual::constant(if a.val != 0.0 && b.val != 0.0 {
                    1.0
                } else {
                    0.0
                }),
                BinOp::Or => Dual::constant(if a.val != 0.0 || b.val != 0.0 {
                    1.0
                } else {
                    0.0
                }),
            }
        }
        InvExpr::Call(name, args) => match name.as_str() {
            "if" => {
                if args.len() != 3 {
                    return Err("if(cond, then_expr, else_expr) requires 3 arguments".to_string());
                }
                let cond = eval_dual(&args[0], env)?;
                if cond.val != 0.0 {
                    eval_dual(&args[1], env)?
                } else {
                    eval_dual(&args[2], env)?
                }
            }
            "exp" => {
                if args.len() != 1 {
                    return Err("exp(x) requires 1 argument".to_string());
                }
                eval_dual(&args[0], env)?.exp()
            }
            "ln" => {
                if args.len() != 1 {
                    return Err("ln(x) requires 1 argument".to_string());
                }
                eval_dual(&args[0], env)?.ln()?
            }
            "sqrt" => {
                if args.len() != 1 {
                    return Err("sqrt(x) requires 1 argument".to_string());
                }
                eval_dual(&args[0], env)?.sqrt()?
            }
            "sin" => {
                if args.len() != 1 {
                    return Err("sin(x) requires 1 argument".to_string());
                }
                eval_dual(&args[0], env)?.sin()
            }
            "cos" => {
                if args.len() != 1 {
                    return Err("cos(x) requires 1 argument".to_string());
                }
                eval_dual(&args[0], env)?.cos()
            }
            "tanh" => {
                if args.len() != 1 {
                    return Err("tanh(x) requires 1 argument".to_string());
                }
                eval_dual(&args[0], env)?.tanh()
            }
            "abs" => {
                if args.len() != 1 {
                    return Err("abs(x) requires 1 argument".to_string());
                }
                eval_dual(&args[0], env)?.abs()
            }
            "sign" => {
                if args.len() != 1 {
                    return Err("sign(x) requires 1 argument".to_string());
                }
                let x = eval_dual(&args[0], env)?;
                Dual::constant(if x.val > 0.0 {
                    1.0
                } else if x.val < 0.0 {
                    -1.0
                } else {
                    0.0
                })
            }
            "step" => {
                if args.len() != 1 {
                    return Err("step(x) requires 1 argument".to_string());
                }
                let x = eval_dual(&args[0], env)?;
                Dual::constant(if x.val >= 0.0 { 1.0 } else { 0.0 })
            }
            "min" => {
                if args.len() != 2 {
                    return Err("min(a, b) requires 2 arguments".to_string());
                }
                let a = eval_dual(&args[0], env)?;
                let b = eval_dual(&args[1], env)?;
                if a.val <= b.val {
                    a
                } else {
                    b
                }
            }
            "max" => {
                if args.len() != 2 {
                    return Err("max(a, b) requires 2 arguments".to_string());
                }
                let a = eval_dual(&args[0], env)?;
                let b = eval_dual(&args[1], env)?;
                if a.val >= b.val {
                    a
                } else {
                    b
                }
            }
            "clamp" => {
                if args.len() != 3 {
                    return Err("clamp(x, lo, hi) requires 3 arguments".to_string());
                }
                let x = eval_dual(&args[0], env)?;
                let lo = eval_dual(&args[1], env)?;
                let hi = eval_dual(&args[2], env)?;
                if x.val < lo.val {
                    lo
                } else if x.val > hi.val {
                    hi
                } else {
                    x
                }
            }
            "pow" => {
                if args.len() != 2 {
                    return Err("pow(a, b) requires 2 arguments".to_string());
                }
                let a = eval_dual(&args[0], env)?;
                let b = eval_dual(&args[1], env)?;
                dual_pow(a, b)?
            }
            "smoothstep" => {
                if args.len() != 3 {
                    return Err("smoothstep(edge0, edge1, x) requires 3 arguments".to_string());
                }
                let e0 = eval_dual(&args[0], env)?;
                let e1 = eval_dual(&args[1], env)?;
                let x = eval_dual(&args[2], env)?;
                let span = e1.val - e0.val;
                if span <= 0.0 {
                    return Err("smoothstep requires edge1 > edge0".to_string());
                }
                let t = (x - e0).checked_div(e1 - e0)?;
                if t.val <= 0.0 {
                    Dual::constant(0.0)
                } else if t.val >= 1.0 {
                    Dual::constant(1.0)
                } else {
                    let val = t.val * t.val * (3.0 - 2.0 * t.val);
                    let deriv = 6.0 * t.val * (1.0 - t.val) * t.deriv;
                    Dual { val, deriv }
                }
            }
            other => return Err(format!("unsupported function '{other}()'")),
        },
    };
    if !out.val.is_finite() || !out.deriv.is_finite() {
        return Err("non-finite AD result in custom component equation".to_string());
    }
    Ok(out)
}

fn unify_dims(a: Option<Dim>, b: Option<Dim>, ctx: &str) -> Result<Option<Dim>, String> {
    match (a, b) {
        (Some(da), Some(db)) if da == db => Ok(Some(da)),
        (Some(da), Some(db)) => Err(format!(
            "dimensional mismatch in {ctx}: '{}' vs '{}'",
            da.label(),
            db.label()
        )),
        (Some(d), None) | (None, Some(d)) => Ok(Some(d)),
        (None, None) => Ok(None),
    }
}

fn require_dimensionless(d: Option<Dim>, ctx: &str) -> Result<(), String> {
    if let Some(dim) = d {
        if dim != Dim::DIMENSIONLESS {
            return Err(format!(
                "dimensional violation in {ctx}: expected dimensionless argument, got '{}'",
                dim.label()
            ));
        }
    }
    Ok(())
}

/// Infer and verify SI dimensions of an `InvExpr` fail-closed.
pub fn infer_dim(expr: &InvExpr, var_dims: &BTreeMap<String, Dim>) -> Result<Option<Dim>, String> {
    match expr {
        InvExpr::Num(_) => Ok(None),
        InvExpr::Var(name) => var_dims
            .get(name)
            .copied()
            .map(Some)
            .ok_or_else(|| format!("unknown identifier '{name}' during dimensional check")),
        InvExpr::Neg(inner) => infer_dim(inner, var_dims),
        InvExpr::BinOp(op, l, r) => {
            let dl = infer_dim(l, var_dims)?;
            let dr = infer_dim(r, var_dims)?;
            match op {
                BinOp::Add | BinOp::Sub => unify_dims(dl, dr, "addition/subtraction"),
                BinOp::Mul => Ok(Some(
                    dl.unwrap_or(Dim::DIMENSIONLESS)
                        .mul_dim(dr.unwrap_or(Dim::DIMENSIONLESS)),
                )),
                BinOp::Div => Ok(Some(
                    dl.unwrap_or(Dim::DIMENSIONLESS)
                        .div_dim(dr.unwrap_or(Dim::DIMENSIONLESS)),
                )),
                BinOp::Pow => {
                    require_dimensionless(dr, "exponent")?;
                    let base_d = dl.unwrap_or(Dim::DIMENSIONLESS);
                    if base_d == Dim::DIMENSIONLESS {
                        Ok(Some(Dim::DIMENSIONLESS))
                    } else if let InvExpr::Num(n) = r.as_ref() {
                        if (n - n.round()).abs() < 1e-9 && n.abs() <= 6.0 {
                            Ok(Some(base_d.pow_int(n.round() as i8)))
                        } else {
                            Err(format!(
                                "fractional/large exponent {n} not allowed on dimensioned quantity '{}'",
                                base_d.label()
                            ))
                        }
                    } else {
                        Err(format!(
                            "non-constant exponent not allowed on dimensioned quantity '{}'",
                            base_d.label()
                        ))
                    }
                }
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                    let _ = unify_dims(dl, dr, "comparison")?;
                    Ok(Some(Dim::DIMENSIONLESS))
                }
                BinOp::And | BinOp::Or => {
                    require_dimensionless(dl, "logical operator")?;
                    require_dimensionless(dr, "logical operator")?;
                    Ok(Some(Dim::DIMENSIONLESS))
                }
            }
        }
        InvExpr::Call(name, args) => match name.as_str() {
            "exp" | "ln" | "sin" | "cos" | "tanh" => {
                if args.len() != 1 {
                    return Err(format!("{name}() requires 1 argument"));
                }
                let d = infer_dim(&args[0], var_dims)?;
                require_dimensionless(d, name)?;
                Ok(Some(Dim::DIMENSIONLESS))
            }
            "sqrt" => {
                if args.len() != 1 {
                    return Err("sqrt() requires 1 argument".to_string());
                }
                match infer_dim(&args[0], var_dims)? {
                    Some(d) => Ok(Some(d.sqrt_checked()?)),
                    None => Ok(Some(Dim::DIMENSIONLESS)),
                }
            }
            "abs" => {
                if args.len() != 1 {
                    return Err("abs() requires 1 argument".to_string());
                }
                infer_dim(&args[0], var_dims)
            }
            "sign" | "step" => {
                if args.len() != 1 {
                    return Err(format!("{name}() requires 1 argument"));
                }
                let _ = infer_dim(&args[0], var_dims)?;
                Ok(Some(Dim::DIMENSIONLESS))
            }
            "min" | "max" => {
                if args.len() != 2 {
                    return Err(format!("{name}() requires 2 arguments"));
                }
                let da = infer_dim(&args[0], var_dims)?;
                let db = infer_dim(&args[1], var_dims)?;
                unify_dims(da, db, name)
            }
            "clamp" => {
                if args.len() != 3 {
                    return Err("clamp() requires 3 arguments".to_string());
                }
                let dx = infer_dim(&args[0], var_dims)?;
                let dlo = infer_dim(&args[1], var_dims)?;
                let dhi = infer_dim(&args[2], var_dims)?;
                let d1 = unify_dims(dx, dlo, "clamp")?;
                unify_dims(d1, dhi, "clamp")
            }
            "if" => {
                if args.len() != 3 {
                    return Err("if() requires 3 arguments".to_string());
                }
                let dc = infer_dim(&args[0], var_dims)?;
                require_dimensionless(dc, "if condition")?;
                let dt = infer_dim(&args[1], var_dims)?;
                let de = infer_dim(&args[2], var_dims)?;
                unify_dims(dt, de, "if branches")
            }
            "smoothstep" => {
                if args.len() != 3 {
                    return Err("smoothstep() requires 3 arguments".to_string());
                }
                let d0 = infer_dim(&args[0], var_dims)?;
                let d1 = infer_dim(&args[1], var_dims)?;
                let dx = infer_dim(&args[2], var_dims)?;
                let d01 = unify_dims(d0, d1, "smoothstep edges")?;
                let _ = unify_dims(d01, dx, "smoothstep input")?;
                Ok(Some(Dim::DIMENSIONLESS))
            }
            "pow" => {
                if args.len() != 2 {
                    return Err("pow() requires 2 arguments".to_string());
                }
                infer_dim(
                    &InvExpr::BinOp(
                        BinOp::Pow,
                        Box::new(args[0].clone()),
                        Box::new(args[1].clone()),
                    ),
                    var_dims,
                )
            }
            other => Err(format!("unsupported function '{other}()'")),
        },
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamDecl {
    pub name: String,
    pub value: f64,
    #[serde(default = "default_unit_one")]
    pub unit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDecl {
    pub name: String,
    pub initial: f64,
    #[serde(default = "default_unit_one")]
    pub unit: String,
    #[serde(rename = "odeExpr")]
    pub ode_expr: String,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlgebraicDecl {
    pub name: String,
    pub initial: f64,
    #[serde(default = "default_unit_one")]
    pub unit: String,
    #[serde(rename = "residualExpr")]
    pub residual_expr: String,
}

fn default_unit_one() -> String {
    "1".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InventionComponentSpec {
    pub name: String,
    pub terminals: Vec<String>,
    #[serde(default)]
    pub params: Vec<ParamDecl>,
    #[serde(default)]
    pub states: Vec<StateDecl>,
    #[serde(rename = "algebraicVars", default)]
    pub algebraic_vars: Vec<AlgebraicDecl>,
    #[serde(rename = "terminalCurrents")]
    pub terminal_currents: BTreeMap<String, String>,
    #[serde(rename = "strictUnits", default = "default_true")]
    pub strict_units: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveWaveformSpec {
    pub kind: String, // "dc" | "sine" | "pulse" | "ramp"
    #[serde(rename = "amplitudeV")]
    pub amplitude_v: f64,
    #[serde(rename = "offsetV", default)]
    pub offset_v: f64,
    #[serde(rename = "freqHz", default)]
    pub freq_hz: f64,
}

impl DriveWaveformSpec {
    pub fn eval(&self, t_s: f64) -> Result<f64, String> {
        if !self.amplitude_v.is_finite() || !self.offset_v.is_finite() || !self.freq_hz.is_finite()
        {
            return Err("non-finite waveform parameter".to_string());
        }
        match self.kind.to_ascii_lowercase().as_str() {
            "dc" => Ok(self.offset_v + self.amplitude_v),
            "sine" => Ok(self.offset_v
                + self.amplitude_v * (2.0 * std::f64::consts::PI * self.freq_hz * t_s).sin()),
            "pulse" => {
                if self.freq_hz <= 0.0 {
                    return Ok(self.offset_v + self.amplitude_v);
                }
                let phase = (t_s * self.freq_hz).rem_euclid(1.0);
                Ok(self.offset_v + if phase < 0.5 { self.amplitude_v } else { 0.0 })
            }
            "ramp" => {
                if self.freq_hz <= 0.0 {
                    return Ok(self.offset_v + self.amplitude_v * t_s);
                }
                let phase = (t_s * self.freq_hz).rem_euclid(1.0);
                Ok(self.offset_v + self.amplitude_v * phase)
            }
            other => Err(format!("unsupported drive waveform kind '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitCheckEntry {
    pub equation: String,
    pub expected: String,
    pub inferred: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DcSweepSample {
    #[serde(rename = "vSweepV")]
    pub v_sweep_v: f64,
    pub currents: BTreeMap<String, f64>,
    #[serde(rename = "jacobianDiDv")]
    pub jacobian_di_dv: BTreeMap<String, f64>,
    #[serde(rename = "algebraicVars")]
    pub algebraic_vars: BTreeMap<String, f64>,
    #[serde(rename = "powerW")]
    pub power_w: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransientSample {
    #[serde(rename = "timeS")]
    pub time_s: f64,
    #[serde(rename = "vDriveV")]
    pub v_drive_v: f64,
    #[serde(rename = "terminalVoltages")]
    pub terminal_voltages: BTreeMap<String, f64>,
    pub currents: BTreeMap<String, f64>,
    pub states: BTreeMap<String, f64>,
    #[serde(rename = "algebraicVars")]
    pub algebraic_vars: BTreeMap<String, f64>,
    #[serde(rename = "powerW")]
    pub power_w: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentInventionReport {
    pub provenance: String,
    pub name: String,
    pub terminals: Vec<String>,
    #[serde(rename = "unitChecks")]
    pub unit_checks: Vec<UnitCheckEntry>,
    #[serde(rename = "dcSweep")]
    pub dc_sweep: Vec<DcSweepSample>,
    #[serde(rename = "transientTrace")]
    pub transient_trace: Vec<TransientSample>,
    #[serde(rename = "maxKclResidualA")]
    pub max_kcl_residual_a: f64,
    #[serde(rename = "maxPowerW")]
    pub max_power_w: f64,
}

struct CompiledComponent {
    spec: InventionComponentSpec,
    ode_exprs: Vec<InvExpr>,
    alg_exprs: Vec<InvExpr>,
    current_exprs: BTreeMap<String, InvExpr>,
    unit_checks: Vec<UnitCheckEntry>,
}

fn compile_component(spec: &InventionComponentSpec) -> Result<CompiledComponent, String> {
    if spec.name.trim().is_empty() {
        return Err("component name must be non-empty".to_string());
    }
    if spec.terminals.len() < 2 || spec.terminals.len() > MAX_TERMINALS {
        return Err(format!(
            "component requires 2..={MAX_TERMINALS} terminals (got {})",
            spec.terminals.len()
        ));
    }
    if spec.states.len() > MAX_STATES {
        return Err(format!("state count exceeds cap {MAX_STATES}"));
    }
    if spec.algebraic_vars.len() > MAX_ALGEBRAIC {
        return Err(format!(
            "algebraic variable count exceeds cap {MAX_ALGEBRAIC}"
        ));
    }
    if spec.terminal_currents.is_empty() {
        return Err("at least one terminal current equation is required".to_string());
    }

    let mut var_dims = BTreeMap::new();
    var_dims.insert("t".to_string(), Dim::SECOND);
    var_dims.insert("temp_k".to_string(), Dim::KELVIN);
    var_dims.insert("temp_c".to_string(), Dim::KELVIN);

    for term in &spec.terminals {
        if term.trim().is_empty() {
            return Err("terminal name cannot be empty".to_string());
        }
        var_dims.insert(format!("v_{term}"), Dim::VOLT);
    }
    if spec.terminals.len() == 2 {
        var_dims.insert("v".to_string(), Dim::VOLT);
    }

    for p in &spec.params {
        if !p.value.is_finite() {
            return Err(format!("parameter '{}' must be finite", p.name));
        }
        let d = Dim::parse(&p.unit)?;
        var_dims.insert(p.name.clone(), d);
    }

    let mut state_dims = Vec::with_capacity(spec.states.len());
    for s in &spec.states {
        if !s.initial.is_finite() {
            return Err(format!("state '{}' initial value must be finite", s.name));
        }
        let d = Dim::parse(&s.unit)?;
        var_dims.insert(s.name.clone(), d);
        state_dims.push(d);
    }

    for a in &spec.algebraic_vars {
        if !a.initial.is_finite() {
            return Err(format!(
                "algebraic var '{}' initial value must be finite",
                a.name
            ));
        }
        let d = Dim::parse(&a.unit)?;
        var_dims.insert(a.name.clone(), d);
    }

    let mut unit_checks = Vec::new();
    let mut ode_exprs = Vec::with_capacity(spec.states.len());
    for (idx, s) in spec.states.iter().enumerate() {
        let ast = parse_inv_expr(&s.ode_expr)?;
        let expected = state_dims[idx].div_dim(Dim::SECOND);
        let inferred = infer_dim(&ast, &var_dims)?;
        let ok = inferred.is_none_or(|d| d == expected);
        unit_checks.push(UnitCheckEntry {
            equation: format!("d({})/dt", s.name),
            expected: expected.label(),
            inferred: inferred.map_or_else(|| "literal".to_string(), Dim::label),
            ok,
        });
        if spec.strict_units && !ok {
            return Err(format!(
                "unit check failed for d({})/dt: expected '{}', got '{}'",
                s.name,
                expected.label(),
                inferred.map_or_else(|| "literal".to_string(), Dim::label)
            ));
        }
        ode_exprs.push(ast);
    }

    let mut alg_exprs = Vec::with_capacity(spec.algebraic_vars.len());
    for a in &spec.algebraic_vars {
        let ast = parse_inv_expr(&a.residual_expr)?;
        let inferred = infer_dim(&ast, &var_dims)?;
        unit_checks.push(UnitCheckEntry {
            equation: format!("dae({}) == 0", a.name),
            expected: "consistent".to_string(),
            inferred: inferred.map_or_else(|| "literal".to_string(), Dim::label),
            ok: true,
        });
        alg_exprs.push(ast);
    }

    let mut current_exprs = BTreeMap::new();
    for (term, eq) in &spec.terminal_currents {
        if !spec.terminals.contains(term) {
            return Err(format!(
                "terminalCurrents references unknown terminal '{term}'"
            ));
        }
        let ast = parse_inv_expr(eq)?;
        let inferred = infer_dim(&ast, &var_dims)?;
        let ok = inferred.is_none_or(|d| d == Dim::AMP);
        unit_checks.push(UnitCheckEntry {
            equation: format!("I({term})"),
            expected: Dim::AMP.label(),
            inferred: inferred.map_or_else(|| "literal".to_string(), Dim::label),
            ok,
        });
        if spec.strict_units && !ok {
            return Err(format!(
                "unit check failed for I({term}): expected 'A', got '{}'",
                inferred.map_or_else(|| "literal".to_string(), Dim::label)
            ));
        }
        current_exprs.insert(term.clone(), ast);
    }

    Ok(CompiledComponent {
        spec: spec.clone(),
        ode_exprs,
        alg_exprs,
        current_exprs,
        unit_checks,
    })
}

fn build_env(
    spec: &InventionComponentSpec,
    voltages: &BTreeMap<String, f64>,
    states: &[f64],
    alg: &[f64],
    t_s: f64,
    temp_c: f64,
    wrt: Option<&str>,
) -> BTreeMap<String, Dual> {
    let mut env = BTreeMap::new();
    env.insert(
        "t".to_string(),
        if wrt == Some("t") {
            Dual::variable(t_s)
        } else {
            Dual::constant(t_s)
        },
    );
    env.insert("temp_c".to_string(), Dual::constant(temp_c));
    env.insert("temp_k".to_string(), Dual::constant(temp_c + 273.15));

    for term in &spec.terminals {
        let key = format!("v_{term}");
        let v = voltages.get(term).copied().unwrap_or(0.0);
        let d = if wrt == Some(key.as_str()) {
            Dual::variable(v)
        } else {
            Dual::constant(v)
        };
        env.insert(key, d);
    }
    if spec.terminals.len() == 2 {
        let k0 = format!("v_{}", spec.terminals[0]);
        let k1 = format!("v_{}", spec.terminals[1]);
        let v0 = env[&k0];
        let v1 = env[&k1];
        env.insert("v".to_string(), v0 - v1);
    }
    for p in &spec.params {
        env.insert(p.name.clone(), Dual::constant(p.value));
    }
    for (idx, s) in spec.states.iter().enumerate() {
        let val = states[idx];
        env.insert(
            s.name.clone(),
            if wrt == Some(s.name.as_str()) {
                Dual::variable(val)
            } else {
                Dual::constant(val)
            },
        );
    }
    for (idx, a) in spec.algebraic_vars.iter().enumerate() {
        let val = alg[idx];
        env.insert(
            a.name.clone(),
            if wrt == Some(a.name.as_str()) {
                Dual::variable(val)
            } else {
                Dual::constant(val)
            },
        );
    }
    env
}

fn solve_linear_system(a_in: &[Vec<f64>], b_in: &[f64]) -> Result<Vec<f64>, String> {
    let n = b_in.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut a = a_in.to_vec();
    let mut b = b_in.to_vec();
    for col in 0..n {
        let mut pivot = col;
        let mut max_abs = a[col][col].abs();
        for (row, a_row) in a.iter().enumerate().skip(col + 1) {
            if a_row[col].abs() > max_abs {
                max_abs = a_row[col].abs();
                pivot = row;
            }
        }
        if !max_abs.is_finite() || max_abs < 1e-15 {
            return Err("singular Jacobian in ODE/DAE Newton solver".to_string());
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        let diag = a[col][col];
        let pivot_row = a[col].clone();
        for row in (col + 1)..n {
            let factor = a[row][col] / diag;
            a[row][col] = 0.0;
            for (dst, &pv) in a[row][(col + 1)..].iter_mut().zip(&pivot_row[(col + 1)..]) {
                *dst -= factor * pv;
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let mut sum = b[i];
        for k in (i + 1)..n {
            sum -= a[i][k] * x[k];
        }
        x[i] = sum / a[i][i];
        if !x[i].is_finite() {
            return Err("non-finite solution in ODE/DAE Newton solver".to_string());
        }
    }
    Ok(x)
}

#[allow(clippy::needless_range_loop)]
fn solve_algebraic_dae(
    comp: &CompiledComponent,
    voltages: &BTreeMap<String, f64>,
    states: &[f64],
    alg: &mut [f64],
    t_s: f64,
    temp_c: f64,
) -> Result<(), String> {
    let m = comp.alg_exprs.len();
    if m == 0 {
        return Ok(());
    }
    for _iter in 0..32 {
        let mut res = vec![0.0; m];
        let mut jac = vec![vec![0.0; m]; m];
        for col in 0..m {
            let wrt = comp.spec.algebraic_vars[col].name.as_str();
            let env = build_env(&comp.spec, voltages, states, alg, t_s, temp_c, Some(wrt));
            for row in 0..m {
                let d = eval_dual(&comp.alg_exprs[row], &env)?;
                res[row] = d.val;
                jac[row][col] = d.deriv;
            }
        }
        let max_res = res.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));
        if max_res < 1e-10 {
            return Ok(());
        }
        let neg_res: Vec<f64> = res.iter().map(|v| -v).collect();
        let delta = solve_linear_system(&jac, &neg_res)?;
        for i in 0..m {
            alg[i] += delta[i];
        }
    }
    Err("DAE algebraic Newton solver failed to converge within 32 iterations".to_string())
}

#[allow(clippy::too_many_arguments, clippy::needless_range_loop)]
fn step_implicit_ode_dae(
    comp: &CompiledComponent,
    voltages: &BTreeMap<String, f64>,
    states_prev: &[f64],
    states_next: &mut [f64],
    alg_next: &mut [f64],
    t_next: f64,
    dt_s: f64,
    temp_c: f64,
) -> Result<(), String> {
    let ns = comp.ode_exprs.len();
    let na = comp.alg_exprs.len();
    let dim = ns + na;
    if dim == 0 {
        return Ok(());
    }
    for _iter in 0..32 {
        let mut res = vec![0.0; dim];
        let mut jac = vec![vec![0.0; dim]; dim];
        for col in 0..dim {
            let wrt = if col < ns {
                comp.spec.states[col].name.as_str()
            } else {
                comp.spec.algebraic_vars[col - ns].name.as_str()
            };
            let env = build_env(
                &comp.spec,
                voltages,
                states_next,
                alg_next,
                t_next,
                temp_c,
                Some(wrt),
            );
            for row in 0..ns {
                let f = eval_dual(&comp.ode_exprs[row], &env)?;
                res[row] = states_next[row] - states_prev[row] - dt_s * f.val;
                jac[row][col] = (if row == col { 1.0 } else { 0.0 }) - dt_s * f.deriv;
            }
            for row in 0..na {
                let g = eval_dual(&comp.alg_exprs[row], &env)?;
                res[ns + row] = g.val;
                jac[ns + row][col] = g.deriv;
            }
        }
        let max_res = res.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));
        if max_res < 1e-10 {
            for (idx, s) in comp.spec.states.iter().enumerate() {
                if let Some(lo) = s.min {
                    states_next[idx] = states_next[idx].max(lo);
                }
                if let Some(hi) = s.max {
                    states_next[idx] = states_next[idx].min(hi);
                }
            }
            return Ok(());
        }
        let neg_res: Vec<f64> = res.iter().map(|v| -v).collect();
        let delta = solve_linear_system(&jac, &neg_res)?;
        for i in 0..ns {
            states_next[i] += delta[i].clamp(-1e3, 1e3);
        }
        for i in 0..na {
            alg_next[i] += delta[ns + i].clamp(-1e3, 1e3);
        }
    }
    Err("Implicit Backward-Euler ODE/DAE solver failed to converge".to_string())
}

type CurrentEvalTuple = (BTreeMap<String, f64>, BTreeMap<String, f64>, f64, f64);

fn eval_currents_and_kcl(
    comp: &CompiledComponent,
    voltages: &BTreeMap<String, f64>,
    states: &[f64],
    alg: &[f64],
    t_s: f64,
    temp_c: f64,
    wrt_term: Option<&str>,
) -> Result<CurrentEvalTuple, String> {
    let wrt_key = wrt_term.map(|t| format!("v_{t}"));
    let env = build_env(
        &comp.spec,
        voltages,
        states,
        alg,
        t_s,
        temp_c,
        wrt_key.as_deref(),
    );

    let mut currents = BTreeMap::new();
    let mut derivs = BTreeMap::new();
    let mut explicit_sum = 0.0;
    let mut explicit_deriv_sum = 0.0;

    for (term, ast) in &comp.current_exprs {
        let d = eval_dual(ast, &env)?;
        currents.insert(term.clone(), d.val);
        derivs.insert(term.clone(), d.deriv);
        explicit_sum += d.val;
        explicit_deriv_sum += d.deriv;
    }

    // If exactly one terminal was omitted as KCL return reference, derive it by KCL.
    let missing: Vec<&String> = comp
        .spec
        .terminals
        .iter()
        .filter(|t| !currents.contains_key(*t))
        .collect();
    if missing.len() == 1 {
        currents.insert(missing[0].clone(), -explicit_sum);
        derivs.insert(missing[0].clone(), -explicit_deriv_sum);
    } else if missing.len() > 1 {
        return Err(format!(
            "missing current equations for {} terminals ({missing:?}); at most 1 reference terminal may be omitted",
            missing.len()
        ));
    }

    let kcl_res = currents.values().sum::<f64>().abs();
    let power_w: f64 = comp
        .spec
        .terminals
        .iter()
        .map(|t| voltages.get(t).copied().unwrap_or(0.0) * currents.get(t).copied().unwrap_or(0.0))
        .sum();
    Ok((currents, derivs, kcl_res, power_w))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentInventionRequest {
    pub component: InventionComponentSpec,
    #[serde(rename = "sweepTerminal", default)]
    pub sweep_terminal: Option<String>,
    #[serde(rename = "vStart", default = "default_v_start")]
    pub v_start: f64,
    #[serde(rename = "vEnd", default = "default_v_end")]
    pub v_end: f64,
    #[serde(rename = "sweepPoints", default = "default_sweep_points")]
    pub sweep_points: usize,
    #[serde(rename = "fixedVoltages", default)]
    pub fixed_voltages: BTreeMap<String, f64>,
    #[serde(rename = "tempC", default = "default_temp_c")]
    pub temp_c: f64,
    #[serde(rename = "transientDrive", default)]
    pub transient_drive: Option<DriveWaveformSpec>,
    #[serde(rename = "dtS", default = "default_dt_s")]
    pub dt_s: f64,
    #[serde(rename = "transientSteps", default)]
    pub transient_steps: usize,
}

fn default_v_start() -> f64 {
    -1.0
}
fn default_v_end() -> f64 {
    2.0
}
fn default_sweep_points() -> usize {
    31
}
fn default_temp_c() -> f64 {
    27.0
}
fn default_dt_s() -> f64 {
    1e-4
}

pub fn run_component_invention(
    req: &ComponentInventionRequest,
) -> Result<ComponentInventionReport, String> {
    if !req.v_start.is_finite()
        || !req.v_end.is_finite()
        || !req.temp_c.is_finite()
        || !req.dt_s.is_finite()
    {
        return Err("non-finite simulation parameters refused fail-closed".to_string());
    }
    if req.sweep_points > MAX_SWEEP_POINTS {
        return Err(format!(
            "sweepPoints {} exceeds cap {MAX_SWEEP_POINTS}",
            req.sweep_points
        ));
    }
    if req.transient_steps > MAX_TRAN_STEPS {
        return Err(format!(
            "transientSteps {} exceeds cap {MAX_TRAN_STEPS}",
            req.transient_steps
        ));
    }
    if req.transient_steps > 0 && req.dt_s <= 0.0 {
        return Err("dtS must be > 0 for transient ODE/DAE integration".to_string());
    }

    let comp = compile_component(&req.component)?;
    let sweep_term = req
        .sweep_terminal
        .clone()
        .unwrap_or_else(|| comp.spec.terminals[0].clone());
    if !comp.spec.terminals.contains(&sweep_term) {
        return Err(format!(
            "sweepTerminal '{sweep_term}' is not a terminal of '{}'",
            comp.spec.name
        ));
    }

    let mut max_kcl_residual_a = 0.0_f64;
    let mut max_power_w = 0.0_f64;

    // 1. DC Sweep with exact AD Jacobian & DAE resolution
    let mut dc_sweep = Vec::new();
    let states_init: Vec<f64> = comp.spec.states.iter().map(|s| s.initial).collect();
    let mut alg_dc: Vec<f64> = comp.spec.algebraic_vars.iter().map(|a| a.initial).collect();
    let n_pts = req.sweep_points;
    for idx in 0..n_pts {
        let frac = if n_pts <= 1 {
            0.0
        } else {
            idx as f64 / (n_pts - 1) as f64
        };
        let v_sw = req.v_start + frac * (req.v_end - req.v_start);
        let mut volts = req.fixed_voltages.clone();
        for t in &comp.spec.terminals {
            volts.entry(t.clone()).or_insert(0.0);
        }
        volts.insert(sweep_term.clone(), v_sw);

        solve_algebraic_dae(&comp, &volts, &states_init, &mut alg_dc, 0.0, req.temp_c)?;
        let (currents, derivs, kcl, p_w) = eval_currents_and_kcl(
            &comp,
            &volts,
            &states_init,
            &alg_dc,
            0.0,
            req.temp_c,
            Some(&sweep_term),
        )?;
        max_kcl_residual_a = max_kcl_residual_a.max(kcl);
        max_power_w = max_power_w.max(p_w.abs());

        let alg_map: BTreeMap<String, f64> = comp
            .spec
            .algebraic_vars
            .iter()
            .enumerate()
            .map(|(i, a)| (a.name.clone(), alg_dc[i]))
            .collect();
        dc_sweep.push(DcSweepSample {
            v_sweep_v: v_sw,
            currents,
            jacobian_di_dv: derivs,
            algebraic_vars: alg_map,
            power_w: p_w,
        });
    }

    // 2. Implicit Backward-Euler ODE/DAE Transient Integration
    let mut transient_trace = Vec::new();
    if req.transient_steps > 0 {
        let drive = req.transient_drive.clone().unwrap_or(DriveWaveformSpec {
            kind: "sine".to_string(),
            amplitude_v: 1.5,
            offset_v: 0.0,
            freq_hz: 100.0,
        });
        let mut states_cur = states_init.clone();
        let mut alg_cur: Vec<f64> = comp.spec.algebraic_vars.iter().map(|a| a.initial).collect();

        for step in 0..=req.transient_steps {
            let t_s = step as f64 * req.dt_s;
            let v_drive = drive.eval(t_s)?;
            let mut volts = req.fixed_voltages.clone();
            for t in &comp.spec.terminals {
                volts.entry(t.clone()).or_insert(0.0);
            }
            volts.insert(sweep_term.clone(), v_drive);

            if step == 0 {
                solve_algebraic_dae(&comp, &volts, &states_cur, &mut alg_cur, t_s, req.temp_c)?;
            } else {
                let states_prev = states_cur.clone();
                step_implicit_ode_dae(
                    &comp,
                    &volts,
                    &states_prev,
                    &mut states_cur,
                    &mut alg_cur,
                    t_s,
                    req.dt_s,
                    req.temp_c,
                )?;
            }
            let (currents, _derivs, kcl, p_w) =
                eval_currents_and_kcl(&comp, &volts, &states_cur, &alg_cur, t_s, req.temp_c, None)?;
            max_kcl_residual_a = max_kcl_residual_a.max(kcl);
            max_power_w = max_power_w.max(p_w.abs());

            let state_map: BTreeMap<String, f64> = comp
                .spec
                .states
                .iter()
                .enumerate()
                .map(|(i, s)| (s.name.clone(), states_cur[i]))
                .collect();
            let alg_map: BTreeMap<String, f64> = comp
                .spec
                .algebraic_vars
                .iter()
                .enumerate()
                .map(|(i, a)| (a.name.clone(), alg_cur[i]))
                .collect();

            transient_trace.push(TransientSample {
                time_s: t_s,
                v_drive_v: v_drive,
                terminal_voltages: volts,
                currents,
                states: state_map,
                algebraic_vars: alg_map,
                power_w: p_w,
            });
        }
    }

    Ok(ComponentInventionReport {
        provenance: CUSTOM_DEVICE_PROVENANCE.to_string(),
        name: comp.spec.name,
        terminals: comp.spec.terminals,
        unit_checks: comp.unit_checks,
        dc_sweep,
        transient_trace,
        max_kcl_residual_a,
        max_power_w,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_checker_refuses_voltage_plus_current_and_exp_of_voltage() {
        let bad_add = InventionComponentSpec {
            name: "bad_add".to_string(),
            terminals: vec!["a".to_string(), "b".to_string()],
            params: vec![ParamDecl {
                name: "i0".to_string(),
                value: 1e-3,
                unit: "A".to_string(),
            }],
            states: vec![],
            algebraic_vars: vec![],
            terminal_currents: BTreeMap::from([("a".to_string(), "v + i0".to_string())]),
            strict_units: true,
        };
        let err = compile_component(&bad_add).err().expect("must fail closed");
        assert!(
            err.contains("dimensional mismatch"),
            "unexpected err: {err}"
        );

        let bad_exp = InventionComponentSpec {
            name: "bad_exp".to_string(),
            terminals: vec!["a".to_string(), "b".to_string()],
            params: vec![ParamDecl {
                name: "i0".to_string(),
                value: 1e-9,
                unit: "A".to_string(),
            }],
            states: vec![],
            algebraic_vars: vec![],
            terminal_currents: BTreeMap::from([("a".to_string(), "i0 * exp(v)".to_string())]),
            strict_units: true,
        };
        let err2 = compile_component(&bad_exp).err().expect("must fail closed");
        assert!(err2.contains("dimensionless"), "unexpected err2: {err2}");
    }

    #[test]
    fn three_terminal_piecewise_fet_computes_exact_ad_jacobian_and_kcl() {
        let mut currents = BTreeMap::new();
        currents.insert("g".to_string(), "0".to_string());
        currents.insert(
            "d".to_string(),
            "if(v_g - v_s > vth, k * (v_g - v_s - vth)^2 * (1 + lam * (v_d - v_s)), 0)".to_string(),
        );
        let spec = InventionComponentSpec {
            name: "custom_jfet".to_string(),
            terminals: vec!["g".to_string(), "d".to_string(), "s".to_string()],
            params: vec![
                ParamDecl {
                    name: "vth".to_string(),
                    value: 0.7,
                    unit: "V".to_string(),
                },
                ParamDecl {
                    name: "k".to_string(),
                    value: 2e-3,
                    unit: "A/V^2".to_string(),
                },
                ParamDecl {
                    name: "lam".to_string(),
                    value: 0.05,
                    unit: "1/V".to_string(),
                },
            ],
            states: vec![],
            algebraic_vars: vec![],
            terminal_currents: currents,
            strict_units: true,
        };
        let rep = run_component_invention(&ComponentInventionRequest {
            component: spec,
            sweep_terminal: Some("g".to_string()),
            v_start: 0.0,
            v_end: 2.0,
            sweep_points: 21,
            fixed_voltages: BTreeMap::from([("d".to_string(), 3.3), ("s".to_string(), 0.0)]),
            temp_c: 27.0,
            transient_drive: None,
            dt_s: 1e-4,
            transient_steps: 0,
        })
        .expect("3-terminal FET sweep must succeed");

        assert_eq!(rep.provenance, CUSTOM_DEVICE_PROVENANCE);
        assert!(rep.max_kcl_residual_a < 1e-12);
        // At Vg = 0.5V < Vth: Id == 0
        assert_eq!(rep.dc_sweep[5].currents["d"], 0.0);
        // At Vg = 1.7V: Vov = 1.0V, Id = 2e-3 * 1^2 * (1 + 0.05*3.3) = 2.33 mA, gm = 2*k*Vov*(1+lam*Vds) = 4.66 mS
        let pt = &rep.dc_sweep[17];
        assert!((pt.currents["d"] - 2.33e-3).abs() < 1e-9);
        assert!((pt.jacobian_di_dv["d"] - 4.66e-3).abs() < 1e-9);
        assert!((pt.currents["s"] + pt.currents["d"]).abs() < 1e-12);
    }

    #[test]
    fn memristor_ode_and_dae_integrate_hysteresis_cleanly() {
        // State x in [0, 1] evolves as dx/dt = k_drift * v * (1 - x)
        // Algebraic variable g_eff satisfies g_eff - (g_off + (g_on - g_off) * x) = 0
        let spec = InventionComponentSpec {
            name: "memristor_ode_dae".to_string(),
            terminals: vec!["a".to_string(), "b".to_string()],
            params: vec![
                ParamDecl {
                    name: "k_drift".to_string(),
                    value: 50.0,
                    unit: "1/(V*s)".to_string(),
                },
                ParamDecl {
                    name: "g_off".to_string(),
                    value: 1e-4,
                    unit: "S".to_string(),
                },
                ParamDecl {
                    name: "g_on".to_string(),
                    value: 1e-2,
                    unit: "S".to_string(),
                },
            ],
            states: vec![StateDecl {
                name: "x".to_string(),
                initial: 0.1,
                unit: "1".to_string(),
                ode_expr: "k_drift * v * (1 - x)".to_string(),
                min: Some(0.0),
                max: Some(1.0),
            }],
            algebraic_vars: vec![AlgebraicDecl {
                name: "g_eff".to_string(),
                initial: 1e-3,
                unit: "S".to_string(),
                residual_expr: "g_eff - (g_off + (g_on - g_off) * x)".to_string(),
            }],
            terminal_currents: BTreeMap::from([("a".to_string(), "g_eff * v".to_string())]),
            strict_units: true,
        };
        let rep = run_component_invention(&ComponentInventionRequest {
            component: spec,
            sweep_terminal: Some("a".to_string()),
            v_start: 0.0,
            v_end: 1.0,
            sweep_points: 5,
            fixed_voltages: BTreeMap::from([("b".to_string(), 0.0)]),
            temp_c: 27.0,
            transient_drive: Some(DriveWaveformSpec {
                kind: "dc".to_string(),
                amplitude_v: 1.0,
                offset_v: 0.0,
                freq_hz: 0.0,
            }),
            dt_s: 1e-3,
            transient_steps: 40,
        })
        .expect("memristor ODE/DAE transient must succeed");

        assert!(rep.unit_checks.iter().all(|u| u.ok));
        let x0 = rep.transient_trace.first().unwrap().states["x"];
        let x_end = rep.transient_trace.last().unwrap().states["x"];
        assert!(
            x_end > 0.8 && x_end > x0,
            "state x must grow under positive bias: x0={x0}, x_end={x_end}"
        );
        let i0 = rep.transient_trace.first().unwrap().currents["a"];
        let i_end = rep.transient_trace.last().unwrap().currents["a"];
        assert!(
            i_end > i0 * 4.0,
            "memristor conductance must rise with state x"
        );
    }
}
