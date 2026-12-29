//! TODO V3-035 — Industrial AIG/MIG Logic Synthesis & SAT Combinational Equivalence Checking (CEC).
//!
//! Implements:
//! - Structural hashing (`aig_strash`) and dead-node garbage collection.
//! - Majority-Inverter Graph (`MigGraph`) conversion (`aig_to_mig`, `mig_optimize`, `mig_to_aig`).
//! - NPN-canonical 4-input equivalence-class rewriting (`aig_rewrite`).
//! - Window-based MFFC ($k \le 6$) refactoring (`aig_refactor`).
//! - Algebraic AND-tree depth balancing (`aig_balance`).
//! - Simulation-guided SAT-sweeping / fraiging (`aig_fraig`).
//! - Formal Tseitin SAT Combinational & Sequential Equivalence Checking (`cec_verify_aigs`,
//!   `cec_verify_aig_vs_mapped`) using joint-miter fraiging + iterative DPLL SAT solving.

use crate::aig_mapper::{AigDff, AigGraph, AigLit, AigNode, MappedNetlist};
use crate::liberty::LibertyLibrary;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// ============================================================================
// 1. AIG Utility Helpers (Depth, Refcounts, Structural Hashing)
// ============================================================================

#[inline]
pub fn aig_or(aig: &mut AigGraph, a: AigLit, b: AigLit) -> AigLit {
    aig.and(a.invert(), b.invert()).invert()
}

#[inline]
pub fn aig_xor(aig: &mut AigGraph, a: AigLit, b: AigLit) -> AigLit {
    let t1 = aig.and(a, b.invert());
    let t2 = aig.and(a.invert(), b);
    aig_or(aig, t1, t2)
}

#[inline]
pub fn aig_mux(aig: &mut AigGraph, sel: AigLit, d1: AigLit, d0: AigLit) -> AigLit {
    let hi = aig.and(sel, d1);
    let lo = aig.and(sel.invert(), d0);
    aig_or(aig, hi, lo)
}

#[inline]
pub fn aig_maj3(aig: &mut AigGraph, a: AigLit, b: AigLit, c: AigLit) -> AigLit {
    let ab = aig.and(a, b);
    let a_or_b = aig_or(aig, a, b);
    let c_ab = aig.and(c, a_or_b);
    aig_or(aig, ab, c_ab)
}

/// Compute per-node logic depth (PI / DffOut / Const0 = 0, And = 1 + max(la, lb)) and max depth.
pub fn aig_levels(aig: &AigGraph) -> (Vec<u32>, u32) {
    let mut lvl = vec![0u32; aig.nodes.len()];
    for (id, node) in aig.nodes.iter().enumerate() {
        if let AigNode::And { a, b } = node {
            lvl[id] = 1 + lvl[a.node() as usize].max(lvl[b.node() as usize]);
        }
    }
    let mut max_depth = 0u32;
    for &(_, _, lit) in &aig.primary_outputs {
        max_depth = max_depth.max(lvl[lit.node() as usize]);
    }
    for dff in &aig.dffs {
        max_depth = max_depth.max(lvl[dff.d_lit.node() as usize]);
    }
    (lvl, max_depth)
}

/// Compute fanout reference count of every node in `aig` (including PO and DFF D roots).
pub fn aig_refcounts(aig: &AigGraph) -> Vec<u32> {
    let mut refs = vec![0u32; aig.nodes.len()];
    for node in &aig.nodes {
        if let AigNode::And { a, b } = node {
            refs[a.node() as usize] = refs[a.node() as usize].saturating_add(1);
            refs[b.node() as usize] = refs[b.node() as usize].saturating_add(1);
        }
    }
    for &(_, _, lit) in &aig.primary_outputs {
        refs[lit.node() as usize] = refs[lit.node() as usize].saturating_add(1);
    }
    for dff in &aig.dffs {
        refs[dff.d_lit.node() as usize] = refs[dff.d_lit.node() as usize].saturating_add(1);
    }
    refs
}

/// Mark nodes reachable from POs and DFF next-state inputs.
fn reachable_mask(aig: &AigGraph) -> Vec<bool> {
    let mut live = vec![false; aig.nodes.len()];
    live[0] = true;
    let mut stack = Vec::new();
    for &(_, _, lit) in &aig.primary_outputs {
        stack.push(lit.node() as usize);
    }
    for dff in &aig.dffs {
        stack.push(dff.d_lit.node() as usize);
    }
    while let Some(u) = stack.pop() {
        if u >= live.len() || live[u] {
            continue;
        }
        live[u] = true;
        if let AigNode::And { a, b } = &aig.nodes[u] {
            stack.push(a.node() as usize);
            stack.push(b.node() as usize);
        }
    }
    live
}

#[inline]
fn remap_lit(lit: AigLit, map: &[AigLit]) -> AigLit {
    let base = map[lit.node() as usize];
    if lit.is_inv() {
        base.invert()
    } else {
        base
    }
}

/// Rebuild `aig` with canonical structural hashing (`strash`) and dead-node elimination.
pub fn aig_strash(aig: &AigGraph) -> AigGraph {
    let live = reachable_mask(aig);
    let mut out = AigGraph::new(aig.module_name.clone());
    let mut map = vec![AigLit::FALSE; aig.nodes.len()];

    for &(ref name, bit, old_id) in &aig.primary_inputs {
        map[old_id as usize] = out.add_pi(name.clone(), bit);
    }
    let mut new_q_nodes = Vec::with_capacity(aig.dffs.len());
    for dff in &aig.dffs {
        let q = out.add_dff_placeholder(dff.name.clone(), dff.bit);
        map[dff.q_node as usize] = AigLit::from_node(q, false);
        new_q_nodes.push(q);
    }

    for (id, node) in aig.nodes.iter().enumerate() {
        if !live[id] {
            continue;
        }
        if let AigNode::And { a, b } = *node {
            let na = remap_lit(a, &map);
            let nb = remap_lit(b, &map);
            map[id] = out.and(na, nb);
        }
    }

    for (dff, q_node) in aig.dffs.iter().zip(new_q_nodes) {
        out.dffs.push(AigDff {
            name: dff.name.clone(),
            bit: dff.bit,
            q_node,
            clk: dff.clk.clone(),
            rst: dff.rst.clone(),
            rst_active_high: dff.rst_active_high,
            rst_bit: dff.rst_bit,
            d_lit: remap_lit(dff.d_lit, &map),
        });
    }
    for &(ref name, bit, lit) in &aig.primary_outputs {
        out.primary_outputs
            .push((name.clone(), bit, remap_lit(lit, &map)));
    }
    out
}

// ============================================================================
// 2. Majority-Inverter Graph (MIG) Representation & Optimization
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MigLit(pub u32);

impl MigLit {
    pub const FALSE: Self = Self(0);
    pub const TRUE: Self = Self(1);

    #[inline]
    pub fn from_node(node: u32, inv: bool) -> Self {
        Self((node << 1) | u32::from(inv))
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MigNode {
    Const0,
    Pi { name: String, bit: u16 },
    DffOut { name: String, bit: u16 },
    Maj3 { a: MigLit, b: MigLit, c: MigLit },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigDff {
    pub name: String,
    pub bit: u16,
    pub q_node: u32,
    pub clk: String,
    pub rst: Option<String>,
    pub rst_active_high: bool,
    pub rst_bit: bool,
    pub d_lit: MigLit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigGraph {
    pub module_name: String,
    pub nodes: Vec<MigNode>,
    pub primary_inputs: Vec<(String, u16, u32)>,
    pub primary_outputs: Vec<(String, u16, MigLit)>,
    pub dffs: Vec<MigDff>,
    #[serde(skip)]
    strash: BTreeMap<(MigLit, MigLit, MigLit), u32>,
}

impl MigGraph {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            nodes: vec![MigNode::Const0],
            primary_inputs: Vec::new(),
            primary_outputs: Vec::new(),
            dffs: Vec::new(),
            strash: BTreeMap::new(),
        }
    }

    pub fn add_pi(&mut self, name: impl Into<String>, bit: u16) -> MigLit {
        let name = name.into();
        let id = self.nodes.len() as u32;
        self.nodes.push(MigNode::Pi {
            name: name.clone(),
            bit,
        });
        self.primary_inputs.push((name, bit, id));
        MigLit::from_node(id, false)
    }

    pub fn add_dff_placeholder(&mut self, name: impl Into<String>, bit: u16) -> u32 {
        let id = self.nodes.len() as u32;
        self.nodes.push(MigNode::DffOut {
            name: name.into(),
            bit,
        });
        id
    }

    /// Structurally hashed majority-3 gate with majority axioms & bubble normalization.
    pub fn maj3(&mut self, mut a: MigLit, mut b: MigLit, mut c: MigLit) -> MigLit {
        // Majority axioms: M(x, x, y) = x, M(x, !x, y) = y
        if a == b || a == c {
            return a;
        }
        if b == c {
            return b;
        }
        if a == b.invert() {
            return c;
        }
        if a == c.invert() {
            return b;
        }
        if b == c.invert() {
            return a;
        }

        // Bubble normalization: M(!a, !b, !c) = !M(a, b, c)
        let inv_count = usize::from(a.is_inv()) + usize::from(b.is_inv()) + usize::from(c.is_inv());
        let out_inv = inv_count >= 2;
        if out_inv {
            a = a.invert();
            b = b.invert();
            c = c.invert();
        }
        let mut arr = [a, b, c];
        arr.sort();
        let key = (arr[0], arr[1], arr[2]);
        let id = if let Some(&existing) = self.strash.get(&key) {
            existing
        } else {
            let nid = self.nodes.len() as u32;
            self.nodes.push(MigNode::Maj3 {
                a: arr[0],
                b: arr[1],
                c: arr[2],
            });
            self.strash.insert(key, nid);
            nid
        };
        MigLit::from_node(id, out_inv)
    }

    pub fn maj_gate_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n, MigNode::Maj3 { .. }))
            .count()
    }

    pub fn max_depth(&self) -> u32 {
        let mut lvl = vec![0u32; self.nodes.len()];
        for (id, node) in self.nodes.iter().enumerate() {
            if let MigNode::Maj3 { a, b, c } = node {
                lvl[id] = 1 + lvl[a.node() as usize]
                    .max(lvl[b.node() as usize])
                    .max(lvl[c.node() as usize]);
            }
        }
        let mut d = 0u32;
        for &(_, _, lit) in &self.primary_outputs {
            d = d.max(lvl[lit.node() as usize]);
        }
        for dff in &self.dffs {
            d = d.max(lvl[dff.d_lit.node() as usize]);
        }
        d
    }
}

