//! TODO V2-5.1 — Rust `DAGCircuit` IR & Hardware-Aware Quantum Transpiler.
//!
//! Composable transpiler passes:
//! - VF2 exact subgraph isomorphism layout mapping
//! - SABRE bidirectional layout refinement & lookahead SWAP routing
//! - KAK 2-qubit Cartan unitary decomposition (0/1/2/3-CX optimal synthesis)
//! - 1-qubit ZYZ Euler gate consolidation & identity elimination
//! - ASAP / ALAP hardware duration scheduling
//! - Dynamical decoupling (`XY4`, `XX`) insertion in idle gaps
//! - Sparse Pauli-Lindblad local noise channel modeling

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};
use std::ops::{Add, Mul, Sub};

// ---------------------------------------------------------------------------
// Compact Complex Arithmetic & 2x2 / 4x4 Matrix Helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Cpx {
    pub re: f64,
    pub im: f64,
}

impl Cpx {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };
    pub const ONE: Self = Self { re: 1.0, im: 0.0 };
    pub const I: Self = Self { re: 0.0, im: 1.0 };

    #[inline]
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    #[inline]
    pub fn from_polar(r: f64, theta: f64) -> Self {
        Self {
            re: r * theta.cos(),
            im: r * theta.sin(),
        }
    }

    #[inline]
    pub fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }

    #[inline]
    pub fn norm_sq(self) -> f64 {
        self.re * self.re + self.im * self.im
    }

    #[inline]
    pub fn norm(self) -> f64 {
        self.norm_sq().sqrt()
    }

    #[inline]
    pub fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }

    #[inline]
    pub fn scale(self, s: f64) -> Self {
        Self::new(self.re * s, self.im * s)
    }
}

impl Add for Cpx {
    type Output = Self;

    #[inline]
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
}

impl Sub for Cpx {
    type Output = Self;

    #[inline]
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
}

impl Mul for Cpx {
    type Output = Self;

    #[inline]
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

pub type Mat2x2 = [[Cpx; 2]; 2];
pub type Mat4x4 = [[Cpx; 4]; 4];

fn mat2_id() -> Mat2x2 {
    [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::ONE]]
}

pub fn mat2_mul(a: &Mat2x2, b: &Mat2x2) -> Mat2x2 {
    let mut out = [[Cpx::ZERO; 2]; 2];
    for i in 0..2 {
        for j in 0..2 {
            out[i][j] = a[i][0].mul(b[0][j]).add(a[i][1].mul(b[1][j]));
        }
    }
    out
}

fn mat2_rx(theta: f64) -> Mat2x2 {
    let c = (theta * 0.5).cos();
    let s = (theta * 0.5).sin();
    [
        [Cpx::new(c, 0.0), Cpx::new(0.0, -s)],
        [Cpx::new(0.0, -s), Cpx::new(c, 0.0)],
    ]
}

fn mat2_ry(theta: f64) -> Mat2x2 {
    let c = (theta * 0.5).cos();
    let s = (theta * 0.5).sin();
    [
        [Cpx::new(c, 0.0), Cpx::new(-s, 0.0)],
        [Cpx::new(s, 0.0), Cpx::new(c, 0.0)],
    ]
}

fn mat2_rz(theta: f64) -> Mat2x2 {
    [
        [Cpx::from_polar(1.0, -0.5 * theta), Cpx::ZERO],
        [Cpx::ZERO, Cpx::from_polar(1.0, 0.5 * theta)],
    ]
}

fn mat2_h() -> Mat2x2 {
    let inv = std::f64::consts::FRAC_1_SQRT_2;
    [
        [Cpx::new(inv, 0.0), Cpx::new(inv, 0.0)],
        [Cpx::new(inv, 0.0), Cpx::new(-inv, 0.0)],
    ]
}

fn mat2_x() -> Mat2x2 {
    [[Cpx::ZERO, Cpx::ONE], [Cpx::ONE, Cpx::ZERO]]
}

fn mat2_y() -> Mat2x2 {
    [[Cpx::ZERO, Cpx::new(0.0, -1.0)], [Cpx::I, Cpx::ZERO]]
}

fn mat2_z() -> Mat2x2 {
    [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::new(-1.0, 0.0)]]
}

fn mat2_s() -> Mat2x2 {
    [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::I]]
}

fn mat2_t() -> Mat2x2 {
    [
        [Cpx::ONE, Cpx::ZERO],
        [Cpx::ZERO, Cpx::from_polar(1.0, FRAC_PI_4)],
    ]
}

fn mat4_id() -> Mat4x4 {
    let mut m = [[Cpx::ZERO; 4]; 4];
    for (i, row) in m.iter_mut().enumerate() {
        row[i] = Cpx::ONE;
    }
    m
}

pub fn mat4_mul(a: &Mat4x4, b: &Mat4x4) -> Mat4x4 {
    let mut out = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            let mut sum = Cpx::ZERO;
            for k in 0..4 {
                sum = sum.add(a[i][k].mul(b[k][j]));
            }
            out[i][j] = sum;
        }
    }
    out
}

fn mat4_dag(a: &Mat4x4) -> Mat4x4 {
    let mut out = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            out[i][j] = a[j][i].conj();
        }
    }
    out
}

fn mat4_transpose(a: &Mat4x4) -> Mat4x4 {
    let mut out = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            out[i][j] = a[j][i];
        }
    }
    out
}

pub fn mat4_kron(a: &Mat2x2, b: &Mat2x2) -> Mat4x4 {
    let mut out = [[Cpx::ZERO; 4]; 4];
    for i in 0..2 {
        for j in 0..2 {
            for k in 0..2 {
                for l in 0..2 {
                    out[i * 2 + k][j * 2 + l] = a[i][j].mul(b[k][l]);
                }
            }
        }
    }
    out
}

/// CX with control = q0 (MSB), target = q1 (LSB).
pub fn mat4_cx_01() -> Mat4x4 {
    [
        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ONE, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::ONE],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ONE, Cpx::ZERO],
    ]
}

/// CX with control = q1 (LSB), target = q0 (MSB).
pub fn mat4_cx_10() -> Mat4x4 {
    [
        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::ONE],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ONE, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ONE, Cpx::ZERO, Cpx::ZERO],
    ]
}

pub fn mat4_cz() -> Mat4x4 {
    [
        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ONE, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ONE, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::new(-1.0, 0.0)],
    ]
}

pub fn mat4_swap() -> Mat4x4 {
    [
        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ONE, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ONE, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::ONE],
    ]
}

pub fn mat4_iswap() -> Mat4x4 {
    [
        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::I, Cpx::ZERO],
        [Cpx::ZERO, Cpx::I, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::ONE],
    ]
}

fn det_c4(m: &Mat4x4) -> Cpx {
    // 4x4 cofactor expansion along row 0
    let det3 = |cols: [usize; 3]| -> Cpx {
        let a = m[1][cols[0]];
        let b = m[1][cols[1]];
        let c = m[1][cols[2]];
        let d = m[2][cols[0]];
        let e = m[2][cols[1]];
        let f = m[2][cols[2]];
        let g = m[3][cols[0]];
        let h = m[3][cols[1]];
        let k = m[3][cols[2]];
        let t1 = a.mul(e.mul(k).sub(f.mul(h)));
        let t2 = b.mul(d.mul(k).sub(f.mul(g)));
        let t3 = c.mul(d.mul(h).sub(e.mul(g)));
        t1.sub(t2).add(t3)
    };
    m[0][0]
        .mul(det3([1, 2, 3]))
        .sub(m[0][1].mul(det3([0, 2, 3])))
        .add(m[0][2].mul(det3([0, 1, 3])))
        .sub(m[0][3].mul(det3([0, 1, 2])))
}

fn det_r4(m: &[[f64; 4]; 4]) -> f64 {
    let det3 = |cols: [usize; 3]| -> f64 {
        let a = m[1][cols[0]];
        let b = m[1][cols[1]];
        let c = m[1][cols[2]];
        let d = m[2][cols[0]];
        let e = m[2][cols[1]];
        let f = m[2][cols[2]];
        let g = m[3][cols[0]];
        let h = m[3][cols[1]];
        let k = m[3][cols[2]];
        a * (e * k - f * h) - b * (d * k - f * g) + c * (d * h - e * g)
    };
    m[0][0] * det3([1, 2, 3]) - m[0][1] * det3([0, 2, 3]) + m[0][2] * det3([0, 1, 3])
        - m[0][3] * det3([0, 1, 2])
}

/// Phase-invariant Hilbert-Schmidt distance between two 4x4 unitaries: `0.0` means identical up to global phase.
pub fn unitary4_phase_distance(a: &Mat4x4, b: &Mat4x4) -> f64 {
    let mut tr = Cpx::ZERO;
    for i in 0..4 {
        for j in 0..4 {
            tr = tr.add(a[i][j].conj().mul(b[i][j]));
        }
    }
    (1.0 - (tr.norm() / 4.0).min(1.0)).max(0.0)
}

// ---------------------------------------------------------------------------
// 1-Qubit ZYZ Euler Decomposition
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EulerZyz {
    pub global_phase: f64,
    pub phi_first_rz: f64,
    pub theta_ry: f64,
    pub lam_last_rz: f64,
}

fn wrap_pi(mut a: f64) -> f64 {
    while a > PI {
        a -= 2.0 * PI;
    }
    while a <= -PI {
        a += 2.0 * PI;
    }
    a
}

/// Decompose any $U \in U(2)$ into $e^{i\gamma} R_z(\lambda) R_y(\theta) R_z(\varphi)$.
pub fn decompose_1q_zyz(u: &Mat2x2) -> EulerZyz {
    let det = u[0][0].mul(u[1][1]).sub(u[0][1].mul(u[1][0]));
    let gamma = 0.5 * det.arg();
    let inv_phase = Cpx::from_polar(1.0, -gamma);
    let s00 = u[0][0].mul(inv_phase);
    let s01 = u[0][1].mul(inv_phase);
    let s10 = u[1][0].mul(inv_phase);
    let s11 = u[1][1].mul(inv_phase);

    // SU(2) form:
    // s00 =  cos(t/2) * exp(-i*(lam + phi)/2)
    // s01 = -sin(t/2) * exp(-i*(lam - phi)/2)
    // s10 =  sin(t/2) * exp(+i*(lam - phi)/2)
    // s11 =  cos(t/2) * exp(+i*(lam + phi)/2)
    let c = s00.norm().clamp(0.0, 1.0);
    let s = s10.norm().clamp(0.0, 1.0);
    let theta = 2.0 * s.atan2(c);

    let (phi, lam) = if s < 1e-10 {
        // Pure Z rotation: lam + phi = 2 * arg(s11)
        (0.0, wrap_pi(2.0 * s11.arg()))
    } else if c < 1e-10 {
        // Pure X/Y flip: lam - phi = 2 * arg(s10)
        (0.0, wrap_pi(2.0 * s10.arg()))
    } else {
        let sum = 2.0 * s11.arg();
        let diff = 2.0 * s10.arg();
        let lam = wrap_pi(0.5 * (sum + diff));
        let phi = wrap_pi(0.5 * (sum - diff));
        let _ = s01;
        (phi, lam)
    };

    EulerZyz {
        global_phase: wrap_pi(gamma),
        phi_first_rz: phi,
        theta_ry: theta,
        lam_last_rz: lam,
    }
}

pub fn euler_zyz_to_mat2(e: &EulerZyz) -> Mat2x2 {
    let m = mat2_mul(
        &mat2_rz(e.lam_last_rz),
        &mat2_mul(&mat2_ry(e.theta_ry), &mat2_rz(e.phi_first_rz)),
    );
    let ph = Cpx::from_polar(1.0, e.global_phase);
    [
        [m[0][0].mul(ph), m[0][1].mul(ph)],
        [m[1][0].mul(ph), m[1][1].mul(ph)],
    ]
}

// ---------------------------------------------------------------------------
// DAGCircuit IR
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DagGateOp {
    H,
    X,
    Y,
    Z,
    S,
    T,
    Rx { theta: f64 },
    Ry { theta: f64 },
    Rz { theta: f64 },
    Cx,
    Cz,
    Swap,
    Unitary2Q { matrix: Box<Mat4x4> },
    Delay { duration_ns: f64 },
    Barrier,
    Measure,
}

impl DagGateOp {
    pub fn is_1q_unitary(&self) -> bool {
        matches!(
            self,
            Self::H
                | Self::X
                | Self::Y
                | Self::Z
                | Self::S
                | Self::T
                | Self::Rx { .. }
                | Self::Ry { .. }
                | Self::Rz { .. }
        )
    }

    pub fn is_2q(&self) -> bool {
        matches!(
            self,
            Self::Cx | Self::Cz | Self::Swap | Self::Unitary2Q { .. }
        )
    }

