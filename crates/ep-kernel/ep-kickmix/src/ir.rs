use serde::{Deserialize, Serialize};

/// Exact 128-bit fixed-point turns: 2^127 = 0.5 turn (pi rad, Z gate).
pub const HALF_TURN_Q128: u128 = 1u128 << 127;
pub const QUARTER_TURN_Q128: u128 = 1u128 << 126;
pub const EIGHTH_TURN_Q128: u128 = 1u128 << 125;
const TWO_POW_64: f64 = 18_446_744_073_709_551_616.0;

#[inline]
pub fn turns_to_q128(turns: f64) -> u128 {
    if !turns.is_finite() {
        return 0;
    }
    let t = turns.rem_euclid(1.0);
    let scaled = t * TWO_POW_64;
    let hi_f = scaled.floor();
    let hi = (hi_f as u64) as u128;
    let rem = scaled - hi_f;
    let lo = (rem * TWO_POW_64).round().clamp(0.0, (u64::MAX) as f64) as u64 as u128;
    (hi << 64) | lo
}

#[inline]
pub fn q128_to_turns(q: u128) -> f64 {
    let hi = (q >> 64) as f64;
    let lo = (q as u64) as f64;
    (hi + lo / TWO_POW_64) / TWO_POW_64
}

#[inline]
pub fn phase_distance_turns(actual: u128, expected: u128) -> f64 {
    let diff = actual.wrapping_sub(expected);
    let shortest = diff.min(0u128.wrapping_sub(diff));
    q128_to_turns(shortest)
}

/// Mixed-fallback synthesis T-gate count for an arbitrary Z_POW rotation at error epsilon.
/// Formula from arXiv:2610.23832: 0.56 * log2(1 / eps) + 5.3.
#[inline]
pub fn z_pow_t_cost(phase_q128: u128, synthesis_eps: f64) -> f64 {
    if phase_q128 == 0
        || phase_q128 == HALF_TURN_Q128
        || phase_q128 == QUARTER_TURN_Q128
        || phase_q128 == (3u128 << 126)
    {
        return 0.0;
    }
    // Exact odd multiples of 1/8 turn are T / T^dag / ZT / ZT^dag (1 T-gate).
    let low_mask = EIGHTH_TURN_Q128 - 1;
    if (phase_q128 & low_mask) == 0 {
        return 1.0;
    }
    let eps = synthesis_eps.clamp(1e-18, 0.25);
    0.56 * (1.0 / eps).log2() + 5.3
}

