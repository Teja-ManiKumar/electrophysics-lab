//! TODO V2-2.1 — Word-Level RTL Netlist IR & Core Optimization Passes.
//!
//! Clean-room word-level intermediate representation (`Wire`, `Cell`, `Process`)
//! with Verilog-2005 front-end parsing, procedural `always` lowering, fixed-point
//! optimization passes (constant folding, algebraic simplification, mux-tree
//! pruning, common-subexpression elimination, dead-cell elimination), FSM state
//! extraction, register/memory array inference, and a cycle-accurate word-level
//! simulator for pre-opt vs post-opt equivalence verification.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Module-local aliases matching the Master Plan V2-2.1 vocabulary (`Wire`, `Cell`, `Process`).
pub type Wire = RtlWire;
pub type Cell = RtlCell;
pub type Process = RtlProcess;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlIrError {
    pub message: String,
}

impl std::fmt::Display for RtlIrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RTL IR error: {}", self.message)
    }
}

impl std::error::Error for RtlIrError {}

fn err<S: Into<String>>(msg: S) -> RtlIrError {
    RtlIrError {
        message: msg.into(),
    }
}

#[inline]
pub fn width_mask(width: u16) -> u64 {
    if width == 0 {
        0
    } else if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortDir {
    Input,
    Output,
    Inout,
    Internal,
}

/// Word-level wire or register/memory declaration in an `RtlModule`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlWire {
    pub name: String,
    pub width: u16,
    pub dir: PortDir,
    pub signed: bool,
    pub is_reg: bool,
    /// Present for memory arrays declared as `reg [W-1:0] mem [0:D-1];`.
    pub memory_depth: Option<usize>,
}

/// Operand reference to either a named wire or a sized constant.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SignalRef {
    Wire { name: String, width: u16 },
    Const { value: u64, width: u16 },
}

impl SignalRef {
    pub fn wire(name: impl Into<String>, width: u16) -> Self {
        Self::Wire {
            name: name.into(),
            width,
        }
    }

    pub fn constant(value: u64, width: u16) -> Self {
        Self::Const {
            value: value & width_mask(width),
            width,
        }
    }

    pub fn width(&self) -> u16 {
        match self {
            Self::Wire { width, .. } | Self::Const { width, .. } => *width,
        }
    }

    pub fn as_const(&self) -> Option<(u64, u16)> {
        match self {
            Self::Const { value, width } => Some((*value, *width)),
            Self::Wire { .. } => None,
        }
    }

    pub fn as_wire(&self) -> Option<&str> {
        match self {
            Self::Wire { name, .. } => Some(name.as_str()),
            Self::Const { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnaryOp {
    BitNot,
    LogNot,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    LogAnd,
    LogOr,
}

impl BinaryOp {
    pub fn is_commutative(self) -> bool {
        matches!(
            self,
            Self::Add
                | Self::Mul
                | Self::And
                | Self::Or
                | Self::Xor
                | Self::Eq
                | Self::Neq
                | Self::LogAnd
                | Self::LogOr
        )
    }

    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Eq
                | Self::Neq
                | Self::Lt
                | Self::Le
                | Self::Gt
                | Self::Ge
                | Self::LogAnd
                | Self::LogOr
        )
    }
}

/// Word-level combinational, sequential, or memory cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cellKind", rename_all = "camelCase")]
pub enum RtlCellKind {
    Buf {
        a: SignalRef,
    },
    Unary {
        op: UnaryOp,
        a: SignalRef,
    },
    Binary {
        op: BinaryOp,
        a: SignalRef,
        b: SignalRef,
    },
    Mux {
        sel: SignalRef,
        a_false: SignalRef,
        b_true: SignalRef,
    },
    Pmux {
        default: SignalRef,
        cases: Vec<(SignalRef, SignalRef)>,
    },
    Slice {
        a: SignalRef,
        hi: u16,
        lo: u16,
    },
    Concat {
        /// Ordered MSB-first.
        parts: Vec<SignalRef>,
    },
    Dff {
        clk: String,
        posedge: bool,
        rst: Option<String>,
        rst_active_high: bool,
        rst_val: u64,
        en: Option<SignalRef>,
        d: SignalRef,
    },
    MemRd {
        mem_name: String,
        addr: SignalRef,
    },
    MemWr {
        mem_name: String,
        clk: String,
        posedge: bool,
        en: SignalRef,
        addr: SignalRef,
        data: SignalRef,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlCell {
    pub name: String,
    /// Output wire driven by this cell (`""` for side-effect-only `MemWr`).
    pub out_wire: String,
    pub out_width: u16,
    pub kind: RtlCellKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Sensitivity {
    Comb,
    Edge {
        clk: String,
        posedge: bool,
        async_rst: Option<(String, bool)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RtlExpr {
    Ident(String),
    Const {
        value: u64,
        width: u16,
    },
    Index {
        name: String,
        idx: Box<RtlExpr>,
    },
    Slice {
        name: String,
        hi: u16,
        lo: u16,
    },
    Unary {
        op: UnaryOp,
        expr: Box<RtlExpr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<RtlExpr>,
        rhs: Box<RtlExpr>,
    },
    Ternary {
        cond: Box<RtlExpr>,
        then_expr: Box<RtlExpr>,
        else_expr: Box<RtlExpr>,
    },
    Concat(Vec<RtlExpr>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RtlStmt {
    Assign {
        lhs: String,
        rhs: RtlExpr,
        nonblocking: bool,
    },
    MemAssign {
        mem: String,
        addr: RtlExpr,
        rhs: RtlExpr,
        nonblocking: bool,
    },
    If {
        cond: RtlExpr,
        then_body: Vec<RtlStmt>,
        else_body: Vec<RtlStmt>,
    },
    Case {
        expr: RtlExpr,
        arms: Vec<(Vec<RtlExpr>, Vec<RtlStmt>)>,
        default: Vec<RtlStmt>,
    },
}

/// Procedural `always` block before lowering to word-level cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlProcess {
    pub name: String,
    pub sensitivity: Sensitivity,
    pub body: Vec<RtlStmt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlModule {
    pub name: String,
    pub params: BTreeMap<String, (u64, u16)>,
    pub wires: BTreeMap<String, RtlWire>,
    pub cells: Vec<RtlCell>,
    pub processes: Vec<RtlProcess>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(skip)]
    tmp_counter: usize,
}

impl RtlModule {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            params: BTreeMap::new(),
            wires: BTreeMap::new(),
            cells: Vec::new(),
            processes: Vec::new(),
            warnings: Vec::new(),
            tmp_counter: 0,
        }
    }

    pub fn add_wire(&mut self, wire: RtlWire) {
        self.wires.insert(wire.name.clone(), wire);
    }

    pub fn fresh_wire(&mut self, prefix: &str, width: u16) -> String {
        loop {
            self.tmp_counter += 1;
            let name = format!("${prefix}_{}", self.tmp_counter);
            if !self.wires.contains_key(&name) {
                self.wires.insert(
                    name.clone(),
                    RtlWire {
                        name: name.clone(),
                        width,
                        dir: PortDir::Internal,
                        signed: false,
                        is_reg: false,
                        memory_depth: None,
                    },
                );
                return name;
            }
        }
    }

    pub fn fresh_cell_name(&mut self, prefix: &str) -> String {
        self.tmp_counter += 1;
        format!("${prefix}_cell_{}", self.tmp_counter)
    }

    pub fn wire_width(&self, name: &str) -> Result<u16, RtlIrError> {
        self.wires
            .get(name)
            .map(|w| w.width)
            .ok_or_else(|| err(format!("undeclared wire or reg '{name}'")))
    }
}

// ---------------------------------------------------------------------------
// Clean-room Verilog-2005 Word-Level Lexer & Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Ident(String),
    Number(u64, Option<u16>),
    Sym(&'static str),
}

fn tokenize_verilog(src: &str) -> Result<Vec<Tok>, RtlIrError> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::new();

    while i < n {
        let c = bytes[i] as char;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if c == '/' && i + 1 < n && bytes[i + 1] == b'/' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if c == '/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < n {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(err("unterminated block comment"));
            }
            continue;
        }
        // Identifiers
        if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            let start = i;
            i += 1;
            while i < n {
                let ch = bytes[i] as char;
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' {
                    i += 1;
                } else {
                    break;
                }
            }
            out.push(Tok::Ident(src[start..i].to_string()));
            continue;
        }
        // Numbers (unsized decimal or sized W'b/d/h/o...)
        if c.is_ascii_digit() {
            let start = i;
            while i < n && (bytes[i] as char).is_ascii_digit() {
                i += 1;
            }
            let lead = &src[start..i];
            if i < n && bytes[i] == b'\'' {
                let width: u16 = lead
                    .parse()
                    .map_err(|_| err(format!("invalid literal width '{lead}'")))?;
                if width == 0 || width > 64 {
                    return Err(err(format!("literal width {width} out of range 1..=64")));
                }
                i += 1;
                if i >= n {
                    return Err(err("truncated sized literal"));
                }
                let base_ch = (bytes[i] as char).to_ascii_lowercase();
                let radix = match base_ch {
                    'b' => 2,
                    'o' => 8,
                    'd' => 10,
                    'h' => 16,
                    other => return Err(err(format!("unsupported literal base '{other}'"))),
                };
                i += 1;
                let val_start = i;
                while i < n {
                    let ch = bytes[i] as char;
                    if ch.is_ascii_alphanumeric() || ch == '_' {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let digits: String = src[val_start..i].chars().filter(|&ch| ch != '_').collect();
                let val = u64::from_str_radix(&digits, radix)
                    .map_err(|_| err(format!("invalid base-{radix} literal digits '{digits}'")))?;
                out.push(Tok::Number(val & width_mask(width), Some(width)));
            } else {
                let val: u64 = lead
                    .parse()
                    .map_err(|_| err(format!("invalid integer literal '{lead}'")))?;
                out.push(Tok::Number(val, None));
            }
            continue;
        }

        // Two-character operators
        if i + 1 < n {
            let two = &src[i..i + 2];
            let sym2 = match two {
                "<=" => Some("<="),
                ">=" => Some(">="),
                "==" => Some("=="),
                "!=" => Some("!="),
                "<<" => Some("<<"),
                ">>" => Some(">>"),
                "&&" => Some("&&"),
                "||" => Some("||"),
                _ => None,
            };
            if let Some(s) = sym2 {
                out.push(Tok::Sym(s));
                i += 2;
                continue;
            }
        }

        let sym1 = match c {
            '(' => "(",
            ')' => ")",
            '[' => "[",
            ']' => "]",
            '{' => "{",
            '}' => "}",
            ',' => ",",
            ';' => ";",
            ':' => ":",
            '?' => "?",
            '@' => "@",
            '=' => "=",
            '+' => "+",
            '-' => "-",
            '*' => "*",
            '&' => "&",
            '|' => "|",
            '^' => "^",
            '~' => "~",
            '!' => "!",
            '<' => "<",
            '>' => ">",
            other => return Err(err(format!("unexpected character '{other}' in Verilog"))),
        };
        out.push(Tok::Sym(sym1));
        i += 1;
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Result<Tok, RtlIrError> {
        self.toks
            .get(self.pos)
            .cloned()
            .inspect(|_| {
                self.pos += 1;
            })
            .ok_or_else(|| err("unexpected end of Verilog input"))
    }

    fn eat_sym(&mut self, s: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Sym(k)) if *k == s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, s: &str) -> Result<(), RtlIrError> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            Err(err(format!("expected '{s}', found {:?}", self.peek())))
        }
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Ident(k)) if k == kw) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_ident(&mut self) -> Result<String, RtlIrError> {
        match self.next()? {
            Tok::Ident(s) => Ok(s),
            other => Err(err(format!("expected identifier, found {other:?}"))),
        }
    }

