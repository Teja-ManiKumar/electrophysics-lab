//! Sequential Formal Verification Engine: Bounded Model Checking (BMC), k-Induction
//! with Invariant Strengthening & Simple-Path Constraints, and Native BTOR2 / SMT-LIB2
//! (`QF_BV`) Parsers & Exporters (`TODO V3-039`).
//!
//! Hard Invariants:
//! - Every SAT counterexample is independently re-simulated on the original transition
//!   system to assert the target property truly fails (zero false counterexamples).
//! - Conflict/decision budget exhaustion always returns `FormalVerdict::UnknownBudgetExhausted`,
//!   never falsely claiming `Proven`.

use crate::sat_cdcl::{
    verify_drat_proof, CdclConfig, CdclSatResult, CdclStats, Lit, TseitinEncoder,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// 0-based node identifier inside a `TransitionSystem` expression DAG.
pub type ExprId = usize;

/// One concrete simulation cycle: (state_values, input_values).
pub type RawCycleTrace = (BTreeMap<String, u128>, BTreeMap<String, u128>);

/// Bit-vector expression node (`width >= 1`, LSB at bit index 0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BvOp {
    Const {
        value: u128,
    },
    Input {
        name: String,
    },
    State {
        name: String,
    },
    Not(ExprId),
    And(ExprId, ExprId),
    Or(ExprId, ExprId),
    Xor(ExprId, ExprId),
    Add(ExprId, ExprId),
    Sub(ExprId, ExprId),
    Mul(ExprId, ExprId),
    Eq(ExprId, ExprId),
    Ult(ExprId, ExprId),
    Ule(ExprId, ExprId),
    Ite {
        cond: ExprId,
        then_e: ExprId,
        else_e: ExprId,
    },
    Concat {
        hi: ExprId,
        lo: ExprId,
    },
    Extract {
        src: ExprId,
        hi: u16,
        lo: u16,
    },
    ZeroExtend {
        src: ExprId,
        extra: u16,
    },
    Shl(ExprId, ExprId),
    Lshr(ExprId, ExprId),
}

/// Typed bit-vector DAG node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BvNode {
    pub width: u16,
    pub op: BvOp,
}

/// Register / state element inside a sequential `TransitionSystem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateDecl {
    pub name: String,
    pub width: u16,
    pub node: ExprId,
    pub init: Option<ExprId>,
    pub next: Option<ExprId>,
}

/// Primary input declaration inside a `TransitionSystem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputDecl {
    pub name: String,
    pub width: u16,
    pub node: ExprId,
}

/// Named safety property (`assert(cond == 1)` at every reachable cycle).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafetyProperty {
    pub name: String,
    /// 1-bit expression that must hold (`== 1`) in all reachable states.
    pub cond: ExprId,
}

/// Word-level bit-precise sequential transition system for BMC, k-induction, BTOR2, and SMT-LIB2.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionSystem {
    pub name: String,
    pub nodes: Vec<BvNode>,
    pub inputs: Vec<InputDecl>,
    pub states: Vec<StateDecl>,
    /// Global cycle assumptions (`cond == 1` at every cycle).
    pub constraints: Vec<ExprId>,
    /// Auxiliary inductive invariants (1-bit expressions assumed/checked in k-induction).
    pub invariants: Vec<ExprId>,
    /// Safety properties (`cond == 1` must hold; violation is `cond == 0`).
    pub properties: Vec<SafetyProperty>,
}

#[inline]
fn mask_u128(width: u16) -> u128 {
    if width >= 128 {
        u128::MAX
    } else if width == 0 {
        0
    } else {
        (1u128 << width) - 1
    }
}

impl TransitionSystem {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    #[inline]
    #[must_use]
    pub fn width(&self, id: ExprId) -> u16 {
        self.nodes[id].width
    }

    fn push(&mut self, width: u16, op: BvOp) -> ExprId {
        let id = self.nodes.len();
        self.nodes.push(BvNode { width, op });
        id
    }

    pub fn bv_const(&mut self, width: u16, value: u128) -> ExprId {
        let w = width.max(1);
        self.push(
            w,
            BvOp::Const {
                value: value & mask_u128(w),
            },
        )
    }

    pub fn add_input(&mut self, name: impl Into<String>, width: u16) -> ExprId {
        let name = name.into();
        let w = width.max(1);
        let node = self.push(w, BvOp::Input { name: name.clone() });
        self.inputs.push(InputDecl {
            name,
            width: w,
            node,
        });
        node
    }

    pub fn add_state(&mut self, name: impl Into<String>, width: u16) -> ExprId {
        let name = name.into();
        let w = width.max(1);
        let node = self.push(w, BvOp::State { name: name.clone() });
        self.states.push(StateDecl {
            name,
            width: w,
            node,
            init: None,
            next: None,
        });
        node
    }

    pub fn set_init(&mut self, state_node: ExprId, init_expr: ExprId) -> Result<(), String> {
        let st = self
            .states
            .iter_mut()
            .find(|s| s.node == state_node)
            .ok_or_else(|| format!("expr {state_node} is not a state register"))?;
        if self.nodes[init_expr].width != st.width {
            return Err(format!(
                "init width mismatch for state '{}': expected {}, got {}",
                st.name, st.width, self.nodes[init_expr].width
            ));
        }
        st.init = Some(init_expr);
        Ok(())
    }

    pub fn set_next(&mut self, state_node: ExprId, next_expr: ExprId) -> Result<(), String> {
        let st = self
            .states
            .iter_mut()
            .find(|s| s.node == state_node)
            .ok_or_else(|| format!("expr {state_node} is not a state register"))?;
        if self.nodes[next_expr].width != st.width {
            return Err(format!(
                "next width mismatch for state '{}': expected {}, got {}",
                st.name, st.width, self.nodes[next_expr].width
            ));
        }
        st.next = Some(next_expr);
        Ok(())
    }

    pub fn add_constraint(&mut self, cond: ExprId) -> Result<(), String> {
        if self.width(cond) != 1 {
            return Err(format!(
                "constraint must be 1-bit, got {}",
                self.width(cond)
            ));
        }
        self.constraints.push(cond);
        Ok(())
    }

    pub fn add_invariant(&mut self, cond: ExprId) -> Result<(), String> {
        if self.width(cond) != 1 {
            return Err(format!("invariant must be 1-bit, got {}", self.width(cond)));
        }
        self.invariants.push(cond);
        Ok(())
    }

    pub fn add_property(&mut self, name: impl Into<String>, cond: ExprId) -> Result<(), String> {
        if self.width(cond) != 1 {
            return Err(format!("property must be 1-bit, got {}", self.width(cond)));
        }
        self.properties.push(SafetyProperty {
            name: name.into(),
            cond,
        });
        Ok(())
    }

    pub fn not(&mut self, a: ExprId) -> ExprId {
        let w = self.width(a);
        self.push(w, BvOp::Not(a))
    }

    pub fn and(&mut self, a: ExprId, b: ExprId) -> ExprId {
        let w = self.width(a);
        debug_assert_eq!(w, self.width(b));
        self.push(w, BvOp::And(a, b))
    }

    pub fn or(&mut self, a: ExprId, b: ExprId) -> ExprId {
        let w = self.width(a);
        debug_assert_eq!(w, self.width(b));
        self.push(w, BvOp::Or(a, b))
    }

    pub fn xor(&mut self, a: ExprId, b: ExprId) -> ExprId {
        let w = self.width(a);
        debug_assert_eq!(w, self.width(b));
        self.push(w, BvOp::Xor(a, b))
    }

    pub fn add(&mut self, a: ExprId, b: ExprId) -> ExprId {
        let w = self.width(a);
        debug_assert_eq!(w, self.width(b));
        self.push(w, BvOp::Add(a, b))
    }

    pub fn sub(&mut self, a: ExprId, b: ExprId) -> ExprId {
        let w = self.width(a);
        debug_assert_eq!(w, self.width(b));
        self.push(w, BvOp::Sub(a, b))
    }

    pub fn mul(&mut self, a: ExprId, b: ExprId) -> ExprId {
        let w = self.width(a);
        debug_assert_eq!(w, self.width(b));
        self.push(w, BvOp::Mul(a, b))
    }

    pub fn bv_eq(&mut self, a: ExprId, b: ExprId) -> ExprId {
        debug_assert_eq!(self.width(a), self.width(b));
        self.push(1, BvOp::Eq(a, b))
    }

    pub fn ult(&mut self, a: ExprId, b: ExprId) -> ExprId {
        debug_assert_eq!(self.width(a), self.width(b));
        self.push(1, BvOp::Ult(a, b))
    }

    pub fn ule(&mut self, a: ExprId, b: ExprId) -> ExprId {
        debug_assert_eq!(self.width(a), self.width(b));
        self.push(1, BvOp::Ule(a, b))
    }

    pub fn ugt(&mut self, a: ExprId, b: ExprId) -> ExprId {
        self.ult(b, a)
    }

    pub fn uge(&mut self, a: ExprId, b: ExprId) -> ExprId {
        self.ule(b, a)
    }

    pub fn ite(&mut self, cond: ExprId, then_e: ExprId, else_e: ExprId) -> ExprId {
        debug_assert_eq!(self.width(cond), 1);
        let w = self.width(then_e);
        debug_assert_eq!(w, self.width(else_e));
        self.push(
            w,
            BvOp::Ite {
                cond,
                then_e,
                else_e,
            },
        )
    }