    pub fn to_mat2(&self) -> Option<Mat2x2> {
        Some(match *self {
            Self::H => mat2_h(),
            Self::X => mat2_x(),
            Self::Y => mat2_y(),
            Self::Z => mat2_z(),
            Self::S => mat2_s(),
            Self::T => mat2_t(),
            Self::Rx { theta } => mat2_rx(theta),
            Self::Ry { theta } => mat2_ry(theta),
            Self::Rz { theta } => mat2_rz(theta),
            _ => return None,
        })
    }

    pub fn to_mat4(&self) -> Option<Mat4x4> {
        Some(match self {
            Self::Cx => mat4_cx_01(),
            Self::Cz => mat4_cz(),
            Self::Swap => mat4_swap(),
            Self::Unitary2Q { matrix } => **matrix,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DagNode {
    pub id: usize,
    pub op: DagGateOp,
    pub qubits: Vec<usize>,
    pub predecessors: Vec<usize>,
    pub successors: Vec<usize>,
}

/// Directed Acyclic Graph quantum circuit IR with explicit per-qubit wire edges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DagCircuit {
    pub num_qubits: usize,
    pub nodes: Vec<DagNode>,
    /// Most recent node touching each qubit wire.
    wire_tail: Vec<Option<usize>>,
}

impl DagCircuit {
    pub fn new(num_qubits: usize) -> Self {
        Self {
            num_qubits,
            nodes: Vec::new(),
            wire_tail: vec![None; num_qubits],
        }
    }

    pub fn add_op(&mut self, op: DagGateOp, qubits: Vec<usize>) -> Result<usize, String> {
        if qubits.is_empty() {
            return Err("DAG gate must target at least one qubit".into());
        }
        let mut seen = BTreeSet::new();
        for &q in &qubits {
            if q >= self.num_qubits {
                return Err(format!(
                    "qubit index {q} out of range for {}-qubit DAGCircuit",
                    self.num_qubits
                ));
            }
            if !seen.insert(q) {
                return Err(format!("duplicate qubit {q} in single DAG gate"));
            }
        }
        let id = self.nodes.len();
        let mut preds = Vec::new();
        for &q in &qubits {
            if let Some(prev) = self.wire_tail[q] {
                if !preds.contains(&prev) {
                    preds.push(prev);
                }
            }
        }
        for &p in &preds {
            self.nodes[p].successors.push(id);
        }
        for &q in &qubits {
            self.wire_tail[q] = Some(id);
        }
        self.nodes.push(DagNode {
            id,
            op,
            qubits,
            predecessors: preds,
            successors: Vec::new(),
        });
        Ok(id)
    }

    /// Return topological order of all node IDs using Kahn's algorithm.
    pub fn topological_order(&self) -> Vec<usize> {
        let n = self.nodes.len();
        let mut indeg: Vec<usize> = self.nodes.iter().map(|nd| nd.predecessors.len()).collect();
        let mut q = VecDeque::new();
        for (id, &d) in indeg.iter().enumerate() {
            if d == 0 {
                q.push_back(id);
            }
        }
        let mut order = Vec::with_capacity(n);
        while let Some(u) = q.pop_front() {
            order.push(u);
            for &v in &self.nodes[u].successors {
                indeg[v] -= 1;
                if indeg[v] == 0 {
                    q.push_back(v);
                }
            }
        }
        order
    }

    /// Compute circuit gate depth (longest path in DAG ignoring barriers/delays).
    pub fn depth(&self) -> usize {
        let order = self.topological_order();
        let mut d = vec![0usize; self.nodes.len()];
        let mut max_d = 0usize;
        for id in order {
            let nd = &self.nodes[id];
            let base = nd.predecessors.iter().map(|&p| d[p]).max().unwrap_or(0);
            let step = usize::from(!matches!(
                nd.op,
                DagGateOp::Barrier | DagGateOp::Delay { .. }
            ));
            d[id] = base + step;
            max_d = max_d.max(d[id]);
        }
        max_d
    }

    pub fn count_2q_gates(&self) -> usize {
        self.nodes.iter().filter(|n| n.op.is_2q()).count()
    }

    pub fn count_cx_gates(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n.op, DagGateOp::Cx))
            .count()
    }

    /// Extract undirected 2-qubit interaction edge set `(min(u,v), max(u,v))`.
    pub fn interaction_edges(&self) -> BTreeSet<(usize, usize)> {
        let mut edges = BTreeSet::new();
        for nd in &self.nodes {
            if nd.op.is_2q() && nd.qubits.len() == 2 {
                let (a, b) = (nd.qubits[0], nd.qubits[1]);
                edges.insert((a.min(b), a.max(b)));
            }
        }
        edges
    }

    /// Exact pure statevector simulation starting from $|0\dots0\rangle$ (for small verification circuits `n <= 10`).
    pub fn simulate_statevector(&self) -> Result<Vec<Cpx>, String> {
        if self.num_qubits > 10 {
            return Err("exact DAG statevector verification capped at 10 qubits".into());
        }
        let dim = 1usize << self.num_qubits;
        let mut state = vec![Cpx::ZERO; dim];
        state[0] = Cpx::ONE;

        for id in self.topological_order() {
            let nd = &self.nodes[id];
            if let Some(m2) = nd.op.to_mat2() {
                let q = nd.qubits[0];
                let bit = 1usize << q;
                for base in (0..dim).step_by(bit << 1) {
                    for off in 0..bit {
                        let i0 = base + off;
                        let i1 = i0 | bit;
                        let a0 = state[i0];
                        let a1 = state[i1];
                        state[i0] = m2[0][0].mul(a0).add(m2[0][1].mul(a1));
                        state[i1] = m2[1][0].mul(a0).add(m2[1][1].mul(a1));
                    }
                }
            } else if let Some(m4) = nd.op.to_mat4() {
                let q0 = nd.qubits[0]; // MSB of 2-qubit subspace
                let q1 = nd.qubits[1]; // LSB of 2-qubit subspace
                let b0 = 1usize << q0;
                let b1 = 1usize << q1;
                for idx in 0..dim {
                    if (idx & b0) != 0 || (idx & b1) != 0 {
                        continue;
                    }
                    let idxs = [idx, idx | b1, idx | b0, idx | b0 | b1];
                    let v = [
                        state[idxs[0]],
                        state[idxs[1]],
                        state[idxs[2]],
                        state[idxs[3]],
                    ];
                    for r in 0..4 {
                        let mut acc = Cpx::ZERO;
                        for c in 0..4 {
                            acc = acc.add(m4[r][c].mul(v[c]));
                        }
                        state[idxs[r]] = acc;
                    }
                }
            }
        }
        Ok(state)
    }
}

/// Compute statevector overlap fidelity $|\langle \psi | \phi \rangle|^2$ with an optional
/// logical-to-physical qubit layout permutation `logical_to_phys[logical_q] = phys_q`.
pub fn statevector_fidelity_with_layout(
    logical_state: &[Cpx],
    phys_state: &[Cpx],
    num_logical: usize,
    logical_to_phys: &[usize],
) -> f64 {
    let mut inner = Cpx::ZERO;
    for (l_idx, &amp_l) in logical_state.iter().enumerate() {
        let mut p_idx = 0usize;
        for (lq, &pq) in logical_to_phys.iter().enumerate().take(num_logical) {
            if ((l_idx >> lq) & 1) != 0 {
                p_idx |= 1usize << pq;
            }
        }
        if let Some(&amp_p) = phys_state.get(p_idx) {
            inner = inner.add(amp_l.conj().mul(amp_p));
        }
    }
    inner.norm_sq()
}

// ---------------------------------------------------------------------------
// Hardware Coupling Map & Calibration Target
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareTarget {
    pub name: String,
    pub num_qubits: usize,
    /// Undirected physical coupler edges `(u, v)`.
    pub edges: Vec<(usize, usize)>,
    pub gate_1q_ns: f64,
    pub gate_2q_ns: f64,
    pub measure_ns: f64,
    pub edge_error_rates: BTreeMap<(usize, usize), f64>,
    pub qubit_t1_us: Vec<f64>,
    pub qubit_t2_us: Vec<f64>,
}

impl HardwareTarget {
    pub fn linear_chain(n: usize) -> Self {
        let edges: Vec<(usize, usize)> = (0..n.saturating_sub(1)).map(|i| (i, i + 1)).collect();
        let edge_error_rates = edges
            .iter()
            .enumerate()
            .map(|(i, &(u, v))| ((u.min(v), u.max(v)), 0.004 + 0.0005 * (i as f64)))
            .collect();
        Self {
            name: format!("linear_{n}q"),
            num_qubits: n,
            edges,
            gate_1q_ns: 25.0,
            gate_2q_ns: 200.0,
            measure_ns: 500.0,
            edge_error_rates,
            qubit_t1_us: vec![110.0; n],
            qubit_t2_us: vec![140.0; n],
        }
    }

    /// 7-qubit heavy-hex / H-bridge planar superconducting tile (`0-1-2`, `1-3-5`, `4-5-6`).
    pub fn heavy_hex_7q() -> Self {
        let edges = vec![(0, 1), (1, 2), (1, 3), (3, 5), (4, 5), (5, 6)];
        let mut edge_error_rates = BTreeMap::new();
        for (i, &(u, v)) in edges.iter().enumerate() {
            edge_error_rates.insert((u.min(v), u.max(v)), 0.0035 + 0.0004 * (i as f64));
        }
        Self {
            name: "heavy_hex_7q".into(),
            num_qubits: 7,
            edges,
            gate_1q_ns: 25.0,
            gate_2q_ns: 220.0,
            measure_ns: 600.0,
            edge_error_rates,
            qubit_t1_us: vec![120.0; 7],
            qubit_t2_us: vec![150.0; 7],
        }
    }

    pub fn grid_2x3() -> Self {
        let edges = vec![(0, 1), (1, 2), (3, 4), (4, 5), (0, 3), (1, 4), (2, 5)];
        let mut edge_error_rates = BTreeMap::new();
        for (i, &(u, v)) in edges.iter().enumerate() {
            edge_error_rates.insert((u.min(v), u.max(v)), 0.003 + 0.0003 * (i as f64));
        }
        Self {
            name: "grid_2x3".into(),
            num_qubits: 6,
            edges,
            gate_1q_ns: 25.0,
            gate_2q_ns: 180.0,
            measure_ns: 500.0,
            edge_error_rates,
            qubit_t1_us: vec![100.0; 6],
            qubit_t2_us: vec![130.0; 6],
        }
    }

