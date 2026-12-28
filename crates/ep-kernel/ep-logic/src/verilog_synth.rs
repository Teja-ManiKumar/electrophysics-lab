//! v10.0 Track 2 — Pure-Rust Synthesizable Verilog-2005 RTL Parser & Gate-Level Elaborator.
//! Parses user-written `module ... endmodule` Verilog (`input`, `output`, `wire`, `reg`,
//! `localparam`/`parameter`, `assign`, `always @(posedge clk)`) and elaborates directly into
//! an `ep_logic::LogicDiagram` for event-driven simulation, STA, dynamic timing, and VCD export.

use crate::components::{BlockParams, ComponentKind};
use crate::engine::{Block, LogicDiagram, PortRef, Wire};
use crate::radix::Radix;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerilogSynthError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for VerilogSynthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line > 0 {
            write!(
                f,
                "Verilog synthesis error on line {}: {}",
                self.line, self.message
            )
        } else {
            write!(f, "Verilog synthesis error: {}", self.message)
        }
    }
}

impl std::error::Error for VerilogSynthError {}

#[derive(Debug, Clone)]
pub struct VerilogSynthOptions {
    pub clock_period_ps: u64,
    pub gate_delay_ps: u64,
    pub t_setup_ps: u64,
    pub t_hold_ps: u64,
    pub tco_ps: u64,
    /// Optional fixed constant overrides for primary inputs (e.g. for deterministic unit tests).
    pub input_overrides: BTreeMap<String, u64>,
}

impl Default for VerilogSynthOptions {
    fn default() -> Self {
        Self {
            clock_period_ps: 120,
            gate_delay_ps: 20,
            t_setup_ps: 10,
            t_hold_ps: 5,
            tco_ps: 10,
            input_overrides: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SynthSummary {
    pub module_name: String,
    pub input_count: usize,
    pub output_count: usize,
    pub gate_count: usize,
    pub dff_count: usize,
    pub block_count: usize,
    pub wire_count: usize,
}

#[derive(Debug, Clone)]
pub struct SynthesizedRtl {
    pub module_name: String,
    pub diagram: LogicDiagram,
    pub summary: SynthSummary,
}

// ---------------------------------------------------------------------------
// Lexer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Ident(String),
    Number { width: Option<usize>, val: u64 },
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Semi,
    Colon,
    Question,
    At,
    Eq,       // =
    EqEq,     // ==
    BangEq,   // !=
    Le,       // <=
    Amp,      // &
    AmpAmp,   // &&
    Pipe,     // |
    PipePipe, // ||
    Caret,    // ^
    Xnor,     // ~^ or ^~
    Tilde,    // ~
    Bang,     // !
    Plus,     // +
    Minus,    // -
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokKind,
    line: usize,
}

fn parse_verilog_literal(raw: &str, line: usize) -> Result<TokKind, VerilogSynthError> {
    let clean = raw.replace('_', "");
    if let Some((w_str, rest)) = clean.split_once('\'') {
        let width = if w_str.is_empty() {
            None
        } else {
            let w = w_str.parse::<usize>().map_err(|_| VerilogSynthError {
                line,
                message: format!("invalid literal width '{w_str}' in '{raw}'"),
            })?;
            if w == 0 || w > 32 {
                return Err(VerilogSynthError {
                    line,
                    message: format!("bit width {w} out of supported range 1..=32"),
                });
            }
            Some(w)
        };
        let mut chars = rest.chars();
        let base_ch = chars.next().ok_or_else(|| VerilogSynthError {
            line,
            message: format!("missing radix specifier in literal '{raw}'"),
        })?;
        let digits: String = chars.collect();
        let radix = match base_ch.to_ascii_lowercase() {
            'b' => 2,
            'o' => 8,
            'd' => 10,
            'h' => 16,
            _ => {
                return Err(VerilogSynthError {
                    line,
                    message: format!("unsupported Verilog base '{base_ch}' in '{raw}'"),
                });
            }
        };
        let val = u64::from_str_radix(&digits, radix).map_err(|_| VerilogSynthError {
            line,
            message: format!("invalid base-{radix} digits '{digits}' in '{raw}'"),
        })?;
        Ok(TokKind::Number { width, val })
    } else {
        let val = clean.parse::<u64>().map_err(|_| VerilogSynthError {
            line,
            message: format!("invalid integer literal '{raw}'"),
        })?;
        Ok(TokKind::Number { width: None, val })
    }
}

fn lex(source: &str) -> Result<Vec<Token>, VerilogSynthError> {
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut toks = Vec::new();

    while i < n {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Compiler directives (`timescale, `default_nettype, etc.) -> skip line
        if b == b'`' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Single-line comment
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < n {
                if bytes[i] == b'\n' {
                    line += 1;
                }
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(VerilogSynthError {
                    line,
                    message: "unterminated block comment '/*'".into(),
                });
            }
            continue;
        }

        // Two-character operators
        if i + 1 < n {
            let two = [b, bytes[i + 1]];
            let kind = match &two {
                b"==" => Some(TokKind::EqEq),
                b"!=" => Some(TokKind::BangEq),
                b"<=" => Some(TokKind::Le),
                b"&&" => Some(TokKind::AmpAmp),
                b"||" => Some(TokKind::PipePipe),
                b"~^" | b"^~" => Some(TokKind::Xnor),
                _ => None,
            };
            if let Some(k) = kind {
                toks.push(Token { kind: k, line });
                i += 2;
                continue;
            }
        }

        // Single-character punctuation/operators
        let single = match b {
            b'(' => Some(TokKind::LParen),
            b')' => Some(TokKind::RParen),
            b'[' => Some(TokKind::LBracket),
            b']' => Some(TokKind::RBracket),
            b'{' => Some(TokKind::LBrace),
            b'}' => Some(TokKind::RBrace),
            b',' => Some(TokKind::Comma),
            b';' => Some(TokKind::Semi),
            b':' => Some(TokKind::Colon),
            b'?' => Some(TokKind::Question),
            b'@' => Some(TokKind::At),
            b'=' => Some(TokKind::Eq),
            b'&' => Some(TokKind::Amp),
            b'|' => Some(TokKind::Pipe),
            b'^' => Some(TokKind::Caret),
            b'~' => Some(TokKind::Tilde),
            b'!' => Some(TokKind::Bang),
            b'+' => Some(TokKind::Plus),
            b'-' => Some(TokKind::Minus),
            _ => None,
        };
        if let Some(k) = single {
            toks.push(Token { kind: k, line });
            i += 1;
            continue;
        }

        // Numbers (including sized Verilog literals like 4'b1010 or 'b1)
        if b.is_ascii_digit() || b == b'\'' {
            let start = i;
            while i < n
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'\'')
            {
                i += 1;
            }
            let raw = std::str::from_utf8(&bytes[start..i]).unwrap_or("");
            toks.push(Token {
                kind: parse_verilog_literal(raw, line)?,
                line,
            });
            continue;
        }

        // Identifiers / Keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < n
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            let ident = std::str::from_utf8(&bytes[start..i])
                .unwrap_or("")
                .to_string();
            toks.push(Token {
                kind: TokKind::Ident(ident),
                line,
            });
            continue;
        }

