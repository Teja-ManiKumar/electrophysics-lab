//! TODO V3-015 — Sovereign Verilog-A Frontend & Analytical-Jacobian Compiler.
//!
//! Pure-Rust IEEE/Accellera Verilog-A compact-model compiler:
//! - Parses `discipline`, `nature`, `module`, `inout`/`electrical` ports & internal nodes,
//!   `parameter real/integer` with `from [lo:hi]` bounds, `analog begin ... end`,
//!   `I(a,b) <+ f(V)`, `V(a,b) <+ g(I)`, `ddt(Q)`, `idt()`, `limexp()`,
//!   `white_noise()`, `flicker_noise()`, `$temperature`, `$vt`, `analysis("dc"|"ac"|"tran"|"noise")`.
//! - Compiles analog blocks into an SSA intermediate graph separating resistive current F(x)
//!   and charge/flux Q(x): I_dev(t) = F(x(t)) + d/dt Q(x(t)).
//! - Computes exact analytical Jacobians G = dF/dx and C = dQ/dx via forward-mode AD on the SSA tape.
//! - Enforces KCL conservation (sum F == 0, sum Q == 0) and fail-closed line/col diagnostics.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Physical constants (CODATA 2018).
const K_B: f64 = 1.380_649e-23;
const Q_E: f64 = 1.602_176_634e-19;
/// Default ambient temperature (27 C = 300.15 K).
pub const VA_DEFAULT_TEMP_K: f64 = 300.15;
/// Smooth C1 linearization threshold for `limexp(x)`.
pub const LIMEXP_XMAX: f64 = 80.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaError {
    pub line: usize,
    pub col: usize,
    pub message: String,
}

impl VaError {
    pub fn new(line: usize, col: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            col,
            message: message.into(),
        }
    }
}

impl fmt::Display for VaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Verilog-A error at line {}, col {}: {}",
            self.line, self.col, self.message
        )
    }
}

impl std::error::Error for VaError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VaAnalysisKind {
    Dc,
    Ac,
    Tran,
    Noise,
}

impl VaAnalysisKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dc => "dc",
            Self::Ac => "ac",
            Self::Tran => "tran",
            Self::Noise => "noise",
        }
    }
}

/// Smooth C1-continuous `limexp(x)` value and derivative `d/dx limexp(x)`.
/// For `x <= 80`: `exp(x)`, deriv `exp(x)`.
/// For `x > 80`: `exp(80) * (1 + (x - 80))`, deriv `exp(80)`.
#[inline]
pub fn limexp_val_deriv(x: f64) -> (f64, f64) {
    if x > LIMEXP_XMAX {
        let e = LIMEXP_XMAX.exp();
        (e * (1.0 + (x - LIMEXP_XMAX)), e)
    } else if x < -LIMEXP_XMAX {
        let e = (-LIMEXP_XMAX).exp();
        (e, 0.0)
    } else {
        let e = x.exp();
        (e, e)
    }
}

// ============================================================================
// Lexer with (line, col) tracking
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum TokKind {
    Ident(String),
    SysIdent(String), // $temperature, $vt
    Str(String),
    Num(f64),
    Contrib, // <+
    Le,
    Ge,
    EqEq,
    Ne,
    AndAnd,
    OrOr,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Colon,
    Eq,
    Plus,
    Minus,
    Star,
    Slash,
    Lt,
    Gt,
    Bang,
    Eof,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    line: usize,
    col: usize,
}

fn tokenize_va(src: &str) -> Result<Vec<Tok>, VaError> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut out = Vec::new();

    while i < n {
        let b = bytes[i];
        // Whitespace
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            col += 1;
            continue;
        }
        if b == b'\n' {
            i += 1;
            line += 1;
            col = 1;
            continue;
        }
        // Preprocessor directives (`include, `define, etc.) — skip line
        if b == b'`' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
                col += 1;
            }
            continue;
        }
        // Line comment //
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
                col += 1;
            }
            continue;
        }
        // Block comment /* ... */
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            let start_line = line;
            let start_col = col;
            i += 2;
            col += 2;
            let mut closed = false;
            while i + 1 < n {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    col += 2;
                    closed = true;
                    break;
                }
                if bytes[i] == b'\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(VaError::new(
                    start_line,
                    start_col,
                    "unterminated block comment",
                ));
            }
            continue;
        }
        let t_line = line;
        let t_col = col;
        // String literal
        if b == b'"' {
            i += 1;
            col += 1;
            let start = i;
            while i < n && bytes[i] != b'"' {
                if bytes[i] == b'\n' {
                    return Err(VaError::new(t_line, t_col, "unterminated string literal"));
                }
                i += 1;
                col += 1;
            }
            if i >= n {
                return Err(VaError::new(t_line, t_col, "unterminated string literal"));
            }
            let s = String::from_utf8_lossy(&bytes[start..i]).to_string();
            i += 1;
            col += 1;
            out.push(Tok {
                kind: TokKind::Str(s),
                line: t_line,
                col: t_col,
            });
            continue;
        }
        // System identifier ($temperature, $vt)
        if b == b'$' {
            i += 1;
            col += 1;
            let start = i;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            let name = String::from_utf8_lossy(&bytes[start..i]).to_string();
            if name.is_empty() {
                return Err(VaError::new(t_line, t_col, "empty system identifier '$'"));
            }
            out.push(Tok {
                kind: TokKind::SysIdent(name),
                line: t_line,
                col: t_col,
            });
            continue;
        }
        // Number (with optional scientific notation or Verilog-A scale suffix)
        if b.is_ascii_digit() || (b == b'.' && i + 1 < n && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            while i < n && bytes[i].is_ascii_digit() {
                i += 1;
                col += 1;
            }
            if i < n && bytes[i] == b'.' {
                i += 1;
                col += 1;
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                    col += 1;
                }
            }
            if i < n && (bytes[i] == b'e' || bytes[i] == b'E') {
                i += 1;
                col += 1;
                if i < n && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                    col += 1;
                }
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                    col += 1;
                }
            }
            let num_str = &src[start..i];
            let mut val: f64 = num_str.parse().map_err(|_| {
                VaError::new(
                    t_line,
                    t_col,
                    format!("invalid numeric literal '{num_str}'"),
                )
            })?;
            // Optional single-letter Verilog-A SI scale suffix (not followed by ident char)
            if i < n && bytes[i].is_ascii_alphabetic() {
                let next_is_ident =
                    i + 1 < n && (bytes[i + 1].is_ascii_alphanumeric() || bytes[i + 1] == b'_');
                if !next_is_ident {
                    let mult = match bytes[i] {
                        b'T' => Some(1e12),
                        b'G' => Some(1e9),
                        b'M' => Some(1e6),
                        b'K' | b'k' => Some(1e3),
                        b'm' => Some(1e-3),
                        b'u' => Some(1e-6),
                        b'n' => Some(1e-9),
                        b'p' => Some(1e-12),
                        b'f' => Some(1e-15),
                        b'a' => Some(1e-18),
                        _ => None,
                    };
                    if let Some(m) = mult {
                        val *= m;
                        i += 1;
                        col += 1;
                    }
                }
            }
            out.push(Tok {
                kind: TokKind::Num(val),
                line: t_line,
                col: t_col,
            });
            continue;
        }
        // Identifier / keyword
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            let id = src[start..i].to_string();
            out.push(Tok {
                kind: TokKind::Ident(id),
                line: t_line,
                col: t_col,
            });
            continue;
        }
        // Two-char operators
        if i + 1 < n {
            let two = (b, bytes[i + 1]);
            let kind_opt = match two {
                (b'<', b'+') => Some(TokKind::Contrib),
                (b'<', b'=') => Some(TokKind::Le),
                (b'>', b'=') => Some(TokKind::Ge),
                (b'=', b'=') => Some(TokKind::EqEq),
                (b'!', b'=') => Some(TokKind::Ne),
                (b'&', b'&') => Some(TokKind::AndAnd),
                (b'|', b'|') => Some(TokKind::OrOr),
                _ => None,
            };
            if let Some(k) = kind_opt {
                i += 2;
                col += 2;
                out.push(Tok {
                    kind: k,
                    line: t_line,
                    col: t_col,
                });
                continue;
            }
        }
        // Single-char operators
        let k = match b {
            b'(' => TokKind::LParen,
            b')' => TokKind::RParen,
            b'[' => TokKind::LBracket,
            b']' => TokKind::RBracket,
            b',' => TokKind::Comma,
            b';' => TokKind::Semi,
            b':' => TokKind::Colon,
            b'=' => TokKind::Eq,
            b'+' => TokKind::Plus,
            b'-' => TokKind::Minus,
            b'*' => TokKind::Star,
            b'/' => TokKind::Slash,
            b'<' => TokKind::Lt,
            b'>' => TokKind::Gt,
            b'!' => TokKind::Bang,
            other => {
                return Err(VaError::new(
                    t_line,
                    t_col,
                    format!("unexpected character '{}'", other as char),
                ));
            }
        };
        i += 1;
        col += 1;
        out.push(Tok {
            kind: k,
            line: t_line,
            col: t_col,
        });
    }
    out.push(Tok {
        kind: TokKind::Eof,
        line,
        col,
    });
    Ok(out)
}