    /// Rectangular 2D nearest-neighbor coupling lattice with calibrated edge errors.
    pub fn grid_2d(rows: usize, cols: usize) -> Self {
        let n = rows * cols;
        let mut edges = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                let u = r * cols + c;
                if c + 1 < cols {
                    edges.push((u, u + 1));
                }
                if r + 1 < rows {
                    edges.push((u, u + cols));
                }
            }
        }
        let edge_error_rates = edges
            .iter()
            .enumerate()
            .map(|(i, &(u, v))| ((u.min(v), u.max(v)), 0.0025 + 0.00018 * ((i % 7) as f64)))
            .collect();
        let qubit_t1_us: Vec<f64> = (0..n).map(|q| 95.0 + 4.0 * ((q % 5) as f64)).collect();
        let qubit_t2_us: Vec<f64> = (0..n).map(|q| 120.0 + 5.0 * ((q % 5) as f64)).collect();
        Self {
            name: format!("grid_{rows}x{cols}"),
            num_qubits: n,
            edges,
            gate_1q_ns: 25.0,
            gate_2q_ns: 180.0,
            measure_ns: 500.0,
            edge_error_rates,
            qubit_t1_us,
            qubit_t2_us,
        }
    }

    /// Authentic degree-2/3 heavy-hex coupling graph sliced to a connected `n_qubits` subgraph.
    pub fn heavy_hex(n_qubits: usize) -> Self {
        if n_qubits <= 1 {
            return Self::linear_chain(n_qubits);
        }
        // Build a tiled heavy-hex backbone: chains of length 2*k+1 linked by degree-2 vertical
        // bridge qubits at alternating columns so every vertex has degree <= 3 and all cycles
        // have length 12 (authentic heavy-hex!).
        let cols = ((n_qubits / 2).max(5)) | 1; // odd count >= 5
        let rows = n_qubits.div_ceil(cols).max(2) + 1;
        let mut adj_map: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        let mut next_id = 0usize;
        let mut row_nodes: Vec<Vec<usize>> = Vec::with_capacity(rows);
        for _r in 0..rows {
            let mut rv = Vec::with_capacity(cols);
            for _c in 0..cols {
                rv.push(next_id);
                adj_map.entry(next_id).or_default();
                next_id += 1;
            }
            for c in 0..(cols - 1) {
                let u = rv[c];
                let v = rv[c + 1];
                adj_map.entry(u).or_default().insert(v);
                adj_map.entry(v).or_default().insert(u);
            }
            row_nodes.push(rv);
        }
        for r in 0..(rows - 1) {
            let shift = if r % 2 == 0 { 0 } else { 2 };
            for c in (shift..cols).step_by(4) {
                let bridge = next_id;
                next_id += 1;
                let u = row_nodes[r][c];
                let v = row_nodes[r + 1][c];
                adj_map.entry(bridge).or_default().insert(u);
                adj_map.entry(bridge).or_default().insert(v);
                adj_map.entry(u).or_default().insert(bridge);
                adj_map.entry(v).or_default().insert(bridge);
            }
        }
        // BFS from node 0 to extract a guaranteed-connected `n_qubits` induced heavy-hex patch
        let mut selected: Vec<usize> = Vec::with_capacity(n_qubits);
        let mut seen = BTreeSet::new();
        let mut q = VecDeque::new();
        q.push_back(0usize);
        seen.insert(0usize);
        while let Some(u) = q.pop_front() {
            selected.push(u);
            if selected.len() == n_qubits {
                break;
            }
            if let Some(nbrs) = adj_map.get(&u) {
                for &v in nbrs {
                    if seen.insert(v) {
                        q.push_back(v);
                    }
                }
            }
        }
        let remap: BTreeMap<usize, usize> = selected
            .iter()
            .enumerate()
            .map(|(new_id, &old_id)| (old_id, new_id))
            .collect();
        let mut edge_set = BTreeSet::new();
        for &old_u in &selected {
            let nu = remap[&old_u];
            if let Some(nbrs) = adj_map.get(&old_u) {
                for &old_v in nbrs {
                    if let Some(&nv) = remap.get(&old_v) {
                        edge_set.insert((nu.min(nv), nu.max(nv)));
                    }
                }
            }
        }
        let edges: Vec<(usize, usize)> = edge_set.into_iter().collect();
        let edge_error_rates = edges
            .iter()
            .enumerate()
            .map(|(i, &(u, v))| ((u, v), 0.003 + 0.00025 * ((i % 9) as f64)))
            .collect();
        let qubit_t1_us: Vec<f64> = (0..n_qubits)
            .map(|i| 105.0 + 4.5 * ((i % 6) as f64))
            .collect();
        let qubit_t2_us: Vec<f64> = (0..n_qubits)
            .map(|i| 135.0 + 5.0 * ((i % 6) as f64))
            .collect();
        Self {
            name: format!("heavy_hex_{n_qubits}q"),
            num_qubits: n_qubits,
            edges,
            gate_1q_ns: 25.0,
            gate_2q_ns: 220.0,
            measure_ns: 600.0,
            edge_error_rates,
            qubit_t1_us,
            qubit_t2_us,
        }
    }

    /// Complete all-to-all coupling topology (e.g., trapped-ion single chain).
    pub fn all_to_all(n_qubits: usize) -> Self {
        let mut edges = Vec::with_capacity(n_qubits * n_qubits.saturating_sub(1) / 2);
        let mut edge_error_rates = BTreeMap::new();
        for u in 0..n_qubits {
            for v in (u + 1)..n_qubits {
                edges.push((u, v));
                edge_error_rates.insert((u, v), 0.002 + 0.00005 * ((u + v) % 11) as f64);
            }
        }
        Self {
            name: format!("all_to_all_{n_qubits}q"),
            num_qubits: n_qubits,
            edges,
            gate_1q_ns: 10.0,
            gate_2q_ns: 100.0,
            measure_ns: 300.0,
            edge_error_rates,
            qubit_t1_us: vec![1_000_000.0; n_qubits],
            qubit_t2_us: vec![1_000_000.0; n_qubits],
        }
    }

    /// Zoned neutral-atom topology: dense all-to-all intra-zone gates + inter-zone shuttle links.
    pub fn neutral_atom_zoned(n_qubits: usize, zone_size: usize) -> Self {
        let zs = zone_size.max(2);
        let mut edges = Vec::new();
        let mut edge_error_rates = BTreeMap::new();
        let mut start = 0usize;
        while start < n_qubits {
            let end = (start + zs).min(n_qubits);
            for u in start..end {
                for v in (u + 1)..end {
                    edges.push((u, v));
                    edge_error_rates.insert((u, v), 0.0025);
                }
            }
            if end < n_qubits {
                // Shuttle bridge connecting last qubit of current zone to first of next zone
                let u = end - 1;
                let v = end;
                edges.push((u, v));
                edge_error_rates.insert((u, v), 0.0065);
            }
            start = end;
        }
        Self {
            name: format!("neutral_atom_zoned_{n_qubits}q_z{zs}"),
            num_qubits: n_qubits,
            edges,
            gate_1q_ns: 500.0,
            gate_2q_ns: 350.0,
            measure_ns: 5_000.0,
            edge_error_rates,
            qubit_t1_us: vec![10_000_000.0; n_qubits],
            qubit_t2_us: vec![1_000_000.0; n_qubits],
        }
    }

    pub fn is_connected(&self) -> bool {
        if self.num_qubits <= 1 {
            return true;
        }
        let adj = self.adjacency();
        let mut visited = vec![false; self.num_qubits];
        let mut q = VecDeque::new();
        visited[0] = true;
        q.push_back(0);
        let mut count = 0usize;
        while let Some(u) = q.pop_front() {
            count += 1;
            for &v in &adj[u] {
                if !visited[v] {
                    visited[v] = true;
                    q.push_back(v);
                }
            }
        }
        count == self.num_qubits
    }

    pub fn qubit_readout_error(&self, q: usize) -> f64 {
        let t1 = self.qubit_t1_us.get(q).copied().unwrap_or(100.0).max(1.0);
        (self.measure_ns * 1e-3 / t1).clamp(0.001, 0.2)
    }

    pub fn edge_fidelity_log_cost(&self, u: usize, v: usize) -> f64 {
        let err = self.edge_error(u, v).clamp(0.0, 0.999999);
        -(1.0 - err).ln()
    }

    pub fn noise_distance_matrix(&self) -> Vec<Vec<f64>> {
        let adj = self.adjacency();
        let n = self.num_qubits;
        let mut dist = vec![vec![f64::INFINITY; n]; n];
        for (src, row) in dist.iter_mut().enumerate() {
            row[src] = 0.0;
            let mut visited = vec![false; n];
            for _ in 0..n {
                let mut u_opt = None;
                let mut best = f64::INFINITY;
                for (i, &d) in row.iter().enumerate() {
                    if !visited[i] && d < best {
                        best = d;
                        u_opt = Some(i);
                    }
                }
                let Some(u) = u_opt else { break };
                visited[u] = true;
                for &v in &adj[u] {
                    let nd = best + self.edge_fidelity_log_cost(u, v);
                    if nd < row[v] {
                        row[v] = nd;
                    }
                }
            }
        }
        dist
    }

    pub fn adjacency(&self) -> Vec<Vec<usize>> {
        let mut adj = vec![Vec::new(); self.num_qubits];
        for &(u, v) in &self.edges {
            if u < self.num_qubits && v < self.num_qubits && u != v {
                if !adj[u].contains(&v) {
                    adj[u].push(v);
                }
                if !adj[v].contains(&u) {
                    adj[v].push(u);
                }
            }
        }
        for nbrs in &mut adj {
            nbrs.sort_unstable();
        }
        adj
    }

    pub fn is_adjacent(&self, a: usize, b: usize) -> bool {
        let key = (a.min(b), a.max(b));
        self.edges.iter().any(|&(u, v)| (u.min(v), u.max(v)) == key)
    }

    pub fn distance_matrix(&self) -> Vec<Vec<usize>> {
        let adj = self.adjacency();
        let n = self.num_qubits;
        let mut dist = vec![vec![usize::MAX / 4; n]; n];
        for (src, row) in dist.iter_mut().enumerate() {
            row[src] = 0;
            let mut q = VecDeque::new();
            q.push_back(src);
            while let Some(u) = q.pop_front() {
                for &v in &adj[u] {
                    if row[v] > row[u] + 1 {
                        row[v] = row[u] + 1;
                        q.push_back(v);
                    }
                }
            }
        }
        dist
    }

    pub fn edge_error(&self, u: usize, v: usize) -> f64 {
        self.edge_error_rates
            .get(&(u.min(v), u.max(v)))
            .copied()
            .unwrap_or(0.005)
    }
}

// ---------------------------------------------------------------------------
// Pass 1: VF2 Exact Subgraph Isomorphism Layout Mapper
// ---------------------------------------------------------------------------

/// Find an exact 0-SWAP subgraph isomorphism from `dag`'s 2-qubit interaction graph
/// into `target`'s coupling graph using VF2 backtracking, choosing the lowest-error
/// physical embedding among discovered solutions.
pub fn vf2_subgraph_layout(dag: &DagCircuit, target: &HardwareTarget) -> Option<Vec<usize>> {
    if dag.num_qubits > target.num_qubits {
        return None;
    }
    let edges = dag.interaction_edges();
    let n_log = dag.num_qubits;
    let mut log_adj = vec![Vec::new(); n_log];
    for &(u, v) in &edges {
        log_adj[u].push(v);
        log_adj[v].push(u);
    }
    // Order logical qubits by descending degree for fast VF2 pruning
    let mut order: Vec<usize> = (0..n_log).collect();
    order.sort_by(|&a, &b| log_adj[b].len().cmp(&log_adj[a].len()).then(a.cmp(&b)));

    let phys_adj = target.adjacency();
    let mut mapping: Vec<Option<usize>> = vec![None; n_log];
    let mut used_phys = vec![false; target.num_qubits];
    let mut best_layout: Option<(f64, Vec<usize>)> = None;
    let mut solutions_checked = 0usize;

    #[allow(clippy::too_many_arguments)]
    fn backtrack(
        depth: usize,
        order: &[usize],
        log_adj: &[Vec<usize>],
        phys_adj: &[Vec<usize>],
        edges: &BTreeSet<(usize, usize)>,
        target: &HardwareTarget,
        mapping: &mut [Option<usize>],
        used_phys: &mut [bool],
        best_layout: &mut Option<(f64, Vec<usize>)>,
        solutions_checked: &mut usize,
    ) {
        if *solutions_checked >= 64 {
            return;
        }
        if depth == order.len() {
            let layout: Vec<usize> = mapping.iter().map(|m| m.unwrap()).collect();
            let score: f64 = edges
                .iter()
                .map(|&(u, v)| target.edge_error(layout[u], layout[v]))
                .sum();
            *solutions_checked += 1;
            if best_layout.as_ref().is_none_or(|(bs, _)| score < *bs) {
                *best_layout = Some((score, layout));
            }
            return;
        }
        let lq = order[depth];
        let req_deg = log_adj[lq].len();
        for pq in 0..target.num_qubits {
            if used_phys[pq] || phys_adj[pq].len() < req_deg {
                continue;
            }
            let consistent = log_adj[lq]
                .iter()
                .all(|&nbr| mapping[nbr].is_none_or(|mapped_p| target.is_adjacent(pq, mapped_p)));
            if !consistent {
                continue;
            }
            mapping[lq] = Some(pq);
            used_phys[pq] = true;
            backtrack(
                depth + 1,
                order,
                log_adj,
                phys_adj,
                edges,
                target,
                mapping,
                used_phys,
                best_layout,
                solutions_checked,
            );
            mapping[lq] = None;
            used_phys[pq] = false;
        }
    }

    backtrack(
        0,
        &order,
        &log_adj,
        &phys_adj,
        &edges,
        target,
        &mut mapping,
        &mut used_phys,
        &mut best_layout,
        &mut solutions_checked,
    );
    best_layout.map(|(_, l)| l)
}

// ---------------------------------------------------------------------------
// Pass 2: SABRE Bidirectional Layout & Lookahead SWAP Routing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SabreRouteResult {
    pub routed_dag: DagCircuit,
    pub initial_layout: Vec<usize>,
    pub final_layout: Vec<usize>,
    pub swaps_inserted: usize,
    pub used_vf2: bool,
}