        return Err(VerilogSynthError {
            line,
            message: format!("unexpected character '{}'", b as char),
        });
    }

    Ok(toks)
}

// ---------------------------------------------------------------------------
// AST
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PortDir {
    Input,
    Output,
    Internal,
}

#[derive(Debug, Clone)]
struct SignalDecl {
    name: String,
    dir: PortDir,
    is_reg: bool,
    msb: usize,
    lsb: usize,
}

impl SignalDecl {
    fn width(&self) -> usize {
        self.msb.abs_diff(self.lsb) + 1
    }
}

#[derive(Debug, Clone)]
enum Expr {
    Num {
        width: Option<usize>,
        val: u64,
    },
    Ident(String),
    BitSelect {
        name: String,
        idx: usize,
    },
    PartSelect {
        name: String,
        msb: usize,
        lsb: usize,
    },
    Concat(Vec<Expr>),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_e: Box<Expr>,
        else_e: Box<Expr>,
    },
}

#[derive(Debug, Clone, Copy)]
enum UnaryOp {
    BitNot,
    LogNot,
    RedAnd,
    RedOr,
    RedXor,
}

#[derive(Debug, Clone, Copy)]
enum BinOp {
    BitAnd,
    BitOr,
    BitXor,
    BitXnor,
    LogAnd,
    LogOr,
    Eq,
    Neq,
    Add,
    Sub,
}

#[derive(Debug, Clone)]
struct AssignStmt {
    lhs: String,
    bit_idx: Option<usize>,
    rhs: Expr,
    line: usize,
}

#[derive(Debug, Clone)]
enum SeqStmt {
    Block(Vec<SeqStmt>),
    Assign {
        lhs: String,
        bit_idx: Option<usize>,
        rhs: Expr,
        line: usize,
    },
    If {
        cond: Expr,
        then_s: Box<SeqStmt>,
        else_s: Option<Box<SeqStmt>>,
    },
}

#[derive(Debug, Clone)]
struct AlwaysBlock {
    clk_name: String,
    body: SeqStmt,
    line: usize,
}

struct ParsedModule {
    name: String,
    signals: Vec<SignalDecl>,
    sig_index: HashMap<String, usize>,
    params: HashMap<String, u64>,
    assigns: Vec<AssignStmt>,
    always_blocks: Vec<AlwaysBlock>,
}

impl ParsedModule {
    fn upsert_signal(&mut self, name: &str, dir: PortDir, is_reg: bool, msb: usize, lsb: usize) {
        if let Some(&idx) = self.sig_index.get(name) {
            let s = &mut self.signals[idx];
            if dir != PortDir::Internal {
                s.dir = dir;
            }
            if is_reg {
                s.is_reg = true;
            }
            if msb != 0 || lsb != 0 {
                s.msb = msb;
                s.lsb = lsb;
            }
        } else {
            let idx = self.signals.len();
            self.signals.push(SignalDecl {
                name: name.to_string(),
                dir,
                is_reg,
                msb,
                lsb,
            });
            self.sig_index.insert(name.to_string(), idx);
        }
    }
}

// ---------------------------------------------------------------------------
// Recursive-Descent Parser
// ---------------------------------------------------------------------------

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    params: HashMap<String, u64>,
}