// ============================================================================
// AST & Parameter Bounds
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaParamBound {
    pub lo: Option<f64>,
    pub lo_inclusive: bool,
    pub hi: Option<f64>,
    pub hi_inclusive: bool,
}

impl VaParamBound {
    pub fn check(&self, val: f64) -> bool {
        if !val.is_finite() {
            return false;
        }
        if let Some(lo) = self.lo {
            if self.lo_inclusive {
                if val < lo {
                    return false;
                }
            } else if val <= lo {
                return false;
            }
        }
        if let Some(hi) = self.hi {
            if self.hi_inclusive {
                if val > hi {
                    return false;
                }
            } else if val >= hi {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaParamSpec {
    pub name: String,
    pub is_integer: bool,
    pub default_value: f64,
    pub bound: Option<VaParamBound>,
    pub line: usize,
    pub col: usize,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
enum VaExpr {
    Num(f64),
    Var(String, usize, usize),
    BranchV(String, Option<String>, usize, usize),
    SysTemp,
    SysVt(Option<Box<VaExpr>>),
    Analysis(String),
    UnaryNeg(Box<VaExpr>),
    BinOp(BinOp, Box<VaExpr>, Box<VaExpr>, usize, usize),
    Call(String, Vec<VaExpr>, usize, usize),
    Ddt(Box<VaExpr>, usize, usize),
    Idt(Box<VaExpr>, Option<Box<VaExpr>>, usize, usize),
    WhiteNoise(Box<VaExpr>, Option<String>, usize, usize),
    FlickerNoise(Box<VaExpr>, Box<VaExpr>, Option<String>, usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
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
enum VaStmt {
    Assign {
        name: String,
        expr: VaExpr,
        line: usize,
        col: usize,
    },
    ContribI {
        node_a: String,
        node_b: Option<String>,
        expr: VaExpr,
        line: usize,
        col: usize,
    },
    ContribV {
        node_a: String,
        node_b: Option<String>,
        expr: VaExpr,
        line: usize,
        col: usize,
    },
    If {
        cond: VaExpr,
        then_body: Vec<VaStmt>,
        else_body: Vec<VaStmt>,
    },
}

struct VaParser {
    toks: Vec<Tok>,
    pos: usize,
}

impl VaParser {
    fn peek(&self) -> &Tok {
        self.toks
            .get(self.pos)
            .unwrap_or_else(|| self.toks.last().unwrap())
    }

    fn advance(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn eat_ident(&mut self, kw: &str) -> bool {
        if let TokKind::Ident(ref s) = self.peek().kind {
            if s == kw {
                self.advance();
                return true;
            }
        }
        false
    }

    fn expect_ident(&mut self) -> Result<(String, usize, usize), VaError> {
        let t = self.advance();
        if let TokKind::Ident(s) = t.kind {
            Ok((s, t.line, t.col))
        } else {
            Err(VaError::new(
                t.line,
                t.col,
                format!("expected identifier, found {:?}", t.kind),
            ))
        }
    }

    fn expect_tok(&mut self, expected: TokKind, desc: &str) -> Result<Tok, VaError> {
        let t = self.advance();
        if t.kind == expected {
            Ok(t)
        } else {
            Err(VaError::new(
                t.line,
                t.col,
                format!("expected {desc}, found {:?}", t.kind),
            ))
        }
    }

    fn parse_top(&mut self) -> Result<ParsedVaModule, VaError> {
        // Skip optional `discipline ... enddiscipline` and `nature ... endnature` blocks
        loop {
            if self.eat_ident("discipline") {
                while !self.eat_ident("enddiscipline") {
                    if self.peek().kind == TokKind::Eof {
                        let t = self.peek();
                        return Err(VaError::new(t.line, t.col, "unterminated discipline block"));
                    }
                    self.advance();
                }
                continue;
            }
            if self.eat_ident("nature") {
                while !self.eat_ident("endnature") {
                    if self.peek().kind == TokKind::Eof {
                        let t = self.peek();
                        return Err(VaError::new(t.line, t.col, "unterminated nature block"));
                    }
                    self.advance();
                }
                continue;
            }
            break;
        }

        if !self.eat_ident("module") {
            let t = self.peek();
            return Err(VaError::new(
                t.line,
                t.col,
                "expected 'module' declaration in Verilog-A source",
            ));
        }
        let (name, _, _) = self.expect_ident()?;
        self.expect_tok(TokKind::LParen, "'('")?;
        let mut ports = Vec::new();
        if self.peek().kind != TokKind::RParen {
            loop {
                let (p, _, _) = self.expect_ident()?;
                ports.push(p);
                if self.peek().kind == TokKind::Comma {
                    self.advance();
                } else {
                    break;
                }
            }
        }
        self.expect_tok(TokKind::RParen, "')'")?;
        self.expect_tok(TokKind::Semi, "';'")?;

        let mut internal_nodes = Vec::new();
        let mut params = Vec::new();
        let mut local_vars = Vec::new();
        let mut analog_stmts = Vec::new();

        while !self.eat_ident("endmodule") {
            if self.peek().kind == TokKind::Eof {
                let t = self.peek();
                return Err(VaError::new(t.line, t.col, "missing 'endmodule'"));
            }
            if self.eat_ident("inout") || self.eat_ident("input") || self.eat_ident("output") {
                // Skip optional discipline name like `electrical`
                let _ = self.eat_ident("electrical");
                loop {
                    let (n, _, _) = self.expect_ident()?;
                    if !ports.contains(&n) {
                        ports.push(n);
                    }
                    if self.peek().kind == TokKind::Comma {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect_tok(TokKind::Semi, "';'")?;
            } else if self.eat_ident("electrical") {
                loop {
                    let (n, _, _) = self.expect_ident()?;
                    if !ports.contains(&n) && !internal_nodes.contains(&n) {
                        internal_nodes.push(n);
                    }
                    if self.peek().kind == TokKind::Comma {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect_tok(TokKind::Semi, "';'")?;
            } else if self.eat_ident("parameter") {
                let is_integer = if self.eat_ident("real") {
                    false
                } else {
                    self.eat_ident("integer")
                };
                let (pname, pline, pcol) = self.expect_ident()?;
                self.expect_tok(TokKind::Eq, "'='")?;
                let def_val = self.parse_const_number()?;
                let bound = if self.eat_ident("from") {
                    Some(self.parse_param_bound()?)
                } else {
                    None
                };
                if let Some(ref b) = bound {
                    if !b.check(def_val) {
                        return Err(VaError::new(
                            pline,
                            pcol,
                            format!("default parameter '{pname}' = {def_val} violates from-bound"),
                        ));
                    }
                }
                self.expect_tok(TokKind::Semi, "';'")?;
                params.push(VaParamSpec {
                    name: pname,
                    is_integer,
                    default_value: def_val,
                    bound,
                    line: pline,
                    col: pcol,
                });
            } else if self.eat_ident("real") || self.eat_ident("integer") {
                loop {
                    let (vname, _, _) = self.expect_ident()?;
                    if !local_vars.contains(&vname) {
                        local_vars.push(vname);
                    }
                    if self.peek().kind == TokKind::Comma {
                        self.advance();
                    } else {
                        break;
                    }
                }
                self.expect_tok(TokKind::Semi, "';'")?;
            } else if self.eat_ident("analog") {
                let mut stmts = self.parse_stmt_or_block()?;
                analog_stmts.append(&mut stmts);
            } else {
                let t = self.peek().clone();
                return Err(VaError::new(
                    t.line,
                    t.col,
                    format!(
                        "unsupported construct '{:?}' inside Verilog-A module",
                        t.kind
                    ),
                ));
            }
        }

        if ports.len() < 2 {
            return Err(VaError::new(
                1,
                1,
                format!("module '{name}' must declare at least 2 electrical ports"),
            ));
        }

        Ok(ParsedVaModule {
            name,
            ports,
            internal_nodes,
            params,
            local_vars,
            analog_stmts,
        })
    }

    fn parse_const_number(&mut self) -> Result<f64, VaError> {
        let neg = if self.peek().kind == TokKind::Minus {
            self.advance();
            true
        } else {
            if self.peek().kind == TokKind::Plus {
                self.advance();
            }
            false
        };
        let t = self.advance();
        match t.kind {
            TokKind::Num(v) => Ok(if neg { -v } else { v }),
            TokKind::Ident(ref s) if s == "inf" => Ok(if neg {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }),
            _ => Err(VaError::new(
                t.line,
                t.col,
                format!("expected numeric constant, found {:?}", t.kind),
            )),
        }
    }

    fn parse_param_bound(&mut self) -> Result<VaParamBound, VaError> {
        let open = self.advance();
        let lo_inclusive = match open.kind {
            TokKind::LBracket => true,
            TokKind::LParen => false,
            _ => {
                return Err(VaError::new(
                    open.line,
                    open.col,
                    "expected '[' or '(' for parameter from-bound",
                ));
            }
        };
        let lo_raw = self.parse_const_number()?;
        let lo = if lo_raw.is_infinite() {
            None
        } else {
            Some(lo_raw)
        };
        self.expect_tok(TokKind::Colon, "':'")?;
        let hi_raw = self.parse_const_number()?;
        let hi = if hi_raw.is_infinite() {
            None
        } else {
            Some(hi_raw)
        };
        let close = self.advance();
        let hi_inclusive = match close.kind {
            TokKind::RBracket => true,
            TokKind::RParen => false,
            _ => {
                return Err(VaError::new(
                    close.line,
                    close.col,
                    "expected ']' or ')' to close parameter from-bound",
                ));
            }
        };
        Ok(VaParamBound {
            lo,
            lo_inclusive,
            hi,
            hi_inclusive,
        })
    }

    fn parse_stmt_or_block(&mut self) -> Result<Vec<VaStmt>, VaError> {
        if self.eat_ident("begin") {
            let mut stmts = Vec::new();
            while !self.eat_ident("end") {
                if self.peek().kind == TokKind::Eof {
                    let t = self.peek();
                    return Err(VaError::new(
                        t.line,
                        t.col,
                        "unterminated 'begin ... end' block",
                    ));
                }
                stmts.extend(self.parse_stmt_or_block()?);
            }
            return Ok(stmts);
        }
        if self.eat_ident("if") {
            self.expect_tok(TokKind::LParen, "'(' after if")?;
            let cond = self.parse_expr()?;
            self.expect_tok(TokKind::RParen, "')' after if condition")?;
            let then_body = self.parse_stmt_or_block()?;
            let else_body = if self.eat_ident("else") {
                self.parse_stmt_or_block()?
            } else {
                Vec::new()
            };
            return Ok(vec![VaStmt::If {
                cond,
                then_body,
                else_body,
            }]);
        }

        // Branch contribution: I(a, b) <+ expr; or V(a, b) <+ expr;
        if let TokKind::Ident(ref s) = self.peek().kind {
            if (s == "I" || s == "V")
                && self.toks.get(self.pos + 1).map(|t| &t.kind) == Some(&TokKind::LParen)
            {
                let is_i = s == "I";
                let t = self.advance();
                self.advance(); // (
                let (na, _, _) = self.expect_ident()?;
                let nb = if self.peek().kind == TokKind::Comma {
                    self.advance();
                    let (b, _, _) = self.expect_ident()?;
                    Some(b)
                } else {
                    None
                };
                self.expect_tok(TokKind::RParen, "')'")?;
                self.expect_tok(TokKind::Contrib, "'<+'")?;
                let expr = self.parse_expr()?;
                self.expect_tok(TokKind::Semi, "';'")?;
                return Ok(vec![if is_i {
                    VaStmt::ContribI {
                        node_a: na,
                        node_b: nb,
                        expr,
                        line: t.line,
                        col: t.col,
                    }
                } else {
                    VaStmt::ContribV {
                        node_a: na,
                        node_b: nb,
                        expr,
                        line: t.line,
                        col: t.col,
                    }
                }]);
            }
        }

        // Variable assignment: x = expr;
        let (name, line, col) = self.expect_ident()?;
        self.expect_tok(TokKind::Eq, "'='")?;
        let expr = self.parse_expr()?;
        self.expect_tok(TokKind::Semi, "';'")?;
        Ok(vec![VaStmt::Assign {
            name,
            expr,
            line,
            col,
        }])
    }

    fn parse_expr(&mut self) -> Result<VaExpr, VaError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<VaExpr, VaError> {
        let mut lhs = self.parse_and()?;
        while self.peek().kind == TokKind::OrOr {
            let t = self.advance();
            let rhs = self.parse_and()?;
            lhs = VaExpr::BinOp(BinOp::Or, Box::new(lhs), Box::new(rhs), t.line, t.col);
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<VaExpr, VaError> {
        let mut lhs = self.parse_cmp()?;
        while self.peek().kind == TokKind::AndAnd {
            let t = self.advance();
            let rhs = self.parse_cmp()?;
            lhs = VaExpr::BinOp(BinOp::And, Box::new(lhs), Box::new(rhs), t.line, t.col);
        }
        Ok(lhs)
    }

    fn parse_cmp(&mut self) -> Result<VaExpr, VaError> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek().kind {
                TokKind::Lt => Some(BinOp::Lt),
                TokKind::Le => Some(BinOp::Le),
                TokKind::Gt => Some(BinOp::Gt),
                TokKind::Ge => Some(BinOp::Ge),
                TokKind::EqEq => Some(BinOp::Eq),
                TokKind::Ne => Some(BinOp::Ne),
                _ => None,
            };
            if let Some(op) = op {
                let t = self.advance();
                let rhs = self.parse_add()?;
                lhs = VaExpr::BinOp(op, Box::new(lhs), Box::new(rhs), t.line, t.col);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<VaExpr, VaError> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek().kind {
                TokKind::Plus => Some(BinOp::Add),
                TokKind::Minus => Some(BinOp::Sub),
                _ => None,
            };
            if let Some(op) = op {
                let t = self.advance();
                let rhs = self.parse_mul()?;
                lhs = VaExpr::BinOp(op, Box::new(lhs), Box::new(rhs), t.line, t.col);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<VaExpr, VaError> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokKind::Star => Some(BinOp::Mul),
                TokKind::Slash => Some(BinOp::Div),
                _ => None,
            };
            if let Some(op) = op {
                let t = self.advance();
                let rhs = self.parse_unary()?;
                lhs = VaExpr::BinOp(op, Box::new(lhs), Box::new(rhs), t.line, t.col);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<VaExpr, VaError> {
        if self.peek().kind == TokKind::Minus {
            self.advance();
            let e = self.parse_unary()?;
            return Ok(VaExpr::UnaryNeg(Box::new(e)));
        }
        if self.peek().kind == TokKind::Plus {
            self.advance();
            return self.parse_unary();
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<VaExpr, VaError> {
        let t = self.advance();
        match t.kind {
            TokKind::Num(v) => Ok(VaExpr::Num(v)),
            TokKind::LParen => {
                let e = self.parse_expr()?;
                self.expect_tok(TokKind::RParen, "')'")?;
                Ok(e)
            }
            TokKind::SysIdent(s) => match s.as_str() {
                "temperature" => Ok(VaExpr::SysTemp),
                "vt" => {
                    if self.peek().kind == TokKind::LParen {
                        self.advance();
                        let arg = if self.peek().kind == TokKind::RParen {
                            None
                        } else {
                            Some(Box::new(self.parse_expr()?))
                        };
                        self.expect_tok(TokKind::RParen, "')'")?;
                        Ok(VaExpr::SysVt(arg))
                    } else {
                        Ok(VaExpr::SysVt(None))
                    }
                }
                other => Err(VaError::new(
                    t.line,
                    t.col,
                    format!("unsupported Verilog-A system function '${other}'"),
                )),
            },
            TokKind::Ident(name) => {
                if self.peek().kind != TokKind::LParen {
                    return Ok(VaExpr::Var(name, t.line, t.col));
                }
                self.advance(); // (
                if name == "V" {
                    let (na, _, _) = self.expect_ident()?;
                    let nb = if self.peek().kind == TokKind::Comma {
                        self.advance();
                        let (b, _, _) = self.expect_ident()?;
                        Some(b)
                    } else {
                        None
                    };
                    self.expect_tok(TokKind::RParen, "')'")?;
                    return Ok(VaExpr::BranchV(na, nb, t.line, t.col));
                }
                if name == "analysis" {
                    let arg = self.advance();
                    let kind = match arg.kind {
                        TokKind::Str(s) => s,
                        _ => {
                            return Err(VaError::new(
                                arg.line,
                                arg.col,
                                "analysis() requires a string literal (\"dc\"|\"ac\"|\"tran\"|\"noise\")",
                            ));
                        }
                    };
                    self.expect_tok(TokKind::RParen, "')'")?;
                    return Ok(VaExpr::Analysis(kind));
                }
                if name == "ddt" {
                    let arg = self.parse_expr()?;
                    self.expect_tok(TokKind::RParen, "')'")?;
                    return Ok(VaExpr::Ddt(Box::new(arg), t.line, t.col));
                }
                if name == "idt" {
                    let arg = self.parse_expr()?;
                    let ic = if self.peek().kind == TokKind::Comma {
                        self.advance();
                        Some(Box::new(self.parse_expr()?))
                    } else {
                        None
                    };
                    self.expect_tok(TokKind::RParen, "')'")?;
                    return Ok(VaExpr::Idt(Box::new(arg), ic, t.line, t.col));
                }
                if name == "white_noise" {
                    let pwr = self.parse_expr()?;
                    let lbl = if self.peek().kind == TokKind::Comma {
                        self.advance();
                        match self.advance().kind {
                            TokKind::Str(s) => Some(s),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    self.expect_tok(TokKind::RParen, "')'")?;
                    return Ok(VaExpr::WhiteNoise(Box::new(pwr), lbl, t.line, t.col));
                }
                if name == "flicker_noise" {
                    let pwr = self.parse_expr()?;
                    self.expect_tok(TokKind::Comma, "',' in flicker_noise")?;
                    let exp = self.parse_expr()?;
                    let lbl = if self.peek().kind == TokKind::Comma {
                        self.advance();
                        match self.advance().kind {
                            TokKind::Str(s) => Some(s),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    self.expect_tok(TokKind::RParen, "')'")?;
                    return Ok(VaExpr::FlickerNoise(
                        Box::new(pwr),
                        Box::new(exp),
                        lbl,
                        t.line,
                        t.col,
                    ));
                }
                let mut args = Vec::new();
                if self.peek().kind != TokKind::RParen {
                    loop {
                        args.push(self.parse_expr()?);
                        if self.peek().kind == TokKind::Comma {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                }
                self.expect_tok(TokKind::RParen, "')'")?;
                Ok(VaExpr::Call(name, args, t.line, t.col))
            }
            other => Err(VaError::new(
                t.line,
                t.col,
                format!("unexpected token {:?} in expression", other),
            )),
        }
    }
}

struct ParsedVaModule {
    name: String,
    ports: Vec<String>,
    internal_nodes: Vec<String>,
    params: Vec<VaParamSpec>,
    local_vars: Vec<String>,
    analog_stmts: Vec<VaStmt>,
}

// ============================================================================
// Compiled SSA Intermediate Graph & Forward-Mode AD Tape
// ============================================================================

#[derive(Debug, Clone)]
enum VaSsaOp {
    Const(f64),
    NodeV(usize),
    Param(String),
    SysTemp,
    SysVt,
    IdtState(usize),
    Neg(usize),
    Add(usize, usize),
    Sub(usize, usize),
    Mul(usize, usize),
    Div(usize, usize),
    LimExp(usize),
    Exp(usize),
    Ln(usize),
    Log10(usize),
    Sqrt(usize),
    Abs(usize),
    Sin(usize),
    Cos(usize),
    Tanh(usize),
    Sinh(usize),
    Cosh(usize),
    Pow(usize, usize),
    Min(usize, usize),
    Max(usize, usize),
    Select {
        cond: usize,
        then_id: usize,
        else_id: usize,
    },
    Cmp(BinOp, usize, usize),
}

#[derive(Debug, Clone)]
struct VaBranchContrib {
    node_a: usize,
    node_b: Option<usize>,
    ssa_id: usize,
    is_charge: bool, // true => Q(x) via ddt(); false => F(x)
}

#[derive(Debug, Clone)]
struct VaNoiseContrib {
    node_a: usize,
    node_b: Option<usize>,
    pwr_ssa: usize,
    flicker_exp_ssa: Option<usize>,
    name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaNoiseSource {
    pub node_a: usize,
    pub node_b: Option<usize>,
    pub name: String,
    pub white_psd_a2_per_hz: f64,
    pub flicker_k: f64,
    pub flicker_exp: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaDeviceStamp {
    pub module_name: String,
    pub node_names: Vec<String>,
    pub f_currents: Vec<f64>,
    pub q_charges: Vec<f64>,
    pub g_jacobian: Vec<Vec<f64>>,
    pub c_jacobian: Vec<Vec<f64>>,
    pub noise_sources: Vec<VaNoiseSource>,
    pub next_idt_state: Vec<f64>,
    pub kcl_f_sum: f64,
    pub kcl_q_sum: f64,
}

#[derive(Debug, Clone)]
pub struct CompiledVaModule {
    pub name: String,
    pub ports: Vec<String>,
    pub internal_nodes: Vec<String>,
    pub all_nodes: Vec<String>,
    pub params: Vec<VaParamSpec>,
    ssa_ops: Vec<VaSsaOp>,
    contribs: Vec<VaBranchContrib>,
    noise_contribs: Vec<VaNoiseContrib>,
    idt_inputs: Vec<usize>,
}

/// Instantiated Verilog-A device attached to a circuit `Netlist` element.
#[derive(Debug, Clone)]
pub struct VaInstance {
    pub module: CompiledVaModule,
    pub port_nodes: Vec<usize>,
    pub params: BTreeMap<String, f64>,
    pub temp_k: f64,
}

impl CompiledVaModule {
    pub fn ssa_op_count(&self) -> usize {
        self.ssa_ops.len()
    }

    pub fn idt_count(&self) -> usize {
        self.idt_inputs.len()
    }

    pub fn default_params(&self) -> BTreeMap<String, f64> {
        self.params
            .iter()
            .map(|p| (p.name.clone(), p.default_value))
            .collect()
    }

    pub fn validate_params(
        &self,
        overrides: &BTreeMap<String, f64>,
    ) -> Result<BTreeMap<String, f64>, VaError> {
        let mut resolved = self.default_params();
        for (k, &v) in overrides {
            let spec = self.params.iter().find(|p| p.name == *k).ok_or_else(|| {
                VaError::new(
                    1,
                    1,
                    format!("unknown parameter '{k}' for module '{}'", self.name),
                )
            })?;
            if !v.is_finite() {
                return Err(VaError::new(
                    spec.line,
                    spec.col,
                    format!("parameter '{k}' must be finite (got {v})"),
                ));
            }
            if let Some(ref b) = spec.bound {
                if !b.check(v) {
                    return Err(VaError::new(
                        spec.line,
                        spec.col,
                        format!("parameter '{k}' = {v} is out of allowed from-bound"),
                    ));
                }
            }
            resolved.insert(k.clone(), if spec.is_integer { v.round() } else { v });
        }
        Ok(resolved)
    }

    /// Evaluate F(x), Q(x), analytical sparse Jacobians G = dF/dx and C = dQ/dx,
    /// and noise contributors using forward-mode AD over the compiled SSA tape.
    pub fn eval_stamp(
        &self,
        node_voltages: &[f64],
        param_overrides: &BTreeMap<String, f64>,
        temp_k: f64,
        analysis: VaAnalysisKind,
        idt_state: &[f64],
        dt_s: f64,
    ) -> Result<VaDeviceStamp, VaError> {
        let n_nodes = self.all_nodes.len();
        if node_voltages.len() < self.ports.len() {
            return Err(VaError::new(
                1,
                1,
                format!(
                    "module '{}' requires {} port voltages, got {}",
                    self.name,
                    self.ports.len(),
                    node_voltages.len()
                ),
            ));
        }
        if !temp_k.is_finite() || temp_k <= 0.0 {
            return Err(VaError::new(
                1,
                1,
                format!("invalid temperature {temp_k} K"),
            ));
        }
        let params = self.validate_params(param_overrides)?;
        let mut v_full = vec![0.0; n_nodes];
        for (i, &v) in node_voltages.iter().take(n_nodes).enumerate() {
            if !v.is_finite() {
                return Err(VaError::new(
                    1,
                    1,
                    format!("non-finite node voltage at port {i}"),
                ));
            }
            v_full[i] = v;
        }
        let vt = K_B * temp_k / Q_E;
        let n_ops = self.ssa_ops.len();
        let mut vals = vec![0.0_f64; n_ops];
        // Forward-mode AD tangent table: tangents[op][node_idx] = d(op)/d(V_node_idx)
        let mut tangents = vec![vec![0.0_f64; n_nodes]; n_ops];

        for (idx, op) in self.ssa_ops.iter().enumerate() {
            match *op {
                VaSsaOp::Const(c) => {
                    vals[idx] = c;
                }
                VaSsaOp::NodeV(ni) => {
                    vals[idx] = v_full[ni];
                    tangents[idx][ni] = 1.0;
                }
                VaSsaOp::Param(ref p) => {
                    if let Some(target) = p.strip_prefix("__analysis_") {
                        vals[idx] = if target == analysis.as_str() {
                            1.0
                        } else {
                            0.0
                        };
                    } else {
                        vals[idx] = *params.get(p).ok_or_else(|| {
                            VaError::new(1, 1, format!("missing parameter '{p}' at eval"))
                        })?;
                    }
                }
                VaSsaOp::SysTemp => vals[idx] = temp_k,
                VaSsaOp::SysVt => vals[idx] = vt,
                VaSsaOp::IdtState(si) => {
                    vals[idx] = idt_state.get(si).copied().unwrap_or(0.0);
                }
                VaSsaOp::Neg(a) => {
                    vals[idx] = -vals[a];
                    for j in 0..n_nodes {
                        tangents[idx][j] = -tangents[a][j];
                    }
                }
                VaSsaOp::Add(a, b) => {
                    vals[idx] = vals[a] + vals[b];
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] + tangents[b][j];
                    }
                }
                VaSsaOp::Sub(a, b) => {
                    vals[idx] = vals[a] - vals[b];
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] - tangents[b][j];
                    }
                }
                VaSsaOp::Mul(a, b) => {
                    let (va, vb) = (vals[a], vals[b]);
                    vals[idx] = va * vb;
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * vb + va * tangents[b][j];
                    }
                }
                VaSsaOp::Div(a, b) => {
                    let (va, vb) = (vals[a], vals[b]);
                    if vb == 0.0 || !vb.is_finite() {
                        return Err(VaError::new(
                            1,
                            1,
                            format!(
                                "division by zero or non-finite denominator in module '{}'",
                                self.name
                            ),
                        ));
                    }
                    vals[idx] = va / vb;
                    let inv_b2 = 1.0 / (vb * vb);
                    for j in 0..n_nodes {
                        tangents[idx][j] = (tangents[a][j] * vb - va * tangents[b][j]) * inv_b2;
                    }
                }
                VaSsaOp::LimExp(a) => {
                    let (v, dv) = limexp_val_deriv(vals[a]);
                    vals[idx] = v;
                    for j in 0..n_nodes {
                        tangents[idx][j] = dv * tangents[a][j];
                    }
                }
                VaSsaOp::Exp(a) => {
                    let (v, dv) = limexp_val_deriv(vals[a]);
                    vals[idx] = v;
                    for j in 0..n_nodes {
                        tangents[idx][j] = dv * tangents[a][j];
                    }
                }
                VaSsaOp::Ln(a) => {
                    let va = vals[a];
                    if va <= 0.0 || !va.is_finite() {
                        return Err(VaError::new(1, 1, format!("ln() domain error (arg={va})")));
                    }
                    vals[idx] = va.ln();
                    let inv = 1.0 / va;
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * inv;
                    }
                }
                VaSsaOp::Log10(a) => {
                    let va = vals[a];
                    if va <= 0.0 || !va.is_finite() {
                        return Err(VaError::new(
                            1,
                            1,
                            format!("log10() domain error (arg={va})"),
                        ));
                    }
                    vals[idx] = va.log10();
                    let inv = 1.0 / (va * std::f64::consts::LN_10);
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * inv;
                    }
                }
                VaSsaOp::Sqrt(a) => {
                    let va = vals[a];
                    if va < 0.0 || !va.is_finite() {
                        return Err(VaError::new(
                            1,
                            1,
                            format!("sqrt() domain error (arg={va})"),
                        ));
                    }
                    let s = va.sqrt();
                    vals[idx] = s;
                    let scale = if s > 1e-18 { 0.5 / s } else { 0.0 };
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * scale;
                    }
                }
                VaSsaOp::Abs(a) => {
                    let va = vals[a];
                    vals[idx] = va.abs();
                    let sgn = if va > 0.0 {
                        1.0
                    } else if va < 0.0 {
                        -1.0
                    } else {
                        0.0
                    };
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * sgn;
                    }
                }
                VaSsaOp::Sin(a) => {
                    let va = vals[a];
                    vals[idx] = va.sin();
                    let c = va.cos();
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * c;
                    }
                }
                VaSsaOp::Cos(a) => {
                    let va = vals[a];
                    vals[idx] = va.cos();
                    let s = -va.sin();
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * s;
                    }
                }
                VaSsaOp::Tanh(a) => {
                    let t = vals[a].tanh();
                    vals[idx] = t;
                    let sech2 = 1.0 - t * t;
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * sech2;
                    }
                }
                VaSsaOp::Sinh(a) => {
                    let va = vals[a].clamp(-LIMEXP_XMAX, LIMEXP_XMAX);
                    vals[idx] = va.sinh();
                    let c = va.cosh();
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * c;
                    }
                }
                VaSsaOp::Cosh(a) => {
                    let va = vals[a].clamp(-LIMEXP_XMAX, LIMEXP_XMAX);
                    vals[idx] = va.cosh();
                    let s = va.sinh();
                    for j in 0..n_nodes {
                        tangents[idx][j] = tangents[a][j] * s;
                    }
                }
                VaSsaOp::Pow(a, b) => {
                    let (va, vb) = (vals[a], vals[b]);
                    let val = va.powf(vb);
                    if !val.is_finite() {
                        return Err(VaError::new(
                            1,
                            1,
                            format!("pow({va}, {vb}) produced non-finite value"),
                        ));
                    }
                    vals[idx] = val;
                    let d_a = if va.abs() > 1e-30 {
                        vb * va.powf(vb - 1.0)
                    } else if (vb - 1.0).abs() < 1e-12 {
                        1.0
                    } else {
                        0.0
                    };
                    let d_b = if va > 0.0 { val * va.ln() } else { 0.0 };
                    for j in 0..n_nodes {
                        tangents[idx][j] = d_a * tangents[a][j] + d_b * tangents[b][j];
                    }
                }
                VaSsaOp::Min(a, b) => {
                    if vals[a] <= vals[b] {
                        vals[idx] = vals[a];
                        tangents[idx] = tangents[a].clone();
                    } else {
                        vals[idx] = vals[b];
                        tangents[idx] = tangents[b].clone();
                    }
                }
                VaSsaOp::Max(a, b) => {
                    if vals[a] >= vals[b] {
                        vals[idx] = vals[a];
                        tangents[idx] = tangents[a].clone();
                    } else {
                        vals[idx] = vals[b];
                        tangents[idx] = tangents[b].clone();
                    }
                }
                VaSsaOp::Cmp(op, a, b) => {
                    let (va, vb) = (vals[a], vals[b]);
                    let res = match op {
                        BinOp::Lt => va < vb,
                        BinOp::Le => va <= vb,
                        BinOp::Gt => va > vb,
                        BinOp::Ge => va >= vb,
                        BinOp::Eq => (va - vb).abs() <= 1e-15,
                        BinOp::Ne => (va - vb).abs() > 1e-15,
                        BinOp::And => va != 0.0 && vb != 0.0,
                        BinOp::Or => va != 0.0 || vb != 0.0,
                        _ => false,
                    };
                    vals[idx] = if res { 1.0 } else { 0.0 };
                }
                VaSsaOp::Select {
                    cond,
                    then_id,
                    else_id,
                } => {
                    let pick = if vals[cond] != 0.0 { then_id } else { else_id };
                    vals[idx] = vals[pick];
                    tangents[idx] = tangents[pick].clone();
                }
            }
            if !vals[idx].is_finite() {
                return Err(VaError::new(
                    1,
                    1,
                    format!(
                        "non-finite SSA value at op #{idx} in module '{}'",
                        self.name
                    ),
                ));
            }
        }

        let mut f_currents = vec![0.0_f64; n_nodes];
        let mut q_charges = vec![0.0_f64; n_nodes];
        let mut g_jacobian = vec![vec![0.0_f64; n_nodes]; n_nodes];
        let mut c_jacobian = vec![vec![0.0_f64; n_nodes]; n_nodes];

        for c in &self.contribs {
            let val = vals[c.ssa_id];
            if !val.is_finite() {
                return Err(VaError::new(
                    1,
                    1,
                    format!("non-finite branch contribution in module '{}'", self.name),
                ));
            }
            let (vec_out, jac_out) = if c.is_charge {
                (&mut q_charges, &mut c_jacobian)
            } else {
                (&mut f_currents, &mut g_jacobian)
            };
            vec_out[c.node_a] += val;
            for j in 0..n_nodes {
                let d = tangents[c.ssa_id][j];
                if !d.is_finite() {
                    return Err(VaError::new(
                        1,
                        1,
                        format!(
                            "non-finite analytical Jacobian derivative in module '{}'",
                            self.name
                        ),
                    ));
                }
                jac_out[c.node_a][j] += d;
            }
            if let Some(nb) = c.node_b {
                vec_out[nb] -= val;
                for j in 0..n_nodes {
                    jac_out[nb][j] -= tangents[c.ssa_id][j];
                }
            }
        }

        let mut noise_sources = Vec::with_capacity(self.noise_contribs.len());
        for nc in &self.noise_contribs {
            let pwr = vals[nc.pwr_ssa].max(0.0);
            if let Some(exp_id) = nc.flicker_exp_ssa {
                noise_sources.push(VaNoiseSource {
                    node_a: nc.node_a,
                    node_b: nc.node_b,
                    name: nc.name.clone(),
                    white_psd_a2_per_hz: 0.0,
                    flicker_k: pwr,
                    flicker_exp: vals[exp_id],
                });
            } else {
                noise_sources.push(VaNoiseSource {
                    node_a: nc.node_a,
                    node_b: nc.node_b,
                    name: nc.name.clone(),
                    white_psd_a2_per_hz: pwr,
                    flicker_k: 0.0,
                    flicker_exp: 0.0,
                });
            }
        }

        let mut next_idt_state = Vec::with_capacity(self.idt_inputs.len());
        for (si, &in_id) in self.idt_inputs.iter().enumerate() {
            let prev = idt_state.get(si).copied().unwrap_or(0.0);
            next_idt_state.push(prev + vals[in_id] * dt_s.max(0.0));
        }

        let kcl_f_sum: f64 = f_currents.iter().sum();
        let kcl_q_sum: f64 = q_charges.iter().sum();

        Ok(VaDeviceStamp {
            module_name: self.name.clone(),
            node_names: self.all_nodes.clone(),
            f_currents,
            q_charges,
            g_jacobian,
            c_jacobian,
            noise_sources,
            next_idt_state,
            kcl_f_sum,
            kcl_q_sum,
        })
    }
}

// ============================================================================
// SSA Lowering from AST
// ============================================================================

struct SsaBuilder {
    all_nodes: Vec<String>,
    param_names: Vec<String>,
    ops: Vec<VaSsaOp>,
    contribs: Vec<VaBranchContrib>,
    noise_contribs: Vec<VaNoiseContrib>,
    idt_inputs: Vec<usize>,
}

impl SsaBuilder {
    fn push(&mut self, op: VaSsaOp) -> usize {
        let id = self.ops.len();
        self.ops.push(op);
        id
    }

    fn resolve_node(&self, name: &str, line: usize, col: usize) -> Result<usize, VaError> {
        self.all_nodes
            .iter()
            .position(|n| n == name)
            .ok_or_else(|| VaError::new(line, col, format!("undeclared electrical node '{name}'")))
    }

    fn lower_stmts(
        &mut self,
        stmts: &[VaStmt],
        env: &mut BTreeMap<String, usize>,
        cond_guard: Option<usize>,
    ) -> Result<(), VaError> {
        for s in stmts {
            match s {
                VaStmt::Assign {
                    name,
                    expr,
                    line,
                    col,
                } => {
                    let val_id = self.lower_expr(expr, env)?;
                    let final_id = if let Some(cg) = cond_guard {
                        let prev = env
                            .get(name)
                            .copied()
                            .unwrap_or_else(|| self.push(VaSsaOp::Const(0.0)));
                        self.push(VaSsaOp::Select {
                            cond: cg,
                            then_id: val_id,
                            else_id: prev,
                        })
                    } else {
                        val_id
                    };
                    let _ = (line, col);
                    env.insert(name.clone(), final_id);
                }
                VaStmt::ContribI {
                    node_a,
                    node_b,
                    expr,
                    line,
                    col,
                } => {
                    let na = self.resolve_node(node_a, *line, *col)?;
                    let nb = match node_b {
                        Some(b) => Some(self.resolve_node(b, *line, *col)?),
                        None => None,
                    };
                    self.lower_contrib_expr(na, nb, expr, env, cond_guard, 1.0)?;
                }
                VaStmt::ContribV {
                    node_a,
                    node_b,
                    expr,
                    line,
                    col,
                } => {
                    // Voltage branch contribution V(a,b) <+ g(I) lowered via stiff conductance G_v = 1e6 S:
                    // I(a,b) <+ G_v * (V(a,b) - expr)
                    let na = self.resolve_node(node_a, *line, *col)?;
                    let nb = match node_b {
                        Some(b) => Some(self.resolve_node(b, *line, *col)?),
                        None => None,
                    };
                    let target = self.lower_expr(expr, env)?;
                    let va = self.push(VaSsaOp::NodeV(na));
                    let vab = if let Some(b_idx) = nb {
                        let vb = self.push(VaSsaOp::NodeV(b_idx));
                        self.push(VaSsaOp::Sub(va, vb))
                    } else {
                        va
                    };
                    let diff = self.push(VaSsaOp::Sub(vab, target));
                    let gv = self.push(VaSsaOp::Const(1e6));
                    let mut i_id = self.push(VaSsaOp::Mul(gv, diff));
                    if let Some(cg) = cond_guard {
                        let zero = self.push(VaSsaOp::Const(0.0));
                        i_id = self.push(VaSsaOp::Select {
                            cond: cg,
                            then_id: i_id,
                            else_id: zero,
                        });
                    }
                    self.contribs.push(VaBranchContrib {
                        node_a: na,
                        node_b: nb,
                        ssa_id: i_id,
                        is_charge: false,
                    });
                }
                VaStmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    let c_id = self.lower_expr(cond, env)?;
                    let then_guard = if let Some(pg) = cond_guard {
                        self.push(VaSsaOp::Cmp(BinOp::And, pg, c_id))
                    } else {
                        c_id
                    };
                    let zero = self.push(VaSsaOp::Const(0.0));
                    let not_c = self.push(VaSsaOp::Cmp(BinOp::Eq, c_id, zero));
                    let else_guard = if let Some(pg) = cond_guard {
                        self.push(VaSsaOp::Cmp(BinOp::And, pg, not_c))
                    } else {
                        not_c
                    };
                    self.lower_stmts(then_body, env, Some(then_guard))?;
                    if !else_body.is_empty() {
                        self.lower_stmts(else_body, env, Some(else_guard))?;
                    }
                }
            }
        }
        Ok(())
    }

    fn lower_contrib_expr(
        &mut self,
        na: usize,
        nb: Option<usize>,
        expr: &VaExpr,
        env: &BTreeMap<String, usize>,
        cond_guard: Option<usize>,
        sign: f64,
    ) -> Result<(), VaError> {
        match expr {
            VaExpr::BinOp(BinOp::Add, lhs, rhs, _, _) => {
                self.lower_contrib_expr(na, nb, lhs, env, cond_guard, sign)?;
                self.lower_contrib_expr(na, nb, rhs, env, cond_guard, sign)?;
                Ok(())
            }
            VaExpr::BinOp(BinOp::Sub, lhs, rhs, _, _) => {
                self.lower_contrib_expr(na, nb, lhs, env, cond_guard, sign)?;
                self.lower_contrib_expr(na, nb, rhs, env, cond_guard, -sign)?;
                Ok(())
            }
            VaExpr::Ddt(inner, _, _) => {
                let mut q_id = self.lower_expr(inner, env)?;
                if sign < 0.0 {
                    q_id = self.push(VaSsaOp::Neg(q_id));
                }
                if let Some(cg) = cond_guard {
                    let zero = self.push(VaSsaOp::Const(0.0));
                    q_id = self.push(VaSsaOp::Select {
                        cond: cg,
                        then_id: q_id,
                        else_id: zero,
                    });
                }
                self.contribs.push(VaBranchContrib {
                    node_a: na,
                    node_b: nb,
                    ssa_id: q_id,
                    is_charge: true,
                });
                Ok(())
            }
            VaExpr::WhiteNoise(pwr, name_opt, _, _) => {
                let p_id = self.lower_expr(pwr, env)?;
                self.noise_contribs.push(VaNoiseContrib {
                    node_a: na,
                    node_b: nb,
                    pwr_ssa: p_id,
                    flicker_exp_ssa: None,
                    name: name_opt.clone().unwrap_or_else(|| "white_noise".into()),
                });
                Ok(())
            }
            VaExpr::FlickerNoise(pwr, exp, name_opt, _, _) => {
                let p_id = self.lower_expr(pwr, env)?;
                let e_id = self.lower_expr(exp, env)?;
                self.noise_contribs.push(VaNoiseContrib {
                    node_a: na,
                    node_b: nb,
                    pwr_ssa: p_id,
                    flicker_exp_ssa: Some(e_id),
                    name: name_opt.clone().unwrap_or_else(|| "flicker_noise".into()),
                });
                Ok(())
            }
            other => {
                let mut f_id = self.lower_expr(other, env)?;
                if sign < 0.0 {
                    f_id = self.push(VaSsaOp::Neg(f_id));
                }
                if let Some(cg) = cond_guard {
                    let zero = self.push(VaSsaOp::Const(0.0));
                    f_id = self.push(VaSsaOp::Select {
                        cond: cg,
                        then_id: f_id,
                        else_id: zero,
                    });
                }
                self.contribs.push(VaBranchContrib {
                    node_a: na,
                    node_b: nb,
                    ssa_id: f_id,
                    is_charge: false,
                });
                Ok(())
            }
        }
    }

    fn lower_expr(
        &mut self,
        expr: &VaExpr,
        env: &BTreeMap<String, usize>,
    ) -> Result<usize, VaError> {
        match expr {
            VaExpr::Num(v) => Ok(self.push(VaSsaOp::Const(*v))),
            VaExpr::Var(name, line, col) => {
                if let Some(&id) = env.get(name) {
                    return Ok(id);
                }
                if self.param_names.contains(name) {
                    return Ok(self.push(VaSsaOp::Param(name.clone())));
                }
                Err(VaError::new(
                    *line,
                    *col,
                    format!("undeclared variable or parameter '{name}'"),
                ))
            }
            VaExpr::BranchV(na, nb, line, col) => {
                let ia = self.resolve_node(na, *line, *col)?;
                let va = self.push(VaSsaOp::NodeV(ia));
                if let Some(b_name) = nb {
                    let ib = self.resolve_node(b_name, *line, *col)?;
                    let vb = self.push(VaSsaOp::NodeV(ib));
                    Ok(self.push(VaSsaOp::Sub(va, vb)))
                } else {
                    Ok(va)
                }
            }
            VaExpr::SysTemp => Ok(self.push(VaSsaOp::SysTemp)),
            VaExpr::SysVt(None) => Ok(self.push(VaSsaOp::SysVt)),
            VaExpr::SysVt(Some(t_expr)) => {
                let tid = self.lower_expr(t_expr, env)?;
                let kq = self.push(VaSsaOp::Const(K_B / Q_E));
                Ok(self.push(VaSsaOp::Mul(kq, tid)))
            }
            VaExpr::Analysis(kind) => Ok(self.push(VaSsaOp::Param(format!("__analysis_{kind}")))),
            VaExpr::UnaryNeg(inner) => {
                let a = self.lower_expr(inner, env)?;
                Ok(self.push(VaSsaOp::Neg(a)))
            }
            VaExpr::BinOp(op, lhs, rhs, _, _) => {
                let a = self.lower_expr(lhs, env)?;
                let b = self.lower_expr(rhs, env)?;
                let ssa = match op {
                    BinOp::Add => VaSsaOp::Add(a, b),
                    BinOp::Sub => VaSsaOp::Sub(a, b),
                    BinOp::Mul => VaSsaOp::Mul(a, b),
                    BinOp::Div => VaSsaOp::Div(a, b),
                    other => VaSsaOp::Cmp(*other, a, b),
                };
                Ok(self.push(ssa))
            }
            VaExpr::Idt(inner, _ic, _, _) => {
                let in_id = self.lower_expr(inner, env)?;
                let state_idx = self.idt_inputs.len();
                self.idt_inputs.push(in_id);
                Ok(self.push(VaSsaOp::IdtState(state_idx)))
            }
            VaExpr::Ddt(_, line, col) => Err(VaError::new(
                *line,
                *col,
                "ddt() must appear directly in a branch contribution I(a,b) <+ ... + ddt(Q)",
            )),
            VaExpr::WhiteNoise(_, _, line, col) | VaExpr::FlickerNoise(_, _, _, line, col) => {
                Err(VaError::new(
                    *line,
                    *col,
                    "white_noise()/flicker_noise() must appear directly in a branch contribution",
                ))
            }
            VaExpr::Call(name, args, line, col) => {
                let ids: Result<Vec<usize>, VaError> =
                    args.iter().map(|a| self.lower_expr(a, env)).collect();
                let ids = ids?;
                match (name.as_str(), ids.as_slice()) {
                    ("limexp", [a]) => Ok(self.push(VaSsaOp::LimExp(*a))),
                    ("exp", [a]) => Ok(self.push(VaSsaOp::Exp(*a))),
                    ("ln" | "log", [a]) => Ok(self.push(VaSsaOp::Ln(*a))),
                    ("log10", [a]) => Ok(self.push(VaSsaOp::Log10(*a))),
                    ("sqrt", [a]) => Ok(self.push(VaSsaOp::Sqrt(*a))),
                    ("abs", [a]) => Ok(self.push(VaSsaOp::Abs(*a))),
                    ("sin", [a]) => Ok(self.push(VaSsaOp::Sin(*a))),
                    ("cos", [a]) => Ok(self.push(VaSsaOp::Cos(*a))),
                    ("tanh", [a]) => Ok(self.push(VaSsaOp::Tanh(*a))),
                    ("sinh", [a]) => Ok(self.push(VaSsaOp::Sinh(*a))),
                    ("cosh", [a]) => Ok(self.push(VaSsaOp::Cosh(*a))),
                    ("pow", [a, b]) => Ok(self.push(VaSsaOp::Pow(*a, *b))),
                    ("min", [a, b]) => Ok(self.push(VaSsaOp::Min(*a, *b))),
                    ("max", [a, b]) => Ok(self.push(VaSsaOp::Max(*a, *b))),
                    ("hypot", [a, b]) => {
                        let a2 = self.push(VaSsaOp::Mul(*a, *a));
                        let b2 = self.push(VaSsaOp::Mul(*b, *b));
                        let sum = self.push(VaSsaOp::Add(a2, b2));
                        Ok(self.push(VaSsaOp::Sqrt(sum)))
                    }
                    _ => Err(VaError::new(
                        *line,
                        *col,
                        format!(
                            "unsupported function '{name}' with {} argument(s)",
                            ids.len()
                        ),
                    )),
                }
            }
        }
    }
}

/// Compile IEEE/Accellera Verilog-A source into an executable SSA + Analytical-Jacobian module.
pub fn compile_veriloga(source: &str) -> Result<CompiledVaModule, VaError> {
    if source.trim().is_empty() {
        return Err(VaError::new(1, 1, "empty Verilog-A source"));
    }
    let toks = tokenize_va(source)?;
    let mut parser = VaParser { toks, pos: 0 };
    let parsed = parser.parse_top()?;

    let mut all_nodes = parsed.ports.clone();
    for n in &parsed.internal_nodes {
        all_nodes.push(n.clone());
    }
    let param_names: Vec<String> = parsed.params.iter().map(|p| p.name.clone()).collect();

    let mut builder = SsaBuilder {
        all_nodes: all_nodes.clone(),
        param_names,
        ops: Vec::new(),
        contribs: Vec::new(),
        noise_contribs: Vec::new(),
        idt_inputs: Vec::new(),
    };
    let mut env = BTreeMap::new();
    for v in &parsed.local_vars {
        let zero = builder.push(VaSsaOp::Const(0.0));
        env.insert(v.clone(), zero);
    }
    builder.lower_stmts(&parsed.analog_stmts, &mut env, None)?;

    Ok(CompiledVaModule {
        name: parsed.name,
        ports: parsed.ports,
        internal_nodes: parsed.internal_nodes,
        all_nodes,
        params: parsed.params,
        ssa_ops: builder.ops,
        contribs: builder.contribs,
        noise_contribs: builder.noise_contribs,
        idt_inputs: builder.idt_inputs,
    })
}

// ============================================================================
// High-Level Compile + Verify + DC/AC/TRAN/NOISE Runner (IPC / CLI / Studio)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaSimRequest {
    pub source: String,
    #[serde(default)]
    pub params: BTreeMap<String, f64>,
    #[serde(default = "default_va_temp_k")]
    pub temp_k: f64,
    #[serde(default = "default_va_v_start")]
    pub v_start: f64,
    #[serde(default = "default_va_v_stop")]
    pub v_stop: f64,
    #[serde(default = "default_va_points")]
    pub points: usize,
    #[serde(default)]
    pub fixed_port_voltages: Vec<f64>,
    #[serde(default = "default_va_ac_freq")]
    pub ac_freq_hz: f64,
}

fn default_va_temp_k() -> f64 {
    VA_DEFAULT_TEMP_K
}
fn default_va_v_start() -> f64 {
    0.0
}
fn default_va_v_stop() -> f64 {
    1.0
}
fn default_va_points() -> usize {
    21
}
fn default_va_ac_freq() -> f64 {
    1.0e6
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaDcPoint {
    pub v_sweep_v: f64,
    pub i_port0_a: f64,
    pub g_00_s: f64,
    pub c_00_f: f64,
    pub kcl_f_sum: f64,
    pub kcl_q_sum: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaSimReport {
    pub module_name: String,
    pub ports: Vec<String>,
    pub internal_nodes: Vec<String>,
    pub ssa_op_count: usize,
    pub max_jacobian_fd_rel_err: f64,
    pub max_kcl_residual: f64,
    pub ac_y00_re_s: f64,
    pub ac_y00_im_s: f64,
    pub noise_psd_at_ac_freq_a2_per_hz: f64,
    pub dc_sweep: Vec<VaDcPoint>,
}

/// Compile an arbitrary Verilog-A module, verify analytical AD Jacobians against central
/// finite differences (`< 1e-8` on smooth points), verify KCL conservation, and run DC/AC/NOISE.
pub fn run_va_compile_and_sim(req: &VaSimRequest) -> Result<VaSimReport, String> {
    let module = compile_veriloga(&req.source).map_err(|e| e.to_string())?;
    let pts = req.points.clamp(2, 200);
    let mut dc_sweep = Vec::with_capacity(pts);
    let mut max_kcl = 0.0_f64;

    for k in 0..pts {
        let frac = (k as f64) / ((pts - 1) as f64);
        let v_sw = req.v_start + frac * (req.v_stop - req.v_start);
        let mut v_ports = vec![0.0_f64; module.all_nodes.len()];
        for (i, &fv) in req.fixed_port_voltages.iter().enumerate() {
            if i < v_ports.len() {
                v_ports[i] = fv;
            }
        }
        v_ports[0] = v_sw;
        let st = module
            .eval_stamp(
                &v_ports,
                &req.params,
                req.temp_k,
                VaAnalysisKind::Dc,
                &[],
                0.0,
            )
            .map_err(|e| e.to_string())?;
        max_kcl = max_kcl.max(st.kcl_f_sum.abs()).max(st.kcl_q_sum.abs());
        dc_sweep.push(VaDcPoint {
            v_sweep_v: v_sw,
            i_port0_a: st.f_currents[0],
            g_00_s: st.g_jacobian[0][0],
            c_00_f: st.c_jacobian[0][0],
            kcl_f_sum: st.kcl_f_sum,
            kcl_q_sum: st.kcl_q_sum,
        });
    }

    // Verify AD Jacobian against central finite differences at midpoint
    let v_mid = 0.5 * (req.v_start + req.v_stop);
    let mut v_op = vec![0.0_f64; module.all_nodes.len()];
    for (i, &fv) in req.fixed_port_voltages.iter().enumerate() {
        if i < v_op.len() {
            v_op[i] = fv;
        }
    }
    v_op[0] = v_mid;
    let st_op = module
        .eval_stamp(&v_op, &req.params, req.temp_k, VaAnalysisKind::Ac, &[], 0.0)
        .map_err(|e| e.to_string())?;
    let h = 1e-6;
    let g_scale = st_op
        .g_jacobian
        .iter()
        .flatten()
        .fold(0.0_f64, |acc, &v| acc.max(v.abs()))
        .max(1e-9);
    let c_scale = st_op
        .c_jacobian
        .iter()
        .flatten()
        .fold(0.0_f64, |acc, &v| acc.max(v.abs()))
        .max(1e-15);
    let mut max_fd_err = 0.0_f64;
    for j in 0..module.all_nodes.len() {
        let mut vp = v_op.clone();
        let mut vm = v_op.clone();
        vp[j] += h;
        vm[j] -= h;
        let sp = module
            .eval_stamp(&vp, &req.params, req.temp_k, VaAnalysisKind::Ac, &[], 0.0)
            .map_err(|e| e.to_string())?;
        let sm = module
            .eval_stamp(&vm, &req.params, req.temp_k, VaAnalysisKind::Ac, &[], 0.0)
            .map_err(|e| e.to_string())?;
        for i in 0..module.all_nodes.len() {
            let fd_g = (sp.f_currents[i] - sm.f_currents[i]) / (2.0 * h);
            let ad_g = st_op.g_jacobian[i][j];
            let err_g = (ad_g - fd_g).abs() / g_scale;
            max_fd_err = max_fd_err.max(err_g);

            let fd_c = (sp.q_charges[i] - sm.q_charges[i]) / (2.0 * h);
            let ad_c = st_op.c_jacobian[i][j];
            let err_c = (ad_c - fd_c).abs() / c_scale;
            max_fd_err = max_fd_err.max(err_c);
        }
    }

    let omega = 2.0 * std::f64::consts::PI * req.ac_freq_hz.max(1.0);
    let ac_y00_re_s = st_op.g_jacobian[0][0];
    let ac_y00_im_s = omega * st_op.c_jacobian[0][0];
    let noise_psd: f64 = st_op
        .noise_sources
        .iter()
        .map(|ns| {
            ns.white_psd_a2_per_hz
                + if ns.flicker_k > 0.0 {
                    ns.flicker_k / req.ac_freq_hz.max(1.0).powf(ns.flicker_exp)
                } else {
                    0.0
                }
        })
        .sum();

    Ok(VaSimReport {
        module_name: module.name,
        ports: module.ports,
        internal_nodes: module.internal_nodes,
        ssa_op_count: module.ssa_ops.len(),
        max_jacobian_fd_rel_err: max_fd_err,
        max_kcl_residual: max_kcl,
        ac_y00_re_s,
        ac_y00_im_s,
        noise_psd_at_ac_freq_a2_per_hz: noise_psd,
        dc_sweep,
    })
}

/// Canonical Verilog-A compact-model reference sources for tests & Component Invention Studio.
pub const VA_PRESET_RESISTOR: &str = r#"
discipline electrical;
  potential Voltage;
  flow Current;
enddiscipline

module va_resistor(p, n);
  inout p, n;
  electrical p, n;
  parameter real R = 1000.0 from (0.0:inf);
  analog begin
    I(p, n) <+ V(p, n) / R;
    I(p, n) <+ white_noise(4.0 * 1.380649e-23 * $temperature / R, "thermal");
  end
endmodule
"#;

pub const VA_PRESET_SHOCKLEY_DIODE: &str = r#"
module va_shockley_diode(a, k);
  inout a, k;
  electrical a, k;
  parameter real Is = 1e-14 from (0.0:inf);
  parameter real N = 1.0 from [0.5:4.0];
  parameter real Cjo = 1e-12 from [0.0:inf);
  parameter real Tt = 1e-10 from [0.0:inf);
  real vd, id, qd;
  analog begin
    vd = V(a, k);
    id = Is * (limexp(vd / (N * $vt)) - 1.0);
    qd = Cjo * vd + Tt * id;
    I(a, k) <+ id + ddt(qd);
    I(a, k) <+ white_noise(2.0 * 1.602176634e-19 * abs(id), "shot");
  end
endmodule
"#;

pub const VA_PRESET_TUNNEL_DIODE: &str = r#"
module va_tunnel_diode(a, k);
  inout a, k;
  electrical a, k;
  parameter real Ip = 1e-3 from (0.0:inf);
  parameter real Vp = 0.1 from (0.0:1.0];
  parameter real Is = 1e-12 from (0.0:inf);
  parameter real Cj = 0.5e-12 from [0.0:inf);
  real v, i_tun, i_diff;
  analog begin
    v = V(a, k);
    i_tun = Ip * (v / Vp) * limexp(1.0 - v / Vp);
    i_diff = Is * (limexp(v / (1.5 * $vt)) - 1.0);
    I(a, k) <+ i_tun + i_diff + ddt(Cj * v);
  end
endmodule
"#;

pub const VA_PRESET_EKV_MOSFET: &str = r#"
module va_ekv_mosfet(d, g, s);
  inout d, g, s;
  electrical d, g, s;
  parameter real Ispec = 1e-6 from (0.0:inf);
  parameter real Vto = 0.45 from [0.0:2.0];
  parameter real N = 1.3 from [1.0:3.0];
  parameter real Cgs = 2e-15 from [0.0:inf);
  parameter real Cgd = 1e-15 from [0.0:inf);
  real vp, xf, xr, i_f, i_r, ids;
  analog begin
    vp = (V(g, s) - Vto) / N;
    xf = ln(1.0 + limexp(vp / (2.0 * $vt)));
    xr = ln(1.0 + limexp((vp - V(d, s)) / (2.0 * $vt)));
    i_f = xf * xf;
    i_r = xr * xr;
    ids = Ispec * (i_f - i_r);
    I(d, s) <+ ids;
    I(g, s) <+ ddt(Cgs * V(g, s));
    I(g, d) <+ ddt(Cgd * V(g, d));
    I(d, s) <+ flicker_noise(1e-24 * abs(ids), 1.0, "flicker");
  end
endmodule
"#;
/// Single transient sample produced by Backward-Euler Newton-Raphson on a 2-terminal
/// Verilog-A device (`I_dev = F(v) + dQ(v)/dt`) in series with a voltage step & resistor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaTranSample {
    pub time_s: f64,
    pub v_dev_v: f64,
    pub i_dev_a: f64,
    pub q_dev_c: f64,
}

/// Integrate `F(v) + dQ(v)/dt + (v - v_src) / r_series = 0` via Backward-Euler Newton-Raphson
/// using the compiled module's exact analytical `G(v) + C(v)/dt` Jacobian.
#[allow(clippy::too_many_arguments)]
pub fn run_va_transient_series_r(
    module: &CompiledVaModule,
    params: &BTreeMap<String, f64>,
    temp_k: f64,
    v_src_v: f64,
    r_series_ohm: f64,
    v_init_v: f64,
    dt_s: f64,
    steps: usize,
) -> Result<Vec<VaTranSample>, VaError> {
    if !r_series_ohm.is_finite() || r_series_ohm <= 0.0 || !dt_s.is_finite() || dt_s <= 0.0 {
        return Err(VaError::new(
            1,
            1,
            "transient series R and dt must be finite and > 0",
        ));
    }
    let g_src = 1.0 / r_series_ohm;
    let mut v_cur = v_init_v;
    let mut idt_state = vec![0.0_f64; module.idt_count()];
    let st0 = module.eval_stamp(
        &[v_cur, 0.0],
        params,
        temp_k,
        VaAnalysisKind::Tran,
        &idt_state,
        0.0,
    )?;
    let mut q_prev = st0.q_charges[0];
    let mut out = Vec::with_capacity(steps + 1);
    out.push(VaTranSample {
        time_s: 0.0,
        v_dev_v: v_cur,
        i_dev_a: st0.f_currents[0],
        q_dev_c: q_prev,
    });

    for step in 1..=steps {
        let mut v_try = v_cur;
        for _iter in 0..40 {
            let st = module.eval_stamp(
                &[v_try, 0.0],
                params,
                temp_k,
                VaAnalysisKind::Tran,
                &idt_state,
                dt_s,
            )?;
            let res =
                st.f_currents[0] + (st.q_charges[0] - q_prev) / dt_s + (v_try - v_src_v) * g_src;
            if res.abs() < 1e-13 {
                break;
            }
            let jac = st.g_jacobian[0][0] + st.c_jacobian[0][0] / dt_s + g_src;
            if !jac.is_finite() || jac.abs() < 1e-18 {
                return Err(VaError::new(
                    1,
                    1,
                    "singular transient Jacobian in Verilog-A solver",
                ));
            }
            let dv = (res / jac).clamp(-0.25, 0.25);
            v_try -= dv;
            if dv.abs() < 1e-12 {
                break;
            }
        }
        let st_done = module.eval_stamp(
            &[v_try, 0.0],
            params,
            temp_k,
            VaAnalysisKind::Tran,
            &idt_state,
            dt_s,
        )?;
        let i_tot = st_done.f_currents[0] + (st_done.q_charges[0] - q_prev) / dt_s;
        v_cur = v_try;
        q_prev = st_done.q_charges[0];
        idt_state = st_done.next_idt_state;
        out.push(VaTranSample {
            time_s: (step as f64) * dt_s,
            v_dev_v: v_cur,
            i_dev_a: i_tot,
            q_dev_c: q_prev,
        });
    }
    Ok(out)
}