/// Convert an `AigGraph` to a structurally hashed `MigGraph`, directly recognizing
/// 3-input majority cones `(a&b)|(a&c)|(b&c)` into single `Maj3` nodes.
pub fn aig_to_mig(aig: &AigGraph) -> MigGraph {
    let mut mig = MigGraph::new(aig.module_name.clone());
    let mut map = vec![MigLit::FALSE; aig.nodes.len()];

    for &(ref name, bit, old_id) in &aig.primary_inputs {
        map[old_id as usize] = mig.add_pi(name.clone(), bit);
    }
    let mut new_q = Vec::with_capacity(aig.dffs.len());
    for dff in &aig.dffs {
        let q = mig.add_dff_placeholder(dff.name.clone(), dff.bit);
        map[dff.q_node as usize] = MigLit::from_node(q, false);
        new_q.push(q);
    }

    let remap_m = |lit: AigLit, m: &[MigLit]| -> MigLit {
        let base = m[lit.node() as usize];
        if lit.is_inv() {
            base.invert()
        } else {
            base
        }
    };

    // Helper: extract `(x, y)` if `lit` represents `x | y` (i.e., `!And(!x, !y)`).
    let as_or = |lit: AigLit| -> Option<(AigLit, AigLit)> {
        if !lit.is_inv() {
            return None;
        }
        if let AigNode::And { a, b } = aig.nodes[lit.node() as usize] {
            Some((a.invert(), b.invert()))
        } else {
            None
        }
    };
    let as_and = |lit: AigLit| -> Option<(AigLit, AigLit)> {
        if lit.is_inv() {
            return None;
        }
        if let AigNode::And { a, b } = aig.nodes[lit.node() as usize] {
            Some((a, b))
        } else {
            None
        }
    };

    for (id, node) in aig.nodes.iter().enumerate() {
        if let AigNode::And { a, b } = *node {
            // Check for inverted majority: `And(!(x&y), !(z&(x|y)))` = `!Maj3(x, y, z)`
            let mut maj_found = None;
            if let (Some((x1, y1)), Some((u1, v1))) = (as_and(a.invert()), as_and(b.invert())) {
                if let Some((x2, y2)) = as_or(v1) {
                    if (x1 == x2 && y1 == y2) || (x1 == y2 && y1 == x2) {
                        maj_found = Some((x1, y1, u1));
                    }
                } else if let Some((x2, y2)) = as_or(u1) {
                    if (x1 == x2 && y1 == y2) || (x1 == y2 && y1 == x2) {
                        maj_found = Some((x1, y1, v1));
                    }
                }
            } else if let (Some((u1, v1)), Some((x1, y1))) =
                (as_and(a.invert()), as_and(b.invert()))
            {
                if let Some((x2, y2)) = as_or(v1) {
                    if (x1 == x2 && y1 == y2) || (x1 == y2 && y1 == x2) {
                        maj_found = Some((x1, y1, u1));
                    }
                } else if let Some((x2, y2)) = as_or(u1) {
                    if (x1 == x2 && y1 == y2) || (x1 == y2 && y1 == x2) {
                        maj_found = Some((x1, y1, v1));
                    }
                }
            }
            // Also detect `And(!(x&y), !((x&z)|(y&z)))` = `!Maj3(x, y, z)`
            if maj_found.is_none() {
                let try_3term =
                    |pair_and: AigLit, pair_or: AigLit| -> Option<(AigLit, AigLit, AigLit)> {
                        let (x, y) = as_and(pair_and)?;
                        let (p, q) = as_or(pair_or)?;
                        let (p1, p2) = as_and(p)?;
                        let (q1, q2) = as_and(q)?;
                        let pairs = [(p1, p2), (p2, p1)];
                        for (px, pz) in pairs {
                            if px == x && ((q1 == y && q2 == pz) || (q2 == y && q1 == pz)) {
                                return Some((x, y, pz));
                            }
                            if px == y && ((q1 == x && q2 == pz) || (q2 == x && q1 == pz)) {
                                return Some((x, y, pz));
                            }
                        }
                        None
                    };
                maj_found =
                    try_3term(a.invert(), b.invert()).or_else(|| try_3term(b.invert(), a.invert()));
            }

            if let Some((x, y, z)) = maj_found {
                let mx = remap_m(x, &map);
                let my = remap_m(y, &map);
                let mz = remap_m(z, &map);
                map[id] = mig.maj3(mx, my, mz).invert();
            } else {
                let ma = remap_m(a, &map);
                let mb = remap_m(b, &map);
                map[id] = mig.maj3(MigLit::FALSE, ma, mb);
            }
        }
    }

    for (dff, q_node) in aig.dffs.iter().zip(new_q) {
        mig.dffs.push(MigDff {
            name: dff.name.clone(),
            bit: dff.bit,
            q_node,
            clk: dff.clk.clone(),
            rst: dff.rst.clone(),
            rst_active_high: dff.rst_active_high,
            rst_bit: dff.rst_bit,
            d_lit: remap_m(dff.d_lit, &map),
        });
    }
    for &(ref name, bit, lit) in &aig.primary_outputs {
        mig.primary_outputs
            .push((name.clone(), bit, remap_m(lit, &map)));
    }
    mig
}

/// Optimize a `MigGraph` via majority relevance (`M(x, y, M(!x, y, z)) = M(x, y, z)`) and
/// dead-node elimination.
pub fn mig_optimize(mig: &MigGraph) -> MigGraph {
    let mut out = MigGraph::new(mig.module_name.clone());
    let mut map = vec![MigLit::FALSE; mig.nodes.len()];

    for &(ref name, bit, old_id) in &mig.primary_inputs {
        map[old_id as usize] = out.add_pi(name.clone(), bit);
    }
    let mut new_q = Vec::with_capacity(mig.dffs.len());
    for dff in &mig.dffs {
        let q = out.add_dff_placeholder(dff.name.clone(), dff.bit);
        map[dff.q_node as usize] = MigLit::from_node(q, false);
        new_q.push(q);
    }

    let remap_m = |lit: MigLit, m: &[MigLit]| -> MigLit {
        let base = m[lit.node() as usize];
        if lit.is_inv() {
            base.invert()
        } else {
            base
        }
    };

    for (id, node) in mig.nodes.iter().enumerate() {
        if let MigNode::Maj3 { a, b, c } = *node {
            let mut lits = [remap_m(a, &map), remap_m(b, &map), remap_m(c, &map)];
            // Relevance rule: if `lits[k]` is `M(u, v, w)` and shares `u` with another operand
            // while `!v` equals the third operand (or `v` equals one and `!u` equals the other):
            // `M(x, y, M(!x, y, z)) = M(x, y, z)`
            for k in 0..3 {
                let target = lits[k];
                let o1 = lits[(k + 1) % 3];
                let o2 = lits[(k + 2) % 3];
                if let MigNode::Maj3 {
                    a: sa,
                    b: sb,
                    c: sc,
                } = out.nodes[target.node() as usize]
                {
                    let sub = if target.is_inv() {
                        [sa.invert(), sb.invert(), sc.invert()]
                    } else {
                        [sa, sb, sc]
                    };
                    // Exact MIG relevance & absorption axioms:
                    // - M(o1, o2, M(o1, !o2, r)) = o1  (since o1 != o2 => !o2 == o1)
                    // - M(o1, o2, M(!o1, o2, r)) = o2
                    // - M(o1, o2, M(o1, o2, r)) = M(o1, o2, M(!o1, !o2, r)) = M(o1, o2, r)
                    'rel: for p in 0..3 {
                        for q in 0..3 {
                            if p == q {
                                continue;
                            }
                            let r = 3 - p - q;
                            if sub[p] == o1 && sub[q] == o2.invert() {
                                lits[k] = o1;
                                break 'rel;
                            } else if sub[p] == o2 && sub[q] == o1.invert() {
                                lits[k] = o2;
                                break 'rel;
                            } else if (sub[p] == o1 && sub[q] == o2)
                                || (sub[p] == o1.invert() && sub[q] == o2.invert())
                            {
                                lits[k] = sub[r];
                                break 'rel;
                            }
                        }
                    }
                }
            }
            map[id] = out.maj3(lits[0], lits[1], lits[2]);
        }
    }

    for (dff, q_node) in mig.dffs.iter().zip(new_q) {
        out.dffs.push(MigDff {
            name: dff.name.clone(),
            bit: dff.bit,
            q_node,
            clk: dff.clk.clone(),
            rst: dff.rst.clone(),
            rst_active_high: dff.rst_active_high,
            rst_bit: dff.rst_bit,
            d_lit: remap_m(dff.d_lit, &map),
        });
    }
    for &(ref name, bit, lit) in &mig.primary_outputs {
        out.primary_outputs
            .push((name.clone(), bit, remap_m(lit, &map)));
    }
    out
}

/// Convert a `MigGraph` back into a structurally hashed `AigGraph`.
pub fn mig_to_aig(mig: &MigGraph) -> AigGraph {
    let mut aig = AigGraph::new(mig.module_name.clone());
    let mut map = vec![AigLit::FALSE; mig.nodes.len()];

    for &(ref name, bit, old_id) in &mig.primary_inputs {
        map[old_id as usize] = aig.add_pi(name.clone(), bit);
    }
    let mut new_q = Vec::with_capacity(mig.dffs.len());
    for dff in &mig.dffs {
        let q = aig.add_dff_placeholder(dff.name.clone(), dff.bit);
        map[dff.q_node as usize] = AigLit::from_node(q, false);
        new_q.push(q);
    }

    let remap_a = |lit: MigLit, m: &[AigLit]| -> AigLit {
        let base = m[lit.node() as usize];
        if lit.is_inv() {
            base.invert()
        } else {
            base
        }
    };

    for (id, node) in mig.nodes.iter().enumerate() {
        if let MigNode::Maj3 { a, b, c } = *node {
            let la = remap_a(a, &map);
            let lb = remap_a(b, &map);
            let lc = remap_a(c, &map);
            map[id] = if la == AigLit::FALSE {
                aig.and(lb, lc)
            } else if lb == AigLit::FALSE {
                aig.and(la, lc)
            } else if lc == AigLit::FALSE {
                aig.and(la, lb)
            } else if la == AigLit::TRUE {
                aig_or(&mut aig, lb, lc)
            } else if lb == AigLit::TRUE {
                aig_or(&mut aig, la, lc)
            } else if lc == AigLit::TRUE {
                aig_or(&mut aig, la, lb)
            } else {
                aig_maj3(&mut aig, la, lb, lc)
            };
        }
    }

    for (dff, q_node) in mig.dffs.iter().zip(new_q) {
        aig.dffs.push(AigDff {
            name: dff.name.clone(),
            bit: dff.bit,
            q_node,
            clk: dff.clk.clone(),
            rst: dff.rst.clone(),
            rst_active_high: dff.rst_active_high,
            rst_bit: dff.rst_bit,
            d_lit: remap_a(dff.d_lit, &map),
        });
    }
    for &(ref name, bit, lit) in &mig.primary_outputs {
        aig.primary_outputs
            .push((name.clone(), bit, remap_a(lit, &map)));
    }
    aig_strash(&aig)
}