impl Parser {
    fn new(toks: Vec<Token>) -> Self {
        Self {
            toks,
            pos: 0,
            params: HashMap::new(),
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.toks.get(self.pos)
    }

    fn line(&self) -> usize {
        self.peek()
            .map(|t| t.line)
            .or_else(|| self.toks.last().map(|t| t.line))
            .unwrap_or(1)
    }

    fn next(&mut self) -> Result<Token, VerilogSynthError> {
        if self.pos < self.toks.len() {
            let t = self.toks[self.pos].clone();
            self.pos += 1;
            Ok(t)
        } else {
            Err(VerilogSynthError {
                line: self.line(),
                message: "unexpected end of Verilog source".into(),
            })
        }
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek().map(|t| &t.kind), Some(TokKind::Ident(s)) if s == kw)
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_kw(&mut self, kw: &str) -> Result<(), VerilogSynthError> {
        if self.eat_kw(kw) {
            Ok(())
        } else {
            Err(VerilogSynthError {
                line: self.line(),
                message: format!("expected keyword '{kw}'"),
            })
        }
    }

    fn eat_kind(&mut self, kind: &TokKind) -> bool {
        if self.peek().map(|t| &t.kind) == Some(kind) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_kind(&mut self, kind: &TokKind, desc: &str) -> Result<(), VerilogSynthError> {
        if self.eat_kind(kind) {
            Ok(())
        } else {
            Err(VerilogSynthError {
                line: self.line(),
                message: format!("expected '{desc}'"),
            })
        }
    }

    fn expect_ident(&mut self) -> Result<String, VerilogSynthError> {
        let t = self.next()?;
        match t.kind {
            TokKind::Ident(s) => Ok(s),
            _ => Err(VerilogSynthError {
                line: t.line,
                message: "expected identifier".into(),
            }),
        }
    }

    fn parse_const_usize(&mut self) -> Result<usize, VerilogSynthError> {
        let t = self.next()?;
        match t.kind {
            TokKind::Number { val, .. } => Ok(val as usize),
            TokKind::Ident(name) => {
                self.params
                    .get(&name)
                    .map(|&v| v as usize)
                    .ok_or_else(|| VerilogSynthError {
                        line: t.line,
                        message: format!("expected constant integer or parameter, got '{name}'"),
                    })
            }
            _ => Err(VerilogSynthError {
                line: t.line,
                message: "expected constant integer".into(),
            }),
        }
    }

    fn parse_opt_range(&mut self) -> Result<(usize, usize), VerilogSynthError> {
        if self.eat_kind(&TokKind::LBracket) {
            let msb = self.parse_const_usize()?;
            self.expect_kind(&TokKind::Colon, ":")?;
            let lsb = self.parse_const_usize()?;
            self.expect_kind(&TokKind::RBracket, "]")?;
            if msb.abs_diff(lsb) + 1 > 16 {
                return Err(VerilogSynthError {
                    line: self.line(),
                    message: format!(
                        "vector width [{msb}:{lsb}] exceeds supported limit (16 bits)"
                    ),
                });
            }
            Ok((msb, lsb))
        } else {
            Ok((0, 0))
        }
    }

    fn parse_module(&mut self) -> Result<ParsedModule, VerilogSynthError> {
        self.expect_kw("module")?;
        let name = self.expect_ident()?;
        let mut module = ParsedModule {
            name,
            signals: Vec::new(),
            sig_index: HashMap::new(),
            params: HashMap::new(),
            assigns: Vec::new(),
            always_blocks: Vec::new(),
        };

        // Optional #(parameter ...)
        if self.eat_kind(&TokKind::LParen) {
            let mut cur_dir = PortDir::Internal;
            let mut cur_reg = false;
            let mut cur_range = (0usize, 0usize);
            while !self.eat_kind(&TokKind::RParen) {
                if self.eat_kw("input") {
                    cur_dir = PortDir::Input;
                    cur_reg = false;
                    let _ = self.eat_kw("wire");
                    cur_range = self.parse_opt_range()?;
                } else if self.eat_kw("output") {
                    cur_dir = PortDir::Output;
                    cur_reg = self.eat_kw("reg");
                    if !cur_reg {
                        let _ = self.eat_kw("wire");
                    }
                    cur_range = self.parse_opt_range()?;
                } else if self.eat_kw("wire") {
                    cur_reg = false;
                    cur_range = self.parse_opt_range()?;
                } else if self.eat_kw("reg") {
                    cur_reg = true;
                    cur_range = self.parse_opt_range()?;
                }
                let port_name = self.expect_ident()?;
                module.upsert_signal(&port_name, cur_dir, cur_reg, cur_range.0, cur_range.1);
                if !self.eat_kind(&TokKind::Comma) {
                    self.expect_kind(&TokKind::RParen, ")")?;
                    break;
                }
            }
        }
        self.expect_kind(&TokKind::Semi, ";")?;

        while self.peek().is_some() && !self.is_kw("endmodule") {
            if self.eat_kw("input") {
                let _ = self.eat_kw("wire");
                let (msb, lsb) = self.parse_opt_range()?;
                loop {
                    let n = self.expect_ident()?;
                    module.upsert_signal(&n, PortDir::Input, false, msb, lsb);
                    if !self.eat_kind(&TokKind::Comma) {
                        break;
                    }
                }
                self.expect_kind(&TokKind::Semi, ";")?;
            } else if self.eat_kw("output") {
                let is_reg = self.eat_kw("reg");
                if !is_reg {
                    let _ = self.eat_kw("wire");
                }
                let (msb, lsb) = self.parse_opt_range()?;
                loop {
                    let n = self.expect_ident()?;
                    module.upsert_signal(&n, PortDir::Output, is_reg, msb, lsb);
                    if !self.eat_kind(&TokKind::Comma) {
                        break;
                    }
                }
                self.expect_kind(&TokKind::Semi, ";")?;
            } else if self.eat_kw("wire") {
                let (msb, lsb) = self.parse_opt_range()?;
                loop {
                    let n = self.expect_ident()?;
                    let ln = self.line();
                    module.upsert_signal(&n, PortDir::Internal, false, msb, lsb);
                    if self.eat_kind(&TokKind::Eq) {
                        let rhs = self.parse_expr()?;
                        module.assigns.push(AssignStmt {
                            lhs: n,
                            bit_idx: None,
                            rhs,
                            line: ln,
                        });
                    }
                    if !self.eat_kind(&TokKind::Comma) {
                        break;
                    }
                }
                self.expect_kind(&TokKind::Semi, ";")?;
            } else if self.eat_kw("reg") {
                let (msb, lsb) = self.parse_opt_range()?;
                loop {
                    let n = self.expect_ident()?;
                    module.upsert_signal(&n, PortDir::Internal, true, msb, lsb);
                    if !self.eat_kind(&TokKind::Comma) {
                        break;
                    }
                }
                self.expect_kind(&TokKind::Semi, ";")?;
            } else if self.eat_kw("localparam") || self.eat_kw("parameter") {
                let _ = self.parse_opt_range()?;
                loop {
                    let pname = self.expect_ident()?;
                    self.expect_kind(&TokKind::Eq, "=")?;
                    let val = self.parse_const_usize()? as u64;
                    self.params.insert(pname.clone(), val);
                    module.params.insert(pname, val);
                    if !self.eat_kind(&TokKind::Comma) {
                        break;
                    }
                }
                self.expect_kind(&TokKind::Semi, ";")?;
            } else if self.eat_kw("assign") {
                let ln = self.line();
                let lhs = self.expect_ident()?;
                let bit_idx = if self.eat_kind(&TokKind::LBracket) {
                    let idx = self.parse_const_usize()?;
                    self.expect_kind(&TokKind::RBracket, "]")?;
                    Some(idx)
                } else {
                    None
                };
                self.expect_kind(&TokKind::Eq, "=")?;
                let rhs = self.parse_expr()?;
                self.expect_kind(&TokKind::Semi, ";")?;
                module.assigns.push(AssignStmt {
                    lhs,
                    bit_idx,
                    rhs,
                    line: ln,
                });
            } else if self.eat_kw("always") {
                let ln = self.line();
                self.expect_kind(&TokKind::At, "@")?;
                self.expect_kind(&TokKind::LParen, "(")?;
                let mut clk_name: Option<String> = None;
                while !self.eat_kind(&TokKind::RParen) {
                    if self.eat_kw("posedge") {
                        let sig = self.expect_ident()?;
                        if clk_name.is_none() {
                            clk_name = Some(sig);
                        }
                    } else if self.eat_kw("negedge") {
                        let _ = self.expect_ident()?;
                    } else if self.eat_kw("or") || self.eat_kind(&TokKind::Comma) {
                        continue;
                    } else {
                        let _ = self.next()?;
                    }
                }
                let clk = clk_name.ok_or_else(|| VerilogSynthError {
                    line: ln,
                    message: "always block requires a synchronous `posedge <clk>` sensitivity list"
                        .into(),
                })?;
                let body = self.parse_seq_stmt()?;
                module.always_blocks.push(AlwaysBlock {
                    clk_name: clk,
                    body,
                    line: ln,
                });
            } else {
                let t = self.next()?;
                return Err(VerilogSynthError {
                    line: t.line,
                    message: format!("unexpected token '{:?}' in module body", t.kind),
                });
            }
        }

        self.expect_kw("endmodule")?;
        Ok(module)
    }

    fn parse_seq_stmt(&mut self) -> Result<SeqStmt, VerilogSynthError> {
        if self.eat_kw("begin") {
            let mut stmts = Vec::new();
            while !self.eat_kw("end") {
                stmts.push(self.parse_seq_stmt()?);
            }
            Ok(SeqStmt::Block(stmts))
        } else if self.eat_kw("if") {
            self.expect_kind(&TokKind::LParen, "(")?;
            let cond = self.parse_expr()?;
            self.expect_kind(&TokKind::RParen, ")")?;
            let then_s = Box::new(self.parse_seq_stmt()?);
            let else_s = if self.eat_kw("else") {
                Some(Box::new(self.parse_seq_stmt()?))
            } else {
                None
            };
            Ok(SeqStmt::If {
                cond,
                then_s,
                else_s,
            })
        } else {
            let ln = self.line();
            let lhs = self.expect_ident()?;
            let bit_idx = if self.eat_kind(&TokKind::LBracket) {
                let idx = self.parse_const_usize()?;
                self.expect_kind(&TokKind::RBracket, "]")?;
                Some(idx)
            } else {
                None
            };
            if !(self.eat_kind(&TokKind::Le) || self.eat_kind(&TokKind::Eq)) {
                return Err(VerilogSynthError {
                    line: ln,
                    message: "expected '<=' or '=' in sequential assignment".into(),
                });
            }
            let rhs = self.parse_expr()?;
            self.expect_kind(&TokKind::Semi, ";")?;
            Ok(SeqStmt::Assign {
                lhs,
                bit_idx,
                rhs,
                line: ln,
            })
        }
    }

    // Expression precedence ladder
    fn parse_expr(&mut self) -> Result<Expr, VerilogSynthError> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<Expr, VerilogSynthError> {
        let cond = self.parse_log_or()?;
        if self.eat_kind(&TokKind::Question) {
            let then_e = self.parse_expr()?;
            self.expect_kind(&TokKind::Colon, ":")?;
            let else_e = self.parse_ternary()?;
            Ok(Expr::Ternary {
                cond: Box::new(cond),
                then_e: Box::new(then_e),
                else_e: Box::new(else_e),
            })
        } else {
            Ok(cond)
        }
    }

    fn parse_log_or(&mut self) -> Result<Expr, VerilogSynthError> {
        let mut left = self.parse_log_and()?;
        while self.eat_kind(&TokKind::PipePipe) {
            let right = self.parse_log_and()?;
            left = Expr::Binary {
                op: BinOp::LogOr,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_log_and(&mut self) -> Result<Expr, VerilogSynthError> {
        let mut left = self.parse_bit_or()?;
        while self.eat_kind(&TokKind::AmpAmp) {
            let right = self.parse_bit_or()?;
            left = Expr::Binary {
                op: BinOp::LogAnd,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_bit_or(&mut self) -> Result<Expr, VerilogSynthError> {
        let mut left = self.parse_bit_xor()?;
        while self.eat_kind(&TokKind::Pipe) {
            let right = self.parse_bit_xor()?;
            left = Expr::Binary {
                op: BinOp::BitOr,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_bit_xor(&mut self) -> Result<Expr, VerilogSynthError> {
        let mut left = self.parse_bit_and()?;
        loop {
            if self.eat_kind(&TokKind::Caret) {
                let right = self.parse_bit_and()?;
                left = Expr::Binary {
                    op: BinOp::BitXor,
                    left: Box::new(left),
                    right: Box::new(right),
                };
            } else if self.eat_kind(&TokKind::Xnor) {
                let right = self.parse_bit_and()?;
                left = Expr::Binary {
                    op: BinOp::BitXnor,
                    left: Box::new(left),
                    right: Box::new(right),
                };
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_bit_and(&mut self) -> Result<Expr, VerilogSynthError> {
        let mut left = self.parse_eq()?;
        while self.eat_kind(&TokKind::Amp) {
            let right = self.parse_eq()?;
            left = Expr::Binary {
                op: BinOp::BitAnd,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_eq(&mut self) -> Result<Expr, VerilogSynthError> {
        let mut left = self.parse_add()?;
        loop {
            if self.eat_kind(&TokKind::EqEq) {
                let right = self.parse_add()?;
                left = Expr::Binary {
                    op: BinOp::Eq,
                    left: Box::new(left),
                    right: Box::new(right),
                };
            } else if self.eat_kind(&TokKind::BangEq) {
                let right = self.parse_add()?;
                left = Expr::Binary {
                    op: BinOp::Neq,
                    left: Box::new(left),
                    right: Box::new(right),
                };
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr, VerilogSynthError> {
        let mut left = self.parse_unary()?;
        loop {
            if self.eat_kind(&TokKind::Plus) {
                let right = self.parse_unary()?;
                left = Expr::Binary {
                    op: BinOp::Add,
                    left: Box::new(left),
                    right: Box::new(right),
                };
            } else if self.eat_kind(&TokKind::Minus) {
                let right = self.parse_unary()?;
                left = Expr::Binary {
                    op: BinOp::Sub,
                    left: Box::new(left),
                    right: Box::new(right),
                };
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, VerilogSynthError> {
        if self.eat_kind(&TokKind::Tilde) {
            Ok(Expr::Unary {
                op: UnaryOp::BitNot,
                expr: Box::new(self.parse_unary()?),
            })
        } else if self.eat_kind(&TokKind::Bang) {
            Ok(Expr::Unary {
                op: UnaryOp::LogNot,
                expr: Box::new(self.parse_unary()?),
            })
        } else if self.eat_kind(&TokKind::Amp) {
            Ok(Expr::Unary {
                op: UnaryOp::RedAnd,
                expr: Box::new(self.parse_unary()?),
            })
        } else if self.eat_kind(&TokKind::Pipe) {
            Ok(Expr::Unary {
                op: UnaryOp::RedOr,
                expr: Box::new(self.parse_unary()?),
            })
        } else if self.eat_kind(&TokKind::Caret) {
            Ok(Expr::Unary {
                op: UnaryOp::RedXor,
                expr: Box::new(self.parse_unary()?),
            })
        } else {
            self.parse_primary()
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, VerilogSynthError> {
        if self.eat_kind(&TokKind::LParen) {
            let e = self.parse_expr()?;
            self.expect_kind(&TokKind::RParen, ")")?;
            return Ok(e);
        }
        if self.eat_kind(&TokKind::LBrace) {
            let mut items = Vec::new();
            loop {
                items.push(self.parse_expr()?);
                if !self.eat_kind(&TokKind::Comma) {
                    break;
                }
            }
            self.expect_kind(&TokKind::RBrace, "}")?;
            return Ok(Expr::Concat(items));
        }
        let t = self.next()?;
        match t.kind {
            TokKind::Number { width, val } => Ok(Expr::Num { width, val }),
            TokKind::Ident(name) => {
                if let Some(&val) = self.params.get(&name) {
                    return Ok(Expr::Num { width: None, val });
                }
                if self.eat_kind(&TokKind::LBracket) {
                    let first = self.parse_const_usize()?;
                    if self.eat_kind(&TokKind::Colon) {
                        let second = self.parse_const_usize()?;
                        self.expect_kind(&TokKind::RBracket, "]")?;
                        Ok(Expr::PartSelect {
                            name,
                            msb: first,
                            lsb: second,
                        })
                    } else {
                        self.expect_kind(&TokKind::RBracket, "]")?;
                        Ok(Expr::BitSelect { name, idx: first })
                    }
                } else {
                    Ok(Expr::Ident(name))
                }
            }
            _ => Err(VerilogSynthError {
                line: t.line,
                message: format!("unexpected token '{:?}' in expression", t.kind),
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// Gate-Level Elaborator -> ep_logic::LogicDiagram
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct SigRef {
    block: String,
    port: String,
}

impl SigRef {
    fn new(block: impl Into<String>, port: impl Into<String>) -> Self {
        Self {
            block: block.into(),
            port: port.into(),
        }
    }
    fn is_zero(&self) -> bool {
        self.block == "CONST_0"
    }
    fn is_one(&self) -> bool {
        self.block == "CONST_1"
    }
}

struct Elaborator {
    opts: VerilogSynthOptions,
    blocks: Vec<Block>,
    wires: Vec<Wire>,
    gate_seq: usize,
    gate_count: usize,
    dff_count: usize,
}

impl Elaborator {
    fn new(opts: VerilogSynthOptions) -> Self {
        let mut elab = Self {
            opts,
            blocks: Vec::new(),
            wires: Vec::new(),
            gate_seq: 0,
            gate_count: 0,
            dff_count: 0,
        };
        elab.add_block(
            "CONST_0",
            ComponentKind::Const,
            BlockParams {
                value: 0,
                ..Default::default()
            },
        );
        elab.add_block(
            "CONST_1",
            ComponentKind::Const,
            BlockParams {
                value: 1,
                ..Default::default()
            },
        );
        elab
    }

    fn zero(&self) -> SigRef {
        SigRef::new("CONST_0", "out")
    }
    fn one(&self) -> SigRef {
        SigRef::new("CONST_1", "out")
    }

    fn add_block(&mut self, id: &str, kind: ComponentKind, params: BlockParams) {
        self.blocks.push(Block {
            id: id.to_string(),
            kind,
            params,
        });
    }

    fn add_wire(&mut self, from: &SigRef, to_block: &str, to_port: &str) {
        self.wires.push(Wire {
            from: PortRef {
                block: from.block.clone(),
                port: from.port.clone(),
            },
            to: PortRef {
                block: to_block.to_string(),
                port: to_port.to_string(),
            },
        });
    }

    fn emit_not(&mut self, a: &SigRef) -> SigRef {
        if a.is_zero() {
            return self.one();
        }
        if a.is_one() {
            return self.zero();
        }
        self.gate_seq += 1;
        self.gate_count += 1;
        let id = format!("G_NOT_{}", self.gate_seq);
        self.add_block(
            &id,
            ComponentKind::Not,
            BlockParams {
                delay: self.opts.gate_delay_ps,
                ..Default::default()
            },
        );
        self.add_wire(a, &id, "a");
        SigRef::new(id, "y")
    }

    fn emit_and(&mut self, a: &SigRef, b: &SigRef) -> SigRef {
        if a.is_zero() || b.is_zero() {
            return self.zero();
        }
        if a.is_one() {
            return b.clone();
        }
        if b.is_one() {
            return a.clone();
        }
        if a == b {
            return a.clone();
        }
        self.gate_seq += 1;
        self.gate_count += 1;
        let id = format!("G_AND_{}", self.gate_seq);
        self.add_block(
            &id,
            ComponentKind::And,
            BlockParams {
                delay: self.opts.gate_delay_ps,
                ..Default::default()
            },
        );
        self.add_wire(a, &id, "a");
        self.add_wire(b, &id, "b");
        SigRef::new(id, "y")
    }

    fn emit_or(&mut self, a: &SigRef, b: &SigRef) -> SigRef {
        if a.is_one() || b.is_one() {
            return self.one();
        }
        if a.is_zero() {
            return b.clone();
        }
        if b.is_zero() {
            return a.clone();
        }
        if a == b {
            return a.clone();
        }
        self.gate_seq += 1;
        self.gate_count += 1;
        let id = format!("G_OR_{}", self.gate_seq);
        self.add_block(
            &id,
            ComponentKind::Or,
            BlockParams {
                delay: self.opts.gate_delay_ps,
                ..Default::default()
            },
        );
        self.add_wire(a, &id, "a");
        self.add_wire(b, &id, "b");
        SigRef::new(id, "y")
    }

    fn emit_xor(&mut self, a: &SigRef, b: &SigRef) -> SigRef {
        if a.is_zero() {
            return b.clone();
        }
        if b.is_zero() {
            return a.clone();
        }
        if a.is_one() {
            return self.emit_not(b);
        }
        if b.is_one() {
            return self.emit_not(a);
        }
        if a == b {
            return self.zero();
        }
        self.gate_seq += 1;
        self.gate_count += 1;
        let id = format!("G_XOR_{}", self.gate_seq);
        self.add_block(
            &id,
            ComponentKind::Xor,
            BlockParams {
                delay: self.opts.gate_delay_ps,
                ..Default::default()
            },
        );
        self.add_wire(a, &id, "a");
        self.add_wire(b, &id, "b");
        SigRef::new(id, "y")
    }

    fn emit_mux1(&mut self, cond: &SigRef, t_val: &SigRef, f_val: &SigRef) -> SigRef {
        if cond.is_one() {
            return t_val.clone();
        }
        if cond.is_zero() {
            return f_val.clone();
        }
        if t_val == f_val {
            return t_val.clone();
        }
        let not_c = self.emit_not(cond);
        let lhs = self.emit_and(cond, t_val);
        let rhs = self.emit_and(&not_c, f_val);
        self.emit_or(&lhs, &rhs)
    }

    fn reduce_or(&mut self, bits: &[SigRef]) -> SigRef {
        if bits.is_empty() {
            return self.zero();
        }
        let mut acc = bits[0].clone();
        for b in &bits[1..] {
            acc = self.emit_or(&acc, b);
        }
        acc
    }

    fn reduce_and(&mut self, bits: &[SigRef]) -> SigRef {
        if bits.is_empty() {
            return self.zero();
        }
        let mut acc = bits[0].clone();
        for b in &bits[1..] {
            acc = self.emit_and(&acc, b);
        }
        acc
    }

    fn reduce_xor(&mut self, bits: &[SigRef]) -> SigRef {
        if bits.is_empty() {
            return self.zero();
        }
        let mut acc = bits[0].clone();
        for b in &bits[1..] {
            acc = self.emit_xor(&acc, b);
        }
        acc
    }

    fn emit_add(&mut self, a: &[SigRef], b: &[SigRef], carry_in: SigRef) -> Vec<SigRef> {
        let w = a.len().max(b.len()).max(1);
        let z = self.zero();
        let mut out = Vec::with_capacity(w);
        let mut c = carry_in;
        for i in 0..w {
            let ai = a.get(i).unwrap_or(&z);
            let bi = b.get(i).unwrap_or(&z);
            let axorb = self.emit_xor(ai, bi);
            let sum = self.emit_xor(&axorb, &c);
            let g1 = self.emit_and(ai, bi);
            let g2 = self.emit_and(&axorb, &c);
            c = self.emit_or(&g1, &g2);
            out.push(sum);
        }
        out
    }

    fn resize(&self, mut bits: Vec<SigRef>, target_w: usize) -> Vec<SigRef> {
        let z = self.zero();
        while bits.len() < target_w {
            bits.push(z.clone());
        }
        bits.truncate(target_w);
        bits
    }

    fn eval_expr(
        &mut self,
        expr: &Expr,
        env: &HashMap<String, Vec<SigRef>>,
        decls: &HashMap<String, SignalDecl>,
        line: usize,
    ) -> Result<Vec<SigRef>, VerilogSynthError> {
        match expr {
            Expr::Num { width, val } => {
                let w = width.unwrap_or_else(|| {
                    if *val <= 1 {
                        1
                    } else {
                        (64 - val.leading_zeros()) as usize
                    }
                });
                let mut bits = Vec::with_capacity(w);
                for i in 0..w {
                    bits.push(if (val >> i) & 1 == 1 {
                        self.one()
                    } else {
                        self.zero()
                    });
                }
                Ok(bits)
            }
            Expr::Ident(name) => env.get(name).cloned().ok_or_else(|| VerilogSynthError {
                line,
                message: format!("unresolved signal '{name}'"),
            }),
            Expr::BitSelect { name, idx } => {
                let bits = env.get(name).ok_or_else(|| VerilogSynthError {
                    line,
                    message: format!("unresolved signal '{name}'"),
                })?;
                let lsb = decls.get(name).map(|d| d.lsb).unwrap_or(0);
                let rel = idx.checked_sub(lsb).ok_or_else(|| VerilogSynthError {
                    line,
                    message: format!("bit index {idx} below LSB {lsb} for '{name}'"),
                })?;
                bits.get(rel)
                    .cloned()
                    .map(|b| vec![b])
                    .ok_or_else(|| VerilogSynthError {
                        line,
                        message: format!("bit index {idx} out of range for '{name}'"),
                    })
            }
            Expr::PartSelect { name, msb, lsb } => {
                let bits = env.get(name).ok_or_else(|| VerilogSynthError {
                    line,
                    message: format!("unresolved signal '{name}'"),
                })?;
                let base_lsb = decls.get(name).map(|d| d.lsb).unwrap_or(0);
                let lo = (*msb).min(*lsb);
                let hi = (*msb).max(*lsb);
                let mut out = Vec::new();
                for bit in lo..=hi {
                    let rel = bit.checked_sub(base_lsb).ok_or_else(|| VerilogSynthError {
                        line,
                        message: format!("part select [{msb}:{lsb}] out of range for '{name}'"),
                    })?;
                    let s = bits.get(rel).cloned().ok_or_else(|| VerilogSynthError {
                        line,
                        message: format!("part select [{msb}:{lsb}] out of range for '{name}'"),
                    })?;
                    out.push(s);
                }
                Ok(out)
            }
            Expr::Concat(items) => {
                // Verilog concatenation {MSB, ..., LSB} -> reverse into LSB-first Vec
                let mut out = Vec::new();
                for item in items.iter().rev() {
                    let mut sub = self.eval_expr(item, env, decls, line)?;
                    out.append(&mut sub);
                }
                Ok(out)
            }
            Expr::Unary { op, expr } => {
                let v = self.eval_expr(expr, env, decls, line)?;
                match op {
                    UnaryOp::BitNot => Ok(v.iter().map(|b| self.emit_not(b)).collect()),
                    UnaryOp::LogNot => {
                        let any = self.reduce_or(&v);
                        Ok(vec![self.emit_not(&any)])
                    }
                    UnaryOp::RedAnd => Ok(vec![self.reduce_and(&v)]),
                    UnaryOp::RedOr => Ok(vec![self.reduce_or(&v)]),
                    UnaryOp::RedXor => Ok(vec![self.reduce_xor(&v)]),
                }
            }
            Expr::Binary { op, left, right } => {
                let lv = self.eval_expr(left, env, decls, line)?;
                let rv = self.eval_expr(right, env, decls, line)?;
                let w = lv.len().max(rv.len()).max(1);
                let l = self.resize(lv, w);
                let r = self.resize(rv, w);
                match op {
                    BinOp::BitAnd => Ok(l
                        .iter()
                        .zip(r.iter())
                        .map(|(a, b)| self.emit_and(a, b))
                        .collect()),
                    BinOp::BitOr => Ok(l
                        .iter()
                        .zip(r.iter())
                        .map(|(a, b)| self.emit_or(a, b))
                        .collect()),
                    BinOp::BitXor => Ok(l
                        .iter()
                        .zip(r.iter())
                        .map(|(a, b)| self.emit_xor(a, b))
                        .collect()),
                    BinOp::BitXnor => Ok(l
                        .iter()
                        .zip(r.iter())
                        .map(|(a, b)| {
                            let x = self.emit_xor(a, b);
                            self.emit_not(&x)
                        })
                        .collect()),
                    BinOp::LogAnd => {
                        let la = self.reduce_or(&l);
                        let ra = self.reduce_or(&r);
                        Ok(vec![self.emit_and(&la, &ra)])
                    }
                    BinOp::LogOr => {
                        let la = self.reduce_or(&l);
                        let ra = self.reduce_or(&r);
                        Ok(vec![self.emit_or(&la, &ra)])
                    }
                    BinOp::Eq => {
                        let eq_bits: Vec<SigRef> = l
                            .iter()
                            .zip(r.iter())
                            .map(|(a, b)| {
                                let x = self.emit_xor(a, b);
                                self.emit_not(&x)
                            })
                            .collect();
                        Ok(vec![self.reduce_and(&eq_bits)])
                    }
                    BinOp::Neq => {
                        let neq_bits: Vec<SigRef> = l
                            .iter()
                            .zip(r.iter())
                            .map(|(a, b)| self.emit_xor(a, b))
                            .collect();
                        Ok(vec![self.reduce_or(&neq_bits)])
                    }
                    BinOp::Add => Ok(self.emit_add(&l, &r, self.zero())),
                    BinOp::Sub => {
                        let r_inv: Vec<SigRef> = r.iter().map(|b| self.emit_not(b)).collect();
                        Ok(self.emit_add(&l, &r_inv, self.one()))
                    }
                }
            }
            Expr::Ternary {
                cond,
                then_e,
                else_e,
            } => {
                let cv = self.eval_expr(cond, env, decls, line)?;
                let c1 = self.reduce_or(&cv);
                let tv = self.eval_expr(then_e, env, decls, line)?;
                let fv = self.eval_expr(else_e, env, decls, line)?;
                let w = tv.len().max(fv.len()).max(1);
                let t = self.resize(tv, w);
                let f = self.resize(fv, w);
                Ok(t.iter()
                    .zip(f.iter())
                    .map(|(tb, fb)| self.emit_mux1(&c1, tb, fb))
                    .collect())
            }
        }
    }

    fn eval_seq_stmt(
        &mut self,
        stmt: &SeqStmt,
        read_env: &HashMap<String, Vec<SigRef>>,
        decls: &HashMap<String, SignalDecl>,
        next_state: &mut HashMap<String, Vec<SigRef>>,
    ) -> Result<(), VerilogSynthError> {
        match stmt {
            SeqStmt::Block(list) => {
                for s in list {
                    self.eval_seq_stmt(s, read_env, decls, next_state)?;
                }
                Ok(())
            }
            SeqStmt::Assign {
                lhs,
                bit_idx,
                rhs,
                line,
            } => {
                let decl = decls.get(lhs).ok_or_else(|| VerilogSynthError {
                    line: *line,
                    message: format!("undeclared target register '{lhs}'"),
                })?;
                let rhs_bits = self.eval_expr(rhs, read_env, decls, *line)?;
                if let Some(bi) = bit_idx {
                    let rel = bi.checked_sub(decl.lsb).ok_or_else(|| VerilogSynthError {
                        line: *line,
                        message: format!("bit index {bi} out of range for '{lhs}'"),
                    })?;
                    let cur = next_state.entry(lhs.clone()).or_insert_with(|| {
                        read_env
                            .get(lhs)
                            .cloned()
                            .unwrap_or_else(|| vec![self.zero(); decl.width()])
                    });
                    if rel >= cur.len() {
                        return Err(VerilogSynthError {
                            line: *line,
                            message: format!("bit index {bi} out of range for '{lhs}'"),
                        });
                    }
                    cur[rel] = rhs_bits.first().cloned().unwrap_or_else(|| self.zero());
                } else {
                    let resized = self.resize(rhs_bits, decl.width());
                    next_state.insert(lhs.clone(), resized);
                }
                Ok(())
            }
            SeqStmt::If {
                cond,
                then_s,
                else_s,
            } => {
                let cv = self.eval_expr(cond, read_env, decls, 0)?;
                let c1 = self.reduce_or(&cv);
                let mut then_map = next_state.clone();
                let mut else_map = next_state.clone();
                self.eval_seq_stmt(then_s, read_env, decls, &mut then_map)?;
                if let Some(es) = else_s {
                    self.eval_seq_stmt(es, read_env, decls, &mut else_map)?;
                }
                let mut touched: BTreeSet<String> = BTreeSet::new();
                for k in then_map.keys() {
                    touched.insert(k.clone());
                }
                for k in else_map.keys() {
                    touched.insert(k.clone());
                }
                for k in touched {
                    if let (Some(tv), Some(fv)) = (then_map.get(&k), else_map.get(&k)) {
                        if tv != fv {
                            let merged: Vec<SigRef> = tv
                                .iter()
                                .zip(fv.iter())
                                .map(|(tb, fb)| self.emit_mux1(&c1, tb, fb))
                                .collect();
                            next_state.insert(k, merged);
                        }
                    }
                }
                Ok(())
            }
        }
    }
}

fn collect_seq_targets(stmt: &SeqStmt, out: &mut BTreeSet<String>) {
    match stmt {
        SeqStmt::Block(list) => {
            for s in list {
                collect_seq_targets(s, out);
            }
        }
        SeqStmt::Assign { lhs, .. } => {
            out.insert(lhs.clone());
        }
        SeqStmt::If { then_s, else_s, .. } => {
            collect_seq_targets(then_s, out);
            if let Some(es) = else_s {
                collect_seq_targets(es, out);
            }
        }
    }
}

/// Parse and synthesize a Verilog-2005 RTL module into an `ep_logic::LogicDiagram`.
pub fn synthesize_verilog(
    source: &str,
    opts: VerilogSynthOptions,
) -> Result<SynthesizedRtl, VerilogSynthError> {
    if source.trim().is_empty() {
        return Err(VerilogSynthError {
            line: 1,
            message: "Verilog source is empty".into(),
        });
    }
    let toks = lex(source)?;
    let mut parser = Parser::new(toks);
    let module = parser.parse_module()?;

    let mut decls: HashMap<String, SignalDecl> = HashMap::new();
    for s in &module.signals {
        decls.insert(s.name.clone(), s.clone());
    }

    let mut elab = Elaborator::new(opts.clone());
    let mut env: HashMap<String, Vec<SigRef>> = HashMap::new();

    // Identify clock signals referenced by `always @(posedge ...)`
    let mut clk_names: HashSet<String> = HashSet::new();
    for ab in &module.always_blocks {
        clk_names.insert(ab.clk_name.clone());
    }

    // 1. Instantiate primary input stimulus drivers
    let mut toggle_idx = 0usize;
    let mut input_count = 0usize;
    let mut output_count = 0usize;

    for s in &module.signals {
        let w = s.width();
        if s.dir == PortDir::Output {
            output_count += w;
        }
        if s.dir != PortDir::Input {
            continue;
        }
        input_count += w;
        let lower = s.name.to_ascii_lowercase();
        let is_clk = clk_names.contains(&s.name) || lower == "clk" || lower == "clock";
        let mut bits = Vec::with_capacity(w);

        if is_clk && w == 1 {
            let id = format!("CLK_{}", s.name);
            elab.add_block(
                &id,
                ComponentKind::Clock,
                BlockParams {
                    period: opts.clock_period_ps,
                    duty: 0.5,
                    ..Default::default()
                },
            );
            bits.push(SigRef::new(id, "out"));
        } else if let Some(&override_val) = opts.input_overrides.get(&s.name) {
            for b in 0..w {
                let id = format!("IN_{}_{}", s.name, b);
                let val = ((override_val >> b) & 1) as u32;
                elab.add_block(
                    &id,
                    ComponentKind::In,
                    BlockParams {
                        value: val,
                        ..Default::default()
                    },
                );
                bits.push(SigRef::new(id, "out"));
            }
        } else if lower == "rst" || lower == "reset" {
            for _ in 0..w {
                bits.push(elab.zero());
            }
        } else if lower == "rst_n" || lower == "reset_n" || lower == "en" || lower == "enable" {
            for _ in 0..w {
                bits.push(elab.one());
            }
        } else {
            for b in 0..w {
                toggle_idx += 1;
                let id = format!("STIM_{}_{}", s.name, b);
                let mult = 1u64 << ((toggle_idx.min(4)) as u32);
                elab.add_block(
                    &id,
                    ComponentKind::Clock,
                    BlockParams {
                        period: opts.clock_period_ps.saturating_mul(mult),
                        duty: 0.5,
                        ..Default::default()
                    },
                );
                bits.push(SigRef::new(id, "out"));
            }
        }
        env.insert(s.name.clone(), bits);
    }

    // 2. Pre-allocate DffRst blocks for every register driven by an `always` block
    let mut seq_reg_ff_ids: HashMap<String, Vec<String>> = HashMap::new();
    let mut seq_reg_clk: HashMap<String, String> = HashMap::new();
    for ab in &module.always_blocks {
        let mut targets = BTreeSet::new();
        collect_seq_targets(&ab.body, &mut targets);
        for reg_name in targets {
            let decl = decls.get(&reg_name).ok_or_else(|| VerilogSynthError {
                line: ab.line,
                message: format!("sequential target '{reg_name}' is not declared"),
            })?;
            let w = decl.width();
            if !seq_reg_ff_ids.contains_key(&reg_name) {
                let mut ff_ids = Vec::with_capacity(w);
                let mut q_refs = Vec::with_capacity(w);
                for b in 0..w {
                    let ff_id = format!("FF_{}_{}", reg_name, b);
                    elab.dff_count += 1;
                    elab.add_block(
                        &ff_id,
                        ComponentKind::DffRst,
                        BlockParams {
                            tco: opts.tco_ps,
                            t_setup: opts.t_setup_ps,
                            t_hold: opts.t_hold_ps,
                            init: 0,
                            ..Default::default()
                        },
                    );
                    ff_ids.push(ff_id.clone());
                    q_refs.push(SigRef::new(ff_id, "q"));
                }
                seq_reg_ff_ids.insert(reg_name.clone(), ff_ids);
                seq_reg_clk.insert(reg_name.clone(), ab.clk_name.clone());
                env.insert(reg_name, q_refs);
            }
        }
    }

    // 3. Elaborate continuous `assign` statements (multi-pass topological resolution)
    let mut pending: Vec<&AssignStmt> = module.assigns.iter().collect();
    let mut partial_bits: HashMap<String, Vec<Option<SigRef>>> = HashMap::new();
    let max_passes = pending.len() + 2;
    for _ in 0..max_passes {
        if pending.is_empty() {
            break;
        }
        let mut next_pending = Vec::new();
        let mut progressed = false;
        for st in pending {
            let decl = match decls.get(&st.lhs) {
                Some(d) => d,
                None => {
                    return Err(VerilogSynthError {
                        line: st.line,
                        message: format!("undeclared assign target '{}'", st.lhs),
                    });
                }
            };
            match elab.eval_expr(&st.rhs, &env, &decls, st.line) {
                Ok(bits) => {
                    if let Some(bi) = st.bit_idx {
                        let rel = bi.checked_sub(decl.lsb).ok_or_else(|| VerilogSynthError {
                            line: st.line,
                            message: format!("bit index {bi} out of range for '{}'", st.lhs),
                        })?;
                        let slot = partial_bits
                            .entry(st.lhs.clone())
                            .or_insert_with(|| vec![None; decl.width()]);
                        if rel >= slot.len() {
                            return Err(VerilogSynthError {
                                line: st.line,
                                message: format!("bit index {bi} out of range for '{}'", st.lhs),
                            });
                        }
                        slot[rel] = Some(bits.first().cloned().unwrap_or_else(|| elab.zero()));
                        if slot.iter().all(|x| x.is_some()) {
                            let done: Vec<SigRef> =
                                slot.iter().map(|x| x.clone().unwrap()).collect();
                            env.insert(st.lhs.clone(), done);
                        }
                    } else {
                        let resized = elab.resize(bits, decl.width());
                        env.insert(st.lhs.clone(), resized);
                    }
                    progressed = true;
                }
                Err(_) => next_pending.push(st),
            }
        }
        pending = next_pending;
        if !progressed && !pending.is_empty() {
            let first = pending[0];
            // Re-run once to surface the exact error message
            elab.eval_expr(&first.rhs, &env, &decls, first.line)?;
            return Err(VerilogSynthError {
                line: first.line,
                message: format!(
                    "cyclic or unresolved continuous assignment to '{}'",
                    first.lhs
                ),
            });
        }
    }

    // 4. Elaborate sequential `always` blocks and wire D, CLK, RST, EN into each DffRst
    for ab in &module.always_blocks {
        let mut next_state: HashMap<String, Vec<SigRef>> = HashMap::new();
        let mut targets = BTreeSet::new();
        collect_seq_targets(&ab.body, &mut targets);
        for t in &targets {
            if let Some(cur_q) = env.get(t) {
                next_state.insert(t.clone(), cur_q.clone());
            }
        }
        elab.eval_seq_stmt(&ab.body, &env, &decls, &mut next_state)?;
        let clk_ref = env
            .get(&ab.clk_name)
            .and_then(|v| v.first())
            .cloned()
            .ok_or_else(|| VerilogSynthError {
                line: ab.line,
                message: format!("clock signal '{}' is not declared as an input", ab.clk_name),
            })?;
        let zero = elab.zero();
        let one = elab.one();
        for reg_name in targets {
            let ff_ids = seq_reg_ff_ids.get(&reg_name).cloned().unwrap_or_default();
            let d_bits = next_state.get(&reg_name).cloned().unwrap_or_default();
            for (b, ff_id) in ff_ids.iter().enumerate() {
                let d_sig = d_bits.get(b).unwrap_or(&zero);
                elab.add_wire(d_sig, ff_id, "d");
                elab.add_wire(&clk_ref, ff_id, "clk");
                elab.add_wire(&zero, ff_id, "rst");
                elab.add_wire(&one, ff_id, "en");
            }
        }
    }

    // 5. Attach Probe blocks for all primary ports and registers so waveforms & VCD capture everything
    let mut probed_labels: HashSet<String> = HashSet::new();
    for s in &module.signals {
        if s.dir == PortDir::Internal && !s.is_reg {
            continue;
        }
        let Some(bits) = env.get(&s.name).cloned() else {
            continue;
        };
        let w = bits.len();
        for (idx, sig) in bits.iter().enumerate() {
            let label = if w == 1 {
                s.name.clone()
            } else {
                format!("{}_{}", s.name, s.lsb + idx)
            };
            if probed_labels.insert(label.clone()) {
                let pid = format!("P_{label}");
                elab.add_block(
                    &pid,
                    ComponentKind::Probe,
                    BlockParams {
                        name: Some(label),
                        ..Default::default()
                    },
                );
                elab.add_wire(sig, &pid, "in");
            }
        }
    }

    let summary = SynthSummary {
        module_name: module.name.clone(),
        input_count,
        output_count,
        gate_count: elab.gate_count,
        dff_count: elab.dff_count,
        block_count: elab.blocks.len(),
        wire_count: elab.wires.len(),
    };

    Ok(SynthesizedRtl {
        module_name: module.name,
        diagram: LogicDiagram {
            radix: Radix::BINARY,
            blocks: elab.blocks,
            wires: elab.wires,
        },
        summary,
    })
}

/// Preprocess and validate a multi-file Verilog-2005 / SystemVerilog project before
/// running gate-level `synthesize_verilog` into an `ep_logic::LogicDiagram`.
pub fn synthesize_systemverilog_project(
    project: &crate::sv_frontend::SvProject,
    opts: &VerilogSynthOptions,
) -> Result<SynthesizedRtl, VerilogSynthError> {
    let pre =
        crate::sv_frontend::preprocess_sv_project(project).map_err(|e| VerilogSynthError {
            line: e.loc.line,
            message: e.to_string(),
        })?;
    let flat_source: String = pre
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    synthesize_verilog(&flat_source, opts.clone())
}
