//! TODO V3-034 — Word-Level RTL Intermediate Representation & High-Level Optimization Passes.
//!
//! Deterministic (`BTreeMap`/`BTreeSet` everywhere), zero-unsafe, wasm32-clean optimization
//! pipeline operating on `ep_logic::rtl_ir::RtlModule`:
//! 1. `proc` lowering + `DFF`/`SDFF`/`ADFF`/`DFFE` classification & clock-enable folding.
//! 2. `opt_expr`: bit-level known-constant (`known_mask`/`known_val`) propagation, algebraic
//!    simplification, and dead-wire / dead-cell elimination.
//! 3. `opt_merge` & `opt_share`: structural deduplication and resource sharing of expensive
//!    datapath operators (`Mul`, `Add`, `Sub`, `Shl`, `Shr`) across mutually exclusive mux branches.
//! 4. `opt_muxtree`: dead-branch pruning under enclosing selector truth, shadowed `Pmux` arm
//!    removal, and cascaded priority-encoder collapse.
//! 5. FSM extraction, reachability / unreachable-state analysis, and Binary / One-Hot / Gray
//!    recoding with exact port-level I/O equivalence preservation.
//! 6. Advanced memory inference: sync/async 1R1W & 2R1W RAMs, ROMs, byte-enable write masks,
//!    and SRAM/ROM macro vs register-array mapping decisions.
//! 7. Fail-closed structural verification: combinational feedback loop detection (`RTL_COMB_LOOP`)
//!    and conflicting asynchronous set/reset priority detection (`RTL_ASYNC_SET_RESET_CONFLICT`).

use crate::rtl_ir::{
    lower_processes, pass_algebraic_simplify, pass_const_fold, pass_cse, pass_dce, pass_mux_prune,
    width_mask, BinaryOp, PortDir, RtlCell, RtlCellKind, RtlExpr, RtlModule, RtlStmt, Sensitivity,
    SignalRef, UnaryOp,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Fail-closed optimization or structural validation error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlOptError {
    pub code: String,
    pub message: String,
}

impl RtlOptError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for RtlOptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for RtlOptError {}

/// Bit-exact slice chunk of either a named wire or a constant vector (`SigSpec` edge element).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigChunk {
    pub wire: Option<String>,
    pub const_bits: u64,
    pub lsb: u16,
    pub width: u16,
}

/// Ordered MSB-first concatenation of bit-exact `SigChunk`s representing a word-level SSA edge.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigSpec {
    pub chunks: Vec<SigChunk>,
}

impl SigSpec {
    pub fn from_signal_ref(sig: &SignalRef) -> Self {
        match sig {
            SignalRef::Wire { name, width } => Self {
                chunks: vec![SigChunk {
                    wire: Some(name.clone()),
                    const_bits: 0,
                    lsb: 0,
                    width: *width,
                }],
            },
            SignalRef::Const { value, width } => Self {
                chunks: vec![SigChunk {
                    wire: None,
                    const_bits: *value & width_mask(*width),
                    lsb: 0,
                    width: *width,
                }],
            },
        }
    }

    pub fn total_width(&self) -> u16 {
        self.chunks.iter().map(|c| c.width).sum()
    }
}

// ============================================================================
// 1. Gate-Equivalent Area Estimator
// ============================================================================

/// Estimate 2-input NAND gate-equivalent (GE) area of a single word-level RTL cell.
pub fn estimate_cell_gate_area(cell: &RtlCell) -> usize {
    let w = usize::from(cell.out_width.max(1));
    match &cell.kind {
        RtlCellKind::Buf { .. } | RtlCellKind::Slice { .. } | RtlCellKind::Concat { .. } => 0,
        RtlCellKind::Unary { op, .. } => match op {
            UnaryOp::BitNot => w,
            UnaryOp::LogNot => w.max(1),
            UnaryOp::Neg => 5 * w,
        },
        RtlCellKind::Binary { op, a, b } => {
            let bw = usize::from(a.width().max(b.width()).max(cell.out_width).max(1));
            match op {
                BinaryOp::Add | BinaryOp::Sub => 5 * bw,
                BinaryOp::Mul => 6 * bw * bw,
                BinaryOp::And | BinaryOp::Or => bw,
                BinaryOp::Xor => 3 * bw,
                BinaryOp::Shl | BinaryOp::Shr => {
                    if b.as_const().is_some() {
                        0
                    } else {
                        let stages = (usize::BITS - bw.saturating_sub(1).leading_zeros()) as usize;
                        3 * bw * stages.max(1)
                    }
                }
                BinaryOp::Eq | BinaryOp::Neq => 3 * bw,
                BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => 4 * bw,
                BinaryOp::LogAnd | BinaryOp::LogOr => 2 * bw,
            }
        }
        RtlCellKind::Mux { .. } => 3 * w,
        RtlCellKind::Pmux { cases, .. } => 3 * w * cases.len().max(1),
        RtlCellKind::Dff { rst, en, .. } => {
            let base = 6 * w;
            let rst_ge = if rst.is_some() { w } else { 0 };
            let en_ge = if en.is_some() { 2 * w } else { 0 };
            base + rst_ge + en_ge
        }
        RtlCellKind::MemRd { .. } | RtlCellKind::MemWr { .. } => 2 * w,
    }
}

/// Total estimated gate-equivalent (GE) area of all cells in an `RtlModule`.
pub fn estimate_rtl_gate_area(module: &RtlModule) -> usize {
    module.cells.iter().map(estimate_cell_gate_area).sum()
}

// ============================================================================
// 2. Fail-Closed Structural Validators (Combinational Loops & Async Set/Reset Conflicts)
// ============================================================================

fn collect_comb_inputs(kind: &RtlCellKind, out: &mut Vec<String>) {
    let mut push_sig = |s: &SignalRef| {
        if let Some(w) = s.as_wire() {
            out.push(w.to_string());
        }
    };
    match kind {
        RtlCellKind::Buf { a } | RtlCellKind::Unary { a, .. } | RtlCellKind::Slice { a, .. } => {
            push_sig(a);
        }
        RtlCellKind::Binary { a, b, .. } => {
            push_sig(a);
            push_sig(b);
        }
        RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } => {
            push_sig(sel);
            push_sig(a_false);
            push_sig(b_true);
        }
        RtlCellKind::Pmux { default, cases } => {
            push_sig(default);
            for (c, v) in cases {
                push_sig(c);
                push_sig(v);
            }
        }
        RtlCellKind::Concat { parts } => {
            for p in parts {
                push_sig(p);
            }
        }
        RtlCellKind::MemRd { addr, .. } => push_sig(addr),
        RtlCellKind::Dff { .. } | RtlCellKind::MemWr { .. } => {}
    }
}

/// Fail-closed check detecting any zero-register combinational feedback loop (`RTL_COMB_LOOP`).
fn is_latch_cell(cell: &RtlCell) -> bool {
    cell.name.starts_with("$latch_")
}

fn collect_stmt_lhs_wires(stmts: &[RtlStmt], out: &mut BTreeSet<String>) {
    for st in stmts {
        match st {
            RtlStmt::Assign { lhs, .. } => {
                out.insert(lhs.clone());
            }
            RtlStmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_stmt_lhs_wires(then_body, out);
                collect_stmt_lhs_wires(else_body, out);
            }
            RtlStmt::Case { arms, default, .. } => {
                for (_, body) in arms {
                    collect_stmt_lhs_wires(body, out);
                }
                collect_stmt_lhs_wires(default, out);
            }
            _ => {}
        }
    }
}

fn lower_processes_marking_latches(module: &mut RtlModule) -> Result<(), RtlOptError> {
    if module.processes.is_empty() {
        return Ok(());
    }
    let mut explicit_latch_wires = BTreeSet::new();
    for p in &module.processes {
        if p.name.starts_with("always_latch_") {
            collect_stmt_lhs_wires(&p.body, &mut explicit_latch_wires);
        }
    }
    lower_processes(module).map_err(|e| RtlOptError::new("RTL_PROC_LOWER", e.to_string()))?;
    if !explicit_latch_wires.is_empty() {
        let mut extra_latch_wires = BTreeSet::new();
        for cell in &mut module.cells {
            if explicit_latch_wires.contains(&cell.out_wire) {
                if !cell.name.starts_with("$latch_") {
                    cell.name = format!("$latch_{}", cell.name);
                }
                if let RtlCellKind::Buf { a } = &cell.kind {
                    if let Some(src) = a.as_wire() {
                        extra_latch_wires.insert(src.to_string());
                    }
                }
            }
        }
        for cell in &mut module.cells {
            if extra_latch_wires.contains(&cell.out_wire) && !cell.name.starts_with("$latch_") {
                cell.name = format!("$latch_{}", cell.name);
            }
        }
    }
    Ok(())
}
pub fn detect_combinational_loops(module: &RtlModule) -> Result<(), RtlOptError> {
    let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for cell in &module.cells {
        if cell.out_wire.is_empty()
            || is_latch_cell(cell)
            || matches!(
                cell.kind,
                RtlCellKind::Dff { .. } | RtlCellKind::MemWr { .. }
            )
        {
            continue;
        }
        let mut deps = Vec::new();
        collect_comb_inputs(&cell.kind, &mut deps);
        let entry = adj.entry(cell.out_wire.clone()).or_default();
        for d in deps {
            entry.insert(d);
        }
    }

    // 0 = unvisited, 1 = on active recursion stack, 2 = fully explored
    let mut color: BTreeMap<String, u8> = BTreeMap::new();
    let mut stack: Vec<String> = Vec::new();

    fn dfs(
        node: &str,
        adj: &BTreeMap<String, BTreeSet<String>>,
        color: &mut BTreeMap<String, u8>,
        stack: &mut Vec<String>,
    ) -> Result<(), RtlOptError> {
        color.insert(node.to_string(), 1);
        stack.push(node.to_string());
        if let Some(neighbors) = adj.get(node) {
            for next in neighbors {
                match color.get(next).copied().unwrap_or(0) {
                    1 => {
                        let start = stack.iter().position(|s| s == next).unwrap_or(0);
                        let mut cycle: Vec<String> = stack[start..].to_vec();
                        cycle.push(next.clone());
                        return Err(RtlOptError::new(
                            "RTL_COMB_LOOP",
                            format!(
                                "combinational feedback loop without registers detected: {}",
                                cycle.join(" -> ")
                            ),
                        ));
                    }
                    0 => dfs(next, adj, color, stack)?,
                    _ => {}
                }
            }
        }
        stack.pop();
        color.insert(node.to_string(), 2);
        Ok(())
    }

    let roots: Vec<String> = adj.keys().cloned().collect();
    for r in roots {
        if color.get(&r).copied().unwrap_or(0) == 0 {
            dfs(&r, &adj, &mut color, &mut stack)?;
        }
    }
    Ok(())
}