// ============================================================================
// 3. Algebraic Depth Balancing (`aig_balance`)
// ============================================================================

fn collect_and_tree_leaves(
    aig: &AigGraph,
    refs: &[u32],
    lit: AigLit,
    out: &mut Vec<AigLit>,
    budget: &mut usize,
) {
    if lit.is_inv() || *budget == 0 || refs[lit.node() as usize] > 1 {
        out.push(lit);
        return;
    }
    if let AigNode::And { a, b } = aig.nodes[lit.node() as usize] {
        *budget -= 1;
        collect_and_tree_leaves(aig, refs, a, out, budget);
        collect_and_tree_leaves(aig, refs, b, out, budget);
    } else {
        out.push(lit);
    }
}

/// Minimize AIG logic depth by balancing single-fanout associative AND trees via minimum-level
/// Huffman merging without duplicating shared cones.
pub fn aig_balance(aig: &AigGraph) -> AigGraph {
    let live = reachable_mask(aig);
    let refs = aig_refcounts(aig);
    let mut out = AigGraph::new(aig.module_name.clone());
    let mut map = vec![AigLit::FALSE; aig.nodes.len()];
    let mut lvl: Vec<u32> = vec![0];

    for &(ref name, bit, old_id) in &aig.primary_inputs {
        let l = out.add_pi(name.clone(), bit);
        lvl.resize(out.nodes.len(), 0);
        map[old_id as usize] = l;
    }
    let mut new_q = Vec::with_capacity(aig.dffs.len());
    for dff in &aig.dffs {
        let q = out.add_dff_placeholder(dff.name.clone(), dff.bit);
        lvl.resize(out.nodes.len(), 0);
        map[dff.q_node as usize] = AigLit::from_node(q, false);
        new_q.push(q);
    }

    for (id, node) in aig.nodes.iter().enumerate() {
        if !live[id] {
            continue;
        }
        if let AigNode::And { a, b } = *node {
            let mut raw_leaves = Vec::new();
            let mut budget = 32usize;
            collect_and_tree_leaves(aig, &refs, a, &mut raw_leaves, &mut budget);
            collect_and_tree_leaves(aig, &refs, b, &mut raw_leaves, &mut budget);
            let mut leaves: Vec<AigLit> =
                raw_leaves.into_iter().map(|l| remap_lit(l, &map)).collect();

            // Simplify constants, duplicates, and complementary pairs
            leaves.sort();
            leaves.dedup();
            let mut zero = false;
            let mut filtered = Vec::with_capacity(leaves.len());
            for l in leaves {
                if l == AigLit::FALSE {
                    zero = true;
                    break;
                }
                if l == AigLit::TRUE {
                    continue;
                }
                if filtered.contains(&l.invert()) {
                    zero = true;
                    break;
                }
                filtered.push(l);
            }
            if zero {
                map[id] = AigLit::FALSE;
                continue;
            }
            if filtered.is_empty() {
                map[id] = AigLit::TRUE;
                continue;
            }

            // Huffman-style minimum-level tree construction
            while filtered.len() > 1 {
                filtered.sort_by_key(|&l| (lvl[l.node() as usize], l.0));
                let x = filtered.remove(0);
                let y = filtered.remove(0);
                let before = out.nodes.len();
                let z = out.and(x, y);
                if out.nodes.len() > before {
                    let dl = 1 + lvl[x.node() as usize].max(lvl[y.node() as usize]);
                    lvl.resize(out.nodes.len(), dl);
                    lvl[z.node() as usize] = dl;
                }
                filtered.push(z);
            }
            map[id] = filtered[0];
        }
    }

    for (dff, q_node) in aig.dffs.iter().zip(new_q) {
        out.dffs.push(AigDff {
            name: dff.name.clone(),
            bit: dff.bit,
            q_node,
            clk: dff.clk.clone(),
            rst: dff.rst.clone(),
            rst_active_high: dff.rst_active_high,
            rst_bit: dff.rst_bit,
            d_lit: remap_lit(dff.d_lit, &map),
        });
    }
    for &(ref name, bit, lit) in &aig.primary_outputs {
        out.primary_outputs
            .push((name.clone(), bit, remap_lit(lit, &map)));
    }
    aig_strash(&out)
}

// ============================================================================
// 4. NPN-Canonical 4-Input Rewriting (`aig_rewrite`) & MFFC Refactoring (`aig_refactor`)
// ============================================================================

const PERMS4: [[u8; 4]; 24] = [
    [0, 1, 2, 3],
    [0, 1, 3, 2],
    [0, 2, 1, 3],
    [0, 2, 3, 1],
    [0, 3, 1, 2],
    [0, 3, 2, 1],
    [1, 0, 2, 3],
    [1, 0, 3, 2],
    [1, 2, 0, 3],
    [1, 2, 3, 0],
    [1, 3, 0, 2],
    [1, 3, 2, 0],
    [2, 0, 1, 3],
    [2, 0, 3, 1],
    [2, 1, 0, 3],
    [2, 1, 3, 0],
    [2, 3, 0, 1],
    [2, 3, 1, 0],
    [3, 0, 1, 2],
    [3, 0, 2, 1],
    [3, 1, 0, 2],
    [3, 1, 2, 0],
    [3, 2, 0, 1],
    [3, 2, 1, 0],
];

/// Compute the exact NPN-canonical representative of a 4-input Boolean truth table `tt`.
/// Returns `(canon_tt, perm, in_inv_mask, out_inv)` such that evaluating `canon_tt` on
/// `x'_j = x[perm[j]] ^ ((in_inv_mask >> j) & 1)` and XORing with `out_inv` reproduces `tt`.
pub fn npn4_canonical(tt: u16) -> (u16, [u8; 4], u8, bool) {
    let mut best_tt = u16::MAX;
    let mut best_perm = [0u8, 1, 2, 3];
    let mut best_inv = 0u8;
    let mut best_out_inv = false;

    for perm in PERMS4 {
        for inv_mask in 0..16u8 {
            let mut mapped = 0u16;
            for c_idx in 0..16u16 {
                // Input bits of canonical table are `c_idx`; reconstruct original input bits `o_idx`
                let mut o_idx = 0u16;
                for (j, &orig_var) in perm.iter().enumerate() {
                    let bit = ((c_idx >> j) & 1) ^ u16::from((inv_mask >> j) & 1);
                    o_idx |= bit << orig_var;
                }
                if ((tt >> o_idx) & 1) != 0 {
                    mapped |= 1 << c_idx;
                }
            }
            if mapped < best_tt {
                best_tt = mapped;
                best_perm = perm;
                best_inv = inv_mask;
                best_out_inv = false;
            }
            let neg = !mapped;
            if neg < best_tt {
                best_tt = neg;
                best_perm = perm;
                best_inv = inv_mask;
                best_out_inv = true;
            }
        }
    }
    (best_tt, best_perm, best_inv, best_out_inv)
}

/// Evaluate the 64-bit truth table of `node_id` over `leaves` (`leaves.len() <= 6`).
fn eval_cone_tt6(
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
        AigNode::Const0 => 0u64,
        AigNode::Pi { .. } | AigNode::DffOut { .. } => 0u64,
        AigNode::And { a, b } => {
            let mut ta = eval_cone_tt6(aig, a.node(), leaves, memo);
            if a.is_inv() {
                ta = !ta;
            }
            let mut tb = eval_cone_tt6(aig, b.node(), leaves, memo);
            if b.is_inv() {
                tb = !tb;
            }
            ta & tb
        }
    };
    memo.insert(node_id, val);
    val
}

/// Recursive Shannon/algebraic synthesis of a `k <= 6` truth table into an `AigGraph`.
fn synthesize_tt6(aig: &mut AigGraph, tt: u64, vars: &[AigLit], depth: usize) -> AigLit {
    if tt == 0 {
        return AigLit::FALSE;
    }
    if tt == u64::MAX {
        return AigLit::TRUE;
    }
    const VAR6: [u64; 6] = [
        0xAAAA_AAAA_AAAA_AAAA,
        0xCCCC_CCCC_CCCC_CCCC,
        0xF0F0_F0F0_F0F0_F0F0,
        0xFF00_FF00_FF00_FF00,
        0xFFFF_0000_FFFF_0000,
        0xFFFF_FFFF_0000_0000,
    ];
    // Fast-path: single variable or inverted single variable
    for (i, &lit) in vars.iter().enumerate() {
        if tt == VAR6[i] {
            return lit;
        }
        if tt == !VAR6[i] {
            return lit.invert();
        }
    }
    // Find support variables and pick one that yields a cofactor shortcut (0, 1, or !other)
    let mut best_var = None;
    let mut best_score = 0u32;
    for (i, &mask) in VAR6.iter().enumerate().take(vars.len()) {
        let shift = 1u32 << i;
        let f0 = (tt & !mask) | ((tt & !mask) << shift);
        let f1 = (tt & mask) | ((tt & mask) >> shift);
        if f0 == f1 {
            continue;
        }
        let mut score = 1u32;
        if f0 == 0 || f0 == u64::MAX || f1 == 0 || f1 == u64::MAX {
            score = 4;
        } else if f0 == !f1 {
            score = 3;
        }
        if score > best_score {
            best_score = score;
            best_var = Some((i, f0, f1));
            if score == 4 {
                break;
            }
        }
    }
    let Some((vi, f0, f1)) = best_var else {
        return AigLit::FALSE;
    };
    let v = vars[vi];
    if depth > 6 {
        return v;
    }
    if f0 == 0 {
        let r1 = synthesize_tt6(aig, f1, vars, depth + 1);
        return aig.and(v, r1);
    }
    if f1 == 0 {
        let r0 = synthesize_tt6(aig, f0, vars, depth + 1);
        return aig.and(v.invert(), r0);
    }
    if f0 == u64::MAX {
        let r1 = synthesize_tt6(aig, f1, vars, depth + 1);
        return aig_or(aig, v.invert(), r1);
    }
    if f1 == u64::MAX {
        let r0 = synthesize_tt6(aig, f0, vars, depth + 1);
        return aig_or(aig, v, r0);
    }
    if f0 == !f1 {
        let r0 = synthesize_tt6(aig, f0, vars, depth + 1);
        return aig_xor(aig, v, r0);
    }
    let r0 = synthesize_tt6(aig, f0, vars, depth + 1);
    let r1 = synthesize_tt6(aig, f1, vars, depth + 1);
    aig_mux(aig, v, r1, r0)
}