    pub fn concat(&mut self, hi: ExprId, lo: ExprId) -> ExprId {
        let w = self.width(hi) + self.width(lo);
        self.push(w, BvOp::Concat { hi, lo })
    }

    pub fn extract(&mut self, src: ExprId, hi: u16, lo: u16) -> ExprId {
        debug_assert!(hi >= lo && hi < self.width(src));
        self.push(hi - lo + 1, BvOp::Extract { src, hi, lo })
    }

    pub fn zero_extend(&mut self, src: ExprId, extra: u16) -> ExprId {
        let w = self.width(src) + extra;
        self.push(w, BvOp::ZeroExtend { src, extra })
    }

    pub fn shl(&mut self, a: ExprId, b: ExprId) -> ExprId {
        let w = self.width(a);
        self.push(w, BvOp::Shl(a, b))
    }

    pub fn lshr(&mut self, a: ExprId, b: ExprId) -> ExprId {
        let w = self.width(a);
        self.push(w, BvOp::Lshr(a, b))
    }

    /// Evaluate every node in the DAG for one cycle given concrete state & input assignments.
    pub fn eval_cycle(
        &self,
        state_vals: &BTreeMap<String, u128>,
        input_vals: &BTreeMap<String, u128>,
    ) -> Result<Vec<u128>, String> {
        let mut vals = vec![0u128; self.nodes.len()];
        for (id, node) in self.nodes.iter().enumerate() {
            if node.width > 128 {
                return Err(format!(
                    "concrete simulation bit-width {} exceeds 128-bit ceiling",
                    node.width
                ));
            }
            let m = mask_u128(node.width);
            let v = match &node.op {
                BvOp::Const { value } => *value & m,
                BvOp::Input { name } => input_vals.get(name).copied().unwrap_or(0) & m,
                BvOp::State { name } => state_vals.get(name).copied().unwrap_or(0) & m,
                BvOp::Not(a) => (!vals[*a]) & m,
                BvOp::And(a, b) => (vals[*a] & vals[*b]) & m,
                BvOp::Or(a, b) => (vals[*a] | vals[*b]) & m,
                BvOp::Xor(a, b) => (vals[*a] ^ vals[*b]) & m,
                BvOp::Add(a, b) => vals[*a].wrapping_add(vals[*b]) & m,
                BvOp::Sub(a, b) => vals[*a].wrapping_sub(vals[*b]) & m,
                BvOp::Mul(a, b) => vals[*a].wrapping_mul(vals[*b]) & m,
                BvOp::Eq(a, b) => u128::from(vals[*a] == vals[*b]),
                BvOp::Ult(a, b) => u128::from(vals[*a] < vals[*b]),
                BvOp::Ule(a, b) => u128::from(vals[*a] <= vals[*b]),
                BvOp::Ite {
                    cond,
                    then_e,
                    else_e,
                } => {
                    if (vals[*cond] & 1) != 0 {
                        vals[*then_e] & m
                    } else {
                        vals[*else_e] & m
                    }
                }
                BvOp::Concat { hi, lo } => {
                    let lo_w = self.nodes[*lo].width;
                    ((vals[*hi] << lo_w) | vals[*lo]) & m
                }
                BvOp::Extract { src, hi, lo } => {
                    let w = hi - lo + 1;
                    (vals[*src] >> *lo) & mask_u128(w)
                }
                BvOp::ZeroExtend { src, .. } => vals[*src] & m,
                BvOp::Shl(a, b) => {
                    let sh = vals[*b];
                    if sh >= u128::from(node.width) {
                        0
                    } else {
                        (vals[*a] << (sh as u32)) & m
                    }
                }
                BvOp::Lshr(a, b) => {
                    let sh = vals[*b];
                    if sh >= u128::from(node.width) {
                        0
                    } else {
                        (vals[*a] >> (sh as u32)) & m
                    }
                }
            };
            vals[id] = v;
        }
        Ok(vals)
    }
}

// ============================================================================
// Bit-Blaster into TseitinEncoder (CdclSolver)
// ============================================================================

struct BitBlaster<'a> {
    enc: &'a mut TseitinEncoder,
    c0: Lit,
    c1: Lit,
}

impl<'a> BitBlaster<'a> {
    fn new(enc: &'a mut TseitinEncoder) -> Self {
        let c0 = enc.const_lit(false);
        let c1 = c0.invert();
        Self { enc, c0, c1 }
    }

    fn fresh_vec(&mut self, width: u16) -> Vec<Lit> {
        (0..width).map(|_| self.enc.new_lit()).collect()
    }

    fn bv_add_with_carry(&mut self, a: &[Lit], b: &[Lit], cin: Lit) -> (Vec<Lit>, Lit) {
        let w = a.len();
        let mut sum = Vec::with_capacity(w);
        let mut c = cin;
        for i in 0..w {
            let ax = self.enc.encode_xor(a[i], b[i]);
            let s = self.enc.encode_xor(ax, c);
            let ab = self.enc.encode_and(a[i], b[i]);
            let ac = self.enc.encode_and(ax, c);
            c = self.enc.encode_or(ab, ac);
            sum.push(s);
        }
        (sum, c)
    }

    fn bv_sub_with_borrow_carry(&mut self, a: &[Lit], b: &[Lit]) -> (Vec<Lit>, Lit) {
        let b_inv: Vec<Lit> = b.iter().map(|l| l.invert()).collect();
        self.bv_add_with_carry(a, &b_inv, self.c1)
    }

    fn bv_mul(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        let w = a.len();
        let mut acc = vec![self.c0; w];
        for (i, &bi) in b.iter().enumerate() {
            let mut partial = vec![self.c0; w];
            for j in 0..(w - i) {
                partial[i + j] = self.enc.encode_and(a[j], bi);
            }
            let (next_acc, _) = self.bv_add_with_carry(&acc, &partial, self.c0);
            acc = next_acc;
        }
        acc
    }

    fn bv_eq(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        let mut acc = self.c1;
        for (&ai, &bi) in a.iter().zip(b.iter()) {
            let x = self.enc.encode_xor(ai, bi).invert();
            acc = self.enc.encode_and(acc, x);
        }
        acc
    }

    fn bv_ult(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        let (_, cout) = self.bv_sub_with_borrow_carry(a, b);
        cout.invert()
    }

    fn bv_shift(&mut self, a: &[Lit], b: &[Lit], left: bool) -> Vec<Lit> {
        let w = a.len();
        let mut cur = a.to_vec();
        let mut overflow = self.c0;
        for (bit_idx, &sb) in b.iter().enumerate() {
            let shift = 1usize.checked_shl(bit_idx as u32);
            match shift {
                Some(sh) if sh < w => {
                    let mut next = Vec::with_capacity(w);
                    for j in 0..w {
                        let shifted_bit = if left {
                            if j >= sh {
                                cur[j - sh]
                            } else {
                                self.c0
                            }
                        } else if j + sh < w {
                            cur[j + sh]
                        } else {
                            self.c0
                        };
                        next.push(self.enc.encode_mux(sb, shifted_bit, cur[j]));
                    }
                    cur = next;
                }
                _ => {
                    overflow = self.enc.encode_or(overflow, sb);
                }
            }
        }
        // If shift amount >= width, result is 0
        if overflow != self.c0 {
            let mut out = Vec::with_capacity(w);
            for bit in cur {
                out.push(self.enc.encode_mux(overflow, self.c0, bit));
            }
            out
        } else {
            cur
        }
    }

