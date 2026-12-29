//! TODO V2-2.2 — And-Inverter Graph (AIG) Bit-Blaster & K-Feasible Cut-Based
//! Liberty Technology Mapper targeting the full SKY130A standard-cell library
//! (with no 96-cell limit).

use crate::aig_synth::{
    aig_refcounts, cec_verify_aig_vs_mapped, optimize_aig_mig, AigSynthReport, CecReport,
};
use crate::liberty::{
    eval_liberty_function_scalar, eval_liberty_function_tt6, sky130a_hd_builtin_liberty,
    validate_liberty_functional_completeness, LibertyCompletenessReport, LibertyLibrary,
};
use crate::rtl_ir::{
    compile_verilog_to_rtl_ir, width_mask, BinaryOp, PortDir, RtlCell, RtlCellKind, RtlModule,
    SignalRef, UnaryOp,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// AIG literal: `(node_id << 1) | inverted_bit`.
/// `Lit(0)` = constant 0, `Lit(1)` = constant 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AigLit(pub u32);

impl AigLit {
    pub const FALSE: Self = Self(0);
    pub const TRUE: Self = Self(1);

    #[inline]
    pub fn from_node(node: u32, inverted: bool) -> Self {
        Self((node << 1) | u32::from(inverted))
    }

    #[inline]
    pub fn node(self) -> u32 {
        self.0 >> 1
    }

    #[inline]
    pub fn is_inv(self) -> bool {
        (self.0 & 1) != 0
    }

    #[inline]
    pub fn invert(self) -> Self {
        Self(self.0 ^ 1)
    }

    #[inline]
    pub fn is_const(self) -> bool {
        self.0 <= 1
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AigNode {
    Const0,
    Pi { name: String, bit: u16 },
    DffOut { name: String, bit: u16 },
    And { a: AigLit, b: AigLit },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AigDff {
    pub name: String,
    pub bit: u16,
    pub q_node: u32,
    pub clk: String,
    pub rst: Option<String>,
    pub rst_active_high: bool,
    pub rst_bit: bool,
    pub d_lit: AigLit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AigGraph {
    pub module_name: String,
    pub nodes: Vec<AigNode>,
    pub primary_inputs: Vec<(String, u16, u32)>,
    pub primary_outputs: Vec<(String, u16, AigLit)>,
    pub dffs: Vec<AigDff>,
    #[serde(skip)]
    strash: BTreeMap<(AigLit, AigLit), u32>,
}

impl AigGraph {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            nodes: vec![AigNode::Const0],
            primary_inputs: Vec::new(),
            primary_outputs: Vec::new(),
            dffs: Vec::new(),
            strash: BTreeMap::new(),
        }
    }

    pub fn add_pi(&mut self, name: impl Into<String>, bit: u16) -> AigLit {
        let name = name.into();
        let id = self.nodes.len() as u32;
        self.nodes.push(AigNode::Pi {
            name: name.clone(),
            bit,
        });
        self.primary_inputs.push((name, bit, id));
        AigLit::from_node(id, false)
    }

    pub fn add_dff_placeholder(&mut self, name: impl Into<String>, bit: u16) -> u32 {
        let id = self.nodes.len() as u32;
        self.nodes.push(AigNode::DffOut {
            name: name.into(),
            bit,
        });
        id
    }

    pub fn and(&mut self, a: AigLit, b: AigLit) -> AigLit {
        if a == AigLit::FALSE || b == AigLit::FALSE || a == b.invert() {
            return AigLit::FALSE;
        }
        if a == AigLit::TRUE {
            return b;
        }
        if b == AigLit::TRUE || a == b {
            return a;
        }
        let key = if a <= b { (a, b) } else { (b, a) };
        if let Some(&id) = self.strash.get(&key) {
            return AigLit::from_node(id, false);
        }
        let id = self.nodes.len() as u32;
        self.nodes.push(AigNode::And { a: key.0, b: key.1 });
        self.strash.insert(key, id);
        AigLit::from_node(id, false)
    }

    pub fn or(&mut self, a: AigLit, b: AigLit) -> AigLit {
        self.and(a.invert(), b.invert()).invert()
    }

    pub fn xor(&mut self, a: AigLit, b: AigLit) -> AigLit {
        let t1 = self.and(a, b.invert());
        let t2 = self.and(a.invert(), b);
        self.or(t1, t2)
    }

    pub fn mux(&mut self, sel: AigLit, a_false: AigLit, b_true: AigLit) -> AigLit {
        let t1 = self.and(sel, b_true);
        let t2 = self.and(sel.invert(), a_false);
        self.or(t1, t2)
    }

    pub fn and_gate_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n, AigNode::And { .. }))
            .count()
    }
}

fn const_bits(val: u64, width: u16) -> Vec<AigLit> {
    (0..width)
        .map(|b| {
            if ((val >> b) & 1) != 0 {
                AigLit::TRUE
            } else {
                AigLit::FALSE
            }
        })
        .collect()
}

fn resize_bits(bits: &[AigLit], width: u16) -> Vec<AigLit> {
    let mut out = Vec::with_capacity(width as usize);
    for i in 0..(width as usize) {
        out.push(bits.get(i).copied().unwrap_or(AigLit::FALSE));
    }
    out
}

fn aig_ripple_add(aig: &mut AigGraph, a: &[AigLit], b: &[AigLit], cin: AigLit) -> Vec<AigLit> {
    let w = a.len().max(b.len());
    let mut out = Vec::with_capacity(w);
    let mut c = cin;
    for i in 0..w {
        let ai = a.get(i).copied().unwrap_or(AigLit::FALSE);
        let bi = b.get(i).copied().unwrap_or(AigLit::FALSE);
        let p = aig.xor(ai, bi);
        let s = aig.xor(p, c);
        let g = aig.and(ai, bi);
        let pc = aig.and(p, c);
        c = aig.or(g, pc);
        out.push(s);
    }
    out
}

fn aig_array_mul(aig: &mut AigGraph, a: &[AigLit], b: &[AigLit], out_w: usize) -> Vec<AigLit> {
    let mut acc = vec![AigLit::FALSE; out_w];
    for (j, &bj) in b.iter().enumerate() {
        if j >= out_w {
            break;
        }
        let mut partial = vec![AigLit::FALSE; out_w];
        for (i, &ai) in a.iter().enumerate() {
            if i + j < out_w {
                partial[i + j] = aig.and(ai, bj);
            }
        }
        acc = aig_ripple_add(aig, &acc, &partial, AigLit::FALSE);
    }
    acc
}

fn aig_barrel_shift(
    aig: &mut AigGraph,
    a: &[AigLit],
    sh: &[AigLit],
    left: bool,
    out_w: usize,
) -> Vec<AigLit> {
    let mut cur = resize_bits(a, out_w as u16);
    let max_stages = sh.len().min(6);
    for (stage, &sh_bit) in sh.iter().enumerate().take(max_stages) {
        let shift_amt = 1usize << stage;
        let mut next = Vec::with_capacity(out_w);
        for i in 0..out_w {
            let shifted = if left {
                if i >= shift_amt {
                    cur[i - shift_amt]
                } else {
                    AigLit::FALSE
                }
            } else if i + shift_amt < out_w {
                cur[i + shift_amt]
            } else {
                AigLit::FALSE
            };
            next.push(aig.mux(sh_bit, cur[i], shifted));
        }
        cur = next;
    }
    cur
}

fn aig_eq(aig: &mut AigGraph, a: &[AigLit], b: &[AigLit]) -> AigLit {
    let w = a.len().max(b.len());
    let mut eq = AigLit::TRUE;
    for i in 0..w {
        let ai = a.get(i).copied().unwrap_or(AigLit::FALSE);
        let bi = b.get(i).copied().unwrap_or(AigLit::FALSE);
        let bit_eq = aig.xor(ai, bi).invert();
        eq = aig.and(eq, bit_eq);
    }
    eq
}

fn aig_ult(aig: &mut AigGraph, a: &[AigLit], b: &[AigLit]) -> AigLit {
    let w = a.len().max(b.len());
    let mut lt = AigLit::FALSE;
    for i in 0..w {
        let ai = a.get(i).copied().unwrap_or(AigLit::FALSE);
        let bi = b.get(i).copied().unwrap_or(AigLit::FALSE);
        let a_lt_b = aig.and(ai.invert(), bi);
        let a_eq_b = aig.xor(ai, bi).invert();
        let eq_prev = aig.and(a_eq_b, lt);
        lt = aig.or(a_lt_b, eq_prev);
    }
    lt
}

fn aig_or_reduce(aig: &mut AigGraph, bits: &[AigLit]) -> AigLit {
    let mut acc = AigLit::FALSE;
    for &b in bits {
        acc = aig.or(acc, b);
    }
    acc
}