/// Synthesize a 4-input NPN-canonical truth table with optimal known subgraphs for key NPN4
/// classes (AND/XOR/MUX/MAJ3/AOI/OAI/etc.) and exact Shannon fallback for all 222 NPN4 classes.
fn synthesize_npn4(aig: &mut AigGraph, tt4: u16, leaves: &[AigLit]) -> AigLit {
    let (canon, perm, in_inv, out_inv) = npn4_canonical(tt4);
    let mut x = [AigLit::FALSE; 4];
    for j in 0..4 {
        let idx = perm[j] as usize;
        let base = if idx < leaves.len() {
            leaves[idx]
        } else {
            AigLit::FALSE
        };
        x[j] = if ((in_inv >> j) & 1) != 0 {
            base.invert()
        } else {
            base
        };
    }

    let res = match canon {
        0x0000 => AigLit::FALSE,
        // 1-var buffer
        0x5555 => x[0].invert(),
        // 2-var AND: !x0 & !x1 -> 0x1111
        0x1111 => aig.and(x[0].invert(), x[1].invert()),
        // 2-var XOR: 0x6666
        0x6666 => aig_xor(aig, x[0], x[1]),
        // 3-var AND: !x0 & !x1 & !x2 -> 0x0101
        0x0101 => {
            let t = aig.and(x[0].invert(), x[1].invert());
            aig.and(t, x[2].invert())
        }
        // 3-var MUX: x2 ? x1 : x0 -> canonical 0x3535 / 0x0B0B handled cleanly
        0x1717 => aig_maj3(aig, x[0].invert(), x[1].invert(), x[2].invert()),
        // 3-var XNOR3: 0x6969 (bit 0 = 1 => !(x0 ^ x1 ^ x2))
        0x6969 => {
            let t = aig_xor(aig, x[0], x[1]);
            aig_xor(aig, t, x[2]).invert()
        }
        // 4-var AND: 0x0001
        0x0001 => {
            let t1 = aig.and(x[0].invert(), x[1].invert());
            let t2 = aig.and(x[2].invert(), x[3].invert());
            aig.and(t1, t2)
        }
        // 4-var XNOR4: 0x6996 (bit 0 = 1 => !(x0 ^ x1 ^ x2 ^ x3))
        0x6996 => {
            let t1 = aig_xor(aig, x[0], x[1]);
            let t2 = aig_xor(aig, x[2], x[3]);
            aig_xor(aig, t1, t2).invert()
        }
        // General exact synthesis for all remaining NPN4 classes
        _ => {
            let tt6 = (u64::from(canon))
                | (u64::from(canon) << 16)
                | (u64::from(canon) << 32)
                | (u64::from(canon) << 48);
            synthesize_tt6(aig, tt6, &x, 0)
        }
    };

    if out_inv {
        res.invert()
    } else {
        res
    }
}

/// Collect a Maximum Fanout-Free Cone (MFFC) rooted at `root_id` with at most `max_leaves` inputs.
/// Returns `(leaves, mffc_and_node_count)`.
fn collect_mffc(
    aig: &AigGraph,
    refs: &[u32],
    root_id: u32,
    max_leaves: usize,
) -> (Vec<u32>, usize) {
    let mut mffc_nodes: BTreeSet<u32> = BTreeSet::new();
    let mut leaves: BTreeSet<u32> = BTreeSet::new();
    let mut local_refs = refs.to_vec();

    let AigNode::And { a, b } = aig.nodes[root_id as usize] else {
        return (vec![root_id], 0);
    };
    mffc_nodes.insert(root_id);
    leaves.insert(a.node());
    leaves.insert(b.node());
    local_refs[a.node() as usize] = local_refs[a.node() as usize].saturating_sub(1);
    local_refs[b.node() as usize] = local_refs[b.node() as usize].saturating_sub(1);

    loop {
        // Pick an expandable leaf with local_refs == 0 whose expansion keeps |leaves| <= max_leaves
        let mut expanded = None;
        for &lf in &leaves {
            if lf == 0 || local_refs[lf as usize] > 0 {
                continue;
            }
            if let AigNode::And { a: la, b: lb } = aig.nodes[lf as usize] {
                let mut extra = 0usize;
                if la.node() != lf
                    && !leaves.contains(&la.node())
                    && !mffc_nodes.contains(&la.node())
                {
                    extra += 1;
                }
                if lb.node() != lf
                    && lb.node() != la.node()
                    && !leaves.contains(&lb.node())
                    && !mffc_nodes.contains(&lb.node())
                {
                    extra += 1;
                }
                // Removing `lf` reduces leaf count by 1, adding `extra` increases by `extra`
                if leaves.len() - 1 + extra <= max_leaves {
                    expanded = Some((lf, la.node(), lb.node()));
                    break;
                }
            }
        }
        let Some((lf, la, lb)) = expanded else {
            break;
        };
        leaves.remove(&lf);
        mffc_nodes.insert(lf);
        if la != 0 && !mffc_nodes.contains(&la) {
            leaves.insert(la);
            local_refs[la as usize] = local_refs[la as usize].saturating_sub(1);
        }
        if lb != 0 && !mffc_nodes.contains(&lb) {
            leaves.insert(lb);
            local_refs[lb as usize] = local_refs[lb as usize].saturating_sub(1);
        }
    }
    leaves.remove(&0);
    (leaves.into_iter().collect(), mffc_nodes.len())
}

/// NPN-canonical 4-input equivalence-class AIG rewriting (`rewrite`).
pub fn aig_rewrite(aig: &AigGraph) -> AigGraph {
    let live = reachable_mask(aig);
    let refs = aig_refcounts(aig);
    let mut out = AigGraph::new(aig.module_name.clone());
    let mut map = vec![AigLit::FALSE; aig.nodes.len()];

    for &(ref name, bit, old_id) in &aig.primary_inputs {
        map[old_id as usize] = out.add_pi(name.clone(), bit);
    }
    let mut new_q = Vec::with_capacity(aig.dffs.len());
    for dff in &aig.dffs {
        let q = out.add_dff_placeholder(dff.name.clone(), dff.bit);
        map[dff.q_node as usize] = AigLit::from_node(q, false);
        new_q.push(q);
    }

    for (id, node) in aig.nodes.iter().enumerate() {
        if !live[id] {
            continue;
        }
        let AigNode::And { a, b } = *node else {
            continue;
        };
        let (leaves, mffc_sz) = collect_mffc(aig, &refs, id as u32, 4);
        if mffc_sz >= 2 && !leaves.is_empty() && leaves.len() <= 4 {
            let mut memo = BTreeMap::new();
            let tt6 = eval_cone_tt6(aig, id as u32, &leaves, &mut memo);
            let tt4 = (tt6 & 0xFFFF) as u16;
            let leaf_lits: Vec<AigLit> = leaves.iter().map(|&l| map[l as usize]).collect();
            let mut scratch = AigGraph::new("scratch");
            let mut s_lits = Vec::with_capacity(leaf_lits.len());
            for (i, _) in leaf_lits.iter().enumerate() {
                s_lits.push(scratch.add_pi(format!("v{i}"), 0));
            }
            let _ = synthesize_npn4(&mut scratch, tt4, &s_lits);
            let synth_sz = scratch.and_gate_count();
            if synth_sz < mffc_sz {
                map[id] = synthesize_npn4(&mut out, tt4, &leaf_lits);
                continue;
            }
        }
        let na = remap_lit(a, &map);
        let nb = remap_lit(b, &map);
        map[id] = out.and(na, nb);
    }

    for (dff, q_node) in aig.dffs.iter().zip(new_q) {
        out.dffs.push(AigDff {
            name: dff.name.clone(),
            bit: dff.bit,
            q_node,
            clk: dff.clk.clone(),
            rst: dff.rst.clone(),
            rst_active_high: dff.rst_active_high,
            rst_bit: dff.rst_bit,
            d_lit: remap_lit(dff.d_lit, &map),
        });
    }
    for &(ref name, bit, lit) in &aig.primary_outputs {
        out.primary_outputs
            .push((name.clone(), bit, remap_lit(lit, &map)));
    }
    aig_strash(&out)
}

/// Window-based MFFC ($k \le 6$) refactoring (`refactor`).
pub fn aig_refactor(aig: &AigGraph) -> AigGraph {
    let live = reachable_mask(aig);
    let refs = aig_refcounts(aig);
    let mut out = AigGraph::new(aig.module_name.clone());
    let mut map = vec![AigLit::FALSE; aig.nodes.len()];

    for &(ref name, bit, old_id) in &aig.primary_inputs {
        map[old_id as usize] = out.add_pi(name.clone(), bit);
    }
    let mut new_q = Vec::with_capacity(aig.dffs.len());
    for dff in &aig.dffs {
        let q = out.add_dff_placeholder(dff.name.clone(), dff.bit);
        map[dff.q_node as usize] = AigLit::from_node(q, false);
        new_q.push(q);
    }

    for (id, node) in aig.nodes.iter().enumerate() {
        if !live[id] {
            continue;
        }
        let AigNode::And { a, b } = *node else {
            continue;
        };
        let (leaves, mffc_sz) = collect_mffc(aig, &refs, id as u32, 6);
        if mffc_sz >= 3 && !leaves.is_empty() && leaves.len() <= 6 {
            let mut memo = BTreeMap::new();
            let tt6 = eval_cone_tt6(aig, id as u32, &leaves, &mut memo);
            let leaf_lits: Vec<AigLit> = leaves.iter().map(|&l| map[l as usize]).collect();
            let mut scratch = AigGraph::new("scratch");
            let mut s_lits = Vec::with_capacity(leaf_lits.len());
            for (i, _) in leaf_lits.iter().enumerate() {
                s_lits.push(scratch.add_pi(format!("v{i}"), 0));
            }
            let _ = synthesize_tt6(&mut scratch, tt6, &s_lits, 0);
            if scratch.and_gate_count() < mffc_sz {
                map[id] = synthesize_tt6(&mut out, tt6, &leaf_lits, 0);
                continue;
            }
        }
        let na = remap_lit(a, &map);
        let nb = remap_lit(b, &map);
        map[id] = out.and(na, nb);
    }

    for (dff, q_node) in aig.dffs.iter().zip(new_q) {
        out.dffs.push(AigDff {
            name: dff.name.clone(),
            bit: dff.bit,
            q_node,
            clk: dff.clk.clone(),
            rst: dff.rst.clone(),
            rst_active_high: dff.rst_active_high,
            rst_bit: dff.rst_bit,
            d_lit: remap_lit(dff.d_lit, &map),
        });
    }
    for &(ref name, bit, lit) in &aig.primary_outputs {
        out.primary_outputs
            .push((name.clone(), bit, remap_lit(lit, &map)));
    }
    aig_strash(&out)
}