    fn blast_frame(
        &mut self,
        ts: &TransitionSystem,
        state_bits: &HashMap<String, Vec<Lit>>,
        input_bits: &HashMap<String, Vec<Lit>>,
    ) -> Vec<Vec<Lit>> {
        let mut node_bits: Vec<Vec<Lit>> = Vec::with_capacity(ts.nodes.len());
        for node in &ts.nodes {
            let bits = match &node.op {
                BvOp::Const { value } => (0..node.width)
                    .map(|i| {
                        if ((*value >> i) & 1) != 0 {
                            self.c1
                        } else {
                            self.c0
                        }
                    })
                    .collect(),
                BvOp::Input { name } => input_bits[name].clone(),
                BvOp::State { name } => state_bits[name].clone(),
                BvOp::Not(a) => node_bits[*a].iter().map(|l| l.invert()).collect(),
                BvOp::And(a, b) => node_bits[*a]
                    .iter()
                    .zip(&node_bits[*b])
                    .map(|(&x, &y)| self.enc.encode_and(x, y))
                    .collect(),
                BvOp::Or(a, b) => node_bits[*a]
                    .iter()
                    .zip(&node_bits[*b])
                    .map(|(&x, &y)| self.enc.encode_or(x, y))
                    .collect(),
                BvOp::Xor(a, b) => node_bits[*a]
                    .iter()
                    .zip(&node_bits[*b])
                    .map(|(&x, &y)| self.enc.encode_xor(x, y))
                    .collect(),
                BvOp::Add(a, b) => {
                    let av = node_bits[*a].clone();
                    let bv = node_bits[*b].clone();
                    self.bv_add_with_carry(&av, &bv, self.c0).0
                }
                BvOp::Sub(a, b) => {
                    let av = node_bits[*a].clone();
                    let bv = node_bits[*b].clone();
                    self.bv_sub_with_borrow_carry(&av, &bv).0
                }
                BvOp::Mul(a, b) => {
                    let av = node_bits[*a].clone();
                    let bv = node_bits[*b].clone();
                    self.bv_mul(&av, &bv)
                }
                BvOp::Eq(a, b) => {
                    let av = node_bits[*a].clone();
                    let bv = node_bits[*b].clone();
                    vec![self.bv_eq(&av, &bv)]
                }
                BvOp::Ult(a, b) => {
                    let av = node_bits[*a].clone();
                    let bv = node_bits[*b].clone();
                    vec![self.bv_ult(&av, &bv)]
                }
                BvOp::Ule(a, b) => {
                    let av = node_bits[*a].clone();
                    let bv = node_bits[*b].clone();
                    vec![self.bv_ult(&bv, &av).invert()]
                }
                BvOp::Ite {
                    cond,
                    then_e,
                    else_e,
                } => {
                    let s = node_bits[*cond][0];
                    let tv = node_bits[*then_e].clone();
                    let fv = node_bits[*else_e].clone();
                    tv.iter()
                        .zip(fv.iter())
                        .map(|(&t, &f)| self.enc.encode_mux(s, t, f))
                        .collect()
                }
                BvOp::Concat { hi, lo } => {
                    let mut out = node_bits[*lo].clone();
                    out.extend_from_slice(&node_bits[*hi]);
                    out
                }
                BvOp::Extract { src, hi, lo } => {
                    node_bits[*src][(*lo as usize)..=(*hi as usize)].to_vec()
                }
                BvOp::ZeroExtend { src, extra } => {
                    let mut out = node_bits[*src].clone();
                    out.resize(out.len() + (*extra as usize), self.c0);
                    out
                }
                BvOp::Shl(a, b) => {
                    let av = node_bits[*a].clone();
                    let bv = node_bits[*b].clone();
                    self.bv_shift(&av, &bv, true)
                }
                BvOp::Lshr(a, b) => {
                    let av = node_bits[*a].clone();
                    let bv = node_bits[*b].clone();
                    self.bv_shift(&av, &bv, false)
                }
            };
            node_bits.push(bits);
        }
        node_bits
    }
}

fn read_u128_from_model(bits: &[Lit], model: &[bool]) -> u128 {
    let mut val = 0u128;
    for (i, &l) in bits.iter().enumerate() {
        if i >= 128 {
            break;
        }
        let b = model.get(l.var()).copied().unwrap_or(false) ^ l.is_neg();
        if b {
            val |= 1u128 << i;
        }
    }
    val
}

// ============================================================================
// BMC & k-Induction Reports and Solvers
// ============================================================================

/// One cycle of a concrete counterexample trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceCycle {
    pub cycle: usize,
    pub states: BTreeMap<String, u64>,
    pub inputs: BTreeMap<String, u64>,
}

/// Independently verified minimal counterexample waveform for a failed safety property.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterexampleTrace {
    pub property_name: String,
    pub failing_cycle: usize,
    pub cycles: Vec<TraceCycle>,
    pub verified_by_resimulation: bool,
    pub btor2_witness: String,
}

/// Outcome of Bounded Model Checking (`run_bmc`) or k-Induction (`run_k_induction`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormalVerdict {
    /// Unbounded safety proof established by k-induction (with optional DRAT proof on step).
    Proven {
        induction_k: usize,
        drat_verified: bool,
    },
    /// No counterexample found up to `bound_k`, but unbounded proof not established.
    BoundedSafe { bound_k: usize },
    /// Concrete counterexample found and independently verified via cycle re-simulation.
    Counterexample(CounterexampleTrace),
    /// Fail-closed conflict/decision budget exhaustion.
    UnknownBudgetExhausted { reason: String, reached_k: usize },
}

/// Aggregate report from BMC or k-induction verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalBmcReport {
    pub system_name: String,
    pub verdict: FormalVerdict,
    pub stats: CdclStats,
}

/// Re-simulate a candidate counterexample trace independently on `ts` and verify:
/// 1. Initial state values satisfy `init` constraints at `t = 0`.
/// 2. Every state transition `s_{t+1} == next(s_t, i_t)` holds exactly.
/// 3. All cycle constraints hold for `t = 0..=failing_cycle`.
/// 4. The reported property genuinely evaluates to `0` at `failing_cycle`.
pub fn independently_verify_trace(
    ts: &TransitionSystem,
    prop_idx: usize,
    cycles_u128: &[RawCycleTrace],
) -> Result<(), String> {
    let prop = ts
        .properties
        .get(prop_idx)
        .ok_or_else(|| format!("property index {prop_idx} out of range"))?;
    if cycles_u128.is_empty() {
        return Err("empty counterexample trace".into());
    }

    let mut expected_state = cycles_u128[0].0.clone();
    let last_t = cycles_u128.len() - 1;

    for (t, (st_map, in_map)) in cycles_u128.iter().enumerate() {
        let evals = ts.eval_cycle(st_map, in_map)?;
        if t == 0 {
            for s in &ts.states {
                if let Some(init_e) = s.init {
                    let want = evals[init_e];
                    let got = st_map.get(&s.name).copied().unwrap_or(0);
                    if want != got {
                        return Err(format!(
                            "re-simulation init mismatch on '{}': got {got}, expected {want}",
                            s.name
                        ));
                    }
                }
            }
        } else {
            for s in &ts.states {
                if s.next.is_some() {
                    let want = expected_state.get(&s.name).copied().unwrap_or(0);
                    let got = st_map.get(&s.name).copied().unwrap_or(0);
                    if want != got {
                        return Err(format!(
                            "re-simulation transition mismatch at t={t} on '{}': got {got}, expected {want}",
                            s.name
                        ));
                    }
                }
            }
        }

        for &c in &ts.constraints {
            if (evals[c] & 1) == 0 {
                return Err(format!("re-simulation violated cycle constraint at t={t}"));
            }
        }

        if t == last_t {
            if (evals[prop.cond] & 1) != 0 {
                return Err(format!(
                    "FALSE COUNTEREXAMPLE: property '{}' evaluated to 1 at t={t}",
                    prop.name
                ));
            }
        } else {
            let mut nxt = BTreeMap::new();
            for s in &ts.states {
                if let Some(ne) = s.next {
                    nxt.insert(s.name.clone(), evals[ne]);
                }
            }
            expected_state = nxt;
        }
    }
    Ok(())
}

fn format_btor2_witness(
    ts: &TransitionSystem,
    prop_idx: usize,
    cycles: &[RawCycleTrace],
) -> String {
    let mut out = format!("sat\nb{prop_idx}\n");
    for (t, (st_map, in_map)) in cycles.iter().enumerate() {
        if t == 0 {
            out.push_str("#0\n");
            for (idx, s) in ts.states.iter().enumerate() {
                let v = st_map.get(&s.name).copied().unwrap_or(0);
                out.push_str(&format!(
                    "{idx} {:0width$b} {}\n",
                    v,
                    s.name,
                    width = s.width as usize
                ));
            }
        }
        out.push_str(&format!("@{t}\n"));
        for (idx, inp) in ts.inputs.iter().enumerate() {
            let v = in_map.get(&inp.name).copied().unwrap_or(0);
            out.push_str(&format!(
                "{idx} {:0width$b} {}\n",
                v,
                inp.name,
                width = inp.width as usize
            ));
        }
    }
    out.push_str(".\n");
    out
}