fn run_sabre_pass(
    dag: &DagCircuit,
    target: &HardwareTarget,
    initial_layout: &[usize],
    dist: &[Vec<usize>],
    emit_circuit: bool,
) -> Result<(DagCircuit, Vec<usize>, usize), String> {
    let n_log = dag.num_qubits;
    let n_phys = target.num_qubits;
    let mut log_to_phys = initial_layout.to_vec();
    let mut phys_to_log: Vec<Option<usize>> = vec![None; n_phys];
    for (lq, &pq) in log_to_phys.iter().enumerate() {
        phys_to_log[pq] = Some(lq);
    }

    let n_nodes = dag.nodes.len();
    let mut remaining_preds: Vec<usize> =
        dag.nodes.iter().map(|nd| nd.predecessors.len()).collect();
    let mut front: Vec<usize> = (0..n_nodes).filter(|&i| remaining_preds[i] == 0).collect();
    let mut routed = DagCircuit::new(n_phys);
    let mut swaps_inserted = 0usize;
    let mut decay = vec![1.0_f64; n_phys];
    let mut processed = 0usize;

    while processed < n_nodes {
        // 1. Execute all ready gates whose qubits are adjacent (or 1-qubit)
        let mut progressed = true;
        while progressed {
            progressed = false;
            let mut next_front = Vec::new();
            let mut newly_ready = Vec::new();
            for &nid in &front {
                let nd = &dag.nodes[nid];
                let can_exec = if nd.op.is_2q() && nd.qubits.len() == 2 {
                    let p0 = log_to_phys[nd.qubits[0]];
                    let p1 = log_to_phys[nd.qubits[1]];
                    target.is_adjacent(p0, p1)
                } else {
                    true
                };
                if can_exec {
                    if emit_circuit {
                        let p_qubits: Vec<usize> =
                            nd.qubits.iter().map(|&lq| log_to_phys[lq]).collect();
                        routed.add_op(nd.op.clone(), p_qubits)?;
                    }
                    processed += 1;
                    progressed = true;
                    for &succ in &nd.successors {
                        remaining_preds[succ] -= 1;
                        if remaining_preds[succ] == 0 {
                            newly_ready.push(succ);
                        }
                    }
                } else {
                    next_front.push(nid);
                }
            }
            next_front.extend(newly_ready);
            front = next_front;
        }

        if front.is_empty() {
            break;
        }

        // 2. Build lookahead extended set E (immediate 2Q successors of front layer)
        let mut extended = Vec::new();
        for &nid in &front {
            for &succ in &dag.nodes[nid].successors {
                if dag.nodes[succ].op.is_2q() && !extended.contains(&succ) {
                    extended.push(succ);
                    if extended.len() >= 12 {
                        break;
                    }
                }
            }
        }

        // 3. Collect candidate physical SWAP edges touching at least one front-layer qubit
        let mut front_phys = BTreeSet::new();
        for &nid in &front {
            for &lq in &dag.nodes[nid].qubits {
                front_phys.insert(log_to_phys[lq]);
            }
        }

        let mut best_swap: Option<(f64, usize, usize)> = None;
        for &(u, v) in &target.edges {
            if !front_phys.contains(&u) && !front_phys.contains(&v) {
                continue;
            }
            // Simulate swap (u, v)
            let mut tmp_l2p = log_to_phys.clone();
            let lu = phys_to_log[u];
            let lv = phys_to_log[v];
            if let Some(a) = lu {
                tmp_l2p[a] = v;
            }
            if let Some(b) = lv {
                tmp_l2p[b] = u;
            }
            let f_cost: f64 = front
                .iter()
                .map(|&nid| {
                    let qs = &dag.nodes[nid].qubits;
                    dist[tmp_l2p[qs[0]]][tmp_l2p[qs[1]]] as f64
                })
                .sum::<f64>()
                / (front.len().max(1) as f64);
            let e_cost: f64 = if extended.is_empty() {
                0.0
            } else {
                0.5 * extended
                    .iter()
                    .map(|&nid| {
                        let qs = &dag.nodes[nid].qubits;
                        dist[tmp_l2p[qs[0]]][tmp_l2p[qs[1]]] as f64
                    })
                    .sum::<f64>()
                    / (extended.len() as f64)
            };
            let h = decay[u].max(decay[v]) * (f_cost + e_cost);
            if best_swap.as_ref().is_none_or(|(bh, _, _)| h < *bh) {
                best_swap = Some((h, u, v));
            }
        }

        let Some((_, su, sv)) = best_swap else {
            return Err("SABRE routing failed: coupling map is disconnected".into());
        };

        // Commit SWAP on (su, sv)
        let lu = phys_to_log[su];
        let lv = phys_to_log[sv];
        phys_to_log[su] = lv;
        phys_to_log[sv] = lu;
        if let Some(a) = lu {
            log_to_phys[a] = sv;
        }
        if let Some(b) = lv {
            log_to_phys[b] = su;
        }
        if emit_circuit {
            routed.add_op(DagGateOp::Swap, vec![su, sv])?;
        }
        swaps_inserted += 1;
        decay[su] += 0.002;
        decay[sv] += 0.002;
        if swaps_inserted > (n_nodes + 1) * n_phys * 4 {
            return Err("SABRE routing exceeded SWAP iteration guard".into());
        }
    }

    let _ = n_log;
    Ok((routed, log_to_phys, swaps_inserted))
}

fn reverse_dag(dag: &DagCircuit) -> DagCircuit {
    let mut rev = DagCircuit::new(dag.num_qubits);
    for id in dag.topological_order().into_iter().rev() {
        let nd = &dag.nodes[id];
        let _ = rev.add_op(nd.op.clone(), nd.qubits.clone());
    }
    rev
}

/// VF2++ exact subgraph-isomorphism layout returning `(layout, total_log_fidelity)`.
pub fn vf2_plus_plus_layout(
    dag: &DagCircuit,
    target: &HardwareTarget,
) -> Option<(Vec<usize>, f64)> {
    let layout = vf2_subgraph_layout(dag, target)?;
    let edges = dag.interaction_edges();
    let log_fid: f64 = edges
        .iter()
        .map(|&(u, v)| -target.edge_fidelity_log_cost(layout[u], layout[v]))
        .sum::<f64>()
        + layout
            .iter()
            .map(|&pq| (1.0 - target.qubit_readout_error(pq)).max(1e-6).ln())
            .sum::<f64>();
    Some((layout, log_fid))
}

/// Fail-closed check ensuring every interacting logical pair can reach each other on `target`.
fn check_connectivity(
    dag: &DagCircuit,
    target: &HardwareTarget,
    dist: &[Vec<usize>],
) -> Result<(), String> {
    if dag.num_qubits > target.num_qubits {
        return Err(format!(
            "circuit requires {} qubits but hardware target '{}' has only {}",
            dag.num_qubits, target.name, target.num_qubits
        ));
    }
    if !dag.interaction_edges().is_empty() && !target.is_connected() {
        // Count connected components in target vs largest connected component in DAG
        let max_comp = (0..target.num_qubits)
            .map(|s| dist[s].iter().filter(|&&d| d < usize::MAX / 8).count())
            .max()
            .unwrap_or(0);
        if dag.num_qubits > max_comp {
            return Err(format!(
                "coupling graph '{}' is disconnected and cannot route {}-qubit circuit",
                target.name, dag.num_qubits
            ));
        }
        return Err(format!(
            "coupling graph '{}' is disconnected (refusing fail-closed)",
            target.name
        ));
    }
    Ok(())
}

/// Honest trivial baseline: identity layout `0..n-1` with shortest-path SWAP insertion per 2Q gate
/// (no bidirectional layout refinement and no lookahead extended set).
pub fn naive_trivial_route(
    dag: &DagCircuit,
    target: &HardwareTarget,
) -> Result<SabreRouteResult, String> {
    let dist = target.distance_matrix();
    check_connectivity(dag, target, &dist)?;
    let adj = target.adjacency();
    let n_phys = target.num_qubits;
    let mut log_to_phys: Vec<usize> = (0..dag.num_qubits).collect();
    let mut phys_to_log: Vec<Option<usize>> = vec![None; n_phys];
    for (lq, &pq) in log_to_phys.iter().enumerate() {
        phys_to_log[pq] = Some(lq);
    }
    let initial_layout = log_to_phys.clone();
    let mut routed = DagCircuit::new(n_phys);
    let mut swaps_inserted = 0usize;

    for id in dag.topological_order() {
        let nd = &dag.nodes[id];
        if nd.op.is_2q() && nd.qubits.len() == 2 {
            let l0 = nd.qubits[0];
            let l1 = nd.qubits[1];
            while !target.is_adjacent(log_to_phys[l0], log_to_phys[l1]) {
                let p0 = log_to_phys[l0];
                let p1 = log_to_phys[l1];
                let cur_d = dist[p0][p1];
                if cur_d >= usize::MAX / 8 {
                    return Err("naive routing failed: coupling map is disconnected".into());
                }
                let next_p = adj[p0]
                    .iter()
                    .copied()
                    .min_by_key(|&v| dist[v][p1])
                    .ok_or_else(|| "naive routing failed: isolated qubit".to_string())?;
                // Swap (p0, next_p)
                let lu = phys_to_log[p0];
                let lv = phys_to_log[next_p];
                phys_to_log[p0] = lv;
                phys_to_log[next_p] = lu;
                if let Some(a) = lu {
                    log_to_phys[a] = next_p;
                }
                if let Some(b) = lv {
                    log_to_phys[b] = p0;
                }
                routed.add_op(DagGateOp::Swap, vec![p0, next_p])?;
                swaps_inserted += 1;
            }
            routed.add_op(nd.op.clone(), vec![log_to_phys[l0], log_to_phys[l1]])?;
        } else {
            let p_qs: Vec<usize> = nd.qubits.iter().map(|&lq| log_to_phys[lq]).collect();
            routed.add_op(nd.op.clone(), p_qs)?;
        }
    }

    Ok(SabreRouteResult {
        routed_dag: routed,
        initial_layout,
        final_layout: log_to_phys,
        swaps_inserted,
        used_vf2: false,
    })
}