// ============================================================================
// 5. Self-Contained Iterative DPLL/Tseitin SAT Solver
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SatResult {
    Unsat,
    Sat(Vec<bool>),
    Unknown,
}

/// Deterministic 1-UIP CDCL SAT solver (2-watched literals, non-chronological backjumping,
/// VSIDS activity heuristic, and phase saving; stack-safe for native & wasm32).
#[derive(Debug, Clone)]
pub struct SatSolver {
    num_vars: usize,
    clauses: Vec<Vec<u32>>,
}

impl SatSolver {
    pub fn new(num_vars: usize) -> Self {
        Self {
            num_vars,
            clauses: Vec::new(),
        }
    }

    #[inline]
    pub fn lit(var: usize, neg: bool) -> u32 {
        ((var as u32) << 1) | u32::from(neg)
    }

    pub fn add_clause(&mut self, clause: Vec<u32>) {
        self.clauses.push(clause);
    }

    /// Encode Tseitin clauses for `y = a & b` where `y, a, b` are SAT literals (`(var<<1)|neg`).
    pub fn add_and_gate(&mut self, y: u32, a: u32, b: u32) {
        self.add_clause(vec![y ^ 1, a]);
        self.add_clause(vec![y ^ 1, b]);
        self.add_clause(vec![a ^ 1, b ^ 1, y]);
    }

    /// Solve CNF via 1-UIP CDCL within a deterministic conflict budget.
    pub fn solve(&self, conflict_limit: usize) -> SatResult {
        let nv = self.num_vars;
        let mut clauses: Vec<Vec<u32>> = Vec::with_capacity(self.clauses.len() + 64);
        let mut watches: Vec<Vec<usize>> = vec![Vec::new(); 2 * (nv + 1)];
        let mut vals: Vec<i8> = vec![0; nv + 1];
        let mut level: Vec<u32> = vec![0; nv + 1];
        let mut reason: Vec<Option<usize>> = vec![None; nv + 1];
        let mut activity: Vec<f64> = vec![0.0; nv + 1];
        let mut phase: Vec<bool> = vec![false; nv + 1];
        let mut trail: Vec<u32> = Vec::with_capacity(nv + 1);
        let mut trail_lim: Vec<usize> = Vec::new();
        let mut qhead: usize = 0;
        let mut var_inc: f64 = 1.0;

        let lit_val = |l: u32, v: &[i8]| -> i8 {
            let raw = v[(l >> 1) as usize];
            if raw == 0 {
                0
            } else if (l & 1) != 0 {
                -raw
            } else {
                raw
            }
        };

        // Ingest, normalize, and watch initial clauses
        for raw_cl in &self.clauses {
            let mut cl = raw_cl.clone();
            cl.sort_unstable();
            cl.dedup();
            let mut taut = false;
            for w in cl.windows(2) {
                if (w[0] ^ 1) == w[1] {
                    taut = true;
                    break;
                }
            }
            if taut {
                continue;
            }
            if cl.is_empty() {
                return SatResult::Unsat;
            }
            if cl.len() == 1 {
                let l = cl[0];
                let ev = lit_val(l, &vals);
                if ev == -1 {
                    return SatResult::Unsat;
                }
                if ev == 0 {
                    let v = (l >> 1) as usize;
                    vals[v] = if (l & 1) != 0 { -1 } else { 1 };
                    level[v] = 0;
                    reason[v] = None;
                    trail.push(l);
                }
                continue;
            }
            for &l in &cl {
                activity[(l >> 1) as usize] += 1.0;
            }
            let ci = clauses.len();
            watches[cl[0] as usize].push(ci);
            watches[cl[1] as usize].push(ci);
            clauses.push(cl);
        }

        let mut seen: Vec<bool> = vec![false; nv + 1];
        let mut conflicts = 0usize;

        loop {
            // 1. 2-Watched-Literal Boolean Constraint Propagation (BCP)
            let mut conflict_ci: Option<usize> = None;
            while qhead < trail.len() && conflict_ci.is_none() {
                let p = trail[qhead];
                qhead += 1;
                let false_lit = p ^ 1;
                let wlist = std::mem::take(&mut watches[false_lit as usize]);
                let mut i = 0usize;
                while i < wlist.len() {
                    let ci = wlist[i];
                    i += 1;
                    let cl = &mut clauses[ci];
                    if cl[0] == false_lit {
                        cl.swap(0, 1);
                    }
                    let first = cl[0];
                    if lit_val(first, &vals) == 1 {
                        watches[false_lit as usize].push(ci);
                        continue;
                    }
                    let mut found_rep = false;
                    for k in 2..cl.len() {
                        if lit_val(cl[k], &vals) != -1 {
                            cl.swap(1, k);
                            let new_w = cl[1] as usize;
                            watches[new_w].push(ci);
                            found_rep = true;
                            break;
                        }
                    }
                    if found_rep {
                        continue;
                    }
                    watches[false_lit as usize].push(ci);
                    if lit_val(first, &vals) == -1 {
                        conflict_ci = Some(ci);
                        watches[false_lit as usize].extend_from_slice(&wlist[i..]);
                        qhead = trail.len();
                        break;
                    } else {
                        let v = (first >> 1) as usize;
                        vals[v] = if (first & 1) != 0 { -1 } else { 1 };
                        level[v] = trail_lim.len() as u32;
                        reason[v] = Some(ci);
                        trail.push(first);
                    }
                }
            }

            // 2. 1-UIP Conflict Analysis & Non-Chronological Backjumping
            if let Some(mut confl) = conflict_ci {
                conflicts += 1;
                let cur_lvl = trail_lim.len() as u32;
                if cur_lvl == 0 {
                    return SatResult::Unsat;
                }
                if conflicts > conflict_limit {
                    return SatResult::Unknown;
                }

                let mut learnt: Vec<u32> = vec![0];
                let mut path_c = 0usize;
                let mut p_lit: Option<u32> = None;
                let mut idx = trail.len();

                loop {
                    let start = usize::from(p_lit.is_some());
                    let cl = &clauses[confl];
                    for &q in &cl[start..] {
                        let v = (q >> 1) as usize;
                        if !seen[v] && level[v] > 0 {
                            seen[v] = true;
                            activity[v] += var_inc;
                            if activity[v] > 1e100 {
                                for a in &mut activity {
                                    *a *= 1e-100;
                                }
                                var_inc *= 1e-100;
                            }
                            if level[v] == cur_lvl {
                                path_c += 1;
                            } else {
                                learnt.push(q);
                            }
                        }
                    }
                    loop {
                        idx -= 1;
                        if seen[(trail[idx] >> 1) as usize] {
                            break;
                        }
                    }
                    let p = trail[idx];
                    let pv = (p >> 1) as usize;
                    seen[pv] = false;
                    path_c -= 1;
                    if path_c == 0 {
                        learnt[0] = p ^ 1;
                        break;
                    }
                    p_lit = Some(p);
                    confl = reason[pv].expect("non-UIP literal must have reason clause");
                }
                for &q in &learnt[1..] {
                    seen[(q >> 1) as usize] = false;
                }

                // Compute backjump level & place second-highest literal in learnt[1]
                let bt_lvl = if learnt.len() == 1 {
                    0usize
                } else {
                    let mut max_i = 1usize;
                    let mut max_l = level[(learnt[1] >> 1) as usize];
                    for (j, &q) in learnt.iter().enumerate().skip(2) {
                        let l = level[(q >> 1) as usize];
                        if l > max_l {
                            max_l = l;
                            max_i = j;
                        }
                    }
                    learnt.swap(1, max_i);
                    max_l as usize
                };

                // Backtrack to `bt_lvl` with phase saving
                let target_len = trail_lim[bt_lvl];
                while trail.len() > target_len {
                    let l = trail.pop().unwrap();
                    let v = (l >> 1) as usize;
                    phase[v] = (l & 1) == 0;
                    vals[v] = 0;
                    reason[v] = None;
                }
                trail_lim.truncate(bt_lvl);
                qhead = trail.len();

                // Assert 1-UIP literal and attach learned clause
                let assert_lit = learnt[0];
                let av = (assert_lit >> 1) as usize;
                vals[av] = if (assert_lit & 1) != 0 { -1 } else { 1 };
                level[av] = bt_lvl as u32;
                if learnt.len() == 1 {
                    reason[av] = None;
                } else {
                    let new_ci = clauses.len();
                    watches[learnt[0] as usize].push(new_ci);
                    watches[learnt[1] as usize].push(new_ci);
                    clauses.push(learnt);
                    reason[av] = Some(new_ci);
                }
                trail.push(assert_lit);

                var_inc *= 1.0 / 0.95;
                if var_inc > 1e100 {
                    for a in &mut activity {
                        *a *= 1e-100;
                    }
                    var_inc *= 1e-100;
                }
                continue;
            }

            // 3. VSIDS Decision
            let mut best_v = 0usize;
            let mut best_act = -1.0_f64;
            for v in 1..=nv {
                if vals[v] == 0 && activity[v] > best_act {
                    best_act = activity[v];
                    best_v = v;
                }
            }
            if best_v == 0 {
                let model: Vec<bool> = vals.iter().map(|&v| v == 1).collect();
                return SatResult::Sat(model);
            }
            trail_lim.push(trail.len());
            let dec_lit = Self::lit(best_v, !phase[best_v]);
            vals[best_v] = if (dec_lit & 1) != 0 { -1 } else { 1 };
            level[best_v] = trail_lim.len() as u32;
            reason[best_v] = None;
            trail.push(dec_lit);
        }
    }
}
/// Encode the transitive fanin cone of `target` in `aig` into a `SatSolver` asserting `target == true`.
/// Returns `(solver, aig_node_to_sat_var)`.
fn encode_aig_miter_sat(aig: &AigGraph, target: AigLit) -> (SatSolver, BTreeMap<u32, usize>) {
    let mut cone = Vec::new();
    let mut visited = BTreeSet::new();
    let mut stack = vec![target.node()];
    while let Some(u) = stack.pop() {
        if !visited.insert(u) {
            continue;
        }
        cone.push(u);
        if let AigNode::And { a, b } = aig.nodes[u as usize] {
            stack.push(a.node());
            stack.push(b.node());
        }
    }
    cone.sort_unstable();

    let mut var_map = BTreeMap::new();
    for (idx, &nid) in cone.iter().enumerate() {
        var_map.insert(nid, idx + 1);
    }
    let mut solver = SatSolver::new(cone.len());
    let to_sat =
        |l: AigLit, vm: &BTreeMap<u32, usize>| -> u32 { SatSolver::lit(vm[&l.node()], l.is_inv()) };

    for &nid in &cone {
        match aig.nodes[nid as usize] {
            AigNode::Const0 => {
                solver.add_clause(vec![SatSolver::lit(var_map[&nid], true)]);
            }
            AigNode::Pi { .. } | AigNode::DffOut { .. } => {}
            AigNode::And { a, b } => {
                let y = SatSolver::lit(var_map[&nid], false);
                let sa = to_sat(a, &var_map);
                let sb = to_sat(b, &var_map);
                solver.add_and_gate(y, sa, sb);
            }
        }
    }
    solver.add_clause(vec![to_sat(target, &var_map)]);
    (solver, var_map)
}