/// Run Bounded Model Checking (BMC) on `ts` up to depth `max_k` (inclusive, `t = 0..=max_k`).
pub fn run_bmc(
    ts: &TransitionSystem,
    max_k: usize,
    config: CdclConfig,
) -> Result<FormalBmcReport, String> {
    if ts.properties.is_empty() {
        return Err("TransitionSystem has no safety properties to verify".into());
    }

    let mut enc = TseitinEncoder::new(config);
    let mut frame_states: Vec<HashMap<String, Vec<Lit>>> = Vec::with_capacity(max_k + 1);
    let mut frame_inputs: Vec<HashMap<String, Vec<Lit>>> = Vec::with_capacity(max_k + 1);
    let mut prev_nodes: Option<Vec<Vec<Lit>>> = None;

    for t in 0..=max_k {
        let mut st_bits: HashMap<String, Vec<Lit>> = HashMap::new();
        let mut in_bits: HashMap<String, Vec<Lit>> = HashMap::new();

        {
            let mut bb = BitBlaster::new(&mut enc);
            for inp in &ts.inputs {
                in_bits.insert(inp.name.clone(), bb.fresh_vec(inp.width));
            }
            for s in &ts.states {
                if t == 0 {
                    st_bits.insert(s.name.clone(), bb.fresh_vec(s.width));
                } else if let Some(next_e) = s.next {
                    let prev_n = prev_nodes.as_ref().expect("prev frame exists");
                    st_bits.insert(s.name.clone(), prev_n[next_e].clone());
                } else {
                    st_bits.insert(s.name.clone(), bb.fresh_vec(s.width));
                }
            }
        }

        let nodes = {
            let mut bb = BitBlaster::new(&mut enc);
            bb.blast_frame(ts, &st_bits, &in_bits)
        };

        // Bind init equations at t = 0
        if t == 0 {
            for s in &ts.states {
                if let Some(init_e) = s.init {
                    let sb = &st_bits[&s.name];
                    let ib = &nodes[init_e];
                    for (&a, &b) in sb.iter().zip(ib.iter()) {
                        enc.assert_equiv(a, b);
                    }
                }
            }
        }

        // Enforce cycle constraints at frame t
        for &c in &ts.constraints {
            let clit = nodes[c][0];
            enc.add_clause(&[clit]);
        }

        frame_states.push(st_bits);
        frame_inputs.push(in_bits);

        // Check each safety property at cycle t using incremental assumption `!prop(t)`
        for (pidx, prop) in ts.properties.iter().enumerate() {
            let bad_lit = nodes[prop.cond][0].invert();
            match enc.solver.solve_with_assumptions(&[bad_lit]) {
                CdclSatResult::Sat { model, stats } => {
                    let mut raw_cycles = Vec::with_capacity(t + 1);
                    let mut trace_cycles = Vec::with_capacity(t + 1);
                    for f in 0..=t {
                        let mut sm_u128 = BTreeMap::new();
                        let mut sm_u64 = BTreeMap::new();
                        for s in &ts.states {
                            let v = read_u128_from_model(&frame_states[f][&s.name], &model);
                            sm_u128.insert(s.name.clone(), v);
                            sm_u64.insert(s.name.clone(), v as u64);
                        }
                        let mut im_u128 = BTreeMap::new();
                        let mut im_u64 = BTreeMap::new();
                        for inp in &ts.inputs {
                            let v = read_u128_from_model(&frame_inputs[f][&inp.name], &model);
                            im_u128.insert(inp.name.clone(), v);
                            im_u64.insert(inp.name.clone(), v as u64);
                        }
                        raw_cycles.push((sm_u128, im_u128));
                        trace_cycles.push(TraceCycle {
                            cycle: f,
                            states: sm_u64,
                            inputs: im_u64,
                        });
                    }

                    // Hard Invariant: independently re-simulate trace on original system
                    independently_verify_trace(ts, pidx, &raw_cycles)?;
                    let witness = format_btor2_witness(ts, pidx, &raw_cycles);

                    return Ok(FormalBmcReport {
                        system_name: ts.name.clone(),
                        verdict: FormalVerdict::Counterexample(CounterexampleTrace {
                            property_name: prop.name.clone(),
                            failing_cycle: t,
                            cycles: trace_cycles,
                            verified_by_resimulation: true,
                            btor2_witness: witness,
                        }),
                        stats,
                    });
                }
                CdclSatResult::Unsat { .. } => {
                    // Property holds at cycle t; permanently assert it to aid deeper frames
                    enc.add_clause(&[nodes[prop.cond][0]]);
                }
                CdclSatResult::UnknownBudgetExhausted { reason, stats } => {
                    return Ok(FormalBmcReport {
                        system_name: ts.name.clone(),
                        verdict: FormalVerdict::UnknownBudgetExhausted {
                            reason,
                            reached_k: t,
                        },
                        stats,
                    });
                }
            }
        }

        prev_nodes = Some(nodes);
    }

    // Grab final stats by solving empty assumption
    let stats = match enc.solver.solve_with_assumptions(&[]) {
        CdclSatResult::Sat { stats, .. }
        | CdclSatResult::Unsat { stats, .. }
        | CdclSatResult::UnknownBudgetExhausted { stats, .. } => stats,
    };

    Ok(FormalBmcReport {
        system_name: ts.name.clone(),
        verdict: FormalVerdict::BoundedSafe { bound_k: max_k },
        stats,
    })
}

/// Run k-Induction (base case + inductive step with auxiliary invariants & simple-path
/// state-distinctness constraints) up to depth `max_k`.
///
/// If all properties plus invariants hold in the base case for `0..=k` AND the inductive step
/// from an arbitrary state satisfies `P(0..k-1) & Inv(0..k-1) => P(k) & Inv(k)`, returns
/// `FormalVerdict::Proven { induction_k: k, drat_verified }`.
pub fn run_k_induction(
    ts: &TransitionSystem,
    max_k: usize,
    use_simple_path: bool,
    config: CdclConfig,
) -> Result<FormalBmcReport, String> {
    if ts.properties.is_empty() {
        return Err("TransitionSystem has no safety properties to verify".into());
    }

    // Build strengthened system where auxiliary invariants are also checked as safety properties
    // in the base case so they are sound inductive hypotheses.
    let mut strengthened = ts.clone();
    for (idx, &inv) in ts.invariants.iter().enumerate() {
        strengthened.properties.push(SafetyProperty {
            name: format!("__inv_{idx}"),
            cond: inv,
        });
    }

    let mut total_stats = CdclStats::default();

    for k in 1..=max_k {
        // 1. Base case: verify all properties + invariants hold for cycles 0..k (0..=k-1)
        let base_cfg = CdclConfig {
            record_drat: false,
            ..config.clone()
        };
        let base_rep = run_bmc(&strengthened, k - 1, base_cfg)?;
        total_stats.conflicts += base_rep.stats.conflicts;
        total_stats.decisions += base_rep.stats.decisions;
        total_stats.propagations += base_rep.stats.propagations;
        total_stats.num_vars = total_stats.num_vars.max(base_rep.stats.num_vars);

        match base_rep.verdict {
            FormalVerdict::Counterexample(cex) => {
                // Only return counterexample directly if it belongs to a user property;
                // if an auxiliary invariant failed in base case, report error fail-closed.
                if cex.property_name.starts_with("__inv_") {
                    return Err(format!(
                        "auxiliary invariant '{}' is violated in base case at cycle {}",
                        cex.property_name, cex.failing_cycle
                    ));
                }
                return Ok(FormalBmcReport {
                    system_name: ts.name.clone(),
                    verdict: FormalVerdict::Counterexample(cex),
                    stats: total_stats,
                });
            }
            FormalVerdict::UnknownBudgetExhausted { reason, reached_k } => {
                return Ok(FormalBmcReport {
                    system_name: ts.name.clone(),
                    verdict: FormalVerdict::UnknownBudgetExhausted { reason, reached_k },
                    stats: total_stats,
                });
            }
            FormalVerdict::BoundedSafe { .. } | FormalVerdict::Proven { .. } => {}
        }

        // 2. Inductive step: start from an ARBITRARY state at t=0, unroll k transitions to t=k.
        //    Assume constraints(0..=k), properties+invariants(0..k-1), optional simple-path,
        //    and assert !(all properties+invariants at t=k). If UNSAT -> PROVEN!
        let mut step_enc = TseitinEncoder::new(config.clone());
        let mut step_states: Vec<HashMap<String, Vec<Lit>>> = Vec::with_capacity(k + 1);
        let mut prev_nodes: Option<Vec<Vec<Lit>>> = None;
        let mut last_nodes: Vec<Vec<Lit>> = Vec::new();

        for t in 0..=k {
            let mut st_bits: HashMap<String, Vec<Lit>> = HashMap::new();
            let mut in_bits: HashMap<String, Vec<Lit>> = HashMap::new();
            {
                let mut bb = BitBlaster::new(&mut step_enc);
                for inp in &strengthened.inputs {
                    in_bits.insert(inp.name.clone(), bb.fresh_vec(inp.width));
                }
                for s in &strengthened.states {
                    if t == 0 {
                        st_bits.insert(s.name.clone(), bb.fresh_vec(s.width));
                    } else if let Some(next_e) = s.next {
                        let prev_n = prev_nodes.as_ref().expect("prev exists");
                        st_bits.insert(s.name.clone(), prev_n[next_e].clone());
                    } else {
                        st_bits.insert(s.name.clone(), bb.fresh_vec(s.width));
                    }
                }
            }

            let nodes = {
                let mut bb = BitBlaster::new(&mut step_enc);
                bb.blast_frame(&strengthened, &st_bits, &in_bits)
            };

            for &c in &strengthened.constraints {
                step_enc.add_clause(&[nodes[c][0]]);
            }

            if t < k {
                // Inductive hypothesis: every property & invariant holds for t = 0..k-1
                for prop in &strengthened.properties {
                    step_enc.add_clause(&[nodes[prop.cond][0]]);
                }
            } else {
                last_nodes = nodes.clone();
            }

            step_states.push(st_bits);
            prev_nodes = Some(nodes);
        }

        // Optional simple-path constraint: all states s_0 .. s_{k-1} are pairwise distinct
        if use_simple_path && !strengthened.states.is_empty() && k >= 2 {
            for i in 0..k {
                for j in (i + 1)..k {
                    let mut diff_lits = Vec::new();
                    for s in &strengthened.states {
                        let bi = &step_states[i][&s.name];
                        let bj = &step_states[j][&s.name];
                        for (&li, &lj) in bi.iter().zip(bj.iter()) {
                            diff_lits.push(step_enc.encode_xor(li, lj));
                        }
                    }
                    if !diff_lits.is_empty() {
                        step_enc.add_clause(&diff_lits);
                    }
                }
            }
        }

        // Assert that AT LEAST ONE property/invariant fails at frame t = k: OR_p (!p(k))
        let bad_disj: Vec<Lit> = strengthened
            .properties
            .iter()
            .map(|p| last_nodes[p.cond][0].invert())
            .collect();
        step_enc.add_clause(&bad_disj);

        match step_enc.solver.solve() {
            CdclSatResult::Unsat { stats, drat_proof } => {
                total_stats.conflicts += stats.conflicts;
                total_stats.decisions += stats.decisions;
                total_stats.propagations += stats.propagations;
                total_stats.num_vars = total_stats.num_vars.max(stats.num_vars);

                let drat_verified = if let Some(ref proof) = drat_proof {
                    verify_drat_proof(&step_enc.original_clauses, proof)?;
                    true
                } else {
                    false
                };

                return Ok(FormalBmcReport {
                    system_name: ts.name.clone(),
                    verdict: FormalVerdict::Proven {
                        induction_k: k,
                        drat_verified,
                    },
                    stats: total_stats,
                });
            }
            CdclSatResult::Sat { stats, .. } => {
                total_stats.conflicts += stats.conflicts;
                total_stats.decisions += stats.decisions;
                total_stats.propagations += stats.propagations;
                // Spurious inductive counterexample -> increase k
            }
            CdclSatResult::UnknownBudgetExhausted { reason, stats } => {
                total_stats.conflicts += stats.conflicts;
                total_stats.decisions += stats.decisions;
                return Ok(FormalBmcReport {
                    system_name: ts.name.clone(),
                    verdict: FormalVerdict::UnknownBudgetExhausted {
                        reason,
                        reached_k: k,
                    },
                    stats: total_stats,
                });
            }
        }
    }

    Ok(FormalBmcReport {
        system_name: ts.name.clone(),
        verdict: FormalVerdict::BoundedSafe { bound_k: max_k },
        stats: total_stats,
    })
}