fn run_sabre_noise_pass(
    dag: &DagCircuit,
    target: &HardwareTarget,
    initial_layout: &[usize],
    dist: &[Vec<usize>],
    noise_dist: &[Vec<f64>],
    emit_circuit: bool,
) -> Result<(DagCircuit, Vec<usize>, usize, f64), String> {
    let n_phys = target.num_qubits;
    let mut log_to_phys = initial_layout.to_vec();
    let mut phys_to_log: Vec<Option<usize>> = vec![None; n_phys];
    for (lq, &pq) in log_to_phys.iter().enumerate() {
        phys_to_log[pq] = Some(lq);
    }

    let n_nodes = dag.nodes.len();
    let mut remaining_preds: Vec<usize> =
        dag.nodes.iter().map(|nd| nd.predecessors.len()).collect();
    let mut front: Vec<usize> = (0..n_nodes).filter(|&i| remaining_preds[i] == 0).collect();
    let mut routed = DagCircuit::new(n_phys);
    let mut swaps_inserted = 0usize;
    let mut total_log_infid = 0.0_f64;
    let mut decay = vec![1.0_f64; n_phys];
    let mut processed = 0usize;
    let mut stuck_swaps = 0usize;
    let mut last_swap: Option<(usize, usize)> = None;
    let max_dim_diam = target.num_qubits.max(2);

    while processed < n_nodes {
        let mut progressed = true;
        while progressed {
            progressed = false;
            let mut next_front = Vec::new();
            let mut newly_ready = Vec::new();
            for &nid in &front {
                let nd = &dag.nodes[nid];
                let can_exec = if nd.op.is_2q() && nd.qubits.len() == 2 {
                    target.is_adjacent(log_to_phys[nd.qubits[0]], log_to_phys[nd.qubits[1]])
                } else {
                    true
                };
                if can_exec {
                    let p_qubits: Vec<usize> =
                        nd.qubits.iter().map(|&lq| log_to_phys[lq]).collect();
                    if nd.op.is_2q() && p_qubits.len() == 2 {
                        total_log_infid += target.edge_fidelity_log_cost(p_qubits[0], p_qubits[1]);
                    }
                    if emit_circuit {
                        routed.add_op(nd.op.clone(), p_qubits)?;
                    }
                    processed += 1;
                    progressed = true;
                    stuck_swaps = 0;
                    last_swap = None;
                    for &succ in &nd.successors {
                        remaining_preds[succ] -= 1;
                        if remaining_preds[succ] == 0 {
                            newly_ready.push(succ);
                        }
                    }
                } else {
                    next_front.push(nid);
                }
            }
            next_front.extend(newly_ready);
            front = next_front;
        }
        if front.is_empty() {
            break;
        }

        // Anti-livelock escape: if no gate executed after `2 * n_phys` swaps, greedily
        // route the closest front-layer 2Q pair directly along a shortest path.
        let (su, sv) = if stuck_swaps >= 2 * max_dim_diam {
            let focus = front
                .iter()
                .copied()
                .min_by_key(|&nid| {
                    let qs = &dag.nodes[nid].qubits;
                    dist[log_to_phys[qs[0]]][log_to_phys[qs[1]]]
                })
                .unwrap();
            let p0 = log_to_phys[dag.nodes[focus].qubits[0]];
            let p1 = log_to_phys[dag.nodes[focus].qubits[1]];
            let cur_d = dist[p0][p1];
            let mut chosen = None;
            for &(u, v) in &target.edges {
                if u == p0 && dist[v][p1] < cur_d {
                    chosen = Some((u, v));
                    break;
                }
                if v == p0 && dist[u][p1] < cur_d {
                    chosen = Some((v, u));
                    break;
                }
            }
            chosen
                .ok_or_else(|| "SABRE fallback failed: coupling map is disconnected".to_string())?
        } else {
            let mut extended = Vec::new();
            for &nid in &front {
                for &succ in &dag.nodes[nid].successors {
                    if dag.nodes[succ].op.is_2q() && !extended.contains(&succ) {
                        extended.push(succ);
                        if extended.len() >= 20 {
                            break;
                        }
                    }
                }
            }
            let mut front_phys = BTreeSet::new();
            for &nid in &front {
                for &lq in &dag.nodes[nid].qubits {
                    front_phys.insert(log_to_phys[lq]);
                }
            }
            let mut best_swap: Option<(f64, usize, usize)> = None;
            for &(u, v) in &target.edges {
                if !front_phys.contains(&u) && !front_phys.contains(&v) {
                    continue;
                }
                if last_swap == Some((u.min(v), u.max(v))) && front_phys.len() > 2 {
                    continue;
                }
                let map_q = |lq: usize| -> usize {
                    let p = log_to_phys[lq];
                    if p == u {
                        v
                    } else if p == v {
                        u
                    } else {
                        p
                    }
                };
                let f_cost: f64 = front
                    .iter()
                    .map(|&nid| {
                        let qs = &dag.nodes[nid].qubits;
                        let a = map_q(qs[0]);
                        let b = map_q(qs[1]);
                        (dist[a][b] as f64) + 3.0 * noise_dist[a][b]
                    })
                    .sum::<f64>()
                    / (front.len().max(1) as f64);
                let e_cost: f64 = if extended.is_empty() {
                    0.0
                } else {
                    0.5 * extended
                        .iter()
                        .map(|&nid| {
                            let qs = &dag.nodes[nid].qubits;
                            let a = map_q(qs[0]);
                            let b = map_q(qs[1]);
                            (dist[a][b] as f64) + 3.0 * noise_dist[a][b]
                        })
                        .sum::<f64>()
                        / (extended.len() as f64)
                };
                let h = decay[u].max(decay[v]) * (f_cost + e_cost)
                    + 0.5 * target.edge_fidelity_log_cost(u, v);
                if best_swap.as_ref().is_none_or(|(bh, _, _)| h < *bh) {
                    best_swap = Some((h, u, v));
                }
            }
            if let Some((_, u, v)) = best_swap {
                (u, v)
            } else {
                // Retry without last_swap filter
                let mut retry = None;
                for &(u, v) in &target.edges {
                    if front_phys.contains(&u) || front_phys.contains(&v) {
                        retry = Some((u, v));
                        break;
                    }
                }
                retry.ok_or_else(|| {
                    "SABRE routing failed: coupling map is disconnected".to_string()
                })?
            }
        };
        let lu = phys_to_log[su];
        let lv = phys_to_log[sv];
        phys_to_log[su] = lv;
        phys_to_log[sv] = lu;
        if let Some(a) = lu {
            log_to_phys[a] = sv;
        }
        if let Some(b) = lv {
            log_to_phys[b] = su;
        }
        total_log_infid += 3.0 * target.edge_fidelity_log_cost(su, sv);
        if emit_circuit {
            routed.add_op(DagGateOp::Swap, vec![su, sv])?;
        }
        swaps_inserted += 1;
        stuck_swaps += 1;
        last_swap = Some((su.min(sv), su.max(sv)));
        decay[su] += 0.05;
        decay[sv] += 0.05;
        if swaps_inserted.is_multiple_of(8) {
            for d in &mut decay {
                *d = 1.0 + 0.5 * (*d - 1.0);
            }
        }
        if swaps_inserted > (n_nodes + 1) * n_phys * 8 {
            return Err("SABRE routing exceeded SWAP iteration guard".into());
        }
    }
    Ok((routed, log_to_phys, swaps_inserted, total_log_infid))
}

/// Multi-trial noise-aware bidirectional SABRE layout refinement + lookahead SWAP routing.
pub fn sabre_multitrial_noise_aware(
    dag: &DagCircuit,
    target: &HardwareTarget,
    num_trials: usize,
    seed: u64,
) -> Result<SabreRouteResult, String> {
    let dist = target.distance_matrix();
    check_connectivity(dag, target, &dist)?;
    let noise_dist = target.noise_distance_matrix();

    if let Some(vf2_layout) = vf2_subgraph_layout(dag, target) {
        let (routed, final_layout, swaps, _) =
            run_sabre_noise_pass(dag, target, &vf2_layout, &dist, &noise_dist, true)?;
        if swaps == 0 {
            return Ok(SabreRouteResult {
                routed_dag: routed,
                initial_layout: vf2_layout,
                final_layout,
                swaps_inserted: 0,
                used_vf2: true,
            });
        }
    }

    let rev = reverse_dag(dag);
    let trials = num_trials.max(1);
    let mut rng = crate::trajectory_sim::SplitMix64::new(seed);
    struct BestCandidate {
        swaps: usize,
        noise_score: f64,
        init_layout: Vec<usize>,
        final_layout: Vec<usize>,
        routed: DagCircuit,
    }
    let mut best: Option<BestCandidate> = None;

    for t in 0..trials {
        let mut init_layout: Vec<usize> = (0..target.num_qubits).collect();
        if t > 0 {
            // Deterministic Fisher-Yates shuffle
            for i in (1..init_layout.len()).rev() {
                let j = (rng.next_u64() as usize) % (i + 1);
                init_layout.swap(i, j);
            }
        }
        init_layout.truncate(dag.num_qubits);

        // Bidirectional refinement: forward -> backward -> forward
        let (_, f1_fin, _, _) =
            run_sabre_noise_pass(dag, target, &init_layout, &dist, &noise_dist, false)?;
        let (_, b_fin, _, _) =
            run_sabre_noise_pass(&rev, target, &f1_fin, &dist, &noise_dist, false)?;
        let (routed, final_layout, swaps, infid) =
            run_sabre_noise_pass(dag, target, &b_fin, &dist, &noise_dist, true)?;

        let better = best
            .as_ref()
            .is_none_or(|b| swaps < b.swaps || (swaps == b.swaps && infid < b.noise_score));
        if better {
            best = Some(BestCandidate {
                swaps,
                noise_score: infid,
                init_layout: b_fin,
                final_layout,
                routed,
            });
        }
    }

    let winner =
        best.ok_or_else(|| "multi-trial SABRE produced no candidate layout".to_string())?;
    Ok(SabreRouteResult {
        routed_dag: winner.routed,
        initial_layout: winner.init_layout,
        final_layout: winner.final_layout,
        swaps_inserted: winner.swaps,
        used_vf2: false,
    })
}

/// Run VF2 (if an exact 0-SWAP embedding exists) or bidirectional SABRE layout + SWAP routing.
pub fn sabre_layout_and_route(
    dag: &DagCircuit,
    target: &HardwareTarget,
    try_vf2_first: bool,
) -> Result<SabreRouteResult, String> {
    if dag.num_qubits > target.num_qubits {
        return Err(format!(
            "circuit requires {} qubits but hardware target '{}' has only {}",
            dag.num_qubits, target.name, target.num_qubits
        ));
    }
    let dist = target.distance_matrix();

    if try_vf2_first {
        if let Some(vf2_layout) = vf2_subgraph_layout(dag, target) {
            let (routed, final_layout, swaps) =
                run_sabre_pass(dag, target, &vf2_layout, &dist, true)?;
            return Ok(SabreRouteResult {
                routed_dag: routed,
                initial_layout: vf2_layout,
                final_layout,
                swaps_inserted: swaps,
                used_vf2: true,
            });
        }
    }

    // Bidirectional forward-backward-forward SABRE layout refinement
    let trivial: Vec<usize> = (0..dag.num_qubits).collect();
    let (_, fwd1_final, _) = run_sabre_pass(dag, target, &trivial, &dist, false)?;
    let rev = reverse_dag(dag);
    let (_, bwd_final, _) = run_sabre_pass(&rev, target, &fwd1_final, &dist, false)?;

    // Choose whichever of trivial or refined layout requires fewer SWAPs
    let (r_triv, f_triv, s_triv) = run_sabre_pass(dag, target, &trivial, &dist, true)?;
    let (r_ref, f_ref, s_ref) = run_sabre_pass(dag, target, &bwd_final, &dist, true)?;

    if s_ref <= s_triv {
        Ok(SabreRouteResult {
            routed_dag: r_ref,
            initial_layout: bwd_final,
            final_layout: f_ref,
            swaps_inserted: s_ref,
            used_vf2: false,
        })
    } else {
        Ok(SabreRouteResult {
            routed_dag: r_triv,
            initial_layout: trivial,
            final_layout: f_triv,
            swaps_inserted: s_triv,
            used_vf2: false,
        })
    }
}

// ---------------------------------------------------------------------------
// Pass 3: KAK 2-Qubit Cartan Decomposition (0 / 1 / 2 / 3 CX Synthesis)
// ---------------------------------------------------------------------------

fn magic_basis() -> Mat4x4 {
    let s = std::f64::consts::FRAC_1_SQRT_2;
    [
        [Cpx::new(s, 0.0), Cpx::ZERO, Cpx::ZERO, Cpx::new(0.0, s)],
        [Cpx::ZERO, Cpx::new(0.0, s), Cpx::new(s, 0.0), Cpx::ZERO],
        [Cpx::ZERO, Cpx::new(0.0, s), Cpx::new(-s, 0.0), Cpx::ZERO],
        [Cpx::new(s, 0.0), Cpx::ZERO, Cpx::ZERO, Cpx::new(0.0, -s)],
    ]
}