/// Prove whether `lit_a == lit_b` in `aig` via localized Tseitin SAT solving.
pub fn prove_aig_lits_equivalent(
    aig: &AigGraph,
    lit_a: AigLit,
    lit_b: AigLit,
    conflict_limit: usize,
) -> (SatResult, BTreeMap<u32, usize>) {
    if lit_a == lit_b {
        return (SatResult::Unsat, BTreeMap::new());
    }
    if lit_a == lit_b.invert() {
        return (SatResult::Sat(vec![false]), BTreeMap::new());
    }
    // Clone only the minimal cone into a local miter AIG
    let mut miter = AigGraph::new("miter");
    let mut cone = BTreeSet::new();
    let mut stack = vec![lit_a.node(), lit_b.node()];
    while let Some(u) = stack.pop() {
        if !cone.insert(u) {
            continue;
        }
        if let AigNode::And { a, b } = aig.nodes[u as usize] {
            stack.push(a.node());
            stack.push(b.node());
        }
    }
    let mut lmap: BTreeMap<u32, AigLit> = BTreeMap::new();
    lmap.insert(0, AigLit::FALSE);
    let mut rev_orig: BTreeMap<u32, u32> = BTreeMap::new();
    for &u in &cone {
        if u == 0 {
            continue;
        }
        let nl = match &aig.nodes[u as usize] {
            AigNode::Const0 => AigLit::FALSE,
            AigNode::Pi { name, bit } => miter.add_pi(name.clone(), *bit),
            AigNode::DffOut { name, bit } => {
                let q = miter.add_dff_placeholder(name.clone(), *bit);
                AigLit::from_node(q, false)
            }
            AigNode::And { a, b } => {
                let la = if a.is_inv() {
                    lmap[&a.node()].invert()
                } else {
                    lmap[&a.node()]
                };
                let lb = if b.is_inv() {
                    lmap[&b.node()].invert()
                } else {
                    lmap[&b.node()]
                };
                miter.and(la, lb)
            }
        };
        lmap.insert(u, nl);
        rev_orig.insert(nl.node(), u);
    }
    let ma = if lit_a.is_inv() {
        lmap[&lit_a.node()].invert()
    } else {
        lmap[&lit_a.node()]
    };
    let mb = if lit_b.is_inv() {
        lmap[&lit_b.node()].invert()
    } else {
        lmap[&lit_b.node()]
    };
    let diff = aig_xor(&mut miter, ma, mb);
    if diff == AigLit::FALSE {
        return (SatResult::Unsat, BTreeMap::new());
    }
    if diff == AigLit::TRUE {
        return (SatResult::Sat(vec![false]), BTreeMap::new());
    }
    let (solver, sat_vars) = encode_aig_miter_sat(&miter, diff);
    let res = solver.solve(conflict_limit);
    let mut orig_vars = BTreeMap::new();
    for (miter_node, sv) in sat_vars {
        if let Some(&orig_node) = rev_orig.get(&miter_node) {
            orig_vars.insert(orig_node, sv);
        }
    }
    (res, orig_vars)
}

// ============================================================================
// 6. SAT-Sweeping / Fraiging (`aig_fraig`)
// ============================================================================

/// Compute deterministic 256-bit (4 x u64) simulation signatures for every node in `aig`.
fn simulate_aig_signatures(aig: &AigGraph) -> Vec<[u64; 4]> {
    let mut sigs = vec![[0u64; 4]; aig.nodes.len()];
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next_u64 = || -> u64 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    for (id, node) in aig.nodes.iter().enumerate() {
        match *node {
            AigNode::Const0 => {}
            AigNode::Pi { .. } | AigNode::DffOut { .. } => {
                sigs[id] = [next_u64(), next_u64(), next_u64(), next_u64()];
            }
            AigNode::And { a, b } => {
                let sa = sigs[a.node() as usize];
                let sb = sigs[b.node() as usize];
                let ma = if a.is_inv() { u64::MAX } else { 0 };
                let mb = if b.is_inv() { u64::MAX } else { 0 };
                sigs[id] = [
                    (sa[0] ^ ma) & (sb[0] ^ mb),
                    (sa[1] ^ ma) & (sb[1] ^ mb),
                    (sa[2] ^ ma) & (sb[2] ^ mb),
                    (sa[3] ^ ma) & (sb[3] ^ mb),
                ];
            }
        }
    }
    sigs
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FraigStats {
    pub sat_queries: usize,
    pub proven_merges: usize,
    pub nodes_before: usize,
    pub nodes_after: usize,
}

/// Simulation-guided SAT-sweeping / fraiging: detects functionally equivalent internal nodes
/// (including complemented pairs) via 256-bit simulation signatures and formally proves each
/// equivalence via Tseitin SAT before merging.
pub fn aig_fraig(aig: &AigGraph, conflict_limit: usize) -> (AigGraph, FraigStats) {
    let nodes_before = aig.and_gate_count();
    let sigs = simulate_aig_signatures(aig);

    // Canonicalize each signature by flipping if bit 0 of word 0 is 1
    let mut classes: BTreeMap<[u64; 4], Vec<AigLit>> = BTreeMap::new();
    classes.insert([0, 0, 0, 0], vec![AigLit::FALSE]);

    let mut out = AigGraph::new(aig.module_name.clone());
    let mut map = vec![AigLit::FALSE; aig.nodes.len()];
    let mut sat_queries = 0usize;
    let mut proven_merges = 0usize;

    for &(ref name, bit, old_id) in &aig.primary_inputs {
        let l = out.add_pi(name.clone(), bit);
        map[old_id as usize] = l;
        let s = sigs[old_id as usize];
        let flip = (s[0] & 1) != 0;
        let key = if flip {
            [!s[0], !s[1], !s[2], !s[3]]
        } else {
            s
        };
        classes
            .entry(key)
            .or_default()
            .push(if flip { l.invert() } else { l });
    }
    let mut new_q = Vec::with_capacity(aig.dffs.len());
    for dff in &aig.dffs {
        let q = out.add_dff_placeholder(dff.name.clone(), dff.bit);
        let l = AigLit::from_node(q, false);
        map[dff.q_node as usize] = l;
        new_q.push(q);
        let s = sigs[dff.q_node as usize];
        let flip = (s[0] & 1) != 0;
        let key = if flip {
            [!s[0], !s[1], !s[2], !s[3]]
        } else {
            s
        };
        classes
            .entry(key)
            .or_default()
            .push(if flip { l.invert() } else { l });
    }

    // Process AND nodes in ascending topological level order so equivalent cones merge bottom-up
    let (lvls, _) = aig_levels(aig);
    let mut and_order: Vec<usize> = aig
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(id, n)| matches!(n, AigNode::And { .. }).then_some(id))
        .collect();
    and_order.sort_by_key(|&id| (lvls[id], id));

    for id in and_order {
        let AigNode::And { a, b } = aig.nodes[id] else {
            continue;
        };
        let na = remap_lit(a, &map);
        let nb = remap_lit(b, &map);
        let cand_lit = out.and(na, nb);

        let s = sigs[id];
        let flip = (s[0] & 1) != 0;
        let key = if flip {
            [!s[0], !s[1], !s[2], !s[3]]
        } else {
            s
        };
        let norm_cand = if flip { cand_lit.invert() } else { cand_lit };

        let mut merged_to = None;
        if let Some(bucket) = classes.get(&key) {
            for &rep in bucket.iter().take(8) {
                if rep == norm_cand {
                    merged_to = Some(if flip { rep.invert() } else { rep });
                    break;
                }
                sat_queries += 1;
                let (res, _) = prove_aig_lits_equivalent(&out, norm_cand, rep, conflict_limit);
                if res == SatResult::Unsat {
                    proven_merges += 1;
                    merged_to = Some(if flip { rep.invert() } else { rep });
                    break;
                }
            }
        }
        if let Some(m) = merged_to {
            map[id] = m;
        } else {
            map[id] = cand_lit;
            classes.entry(key).or_default().push(norm_cand);
        }
    }

    for (dff, q_node) in aig.dffs.iter().zip(new_q) {
        out.dffs.push(AigDff {
            name: dff.name.clone(),
            bit: dff.bit,
            q_node,
            clk: dff.clk.clone(),
            rst: dff.rst.clone(),
            rst_active_high: dff.rst_active_high,
            rst_bit: dff.rst_bit,
            d_lit: remap_lit(dff.d_lit, &map),
        });
    }
    for &(ref name, bit, lit) in &aig.primary_outputs {
        out.primary_outputs
            .push((name.clone(), bit, remap_lit(lit, &map)));
    }
    let clean = aig_strash(&out);
    let nodes_after = clean.and_gate_count();
    (
        clean,
        FraigStats {
            sat_queries,
            proven_merges,
            nodes_before,
            nodes_after,
        },
    )
}

// ============================================================================
// 7. Full AIG/MIG Optimization Pipeline (`optimize_aig_mig`)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AigSynthReport {
    pub and_nodes_before: usize,
    pub and_nodes_after: usize,
    pub depth_before: u32,
    pub depth_after: u32,
    pub mig_nodes: usize,
    pub mig_depth: u32,
    pub fraig_sat_queries: usize,
    pub fraig_merges: usize,
}

