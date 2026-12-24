//! TODO V2-2.2 — And-Inverter Graph (AIG) Bit-Blaster & K-Feasible Cut-Based
//! Liberty Technology Mapper targeting the full SKY130A standard-cell library
//! (with no 96-cell limit).

use crate::liberty::{
    eval_liberty_function_scalar, eval_liberty_function_tt4, sky130a_hd_builtin_liberty,
    LibertyLibrary,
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
struct AigCut {
    /// Sorted AIG node IDs (<= 4).
    leaves: Vec<u32>,
    /// 16-bit truth table over `leaves[0..k]` for the positive polarity of the root node.
    tt: u16,
}

fn eval_cut_tt(aig: &AigGraph, node: u32, leaves: &[u32], memo: &mut BTreeMap<u32, u16>) -> u16 {
    if let Some(&v) = memo.get(&node) {
        return v;
    }
    if let Some(pos) = leaves.iter().position(|&l| l == node) {
        const VAR_TT: [u16; 4] = [0xAAAA, 0xCCCC, 0xF0F0, 0xFF00];
        let v = VAR_TT[pos];
        memo.insert(node, v);
        return v;
    }
    let val = match &aig.nodes[node as usize] {
        AigNode::Const0 => 0x0000,
        AigNode::And { a, b } => {
            let ta = eval_cut_tt(aig, a.node(), leaves, memo);
            let tb = eval_cut_tt(aig, b.node(), leaves, memo);
            let la = if a.is_inv() { !ta } else { ta };
            let lb = if b.is_inv() { !tb } else { tb };
            la & lb
        }
        _ => 0x0000,
    };
    memo.insert(node, val);
    val
}

fn merge_sorted_leaves(a: &[u32], b: &[u32], k_max: usize) -> Option<Vec<u32>> {
    let mut out = Vec::with_capacity(k_max);
    let (mut i, mut j) = (0, 0);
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

fn enumerate_k4_cuts(aig: &AigGraph, max_cuts: usize) -> Vec<Vec<AigCut>> {
    let n = aig.nodes.len();
    let mut all_cuts: Vec<Vec<AigCut>> = vec![Vec::new(); n];

    for id in 0..n {
        match &aig.nodes[id] {
            AigNode::Const0 => {}
            AigNode::Pi { .. } | AigNode::DffOut { .. } => {
                all_cuts[id].push(AigCut {
                    leaves: vec![id as u32],
                    tt: 0xAAAA,
                });
            }
            AigNode::And { a, b } => {
                let mut cands: Vec<Vec<u32>> = Vec::new();
                for ca in &all_cuts[a.node() as usize] {
                    for cb in &all_cuts[b.node() as usize] {
                        if let Some(merged) = merge_sorted_leaves(&ca.leaves, &cb.leaves, 4) {
                            cands.push(merged);
                        }
                    }
                }
                cands.sort_by(|x, y| x.len().cmp(&y.len()).then_with(|| x.cmp(y)));
                cands.dedup();
                // Remove dominated cuts
                let mut pruned: Vec<Vec<u32>> = Vec::new();
                for c in cands {
                    if !pruned.iter().any(|p| is_subset_sorted(p, &c)) {
                        pruned.push(c);
                    }
                }
                pruned.truncate(max_cuts.saturating_sub(1));

                let mut node_cuts = Vec::with_capacity(pruned.len() + 1);
                node_cuts.push(AigCut {
                    leaves: vec![id as u32],
                    tt: 0xAAAA,
                });
                for leaves in pruned {
                    let mut memo = BTreeMap::new();
                    let tt = eval_cut_tt(aig, id as u32, &leaves, &mut memo);
                    node_cuts.push(AigCut { leaves, tt });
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
    /// Pin name assigned to cut leaf `i`.
    pin_order: Vec<String>,
    /// Polarity mask: bit `i` = 1 if leaf `i` needs inversion before feeding this cell pin.
    in_inv_mask: u8,
    area_um2: f64,
    nom_delay_ns: f64,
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

fn apply_input_negation_tt4(tt: u16, inv_mask: u8, k: usize) -> u16 {
    let mut out = 0u16;
    for idx in 0..16u16 {
        let mut mapped = idx;
        for b in 0..k {
            if ((inv_mask >> b) & 1) != 0 {
                mapped ^= 1 << b;
            }
        }
        if ((tt >> mapped) & 1) != 0 {
            out |= 1 << idx;
        }
    }
    out
}

/// Index all <=4-input combinational Liberty cells across pin permutations & input polarities.
struct TechLibMatcher {
    /// `(num_inputs, tt4)` -> candidate matches (direct output matches).
    table: BTreeMap<(usize, u16), Vec<LibCandidate>>,
    inv_cell: String,
    inv_area: f64,
    inv_delay: f64,
    buf_cell: String,
}

impl TechLibMatcher {
    fn from_liberty(lib: &LibertyLibrary) -> Result<Self, String> {
        let mut table: BTreeMap<(usize, u16), Vec<LibCandidate>> = BTreeMap::new();
        let mut inv_info: Option<(String, f64, f64)> = None;
        let mut buf_cell = None;

        for cell in lib.cells.values() {
            if cell.is_sequential() {
                continue;
            }
            let Some(out_pin) = cell.output_pin() else {
                continue;
            };
            let Some(func) = out_pin.function.as_deref() else {
                continue;
            };
            let in_pins: Vec<&str> = cell
                .input_pins()
                .into_iter()
                .map(|p| p.name.as_str())
                .collect();
            let k = in_pins.len();
            if k == 0 || k > 4 {
                continue;
            }
            let nom_delay = in_pins
                .iter()
                .filter_map(|p| cell.eval_arc(p, 0.08, 0.012).map(|(d, _, _)| d))
                .fold(0.0_f64, f64::max);

            let base_tt = eval_liberty_function_tt4(func, &in_pins).map_err(|e| e.to_string())?;
            if k == 1 && base_tt == 0x5555 && inv_info.is_none() {
                inv_info = Some((cell.name.clone(), cell.area_um2, nom_delay));
            }
            if k == 1 && base_tt == 0xAAAA && buf_cell.is_none() {
                buf_cell = Some(cell.name.clone());
            }

            // Index all pin permutations x input-inversion polarities (for 2-input cells and direct 3/4-input cells)
            let max_inv_mask = if k <= 2 { 1u8 << k } else { 1u8 };
            for perm in permutations(k) {
                let ordered_pins: Vec<&str> = perm.iter().map(|&i| in_pins[i]).collect();
                let p_tt =
                    eval_liberty_function_tt4(func, &ordered_pins).map_err(|e| e.to_string())?;
                for inv_mask in 0..max_inv_mask {
                    let eff_tt = if inv_mask == 0 {
                        p_tt
                    } else {
                        apply_input_negation_tt4(p_tt, inv_mask, k)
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

        let (inv_cell, inv_area, inv_delay) = inv_info.ok_or_else(|| {
            "Liberty library must provide a 1-input inverter cell (!A)".to_string()
        })?;
        let buf_cell = buf_cell.unwrap_or_else(|| inv_cell.clone());
        Ok(Self {
            table,
            inv_cell,
            inv_area,
            inv_delay,
            buf_cell,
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

/// Technology-map an `AigGraph` onto any parsed `LibertyLibrary` (default: SKY130A HD)
/// using 4-feasible cut enumeration and dynamic-programming delay/area selection.
pub fn techmap_aig(
    aig: &AigGraph,
    lib: &LibertyLibrary,
    objective: MapObjective,
) -> Result<MappedNetlist, String> {
    let matcher = TechLibMatcher::from_liberty(lib)?;
    let cuts = enumerate_k4_cuts(aig, 8);
    let n = aig.nodes.len();

    // DP tables per (node_id, polarity: 0=pos, 1=neg)
    let mut best_arr = vec![[f64::INFINITY; 2]; n];
    let mut best_area = vec![[f64::INFINITY; 2]; n];
    let mut best_choice: Vec<[Option<MatchChoice>; 2]> = vec![[None, None]; n];

    best_arr[0] = [0.0, 0.0];
    best_area[0] = [0.0, 0.0];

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
                        pin_order: vec!["A".into()],
                        in_inv_mask: 0,
                        area_um2: matcher.inv_area,
                        nom_delay_ns: matcher.inv_delay,
                    },
                    arrival_ns: matcher.inv_delay,
                    area_flow: matcher.inv_area,
                });
            }
            AigNode::And { .. } => {
                // Evaluate direct cuts for polarity 0 (tt) and polarity 1 (!tt)
                for cut in &cuts[id] {
                    if cut.leaves.len() == 1 && cut.leaves[0] == id as u32 {
                        continue;
                    }
                    let k = cut.leaves.len();
                    for pol in 0..2usize {
                        let target_tt = if pol == 0 { cut.tt } else { !cut.tt };
                        if let Some(cands) = matcher.table.get(&(k, target_tt)) {
                            for cand in cands {
                                let mut max_in_arr = 0.0_f64;
                                let mut sum_in_area = 0.0_f64;
                                let mut valid = true;
                                for (i, &leaf) in cut.leaves.iter().enumerate() {
                                    let lpol = usize::from(((cand.in_inv_mask >> i) & 1) != 0);
                                    let la = best_arr[leaf as usize][lpol];
                                    if !la.is_finite() {
                                        valid = false;
                                        break;
                                    }
                                    max_in_arr = max_in_arr.max(la);
                                    sum_in_area += best_area[leaf as usize][lpol];
                                }
                                if !valid {
                                    continue;
                                }
                                let arr = max_in_arr + cand.nom_delay_ns;
                                let af = cand.area_um2 + sum_in_area / (k.max(1) as f64);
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

                // Allow deriving either polarity by inverting the opposite polarity via `inv_1`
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
                                    pin_order: vec!["A".into()],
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

    // Reconstruct mapped SKY130A standard-cell cover top-down with memoization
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
        });
        net_memo.insert((node, pol), out_net.clone());
        Ok(out_net)
    }

    // Emit sequential SKY130A DFFs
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
        let mut inputs = BTreeMap::new();
        inputs.insert("CLK".into(), format!("{}[0]", dff.clk));
        inputs.insert("D".into(), d_net);

        let cell_type = if let Some(rst_name) = &dff.rst {
            // SKY130A dfrtp_1 / dfstp_1 have active-low RESET_B / SET_B
            let rst_net = if dff.rst_active_high {
                // Invert active-high reset using inv_1
                inst_counter += 1;
                let inv_net = format!("n_rstb_{}", inst_counter);
                let mut inv_in = BTreeMap::new();
                inv_in.insert("A".into(), format!("{rst_name}[0]"));
                mapped_cells.push(MappedCell {
                    instance_name: format!("U_{}", inst_counter),
                    cell_type: matcher.inv_cell.clone(),
                    is_sequential: false,
                    inputs: inv_in,
                    output_pin: "Y".into(),
                    output_net: inv_net.clone(),
                });
                inv_net
            } else {
                format!("{rst_name}[0]")
            };
            if dff.rst_bit {
                inputs.insert("SET_B".into(), rst_net);
                "sky130_fd_sc_hd__dfstp_1".to_string()
            } else {
                inputs.insert("RESET_B".into(), rst_net);
                "sky130_fd_sc_hd__dfrtp_1".to_string()
            }
        } else {
            "sky130_fd_sc_hd__dfxtp_1".to_string()
        };

        inst_counter += 1;
        mapped_cells.push(MappedCell {
            instance_name: format!("FF_{}_{}", dff.name, dff.bit),
            cell_type,
            is_sequential: true,
            inputs,
            output_pin: "Q".into(),
            output_net: format!("{}[{}]", dff.name, dff.bit),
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

    // Ensure unused buf_cell field stays referenced cleanly
    let _ = &matcher.buf_cell;

    // Post-mapping fanout-load NLDM STA & Power/Area rollup
    let mut net_load_pf: BTreeMap<String, f64> = BTreeMap::new();
    for mc in &mapped_cells {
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
        *net_load_pf.entry(drv.clone()).or_insert(0.002) += 0.015; // primary output load 15 fF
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

    let mut histogram: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_area = 0.0_f64;
    let mut total_leak = 0.0_f64;
    let mut total_dyn_pj = 0.0_f64;
    let mut seq_count = 0usize;

    // Seed sequential Q arrival times (clk->Q)
    for mc in &mapped_cells {
        *histogram.entry(mc.cell_type.clone()).or_insert(0) += 1;
        if let Some(lcell) = lib.cells.get(&mc.cell_type) {
            total_area += lcell.area_um2;
            total_leak += lcell.leakage_power_nw;
            if mc.is_sequential {
                seq_count += 1;
                let ld = net_load_pf.get(&mc.output_net).copied().unwrap_or(0.005);
                let (d_cq, slew_q, pwr) = lcell
                    .eval_arc("CLK", 0.05, ld)
                    .unwrap_or((0.20, 0.06, 0.04));
                net_arr.insert(mc.output_net.clone(), d_cq);
                net_slew.insert(mc.output_net.clone(), slew_q);
                total_dyn_pj += pwr;
            }
        }
    }

    // Propagate combinational NLDM arrival times & slews in topological order
    for mc in &mapped_cells {
        if mc.is_sequential {
            continue;
        }
        if let Some(lcell) = lib.cells.get(&mc.cell_type) {
            let ld = net_load_pf.get(&mc.output_net).copied().unwrap_or(0.005);
            let mut worst_arr = 0.0_f64;
            let mut worst_slew = 0.05_f64;
            let mut cell_pwr = 0.0_f64;
            for (pin_name, in_net) in &mc.inputs {
                let in_arr = net_arr.get(in_net).copied().unwrap_or(0.0);
                let in_sl = net_slew.get(in_net).copied().unwrap_or(0.05);
                let (delay, out_sl, pwr) = lcell
                    .eval_arc(pin_name, in_sl, ld)
                    .unwrap_or((0.05, 0.06, 0.01));
                if in_arr + delay >= worst_arr {
                    worst_arr = in_arr + delay;
                    worst_slew = out_sl;
                }
                cell_pwr = cell_pwr.max(pwr);
            }
            net_arr.insert(mc.output_net.clone(), worst_arr);
            net_slew.insert(mc.output_net.clone(), worst_slew);
            total_dyn_pj += cell_pwr;
        }
    }

    let mut crit_path = 0.0_f64;
    for drv in output_drivers.values() {
        crit_path = crit_path.max(net_arr.get(drv).copied().unwrap_or(0.0));
    }
    for mc in &mapped_cells {
        if mc.is_sequential {
            if let Some(d_net) = mc.inputs.get("D") {
                crit_path = crit_path.max(net_arr.get(d_net).copied().unwrap_or(0.0));
            }
        }
    }

    // Collect distinct port widths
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

/// Gate-level cycle-accurate simulator for a mapped SKY130A `MappedNetlist`, evaluating every
/// combinational cell directly via its parsed Liberty boolean `function` for independent equivalence checks.
pub fn simulate_mapped_netlist(
    netlist: &MappedNetlist,
    lib: &LibertyLibrary,
    cycles: &[BTreeMap<String, u64>],
) -> Result<Vec<BTreeMap<String, u64>>, String> {
    let mut reg_bits: BTreeMap<String, bool> = BTreeMap::new();
    for mc in &netlist.cells {
        if mc.is_sequential {
            let init_val = mc.cell_type.contains("dfstp");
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

        // Fixed-point evaluation of combinational cells using parsed Liberty functions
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
                let func = lcell
                    .output_pin()
                    .and_then(|p| p.function.as_deref())
                    .ok_or_else(|| format!("missing function for '{}'", mc.cell_type))?;
                let mut pin_vals = BTreeMap::new();
                for (pin, net) in &mc.inputs {
                    pin_vals.insert(pin.clone(), nets.get(net).copied().unwrap_or(false));
                }
                let val =
                    eval_liberty_function_scalar(func, &pin_vals).map_err(|e| e.to_string())?;
                if nets.get(&mc.output_net).copied() != Some(val) {
                    nets.insert(mc.output_net.clone(), val);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        // Sample primary outputs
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

        // Next-cycle DFF update (respecting active-low RESET_B / SET_B)
        let mut next_regs = reg_bits.clone();
        for mc in &netlist.cells {
            if !mc.is_sequential {
                continue;
            }
            let rst_asserted = mc
                .inputs
                .get("RESET_B")
                .is_some_and(|n| !nets.get(n).copied().unwrap_or(true));
            let set_asserted = mc
                .inputs
                .get("SET_B")
                .is_some_and(|n| !nets.get(n).copied().unwrap_or(true));
            let next_q = if rst_asserted {
                false
            } else if set_asserted {
                true
            } else {
                mc.inputs
                    .get("D")
                    .and_then(|n| nets.get(n).copied())
                    .unwrap_or(false)
            };
            next_regs.insert(mc.output_net.clone(), next_q);
        }
        reg_bits = next_regs;
    }

    Ok(out_hist)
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