/// Simultaneous real Jacobi diagonalization of two commuting real symmetric 4x4 matrices `(R, I)`.
/// Returns orthogonal `V` (`det(V) = +1`) such that `V^T R V` and `V^T I V` are diagonal.
fn joint_jacobi_diag_4x4(mut r: [[f64; 4]; 4], mut im: [[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let mut v = [[0.0_f64; 4]; 4];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }

    for _sweep in 0..80 {
        let mut off_norm = 0.0;
        for p in 0..4 {
            for q in (p + 1)..4 {
                off_norm += r[p][q] * r[p][q] + im[p][q] * im[p][q];
            }
        }
        if off_norm < 1e-26 {
            break;
        }
        for p in 0..4 {
            for q in (p + 1)..4 {
                let xr = 0.5 * (r[q][q] - r[p][p]);
                let yr = r[p][q];
                let xi = 0.5 * (im[q][q] - im[p][p]);
                let yi = im[p][q];
                if yr * yr + yi * yi < 1e-28 {
                    continue;
                }
                // Minimize (xr*sin(2t) - yr*cos(2t))^2 + (xi*sin(2t) - yi*cos(2t))^2
                let c_coeff = (yr * yr - xr * xr) + (yi * yi - xi * xi);
                let s_coeff = -2.0 * (xr * yr + xi * yi);
                let theta = 0.25 * (-s_coeff).atan2(-c_coeff);
                let c = theta.cos();
                let s = theta.sin();

                let apply_rot = |m: &mut [[f64; 4]; 4]| {
                    for k in 0..4 {
                        if k == p || k == q {
                            continue;
                        }
                        let mkp = m[k][p];
                        let mkq = m[k][q];
                        m[k][p] = c * mkp - s * mkq;
                        m[p][k] = m[k][p];
                        m[k][q] = s * mkp + c * mkq;
                        m[q][k] = m[k][q];
                    }
                    let mpp = m[p][p];
                    let mqq = m[q][q];
                    let mpq = m[p][q];
                    m[p][p] = c * c * mpp - 2.0 * s * c * mpq + s * s * mqq;
                    m[q][q] = s * s * mpp + 2.0 * s * c * mpq + c * c * mqq;
                    m[p][q] = (c * c - s * s) * mpq + s * c * (mpp - mqq);
                    m[q][p] = m[p][q];
                };
                apply_rot(&mut r);
                apply_rot(&mut im);

                for row in &mut v {
                    let vp = row[p];
                    let vq = row[q];
                    row[p] = c * vp - s * vq;
                    row[q] = s * vp + c * vq;
                }
            }
        }
    }

    if det_r4(&v) < 0.0 {
        for row in &mut v {
            row[3] = -row[3];
        }
    }
    v
}

/// Factor a Kronecker product `K = A1 ⊗ A2` (`A1, A2 in SU(2)`) from a 4x4 matrix.
fn factor_kron_su2(k: &Mat4x4) -> (Mat2x2, Mat2x2) {
    // Pick the 2x2 block with the largest Frobenius norm
    let mut best_bi = 0usize;
    let mut best_bj = 0usize;
    let mut best_norm = -1.0;
    for bi in 0..2 {
        for bj in 0..2 {
            let mut n2 = 0.0;
            for r in 0..2 {
                for c in 0..2 {
                    n2 += k[bi * 2 + r][bj * 2 + c].norm_sq();
                }
            }
            if n2 > best_norm {
                best_norm = n2;
                best_bi = bi;
                best_bj = bj;
            }
        }
    }

    let blk = [
        [k[best_bi * 2][best_bj * 2], k[best_bi * 2][best_bj * 2 + 1]],
        [
            k[best_bi * 2 + 1][best_bj * 2],
            k[best_bi * 2 + 1][best_bj * 2 + 1],
        ],
    ];
    let det_b = blk[0][0].mul(blk[1][1]).sub(blk[0][1].mul(blk[1][0]));
    let scale = Cpx::from_polar(1.0 / det_b.norm().sqrt().max(1e-15), -0.5 * det_b.arg());
    let a2 = [
        [blk[0][0].mul(scale), blk[0][1].mul(scale)],
        [blk[1][0].mul(scale), blk[1][1].mul(scale)],
    ];

    let mut a1 = [[Cpx::ZERO; 2]; 2];
    for bi in 0..2 {
        for bj in 0..2 {
            // (A1)_{bi,bj} = 0.5 * tr(A2^\dagger * K_{bi,bj})
            let mut acc = Cpx::ZERO;
            for r in 0..2 {
                for c in 0..2 {
                    acc = acc.add(a2[r][c].conj().mul(k[bi * 2 + r][bj * 2 + c]));
                }
            }
            a1[bi][bj] = acc.scale(0.5);
        }
    }
    (a1, a2)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KakDecomposition {
    pub global_phase: f64,
    pub interaction_coords: [f64; 3],
    pub cx_count: usize,
    pub gates: Vec<(DagGateOp, Vec<usize>)>,
    pub reconstruction_distance: f64,
}

fn push_1q_euler(gates: &mut Vec<(DagGateOp, Vec<usize>)>, u: &Mat2x2, q: usize) {
    let e = decompose_1q_zyz(u);
    if e.phi_first_rz.abs() > 1e-9 {
        gates.push((
            DagGateOp::Rz {
                theta: e.phi_first_rz,
            },
            vec![q],
        ));
    }
    if e.theta_ry.abs() > 1e-9 {
        gates.push((DagGateOp::Ry { theta: e.theta_ry }, vec![q]));
    }
    if e.lam_last_rz.abs() > 1e-9 {
        gates.push((
            DagGateOp::Rz {
                theta: e.lam_last_rz,
            },
            vec![q],
        ));
    }
}

fn eval_2q_gate_sequence(gates: &[(DagGateOp, Vec<usize>)], q0: usize, q1: usize) -> Mat4x4 {
    let mut u = mat4_id();
    for (op, qs) in gates {
        let step = if let Some(m2) = op.to_mat2() {
            if qs[0] == q0 {
                mat4_kron(&m2, &mat2_id())
            } else {
                mat4_kron(&mat2_id(), &m2)
            }
        } else if matches!(op, DagGateOp::Cx) {
            if qs[0] == q0 && qs[1] == q1 {
                mat4_cx_01()
            } else {
                mat4_cx_10()
            }
        } else if let Some(m4) = op.to_mat4() {
            m4
        } else {
            mat4_id()
        };
        u = mat4_mul(&step, &u);
    }
    u
}

/// Decompose any 2-qubit unitary `u` acting on `(q0, q1)` via exact Magic-basis KAK Cartan
/// factorization into at most 3 CX gates + single-qubit rotations.
pub fn kak_decompose_2q(u: &Mat4x4, q0: usize, q1: usize) -> KakDecomposition {
    let det = det_c4(u);
    let global_phase = 0.25 * det.arg();
    let inv_ph = Cpx::from_polar(1.0, -global_phase);
    let mut u_su4 = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            u_su4[i][j] = u[i][j].mul(inv_ph);
        }
    }

    let m = magic_basis();
    let m_dag = mat4_dag(&m);
    let gamma = mat4_mul(&m_dag, &mat4_mul(&u_su4, &m));
    let g = mat4_mul(&mat4_transpose(&gamma), &gamma);

    let mut re_g = [[0.0_f64; 4]; 4];
    let mut im_g = [[0.0_f64; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            re_g[i][j] = 0.5 * (g[i][j].re + g[j][i].re);
            im_g[i][j] = 0.5 * (g[i][j].im + g[j][i].im);
        }
    }

    let v_real = joint_jacobi_diag_4x4(re_g, im_g);
    let mut v_c = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            v_c[i][j] = Cpx::new(v_real[i][j], 0.0);
        }
    }

    // D^2 = V^T G V
    let d2 = mat4_mul(&mat4_transpose(&v_c), &mat4_mul(&g, &v_c));
    let mut deltas = [0.0_f64; 4];
    for (k, d) in deltas.iter_mut().enumerate() {
        *d = 0.5 * d2[k][k].arg();
    }

    // Compute O_L = gamma * V * D^{-1}, which is real orthogonal
    let w = mat4_mul(&gamma, &v_c);
    let mut ol_real = [[0.0_f64; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            let val = w[i][j].mul(Cpx::from_polar(1.0, -deltas[j]));
            ol_real[i][j] = val.re;
        }
    }
    if det_r4(&ol_real) < 0.0 {
        deltas[3] += PI;
        for row in &mut ol_real {
            row[3] = -row[3];
        }
    }

    // Enforce sum(deltas) == 0 exactly (shift deltas[3] by integer multiple of 2*pi)
    let sum_d: f64 = deltas.iter().sum();
    let k_shift = (sum_d / (2.0 * PI)).round();
    deltas[3] -= 2.0 * PI * k_shift;

    // Solve interaction coordinates:
    // d0 = cx - cy + cz, d1 = cx + cy - cz, d2 = -cx - cy - cz, d3 = -cx + cy + cz
    let cx = 0.5 * (deltas[0] + deltas[1]);
    let cy = 0.5 * (deltas[1] + deltas[3]);
    let cz = 0.5 * (deltas[0] + deltas[3]);

    let mut ol_c = [[Cpx::ZERO; 4]; 4];
    let mut or_c = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            ol_c[i][j] = Cpx::new(ol_real[i][j], 0.0);
            or_c[i][j] = Cpx::new(v_real[j][i], 0.0); // O_R = V^T
        }
    }

    let k_left = mat4_mul(&m, &mat4_mul(&ol_c, &m_dag));
    let k_right = mat4_mul(&m, &mat4_mul(&or_c, &m_dag));
    let (a1, a2) = factor_kron_su2(&k_left);
    let (b1, b2) = factor_kron_su2(&k_right);

    // Synthesize optimal 0 / 1 / 2 / 3 CX inner entangler for exp(i*(cx XX + cy YY + cz ZZ))
    let is_zero_mod_half_pi = |x: f64| -> bool {
        let r = (x / FRAC_PI_2).round();
        (x - r * FRAC_PI_2).abs() < 1e-6
    };

    let build_with_entangler =
        |entangler: Vec<(DagGateOp, Vec<usize>)>| -> Vec<(DagGateOp, Vec<usize>)> {
            let mut seq = Vec::new();
            push_1q_euler(&mut seq, &b1, q0);
            push_1q_euler(&mut seq, &b2, q1);
            seq.extend(entangler);
            push_1q_euler(&mut seq, &a1, q0);
            push_1q_euler(&mut seq, &a2, q1);
            seq
        };

    // Candidate 0-CX (product unitary)
    let mut best_seq = build_with_entangler(Vec::new());
    let mut best_dist = unitary4_phase_distance(u, &eval_2q_gate_sequence(&best_seq, q0, q1));
    let mut best_cx = 0usize;

    // Candidate 1-CX (CX/CZ equivalence class)
    if best_dist > 1e-7 {
        for sgn in [1.0_f64, -1.0_f64] {
            let candidates_1cx: Vec<Vec<(DagGateOp, Vec<usize>)>> = vec![
                // exp(i * sgn * pi/4 * ZZ) up to local Z rotations & phase
                vec![
                    (DagGateOp::H, vec![q1]),
                    (DagGateOp::Cx, vec![q0, q1]),
                    (DagGateOp::H, vec![q1]),
                    (
                        DagGateOp::Rz {
                            theta: sgn * FRAC_PI_2,
                        },
                        vec![q0],
                    ),
                    (
                        DagGateOp::Rz {
                            theta: sgn * FRAC_PI_2,
                        },
                        vec![q1],
                    ),
                ],
                // exp(i * sgn * pi/4 * XX)
                vec![
                    (DagGateOp::H, vec![q0]),
                    (DagGateOp::Cx, vec![q0, q1]),
                    (
                        DagGateOp::Rz {
                            theta: sgn * FRAC_PI_2,
                        },
                        vec![q0],
                    ),
                    (DagGateOp::H, vec![q0]),
                    (DagGateOp::H, vec![q1]),
                    (
                        DagGateOp::Rz {
                            theta: sgn * FRAC_PI_2,
                        },
                        vec![q1],
                    ),
                    (DagGateOp::H, vec![q1]),
                ],
                // exp(i * sgn * pi/4 * YY)
                vec![
                    (DagGateOp::Rx { theta: -FRAC_PI_2 }, vec![q0]),
                    (DagGateOp::Rx { theta: -FRAC_PI_2 }, vec![q1]),
                    (DagGateOp::H, vec![q1]),
                    (DagGateOp::Cx, vec![q0, q1]),
                    (DagGateOp::H, vec![q1]),
                    (
                        DagGateOp::Rz {
                            theta: sgn * FRAC_PI_2,
                        },
                        vec![q0],
                    ),
                    (
                        DagGateOp::Rz {
                            theta: sgn * FRAC_PI_2,
                        },
                        vec![q1],
                    ),
                    (DagGateOp::Rx { theta: FRAC_PI_2 }, vec![q0]),
                    (DagGateOp::Rx { theta: FRAC_PI_2 }, vec![q1]),
                ],
            ];
            for ent in candidates_1cx {
                let seq = build_with_entangler(ent);
                let dist = unitary4_phase_distance(u, &eval_2q_gate_sequence(&seq, q0, q1));
                if dist < 1e-7 {
                    best_seq = seq;
                    best_dist = dist;
                    best_cx = 1;
                    break;
                }
            }
            if best_dist < 1e-7 {
                break;
            }
        }
    }

    // Candidate 2-CX (when any one of cx, cy, cz is an integer multiple m * pi/2)
    if best_dist > 1e-7
        && (is_zero_mod_half_pi(cx) || is_zero_mod_half_pi(cy) || is_zero_mod_half_pi(cz))
    {
        let mut cands_2cx: Vec<Vec<(DagGateOp, Vec<usize>)>> = Vec::new();
        if is_zero_mod_half_pi(cy) {
            let mut ent = vec![
                (DagGateOp::Cx, vec![q0, q1]),
                (DagGateOp::Rx { theta: -2.0 * cx }, vec![q0]),
                (DagGateOp::Rz { theta: -2.0 * cz }, vec![q1]),
                (DagGateOp::Cx, vec![q0, q1]),
            ];
            if ((cy / FRAC_PI_2).round() as i64).rem_euclid(2) == 1 {
                ent.push((DagGateOp::Y, vec![q0]));
                ent.push((DagGateOp::Y, vec![q1]));
            }
            cands_2cx.push(ent);
        }
        if is_zero_mod_half_pi(cx) {
            let mut ent = vec![
                (DagGateOp::Rz { theta: -FRAC_PI_2 }, vec![q0]),
                (DagGateOp::Rz { theta: -FRAC_PI_2 }, vec![q1]),
                (DagGateOp::Cx, vec![q0, q1]),
                (DagGateOp::Rx { theta: -2.0 * cy }, vec![q0]),
                (DagGateOp::Rz { theta: -2.0 * cz }, vec![q1]),
                (DagGateOp::Cx, vec![q0, q1]),
                (DagGateOp::Rz { theta: FRAC_PI_2 }, vec![q0]),
                (DagGateOp::Rz { theta: FRAC_PI_2 }, vec![q1]),
            ];
            if ((cx / FRAC_PI_2).round() as i64).rem_euclid(2) == 1 {
                ent.push((DagGateOp::X, vec![q0]));
                ent.push((DagGateOp::X, vec![q1]));
            }
            cands_2cx.push(ent);
        }
        if is_zero_mod_half_pi(cz) {
            let mut ent = vec![
                (DagGateOp::Rx { theta: -FRAC_PI_2 }, vec![q0]),
                (DagGateOp::Rx { theta: -FRAC_PI_2 }, vec![q1]),
                (DagGateOp::Cx, vec![q0, q1]),
                (DagGateOp::Rx { theta: -2.0 * cx }, vec![q0]),
                (DagGateOp::Rz { theta: -2.0 * cy }, vec![q1]),
                (DagGateOp::Cx, vec![q0, q1]),
                (DagGateOp::Rx { theta: FRAC_PI_2 }, vec![q0]),
                (DagGateOp::Rx { theta: FRAC_PI_2 }, vec![q1]),
            ];
            if ((cz / FRAC_PI_2).round() as i64).rem_euclid(2) == 1 {
                ent.push((DagGateOp::Z, vec![q0]));
                ent.push((DagGateOp::Z, vec![q1]));
            }
            cands_2cx.push(ent);
        }
        for ent in cands_2cx {
            let seq = build_with_entangler(ent);
            let dist = unitary4_phase_distance(u, &eval_2q_gate_sequence(&seq, q0, q1));
            if dist < 1e-7 {
                best_seq = seq;
                best_dist = dist;
                best_cx = 2;
                break;
            }
        }
    }
    // General 3-CX Vatan-Williams synthesis (exact for every (cx, cy, cz) in R^3)
    if best_dist > 1e-7 {
        let ent_3cx = vec![
            (DagGateOp::Rz { theta: -FRAC_PI_2 }, vec![q1]),
            (DagGateOp::Cx, vec![q1, q0]),
            (
                DagGateOp::Ry {
                    theta: 2.0 * cx - FRAC_PI_2,
                },
                vec![q1],
            ),
            (DagGateOp::Cx, vec![q0, q1]),
            (
                DagGateOp::Rz {
                    theta: FRAC_PI_2 - 2.0 * cz,
                },
                vec![q0],
            ),
            (
                DagGateOp::Ry {
                    theta: FRAC_PI_2 - 2.0 * cy,
                },
                vec![q1],
            ),
            (DagGateOp::Cx, vec![q1, q0]),
            (DagGateOp::Rz { theta: FRAC_PI_2 }, vec![q0]),
        ];
        let seq = build_with_entangler(ent_3cx);
        let dist = unitary4_phase_distance(u, &eval_2q_gate_sequence(&seq, q0, q1));
        best_seq = seq;
        best_dist = dist;
        best_cx = 3;
    }

    KakDecomposition {
        global_phase,
        interaction_coords: [cx, cy, cz],
        cx_count: best_cx,
        gates: best_seq,
        reconstruction_distance: best_dist,
    }
}