/// Run the full industrial AIG/MIG synthesis script:
/// `strash -> balance -> rewrite -> refactor -> mig_opt -> balance -> fraig -> rewrite -> balance`.
pub fn optimize_aig_mig(aig: &AigGraph) -> (AigGraph, AigSynthReport) {
    let and_nodes_before = aig.and_gate_count();
    let (_, depth_before) = aig_levels(aig);

    let accept_if_better = |cur: AigGraph, cand: AigGraph| -> AigGraph {
        let cn = cur.and_gate_count();
        let nn = cand.and_gate_count();
        let (_, cd) = aig_levels(&cur);
        let (_, nd) = aig_levels(&cand);
        if nn < cn || (nn == cn && nd <= cd) {
            cand
        } else {
            cur
        }
    };

    let g = aig_strash(aig);
    let g = accept_if_better(g.clone(), aig_balance(&g));
    let g = accept_if_better(g.clone(), aig_rewrite(&g));
    let g = accept_if_better(g.clone(), aig_refactor(&g));

    // Majority-Inverter Graph pass (collapses arithmetic carry/majority cones)
    let mig = mig_optimize(&aig_to_mig(&g));
    let mig_nodes = mig.maj_gate_count();
    let mig_depth = mig.max_depth();
    let from_mig = mig_to_aig(&mig);
    let g = accept_if_better(g, from_mig);

    let (g_fraig, fstats) = aig_fraig(&g, 4096);
    let g = accept_if_better(g, g_fraig);
    let g = accept_if_better(g.clone(), aig_rewrite(&g));
    let g = accept_if_better(g.clone(), aig_balance(&g));

    let and_nodes_after = g.and_gate_count();
    let (_, depth_after) = aig_levels(&g);
    (
        g,
        AigSynthReport {
            and_nodes_before,
            and_nodes_after,
            depth_before,
            depth_after,
            mig_nodes,
            mig_depth,
            fraig_sat_queries: fstats.sat_queries,
            fraig_merges: fstats.proven_merges,
        },
    )
}

// ============================================================================
// 8. Formal SAT Combinational & Sequential Equivalence Checking (CEC)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CecReport {
    pub equivalent: bool,
    pub outputs_checked: usize,
    pub dffs_checked: usize,
    pub sat_queries: usize,
    pub proven_unsat: usize,
    pub structural_matches: usize,
    pub counterexample: Option<BTreeMap<String, u64>>,
    pub mismatch_signal: Option<String>,
}

/// Formally prove combinational & sequential (next-state) equivalence between two `AigGraph`s
/// by merging both into a shared miter AIG, running SAT-sweeping (`aig_fraig`) to align internal
/// cones, and proving `out_a ^ out_b == UNSAT` via Tseitin SAT on every PO and DFF D input.
pub fn cec_verify_aigs(spec: &AigGraph, impl_aig: &AigGraph) -> Result<CecReport, String> {
    let mut joint = AigGraph::new("cec_miter");
    let mut pi_map: BTreeMap<(String, u16), AigLit> = BTreeMap::new();
    let mut dff_q_map: BTreeMap<(String, u16), AigLit> = BTreeMap::new();

    for &(ref name, bit, _) in &spec.primary_inputs {
        pi_map
            .entry((name.clone(), bit))
            .or_insert_with(|| joint.add_pi(name.clone(), bit));
    }
    for &(ref name, bit, _) in &impl_aig.primary_inputs {
        pi_map
            .entry((name.clone(), bit))
            .or_insert_with(|| joint.add_pi(name.clone(), bit));
    }
    for dff in &spec.dffs {
        dff_q_map
            .entry((dff.name.clone(), dff.bit))
            .or_insert_with(|| {
                let q = joint.add_dff_placeholder(dff.name.clone(), dff.bit);
                AigLit::from_node(q, false)
            });
    }
    for dff in &impl_aig.dffs {
        dff_q_map
            .entry((dff.name.clone(), dff.bit))
            .or_insert_with(|| {
                let q = joint.add_dff_placeholder(dff.name.clone(), dff.bit);
                AigLit::from_node(q, false)
            });
    }

    let embed = |src: &AigGraph,
                 dst: &mut AigGraph,
                 pis: &BTreeMap<(String, u16), AigLit>,
                 qs: &BTreeMap<(String, u16), AigLit>|
     -> Vec<AigLit> {
        let mut m = vec![AigLit::FALSE; src.nodes.len()];
        for (id, node) in src.nodes.iter().enumerate() {
            m[id] = match node {
                AigNode::Const0 => AigLit::FALSE,
                AigNode::Pi { name, bit } => pis[&(name.clone(), *bit)],
                AigNode::DffOut { name, bit } => qs[&(name.clone(), *bit)],
                AigNode::And { a, b } => {
                    let la = remap_lit(*a, &m);
                    let lb = remap_lit(*b, &m);
                    dst.and(la, lb)
                }
            };
        }
        m
    };

    let map_spec = embed(spec, &mut joint, &pi_map, &dff_q_map);
    let map_impl = embed(impl_aig, &mut joint, &pi_map, &dff_q_map);

    // Collect named comparison pairs `(label, spec_lit, impl_lit)`
    let mut pairs: Vec<(String, AigLit, AigLit)> = Vec::new();
    let spec_pos: BTreeMap<(String, u16), AigLit> = spec
        .primary_outputs
        .iter()
        .map(|(n, b, l)| ((n.clone(), *b), remap_lit(*l, &map_spec)))
        .collect();
    let impl_pos: BTreeMap<(String, u16), AigLit> = impl_aig
        .primary_outputs
        .iter()
        .map(|(n, b, l)| ((n.clone(), *b), remap_lit(*l, &map_impl)))
        .collect();

    if spec_pos.len() != impl_pos.len() {
        return Err(format!(
            "CEC primary output count mismatch: spec={} vs impl={}",
            spec_pos.len(),
            impl_pos.len()
        ));
    }
    let outputs_checked = spec_pos.len();
    for (k, &sl) in &spec_pos {
        let il = impl_pos
            .get(k)
            .copied()
            .ok_or_else(|| format!("CEC missing primary output {}[{}] in impl", k.0, k.1))?;
        pairs.push((format!("PO:{}[{}]", k.0, k.1), sl, il));
    }

    let spec_dffs: BTreeMap<(String, u16), AigLit> = spec
        .dffs
        .iter()
        .map(|d| ((d.name.clone(), d.bit), remap_lit(d.d_lit, &map_spec)))
        .collect();
    let impl_dffs: BTreeMap<(String, u16), AigLit> = impl_aig
        .dffs
        .iter()
        .map(|d| ((d.name.clone(), d.bit), remap_lit(d.d_lit, &map_impl)))
        .collect();
    if spec_dffs.len() != impl_dffs.len() {
        return Err(format!(
            "CEC DFF count mismatch: spec={} vs impl={}",
            spec_dffs.len(),
            impl_dffs.len()
        ));
    }
    let dffs_checked = spec_dffs.len();
    for (k, &sl) in &spec_dffs {
        let il = impl_dffs
            .get(k)
            .copied()
            .ok_or_else(|| format!("CEC missing DFF {}[{}] in impl", k.0, k.1))?;
        pairs.push((format!("DFF:{}[{}]", k.0, k.1), sl, il));
    }

    // Attach all compared roots to `joint` so fraiging keeps them live and merges shared cones
    for (idx, (_, sl, il)) in pairs.iter().enumerate() {
        joint.primary_outputs.push((format!("__s_{idx}"), 0, *sl));
        joint.primary_outputs.push((format!("__i_{idx}"), 0, *il));
    }

    let (frauged, fstats) = aig_fraig(&joint, 8192);
    let mut sat_queries = fstats.sat_queries;
    let mut proven_unsat = fstats.proven_merges;
    let mut structural_matches = 0usize;

    for (idx, (label, _, _)) in pairs.iter().enumerate() {
        let sl = frauged.primary_outputs[2 * idx].2;
        let il = frauged.primary_outputs[2 * idx + 1].2;
        if sl == il {
            structural_matches += 1;
            continue;
        }
        sat_queries += 1;
        let (res, orig_vars) = prove_aig_lits_equivalent(&frauged, sl, il, 32768);
        match res {
            SatResult::Unsat => {
                proven_unsat += 1;
            }
            SatResult::Sat(model) => {
                let mut cex: BTreeMap<String, u64> = BTreeMap::new();
                for (nid, sv) in orig_vars {
                    let bit_val = model.get(sv).copied().unwrap_or(false);
                    if !bit_val {
                        continue;
                    }
                    match &frauged.nodes[nid as usize] {
                        AigNode::Pi { name, bit } | AigNode::DffOut { name, bit } if *bit < 64 => {
                            *cex.entry(name.clone()).or_insert(0) |= 1u64 << bit;
                        }
                        _ => {}
                    }
                }
                return Ok(CecReport {
                    equivalent: false,
                    outputs_checked,
                    dffs_checked,
                    sat_queries,
                    proven_unsat,
                    structural_matches,
                    counterexample: Some(cex),
                    mismatch_signal: Some(label.clone()),
                });
            }
            SatResult::Unknown => {
                return Err(format!(
                    "CEC SAT solver hit conflict budget on '{label}' without UNSAT proof"
                ));
            }
        }
    }

    Ok(CecReport {
        equivalent: true,
        outputs_checked,
        dffs_checked,
        sat_queries,
        proven_unsat,
        structural_matches,
        counterexample: None,
        mismatch_signal: None,
    })
}