/// Complete kickmix instruction set across all 4 classes + profiling scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    // 1. Reversible classical logic
    X(u32),
    Cx(u32, u32),
    Ccx(u32, u32, u32),
    Swap(u32, u32),
    // 2. Diagonal phase gates
    Z(u32),
    Cz(u32, u32),
    Ccz(u32, u32, u32),
    ZPow { target: u32, phase_q128: u128 },
    Neg,
    // 3. Measurement-based uncomputation & ancilla reset
    Hmr { target: u32, bit: u32 },
    Reset(u32),
    // 4. Classical bit ops & block-scoped conditional execution
    BitStore0(u32),
    BitStore1(u32),
    BitInvert(u32),
    IfPush { bit: u32, expected: bool },
    IfPop,
    // Hierarchical profiling annotations (zero simulation cost)
    ScopeBegin(u32),
    ScopeEnd,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Circuit {
    pub num_qubits: u32,
    pub num_cbits: u32,
    pub scope_names: Vec<String>,
    pub ops: Vec<Op>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CircuitStats {
    pub num_qubits: u32,
    pub num_cbits: u32,
    pub total_ops: usize,
    pub ccx_count: u64,
    pub ccz_count: u64,
    pub toffoli_count: u64,
    pub t_gate_count: u64,
    pub arbitrary_z_pow_count: u64,
    pub synthesized_t_gates: f64,
    pub toffoli_equivalent: f64,
    pub hmr_count: u64,
    pub reset_count: u64,
    pub clifford_count: u64,
    pub reaction_depth: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlameNode {
    pub name: String,
    pub self_toffoli_eq: f64,
    pub total_toffoli_eq: f64,
    pub self_ops: u64,
    pub total_ops: u64,
    pub children: Vec<FlameNode>,
}

impl Circuit {
    pub fn validate(&self) -> Result<(), String> {
        let mut if_depth: i32 = 0;
        let mut scope_depth: i32 = 0;
        let check_q = |q: u32| -> Result<(), String> {
            if q >= self.num_qubits {
                return Err(format!(
                    "Qubit index {q} out of range (num_qubits={})",
                    self.num_qubits
                ));
            }
            Ok(())
        };
        let check_b = |b: u32| -> Result<(), String> {
            if b >= self.num_cbits {
                return Err(format!(
                    "Classical bit index {b} out of range (num_cbits={})",
                    self.num_cbits
                ));
            }
            Ok(())
        };

        for (idx, op) in self.ops.iter().enumerate() {
            match *op {
                Op::X(q) | Op::Z(q) | Op::Reset(q) | Op::ZPow { target: q, .. } => check_q(q)?,
                Op::Cx(a, b) | Op::Cz(a, b) | Op::Swap(a, b) => {
                    check_q(a)?;
                    check_q(b)?;
                    if a == b {
                        return Err(format!(
                            "Op #{idx}: duplicate qubit index {a} in 2-qubit gate"
                        ));
                    }
                }
                Op::Ccx(a, b, c) | Op::Ccz(a, b, c) => {
                    check_q(a)?;
                    check_q(b)?;
                    check_q(c)?;
                    if a == b || b == c || a == c {
                        return Err(format!(
                            "Op #{idx}: duplicate qubit indices ({a},{b},{c}) in 3-qubit gate"
                        ));
                    }
                }
                Op::Hmr { target, bit } => {
                    check_q(target)?;
                    check_b(bit)?;
                }
                Op::BitStore0(b) | Op::BitStore1(b) | Op::BitInvert(b) => check_b(b)?,
                Op::IfPush { bit, .. } => {
                    check_b(bit)?;
                    if_depth += 1;
                }
                Op::IfPop => {
                    if_depth -= 1;
                    if if_depth < 0 {
                        return Err(format!("Op #{idx}: unmatched IfPop"));
                    }
                }
                Op::ScopeBegin(sid) => {
                    if (sid as usize) >= self.scope_names.len() {
                        return Err(format!("Op #{idx}: invalid scope id {sid}"));
                    }
                    scope_depth += 1;
                }
                Op::ScopeEnd => {
                    scope_depth -= 1;
                    if scope_depth < 0 {
                        return Err(format!("Op #{idx}: unmatched ScopeEnd"));
                    }
                }
                Op::Neg => {}
            }
        }
        if if_depth != 0 {
            return Err(format!("Unclosed IF blocks remaining: {if_depth}"));
        }
        if scope_depth != 0 {
            return Err(format!("Unclosed SCOPE blocks remaining: {scope_depth}"));
        }
        Ok(())
    }

    /// Computes exact gate counts, Toffoli-equivalent cost, and streaming reaction depth.
    pub fn stats(&self, z_pow_eps: f64) -> CircuitStats {
        let mut ccx_count = 0u64;
        let mut ccz_count = 0u64;
        let mut t_gate_count = 0u64;
        let mut arbitrary_z_pow_count = 0u64;
        let mut synthesized_t_gates = 0.0f64;
        let mut hmr_count = 0u64;
        let mut reset_count = 0u64;
        let mut clifford_count = 0u64;

        // Streaming reaction_depth tracker: tracks classical-feedback causal depth across HMR -> IF -> gate -> HMR.
        let mut q_depth = vec![0u64; self.num_qubits as usize];
        let mut b_depth = vec![0u64; self.num_cbits as usize];
        let mut cond_depths: Vec<u64> = Vec::new();
        let mut active_cond_depth = 0u64;
        let mut max_reaction_depth = 0u64;

        for &op in &self.ops {
            match op {
                Op::X(q) | Op::Z(q) => {
                    clifford_count += 1;
                    q_depth[q as usize] = q_depth[q as usize].max(active_cond_depth);
                }
                Op::Cx(a, b) | Op::Cz(a, b) | Op::Swap(a, b) => {
                    clifford_count += 1;
                    let d = q_depth[a as usize]
                        .max(q_depth[b as usize])
                        .max(active_cond_depth);
                    q_depth[a as usize] = d;
                    q_depth[b as usize] = d;
                }
                Op::Ccx(a, b, c) => {
                    ccx_count += 1;
                    let d = q_depth[a as usize]
                        .max(q_depth[b as usize])
                        .max(q_depth[c as usize])
                        .max(active_cond_depth);
                    q_depth[a as usize] = d;
                    q_depth[b as usize] = d;
                    q_depth[c as usize] = d;
                }
                Op::Ccz(a, b, c) => {
                    ccz_count += 1;
                    let d = q_depth[a as usize]
                        .max(q_depth[b as usize])
                        .max(q_depth[c as usize])
                        .max(active_cond_depth);
                    q_depth[a as usize] = d;
                    q_depth[b as usize] = d;
                    q_depth[c as usize] = d;
                }
                Op::ZPow { target, phase_q128 } => {
                    let t_cost = z_pow_t_cost(phase_q128, z_pow_eps);
                    if t_cost == 0.0 {
                        clifford_count += 1;
                    } else if (t_cost - 1.0).abs() < 1e-12 {
                        t_gate_count += 1;
                    } else {
                        arbitrary_z_pow_count += 1;
                        synthesized_t_gates += t_cost;
                    }
                    q_depth[target as usize] = q_depth[target as usize].max(active_cond_depth);
                }
                Op::Neg => {
                    clifford_count += 1;
                }
                Op::Hmr { target, bit } => {
                    hmr_count += 1;
                    let d = q_depth[target as usize].max(active_cond_depth) + 1;
                    b_depth[bit as usize] = d;
                    q_depth[target as usize] = 0;
                    if d > max_reaction_depth {
                        max_reaction_depth = d;
                    }
                }
                Op::Reset(q) => {
                    reset_count += 1;
                    q_depth[q as usize] = 0;
                }
                Op::BitStore0(b) | Op::BitStore1(b) => {
                    b_depth[b as usize] = active_cond_depth;
                }
                Op::BitInvert(b) => {
                    b_depth[b as usize] = b_depth[b as usize].max(active_cond_depth);
                }
                Op::IfPush { bit, .. } => {
                    cond_depths.push(active_cond_depth);
                    active_cond_depth = active_cond_depth.max(b_depth[bit as usize]);
                }
                Op::IfPop => {
                    active_cond_depth = cond_depths.pop().unwrap_or(0);
                }
                Op::ScopeBegin(_) | Op::ScopeEnd => {}
            }
        }

        let toffoli_count = ccx_count + ccz_count;
        let toffoli_equivalent =
            (toffoli_count as f64) + ((t_gate_count as f64) + synthesized_t_gates) * 0.25;

        CircuitStats {
            num_qubits: self.num_qubits,
            num_cbits: self.num_cbits,
            total_ops: self.ops.len(),
            ccx_count,
            ccz_count,
            toffoli_count,
            t_gate_count,
            arbitrary_z_pow_count,
            synthesized_t_gates,
            toffoli_equivalent,
            hmr_count,
            reset_count,
            clifford_count,
            reaction_depth: max_reaction_depth,
        }
    }

    /// Builds a hierarchical Toffoli-equivalent flame chart across nested scopes.
    pub fn flame_chart(&self, z_pow_eps: f64) -> FlameNode {
        let mut stack: Vec<FlameNode> = vec![FlameNode {
            name: "root".to_string(),
            self_toffoli_eq: 0.0,
            total_toffoli_eq: 0.0,
            self_ops: 0,
            total_ops: 0,
            children: Vec::new(),
        }];

        for &op in &self.ops {
            match op {
                Op::ScopeBegin(sid) => {
                    let name = self
                        .scope_names
                        .get(sid as usize)
                        .cloned()
                        .unwrap_or_else(|| format!("scope_{sid}"));
                    stack.push(FlameNode {
                        name,
                        self_toffoli_eq: 0.0,
                        total_toffoli_eq: 0.0,
                        self_ops: 0,
                        total_ops: 0,
                        children: Vec::new(),
                    });
                }
                Op::ScopeEnd => {
                    if stack.len() > 1 {
                        if let Some(child) = stack.pop() {
                            if let Some(parent) = stack.last_mut() {
                                parent.total_toffoli_eq += child.total_toffoli_eq;
                                parent.total_ops += child.total_ops;
                                parent.children.push(child);
                            }
                        }
                    }
                }
                other => {
                    let teq = match other {
                        Op::Ccx(_, _, _) | Op::Ccz(_, _, _) => 1.0,
                        Op::ZPow { phase_q128, .. } => z_pow_t_cost(phase_q128, z_pow_eps) * 0.25,
                        _ => 0.0,
                    };
                    if let Some(top) = stack.last_mut() {
                        top.self_toffoli_eq += teq;
                        top.total_toffoli_eq += teq;
                        top.self_ops += 1;
                        top.total_ops += 1;
                    }
                }
            }
        }

        while stack.len() > 1 {
            if let Some(child) = stack.pop() {
                if let Some(parent) = stack.last_mut() {
                    parent.total_toffoli_eq += child.total_toffoli_eq;
                    parent.total_ops += child.total_ops;
                    parent.children.push(child);
                }
            }
        }
        stack.remove(0)
    }
}

/// Dynamic workspace allocator and builder with qubit-budget enforcement and classical downgrading.
pub struct CircuitBuilder {
    num_qubits: u32,
    num_cbits: u32,
    max_qubits: Option<u32>,
    free_qubits: Vec<u32>,
    free_cbits: Vec<u32>,
    scope_names: Vec<String>,
    ops: Vec<Op>,
    const_bit_state: Vec<Option<bool>>,
    dead_branch_depth: u32,
}

impl CircuitBuilder {
    pub fn new(max_qubits: Option<u32>) -> Self {
        Self {
            num_qubits: 0,
            num_cbits: 0,
            max_qubits,
            free_qubits: Vec::new(),
            free_cbits: Vec::new(),
            scope_names: Vec::new(),
            ops: Vec::new(),
            const_bit_state: Vec::new(),
            dead_branch_depth: 0,
        }
    }

    pub fn alloc_qubit(&mut self) -> Result<u32, String> {
        if let Some(q) = self.free_qubits.pop() {
            return Ok(q);
        }
        if let Some(limit) = self.max_qubits {
            if self.num_qubits >= limit {
                return Err(format!(
                    "Qubit budget exceeded: cannot allocate beyond {limit} logical qubits"
                ));
            }
        }
        let q = self.num_qubits;
        self.num_qubits += 1;
        Ok(q)
    }

    pub fn alloc_reg(&mut self, width: usize) -> Result<Vec<u32>, String> {
        let mut reg = Vec::with_capacity(width);
        for _ in 0..width {
            reg.push(self.alloc_qubit()?);
        }
        Ok(reg)
    }

    /// Releases a clean ancilla qubit back to the free pool after emitting Reset (fail-closed verified).
    pub fn free_qubit(&mut self, q: u32) {
        self.emit(Op::Reset(q));
        self.free_qubits.push(q);
    }

    /// Releases a qubit already reset by HMR without emitting a redundant Reset.
    pub fn free_already_reset_qubit(&mut self, q: u32) {
        self.free_qubits.push(q);
    }

    pub fn alloc_cbit(&mut self) -> u32 {
        if let Some(b) = self.free_cbits.pop() {
            self.const_bit_state[b as usize] = Some(false);
            return b;
        }
        let b = self.num_cbits;
        self.num_cbits += 1;
        self.const_bit_state.push(Some(false));
        b
    }

    pub fn free_cbit(&mut self, b: u32) {
        self.emit(Op::BitStore0(b));
        self.free_cbits.push(b);
    }

    #[inline]
    pub fn emit(&mut self, op: Op) {
        if self.dead_branch_depth > 0 {
            return;
        }
        match op {
            Op::BitStore0(b) => {
                if let Some(slot) = self.const_bit_state.get_mut(b as usize) {
                    *slot = Some(false);
                }
            }
            Op::BitStore1(b) => {
                if let Some(slot) = self.const_bit_state.get_mut(b as usize) {
                    *slot = Some(true);
                }
            }
            Op::BitInvert(b) => {
                if let Some(slot) = self.const_bit_state.get_mut(b as usize) {
                    *slot = slot.map(|v| !v);
                }
            }
            Op::Hmr { bit, .. } => {
                if let Some(slot) = self.const_bit_state.get_mut(bit as usize) {
                    *slot = None;
                }
            }
            _ => {}
        }
        self.ops.push(op);
    }

    pub fn x(&mut self, q: u32) {
        self.emit(Op::X(q));
    }
    pub fn cx(&mut self, c: u32, t: u32) {
        self.emit(Op::Cx(c, t));
    }
    pub fn ccx(&mut self, c0: u32, c1: u32, t: u32) {
        self.emit(Op::Ccx(c0, c1, t));
    }
    pub fn swap(&mut self, a: u32, b: u32) {
        self.emit(Op::Swap(a, b));
    }
    pub fn z(&mut self, q: u32) {
        self.emit(Op::Z(q));
    }
    pub fn cz(&mut self, c: u32, t: u32) {
        self.emit(Op::Cz(c, t));
    }
    pub fn ccz(&mut self, c0: u32, c1: u32, t: u32) {
        self.emit(Op::Ccz(c0, c1, t));
    }
    pub fn z_pow_turns(&mut self, target: u32, turns: f64) {
        let phase_q128 = turns_to_q128(turns);
        if phase_q128 != 0 {
            self.emit(Op::ZPow { target, phase_q128 });
        }
    }
    pub fn neg(&mut self) {
        self.emit(Op::Neg);
    }
    pub fn hmr(&mut self, target: u32, bit: u32) {
        self.emit(Op::Hmr { target, bit });
    }

    /// Gidney logical-AND computation (1 Toffoli).
    pub fn logical_and(&mut self, a: u32, b: u32, target: u32) {
        self.ccx(a, b, target);
    }

    /// Gidney measurement-based uncomputation of `target = a AND b` (0 Toffolis!).
    pub fn uncompute_logical_and(&mut self, a: u32, b: u32, target: u32) {
        let m = self.alloc_cbit();
        self.hmr(target, m);
        self.with_if(m, true, |builder| {
            builder.cz(a, b);
        });
        self.free_cbit(m);
    }

    /// Block-scoped classical conditional with automatic compile-time constant folding.
    pub fn with_if<F: FnOnce(&mut Self)>(&mut self, bit: u32, expected: bool, f: F) {
        if self.dead_branch_depth > 0 {
            return;
        }
        if let Some(Some(known)) = self.const_bit_state.get(bit as usize) {
            if *known == expected {
                f(self);
            } else {
                self.dead_branch_depth += 1;
                f(self);
                self.dead_branch_depth -= 1;
            }
            return;
        }
        self.ops.push(Op::IfPush { bit, expected });
        f(self);
        self.ops.push(Op::IfPop);
    }

    /// Hierarchical profiling scope for flame-chart generation (returns closure result `R`).
    pub fn with_scope<R, F: FnOnce(&mut Self) -> R>(&mut self, name: &str, f: F) -> R {
        let sid = if let Some(pos) = self.scope_names.iter().position(|s| s == name) {
            pos as u32
        } else {
            let id = self.scope_names.len() as u32;
            self.scope_names.push(name.to_string());
            id
        };
        self.emit(Op::ScopeBegin(sid));
        let res = f(self);
        self.emit(Op::ScopeEnd);
        res
    }

    pub fn build(self) -> Result<Circuit, String> {
        let circuit = Circuit {
            num_qubits: self.num_qubits,
            num_cbits: self.num_cbits,
            scope_names: self.scope_names,
            ops: self.ops,
        };
        circuit.validate()?;
        Ok(circuit)
    }
}