/// Decompose all `Unitary2Q`, `Swap`, and `Cz` nodes in a DAG into native `{CX, Rz, Ry, Rx}` gates via KAK.
pub fn pass_kak_decompose(dag: &DagCircuit) -> Result<DagCircuit, String> {
    let mut out = DagCircuit::new(dag.num_qubits);
    for id in dag.topological_order() {
        let nd = &dag.nodes[id];
        match &nd.op {
            DagGateOp::Unitary2Q { matrix } => {
                let kak = kak_decompose_2q(matrix, nd.qubits[0], nd.qubits[1]);
                for (op, qs) in kak.gates {
                    out.add_op(op, qs)?;
                }
            }
            DagGateOp::Swap => {
                let (a, b) = (nd.qubits[0], nd.qubits[1]);
                out.add_op(DagGateOp::Cx, vec![a, b])?;
                out.add_op(DagGateOp::Cx, vec![b, a])?;
                out.add_op(DagGateOp::Cx, vec![a, b])?;
            }
            DagGateOp::Cz => {
                let (a, b) = (nd.qubits[0], nd.qubits[1]);
                out.add_op(DagGateOp::H, vec![b])?;
                out.add_op(DagGateOp::Cx, vec![a, b])?;
                out.add_op(DagGateOp::H, vec![b])?;
            }
            other => {
                out.add_op(other.clone(), nd.qubits.clone())?;
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Pass 4: 1-Qubit ZYZ Euler Consolidation
// ---------------------------------------------------------------------------

/// Fuse every maximal consecutive run of 1-qubit gates on each qubit wire into a minimal
/// ZYZ Euler sequence (dropping identity runs).
pub fn pass_consolidate_1q_euler(dag: &DagCircuit) -> Result<DagCircuit, String> {
    let mut out = DagCircuit::new(dag.num_qubits);
    let mut pending_mat: Vec<Option<Mat2x2>> = vec![None; dag.num_qubits];
    let mut pending_ops: Vec<Vec<DagGateOp>> = vec![Vec::new(); dag.num_qubits];

    let flush_qubit = |q: usize,
                       pending_mat: &mut [Option<Mat2x2>],
                       pending_ops: &mut [Vec<DagGateOp>],
                       out: &mut DagCircuit|
     -> Result<(), String> {
        if let Some(u) = pending_mat[q].take() {
            let orig_ops = std::mem::take(&mut pending_ops[q]);
            let e = decompose_1q_zyz(&u);
            let mut zyz_ops = Vec::with_capacity(3);
            if e.phi_first_rz.abs() > 1e-9 {
                zyz_ops.push(DagGateOp::Rz {
                    theta: e.phi_first_rz,
                });
            }
            if e.theta_ry.abs() > 1e-9 {
                zyz_ops.push(DagGateOp::Ry { theta: e.theta_ry });
            }
            if e.lam_last_rz.abs() > 1e-9 {
                zyz_ops.push(DagGateOp::Rz {
                    theta: e.lam_last_rz,
                });
            }
            let emit = if zyz_ops.len() <= orig_ops.len() {
                zyz_ops
            } else {
                orig_ops
            };
            for op in emit {
                out.add_op(op, vec![q])?;
            }
        }
        Ok(())
    };

    for id in dag.topological_order() {
        let nd = &dag.nodes[id];
        if let Some(m2) = nd.op.to_mat2() {
            let q = nd.qubits[0];
            pending_mat[q] = Some(match pending_mat[q] {
                Some(acc) => mat2_mul(&m2, &acc),
                None => m2,
            });
            pending_ops[q].push(nd.op.clone());
        } else {
            for &q in &nd.qubits {
                flush_qubit(q, &mut pending_mat, &mut pending_ops, &mut out)?;
            }
            out.add_op(nd.op.clone(), nd.qubits.clone())?;
        }
    }
    for q in 0..dag.num_qubits {
        flush_qubit(q, &mut pending_mat, &mut pending_ops, &mut out)?;
    }
    Ok(out)
}
// ---------------------------------------------------------------------------
// Pass 5: ASAP / ALAP Hardware Scheduling & Pass 6: Dynamical Decoupling
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleMode {
    Asap,
    Alap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DynamicalDecouplingKind {
    None,
    Xx,
    Xy4,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledOp {
    pub node_id: usize,
    pub start_ns: f64,
    pub end_ns: f64,
    pub qubits: Vec<usize>,
    pub op_label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdleWindow {
    pub qubit: usize,
    pub start_ns: f64,
    pub end_ns: f64,
    pub duration_ns: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareSchedule {
    pub mode: ScheduleMode,
    pub makespan_ns: f64,
    pub ops: Vec<ScheduledOp>,
    pub idle_windows: Vec<IdleWindow>,
}

fn op_duration_ns(op: &DagGateOp, target: &HardwareTarget) -> f64 {
    match op {
        DagGateOp::Rz { .. } => 0.0, // Virtual-Z frame update (0 ns on superconducting/ion hardware)
        DagGateOp::Barrier => 0.0,
        DagGateOp::Delay { duration_ns } => (*duration_ns).max(0.0),
        DagGateOp::Measure => target.measure_ns,
        DagGateOp::Cx | DagGateOp::Cz | DagGateOp::Swap | DagGateOp::Unitary2Q { .. } => {
            target.gate_2q_ns
        }
        _ => target.gate_1q_ns,
    }
}

fn op_label(op: &DagGateOp) -> String {
    match op {
        DagGateOp::H => "H".into(),
        DagGateOp::X => "X".into(),
        DagGateOp::Y => "Y".into(),
        DagGateOp::Z => "Z".into(),
        DagGateOp::S => "S".into(),
        DagGateOp::T => "T".into(),
        DagGateOp::Rx { .. } => "Rx".into(),
        DagGateOp::Ry { .. } => "Ry".into(),
        DagGateOp::Rz { .. } => "Rz".into(),
        DagGateOp::Cx => "CX".into(),
        DagGateOp::Cz => "CZ".into(),
        DagGateOp::Swap => "SWAP".into(),
        DagGateOp::Unitary2Q { .. } => "U2Q".into(),
        DagGateOp::Delay { .. } => "Delay".into(),
        DagGateOp::Barrier => "Barrier".into(),
        DagGateOp::Measure => "Measure".into(),
    }
}

/// Schedule every node in `dag` under ASAP or ALAP timing using `target` gate durations.
pub fn schedule_dag(
    dag: &DagCircuit,
    target: &HardwareTarget,
    mode: ScheduleMode,
) -> HardwareSchedule {
    let order = dag.topological_order();
    let n = dag.nodes.len();
    let mut start = vec![0.0_f64; n];
    let mut end = vec![0.0_f64; n];

    // Forward ASAP pass
    for &id in &order {
        let nd = &dag.nodes[id];
        let s = nd
            .predecessors
            .iter()
            .map(|&p| end[p])
            .fold(0.0_f64, f64::max);
        let dur = op_duration_ns(&nd.op, target);
        start[id] = s;
        end[id] = s + dur;
    }
    let makespan = end.iter().copied().fold(0.0_f64, f64::max);

    if mode == ScheduleMode::Alap {
        for &id in order.iter().rev() {
            let nd = &dag.nodes[id];
            let latest_end = if nd.successors.is_empty() {
                makespan
            } else {
                nd.successors
                    .iter()
                    .map(|&s| start[s])
                    .fold(makespan, f64::min)
            };
            let dur = op_duration_ns(&nd.op, target);
            end[id] = latest_end;
            start[id] = (latest_end - dur).max(0.0);
        }
    }

    let ops: Vec<ScheduledOp> = order
        .iter()
        .map(|&id| ScheduledOp {
            node_id: id,
            start_ns: start[id],
            end_ns: end[id],
            qubits: dag.nodes[id].qubits.clone(),
            op_label: op_label(&dag.nodes[id].op),
        })
        .collect();

    // Extract idle windows per qubit between consecutive busy intervals
    let mut per_q: Vec<Vec<(f64, f64)>> = vec![Vec::new(); dag.num_qubits];
    for op in &ops {
        if op.end_ns > op.start_ns + 1e-9 {
            for &q in &op.qubits {
                per_q[q].push((op.start_ns, op.end_ns));
            }
        }
    }
    let mut idle_windows = Vec::new();
    for (q, intervals) in per_q.iter_mut().enumerate() {
        intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cur = 0.0_f64;
        for &(s, e) in intervals.iter() {
            if s > cur + 1e-6 {
                idle_windows.push(IdleWindow {
                    qubit: q,
                    start_ns: cur,
                    end_ns: s,
                    duration_ns: s - cur,
                });
            }
            cur = cur.max(e);
        }
        if makespan > cur + 1e-6 && !intervals.is_empty() {
            idle_windows.push(IdleWindow {
                qubit: q,
                start_ns: cur,
                end_ns: makespan,
                duration_ns: makespan - cur,
            });
        }
    }

    HardwareSchedule {
        mode,
        makespan_ns: makespan,
        ops,
        idle_windows,
    }
}

/// Insert logically-identity Dynamical Decoupling (`XX` or `XY4`) pulse trains into
/// idle gaps exceeding the sequence duration + slack.
pub fn pass_insert_dynamical_decoupling(
    dag: &DagCircuit,
    target: &HardwareTarget,
    mode: ScheduleMode,
    dd_kind: DynamicalDecouplingKind,
) -> Result<(DagCircuit, usize), String> {
    if dd_kind == DynamicalDecouplingKind::None {
        return Ok((dag.clone(), 0));
    }
    let sched = schedule_dag(dag, target, mode);
    let pulse_seq: Vec<DagGateOp> = match dd_kind {
        DynamicalDecouplingKind::Xx => vec![DagGateOp::X, DagGateOp::X],
        DynamicalDecouplingKind::Xy4 => {
            vec![DagGateOp::X, DagGateOp::Y, DagGateOp::X, DagGateOp::Y]
        }
        DynamicalDecouplingKind::None => vec![],
    };
    let seq_dur_ns = (pulse_seq.len() as f64) * target.gate_1q_ns;
    let min_gap = seq_dur_ns + 2.0 * target.gate_1q_ns;

    // Group qualifying idle windows by (start_ns, qubit) and emit them in chronological order
    let mut events: Vec<(f64, bool, usize, Option<usize>)> = Vec::new();
    // tuple: (time_ns, is_dd, id_or_window_idx, qubit_opt)
    for (idx, w) in sched.idle_windows.iter().enumerate() {
        if w.duration_ns >= min_gap {
            events.push((w.start_ns + 1e-4, true, idx, Some(w.qubit)));
        }
    }
    for op in &sched.ops {
        events.push((op.start_ns, false, op.node_id, None));
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

    let mut out = DagCircuit::new(dag.num_qubits);
    let mut sequences_inserted = 0usize;
    for (_, is_dd, idx, q_opt) in events {
        if is_dd {
            let w = &sched.idle_windows[idx];
            let q = q_opt.unwrap();
            let slack = (w.duration_ns - seq_dur_ns) / ((pulse_seq.len() + 1) as f64);
            for gate in &pulse_seq {
                if slack > 1e-6 {
                    out.add_op(DagGateOp::Delay { duration_ns: slack }, vec![q])?;
                }
                out.add_op(gate.clone(), vec![q])?;
            }
            if slack > 1e-6 {
                out.add_op(DagGateOp::Delay { duration_ns: slack }, vec![q])?;
            }
            sequences_inserted += 1;
        } else {
            let nd = &dag.nodes[idx];
            out.add_op(nd.op.clone(), nd.qubits.clone())?;
        }
    }

    Ok((out, sequences_inserted))
}

// ---------------------------------------------------------------------------
// Pass 7: Sparse Pauli-Lindblad Noise Channel Model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparsePauliGenerator {
    /// Local support `(physical_qubit, 'X' | 'Y' | 'Z')`.
    pub support: Vec<(usize, char)>,
    /// Lindblad decay rate $\lambda_k$ (per ns).
    pub rate_per_ns: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparsePauliLindbladModel {
    pub generators: Vec<SparsePauliGenerator>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PauliLindbladNoiseSummary {
    pub generator_count: usize,
    pub total_hazard_gamma: f64,
    pub estimated_circuit_fidelity: f64,
    pub max_term_error_prob: f64,
}

impl SparsePauliLindbladModel {
    /// Calibrate a sparse hardware-local Pauli-Lindblad noise model directly from
    /// `target`'s per-qubit $T_1/T_2$ coherence times and per-edge 2Q error rates.
    pub fn from_hardware_target(target: &HardwareTarget) -> Self {
        let mut gens = Vec::new();
        for q in 0..target.num_qubits {
            let t1_ns = target.qubit_t1_us.get(q).copied().unwrap_or(100.0) * 1e3;
            let t2_ns = target.qubit_t2_us.get(q).copied().unwrap_or(120.0) * 1e3;
            let rate_xy = (1.0 / (4.0 * t1_ns.max(1.0))).max(1e-9);
            let rate_z = ((1.0 / (2.0 * t2_ns.max(1.0))) - rate_xy).max(1e-9);
            gens.push(SparsePauliGenerator {
                support: vec![(q, 'X')],
                rate_per_ns: rate_xy,
            });
            gens.push(SparsePauliGenerator {
                support: vec![(q, 'Y')],
                rate_per_ns: rate_xy,
            });
            gens.push(SparsePauliGenerator {
                support: vec![(q, 'Z')],
                rate_per_ns: rate_z,
            });
        }
        // Sparse 2-qubit ZZ crosstalk & depolarizing edge generators along hardware couplers
        for &(u, v) in &target.edges {
            let eps = target.edge_error(u, v).clamp(1e-6, 0.25);
            let edge_rate = -0.5 * (1.0 - 2.0 * eps).max(1e-6).ln() / target.gate_2q_ns.max(1.0);
            gens.push(SparsePauliGenerator {
                support: vec![(u, 'Z'), (v, 'Z')],
                rate_per_ns: edge_rate * 0.5,
            });
            gens.push(SparsePauliGenerator {
                support: vec![(u, 'X'), (v, 'X')],
                rate_per_ns: edge_rate * 0.25,
            });
            gens.push(SparsePauliGenerator {
                support: vec![(u, 'Y'), (v, 'Y')],
                rate_per_ns: edge_rate * 0.25,
            });
        }
        Self { generators: gens }
    }

    /// Evaluate exact sparse Pauli-Lindblad error channel over a scheduled circuit.
    pub fn evaluate_schedule(&self, sched: &HardwareSchedule) -> PauliLindbladNoiseSummary {
        let mut total_gamma = 0.0_f64;
        let mut max_p = 0.0_f64;
        let t_total = sched.makespan_ns.max(1.0);

        // Single-qubit decoherence integrates over circuit makespan; 2Q edge generators act during 2Q gates
        let mut edge_busy_ns: BTreeMap<(usize, usize), f64> = BTreeMap::new();
        for op in &sched.ops {
            if op.qubits.len() == 2 {
                let k = (
                    op.qubits[0].min(op.qubits[1]),
                    op.qubits[0].max(op.qubits[1]),
                );
                *edge_busy_ns.entry(k).or_insert(0.0) += (op.end_ns - op.start_ns).max(0.0);
            }
        }

        for gen in &self.generators {
            let dt = if gen.support.len() == 1 {
                t_total
            } else {
                let a = gen.support[0].0;
                let b = gen.support[1].0;
                let k = (a.min(b), a.max(b));
                edge_busy_ns.get(&k).copied().unwrap_or(0.0)
            };
            let lam_t = (gen.rate_per_ns * dt).max(0.0);
            let p_k = 0.5 * (1.0 - (-2.0 * lam_t).exp());
            total_gamma += lam_t;
            if p_k > max_p {
                max_p = p_k;
            }
        }

        PauliLindbladNoiseSummary {
            generator_count: self.generators.len(),
            total_hazard_gamma: total_gamma,
            estimated_circuit_fidelity: (-2.0 * total_gamma).exp(),
            max_term_error_prob: max_p,
        }
    }
}

// ---------------------------------------------------------------------------
// Composable Transpiler Pass Manager & Built-in Presets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranspileConfig {
    pub try_vf2_layout: bool,
    pub run_kak_decompose: bool,
    pub consolidate_1q_euler: bool,
    pub schedule_mode: ScheduleMode,
    pub dd_kind: DynamicalDecouplingKind,
}

impl Default for TranspileConfig {
    fn default() -> Self {
        Self {
            try_vf2_layout: true,
            run_kak_decompose: true,
            consolidate_1q_euler: true,
            schedule_mode: ScheduleMode::Alap,
            dd_kind: DynamicalDecouplingKind::Xy4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranspileReport {
    pub target_name: String,
    pub used_vf2: bool,
    pub initial_layout: Vec<usize>,
    pub final_layout: Vec<usize>,
    pub swaps_inserted: usize,
    pub input_gate_count: usize,
    pub output_gate_count: usize,
    pub output_cx_count: usize,
    pub output_depth: usize,
    pub dd_sequences_inserted: usize,
    pub makespan_ns: f64,
    pub all_2q_hardware_adjacent: bool,
    pub state_equivalence_fidelity: Option<f64>,
    pub pauli_lindblad: PauliLindbladNoiseSummary,
}

/// Run the full composable hardware-aware quantum transpiler pipeline.
pub fn transpile_circuit(
    dag: &DagCircuit,
    target: &HardwareTarget,
    cfg: &TranspileConfig,
) -> Result<(DagCircuit, HardwareSchedule, TranspileReport), String> {
    let input_gates = dag.nodes.len();
    let routed_res = sabre_layout_and_route(dag, target, cfg.try_vf2_layout)?;
    let mut cur = routed_res.routed_dag;

    if cfg.run_kak_decompose {
        cur = pass_kak_decompose(&cur)?;
    }
    if cfg.consolidate_1q_euler {
        cur = pass_consolidate_1q_euler(&cur)?;
    }
    let (cur_dd, dd_count) =
        pass_insert_dynamical_decoupling(&cur, target, cfg.schedule_mode, cfg.dd_kind)?;
    let sched = schedule_dag(&cur_dd, target, cfg.schedule_mode);
    let pl_model = SparsePauliLindbladModel::from_hardware_target(target);
    let pauli_lindblad = pl_model.evaluate_schedule(&sched);

    let all_adj = cur_dd
        .nodes
        .iter()
        .filter(|n| n.op.is_2q() && n.qubits.len() == 2)
        .all(|n| target.is_adjacent(n.qubits[0], n.qubits[1]));

    let state_fid = if dag.num_qubits <= 7 && cur_dd.num_qubits <= 7 {
        let psi_in = dag.simulate_statevector()?;
        let psi_out = cur_dd.simulate_statevector()?;
        Some(statevector_fidelity_with_layout(
            &psi_in,
            &psi_out,
            dag.num_qubits,
            &routed_res.final_layout,
        ))
    } else {
        None
    };

    let report = TranspileReport {
        target_name: target.name.clone(),
        used_vf2: routed_res.used_vf2,
        initial_layout: routed_res.initial_layout,
        final_layout: routed_res.final_layout,
        swaps_inserted: routed_res.swaps_inserted,
        input_gate_count: input_gates,
        output_gate_count: cur_dd.nodes.len(),
        output_cx_count: cur_dd.count_cx_gates(),
        output_depth: cur_dd.depth(),
        dd_sequences_inserted: dd_count,
        makespan_ns: sched.makespan_ns,
        all_2q_hardware_adjacent: all_adj,
        state_equivalence_fidelity: state_fid,
        pauli_lindblad,
    };

    Ok((cur_dd, sched, report))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "presetKind", rename_all = "snake_case")]
pub enum QuantumTranspilePresetReport {
    FullTranspile {
        preset: String,
        report: TranspileReport,
    },
    KakBench {
        preset: String,
        product_cx: usize,
        cz_cx: usize,
        iswap_cx: usize,
        swap_cx: usize,
        max_reconstruction_distance: f64,
    },
}

/// Execute built-in V2-5.1 quantum transpiler & KAK benchmark presets.
pub fn run_quantum_transpile_preset(preset: &str) -> Result<QuantumTranspilePresetReport, String> {
    match preset {
        "sabre_heavy_hex" => {
            // 5-qubit GHZ + long-range entangling ring on 7-qubit heavy-hex (requires SABRE SWAPs)
            let mut dag = DagCircuit::new(5);
            dag.add_op(DagGateOp::H, vec![0])?;
            dag.add_op(DagGateOp::Rz { theta: 0.35 }, vec![0])?;
            dag.add_op(DagGateOp::Rx { theta: 0.25 }, vec![0])?;
            dag.add_op(DagGateOp::Cx, vec![0, 4])?;
            dag.add_op(DagGateOp::Cx, vec![4, 2])?;
            dag.add_op(DagGateOp::Cx, vec![2, 1])?;
            dag.add_op(DagGateOp::Cx, vec![1, 3])?;
            dag.add_op(DagGateOp::Cx, vec![3, 0])?;
            let target = HardwareTarget::heavy_hex_7q();
            let (_, _, report) = transpile_circuit(&dag, &target, &TranspileConfig::default())?;
            Ok(QuantumTranspilePresetReport::FullTranspile {
                preset: preset.into(),
                report,
            })
        }
        "vf2_zero_swap" => {
            // 4-qubit star graph centered on logical q0 -> exact 0-SWAP VF2 match onto heavy-hex node 1 or 5
            let mut dag = DagCircuit::new(4);
            dag.add_op(DagGateOp::H, vec![0])?;
            dag.add_op(DagGateOp::Cx, vec![0, 1])?;
            dag.add_op(DagGateOp::Cx, vec![0, 2])?;
            dag.add_op(DagGateOp::Cx, vec![0, 3])?;
            dag.add_op(DagGateOp::Ry { theta: 0.7 }, vec![3])?;
            let target = HardwareTarget::heavy_hex_7q();
            let (_, _, report) = transpile_circuit(&dag, &target, &TranspileConfig::default())?;
            Ok(QuantumTranspilePresetReport::FullTranspile {
                preset: preset.into(),
                report,
            })
        }
        "kak_decompose_demo" => {
            let prod = mat4_kron(&mat2_rx(0.7), &mat2_ry(-1.1));
            let k_prod = kak_decompose_2q(&prod, 0, 1);
            let k_cz = kak_decompose_2q(&mat4_cz(), 0, 1);
            let k_iswap = kak_decompose_2q(&mat4_iswap(), 0, 1);
            let k_swap = kak_decompose_2q(&mat4_swap(), 0, 1);
            let max_d = k_prod
                .reconstruction_distance
                .max(k_cz.reconstruction_distance)
                .max(k_iswap.reconstruction_distance)
                .max(k_swap.reconstruction_distance);
            Ok(QuantumTranspilePresetReport::KakBench {
                preset: preset.into(),
                product_cx: k_prod.cx_count,
                cz_cx: k_cz.cx_count,
                iswap_cx: k_iswap.cx_count,
                swap_cx: k_swap.cx_count,
                max_reconstruction_distance: max_d,
            })
        }
        other => Err(format!("unsupported quantumTranspile preset '{other}'")),
    }
}