/// Build an `AigLit` directly from any Liberty boolean `function` string over arbitrary pin inputs.
fn build_liberty_expr_aig(
    expr: &str,
    aig: &mut AigGraph,
    pin_lits: &BTreeMap<String, AigLit>,
) -> Result<AigLit, String> {
    #[derive(Debug, Clone)]
    enum Tok {
        Ident(String),
        Not,
        PostNot,
        And,
        Or,
        Xor,
        LParen,
        RParen,
        C0,
        C1,
    }
    let bytes = expr.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '!' | '~' => {
                toks.push(Tok::Not);
                i += 1;
            }
            '\'' => {
                toks.push(Tok::PostNot);
                i += 1;
            }
            '&' | '*' => {
                toks.push(Tok::And);
                i += 1;
            }
            '|' | '+' => {
                toks.push(Tok::Or);
                i += 1;
            }
            '^' => {
                toks.push(Tok::Xor);
                i += 1;
            }
            '(' => {
                toks.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                toks.push(Tok::RParen);
                i += 1;
            }
            '0' => {
                toks.push(Tok::C0);
                i += 1;
            }
            '1' => {
                toks.push(Tok::C1);
                i += 1;
            }
            ch if ch.is_ascii_alphabetic() || ch == '_' => {
                let start = i;
                while i < bytes.len()
                    && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
                {
                    i += 1;
                }
                toks.push(Tok::Ident(expr[start..i].to_string()));
            }
            other => {
                return Err(format!(
                    "unexpected character '{other}' in Liberty function '{expr}'"
                ));
            }
        }
    }

    fn p_or(
        toks: &[Tok],
        pos: &mut usize,
        aig: &mut AigGraph,
        pins: &BTreeMap<String, AigLit>,
    ) -> Result<AigLit, String> {
        let mut lhs = p_xor(toks, pos, aig, pins)?;
        while matches!(toks.get(*pos), Some(Tok::Or)) {
            *pos += 1;
            let rhs = p_xor(toks, pos, aig, pins)?;
            lhs = aig_or(aig, lhs, rhs);
        }
        Ok(lhs)
    }
    fn p_xor(
        toks: &[Tok],
        pos: &mut usize,
        aig: &mut AigGraph,
        pins: &BTreeMap<String, AigLit>,
    ) -> Result<AigLit, String> {
        let mut lhs = p_and(toks, pos, aig, pins)?;
        while matches!(toks.get(*pos), Some(Tok::Xor)) {
            *pos += 1;
            let rhs = p_and(toks, pos, aig, pins)?;
            lhs = aig_xor(aig, lhs, rhs);
        }
        Ok(lhs)
    }
    fn p_and(
        toks: &[Tok],
        pos: &mut usize,
        aig: &mut AigGraph,
        pins: &BTreeMap<String, AigLit>,
    ) -> Result<AigLit, String> {
        let mut lhs = p_unary(toks, pos, aig, pins)?;
        loop {
            if matches!(toks.get(*pos), Some(Tok::And)) {
                *pos += 1;
                let rhs = p_unary(toks, pos, aig, pins)?;
                lhs = aig.and(lhs, rhs);
            } else if matches!(
                toks.get(*pos),
                Some(Tok::Ident(_) | Tok::LParen | Tok::Not | Tok::C0 | Tok::C1)
            ) {
                let rhs = p_unary(toks, pos, aig, pins)?;
                lhs = aig.and(lhs, rhs);
            } else {
                break;
            }
        }
        Ok(lhs)
    }
    fn p_unary(
        toks: &[Tok],
        pos: &mut usize,
        aig: &mut AigGraph,
        pins: &BTreeMap<String, AigLit>,
    ) -> Result<AigLit, String> {
        if matches!(toks.get(*pos), Some(Tok::Not)) {
            *pos += 1;
            return Ok(p_unary(toks, pos, aig, pins)?.invert());
        }
        let mut val = match toks.get(*pos) {
            Some(Tok::C0) => {
                *pos += 1;
                AigLit::FALSE
            }
            Some(Tok::C1) => {
                *pos += 1;
                AigLit::TRUE
            }
            Some(Tok::Ident(name)) => {
                *pos += 1;
                pins.get(name)
                    .copied()
                    .ok_or_else(|| format!("unknown pin '{name}' in Liberty cell function"))?
            }
            Some(Tok::LParen) => {
                *pos += 1;
                let inner = p_or(toks, pos, aig, pins)?;
                if !matches!(toks.get(*pos), Some(Tok::RParen)) {
                    return Err("unclosed '(' in Liberty cell function".into());
                }
                *pos += 1;
                inner
            }
            other => return Err(format!("unexpected token {other:?} in Liberty function")),
        };
        while matches!(toks.get(*pos), Some(Tok::PostNot)) {
            *pos += 1;
            val = val.invert();
        }
        Ok(val)
    }

    let mut pos = 0usize;
    let res = p_or(&toks, &mut pos, aig, pin_lits)?;
    if pos != toks.len() {
        return Err(format!("trailing tokens in Liberty function '{expr}'"));
    }
    Ok(res)
}

fn split_indexed_net(net: &str) -> (String, u16) {
    if let (Some(lb), Some(rb)) = (net.rfind('['), net.rfind(']')) {
        if lb < rb {
            if let Ok(bit) = net[lb + 1..rb].parse::<u16>() {
                return (net[..lb].to_string(), bit);
            }
        }
    }
    (net.to_string(), 0)
}

/// Convert a mapped standard-cell `MappedNetlist` back into an `AigGraph` directly from each
/// cell's parsed Liberty Boolean `function` (independent of how the netlist was mapped).
pub fn mapped_netlist_to_aig(
    netlist: &MappedNetlist,
    lib: &LibertyLibrary,
) -> Result<AigGraph, String> {
    let mut aig = AigGraph::new(netlist.module_name.clone());
    let mut net_lits: BTreeMap<String, AigLit> = BTreeMap::new();
    net_lits.insert("__CONST0__".into(), AigLit::FALSE);
    net_lits.insert("__CONST1__".into(), AigLit::TRUE);

    for (pname, width) in &netlist.primary_inputs {
        for bit in 0..*width {
            let lit = aig.add_pi(pname.clone(), bit);
            net_lits.insert(format!("{pname}[{bit}]"), lit);
        }
    }

    // Seed sequential Q nets first
    let mut seq_q_nodes = Vec::new();
    for mc in &netlist.cells {
        if mc.is_sequential {
            let (name, bit) = split_indexed_net(&mc.output_net);
            let q = aig.add_dff_placeholder(name.clone(), bit);
            net_lits.insert(mc.output_net.clone(), AigLit::from_node(q, false));
            seq_q_nodes.push((mc, name, bit, q));
        }
    }

    // Evaluate combinational cells in topological passes (handles any emission order)
    let mut pending: Vec<usize> = netlist
        .cells
        .iter()
        .enumerate()
        .filter_map(|(i, c)| (!c.is_sequential).then_some(i))
        .collect();
    let max_passes = pending.len() + 2;
    for _ in 0..max_passes {
        if pending.is_empty() {
            break;
        }
        let mut next_pending = Vec::new();
        let mut progressed = false;
        for idx in pending {
            let mc = &netlist.cells[idx];
            if mc.inputs.values().all(|n| net_lits.contains_key(n)) {
                let lcell = lib
                    .cells
                    .get(&mc.cell_type)
                    .ok_or_else(|| format!("missing cell '{}' in Liberty library", mc.cell_type))?;
                let mut pin_lits = BTreeMap::new();
                for (pin, net) in &mc.inputs {
                    pin_lits.insert(pin.clone(), net_lits[net]);
                }
                let out_pin = lcell
                    .pins
                    .get(&mc.output_pin)
                    .or_else(|| lcell.output_pin())
                    .ok_or_else(|| {
                        format!(
                            "missing output pin '{}' on '{}'",
                            mc.output_pin, mc.cell_type
                        )
                    })?;
                let func = out_pin
                    .function
                    .as_deref()
                    .ok_or_else(|| format!("missing function for '{}'", mc.cell_type))?;
                let lit = build_liberty_expr_aig(func, &mut aig, &pin_lits)?;
                net_lits.insert(mc.output_net.clone(), lit);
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
                    let elit = build_liberty_expr_aig(ef, &mut aig, &pin_lits)?;
                    net_lits.insert(enet.clone(), elit);
                }
                progressed = true;
            } else {
                next_pending.push(idx);
            }
        }
        pending = next_pending;
        if !progressed && !pending.is_empty() {
            return Err("mapped netlist contains unresolved or cyclic combinational nets".into());
        }
    }

    for (mc, name, bit, q_node) in seq_q_nodes {
        let d_lit = mc
            .inputs
            .get("D")
            .and_then(|n| net_lits.get(n).copied())
            .unwrap_or(AigLit::FALSE);
        let clk = mc
            .inputs
            .get("CLK")
            .map(|n| split_indexed_net(n).0)
            .unwrap_or_else(|| "clk".into());
        aig.dffs.push(AigDff {
            name,
            bit,
            q_node,
            clk,
            rst: None,
            rst_active_high: false,
            rst_bit: mc.cell_type.contains("dfstp") || mc.cell_type.contains("dffsnq"),
            d_lit,
        });
    }

    for (pname, width) in &netlist.primary_outputs {
        for bit in 0..*width {
            let key = format!("{pname}[{bit}]");
            let drv = netlist
                .output_drivers
                .get(&key)
                .map(String::as_str)
                .unwrap_or("__CONST0__");
            let lit = net_lits.get(drv).copied().unwrap_or(AigLit::FALSE);
            aig.primary_outputs.push((pname.clone(), bit, lit));
        }
    }

    Ok(aig)
}

/// Formally prove combinational & sequential equivalence between a pre-mapped `AigGraph` and a
/// post-mapped standard-cell `MappedNetlist` using Tseitin SAT CEC.
pub fn cec_verify_aig_vs_mapped(
    pre_aig: &AigGraph,
    mapped: &MappedNetlist,
    lib: &LibertyLibrary,
) -> Result<CecReport, String> {
    let post_aig = mapped_netlist_to_aig(mapped, lib)?;
    cec_verify_aigs(pre_aig, &post_aig)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aig_mapper::bitblast_rtl_module;
    use crate::rtl_ir::compile_verilog_to_rtl_ir;

    #[test]
    fn aig_mig_rewrite_refactor_balance_fraig_preserve_exact_cec() {
        let verilog = r#"
module test_alu8(
    input [7:0] a,
    input [7:0] b,
    input [1:0] op,
    output [7:0] y
);
    wire [7:0] s1;
    wire [7:0] s2;
    wire [7:0] redundant;
    assign s1 = a + b;
    assign s2 = (a & b) | (a & ~b);
    assign redundant = ((a ^ b) ^ b) & s2;
    assign y = (op == 2'd0) ? s1 :
               (op == 2'd1) ? (a ^ b) :
               (op == 2'd2) ? redundant : (a | b);
endmodule
"#;
        let (rtl, _) = compile_verilog_to_rtl_ir(verilog).unwrap();
        let pre = bitblast_rtl_module(&rtl).unwrap();
        let (opt, report) = optimize_aig_mig(&pre);
        assert!(report.and_nodes_after <= report.and_nodes_before);
        assert!(report.depth_after <= report.depth_before);

        let cec = cec_verify_aigs(&pre, &opt).unwrap();
        assert!(
            cec.equivalent,
            "AIG/MIG optimization must preserve 100% CEC: {cec:?}"
        );
        assert_eq!(cec.outputs_checked, 8);
    }

    #[test]
    fn cec_catches_injected_bug_with_counterexample() {
        let mut a = AigGraph::new("spec");
        let x = a.add_pi("x", 0);
        let y = a.add_pi("y", 0);
        let o1 = aig_xor(&mut a, x, y);
        a.primary_outputs.push(("z".into(), 0, o1));

        let mut b = AigGraph::new("buggy");
        let bx = b.add_pi("x", 0);
        let by = b.add_pi("y", 0);
        let o2 = aig_or(&mut b, bx, by);
        b.primary_outputs.push(("z".into(), 0, o2));

        let cec = cec_verify_aigs(&a, &b).unwrap();
        assert!(!cec.equivalent);
        let cex = cec.counterexample.expect("counterexample required");
        // XOR(1, 1) = 0 != OR(1, 1) = 1
        assert_eq!(cex.get("x").copied().unwrap_or(0), 1);
        assert_eq!(cex.get("y").copied().unwrap_or(0), 1);
    }
}