/// Bit-blast a lowered `RtlModule` into a structurally hashed `AigGraph`.
pub fn bitblast_rtl_module(module: &RtlModule) -> Result<AigGraph, String> {
    if !module.processes.is_empty() {
        return Err("bitblast_rtl_module requires lowered processes".into());
    }
    let mut aig = AigGraph::new(&module.name);
    let mut wire_bits: BTreeMap<String, Vec<AigLit>> = BTreeMap::new();

    // 1. Primary inputs
    for w in module.wires.values() {
        if w.dir == PortDir::Input {
            let bits = (0..w.width).map(|b| aig.add_pi(&w.name, b)).collect();
            wire_bits.insert(w.name.clone(), bits);
        }
    }

    // 2. Pre-allocate DFF Q output nodes
    let mut dff_cells: Vec<&RtlCell> = Vec::new();
    for cell in &module.cells {
        if matches!(cell.kind, RtlCellKind::Dff { .. }) {
            let mut q_bits = Vec::with_capacity(cell.out_width as usize);
            for b in 0..cell.out_width {
                let qn = aig.add_dff_placeholder(&cell.out_wire, b);
                q_bits.push(AigLit::from_node(qn, false));
            }
            wire_bits.insert(cell.out_wire.clone(), q_bits);
            dff_cells.push(cell);
        }
    }

    // 3. Topologically bit-blast combinational cells
    let comb_cells: Vec<&RtlCell> = module
        .cells
        .iter()
        .filter(|c| !matches!(c.kind, RtlCellKind::Dff { .. }))
        .collect();
    let mut done = vec![false; comb_cells.len()];

    let resolve_sig =
        |sig: &SignalRef, wb: &BTreeMap<String, Vec<AigLit>>| -> Option<Vec<AigLit>> {
            match sig {
                SignalRef::Const { value, width } => Some(const_bits(*value, *width)),
                SignalRef::Wire { name, width } => wb.get(name).map(|v| resize_bits(v, *width)),
            }
        };

    for _pass in 0..=(comb_cells.len() + 1) {
        let mut progressed = false;
        for (idx, cell) in comb_cells.iter().enumerate() {
            if done[idx] {
                continue;
            }
            let w = cell.out_width;
            let bits_opt: Option<Vec<AigLit>> = match &cell.kind {
                RtlCellKind::Buf { a } => resolve_sig(a, &wire_bits).map(|v| resize_bits(&v, w)),
                RtlCellKind::Unary { op, a } => resolve_sig(a, &wire_bits).map(|va| match op {
                    UnaryOp::BitNot => resize_bits(&va, w)
                        .into_iter()
                        .map(|l| l.invert())
                        .collect(),
                    UnaryOp::LogNot => vec![aig_or_reduce(&mut aig, &va).invert()],
                    UnaryOp::Neg => {
                        let inv: Vec<AigLit> = resize_bits(&va, w)
                            .into_iter()
                            .map(|l| l.invert())
                            .collect();
                        let zeros = vec![AigLit::FALSE; w as usize];
                        aig_ripple_add(&mut aig, &inv, &zeros, AigLit::TRUE)
                    }
                }),
                RtlCellKind::Binary { op, a, b } => {
                    match (resolve_sig(a, &wire_bits), resolve_sig(b, &wire_bits)) {
                        (Some(va), Some(vb)) => {
                            let res = match op {
                                BinaryOp::And => {
                                    let ra = resize_bits(&va, w);
                                    let rb = resize_bits(&vb, w);
                                    ra.into_iter().zip(rb).map(|(x, y)| aig.and(x, y)).collect()
                                }
                                BinaryOp::Or => {
                                    let ra = resize_bits(&va, w);
                                    let rb = resize_bits(&vb, w);
                                    ra.into_iter().zip(rb).map(|(x, y)| aig.or(x, y)).collect()
                                }
                                BinaryOp::Xor => {
                                    let ra = resize_bits(&va, w);
                                    let rb = resize_bits(&vb, w);
                                    ra.into_iter().zip(rb).map(|(x, y)| aig.xor(x, y)).collect()
                                }
                                BinaryOp::Add => {
                                    let ra = resize_bits(&va, w);
                                    let rb = resize_bits(&vb, w);
                                    aig_ripple_add(&mut aig, &ra, &rb, AigLit::FALSE)
                                }
                                BinaryOp::Sub => {
                                    let ra = resize_bits(&va, w);
                                    let rb: Vec<AigLit> = resize_bits(&vb, w)
                                        .into_iter()
                                        .map(|l| l.invert())
                                        .collect();
                                    aig_ripple_add(&mut aig, &ra, &rb, AigLit::TRUE)
                                }
                                BinaryOp::Mul => aig_array_mul(&mut aig, &va, &vb, w as usize),
                                BinaryOp::Shl => {
                                    aig_barrel_shift(&mut aig, &va, &vb, true, w as usize)
                                }
                                BinaryOp::Shr => {
                                    aig_barrel_shift(&mut aig, &va, &vb, false, w as usize)
                                }
                                BinaryOp::Eq => vec![aig_eq(&mut aig, &va, &vb)],
                                BinaryOp::Neq => vec![aig_eq(&mut aig, &va, &vb).invert()],
                                BinaryOp::Lt => vec![aig_ult(&mut aig, &va, &vb)],
                                BinaryOp::Gt => vec![aig_ult(&mut aig, &vb, &va)],
                                BinaryOp::Le => vec![aig_ult(&mut aig, &vb, &va).invert()],
                                BinaryOp::Ge => vec![aig_ult(&mut aig, &va, &vb).invert()],
                                BinaryOp::LogAnd => {
                                    let ra = aig_or_reduce(&mut aig, &va);
                                    let rb = aig_or_reduce(&mut aig, &vb);
                                    vec![aig.and(ra, rb)]
                                }
                                BinaryOp::LogOr => {
                                    let ra = aig_or_reduce(&mut aig, &va);
                                    let rb = aig_or_reduce(&mut aig, &vb);
                                    vec![aig.or(ra, rb)]
                                }
                            };
                            Some(resize_bits(&res, w))
                        }
                        _ => None,
                    }
                }
                RtlCellKind::Mux {
                    sel,
                    a_false,
                    b_true,
                } => match (
                    resolve_sig(sel, &wire_bits),
                    resolve_sig(a_false, &wire_bits),
                    resolve_sig(b_true, &wire_bits),
                ) {
                    (Some(vs), Some(va), Some(vb)) => {
                        let s_bit = aig_or_reduce(&mut aig, &vs);
                        let ra = resize_bits(&va, w);
                        let rb = resize_bits(&vb, w);
                        Some(
                            ra.into_iter()
                                .zip(rb)
                                .map(|(x, y)| aig.mux(s_bit, x, y))
                                .collect(),
                        )
                    }
                    _ => None,
                },
                RtlCellKind::Pmux { default, cases } => {
                    let def_opt = resolve_sig(default, &wire_bits);
                    let cases_opt: Option<Vec<(Vec<AigLit>, Vec<AigLit>)>> = cases
                        .iter()
                        .map(|(s, v)| {
                            Some((resolve_sig(s, &wire_bits)?, resolve_sig(v, &wire_bits)?))
                        })
                        .collect();
                    match (def_opt, cases_opt) {
                        (Some(def), Some(cs)) => {
                            let mut cur = resize_bits(&def, w);
                            for (s_bits, v_bits) in cs.into_iter().rev() {
                                let s = aig_or_reduce(&mut aig, &s_bits);
                                let rv = resize_bits(&v_bits, w);
                                cur = cur
                                    .into_iter()
                                    .zip(rv)
                                    .map(|(f_bit, t_bit)| aig.mux(s, f_bit, t_bit))
                                    .collect();
                            }
                            Some(cur)
                        }
                        _ => None,
                    }
                }
                RtlCellKind::Slice { a, hi, lo } => resolve_sig(a, &wire_bits).map(|va| {
                    (*lo..=*hi)
                        .map(|b| va.get(b as usize).copied().unwrap_or(AigLit::FALSE))
                        .collect()
                }),
                RtlCellKind::Concat { parts } => {
                    let parts_opt: Option<Vec<Vec<AigLit>>> =
                        parts.iter().map(|p| resolve_sig(p, &wire_bits)).collect();
                    parts_opt.map(|ps| {
                        // Parts are MSB-first; bit vector is LSB-first
                        let mut out = Vec::with_capacity(w as usize);
                        for p in ps.into_iter().rev() {
                            out.extend(p);
                        }
                        resize_bits(&out, w)
                    })
                }
                RtlCellKind::MemRd { .. } | RtlCellKind::MemWr { .. } => {
                    return Err(
                        "memory arrays are mapped as SRAM macros, not combinational AIGs".into(),
                    );
                }
                RtlCellKind::Dff { .. } => unreachable!(),
            };
            if let Some(bits) = bits_opt {
                wire_bits.insert(cell.out_wire.clone(), bits);
                done[idx] = true;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    if done.iter().any(|&d| !d) {
        return Err("combinational cycle or unresolved wire during AIG bit-blasting".into());
    }

    // 4. Bind DFF D-inputs
    for cell in dff_cells {
        if let RtlCellKind::Dff {
            clk,
            rst,
            rst_active_high,
            rst_val,
            en,
            d,
            ..
        } = &cell.kind
        {
            let q_bits = wire_bits[&cell.out_wire].clone();
            let mut d_bits = resolve_sig(d, &wire_bits)
                .ok_or_else(|| format!("unresolved D-input for register '{}'", cell.out_wire))?;
            if let Some(en_sig) = en {
                let en_bits = resolve_sig(en_sig, &wire_bits)
                    .ok_or_else(|| format!("unresolved EN for register '{}'", cell.out_wire))?;
                let en_bit = aig_or_reduce(&mut aig, &en_bits);
                d_bits = q_bits
                    .iter()
                    .zip(d_bits.iter())
                    .map(|(&qb, &db)| aig.mux(en_bit, qb, db))
                    .collect();
            }
            for b in 0..cell.out_width {
                let q_node = q_bits[b as usize].node();
                aig.dffs.push(AigDff {
                    name: cell.out_wire.clone(),
                    bit: b,
                    q_node,
                    clk: clk.clone(),
                    rst: rst.clone(),
                    rst_active_high: *rst_active_high,
                    rst_bit: ((rst_val >> b) & 1) != 0,
                    d_lit: d_bits[b as usize],
                });
            }
        }
    }

    // 5. Primary outputs
    for w in module.wires.values() {
        if matches!(w.dir, PortDir::Output | PortDir::Inout) {
            let bits = wire_bits
                .get(&w.name)
                .cloned()
                .unwrap_or_else(|| vec![AigLit::FALSE; w.width as usize]);
            for (b, &lit) in bits.iter().enumerate() {
                aig.primary_outputs.push((w.name.clone(), b as u16, lit));
            }
        }
    }

    Ok(aig)
}

// ---------------------------------------------------------------------------
// 4-Feasible Cut Enumeration & Liberty Supergate Matcher
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct PriorityCut {
    leaves: Vec<u32>,
    tt: u64,
    depth: u32,
}

fn eval_cut_tt6(
    aig: &AigGraph,
    node_id: u32,
    leaves: &[u32],
    memo: &mut BTreeMap<u32, u64>,
) -> u64 {
    const VAR6: [u64; 6] = [
        0xAAAA_AAAA_AAAA_AAAA,
        0xCCCC_CCCC_CCCC_CCCC,
        0xF0F0_F0F0_F0F0_F0F0,
        0xFF00_FF00_FF00_FF00,
        0xFFFF_0000_FFFF_0000,
        0xFFFF_FFFF_0000_0000,
    ];
    if let Some(&v) = memo.get(&node_id) {
        return v;
    }
    if let Some(pos) = leaves.iter().position(|&l| l == node_id) {
        let v = VAR6[pos];
        memo.insert(node_id, v);
        return v;
    }
    let val = match aig.nodes[node_id as usize] {
        AigNode::Const0 | AigNode::Pi { .. } | AigNode::DffOut { .. } => 0u64,
        AigNode::And { a, b } => {
            let mut ta = eval_cut_tt6(aig, a.node(), leaves, memo);
            if a.is_inv() {
                ta = !ta;
            }
            let mut tb = eval_cut_tt6(aig, b.node(), leaves, memo);
            if b.is_inv() {
                tb = !tb;
            }
            ta & tb
        }
    };
    memo.insert(node_id, val);
    val
}

fn merge_sorted_leaves(a: &[u32], b: &[u32], k_max: usize) -> Option<Vec<u32>> {
    let mut out = Vec::with_capacity(k_max);
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        let next = if a[i] < b[j] {
            let v = a[i];
            i += 1;
            v
        } else if b[j] < a[i] {
            let v = b[j];
            j += 1;
            v
        } else {
            let v = a[i];
            i += 1;
            j += 1;
            v
        };
        if out.len() >= k_max {
            return None;
        }
        out.push(next);
    }
    for &v in &a[i..] {
        if out.len() >= k_max {
            return None;
        }
        out.push(v);
    }
    for &v in &b[j..] {
        if out.len() >= k_max {
            return None;
        }
        out.push(v);
    }
    Some(out)
}

fn is_subset_sorted(sub: &[u32], sup: &[u32]) -> bool {
    if sub.len() > sup.len() {
        return false;
    }
    let mut j = 0;
    for &x in sub {
        while j < sup.len() && sup[j] < x {
            j += 1;
        }
        if j >= sup.len() || sup[j] != x {
            return false;
        }
        j += 1;
    }
    true
}

/// Enumerate up to `max_cuts` priority-ordered `k <= k_max` (up to 6) feasible cuts per AIG node.
fn enumerate_k6_priority_cuts(
    aig: &AigGraph,
    k_max: usize,
    max_cuts: usize,
    objective: MapObjective,
) -> Vec<Vec<PriorityCut>> {
    let k_lim = k_max.clamp(2, 6);
    let n = aig.nodes.len();
    let mut all_cuts: Vec<Vec<PriorityCut>> = vec![Vec::new(); n];
    let mut node_depth = vec![0u32; n];

    for id in 0..n {
        match &aig.nodes[id] {
            AigNode::Const0 => {}
            AigNode::Pi { .. } | AigNode::DffOut { .. } => {
                all_cuts[id].push(PriorityCut {
                    leaves: vec![id as u32],
                    tt: 0xAAAA_AAAA_AAAA_AAAA,
                    depth: 0,
                });
            }
            AigNode::And { a, b } => {
                node_depth[id] =
                    1 + node_depth[a.node() as usize].max(node_depth[b.node() as usize]);
                let mut cands: Vec<Vec<u32>> = Vec::new();
                for ca in &all_cuts[a.node() as usize] {
                    for cb in &all_cuts[b.node() as usize] {
                        if let Some(merged) = merge_sorted_leaves(&ca.leaves, &cb.leaves, k_lim) {
                            cands.push(merged);
                        }
                    }
                }
                cands.sort();
                cands.dedup();
                // Sort by size first for fast subset dominance pruning
                cands.sort_by(|x, y| x.len().cmp(&y.len()).then_with(|| x.cmp(y)));
                let mut pruned: Vec<(Vec<u32>, u32)> = Vec::new();
                for c in cands {
                    if !pruned.iter().any(|(p, _)| is_subset_sorted(p, &c)) {
                        let cdepth = c
                            .iter()
                            .map(|&lf| node_depth[lf as usize])
                            .max()
                            .unwrap_or(0)
                            + 1;
                        pruned.push((c, cdepth));
                    }
                }
                // Priority ranking: delay-driven prefers minimum cut depth, area-driven prefers
                // compact supports with high reuse potential
                pruned.sort_by(|(la, da), (lb, db)| match objective {
                    MapObjective::MinDelay => da
                        .cmp(db)
                        .then_with(|| la.len().cmp(&lb.len()))
                        .then_with(|| la.cmp(lb)),
                    MapObjective::MinArea => la
                        .len()
                        .cmp(&lb.len())
                        .then_with(|| da.cmp(db))
                        .then_with(|| la.cmp(lb)),
                });
                // Always retain the direct 2-input fanin cut `{a.node(), b.node()}` so every
                // AIG node is guaranteed coverable by any functionally complete 2-input `.lib` basis.
                let direct_cut = if a.node() != 0 && b.node() != 0 && a.node() != b.node() {
                    let mut dc = vec![a.node(), b.node()];
                    dc.sort_unstable();
                    Some(dc)
                } else {
                    None
                };

                pruned.truncate(max_cuts.saturating_sub(2));
                if let Some(dc) = direct_cut {
                    if !pruned.iter().any(|(l, _)| l == &dc) {
                        pruned.push((dc, node_depth[id]));
                    }
                }

                let mut node_cuts = Vec::with_capacity(pruned.len() + 1);
                node_cuts.push(PriorityCut {
                    leaves: vec![id as u32],
                    tt: 0xAAAA_AAAA_AAAA_AAAA,
                    depth: node_depth[id],
                });
                for (leaves, depth) in pruned {
                    let mut memo = BTreeMap::new();
                    let tt = eval_cut_tt6(aig, id as u32, &leaves, &mut memo);
                    node_cuts.push(PriorityCut { leaves, tt, depth });
                }
                all_cuts[id] = node_cuts;
            }
        }
    }
    all_cuts
}

#[derive(Debug, Clone)]
struct LibCandidate {
    cell_name: String,
    pin_order: Vec<String>,
    in_inv_mask: u8,
    area_um2: f64,
    nom_delay_ns: f64,
}

#[derive(Debug, Clone)]
struct DffCellSpec {
    cell_name: String,
    clk_pin: String,
    d_pin: String,
    q_pin: String,
    ctrl_pin: Option<String>,
    ctrl_active_low: bool,
}

#[derive(Debug, Clone)]
struct MultiOutSpec {
    cell_name: String,
    in_pins: Vec<String>,
    sum_pin: String,
    carry_pin: String,
    area_um2: f64,
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    let mut res = Vec::new();
    let mut cur: Vec<usize> = (0..n).collect();
    fn heap(k: usize, arr: &mut [usize], out: &mut Vec<Vec<usize>>) {
        if k == 1 {
            out.push(arr.to_vec());
            return;
        }
        heap(k - 1, arr, out);
        for i in 0..(k - 1) {
            if k.is_multiple_of(2) {
                arr.swap(i, k - 1);
            } else {
                arr.swap(0, k - 1);
            }
            heap(k - 1, arr, out);
        }
    }
    if n == 0 {
        res.push(Vec::new());
    } else {
        heap(n, &mut cur, &mut res);
    }
    res
}

fn apply_input_negation_tt6(tt: u64, inv_mask: u8, k: usize) -> u64 {
    let mut out = 0u64;
    for idx in 0..64u32 {
        let mut mapped = idx;
        for b in 0..k {
            if ((inv_mask >> b) & 1) != 0 {
                mapped ^= 1 << b;
            }
        }
        if ((tt >> mapped) & 1) != 0 {
            out |= 1u64 << idx;
        }
    }
    out
}

/// Index all `k <= 6` combinational cells, drive-strength families, multi-output `HA`/`FA` cells,
/// and sequential DFF templates from any parsed `LibertyLibrary`.
type SizeVariant = (String, Vec<String>, f64);
type SizeFamilyMap = BTreeMap<(usize, u64), Vec<SizeVariant>>;

struct TechLibMatcher {
    table: BTreeMap<(usize, u64), Vec<LibCandidate>>,
    /// Maps `(num_inputs, tt6_in_sorted_pin_order)` -> size variants sorted by ascending area.
    size_families: SizeFamilyMap,
    /// Maps `cell_name` -> `(num_inputs, tt6_in_sorted_pin_order)` for O(1) family lookup.
    cell_family_key: BTreeMap<String, (usize, u64)>,
    inv_cell: String,
    inv_in_pin: String,
    inv_out_pin: String,
    inv_area: f64,
    inv_delay: f64,
    buf_cell: String,
    dff_plain: Option<DffCellSpec>,
    dff_reset: Option<DffCellSpec>,
    dff_set: Option<DffCellSpec>,
    ha_cell: Option<MultiOutSpec>,
    fa_cell: Option<MultiOutSpec>,
}

impl TechLibMatcher {
    fn from_liberty(lib: &LibertyLibrary) -> Result<Self, String> {
        // Fail-closed check: refuse any incomplete `.lib` lacking inverter or 2-input nonlinear basis
        let _completeness =
            validate_liberty_functional_completeness(lib).map_err(|e| e.to_string())?;

        let mut table: BTreeMap<(usize, u64), Vec<LibCandidate>> = BTreeMap::new();
        let mut size_families: SizeFamilyMap = BTreeMap::new();
        let mut cell_family_key: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut inv_info: Option<(String, String, String, f64, f64)> = None;
        let mut buf_cell: Option<String> = None;
        let mut dff_plain: Option<DffCellSpec> = None;
        let mut dff_reset: Option<DffCellSpec> = None;
        let mut dff_set: Option<DffCellSpec> = None;
        let mut ha_cell: Option<MultiOutSpec> = None;
        let mut fa_cell: Option<MultiOutSpec> = None;

        for cell in lib.cells.values() {
            if cell.is_sequential() {
                if let Some(ff) = &cell.ff {
                    let clk_pin = cell
                        .pins
                        .values()
                        .find(|p| p.clock)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| ff.clocked_on.trim().trim_matches('!').to_string());
                    let d_pin = ff.next_state.trim().trim_matches('!').to_string();
                    let q_pin = cell
                        .output_pin()
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| "Q".into());
                    let parse_ctrl = |expr: &str| -> (String, bool) {
                        let t = expr.trim();
                        let active_low = t.starts_with('!') || t.ends_with('\'');
                        let pname = t
                            .trim_matches(|c| c == '!' || c == '\'' || c == ' ')
                            .to_string();
                        (pname, active_low)
                    };
                    if let (None, None) = (&ff.clear, &ff.preset) {
                        let replace = dff_plain
                            .as_ref()
                            .is_none_or(|cur| lib.cells[&cur.cell_name].area_um2 > cell.area_um2);
                        if replace {
                            dff_plain = Some(DffCellSpec {
                                cell_name: cell.name.clone(),
                                clk_pin,
                                d_pin,
                                q_pin,
                                ctrl_pin: None,
                                ctrl_active_low: false,
                            });
                        }
                    } else if let (Some(clr), None) = (&ff.clear, &ff.preset) {
                        let (cp, alow) = parse_ctrl(clr);
                        let replace = dff_reset
                            .as_ref()
                            .is_none_or(|cur| lib.cells[&cur.cell_name].area_um2 > cell.area_um2);
                        if replace {
                            dff_reset = Some(DffCellSpec {
                                cell_name: cell.name.clone(),
                                clk_pin,
                                d_pin,
                                q_pin,
                                ctrl_pin: Some(cp),
                                ctrl_active_low: alow,
                            });
                        }
                    } else if let (None, Some(pre)) = (&ff.clear, &ff.preset) {
                        let (sp, alow) = parse_ctrl(pre);
                        let replace = dff_set
                            .as_ref()
                            .is_none_or(|cur| lib.cells[&cur.cell_name].area_um2 > cell.area_um2);
                        if replace {
                            dff_set = Some(DffCellSpec {
                                cell_name: cell.name.clone(),
                                clk_pin,
                                d_pin,
                                q_pin,
                                ctrl_pin: Some(sp),
                                ctrl_active_low: alow,
                            });
                        }
                    }
                }
                continue;
            }

            let in_pins: Vec<&str> = cell
                .input_pins()
                .into_iter()
                .map(|p| p.name.as_str())
                .collect();
            let k = in_pins.len();
            if k == 0 || k > 6 {
                continue;
            }

            let out_pins = cell.output_pins();
            // Detect multi-output HA (k=2: XOR + AND) and FA (k=3: XOR3 + MAJ3) cells
            if out_pins.len() >= 2 && (k == 2 || k == 3) {
                let mut sum_p = None;
                let mut carry_p = None;
                for op in &out_pins {
                    let Some(f) = op.function.as_deref() else {
                        continue;
                    };
                    let Ok(tt) = eval_liberty_function_tt6(f, &in_pins) else {
                        continue;
                    };
                    if k == 2 {
                        if tt == 0x6666_6666_6666_6666 {
                            sum_p = Some(op.name.clone());
                        } else if tt == 0x8888_8888_8888_8888 {
                            carry_p = Some(op.name.clone());
                        }
                    } else if k == 3 {
                        if tt == 0x9696_9696_9696_9696 {
                            sum_p = Some(op.name.clone());
                        } else if tt == 0xE8E8_E8E8_E8E8_E8E8 {
                            carry_p = Some(op.name.clone());
                        }
                    }
                }
                if let (Some(sp), Some(cp)) = (sum_p, carry_p) {
                    let spec = MultiOutSpec {
                        cell_name: cell.name.clone(),
                        in_pins: in_pins.iter().map(|s| (*s).to_string()).collect(),
                        sum_pin: sp,
                        carry_pin: cp,
                        area_um2: cell.area_um2,
                    };
                    if k == 2 && ha_cell.as_ref().is_none_or(|c| spec.area_um2 < c.area_um2) {
                        ha_cell = Some(spec);
                    } else if k == 3 && fa_cell.as_ref().is_none_or(|c| spec.area_um2 < c.area_um2)
                    {
                        fa_cell = Some(spec);
                    }
                }
                continue;
            }

            let Some(out_pin) = out_pins.first().copied() else {
                continue;
            };
            let Some(func) = out_pin.function.as_deref() else {
                continue;
            };
            let nom_delay = in_pins
                .iter()
                .filter_map(|p| cell.eval_arc(p, 0.08, 0.012).map(|(d, _, _)| d))
                .fold(0.0_f64, f64::max);

            let base_tt = eval_liberty_function_tt6(func, &in_pins).map_err(|e| e.to_string())?;
            size_families.entry((k, base_tt)).or_default().push((
                cell.name.clone(),
                in_pins.iter().map(|s| (*s).to_string()).collect(),
                cell.area_um2,
            ));
            cell_family_key.insert(cell.name.clone(), (k, base_tt));

            if k == 1 && base_tt == 0x5555_5555_5555_5555 {
                let replace = inv_info.as_ref().is_none_or(|cur| cell.area_um2 < cur.3);
                if replace {
                    inv_info = Some((
                        cell.name.clone(),
                        in_pins[0].to_string(),
                        out_pin.name.clone(),
                        cell.area_um2,
                        nom_delay,
                    ));
                }
            }
            if k == 1 && base_tt == 0xAAAA_AAAA_AAAA_AAAA && buf_cell.is_none() {
                buf_cell = Some(cell.name.clone());
            }

            // Index pin permutations & input polarities (full NPN for k<=3, permutations for k=4,
            // canonical orderings for k=5..6)
            let perms: Vec<Vec<usize>> = if k <= 4 {
                permutations(k)
            } else {
                let mut p = vec![(0..k).collect::<Vec<_>>()];
                let mut rev = (0..k).collect::<Vec<_>>();
                rev.reverse();
                p.push(rev);
                p
            };
            let max_inv_mask: u8 = if k <= 3 { 1u8 << k } else { 1u8 };
            for perm in perms {
                let ordered_pins: Vec<&str> = perm.iter().map(|&i| in_pins[i]).collect();
                let p_tt =
                    eval_liberty_function_tt6(func, &ordered_pins).map_err(|e| e.to_string())?;
                for inv_mask in 0..max_inv_mask {
                    let eff_tt = if inv_mask == 0 {
                        p_tt
                    } else {
                        apply_input_negation_tt6(p_tt, inv_mask, k)
                    };
                    let entry = table.entry((k, eff_tt)).or_default();
                    if !entry
                        .iter()
                        .any(|c| c.cell_name == cell.name && c.in_inv_mask == inv_mask)
                    {
                        entry.push(LibCandidate {
                            cell_name: cell.name.clone(),
                            pin_order: ordered_pins.iter().map(|s| (*s).to_string()).collect(),
                            in_inv_mask: inv_mask,
                            area_um2: cell.area_um2,
                            nom_delay_ns: nom_delay,
                        });
                    }
                }
            }
        }

        for fam in size_families.values_mut() {
            fam.sort_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
        }

        let (inv_cell, inv_in_pin, inv_out_pin, inv_area, inv_delay) =
            inv_info.ok_or_else(|| {
                "LIB_INCOMPLETE_BASIS: Liberty library must provide a 1-input inverter cell (!A)"
                    .to_string()
            })?;
        let buf_cell = buf_cell.unwrap_or_else(|| inv_cell.clone());
        Ok(Self {
            table,
            size_families,
            cell_family_key,
            inv_cell,
            inv_in_pin,
            inv_out_pin,
            inv_area,
            inv_delay,
            buf_cell,
            dff_plain,
            dff_reset,
            dff_set,
            ha_cell,
            fa_cell,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapObjective {
    MinDelay,
    MinArea,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MappedCell {
    pub instance_name: String,
    pub cell_type: String,
    pub is_sequential: bool,
    pub inputs: BTreeMap<String, String>,
    pub output_pin: String,
    pub output_net: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_outputs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MappedNetlist {
    pub module_name: String,
    pub library_name: String,
    pub objective: MapObjective,
    pub primary_inputs: Vec<(String, u16)>,
    pub primary_outputs: Vec<(String, u16)>,
    /// Maps `(port_name, bit)` -> driving net name (`"__CONST0__"`, `"__CONST1__"`, PI net, or cell output net).
    pub output_drivers: BTreeMap<String, String>,
    pub cells: Vec<MappedCell>,
    pub aig_and_nodes: usize,
    pub total_cells: usize,
    pub sequential_cells: usize,
    pub combinational_cells: usize,
    pub cell_histogram: BTreeMap<String, usize>,
    pub total_area_um2: f64,
    pub critical_path_ns: f64,
    pub leakage_power_nw: f64,
    pub dynamic_internal_power_pj: f64,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct MatchChoice {
    leaves: Vec<u32>,
    cand: LibCandidate,
    arrival_ns: f64,
    area_flow: f64,
}

/// Fuse matched single-output `(XOR2, AND2)` and `(XOR3, MAJ3)` cell pairs sharing identical
/// input nets into single multi-output `HA` (`ha_1`/`addh_1`) and `FA` (`fa_1`/`addf_1`) cells.
fn fuse_multi_output_cells(
    cells: &mut Vec<MappedCell>,
    matcher: &TechLibMatcher,
    lib: &LibertyLibrary,
) -> usize {
    let mut fused = 0usize;
    let Some(ha_spec) = &matcher.ha_cell else {
        return 0;
    };

    // Build lookup of 2-input XOR and AND cells keyed by sorted input net pair
    let mut xor2_by_pair: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut and2_by_pair: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (idx, mc) in cells.iter().enumerate() {
        if mc.is_sequential || !mc.extra_outputs.is_empty() || mc.inputs.len() != 2 {
            continue;
        }
        let Some(&(2, tt)) = matcher.cell_family_key.get(&mc.cell_type) else {
            continue;
        };
        let mut nets: Vec<String> = mc.inputs.values().cloned().collect();
        nets.sort();
        let key = (nets[0].clone(), nets[1].clone());
        if tt == 0x6666_6666_6666_6666 {
            xor2_by_pair.entry(key).or_insert(idx);
        } else if tt == 0x8888_8888_8888_8888 {
            and2_by_pair.entry(key).or_insert(idx);
        }
    }

    let mut remove_indices = BTreeSet::new();
    for (key, x_idx) in &xor2_by_pair {
        if let Some(&a_idx) = and2_by_pair.get(key) {
            if *x_idx == a_idx || remove_indices.contains(x_idx) || remove_indices.contains(&a_idx)
            {
                continue;
            }
            let x_area = lib
                .cells
                .get(&cells[*x_idx].cell_type)
                .map(|c| c.area_um2)
                .unwrap_or(10.0);
            let a_area = lib
                .cells
                .get(&cells[a_idx].cell_type)
                .map(|c| c.area_um2)
                .unwrap_or(6.0);
            if ha_spec.area_um2 <= x_area + a_area + 1e-6 {
                let keep = (*x_idx).min(a_idx);
                let drop = (*x_idx).max(a_idx);
                let sum_net = cells[*x_idx].output_net.clone();
                let carry_net = cells[a_idx].output_net.clone();
                let mut inputs = BTreeMap::new();
                inputs.insert(ha_spec.in_pins[0].clone(), key.0.clone());
                inputs.insert(ha_spec.in_pins[1].clone(), key.1.clone());
                let mut extra = BTreeMap::new();
                extra.insert(ha_spec.carry_pin.clone(), carry_net);
                cells[keep] = MappedCell {
                    instance_name: format!("HA_{}", cells[keep].instance_name),
                    cell_type: ha_spec.cell_name.clone(),
                    is_sequential: false,
                    inputs,
                    output_pin: ha_spec.sum_pin.clone(),
                    output_net: sum_net,
                    extra_outputs: extra,
                };
                remove_indices.insert(drop);
                fused += 1;
            }
        }
    }

    if !remove_indices.is_empty() {
        let mut idx = 0usize;
        cells.retain(|_| {
            let keep = !remove_indices.contains(&idx);
            idx += 1;
            keep
        });
    }

    // Also fuse 3-input `(XOR3, MAJ3)` pairs into multi-output `FA` (`fa_1`/`addf_1`) when available
    if let Some(fa_spec) = &matcher.fa_cell {
        let mut xor3_by_tri: BTreeMap<(String, String, String), usize> = BTreeMap::new();
        let mut maj3_by_tri: BTreeMap<(String, String, String), usize> = BTreeMap::new();
        for (idx, mc) in cells.iter().enumerate() {
            if mc.is_sequential || !mc.extra_outputs.is_empty() || mc.inputs.len() != 3 {
                continue;
            }
            let Some(&(3, tt)) = matcher.cell_family_key.get(&mc.cell_type) else {
                continue;
            };
            let mut nets: Vec<String> = mc.inputs.values().cloned().collect();
            nets.sort();
            let key = (nets[0].clone(), nets[1].clone(), nets[2].clone());
            if tt == 0x9696_9696_9696_9696 {
                xor3_by_tri.entry(key).or_insert(idx);
            } else if tt == 0xE8E8_E8E8_E8E8_E8E8 {
                maj3_by_tri.entry(key).or_insert(idx);
            }
        }
        let mut fa_rm = BTreeSet::new();
        for (key, x_idx) in &xor3_by_tri {
            if let Some(&m_idx) = maj3_by_tri.get(key) {
                if *x_idx == m_idx || fa_rm.contains(x_idx) || fa_rm.contains(&m_idx) {
                    continue;
                }
                let keep = (*x_idx).min(m_idx);
                let drop = (*x_idx).max(m_idx);
                let sum_net = cells[*x_idx].output_net.clone();
                let carry_net = cells[m_idx].output_net.clone();
                let mut inputs = BTreeMap::new();
                inputs.insert(fa_spec.in_pins[0].clone(), key.0.clone());
                inputs.insert(fa_spec.in_pins[1].clone(), key.1.clone());
                inputs.insert(fa_spec.in_pins[2].clone(), key.2.clone());
                let mut extra = BTreeMap::new();
                extra.insert(fa_spec.carry_pin.clone(), carry_net);
                cells[keep] = MappedCell {
                    instance_name: format!("FA_{}", cells[keep].instance_name),
                    cell_type: fa_spec.cell_name.clone(),
                    is_sequential: false,
                    inputs,
                    output_pin: fa_spec.sum_pin.clone(),
                    output_net: sum_net,
                    extra_outputs: extra,
                };
                fa_rm.insert(drop);
                fused += 1;
            }
        }
        if !fa_rm.is_empty() {
            let mut idx = 0usize;
            cells.retain(|_| {
                let keep = !fa_rm.contains(&idx);
                idx += 1;
                keep
            });
        }
    }
    fused
}

/// Evaluate exact fanout capacitive loads, NLDM arrival times, output slews, and backward
/// required-time slacks across a mapped netlist.
#[allow(clippy::type_complexity)]
fn evaluate_mapped_sta(
    mapped_cells: &[MappedCell],
    pi_names: &BTreeMap<u32, String>,
    output_drivers: &BTreeMap<String, String>,
    lib: &LibertyLibrary,
) -> (
    BTreeMap<String, f64>,
    BTreeMap<String, f64>,
    BTreeMap<String, f64>,
    BTreeMap<String, f64>,
    f64,
    f64,
    f64,
    f64,
) {
    let mut net_load_pf: BTreeMap<String, f64> = BTreeMap::new();
    for mc in mapped_cells {
        if let Some(lcell) = lib.cells.get(&mc.cell_type) {
            for (pin_name, net_name) in &mc.inputs {
                let cap = lcell
                    .pins
                    .get(pin_name)
                    .map(|p| p.capacitance_pf)
                    .unwrap_or(0.0035);
                *net_load_pf.entry(net_name.clone()).or_insert(0.002) += cap;
            }
        }
    }
    for drv in output_drivers.values() {
        *net_load_pf.entry(drv.clone()).or_insert(0.002) += 0.015;
    }

    let mut net_arr: BTreeMap<String, f64> = BTreeMap::new();
    let mut net_slew: BTreeMap<String, f64> = BTreeMap::new();
    net_arr.insert("__CONST0__".into(), 0.0);
    net_arr.insert("__CONST1__".into(), 0.0);
    net_slew.insert("__CONST0__".into(), 0.02);
    net_slew.insert("__CONST1__".into(), 0.02);
    for net in pi_names.values() {
        net_arr.insert(net.clone(), 0.0);
        net_slew.insert(net.clone(), 0.05);
    }

    let mut total_area = 0.0_f64;
    let mut total_leak = 0.0_f64;
    let mut total_dyn_pj = 0.0_f64;

    for mc in mapped_cells {
        if let Some(lcell) = lib.cells.get(&mc.cell_type) {
            total_area += lcell.area_um2;
            total_leak += lcell.leakage_power_nw;
            if mc.is_sequential {
                let ld = net_load_pf.get(&mc.output_net).copied().unwrap_or(0.005);
                let clk_pin = lcell
                    .pins
                    .values()
                    .find(|p| p.clock)
                    .map(|p| p.name.as_str())
                    .unwrap_or("CLK");
                let (d_cq, slew_q, pwr) = lcell
                    .eval_arc_for_output(&mc.output_pin, clk_pin, 0.05, ld)
                    .unwrap_or((0.20, 0.06, 0.04));
                net_arr.insert(mc.output_net.clone(), d_cq);
                net_slew.insert(mc.output_net.clone(), slew_q);
                total_dyn_pj += pwr;
            }
        }
    }

    // Forward topological arrival/slew propagation
    for mc in mapped_cells {
        if mc.is_sequential {
            continue;
        }
        let Some(lcell) = lib.cells.get(&mc.cell_type) else {
            continue;
        };
        let mut cell_pwr = 0.0_f64;
        let mut outs: Vec<(&str, &str)> = vec![(mc.output_pin.as_str(), mc.output_net.as_str())];
        for (ep, en) in &mc.extra_outputs {
            outs.push((ep.as_str(), en.as_str()));
        }
        for (opin, onet) in outs {
            let ld = net_load_pf.get(onet).copied().unwrap_or(0.005);
            let mut worst_arr = 0.0_f64;
            let mut worst_slew = 0.05_f64;
            for (pin_name, in_net) in &mc.inputs {
                let in_arr = net_arr.get(in_net).copied().unwrap_or(0.0);
                let in_sl = net_slew.get(in_net).copied().unwrap_or(0.05);
                let (delay, out_sl, pwr) = lcell
                    .eval_arc_for_output(opin, pin_name, in_sl, ld)
                    .unwrap_or((0.05, 0.06, 0.01));
                if in_arr + delay >= worst_arr {
                    worst_arr = in_arr + delay;
                    worst_slew = out_sl;
                }
                cell_pwr = cell_pwr.max(pwr);
            }
            net_arr.insert(onet.to_string(), worst_arr);
            net_slew.insert(onet.to_string(), worst_slew);
        }
        total_dyn_pj += cell_pwr;
    }

    let mut crit_path = 0.0_f64;
    for drv in output_drivers.values() {
        crit_path = crit_path.max(net_arr.get(drv).copied().unwrap_or(0.0));
    }
    for mc in mapped_cells {
        if mc.is_sequential {
            if let Some(d_net) = mc.inputs.get("D") {
                crit_path = crit_path.max(net_arr.get(d_net).copied().unwrap_or(0.0));
            }
        }
    }

    // Backward required-time & slack propagation
    let mut net_req: BTreeMap<String, f64> = BTreeMap::new();
    for drv in output_drivers.values() {
        net_req.insert(drv.clone(), crit_path);
    }
    for mc in mapped_cells {
        if mc.is_sequential {
            if let Some(d_net) = mc.inputs.get("D") {
                net_req.insert(d_net.clone(), crit_path);
            }
        }
    }
    for mc in mapped_cells.iter().rev() {
        if mc.is_sequential {
            continue;
        }
        let Some(lcell) = lib.cells.get(&mc.cell_type) else {
            continue;
        };
        let mut outs: Vec<(&str, &str)> = vec![(mc.output_pin.as_str(), mc.output_net.as_str())];
        for (ep, en) in &mc.extra_outputs {
            outs.push((ep.as_str(), en.as_str()));
        }
        for (opin, onet) in outs {
            let out_req = net_req.get(onet).copied().unwrap_or(crit_path);
            let ld = net_load_pf.get(onet).copied().unwrap_or(0.005);
            for (pin_name, in_net) in &mc.inputs {
                let in_sl = net_slew.get(in_net).copied().unwrap_or(0.05);
                let (delay, _, _) = lcell
                    .eval_arc_for_output(opin, pin_name, in_sl, ld)
                    .unwrap_or((0.05, 0.06, 0.01));
                let req = out_req - delay;
                net_req
                    .entry(in_net.clone())
                    .and_modify(|r| *r = r.min(req))
                    .or_insert(req);
            }
        }
    }

    let mut net_slack: BTreeMap<String, f64> = BTreeMap::new();
    for (net, &arr) in &net_arr {
        let req = net_req.get(net).copied().unwrap_or(crit_path);
        net_slack.insert(net.clone(), req - arr);
    }

    (
        net_load_pf,
        net_arr,
        net_slew,
        net_slack,
        crit_path,
        total_area,
        total_leak,
        total_dyn_pj,
    )
}

/// Fanout/slew-aware gate sizing pass selecting optimal `_1`/`_2`/`_4` drive strengths.
fn size_mapped_netlist_gates(
    mapped_cells: &mut [MappedCell],
    pi_names: &BTreeMap<u32, String>,
    output_drivers: &BTreeMap<String, String>,
    matcher: &TechLibMatcher,
    lib: &LibertyLibrary,
    objective: MapObjective,
) -> usize {
    let mut resized = 0usize;
    for _iter in 0..3 {
        let (net_load_pf, _net_arr, net_slew, net_slack, crit_path, _, _, _) =
            evaluate_mapped_sta(mapped_cells, pi_names, output_drivers, lib);
        let mut changed = false;

        for mc in mapped_cells.iter_mut() {
            if mc.is_sequential || !mc.extra_outputs.is_empty() {
                continue;
            }
            let Some(fam_key) = matcher.cell_family_key.get(&mc.cell_type) else {
                continue;
            };
            let Some(variants) = matcher.size_families.get(fam_key) else {
                continue;
            };
            if variants.len() <= 1 {
                continue;
            }

            let ld = net_load_pf.get(&mc.output_net).copied().unwrap_or(0.005);
            let slack = net_slack.get(&mc.output_net).copied().unwrap_or(crit_path);
            let worst_in_slew = mc
                .inputs
                .values()
                .map(|n| net_slew.get(n).copied().unwrap_or(0.05))
                .fold(0.05_f64, f64::max);

            let want_speed = match objective {
                MapObjective::MinDelay => slack <= (0.12 * crit_path).max(0.03) || ld >= 0.016,
                MapObjective::MinArea => ld >= 0.028 && slack <= (0.04 * crit_path).max(0.015),
            };

            let eval_variant = |vname: &str| -> (f64, f64) {
                let Some(lc) = lib.cells.get(vname) else {
                    return (f64::INFINITY, f64::INFINITY);
                };
                let mut wd = 0.0_f64;
                let mut ws = 0.0_f64;
                for pin in mc.inputs.keys() {
                    if let Some((d, sl, _)) = lc.eval_arc(pin, worst_in_slew, ld) {
                        wd = wd.max(d);
                        ws = ws.max(sl);
                    }
                }
                (wd, ws)
            };

            let cur_name = mc.cell_type.clone();
            let (cur_d, cur_s) = eval_variant(&cur_name);

            let best_name = if want_speed {
                // Pick smallest variant that beats current delay by >= 1.5 ps or fixes slow slew (> 0.16 ns)
                let mut chosen = cur_name.clone();
                let mut best_d = cur_d;
                for (vname, _, _) in variants {
                    let (vd, vs) = eval_variant(vname);
                    if vd < best_d - 0.0015 || (cur_s > 0.16 && vs < cur_s - 0.01 && vd <= best_d) {
                        best_d = vd;
                        chosen = vname.clone();
                    }
                }
                chosen
            } else {
                // Non-critical, light-load net: downsize to smallest area variant (`_1`)
                variants[0].0.clone()
            };

            if best_name != mc.cell_type {
                mc.cell_type = best_name;
                resized += 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    resized
}

/// Technology-map an `AigGraph` onto any parsed `LibertyLibrary` (SKY130A HD, GF180MCU, or
/// arbitrary user `.lib`) using `k <= 6` priority-cut enumeration, iterative required-time slack
/// area recovery, multi-output `HA`/`FA` fusion, and fanout/slew-aware `_1`/`_2`/`_4` gate sizing.
pub fn techmap_aig(
    aig: &AigGraph,
    lib: &LibertyLibrary,
    objective: MapObjective,
) -> Result<MappedNetlist, String> {
    let matcher = TechLibMatcher::from_liberty(lib)?;
    let cuts = enumerate_k6_priority_cuts(aig, 6, 12, objective);
    let refs = aig_refcounts(aig);
    let n = aig.nodes.len();

    // DP tables per (node_id, polarity: 0=pos, 1=neg)
    let mut best_arr = vec![[f64::INFINITY; 2]; n];
    let mut best_area = vec![[f64::INFINITY; 2]; n];
    let mut best_choice: Vec<[Option<MatchChoice>; 2]> = vec![[None, None]; n];

    best_arr[0] = [0.0, 0.0];
    best_area[0] = [0.0, 0.0];

    let eval_cand_cost = |id: usize,
                          cut: &PriorityCut,
                          cand: &LibCandidate,
                          arr_tbl: &[[f64; 2]],
                          area_tbl: &[[f64; 2]]|
     -> Option<(f64, f64)> {
        let est_load = 0.002 + 0.0038 * (refs[id].max(1) as f64);
        let stage_delay = lib
            .cells
            .get(&cand.cell_name)
            .map(|lc| {
                cand.pin_order
                    .iter()
                    .filter_map(|p| lc.eval_arc(p, 0.08, est_load).map(|(d, _, _)| d))
                    .fold(0.0_f64, f64::max)
            })
            .unwrap_or(cand.nom_delay_ns);
        let mut max_in_arr = 0.0_f64;
        let mut sum_in_area = 0.0_f64;
        for (i, &leaf) in cut.leaves.iter().enumerate() {
            let lpol = usize::from(((cand.in_inv_mask >> i) & 1) != 0);
            let la = arr_tbl[leaf as usize][lpol];
            if !la.is_finite() {
                return None;
            }
            max_in_arr = max_in_arr.max(la);
            let lref = f64::from(refs[leaf as usize].max(1));
            sum_in_area += area_tbl[leaf as usize][lpol] / lref;
        }
        Some((max_in_arr + stage_delay, cand.area_um2 + sum_in_area))
    };

    // Pass 1: Delay-optimal or area-flow priority-cut cover
    for id in 1..n {
        match &aig.nodes[id] {
            AigNode::Const0 => {}
            AigNode::Pi { .. } | AigNode::DffOut { .. } => {
                best_arr[id][0] = 0.0;
                best_area[id][0] = 0.0;
                best_arr[id][1] = matcher.inv_delay;
                best_area[id][1] = matcher.inv_area;
                best_choice[id][1] = Some(MatchChoice {
                    leaves: vec![id as u32],
                    cand: LibCandidate {
                        cell_name: matcher.inv_cell.clone(),
                        pin_order: vec![matcher.inv_in_pin.clone()],
                        in_inv_mask: 0,
                        area_um2: matcher.inv_area,
                        nom_delay_ns: matcher.inv_delay,
                    },
                    arrival_ns: matcher.inv_delay,
                    area_flow: matcher.inv_area,
                });
            }
            AigNode::And { .. } => {
                for cut in &cuts[id] {
                    if cut.leaves.len() == 1 && cut.leaves[0] == id as u32 {
                        continue;
                    }
                    let k = cut.leaves.len();
                    for pol in 0..2usize {
                        let target_tt = if pol == 0 { cut.tt } else { !cut.tt };
                        if let Some(cands) = matcher.table.get(&(k, target_tt)) {
                            for cand in cands {
                                let Some((arr, af)) =
                                    eval_cand_cost(id, cut, cand, &best_arr, &best_area)
                                else {
                                    continue;
                                };
                                let better = match objective {
                                    MapObjective::MinDelay => {
                                        arr < best_arr[id][pol] - 1e-9
                                            || ((arr - best_arr[id][pol]).abs() <= 1e-9
                                                && af < best_area[id][pol])
                                    }
                                    MapObjective::MinArea => {
                                        af < best_area[id][pol] - 1e-9
                                            || ((af - best_area[id][pol]).abs() <= 1e-9
                                                && arr < best_arr[id][pol])
                                    }
                                };
                                if better {
                                    best_arr[id][pol] = arr;
                                    best_area[id][pol] = af;
                                    best_choice[id][pol] = Some(MatchChoice {
                                        leaves: cut.leaves.clone(),
                                        cand: cand.clone(),
                                        arrival_ns: arr,
                                        area_flow: af,
                                    });
                                }
                            }
                        }
                    }
                }

                // Allow deriving either polarity by inverting the opposite polarity
                for pol in 0..2usize {
                    let opp = 1 - pol;
                    if best_arr[id][opp].is_finite() {
                        let arr = best_arr[id][opp] + matcher.inv_delay;
                        let af = best_area[id][opp] + matcher.inv_area;
                        let better = !best_arr[id][pol].is_finite()
                            || match objective {
                                MapObjective::MinDelay => arr < best_arr[id][pol] - 1e-9,
                                MapObjective::MinArea => af < best_area[id][pol] - 1e-9,
                            };
                        if better {
                            best_arr[id][pol] = arr;
                            best_area[id][pol] = af;
                            best_choice[id][pol] = Some(MatchChoice {
                                leaves: vec![id as u32],
                                cand: LibCandidate {
                                    cell_name: matcher.inv_cell.clone(),
                                    pin_order: vec![matcher.inv_in_pin.clone()],
                                    in_inv_mask: u8::try_from(opp).unwrap_or(0),
                                    area_um2: matcher.inv_area,
                                    nom_delay_ns: matcher.inv_delay,
                                },
                                arrival_ns: arr,
                                area_flow: af,
                            });
                        }
                    }
                }
            }
        }
    }

    // Pass 2: Backward required-time slack propagation + iterative area recovery on slack > 0 nodes
    let mut max_root_arr = 0.0_f64;
    for &(_, _, lit) in &aig.primary_outputs {
        let a = best_arr[lit.node() as usize][usize::from(lit.is_inv())];
        if a.is_finite() {
            max_root_arr = max_root_arr.max(a);
        }
    }
    for dff in &aig.dffs {
        let a = best_arr[dff.d_lit.node() as usize][usize::from(dff.d_lit.is_inv())];
        if a.is_finite() {
            max_root_arr = max_root_arr.max(a);
        }
    }
    if max_root_arr > 0.0 {
        let target_arr = match objective {
            MapObjective::MinDelay => max_root_arr * 1.005,
            MapObjective::MinArea => max_root_arr * 1.10,
        };
        let mut req = vec![[f64::INFINITY; 2]; n];
        for &(_, _, lit) in &aig.primary_outputs {
            let p = usize::from(lit.is_inv());
            req[lit.node() as usize][p] = req[lit.node() as usize][p].min(target_arr);
        }
        for dff in &aig.dffs {
            let p = usize::from(dff.d_lit.is_inv());
            req[dff.d_lit.node() as usize][p] = req[dff.d_lit.node() as usize][p].min(target_arr);
        }
        for id in (1..n).rev() {
            for pol in 0..2usize {
                let r = req[id][pol];
                if !r.is_finite() {
                    continue;
                }
                if let Some(ch) = &best_choice[id][pol] {
                    let stage_d = ch.cand.nom_delay_ns;
                    for (i, &leaf) in ch.leaves.iter().enumerate() {
                        if leaf as usize == id {
                            continue;
                        }
                        let lpol = usize::from(((ch.cand.in_inv_mask >> i) & 1) != 0);
                        req[leaf as usize][lpol] = req[leaf as usize][lpol].min(r - stage_d);
                    }
                }
            }
        }
        // Re-select minimum area-flow cover within required-time budget
        for id in 1..n {
            if !matches!(aig.nodes[id], AigNode::And { .. }) {
                continue;
            }
            for cut in &cuts[id] {
                if cut.leaves.len() == 1 && cut.leaves[0] == id as u32 {
                    continue;
                }
                let k = cut.leaves.len();
                for pol in 0..2usize {
                    let budget = req[id][pol];
                    if !budget.is_finite() {
                        continue;
                    }
                    let target_tt = if pol == 0 { cut.tt } else { !cut.tt };
                    if let Some(cands) = matcher.table.get(&(k, target_tt)) {
                        for cand in cands {
                            let Some((arr, af)) =
                                eval_cand_cost(id, cut, cand, &best_arr, &best_area)
                            else {
                                continue;
                            };
                            if arr <= budget + 1e-9 && af < best_area[id][pol] - 1e-9 {
                                best_arr[id][pol] = arr;
                                best_area[id][pol] = af;
                                best_choice[id][pol] = Some(MatchChoice {
                                    leaves: cut.leaves.clone(),
                                    cand: cand.clone(),
                                    arrival_ns: arr,
                                    area_flow: af,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // Reconstruct mapped standard-cell cover top-down with memoization
    let mut mapped_cells: Vec<MappedCell> = Vec::new();
    let mut net_memo: BTreeMap<(u32, usize), String> = BTreeMap::new();
    let mut inst_counter = 0usize;

    let mut pi_names: BTreeMap<u32, String> = BTreeMap::new();
    for (name, bit, id) in &aig.primary_inputs {
        let net = format!("{name}[{bit}]");
        pi_names.insert(*id, net.clone());
        net_memo.insert((*id, 0), net);
    }
    for dff in &aig.dffs {
        let q_net = format!("{}[{}]", dff.name, dff.bit);
        net_memo.insert((dff.q_node, 0), q_net);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_lit(
        node: u32,
        pol: usize,
        _aig: &AigGraph,
        lib: &LibertyLibrary,
        best_choice: &[[Option<MatchChoice>; 2]],
        net_memo: &mut BTreeMap<(u32, usize), String>,
        mapped_cells: &mut Vec<MappedCell>,
        inst_counter: &mut usize,
    ) -> Result<String, String> {
        if node == 0 {
            return Ok(if pol == 0 {
                "__CONST0__".into()
            } else {
                "__CONST1__".into()
            });
        }
        if let Some(existing) = net_memo.get(&(node, pol)) {
            return Ok(existing.clone());
        }
        let choice = best_choice[node as usize][pol].as_ref().ok_or_else(|| {
            format!("no technology mapping cover found for AIG node {node} pol {pol}")
        })?;
        let mut input_map = BTreeMap::new();
        for (i, &leaf) in choice.leaves.iter().enumerate() {
            let lpol = usize::from(((choice.cand.in_inv_mask >> i) & 1) != 0);
            let net = emit_lit(
                leaf,
                lpol,
                _aig,
                lib,
                best_choice,
                net_memo,
                mapped_cells,
                inst_counter,
            )?;
            let pin_name = &choice.cand.pin_order[i];
            input_map.insert(pin_name.clone(), net);
        }
        *inst_counter += 1;
        let out_net = format!("n_{node}_{pol}_{}", *inst_counter);
        let out_pin = lib
            .cells
            .get(&choice.cand.cell_name)
            .and_then(|c| c.output_pin())
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Y".into());
        mapped_cells.push(MappedCell {
            instance_name: format!("U_{}", *inst_counter),
            cell_type: choice.cand.cell_name.clone(),
            is_sequential: false,
            inputs: input_map,
            output_pin: out_pin,
            output_net: out_net.clone(),
            extra_outputs: BTreeMap::new(),
        });
        net_memo.insert((node, pol), out_net.clone());
        Ok(out_net)
    }

    // Direct AIG-cut-level multi-output Half Adder (`HA` / `addh`) matching on live sibling
    // `(XOR, AND)` pairs sharing identical 2-leaf supports (handles all 4 input polarities).
    if let Some(ha_spec) = &matcher.ha_cell {
        let mut live_lits: BTreeSet<(u32, usize)> = BTreeSet::new();
        let mut consumers: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        let mut stack: Vec<(u32, usize)> = Vec::new();
        for &(_, _, lit) in &aig.primary_outputs {
            stack.push((lit.node(), usize::from(lit.is_inv())));
            consumers.entry(lit.node()).or_default().insert(u32::MAX);
        }
        for dff in &aig.dffs {
            stack.push((dff.d_lit.node(), usize::from(dff.d_lit.is_inv())));
            consumers
                .entry(dff.d_lit.node())
                .or_default()
                .insert(u32::MAX - 1);
        }
        while let Some((nid, pol)) = stack.pop() {
            if nid == 0 || !live_lits.insert((nid, pol)) {
                continue;
            }
            if let Some(ch) = &best_choice[nid as usize][pol] {
                for (i, &leaf) in ch.leaves.iter().enumerate() {
                    let lpol = usize::from(((ch.cand.in_inv_mask >> i) & 1) != 0);
                    if leaf != nid {
                        consumers.entry(leaf).or_default().insert(nid);
                    }
                    stack.push((leaf, lpol));
                }
            }
        }

        let live_nodes: BTreeSet<u32> = live_lits.iter().map(|&(nid, _)| nid).collect();
        // Map `(u, v, inv_u, inv_v)` -> `(node_id, out_pol)` for XOR and AND cuts
        let mut xor_cuts: BTreeMap<(u32, u32, usize, usize), (u32, usize)> = BTreeMap::new();
        let mut and_cuts: BTreeMap<(u32, u32, usize, usize), (u32, usize)> = BTreeMap::new();

        for &nid in &live_nodes {
            for cut in &cuts[nid as usize] {
                if cut.leaves.len() != 2 {
                    continue;
                }
                let (u, v) = (cut.leaves[0], cut.leaves[1]);
                match cut.tt {
                    0x6666_6666_6666_6666 => {
                        xor_cuts.entry((u, v, 0, 0)).or_insert((nid, 0));
                        xor_cuts.entry((u, v, 1, 1)).or_insert((nid, 0));
                        xor_cuts.entry((u, v, 1, 0)).or_insert((nid, 1));
                        xor_cuts.entry((u, v, 0, 1)).or_insert((nid, 1));
                    }
                    0x9999_9999_9999_9999 => {
                        xor_cuts.entry((u, v, 0, 0)).or_insert((nid, 1));
                        xor_cuts.entry((u, v, 1, 1)).or_insert((nid, 1));
                        xor_cuts.entry((u, v, 1, 0)).or_insert((nid, 0));
                        xor_cuts.entry((u, v, 0, 1)).or_insert((nid, 0));
                    }
                    0x8888_8888_8888_8888 => {
                        and_cuts.entry((u, v, 0, 0)).or_insert((nid, 0));
                    }
                    0x7777_7777_7777_7777 => {
                        and_cuts.entry((u, v, 0, 0)).or_insert((nid, 1));
                    }
                    0x4444_4444_4444_4444 => {
                        and_cuts.entry((u, v, 1, 0)).or_insert((nid, 0));
                    }
                    0xBBBB_BBBB_BBBB_BBBB => {
                        and_cuts.entry((u, v, 1, 0)).or_insert((nid, 1));
                    }
                    0x2222_2222_2222_2222 => {
                        and_cuts.entry((u, v, 0, 1)).or_insert((nid, 0));
                    }
                    0xDDDD_DDDD_DDDD_DDDD => {
                        and_cuts.entry((u, v, 0, 1)).or_insert((nid, 1));
                    }
                    0x1111_1111_1111_1111 => {
                        and_cuts.entry((u, v, 1, 1)).or_insert((nid, 0));
                    }
                    0xEEEE_EEEE_EEEE_EEEE => {
                        and_cuts.entry((u, v, 1, 1)).or_insert((nid, 1));
                    }
                    _ => {}
                }
            }
        }

        let mut ha_pairs = Vec::new();
        for (&(u, v, iu, iv), &(id_and, p_and)) in &and_cuts {
            if let Some(&(id_xor, p_xor)) = xor_cuts.get(&(u, v, iu, iv)) {
                if id_xor == id_and {
                    continue;
                }
                let and_independent = consumers
                    .get(&id_and)
                    .is_some_and(|cs| cs.iter().any(|&c| c != id_xor));
                if and_independent {
                    ha_pairs.push((u, v, iu, iv, id_xor, p_xor, id_and, p_and));
                }
            }
        }
        ha_pairs.sort_by_key(|&(_, _, _, _, ix, _, ia, _)| (ix.max(ia), ix, ia));

        for (u, v, iu, iv, id_xor, p_xor, id_and, p_and) in ha_pairs {
            if net_memo.contains_key(&(id_xor, p_xor)) || net_memo.contains_key(&(id_and, p_and)) {
                continue;
            }
            let net_u = emit_lit(
                u,
                iu,
                aig,
                lib,
                &best_choice,
                &mut net_memo,
                &mut mapped_cells,
                &mut inst_counter,
            )?;
            let net_v = emit_lit(
                v,
                iv,
                aig,
                lib,
                &best_choice,
                &mut net_memo,
                &mut mapped_cells,
                &mut inst_counter,
            )?;
            inst_counter += 1;
            let sum_net = format!("n_ha_s_{id_xor}_{inst_counter}");
            let cout_net = format!("n_ha_c_{id_and}_{inst_counter}");
            let mut inputs = BTreeMap::new();
            inputs.insert(ha_spec.in_pins[0].clone(), net_u);
            inputs.insert(ha_spec.in_pins[1].clone(), net_v);
            let mut extra = BTreeMap::new();
            extra.insert(ha_spec.carry_pin.clone(), cout_net.clone());
            mapped_cells.push(MappedCell {
                instance_name: format!("HA_{inst_counter}"),
                cell_type: ha_spec.cell_name.clone(),
                is_sequential: false,
                inputs,
                output_pin: ha_spec.sum_pin.clone(),
                output_net: sum_net.clone(),
                extra_outputs: extra,
            });
            net_memo.insert((id_xor, p_xor), sum_net.clone());
            net_memo.insert((id_and, p_and), cout_net.clone());

            for &(nid, opp_pol, ref src_net) in
                &[(id_xor, 1 - p_xor, sum_net), (id_and, 1 - p_and, cout_net)]
            {
                if live_lits.contains(&(nid, opp_pol)) && !net_memo.contains_key(&(nid, opp_pol)) {
                    inst_counter += 1;
                    let inv_net = format!("n_ha_inv_{nid}_{opp_pol}_{inst_counter}");
                    let mut inv_in = BTreeMap::new();
                    inv_in.insert(matcher.inv_in_pin.clone(), src_net.clone());
                    mapped_cells.push(MappedCell {
                        instance_name: format!("U_{inst_counter}"),
                        cell_type: matcher.inv_cell.clone(),
                        is_sequential: false,
                        inputs: inv_in,
                        output_pin: matcher.inv_out_pin.clone(),
                        output_net: inv_net.clone(),
                        extra_outputs: BTreeMap::new(),
                    });
                    net_memo.insert((nid, opp_pol), inv_net);
                }
            }
        }
    }
    // Emit sequential DFFs using dynamically discovered library DFF cells (SKY130A / GF180MCU / custom)
    for dff in &aig.dffs {
        let d_net = emit_lit(
            dff.d_lit.node(),
            usize::from(dff.d_lit.is_inv()),
            aig,
            lib,
            &best_choice,
            &mut net_memo,
            &mut mapped_cells,
            &mut inst_counter,
        )?;

        let spec = if dff.rst.is_some() {
            if dff.rst_bit {
                matcher
                    .dff_set
                    .as_ref()
                    .or(matcher.dff_plain.as_ref())
                    .ok_or_else(|| "Liberty library has no sequential DFF cell".to_string())?
            } else {
                matcher
                    .dff_reset
                    .as_ref()
                    .or(matcher.dff_plain.as_ref())
                    .ok_or_else(|| "Liberty library has no sequential DFF cell".to_string())?
            }
        } else {
            matcher
                .dff_plain
                .as_ref()
                .or(matcher.dff_reset.as_ref())
                .ok_or_else(|| "Liberty library has no sequential DFF cell".to_string())?
        };

        let mut inputs = BTreeMap::new();
        inputs.insert(spec.clk_pin.clone(), format!("{}[0]", dff.clk));
        inputs.insert(spec.d_pin.clone(), d_net);

        if let (Some(rst_name), Some(ctrl_pin)) = (&dff.rst, &spec.ctrl_pin) {
            let need_inv = dff.rst_active_high == spec.ctrl_active_low;
            let rst_net = if need_inv {
                inst_counter += 1;
                let inv_net = format!("n_rstb_{}", inst_counter);
                let mut inv_in = BTreeMap::new();
                inv_in.insert(matcher.inv_in_pin.clone(), format!("{rst_name}[0]"));
                mapped_cells.push(MappedCell {
                    instance_name: format!("U_{}", inst_counter),
                    cell_type: matcher.inv_cell.clone(),
                    is_sequential: false,
                    inputs: inv_in,
                    output_pin: matcher.inv_out_pin.clone(),
                    output_net: inv_net.clone(),
                    extra_outputs: BTreeMap::new(),
                });
                inv_net
            } else {
                format!("{rst_name}[0]")
            };
            inputs.insert(ctrl_pin.clone(), rst_net);
        }

        inst_counter += 1;
        mapped_cells.push(MappedCell {
            instance_name: format!("FF_{}_{}", dff.name, dff.bit),
            cell_type: spec.cell_name.clone(),
            is_sequential: true,
            inputs,
            output_pin: spec.q_pin.clone(),
            output_net: format!("{}[{}]", dff.name, dff.bit),
            extra_outputs: BTreeMap::new(),
        });
    }

    // Emit primary outputs
    let mut output_drivers = BTreeMap::new();
    for (name, bit, lit) in &aig.primary_outputs {
        let drv = emit_lit(
            lit.node(),
            usize::from(lit.is_inv()),
            aig,
            lib,
            &best_choice,
            &mut net_memo,
            &mut mapped_cells,
            &mut inst_counter,
        )?;
        output_drivers.insert(format!("{name}[{bit}]"), drv);
    }

    let _ = &matcher.buf_cell;

    // Multi-output arithmetic fusion (`HA`/`FA` / `addh`/`addf`)
    let _fused_multi = fuse_multi_output_cells(&mut mapped_cells, &matcher, lib);

    // Fanout/slew-aware `_1`/`_2`/`_4` drive-strength gate sizing
    let _sized = size_mapped_netlist_gates(
        &mut mapped_cells,
        &pi_names,
        &output_drivers,
        &matcher,
        lib,
        objective,
    );

    // Final exact NLDM STA & Area/Power rollup
    let (
        _net_load,
        _net_arr,
        _net_slew,
        _net_slack,
        crit_path,
        total_area,
        total_leak,
        total_dyn_pj,
    ) = evaluate_mapped_sta(&mapped_cells, &pi_names, &output_drivers, lib);

    let mut histogram: BTreeMap<String, usize> = BTreeMap::new();
    let mut seq_count = 0usize;
    for mc in &mapped_cells {
        *histogram.entry(mc.cell_type.clone()).or_insert(0) += 1;
        if mc.is_sequential {
            seq_count += 1;
        }
    }

    let mut pi_widths: BTreeMap<String, u16> = BTreeMap::new();
    for (n, b, _) in &aig.primary_inputs {
        let e = pi_widths.entry(n.clone()).or_insert(0);
        *e = (*e).max(*b + 1);
    }
    let mut po_widths: BTreeMap<String, u16> = BTreeMap::new();
    for (n, b, _) in &aig.primary_outputs {
        let e = po_widths.entry(n.clone()).or_insert(0);
        *e = (*e).max(*b + 1);
    }

    let total_cells = mapped_cells.len();
    Ok(MappedNetlist {
        module_name: aig.module_name.clone(),
        library_name: lib.name.clone(),
        objective,
        primary_inputs: pi_widths.into_iter().collect(),
        primary_outputs: po_widths.into_iter().collect(),
        output_drivers,
        cells: mapped_cells,
        aig_and_nodes: aig.and_gate_count(),
        total_cells,
        sequential_cells: seq_count,
        combinational_cells: total_cells - seq_count,
        cell_histogram: histogram,
        total_area_um2: total_area,
        critical_path_ns: crit_path,
        leakage_power_nw: total_leak,
        dynamic_internal_power_pj: total_dyn_pj,
    })
}

/// Gate-level cycle-accurate simulator for a mapped standard-cell `MappedNetlist`, evaluating every
/// single- and multi-output combinational cell directly via its parsed Liberty boolean `function`.
pub fn simulate_mapped_netlist(
    netlist: &MappedNetlist,
    lib: &LibertyLibrary,
    cycles: &[BTreeMap<String, u64>],
) -> Result<Vec<BTreeMap<String, u64>>, String> {
    let mut reg_bits: BTreeMap<String, bool> = BTreeMap::new();
    for mc in &netlist.cells {
        if mc.is_sequential {
            let init_val = lib
                .cells
                .get(&mc.cell_type)
                .and_then(|c| c.ff.as_ref())
                .is_some_and(|ff| ff.preset.is_some())
                || mc.cell_type.contains("dfstp")
                || mc.cell_type.contains("dffsnq");
            reg_bits.insert(mc.output_net.clone(), init_val);
        }
    }

    let mut out_hist = Vec::with_capacity(cycles.len());
    for cyc in cycles {
        let mut nets: BTreeMap<String, bool> = BTreeMap::new();
        nets.insert("__CONST0__".into(), false);
        nets.insert("__CONST1__".into(), true);
        for (pname, width) in &netlist.primary_inputs {
            let val = cyc.get(pname).copied().unwrap_or(0) & width_mask(*width);
            for b in 0..*width {
                nets.insert(format!("{pname}[{b}]"), ((val >> b) & 1) != 0);
            }
        }
        for (qnet, &qval) in &reg_bits {
            nets.insert(qnet.clone(), qval);
        }

        // Fixed-point evaluation of combinational cells (including multi-output HA/FA cells)
        let comb_cnt = netlist.combinational_cells.max(1);
        for _ in 0..=(comb_cnt + 2) {
            let mut changed = false;
            for mc in &netlist.cells {
                if mc.is_sequential {
                    continue;
                }
                let lcell = lib
                    .cells
                    .get(&mc.cell_type)
                    .ok_or_else(|| format!("missing cell '{}' in Liberty library", mc.cell_type))?;
                let mut pin_vals = BTreeMap::new();
                for (pin, net) in &mc.inputs {
                    pin_vals.insert(pin.clone(), nets.get(net).copied().unwrap_or(false));
                }
                let main_func = lcell
                    .pins
                    .get(&mc.output_pin)
                    .or_else(|| lcell.output_pin())
                    .and_then(|p| p.function.as_deref())
                    .ok_or_else(|| format!("missing function for '{}'", mc.cell_type))?;
                let val = eval_liberty_function_scalar(main_func, &pin_vals)
                    .map_err(|e| e.to_string())?;
                if nets.get(&mc.output_net).copied() != Some(val) {
                    nets.insert(mc.output_net.clone(), val);
                    changed = true;
                }
                for (epin, enet) in &mc.extra_outputs {
                    let ef = lcell
                        .pins
                        .get(epin)
                        .and_then(|p| p.function.as_deref())
                        .ok_or_else(|| {
                            format!(
                                "missing function for extra pin '{epin}' on '{}'",
                                mc.cell_type
                            )
                        })?;
                    let ev =
                        eval_liberty_function_scalar(ef, &pin_vals).map_err(|e| e.to_string())?;
                    if nets.get(enet).copied() != Some(ev) {
                        nets.insert(enet.clone(), ev);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }

        let mut snap = BTreeMap::new();
        for (pname, width) in &netlist.primary_outputs {
            let mut word = 0u64;
            for b in 0..*width {
                let key = format!("{pname}[{b}]");
                let drv = netlist
                    .output_drivers
                    .get(&key)
                    .map(|s| s.as_str())
                    .unwrap_or("__CONST0__");
                if nets.get(drv).copied().unwrap_or(false) {
                    word |= 1u64 << b;
                }
            }
            snap.insert(pname.clone(), word);
        }
        out_hist.push(snap);

        // Next-cycle DFF update (dynamic clear/preset polarity from parsed Liberty FF spec)
        let mut next_regs = reg_bits.clone();
        for mc in &netlist.cells {
            if !mc.is_sequential {
                continue;
            }
            let ff = lib.cells.get(&mc.cell_type).and_then(|c| c.ff.as_ref());
            let check_ctrl = |expr: Option<&str>, fallback_pin: &str| -> bool {
                if let Some(ex) = expr {
                    let t = ex.trim();
                    let active_low = t.starts_with('!') || t.ends_with('\'');
                    let pname = t.trim_matches(|c| c == '!' || c == '\'' || c == ' ');
                    if let Some(net) = mc.inputs.get(pname) {
                        let v = nets.get(net).copied().unwrap_or(active_low);
                        return if active_low { !v } else { v };
                    }
                }
                mc.inputs
                    .get(fallback_pin)
                    .is_some_and(|n| !nets.get(n).copied().unwrap_or(true))
            };
            let rst_asserted = check_ctrl(ff.and_then(|f| f.clear.as_deref()), "RESET_B");
            let set_asserted = check_ctrl(ff.and_then(|f| f.preset.as_deref()), "SET_B");
            let d_pin = ff.map(|f| f.next_state.trim()).unwrap_or("D");
            let next_q = if rst_asserted {
                false
            } else if set_asserted {
                true
            } else {
                mc.inputs
                    .get(d_pin)
                    .and_then(|n| nets.get(n).copied())
                    .unwrap_or(false)
            };
            next_regs.insert(mc.output_net.clone(), next_q);
        }
        reg_bits = next_regs;
    }

    Ok(out_hist)
}

/// Complete industrial AIG/MIG synthesis + `k <= 6` priority-cut technology mapping +
/// formal SAT CEC verification output (TODO V3-035).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SynthesisTechMapResult {
    pub netlist: MappedNetlist,
    pub synth_report: AigSynthReport,
    pub cec_report: CecReport,
    pub library_completeness: LibertyCompletenessReport,
    pub multi_output_cells_used: usize,
    pub drive_strength_histogram: BTreeMap<String, usize>,
}

/// Industrial synthesis & technology-mapping pipeline on an `RtlModule`:
/// fail-closed `.lib` check -> AIG bitblast -> `optimize_aig_mig` -> `techmap_aig` -> SAT CEC proof.
pub fn synthesize_and_techmap_rtl(
    rtl: &RtlModule,
    lib: &LibertyLibrary,
    objective: MapObjective,
) -> Result<SynthesisTechMapResult, String> {
    let library_completeness =
        validate_liberty_functional_completeness(lib).map_err(|e| e.to_string())?;
    let pre_aig = bitblast_rtl_module(rtl)?;
    let (opt_aig, synth_report) = optimize_aig_mig(&pre_aig);
    let netlist = techmap_aig(&opt_aig, lib, objective)?;
    let cec_report = cec_verify_aig_vs_mapped(&pre_aig, &netlist, lib)?;
    if !cec_report.equivalent {
        return Err(format!(
            "CEC_FAILED: mapped netlist for '{}' diverged from pre-mapped RTL IR on {:?} (cex={:?})",
            rtl.name, cec_report.mismatch_signal, cec_report.counterexample
        ));
    }

    let multi_output_cells_used = netlist
        .cells
        .iter()
        .filter(|c| !c.extra_outputs.is_empty())
        .count();
    let mut drive_strength_histogram: BTreeMap<String, usize> = BTreeMap::new();
    for mc in &netlist.cells {
        if mc.is_sequential {
            continue;
        }
        let drv = mc
            .cell_type
            .rsplit('_')
            .next()
            .filter(|s| s.chars().all(|c| c.is_ascii_digit()))
            .map(|s| format!("_{s}"))
            .unwrap_or_else(|| "_other".into());
        *drive_strength_histogram.entry(drv).or_insert(0) += 1;
    }

    Ok(SynthesisTechMapResult {
        netlist,
        synth_report,
        cec_report,
        library_completeness,
        multi_output_cells_used,
        drive_strength_histogram,
    })
}

/// End-to-end Verilog -> Word-Level RTL IR -> AIG/MIG Synthesis -> `k <= 6` Techmap -> SAT CEC.
pub fn synthesize_and_techmap_verilog(
    verilog_src: &str,
    lib: Option<&LibertyLibrary>,
    objective: MapObjective,
) -> Result<SynthesisTechMapResult, String> {
    let (rtl, _) = compile_verilog_to_rtl_ir(verilog_src).map_err(|e| e.to_string())?;
    let builtin;
    let target_lib = match lib {
        Some(l) => l,
        None => {
            builtin = sky130a_hd_builtin_liberty();
            &builtin
        }
    };
    synthesize_and_techmap_rtl(&rtl, target_lib, objective)
}
/// End-to-end Verilog -> Word-Level RTL IR -> Optimized -> AIG -> SKY130A Mapped Netlist.
pub fn techmap_verilog(
    verilog_src: &str,
    lib: Option<&LibertyLibrary>,
    objective: MapObjective,
) -> Result<MappedNetlist, String> {
    let (rtl, _) = compile_verilog_to_rtl_ir(verilog_src).map_err(|e| e.to_string())?;
    let aig = bitblast_rtl_module(&rtl)?;
    let builtin;
    let target_lib = match lib {
        Some(l) => l,
        None => {
            builtin = sky130a_hd_builtin_liberty();
            &builtin
        }
    };
    techmap_aig(&aig, target_lib, objective)
}

/// Built-in multi-hundred-gate Verilog presets for V2-2.2 techmapping & IPC verification.
pub fn techmap_preset_verilog(preset: &str) -> Option<&'static str> {
    match preset {
        "mul8x8" => Some(
            r#"
module mul8x8(
    input [7:0] a,
    input [7:0] b,
    output [15:0] p
);
    assign p = a * b;
endmodule
"#,
        ),
        "barrel_shifter8" => Some(
            r#"
module barrel_shifter8(
    input [7:0] data_in,
    input [2:0] shamt,
    input dir_left,
    output [7:0] data_out
);
    wire [7:0] shl_v = data_in << shamt;
    wire [7:0] shr_v = data_in >> shamt;
    assign data_out = dir_left ? shl_v : shr_v;
endmodule
"#,
        ),
        "alu8" => Some(
            r#"
module alu8(
    input [7:0] a,
    input [7:0] b,
    input [1:0] op,
    output reg [7:0] y
);
    always @* begin
        case (op)
            2'd0: y = a + b;
            2'd1: y = a - b;
            2'd2: y = a & b;
            default: y = a ^ b;
        endcase
    end
endmodule
"#,
        ),
        "fsm_controller" => crate::rtl_ir::rtl_ir_preset_verilog("fsm_controller"),
        _ => None,
    }
}

/// Compact summary returned over Live IPC so large mapped netlists never exceed response caps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TechMapSummary {
    pub module_name: String,
    pub library_name: String,
    pub objective: MapObjective,
    pub aig_and_nodes: usize,
    pub total_cells: usize,
    pub sequential_cells: usize,
    pub combinational_cells: usize,
    pub cell_histogram: BTreeMap<String, usize>,
    pub total_area_um2: f64,
    pub critical_path_ns: f64,
    pub leakage_power_nw: f64,
    pub dynamic_internal_power_pj: f64,
}

impl From<&MappedNetlist> for TechMapSummary {
    fn from(m: &MappedNetlist) -> Self {
        Self {
            module_name: m.module_name.clone(),
            library_name: m.library_name.clone(),
            objective: m.objective,
            aig_and_nodes: m.aig_and_nodes,
            total_cells: m.total_cells,
            sequential_cells: m.sequential_cells,
            combinational_cells: m.combinational_cells,
            cell_histogram: m.cell_histogram.clone(),
            total_area_um2: m.total_area_um2,
            critical_path_ns: m.critical_path_ns,
            leakage_power_nw: m.leakage_power_nw,
            dynamic_internal_power_pj: m.dynamic_internal_power_pj,
        }
    }
}

/// Helper to list unique combinational cell types present in a `LibertyLibrary`.
pub fn liberty_comb_cell_names(lib: &LibertyLibrary) -> BTreeSet<String> {
    lib.cells
        .values()
        .filter(|c| !c.is_sequential())
        .map(|c| c.name.clone())
        .collect()
}