    fn parse_const_u64(
        &mut self,
        params: &BTreeMap<String, (u64, u16)>,
    ) -> Result<u64, RtlIrError> {
        let e = self.parse_expr()?;
        eval_const_expr(&e, params)
    }

    fn parse_range_width(
        &mut self,
        params: &BTreeMap<String, (u64, u16)>,
    ) -> Result<u16, RtlIrError> {
        if !self.eat_sym("[") {
            return Ok(1);
        }
        let hi = self.parse_const_u64(params)?;
        self.expect_sym(":")?;
        let lo = self.parse_const_u64(params)?;
        self.expect_sym("]")?;
        if hi < lo || hi - lo + 1 > 64 {
            return Err(err(format!("invalid bit range [{hi}:{lo}]")));
        }
        Ok((hi - lo + 1) as u16)
    }

    fn parse_module(&mut self) -> Result<RtlModule, RtlIrError> {
        if !self.eat_kw("module") {
            return Err(err("expected 'module' keyword"));
        }
        let mod_name = self.expect_ident()?;
        let mut module = RtlModule::new(mod_name);

        // Optional parameter list #( ... ) omitted; parse port list ( ... );
        if self.eat_sym("(") && !self.eat_sym(")") {
            loop {
                let dir = if self.eat_kw("input") {
                    Some(PortDir::Input)
                } else if self.eat_kw("output") {
                    Some(PortDir::Output)
                } else if self.eat_kw("inout") {
                    Some(PortDir::Inout)
                } else {
                    None
                };
                if let Some(d) = dir {
                    let is_reg = self.eat_kw("reg");
                    let _ = self.eat_kw("wire");
                    let signed = self.eat_kw("signed");
                    let width = self.parse_range_width(&module.params)?;
                    let pname = self.expect_ident()?;
                    module.add_wire(RtlWire {
                        name: pname,
                        width,
                        dir: d,
                        signed,
                        is_reg,
                        memory_depth: None,
                    });
                } else {
                    // Verilog-1995 port name only; direction declared in module body
                    let pname = self.expect_ident()?;
                    module.add_wire(RtlWire {
                        name: pname,
                        width: 1,
                        dir: PortDir::Internal,
                        signed: false,
                        is_reg: false,
                        memory_depth: None,
                    });
                }
                if self.eat_sym(",") {
                    continue;
                }
                self.expect_sym(")")?;
                break;
            }
        }
        self.expect_sym(";")?;

        let mut proc_idx = 0usize;
        let mut assigns: Vec<(String, RtlExpr)> = Vec::new();

        while let Some(tok) = self.peek().cloned() {
            match tok {
                Tok::Ident(ref kw) if kw == "endmodule" => {
                    self.pos += 1;
                    break;
                }
                Tok::Ident(ref kw) if kw == "localparam" || kw == "parameter" => {
                    self.pos += 1;
                    let width_opt = if matches!(self.peek(), Some(Tok::Sym("["))) {
                        Some(self.parse_range_width(&module.params)?)
                    } else {
                        None
                    };
                    loop {
                        let pname = self.expect_ident()?;
                        self.expect_sym("=")?;
                        let expr = self.parse_expr()?;
                        let val = eval_const_expr(&expr, &module.params)?;
                        let w = width_opt
                            .or_else(|| expr_const_width(&expr))
                            .unwrap_or_else(|| min_bits(val));
                        module.params.insert(pname, (val & width_mask(w), w));
                        if self.eat_sym(",") {
                            continue;
                        }
                        self.expect_sym(";")?;
                        break;
                    }
                }
                Tok::Ident(ref kw)
                    if matches!(kw.as_str(), "input" | "output" | "inout" | "wire" | "reg") =>
                {
                    let dir = match kw.as_str() {
                        "input" => PortDir::Input,
                        "output" => PortDir::Output,
                        "inout" => PortDir::Inout,
                        _ => PortDir::Internal,
                    };
                    let mut is_reg = kw == "reg";
                    self.pos += 1;
                    if self.eat_kw("reg") {
                        is_reg = true;
                    }
                    let _ = self.eat_kw("wire");
                    let signed = self.eat_kw("signed");
                    let width = self.parse_range_width(&module.params)?;
                    loop {
                        let name = self.expect_ident()?;
                        let mut memory_depth = None;
                        if self.eat_sym("[") {
                            let a = self.parse_const_u64(&module.params)?;
                            self.expect_sym(":")?;
                            let b = self.parse_const_u64(&module.params)?;
                            self.expect_sym("]")?;
                            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                            let depth = (hi - lo + 1) as usize;
                            if !(1..=4096).contains(&depth) {
                                return Err(err(format!(
                                    "memory '{name}' depth {depth} out of supported range 1..=4096"
                                )));
                            }
                            memory_depth = Some(depth);
                        }
                        if let Some(existing) = module.wires.get_mut(&name) {
                            existing.width = width;
                            existing.signed = signed;
                            existing.is_reg |= is_reg;
                            existing.memory_depth = memory_depth;
                            if dir != PortDir::Internal {
                                existing.dir = dir;
                            }
                        } else {
                            module.add_wire(RtlWire {
                                name: name.clone(),
                                width,
                                dir,
                                signed,
                                is_reg,
                                memory_depth,
                            });
                        }
                        if self.eat_sym("=") {
                            let rhs = self.parse_expr()?;
                            assigns.push((name, rhs));
                        }
                        if self.eat_sym(",") {
                            continue;
                        }
                        self.expect_sym(";")?;
                        break;
                    }
                }
                Tok::Ident(ref kw) if kw == "assign" => {
                    self.pos += 1;
                    let lhs = self.expect_ident()?;
                    self.expect_sym("=")?;
                    let rhs = self.parse_expr()?;
                    self.expect_sym(";")?;
                    assigns.push((lhs, rhs));
                }
                Tok::Ident(ref kw) if kw == "always" => {
                    self.pos += 1;
                    proc_idx += 1;
                    let sens = self.parse_sensitivity()?;
                    let body = self.parse_stmt_block()?;
                    module.processes.push(RtlProcess {
                        name: format!("$proc_{proc_idx}"),
                        sensitivity: sens,
                        body,
                    });
                }
                other => {
                    return Err(err(format!(
                        "unsupported top-level module item starting with {other:?}"
                    )));
                }
            }
        }

        // Lower continuous `assign` statements directly into word-level combinational cells
        for (lhs, rhs) in assigns {
            let lhs_w = module.wire_width(&lhs)?;
            let sig = lower_expr_to_signal(&mut module, &rhs, &BTreeMap::new(), Some(lhs_w))?;
            let cname = module.fresh_cell_name("assign");
            module.cells.push(RtlCell {
                name: cname,
                out_wire: lhs,
                out_width: lhs_w,
                kind: RtlCellKind::Buf { a: sig },
            });
        }

        Ok(module)
    }

    fn parse_sensitivity(&mut self) -> Result<Sensitivity, RtlIrError> {
        self.expect_sym("@")?;
        if self.eat_sym("*") {
            return Ok(Sensitivity::Comb);
        }
        self.expect_sym("(")?;
        if self.eat_sym("*") {
            self.expect_sym(")")?;
            return Ok(Sensitivity::Comb);
        }
        if self.eat_kw("posedge") || self.eat_kw("negedge") {
            let posedge = matches!(self.toks[self.pos - 1], Tok::Ident(ref k) if k == "posedge");
            let clk = self.expect_ident()?;
            let mut async_rst = None;
            if self.eat_kw("or") || self.eat_sym(",") {
                let rst_pos = if self.eat_kw("posedge") {
                    true
                } else if self.eat_kw("negedge") {
                    false
                } else {
                    return Err(err("expected posedge/negedge for async reset"));
                };
                let rst = self.expect_ident()?;
                async_rst = Some((rst, rst_pos));
            }
            self.expect_sym(")")?;
            Ok(Sensitivity::Edge {
                clk,
                posedge,
                async_rst,
            })
        } else {
            // Level-sensitive signal list -> treat as combinational
            while !self.eat_sym(")") {
                let _ = self.next()?;
            }
            Ok(Sensitivity::Comb)
        }
    }

    fn parse_stmt_block(&mut self) -> Result<Vec<RtlStmt>, RtlIrError> {
        if self.eat_kw("begin") {
            let mut stmts = Vec::new();
            while !self.eat_kw("end") {
                stmts.extend(self.parse_stmt_block()?);
            }
            Ok(stmts)
        } else if self.eat_kw("if") {
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            let then_body = self.parse_stmt_block()?;
            let else_body = if self.eat_kw("else") {
                self.parse_stmt_block()?
            } else {
                Vec::new()
            };
            Ok(vec![RtlStmt::If {
                cond,
                then_body,
                else_body,
            }])
        } else if self.eat_kw("case") {
            self.expect_sym("(")?;
            let expr = self.parse_expr()?;
            self.expect_sym(")")?;
            let mut arms = Vec::new();
            let mut default = Vec::new();
            while !self.eat_kw("endcase") {
                if self.eat_kw("default") {
                    let _ = self.eat_sym(":");
                    default = self.parse_stmt_block()?;
                } else {
                    let mut pats = vec![self.parse_expr()?];
                    while self.eat_sym(",") {
                        pats.push(self.parse_expr()?);
                    }
                    self.expect_sym(":")?;
                    let body = self.parse_stmt_block()?;
                    arms.push((pats, body));
                }
            }
            Ok(vec![RtlStmt::Case {
                expr,
                arms,
                default,
            }])
        } else {
            // Assignment: `lhs <= rhs;` or `lhs = rhs;` or `mem[addr] <= rhs;`
            let name = self.expect_ident()?;
            let addr_opt = if self.eat_sym("[") {
                let a = self.parse_expr()?;
                self.expect_sym("]")?;
                Some(a)
            } else {
                None
            };
            let nonblocking = if self.eat_sym("<=") {
                true
            } else if self.eat_sym("=") {
                false
            } else {
                return Err(err(format!(
                    "expected '=' or '<=' after '{name}', found {:?}",
                    self.peek()
                )));
            };
            let rhs = self.parse_expr()?;
            self.expect_sym(";")?;
            if let Some(addr) = addr_opt {
                Ok(vec![RtlStmt::MemAssign {
                    mem: name,
                    addr,
                    rhs,
                    nonblocking,
                }])
            } else {
                Ok(vec![RtlStmt::Assign {
                    lhs: name,
                    rhs,
                    nonblocking,
                }])
            }
        }
    }

