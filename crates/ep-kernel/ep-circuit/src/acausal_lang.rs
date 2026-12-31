//! TODO V3-084 — Sovereign Acausal Multiphysics Modeling Language & Unit-Checked Connectors.
//!
//! Hierarchical acausal block language supporting:
//! - Reusable parameterized submodels (`model Foo(param R: Ohm = 10.0) { ... }`, `sub u1: Foo(R = 20.0);`)
//! - Scalar & vector/array variables and `for i in 1..N { ... }` unrolling
//! - All 7 conservation connector domains (`Electrical`, `Thermal`, `Translational`, `Rotational`,
//!   `Hydraulic`, `Magnetic`, `Optical`) generating exact equal-effort & zero-net-flow Kirchhoff equations
//! - Compile-time 7-exponent SI dimensional checking (`ep_core::SiDim`) with exact `(line, col, equation)` errors
//! - Conditional `if cond then a else b` expressions and hybrid `when cond then reinit(x, expr);` events
//!   localized via Brent root-finding to `< 1e-12 s`
//!
//! Zero unsafe code, deterministic (`BTreeMap`/`BTreeSet`), wasm32-compatible.

use crate::acausal_dae::{
    compile_acausal_dae, AcausalEquationSpec, AcausalSystemSpec, CompiledAcausalDae,
    ConnectorDomain, ConnectorTerminal, ConservationNode, HybridEventSpec,
};
use ep_core::SiDim;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------------------
// Diagnostics & Domain Connector Specs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalDiagnostic {
    pub line: usize,
    pub col: usize,
    pub equation: String,
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for AcausalDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} at line {} col {} [{}]: {}",
            self.code, self.line, self.col, self.equation, self.message
        )
    }
}

impl AcausalDiagnostic {
    fn err(
        line: usize,
        col: usize,
        equation: &str,
        code: &str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            line,
            col,
            equation: equation.to_string(),
            code: code.to_string(),
            message: message.into(),
        }
    }
}

/// Exact `(effort_dim, flow_dim)` pair for each of the 7 conservation connector domains.
#[must_use]
pub fn connector_domain_dims(domain: ConnectorDomain) -> (SiDim, SiDim) {
    match domain {
        ConnectorDomain::Electrical => (SiDim::VOLT, SiDim::AMPERE),
        ConnectorDomain::Thermal => (SiDim::KELVIN, SiDim::WATT),
        ConnectorDomain::MechanicalTranslational => (SiDim::VELOCITY, SiDim::NEWTON),
        ConnectorDomain::MechanicalRotational => (SiDim::ANG_VEL, SiDim::TORQUE),
        ConnectorDomain::Hydraulic => (SiDim::PASCAL, SiDim::VOL_FLOW),
        // Magnetic: MMF [A], dPhi/dt [V = Wb/s] -> A * V = W
        ConnectorDomain::Magnetic => (SiDim::AMPERE, SiDim::VOLT),
        // Optical: power [W], phase [rad]
        ConnectorDomain::Optical => (SiDim::WATT, SiDim::DIMENSIONLESS),
    }
}

fn parse_connector_domain(raw: &str) -> Option<ConnectorDomain> {
    match raw {
        "Electrical" => Some(ConnectorDomain::Electrical),
        "Thermal" => Some(ConnectorDomain::Thermal),
        "Translational" | "MechanicalTranslational" => {
            Some(ConnectorDomain::MechanicalTranslational)
        }
        "Rotational" | "MechanicalRotational" => Some(ConnectorDomain::MechanicalRotational),
        "Hydraulic" => Some(ConnectorDomain::Hydraulic),
        "Magnetic" => Some(ConnectorDomain::Magnetic),
        "Optical" => Some(ConnectorDomain::Optical),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Lexer with Exact (line, col) Source Tracking
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum TokKind {
    Ident(String),
    Num(f64),
    Unit(String),
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Colon,
    Semicolon,
    Comma,
    Dot,
    DotDot,
    Eq,
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Eof,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    line: usize,
    col: usize,
}

fn tokenize_lang(src: &str) -> Result<Vec<Tok>, AcausalDiagnostic> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut out = Vec::new();
    let mut last_was_num = false;

    let advance = |i: &mut usize, line: &mut usize, col: &mut usize| {
        if *i < bytes.len() {
            if bytes[*i] == b'\n' {
                *line += 1;
                *col = 1;
            } else {
                *col += 1;
            }
            *i += 1;
        }
    };

    while i < bytes.len() {
        let ch = bytes[i];
        if ch.is_ascii_whitespace() {
            advance(&mut i, &mut line, &mut col);
            continue;
        }
        // Line comment //
        if ch == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                advance(&mut i, &mut line, &mut col);
            }
            continue;
        }
        // Block comment /* ... */
        if ch == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let (sl, sc) = (line, col);
            advance(&mut i, &mut line, &mut col);
            advance(&mut i, &mut line, &mut col);
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    advance(&mut i, &mut line, &mut col);
                    advance(&mut i, &mut line, &mut col);
                    closed = true;
                    break;
                }
                advance(&mut i, &mut line, &mut col);
            }
            if !closed {
                return Err(AcausalDiagnostic::err(
                    sl,
                    sc,
                    "/* ... */",
                    "SYNTAX_ERROR",
                    "unterminated block comment",
                ));
            }
            continue;
        }

        let (sl, sc) = (line, col);
        let next = bytes.get(i + 1).copied();

        // Inline unit literal `[...]` immediately after a number token
        if ch == b'[' && last_was_num {
            advance(&mut i, &mut line, &mut col);
            let start = i;
            while i < bytes.len() && bytes[i] != b']' && bytes[i] != b'\n' {
                advance(&mut i, &mut line, &mut col);
            }
            if i >= bytes.len() || bytes[i] != b']' {
                return Err(AcausalDiagnostic::err(
                    sl,
                    sc,
                    "[unit]",
                    "SYNTAX_ERROR",
                    "unclosed unit annotation '['",
                ));
            }
            let unit_s = src[start..i].trim().to_string();
            advance(&mut i, &mut line, &mut col);
            out.push(Tok {
                kind: TokKind::Unit(unit_s),
                line: sl,
                col: sc,
            });
            last_was_num = false;
            continue;
        }

        last_was_num = false;
        let two = match (ch, next) {
            (b'.', Some(b'.')) => Some(TokKind::DotDot),
            (b'=', Some(b'=')) => Some(TokKind::EqEq),
            (b'!', Some(b'=')) => Some(TokKind::Ne),
            (b'<', Some(b'=')) => Some(TokKind::Le),
            (b'>', Some(b'=')) => Some(TokKind::Ge),
            (b'&', Some(b'&')) => Some(TokKind::AndAnd),
            (b'|', Some(b'|')) => Some(TokKind::OrOr),
            _ => None,
        };
        if let Some(k) = two {
            advance(&mut i, &mut line, &mut col);
            advance(&mut i, &mut line, &mut col);
            out.push(Tok {
                kind: k,
                line: sl,
                col: sc,
            });
            continue;
        }

        let single = match ch {
            b'{' => Some(TokKind::LBrace),
            b'}' => Some(TokKind::RBrace),
            b'(' => Some(TokKind::LParen),
            b')' => Some(TokKind::RParen),
            b'[' => Some(TokKind::LBracket),
            b']' => Some(TokKind::RBracket),
            b':' => Some(TokKind::Colon),
            b';' => Some(TokKind::Semicolon),
            b',' => Some(TokKind::Comma),
            b'.' => Some(TokKind::Dot),
            b'=' => Some(TokKind::Eq),
            b'<' => Some(TokKind::Lt),
            b'>' => Some(TokKind::Gt),
            b'+' => Some(TokKind::Plus),
            b'-' => Some(TokKind::Minus),
            b'*' => Some(TokKind::Star),
            b'/' => Some(TokKind::Slash),
            b'^' => Some(TokKind::Caret),
            _ => None,
        };
        if let Some(k) = single {
            advance(&mut i, &mut line, &mut col);
            out.push(Tok {
                kind: k,
                line: sl,
                col: sc,
            });
            continue;
        }

        if ch.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                advance(&mut i, &mut line, &mut col);
            }
            if i < bytes.len() && bytes[i] == b'.' && bytes.get(i + 1) != Some(&b'.') {
                advance(&mut i, &mut line, &mut col);
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    advance(&mut i, &mut line, &mut col);
                }
            }
            if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
                advance(&mut i, &mut line, &mut col);
                if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                    advance(&mut i, &mut line, &mut col);
                }
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    advance(&mut i, &mut line, &mut col);
                }
            }
            let s = &src[start..i];
            let v: f64 = s.parse().map_err(|_| {
                AcausalDiagnostic::err(sl, sc, s, "SYNTAX_ERROR", format!("invalid number '{s}'"))
            })?;
            out.push(Tok {
                kind: TokKind::Num(v),
                line: sl,
                col: sc,
            });
            last_was_num = true;
            continue;
        }

        if ch.is_ascii_alphabetic() || ch == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                advance(&mut i, &mut line, &mut col);
            }
            out.push(Tok {
                kind: TokKind::Ident(src[start..i].to_string()),
                line: sl,
                col: sc,
            });
            continue;
        }

        let bad_ch = src[i..].chars().next().unwrap_or('?');
        let bad_s = bad_ch.to_string();
        return Err(AcausalDiagnostic::err(
            sl,
            sc,
            &bad_s,
            "SYNTAX_ERROR",
            format!("unexpected character '{bad_ch}'"),
        ));
    }

    out.push(Tok {
        kind: TokKind::Eof,
        line,
        col,
    });
    Ok(out)
}

