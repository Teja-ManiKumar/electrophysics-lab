//! TODO V3-075 — Sovereign Quantum Circuit IR, Symbolic Parameters, Dynamic Control Flow,
//! and Lossless OpenQASM 2.0 / 3.0 / OpenPulse Parser, Validator & Canonical Printer.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic (`BTreeMap`/`BTreeSet`), and
//! `wasm32-unknown-unknown`-compatible.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
use std::fmt::{self, Write as _};

// ---------------------------------------------------------------------------
// Diagnostics & Source Spans
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SrcSpan {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrDiagnostic {
    pub line: usize,
    pub col: usize,
    pub code: String,
    pub message: String,
}

impl IrDiagnostic {
    pub fn new(
        line: usize,
        col: usize,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            line,
            col,
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for IrDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{code}] line {line}, col {col}: {msg}",
            code = self.code,
            line = self.line,
            col = self.col,
            msg = self.message
        )
    }
}

impl std::error::Error for IrDiagnostic {}

// ---------------------------------------------------------------------------
// Registers & Operands
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QasmVersion {
    V2,
    V3,
}

impl QasmVersion {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::V2 => "2.0",
            Self::V3 => "3.0",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuantumRegKind {
    Qubit,
    Qudit { dim: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuantumRegDecl {
    pub name: String,
    pub kind: QuantumRegKind,
    pub size: usize,
    pub bare_decl: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassicalType {
    Bit { width: usize, bare_decl: bool },
    Int { width: Option<usize> },
    Uint { width: Option<usize> },
    Float { width: Option<usize> },
    Bool,
}

impl ClassicalType {
    pub fn is_float(self) -> bool {
        matches!(self, Self::Float { .. })
    }

    pub fn is_bit_like(self) -> bool {
        matches!(self, Self::Bit { .. })
    }

    pub fn width_opt(self) -> Option<usize> {
        match self {
            Self::Bit { width, .. } => Some(width),
            Self::Int { width } | Self::Uint { width } | Self::Float { width } => width,
            Self::Bool => Some(1),
        }
    }

    fn to_qasm3(self) -> String {
        match self {
            Self::Bit {
                bare_decl: true, ..
            } => "bit".to_string(),
            Self::Bit { width, .. } => format!("bit[{width}]"),
            Self::Int { width: Some(w) } => format!("int[{w}]"),
            Self::Int { width: None } => "int".to_string(),
            Self::Uint { width: Some(w) } => format!("uint[{w}]"),
            Self::Uint { width: None } => "uint".to_string(),
            Self::Float { width: Some(w) } => format!("float[{w}]"),
            Self::Float { width: None } => "float".to_string(),
            Self::Bool => "bool".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassicalRegDecl {
    pub name: String,
    pub ty: ClassicalType,
    pub is_input: bool,
    pub is_output: bool,
    pub init: Option<ClassicalExpr>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum QuantumOperand {
    /// Register qubit/qudit (`q` when `index` is `None`, `q[i]` when `Some(i)`).
    Reg { name: String, index: Option<usize> },
    /// OpenQASM 3.0 hardware qubit (`$0`).
    Hardware(usize),
}

impl QuantumOperand {
    fn to_qasm(&self) -> String {
        match self {
            Self::Reg {
                name,
                index: Some(i),
            } => format!("{name}[{i}]"),
            Self::Reg { name, index: None } => name.clone(),
            Self::Hardware(i) => format!("${i}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ClassicalOperand {
    pub name: String,
    pub index: Option<usize>,
}

impl ClassicalOperand {
    fn to_qasm(&self) -> String {
        match self.index {
            Some(i) => format!("{}[{i}]", self.name),
            None => self.name.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Symbolic Parameter Expressions (`SymExpr`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SymExpr {
    Const(f64),
    Pi,
    Param(String),
    Neg(Box<SymExpr>),
    Add(Box<SymExpr>, Box<SymExpr>),
    Sub(Box<SymExpr>, Box<SymExpr>),
    Mul(Box<SymExpr>, Box<SymExpr>),
    Div(Box<SymExpr>, Box<SymExpr>),
    Sin(Box<SymExpr>),
    Cos(Box<SymExpr>),
    Exp(Box<SymExpr>),
    Sqrt(Box<SymExpr>),
}

impl SymExpr {
    pub fn eval(&self, bindings: &BTreeMap<String, f64>) -> Result<f64, IrDiagnostic> {
        let v = match self {
            Self::Const(c) => *c,
            Self::Pi => PI,
            Self::Param(name) => *bindings.get(name).ok_or_else(|| {
                IrDiagnostic::new(
                    1,
                    1,
                    "E_UNDECLARED_PARAM",
                    format!("missing binding for symbolic parameter '{name}'"),
                )
            })?,
            Self::Neg(a) => -a.eval(bindings)?,
            Self::Add(a, b) => a.eval(bindings)? + b.eval(bindings)?,
            Self::Sub(a, b) => a.eval(bindings)? - b.eval(bindings)?,
            Self::Mul(a, b) => a.eval(bindings)? * b.eval(bindings)?,
            Self::Div(a, b) => {
                let denom = b.eval(bindings)?;
                if denom == 0.0 || !denom.is_finite() {
                    return Err(IrDiagnostic::new(
                        1,
                        1,
                        "E_MATH_DOMAIN",
                        "division by zero or non-finite denominator in symbolic expression",
                    ));
                }
                a.eval(bindings)? / denom
            }
            Self::Sin(a) => a.eval(bindings)?.sin(),
            Self::Cos(a) => a.eval(bindings)?.cos(),
            Self::Exp(a) => a.eval(bindings)?.exp(),
            Self::Sqrt(a) => {
                let x = a.eval(bindings)?;
                if x < 0.0 {
                    return Err(IrDiagnostic::new(
                        1,
                        1,
                        "E_MATH_DOMAIN",
                        format!("sqrt of negative value {x} in symbolic expression"),
                    ));
                }
                x.sqrt()
            }
        };
        if !v.is_finite() {
            return Err(IrDiagnostic::new(
                1,
                1,
                "E_MATH_DOMAIN",
                "symbolic expression evaluated to non-finite value",
            ));
        }
        Ok(v)
    }

    pub fn bind(&self, bindings: &BTreeMap<String, f64>) -> Self {
        match self {
            Self::Const(c) => Self::Const(*c),
            Self::Pi => Self::Pi,
            Self::Param(name) => bindings
                .get(name)
                .map(|&v| Self::Const(v))
                .unwrap_or_else(|| Self::Param(name.clone())),
            Self::Neg(a) => Self::Neg(Box::new(a.bind(bindings))),
            Self::Add(a, b) => Self::Add(Box::new(a.bind(bindings)), Box::new(b.bind(bindings))),
            Self::Sub(a, b) => Self::Sub(Box::new(a.bind(bindings)), Box::new(b.bind(bindings))),
            Self::Mul(a, b) => Self::Mul(Box::new(a.bind(bindings)), Box::new(b.bind(bindings))),
            Self::Div(a, b) => Self::Div(Box::new(a.bind(bindings)), Box::new(b.bind(bindings))),
            Self::Sin(a) => Self::Sin(Box::new(a.bind(bindings))),
            Self::Cos(a) => Self::Cos(Box::new(a.bind(bindings))),
            Self::Exp(a) => Self::Exp(Box::new(a.bind(bindings))),
            Self::Sqrt(a) => Self::Sqrt(Box::new(a.bind(bindings))),
        }
    }

    pub fn subst(&self, mapping: &BTreeMap<String, SymExpr>) -> Self {
        match self {
            Self::Const(c) => Self::Const(*c),
            Self::Pi => Self::Pi,
            Self::Param(name) => mapping
                .get(name)
                .cloned()
                .unwrap_or_else(|| Self::Param(name.clone())),
            Self::Neg(a) => Self::Neg(Box::new(a.subst(mapping))),
            Self::Add(a, b) => Self::Add(Box::new(a.subst(mapping)), Box::new(b.subst(mapping))),
            Self::Sub(a, b) => Self::Sub(Box::new(a.subst(mapping)), Box::new(b.subst(mapping))),
            Self::Mul(a, b) => Self::Mul(Box::new(a.subst(mapping)), Box::new(b.subst(mapping))),
            Self::Div(a, b) => Self::Div(Box::new(a.subst(mapping)), Box::new(b.subst(mapping))),
            Self::Sin(a) => Self::Sin(Box::new(a.subst(mapping))),
            Self::Cos(a) => Self::Cos(Box::new(a.subst(mapping))),
            Self::Exp(a) => Self::Exp(Box::new(a.subst(mapping))),
            Self::Sqrt(a) => Self::Sqrt(Box::new(a.subst(mapping))),
        }
    }

    fn simplify_add(a: Self, b: Self) -> Self {
        match (&a, &b) {
            (Self::Const(0.0), _) => b,
            (_, Self::Const(0.0)) => a,
            _ => Self::Add(Box::new(a), Box::new(b)),
        }
    }

    fn simplify_sub(a: Self, b: Self) -> Self {
        match (&a, &b) {
            (_, Self::Const(0.0)) => a,
            (Self::Const(0.0), _) => Self::Neg(Box::new(b)),
            _ => Self::Sub(Box::new(a), Box::new(b)),
        }
    }

    fn simplify_mul(a: Self, b: Self) -> Self {
        match (&a, &b) {
            (Self::Const(0.0), _) | (_, Self::Const(0.0)) => Self::Const(0.0),
            (Self::Const(1.0), _) => b,
            (_, Self::Const(1.0)) => a,
            _ => Self::Mul(Box::new(a), Box::new(b)),
        }
    }

    /// Exact symbolic derivative `d(self)/d(param)`.
    pub fn diff(&self, param: &str) -> Self {
        match self {
            Self::Const(_) | Self::Pi => Self::Const(0.0),
            Self::Param(name) => {
                if name == param {
                    Self::Const(1.0)
                } else {
                    Self::Const(0.0)
                }
            }
            Self::Neg(a) => {
                let da = a.diff(param);
                match da {
                    Self::Const(0.0) => Self::Const(0.0),
                    other => Self::Neg(Box::new(other)),
                }
            }
            Self::Add(a, b) => Self::simplify_add(a.diff(param), b.diff(param)),
            Self::Sub(a, b) => Self::simplify_sub(a.diff(param), b.diff(param)),
            Self::Mul(a, b) => {
                let left = Self::simplify_mul(a.diff(param), (**b).clone());
                let right = Self::simplify_mul((**a).clone(), b.diff(param));
                Self::simplify_add(left, right)
            }
            Self::Div(a, b) => {
                let num = Self::simplify_sub(
                    Self::simplify_mul(a.diff(param), (**b).clone()),
                    Self::simplify_mul((**a).clone(), b.diff(param)),
                );
                if matches!(num, Self::Const(0.0)) {
                    Self::Const(0.0)
                } else {
                    let den = Self::Mul(b.clone(), b.clone());
                    Self::Div(Box::new(num), Box::new(den))
                }
            }
            Self::Sin(a) => {
                let da = a.diff(param);
                Self::simplify_mul(Self::Cos(a.clone()), da)
            }
            Self::Cos(a) => {
                let da = a.diff(param);
                Self::simplify_mul(Self::Neg(Box::new(Self::Sin(a.clone()))), da)
            }
            Self::Exp(a) => {
                let da = a.diff(param);
                Self::simplify_mul(Self::Exp(a.clone()), da)
            }
            Self::Sqrt(a) => {
                let da = a.diff(param);
                if matches!(da, Self::Const(0.0)) {
                    Self::Const(0.0)
                } else {
                    let den =
                        Self::Mul(Box::new(Self::Const(2.0)), Box::new(Self::Sqrt(a.clone())));
                    Self::Div(Box::new(da), Box::new(den))
                }
            }
        }
    }

    pub fn free_params(&self, out: &mut BTreeSet<String>) {
        match self {
            Self::Const(_) | Self::Pi => {}
            Self::Param(name) => {
                out.insert(name.clone());
            }
            Self::Neg(a) | Self::Sin(a) | Self::Cos(a) | Self::Exp(a) | Self::Sqrt(a) => {
                a.free_params(out);
            }
            Self::Add(a, b) | Self::Sub(a, b) | Self::Mul(a, b) | Self::Div(a, b) => {
                a.free_params(out);
                b.free_params(out);
            }
        }
    }

    fn precedence(&self) -> u8 {
        match self {
            Self::Add(_, _) | Self::Sub(_, _) => 1,
            Self::Mul(_, _) | Self::Div(_, _) => 2,
            Self::Neg(_) => 3,
            _ => 4,
        }
    }

    pub fn to_qasm_string(&self) -> String {
        self.format_with_prec(0, false)
    }

    fn format_with_prec(&self, parent_prec: u8, right_child_nonassoc: bool) -> String {
        let prec = self.precedence();
        let inner = match self {
            Self::Const(c) => format_canonical_float(*c),
            Self::Pi => "pi".to_string(),
            Self::Param(s) => s.clone(),
            Self::Neg(a) => format!("-{}", a.format_with_prec(3, true)),
            Self::Add(a, b) => format!(
                "{} + {}",
                a.format_with_prec(1, false),
                b.format_with_prec(1, false)
            ),
            Self::Sub(a, b) => format!(
                "{} - {}",
                a.format_with_prec(1, false),
                b.format_with_prec(1, true)
            ),
            Self::Mul(a, b) => format!(
                "{} * {}",
                a.format_with_prec(2, false),
                b.format_with_prec(2, false)
            ),
            Self::Div(a, b) => format!(
                "{} / {}",
                a.format_with_prec(2, false),
                b.format_with_prec(2, true)
            ),
            Self::Sin(a) => format!("sin({})", a.to_qasm_string()),
            Self::Cos(a) => format!("cos({})", a.to_qasm_string()),
            Self::Exp(a) => format!("exp({})", a.to_qasm_string()),
            Self::Sqrt(a) => format!("sqrt({})", a.to_qasm_string()),
        };
        if prec < parent_prec || (right_child_nonassoc && prec == parent_prec && prec < 4) {
            format!("({inner})")
        } else {
            inner
        }
    }
}

fn format_canonical_float(v: f64) -> String {
    if v == 0.0 {
        return "0.0".to_string();
    }
    let s = format!("{v}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

// ---------------------------------------------------------------------------
// Classical Boolean & Arithmetic Expressions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassicalUnaryOp {
    Not,
    BitNot,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassicalBinOp {
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    BitAnd,
    BitOr,
    BitXor,
    Add,
    Sub,
    Mul,
}

impl ClassicalBinOp {
    fn precedence(self) -> u8 {
        match self {
            Self::BitOr => 1,
            Self::BitXor => 2,
            Self::BitAnd => 3,
            Self::Eq | Self::Neq => 4,
            Self::Lt | Self::Le | Self::Gt | Self::Ge => 5,
            Self::Add | Self::Sub => 6,
            Self::Mul => 7,
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Neq => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClassicalExpr {
    BoolLit(bool),
    IntLit(i64),
    FloatLit(f64),
    Ref(ClassicalOperand),
    Unary {
        op: ClassicalUnaryOp,
        expr: Box<ClassicalExpr>,
    },
    Binary {
        op: ClassicalBinOp,
        lhs: Box<ClassicalExpr>,
        rhs: Box<ClassicalExpr>,
    },
}

impl ClassicalExpr {
    fn precedence(&self) -> u8 {
        match self {
            Self::Binary { op, .. } => op.precedence(),
            Self::Unary { .. } => 8,
            _ => 9,
        }
    }

    pub fn to_qasm_string(&self) -> String {
        self.fmt_prec(0, false)
    }

    fn fmt_prec(&self, parent: u8, right_nonassoc: bool) -> String {
        let p = self.precedence();
        let inner = match self {
            Self::BoolLit(b) => b.to_string(),
            Self::IntLit(i) => i.to_string(),
            Self::FloatLit(f) => format_canonical_float(*f),
            Self::Ref(op) => op.to_qasm(),
            Self::Unary { op, expr } => {
                let sym = match op {
                    ClassicalUnaryOp::Not => "!",
                    ClassicalUnaryOp::BitNot => "~",
                    ClassicalUnaryOp::Neg => "-",
                };
                format!("{sym}{}", expr.fmt_prec(8, true))
            }
            Self::Binary { op, lhs, rhs } => {
                let bp = op.precedence();
                format!(
                    "{} {} {}",
                    lhs.fmt_prec(bp, false),
                    op.symbol(),
                    rhs.fmt_prec(bp, true)
                )
            }
        };
        if p < parent || (right_nonassoc && p == parent && p < 9) {
            format!("({inner})")
        } else {
            inner
        }
    }

    fn collect_refs(&self, out: &mut Vec<ClassicalOperand>) {
        match self {
            Self::BoolLit(_) | Self::IntLit(_) | Self::FloatLit(_) => {}
            Self::Ref(op) => out.push(op.clone()),
            Self::Unary { expr, .. } => expr.collect_refs(out),
            Self::Binary { lhs, rhs, .. } => {
                lhs.collect_refs(out);
                rhs.collect_refs(out);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Statements, Definitions & Top-Level Circuit IR
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateDef {
    pub name: String,
    pub params: Vec<String>,
    pub qubits: Vec<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubroutineDef {
    pub name: String,
    pub params: Vec<(String, ClassicalType)>,
    pub return_type: Option<ClassicalType>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DefCalBlock {
    pub name: String,
    pub params: Vec<SymExpr>,
    pub qubits: Vec<QuantumOperand>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrGateCall {
    pub name: String,
    pub params: Vec<SymExpr>,
    pub qubits: Vec<QuantumOperand>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwitchCase {
    pub labels: Vec<i64>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum IrStmt {
    Gate(IrGateCall),
    Measure {
        qubit: QuantumOperand,
        target: ClassicalOperand,
        arrow_syntax: bool,
    },
    Reset {
        qubit: QuantumOperand,
    },
    Barrier {
        qubits: Vec<QuantumOperand>,
    },
    Delay {
        duration_ns: f64,
        qubit: QuantumOperand,
    },
    Assign {
        target: ClassicalOperand,
        expr: ClassicalExpr,
    },
    If {
        cond: ClassicalExpr,
        then_body: Vec<IrStmt>,
        else_body: Vec<IrStmt>,
    },
    For {
        var: String,
        var_type: ClassicalType,
        start: ClassicalExpr,
        step: Option<ClassicalExpr>,
        end: ClassicalExpr,
        body: Vec<IrStmt>,
    },
    While {
        cond: ClassicalExpr,
        body: Vec<IrStmt>,
    },
    Switch {
        expr: ClassicalExpr,
        cases: Vec<SwitchCase>,
        default_body: Option<Vec<IrStmt>>,
    },
    Cal {
        body: String,
    },
    DefCal(DefCalBlock),
    DragPulse {
        qubit: QuantumOperand,
        amplitude_mhz: f64,
        sigma_ns: f64,
        beta: f64,
        duration_ns: f64,
    },
    SubroutineCall {
        name: String,
        args: Vec<ClassicalExpr>,
        target: Option<ClassicalOperand>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuantumCircuitIr {
    pub version: QasmVersion,
    pub includes: Vec<String>,
    pub defcal_grammar: Option<String>,
    pub quantum_regs: Vec<QuantumRegDecl>,
    pub classical_regs: Vec<ClassicalRegDecl>,
    pub gate_defs: Vec<GateDef>,
    pub subroutine_defs: Vec<SubroutineDef>,
    pub cal_blocks: Vec<String>,
    pub defcal_blocks: Vec<DefCalBlock>,
    pub body: Vec<IrStmt>,
}

// ---------------------------------------------------------------------------
// Hierarchical Block-DAG View
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockDagOp {
    pub id: usize,
    pub stmt_index: usize,
    pub label: String,
    pub qubits: Vec<String>,
    pub classical_deps: Vec<String>,
    pub predecessors: Vec<usize>,
    pub successors: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BlockDagNode {
    BasicBlock {
        ops: Vec<BlockDagOp>,
    },
    If {
        cond: ClassicalExpr,
        then_dag: BlockDag,
        else_dag: BlockDag,
    },
    For {
        var: String,
        start: ClassicalExpr,
        step: Option<ClassicalExpr>,
        end: ClassicalExpr,
        body_dag: BlockDag,
    },
    While {
        cond: ClassicalExpr,
        body_dag: BlockDag,
    },
    Switch {
        expr: ClassicalExpr,
        cases: Vec<(Vec<i64>, BlockDag)>,
        default_dag: Option<BlockDag>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockDag {
    pub nodes: Vec<BlockDagNode>,
}

fn build_block_dag_from_stmts(stmts: &[IrStmt], next_id: &mut usize) -> BlockDag {
    let mut nodes = Vec::new();
    let mut current_ops: Vec<BlockDagOp> = Vec::new();
    let mut last_wire_writer: BTreeMap<String, usize> = BTreeMap::new();

    let flush = |ops: &mut Vec<BlockDagOp>,
                 writers: &mut BTreeMap<String, usize>,
                 out: &mut Vec<BlockDagNode>| {
        if !ops.is_empty() {
            out.push(BlockDagNode::BasicBlock {
                ops: std::mem::take(ops),
            });
            writers.clear();
        }
    };

    for (stmt_index, stmt) in stmts.iter().enumerate() {
        match stmt {
            IrStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                flush(&mut current_ops, &mut last_wire_writer, &mut nodes);
                nodes.push(BlockDagNode::If {
                    cond: cond.clone(),
                    then_dag: build_block_dag_from_stmts(then_body, next_id),
                    else_dag: build_block_dag_from_stmts(else_body, next_id),
                });
            }
            IrStmt::For {
                var,
                start,
                step,
                end,
                body,
                ..
            } => {
                flush(&mut current_ops, &mut last_wire_writer, &mut nodes);
                nodes.push(BlockDagNode::For {
                    var: var.clone(),
                    start: start.clone(),
                    step: step.clone(),
                    end: end.clone(),
                    body_dag: build_block_dag_from_stmts(body, next_id),
                });
            }
            IrStmt::While { cond, body } => {
                flush(&mut current_ops, &mut last_wire_writer, &mut nodes);
                nodes.push(BlockDagNode::While {
                    cond: cond.clone(),
                    body_dag: build_block_dag_from_stmts(body, next_id),
                });
            }
            IrStmt::Switch {
                expr,
                cases,
                default_body,
            } => {
                flush(&mut current_ops, &mut last_wire_writer, &mut nodes);
                nodes.push(BlockDagNode::Switch {
                    expr: expr.clone(),
                    cases: cases
                        .iter()
                        .map(|c| {
                            (
                                c.labels.clone(),
                                build_block_dag_from_stmts(&c.body, next_id),
                            )
                        })
                        .collect(),
                    default_dag: default_body
                        .as_ref()
                        .map(|b| build_block_dag_from_stmts(b, next_id)),
                });
            }
            _ => {
                let (label, qubits, classical_deps) = match stmt {
                    IrStmt::Gate(g) => (
                        g.name.clone(),
                        g.qubits.iter().map(QuantumOperand::to_qasm).collect(),
                        Vec::new(),
                    ),
                    IrStmt::Measure { qubit, target, .. } => (
                        "measure".to_string(),
                        vec![qubit.to_qasm()],
                        vec![target.to_qasm()],
                    ),
                    IrStmt::Reset { qubit } => {
                        ("reset".to_string(), vec![qubit.to_qasm()], Vec::new())
                    }
                    IrStmt::Barrier { qubits } => (
                        "barrier".to_string(),
                        qubits.iter().map(QuantumOperand::to_qasm).collect(),
                        Vec::new(),
                    ),
                    IrStmt::Delay { qubit, .. } => {
                        ("delay".to_string(), vec![qubit.to_qasm()], Vec::new())
                    }
                    IrStmt::Assign { target, expr } => {
                        let mut refs = Vec::new();
                        expr.collect_refs(&mut refs);
                        let mut deps: Vec<String> = refs.into_iter().map(|r| r.to_qasm()).collect();
                        deps.push(target.to_qasm());
                        ("assign".to_string(), Vec::new(), deps)
                    }
                    IrStmt::Cal { .. } => ("cal".to_string(), Vec::new(), Vec::new()),
                    IrStmt::DefCal(dc) => (
                        format!("defcal:{}", dc.name),
                        dc.qubits.iter().map(QuantumOperand::to_qasm).collect(),
                        Vec::new(),
                    ),
                    IrStmt::DragPulse { qubit, .. } => {
                        ("pulse:drag".to_string(), vec![qubit.to_qasm()], Vec::new())
                    }
                    IrStmt::SubroutineCall { name, args, target } => {
                        let mut deps = Vec::new();
                        for a in args {
                            let mut r = Vec::new();
                            a.collect_refs(&mut r);
                            deps.extend(r.into_iter().map(|x| x.to_qasm()));
                        }
                        if let Some(t) = target {
                            deps.push(t.to_qasm());
                        }
                        (format!("call:{name}"), Vec::new(), deps)
                    }
                    IrStmt::If { .. }
                    | IrStmt::For { .. }
                    | IrStmt::While { .. }
                    | IrStmt::Switch { .. } => continue,
                };
                let id = *next_id;
                *next_id += 1;
                let mut preds = BTreeSet::new();
                for w in qubits.iter().chain(classical_deps.iter()) {
                    if let Some(&prev_id) = last_wire_writer.get(w) {
                        preds.insert(prev_id);
                    }
                }
                let pred_vec: Vec<usize> = preds.into_iter().collect();
                for &p in &pred_vec {
                    if let Some(op) = current_ops.iter_mut().find(|o| o.id == p) {
                        op.successors.push(id);
                    }
                }
                for w in qubits.iter().chain(classical_deps.iter()) {
                    last_wire_writer.insert(w.clone(), id);
                }
                current_ops.push(BlockDagOp {
                    id,
                    stmt_index,
                    label,
                    qubits,
                    classical_deps,
                    predecessors: pred_vec,
                    successors: Vec::new(),
                });
            }
        }
    }
    flush(&mut current_ops, &mut last_wire_writer, &mut nodes);
    BlockDag { nodes }
}

impl QuantumCircuitIr {
    pub fn total_qubits(&self) -> usize {
        self.quantum_regs.iter().map(|r| r.size).sum()
    }

    pub fn to_block_dag(&self) -> BlockDag {
        let mut next_id = 0usize;
        build_block_dag_from_stmts(&self.body, &mut next_id)
    }

    pub fn collect_free_params(&self, out: &mut BTreeSet<String>) {
        for stmt in &self.body {
            collect_stmt_params(stmt, out);
        }
    }

    pub fn bind_params(&self, bindings: &BTreeMap<String, f64>) -> Self {
        let mut cloned = self.clone();
        cloned.body = cloned
            .body
            .into_iter()
            .map(|s| bind_stmt(s, bindings))
            .collect();
        cloned
    }

    pub fn structural_eq(&self, other: &Self) -> bool {
        self == other
    }

    pub fn parameter_shift_gradient(
        &self,
        bindings: &BTreeMap<String, f64>,
        obs: &PauliObservable,
    ) -> Result<BTreeMap<String, f64>, String> {
        let (n_qubits, gates) = flatten_unitary_circuit(self)?;
        let mut grad: BTreeMap<String, f64> = self
            .declared_float_inputs()
            .into_iter()
            .map(|k| (k, 0.0))
            .collect();
        let mut free = BTreeSet::new();
        for g in &gates {
            g.angle.free_params(&mut free);
        }
        for p in free {
            grad.entry(p).or_insert(0.0);
        }
        let params: Vec<String> = grad.keys().cloned().collect();
        let mut base_angles = Vec::with_capacity(gates.len());
        for g in &gates {
            base_angles.push(g.angle.eval(bindings).map_err(|e| e.to_string())?);
        }
        for (idx, g) in gates.iter().enumerate() {
            if !g.is_parameterized() {
                continue;
            }
            let mut local_free = BTreeSet::new();
            g.angle.free_params(&mut local_free);
            if local_free.is_empty() {
                continue;
            }
            let orig = base_angles[idx];
            base_angles[idx] = orig + 0.5 * PI;
            let e_plus = eval_flat_expectation(n_qubits, &gates, &base_angles, obs)?;
            base_angles[idx] = orig - 0.5 * PI;
            let e_minus = eval_flat_expectation(n_qubits, &gates, &base_angles, obs)?;
            base_angles[idx] = orig;
            let d_alpha = 0.5 * (e_plus - e_minus);
            for p in &params {
                if local_free.contains(p) {
                    let chain = g.angle.diff(p).eval(bindings).map_err(|e| e.to_string())?;
                    *grad.entry(p.clone()).or_insert(0.0) += d_alpha * chain;
                }
            }
        }
        Ok(grad)
    }

    pub fn adjoint_gradient(
        &self,
        bindings: &BTreeMap<String, f64>,
        obs: &PauliObservable,
    ) -> Result<BTreeMap<String, f64>, String> {
        let (n_qubits, gates) = flatten_unitary_circuit(self)?;
        let mut grad: BTreeMap<String, f64> = self
            .declared_float_inputs()
            .into_iter()
            .map(|k| (k, 0.0))
            .collect();
        let mut free = BTreeSet::new();
        for g in &gates {
            g.angle.free_params(&mut free);
        }
        for p in free {
            grad.entry(p).or_insert(0.0);
        }
        let params: Vec<String> = grad.keys().cloned().collect();
        let angles: Vec<f64> = gates
            .iter()
            .map(|g| g.angle.eval(bindings).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;

        let dim = 1usize
            .checked_shl(n_qubits as u32)
            .ok_or_else(|| "qubit count exceeds statevector shift limit".to_string())?;
        if n_qubits > 16 {
            return Err(format!(
                "adjoint differentiation limited to <= 16 qubits (got {n_qubits})"
            ));
        }

        // Forward pass: |phi> = U |0>
        let mut phi_re = vec![0.0_f64; dim];
        let mut phi_im = vec![0.0_f64; dim];
        phi_re[0] = 1.0;
        for (g, &a) in gates.iter().zip(&angles) {
            apply_flat_gate(&mut phi_re, &mut phi_im, g, a, false);
        }

        // |lambda> = O |phi>
        let mut lam_re = vec![0.0_f64; dim];
        let mut lam_im = vec![0.0_f64; dim];
        apply_pauli_observable(&phi_re, &phi_im, &mut lam_re, &mut lam_im, obs)?;

        // Reverse adjoint sweep
        let mut tmp_re = vec![0.0_f64; dim];
        let mut tmp_im = vec![0.0_f64; dim];
        for (g, &a) in gates.iter().zip(&angles).rev() {
            if g.is_parameterized() {
                let mut local_free = BTreeSet::new();
                g.angle.free_params(&mut local_free);
                if !local_free.is_empty() {
                    // For U(a) = exp(-i a G / 2), dU/da = -i/2 G U:
                    // d<O>/da = 2 Re <lambda | (-i/2 G) | phi_after> = Im <lambda | G | phi_after>.
                    apply_generator(g, &phi_re, &phi_im, &mut tmp_re, &mut tmp_im);
                    let mut inner_im = 0.0_f64;
                    for i in 0..dim {
                        inner_im += lam_re[i] * tmp_im[i] - lam_im[i] * tmp_re[i];
                    }
                    for p in &params {
                        if local_free.contains(p) {
                            let chain =
                                g.angle.diff(p).eval(bindings).map_err(|e| e.to_string())?;
                            *grad.entry(p.clone()).or_insert(0.0) += inner_im * chain;
                        }
                    }
                }
            }
            apply_flat_gate(&mut phi_re, &mut phi_im, g, a, true);
            apply_flat_gate(&mut lam_re, &mut lam_im, g, a, true);
        }
        Ok(grad)
    }

    fn declared_float_inputs(&self) -> Vec<String> {
        self.classical_regs
            .iter()
            .filter(|r| r.is_input && r.ty.is_float())
            .map(|r| r.name.clone())
            .collect()
    }
}

fn collect_stmt_params(stmt: &IrStmt, out: &mut BTreeSet<String>) {
    match stmt {
        IrStmt::Gate(g) => {
            for p in &g.params {
                p.free_params(out);
            }
        }
        IrStmt::If {
            then_body,
            else_body,
            ..
        } => {
            for s in then_body.iter().chain(else_body.iter()) {
                collect_stmt_params(s, out);
            }
        }
        IrStmt::For { body, .. } | IrStmt::While { body, .. } => {
            for s in body {
                collect_stmt_params(s, out);
            }
        }
        IrStmt::Switch {
            cases,
            default_body,
            ..
        } => {
            for c in cases {
                for s in &c.body {
                    collect_stmt_params(s, out);
                }
            }
            if let Some(d) = default_body {
                for s in d {
                    collect_stmt_params(s, out);
                }
            }
        }
        IrStmt::DefCal(dc) => {
            for p in &dc.params {
                p.free_params(out);
            }
        }
        _ => {}
    }
}

fn bind_stmt(stmt: IrStmt, bindings: &BTreeMap<String, f64>) -> IrStmt {
    match stmt {
        IrStmt::Gate(mut g) => {
            g.params = g.params.into_iter().map(|p| p.bind(bindings)).collect();
            IrStmt::Gate(g)
        }
        IrStmt::If {
            cond,
            then_body,
            else_body,
        } => IrStmt::If {
            cond,
            then_body: then_body
                .into_iter()
                .map(|s| bind_stmt(s, bindings))
                .collect(),
            else_body: else_body
                .into_iter()
                .map(|s| bind_stmt(s, bindings))
                .collect(),
        },
        IrStmt::For {
            var,
            var_type,
            start,
            step,
            end,
            body,
        } => IrStmt::For {
            var,
            var_type,
            start,
            step,
            end,
            body: body.into_iter().map(|s| bind_stmt(s, bindings)).collect(),
        },
        IrStmt::While { cond, body } => IrStmt::While {
            cond,
            body: body.into_iter().map(|s| bind_stmt(s, bindings)).collect(),
        },
        IrStmt::Switch {
            expr,
            cases,
            default_body,
        } => IrStmt::Switch {
            expr,
            cases: cases
                .into_iter()
                .map(|c| SwitchCase {
                    labels: c.labels,
                    body: c.body.into_iter().map(|s| bind_stmt(s, bindings)).collect(),
                })
                .collect(),
            default_body: default_body
                .map(|b| b.into_iter().map(|s| bind_stmt(s, bindings)).collect()),
        },
        IrStmt::DefCal(mut dc) => {
            dc.params = dc.params.into_iter().map(|p| p.bind(bindings)).collect();
            IrStmt::DefCal(dc)
        }
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Pauli Observable & Exact Statevector Evaluator (for Parameter-Shift & Adjoint)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PauliAxis {
    X,
    Y,
    Z,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PauliObservable {
    pub terms: Vec<(f64, Vec<(usize, PauliAxis)>)>,
}

#[derive(Debug, Clone)]
enum FlatOp {
    H(usize),
    X(usize),
    Y(usize),
    Z(usize),
    S(usize),
    Sdg(usize),
    T(usize),
    Tdg(usize),
    Sx(usize),
    Sxdg(usize),
    Rx(usize),
    Ry(usize),
    Rz(usize),
    Cx(usize, usize),
    Cy(usize, usize),
    Cz(usize, usize),
    Swap(usize, usize),
    Iswap(usize, usize),
    Rxx(usize, usize),
    Ryy(usize, usize),
    Rzz(usize, usize),
}

#[derive(Debug, Clone)]
struct FlatGate {
    op: FlatOp,
    angle: SymExpr,
}

impl FlatGate {
    fn is_parameterized(&self) -> bool {
        matches!(
            self.op,
            FlatOp::Rx(_)
                | FlatOp::Ry(_)
                | FlatOp::Rz(_)
                | FlatOp::Rxx(_, _)
                | FlatOp::Ryy(_, _)
                | FlatOp::Rzz(_, _)
        )
    }
}

fn flatten_unitary_circuit(ir: &QuantumCircuitIr) -> Result<(usize, Vec<FlatGate>), String> {
    let mut reg_offsets: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut total = 0usize;
    for r in &ir.quantum_regs {
        if r.kind != QuantumRegKind::Qubit {
            return Err("statevector differentiation supports qubit registers only".into());
        }
        reg_offsets.insert(r.name.clone(), (total, r.size));
        total += r.size;
    }
    let gate_map: BTreeMap<String, &GateDef> =
        ir.gate_defs.iter().map(|g| (g.name.clone(), g)).collect();
    let mut out = Vec::new();
    let empty_qmap = BTreeMap::new();
    let empty_pmap = BTreeMap::new();
    for stmt in &ir.body {
        match stmt {
            IrStmt::Gate(call) => {
                let mut q_indices = Vec::with_capacity(call.qubits.len());
                for qo in &call.qubits {
                    let q = match qo {
                        QuantumOperand::Reg {
                            name,
                            index: Some(i),
                        } => {
                            let (off, sz) = reg_offsets
                                .get(name)
                                .ok_or_else(|| format!("unknown register '{name}'"))?;
                            if *i >= *sz {
                                return Err(format!("qubit {name}[{i}] out of bounds"));
                            }
                            off + i
                        }
                        QuantumOperand::Reg { name, index: None } => {
                            let (off, sz) = reg_offsets
                                .get(name)
                                .ok_or_else(|| format!("unknown register '{name}'"))?;
                            if *sz != 1 {
                                return Err(format!(
                                    "differentiation requires indexed qubit operand for '{name}'"
                                ));
                            }
                            *off
                        }
                        QuantumOperand::Hardware(i) => *i,
                    };
                    q_indices.push(q);
                }
                expand_gate_call(
                    &call.name,
                    &call.params,
                    &q_indices,
                    &gate_map,
                    &empty_pmap,
                    &empty_qmap,
                    0,
                    &mut out,
                )?;
            }
            IrStmt::Barrier { .. } => {}
            other => {
                return Err(format!(
                    "differentiation supports pure unitary gate circuits only, got {other:?}"
                ));
            }
        }
    }
    Ok((total, out))
}

#[allow(clippy::too_many_arguments)]
fn expand_gate_call(
    name: &str,
    params: &[SymExpr],
    qubits: &[usize],
    gate_defs: &BTreeMap<String, &GateDef>,
    parent_pmap: &BTreeMap<String, SymExpr>,
    parent_qmap: &BTreeMap<String, usize>,
    depth: usize,
    out: &mut Vec<FlatGate>,
) -> Result<(), String> {
    if depth > 16 {
        return Err("custom gate expansion depth limit exceeded (recursive gate?)".into());
    }
    let resolved_params: Vec<SymExpr> = params.iter().map(|p| p.subst(parent_pmap)).collect();
    if let Some(def) = gate_defs.get(name) {
        if def.params.len() != resolved_params.len() || def.qubits.len() != qubits.len() {
            return Err(format!("arity mismatch calling custom gate '{name}'"));
        }
        let mut local_p = BTreeMap::new();
        for (k, v) in def.params.iter().zip(resolved_params) {
            local_p.insert(k.clone(), v);
        }
        let mut local_q = BTreeMap::new();
        for (k, &v) in def.qubits.iter().zip(qubits) {
            local_q.insert(k.clone(), v);
        }
        for s in &def.body {
            match s {
                IrStmt::Gate(inner) => {
                    let qs: Vec<usize> = inner
                        .qubits
                        .iter()
                        .map(|qo| match qo {
                            QuantumOperand::Reg { name, index: None } => local_q
                                .get(name)
                                .copied()
                                .or_else(|| parent_qmap.get(name).copied())
                                .ok_or_else(|| format!("unknown gate qubit '{name}'")),
                            _ => Err("custom gate body expects formal qubit identifiers".into()),
                        })
                        .collect::<Result<_, _>>()?;
                    expand_gate_call(
                        &inner.name,
                        &inner.params,
                        &qs,
                        gate_defs,
                        &local_p,
                        &local_q,
                        depth + 1,
                        out,
                    )?;
                }
                IrStmt::Barrier { .. } => {}
                _ => return Err("custom gate body must contain gates only".into()),
            }
        }
        return Ok(());
    }
    let zero = SymExpr::Const(0.0);
    let push = |out: &mut Vec<FlatGate>, op: FlatOp, angle: SymExpr| {
        out.push(FlatGate { op, angle });
    };
    let half = |e: &SymExpr| SymExpr::Div(Box::new(e.clone()), Box::new(SymExpr::Const(2.0)));
    let neg_half = |e: &SymExpr| SymExpr::Neg(Box::new(half(e)));
    match name {
        "id" => {}
        "h" => push(out, FlatOp::H(qubits[0]), zero),
        "x" => push(out, FlatOp::X(qubits[0]), zero),
        "y" => push(out, FlatOp::Y(qubits[0]), zero),
        "z" => push(out, FlatOp::Z(qubits[0]), zero),
        "s" => push(out, FlatOp::S(qubits[0]), zero),
        "sdg" => push(out, FlatOp::Sdg(qubits[0]), zero),
        "t" => push(out, FlatOp::T(qubits[0]), zero),
        "tdg" => push(out, FlatOp::Tdg(qubits[0]), zero),
        "sx" => push(out, FlatOp::Sx(qubits[0]), zero),
        "sxdg" => push(out, FlatOp::Sxdg(qubits[0]), zero),
        "rx" => push(out, FlatOp::Rx(qubits[0]), resolved_params[0].clone()),
        "ry" => push(out, FlatOp::Ry(qubits[0]), resolved_params[0].clone()),
        "rz" | "p" | "u1" | "phase" => push(out, FlatOp::Rz(qubits[0]), resolved_params[0].clone()),
        "u2" => {
            push(out, FlatOp::Rz(qubits[0]), resolved_params[1].clone());
            push(
                out,
                FlatOp::Ry(qubits[0]),
                SymExpr::Div(Box::new(SymExpr::Pi), Box::new(SymExpr::Const(2.0))),
            );
            push(out, FlatOp::Rz(qubits[0]), resolved_params[0].clone());
        }
        "u3" | "u" => {
            push(out, FlatOp::Rz(qubits[0]), resolved_params[2].clone());
            push(out, FlatOp::Ry(qubits[0]), resolved_params[0].clone());
            push(out, FlatOp::Rz(qubits[0]), resolved_params[1].clone());
        }
        "cx" => push(out, FlatOp::Cx(qubits[0], qubits[1]), zero),
        "cy" => push(out, FlatOp::Cy(qubits[0], qubits[1]), zero),
        "cz" => push(out, FlatOp::Cz(qubits[0], qubits[1]), zero),
        "swap" => push(out, FlatOp::Swap(qubits[0], qubits[1]), zero),
        "iswap" => push(out, FlatOp::Iswap(qubits[0], qubits[1]), zero),
        "rxx" => push(
            out,
            FlatOp::Rxx(qubits[0], qubits[1]),
            resolved_params[0].clone(),
        ),
        "ryy" => push(
            out,
            FlatOp::Ryy(qubits[0], qubits[1]),
            resolved_params[0].clone(),
        ),
        "rzz" => push(
            out,
            FlatOp::Rzz(qubits[0], qubits[1]),
            resolved_params[0].clone(),
        ),
        "crz" | "cp" | "cu1" | "cphase" => {
            let a = &resolved_params[0];
            push(out, FlatOp::Rz(qubits[1]), half(a));
            push(out, FlatOp::Cx(qubits[0], qubits[1]), zero.clone());
            push(out, FlatOp::Rz(qubits[1]), neg_half(a));
            push(out, FlatOp::Cx(qubits[0], qubits[1]), zero);
            if matches!(name, "cp" | "cu1" | "cphase") {
                push(out, FlatOp::Rz(qubits[0]), half(a));
            }
        }
        other => {
            return Err(format!(
                "gate '{other}' is not supported by unitary differentiator"
            ))
        }
    }
    Ok(())
}

pub fn eval_expectation_ir(
    ir: &QuantumCircuitIr,
    bindings: &BTreeMap<String, f64>,
    obs: &PauliObservable,
) -> Result<f64, String> {
    let (n_qubits, gates) = flatten_unitary_circuit(ir)?;
    let angles: Vec<f64> = gates
        .iter()
        .map(|g| g.angle.eval(bindings).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    eval_flat_expectation(n_qubits, &gates, &angles, obs)
}

fn eval_flat_expectation(
    n_qubits: usize,
    gates: &[FlatGate],
    angles: &[f64],
    obs: &PauliObservable,
) -> Result<f64, String> {
    if n_qubits > 16 {
        return Err(format!(
            "exact expectation evaluator limited to <= 16 qubits (got {n_qubits})"
        ));
    }
    let dim = 1usize << n_qubits;
    let mut re = vec![0.0_f64; dim];
    let mut im = vec![0.0_f64; dim];
    re[0] = 1.0;
    for (g, &a) in gates.iter().zip(angles) {
        apply_flat_gate(&mut re, &mut im, g, a, false);
    }
    let mut ore = vec![0.0_f64; dim];
    let mut oim = vec![0.0_f64; dim];
    apply_pauli_observable(&re, &im, &mut ore, &mut oim, obs)?;
    let mut val = 0.0_f64;
    for i in 0..dim {
        val += re[i] * ore[i] + im[i] * oim[i];
    }
    Ok(val)
}

fn apply_1q_matrix(re: &mut [f64], im: &mut [f64], q: usize, m: [(f64, f64); 4]) {
    let step = 1usize << q;
    let stride = step << 1;
    let (m00r, m00i) = m[0];
    let (m01r, m01i) = m[1];
    let (m10r, m10i) = m[2];
    let (m11r, m11i) = m[3];
    let mut base = 0usize;
    while base < re.len() {
        for off in 0..step {
            let i0 = base + off;
            let i1 = i0 + step;
            let a0r = re[i0];
            let a0i = im[i0];
            let a1r = re[i1];
            let a1i = im[i1];
            re[i0] = m00r * a0r - m00i * a0i + m01r * a1r - m01i * a1i;
            im[i0] = m00r * a0i + m00i * a0r + m01r * a1i + m01i * a1r;
            re[i1] = m10r * a0r - m10i * a0i + m11r * a1r - m11i * a1i;
            im[i1] = m10r * a0i + m10i * a0r + m11r * a1i + m11i * a1r;
        }
        base += stride;
    }
}

fn apply_flat_gate(re: &mut [f64], im: &mut [f64], g: &FlatGate, angle: f64, dag: bool) {
    let a = if dag { -angle } else { angle };
    let f = std::f64::consts::FRAC_1_SQRT_2;
    let dim = re.len();
    match g.op {
        FlatOp::H(q) => apply_1q_matrix(re, im, q, [(f, 0.0), (f, 0.0), (f, 0.0), (-f, 0.0)]),
        FlatOp::X(q) => {
            apply_1q_matrix(re, im, q, [(0.0, 0.0), (1.0, 0.0), (1.0, 0.0), (0.0, 0.0)])
        }
        FlatOp::Y(q) => {
            apply_1q_matrix(re, im, q, [(0.0, 0.0), (0.0, -1.0), (0.0, 1.0), (0.0, 0.0)])
        }
        FlatOp::Z(q) => {
            apply_1q_matrix(re, im, q, [(1.0, 0.0), (0.0, 0.0), (0.0, 0.0), (-1.0, 0.0)])
        }
        FlatOp::S(q) => {
            let s = if dag { -1.0 } else { 1.0 };
            apply_1q_matrix(re, im, q, [(1.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, s)]);
        }
        FlatOp::Sdg(q) => {
            let s = if dag { 1.0 } else { -1.0 };
            apply_1q_matrix(re, im, q, [(1.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, s)]);
        }
        FlatOp::T(q) => {
            let ph = if dag { -PI / 4.0 } else { PI / 4.0 };
            apply_1q_matrix(
                re,
                im,
                q,
                [(1.0, 0.0), (0.0, 0.0), (0.0, 0.0), (ph.cos(), ph.sin())],
            );
        }
        FlatOp::Tdg(q) => {
            let ph = if dag { PI / 4.0 } else { -PI / 4.0 };
            apply_1q_matrix(
                re,
                im,
                q,
                [(1.0, 0.0), (0.0, 0.0), (0.0, 0.0), (ph.cos(), ph.sin())],
            );
        }
        FlatOp::Sx(q) => {
            let s = if dag { -0.5 } else { 0.5 };
            apply_1q_matrix(re, im, q, [(0.5, s), (0.5, -s), (0.5, -s), (0.5, s)]);
        }
        FlatOp::Sxdg(q) => {
            let s = if dag { 0.5 } else { -0.5 };
            apply_1q_matrix(re, im, q, [(0.5, s), (0.5, -s), (0.5, -s), (0.5, s)]);
        }
        FlatOp::Rx(q) => {
            let c = (0.5 * a).cos();
            let s = (0.5 * a).sin();
            apply_1q_matrix(re, im, q, [(c, 0.0), (0.0, -s), (0.0, -s), (c, 0.0)]);
        }
        FlatOp::Ry(q) => {
            let c = (0.5 * a).cos();
            let s = (0.5 * a).sin();
            apply_1q_matrix(re, im, q, [(c, 0.0), (-s, 0.0), (s, 0.0), (c, 0.0)]);
        }
        FlatOp::Rz(q) => {
            let c = (0.5 * a).cos();
            let s = (0.5 * a).sin();
            apply_1q_matrix(re, im, q, [(c, -s), (0.0, 0.0), (0.0, 0.0), (c, s)]);
        }
        FlatOp::Cx(c, t) => {
            let cm = 1usize << c;
            let tm = 1usize << t;
            for i in 0..dim {
                if (i & cm) != 0 && (i & tm) == 0 {
                    let j = i | tm;
                    re.swap(i, j);
                    im.swap(i, j);
                }
            }
        }
        FlatOp::Cy(c, t) => {
            let cm = 1usize << c;
            let tm = 1usize << t;
            for i in 0..dim {
                if (i & cm) != 0 && (i & tm) == 0 {
                    let j = i | tm;
                    let a0r = re[i];
                    let a0i = im[i];
                    let a1r = re[j];
                    let a1i = im[j];
                    re[i] = a1i;
                    im[i] = -a1r;
                    re[j] = -a0i;
                    im[j] = a0r;
                }
            }
        }
        FlatOp::Cz(c, t) => {
            let m = (1usize << c) | (1usize << t);
            for i in 0..dim {
                if (i & m) == m {
                    re[i] = -re[i];
                    im[i] = -im[i];
                }
            }
        }
        FlatOp::Swap(q0, q1) => {
            let m0 = 1usize << q0;
            let m1 = 1usize << q1;
            for i in 0..dim {
                if (i & m0) != 0 && (i & m1) == 0 {
                    let j = (i ^ m0) | m1;
                    re.swap(i, j);
                    im.swap(i, j);
                }
            }
        }
        FlatOp::Iswap(q0, q1) => {
            let m0 = 1usize << q0;
            let m1 = 1usize << q1;
            let s = if dag { -1.0 } else { 1.0 };
            for i in 0..dim {
                if (i & m0) != 0 && (i & m1) == 0 {
                    let j = (i ^ m0) | m1;
                    let a0r = re[i];
                    let a0i = im[i];
                    let a1r = re[j];
                    let a1i = im[j];
                    re[i] = -s * a1i;
                    im[i] = s * a1r;
                    re[j] = -s * a0i;
                    im[j] = s * a0r;
                }
            }
        }
        FlatOp::Rxx(q0, q1) => {
            let c = (0.5 * a).cos();
            let s = (0.5 * a).sin();
            let m0 = 1usize << q0;
            let m1 = 1usize << q1;
            let both = m0 | m1;
            for i in 0..dim {
                if (i & m0) == 0 {
                    let j = i ^ both;
                    if j > i {
                        let ar = re[i];
                        let ai = im[i];
                        let br = re[j];
                        let bi = im[j];
                        re[i] = c * ar + s * bi;
                        im[i] = c * ai - s * br;
                        re[j] = c * br + s * ai;
                        im[j] = c * bi - s * ar;
                    }
                }
            }
        }
        FlatOp::Ryy(q0, q1) => {
            let c = (0.5 * a).cos();
            let s = (0.5 * a).sin();
            let m0 = 1usize << q0;
            let m1 = 1usize << q1;
            let both = m0 | m1;
            for i in 0..dim {
                if (i & m0) == 0 {
                    let j = i ^ both;
                    if j > i {
                        let same = ((i & m1) != 0) == ((i & m0) != 0);
                        let sign = if same { -1.0 } else { 1.0 };
                        let ar = re[i];
                        let ai = im[i];
                        let br = re[j];
                        let bi = im[j];
                        // Y⊗Y|00> = -|11>, Y⊗Y|01> = +|10>
                        re[i] = c * ar + sign * s * bi;
                        im[i] = c * ai - sign * s * br;
                        re[j] = c * br + sign * s * ai;
                        im[j] = c * bi - sign * s * ar;
                    }
                }
            }
        }
        FlatOp::Rzz(q0, q1) => {
            let c = (0.5 * a).cos();
            let s = (0.5 * a).sin();
            let m0 = 1usize << q0;
            let m1 = 1usize << q1;
            for i in 0..dim {
                let b0 = (i & m0) != 0;
                let b1 = (i & m1) != 0;
                let ph_im = if b0 == b1 { -s } else { s };
                let ar = re[i];
                let ai = im[i];
                re[i] = c * ar - ph_im * ai;
                im[i] = c * ai + ph_im * ar;
            }
        }
    }
}

fn apply_generator(
    g: &FlatGate,
    in_re: &[f64],
    in_im: &[f64],
    out_re: &mut [f64],
    out_im: &mut [f64],
) {
    let dim = in_re.len();
    out_re.copy_from_slice(in_re);
    out_im.copy_from_slice(in_im);
    match g.op {
        FlatOp::Rx(q) => apply_1q_matrix(
            out_re,
            out_im,
            q,
            [(0.0, 0.0), (1.0, 0.0), (1.0, 0.0), (0.0, 0.0)],
        ),
        FlatOp::Ry(q) => apply_1q_matrix(
            out_re,
            out_im,
            q,
            [(0.0, 0.0), (0.0, -1.0), (0.0, 1.0), (0.0, 0.0)],
        ),
        FlatOp::Rz(q) => apply_1q_matrix(
            out_re,
            out_im,
            q,
            [(1.0, 0.0), (0.0, 0.0), (0.0, 0.0), (-1.0, 0.0)],
        ),
        FlatOp::Rxx(q0, q1) => {
            let m = (1usize << q0) | (1usize << q1);
            for i in 0..dim {
                let j = i ^ m;
                out_re[i] = in_re[j];
                out_im[i] = in_im[j];
            }
        }
        FlatOp::Ryy(q0, q1) => {
            let m0 = 1usize << q0;
            let m1 = 1usize << q1;
            let m = m0 | m1;
            for i in 0..dim {
                let j = i ^ m;
                let same = ((j & m0) != 0) == ((j & m1) != 0);
                let s = if same { -1.0 } else { 1.0 };
                out_re[i] = s * in_re[j];
                out_im[i] = s * in_im[j];
            }
        }
        FlatOp::Rzz(q0, q1) => {
            let m0 = 1usize << q0;
            let m1 = 1usize << q1;
            for i in 0..dim {
                let same = ((i & m0) != 0) == ((i & m1) != 0);
                let s = if same { 1.0 } else { -1.0 };
                out_re[i] = s * in_re[i];
                out_im[i] = s * in_im[i];
            }
        }
        _ => {
            out_re.fill(0.0);
            out_im.fill(0.0);
        }
    }
}

fn apply_pauli_observable(
    in_re: &[f64],
    in_im: &[f64],
    out_re: &mut [f64],
    out_im: &mut [f64],
    obs: &PauliObservable,
) -> Result<(), String> {
    let dim = in_re.len();
    out_re.fill(0.0);
    out_im.fill(0.0);
    let mut tr = vec![0.0_f64; dim];
    let mut ti = vec![0.0_f64; dim];
    for (coeff, paulis) in &obs.terms {
        if !coeff.is_finite() {
            return Err("non-finite coefficient in PauliObservable".into());
        }
        tr.copy_from_slice(in_re);
        ti.copy_from_slice(in_im);
        for &(q, axis) in paulis {
            if (1usize << q) >= dim {
                return Err(format!("observable qubit {q} out of bounds"));
            }
            match axis {
                PauliAxis::X => apply_1q_matrix(
                    &mut tr,
                    &mut ti,
                    q,
                    [(0.0, 0.0), (1.0, 0.0), (1.0, 0.0), (0.0, 0.0)],
                ),
                PauliAxis::Y => apply_1q_matrix(
                    &mut tr,
                    &mut ti,
                    q,
                    [(0.0, 0.0), (0.0, -1.0), (0.0, 1.0), (0.0, 0.0)],
                ),
                PauliAxis::Z => apply_1q_matrix(
                    &mut tr,
                    &mut ti,
                    q,
                    [(1.0, 0.0), (0.0, 0.0), (0.0, 0.0), (-1.0, 0.0)],
                ),
            }
        }
        for i in 0..dim {
            out_re[i] += coeff * tr[i];
            out_im[i] += coeff * ti[i];
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Lexer with Exact 1-Based (line, col) Spans
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum TokKind {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    HardwareQubit(usize),
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Semi,
    Comma,
    Colon,
    Arrow,
    Eq,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Amp,
    Pipe,
    Caret,
    Bang,
    Tilde,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokKind,
    span: SrcSpan,
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src: src.as_bytes(),
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek2(&self) -> Option<u8> {
        self.src.get(self.pos + 1).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(b)
    }

    fn span(&self) -> SrcSpan {
        SrcSpan {
            line: self.line,
            col: self.col,
        }
    }

    fn skip_ws_and_comments(&mut self) -> Result<(), IrDiagnostic> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => {
                    self.bump();
                }
                Some(b'/') if self.peek2() == Some(b'/') => {
                    while let Some(b) = self.bump() {
                        if b == b'\n' {
                            break;
                        }
                    }
                }
                Some(b'/') if self.peek2() == Some(b'*') => {
                    let s = self.span();
                    self.bump();
                    self.bump();
                    let mut closed = false;
                    while let Some(b) = self.bump() {
                        if b == b'*' && self.peek() == Some(b'/') {
                            self.bump();
                            closed = true;
                            break;
                        }
                    }
                    if !closed {
                        return Err(IrDiagnostic::new(
                            s.line,
                            s.col,
                            "E_SYNTAX",
                            "unterminated block comment",
                        ));
                    }
                }
                _ => break,
            }
        }
        Ok(())
    }

    fn read_raw_block(&mut self) -> Result<(String, SrcSpan), IrDiagnostic> {
        self.skip_ws_and_comments()?;
        let open_span = self.span();
        if self.peek() != Some(b'{') {
            return Err(IrDiagnostic::new(
                open_span.line,
                open_span.col,
                "E_SYNTAX",
                "expected '{' to start calibration block",
            ));
        }
        self.bump();
        let start = self.pos;
        let mut depth = 1usize;
        let mut in_str = false;
        while let Some(b) = self.peek() {
            if in_str {
                if b == b'\\' {
                    self.bump();
                    self.bump();
                    continue;
                }
                if b == b'"' {
                    in_str = false;
                }
                self.bump();
                continue;
            }
            match b {
                b'"' => {
                    in_str = true;
                    self.bump();
                }
                b'/' if self.peek2() == Some(b'/') => {
                    while let Some(c) = self.bump() {
                        if c == b'\n' {
                            break;
                        }
                    }
                }
                b'{' => {
                    depth += 1;
                    self.bump();
                }
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        let raw =
                            std::str::from_utf8(&self.src[start..self.pos]).map_err(|_| {
                                IrDiagnostic::new(
                                    open_span.line,
                                    open_span.col,
                                    "E_SYNTAX",
                                    "invalid UTF-8 in block",
                                )
                            })?;
                        self.bump();
                        let normalized = raw
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .collect::<Vec<_>>()
                            .join("\n");
                        return Ok((normalized, open_span));
                    }
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
        Err(IrDiagnostic::new(
            open_span.line,
            open_span.col,
            "E_SYNTAX",
            "unterminated '{' block",
        ))
    }

    fn next_token(&mut self) -> Result<Token, IrDiagnostic> {
        self.skip_ws_and_comments()?;
        let span = self.span();
        let Some(b) = self.peek() else {
            return Ok(Token {
                kind: TokKind::Eof,
                span,
            });
        };
        let simple = |tok: TokKind, lex: &mut Lexer<'a>| {
            lex.bump();
            Ok(Token { kind: tok, span })
        };
        match b {
            b'{' => simple(TokKind::LBrace, self),
            b'}' => simple(TokKind::RBrace, self),
            b'(' => simple(TokKind::LParen, self),
            b')' => simple(TokKind::RParen, self),
            b'[' => simple(TokKind::LBracket, self),
            b']' => simple(TokKind::RBracket, self),
            b';' => simple(TokKind::Semi, self),
            b',' => simple(TokKind::Comma, self),
            b':' => simple(TokKind::Colon, self),
            b'+' => simple(TokKind::Plus, self),
            b'*' => simple(TokKind::Star, self),
            b'/' => simple(TokKind::Slash, self),
            b'&' => simple(TokKind::Amp, self),
            b'|' => simple(TokKind::Pipe, self),
            b'^' => simple(TokKind::Caret, self),
            b'~' => simple(TokKind::Tilde, self),
            b'-' => {
                self.bump();
                if self.peek() == Some(b'>') {
                    self.bump();
                    Ok(Token {
                        kind: TokKind::Arrow,
                        span,
                    })
                } else {
                    Ok(Token {
                        kind: TokKind::Minus,
                        span,
                    })
                }
            }
            b'=' => {
                self.bump();
                if self.peek() == Some(b'=') {
                    self.bump();
                    Ok(Token {
                        kind: TokKind::EqEq,
                        span,
                    })
                } else {
                    Ok(Token {
                        kind: TokKind::Eq,
                        span,
                    })
                }
            }
            b'!' => {
                self.bump();
                if self.peek() == Some(b'=') {
                    self.bump();
                    Ok(Token {
                        kind: TokKind::BangEq,
                        span,
                    })
                } else {
                    Ok(Token {
                        kind: TokKind::Bang,
                        span,
                    })
                }
            }
            b'<' => {
                self.bump();
                if self.peek() == Some(b'=') {
                    self.bump();
                    Ok(Token {
                        kind: TokKind::Le,
                        span,
                    })
                } else {
                    Ok(Token {
                        kind: TokKind::Lt,
                        span,
                    })
                }
            }
            b'>' => {
                self.bump();
                if self.peek() == Some(b'=') {
                    self.bump();
                    Ok(Token {
                        kind: TokKind::Ge,
                        span,
                    })
                } else {
                    Ok(Token {
                        kind: TokKind::Gt,
                        span,
                    })
                }
            }
            b'"' => {
                self.bump();
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if c == b'"' {
                        let s = std::str::from_utf8(&self.src[start..self.pos]).map_err(|_| {
                            IrDiagnostic::new(
                                span.line,
                                span.col,
                                "E_SYNTAX",
                                "invalid UTF-8 string",
                            )
                        })?;
                        self.bump();
                        return Ok(Token {
                            kind: TokKind::Str(s.to_string()),
                            span,
                        });
                    }
                    if c == b'\n' {
                        break;
                    }
                    self.bump();
                }
                Err(IrDiagnostic::new(
                    span.line,
                    span.col,
                    "E_SYNTAX",
                    "unterminated string literal",
                ))
            }
            b'$' => {
                self.bump();
                let start = self.pos;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.bump();
                }
                let digits = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("");
                let idx = digits.parse::<usize>().map_err(|_| {
                    IrDiagnostic::new(
                        span.line,
                        span.col,
                        "E_SYNTAX",
                        "invalid hardware qubit index",
                    )
                })?;
                Ok(Token {
                    kind: TokKind::HardwareQubit(idx),
                    span,
                })
            }
            c if c.is_ascii_digit() => {
                let start = self.pos;
                let mut is_float = false;
                while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                    self.bump();
                }
                if self.peek() == Some(b'.') && self.peek2().is_some_and(|ch| ch.is_ascii_digit()) {
                    is_float = true;
                    self.bump();
                    while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                        self.bump();
                    }
                }
                if matches!(self.peek(), Some(b'e' | b'E')) {
                    is_float = true;
                    self.bump();
                    if matches!(self.peek(), Some(b'+' | b'-')) {
                        self.bump();
                    }
                    while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                        self.bump();
                    }
                }
                let text = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("");
                if is_float {
                    let v = text.parse::<f64>().map_err(|_| {
                        IrDiagnostic::new(
                            span.line,
                            span.col,
                            "E_SYNTAX",
                            format!("invalid float '{text}'"),
                        )
                    })?;
                    Ok(Token {
                        kind: TokKind::Float(v),
                        span,
                    })
                } else {
                    let v = text.parse::<i64>().map_err(|_| {
                        IrDiagnostic::new(
                            span.line,
                            span.col,
                            "E_SYNTAX",
                            format!("invalid integer '{text}'"),
                        )
                    })?;
                    Ok(Token {
                        kind: TokKind::Int(v),
                        span,
                    })
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = self.pos;
                while self
                    .peek()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
                {
                    self.bump();
                }
                let ident = std::str::from_utf8(&self.src[start..self.pos]).unwrap_or("");
                Ok(Token {
                    kind: TokKind::Ident(ident.to_string()),
                    span,
                })
            }
            other => Err(IrDiagnostic::new(
                span.line,
                span.col,
                "E_SYNTAX",
                format!("unexpected character '{}'", other as char),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Built-in Gate Signatures
// ---------------------------------------------------------------------------

fn builtin_gate_sig(name: &str) -> Option<(usize, usize)> {
    // Returns (param_arity, qubit_arity)
    Some(match name {
        "id" | "x" | "y" | "z" | "h" | "s" | "sdg" | "t" | "tdg" | "sx" | "sxdg" => (0, 1),
        "rx" | "ry" | "rz" | "p" | "u1" | "phase" => (1, 1),
        "u2" => (2, 1),
        "u3" | "u" => (3, 1),
        "cx" | "cy" | "cz" | "ch" | "swap" | "iswap" | "ecr" => (0, 2),
        "crx" | "cry" | "crz" | "cp" | "cu1" | "cphase" | "rxx" | "ryy" | "rzz" => (1, 2),
        "cu" => (4, 2),
        "ccx" | "cswap" | "toffoli" => (0, 3),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Recursive-Descent Parser + Span-Accurate Static Validator
// ---------------------------------------------------------------------------

struct Scope {
    quantum_regs: BTreeMap<String, (QuantumRegKind, usize)>,
    classical_regs: BTreeMap<String, ClassicalType>,
    scalar_params: BTreeSet<String>,
    gate_defs: BTreeMap<String, (usize, usize)>,
    subroutines: BTreeMap<String, usize>,
    defcals: BTreeMap<String, (usize, usize)>,
    in_gate_def: bool,
    gate_params: BTreeSet<String>,
    gate_qubits: BTreeSet<String>,
    loop_vars: BTreeSet<String>,
}

impl Scope {
    fn new() -> Self {
        Self {
            quantum_regs: BTreeMap::new(),
            classical_regs: BTreeMap::new(),
            scalar_params: BTreeSet::new(),
            gate_defs: BTreeMap::new(),
            subroutines: BTreeMap::new(),
            defcals: BTreeMap::new(),
            in_gate_def: false,
            gate_params: BTreeSet::new(),
            gate_qubits: BTreeSet::new(),
            loop_vars: BTreeSet::new(),
        }
    }
}

struct Parser<'a> {
    lex: Lexer<'a>,
    cur: Token,
    version: QasmVersion,
    scope: Scope,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Result<Self, IrDiagnostic> {
        let mut lex = Lexer::new(src);
        let cur = lex.next_token()?;
        Ok(Self {
            lex,
            cur,
            version: QasmVersion::V3,
            scope: Scope::new(),
        })
    }

    fn advance(&mut self) -> Result<Token, IrDiagnostic> {
        let next = self.lex.next_token()?;
        Ok(std::mem::replace(&mut self.cur, next))
    }

    fn expect_kind(&mut self, expected: &TokKind, desc: &str) -> Result<Token, IrDiagnostic> {
        if &self.cur.kind == expected {
            self.advance()
        } else {
            Err(IrDiagnostic::new(
                self.cur.span.line,
                self.cur.span.col,
                "E_SYNTAX",
                format!("expected {desc}, found {:?}", self.cur.kind),
            ))
        }
    }

    fn expect_ident(&mut self, desc: &str) -> Result<(String, SrcSpan), IrDiagnostic> {
        match &self.cur.kind {
            TokKind::Ident(_) => {
                let tok = self.advance()?;
                if let TokKind::Ident(s) = tok.kind {
                    Ok((s, tok.span))
                } else {
                    Err(IrDiagnostic::new(
                        tok.span.line,
                        tok.span.col,
                        "E_SYNTAX",
                        desc,
                    ))
                }
            }
            _ => Err(IrDiagnostic::new(
                self.cur.span.line,
                self.cur.span.col,
                "E_SYNTAX",
                format!("expected {desc}, found {:?}", self.cur.kind),
            )),
        }
    }

    fn expect_int(&mut self, desc: &str) -> Result<(i64, SrcSpan), IrDiagnostic> {
        match self.cur.kind {
            TokKind::Int(_) => {
                let tok = self.advance()?;
                if let TokKind::Int(v) = tok.kind {
                    Ok((v, tok.span))
                } else {
                    Err(IrDiagnostic::new(
                        tok.span.line,
                        tok.span.col,
                        "E_SYNTAX",
                        desc,
                    ))
                }
            }
            _ => Err(IrDiagnostic::new(
                self.cur.span.line,
                self.cur.span.col,
                "E_SYNTAX",
                format!("expected {desc}, found {:?}", self.cur.kind),
            )),
        }
    }

    fn parse_program(&mut self) -> Result<QuantumCircuitIr, IrDiagnostic> {
        let (kw, kw_span) = self.expect_ident("OPENQASM header")?;
        if kw != "OPENQASM" {
            return Err(IrDiagnostic::new(
                kw_span.line,
                kw_span.col,
                "E_SYNTAX",
                "expected OPENQASM version header",
            ));
        }
        let ver_tok = self.advance()?;
        self.version = match ver_tok.kind {
            TokKind::Float(v) if (v - 2.0).abs() < 1e-12 => QasmVersion::V2,
            TokKind::Float(v) if (v - 3.0).abs() < 1e-12 => QasmVersion::V3,
            TokKind::Int(3) => QasmVersion::V3,
            _ => {
                return Err(IrDiagnostic::new(
                    ver_tok.span.line,
                    ver_tok.span.col,
                    "E_SYNTAX",
                    "supported OpenQASM versions are 2.0 and 3.0",
                ));
            }
        };
        self.expect_kind(&TokKind::Semi, "';'")?;

        let mut ir = QuantumCircuitIr {
            version: self.version,
            includes: Vec::new(),
            defcal_grammar: None,
            quantum_regs: Vec::new(),
            classical_regs: Vec::new(),
            gate_defs: Vec::new(),
            subroutine_defs: Vec::new(),
            cal_blocks: Vec::new(),
            defcal_blocks: Vec::new(),
            body: Vec::new(),
        };

        while self.cur.kind != TokKind::Eof {
            let head_span = self.cur.span;
            if let TokKind::Ident(ref name) = self.cur.kind {
                let name = name.clone();
                match name.as_str() {
                    "include" => {
                        self.advance()?;
                        let tok = self.advance()?;
                        let TokKind::Str(path) = tok.kind else {
                            return Err(IrDiagnostic::new(
                                tok.span.line,
                                tok.span.col,
                                "E_SYNTAX",
                                "expected include filename string",
                            ));
                        };
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        ir.includes.push(path);
                        continue;
                    }
                    "defcalgrammar" => {
                        self.advance()?;
                        let tok = self.advance()?;
                        let TokKind::Str(g) = tok.kind else {
                            return Err(IrDiagnostic::new(
                                tok.span.line,
                                tok.span.col,
                                "E_SYNTAX",
                                "expected defcalgrammar string",
                            ));
                        };
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        ir.defcal_grammar = Some(g);
                        continue;
                    }
                    "qreg" => {
                        self.advance()?;
                        let (rname, rspan) = self.expect_ident("register name")?;
                        self.expect_kind(&TokKind::LBracket, "'['")?;
                        let (sz, sz_span) = self.expect_int("register size")?;
                        self.expect_kind(&TokKind::RBracket, "']'")?;
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        if sz <= 0 {
                            return Err(IrDiagnostic::new(
                                sz_span.line,
                                sz_span.col,
                                "E_SYNTAX",
                                "register size must be > 0",
                            ));
                        }
                        if self.scope.quantum_regs.contains_key(&rname) {
                            return Err(IrDiagnostic::new(
                                rspan.line,
                                rspan.col,
                                "E_DUP_REG",
                                format!("duplicate register '{rname}'"),
                            ));
                        }
                        self.scope
                            .quantum_regs
                            .insert(rname.clone(), (QuantumRegKind::Qubit, sz as usize));
                        ir.quantum_regs.push(QuantumRegDecl {
                            name: rname,
                            kind: QuantumRegKind::Qubit,
                            size: sz as usize,
                            bare_decl: false,
                        });
                        continue;
                    }
                    "creg" => {
                        self.advance()?;
                        let (rname, rspan) = self.expect_ident("register name")?;
                        self.expect_kind(&TokKind::LBracket, "'['")?;
                        let (sz, sz_span) = self.expect_int("register size")?;
                        self.expect_kind(&TokKind::RBracket, "']'")?;
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        if sz <= 0 {
                            return Err(IrDiagnostic::new(
                                sz_span.line,
                                sz_span.col,
                                "E_SYNTAX",
                                "register size must be > 0",
                            ));
                        }
                        if self.scope.classical_regs.contains_key(&rname) {
                            return Err(IrDiagnostic::new(
                                rspan.line,
                                rspan.col,
                                "E_DUP_REG",
                                format!("duplicate register '{rname}'"),
                            ));
                        }
                        let ty = ClassicalType::Bit {
                            width: sz as usize,
                            bare_decl: false,
                        };
                        self.scope.classical_regs.insert(rname.clone(), ty);
                        ir.classical_regs.push(ClassicalRegDecl {
                            name: rname,
                            ty,
                            is_input: false,
                            is_output: false,
                            init: None,
                        });
                        continue;
                    }
                    "qubit" => {
                        self.advance()?;
                        let (size, bare_decl) = if self.cur.kind == TokKind::LBracket {
                            self.advance()?;
                            let (sz, sz_span) = self.expect_int("qubit register size")?;
                            self.expect_kind(&TokKind::RBracket, "']'")?;
                            if sz <= 0 {
                                return Err(IrDiagnostic::new(
                                    sz_span.line,
                                    sz_span.col,
                                    "E_SYNTAX",
                                    "qubit register size must be > 0",
                                ));
                            }
                            (sz as usize, false)
                        } else {
                            (1, true)
                        };
                        let (rname, rspan) = self.expect_ident("qubit register name")?;
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        if self.scope.quantum_regs.contains_key(&rname) {
                            return Err(IrDiagnostic::new(
                                rspan.line,
                                rspan.col,
                                "E_DUP_REG",
                                format!("duplicate register '{rname}'"),
                            ));
                        }
                        self.scope
                            .quantum_regs
                            .insert(rname.clone(), (QuantumRegKind::Qubit, size));
                        ir.quantum_regs.push(QuantumRegDecl {
                            name: rname,
                            kind: QuantumRegKind::Qubit,
                            size,
                            bare_decl,
                        });
                        continue;
                    }
                    "qudit" => {
                        self.advance()?;
                        self.expect_kind(&TokKind::LBracket, "'['")?;
                        let (dim, d_span) = self.expect_int("qudit dimension")?;
                        if dim < 2 {
                            return Err(IrDiagnostic::new(
                                d_span.line,
                                d_span.col,
                                "E_SYNTAX",
                                "qudit dimension must be >= 2",
                            ));
                        }
                        let (size, bare_decl) = if self.cur.kind == TokKind::Comma {
                            self.advance()?;
                            let (sz, sz_span) = self.expect_int("qudit register size")?;
                            if sz <= 0 {
                                return Err(IrDiagnostic::new(
                                    sz_span.line,
                                    sz_span.col,
                                    "E_SYNTAX",
                                    "qudit register size must be > 0",
                                ));
                            }
                            (sz as usize, false)
                        } else {
                            (1, true)
                        };
                        self.expect_kind(&TokKind::RBracket, "']'")?;
                        let (rname, rspan) = self.expect_ident("qudit register name")?;
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        if self.scope.quantum_regs.contains_key(&rname) {
                            return Err(IrDiagnostic::new(
                                rspan.line,
                                rspan.col,
                                "E_DUP_REG",
                                format!("duplicate register '{rname}'"),
                            ));
                        }
                        let kind = QuantumRegKind::Qudit { dim: dim as usize };
                        self.scope.quantum_regs.insert(rname.clone(), (kind, size));
                        ir.quantum_regs.push(QuantumRegDecl {
                            name: rname,
                            kind,
                            size,
                            bare_decl,
                        });
                        continue;
                    }
                    "input" | "output" => {
                        let is_input = name == "input";
                        self.advance()?;
                        let ty = self.parse_classical_type()?;
                        let (rname, rspan) = self.expect_ident("variable name")?;
                        let init = if self.cur.kind == TokKind::Eq {
                            self.advance()?;
                            Some(self.parse_classical_expr()?)
                        } else {
                            None
                        };
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        if self.scope.classical_regs.contains_key(&rname) {
                            return Err(IrDiagnostic::new(
                                rspan.line,
                                rspan.col,
                                "E_DUP_REG",
                                format!("duplicate symbol '{rname}'"),
                            ));
                        }
                        self.scope.classical_regs.insert(rname.clone(), ty);
                        if ty.is_float() {
                            self.scope.scalar_params.insert(rname.clone());
                        }
                        ir.classical_regs.push(ClassicalRegDecl {
                            name: rname,
                            ty,
                            is_input,
                            is_output: !is_input,
                            init,
                        });
                        continue;
                    }
                    "bit" | "int" | "uint" | "float" | "bool" => {
                        let ty = self.parse_classical_type()?;
                        let (rname, rspan) = self.expect_ident("variable name")?;
                        let init = if self.cur.kind == TokKind::Eq {
                            self.advance()?;
                            Some(self.parse_classical_expr()?)
                        } else {
                            None
                        };
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        if self.scope.classical_regs.contains_key(&rname) {
                            return Err(IrDiagnostic::new(
                                rspan.line,
                                rspan.col,
                                "E_DUP_REG",
                                format!("duplicate symbol '{rname}'"),
                            ));
                        }
                        self.scope.classical_regs.insert(rname.clone(), ty);
                        if ty.is_float() {
                            self.scope.scalar_params.insert(rname.clone());
                        }
                        ir.classical_regs.push(ClassicalRegDecl {
                            name: rname,
                            ty,
                            is_input: false,
                            is_output: false,
                            init,
                        });
                        continue;
                    }
                    "gate" => {
                        let gdef = self.parse_gate_def()?;
                        self.scope
                            .gate_defs
                            .insert(gdef.name.clone(), (gdef.params.len(), gdef.qubits.len()));
                        ir.gate_defs.push(gdef);
                        continue;
                    }
                    "def" => {
                        let sdef = self.parse_subroutine_def()?;
                        self.scope
                            .subroutines
                            .insert(sdef.name.clone(), sdef.params.len());
                        ir.subroutine_defs.push(sdef);
                        continue;
                    }
                    "cal" => {
                        self.advance()?;
                        let body = self.read_block_re_sync()?;
                        ir.cal_blocks.push(body);
                        continue;
                    }
                    "defcal" => {
                        let dc = self.parse_defcal()?;
                        self.scope
                            .defcals
                            .insert(dc.name.clone(), (dc.params.len(), dc.qubits.len()));
                        ir.defcal_blocks.push(dc);
                        continue;
                    }
                    _ => {}
                }
            }
            let _ = head_span;
            let stmt = self.parse_stmt()?;
            ir.body.push(stmt);
        }
        Ok(ir)
    }

    fn read_block_re_sync(&mut self) -> Result<String, IrDiagnostic> {
        if self.cur.kind != TokKind::LBrace {
            return Err(IrDiagnostic::new(
                self.cur.span.line,
                self.cur.span.col,
                "E_SYNTAX",
                "expected '{' for cal/defcal block",
            ));
        }
        // Roll lexer back to the '{' token we already consumed into `self.cur`.
        // Re-scan directly from the byte offset of `self.cur`!
        let target_line = self.cur.span.line;
        let target_col = self.cur.span.col;
        let mut scan = Lexer::new(std::str::from_utf8(self.lex.src).unwrap_or(""));
        while scan.line < target_line || (scan.line == target_line && scan.col < target_col) {
            if scan.bump().is_none() {
                break;
            }
        }
        let (body, _) = scan.read_raw_block()?;
        self.lex = scan;
        self.cur = self.lex.next_token()?;
        Ok(body)
    }

    fn parse_classical_type(&mut self) -> Result<ClassicalType, IrDiagnostic> {
        let (kw, span) = self.expect_ident("classical type")?;
        match kw.as_str() {
            "bool" => Ok(ClassicalType::Bool),
            "bit" => {
                if self.cur.kind == TokKind::LBracket {
                    self.advance()?;
                    let (w, wsp) = self.expect_int("bit width")?;
                    self.expect_kind(&TokKind::RBracket, "']'")?;
                    if w <= 0 {
                        return Err(IrDiagnostic::new(
                            wsp.line,
                            wsp.col,
                            "E_SYNTAX",
                            "bit width must be > 0",
                        ));
                    }
                    Ok(ClassicalType::Bit {
                        width: w as usize,
                        bare_decl: false,
                    })
                } else {
                    Ok(ClassicalType::Bit {
                        width: 1,
                        bare_decl: true,
                    })
                }
            }
            "int" | "uint" | "float" => {
                let width = if self.cur.kind == TokKind::LBracket {
                    self.advance()?;
                    let (w, wsp) = self.expect_int("type width")?;
                    self.expect_kind(&TokKind::RBracket, "']'")?;
                    if w <= 0 {
                        return Err(IrDiagnostic::new(
                            wsp.line,
                            wsp.col,
                            "E_SYNTAX",
                            "type width must be > 0",
                        ));
                    }
                    Some(w as usize)
                } else {
                    None
                };
                Ok(match kw.as_str() {
                    "int" => ClassicalType::Int { width },
                    "uint" => ClassicalType::Uint { width },
                    _ => ClassicalType::Float { width },
                })
            }
            other => Err(IrDiagnostic::new(
                span.line,
                span.col,
                "E_SYNTAX",
                format!("unknown classical type '{other}'"),
            )),
        }
    }

    fn parse_gate_def(&mut self) -> Result<GateDef, IrDiagnostic> {
        self.advance()?; // gate
        let (name, _) = self.expect_ident("gate name")?;
        let mut params = Vec::new();
        if self.cur.kind == TokKind::LParen {
            self.advance()?;
            if self.cur.kind != TokKind::RParen {
                loop {
                    let (p, _) = self.expect_ident("gate parameter")?;
                    params.push(p);
                    if self.cur.kind == TokKind::Comma {
                        self.advance()?;
                    } else {
                        break;
                    }
                }
            }
            self.expect_kind(&TokKind::RParen, "')'")?;
        }
        let mut qubits = Vec::new();
        loop {
            let (q, _) = self.expect_ident("gate qubit parameter")?;
            qubits.push(q);
            if self.cur.kind == TokKind::Comma {
                self.advance()?;
            } else {
                break;
            }
        }
        let prev_in = self.scope.in_gate_def;
        let prev_p = std::mem::take(&mut self.scope.gate_params);
        let prev_q = std::mem::take(&mut self.scope.gate_qubits);
        self.scope.in_gate_def = true;
        self.scope.gate_params = params.iter().cloned().collect();
        self.scope.gate_qubits = qubits.iter().cloned().collect();
        let body = self.parse_block_stmts()?;
        self.scope.in_gate_def = prev_in;
        self.scope.gate_params = prev_p;
        self.scope.gate_qubits = prev_q;
        Ok(GateDef {
            name,
            params,
            qubits,
            body,
        })
    }

    fn parse_subroutine_def(&mut self) -> Result<SubroutineDef, IrDiagnostic> {
        self.advance()?; // def
        let (name, _) = self.expect_ident("subroutine name")?;
        self.expect_kind(&TokKind::LParen, "'('")?;
        let mut params = Vec::new();
        if self.cur.kind != TokKind::RParen {
            loop {
                let ty = self.parse_classical_type()?;
                let (pname, _) = self.expect_ident("parameter name")?;
                params.push((pname, ty));
                if self.cur.kind == TokKind::Comma {
                    self.advance()?;
                } else {
                    break;
                }
            }
        }
        self.expect_kind(&TokKind::RParen, "')'")?;
        let return_type = if self.cur.kind == TokKind::Arrow {
            self.advance()?;
            Some(self.parse_classical_type()?)
        } else {
            None
        };
        let saved_regs = self.scope.classical_regs.clone();
        for (pn, pt) in &params {
            self.scope.classical_regs.insert(pn.clone(), *pt);
        }
        let body = self.parse_block_stmts()?;
        self.scope.classical_regs = saved_regs;
        Ok(SubroutineDef {
            name,
            params,
            return_type,
            body,
        })
    }

    fn parse_defcal(&mut self) -> Result<DefCalBlock, IrDiagnostic> {
        self.advance()?; // defcal
        let (name, _) = self.expect_ident("defcal name")?;
        let mut params = Vec::new();
        if self.cur.kind == TokKind::LParen {
            self.advance()?;
            if self.cur.kind != TokKind::RParen {
                loop {
                    params.push(self.parse_sym_expr()?);
                    if self.cur.kind == TokKind::Comma {
                        self.advance()?;
                    } else {
                        break;
                    }
                }
            }
            self.expect_kind(&TokKind::RParen, "')'")?;
        }
        let mut qubits = Vec::new();
        while self.cur.kind != TokKind::LBrace {
            match &self.cur.kind {
                TokKind::HardwareQubit(idx) => {
                    qubits.push(QuantumOperand::Hardware(*idx));
                    self.advance()?;
                }
                TokKind::Ident(_) => {
                    let (q, _) = self.expect_ident("defcal qubit")?;
                    qubits.push(QuantumOperand::Reg {
                        name: q,
                        index: None,
                    });
                }
                _ => {
                    return Err(IrDiagnostic::new(
                        self.cur.span.line,
                        self.cur.span.col,
                        "E_SYNTAX",
                        "expected defcal qubit operand or '{'",
                    ));
                }
            }
            if self.cur.kind == TokKind::Comma {
                self.advance()?;
            }
        }
        let body = self.read_block_re_sync()?;
        Ok(DefCalBlock {
            name,
            params,
            qubits,
            body,
        })
    }

    fn parse_block_stmts(&mut self) -> Result<Vec<IrStmt>, IrDiagnostic> {
        self.expect_kind(&TokKind::LBrace, "'{'")?;
        let mut stmts = Vec::new();
        while self.cur.kind != TokKind::RBrace {
            if self.cur.kind == TokKind::Eof {
                return Err(IrDiagnostic::new(
                    self.cur.span.line,
                    self.cur.span.col,
                    "E_SYNTAX",
                    "unterminated '{' block",
                ));
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect_kind(&TokKind::RBrace, "'}'")?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<IrStmt, IrDiagnostic> {
        let start_span = self.cur.span;
        let (kw, _) = self.expect_ident("statement")?;
        match kw.as_str() {
            "cal" => {
                let body = self.read_block_re_sync()?;
                Ok(IrStmt::Cal { body })
            }
            "measure" => {
                let (qubit, _) = self.parse_quantum_operand(true)?;
                self.expect_kind(&TokKind::Arrow, "'->'")?;
                let (target, _) = self.parse_classical_operand(true)?;
                self.expect_kind(&TokKind::Semi, "';'")?;
                Ok(IrStmt::Measure {
                    qubit,
                    target,
                    arrow_syntax: true,
                })
            }
            "reset" => {
                let (qubit, _) = self.parse_quantum_operand(true)?;
                self.expect_kind(&TokKind::Semi, "';'")?;
                Ok(IrStmt::Reset { qubit })
            }
            "barrier" => {
                let mut qubits = Vec::new();
                if self.cur.kind != TokKind::Semi {
                    loop {
                        let (q, _) = self.parse_quantum_operand(true)?;
                        qubits.push(q);
                        if self.cur.kind == TokKind::Comma {
                            self.advance()?;
                        } else {
                            break;
                        }
                    }
                }
                self.expect_kind(&TokKind::Semi, "';'")?;
                Ok(IrStmt::Barrier { qubits })
            }
            "delay" => {
                self.expect_kind(&TokKind::LBracket, "'['")?;
                let dur = match self.advance()?.kind {
                    TokKind::Float(f) => f,
                    TokKind::Int(i) => i as f64,
                    other => {
                        return Err(IrDiagnostic::new(
                            start_span.line,
                            start_span.col,
                            "E_SYNTAX",
                            format!("expected delay duration number, found {other:?}"),
                        ));
                    }
                };
                let (unit, unit_span) = self.expect_ident("delay unit")?;
                let duration_ns = match unit.as_str() {
                    "ns" => dur,
                    "us" => dur * 1e3,
                    "ms" => dur * 1e6,
                    "s" => dur * 1e9,
                    other => {
                        return Err(IrDiagnostic::new(
                            unit_span.line,
                            unit_span.col,
                            "E_SYNTAX",
                            format!("unsupported delay unit '{other}'"),
                        ));
                    }
                };
                self.expect_kind(&TokKind::RBracket, "']'")?;
                let (qubit, _) = self.parse_quantum_operand(true)?;
                self.expect_kind(&TokKind::Semi, "';'")?;
                Ok(IrStmt::Delay { duration_ns, qubit })
            }
            "pulse" => {
                self.expect_kind(&TokKind::LBrace, "'{'")?;
                let (shape, sspan) = self.expect_ident("pulse shape")?;
                if shape != "drag" {
                    return Err(IrDiagnostic::new(
                        sspan.line,
                        sspan.col,
                        "E_SYNTAX",
                        format!("unsupported pulse shape '{shape}' (expected 'drag')"),
                    ));
                }
                let (qubit, _) = self.parse_quantum_operand(true)?;
                self.expect_kind(&TokKind::Comma, "','")?;
                let amp = self.parse_signed_number()?;
                self.expect_kind(&TokKind::Comma, "','")?;
                let sigma = self.parse_signed_number()?;
                self.expect_kind(&TokKind::Comma, "','")?;
                let beta = self.parse_signed_number()?;
                self.expect_kind(&TokKind::Comma, "','")?;
                let duration = self.parse_signed_number()?;
                self.expect_kind(&TokKind::Semi, "';'")?;
                self.expect_kind(&TokKind::RBrace, "'}'")?;
                if self.cur.kind == TokKind::Semi {
                    self.advance()?;
                }
                Ok(IrStmt::DragPulse {
                    qubit,
                    amplitude_mhz: amp,
                    sigma_ns: sigma,
                    beta,
                    duration_ns: duration,
                })
            }
            "if" => {
                self.expect_kind(&TokKind::LParen, "'('")?;
                let cond = self.parse_classical_expr()?;
                self.expect_kind(&TokKind::RParen, "')'")?;
                let then_body = if self.cur.kind == TokKind::LBrace {
                    self.parse_block_stmts()?
                } else {
                    vec![self.parse_stmt()?]
                };
                let else_body = if matches!(&self.cur.kind, TokKind::Ident(s) if s == "else") {
                    self.advance()?;
                    if self.cur.kind == TokKind::LBrace {
                        self.parse_block_stmts()?
                    } else {
                        vec![self.parse_stmt()?]
                    }
                } else {
                    Vec::new()
                };
                Ok(IrStmt::If {
                    cond,
                    then_body,
                    else_body,
                })
            }
            "for" => {
                let var_type = self.parse_classical_type()?;
                let (var, _) = self.expect_ident("loop variable")?;
                let (in_kw, in_span) = self.expect_ident("'in'")?;
                if in_kw != "in" {
                    return Err(IrDiagnostic::new(
                        in_span.line,
                        in_span.col,
                        "E_SYNTAX",
                        "expected 'in' in for loop",
                    ));
                }
                self.expect_kind(&TokKind::LBracket, "'['")?;
                let start = self.parse_classical_expr()?;
                self.expect_kind(&TokKind::Colon, "':'")?;
                let second = self.parse_classical_expr()?;
                let (step, end) = if self.cur.kind == TokKind::Colon {
                    self.advance()?;
                    let third = self.parse_classical_expr()?;
                    (Some(second), third)
                } else {
                    (None, second)
                };
                self.expect_kind(&TokKind::RBracket, "']'")?;
                let inserted = self.scope.loop_vars.insert(var.clone());
                let body = self.parse_block_stmts()?;
                if inserted {
                    self.scope.loop_vars.remove(&var);
                }
                Ok(IrStmt::For {
                    var,
                    var_type,
                    start,
                    step,
                    end,
                    body,
                })
            }
            "while" => {
                self.expect_kind(&TokKind::LParen, "'('")?;
                let cond = self.parse_classical_expr()?;
                self.expect_kind(&TokKind::RParen, "')'")?;
                let body = self.parse_block_stmts()?;
                Ok(IrStmt::While { cond, body })
            }
            "switch" => {
                self.expect_kind(&TokKind::LParen, "'('")?;
                let expr = self.parse_classical_expr()?;
                self.expect_kind(&TokKind::RParen, "')'")?;
                self.expect_kind(&TokKind::LBrace, "'{'")?;
                let mut cases = Vec::new();
                let mut default_body = None;
                while self.cur.kind != TokKind::RBrace {
                    let (ckw, cspan) = self.expect_ident("'case' or 'default'")?;
                    match ckw.as_str() {
                        "case" => {
                            let mut labels = Vec::new();
                            loop {
                                let (lbl, _) = self.expect_int("case label integer")?;
                                labels.push(lbl);
                                if self.cur.kind == TokKind::Comma {
                                    self.advance()?;
                                } else {
                                    break;
                                }
                            }
                            self.expect_kind(&TokKind::Colon, "':'")?;
                            let body = self.parse_block_stmts()?;
                            cases.push(SwitchCase { labels, body });
                        }
                        "default" => {
                            self.expect_kind(&TokKind::Colon, "':'")?;
                            default_body = Some(self.parse_block_stmts()?);
                        }
                        other => {
                            return Err(IrDiagnostic::new(
                                cspan.line,
                                cspan.col,
                                "E_SYNTAX",
                                format!("expected 'case' or 'default' in switch, got '{other}'"),
                            ));
                        }
                    }
                }
                self.expect_kind(&TokKind::RBrace, "'}'")?;
                Ok(IrStmt::Switch {
                    expr,
                    cases,
                    default_body,
                })
            }
            _ => {
                // Check classical assignment / 3.0 measure (`c[j] = measure q[i];`) / `c[j] = expr;`
                if self.cur.kind == TokKind::LBracket || self.cur.kind == TokKind::Eq {
                    let target = self.finish_classical_operand(kw, start_span, true)?;
                    self.expect_kind(&TokKind::Eq, "'='")?;
                    if matches!(&self.cur.kind, TokKind::Ident(s) if s == "measure") {
                        self.advance()?;
                        let (qubit, _) = self.parse_quantum_operand(true)?;
                        self.expect_kind(&TokKind::Semi, "';'")?;
                        return Ok(IrStmt::Measure {
                            qubit,
                            target,
                            arrow_syntax: false,
                        });
                    }
                    if let TokKind::Ident(fn_name) = &self.cur.kind {
                        if self.scope.subroutines.contains_key(fn_name) {
                            let fname = fn_name.clone();
                            self.advance()?;
                            self.expect_kind(&TokKind::LParen, "'('")?;
                            let args = self.parse_classical_arg_list()?;
                            self.expect_kind(&TokKind::RParen, "')'")?;
                            self.expect_kind(&TokKind::Semi, "';'")?;
                            return Ok(IrStmt::SubroutineCall {
                                name: fname,
                                args,
                                target: Some(target),
                            });
                        }
                    }
                    let expr = self.parse_classical_expr()?;
                    self.expect_kind(&TokKind::Semi, "';'")?;
                    return Ok(IrStmt::Assign { target, expr });
                }

                // Subroutine call (void)
                if self.scope.subroutines.contains_key(&kw) {
                    self.expect_kind(&TokKind::LParen, "'('")?;
                    let args = self.parse_classical_arg_list()?;
                    self.expect_kind(&TokKind::RParen, "')'")?;
                    self.expect_kind(&TokKind::Semi, "';'")?;
                    return Ok(IrStmt::SubroutineCall {
                        name: kw,
                        args,
                        target: None,
                    });
                }

                // Gate or defcal call
                let sig = builtin_gate_sig(&kw)
                    .or_else(|| self.scope.gate_defs.get(&kw).copied())
                    .or_else(|| self.scope.defcals.get(&kw).copied())
                    .ok_or_else(|| {
                        IrDiagnostic::new(
                            start_span.line,
                            start_span.col,
                            "E_UNDECLARED_GATE",
                            format!("undeclared gate '{kw}'"),
                        )
                    })?;

                let mut params = Vec::new();
                if self.cur.kind == TokKind::LParen {
                    self.advance()?;
                    if self.cur.kind != TokKind::RParen {
                        loop {
                            params.push(self.parse_sym_expr()?);
                            if self.cur.kind == TokKind::Comma {
                                self.advance()?;
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect_kind(&TokKind::RParen, "')'")?;
                }
                if params.len() != sig.0 {
                    return Err(IrDiagnostic::new(
                        start_span.line,
                        start_span.col,
                        "E_PARAM_ARITY",
                        format!(
                            "gate '{kw}' expects {} parameter(s), got {}",
                            sig.0,
                            params.len()
                        ),
                    ));
                }
                let mut qubits = Vec::new();
                let mut qspans = Vec::new();
                if self.cur.kind != TokKind::Semi {
                    loop {
                        let (q, qs) = self.parse_quantum_operand(true)?;
                        qubits.push(q);
                        qspans.push(qs);
                        if self.cur.kind == TokKind::Comma {
                            self.advance()?;
                        } else {
                            break;
                        }
                    }
                }
                self.expect_kind(&TokKind::Semi, "';'")?;
                if qubits.len() != sig.1 {
                    return Err(IrDiagnostic::new(
                        start_span.line,
                        start_span.col,
                        "E_QUBIT_ARITY",
                        format!(
                            "gate '{kw}' expects {} qubit operand(s), got {}",
                            sig.1,
                            qubits.len()
                        ),
                    ));
                }
                for i in 0..qubits.len() {
                    for j in (i + 1)..qubits.len() {
                        if qubits[i] == qubits[j] {
                            let qs = qspans[j];
                            return Err(IrDiagnostic::new(
                                qs.line,
                                qs.col,
                                "E_DUP_QUBIT",
                                format!(
                                    "duplicate qubit operand '{}' in gate '{kw}'",
                                    qubits[j].to_qasm()
                                ),
                            ));
                        }
                    }
                }
                Ok(IrStmt::Gate(IrGateCall {
                    name: kw,
                    params,
                    qubits,
                }))
            }
        }
    }

    fn parse_signed_number(&mut self) -> Result<f64, IrDiagnostic> {
        let neg = if self.cur.kind == TokKind::Minus {
            self.advance()?;
            true
        } else {
            false
        };
        let tok = self.advance()?;
        let val = match tok.kind {
            TokKind::Float(f) => f,
            TokKind::Int(i) => i as f64,
            other => {
                return Err(IrDiagnostic::new(
                    tok.span.line,
                    tok.span.col,
                    "E_SYNTAX",
                    format!("expected numeric literal, found {other:?}"),
                ));
            }
        };
        Ok(if neg { -val } else { val })
    }

    fn parse_quantum_operand(
        &mut self,
        validate: bool,
    ) -> Result<(QuantumOperand, SrcSpan), IrDiagnostic> {
        if let TokKind::HardwareQubit(idx) = self.cur.kind {
            let tok = self.advance()?;
            return Ok((QuantumOperand::Hardware(idx), tok.span));
        }
        let (name, span) = self.expect_ident("qubit operand")?;
        let index = if self.cur.kind == TokKind::LBracket {
            self.advance()?;
            let (i, isp) = self.expect_int("qubit index")?;
            self.expect_kind(&TokKind::RBracket, "']'")?;
            if i < 0 {
                return Err(IrDiagnostic::new(
                    span.line,
                    span.col,
                    "E_OOB_QUBIT",
                    format!("negative qubit index {i}"),
                ));
            }
            let _ = isp;
            Some(i as usize)
        } else {
            None
        };
        if validate {
            if self.scope.in_gate_def && index.is_none() && self.scope.gate_qubits.contains(&name) {
                return Ok((QuantumOperand::Reg { name, index }, span));
            }
            let Some((_, size)) = self.scope.quantum_regs.get(&name).copied() else {
                return Err(IrDiagnostic::new(
                    span.line,
                    span.col,
                    "E_UNDECLARED_REG",
                    format!("undeclared quantum register '{name}'"),
                ));
            };
            if let Some(i) = index {
                if i >= size {
                    return Err(IrDiagnostic::new(
                        span.line,
                        span.col,
                        "E_OOB_QUBIT",
                        format!("qubit index {name}[{i}] out of bounds for size {size}"),
                    ));
                }
            }
        }
        Ok((QuantumOperand::Reg { name, index }, span))
    }

    fn parse_classical_operand(
        &mut self,
        validate: bool,
    ) -> Result<(ClassicalOperand, SrcSpan), IrDiagnostic> {
        let (name, span) = self.expect_ident("classical operand")?;
        let op = self.finish_classical_operand(name, span, validate)?;
        Ok((op, span))
    }

    fn finish_classical_operand(
        &mut self,
        name: String,
        span: SrcSpan,
        validate: bool,
    ) -> Result<ClassicalOperand, IrDiagnostic> {
        let index = if self.cur.kind == TokKind::LBracket {
            self.advance()?;
            let (i, _) = self.expect_int("classical bit index")?;
            self.expect_kind(&TokKind::RBracket, "']'")?;
            if i < 0 {
                return Err(IrDiagnostic::new(
                    span.line,
                    span.col,
                    "E_OOB_CLBIT",
                    format!("negative classical index {i}"),
                ));
            }
            Some(i as usize)
        } else {
            None
        };
        if validate && !self.scope.loop_vars.contains(&name) {
            let Some(ty) = self.scope.classical_regs.get(&name).copied() else {
                return Err(IrDiagnostic::new(
                    span.line,
                    span.col,
                    "E_UNDECLARED_REG",
                    format!("undeclared classical register '{name}'"),
                ));
            };
            if let (Some(i), Some(w)) = (index, ty.width_opt()) {
                if i >= w {
                    return Err(IrDiagnostic::new(
                        span.line,
                        span.col,
                        "E_OOB_CLBIT",
                        format!("classical bit index {name}[{i}] out of bounds for width {w}"),
                    ));
                }
            }
        }
        Ok(ClassicalOperand { name, index })
    }

    fn parse_classical_arg_list(&mut self) -> Result<Vec<ClassicalExpr>, IrDiagnostic> {
        let mut args = Vec::new();
        if self.cur.kind != TokKind::RParen {
            loop {
                args.push(self.parse_classical_expr()?);
                if self.cur.kind == TokKind::Comma {
                    self.advance()?;
                } else {
                    break;
                }
            }
        }
        Ok(args)
    }

    // --- Symbolic Expressions ---

    fn parse_sym_expr(&mut self) -> Result<SymExpr, IrDiagnostic> {
        let mut lhs = self.parse_sym_mul()?;
        loop {
            match self.cur.kind {
                TokKind::Plus => {
                    self.advance()?;
                    let rhs = self.parse_sym_mul()?;
                    lhs = SymExpr::Add(Box::new(lhs), Box::new(rhs));
                }
                TokKind::Minus => {
                    self.advance()?;
                    let rhs = self.parse_sym_mul()?;
                    lhs = SymExpr::Sub(Box::new(lhs), Box::new(rhs));
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_sym_mul(&mut self) -> Result<SymExpr, IrDiagnostic> {
        let mut lhs = self.parse_sym_unary()?;
        loop {
            match self.cur.kind {
                TokKind::Star => {
                    self.advance()?;
                    let rhs = self.parse_sym_unary()?;
                    lhs = SymExpr::Mul(Box::new(lhs), Box::new(rhs));
                }
                TokKind::Slash => {
                    self.advance()?;
                    let rhs = self.parse_sym_unary()?;
                    lhs = SymExpr::Div(Box::new(lhs), Box::new(rhs));
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_sym_unary(&mut self) -> Result<SymExpr, IrDiagnostic> {
        if self.cur.kind == TokKind::Minus {
            self.advance()?;
            return Ok(SymExpr::Neg(Box::new(self.parse_sym_unary()?)));
        }
        if self.cur.kind == TokKind::Plus {
            self.advance()?;
            return self.parse_sym_unary();
        }
        self.parse_sym_atom()
    }

    fn parse_sym_atom(&mut self) -> Result<SymExpr, IrDiagnostic> {
        let tok = self.advance()?;
        match tok.kind {
            TokKind::Float(v) => Ok(SymExpr::Const(v)),
            TokKind::Int(i) => Ok(SymExpr::Const(i as f64)),
            TokKind::LParen => {
                let inner = self.parse_sym_expr()?;
                self.expect_kind(&TokKind::RParen, "')'")?;
                Ok(inner)
            }
            TokKind::Ident(name) => {
                if name == "pi" {
                    return Ok(SymExpr::Pi);
                }
                if self.cur.kind == TokKind::LParen {
                    self.advance()?;
                    let arg = self.parse_sym_expr()?;
                    self.expect_kind(&TokKind::RParen, "')'")?;
                    return match name.as_str() {
                        "sin" => Ok(SymExpr::Sin(Box::new(arg))),
                        "cos" => Ok(SymExpr::Cos(Box::new(arg))),
                        "exp" => Ok(SymExpr::Exp(Box::new(arg))),
                        "sqrt" => Ok(SymExpr::Sqrt(Box::new(arg))),
                        other => Err(IrDiagnostic::new(
                            tok.span.line,
                            tok.span.col,
                            "E_SYNTAX",
                            format!("unsupported symbolic function '{other}'"),
                        )),
                    };
                }
                let allowed = (self.scope.in_gate_def && self.scope.gate_params.contains(&name))
                    || self.scope.scalar_params.contains(&name);
                if !allowed {
                    return Err(IrDiagnostic::new(
                        tok.span.line,
                        tok.span.col,
                        "E_UNDECLARED_PARAM",
                        format!("undeclared symbolic parameter '{name}'"),
                    ));
                }
                Ok(SymExpr::Param(name))
            }
            other => Err(IrDiagnostic::new(
                tok.span.line,
                tok.span.col,
                "E_SYNTAX",
                format!("expected symbolic expression, found {other:?}"),
            )),
        }
    }

    // --- Classical Expressions (precedence climbing) ---

    fn parse_classical_expr(&mut self) -> Result<ClassicalExpr, IrDiagnostic> {
        self.parse_cl_bin(1)
    }

    fn parse_cl_bin(&mut self, min_prec: u8) -> Result<ClassicalExpr, IrDiagnostic> {
        let mut lhs = self.parse_cl_unary()?;
        loop {
            let op = match self.cur.kind {
                TokKind::Pipe => ClassicalBinOp::BitOr,
                TokKind::Caret => ClassicalBinOp::BitXor,
                TokKind::Amp => ClassicalBinOp::BitAnd,
                TokKind::EqEq => ClassicalBinOp::Eq,
                TokKind::BangEq => ClassicalBinOp::Neq,
                TokKind::Lt => ClassicalBinOp::Lt,
                TokKind::Le => ClassicalBinOp::Le,
                TokKind::Gt => ClassicalBinOp::Gt,
                TokKind::Ge => ClassicalBinOp::Ge,
                TokKind::Plus => ClassicalBinOp::Add,
                TokKind::Minus => ClassicalBinOp::Sub,
                TokKind::Star => ClassicalBinOp::Mul,
                _ => break,
            };
            let prec = op.precedence();
            if prec < min_prec {
                break;
            }
            self.advance()?;
            let rhs = self.parse_cl_bin(prec + 1)?;
            lhs = ClassicalExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_cl_unary(&mut self) -> Result<ClassicalExpr, IrDiagnostic> {
        match self.cur.kind {
            TokKind::Bang => {
                self.advance()?;
                Ok(ClassicalExpr::Unary {
                    op: ClassicalUnaryOp::Not,
                    expr: Box::new(self.parse_cl_unary()?),
                })
            }
            TokKind::Tilde => {
                self.advance()?;
                Ok(ClassicalExpr::Unary {
                    op: ClassicalUnaryOp::BitNot,
                    expr: Box::new(self.parse_cl_unary()?),
                })
            }
            TokKind::Minus => {
                self.advance()?;
                Ok(ClassicalExpr::Unary {
                    op: ClassicalUnaryOp::Neg,
                    expr: Box::new(self.parse_cl_unary()?),
                })
            }
            _ => self.parse_cl_atom(),
        }
    }

    fn parse_cl_atom(&mut self) -> Result<ClassicalExpr, IrDiagnostic> {
        let tok = self.advance()?;
        match tok.kind {
            TokKind::Int(i) => Ok(ClassicalExpr::IntLit(i)),
            TokKind::Float(f) => Ok(ClassicalExpr::FloatLit(f)),
            TokKind::LParen => {
                let inner = self.parse_classical_expr()?;
                self.expect_kind(&TokKind::RParen, "')'")?;
                Ok(inner)
            }
            TokKind::Ident(s) if s == "true" => Ok(ClassicalExpr::BoolLit(true)),
            TokKind::Ident(s) if s == "false" => Ok(ClassicalExpr::BoolLit(false)),
            TokKind::Ident(name) => {
                let op = self.finish_classical_operand(name, tok.span, true)?;
                Ok(ClassicalExpr::Ref(op))
            }
            other => Err(IrDiagnostic::new(
                tok.span.line,
                tok.span.col,
                "E_SYNTAX",
                format!("expected classical expression, found {other:?}"),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Public Parse, Validate & Canonical Print Entry Points
// ---------------------------------------------------------------------------

pub fn parse_qasm_ir(src: &str) -> Result<QuantumCircuitIr, IrDiagnostic> {
    let mut parser = Parser::new(src)?;
    let ir = parser.parse_program()?;
    Ok(ir)
}

pub fn validate_circuit_ir(ir: &QuantumCircuitIr) -> Result<(), IrDiagnostic> {
    let mut qregs = BTreeMap::new();
    for r in &ir.quantum_regs {
        if r.size == 0 {
            return Err(IrDiagnostic::new(
                1,
                1,
                "E_SYNTAX",
                format!("quantum register '{}' has size 0", r.name),
            ));
        }
        if let QuantumRegKind::Qudit { dim } = r.kind {
            if dim < 2 {
                return Err(IrDiagnostic::new(
                    1,
                    1,
                    "E_SYNTAX",
                    format!("qudit register '{}' dim < 2", r.name),
                ));
            }
        }
        if qregs.insert(r.name.clone(), (r.kind, r.size)).is_some() {
            return Err(IrDiagnostic::new(
                1,
                1,
                "E_DUP_REG",
                format!("duplicate quantum register '{}'", r.name),
            ));
        }
    }
    let mut cregs = BTreeMap::new();
    let mut scalar_params = BTreeSet::new();
    for r in &ir.classical_regs {
        if cregs.insert(r.name.clone(), r.ty).is_some() {
            return Err(IrDiagnostic::new(
                1,
                1,
                "E_DUP_REG",
                format!("duplicate classical symbol '{}'", r.name),
            ));
        }
        if r.ty.is_float() {
            scalar_params.insert(r.name.clone());
        }
    }
    let mut gates = BTreeMap::new();
    for g in &ir.gate_defs {
        gates.insert(g.name.clone(), (g.params.len(), g.qubits.len()));
    }
    for dc in &ir.defcal_blocks {
        gates.insert(dc.name.clone(), (dc.params.len(), dc.qubits.len()));
    }
    let empty_set = BTreeSet::new();
    for (idx, stmt) in ir.body.iter().enumerate() {
        validate_stmt(
            stmt,
            idx + 1,
            &qregs,
            &cregs,
            &scalar_params,
            &gates,
            &empty_set,
        )?;
    }
    Ok(())
}

fn validate_stmt(
    stmt: &IrStmt,
    line_hint: usize,
    qregs: &BTreeMap<String, (QuantumRegKind, usize)>,
    cregs: &BTreeMap<String, ClassicalType>,
    scalar_params: &BTreeSet<String>,
    custom_gates: &BTreeMap<String, (usize, usize)>,
    loop_vars: &BTreeSet<String>,
) -> Result<(), IrDiagnostic> {
    match stmt {
        IrStmt::Gate(call) => {
            let sig = builtin_gate_sig(&call.name)
                .or_else(|| custom_gates.get(&call.name).copied())
                .ok_or_else(|| {
                    IrDiagnostic::new(
                        line_hint,
                        1,
                        "E_UNDECLARED_GATE",
                        format!("undeclared gate '{}'", call.name),
                    )
                })?;
            if call.params.len() != sig.0 {
                return Err(IrDiagnostic::new(
                    line_hint,
                    1,
                    "E_PARAM_ARITY",
                    format!(
                        "gate '{}' expects {} params, got {}",
                        call.name,
                        sig.0,
                        call.params.len()
                    ),
                ));
            }
            if call.qubits.len() != sig.1 {
                return Err(IrDiagnostic::new(
                    line_hint,
                    1,
                    "E_QUBIT_ARITY",
                    format!(
                        "gate '{}' expects {} qubits, got {}",
                        call.name,
                        sig.1,
                        call.qubits.len()
                    ),
                ));
            }
            if !call.params.is_empty() {
                let mut free = BTreeSet::new();
                for p in &call.params {
                    p.free_params(&mut free);
                }
                for p in free {
                    if !scalar_params.contains(&p) {
                        return Err(IrDiagnostic::new(
                            line_hint,
                            1,
                            "E_UNDECLARED_PARAM",
                            format!("undeclared symbolic parameter '{p}'"),
                        ));
                    }
                }
            }
            for (i, q) in call.qubits.iter().enumerate() {
                validate_q_op(q, line_hint, qregs)?;
                for prev in &call.qubits[..i] {
                    if prev == q {
                        return Err(IrDiagnostic::new(
                            line_hint,
                            1,
                            "E_DUP_QUBIT",
                            format!("duplicate qubit operand '{}'", q.to_qasm()),
                        ));
                    }
                }
            }
        }
        IrStmt::Measure { qubit, target, .. } => {
            validate_q_op(qubit, line_hint, qregs)?;
            validate_c_op(target, line_hint, cregs, loop_vars)?;
        }
        IrStmt::Reset { qubit } | IrStmt::Delay { qubit, .. } | IrStmt::DragPulse { qubit, .. } => {
            validate_q_op(qubit, line_hint, qregs)?;
        }
        IrStmt::Barrier { qubits } => {
            for q in qubits {
                validate_q_op(q, line_hint, qregs)?;
            }
        }
        IrStmt::Assign { target, .. } => validate_c_op(target, line_hint, cregs, loop_vars)?,
        IrStmt::If {
            then_body,
            else_body,
            ..
        } => {
            for s in then_body.iter().chain(else_body.iter()) {
                validate_stmt(
                    s,
                    line_hint,
                    qregs,
                    cregs,
                    scalar_params,
                    custom_gates,
                    loop_vars,
                )?;
            }
        }
        IrStmt::For { var, body, .. } => {
            let mut lv = loop_vars.clone();
            lv.insert(var.clone());
            for s in body {
                validate_stmt(s, line_hint, qregs, cregs, scalar_params, custom_gates, &lv)?;
            }
        }
        IrStmt::While { body, .. } => {
            for s in body {
                validate_stmt(
                    s,
                    line_hint,
                    qregs,
                    cregs,
                    scalar_params,
                    custom_gates,
                    loop_vars,
                )?;
            }
        }
        IrStmt::Switch {
            cases,
            default_body,
            ..
        } => {
            for c in cases {
                for s in &c.body {
                    validate_stmt(
                        s,
                        line_hint,
                        qregs,
                        cregs,
                        scalar_params,
                        custom_gates,
                        loop_vars,
                    )?;
                }
            }
            if let Some(d) = default_body {
                for s in d {
                    validate_stmt(
                        s,
                        line_hint,
                        qregs,
                        cregs,
                        scalar_params,
                        custom_gates,
                        loop_vars,
                    )?;
                }
            }
        }
        IrStmt::Cal { .. } | IrStmt::DefCal(_) | IrStmt::SubroutineCall { .. } => {}
    }
    Ok(())
}

fn validate_q_op(
    op: &QuantumOperand,
    line_hint: usize,
    qregs: &BTreeMap<String, (QuantumRegKind, usize)>,
) -> Result<(), IrDiagnostic> {
    if let QuantumOperand::Reg { name, index } = op {
        let Some((_, size)) = qregs.get(name).copied() else {
            return Err(IrDiagnostic::new(
                line_hint,
                1,
                "E_UNDECLARED_REG",
                format!("undeclared quantum register '{name}'"),
            ));
        };
        if let Some(i) = index {
            if *i >= size {
                return Err(IrDiagnostic::new(
                    line_hint,
                    1,
                    "E_OOB_QUBIT",
                    format!("qubit index {name}[{i}] out of bounds for size {size}"),
                ));
            }
        }
    }
    Ok(())
}

fn validate_c_op(
    op: &ClassicalOperand,
    line_hint: usize,
    cregs: &BTreeMap<String, ClassicalType>,
    loop_vars: &BTreeSet<String>,
) -> Result<(), IrDiagnostic> {
    if loop_vars.contains(&op.name) {
        return Ok(());
    }
    let Some(ty) = cregs.get(&op.name).copied() else {
        return Err(IrDiagnostic::new(
            line_hint,
            1,
            "E_UNDECLARED_REG",
            format!("undeclared classical register '{}'", op.name),
        ));
    };
    if let (Some(i), Some(w)) = (op.index, ty.width_opt()) {
        if i >= w {
            return Err(IrDiagnostic::new(
                line_hint,
                1,
                "E_OOB_CLBIT",
                format!(
                    "classical bit index {}[{i}] out of bounds for width {w}",
                    op.name
                ),
            ));
        }
    }
    Ok(())
}

pub fn print_qasm_ir(ir: &QuantumCircuitIr) -> Result<String, IrDiagnostic> {
    let mut out = String::new();
    let _ = writeln!(out, "OPENQASM {};", ir.version.as_str());
    for inc in &ir.includes {
        let _ = writeln!(out, "include \"{inc}\";");
    }
    if let Some(g) = &ir.defcal_grammar {
        if ir.version == QasmVersion::V2 {
            return Err(IrDiagnostic::new(
                1,
                1,
                "E_VERSION",
                "defcalgrammar requires OpenQASM 3.0",
            ));
        }
        let _ = writeln!(out, "defcalgrammar \"{g}\";");
    }
    for r in &ir.classical_regs {
        if r.is_input || r.is_output {
            if ir.version == QasmVersion::V2 {
                return Err(IrDiagnostic::new(
                    1,
                    1,
                    "E_VERSION",
                    "input/output requires OpenQASM 3.0",
                ));
            }
            let kw = if r.is_input { "input" } else { "output" };
            let _ = write!(out, "{kw} {} {}", r.ty.to_qasm3(), r.name);
            if let Some(init) = &r.init {
                let _ = write!(out, " = {}", init.to_qasm_string());
            }
            let _ = writeln!(out, ";");
        }
    }
    for r in &ir.quantum_regs {
        match (ir.version, r.kind) {
            (QasmVersion::V2, QuantumRegKind::Qubit) => {
                let _ = writeln!(out, "qreg {}[{}];", r.name, r.size);
            }
            (QasmVersion::V2, QuantumRegKind::Qudit { .. }) => {
                return Err(IrDiagnostic::new(
                    1,
                    1,
                    "E_VERSION",
                    "qudit registers require OpenQASM 3.0",
                ));
            }
            (QasmVersion::V3, QuantumRegKind::Qubit) => {
                if r.bare_decl {
                    let _ = writeln!(out, "qubit {};", r.name);
                } else {
                    let _ = writeln!(out, "qubit[{}] {};", r.size, r.name);
                }
            }
            (QasmVersion::V3, QuantumRegKind::Qudit { dim }) => {
                if r.bare_decl {
                    let _ = writeln!(out, "qudit[{dim}] {};", r.name);
                } else {
                    let _ = writeln!(out, "qudit[{dim}, {}] {};", r.size, r.name);
                }
            }
        }
    }
    for r in &ir.classical_regs {
        if r.is_input || r.is_output {
            continue;
        }
        if ir.version == QasmVersion::V2 {
            let ClassicalType::Bit { width, .. } = r.ty else {
                return Err(IrDiagnostic::new(
                    1,
                    1,
                    "E_VERSION",
                    "non-bit classical declarations require OpenQASM 3.0",
                ));
            };
            let _ = writeln!(out, "creg {}[{width}];", r.name);
        } else {
            let _ = write!(out, "{} {}", r.ty.to_qasm3(), r.name);
            if let Some(init) = &r.init {
                let _ = write!(out, " = {}", init.to_qasm_string());
            }
            let _ = writeln!(out, ";");
        }
    }
    for g in &ir.gate_defs {
        let _ = write!(out, "gate {}", g.name);
        if !g.params.is_empty() {
            let _ = write!(out, "({})", g.params.join(", "));
        }
        let _ = writeln!(out, " {} {{", g.qubits.join(", "));
        for s in &g.body {
            print_stmt(s, ir.version, 1, &mut out)?;
        }
        let _ = writeln!(out, "}}");
    }
    for sd in &ir.subroutine_defs {
        if ir.version == QasmVersion::V2 {
            return Err(IrDiagnostic::new(
                1,
                1,
                "E_VERSION",
                "subroutine defs require OpenQASM 3.0",
            ));
        }
        let ps: Vec<String> = sd
            .params
            .iter()
            .map(|(n, t)| format!("{} {n}", t.to_qasm3()))
            .collect();
        let _ = write!(out, "def {}({})", sd.name, ps.join(", "));
        if let Some(rt) = sd.return_type {
            let _ = write!(out, " -> {}", rt.to_qasm3());
        }
        let _ = writeln!(out, " {{");
        for s in &sd.body {
            print_stmt(s, ir.version, 1, &mut out)?;
        }
        let _ = writeln!(out, "}}");
    }
    for cb in &ir.cal_blocks {
        if ir.version == QasmVersion::V2 {
            return Err(IrDiagnostic::new(
                1,
                1,
                "E_VERSION",
                "cal blocks require OpenQASM 3.0",
            ));
        }
        let _ = writeln!(out, "cal {{");
        for line in cb.lines() {
            let _ = writeln!(out, "    {line}");
        }
        let _ = writeln!(out, "}}");
    }
    for dc in &ir.defcal_blocks {
        if ir.version == QasmVersion::V2 {
            return Err(IrDiagnostic::new(
                1,
                1,
                "E_VERSION",
                "defcal blocks require OpenQASM 3.0",
            ));
        }
        print_defcal(dc, 0, &mut out);
    }
    for s in &ir.body {
        print_stmt(s, ir.version, 0, &mut out)?;
    }
    Ok(out)
}

fn print_defcal(dc: &DefCalBlock, indent: usize, out: &mut String) {
    let pad = "    ".repeat(indent);
    let _ = write!(out, "{pad}defcal {}", dc.name);
    if !dc.params.is_empty() {
        let ps: Vec<String> = dc.params.iter().map(SymExpr::to_qasm_string).collect();
        let _ = write!(out, "({})", ps.join(", "));
    }
    let qs: Vec<String> = dc.qubits.iter().map(QuantumOperand::to_qasm).collect();
    let _ = writeln!(out, " {} {{", qs.join(", "));
    for line in dc.body.lines() {
        let _ = writeln!(out, "{pad}    {line}");
    }
    let _ = writeln!(out, "{pad}}}");
}

fn print_stmt(
    stmt: &IrStmt,
    version: QasmVersion,
    indent: usize,
    out: &mut String,
) -> Result<(), IrDiagnostic> {
    let pad = "    ".repeat(indent);
    match stmt {
        IrStmt::Gate(g) => {
            let _ = write!(out, "{pad}{}", g.name);
            if !g.params.is_empty() {
                let ps: Vec<String> = g.params.iter().map(SymExpr::to_qasm_string).collect();
                let _ = write!(out, "({})", ps.join(", "));
            }
            if !g.qubits.is_empty() {
                let qs: Vec<String> = g.qubits.iter().map(QuantumOperand::to_qasm).collect();
                let _ = write!(out, " {}", qs.join(", "));
            }
            let _ = writeln!(out, ";");
        }
        IrStmt::Measure {
            qubit,
            target,
            arrow_syntax,
        } => {
            if *arrow_syntax || version == QasmVersion::V2 {
                let _ = writeln!(
                    out,
                    "{pad}measure {} -> {};",
                    qubit.to_qasm(),
                    target.to_qasm()
                );
            } else {
                let _ = writeln!(
                    out,
                    "{pad}{} = measure {};",
                    target.to_qasm(),
                    qubit.to_qasm()
                );
            }
        }
        IrStmt::Reset { qubit } => {
            let _ = writeln!(out, "{pad}reset {};", qubit.to_qasm());
        }
        IrStmt::Barrier { qubits } => {
            if qubits.is_empty() {
                let _ = writeln!(out, "{pad}barrier;");
            } else {
                let qs: Vec<String> = qubits.iter().map(QuantumOperand::to_qasm).collect();
                let _ = writeln!(out, "{pad}barrier {};", qs.join(", "));
            }
        }
        IrStmt::Delay { duration_ns, qubit } => {
            let _ = writeln!(
                out,
                "{pad}delay[{}ns] {};",
                format_canonical_float(*duration_ns),
                qubit.to_qasm()
            );
        }
        IrStmt::Assign { target, expr } => {
            let _ = writeln!(
                out,
                "{pad}{} = {};",
                target.to_qasm(),
                expr.to_qasm_string()
            );
        }
        IrStmt::If {
            cond,
            then_body,
            else_body,
        } => {
            if version == QasmVersion::V2 && else_body.is_empty() && then_body.len() == 1 {
                let _ = write!(out, "{pad}if ({}) ", cond.to_qasm_string());
                print_stmt(&then_body[0], version, 0, out)?;
            } else {
                let _ = writeln!(out, "{pad}if ({}) {{", cond.to_qasm_string());
                for s in then_body {
                    print_stmt(s, version, indent + 1, out)?;
                }
                if else_body.is_empty() {
                    let _ = writeln!(out, "{pad}}}");
                } else {
                    let _ = writeln!(out, "{pad}}} else {{");
                    for s in else_body {
                        print_stmt(s, version, indent + 1, out)?;
                    }
                    let _ = writeln!(out, "{pad}}}");
                }
            }
        }
        IrStmt::For {
            var,
            var_type,
            start,
            step,
            end,
            body,
        } => {
            if let Some(st) = step {
                let _ = writeln!(
                    out,
                    "{pad}for {} {var} in [{}:{}:{}] {{",
                    var_type.to_qasm3(),
                    start.to_qasm_string(),
                    st.to_qasm_string(),
                    end.to_qasm_string()
                );
            } else {
                let _ = writeln!(
                    out,
                    "{pad}for {} {var} in [{}:{}] {{",
                    var_type.to_qasm3(),
                    start.to_qasm_string(),
                    end.to_qasm_string()
                );
            }
            for s in body {
                print_stmt(s, version, indent + 1, out)?;
            }
            let _ = writeln!(out, "{pad}}}");
        }
        IrStmt::While { cond, body } => {
            let _ = writeln!(out, "{pad}while ({}) {{", cond.to_qasm_string());
            for s in body {
                print_stmt(s, version, indent + 1, out)?;
            }
            let _ = writeln!(out, "{pad}}}");
        }
        IrStmt::Switch {
            expr,
            cases,
            default_body,
        } => {
            let _ = writeln!(out, "{pad}switch ({}) {{", expr.to_qasm_string());
            for c in cases {
                let ls: Vec<String> = c.labels.iter().map(i64::to_string).collect();
                let _ = writeln!(out, "{pad}    case {}: {{", ls.join(", "));
                for s in &c.body {
                    print_stmt(s, version, indent + 2, out)?;
                }
                let _ = writeln!(out, "{pad}    }}");
            }
            if let Some(def) = default_body {
                let _ = writeln!(out, "{pad}    default: {{");
                for s in def {
                    print_stmt(s, version, indent + 2, out)?;
                }
                let _ = writeln!(out, "{pad}    }}");
            }
            let _ = writeln!(out, "{pad}}}");
        }
        IrStmt::Cal { body } => {
            let _ = writeln!(out, "{pad}cal {{");
            for line in body.lines() {
                let _ = writeln!(out, "{pad}    {line}");
            }
            let _ = writeln!(out, "{pad}}}");
        }
        IrStmt::DefCal(dc) => print_defcal(dc, indent, out),
        IrStmt::DragPulse {
            qubit,
            amplitude_mhz,
            sigma_ns,
            beta,
            duration_ns,
        } => {
            let _ = writeln!(
                out,
                "{pad}pulse {{ drag {}, {}, {}, {}, {}; }}",
                qubit.to_qasm(),
                format_canonical_float(*amplitude_mhz),
                format_canonical_float(*sigma_ns),
                format_canonical_float(*beta),
                format_canonical_float(*duration_ns)
            );
        }
        IrStmt::SubroutineCall { name, args, target } => {
            let as_str: Vec<String> = args.iter().map(ClassicalExpr::to_qasm_string).collect();
            if let Some(t) = target {
                let _ = writeln!(out, "{pad}{} = {name}({});", t.to_qasm(), as_str.join(", "));
            } else {
                let _ = writeln!(out, "{pad}{name}({});", as_str.join(", "));
            }
        }
    }
    Ok(())
}