    fn parse_expr(&mut self) -> Result<RtlExpr, RtlIrError> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<RtlExpr, RtlIrError> {
        let cond = self.parse_log_or()?;
        if self.eat_sym("?") {
            let then_expr = self.parse_expr()?;
            self.expect_sym(":")?;
            let else_expr = self.parse_expr()?;
            Ok(RtlExpr::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            })
        } else {
            Ok(cond)
        }
    }

    fn parse_log_or(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_log_and()?;
        while self.eat_sym("||") {
            let rhs = self.parse_log_and()?;
            lhs = RtlExpr::Binary {
                op: BinaryOp::LogOr,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_log_and(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_bit_or()?;
        while self.eat_sym("&&") {
            let rhs = self.parse_bit_or()?;
            lhs = RtlExpr::Binary {
                op: BinaryOp::LogAnd,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_bit_or(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_bit_xor()?;
        while self.eat_sym("|") {
            let rhs = self.parse_bit_xor()?;
            lhs = RtlExpr::Binary {
                op: BinaryOp::Or,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_bit_xor(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_bit_and()?;
        while self.eat_sym("^") {
            let rhs = self.parse_bit_and()?;
            lhs = RtlExpr::Binary {
                op: BinaryOp::Xor,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_bit_and(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_equality()?;
        while self.eat_sym("&") {
            let rhs = self.parse_equality()?;
            lhs = RtlExpr::Binary {
                op: BinaryOp::And,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_equality(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_relational()?;
        loop {
            let op = if self.eat_sym("==") {
                BinaryOp::Eq
            } else if self.eat_sym("!=") {
                BinaryOp::Neq
            } else {
                break;
            };
            let rhs = self.parse_relational()?;
            lhs = RtlExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_relational(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_shift()?;
        loop {
            let op = if self.eat_sym("<=") {
                BinaryOp::Le
            } else if self.eat_sym(">=") {
                BinaryOp::Ge
            } else if self.eat_sym("<") {
                BinaryOp::Lt
            } else if self.eat_sym(">") {
                BinaryOp::Gt
            } else {
                break;
            };
            let rhs = self.parse_shift()?;
            lhs = RtlExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_additive()?;
        loop {
            let op = if self.eat_sym("<<") {
                BinaryOp::Shl
            } else if self.eat_sym(">>") {
                BinaryOp::Shr
            } else {
                break;
            };
            let rhs = self.parse_additive()?;
            lhs = RtlExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_additive(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_mult()?;
        loop {
            let op = if self.eat_sym("+") {
                BinaryOp::Add
            } else if self.eat_sym("-") {
                BinaryOp::Sub
            } else {
                break;
            };
            let rhs = self.parse_mult()?;
            lhs = RtlExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_mult(&mut self) -> Result<RtlExpr, RtlIrError> {
        let mut lhs = self.parse_unary()?;
        while self.eat_sym("*") {
            let rhs = self.parse_unary()?;
            lhs = RtlExpr::Binary {
                op: BinaryOp::Mul,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<RtlExpr, RtlIrError> {
        if self.eat_sym("~") {
            return Ok(RtlExpr::Unary {
                op: UnaryOp::BitNot,
                expr: Box::new(self.parse_unary()?),
            });
        }
        if self.eat_sym("!") {
            return Ok(RtlExpr::Unary {
                op: UnaryOp::LogNot,
                expr: Box::new(self.parse_unary()?),
            });
        }
        if self.eat_sym("-") {
            return Ok(RtlExpr::Unary {
                op: UnaryOp::Neg,
                expr: Box::new(self.parse_unary()?),
            });
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<RtlExpr, RtlIrError> {
        if self.eat_sym("(") {
            let e = self.parse_expr()?;
            self.expect_sym(")")?;
            return Ok(e);
        }
        if self.eat_sym("{") {
            let mut parts = vec![self.parse_expr()?];
            while self.eat_sym(",") {
                parts.push(self.parse_expr()?);
            }
            self.expect_sym("}")?;
            return Ok(RtlExpr::Concat(parts));
        }
        match self.next()? {
            Tok::Number(val, w_opt) => Ok(RtlExpr::Const {
                value: val,
                width: w_opt.unwrap_or_else(|| min_bits(val)),
            }),
            Tok::Ident(name) => {
                if self.eat_sym("[") {
                    let first = self.parse_expr()?;
                    if self.eat_sym(":") {
                        let second = self.parse_expr()?;
                        self.expect_sym("]")?;
                        let hi = eval_const_expr(&first, &BTreeMap::new())? as u16;
                        let lo = eval_const_expr(&second, &BTreeMap::new())? as u16;
                        if hi < lo {
                            return Err(err(format!("invalid slice {name}[{hi}:{lo}]")));
                        }
                        Ok(RtlExpr::Slice { name, hi, lo })
                    } else {
                        self.expect_sym("]")?;
                        Ok(RtlExpr::Index {
                            name,
                            idx: Box::new(first),
                        })
                    }
                } else {
                    Ok(RtlExpr::Ident(name))
                }
            }
            other => Err(err(format!("unexpected token in expression: {other:?}"))),
        }
    }
}

fn min_bits(val: u64) -> u16 {
    if val == 0 {
        1
    } else {
        (64 - val.leading_zeros()) as u16
    }
}

fn expr_const_width(e: &RtlExpr) -> Option<u16> {
    match e {
        RtlExpr::Const { width, .. } => Some(*width),
        _ => None,
    }
}

fn eval_const_expr(e: &RtlExpr, params: &BTreeMap<String, (u64, u16)>) -> Result<u64, RtlIrError> {
    match e {
        RtlExpr::Const { value, .. } => Ok(*value),
        RtlExpr::Ident(name) => params.get(name).map(|(v, _)| *v).ok_or_else(|| {
            err(format!(
                "non-constant identifier '{name}' in constant context"
            ))
        }),
        RtlExpr::Unary { op, expr } => {
            let v = eval_const_expr(expr, params)?;
            Ok(match op {
                UnaryOp::BitNot => !v,
                UnaryOp::LogNot => u64::from(v == 0),
                UnaryOp::Neg => v.wrapping_neg(),
            })
        }
        RtlExpr::Binary { op, lhs, rhs } => {
            let a = eval_const_expr(lhs, params)?;
            let b = eval_const_expr(rhs, params)?;
            Ok(match op {
                BinaryOp::Add => a.wrapping_add(b),
                BinaryOp::Sub => a.wrapping_sub(b),
                BinaryOp::Mul => a.wrapping_mul(b),
                BinaryOp::And => a & b,
                BinaryOp::Or => a | b,
                BinaryOp::Xor => a ^ b,
                BinaryOp::Shl => a.wrapping_shl((b & 63) as u32),
                BinaryOp::Shr => a.wrapping_shr((b & 63) as u32),
                BinaryOp::Eq => u64::from(a == b),
                BinaryOp::Neq => u64::from(a != b),
                BinaryOp::Lt => u64::from(a < b),
                BinaryOp::Le => u64::from(a <= b),
                BinaryOp::Gt => u64::from(a > b),
                BinaryOp::Ge => u64::from(a >= b),
                BinaryOp::LogAnd => u64::from(a != 0 && b != 0),
                BinaryOp::LogOr => u64::from(a != 0 || b != 0),
            })
        }
        _ => Err(err("unsupported non-constant expression")),
    }
}

/// Parse a Verilog-2005 module into a word-level `RtlModule` (`Wire`, `Cell`, `Process`).
pub fn parse_verilog_to_rtl_ir(source: &str) -> Result<RtlModule, RtlIrError> {
    let toks = tokenize_verilog(source)?;
    let mut parser = Parser { toks, pos: 0 };
    parser.parse_module()
}

// ---------------------------------------------------------------------------
// Procedural `always` Lowering -> Word-Level Cells (`Mux`, `Dff`, `MemRd`, `MemWr`)
// ---------------------------------------------------------------------------

fn lower_expr_to_signal(
    module: &mut RtlModule,
    expr: &RtlExpr,
    env: &BTreeMap<String, SignalRef>,
    width_hint: Option<u16>,
) -> Result<SignalRef, RtlIrError> {
    match expr {
        RtlExpr::Const { value, width } => {
            let w = width_hint.unwrap_or(*width).max(*width);
            Ok(SignalRef::constant(*value, w))
        }
        RtlExpr::Ident(name) => {
            if let Some(&(val, w)) = module.params.get(name) {
                let target_w = width_hint.unwrap_or(w);
                return Ok(SignalRef::constant(val, target_w));
            }
            if let Some(sig) = env.get(name) {
                return Ok(sig.clone());
            }
            let w = module.wire_width(name)?;
            Ok(SignalRef::wire(name.clone(), w))
        }
        RtlExpr::Index { name, idx } => {
            let wire = module
                .wires
                .get(name)
                .cloned()
                .ok_or_else(|| err(format!("undeclared identifier '{name}'")))?;
            if wire.memory_depth.is_some() {
                let addr_sig = lower_expr_to_signal(module, idx, env, None)?;
                let out_w = wire.width;
                let out_wire = module.fresh_wire("memrd", out_w);
                let cname = module.fresh_cell_name("memrd");
                module.cells.push(RtlCell {
                    name: cname,
                    out_wire: out_wire.clone(),
                    out_width: out_w,
                    kind: RtlCellKind::MemRd {
                        mem_name: name.clone(),
                        addr: addr_sig,
                    },
                });
                Ok(SignalRef::wire(out_wire, out_w))
            } else {
                let bit = eval_const_expr(idx, &module.params)? as u16;
                let base = env
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| SignalRef::wire(name.clone(), wire.width));
                let out_wire = module.fresh_wire("bit", 1);
                let cname = module.fresh_cell_name("slice");
                module.cells.push(RtlCell {
                    name: cname,
                    out_wire: out_wire.clone(),
                    out_width: 1,
                    kind: RtlCellKind::Slice {
                        a: base,
                        hi: bit,
                        lo: bit,
                    },
                });
                Ok(SignalRef::wire(out_wire, 1))
            }
        }
        RtlExpr::Slice { name, hi, lo } => {
            let w = module.wire_width(name)?;
            let base = env
                .get(name)
                .cloned()
                .unwrap_or_else(|| SignalRef::wire(name.clone(), w));
            let out_w = hi - lo + 1;
            let out_wire = module.fresh_wire("slice", out_w);
            let cname = module.fresh_cell_name("slice");
            module.cells.push(RtlCell {
                name: cname,
                out_wire: out_wire.clone(),
                out_width: out_w,
                kind: RtlCellKind::Slice {
                    a: base,
                    hi: *hi,
                    lo: *lo,
                },
            });
            Ok(SignalRef::wire(out_wire, out_w))
        }
        RtlExpr::Unary { op, expr } => {
            let a = lower_expr_to_signal(module, expr, env, width_hint)?;
            let out_w = match op {
                UnaryOp::LogNot => 1,
                _ => width_hint.unwrap_or(a.width()),
            };
            let out_wire = module.fresh_wire("un", out_w);
            let cname = module.fresh_cell_name("un");
            module.cells.push(RtlCell {
                name: cname,
                out_wire: out_wire.clone(),
                out_width: out_w,
                kind: RtlCellKind::Unary { op: *op, a },
            });
            Ok(SignalRef::wire(out_wire, out_w))
        }
        RtlExpr::Binary { op, lhs, rhs } => {
            let a_hint = if op.is_comparison() { None } else { width_hint };
            let a = lower_expr_to_signal(module, lhs, env, a_hint)?;
            let b_hint = if op.is_comparison() {
                Some(a.width())
            } else {
                Some(a_hint.unwrap_or(a.width()))
            };
            let b = lower_expr_to_signal(module, rhs, env, b_hint)?;
            let out_w = if op.is_comparison() {
                1
            } else {
                width_hint.unwrap_or_else(|| a.width().max(b.width()))
            };
            let out_wire = module.fresh_wire("bin", out_w);
            let cname = module.fresh_cell_name("bin");
            module.cells.push(RtlCell {
                name: cname,
                out_wire: out_wire.clone(),
                out_width: out_w,
                kind: RtlCellKind::Binary { op: *op, a, b },
            });
            Ok(SignalRef::wire(out_wire, out_w))
        }
        RtlExpr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            let sel = lower_expr_to_signal(module, cond, env, Some(1))?;
            let b_true = lower_expr_to_signal(module, then_expr, env, width_hint)?;
            let a_false =
                lower_expr_to_signal(module, else_expr, env, width_hint.or(Some(b_true.width())))?;
            let out_w = width_hint.unwrap_or_else(|| b_true.width().max(a_false.width()));
            let out_wire = module.fresh_wire("mux", out_w);
            let cname = module.fresh_cell_name("mux");
            module.cells.push(RtlCell {
                name: cname,
                out_wire: out_wire.clone(),
                out_width: out_w,
                kind: RtlCellKind::Mux {
                    sel,
                    a_false,
                    b_true,
                },
            });
            Ok(SignalRef::wire(out_wire, out_w))
        }
        RtlExpr::Concat(parts) => {
            let mut sigs = Vec::with_capacity(parts.len());
            let mut total_w = 0u16;
            for p in parts {
                let s = lower_expr_to_signal(module, p, env, None)?;
                total_w = total_w.saturating_add(s.width());
                sigs.push(s);
            }
            if total_w == 0 || total_w > 64 {
                return Err(err(format!("concat width {total_w} out of range 1..=64")));
            }
            let out_wire = module.fresh_wire("cat", total_w);
            let cname = module.fresh_cell_name("cat");
            module.cells.push(RtlCell {
                name: cname,
                out_wire: out_wire.clone(),
                out_width: total_w,
                kind: RtlCellKind::Concat { parts: sigs },
            });
            Ok(SignalRef::wire(out_wire, total_w))
        }
    }
}

#[derive(Debug, Clone)]
struct PendingMemWrite {
    mem_name: String,
    en: SignalRef,
    addr: SignalRef,
    data: SignalRef,
}

fn lower_stmts_ssa(
    module: &mut RtlModule,
    stmts: &[RtlStmt],
    cond_guard: SignalRef,
    env: &mut BTreeMap<String, SignalRef>,
    mem_writes: &mut Vec<PendingMemWrite>,
    _is_seq: bool,
) -> Result<(), RtlIrError> {
    for stmt in stmts {
        match stmt {
            RtlStmt::Assign { lhs, rhs, .. } => {
                let w = module.wire_width(lhs)?;
                let val = lower_expr_to_signal(module, rhs, env, Some(w))?;
                env.insert(lhs.clone(), val);
            }
            RtlStmt::MemAssign { mem, addr, rhs, .. } => {
                let w = module.wire_width(mem)?;
                let addr_sig = lower_expr_to_signal(module, addr, env, None)?;
                let data_sig = lower_expr_to_signal(module, rhs, env, Some(w))?;
                mem_writes.push(PendingMemWrite {
                    mem_name: mem.clone(),
                    en: cond_guard.clone(),
                    addr: addr_sig,
                    data: data_sig,
                });
            }
            RtlStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let sel = lower_expr_to_signal(module, cond, env, Some(1))?;
                let then_guard = and_guard(module, cond_guard.clone(), sel.clone());
                let not_sel = not_1bit(module, sel.clone());
                let else_guard = and_guard(module, cond_guard.clone(), not_sel);

                let base_env = env.clone();
                let mut then_env = base_env.clone();
                lower_stmts_ssa(
                    module,
                    then_body,
                    then_guard,
                    &mut then_env,
                    mem_writes,
                    _is_seq,
                )?;
                let mut else_env = base_env.clone();
                lower_stmts_ssa(
                    module,
                    else_body,
                    else_guard,
                    &mut else_env,
                    mem_writes,
                    _is_seq,
                )?;

                let mut touched: BTreeSet<String> = BTreeSet::new();
                for k in then_env.keys().chain(else_env.keys()) {
                    if then_env.get(k) != base_env.get(k) || else_env.get(k) != base_env.get(k) {
                        touched.insert(k.clone());
                    }
                }
                for name in touched {
                    let w = module.wire_width(&name)?;
                    let default_sig = base_env
                        .get(&name)
                        .cloned()
                        .unwrap_or_else(|| SignalRef::wire(name.clone(), w));
                    let t_sig = then_env
                        .get(&name)
                        .cloned()
                        .unwrap_or_else(|| default_sig.clone());
                    let e_sig = else_env.get(&name).cloned().unwrap_or(default_sig);
                    if t_sig == e_sig {
                        env.insert(name, t_sig);
                    } else {
                        let out_wire = module.fresh_wire("ifmux", w);
                        let cname = module.fresh_cell_name("mux");
                        module.cells.push(RtlCell {
                            name: cname,
                            out_wire: out_wire.clone(),
                            out_width: w,
                            kind: RtlCellKind::Mux {
                                sel: sel.clone(),
                                a_false: e_sig,
                                b_true: t_sig,
                            },
                        });
                        env.insert(name, SignalRef::wire(out_wire, w));
                    }
                }
            }
            RtlStmt::Case {
                expr,
                arms,
                default,
            } => {
                let scrut = lower_expr_to_signal(module, expr, env, None)?;
                let base_env = env.clone();
                let mut default_env = base_env.clone();
                lower_stmts_ssa(
                    module,
                    default,
                    cond_guard.clone(),
                    &mut default_env,
                    mem_writes,
                    _is_seq,
                )?;

                // Build nested priority muxes from last arm to first arm over default
                let mut merged_env = default_env;
                for (pats, body) in arms.iter().rev() {
                    let mut arm_match: Option<SignalRef> = None;
                    for p in pats {
                        let p_sig =
                            lower_expr_to_signal(module, p, &base_env, Some(scrut.width()))?;
                        let eq_w = module.fresh_wire("ceq", 1);
                        let eq_c = module.fresh_cell_name("ceq");
                        module.cells.push(RtlCell {
                            name: eq_c,
                            out_wire: eq_w.clone(),
                            out_width: 1,
                            kind: RtlCellKind::Binary {
                                op: BinaryOp::Eq,
                                a: scrut.clone(),
                                b: p_sig,
                            },
                        });
                        let eq_sig = SignalRef::wire(eq_w, 1);
                        arm_match = Some(match arm_match {
                            None => eq_sig,
                            Some(prev) => {
                                let or_w = module.fresh_wire("cor", 1);
                                let or_c = module.fresh_cell_name("cor");
                                module.cells.push(RtlCell {
                                    name: or_c,
                                    out_wire: or_w.clone(),
                                    out_width: 1,
                                    kind: RtlCellKind::Binary {
                                        op: BinaryOp::Or,
                                        a: prev,
                                        b: eq_sig,
                                    },
                                });
                                SignalRef::wire(or_w, 1)
                            }
                        });
                    }
                    let sel = arm_match.unwrap_or_else(|| SignalRef::constant(0, 1));
                    let arm_guard = and_guard(module, cond_guard.clone(), sel.clone());
                    let mut arm_env = base_env.clone();
                    lower_stmts_ssa(module, body, arm_guard, &mut arm_env, mem_writes, _is_seq)?;

                    let mut touched: BTreeSet<String> = BTreeSet::new();
                    for k in arm_env.keys().chain(merged_env.keys()) {
                        if arm_env.get(k) != base_env.get(k) || merged_env.get(k) != base_env.get(k)
                        {
                            touched.insert(k.clone());
                        }
                    }
                    for name in touched {
                        let w = module.wire_width(&name)?;
                        let fallback = merged_env
                            .get(&name)
                            .cloned()
                            .or_else(|| base_env.get(&name).cloned())
                            .unwrap_or_else(|| SignalRef::wire(name.clone(), w));
                        let arm_val = arm_env
                            .get(&name)
                            .cloned()
                            .unwrap_or_else(|| fallback.clone());
                        if arm_val == fallback {
                            merged_env.insert(name, arm_val);
                        } else {
                            let out_wire = module.fresh_wire("cmux", w);
                            let cname = module.fresh_cell_name("mux");
                            module.cells.push(RtlCell {
                                name: cname,
                                out_wire: out_wire.clone(),
                                out_width: w,
                                kind: RtlCellKind::Mux {
                                    sel: sel.clone(),
                                    a_false: fallback,
                                    b_true: arm_val,
                                },
                            });
                            merged_env.insert(name, SignalRef::wire(out_wire, w));
                        }
                    }
                }
                *env = merged_env;
            }
        }
    }
    Ok(())
}

fn and_guard(module: &mut RtlModule, a: SignalRef, b: SignalRef) -> SignalRef {
    if a.as_const() == Some((1, 1)) {
        return b;
    }
    if b.as_const() == Some((1, 1)) {
        return a;
    }
    let out_w = module.fresh_wire("grd", 1);
    let cname = module.fresh_cell_name("and");
    module.cells.push(RtlCell {
        name: cname,
        out_wire: out_w.clone(),
        out_width: 1,
        kind: RtlCellKind::Binary {
            op: BinaryOp::And,
            a,
            b,
        },
    });
    SignalRef::wire(out_w, 1)
}

fn not_1bit(module: &mut RtlModule, a: SignalRef) -> SignalRef {
    if let Some((v, _)) = a.as_const() {
        return SignalRef::constant(u64::from(v == 0), 1);
    }
    let out_w = module.fresh_wire("n", 1);
    let cname = module.fresh_cell_name("not");
    module.cells.push(RtlCell {
        name: cname,
        out_wire: out_w.clone(),
        out_width: 1,
        kind: RtlCellKind::Unary {
            op: UnaryOp::LogNot,
            a,
        },
    });
    SignalRef::wire(out_w, 1)
}

fn extract_reset_pattern<'a>(
    stmts: &'a [RtlStmt],
    async_rst: Option<&(String, bool)>,
) -> Option<(String, bool, &'a [RtlStmt], &'a [RtlStmt])> {
    if stmts.len() != 1 {
        return None;
    }
    let RtlStmt::If {
        cond,
        then_body,
        else_body,
    } = &stmts[0]
    else {
        return None;
    };
    if let Some((rst_name, active_high)) = async_rst {
        let matched = match (cond, active_high) {
            (RtlExpr::Ident(n), true) if n == rst_name => true,
            (
                RtlExpr::Unary {
                    op: UnaryOp::LogNot | UnaryOp::BitNot,
                    expr,
                },
                false,
            ) => matches!(expr.as_ref(), RtlExpr::Ident(n) if n == rst_name),
            _ => false,
        };
        if matched {
            return Some((rst_name.clone(), *active_high, then_body, else_body));
        }
    } else {
        // Detect synchronous reset pattern `if (rst) ... else ...` or `if (!rst_n) ... else ...`
        match cond {
            RtlExpr::Ident(n)
                if n.to_ascii_lowercase().contains("rst")
                    || n.to_ascii_lowercase().contains("reset") =>
            {
                return Some((n.clone(), true, then_body, else_body));
            }
            RtlExpr::Unary {
                op: UnaryOp::LogNot | UnaryOp::BitNot,
                expr,
            } => {
                if let RtlExpr::Ident(n) = expr.as_ref() {
                    if n.to_ascii_lowercase().contains("rst")
                        || n.to_ascii_lowercase().contains("reset")
                    {
                        return Some((n.clone(), false, then_body, else_body));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Lower all procedural `always` blocks (`RtlProcess`) in `module` into word-level
/// combinational (`Mux`, `Binary`, `MemRd`) and sequential (`Dff`, `MemWr`) cells.
pub fn lower_processes(module: &mut RtlModule) -> Result<(), RtlIrError> {
    let procs = std::mem::take(&mut module.processes);
    for proc in procs {
        match proc.sensitivity {
            Sensitivity::Comb => {
                let mut env = BTreeMap::new();
                let mut mem_writes = Vec::new();
                lower_stmts_ssa(
                    module,
                    &proc.body,
                    SignalRef::constant(1, 1),
                    &mut env,
                    &mut mem_writes,
                    false,
                )?;
                for (lhs, sig) in env {
                    let w = module.wire_width(&lhs)?;
                    let cname = module.fresh_cell_name("comb");
                    module.cells.push(RtlCell {
                        name: cname,
                        out_wire: lhs,
                        out_width: w,
                        kind: RtlCellKind::Buf { a: sig },
                    });
                }
            }
            Sensitivity::Edge {
                clk,
                posedge,
                async_rst,
            } => {
                let (rst_info, rst_vals, active_body) =
                    if let Some((rst_name, rst_hi, rst_stmts, body_stmts)) =
                        extract_reset_pattern(&proc.body, async_rst.as_ref())
                    {
                        let mut rv = BTreeMap::new();
                        for st in rst_stmts {
                            if let RtlStmt::Assign { lhs, rhs, .. } = st {
                                let v = eval_const_expr(rhs, &module.params)?;
                                rv.insert(lhs.clone(), v);
                            }
                        }
                        (Some((rst_name, rst_hi)), rv, body_stmts)
                    } else {
                        (None, BTreeMap::new(), proc.body.as_slice())
                    };

                // Seed environment with current register values so partial branches hold state
                let mut env: BTreeMap<String, SignalRef> = BTreeMap::new();
                for (wname, w) in &module.wires {
                    if w.memory_depth.is_none() {
                        env.insert(wname.clone(), SignalRef::wire(wname.clone(), w.width));
                    }
                }
                let mut mem_writes = Vec::new();
                lower_stmts_ssa(
                    module,
                    active_body,
                    SignalRef::constant(1, 1),
                    &mut env,
                    &mut mem_writes,
                    true,
                )?;

                // Emit DFFs for any register whose next-state differs from its current value
                // or that has an explicit reset value
                let mut reg_targets: BTreeSet<String> = rst_vals.keys().cloned().collect();
                for (name, sig) in &env {
                    if sig.as_wire() != Some(name.as_str()) {
                        reg_targets.insert(name.clone());
                    }
                }
                for reg_name in reg_targets {
                    let w = module.wire_width(&reg_name)?;
                    let d_sig = env
                        .get(&reg_name)
                        .cloned()
                        .unwrap_or_else(|| SignalRef::wire(reg_name.clone(), w));
                    let rst_val = rst_vals.get(&reg_name).copied().unwrap_or(0) & width_mask(w);
                    let cname = module.fresh_cell_name("dff");
                    module.cells.push(RtlCell {
                        name: cname,
                        out_wire: reg_name,
                        out_width: w,
                        kind: RtlCellKind::Dff {
                            clk: clk.clone(),
                            posedge,
                            rst: rst_info.as_ref().map(|(n, _)| n.clone()),
                            rst_active_high: rst_info.as_ref().map(|(_, hi)| *hi).unwrap_or(true),
                            rst_val,
                            en: None,
                            d: d_sig,
                        },
                    });
                }

                for mw in mem_writes {
                    let cname = module.fresh_cell_name("memwr");
                    module.cells.push(RtlCell {
                        name: cname,
                        out_wire: String::new(),
                        out_width: 0,
                        kind: RtlCellKind::MemWr {
                            mem_name: mw.mem_name,
                            clk: clk.clone(),
                            posedge,
                            en: mw.en,
                            addr: mw.addr,
                            data: mw.data,
                        },
                    });
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Core Word-Level Optimization Passes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlOptStats {
    pub iterations: usize,
    pub cells_before: usize,
    pub cells_after: usize,
    pub constants_folded: usize,
    pub algebraic_simplifications: usize,
    pub muxes_pruned: usize,
    pub cse_eliminations: usize,
    pub dead_cells_removed: usize,
}

fn rewrite_signal(sig: &mut SignalRef, subst: &BTreeMap<String, SignalRef>) -> bool {
    if let SignalRef::Wire { name, width } = sig {
        if let Some(rep) = subst.get(name) {
            let new_sig = match rep {
                SignalRef::Const { value, .. } => SignalRef::constant(*value, *width),
                SignalRef::Wire { name: rname, .. } => SignalRef::wire(rname.clone(), *width),
            };
            if *sig != new_sig {
                *sig = new_sig;
                return true;
            }
        }
    }
    false
}

fn rewrite_cell_inputs(cell: &mut RtlCell, subst: &BTreeMap<String, SignalRef>) -> bool {
    let mut changed = false;
    match &mut cell.kind {
        RtlCellKind::Buf { a } | RtlCellKind::Unary { a, .. } | RtlCellKind::Slice { a, .. } => {
            changed |= rewrite_signal(a, subst);
        }
        RtlCellKind::Binary { a, b, .. } => {
            changed |= rewrite_signal(a, subst);
            changed |= rewrite_signal(b, subst);
        }
        RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } => {
            changed |= rewrite_signal(sel, subst);
            changed |= rewrite_signal(a_false, subst);
            changed |= rewrite_signal(b_true, subst);
        }
        RtlCellKind::Pmux { default, cases } => {
            changed |= rewrite_signal(default, subst);
            for (s, v) in cases {
                changed |= rewrite_signal(s, subst);
                changed |= rewrite_signal(v, subst);
            }
        }
        RtlCellKind::Concat { parts } => {
            for p in parts {
                changed |= rewrite_signal(p, subst);
            }
        }
        RtlCellKind::Dff { en, d, .. } => {
            if let Some(e) = en {
                changed |= rewrite_signal(e, subst);
            }
            changed |= rewrite_signal(d, subst);
        }
        RtlCellKind::MemRd { addr, .. } => {
            changed |= rewrite_signal(addr, subst);
        }
        RtlCellKind::MemWr { en, addr, data, .. } => {
            changed |= rewrite_signal(en, subst);
            changed |= rewrite_signal(addr, subst);
            changed |= rewrite_signal(data, subst);
        }
    }
    changed
}

fn eval_unary(op: UnaryOp, a: u64, out_w: u16) -> u64 {
    let mask = width_mask(out_w);
    match op {
        UnaryOp::BitNot => (!a) & mask,
        UnaryOp::LogNot => u64::from(a == 0),
        UnaryOp::Neg => a.wrapping_neg() & mask,
    }
}

fn eval_binary(op: BinaryOp, a: u64, b: u64, out_w: u16) -> u64 {
    let mask = width_mask(out_w);
    match op {
        BinaryOp::Add => a.wrapping_add(b) & mask,
        BinaryOp::Sub => a.wrapping_sub(b) & mask,
        BinaryOp::Mul => a.wrapping_mul(b) & mask,
        BinaryOp::And => (a & b) & mask,
        BinaryOp::Or => (a | b) & mask,
        BinaryOp::Xor => (a ^ b) & mask,
        BinaryOp::Shl => a.wrapping_shl((b & 63) as u32) & mask,
        BinaryOp::Shr => a.wrapping_shr((b & 63) as u32) & mask,
        BinaryOp::Eq => u64::from(a == b),
        BinaryOp::Neq => u64::from(a != b),
        BinaryOp::Lt => u64::from(a < b),
        BinaryOp::Le => u64::from(a <= b),
        BinaryOp::Gt => u64::from(a > b),
        BinaryOp::Ge => u64::from(a >= b),
        BinaryOp::LogAnd => u64::from(a != 0 && b != 0),
        BinaryOp::LogOr => u64::from(a != 0 || b != 0),
    }
}

/// Pass 1: Constant Folding & Copy Propagation across internal wires.
pub fn pass_const_fold(module: &mut RtlModule) -> usize {
    let mut folded = 0usize;
    let mut subst: BTreeMap<String, SignalRef> = BTreeMap::new();

    for cell in &mut module.cells {
        let out_w = cell.out_width;
        let const_val = match &cell.kind {
            RtlCellKind::Buf { a } => a.as_const().map(|(v, _)| v & width_mask(out_w)),
            RtlCellKind::Unary { op, a } => a.as_const().map(|(v, _)| eval_unary(*op, v, out_w)),
            RtlCellKind::Binary { op, a, b } => match (a.as_const(), b.as_const()) {
                (Some((va, _)), Some((vb, _))) => Some(eval_binary(*op, va, vb, out_w)),
                _ => None,
            },
            RtlCellKind::Slice { a, hi, lo } => a
                .as_const()
                .map(|(v, _)| (v >> (*lo as u32)) & width_mask(hi - lo + 1)),
            RtlCellKind::Concat { parts } => {
                if parts.iter().all(|p| p.as_const().is_some()) {
                    let mut acc = 0u64;
                    for p in parts {
                        let (v, pw) = p.as_const().unwrap();
                        acc = (acc.wrapping_shl(pw as u32)) | (v & width_mask(pw));
                    }
                    Some(acc & width_mask(out_w))
                } else {
                    None
                }
            }
            _ => None,
        };

        if let Some(val) = const_val {
            let c_sig = SignalRef::constant(val, out_w);
            let is_already_const_buf = matches!(&cell.kind, RtlCellKind::Buf { a } if *a == c_sig);
            if !is_already_const_buf {
                cell.kind = RtlCellKind::Buf { a: c_sig.clone() };
                folded += 1;
            }
            if let Some(w) = module.wires.get(&cell.out_wire) {
                if w.dir == PortDir::Internal {
                    subst.insert(cell.out_wire.clone(), c_sig);
                }
            }
        } else if let RtlCellKind::Buf { a } = &cell.kind {
            if let Some(w) = module.wires.get(&cell.out_wire) {
                if w.dir == PortDir::Internal && a.as_wire() != Some(cell.out_wire.as_str()) {
                    subst.insert(cell.out_wire.clone(), a.clone());
                }
            }
        }
    }

    if !subst.is_empty() {
        for cell in &mut module.cells {
            if rewrite_cell_inputs(cell, &subst) {
                folded += 1;
            }
        }
    }
    folded
}

/// Pass 2: Algebraic Simplification (`x+0`, `x*1`, `x*2^k -> x<<k`, `x&0`, `x|1`, `x^x`, `~~x`, etc.).
pub fn pass_algebraic_simplify(module: &mut RtlModule) -> usize {
    let mut simplified = 0usize;
    // Map single-driver unary NOT cells for double-inversion detection (`~~x -> x`)
    let mut bitnot_src: BTreeMap<String, SignalRef> = BTreeMap::new();
    for cell in &module.cells {
        if let RtlCellKind::Unary {
            op: UnaryOp::BitNot,
            a,
        } = &cell.kind
        {
            bitnot_src.insert(cell.out_wire.clone(), a.clone());
        }
    }

    for cell in &mut module.cells {
        let out_w = cell.out_width;
        let ones = width_mask(out_w);
        let replacement: Option<RtlCellKind> = match &cell.kind {
            RtlCellKind::Unary {
                op: UnaryOp::BitNot,
                a: SignalRef::Wire { name, width },
            } if *width == out_w => bitnot_src
                .get(name)
                .map(|orig| RtlCellKind::Buf { a: orig.clone() }),
            RtlCellKind::Binary { op, a, b } => match op {
                BinaryOp::Add => {
                    if b.as_const().map(|(v, _)| v) == Some(0) {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else if a.as_const().map(|(v, _)| v) == Some(0) {
                        Some(RtlCellKind::Buf { a: b.clone() })
                    } else {
                        None
                    }
                }
                BinaryOp::Sub => {
                    if b.as_const().map(|(v, _)| v) == Some(0) {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else if a == b {
                        Some(RtlCellKind::Buf {
                            a: SignalRef::constant(0, out_w),
                        })
                    } else {
                        None
                    }
                }
                BinaryOp::Mul => {
                    if a.as_const().map(|(v, _)| v) == Some(0)
                        || b.as_const().map(|(v, _)| v) == Some(0)
                    {
                        Some(RtlCellKind::Buf {
                            a: SignalRef::constant(0, out_w),
                        })
                    } else if b.as_const().map(|(v, _)| v) == Some(1) {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else if a.as_const().map(|(v, _)| v) == Some(1) {
                        Some(RtlCellKind::Buf { a: b.clone() })
                    } else if let Some((vb, _)) = b.as_const() {
                        if vb > 1 && vb.is_power_of_two() {
                            Some(RtlCellKind::Binary {
                                op: BinaryOp::Shl,
                                a: a.clone(),
                                b: SignalRef::constant(vb.trailing_zeros() as u64, 6),
                            })
                        } else {
                            None
                        }
                    } else if let Some((va, _)) = a.as_const() {
                        if va > 1 && va.is_power_of_two() {
                            Some(RtlCellKind::Binary {
                                op: BinaryOp::Shl,
                                a: b.clone(),
                                b: SignalRef::constant(va.trailing_zeros() as u64, 6),
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                BinaryOp::And => {
                    if a.as_const().map(|(v, _)| v) == Some(0)
                        || b.as_const().map(|(v, _)| v) == Some(0)
                    {
                        Some(RtlCellKind::Buf {
                            a: SignalRef::constant(0, out_w),
                        })
                    } else if b.as_const().map(|(v, _)| v & ones) == Some(ones) {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else if a.as_const().map(|(v, _)| v & ones) == Some(ones) {
                        Some(RtlCellKind::Buf { a: b.clone() })
                    } else if a == b {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else {
                        None
                    }
                }
                BinaryOp::Or => {
                    if a.as_const().map(|(v, _)| v & ones) == Some(ones)
                        || b.as_const().map(|(v, _)| v & ones) == Some(ones)
                    {
                        Some(RtlCellKind::Buf {
                            a: SignalRef::constant(ones, out_w),
                        })
                    } else if b.as_const().map(|(v, _)| v) == Some(0) {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else if a.as_const().map(|(v, _)| v) == Some(0) {
                        Some(RtlCellKind::Buf { a: b.clone() })
                    } else if a == b {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else {
                        None
                    }
                }
                BinaryOp::Xor => {
                    if b.as_const().map(|(v, _)| v) == Some(0) {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else if a.as_const().map(|(v, _)| v) == Some(0) {
                        Some(RtlCellKind::Buf { a: b.clone() })
                    } else if a == b {
                        Some(RtlCellKind::Buf {
                            a: SignalRef::constant(0, out_w),
                        })
                    } else {
                        None
                    }
                }
                BinaryOp::Shl | BinaryOp::Shr => {
                    if b.as_const().map(|(v, _)| v) == Some(0) {
                        Some(RtlCellKind::Buf { a: a.clone() })
                    } else {
                        None
                    }
                }
                BinaryOp::Eq if a == b => Some(RtlCellKind::Buf {
                    a: SignalRef::constant(1, 1),
                }),
                BinaryOp::Neq if a == b => Some(RtlCellKind::Buf {
                    a: SignalRef::constant(0, 1),
                }),
                _ => None,
            },
            _ => None,
        };
        if let Some(new_kind) = replacement {
            cell.kind = new_kind;
            simplified += 1;
        }
    }
    simplified
}

/// Pass 3: Mux-Tree Pruning (constant selectors, equal inputs, nested duplicate selectors).
pub fn pass_mux_prune(module: &mut RtlModule) -> usize {
    let mut pruned = 0usize;
    let mut mux_defs: BTreeMap<String, (SignalRef, SignalRef, SignalRef)> = BTreeMap::new();
    for cell in &module.cells {
        if let RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } = &cell.kind
        {
            mux_defs.insert(
                cell.out_wire.clone(),
                (sel.clone(), a_false.clone(), b_true.clone()),
            );
        }
    }

    for cell in &mut module.cells {
        let out_w = cell.out_width;
        match &mut cell.kind {
            RtlCellKind::Mux {
                sel,
                a_false,
                b_true,
            } => {
                if let Some((sv, _)) = sel.as_const() {
                    let chosen = if sv != 0 {
                        b_true.clone()
                    } else {
                        a_false.clone()
                    };
                    cell.kind = RtlCellKind::Buf { a: chosen };
                    pruned += 1;
                    continue;
                }
                if a_false == b_true {
                    let chosen = a_false.clone();
                    cell.kind = RtlCellKind::Buf { a: chosen };
                    pruned += 1;
                    continue;
                }
                if out_w == 1
                    && a_false.as_const() == Some((0, 1))
                    && b_true.as_const() == Some((1, 1))
                {
                    let chosen = sel.clone();
                    cell.kind = RtlCellKind::Buf { a: chosen };
                    pruned += 1;
                    continue;
                }
                // Collapse nested identical-selector muxes:
                // Mux(s, a, Mux(s, _, c)) -> Mux(s, a, c)
                // Mux(s, Mux(s, a, _), c) -> Mux(s, a, c)
                if let Some(b_name) = b_true.as_wire() {
                    if let Some((inner_sel, _, inner_true)) = mux_defs.get(b_name) {
                        if inner_sel == sel {
                            *b_true = inner_true.clone();
                            pruned += 1;
                        }
                    }
                }
                if let Some(a_name) = a_false.as_wire() {
                    if let Some((inner_sel, inner_false, _)) = mux_defs.get(a_name) {
                        if inner_sel == sel {
                            *a_false = inner_false.clone();
                            pruned += 1;
                        }
                    }
                }
            }
            RtlCellKind::Pmux { default, cases } => {
                let orig_len = cases.len();
                cases.retain(|(s, _)| s.as_const() != Some((0, 1)));
                if cases.len() < orig_len {
                    pruned += orig_len - cases.len();
                }
                if let Some((_, val)) = cases
                    .iter()
                    .find(|(s, _)| matches!(s.as_const(), Some((v, _)) if v != 0))
                {
                    let chosen = val.clone();
                    cell.kind = RtlCellKind::Buf { a: chosen };
                    pruned += 1;
                } else if cases.is_empty() {
                    let chosen = default.clone();
                    cell.kind = RtlCellKind::Buf { a: chosen };
                    pruned += 1;
                }
            }
            _ => {}
        }
    }
    pruned
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum CseKey {
    Unary(UnaryOp, SignalRef, u16),
    Binary(BinaryOp, SignalRef, SignalRef, u16),
    Mux(SignalRef, SignalRef, SignalRef, u16),
    Slice(SignalRef, u16, u16),
    Concat(Vec<SignalRef>, u16),
}

fn cell_cse_key(cell: &RtlCell) -> Option<CseKey> {
    match &cell.kind {
        RtlCellKind::Unary { op, a } => Some(CseKey::Unary(*op, a.clone(), cell.out_width)),
        RtlCellKind::Binary { op, a, b } => {
            let (ca, cb) = if op.is_commutative() && b < a {
                (b.clone(), a.clone())
            } else {
                (a.clone(), b.clone())
            };
            Some(CseKey::Binary(*op, ca, cb, cell.out_width))
        }
        RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } => Some(CseKey::Mux(
            sel.clone(),
            a_false.clone(),
            b_true.clone(),
            cell.out_width,
        )),
        RtlCellKind::Slice { a, hi, lo } => Some(CseKey::Slice(a.clone(), *hi, *lo)),
        RtlCellKind::Concat { parts } => Some(CseKey::Concat(parts.clone(), cell.out_width)),
        _ => None,
    }
}

/// Pass 4: Common-Subexpression Elimination (canonical commutative hashing).
pub fn pass_cse(module: &mut RtlModule) -> usize {
    let mut seen: BTreeMap<CseKey, SignalRef> = BTreeMap::new();
    let mut subst: BTreeMap<String, SignalRef> = BTreeMap::new();
    let mut eliminated = 0usize;

    for cell in &mut module.cells {
        if let Some(key) = cell_cse_key(cell) {
            if let Some(canon) = seen.get(&key) {
                cell.kind = RtlCellKind::Buf { a: canon.clone() };
                if let Some(w) = module.wires.get(&cell.out_wire) {
                    if w.dir == PortDir::Internal {
                        subst.insert(cell.out_wire.clone(), canon.clone());
                    }
                }
                eliminated += 1;
            } else {
                seen.insert(key, SignalRef::wire(cell.out_wire.clone(), cell.out_width));
            }
        }
    }

    if !subst.is_empty() {
        for cell in &mut module.cells {
            rewrite_cell_inputs(cell, &subst);
        }
    }
    eliminated
}

fn collect_cell_input_wires(cell: &RtlCell, out: &mut Vec<String>) {
    let push_sig = |out: &mut Vec<String>, s: &SignalRef| {
        if let Some(n) = s.as_wire() {
            out.push(n.to_string());
        }
    };
    match &cell.kind {
        RtlCellKind::Buf { a } | RtlCellKind::Unary { a, .. } | RtlCellKind::Slice { a, .. } => {
            push_sig(out, a);
        }
        RtlCellKind::Binary { a, b, .. } => {
            push_sig(out, a);
            push_sig(out, b);
        }
        RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } => {
            push_sig(out, sel);
            push_sig(out, a_false);
            push_sig(out, b_true);
        }
        RtlCellKind::Pmux { default, cases } => {
            push_sig(out, default);
            for (s, v) in cases {
                push_sig(out, s);
                push_sig(out, v);
            }
        }
        RtlCellKind::Concat { parts } => {
            for p in parts {
                push_sig(out, p);
            }
        }
        RtlCellKind::Dff {
            clk, rst, en, d, ..
        } => {
            out.push(clk.clone());
            if let Some(r) = rst {
                out.push(r.clone());
            }
            if let Some(e) = en {
                push_sig(out, e);
            }
            push_sig(out, d);
        }
        RtlCellKind::MemRd { addr, .. } => {
            push_sig(out, addr);
        }
        RtlCellKind::MemWr {
            clk,
            en,
            addr,
            data,
            ..
        } => {
            out.push(clk.clone());
            push_sig(out, en);
            push_sig(out, addr);
            push_sig(out, data);
        }
    }
}
/// Pass 5: Dead-Cell Elimination via backward reachability from Output/Inout ports & `MemWr`.
pub fn pass_dce(module: &mut RtlModule) -> usize {
    let mut live_wires: BTreeSet<String> = module
        .wires
        .values()
        .filter(|w| matches!(w.dir, PortDir::Output | PortDir::Inout))
        .map(|w| w.name.clone())
        .collect();

    // MemWr cells are always live side-effects; keep Dff cells that feed anything live
    // (or all Dffs whose state wire is visible).
    let mut live_cell_idx: BTreeSet<usize> = BTreeSet::new();
    for (idx, cell) in module.cells.iter().enumerate() {
        if matches!(cell.kind, RtlCellKind::MemWr { .. }) {
            live_cell_idx.insert(idx);
            let mut deps = Vec::new();
            collect_cell_input_wires(cell, &mut deps);
            live_wires.extend(deps);
        }
    }

    let mut changed = true;
    while changed {
        changed = false;
        for (idx, cell) in module.cells.iter().enumerate() {
            if live_cell_idx.contains(&idx) {
                continue;
            }
            if !cell.out_wire.is_empty() && live_wires.contains(&cell.out_wire) {
                live_cell_idx.insert(idx);
                let mut deps = Vec::new();
                collect_cell_input_wires(cell, &mut deps);
                live_wires.extend(deps);
                changed = true;
            }
        }
    }

    let before = module.cells.len();
    let mut kept = Vec::with_capacity(live_cell_idx.len());
    for (idx, cell) in module.cells.drain(..).enumerate() {
        if live_cell_idx.contains(&idx) {
            kept.push(cell);
        }
    }
    module.cells = kept;
    before - module.cells.len()
}

/// Run the full fixed-point word-level optimization pipeline on `module`.
pub fn optimize_rtl_module(module: &mut RtlModule) -> RtlOptStats {
    let mut stats = RtlOptStats {
        cells_before: module.cells.len(),
        ..RtlOptStats::default()
    };

    for iter in 1..=16 {
        stats.iterations = iter;
        let cf = pass_const_fold(module);
        let alg = pass_algebraic_simplify(module);
        let mux = pass_mux_prune(module);
        let cse = pass_cse(module);
        let dce = pass_dce(module);
        stats.constants_folded += cf;
        stats.algebraic_simplifications += alg;
        stats.muxes_pruned += mux;
        stats.cse_eliminations += cse;
        stats.dead_cells_removed += dce;
        if cf + alg + mux + cse + dce == 0 {
            break;
        }
    }
    stats.cells_after = module.cells.len();
    stats
}

// ---------------------------------------------------------------------------
// FSM State Extraction & Register / Memory Array Inference
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsmArc {
    pub from_state: u64,
    pub to_state: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedFsm {
    pub state_reg: String,
    pub width: u16,
    pub reset_state: u64,
    pub states: Vec<u64>,
    pub transitions: Vec<FsmArc>,
}

fn collect_const_leaves(
    sig: &SignalRef,
    drivers: &BTreeMap<String, &RtlCell>,
    visited: &mut BTreeSet<String>,
    out: &mut BTreeSet<u64>,
) {
    match sig {
        SignalRef::Const { value, .. } => {
            out.insert(*value);
        }
        SignalRef::Wire { name, .. } => {
            if !visited.insert(name.clone()) {
                return;
            }
            if let Some(cell) = drivers.get(name) {
                match &cell.kind {
                    RtlCellKind::Buf { a } => collect_const_leaves(a, drivers, visited, out),
                    RtlCellKind::Mux {
                        a_false, b_true, ..
                    } => {
                        collect_const_leaves(a_false, drivers, visited, out);
                        collect_const_leaves(b_true, drivers, visited, out);
                    }
                    RtlCellKind::Pmux { default, cases } => {
                        collect_const_leaves(default, drivers, visited, out);
                        for (_, v) in cases {
                            collect_const_leaves(v, drivers, visited, out);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn collect_state_transitions(
    state_reg: &str,
    sig: &SignalRef,
    drivers: &BTreeMap<String, &RtlCell>,
    visited: &mut BTreeSet<String>,
    arcs: &mut BTreeSet<(u64, u64)>,
) {
    let Some(wname) = sig.as_wire() else {
        return;
    };
    if !visited.insert(wname.to_string()) {
        return;
    }
    let Some(cell) = drivers.get(wname) else {
        return;
    };
    match &cell.kind {
        RtlCellKind::Buf { a } => collect_state_transitions(state_reg, a, drivers, visited, arcs),
        RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } => {
            // Check if `sel` tests `state_reg == CONST_STATE`
            if let Some(sel_w) = sel.as_wire() {
                if let Some(sel_cell) = drivers.get(sel_w) {
                    if let RtlCellKind::Binary {
                        op: BinaryOp::Eq,
                        a,
                        b,
                    } = &sel_cell.kind
                    {
                        let from_opt = if a.as_wire() == Some(state_reg) {
                            b.as_const().map(|(v, _)| v)
                        } else if b.as_wire() == Some(state_reg) {
                            a.as_const().map(|(v, _)| v)
                        } else {
                            None
                        };
                        if let Some(from_s) = from_opt {
                            let mut targets = BTreeSet::new();
                            let mut v2 = BTreeSet::new();
                            collect_const_leaves(b_true, drivers, &mut v2, &mut targets);
                            for to_s in targets {
                                arcs.insert((from_s, to_s));
                            }
                        }
                    }
                }
            }
            collect_state_transitions(state_reg, a_false, drivers, visited, arcs);
            collect_state_transitions(state_reg, b_true, drivers, visited, arcs);
        }
        _ => {}
    }
}

/// Extract finite-state machines whose state register feeds back through state-equality muxes.
pub fn extract_fsms(module: &RtlModule) -> Vec<ExtractedFsm> {
    let mut drivers: BTreeMap<String, &RtlCell> = BTreeMap::new();
    for cell in &module.cells {
        if !cell.out_wire.is_empty() && !matches!(cell.kind, RtlCellKind::Dff { .. }) {
            drivers.insert(cell.out_wire.clone(), cell);
        }
    }

    let mut fsms = Vec::new();
    for cell in &module.cells {
        if let RtlCellKind::Dff { rst_val, d, .. } = &cell.kind {
            let mut arcs = BTreeSet::new();
            let mut visited = BTreeSet::new();
            collect_state_transitions(&cell.out_wire, d, &drivers, &mut visited, &mut arcs);
            if !arcs.is_empty() {
                let mut states = BTreeSet::new();
                states.insert(*rst_val);
                for &(f, t) in &arcs {
                    states.insert(f);
                    states.insert(t);
                }
                fsms.push(ExtractedFsm {
                    state_reg: cell.out_wire.clone(),
                    width: cell.out_width,
                    reset_state: *rst_val,
                    states: states.into_iter().collect(),
                    transitions: arcs
                        .into_iter()
                        .map(|(from_state, to_state)| FsmArc {
                            from_state,
                            to_state,
                        })
                        .collect(),
                });
            }
        }
    }
    fsms
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InferredRegister {
    pub name: String,
    pub width: u16,
    pub clk: String,
    pub has_reset: bool,
    pub reset_val: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InferredMemory {
    pub name: String,
    pub data_width: u16,
    pub depth: usize,
    pub read_ports: usize,
    pub write_ports: usize,
}

/// Infer all sequential registers and memory arrays present in the lowered `RtlModule`.
pub fn infer_registers_and_memories(
    module: &RtlModule,
) -> (Vec<InferredRegister>, Vec<InferredMemory>) {
    let mut regs = Vec::new();
    let mut rd_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut wr_counts: BTreeMap<String, usize> = BTreeMap::new();

    for cell in &module.cells {
        match &cell.kind {
            RtlCellKind::Dff {
                clk, rst, rst_val, ..
            } => {
                regs.push(InferredRegister {
                    name: cell.out_wire.clone(),
                    width: cell.out_width,
                    clk: clk.clone(),
                    has_reset: rst.is_some(),
                    reset_val: *rst_val,
                });
            }
            RtlCellKind::MemRd { mem_name, .. } => {
                *rd_counts.entry(mem_name.clone()).or_insert(0) += 1;
            }
            RtlCellKind::MemWr { mem_name, .. } => {
                *wr_counts.entry(mem_name.clone()).or_insert(0) += 1;
            }
            _ => {}
        }
    }

    let mut mems = Vec::new();
    for w in module.wires.values() {
        if let Some(depth) = w.memory_depth {
            mems.push(InferredMemory {
                name: w.name.clone(),
                data_width: w.width,
                depth,
                read_ports: *rd_counts.get(&w.name).unwrap_or(&0),
                write_ports: *wr_counts.get(&w.name).unwrap_or(&0),
            });
        }
    }
    (regs, mems)
}

// ---------------------------------------------------------------------------
// Cycle-Accurate Word-Level IR Simulator (Pre-Opt vs Post-Opt Equivalence Check)
// ---------------------------------------------------------------------------

/// Simulate a lowered `RtlModule` across `cycles` input maps, returning per-cycle output snapshots.
pub fn simulate_rtl_ir(
    module: &RtlModule,
    cycles: &[BTreeMap<String, u64>],
) -> Result<Vec<BTreeMap<String, u64>>, RtlIrError> {
    if !module.processes.is_empty() {
        return Err(err(
            "simulate_rtl_ir requires processes to be lowered first",
        ));
    }
    let mut reg_state: BTreeMap<String, u64> = BTreeMap::new();
    for cell in &module.cells {
        if let RtlCellKind::Dff { rst_val, .. } = &cell.kind {
            reg_state.insert(cell.out_wire.clone(), *rst_val & width_mask(cell.out_width));
        }
    }
    let mut mem_state: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for w in module.wires.values() {
        if let Some(depth) = w.memory_depth {
            mem_state.insert(w.name.clone(), vec![0u64; depth]);
        }
    }

    let resolve = |sig: &SignalRef, vals: &BTreeMap<String, u64>| -> u64 {
        match sig {
            SignalRef::Const { value, width } => *value & width_mask(*width),
            SignalRef::Wire { name, width } => {
                vals.get(name).copied().unwrap_or(0) & width_mask(*width)
            }
        }
    };

    let mut history = Vec::with_capacity(cycles.len());
    for inputs in cycles {
        let mut vals: BTreeMap<String, u64> = BTreeMap::new();
        for (k, &v) in inputs {
            let w = module.wires.get(k).map(|wr| wr.width).unwrap_or(64);
            vals.insert(k.clone(), v & width_mask(w));
        }
        for (k, &v) in &reg_state {
            vals.insert(k.clone(), v);
        }

        // Fixed-point combinational evaluation
        for _ in 0..(module.cells.len() + 2) {
            let mut changed = false;
            for cell in &module.cells {
                if matches!(
                    cell.kind,
                    RtlCellKind::Dff { .. } | RtlCellKind::MemWr { .. }
                ) {
                    continue;
                }
                let mask = width_mask(cell.out_width);
                let new_v = match &cell.kind {
                    RtlCellKind::Buf { a } => resolve(a, &vals) & mask,
                    RtlCellKind::Unary { op, a } => {
                        eval_unary(*op, resolve(a, &vals), cell.out_width)
                    }
                    RtlCellKind::Binary { op, a, b } => {
                        eval_binary(*op, resolve(a, &vals), resolve(b, &vals), cell.out_width)
                    }
                    RtlCellKind::Mux {
                        sel,
                        a_false,
                        b_true,
                    } => {
                        if resolve(sel, &vals) != 0 {
                            resolve(b_true, &vals) & mask
                        } else {
                            resolve(a_false, &vals) & mask
                        }
                    }
                    RtlCellKind::Pmux { default, cases } => {
                        let mut chosen = resolve(default, &vals) & mask;
                        for (s, v) in cases {
                            if resolve(s, &vals) != 0 {
                                chosen = resolve(v, &vals) & mask;
                                break;
                            }
                        }
                        chosen
                    }
                    RtlCellKind::Slice { a, hi, lo } => {
                        (resolve(a, &vals) >> (*lo as u32)) & width_mask(hi - lo + 1)
                    }
                    RtlCellKind::Concat { parts } => {
                        let mut acc = 0u64;
                        for p in parts {
                            let pw = p.width();
                            acc = (acc.wrapping_shl(pw as u32))
                                | (resolve(p, &vals) & width_mask(pw));
                        }
                        acc & mask
                    }
                    RtlCellKind::MemRd { mem_name, addr } => {
                        let idx = resolve(addr, &vals) as usize;
                        mem_state
                            .get(mem_name)
                            .and_then(|arr| arr.get(idx).copied())
                            .unwrap_or(0)
                            & mask
                    }
                    RtlCellKind::Dff { .. } | RtlCellKind::MemWr { .. } => unreachable!(),
                };
                if vals.get(&cell.out_wire).copied() != Some(new_v) {
                    vals.insert(cell.out_wire.clone(), new_v);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        // Record output port snapshot for this cycle
        let mut snap = BTreeMap::new();
        for w in module.wires.values() {
            if matches!(w.dir, PortDir::Output | PortDir::Inout) {
                snap.insert(w.name.clone(), vals.get(&w.name).copied().unwrap_or(0));
            }
        }
        history.push(snap);

        // Compute next-cycle sequential state (Dff + MemWr)
        let mut next_regs = reg_state.clone();
        for cell in &module.cells {
            if let RtlCellKind::Dff {
                rst,
                rst_active_high,
                rst_val,
                en,
                d,
                ..
            } = &cell.kind
            {
                let in_reset = rst.as_ref().is_some_and(|rname| {
                    let rv = vals.get(rname).copied().unwrap_or(0) != 0;
                    if *rst_active_high {
                        rv
                    } else {
                        !rv
                    }
                });
                let enabled = en.as_ref().is_none_or(|e| resolve(e, &vals) != 0);
                let next_v = if in_reset {
                    *rst_val & width_mask(cell.out_width)
                } else if enabled {
                    resolve(d, &vals) & width_mask(cell.out_width)
                } else {
                    reg_state.get(&cell.out_wire).copied().unwrap_or(0)
                };
                next_regs.insert(cell.out_wire.clone(), next_v);
            }
        }
        for cell in &module.cells {
            if let RtlCellKind::MemWr {
                mem_name,
                en,
                addr,
                data,
                ..
            } = &cell.kind
            {
                if resolve(en, &vals) != 0 {
                    let idx = resolve(addr, &vals) as usize;
                    let dv = resolve(data, &vals);
                    if let Some(arr) = mem_state.get_mut(mem_name) {
                        if let Some(slot) = arr.get_mut(idx) {
                            let w = module.wires.get(mem_name).map(|wr| wr.width).unwrap_or(64);
                            *slot = dv & width_mask(w);
                        }
                    }
                }
            }
        }
        reg_state = next_regs;
    }
    Ok(history)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlCompileReport {
    pub module_name: String,
    pub wire_count: usize,
    pub opt_stats: RtlOptStats,
    pub extracted_fsms: Vec<ExtractedFsm>,
    pub inferred_registers: Vec<InferredRegister>,
    pub inferred_memories: Vec<InferredMemory>,
    pub warnings: Vec<String>,
}

/// Full word-level RTL compilation pipeline with V3-034 optimization passes, fail-closed
/// structural checks (combinational loops & async set/reset conflicts), FSM & memory inference.
pub fn compile_verilog_to_rtl_ir_with_opt(
    source: &str,
    opt_cfg: &crate::rtl_opt::RtlOptPipelineConfig,
) -> Result<
    (
        RtlModule,
        RtlCompileReport,
        crate::rtl_opt::RtlOptPipelineReport,
    ),
    RtlIrError,
> {
    let mut module = parse_verilog_to_rtl_ir(source)?;
    let opt_report = crate::rtl_opt::run_rtl_opt_pipeline(&mut module, opt_cfg)
        .map_err(|e| err(e.to_string()))?;
    let extracted_fsms = extract_fsms(&module);
    let (inferred_registers, inferred_memories) = infer_registers_and_memories(&module);
    let report = RtlCompileReport {
        module_name: module.name.clone(),
        wire_count: module.wires.len(),
        opt_stats: opt_report.legacy_stats.clone(),
        extracted_fsms,
        inferred_registers,
        inferred_memories,
        warnings: module.warnings.clone(),
    };
    Ok((module, report, opt_report))
}

/// Full word-level RTL compilation pipeline: parse -> lower `always` -> V3-034 optimize -> extract FSMs & memories.
pub fn compile_verilog_to_rtl_ir(
    source: &str,
) -> Result<(RtlModule, RtlCompileReport), RtlIrError> {
    let (module, report, _) = compile_verilog_to_rtl_ir_with_opt(
        source,
        &crate::rtl_opt::RtlOptPipelineConfig::default(),
    )?;
    Ok((module, report))
}

/// Built-in Verilog-2005 presets for live IPC & benchmark testing.
pub fn rtl_ir_preset_verilog(preset: &str) -> Option<&'static str> {
    match preset {
        "fsm_controller" => Some(
            r#"
module fsm_controller(
    input clk,
    input rst,
    input start,
    input done,
    output reg [1:0] state,
    output busy
);
    localparam IDLE = 2'd0, RUN = 2'd1, FINISH = 2'd2;
    assign busy = (state == RUN);
    always @(posedge clk or posedge rst) begin
        if (rst) begin
            state <= IDLE;
        end else begin
            case (state)
                IDLE: if (start) state <= RUN; else state <= IDLE;
                RUN: if (done) state <= FINISH; else state <= RUN;
                FINISH: state <= IDLE;
                default: state <= IDLE;
            endcase
        end
    end
endmodule
"#,
        ),
        "regfile_8x8" => Some(
            r#"
module regfile_8x8(
    input clk,
    input we,
    input [2:0] waddr,
    input [2:0] raddr,
    input [7:0] wdata,
    output [7:0] rdata
);
    reg [7:0] mem [0:7];
    assign rdata = mem[raddr];
    always @(posedge clk) begin
        if (we) begin
            mem[waddr] <= wdata;
        end
    end
endmodule
"#,
        ),
        "alu_opt_demo" => Some(
            r#"
module alu_opt_demo(
    input [7:0] a,
    input [7:0] b,
    input sel,
    output [7:0] y
);
    wire [7:0] k = (8'd3 + 8'd5) - 8'd8;
    wire [7:0] sum1 = (a + b) + k;
    wire [7:0] sum2 = (b + a) * 8'd1;
    wire [7:0] dead_expr = (a ^ a) | 8'd0;
    wire [7:0] scaled = sum2 * 8'd4;
    assign y = sel ? sum1 : (1'b1 ? scaled : dead_expr);
endmodule
"#,
        ),
        _ => None,
    }
}