// ---------------------------------------------------------------------------
// AST
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LangBinOp {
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

#[derive(Debug, Clone)]
enum LangExpr {
    Num {
        val: f64,
        dim: SiDim,
        line: usize,
        col: usize,
    },
    Ref {
        /// Optional instance or connector qualifier (`["r1", "p", "e"]`).
        parts: Vec<String>,
        /// Optional array index expression (`a[i]` -> `Some(i)`).
        index: Option<Box<LangExpr>>,
        line: usize,
        col: usize,
    },
    Neg {
        inner: Box<LangExpr>,
        line: usize,
        col: usize,
    },
    Bin {
        op: LangBinOp,
        lhs: Box<LangExpr>,
        rhs: Box<LangExpr>,
        line: usize,
        col: usize,
    },
    Call {
        name: String,
        args: Vec<LangExpr>,
        line: usize,
        col: usize,
    },
    IfElse {
        cond: Box<LangExpr>,
        then_expr: Box<LangExpr>,
        else_expr: Box<LangExpr>,
        line: usize,
        col: usize,
    },
}

#[derive(Debug, Clone)]
struct ParamAst {
    name: String,
    dim: SiDim,
    default_val: f64,
}

#[derive(Debug, Clone)]
struct VarAst {
    name: String,
    array_len: Option<usize>,
    dim: SiDim,
    init_val: Option<f64>,
}

#[derive(Debug, Clone)]
struct ConnAst {
    name: String,
    domain: ConnectorDomain,
}

#[derive(Debug, Clone)]
struct SubAst {
    inst_name: String,
    model_name: String,
    overrides: Vec<(String, f64)>,
    line: usize,
    col: usize,
}

#[derive(Debug, Clone)]
struct ConnectAst {
    ports: Vec<(Vec<String>, usize, usize)>,
    line: usize,
    col: usize,
}

#[derive(Debug, Clone)]
enum EqStmtAst {
    Equation {
        lhs: LangExpr,
        rhs: LangExpr,
        line: usize,
        col: usize,
    },
    ForLoop {
        idx_var: String,
        start: usize,
        end: usize,
        body: Vec<EqStmtAst>,
    },
    WhenReinit {
        cond: LangExpr,
        target: Vec<String>,
        reinit_expr: LangExpr,
        line: usize,
        col: usize,
    },
    IfEq {
        cond: LangExpr,
        then_body: Vec<EqStmtAst>,
        else_body: Vec<EqStmtAst>,
        line: usize,
        col: usize,
    },
}

#[derive(Debug, Clone)]
struct ModelAst {
    name: String,
    params: Vec<ParamAst>,
    vars: Vec<VarAst>,
    inits: Vec<(String, f64, SiDim, usize, usize)>,
    connectors: Vec<ConnAst>,
    subs: Vec<SubAst>,
    connects: Vec<ConnectAst>,
    stmts: Vec<EqStmtAst>,
}

// ---------------------------------------------------------------------------
// Recursive-Descent Parser
// ---------------------------------------------------------------------------

struct LangParser {
    toks: Vec<Tok>,
    pos: usize,
}

impl LangParser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }

    fn next(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, expected: &TokKind) -> bool {
        if &self.peek().kind == expected {
            self.next();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokKind, label: &str) -> Result<Tok, AcausalDiagnostic> {
        let t = self.peek().clone();
        if &t.kind == expected {
            self.next();
            Ok(t)
        } else {
            Err(AcausalDiagnostic::err(
                t.line,
                t.col,
                label,
                "SYNTAX_ERROR",
                format!("expected {label}, got {:?}", t.kind),
            ))
        }
    }

    fn expect_ident(&mut self, label: &str) -> Result<(String, usize, usize), AcausalDiagnostic> {
        let t = self.next();
        match t.kind {
            TokKind::Ident(s) => Ok((s, t.line, t.col)),
            other => Err(AcausalDiagnostic::err(
                t.line,
                t.col,
                label,
                "SYNTAX_ERROR",
                format!("expected identifier ({label}), got {other:?}"),
            )),
        }
    }

    fn parse_unit_text(&mut self) -> Result<(SiDim, usize, usize), AcausalDiagnostic> {
        let start_tok = self.peek().clone();
        let mut s = String::new();
        loop {
            match &self.peek().kind {
                TokKind::Ident(id) => {
                    s.push_str(id);
                    self.next();
                }
                TokKind::Num(v) => {
                    if v.fract() == 0.0 {
                        s.push_str(&format!("{}", *v as i64));
                    } else {
                        s.push_str(&format!("{v}"));
                    }
                    self.next();
                }
                TokKind::Star => {
                    s.push('*');
                    self.next();
                }
                TokKind::Slash => {
                    s.push('/');
                    self.next();
                }
                TokKind::Caret => {
                    s.push('^');
                    self.next();
                }
                TokKind::Minus if s.ends_with('^') => {
                    s.push('-');
                    self.next();
                }
                TokKind::LParen => {
                    s.push('(');
                    self.next();
                }
                TokKind::RParen => {
                    s.push(')');
                    self.next();
                }
                _ => break,
            }
        }
        let dim = SiDim::parse(&s).map_err(|e| {
            AcausalDiagnostic::err(start_tok.line, start_tok.col, &s, "UNKNOWN_UNIT", e)
        })?;
        Ok((dim, start_tok.line, start_tok.col))
    }

    fn parse_signed_number(&mut self) -> Result<(f64, usize, usize), AcausalDiagnostic> {
        let neg = self.eat(&TokKind::Minus);
        let t = self.next();
        match t.kind {
            TokKind::Num(v) => Ok((if neg { -v } else { v }, t.line, t.col)),
            other => Err(AcausalDiagnostic::err(
                t.line,
                t.col,
                "number",
                "SYNTAX_ERROR",
                format!("expected numeric literal, got {other:?}"),
            )),
        }
    }

    fn parse_program(&mut self) -> Result<Vec<ModelAst>, AcausalDiagnostic> {
        let mut models = Vec::new();
        while self.peek().kind != TokKind::Eof {
            models.push(self.parse_model()?);
        }
        if models.is_empty() {
            return Err(AcausalDiagnostic::err(
                1,
                1,
                "",
                "EMPTY_MODEL",
                "acausal source contains no model declarations",
            ));
        }
        Ok(models)
    }

    fn parse_model(&mut self) -> Result<ModelAst, AcausalDiagnostic> {
        let (kw, kl, kc) = self.expect_ident("model")?;
        if kw != "model" {
            return Err(AcausalDiagnostic::err(
                kl,
                kc,
                &kw,
                "SYNTAX_ERROR",
                format!("expected 'model' keyword, got '{kw}'"),
            ));
        }
        let (name, _, _) = self.expect_ident("model name")?;
        let mut params = Vec::new();
        if self.eat(&TokKind::LParen) {
            while self.peek().kind != TokKind::RParen && self.peek().kind != TokKind::Eof {
                let (pkw, pl, pc) = self.expect_ident("param")?;
                if pkw != "param" {
                    return Err(AcausalDiagnostic::err(
                        pl,
                        pc,
                        &pkw,
                        "SYNTAX_ERROR",
                        format!("expected 'param' in model signature, got '{pkw}'"),
                    ));
                }
                let (pname, _, _) = self.expect_ident("param name")?;
                self.expect(&TokKind::Colon, ":")?;
                let (dim, _, _) = self.parse_unit_text()?;
                self.expect(&TokKind::Eq, "=")?;
                let (default_val, _, _) = self.parse_signed_number()?;
                if let TokKind::Unit(_) = self.peek().kind {
                    self.next();
                }
                params.push(ParamAst {
                    name: pname,
                    dim,
                    default_val,
                });
                if !self.eat(&TokKind::Comma) {
                    break;
                }
            }
            self.expect(&TokKind::RParen, ")")?;
        }
        self.expect(&TokKind::LBrace, "{")?;
        let mut vars = Vec::new();
        let mut inits = Vec::new();
        let mut connectors = Vec::new();
        let mut subs = Vec::new();
        let mut connects = Vec::new();
        let mut stmts = Vec::new();

        while self.peek().kind != TokKind::RBrace && self.peek().kind != TokKind::Eof {
            let (kw, kl, kc) = self.expect_ident("declaration")?;
            match kw.as_str() {
                "param" => {
                    let (pname, _, _) = self.expect_ident("param name")?;
                    self.expect(&TokKind::Colon, ":")?;
                    let (dim, _, _) = self.parse_unit_text()?;
                    self.expect(&TokKind::Eq, "=")?;
                    let (default_val, _, _) = self.parse_signed_number()?;
                    if let TokKind::Unit(_) = self.peek().kind {
                        self.next();
                    }
                    self.expect(&TokKind::Semicolon, ";")?;
                    params.push(ParamAst {
                        name: pname,
                        dim,
                        default_val,
                    });
                }
                "var" => {
                    let (vname, _, _) = self.expect_ident("var name")?;
                    let array_len = if self.eat(&TokKind::LBracket) {
                        let (n, nl, nc) = self.parse_signed_number()?;
                        self.expect(&TokKind::RBracket, "]")?;
                        if n < 1.0 || n.fract() != 0.0 || n > 2048.0 {
                            return Err(AcausalDiagnostic::err(
                                nl,
                                nc,
                                &vname,
                                "INVALID_ARRAY_LEN",
                                "array length must be an integer in 1..=2048",
                            ));
                        }
                        Some(n as usize)
                    } else {
                        None
                    };
                    self.expect(&TokKind::Colon, ":")?;
                    let (dim, _, _) = self.parse_unit_text()?;
                    let init_val = if self.eat(&TokKind::Eq) {
                        let (v, _, _) = self.parse_signed_number()?;
                        if let TokKind::Unit(_) = self.peek().kind {
                            self.next();
                        }
                        Some(v)
                    } else {
                        None
                    };
                    self.expect(&TokKind::Semicolon, ";")?;
                    vars.push(VarAst {
                        name: vname,
                        array_len,
                        dim,
                        init_val,
                    });
                }
                "init" => {
                    let (vname, vl, vc) = self.expect_ident("init var")?;
                    self.expect(&TokKind::Eq, "=")?;
                    let (val, _, _) = self.parse_signed_number()?;
                    let dim = if let TokKind::Unit(u) = self.peek().kind.clone() {
                        self.next();
                        SiDim::parse(&u).map_err(|e| {
                            AcausalDiagnostic::err(vl, vc, &vname, "UNKNOWN_UNIT", e)
                        })?
                    } else {
                        SiDim::DIMENSIONLESS
                    };
                    self.expect(&TokKind::Semicolon, ";")?;
                    inits.push((vname, val, dim, vl, vc));
                }
                "connector" => {
                    let (cname, _, _) = self.expect_ident("connector name")?;
                    self.expect(&TokKind::Colon, ":")?;
                    let (dname, dl, dc) = self.expect_ident("connector domain")?;
                    let domain = parse_connector_domain(&dname).ok_or_else(|| {
                        AcausalDiagnostic::err(
                            dl,
                            dc,
                            &dname,
                            "UNKNOWN_DOMAIN",
                            format!("unsupported connector domain '{dname}'"),
                        )
                    })?;
                    self.expect(&TokKind::Semicolon, ";")?;
                    connectors.push(ConnAst {
                        name: cname,
                        domain,
                    });
                }
                "sub" => {
                    let (inst_name, il, ic) = self.expect_ident("instance name")?;
                    self.expect(&TokKind::Colon, ":")?;
                    let (model_name, _, _) = self.expect_ident("submodel type")?;
                    let mut overrides = Vec::new();
                    if self.eat(&TokKind::LParen) {
                        while self.peek().kind != TokKind::RParen
                            && self.peek().kind != TokKind::Eof
                        {
                            let (pn, _, _) = self.expect_ident("override param")?;
                            self.expect(&TokKind::Eq, "=")?;
                            let (val, _, _) = self.parse_signed_number()?;
                            if let TokKind::Unit(_) = self.peek().kind {
                                self.next();
                            }
                            overrides.push((pn, val));
                            if !self.eat(&TokKind::Comma) {
                                break;
                            }
                        }
                        self.expect(&TokKind::RParen, ")")?;
                    }
                    self.expect(&TokKind::Semicolon, ";")?;
                    subs.push(SubAst {
                        inst_name,
                        model_name,
                        overrides,
                        line: il,
                        col: ic,
                    });
                }
                "connect" => {
                    self.expect(&TokKind::LParen, "(")?;
                    let mut ports = Vec::new();
                    while self.peek().kind != TokKind::RParen && self.peek().kind != TokKind::Eof {
                        let (first, pl, pc) = self.expect_ident("port")?;
                        let mut parts = vec![first];
                        while self.eat(&TokKind::Dot) {
                            let (seg, _, _) = self.expect_ident("port field")?;
                            parts.push(seg);
                        }
                        ports.push((parts, pl, pc));
                        if !self.eat(&TokKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokKind::RParen, ")")?;
                    self.expect(&TokKind::Semicolon, ";")?;
                    if ports.len() < 2 {
                        return Err(AcausalDiagnostic::err(
                            kl,
                            kc,
                            "connect(...)",
                            "INVALID_CONNECT",
                            "connect() requires at least 2 ports",
                        ));
                    }
                    connects.push(ConnectAst {
                        ports,
                        line: kl,
                        col: kc,
                    });
                }
                "equation" => {
                    self.expect(&TokKind::LBrace, "{")?;
                    while self.peek().kind != TokKind::RBrace && self.peek().kind != TokKind::Eof {
                        stmts.push(self.parse_eq_stmt()?);
                    }
                    self.expect(&TokKind::RBrace, "}")?;
                }
                other => {
                    return Err(AcausalDiagnostic::err(
                        kl,
                        kc,
                        other,
                        "SYNTAX_ERROR",
                        format!("unexpected keyword '{other}' inside model '{name}'"),
                    ));
                }
            }
        }
        self.expect(&TokKind::RBrace, "}")?;
        Ok(ModelAst {
            name,
            params,
            vars,
            inits,
            connectors,
            subs,
            connects,
            stmts,
        })
    }

    fn parse_eq_stmt(&mut self) -> Result<EqStmtAst, AcausalDiagnostic> {
        if let TokKind::Ident(kw) = self.peek().kind.clone() {
            if kw == "for" {
                self.next();
                let (idx_var, _, _) = self.expect_ident("loop index")?;
                let (in_kw, il, ic) = self.expect_ident("in")?;
                if in_kw != "in" {
                    return Err(AcausalDiagnostic::err(
                        il,
                        ic,
                        &in_kw,
                        "SYNTAX_ERROR",
                        "expected 'in' in for loop",
                    ));
                }
                let (s_val, sl, sc) = self.parse_signed_number()?;
                self.expect(&TokKind::DotDot, "..")?;
                let (e_val, _, _) = self.parse_signed_number()?;
                if s_val < 0.0 || e_val < s_val || s_val.fract() != 0.0 || e_val.fract() != 0.0 {
                    return Err(AcausalDiagnostic::err(
                        sl,
                        sc,
                        "for",
                        "INVALID_LOOP_RANGE",
                        "for loop bounds must be non-negative integers with start <= end",
                    ));
                }
                self.expect(&TokKind::LBrace, "{")?;
                let mut body = Vec::new();
                while self.peek().kind != TokKind::RBrace && self.peek().kind != TokKind::Eof {
                    body.push(self.parse_eq_stmt()?);
                }
                self.expect(&TokKind::RBrace, "}")?;
                return Ok(EqStmtAst::ForLoop {
                    idx_var,
                    start: s_val as usize,
                    end: e_val as usize,
                    body,
                });
            }
            if kw == "when" {
                let wt = self.next();
                let cond = self.parse_expr()?;
                let (tkw, tl, tc) = self.expect_ident("then")?;
                if tkw != "then" {
                    return Err(AcausalDiagnostic::err(
                        tl,
                        tc,
                        &tkw,
                        "SYNTAX_ERROR",
                        "expected 'then' after when condition",
                    ));
                }
                let (rkw, rl, rc) = self.expect_ident("reinit")?;
                if rkw != "reinit" {
                    return Err(AcausalDiagnostic::err(
                        rl,
                        rc,
                        &rkw,
                        "SYNTAX_ERROR",
                        "expected 'reinit' after when ... then",
                    ));
                }
                self.expect(&TokKind::LParen, "(")?;
                let (first, _, _) = self.expect_ident("reinit state")?;
                let mut target = vec![first];
                while self.eat(&TokKind::Dot) {
                    let (seg, _, _) = self.expect_ident("field")?;
                    target.push(seg);
                }
                self.expect(&TokKind::Comma, ",")?;
                let reinit_expr = self.parse_expr()?;
                self.expect(&TokKind::RParen, ")")?;
                self.expect(&TokKind::Semicolon, ";")?;
                return Ok(EqStmtAst::WhenReinit {
                    cond,
                    target,
                    reinit_expr,
                    line: wt.line,
                    col: wt.col,
                });
            }
            if kw == "if" {
                let it = self.next();
                let cond = self.parse_expr()?;
                let (tkw, tl, tc) = self.expect_ident("then")?;
                if tkw != "then" {
                    return Err(AcausalDiagnostic::err(
                        tl,
                        tc,
                        &tkw,
                        "SYNTAX_ERROR",
                        "expected 'then' after if condition",
                    ));
                }
                let then_body = self.parse_eq_branch()?;
                let (ekw, el, ec) = self.expect_ident("else")?;
                if ekw != "else" {
                    return Err(AcausalDiagnostic::err(
                        el,
                        ec,
                        &ekw,
                        "SYNTAX_ERROR",
                        "expected 'else' in conditional equation",
                    ));
                }
                let else_body = self.parse_eq_branch()?;
                return Ok(EqStmtAst::IfEq {
                    cond,
                    then_body,
                    else_body,
                    line: it.line,
                    col: it.col,
                });
            }
        }
        let lhs = self.parse_expr()?;
        let eq_tok = self.expect(&TokKind::Eq, "=")?;
        let rhs = self.parse_expr()?;
        self.expect(&TokKind::Semicolon, ";")?;
        Ok(EqStmtAst::Equation {
            lhs,
            rhs,
            line: eq_tok.line,
            col: eq_tok.col,
        })
    }

    fn parse_eq_branch(&mut self) -> Result<Vec<EqStmtAst>, AcausalDiagnostic> {
        if self.eat(&TokKind::LBrace) {
            let mut body = Vec::new();
            while self.peek().kind != TokKind::RBrace && self.peek().kind != TokKind::Eof {
                body.push(self.parse_eq_stmt()?);
            }
            self.expect(&TokKind::RBrace, "}")?;
            Ok(body)
        } else {
            Ok(vec![self.parse_eq_stmt()?])
        }
    }

    fn parse_expr(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        if let TokKind::Ident(kw) = &self.peek().kind {
            if kw == "if" {
                let it = self.next();
                let cond = self.parse_or()?;
                let (tkw, tl, tc) = self.expect_ident("then")?;
                if tkw != "then" {
                    return Err(AcausalDiagnostic::err(
                        tl,
                        tc,
                        &tkw,
                        "SYNTAX_ERROR",
                        "expected 'then' in if-expression",
                    ));
                }
                let then_expr = self.parse_expr()?;
                let (ekw, el, ec) = self.expect_ident("else")?;
                if ekw != "else" {
                    return Err(AcausalDiagnostic::err(
                        el,
                        ec,
                        &ekw,
                        "SYNTAX_ERROR",
                        "expected 'else' in if-expression",
                    ));
                }
                let else_expr = self.parse_expr()?;
                return Ok(LangExpr::IfElse {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                    line: it.line,
                    col: it.col,
                });
            }
        }
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        let mut left = self.parse_and()?;
        while self.peek().kind == TokKind::OrOr {
            let t = self.next();
            let right = self.parse_and()?;
            left = LangExpr::Bin {
                op: LangBinOp::Or,
                lhs: Box::new(left),
                rhs: Box::new(right),
                line: t.line,
                col: t.col,
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        let mut left = self.parse_cmp()?;
        while self.peek().kind == TokKind::AndAnd {
            let t = self.next();
            let right = self.parse_cmp()?;
            left = LangExpr::Bin {
                op: LangBinOp::And,
                lhs: Box::new(left),
                rhs: Box::new(right),
                line: t.line,
                col: t.col,
            };
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        let mut left = self.parse_add()?;
        loop {
            let op = match self.peek().kind {
                TokKind::Lt => LangBinOp::Lt,
                TokKind::Le => LangBinOp::Le,
                TokKind::Gt => LangBinOp::Gt,
                TokKind::Ge => LangBinOp::Ge,
                TokKind::EqEq => LangBinOp::Eq,
                TokKind::Ne => LangBinOp::Ne,
                _ => break,
            };
            let t = self.next();
            let right = self.parse_add()?;
            left = LangExpr::Bin {
                op,
                lhs: Box::new(left),
                rhs: Box::new(right),
                line: t.line,
                col: t.col,
            };
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek().kind {
                TokKind::Plus => LangBinOp::Add,
                TokKind::Minus => LangBinOp::Sub,
                _ => break,
            };
            let t = self.next();
            let right = self.parse_mul()?;
            left = LangExpr::Bin {
                op,
                lhs: Box::new(left),
                rhs: Box::new(right),
                line: t.line,
                col: t.col,
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokKind::Star => LangBinOp::Mul,
                TokKind::Slash => LangBinOp::Div,
                _ => break,
            };
            let t = self.next();
            let right = self.parse_unary()?;
            left = LangExpr::Bin {
                op,
                lhs: Box::new(left),
                rhs: Box::new(right),
                line: t.line,
                col: t.col,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        if self.peek().kind == TokKind::Minus {
            let t = self.next();
            let inner = self.parse_unary()?;
            return Ok(LangExpr::Neg {
                inner: Box::new(inner),
                line: t.line,
                col: t.col,
            });
        }
        if self.peek().kind == TokKind::Plus {
            self.next();
            return self.parse_unary();
        }
        self.parse_pow()
    }

    fn parse_pow(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        let base = self.parse_primary()?;
        if self.peek().kind == TokKind::Caret {
            let t = self.next();
            let exp = self.parse_unary()?;
            return Ok(LangExpr::Bin {
                op: LangBinOp::Pow,
                lhs: Box::new(base),
                rhs: Box::new(exp),
                line: t.line,
                col: t.col,
            });
        }
        Ok(base)
    }

    fn parse_primary(&mut self) -> Result<LangExpr, AcausalDiagnostic> {
        let t = self.next();
        match t.kind {
            TokKind::Num(val) => {
                let dim = if let TokKind::Unit(u) = self.peek().kind.clone() {
                    self.next();
                    SiDim::parse(&u).map_err(|e| {
                        AcausalDiagnostic::err(
                            t.line,
                            t.col,
                            &format!("{val} [{u}]"),
                            "UNKNOWN_UNIT",
                            e,
                        )
                    })?
                } else {
                    SiDim::DIMENSIONLESS
                };
                Ok(LangExpr::Num {
                    val,
                    dim,
                    line: t.line,
                    col: t.col,
                })
            }
            TokKind::LParen => {
                let e = self.parse_expr()?;
                self.expect(&TokKind::RParen, ")")?;
                Ok(e)
            }
            TokKind::Ident(name) => {
                if self.eat(&TokKind::LParen) {
                    let mut args = Vec::new();
                    while self.peek().kind != TokKind::RParen && self.peek().kind != TokKind::Eof {
                        args.push(self.parse_expr()?);
                        if !self.eat(&TokKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokKind::RParen, ")")?;
                    Ok(LangExpr::Call {
                        name,
                        args,
                        line: t.line,
                        col: t.col,
                    })
                } else {
                    let mut parts = vec![name];
                    while self.eat(&TokKind::Dot) {
                        let (seg, _, _) = self.expect_ident("field")?;
                        parts.push(seg);
                    }
                    let index = if self.eat(&TokKind::LBracket) {
                        let idx_e = self.parse_expr()?;
                        self.expect(&TokKind::RBracket, "]")?;
                        Some(Box::new(idx_e))
                    } else {
                        None
                    };
                    Ok(LangExpr::Ref {
                        parts,
                        index,
                        line: t.line,
                        col: t.col,
                    })
                }
            }
            other => Err(AcausalDiagnostic::err(
                t.line,
                t.col,
                &format!("{other:?}"),
                "SYNTAX_ERROR",
                format!("unexpected token {other:?} in expression"),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Flattening, 7-Exponent SI Dimensional Checking & Lowering
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlattenedConnector {
    pub name: String,
    pub domain: ConnectorDomain,
    pub effort_var: String,
    pub flow_var: String,
}

#[derive(Debug, Clone)]
pub struct CompiledAcausalLangModel {
    pub model_name: String,
    pub system: AcausalSystemSpec,
    pub events: Vec<HybridEventSpec>,
    pub connectors: Vec<FlattenedConnector>,
    pub domains_used: BTreeSet<ConnectorDomain>,
    pub variable_dims: BTreeMap<String, SiDim>,
    pub param_dims: BTreeMap<String, SiDim>,
    pub compiled_dae: Option<CompiledAcausalDae>,
    parsed_eqs: Vec<(String, LangExpr, LangExpr)>,
    parsed_events: Vec<(String, LangExpr, String, LangExpr)>,
    pub equation_count: usize,
    pub variable_count: usize,
}

#[derive(Clone)]
struct FlattenEnv {
    model_map: BTreeMap<String, ModelAst>,
    parameters: BTreeMap<String, f64>,
    param_dims: BTreeMap<String, SiDim>,
    variables: Vec<String>,
    variable_dims: BTreeMap<String, SiDim>,
    initial_guesses: BTreeMap<String, f64>,
    connectors: BTreeMap<String, FlattenedConnector>,
    conservation_nodes: Vec<ConservationNode>,
    raw_eqs: Vec<(String, LangExpr, LangExpr, usize, usize)>,
    raw_events: Vec<(String, LangExpr, String, LangExpr, usize, usize)>,
}

fn qualify(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}__{name}")
    }
}

fn eval_const_index(
    expr: &LangExpr,
    loop_env: &BTreeMap<String, usize>,
) -> Result<usize, AcausalDiagnostic> {
    match expr {
        LangExpr::Num { val, line, col, .. } => {
            if *val < 0.0 || val.fract() != 0.0 {
                return Err(AcausalDiagnostic::err(
                    *line,
                    *col,
                    "index",
                    "INVALID_INDEX",
                    "array index must be a non-negative integer",
                ));
            }
            Ok(*val as usize)
        }
        LangExpr::Ref {
            parts,
            index: None,
            line,
            col,
        } if parts.len() == 1 => loop_env.get(&parts[0]).copied().ok_or_else(|| {
            AcausalDiagnostic::err(
                *line,
                *col,
                &parts[0],
                "INVALID_INDEX",
                format!("unknown loop index '{}'", parts[0]),
            )
        }),
        _ => Err(AcausalDiagnostic::err(
            1,
            1,
            "index",
            "INVALID_INDEX",
            "unsupported non-constant array index expression",
        )),
    }
}

fn flatten_expr(
    expr: &LangExpr,
    prefix: &str,
    loop_env: &BTreeMap<String, usize>,
) -> Result<LangExpr, AcausalDiagnostic> {
    match expr {
        LangExpr::Num { .. } => Ok(expr.clone()),
        LangExpr::Neg { inner, line, col } => Ok(LangExpr::Neg {
            inner: Box::new(flatten_expr(inner, prefix, loop_env)?),
            line: *line,
            col: *col,
        }),
        LangExpr::Bin {
            op,
            lhs,
            rhs,
            line,
            col,
        } => Ok(LangExpr::Bin {
            op: *op,
            lhs: Box::new(flatten_expr(lhs, prefix, loop_env)?),
            rhs: Box::new(flatten_expr(rhs, prefix, loop_env)?),
            line: *line,
            col: *col,
        }),
        LangExpr::Call {
            name,
            args,
            line,
            col,
        } => {
            let mut out = Vec::with_capacity(args.len());
            for a in args {
                out.push(flatten_expr(a, prefix, loop_env)?);
            }
            Ok(LangExpr::Call {
                name: name.clone(),
                args: out,
                line: *line,
                col: *col,
            })
        }
        LangExpr::IfElse {
            cond,
            then_expr,
            else_expr,
            line,
            col,
        } => Ok(LangExpr::IfElse {
            cond: Box::new(flatten_expr(cond, prefix, loop_env)?),
            then_expr: Box::new(flatten_expr(then_expr, prefix, loop_env)?),
            else_expr: Box::new(flatten_expr(else_expr, prefix, loop_env)?),
            line: *line,
            col: *col,
        }),
        LangExpr::Ref {
            parts,
            index,
            line,
            col,
        } => {
            if parts.len() == 1 && parts[0] == "t" && index.is_none() {
                return Ok(expr.clone());
            }
            let joined = parts.join("__");
            let base = if let Some(idx_e) = index {
                let idx = eval_const_index(idx_e, loop_env)?;
                format!("{joined}_{idx}")
            } else {
                joined
            };
            Ok(LangExpr::Ref {
                parts: vec![qualify(prefix, &base)],
                index: None,
                line: *line,
                col: *col,
            })
        }
    }
}

fn flatten_stmt(
    stmt: &EqStmtAst,
    prefix: &str,
    loop_env: &BTreeMap<String, usize>,
    env: &mut FlattenEnv,
) -> Result<(), AcausalDiagnostic> {
    match stmt {
        EqStmtAst::Equation {
            lhs,
            rhs,
            line,
            col,
        } => {
            let fl = flatten_expr(lhs, prefix, loop_env)?;
            let fr = flatten_expr(rhs, prefix, loop_env)?;
            let label = format!("eq_{}", env.raw_eqs.len());
            env.raw_eqs.push((label, fl, fr, *line, *col));
        }
        EqStmtAst::ForLoop {
            idx_var,
            start,
            end,
            body,
        } => {
            for k in *start..=*end {
                let mut inner_loop = loop_env.clone();
                inner_loop.insert(idx_var.clone(), k);
                for b in body {
                    flatten_stmt(b, prefix, &inner_loop, env)?;
                }
            }
        }
        EqStmtAst::WhenReinit {
            cond,
            target,
            reinit_expr,
            line,
            col,
        } => {
            let fc = flatten_expr(cond, prefix, loop_env)?;
            let fe = flatten_expr(reinit_expr, prefix, loop_env)?;
            let tv = qualify(prefix, &target.join("__"));
            let label = format!("when_{}", env.raw_events.len());
            env.raw_events.push((label, fc, tv, fe, *line, *col));
        }
        EqStmtAst::IfEq {
            cond,
            then_body,
            else_body,
            line,
            col,
        } => {
            // Lower matching equation branches into conditional `if cond then ... else ...` residual
            let fc = flatten_expr(cond, prefix, loop_env)?;
            if then_body.len() == 1 && else_body.len() == 1 {
                if let (
                    EqStmtAst::Equation {
                        lhs: tl, rhs: tr, ..
                    },
                    EqStmtAst::Equation {
                        lhs: el, rhs: er, ..
                    },
                ) = (&then_body[0], &else_body[0])
                {
                    let ftl = flatten_expr(tl, prefix, loop_env)?;
                    let ftr = flatten_expr(tr, prefix, loop_env)?;
                    let fel = flatten_expr(el, prefix, loop_env)?;
                    let fer = flatten_expr(er, prefix, loop_env)?;
                    let if_lhs = LangExpr::IfElse {
                        cond: Box::new(fc.clone()),
                        then_expr: Box::new(ftl),
                        else_expr: Box::new(fel),
                        line: *line,
                        col: *col,
                    };
                    let if_rhs = LangExpr::IfElse {
                        cond: Box::new(fc),
                        then_expr: Box::new(ftr),
                        else_expr: Box::new(fer),
                        line: *line,
                        col: *col,
                    };
                    let label = format!("ifeq_{}", env.raw_eqs.len());
                    env.raw_eqs.push((label, if_lhs, if_rhs, *line, *col));
                    return Ok(());
                }
            }
            return Err(AcausalDiagnostic::err(
                *line,
                *col,
                "if ... then ... else ...",
                "UNSUPPORTED_IF_BRANCH",
                "conditional equations must contain exactly 1 equation per branch",
            ));
        }
    }
    Ok(())
}

fn flatten_model(
    model_name: &str,
    prefix: &str,
    overrides: &BTreeMap<String, f64>,
    env: &mut FlattenEnv,
    call_stack: &mut Vec<String>,
) -> Result<(), AcausalDiagnostic> {
    if call_stack.contains(&model_name.to_string()) {
        return Err(AcausalDiagnostic::err(
            1,
            1,
            model_name,
            "CYCLIC_SUBMODEL",
            format!("cyclic submodel instantiation involving '{model_name}'"),
        ));
    }
    let model = env.model_map.get(model_name).cloned().ok_or_else(|| {
        AcausalDiagnostic::err(
            1,
            1,
            model_name,
            "UNDECLARED_SUBMODEL",
            format!("undeclared submodel '{model_name}'"),
        )
    })?;
    call_stack.push(model_name.to_string());

    for p in &model.params {
        let qname = qualify(prefix, &p.name);
        let val = overrides.get(&p.name).copied().unwrap_or(p.default_val);
        env.parameters.insert(qname.clone(), val);
        env.param_dims.insert(qname, p.dim);
    }

    for v in &model.vars {
        if let Some(len) = v.array_len {
            for k in 1..=len {
                let qname = qualify(prefix, &format!("{}_{k}", v.name));
                env.variables.push(qname.clone());
                env.variable_dims.insert(qname.clone(), v.dim);
                if let Some(iv) = v.init_val {
                    env.initial_guesses.insert(qname, iv);
                }
            }
        } else {
            let qname = qualify(prefix, &v.name);
            env.variables.push(qname.clone());
            env.variable_dims.insert(qname.clone(), v.dim);
            if let Some(iv) = v.init_val {
                env.initial_guesses.insert(qname, iv);
            }
        }
    }

    for c in &model.connectors {
        let (e_dim, f_dim) = connector_domain_dims(c.domain);
        let cname = qualify(prefix, &c.name);
        let e_var = format!("{cname}__e");
        let f_var = format!("{cname}__f");
        env.variables.push(e_var.clone());
        env.variables.push(f_var.clone());
        env.variable_dims.insert(e_var.clone(), e_dim);
        env.variable_dims.insert(f_var.clone(), f_dim);
        env.connectors.insert(
            cname.clone(),
            FlattenedConnector {
                name: cname,
                domain: c.domain,
                effort_var: e_var,
                flow_var: f_var,
            },
        );
    }

    for (vname, val, dim, line, col) in &model.inits {
        let qname = qualify(prefix, vname);
        let Some(&expected_dim) = env.variable_dims.get(&qname) else {
            return Err(AcausalDiagnostic::err(
                *line,
                *col,
                vname,
                "UNDECLARED_VAR",
                format!("init references undeclared variable '{vname}'"),
            ));
        };
        if *dim != expected_dim && !dim.is_dimensionless() {
            return Err(AcausalDiagnostic::err(
                *line,
                *col,
                &format!("init {vname} = {val}"),
                "UNIT_MISMATCH",
                format!(
                    "init unit {} does not match variable '{}' unit {}",
                    dim.label(),
                    vname,
                    expected_dim.label()
                ),
            ));
        }
        env.initial_guesses.insert(qname, *val);
    }

    for sub in &model.subs {
        if !env.model_map.contains_key(&sub.model_name) {
            return Err(AcausalDiagnostic::err(
                sub.line,
                sub.col,
                &sub.model_name,
                "UNDECLARED_SUBMODEL",
                format!("undeclared submodel '{}'", sub.model_name),
            ));
        }
        let mut ov = BTreeMap::new();
        for (k, v) in &sub.overrides {
            ov.insert(k.clone(), *v);
        }
        let sub_prefix = qualify(prefix, &sub.inst_name);
        flatten_model(&sub.model_name, &sub_prefix, &ov, env, call_stack)?;
    }

    for cn in &model.connects {
        let mut first_domain: Option<ConnectorDomain> = None;
        let mut terminals = Vec::with_capacity(cn.ports.len());
        for (parts, pl, pc) in &cn.ports {
            let cname = qualify(prefix, &parts.join("__"));
            let Some(fc) = env.connectors.get(&cname).cloned() else {
                return Err(AcausalDiagnostic::err(
                    cn.line,
                    *pc,
                    &parts.join("."),
                    "UNDECLARED_CONNECTOR",
                    format!("undeclared connector '{}' at line {pl}", parts.join(".")),
                ));
            };
            if let Some(d0) = first_domain {
                if fc.domain != d0 {
                    return Err(AcausalDiagnostic::err(
                        cn.line,
                        cn.col,
                        "connect(...)",
                        "CROSS_DOMAIN_CONNECT",
                        format!(
                            "cannot connect {:?} port '{}' to {:?} domain",
                            fc.domain,
                            parts.join("."),
                            d0
                        ),
                    ));
                }
            } else {
                first_domain = Some(fc.domain);
            }
            terminals.push(ConnectorTerminal {
                potential_var: fc.effort_var,
                flow_var: fc.flow_var,
            });
        }
        env.conservation_nodes.push(ConservationNode {
            name: format!("conn_{}", env.conservation_nodes.len()),
            domain: first_domain.unwrap_or(ConnectorDomain::Electrical),
            terminals,
            reference_potential: None,
        });
    }

    let empty_loop = BTreeMap::new();
    for stmt in &model.stmts {
        flatten_stmt(stmt, prefix, &empty_loop, env)?;
    }

    call_stack.pop();
    Ok(())
}

// ---------------------------------------------------------------------------
// 7-Exponent SI Dimensional Inference
// ---------------------------------------------------------------------------

fn render_expr(e: &LangExpr) -> String {
    match e {
        LangExpr::Num { val, dim, .. } => {
            if dim.is_dimensionless() {
                format!("{val:.15}")
            } else {
                format!("{val:.15} [{}]", dim.label())
            }
        }
        LangExpr::Ref { parts, .. } => parts.join("."),
        LangExpr::Neg { inner, .. } => format!("-({})", render_expr(inner)),
        LangExpr::Bin { op, lhs, rhs, .. } => {
            let sym = match op {
                LangBinOp::Add => "+",
                LangBinOp::Sub => "-",
                LangBinOp::Mul => "*",
                LangBinOp::Div => "/",
                LangBinOp::Pow => "^",
                LangBinOp::Lt => "<",
                LangBinOp::Le => "<=",
                LangBinOp::Gt => ">",
                LangBinOp::Ge => ">=",
                LangBinOp::Eq => "==",
                LangBinOp::Ne => "!=",
                LangBinOp::And => "&&",
                LangBinOp::Or => "||",
            };
            format!("({} {sym} {})", render_expr(lhs), render_expr(rhs))
        }
        LangExpr::Call { name, args, .. } => {
            let inner = args.iter().map(render_expr).collect::<Vec<_>>().join(", ");
            format!("{name}({inner})")
        }
        LangExpr::IfElse {
            cond,
            then_expr,
            else_expr,
            ..
        } => format!(
            "if {} then {} else {}",
            render_expr(cond),
            render_expr(then_expr),
            render_expr(else_expr)
        ),
    }
}

fn render_dae_expr(e: &LangExpr) -> String {
    match e {
        LangExpr::Num { val, .. } => format!("{val:.16e}"),
        LangExpr::Ref { parts, .. } => parts.join("__"),
        LangExpr::Neg { inner, .. } => format!("(-({}))", render_dae_expr(inner)),
        LangExpr::Bin { op, lhs, rhs, .. } => {
            let sym = match op {
                LangBinOp::Add => "+",
                LangBinOp::Sub => "-",
                LangBinOp::Mul => "*",
                LangBinOp::Div => "/",
                LangBinOp::Pow => "^",
                _ => "+",
            };
            format!("({} {sym} {})", render_dae_expr(lhs), render_dae_expr(rhs))
        }
        LangExpr::Call { name, args, .. } => {
            let inner = args
                .iter()
                .map(render_dae_expr)
                .collect::<Vec<_>>()
                .join(", ");
            format!("{name}({inner})")
        }
        LangExpr::IfElse { .. } => "0".to_string(),
    }
}

fn expr_contains_if(e: &LangExpr) -> bool {
    match e {
        LangExpr::IfElse { .. } => true,
        LangExpr::Neg { inner, .. } => expr_contains_if(inner),
        LangExpr::Bin { lhs, rhs, .. } => expr_contains_if(lhs) || expr_contains_if(rhs),
        LangExpr::Call { args, .. } => args.iter().any(expr_contains_if),
        _ => false,
    }
}

fn check_dim(
    e: &LangExpr,
    var_dims: &BTreeMap<String, SiDim>,
    param_dims: &BTreeMap<String, SiDim>,
    eq_text: &str,
) -> Result<SiDim, AcausalDiagnostic> {
    match e {
        LangExpr::Num { dim, .. } => Ok(*dim),
        LangExpr::Ref {
            parts, line, col, ..
        } => {
            let nm = parts.join("__");
            if nm == "t" {
                return Ok(SiDim::SECOND);
            }
            if let Some(&d) = var_dims.get(&nm) {
                return Ok(d);
            }
            if let Some(&d) = param_dims.get(&nm) {
                return Ok(d);
            }
            Err(AcausalDiagnostic::err(
                *line,
                *col,
                eq_text,
                "UNDECLARED_VAR",
                format!("undeclared variable or parameter '{nm}'"),
            ))
        }
        LangExpr::Neg { inner, .. } => check_dim(inner, var_dims, param_dims, eq_text),
        LangExpr::Bin {
            op,
            lhs,
            rhs,
            line,
            col,
        } => {
            let dl = check_dim(lhs, var_dims, param_dims, eq_text)?;
            let dr = check_dim(rhs, var_dims, param_dims, eq_text)?;
            match op {
                LangBinOp::Add | LangBinOp::Sub => {
                    if dl != dr {
                        return Err(AcausalDiagnostic::err(
                            *line,
                            *col,
                            eq_text,
                            "UNIT_MISMATCH",
                            format!("cannot add/subtract {} and {}", dl.label(), dr.label()),
                        ));
                    }
                    Ok(dl)
                }
                LangBinOp::Mul => Ok(dl.mul_dim(dr)),
                LangBinOp::Div => Ok(dl.div_dim(dr)),
                LangBinOp::Pow => {
                    if !dr.is_dimensionless() {
                        return Err(AcausalDiagnostic::err(
                            *line,
                            *col,
                            eq_text,
                            "UNIT_MISMATCH",
                            format!("exponent must be dimensionless, got {}", dr.label()),
                        ));
                    }
                    match rhs.as_ref() {
                        LangExpr::Num { val, .. } if val.fract() == 0.0 => {
                            Ok(dl.pow_int(*val as i8))
                        }
                        _ if dl.is_dimensionless() => Ok(SiDim::DIMENSIONLESS),
                        _ => Err(AcausalDiagnostic::err(
                            *line,
                            *col,
                            eq_text,
                            "UNIT_MISMATCH",
                            "dimensionful base requires constant integer exponent",
                        )),
                    }
                }
                LangBinOp::Lt
                | LangBinOp::Le
                | LangBinOp::Gt
                | LangBinOp::Ge
                | LangBinOp::Eq
                | LangBinOp::Ne => {
                    if dl != dr {
                        return Err(AcausalDiagnostic::err(
                            *line,
                            *col,
                            eq_text,
                            "UNIT_MISMATCH",
                            format!("cannot compare {} with {}", dl.label(), dr.label()),
                        ));
                    }
                    Ok(SiDim::DIMENSIONLESS)
                }
                LangBinOp::And | LangBinOp::Or => {
                    if !dl.is_dimensionless() || !dr.is_dimensionless() {
                        return Err(AcausalDiagnostic::err(
                            *line,
                            *col,
                            eq_text,
                            "UNIT_MISMATCH",
                            "boolean operators require dimensionless operands",
                        ));
                    }
                    Ok(SiDim::DIMENSIONLESS)
                }
            }
        }
        LangExpr::Call {
            name,
            args,
            line,
            col,
        } => {
            if args.len() != 1 {
                return Err(AcausalDiagnostic::err(
                    *line,
                    *col,
                    eq_text,
                    "ARITY_ERROR",
                    format!("function '{name}' expects 1 argument, got {}", args.len()),
                ));
            }
            let arg_d = check_dim(&args[0], var_dims, param_dims, eq_text)?;
            match name.as_str() {
                "der" => Ok(arg_d.div_dim(SiDim::SECOND)),
                "pre" | "abs" => Ok(arg_d),
                "sqrt" => arg_d.sqrt_checked().map_err(|msg| {
                    AcausalDiagnostic::err(*line, *col, eq_text, "UNIT_MISMATCH", msg)
                }),
                "exp" | "sin" | "cos" | "tan" | "ln" | "log" | "tanh" => {
                    if !arg_d.is_dimensionless() {
                        return Err(AcausalDiagnostic::err(
                            *line,
                            *col,
                            eq_text,
                            "UNIT_MISMATCH",
                            format!(
                                "transcendental function '{name}()' requires dimensionless argument, got {}",
                                arg_d.label()
                            ),
                        ));
                    }
                    Ok(SiDim::DIMENSIONLESS)
                }
                other => Err(AcausalDiagnostic::err(
                    *line,
                    *col,
                    eq_text,
                    "UNKNOWN_FUNCTION",
                    format!("unsupported function '{other}'"),
                )),
            }
        }
        LangExpr::IfElse {
            cond,
            then_expr,
            else_expr,
            line,
            col,
        } => {
            let _ = check_dim(cond, var_dims, param_dims, eq_text)?;
            let dt = check_dim(then_expr, var_dims, param_dims, eq_text)?;
            let de = check_dim(else_expr, var_dims, param_dims, eq_text)?;
            if dt != de {
                return Err(AcausalDiagnostic::err(
                    *line,
                    *col,
                    eq_text,
                    "UNIT_MISMATCH",
                    format!(
                        "if/else branches have mismatched units: {} vs {}",
                        dt.label(),
                        de.label()
                    ),
                ));
            }
            Ok(dt)
        }
    }
}

/// Parse, flatten, unit-check (7-exponent SI `SiDim`), verify squareness, and lower to `AcausalSystemSpec`.
pub fn compile_acausal_language(src: &str) -> Result<CompiledAcausalLangModel, AcausalDiagnostic> {
    let toks = tokenize_lang(src)?;
    let mut parser = LangParser { toks, pos: 0 };
    let models = parser.parse_program()?;

    let top_name = models
        .iter()
        .find(|m| m.name == "System")
        .map(|m| m.name.clone())
        .unwrap_or_else(|| models.last().unwrap().name.clone());

    let mut model_map = BTreeMap::new();
    for m in models {
        model_map.insert(m.name.clone(), m);
    }

    let mut env = FlattenEnv {
        model_map,
        parameters: BTreeMap::new(),
        param_dims: BTreeMap::new(),
        variables: Vec::new(),
        variable_dims: BTreeMap::new(),
        initial_guesses: BTreeMap::new(),
        connectors: BTreeMap::new(),
        conservation_nodes: Vec::new(),
        raw_eqs: Vec::new(),
        raw_events: Vec::new(),
    };
    let mut stack = Vec::new();
    flatten_model(&top_name, "", &BTreeMap::new(), &mut env, &mut stack)?;

    // Check 7-exponent SI dimensional consistency on every equation and event
    let mut eq_specs = Vec::with_capacity(env.raw_eqs.len());
    let mut parsed_eqs = Vec::with_capacity(env.raw_eqs.len());
    let mut has_if = false;

    for (label, lhs, rhs, line, col) in &env.raw_eqs {
        let text = format!("{} = {}", render_expr(lhs), render_expr(rhs));
        let dl = check_dim(lhs, &env.variable_dims, &env.param_dims, &text)?;
        let dr = check_dim(rhs, &env.variable_dims, &env.param_dims, &text)?;
        if dl != dr {
            return Err(AcausalDiagnostic::err(
                *line,
                *col,
                &text,
                "UNIT_MISMATCH",
                format!(
                    "equation LHS unit {} != RHS unit {}",
                    dl.label(),
                    dr.label()
                ),
            ));
        }
        if expr_contains_if(lhs) || expr_contains_if(rhs) {
            has_if = true;
        }
        eq_specs.push(AcausalEquationSpec {
            label: label.clone(),
            equation: format!("{} = {}", render_dae_expr(lhs), render_dae_expr(rhs)),
        });
        parsed_eqs.push((label.clone(), lhs.clone(), rhs.clone()));
    }

    let mut events = Vec::with_capacity(env.raw_events.len());
    let mut parsed_events = Vec::with_capacity(env.raw_events.len());
    for (label, cond, target, reinit_expr, line, col) in &env.raw_events {
        let text = format!(
            "when {} then reinit({target}, {})",
            render_expr(cond),
            render_expr(reinit_expr)
        );
        let _ = check_dim(cond, &env.variable_dims, &env.param_dims, &text)?;
        let Some(&target_dim) = env.variable_dims.get(target) else {
            return Err(AcausalDiagnostic::err(
                *line,
                *col,
                &text,
                "UNDECLARED_VAR",
                format!("reinit target '{target}' is undeclared"),
            ));
        };
        let re_dim = check_dim(reinit_expr, &env.variable_dims, &env.param_dims, &text)?;
        if re_dim != target_dim {
            return Err(AcausalDiagnostic::err(
                *line,
                *col,
                &text,
                "UNIT_MISMATCH",
                format!(
                    "reinit expression unit {} != target '{}' unit {}",
                    re_dim.label(),
                    target,
                    target_dim.label()
                ),
            ));
        }
        events.push(HybridEventSpec {
            label: label.clone(),
            condition: render_expr(cond),
            state_var: target.clone(),
            reinit_expr: render_expr(reinit_expr),
        });
        parsed_events.push((
            label.clone(),
            cond.clone(),
            target.clone(),
            reinit_expr.clone(),
        ));
    }

    let mut conservation_eqs = 0usize;
    for node in &env.conservation_nodes {
        if node.reference_potential.is_some() {
            conservation_eqs += node.terminals.len();
        } else {
            conservation_eqs += node.terminals.len(); // (k-1) effort eqs + 1 flow sum eq = k
        }
    }
    let total_eqs = eq_specs.len() + conservation_eqs;
    let total_vars = env.variables.len();
    if total_eqs != total_vars {
        return Err(AcausalDiagnostic::err(
            1,
            1,
            &top_name,
            "NON_SQUARE_SYSTEM",
            format!("system '{top_name}' is non-square: {total_eqs} equations vs {total_vars} variables"),
        ));
    }

    let mut domains_used = BTreeSet::new();
    let connectors: Vec<FlattenedConnector> = env
        .connectors
        .values()
        .cloned()
        .inspect(|c| {
            domains_used.insert(c.domain);
        })
        .collect();

    let system = AcausalSystemSpec {
        name: top_name.clone(),
        parameters: env.parameters,
        variables: env.variables,
        initial_guesses: env.initial_guesses,
        conservation_nodes: env.conservation_nodes,
        equations: eq_specs,
    };

    let compiled_dae = if !has_if {
        compile_acausal_dae(&system).ok()
    } else {
        None
    };

    Ok(CompiledAcausalLangModel {
        model_name: top_name,
        system,
        events,
        connectors,
        domains_used,
        variable_dims: env.variable_dims,
        param_dims: env.param_dims,
        compiled_dae,
        parsed_eqs,
        parsed_events,
        equation_count: total_eqs,
        variable_count: total_vars,
    })
}

// ---------------------------------------------------------------------------
// Hybrid Runtime with Brent Zero-Crossing Event Detection (< 1e-12 s)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalLangSimOptions {
    pub t_end_s: f64,
    pub dt_s: f64,
    pub event_tol_s: f64,
}

impl Default for AcausalLangSimOptions {
    fn default() -> Self {
        Self {
            t_end_s: 1.0,
            dt_s: 1.0e-3,
            event_tol_s: 1.0e-12,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalLangSample {
    pub t_s: f64,
    pub values: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalLangSimReport {
    pub model_name: String,
    pub domains_used: Vec<ConnectorDomain>,
    pub event_timestamps: Vec<f64>,
    pub step_count: usize,
    pub max_residual: f64,
    pub final_values: BTreeMap<String, f64>,
    pub samples: Vec<AcausalLangSample>,
}

fn eval_lang_val(
    e: &LangExpr,
    t: f64,
    vars: &BTreeMap<String, f64>,
    ders: &BTreeMap<String, f64>,
    params: &BTreeMap<String, f64>,
    pre_vars: &BTreeMap<String, f64>,
) -> Result<f64, String> {
    match e {
        LangExpr::Num { val, .. } => Ok(*val),
        LangExpr::Ref { parts, .. } => {
            let nm = parts.join("__");
            if nm == "t" {
                Ok(t)
            } else if let Some(&v) = vars.get(&nm) {
                Ok(v)
            } else if let Some(&p) = params.get(&nm) {
                Ok(p)
            } else {
                Err(format!("missing runtime variable '{nm}'"))
            }
        }
        LangExpr::Neg { inner, .. } => Ok(-eval_lang_val(inner, t, vars, ders, params, pre_vars)?),
        LangExpr::Bin { op, lhs, rhs, .. } => {
            let a = eval_lang_val(lhs, t, vars, ders, params, pre_vars)?;
            let b = eval_lang_val(rhs, t, vars, ders, params, pre_vars)?;
            Ok(match op {
                LangBinOp::Add => a + b,
                LangBinOp::Sub => a - b,
                LangBinOp::Mul => a * b,
                LangBinOp::Div => {
                    if b.abs() < 1e-30 {
                        return Err("division by zero in acausal simulation".into());
                    }
                    a / b
                }
                LangBinOp::Pow => a.powf(b),
                LangBinOp::Lt => f64::from(a < b),
                LangBinOp::Le => f64::from(a <= b),
                LangBinOp::Gt => f64::from(a > b),
                LangBinOp::Ge => f64::from(a >= b),
                LangBinOp::Eq => f64::from((a - b).abs() <= 1e-12),
                LangBinOp::Ne => f64::from((a - b).abs() > 1e-12),
                LangBinOp::And => f64::from(a != 0.0 && b != 0.0),
                LangBinOp::Or => f64::from(a != 0.0 || b != 0.0),
            })
        }
        LangExpr::Call { name, args, .. } => match name.as_str() {
            "der" => {
                if let LangExpr::Ref { parts, .. } = &args[0] {
                    let nm = parts.join("__");
                    Ok(ders.get(&nm).copied().unwrap_or(0.0))
                } else {
                    Err("der() runtime argument must be a variable reference".into())
                }
            }
            "pre" => {
                if let LangExpr::Ref { parts, .. } = &args[0] {
                    let nm = parts.join("__");
                    Ok(pre_vars
                        .get(&nm)
                        .or_else(|| vars.get(&nm))
                        .copied()
                        .unwrap_or(0.0))
                } else {
                    Err("pre() runtime argument must be a variable reference".into())
                }
            }
            "sin" => Ok(eval_lang_val(&args[0], t, vars, ders, params, pre_vars)?.sin()),
            "cos" => Ok(eval_lang_val(&args[0], t, vars, ders, params, pre_vars)?.cos()),
            "tan" => Ok(eval_lang_val(&args[0], t, vars, ders, params, pre_vars)?.tan()),
            "exp" => Ok(eval_lang_val(&args[0], t, vars, ders, params, pre_vars)?.exp()),
            "ln" | "log" => Ok(eval_lang_val(&args[0], t, vars, ders, params, pre_vars)?.ln()),
            "sqrt" => Ok(eval_lang_val(&args[0], t, vars, ders, params, pre_vars)?.sqrt()),
            "tanh" => Ok(eval_lang_val(&args[0], t, vars, ders, params, pre_vars)?.tanh()),
            "abs" => Ok(eval_lang_val(&args[0], t, vars, ders, params, pre_vars)?.abs()),
            other => Err(format!("unsupported runtime function '{other}'")),
        },
        LangExpr::IfElse {
            cond,
            then_expr,
            else_expr,
            ..
        } => {
            if eval_lang_val(cond, t, vars, ders, params, pre_vars)? != 0.0 {
                eval_lang_val(then_expr, t, vars, ders, params, pre_vars)
            } else {
                eval_lang_val(else_expr, t, vars, ders, params, pre_vars)
            }
        }
    }
}

fn eval_signed_guard(
    e: &LangExpr,
    t: f64,
    vars: &BTreeMap<String, f64>,
    ders: &BTreeMap<String, f64>,
    params: &BTreeMap<String, f64>,
) -> Result<f64, String> {
    if let LangExpr::Bin { op, lhs, rhs, .. } = e {
        let a = eval_lang_val(lhs, t, vars, ders, params, vars)?;
        let b = eval_lang_val(rhs, t, vars, ders, params, vars)?;
        return match op {
            // Crossing from > 0 to <= 0 triggers event
            LangBinOp::Le | LangBinOp::Lt => Ok(a - b),
            LangBinOp::Ge | LangBinOp::Gt => Ok(b - a),
            _ => Ok(0.5 - eval_lang_val(e, t, vars, ders, params, vars)?),
        };
    }
    Ok(0.5 - eval_lang_val(e, t, vars, ders, params, vars)?)
}

fn collect_der_vars(e: &LangExpr, out: &mut BTreeSet<String>) {
    match e {
        LangExpr::Call { name, args, .. } if name == "der" => {
            if let Some(LangExpr::Ref { parts, .. }) = args.first() {
                out.insert(parts.join("__"));
            }
        }
        LangExpr::Call { args, .. } => {
            for a in args {
                collect_der_vars(a, out);
            }
        }
        LangExpr::Neg { inner, .. } => collect_der_vars(inner, out),
        LangExpr::Bin { lhs, rhs, .. } => {
            collect_der_vars(lhs, out);
            collect_der_vars(rhs, out);
        }
        LangExpr::IfElse {
            cond,
            then_expr,
            else_expr,
            ..
        } => {
            collect_der_vars(cond, out);
            collect_der_vars(then_expr, out);
            collect_der_vars(else_expr, out);
        }
        _ => {}
    }
}

fn solve_linear(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Result<Vec<f64>, String> {
    let n = b.len();
    for col in 0..n {
        let mut piv = col;
        let mut max_v = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            if row[col].abs() > max_v {
                max_v = row[col].abs();
                piv = r;
            }
        }
        if max_v < 1e-15 || !max_v.is_finite() {
            return Err("singular Jacobian in acausal language solver".into());
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for r in (col + 1)..n {
            let f = a[r][col] / diag;
            if f.abs() < 1e-18 {
                continue;
            }
            for c in col..n {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let mut sum = b[r];
        for c in (r + 1)..n {
            sum -= a[r][c] * x[c];
        }
        x[r] = sum / a[r][r];
    }
    Ok(x)
}

/// Simulate a compiled hierarchical acausal model with RK4 + Newton algebraic solve +
/// Illinois/Brent zero-crossing root finding for `when`/`reinit` events (`< 1e-12 s`).
pub fn simulate_acausal_language(
    model: &CompiledAcausalLangModel,
    opts: &AcausalLangSimOptions,
) -> Result<AcausalLangSimReport, String> {
    if !opts.t_end_s.is_finite()
        || !opts.dt_s.is_finite()
        || opts.t_end_s <= 0.0
        || opts.dt_s <= 0.0
    {
        return Err("simulation requires finite positive t_end_s and dt_s".into());
    }
    let tol_t = opts.event_tol_s.clamp(1.0e-14, 1.0e-6);

    // Build flattened conservation equations into LangExpr pairs alongside user equations
    let mut all_eqs: Vec<(LangExpr, LangExpr)> = model
        .parsed_eqs
        .iter()
        .map(|(_, l, r)| (l.clone(), r.clone()))
        .collect();
    for node in &model.system.conservation_nodes {
        if let Some(ref_v) = node.reference_potential {
            for t in &node.terminals {
                all_eqs.push((
                    LangExpr::Ref {
                        parts: vec![t.potential_var.clone()],
                        index: None,
                        line: 0,
                        col: 0,
                    },
                    LangExpr::Num {
                        val: ref_v,
                        dim: SiDim::DIMENSIONLESS,
                        line: 0,
                        col: 0,
                    },
                ));
            }
        } else {
            let p0 = node.terminals[0].potential_var.clone();
            for term in node.terminals.iter().skip(1) {
                all_eqs.push((
                    LangExpr::Ref {
                        parts: vec![term.potential_var.clone()],
                        index: None,
                        line: 0,
                        col: 0,
                    },
                    LangExpr::Ref {
                        parts: vec![p0.clone()],
                        index: None,
                        line: 0,
                        col: 0,
                    },
                ));
            }
            let mut sum_e = LangExpr::Ref {
                parts: vec![node.terminals[0].flow_var.clone()],
                index: None,
                line: 0,
                col: 0,
            };
            for term in node.terminals.iter().skip(1) {
                sum_e = LangExpr::Bin {
                    op: LangBinOp::Add,
                    lhs: Box::new(sum_e),
                    rhs: Box::new(LangExpr::Ref {
                        parts: vec![term.flow_var.clone()],
                        index: None,
                        line: 0,
                        col: 0,
                    }),
                    line: 0,
                    col: 0,
                };
            }
            all_eqs.push((
                sum_e,
                LangExpr::Num {
                    val: 0.0,
                    dim: SiDim::DIMENSIONLESS,
                    line: 0,
                    col: 0,
                },
            ));
        }
    }

    let mut state_set = BTreeSet::new();
    for (l, r) in &all_eqs {
        collect_der_vars(l, &mut state_set);
        collect_der_vars(r, &mut state_set);
    }
    let state_vars: Vec<String> = state_set.into_iter().collect();
    let alg_vars: Vec<String> = model
        .system
        .variables
        .iter()
        .filter(|v| !state_vars.contains(v))
        .cloned()
        .collect();
    // Unknown vector for fixed states: [der(state_vars)..., alg_vars...]
    let n_st = state_vars.len();
    let n_unk = n_st + alg_vars.len();
    debug_assert_eq!(n_unk, all_eqs.len());

    let mut vars: BTreeMap<String, f64> = BTreeMap::new();
    for v in &model.system.variables {
        vars.insert(
            v.clone(),
            model.system.initial_guesses.get(v).copied().unwrap_or(0.0),
        );
    }
    let mut ders: BTreeMap<String, f64> = state_vars.iter().map(|s| (s.clone(), 0.0)).collect();

    type StepState = (BTreeMap<String, f64>, BTreeMap<String, f64>, f64);

    let solve_unk = |t: f64,
                     vars_in: &BTreeMap<String, f64>,
                     ders_in: &BTreeMap<String, f64>|
     -> Result<StepState, String> {
        let mut v_cur = vars_in.clone();
        let mut d_cur = ders_in.clone();
        let mut u: Vec<f64> = Vec::with_capacity(n_unk);
        for sv in &state_vars {
            u.push(d_cur.get(sv).copied().unwrap_or(0.0));
        }
        for av in &alg_vars {
            u.push(v_cur.get(av).copied().unwrap_or(0.0));
        }

        let eval_res = |u_vec: &[f64],
                        vv: &mut BTreeMap<String, f64>,
                        dd: &mut BTreeMap<String, f64>|
         -> Result<(Vec<f64>, Vec<f64>), String> {
            for (k, sv) in state_vars.iter().enumerate() {
                dd.insert(sv.clone(), u_vec[k]);
            }
            for (k, av) in alg_vars.iter().enumerate() {
                vv.insert(av.clone(), u_vec[n_st + k]);
            }
            let mut r = Vec::with_capacity(n_unk);
            let mut scales = Vec::with_capacity(n_unk);
            for (lhs, rhs) in &all_eqs {
                let lv = eval_lang_val(lhs, t, vv, dd, &model.system.parameters, vv)?;
                let rv = eval_lang_val(rhs, t, vv, dd, &model.system.parameters, vv)?;
                r.push(lv - rv);
                scales.push(1.0_f64.max(lv.abs() + rv.abs()));
            }
            Ok((r, scales))
        };

        let mut max_rel_r = 0.0_f64;
        for _ in 0..30 {
            let (r0, scales) = eval_res(&u, &mut v_cur, &mut d_cur)?;
            max_rel_r = r0
                .iter()
                .zip(scales.iter())
                .map(|(x, s)| x.abs() / s)
                .fold(0.0_f64, f64::max);
            if max_rel_r <= 1e-11 {
                return Ok((v_cur, d_cur, max_rel_r));
            }
            let mut jac = vec![vec![0.0_f64; n_unk]; n_unk];
            for col in 0..n_unk {
                let h = 1e-7 * (1.0 + u[col].abs());
                let mut u_p = u.clone();
                u_p[col] += h;
                let mut vp = v_cur.clone();
                let mut dp = d_cur.clone();
                let (r1, _) = eval_res(&u_p, &mut vp, &mut dp)?;
                for row in 0..n_unk {
                    jac[row][col] = (r1[row] - r0[row]) / h;
                }
            }
            let rhs: Vec<f64> = r0.iter().map(|x| -x).collect();
            let du = solve_linear(jac, rhs)?;
            for k in 0..n_unk {
                u[k] += du[k];
            }
        }
        Err(format!(
            "acausal Newton failed to converge at t={t:.6}: max_rel_r={max_rel_r:.3e}"
        ))
    };

    let rk4_step = |t0: f64,
                    h: f64,
                    v0: &BTreeMap<String, f64>,
                    d0: &BTreeMap<String, f64>|
     -> Result<StepState, String> {
        let (_, k1d, _) = solve_unk(t0, v0, d0)?;
        let mut v2 = v0.clone();
        for sv in &state_vars {
            v2.insert(sv.clone(), v0[sv] + 0.5 * h * k1d[sv]);
        }
        let (_, k2d, _) = solve_unk(t0 + 0.5 * h, &v2, &k1d)?;
        let mut v3 = v0.clone();
        for sv in &state_vars {
            v3.insert(sv.clone(), v0[sv] + 0.5 * h * k2d[sv]);
        }
        let (_, k3d, _) = solve_unk(t0 + 0.5 * h, &v3, &k2d)?;
        let mut v4 = v0.clone();
        for sv in &state_vars {
            v4.insert(sv.clone(), v0[sv] + h * k3d[sv]);
        }
        let (_, k4d, _) = solve_unk(t0 + h, &v4, &k3d)?;
        let mut vf = v0.clone();
        for sv in &state_vars {
            vf.insert(
                sv.clone(),
                v0[sv] + (h / 6.0) * (k1d[sv] + 2.0 * k2d[sv] + 2.0 * k3d[sv] + k4d[sv]),
            );
        }
        solve_unk(t0 + h, &vf, &k4d)
    };

    let (v_init, d_init, mut max_res) = solve_unk(0.0, &vars, &ders)?;
    vars = v_init;
    ders = d_init;

    let mut samples = vec![AcausalLangSample {
        t_s: 0.0,
        values: vars.clone(),
    }];
    let mut event_timestamps = Vec::new();
    let mut prev_guards: Vec<f64> = model
        .parsed_events
        .iter()
        .map(|(_, c, _, _)| eval_signed_guard(c, 0.0, &vars, &ders, &model.system.parameters))
        .collect::<Result<Vec<_>, _>>()?;
    let mut armed: Vec<bool> = prev_guards.iter().map(|&g| g > 0.0).collect();

    let mut t = 0.0_f64;
    let mut step_count = 0usize;
    let sample_stride = ((opts.t_end_s / opts.dt_s) / 400.0).ceil().max(1.0) as usize;
    let max_steps = ((opts.t_end_s / opts.dt_s).ceil() as usize + 1000).min(200_000);

    while t < opts.t_end_s - 1e-14 && step_count < max_steps {
        let h = opts.dt_s.min(opts.t_end_s - t);
        let (v_next, d_next, r_next) = rk4_step(t, h, &vars, &ders)?;
        max_res = max_res.max(r_next);

        // Check hybrid event guards for zero crossings
        let mut hit_ev: Option<(usize, f64)> = None;
        for (idx, (_, cond, _, _)) in model.parsed_events.iter().enumerate() {
            let g_next =
                eval_signed_guard(cond, t + h, &v_next, &d_next, &model.system.parameters)?;
            if armed[idx] && prev_guards[idx] > 0.0 && g_next <= 0.0 {
                // Locate exact crossing t* in [t, t + h] using Illinois-secant + bisection safeguard
                let mut a = 0.0_f64;
                let mut b = h;
                let mut fa = prev_guards[idx];
                let mut fb = g_next;
                let mut last_side = 0i8;
                for _ in 0..80 {
                    if (b - a).abs() <= tol_t {
                        break;
                    }
                    let mid = if (fb - fa).abs() > 1e-15 {
                        let s = (a * fb - b * fa) / (fb - fa);
                        if s > a + 0.05 * (b - a) && s < b - 0.05 * (b - a) {
                            s
                        } else {
                            0.5 * (a + b)
                        }
                    } else {
                        0.5 * (a + b)
                    };
                    let (vm, dm, _) = rk4_step(t, mid, &vars, &ders)?;
                    let fm = eval_signed_guard(cond, t + mid, &vm, &dm, &model.system.parameters)?;
                    if fm.abs() <= 1e-15 {
                        a = mid;
                        b = mid;
                        break;
                    }
                    if fm > 0.0 {
                        a = mid;
                        fa = fm;
                        if last_side == 1 {
                            fb *= 0.5;
                        }
                        last_side = 1;
                    } else {
                        b = mid;
                        fb = fm;
                        if last_side == -1 {
                            fa *= 0.5;
                        }
                        last_side = -1;
                    }
                }
                let dt_star = 0.5 * (a + b);
                if hit_ev.is_none_or(|(_, best)| dt_star < best) {
                    hit_ev = Some((idx, dt_star));
                }
            }
        }

        if let Some((ev_idx, dt_star)) = hit_ev {
            let (mut v_ev, d_ev, r_ev) = if dt_star > 0.0 {
                rk4_step(t, dt_star, &vars, &ders)?
            } else {
                (vars.clone(), ders.clone(), max_res)
            };
            max_res = max_res.max(r_ev);
            let t_ev = t + dt_star;
            let pre_snapshot = v_ev.clone();
            let (_, _, ref target_var, ref reinit_expr) = model.parsed_events[ev_idx];
            let new_val = eval_lang_val(
                reinit_expr,
                t_ev,
                &v_ev,
                &d_ev,
                &model.system.parameters,
                &pre_snapshot,
            )?;
            v_ev.insert(target_var.clone(), new_val);
            let (v_post, d_post, r_post) = solve_unk(t_ev, &v_ev, &d_ev)?;
            max_res = max_res.max(r_post);
            vars = v_post;
            ders = d_post;
            t = t_ev;
            event_timestamps.push(t_ev);
            armed[ev_idx] = false;
            prev_guards[ev_idx] = eval_signed_guard(
                &model.parsed_events[ev_idx].1,
                t,
                &vars,
                &ders,
                &model.system.parameters,
            )?;
            samples.push(AcausalLangSample {
                t_s: t,
                values: vars.clone(),
            });
        } else {
            t += h;
            vars = v_next;
            ders = d_next;
            for (idx, (_, cond, _, _)) in model.parsed_events.iter().enumerate() {
                let g = eval_signed_guard(cond, t, &vars, &ders, &model.system.parameters)?;
                if g > 1e-9 {
                    armed[idx] = true;
                }
                prev_guards[idx] = g;
            }
            if step_count.is_multiple_of(sample_stride) || t >= opts.t_end_s - 1e-14 {
                samples.push(AcausalLangSample {
                    t_s: t,
                    values: vars.clone(),
                });
            }
        }
        step_count += 1;
    }

    Ok(AcausalLangSimReport {
        model_name: model.model_name.clone(),
        domains_used: model.domains_used.iter().copied().collect(),
        event_timestamps,
        step_count,
        max_residual: max_res,
        final_values: vars,
        samples,
    })
}

// ---------------------------------------------------------------------------
// Built-In Multi-Domain Reference Presets (DC Motor, Bouncing Ball, Hydraulic)
// ---------------------------------------------------------------------------

/// Multi-domain DC motor coupling `Electrical` + `Rotational` + `Thermal` winding.
#[must_use]
pub fn preset_acausal_dc_motor_src() -> String {
    r#"model ElecDrive(param Vs: V = 24.0) {
  connector p: Electrical;
  equation {
    p.e = Vs;
  }
}

model DcMotorSystem(
  param R0: Ohm = 2.0,
  param alpha: 1/K = 0.004,
  param L: H = 0.05,
  param Ke: V*s = 0.1,
  param Kt: N*m/A = 0.1,
  param J: kg*m^2 = 0.01,
  param b: N*m*s = 0.02,
  param Cth: J/K = 5.0,
  param Rth: K/W = 10.0,
  param Tamb: K = 300.0
) {
  sub src: ElecDrive(Vs = 24.0);
  connector pe: Electrical;
  connector pr: Rotational;
  connector pt: Thermal;
  var i: A = 0.0;
  var omega: rad/s = 0.0;
  var T: K = 300.0;
  var R_eff: Ohm = 2.0;
  var p_loss: W = 0.0;
  var tau_m: N*m = 0.0;
  connect(src.p, pe);
  equation {
    R_eff = R0 * (1.0 + alpha * (T - Tamb));
    pe.f = -i;
    src.p.e - R_eff * i - Ke * omega = L * der(i);
    tau_m = Kt * i;
    pr.e = omega;
    pr.f = -tau_m;
    J * der(omega) + b * omega = tau_m;
    p_loss = i * i * R_eff;
    pt.e = T;
    pt.f = -p_loss;
    Cth * der(T) + (T - Tamb) / Rth = p_loss;
  }
}
"#
    .to_string()
}

/// Hybrid bouncing ball using `when y <= 0.0 [m] then reinit(v, -e * pre(v));`.
#[must_use]
pub fn preset_acausal_bouncing_ball_src() -> String {
    r#"model BouncingBall(param g: m/s^2 = 9.81, param e: 1 = 0.8) {
  var y: m = 10.0;
  var v: m/s = 0.0;
  equation {
    der(y) = v;
    der(v) = -g;
    when y <= 0.0 [m] then reinit(v, -e * pre(v));
  }
}
"#
    .to_string()
}

/// Coupled hydraulic-mechanical actuator across `Hydraulic` + `Translational` connectors.
#[must_use]
pub fn preset_acausal_hydraulic_actuator_src() -> String {
    r#"model HydSupply(param Ps: Pa = 1.0e6, param Rh: Pa*s/m^3 = 1.0e9) {
  connector port: Hydraulic;
  equation {
    port.f = (port.e - Ps) / Rh;
  }
}

model HydraulicActuator(
  param Ch: m^3/Pa = 1.0e-11,
  param Area: m^2 = 1.0e-3,
  param m: kg = 10.0,
  param c: N*s/m = 200.0,
  param k: N/m = 1000.0
) {
  sub supply: HydSupply(Ps = 1.0e6, Rh = 1.0e9);
  connector cyl: Hydraulic;
  connector rod: Translational;
  var p: Pa = 0.0;
  var x: m = 0.0;
  var v: m/s = 0.0;
  var q: m^3/s = 0.0;
  var F: N = 0.0;
  connect(supply.port, cyl);
  equation {
    cyl.e = p;
    cyl.f = q;
    Ch * der(p) = q - Area * v;
    F = Area * p;
    rod.e = v;
    rod.f = -F;
    der(x) = v;
    m * der(v) + c * v + k * x = F;
  }
}
"#
    .to_string()
}