// ============================================================================
// Native BTOR2 Exporter & Parser
// ============================================================================

/// Export a `TransitionSystem` into standard BTOR2 format.
#[must_use]
pub fn export_btor2(ts: &TransitionSystem) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "; BTOR2 model exported by Electrophysics Lab ({})\n",
        ts.name
    ));

    let mut next_lid = 1usize;
    let mut sort_ids: BTreeMap<u16, usize> = BTreeMap::new();
    let mut widths: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
    widths.insert(1);
    for n in &ts.nodes {
        widths.insert(n.width);
    }
    for s in &ts.states {
        widths.insert(s.width);
    }
    for w in widths {
        let sid = next_lid;
        next_lid += 1;
        sort_ids.insert(w, sid);
        out.push_str(&format!("{sid} sort bitvec {w}\n"));
    }

    let mut node_to_lid: Vec<usize> = vec![0; ts.nodes.len()];
    for (idx, n) in ts.nodes.iter().enumerate() {
        let sid = sort_ids[&n.width];
        let lid = next_lid;
        next_lid += 1;
        node_to_lid[idx] = lid;

        match &n.op {
            BvOp::Const { value } => {
                if *value == 0 {
                    out.push_str(&format!("{lid} zero {sid}\n"));
                } else if *value == 1 {
                    out.push_str(&format!("{lid} one {sid}\n"));
                } else if *value == mask_u128(n.width) {
                    out.push_str(&format!("{lid} ones {sid}\n"));
                } else {
                    out.push_str(&format!("{lid} constd {sid} {value}\n"));
                }
            }
            BvOp::Input { name } => out.push_str(&format!("{lid} input {sid} {name}\n")),
            BvOp::State { name } => out.push_str(&format!("{lid} state {sid} {name}\n")),
            BvOp::Not(a) => out.push_str(&format!("{lid} not {sid} {}\n", node_to_lid[*a])),
            BvOp::And(a, b) => out.push_str(&format!(
                "{lid} and {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Or(a, b) => out.push_str(&format!(
                "{lid} or {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Xor(a, b) => out.push_str(&format!(
                "{lid} xor {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Add(a, b) => out.push_str(&format!(
                "{lid} add {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Sub(a, b) => out.push_str(&format!(
                "{lid} sub {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Mul(a, b) => out.push_str(&format!(
                "{lid} mul {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Eq(a, b) => out.push_str(&format!(
                "{lid} eq {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Ult(a, b) => out.push_str(&format!(
                "{lid} ult {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Ule(a, b) => out.push_str(&format!(
                "{lid} ulte {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Ite {
                cond,
                then_e,
                else_e,
            } => out.push_str(&format!(
                "{lid} ite {sid} {} {} {}\n",
                node_to_lid[*cond], node_to_lid[*then_e], node_to_lid[*else_e]
            )),
            BvOp::Concat { hi, lo } => out.push_str(&format!(
                "{lid} concat {sid} {} {}\n",
                node_to_lid[*hi], node_to_lid[*lo]
            )),
            BvOp::Extract { src, hi, lo } => out.push_str(&format!(
                "{lid} slice {sid} {} {hi} {lo}\n",
                node_to_lid[*src]
            )),
            BvOp::ZeroExtend { src, extra } => {
                out.push_str(&format!("{lid} uext {sid} {} {extra}\n", node_to_lid[*src]))
            }
            BvOp::Shl(a, b) => out.push_str(&format!(
                "{lid} sll {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
            BvOp::Lshr(a, b) => out.push_str(&format!(
                "{lid} srl {sid} {} {}\n",
                node_to_lid[*a], node_to_lid[*b]
            )),
        }
    }

    for s in &ts.states {
        let sid = sort_ids[&s.width];
        if let Some(init_e) = s.init {
            let lid = next_lid;
            next_lid += 1;
            out.push_str(&format!(
                "{lid} init {sid} {} {}\n",
                node_to_lid[s.node], node_to_lid[init_e]
            ));
        }
        if let Some(next_e) = s.next {
            let lid = next_lid;
            next_lid += 1;
            out.push_str(&format!(
                "{lid} next {sid} {} {}\n",
                node_to_lid[s.node], node_to_lid[next_e]
            ));
        }
    }

    for &c in &ts.constraints {
        let lid = next_lid;
        next_lid += 1;
        out.push_str(&format!("{lid} constraint {}\n", node_to_lid[c]));
    }

    for p in &ts.properties {
        let bad_lid = next_lid;
        next_lid += 1;
        // BTOR2 `bad` is triggered when its argument is 1 => negate safety property `p.cond`
        out.push_str(&format!(
            "{bad_lid} bad -{} {}\n",
            node_to_lid[p.cond], p.name
        ));
    }

    out
}

/// Parse a standard BTOR2 sequential hardware model into a `TransitionSystem`.
pub fn parse_btor2(source: &str) -> Result<TransitionSystem, String> {
    let mut ts = TransitionSystem::new("btor2_model");
    let mut sorts: HashMap<i64, u16> = HashMap::new();
    let mut lid_to_expr: HashMap<i64, ExprId> = HashMap::new();

    let resolve = |tok: &str,
                   ts: &mut TransitionSystem,
                   map: &HashMap<i64, ExprId>|
     -> Result<ExprId, String> {
        let id: i64 = tok
            .parse()
            .map_err(|_| format!("invalid BTOR2 node id '{tok}'"))?;
        let abs_id = id.abs();
        let base = *map
            .get(&abs_id)
            .ok_or_else(|| format!("undefined BTOR2 node id {abs_id}"))?;
        if id < 0 {
            Ok(ts.not(base))
        } else {
            Ok(base)
        }
    };

    for (line_no, raw_line) in source.lines().enumerate() {
        let line = raw_line.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.len() < 2 {
            return Err(format!("BTOR2 line {}: too few tokens", line_no + 1));
        }
        let lid: i64 = toks[0]
            .parse()
            .map_err(|_| format!("BTOR2 line {}: invalid line id '{}'", line_no + 1, toks[0]))?;
        if lid <= 0 {
            return Err(format!("BTOR2 line {}: line id must be > 0", line_no + 1));
        }
        let op = toks[1];

        match op {
            "sort" => {
                if toks.len() < 4 || toks[2] != "bitvec" {
                    return Err(format!(
                        "BTOR2 line {}: expected 'sort bitvec <width>'",
                        line_no + 1
                    ));
                }
                let w: u16 = toks[3]
                    .parse()
                    .map_err(|_| format!("BTOR2 line {}: invalid bitvec width", line_no + 1))?;
                sorts.insert(lid, w);
            }
            "input" => {
                let sid: i64 = toks
                    .get(2)
                    .ok_or_else(|| format!("BTOR2 line {}: missing sort", line_no + 1))?
                    .parse()
                    .map_err(|_| format!("BTOR2 line {}: bad sort id", line_no + 1))?;
                let w = *sorts
                    .get(&sid)
                    .ok_or_else(|| format!("BTOR2 line {}: unknown sort {sid}", line_no + 1))?;
                let name = toks
                    .get(3)
                    .map(|s| (*s).to_string())
                    .unwrap_or_else(|| format!("in_{lid}"));
                let e = ts.add_input(name, w);
                lid_to_expr.insert(lid, e);
            }
            "state" => {
                let sid: i64 = toks
                    .get(2)
                    .ok_or_else(|| format!("BTOR2 line {}: missing sort", line_no + 1))?
                    .parse()
                    .map_err(|_| format!("BTOR2 line {}: bad sort id", line_no + 1))?;
                let w = *sorts
                    .get(&sid)
                    .ok_or_else(|| format!("BTOR2 line {}: unknown sort {sid}", line_no + 1))?;
                let name = toks
                    .get(3)
                    .map(|s| (*s).to_string())
                    .unwrap_or_else(|| format!("st_{lid}"));
                let e = ts.add_state(name, w);
                lid_to_expr.insert(lid, e);
            }
            "zero" | "one" | "ones" | "const" | "constd" | "consth" => {
                let sid: i64 = toks[2]
                    .parse()
                    .map_err(|_| format!("BTOR2 line {}: bad sort id", line_no + 1))?;
                let w = *sorts
                    .get(&sid)
                    .ok_or_else(|| format!("BTOR2 line {}: unknown sort {sid}", line_no + 1))?;
                let val = match op {
                    "zero" => 0u128,
                    "one" => 1u128,
                    "ones" => mask_u128(w),
                    "const" => u128::from_str_radix(toks[3], 2)
                        .map_err(|_| format!("BTOR2 line {}: bad binary const", line_no + 1))?,
                    "constd" => toks[3]
                        .parse::<u128>()
                        .map_err(|_| format!("BTOR2 line {}: bad decimal const", line_no + 1))?,
                    "consth" => u128::from_str_radix(toks[3], 16)
                        .map_err(|_| format!("BTOR2 line {}: bad hex const", line_no + 1))?,
                    _ => 0,
                };
                let e = ts.bv_const(w, val);
                lid_to_expr.insert(lid, e);
            }
            "init" => {
                let st = resolve(toks[3], &mut ts, &lid_to_expr)?;
                let iv = resolve(toks[4], &mut ts, &lid_to_expr)?;
                ts.set_init(st, iv)?;
            }
            "next" => {
                let st = resolve(toks[3], &mut ts, &lid_to_expr)?;
                let nv = resolve(toks[4], &mut ts, &lid_to_expr)?;
                ts.set_next(st, nv)?;
            }
            "not" => {
                let a = resolve(toks[3], &mut ts, &lid_to_expr)?;
                let e = ts.not(a);
                lid_to_expr.insert(lid, e);
            }
            "and" | "or" | "xor" | "add" | "sub" | "mul" | "eq" | "neq" | "ult" | "ulte"
            | "ugt" | "ugte" | "concat" | "sll" | "srl" => {
                let a = resolve(toks[3], &mut ts, &lid_to_expr)?;
                let b = resolve(toks[4], &mut ts, &lid_to_expr)?;
                let e = match op {
                    "and" => ts.and(a, b),
                    "or" => ts.or(a, b),
                    "xor" => ts.xor(a, b),
                    "add" => ts.add(a, b),
                    "sub" => ts.sub(a, b),
                    "mul" => ts.mul(a, b),
                    "eq" => ts.bv_eq(a, b),
                    "neq" => {
                        let eq = ts.bv_eq(a, b);
                        ts.not(eq)
                    }
                    "ult" => ts.ult(a, b),
                    "ulte" => ts.ule(a, b),
                    "ugt" => ts.ugt(a, b),
                    "ugte" => ts.uge(a, b),
                    "concat" => ts.concat(a, b),
                    "sll" => ts.shl(a, b),
                    "srl" => ts.lshr(a, b),
                    _ => unreachable!(),
                };
                lid_to_expr.insert(lid, e);
            }
            "ite" => {
                let c = resolve(toks[3], &mut ts, &lid_to_expr)?;
                let t = resolve(toks[4], &mut ts, &lid_to_expr)?;
                let f = resolve(toks[5], &mut ts, &lid_to_expr)?;
                let e = ts.ite(c, t, f);
                lid_to_expr.insert(lid, e);
            }
            "slice" => {
                let a = resolve(toks[3], &mut ts, &lid_to_expr)?;
                let hi: u16 = toks[4]
                    .parse()
                    .map_err(|_| format!("BTOR2 line {}: invalid slice hi", line_no + 1))?;
                let lo: u16 = toks[5]
                    .parse()
                    .map_err(|_| format!("BTOR2 line {}: invalid slice lo", line_no + 1))?;
                let e = ts.extract(a, hi, lo);
                lid_to_expr.insert(lid, e);
            }
            "uext" => {
                let a = resolve(toks[3], &mut ts, &lid_to_expr)?;
                let extra: u16 = toks[4]
                    .parse()
                    .map_err(|_| format!("BTOR2 line {}: invalid uext width", line_no + 1))?;
                let e = ts.zero_extend(a, extra);
                lid_to_expr.insert(lid, e);
            }
            "constraint" => {
                let c = resolve(toks[2], &mut ts, &lid_to_expr)?;
                ts.add_constraint(c)?;
            }
            "bad" => {
                let bad_cond = resolve(toks[2], &mut ts, &lid_to_expr)?;
                let safe_cond = ts.not(bad_cond);
                let name = toks
                    .get(3)
                    .map(|s| (*s).to_string())
                    .unwrap_or_else(|| format!("prop_{}", ts.properties.len()));
                ts.add_property(name, safe_cond)?;
            }
            "output" => {}
            other => {
                return Err(format!(
                    "BTOR2 line {}: unsupported operator '{other}'",
                    line_no + 1
                ));
            }
        }
    }

    Ok(ts)
}

// ============================================================================
// Native SMT-LIB2 (QF_BV) Exporter & Parser/Solver
// ============================================================================

/// Export a `TransitionSystem` unrolled for `bound_k` frames (`0..=bound_k`) as an
/// SMT-LIB2 `QF_BV` formula checking whether any safety property can fail.
#[must_use]
pub fn export_smt2_bmc(ts: &TransitionSystem, bound_k: usize) -> String {
    let mut out = String::new();
    out.push_str("; SMT-LIB2 QF_BV BMC query exported by Electrophysics Lab\n");
    out.push_str("(set-logic QF_BV)\n");

    let mut bad_terms: Vec<String> = Vec::new();

    for t in 0..=bound_k {
        for inp in &ts.inputs {
            out.push_str(&format!(
                "(declare-const {}_t{t} (_ BitVec {}))\n",
                inp.name, inp.width
            ));
        }
        for s in &ts.states {
            out.push_str(&format!(
                "(declare-const {}_t{t} (_ BitVec {}))\n",
                s.name, s.width
            ));
        }

        for (id, node) in ts.nodes.iter().enumerate() {
            let expr = match &node.op {
                BvOp::Const { value } => format!("(_ bv{value} {})", node.width),
                BvOp::Input { name } => format!("{name}_t{t}"),
                BvOp::State { name } => format!("{name}_t{t}"),
                BvOp::Not(a) => format!("(bvnot n{a}_t{t})"),
                BvOp::And(a, b) => format!("(bvand n{a}_t{t} n{b}_t{t})"),
                BvOp::Or(a, b) => format!("(bvor n{a}_t{t} n{b}_t{t})"),
                BvOp::Xor(a, b) => format!("(bvxor n{a}_t{t} n{b}_t{t})"),
                BvOp::Add(a, b) => format!("(bvadd n{a}_t{t} n{b}_t{t})"),
                BvOp::Sub(a, b) => format!("(bvsub n{a}_t{t} n{b}_t{t})"),
                BvOp::Mul(a, b) => format!("(bvmul n{a}_t{t} n{b}_t{t})"),
                BvOp::Eq(a, b) => format!("(ite (= n{a}_t{t} n{b}_t{t}) #b1 #b0)"),
                BvOp::Ult(a, b) => format!("(ite (bvult n{a}_t{t} n{b}_t{t}) #b1 #b0)"),
                BvOp::Ule(a, b) => format!("(ite (bvule n{a}_t{t} n{b}_t{t}) #b1 #b0)"),
                BvOp::Ite {
                    cond,
                    then_e,
                    else_e,
                } => {
                    format!("(ite (= n{cond}_t{t} #b1) n{then_e}_t{t} n{else_e}_t{t})")
                }
                BvOp::Concat { hi, lo } => format!("(concat n{hi}_t{t} n{lo}_t{t})"),
                BvOp::Extract { src, hi, lo } => format!("((_ extract {hi} {lo}) n{src}_t{t})"),
                BvOp::ZeroExtend { src, extra } => {
                    format!("((_ zero_extend {extra}) n{src}_t{t})")
                }
                BvOp::Shl(a, b) => format!("(bvshl n{a}_t{t} n{b}_t{t})"),
                BvOp::Lshr(a, b) => format!("(bvlshr n{a}_t{t} n{b}_t{t})"),
            };
            out.push_str(&format!(
                "(define-fun n{id}_t{t} () (_ BitVec {}) {expr})\n",
                node.width
            ));
        }

        if t == 0 {
            for s in &ts.states {
                if let Some(init_e) = s.init {
                    out.push_str(&format!("(assert (= {}_t0 n{init_e}_t0))\n", s.name));
                }
            }
        } else {
            let prev = t - 1;
            for s in &ts.states {
                if let Some(next_e) = s.next {
                    out.push_str(&format!("(assert (= {}_t{t} n{next_e}_t{prev}))\n", s.name));
                }
            }
        }

        for &c in &ts.constraints {
            out.push_str(&format!("(assert (= n{c}_t{t} #b1))\n"));
        }

        for p in &ts.properties {
            bad_terms.push(format!("(= n{}_t{t} #b0)", p.cond));
        }
    }

    if bad_terms.len() == 1 {
        out.push_str(&format!("(assert {})\n", bad_terms[0]));
    } else if !bad_terms.is_empty() {
        out.push_str(&format!("(assert (or {}))\n", bad_terms.join(" ")));
    }
    out.push_str("(check-sat)\n(exit)\n");
    out
}

#[derive(Debug, Clone)]
enum SExpr {
    Atom(String),
    List(Vec<SExpr>),
}

fn parse_sexprs(src: &str) -> Result<Vec<SExpr>, String> {
    let mut tokens: Vec<String> = Vec::new();
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == ';' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if ch == '(' || ch == ')' {
            tokens.push(ch.to_string());
            i += 1;
            continue;
        }
        if ch == '|' {
            i += 1;
            let mut sym = String::new();
            while i < chars.len() && chars[i] != '|' {
                sym.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            tokens.push(sym);
            continue;
        }
        if ch == '"' {
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != '"' {
                s.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            tokens.push(s);
            continue;
        }
        let mut atom = String::new();
        while i < chars.len()
            && !chars[i].is_ascii_whitespace()
            && chars[i] != '('
            && chars[i] != ')'
            && chars[i] != ';'
        {
            atom.push(chars[i]);
            i += 1;
        }
        tokens.push(atom);
    }

    fn read_one(tokens: &[String], pos: &mut usize) -> Result<SExpr, String> {
        let tok = tokens
            .get(*pos)
            .ok_or_else(|| "unexpected EOF in SMT-LIB2 S-expression".to_string())?;
        if tok == "(" {
            *pos += 1;
            let mut items = Vec::new();
            while *pos < tokens.len() && tokens[*pos] != ")" {
                items.push(read_one(tokens, pos)?);
            }
            if tokens.get(*pos).map(String::as_str) != Some(")") {
                return Err("unclosed '(' in SMT-LIB2 input".into());
            }
            *pos += 1;
            Ok(SExpr::List(items))
        } else if tok == ")" {
            Err("unexpected ')' in SMT-LIB2 input".into())
        } else {
            *pos += 1;
            Ok(SExpr::Atom(tok.clone()))
        }
    }

    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos < tokens.len() {
        out.push(read_one(&tokens, &mut pos)?);
    }
    Ok(out)
}

fn parse_smt_sort(expr: &SExpr) -> Result<u16, String> {
    match expr {
        SExpr::Atom(s) if s == "Bool" => Ok(1),
        SExpr::List(items) if items.len() == 3 => {
            if let (SExpr::Atom(u), SExpr::Atom(bv), SExpr::Atom(w)) =
                (&items[0], &items[1], &items[2])
            {
                if u == "_" && bv == "BitVec" {
                    return w
                        .parse::<u16>()
                        .map_err(|_| format!("invalid BitVec width '{w}'"));
                }
            }
            Err(format!("unsupported SMT-LIB2 sort: {:?}", expr))
        }
        _ => Err(format!("unsupported SMT-LIB2 sort: {:?}", expr)),
    }
}

/// Result of parsing & solving an SMT-LIB2 `QF_BV` script natively via CDCL bit-blasting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Smt2SolveResult {
    Sat {
        model: BTreeMap<String, u64>,
        stats: CdclStats,
    },
    Unsat {
        stats: CdclStats,
        drat_verified: bool,
    },
    UnknownBudgetExhausted {
        reason: String,
        stats: CdclStats,
    },
}

/// Parse and solve an SMT-LIB2 `QF_BV` script directly using our native CDCL bit-blaster.
pub fn solve_smt2_qfbv(source: &str, config: CdclConfig) -> Result<Smt2SolveResult, String> {
    let forms = parse_sexprs(source)?;
    let mut enc = TseitinEncoder::new(config.clone());
    let mut decls: BTreeMap<String, Vec<Lit>> = BTreeMap::new();
    let mut env: HashMap<String, Vec<Lit>> = HashMap::new();

    fn eval_smt(
        expr: &SExpr,
        env: &HashMap<String, Vec<Lit>>,
        bb: &mut BitBlaster<'_>,
    ) -> Result<Vec<Lit>, String> {
        match expr {
            SExpr::Atom(a) => {
                if a == "true" {
                    return Ok(vec![bb.c1]);
                }
                if a == "false" {
                    return Ok(vec![bb.c0]);
                }
                if let Some(bin) = a.strip_prefix("#b") {
                    let mut out = Vec::with_capacity(bin.len());
                    for ch in bin.chars().rev() {
                        match ch {
                            '0' => out.push(bb.c0),
                            '1' => out.push(bb.c1),
                            _ => return Err(format!("invalid binary literal '{a}'")),
                        }
                    }
                    return Ok(out);
                }
                if let Some(hex) = a.strip_prefix("#x") {
                    let val = u128::from_str_radix(hex, 16)
                        .map_err(|_| format!("invalid hex literal '{a}'"))?;
                    let w = (hex.len() * 4) as u16;
                    return Ok((0..w)
                        .map(|i| if ((val >> i) & 1) != 0 { bb.c1 } else { bb.c0 })
                        .collect());
                }
                env.get(a)
                    .cloned()
                    .ok_or_else(|| format!("undefined SMT-LIB2 symbol '{a}'"))
            }
            SExpr::List(items) => {
                if items.is_empty() {
                    return Err("empty S-expression".into());
                }
                // Indexed literal `(_ bv<val> <width>)`
                if items.len() == 3 {
                    if let (SExpr::Atom(u), SExpr::Atom(bv), SExpr::Atom(ws)) =
                        (&items[0], &items[1], &items[2])
                    {
                        if u == "_" && bv.starts_with("bv") {
                            let val: u128 = bv[2..]
                                .parse()
                                .map_err(|_| format!("invalid bv literal '{bv}'"))?;
                            let w: u16 =
                                ws.parse().map_err(|_| format!("invalid bv width '{ws}'"))?;
                            return Ok((0..w)
                                .map(|i| if ((val >> i) & 1) != 0 { bb.c1 } else { bb.c0 })
                                .collect());
                        }
                    }
                }
                // Indexed operator `((_ extract hi lo) x)` or `((_ zero_extend k) x)`
                if let SExpr::List(head) = &items[0] {
                    if head.len() >= 3 {
                        if let (SExpr::Atom(u), SExpr::Atom(op)) = (&head[0], &head[1]) {
                            if u == "_" && op == "extract" && head.len() == 4 && items.len() == 2 {
                                let hi: usize = match &head[2] {
                                    SExpr::Atom(s) => s.parse().map_err(|_| "bad extract hi")?,
                                    _ => return Err("bad extract hi".into()),
                                };
                                let lo: usize = match &head[3] {
                                    SExpr::Atom(s) => s.parse().map_err(|_| "bad extract lo")?,
                                    _ => return Err("bad extract lo".into()),
                                };
                                let x = eval_smt(&items[1], env, bb)?;
                                if hi < lo || hi >= x.len() {
                                    return Err(format!(
                                        "extract [{hi}:{lo}] out of bounds for width {}",
                                        x.len()
                                    ));
                                }
                                return Ok(x[lo..=hi].to_vec());
                            }
                            if u == "_"
                                && op == "zero_extend"
                                && head.len() == 3
                                && items.len() == 2
                            {
                                let extra: usize = match &head[2] {
                                    SExpr::Atom(s) => s.parse().map_err(|_| "bad zero_extend")?,
                                    _ => return Err("bad zero_extend".into()),
                                };
                                let mut x = eval_smt(&items[1], env, bb)?;
                                x.resize(x.len() + extra, bb.c0);
                                return Ok(x);
                            }
                        }
                    }
                    return Err(format!("unsupported indexed SMT-LIB2 op: {:?}", head));
                }

                let op = match &items[0] {
                    SExpr::Atom(s) => s.as_str(),
                    _ => return Err("invalid SMT-LIB2 operator".into()),
                };

                match op {
                    "let" => {
                        if items.len() != 3 {
                            return Err("let requires bindings and body".into());
                        }
                        let mut local = env.clone();
                        if let SExpr::List(bindings) = &items[1] {
                            for b in bindings {
                                if let SExpr::List(pair) = b {
                                    if pair.len() == 2 {
                                        if let SExpr::Atom(nm) = &pair[0] {
                                            let v = eval_smt(&pair[1], env, bb)?;
                                            local.insert(nm.clone(), v);
                                        }
                                    }
                                }
                            }
                        }
                        eval_smt(&items[2], &local, bb)
                    }
                    "not" | "bvnot" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        Ok(a.into_iter().map(|l| l.invert()).collect())
                    }
                    "and" | "bvand" => {
                        let mut acc = eval_smt(&items[1], env, bb)?;
                        for arg in items.iter().skip(2) {
                            let rhs = eval_smt(arg, env, bb)?;
                            acc = acc
                                .iter()
                                .zip(rhs.iter())
                                .map(|(&x, &y)| bb.enc.encode_and(x, y))
                                .collect();
                        }
                        Ok(acc)
                    }
                    "or" | "bvor" => {
                        let mut acc = eval_smt(&items[1], env, bb)?;
                        for arg in items.iter().skip(2) {
                            let rhs = eval_smt(arg, env, bb)?;
                            acc = acc
                                .iter()
                                .zip(rhs.iter())
                                .map(|(&x, &y)| bb.enc.encode_or(x, y))
                                .collect();
                        }
                        Ok(acc)
                    }
                    "xor" | "bvxor" => {
                        let mut acc = eval_smt(&items[1], env, bb)?;
                        for arg in items.iter().skip(2) {
                            let rhs = eval_smt(arg, env, bb)?;
                            acc = acc
                                .iter()
                                .zip(rhs.iter())
                                .map(|(&x, &y)| bb.enc.encode_xor(x, y))
                                .collect();
                        }
                        Ok(acc)
                    }
                    "=>" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(vec![bb.enc.encode_or(a[0].invert(), b[0])])
                    }
                    "bvadd" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(bb.bv_add_with_carry(&a, &b, bb.c0).0)
                    }
                    "bvsub" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(bb.bv_sub_with_borrow_carry(&a, &b).0)
                    }
                    "bvmul" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(bb.bv_mul(&a, &b))
                    }
                    "=" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(vec![bb.bv_eq(&a, &b)])
                    }
                    "distinct" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(vec![bb.bv_eq(&a, &b).invert()])
                    }
                    "bvult" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(vec![bb.bv_ult(&a, &b)])
                    }
                    "bvule" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(vec![bb.bv_ult(&b, &a).invert()])
                    }
                    "bvugt" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(vec![bb.bv_ult(&b, &a)])
                    }
                    "bvuge" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(vec![bb.bv_ult(&a, &b).invert()])
                    }
                    "bvshl" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(bb.bv_shift(&a, &b, true))
                    }
                    "bvlshr" => {
                        let a = eval_smt(&items[1], env, bb)?;
                        let b = eval_smt(&items[2], env, bb)?;
                        Ok(bb.bv_shift(&a, &b, false))
                    }
                    "concat" => {
                        let hi = eval_smt(&items[1], env, bb)?;
                        let lo = eval_smt(&items[2], env, bb)?;
                        let mut out = lo;
                        out.extend_from_slice(&hi);
                        Ok(out)
                    }
                    "ite" => {
                        let c = eval_smt(&items[1], env, bb)?;
                        let t = eval_smt(&items[2], env, bb)?;
                        let f = eval_smt(&items[3], env, bb)?;
                        Ok(t.iter()
                            .zip(f.iter())
                            .map(|(&tv, &fv)| bb.enc.encode_mux(c[0], tv, fv))
                            .collect())
                    }
                    other => Err(format!("unsupported SMT-LIB2 QF_BV operator '{other}'")),
                }
            }
        }
    }

    for form in &forms {
        let SExpr::List(items) = form else {
            continue;
        };
        let Some(SExpr::Atom(cmd)) = items.first() else {
            continue;
        };
        match cmd.as_str() {
            "set-logic" | "set-info" | "set-option" | "exit" | "get-model" => {}
            "declare-const" => {
                if items.len() != 3 {
                    return Err("declare-const expects name and sort".into());
                }
                let SExpr::Atom(name) = &items[1] else {
                    return Err("declare-const expects symbol name".into());
                };
                let w = parse_smt_sort(&items[2])?;
                let mut bb = BitBlaster::new(&mut enc);
                let bits = bb.fresh_vec(w);
                decls.insert(name.clone(), bits.clone());
                env.insert(name.clone(), bits);
            }
            "declare-fun" => {
                if items.len() != 4 {
                    return Err("declare-fun expects name, arg-list, and sort".into());
                }
                let SExpr::Atom(name) = &items[1] else {
                    return Err("declare-fun expects symbol name".into());
                };
                let w = parse_smt_sort(&items[3])?;
                let mut bb = BitBlaster::new(&mut enc);
                let bits = bb.fresh_vec(w);
                decls.insert(name.clone(), bits.clone());
                env.insert(name.clone(), bits);
            }
            "define-fun" => {
                if items.len() != 5 {
                    return Err("define-fun expects name, params, sort, and body".into());
                }
                let SExpr::Atom(name) = &items[1] else {
                    return Err("define-fun expects symbol name".into());
                };
                let mut bb = BitBlaster::new(&mut enc);
                let bits = eval_smt(&items[4], &env, &mut bb)?;
                env.insert(name.clone(), bits);
            }
            "assert" => {
                if items.len() != 2 {
                    return Err("assert expects 1 Boolean formula".into());
                }
                let cond = {
                    let mut bb = BitBlaster::new(&mut enc);
                    let v = eval_smt(&items[1], &env, &mut bb)?;
                    if v.len() != 1 {
                        return Err(format!("assert expression must be 1-bit, got {}", v.len()));
                    }
                    v[0]
                };
                enc.add_clause(&[cond]);
            }
            "check-sat" => {
                return match enc.solver.solve() {
                    CdclSatResult::Sat { model, stats } => {
                        let mut out_model = BTreeMap::new();
                        for (name, bits) in &decls {
                            out_model
                                .insert(name.clone(), read_u128_from_model(bits, &model) as u64);
                        }
                        Ok(Smt2SolveResult::Sat {
                            model: out_model,
                            stats,
                        })
                    }
                    CdclSatResult::Unsat { stats, drat_proof } => {
                        let drat_verified = if let Some(ref proof) = drat_proof {
                            verify_drat_proof(&enc.original_clauses, proof)?;
                            true
                        } else {
                            false
                        };
                        Ok(Smt2SolveResult::Unsat {
                            stats,
                            drat_verified,
                        })
                    }
                    CdclSatResult::UnknownBudgetExhausted { reason, stats } => {
                        Ok(Smt2SolveResult::UnknownBudgetExhausted { reason, stats })
                    }
                };
            }
            other => {
                return Err(format!("unsupported SMT-LIB2 command '{other}'"));
            }
        }
    }

    Err("SMT-LIB2 script contained no (check-sat) command".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmc_finds_counterexample_with_resimulation_and_btor2_smt2_roundtrip() {
        // 3-bit counter initialized to 0, increments by 1 each cycle, safety property: cnt != 5
        let mut ts = TransitionSystem::new("cnt3_bug");
        let cnt = ts.add_state("cnt", 3);
        let c0 = ts.bv_const(3, 0);
        let c1 = ts.bv_const(3, 1);
        let c5 = ts.bv_const(3, 5);
        let nxt = ts.add(cnt, c1);
        ts.set_init(cnt, c0).unwrap();
        ts.set_next(cnt, nxt).unwrap();
        let eq5 = ts.bv_eq(cnt, c5);
        let safe = ts.not(eq5);
        ts.add_property("cnt_ne_5", safe).unwrap();

        let rep = run_bmc(&ts, 8, CdclConfig::default()).expect("BMC must succeed");
        match rep.verdict {
            FormalVerdict::Counterexample(cex) => {
                assert_eq!(cex.failing_cycle, 5);
                assert!(cex.verified_by_resimulation);
                assert_eq!(cex.cycles[5].states["cnt"], 5);
                assert!(cex.btor2_witness.starts_with("sat\nb0\n"));
            }
            other => panic!("expected Counterexample at cycle 5, got {:?}", other),
        }

        // Round-trip via BTOR2 and re-run BMC
        let btor2 = export_btor2(&ts);
        let parsed = parse_btor2(&btor2).expect("BTOR2 round-trip must parse");
        let rep2 = run_bmc(&parsed, 8, CdclConfig::default()).expect("BMC on parsed BTOR2");
        assert!(matches!(
            rep2.verdict,
            FormalVerdict::Counterexample(ref c) if c.failing_cycle == 5
        ));

        // Export SMT-LIB2 QF_BV BMC at k=5 -> SAT, and at k=4 -> UNSAT
        let smt_k5 = export_smt2_bmc(&ts, 5);
        assert!(matches!(
            solve_smt2_qfbv(&smt_k5, CdclConfig::default()).unwrap(),
            Smt2SolveResult::Sat { .. }
        ));
        let smt_k4 = export_smt2_bmc(&ts, 4);
        assert!(matches!(
            solve_smt2_qfbv(
                &smt_k4,
                CdclConfig {
                    record_drat: true,
                    ..CdclConfig::default()
                }
            )
            .unwrap(),
            Smt2SolveResult::Unsat {
                drat_verified: true,
                ..
            }
        ));
    }

    #[test]
    fn k_induction_proves_bounded_saturating_counter_with_drat() {
        // 3-bit saturating counter: init 0, next = (cnt < 4) ? (cnt + 1) : cnt. Property: cnt <= 4.
        let mut ts = TransitionSystem::new("sat_cnt3");
        let cnt = ts.add_state("cnt", 3);
        let c0 = ts.bv_const(3, 0);
        let c1 = ts.bv_const(3, 1);
        let c4 = ts.bv_const(3, 4);
        let lt4 = ts.ult(cnt, c4);
        let inc = ts.add(cnt, c1);
        let nxt = ts.ite(lt4, inc, cnt);
        ts.set_init(cnt, c0).unwrap();
        ts.set_next(cnt, nxt).unwrap();
        let prop = ts.ule(cnt, c4);
        ts.add_property("cnt_le_4", prop).unwrap();

        let rep = run_k_induction(
            &ts,
            4,
            true,
            CdclConfig {
                record_drat: true,
                ..CdclConfig::default()
            },
        )
        .expect("k-induction must succeed");
        assert!(
            matches!(
                rep.verdict,
                FormalVerdict::Proven {
                    induction_k: 1,
                    drat_verified: true
                }
            ),
            "expected k=1 DRAT-verified proof, got {:?}",
            rep.verdict
        );
    }
}