fn stmt_const_assigns(stmts: &[RtlStmt], out: &mut BTreeMap<String, u64>) {
    for st in stmts {
        if let RtlStmt::Assign {
            lhs,
            rhs: RtlExpr::Const { value, .. },
            ..
        } = st
        {
            out.insert(lhs.clone(), *value);
        }
    }
}

fn cond_signal_name(expr: &RtlExpr) -> Option<String> {
    match expr {
        RtlExpr::Ident(name) => Some(name.clone()),
        RtlExpr::Unary {
            op: UnaryOp::LogNot | UnaryOp::BitNot,
            expr: inner,
        } => cond_signal_name(inner),
        _ => None,
    }
}

/// Fail-closed check detecting conflicting asynchronous set/reset priorities
/// (`RTL_ASYNC_SET_RESET_CONFLICT`) in sequential processes and lowered flip-flops.
pub fn detect_async_set_reset_conflicts(module: &RtlModule) -> Result<(), RtlOptError> {
    // 1. Check sequential processes for parallel (non-mutually-exclusive) async set/reset branches
    //    driving conflicting constant values onto the same register.
    for proc_blk in &module.processes {
        if let Sensitivity::Edge {
            async_rst: Some((rst_sig, _)),
            ..
        } = &proc_blk.sensitivity
        {
            let mut async_controls: Vec<(String, BTreeMap<String, u64>)> = Vec::new();
            for st in &proc_blk.body {
                if let RtlStmt::If {
                    cond,
                    then_body,
                    else_body,
                } = st
                {
                    if let Some(ctrl) = cond_signal_name(cond) {
                        let mut assigns = BTreeMap::new();
                        stmt_const_assigns(then_body, &mut assigns);
                        if !assigns.is_empty() && else_body.is_empty() {
                            async_controls.push((ctrl, assigns));
                        }
                    }
                }
            }
            if async_controls.len() >= 2 {
                for i in 0..async_controls.len() {
                    for j in (i + 1)..async_controls.len() {
                        let (c1, m1) = &async_controls[i];
                        let (c2, m2) = &async_controls[j];
                        if c1 != c2 {
                            for (reg, v1) in m1 {
                                if let Some(v2) = m2.get(reg) {
                                    if v1 != v2 {
                                        return Err(RtlOptError::new(
                                            "RTL_ASYNC_SET_RESET_CONFLICT",
                                            format!(
                                                "conflicting asynchronous set/reset priority on register '{reg}' in process '{}': parallel controls '{c1}' (val={v1}) and '{c2}' (val={v2}) (async_rst='{rst_sig}')",
                                                proc_blk.name
                                            ),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Check lowered DFF cells for duplicate/conflicting async reset controls on the same register
    let mut dff_by_wire: BTreeMap<String, (Option<String>, bool, u64)> = BTreeMap::new();
    for cell in &module.cells {
        if let RtlCellKind::Dff {
            rst,
            rst_active_high,
            rst_val,
            ..
        } = &cell.kind
        {
            if let Some((prev_rst, prev_ah, prev_val)) = dff_by_wire.get(&cell.out_wire) {
                if prev_rst != rst || prev_ah != rst_active_high || prev_val != rst_val {
                    return Err(RtlOptError::new(
                        "RTL_ASYNC_SET_RESET_CONFLICT",
                        format!(
                            "conflicting asynchronous set/reset controls on flip-flop '{}': ({:?}, active_high={}, val={}) vs ({:?}, active_high={}, val={})",
                            cell.out_wire, prev_rst, prev_ah, prev_val, rst, rst_active_high, rst_val
                        ),
                    ));
                }
            } else {
                dff_by_wire.insert(
                    cell.out_wire.clone(),
                    (rst.clone(), *rst_active_high, *rst_val),
                );
            }
        }
    }
    Ok(())
}

/// Run all fail-closed structural checks on an `RtlModule`.
pub fn validate_rtl_netlist(module: &RtlModule) -> Result<(), RtlOptError> {
    detect_async_set_reset_conflicts(module)?;
    detect_combinational_loops(module)?;
    Ok(())
}

// ============================================================================
// 3. Pass 1: Procedural Lowering, DFFE Clock-Enable Folding & FF Classification
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum FlipFlopKind {
    Dff,
    Adff,
    Sdff,
    Dffe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifiedFlipFlop {
    pub wire: String,
    pub width: u16,
    pub kind: FlipFlopKind,
    pub clk: String,
    pub posedge: bool,
    pub rst: Option<String>,
    pub rst_val: u64,
    pub has_enable: bool,
}

/// Lower any unlowered processes, fold feedback clock-enable muxes (`Mux(en, Q, D)` -> `Dff.en`),
/// and classify every flip-flop into `DFF`, `ADFF`, `SDFF`, or `DFFE`.
pub fn pass_proc_dffe_and_classify(
    module: &mut RtlModule,
) -> Result<(usize, Vec<ClassifiedFlipFlop>), RtlOptError> {
    detect_async_set_reset_conflicts(module)?;
    lower_processes_marking_latches(module)?;

    // Build wire -> cell index for inspecting DFF inputs
    let mut folded_enables = 0usize;
    let driver_idx: BTreeMap<String, usize> = module
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();

    let mut updates: Vec<(usize, SignalRef, SignalRef)> = Vec::new();
    for (idx, cell) in module.cells.iter().enumerate() {
        if let RtlCellKind::Dff { en: None, d, .. } = &cell.kind {
            if let Some(d_wire) = d.as_wire() {
                if let Some(&mux_i) = driver_idx.get(d_wire) {
                    if let RtlCellKind::Mux {
                        sel,
                        a_false,
                        b_true,
                    } = &module.cells[mux_i].kind
                    {
                        // Standard clock-enable pattern: if (en) q <= next_d; else q <= q;
                        if a_false.as_wire() == Some(cell.out_wire.as_str()) {
                            updates.push((idx, sel.clone(), b_true.clone()));
                        }
                    }
                }
            }
        }
    }
    for (dff_idx, en_sig, new_d) in updates {
        if let RtlCellKind::Dff { en, d, .. } = &mut module.cells[dff_idx].kind {
            *en = Some(en_sig);
            *d = new_d;
            folded_enables += 1;
        }
    }

    // Re-index after enable folding to classify DFF / ADFF / SDFF / DFFE
    let driver_map: BTreeMap<String, usize> = module
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();

    let mut classified = Vec::new();
    for cell in &module.cells {
        if let RtlCellKind::Dff {
            clk,
            posedge,
            rst,
            rst_val,
            en,
            d,
            ..
        } = &cell.kind
        {
            let mut sync_rst_sig: Option<String> = None;
            let mut sync_rst_val = *rst_val;
            if rst.is_none() {
                if let Some(dw) = d.as_wire() {
                    if let Some(&di) = driver_map.get(dw) {
                        if let RtlCellKind::Mux {
                            sel,
                            a_false,
                            b_true,
                        } = &module.cells[di].kind
                        {
                            if let Some((cv, _)) = b_true.as_const() {
                                if a_false.as_const().is_none() {
                                    sync_rst_sig = sel.as_wire().map(str::to_string);
                                    sync_rst_val = cv;
                                }
                            }
                        }
                    }
                }
            }

            let kind = if rst.is_some() {
                FlipFlopKind::Adff
            } else if sync_rst_sig.is_some() {
                FlipFlopKind::Sdff
            } else if en.is_some() {
                FlipFlopKind::Dffe
            } else {
                FlipFlopKind::Dff
            };

            classified.push(ClassifiedFlipFlop {
                wire: cell.out_wire.clone(),
                width: cell.out_width,
                kind,
                clk: clk.clone(),
                posedge: *posedge,
                rst: rst.clone().or(sync_rst_sig),
                rst_val: sync_rst_val,
                has_enable: en.is_some(),
            });
        }
    }
    classified.sort_by(|a, b| a.wire.cmp(&b.wire));
    Ok((folded_enables, classified))
}

// ============================================================================
// 4. Pass 2: Bit-Level Known-Constant Propagation & Folding (`opt_expr`)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KnownBits {
    /// Bit is 1 where value is statically known.
    known_mask: u64,
    /// Known bit values (masked by `known_mask`).
    known_val: u64,
    width: u16,
}

impl KnownBits {
    fn unknown(width: u16) -> Self {
        Self {
            known_mask: 0,
            known_val: 0,
            width: width.clamp(1, 64),
        }
    }

    fn from_const(val: u64, width: u16) -> Self {
        let w = width.clamp(1, 64);
        let m = width_mask(w);
        Self {
            known_mask: m,
            known_val: val & m,
            width: w,
        }
    }

    fn is_all_known(self) -> bool {
        let m = width_mask(self.width);
        (self.known_mask & m) == m
    }
}

fn known_of_ref(sig: &SignalRef, table: &BTreeMap<String, KnownBits>) -> KnownBits {
    match sig {
        SignalRef::Const { value, width } => KnownBits::from_const(*value, *width),
        SignalRef::Wire { name, width } => table
            .get(name)
            .copied()
            .unwrap_or_else(|| KnownBits::unknown(*width)),
    }
}

fn zero_extend_known(k: KnownBits, target_width: u16) -> KnownBits {
    let tw = target_width.clamp(1, 64);
    let tm = width_mask(tw);
    let am = width_mask(k.width);
    let km = ((k.known_mask & am) | (tm & !am)) & tm;
    let kv = (k.known_val & am) & tm;
    KnownBits {
        known_mask: km,
        known_val: kv,
        width: tw,
    }
}

fn eval_cell_known_bits(cell: &RtlCell, table: &BTreeMap<String, KnownBits>) -> KnownBits {
    let w = cell.out_width.clamp(1, 64);
    let m = width_mask(w);
    match &cell.kind {
        RtlCellKind::Buf { a } => zero_extend_known(known_of_ref(a, table), w),
        RtlCellKind::Unary { op, a } => {
            let raw_a = known_of_ref(a, table);
            match op {
                UnaryOp::BitNot => {
                    let ka = zero_extend_known(raw_a, w);
                    KnownBits {
                        known_mask: ka.known_mask & m,
                        known_val: (!ka.known_val) & ka.known_mask & m,
                        width: w,
                    }
                }
                UnaryOp::LogNot => {
                    let am = width_mask(raw_a.width);
                    if (raw_a.known_mask & raw_a.known_val & am) != 0 {
                        // At least one bit is known 1 -> `!a` is known 0
                        KnownBits::from_const(0, 1)
                    } else if raw_a.is_all_known() && (raw_a.known_val & am) == 0 {
                        KnownBits::from_const(1, 1)
                    } else {
                        KnownBits::unknown(1)
                    }
                }
                UnaryOp::Neg => {
                    if raw_a.is_all_known() {
                        let av = raw_a.known_val & width_mask(raw_a.width);
                        KnownBits::from_const(0u64.wrapping_sub(av), w)
                    } else {
                        KnownBits::unknown(w)
                    }
                }
            }
        }
        RtlCellKind::Binary { op, a, b } => {
            let raw_a = known_of_ref(a, table);
            let raw_b = known_of_ref(b, table);
            match op {
                BinaryOp::And | BinaryOp::Or | BinaryOp::Xor => {
                    let ka = zero_extend_known(raw_a, w);
                    let kb = zero_extend_known(raw_b, w);
                    let a_zero = ka.known_mask & !ka.known_val;
                    let a_one = ka.known_mask & ka.known_val;
                    let b_zero = kb.known_mask & !kb.known_val;
                    let b_one = kb.known_mask & kb.known_val;
                    match op {
                        BinaryOp::And => {
                            let k_zero = a_zero | b_zero;
                            let k_one = a_one & b_one;
                            KnownBits {
                                known_mask: (k_zero | k_one) & m,
                                known_val: k_one & m,
                                width: w,
                            }
                        }
                        BinaryOp::Or => {
                            let k_one = a_one | b_one;
                            let k_zero = a_zero & b_zero;
                            KnownBits {
                                known_mask: (k_zero | k_one) & m,
                                known_val: k_one & m,
                                width: w,
                            }
                        }
                        BinaryOp::Xor => {
                            let km = (ka.known_mask & kb.known_mask) & m;
                            KnownBits {
                                known_mask: km,
                                known_val: (ka.known_val ^ kb.known_val) & km,
                                width: w,
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                BinaryOp::Shl => {
                    if raw_b.is_all_known() {
                        let sh = (raw_b.known_val & width_mask(raw_b.width)).min(64) as u32;
                        if sh >= u32::from(w) {
                            KnownBits::from_const(0, w)
                        } else {
                            let ka = zero_extend_known(raw_a, w);
                            let low_zeros = width_mask(sh as u16);
                            let km = ((ka.known_mask << sh) | low_zeros) & m;
                            let kv = (ka.known_val << sh) & m;
                            KnownBits {
                                known_mask: km,
                                known_val: kv,
                                width: w,
                            }
                        }
                    } else {
                        KnownBits::unknown(w)
                    }
                }
                BinaryOp::Shr => {
                    if raw_b.is_all_known() {
                        let sh = (raw_b.known_val & width_mask(raw_b.width)).min(64) as u32;
                        let am = width_mask(raw_a.width);
                        if sh >= u32::from(raw_a.width) {
                            KnownBits::from_const(0, w)
                        } else {
                            // Only bits shifted in from above `raw_a.width - 1` are known 0.
                            let high_zeros = m & !(am >> sh);
                            let km = (((raw_a.known_mask & am) >> sh) | high_zeros) & m;
                            let kv = ((raw_a.known_val & am) >> sh) & m;
                            KnownBits {
                                known_mask: km,
                                known_val: kv,
                                width: w,
                            }
                        }
                    } else {
                        KnownBits::unknown(w)
                    }
                }
                BinaryOp::Add if raw_a.is_all_known() && raw_b.is_all_known() => {
                    let av = raw_a.known_val & width_mask(raw_a.width);
                    let bv = raw_b.known_val & width_mask(raw_b.width);
                    KnownBits::from_const(av.wrapping_add(bv), w)
                }
                BinaryOp::Sub if raw_a.is_all_known() && raw_b.is_all_known() => {
                    let av = raw_a.known_val & width_mask(raw_a.width);
                    let bv = raw_b.known_val & width_mask(raw_b.width);
                    KnownBits::from_const(av.wrapping_sub(bv), w)
                }
                BinaryOp::Mul if raw_a.is_all_known() && raw_b.is_all_known() => {
                    let av = raw_a.known_val & width_mask(raw_a.width);
                    let bv = raw_b.known_val & width_mask(raw_b.width);
                    KnownBits::from_const(av.wrapping_mul(bv), w)
                }
                BinaryOp::Eq | BinaryOp::Neq => {
                    let cw = raw_a.width.max(raw_b.width).clamp(1, 64);
                    let ka = zero_extend_known(raw_a, cw);
                    let kb = zero_extend_known(raw_b, cw);
                    let diff_known = ka.known_mask & kb.known_mask & (ka.known_val ^ kb.known_val);
                    if diff_known != 0 {
                        KnownBits::from_const(u64::from(*op == BinaryOp::Neq), 1)
                    } else if ka.is_all_known() && kb.is_all_known() {
                        let eq = ka.known_val == kb.known_val;
                        let res = if *op == BinaryOp::Eq { eq } else { !eq };
                        KnownBits::from_const(u64::from(res), 1)
                    } else {
                        KnownBits::unknown(1)
                    }
                }
                _ => KnownBits::unknown(w),
            }
        }
        RtlCellKind::Slice { a, lo, hi } => {
            let ka = known_of_ref(a, table);
            let sw = hi.saturating_sub(*lo) + 1;
            let sm = width_mask(sw);
            let am = width_mask(ka.width);
            let sh = u32::from(*lo);
            if sh >= u32::from(ka.width) {
                KnownBits::from_const(0, sw)
            } else {
                let high_zeros = sm & !(am >> sh);
                KnownBits {
                    known_mask: (((ka.known_mask & am) >> sh) | high_zeros) & sm,
                    known_val: ((ka.known_val & am) >> sh) & sm,
                    width: sw,
                }
            }
        }
        RtlCellKind::Concat { parts } => {
            let mut km = 0u64;
            let mut kv = 0u64;
            for p in parts {
                let kp = known_of_ref(p, table);
                let pw = kp.width.min(64);
                let pm = width_mask(pw);
                if pw == 64 {
                    km = kp.known_mask;
                    kv = kp.known_val;
                } else {
                    km = (km << pw) | (kp.known_mask & pm);
                    kv = (kv << pw) | (kp.known_val & pm);
                }
            }
            KnownBits {
                known_mask: km & m,
                known_val: kv & m,
                width: w,
            }
        }
        RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } => {
            let ks = known_of_ref(sel, table);
            let sm = width_mask(ks.width);
            let kf = zero_extend_known(known_of_ref(a_false, table), w);
            let kt = zero_extend_known(known_of_ref(b_true, table), w);
            if (ks.known_mask & ks.known_val & sm) != 0 {
                kt
            } else if ks.is_all_known() && (ks.known_val & sm) == 0 {
                kf
            } else {
                // Bit is known if both branches agree on a known bit value
                let both_known = kf.known_mask & kt.known_mask;
                let agree = !(kf.known_val ^ kt.known_val);
                let km = both_known & agree & m;
                KnownBits {
                    known_mask: km,
                    known_val: kf.known_val & km,
                    width: w,
                }
            }
        }
        _ => KnownBits::unknown(w),
    }
}
/// Bit-level known-constant folding (`opt_expr`) + dead-wire cleanup.
pub fn pass_opt_expr(module: &mut RtlModule) -> usize {
    let mut changed = 0usize;
    changed += pass_const_fold(module);
    changed += pass_algebraic_simplify(module);

    // Fixed-point bit-level known-bits analysis
    let mut known: BTreeMap<String, KnownBits> = BTreeMap::new();
    for _ in 0..8 {
        let mut updated = false;
        for cell in &module.cells {
            if cell.out_wire.is_empty()
                || is_latch_cell(cell)
                || matches!(
                    cell.kind,
                    RtlCellKind::Dff { .. } | RtlCellKind::MemWr { .. }
                )
            {
                continue;
            }
            let kb = eval_cell_known_bits(cell, &known);
            if known.get(&cell.out_wire).copied() != Some(kb) {
                known.insert(cell.out_wire.clone(), kb);
                updated = true;
            }
        }
        if !updated {
            break;
        }
    }

    // Replace any combinational cell whose output bits are all statically known with `Buf(Const)`
    for cell in &mut module.cells {
        if cell.out_wire.is_empty()
            || is_latch_cell(cell)
            || matches!(
                cell.kind,
                RtlCellKind::Dff { .. } | RtlCellKind::MemWr { .. } | RtlCellKind::Buf { .. }
            )
        {
            continue;
        }
        if let Some(kb) = known.get(&cell.out_wire) {
            if kb.is_all_known() {
                cell.kind = RtlCellKind::Buf {
                    a: SignalRef::constant(kb.known_val, cell.out_width),
                };
                changed += 1;
            }
        }
    }

    if changed > 0 {
        changed += pass_const_fold(module);
    }
    changed += pass_dce(module);
    changed += prune_dead_wires(module);
    changed
}

/// Remove unreferenced internal wires that are neither module ports nor used by any cell.
pub fn prune_dead_wires(module: &mut RtlModule) -> usize {
    let mut live: BTreeSet<String> = BTreeSet::new();
    for (name, w) in &module.wires {
        if w.dir != PortDir::Internal || w.memory_depth.is_some() {
            live.insert(name.clone());
        }
    }
    for cell in &module.cells {
        if !cell.out_wire.is_empty() {
            live.insert(cell.out_wire.clone());
        }
        let mut deps = Vec::new();
        collect_comb_inputs(&cell.kind, &mut deps);
        for d in deps {
            live.insert(d);
        }
        match &cell.kind {
            RtlCellKind::Dff {
                clk, rst, en, d, ..
            } => {
                live.insert(clk.clone());
                if let Some(r) = rst {
                    live.insert(r.clone());
                }
                if let Some(e) = en.as_ref().and_then(SignalRef::as_wire) {
                    live.insert(e.to_string());
                }
                if let Some(dw) = d.as_wire() {
                    live.insert(dw.to_string());
                }
            }
            RtlCellKind::MemRd { mem_name, addr } => {
                live.insert(mem_name.clone());
                if let Some(aw) = addr.as_wire() {
                    live.insert(aw.to_string());
                }
            }
            RtlCellKind::MemWr {
                mem_name,
                clk,
                en,
                addr,
                data,
                ..
            } => {
                live.insert(mem_name.clone());
                live.insert(clk.clone());
                for s in [en, addr, data] {
                    if let Some(w) = s.as_wire() {
                        live.insert(w.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    let before = module.wires.len();
    module.wires.retain(|k, _| live.contains(k));
    before.saturating_sub(module.wires.len())
}

// ============================================================================
// 5. Pass 3: Structural Cell Deduplication (`opt_merge`) & Resource Sharing (`opt_share`)
// ============================================================================

/// Structural cell deduplication (`opt_merge`).
pub fn pass_opt_merge(module: &mut RtlModule) -> usize {
    pass_cse(module)
}

fn is_shareable_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::Mul | BinaryOp::Add | BinaryOp::Sub | BinaryOp::Shl | BinaryOp::Shr
    )
}

fn count_wire_uses(module: &RtlModule) -> BTreeMap<String, usize> {
    let mut uses: BTreeMap<String, usize> = BTreeMap::new();
    for (name, w) in &module.wires {
        if w.dir != PortDir::Internal {
            *uses.entry(name.clone()).or_insert(0) += 1;
        }
    }
    let mut bump = |s: &SignalRef| {
        if let Some(w) = s.as_wire() {
            *uses.entry(w.to_string()).or_insert(0) += 1;
        }
    };
    for cell in &module.cells {
        match &cell.kind {
            RtlCellKind::Buf { a }
            | RtlCellKind::Unary { a, .. }
            | RtlCellKind::Slice { a, .. } => {
                bump(a);
            }
            RtlCellKind::Binary { a, b, .. } => {
                bump(a);
                bump(b);
            }
            RtlCellKind::Mux {
                sel,
                a_false,
                b_true,
            } => {
                bump(sel);
                bump(a_false);
                bump(b_true);
            }
            RtlCellKind::Pmux { default, cases } => {
                bump(default);
                for (c, v) in cases {
                    bump(c);
                    bump(v);
                }
            }
            RtlCellKind::Concat { parts } => {
                for p in parts {
                    bump(p);
                }
            }
            RtlCellKind::Dff { en, d, .. } => {
                if let Some(e) = en {
                    bump(e);
                }
                bump(d);
            }
            RtlCellKind::MemRd { addr, .. } => bump(addr),
            RtlCellKind::MemWr { en, addr, data, .. } => {
                bump(en);
                bump(addr);
                bump(data);
            }
        }
    }
    uses
}

/// Share expensive datapath operators (`Mul`, `Add`, `Sub`, `Shl`, `Shr`) across mutually
/// exclusive `Mux` branches:
/// `Mux(sel, op(a1, b1), op(a2, b2))` -> `op(Mux(sel, a1, a2), Mux(sel, b1, b2))`.
pub fn pass_opt_share(module: &mut RtlModule) -> usize {
    let mut shared = 0usize;
    let uses = count_wire_uses(module);
    let driver_idx: BTreeMap<String, usize> = module
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();

    struct SharePlan {
        mux_idx: usize,
        op: BinaryOp,
        sel: SignalRef,
        a1: SignalRef,
        b1: SignalRef,
        a2: SignalRef,
        b2: SignalRef,
        out_width: u16,
    }

    let mut plans = Vec::new();
    for (idx, cell) in module.cells.iter().enumerate() {
        if let RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } = &cell.kind
        {
            let (Some(w1), Some(w2)) = (a_false.as_wire(), b_true.as_wire()) else {
                continue;
            };
            if w1 == w2 {
                continue;
            }
            // Only share when both branch operators are exclusively consumed by this mux
            if uses.get(w1).copied().unwrap_or(0) != 1 || uses.get(w2).copied().unwrap_or(0) != 1 {
                continue;
            }
            let (Some(&i1), Some(&i2)) = (driver_idx.get(w1), driver_idx.get(w2)) else {
                continue;
            };
            let c1 = &module.cells[i1];
            let c2 = &module.cells[i2];
            if c1.out_width != cell.out_width || c2.out_width != cell.out_width {
                continue;
            }
            if let (
                RtlCellKind::Binary {
                    op: op1,
                    a: a1,
                    b: b1,
                },
                RtlCellKind::Binary {
                    op: op2,
                    a: a2,
                    b: b2,
                },
            ) = (&c1.kind, &c2.kind)
            {
                if op1 == op2 && is_shareable_op(*op1) {
                    // For shifts, skip sharing if both shift amounts are zero-cost constants
                    if matches!(op1, BinaryOp::Shl | BinaryOp::Shr)
                        && b1.as_const().is_some()
                        && b2.as_const().is_some()
                    {
                        continue;
                    }
                    // Align commutative operands so identical operands avoid an operand mux
                    let (na1, nb1, na2, nb2) = if op1.is_commutative() && (a1 == b2 || b1 == a2) {
                        (a1.clone(), b1.clone(), b2.clone(), a2.clone())
                    } else {
                        (a1.clone(), b1.clone(), a2.clone(), b2.clone())
                    };
                    plans.push(SharePlan {
                        mux_idx: idx,
                        op: *op1,
                        sel: sel.clone(),
                        a1: na1,
                        b1: nb1,
                        a2: na2,
                        b2: nb2,
                        out_width: cell.out_width,
                    });
                }
            }
        }
    }

    let mut new_cells = Vec::new();
    for plan in plans {
        let a_in = if plan.a1 == plan.a2 {
            plan.a1
        } else {
            let aw = plan.a1.width().max(plan.a2.width()).max(1);
            let wname = module.fresh_wire("share_a", aw);
            let cname = module.fresh_cell_name("share_mux_a");
            new_cells.push(RtlCell {
                name: cname,
                out_wire: wname.clone(),
                out_width: aw,
                kind: RtlCellKind::Mux {
                    sel: plan.sel.clone(),
                    a_false: plan.a1,
                    b_true: plan.a2,
                },
            });
            SignalRef::wire(wname, aw)
        };
        let b_in = if plan.b1 == plan.b2 {
            plan.b1
        } else {
            let bw = plan.b1.width().max(plan.b2.width()).max(1);
            let wname = module.fresh_wire("share_b", bw);
            let cname = module.fresh_cell_name("share_mux_b");
            new_cells.push(RtlCell {
                name: cname,
                out_wire: wname.clone(),
                out_width: bw,
                kind: RtlCellKind::Mux {
                    sel: plan.sel.clone(),
                    a_false: plan.b1,
                    b_true: plan.b2,
                },
            });
            SignalRef::wire(wname, bw)
        };
        module.cells[plan.mux_idx].kind = RtlCellKind::Binary {
            op: plan.op,
            a: a_in,
            b: b_in,
        };
        module.cells[plan.mux_idx].out_width = plan.out_width;
        shared += 1;
    }
    module.cells.extend(new_cells);

    if shared > 0 {
        // Re-order combinational cells topologically after injecting operand muxes & drop dead ops
        pass_dce(module);
    }
    shared
}

// ============================================================================
// 6. Pass 4: Mux-Tree Dead-Branch Pruning & Priority-Encoder Collapse (`opt_muxtree`)
// ============================================================================

/// Prune dead mux branches under enclosing selector truth, remove shadowed/constant `Pmux` arms,
/// and collapse cascaded priority-encoder `Mux` chains into flat `Pmux` cells.
pub fn pass_opt_muxtree(module: &mut RtlModule) -> usize {
    let mut changed = pass_mux_prune(module);

    let driver_idx: BTreeMap<String, usize> = module
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();

    // 1. Nested same-selector dead-branch elimination:
    //    Mux(s, Mux(s, a, _dead), c) -> Mux(s, a, c)
    //    Mux(s, a, Mux(s, _dead, c)) -> Mux(s, a, c)
    let mut mux_rewrites: Vec<(usize, SignalRef, SignalRef)> = Vec::new();
    for (idx, cell) in module.cells.iter().enumerate() {
        if let RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } = &cell.kind
        {
            let mut new_false = a_false.clone();
            let mut new_true = b_true.clone();
            let mut did = false;

            if let Some(fw) = a_false.as_wire() {
                if let Some(&fi) = driver_idx.get(fw) {
                    if let RtlCellKind::Mux {
                        sel: s2,
                        a_false: f2,
                        ..
                    } = &module.cells[fi].kind
                    {
                        if s2 == sel {
                            new_false = f2.clone();
                            did = true;
                        }
                    }
                }
            }
            if let Some(tw) = b_true.as_wire() {
                if let Some(&ti) = driver_idx.get(tw) {
                    if let RtlCellKind::Mux {
                        sel: s2,
                        b_true: t2,
                        ..
                    } = &module.cells[ti].kind
                    {
                        if s2 == sel {
                            new_true = t2.clone();
                            did = true;
                        }
                    }
                }
            }
            if did {
                mux_rewrites.push((idx, new_false, new_true));
            }
        }
    }
    for (idx, nf, nt) in mux_rewrites {
        if let RtlCellKind::Mux {
            a_false, b_true, ..
        } = &mut module.cells[idx].kind
        {
            *a_false = nf;
            *b_true = nt;
            changed += 1;
        }
    }

    // 2. Shadowed & constant-condition pruning in Pmux
    for cell in &mut module.cells {
        if let RtlCellKind::Pmux { default, cases } = &mut cell.kind {
            let mut seen_conds: BTreeSet<SignalRef> = BTreeSet::new();
            let mut filtered = Vec::with_capacity(cases.len());
            let mut modified = false;
            for (c, v) in cases.iter() {
                if let Some((cv, _)) = c.as_const() {
                    modified = true;
                    if cv == 0 {
                        continue;
                    } else {
                        *default = v.clone();
                        break;
                    }
                }
                if !seen_conds.insert(c.clone()) {
                    modified = true;
                    continue;
                }
                filtered.push((c.clone(), v.clone()));
            }
            if modified {
                *cases = filtered;
                changed += 1;
            }
        }
    }

    // 3. Priority-encoder collapse: cascade of >= 3 single-fanout Muxes -> single flat Pmux
    let uses = count_wire_uses(module);
    let driver_idx2: BTreeMap<String, usize> = module
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();
    let mut pmux_collapses = Vec::new();
    for (idx, cell) in module.cells.iter().enumerate() {
        if let RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } = &cell.kind
        {
            let mut cases = vec![(sel.clone(), b_true.clone())];
            let mut cur = a_false.clone();
            let mut visited = BTreeSet::new();
            visited.insert(cell.out_wire.clone());
            while let Some(w) = cur.as_wire() {
                if uses.get(w).copied().unwrap_or(0) != 1 || !visited.insert(w.to_string()) {
                    break;
                }
                let Some(&ci) = driver_idx2.get(w) else {
                    break;
                };
                if module.cells[ci].out_width != cell.out_width {
                    break;
                }
                if let RtlCellKind::Mux {
                    sel: cs,
                    a_false: cf,
                    b_true: ct,
                } = &module.cells[ci].kind
                {
                    cases.push((cs.clone(), ct.clone()));
                    cur = cf.clone();
                } else {
                    break;
                }
            }
            if cases.len() >= 3 {
                pmux_collapses.push((idx, cur, cases));
            }
        }
    }
    for (idx, default, cases) in pmux_collapses {
        module.cells[idx].kind = RtlCellKind::Pmux { default, cases };
        changed += 1;
    }

    if changed > 0 {
        changed += pass_mux_prune(module);
        changed += pass_dce(module);
    }
    changed
}

// ============================================================================
// 7. Pass 5: FSM Extraction, Unreachable-State Analysis & Binary / One-Hot / Gray Recoding
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FsmEncoding {
    Binary,
    OneHot,
    Gray,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsmTransitionEdge {
    pub from_state: u64,
    pub to_state: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvancedFsmInfo {
    pub state_reg: String,
    pub original_width: u16,
    pub reset_state: u64,
    pub declared_states: Vec<u64>,
    pub reachable_states: Vec<u64>,
    pub unreachable_states: Vec<u64>,
    pub transitions: Vec<FsmTransitionEdge>,
    pub recommended_encoding: FsmEncoding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsmRecodeReport {
    pub state_reg: String,
    pub encoding: FsmEncoding,
    pub new_width: u16,
    pub state_code_map: BTreeMap<u64, u64>,
    pub pruned_unreachable_states: Vec<u64>,
}

fn collect_const_targets_in_expr(
    sig: &SignalRef,
    driver_map: &BTreeMap<String, usize>,
    cells: &[RtlCell],
    state_reg: &str,
    visited: &mut BTreeSet<String>,
    out_vals: &mut BTreeSet<u64>,
) {
    match sig {
        SignalRef::Const { value, .. } => {
            out_vals.insert(*value);
        }
        SignalRef::Wire { name, .. } => {
            if name == state_reg || !visited.insert(name.clone()) {
                return;
            }
            if let Some(&idx) = driver_map.get(name) {
                match &cells[idx].kind {
                    RtlCellKind::Buf { a } => collect_const_targets_in_expr(
                        a, driver_map, cells, state_reg, visited, out_vals,
                    ),
                    RtlCellKind::Mux {
                        a_false, b_true, ..
                    } => {
                        collect_const_targets_in_expr(
                            a_false, driver_map, cells, state_reg, visited, out_vals,
                        );
                        collect_const_targets_in_expr(
                            b_true, driver_map, cells, state_reg, visited, out_vals,
                        );
                    }
                    RtlCellKind::Pmux { default, cases } => {
                        collect_const_targets_in_expr(
                            default, driver_map, cells, state_reg, visited, out_vals,
                        );
                        for (_, v) in cases {
                            collect_const_targets_in_expr(
                                v, driver_map, cells, state_reg, visited, out_vals,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn match_state_eq_cond(
    cond: &SignalRef,
    state_reg: &str,
    driver_map: &BTreeMap<String, usize>,
    cells: &[RtlCell],
) -> Option<u64> {
    let w = cond.as_wire()?;
    let &idx = driver_map.get(w)?;
    match &cells[idx].kind {
        RtlCellKind::Binary {
            op: BinaryOp::Eq,
            a,
            b,
        } => {
            if a.as_wire() == Some(state_reg) {
                b.as_const().map(|(v, _)| v)
            } else if b.as_wire() == Some(state_reg) {
                a.as_const().map(|(v, _)| v)
            } else {
                None
            }
        }
        RtlCellKind::Buf { a } => match_state_eq_cond(a, state_reg, driver_map, cells),
        _ => None,
    }
}

fn collect_fsm_transitions(
    sig: &SignalRef,
    state_reg: &str,
    driver_map: &BTreeMap<String, usize>,
    cells: &[RtlCell],
    visited: &mut BTreeSet<String>,
    states: &mut BTreeSet<u64>,
    edges: &mut BTreeSet<(u64, u64)>,
) {
    let Some(w) = sig.as_wire() else {
        return;
    };
    if !visited.insert(w.to_string()) {
        return;
    }
    let Some(&idx) = driver_map.get(w) else {
        return;
    };
    match &cells[idx].kind {
        RtlCellKind::Buf { a } => {
            collect_fsm_transitions(a, state_reg, driver_map, cells, visited, states, edges);
        }
        RtlCellKind::Mux {
            sel,
            a_false,
            b_true,
        } => {
            if let Some(from_st) = match_state_eq_cond(sel, state_reg, driver_map, cells) {
                states.insert(from_st);
                let mut targets = BTreeSet::new();
                collect_const_targets_in_expr(
                    b_true,
                    driver_map,
                    cells,
                    state_reg,
                    &mut BTreeSet::new(),
                    &mut targets,
                );
                for to_st in targets {
                    states.insert(to_st);
                    edges.insert((from_st, to_st));
                }
                collect_fsm_transitions(
                    a_false, state_reg, driver_map, cells, visited, states, edges,
                );
            } else {
                collect_fsm_transitions(
                    a_false, state_reg, driver_map, cells, visited, states, edges,
                );
                collect_fsm_transitions(
                    b_true, state_reg, driver_map, cells, visited, states, edges,
                );
            }
        }
        RtlCellKind::Pmux { default, cases } => {
            for (cond, val) in cases {
                if let Some(from_st) = match_state_eq_cond(cond, state_reg, driver_map, cells) {
                    states.insert(from_st);
                    let mut targets = BTreeSet::new();
                    collect_const_targets_in_expr(
                        val,
                        driver_map,
                        cells,
                        state_reg,
                        &mut BTreeSet::new(),
                        &mut targets,
                    );
                    for to_st in targets {
                        states.insert(to_st);
                        edges.insert((from_st, to_st));
                    }
                }
            }
            collect_fsm_transitions(
                default, state_reg, driver_map, cells, visited, states, edges,
            );
        }
        _ => {}
    }
}

/// Extract finite-state machines with BFS reachability analysis, unreachable-state detection,
/// and recommended encoding selection (`Binary` for <= 4 states, `OneHot` for 5..=16 states).
pub fn extract_advanced_fsms(module: &RtlModule) -> Vec<AdvancedFsmInfo> {
    let driver_map: BTreeMap<String, usize> = module
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();

    let mut out = Vec::new();
    for cell in &module.cells {
        if let RtlCellKind::Dff { rst_val, d, .. } = &cell.kind {
            let mut declared = BTreeSet::new();
            let mut edges = BTreeSet::new();
            declared.insert(*rst_val);
            collect_fsm_transitions(
                d,
                &cell.out_wire,
                &driver_map,
                &module.cells,
                &mut BTreeSet::new(),
                &mut declared,
                &mut edges,
            );
            if edges.is_empty() || declared.len() < 2 {
                continue;
            }

            // BFS from reset_state to partition reachable vs unreachable states
            let mut adj: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
            for &(u, v) in &edges {
                adj.entry(u).or_default().push(v);
            }
            let mut reachable = BTreeSet::new();
            let mut q = VecDeque::new();
            reachable.insert(*rst_val);
            q.push_back(*rst_val);
            while let Some(u) = q.pop_front() {
                if let Some(nbrs) = adj.get(&u) {
                    for &v in nbrs {
                        if reachable.insert(v) {
                            q.push_back(v);
                        }
                    }
                }
            }

            let unreachable: Vec<u64> = declared
                .iter()
                .copied()
                .filter(|s| !reachable.contains(s))
                .collect();
            let reachable_vec: Vec<u64> = reachable.into_iter().collect();
            let recommended = if reachable_vec.len() <= 4 {
                FsmEncoding::Binary
            } else if reachable_vec.len() <= 16 {
                FsmEncoding::OneHot
            } else {
                FsmEncoding::Gray
            };

            out.push(AdvancedFsmInfo {
                state_reg: cell.out_wire.clone(),
                original_width: cell.out_width,
                reset_state: *rst_val,
                declared_states: declared.into_iter().collect(),
                reachable_states: reachable_vec,
                unreachable_states: unreachable,
                transitions: edges
                    .into_iter()
                    .map(|(from_state, to_state)| FsmTransitionEdge {
                        from_state,
                        to_state,
                    })
                    .collect(),
                recommended_encoding: recommended,
            });
        }
    }
    out.sort_by(|a, b| a.state_reg.cmp(&b.state_reg));
    out
}

/// Compute state-code mapping and bit-width for a target `FsmEncoding`.
pub fn build_fsm_encoding_map(
    reachable_states: &[u64],
    encoding: FsmEncoding,
) -> (u16, BTreeMap<u64, u64>) {
    let n = reachable_states.len().max(1);
    let mut map = BTreeMap::new();
    match encoding {
        FsmEncoding::Binary => {
            let bits = if n <= 1 {
                1u16
            } else {
                (usize::BITS - (n - 1).leading_zeros()) as u16
            };
            for (idx, &st) in reachable_states.iter().enumerate() {
                map.insert(st, idx as u64);
            }
            (bits.clamp(1, 64), map)
        }
        FsmEncoding::OneHot => {
            let bits = (n as u16).clamp(1, 64);
            for (idx, &st) in reachable_states.iter().enumerate() {
                map.insert(st, 1u64 << idx.min(63));
            }
            (bits, map)
        }
        FsmEncoding::Gray => {
            let bits = if n <= 1 {
                1u16
            } else {
                (usize::BITS - (n - 1).leading_zeros()) as u16
            };
            for (idx, &st) in reachable_states.iter().enumerate() {
                let g = (idx as u64) ^ ((idx as u64) >> 1);
                map.insert(st, g);
            }
            (bits.clamp(1, 64), map)
        }
    }
}

/// Recode an extracted FSM inside `module` to `Binary`, `OneHot`, or `Gray`, pruning unreachable
/// state branches while preserving 100% external I/O equivalence (inserting an output decoder if
/// the state wire is observed externally).
pub fn recode_fsm_in_module(
    module: &mut RtlModule,
    fsm: &AdvancedFsmInfo,
    encoding: FsmEncoding,
) -> Result<FsmRecodeReport, RtlOptError> {
    if fsm.reachable_states.is_empty() {
        return Err(RtlOptError::new(
            "RTL_FSM_EMPTY",
            format!("FSM '{}' has no reachable states", fsm.state_reg),
        ));
    }
    if encoding == FsmEncoding::OneHot && fsm.reachable_states.len() > 64 {
        return Err(RtlOptError::new(
            "RTL_FSM_WIDTH_OVERFLOW",
            format!(
                "one-hot recoding of FSM '{}' with {} states exceeds 64-bit word limit",
                fsm.state_reg,
                fsm.reachable_states.len()
            ),
        ));
    }

    let (new_w, code_map) = build_fsm_encoding_map(&fsm.reachable_states, encoding);
    let new_rst = code_map[&fsm.reset_state];

    // Check if the state wire is read by anything other than `Eq(state, const)` or the state DFF itself
    // (e.g. direct output port `assign state_o = state;` or arithmetic). If so, keep an encoded internal
    // register `$fsm_enc_<name>` and decode back to `fsm.state_reg` for external consumers!
    let orig_wire = fsm.state_reg.clone();
    let orig_width = fsm.original_width;
    let enc_reg = module.fresh_wire(&format!("fsm_enc_{orig_wire}"), new_w);
    if let Some(w) = module.wires.get_mut(&enc_reg) {
        w.is_reg = true;
    }

    let dff_idx = module
        .cells
        .iter()
        .position(|c| c.out_wire == orig_wire && matches!(c.kind, RtlCellKind::Dff { .. }))
        .ok_or_else(|| {
            RtlOptError::new(
                "RTL_FSM_NO_DFF",
                format!("state register DFF '{}' not found", orig_wire),
            )
        })?;

    // Collect every wire in the next-state cone of `orig_wire` so we rewrite next-state constants
    let driver_map: BTreeMap<String, usize> = module
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();

    let mut next_state_cone: BTreeSet<String> = BTreeSet::new();
    if let RtlCellKind::Dff { d, .. } = &module.cells[dff_idx].kind {
        let mut q = VecDeque::new();
        if let Some(dw) = d.as_wire() {
            q.push_back(dw.to_string());
        }
        while let Some(cur) = q.pop_front() {
            if cur == orig_wire || !next_state_cone.insert(cur.clone()) {
                continue;
            }
            if let Some(&ci) = driver_map.get(&cur) {
                match &module.cells[ci].kind {
                    RtlCellKind::Buf { a } => {
                        if let Some(aw) = a.as_wire() {
                            q.push_back(aw.to_string());
                        }
                    }
                    RtlCellKind::Mux {
                        a_false, b_true, ..
                    } => {
                        if let Some(w) = a_false.as_wire() {
                            q.push_back(w.to_string());
                        }
                        if let Some(w) = b_true.as_wire() {
                            q.push_back(w.to_string());
                        }
                    }
                    RtlCellKind::Pmux { default, cases } => {
                        if let Some(w) = default.as_wire() {
                            q.push_back(w.to_string());
                        }
                        for (_, v) in cases {
                            if let Some(w) = v.as_wire() {
                                q.push_back(w.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Rewrite `Eq(orig_wire, old_state)` and `Neq(orig_wire, old_state)` comparisons to test `enc_reg`
    // (unreachable state equality comparisons become constant 0, letting opt_muxtree prune dead branches!)
    for cell in &mut module.cells {
        if let RtlCellKind::Binary { op, a, b } = &mut cell.kind {
            if matches!(op, BinaryOp::Eq | BinaryOp::Neq) {
                let matched_state = if a.as_wire() == Some(orig_wire.as_str()) {
                    b.as_const().map(|(v, _)| (true, v))
                } else if b.as_wire() == Some(orig_wire.as_str()) {
                    a.as_const().map(|(v, _)| (false, v))
                } else {
                    None
                };
                if let Some((a_is_state, old_st)) = matched_state {
                    if let Some(&new_code) = code_map.get(&old_st) {
                        let enc_ref = SignalRef::wire(&enc_reg, new_w);
                        let const_ref = SignalRef::constant(new_code, new_w);
                        if a_is_state {
                            *a = enc_ref;
                            *b = const_ref;
                        } else {
                            *b = enc_ref;
                            *a = const_ref;
                        }
                    } else {
                        // Unreachable state: `state == unreachable` is statically 0 (`!=` is statically 1)
                        let val = u64::from(*op == BinaryOp::Neq);
                        cell.kind = RtlCellKind::Buf {
                            a: SignalRef::constant(val, 1),
                        };
                    }
                }
            }
        }
    }

    // Rewrite next-state cone wires and constant targets to the new encoded width/codes
    let rewrite_ns_ref = |r: &mut SignalRef| match r {
        SignalRef::Const { value, width } => {
            let mapped = code_map.get(value).copied().unwrap_or(new_rst);
            *value = mapped & width_mask(new_w);
            *width = new_w;
        }
        SignalRef::Wire { name, width } => {
            if name == &orig_wire {
                *name = enc_reg.clone();
                *width = new_w;
            } else if next_state_cone.contains(name) {
                *width = new_w;
            }
        }
    };

    for wname in &next_state_cone {
        if let Some(w) = module.wires.get_mut(wname) {
            w.width = new_w;
        }
    }
    for cell in &mut module.cells {
        if next_state_cone.contains(&cell.out_wire) {
            cell.out_width = new_w;
            match &mut cell.kind {
                RtlCellKind::Buf { a } => rewrite_ns_ref(a),
                RtlCellKind::Mux {
                    a_false, b_true, ..
                } => {
                    rewrite_ns_ref(a_false);
                    rewrite_ns_ref(b_true);
                }
                RtlCellKind::Pmux { default, cases } => {
                    rewrite_ns_ref(default);
                    for (_, v) in cases {
                        rewrite_ns_ref(v);
                    }
                }
                _ => {}
            }
        }
    }

    // Retarget the DFF to drive `enc_reg` with `new_w` and `new_rst`
    {
        let dff = &mut module.cells[dff_idx];
        dff.out_wire = enc_reg.clone();
        dff.out_width = new_w;
        if let RtlCellKind::Dff { rst_val, d, .. } = &mut dff.kind {
            *rst_val = new_rst;
            rewrite_ns_ref(d);
        }
    }

    // Emit combinational decoder driving `orig_wire` from `enc_reg` so any external output/consumer
    // of `orig_wire` sees bit-identical values (DCE removes it automatically if unused!)
    let mut dec_cases = Vec::new();
    let mut dec_cells = Vec::new();
    for (&old_st, &new_code) in &code_map {
        if old_st == fsm.reset_state {
            continue;
        }
        let cmp_w = module.fresh_wire("fsm_dec_eq", 1);
        let cmp_c = module.fresh_cell_name("fsm_dec_cmp");
        dec_cells.push(RtlCell {
            name: cmp_c,
            out_wire: cmp_w.clone(),
            out_width: 1,
            kind: RtlCellKind::Binary {
                op: BinaryOp::Eq,
                a: SignalRef::wire(&enc_reg, new_w),
                b: SignalRef::constant(new_code, new_w),
            },
        });
        dec_cases.push((
            SignalRef::wire(cmp_w, 1),
            SignalRef::constant(old_st, orig_width),
        ));
    }
    let dec_name = module.fresh_cell_name("fsm_dec_pmux");
    dec_cells.push(RtlCell {
        name: dec_name,
        out_wire: orig_wire.clone(),
        out_width: orig_width,
        kind: RtlCellKind::Pmux {
            default: SignalRef::constant(fsm.reset_state, orig_width),
            cases: dec_cases,
        },
    });
    if let Some(w) = module.wires.get_mut(&orig_wire) {
        w.is_reg = false;
    }
    module.cells.extend(dec_cells);

    // Clean up dead unreachable-state branches & unused decoder
    pass_opt_expr(module);
    pass_opt_muxtree(module);

    Ok(FsmRecodeReport {
        state_reg: orig_wire,
        encoding,
        new_width: new_w,
        state_code_map: code_map,
        pruned_unreachable_states: fsm.unreachable_states.clone(),
    })
}

// ============================================================================
// 8. Pass 6: Advanced Memory Inference (1R1W / 2R1W RAM, ROM & Byte-Enable Masks)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPortTopology {
    Rom,
    SinglePort1Rw,
    SimpleDualPort1R1W,
    MultiRead2R1W,
    MultiPortRam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryMappingKind {
    MacroRom,
    MacroSram,
    RegisterArray,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvancedMemoryReport {
    pub name: String,
    pub word_width: u16,
    pub depth: usize,
    pub read_ports: usize,
    pub write_ports: usize,
    pub sync_read_ports: usize,
    pub async_read_ports: usize,
    pub byte_enable_lanes: usize,
    pub topology: MemoryPortTopology,
    pub mapping: MemoryMappingKind,
}

fn peel_buf_kind<'a>(
    mut sig: &'a SignalRef,
    driver_map: &BTreeMap<String, usize>,
    cells: &'a [RtlCell],
) -> Option<&'a RtlCellKind> {
    for _ in 0..16 {
        let w = sig.as_wire()?;
        let &idx = driver_map.get(w)?;
        match &cells[idx].kind {
            RtlCellKind::Buf { a } => sig = a,
            other => return Some(other),
        }
    }
    None
}

fn has_byte_enable_write_pattern(
    data_sig: &SignalRef,
    word_width: u16,
    driver_map: &BTreeMap<String, usize>,
    cells: &[RtlCell],
) -> usize {
    if word_width < 16 || !word_width.is_multiple_of(8) {
        return 0;
    }
    let lanes = usize::from(word_width / 8);
    let Some(kind) = peel_buf_kind(data_sig, driver_map, cells) else {
        return 0;
    };
    match kind {
        // Pattern A: byte-slice concatenation of `lanes` muxes (each selecting old vs new byte)
        RtlCellKind::Concat { parts } if parts.len() == lanes => {
            let all_bytes = parts.iter().all(|p| p.width() == 8);
            if all_bytes {
                lanes
            } else {
                0
            }
        }
        // Pattern B: bit-masked read-modify-write `(old & ~mask) | (new & mask)`
        RtlCellKind::Binary {
            op: BinaryOp::Or,
            a,
            b,
        } => {
            let is_and = |s: &SignalRef| {
                matches!(
                    peel_buf_kind(s, driver_map, cells),
                    Some(RtlCellKind::Binary {
                        op: BinaryOp::And,
                        ..
                    })
                )
            };
            if is_and(a) && is_and(b) {
                lanes
            } else {
                0
            }
        }
        _ => 0,
    }
}
/// Detect synchronous/asynchronous 1R1W & 2R1W RAMs, ROMs (including constant `Pmux` lookup ROMs),
/// byte-enable write masks, and macro vs register-array mapping decisions.
pub fn infer_advanced_memories(module: &RtlModule) -> Vec<AdvancedMemoryReport> {
    let driver_map: BTreeMap<String, usize> = module
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();

    // Track wires that feed directly into a DFF input (registered / synchronous read output)
    let mut dff_fed_wires: BTreeSet<String> = BTreeSet::new();
    for cell in &module.cells {
        if let RtlCellKind::Dff { d, .. } = &cell.kind {
            if let Some(dw) = d.as_wire() {
                dff_fed_wires.insert(dw.to_string());
                if let Some(&di) = driver_map.get(dw) {
                    if let RtlCellKind::Buf { a } = &module.cells[di].kind {
                        if let Some(aw) = a.as_wire() {
                            dff_fed_wires.insert(aw.to_string());
                        }
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    for (name, wire) in &module.wires {
        let Some(depth) = wire.memory_depth else {
            continue;
        };
        let mut read_ports = 0usize;
        let mut write_ports = 0usize;
        let mut sync_reads = 0usize;
        let mut async_reads = 0usize;
        let mut byte_lanes = 0usize;

        for cell in &module.cells {
            match &cell.kind {
                RtlCellKind::MemRd { mem_name, .. } if mem_name == name => {
                    read_ports += 1;
                    if dff_fed_wires.contains(&cell.out_wire) {
                        sync_reads += 1;
                    } else {
                        async_reads += 1;
                    }
                }
                RtlCellKind::MemWr { mem_name, data, .. } if mem_name == name => {
                    write_ports += 1;
                    byte_lanes = byte_lanes.max(has_byte_enable_write_pattern(
                        data,
                        wire.width,
                        &driver_map,
                        &module.cells,
                    ));
                }
                _ => {}
            }
        }

        let topology = match (read_ports, write_ports) {
            (r, 0) if r >= 1 => MemoryPortTopology::Rom,
            (1, 1) => MemoryPortTopology::SimpleDualPort1R1W,
            (2, 1) => MemoryPortTopology::MultiRead2R1W,
            (0, 1) => MemoryPortTopology::SinglePort1Rw,
            _ => MemoryPortTopology::MultiPortRam,
        };

        let total_bits = depth.saturating_mul(usize::from(wire.width));
        let mapping = if topology == MemoryPortTopology::Rom {
            MemoryMappingKind::MacroRom
        } else if depth >= 16 && total_bits >= 256 && sync_reads > 0 {
            MemoryMappingKind::MacroSram
        } else {
            MemoryMappingKind::RegisterArray
        };

        out.push(AdvancedMemoryReport {
            name: name.clone(),
            word_width: wire.width,
            depth,
            read_ports,
            write_ports,
            sync_read_ports: sync_reads,
            async_read_ports: async_reads,
            byte_enable_lanes: byte_lanes,
            topology,
            mapping,
        });
    }

    // Also detect combinational constant-table ROMs:
    // (a) flat `Pmux` with >= 4 constant cases and constant default, and
    // (b) uncollapsed root `Mux` cascades with >= 4 constant arms and constant default.
    let is_const_sig = |sig: &SignalRef| -> bool {
        if sig.as_const().is_some() {
            return true;
        }
        let mut cur = sig;
        for _ in 0..8 {
            let Some(w) = cur.as_wire() else {
                return true;
            };
            let Some(&ci) = driver_map.get(w) else {
                return false;
            };
            if let RtlCellKind::Buf { a } = &module.cells[ci].kind {
                cur = a;
            } else {
                return false;
            }
        }
        false
    };

    let mut inner_mux_wires: BTreeSet<String> = BTreeSet::new();
    for cell in &module.cells {
        if let RtlCellKind::Mux { a_false, .. } = &cell.kind {
            if let Some(fw) = a_false.as_wire() {
                inner_mux_wires.insert(fw.to_string());
            }
        }
    }

    for cell in &module.cells {
        match &cell.kind {
            RtlCellKind::Pmux { default, cases } => {
                if cases.len() >= 4
                    && is_const_sig(default)
                    && cases.iter().all(|(_, v)| is_const_sig(v))
                {
                    let is_sync = dff_fed_wires.contains(&cell.out_wire);
                    out.push(AdvancedMemoryReport {
                        name: format!("rom_{}", cell.out_wire),
                        word_width: cell.out_width,
                        depth: cases.len() + 1,
                        read_ports: 1,
                        write_ports: 0,
                        sync_read_ports: usize::from(is_sync),
                        async_read_ports: usize::from(!is_sync),
                        byte_enable_lanes: 0,
                        topology: MemoryPortTopology::Rom,
                        mapping: MemoryMappingKind::MacroRom,
                    });
                }
            }
            RtlCellKind::Mux { .. } if !inner_mux_wires.contains(&cell.out_wire) => {
                let mut cur_wire = Some(cell.out_wire.as_str());
                let mut arms = 0usize;
                let mut visited = BTreeSet::new();
                let mut all_const_arms = true;
                let mut default_is_const = false;
                while let Some(w) = cur_wire {
                    if !visited.insert(w.to_string()) {
                        all_const_arms = false;
                        break;
                    }
                    let Some(&ci) = driver_map.get(w) else {
                        all_const_arms = false;
                        break;
                    };
                    if let RtlCellKind::Mux {
                        a_false, b_true, ..
                    } = &module.cells[ci].kind
                    {
                        if !is_const_sig(b_true) {
                            all_const_arms = false;
                            break;
                        }
                        arms += 1;
                        if is_const_sig(a_false) {
                            default_is_const = true;
                            cur_wire = None;
                        } else if let Some(next_w) = a_false.as_wire() {
                            if driver_map.get(next_w).is_some_and(|&ni| {
                                matches!(module.cells[ni].kind, RtlCellKind::Mux { .. })
                            }) {
                                cur_wire = Some(next_w);
                            } else {
                                all_const_arms = false;
                                break;
                            }
                        } else {
                            all_const_arms = false;
                            break;
                        }
                    } else {
                        all_const_arms = false;
                        break;
                    }
                }
                if all_const_arms && default_is_const && arms >= 4 {
                    let is_sync = dff_fed_wires.contains(&cell.out_wire);
                    out.push(AdvancedMemoryReport {
                        name: format!("rom_{}", cell.out_wire),
                        word_width: cell.out_width,
                        depth: arms + 1,
                        read_ports: 1,
                        write_ports: 0,
                        sync_read_ports: usize::from(is_sync),
                        async_read_ports: usize::from(!is_sync),
                        byte_enable_lanes: 0,
                        topology: MemoryPortTopology::Rom,
                        mapping: MemoryMappingKind::MacroRom,
                    });
                }
            }
            _ => {}
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

// ============================================================================
// 9. Unified V3-034 Optimization Pipeline & Report
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlOptPipelineConfig {
    pub enable_resource_sharing: bool,
    pub recode_fsms: Option<FsmEncoding>,
    pub max_fixpoint_iters: usize,
}

impl Default for RtlOptPipelineConfig {
    fn default() -> Self {
        Self {
            enable_resource_sharing: true,
            recode_fsms: None,
            max_fixpoint_iters: 8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtlOptPipelineReport {
    pub module_name: String,
    pub cells_before: usize,
    pub cells_after: usize,
    pub wires_before: usize,
    pub wires_after: usize,
    pub area_before_ge: usize,
    pub area_after_ge: usize,
    pub area_reduction_pct: f64,
    pub dffe_enables_folded: usize,
    pub opt_expr_changes: usize,
    pub opt_merge_changes: usize,
    pub opt_share_changes: usize,
    pub opt_muxtree_changes: usize,
    pub fixpoint_iterations: usize,
    pub flip_flops: Vec<ClassifiedFlipFlop>,
    pub fsms: Vec<AdvancedFsmInfo>,
    pub fsm_recodings: Vec<FsmRecodeReport>,
    pub memories: Vec<AdvancedMemoryReport>,
    pub legacy_stats: crate::rtl_ir::RtlOptStats,
}

/// Run the complete TODO V3-034 word-level RTL optimization & analysis pipeline fail-closed.
pub fn run_rtl_opt_pipeline(
    module: &mut RtlModule,
    cfg: &RtlOptPipelineConfig,
) -> Result<RtlOptPipelineReport, RtlOptError> {
    detect_async_set_reset_conflicts(module)?;
    lower_processes_marking_latches(module)?;
    validate_rtl_netlist(module)?;

    let cells_before = module.cells.len();
    let wires_before = module.wires.len();
    let area_before_ge = estimate_rtl_gate_area(module);

    let (dffe_enables_folded, _) = pass_proc_dffe_and_classify(module)?;

    let mut opt_expr_changes = 0usize;
    let mut opt_merge_changes = 0usize;
    let mut opt_share_changes = 0usize;
    let mut opt_muxtree_changes = 0usize;
    let mut fixpoint_iterations = 0usize;
    let mut legacy_stats = crate::rtl_ir::RtlOptStats {
        cells_before,
        ..crate::rtl_ir::RtlOptStats::default()
    };

    for _ in 0..cfg.max_fixpoint_iters.max(1) {
        fixpoint_iterations += 1;
        legacy_stats.iterations = fixpoint_iterations;

        let cf = pass_const_fold(module);
        let alg = pass_algebraic_simplify(module);
        let c_expr = pass_opt_expr(module);
        let c_mux = pass_opt_muxtree(module);
        let c_merge = pass_opt_merge(module);
        let c_share = if cfg.enable_resource_sharing {
            pass_opt_share(module)
        } else {
            0
        };
        let dce = pass_dce(module);
        let dead_w = prune_dead_wires(module);

        legacy_stats.constants_folded += cf;
        legacy_stats.algebraic_simplifications += alg;
        legacy_stats.muxes_pruned += c_mux;
        legacy_stats.cse_eliminations += c_merge;
        legacy_stats.dead_cells_removed += dce;

        opt_expr_changes += cf + alg + c_expr + dce + dead_w;
        opt_muxtree_changes += c_mux;
        opt_merge_changes += c_merge;
        opt_share_changes += c_share;

        if cf + alg + c_expr + c_mux + c_merge + c_share + dce + dead_w == 0 {
            break;
        }
    }

    let fsms = extract_advanced_fsms(module);
    let mut fsm_recodings = Vec::new();
    if let Some(target_enc) = cfg.recode_fsms {
        for fsm in &fsms {
            let rec = recode_fsm_in_module(module, fsm, target_enc)?;
            fsm_recodings.push(rec);
        }
        let post_expr = pass_opt_expr(module);
        let post_mux = pass_opt_muxtree(module);
        let post_merge = pass_opt_merge(module);
        let post_dce = pass_dce(module);
        opt_expr_changes += post_expr + post_dce;
        opt_muxtree_changes += post_mux;
        opt_merge_changes += post_merge;
        legacy_stats.muxes_pruned += post_mux;
        legacy_stats.cse_eliminations += post_merge;
        legacy_stats.dead_cells_removed += post_dce;
    }

    // Re-validate netlist post-optimization and topologically order combinational cells
    validate_rtl_netlist(module)?;
    topological_sort_comb_cells(module)?;

    let (_, flip_flops) = pass_proc_dffe_and_classify(module)?;
    let memories = infer_advanced_memories(module);
    let cells_after = module.cells.len();
    let wires_after = module.wires.len();
    legacy_stats.cells_after = cells_after;
    let area_after_ge = estimate_rtl_gate_area(module);
    let area_reduction_pct = if area_before_ge == 0 {
        0.0
    } else {
        100.0 * (area_before_ge as f64 - area_after_ge as f64) / (area_before_ge as f64)
    };

    Ok(RtlOptPipelineReport {
        module_name: module.name.clone(),
        cells_before,
        cells_after,
        wires_before,
        wires_after,
        area_before_ge,
        area_after_ge,
        area_reduction_pct,
        dffe_enables_folded,
        opt_expr_changes,
        opt_merge_changes,
        opt_share_changes,
        opt_muxtree_changes,
        fixpoint_iterations,
        flip_flops,
        fsms,
        fsm_recodings,
        memories,
        legacy_stats,
    })
}
/// Ensure a module's combinational cells are topologically ordered so simulation & downstream
/// techmappers always evaluate producers before consumers after structural transforms like `opt_share`.
pub fn topological_sort_comb_cells(module: &mut RtlModule) -> Result<(), RtlOptError> {
    detect_combinational_loops(module)?;
    let mut comb_cells = Vec::new();
    let mut seq_cells = Vec::new();
    for c in module.cells.drain(..) {
        if is_latch_cell(&c)
            || matches!(c.kind, RtlCellKind::Dff { .. } | RtlCellKind::MemWr { .. })
        {
            seq_cells.push(c);
        } else {
            comb_cells.push(c);
        }
    }

    let wire_to_idx: BTreeMap<String, usize> = comb_cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.out_wire.is_empty())
        .map(|(i, c)| (c.out_wire.clone(), i))
        .collect();

    let n = comb_cells.len();
    let mut indeg = vec![0usize; n];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, c) in comb_cells.iter().enumerate() {
        let mut deps = Vec::new();
        collect_comb_inputs(&c.kind, &mut deps);
        let mut unique_p = BTreeSet::new();
        for d in deps {
            if let Some(&p) = wire_to_idx.get(&d) {
                if p != i && unique_p.insert(p) {
                    dependents[p].push(i);
                    indeg[i] += 1;
                }
            }
        }
    }

    let mut ready = BTreeSet::new();
    for (i, &deg) in indeg.iter().enumerate() {
        if deg == 0 {
            ready.insert(i);
        }
    }

    let mut ordered_idx = Vec::with_capacity(n);
    while let Some(u) = ready.pop_first() {
        ordered_idx.push(u);
        for &v in &dependents[u] {
            indeg[v] -= 1;
            if indeg[v] == 0 {
                ready.insert(v);
            }
        }
    }

    let mut slots: Vec<Option<RtlCell>> = comb_cells.into_iter().map(Some).collect();
    for i in ordered_idx {
        if let Some(c) = slots[i].take() {
            module.cells.push(c);
        }
    }
    for c in slots.into_iter().flatten() {
        module.cells.push(c);
    }
    module.cells.extend(seq_cells);
    Ok(())
}
