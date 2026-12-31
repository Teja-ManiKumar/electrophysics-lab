//! TODO V2-5.2 — Multi-Qubit Gate Fusion (2Q–4Q), Safe SoA SIMD Vectorization
//! (with Scalar WASM Fallback), and Monte Carlo Quantum-Trajectory Unravelling.
//!
//! Scales noisy circuit simulation past the 6-qubit interactive density-matrix cap to
//! 16–20+ qubits on desktop while honoring `#![forbid(unsafe_code)]`, `ep-core` arena
//! admission gating, and `wasm32-unknown-unknown` compatibility.

use crate::dag_transpiler::{DagCircuit, DagGateOp};
use ep_core::admission::{AdmissionController, AdmissionDecision, AdmissionRequest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Admission Gating (Statevector Memory Budget via ep-core Arena)
// ---------------------------------------------------------------------------

/// Working-set bytes for a split-SoA statevector (`re` + `im` `f64` arrays = `16 * 2^n` bytes).
/// For 20 qubits this is 16 MiB; for 24 qubits this is 256 MiB (fits the 512 MiB arena cap).
pub fn statevector_working_set_bytes(n_qubits: usize) -> Option<u64> {
    if n_qubits > 30 {
        return None;
    }
    let dim = 1u64.checked_shl(n_qubits as u32)?;
    dim.checked_mul(16)
}

/// Admit a statevector / quantum-trajectory simulation through `ep-core`'s arena budget.
pub fn admit_statevector_trajectory(
    controller: &AdmissionController,
    n_qubits: usize,
) -> AdmissionDecision {
    if n_qubits == 0 {
        return AdmissionDecision {
            admitted: false,
            reason: "quantum trajectory: nQubits must be >= 1".into(),
        };
    }
    let Some(bytes) = statevector_working_set_bytes(n_qubits) else {
        return AdmissionDecision {
            admitted: false,
            reason: format!(
                "quantum trajectory: {n_qubits} qubits exceeds statevector shift ceiling (use MPS or Pauli-frame path)"
            ),
        };
    };
    controller.admit(&AdmissionRequest::Arena { bytes })
}

/// Largest qubit count whose statevector fits inside `controller`'s arena budget.
pub fn trajectory_max_qubits(controller: &AdmissionController) -> usize {
    (1..=30)
        .take_while(|&n| admit_statevector_trajectory(controller, n).admitted)
        .last()
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Execution Backend Selection (Native 4-Wide SoA SIMD vs Scalar WASM Fallback)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimdBackend {
    NativeSoaVector4,
    WasmScalarFallback,
}

impl SimdBackend {
    pub fn default_for_target() -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            Self::WasmScalarFallback
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::NativeSoaVector4
        }
    }
}

// ---------------------------------------------------------------------------
// Multi-Qubit Gate Fusion (2Q–4Q Dense Unitary Block Synthesis)
// ---------------------------------------------------------------------------

/// A fused unitary operator acting on `qubits` (`1..=4` sorted physical/logical indices).
/// Matrix entries are stored in row-major order over the local subspace where
/// `qubits[0]` is the least-significant local bit (`bit 0`) and `qubits[k-1]` is the MSB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FusedGateBlock {
    pub qubits: Vec<usize>,
    pub dim: usize,
    pub original_gate_count: usize,
    pub mat_re: Vec<f64>,
    pub mat_im: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateFusionReport {
    pub max_fusion_qubits: usize,
    pub original_gate_count: usize,
    pub fused_block_count: usize,
    pub max_block_qubits: usize,
    pub compression_ratio: f64,
}

#[derive(Debug, Clone)]
enum ExtractedGate {
    OneQ {
        q: usize,
        re: [f64; 4],
        im: [f64; 4],
    },
    TwoQ {
        q0: usize,
        q1: usize,
        re: [f64; 16],
        im: [f64; 16],
    },
}

impl ExtractedGate {
    fn qubits(&self) -> Vec<usize> {
        match *self {
            Self::OneQ { q, .. } => vec![q],
            Self::TwoQ { q0, q1, .. } => vec![q0, q1],
        }
    }
}

fn extract_unitary_gates(dag: &DagCircuit) -> Vec<ExtractedGate> {
    let mut gates = Vec::new();
    for id in dag.topological_order() {
        let nd = &dag.nodes[id];
        if let Some(m2) = nd.op.to_mat2() {
            gates.push(ExtractedGate::OneQ {
                q: nd.qubits[0],
                re: [m2[0][0].re, m2[0][1].re, m2[1][0].re, m2[1][1].re],
                im: [m2[0][0].im, m2[0][1].im, m2[1][0].im, m2[1][1].im],
            });
        } else if let Some(m4) = nd.op.to_mat4() {
            let mut re = [0.0_f64; 16];
            let mut im = [0.0_f64; 16];
            for r in 0..4 {
                for c in 0..4 {
                    re[r * 4 + c] = m4[r][c].re;
                    im[r * 4 + c] = m4[r][c].im;
                }
            }
            gates.push(ExtractedGate::TwoQ {
                q0: nd.qubits[0],
                q1: nd.qubits[1],
                re,
                im,
            });
        }
    }
    gates
}

fn build_fused_block(cluster: &[ExtractedGate], sorted_qubits: Vec<usize>) -> FusedGateBlock {
    let k = sorted_qubits.len();
    let dim = 1usize << k;
    let mut mat_re = vec![0.0_f64; dim * dim];
    let mut mat_im = vec![0.0_f64; dim * dim];
    for i in 0..dim {
        mat_re[i * dim + i] = 1.0;
    }

    let local_pos = |q: usize| -> usize {
        sorted_qubits
            .iter()
            .position(|&x| x == q)
            .expect("qubit must be in cluster")
    };

    for g in cluster {
        match g {
            ExtractedGate::OneQ { q, re, im } => {
                let bit = 1usize << local_pos(*q);
                // Left-multiply matrix columns by 2x2 gate U: M <- U * M
                for row in 0..dim {
                    if (row & bit) != 0 {
                        continue;
                    }
                    let r0 = row;
                    let r1 = row | bit;
                    let off0 = r0 * dim;
                    let off1 = r1 * dim;
                    for col in 0..dim {
                        let a_re = mat_re[off0 + col];
                        let a_im = mat_im[off0 + col];
                        let b_re = mat_re[off1 + col];
                        let b_im = mat_im[off1 + col];

                        mat_re[off0 + col] =
                            re[0] * a_re - im[0] * a_im + re[1] * b_re - im[1] * b_im;
                        mat_im[off0 + col] =
                            re[0] * a_im + im[0] * a_re + re[1] * b_im + im[1] * b_re;
                        mat_re[off1 + col] =
                            re[2] * a_re - im[2] * a_im + re[3] * b_re - im[3] * b_im;
                        mat_im[off1 + col] =
                            re[2] * a_im + im[2] * a_re + re[3] * b_im + im[3] * b_re;
                    }
                }
            }
            ExtractedGate::TwoQ { q0, q1, re, im } => {
                // In DagCircuit convention: q0 is MSB (bit 1 of 4x4 index), q1 is LSB (bit 0)
                let b0 = 1usize << local_pos(*q0);
                let b1 = 1usize << local_pos(*q1);
                for row in 0..dim {
                    if (row & b0) != 0 || (row & b1) != 0 {
                        continue;
                    }
                    let rows = [row, row | b1, row | b0, row | b0 | b1];
                    for col in 0..dim {
                        let v_re = [
                            mat_re[rows[0] * dim + col],
                            mat_re[rows[1] * dim + col],
                            mat_re[rows[2] * dim + col],
                            mat_re[rows[3] * dim + col],
                        ];
                        let v_im = [
                            mat_im[rows[0] * dim + col],
                            mat_im[rows[1] * dim + col],
                            mat_im[rows[2] * dim + col],
                            mat_im[rows[3] * dim + col],
                        ];
                        for (r_idx, &r_row) in rows.iter().enumerate() {
                            let mut acc_re = 0.0;
                            let mut acc_im = 0.0;
                            for c_idx in 0..4 {
                                let ur = re[r_idx * 4 + c_idx];
                                let ui = im[r_idx * 4 + c_idx];
                                acc_re += ur * v_re[c_idx] - ui * v_im[c_idx];
                                acc_im += ur * v_im[c_idx] + ui * v_re[c_idx];
                            }
                            mat_re[r_row * dim + col] = acc_re;
                            mat_im[r_row * dim + col] = acc_im;
                        }
                    }
                }
            }
        }
    }

    FusedGateBlock {
        qubits: sorted_qubits,
        dim,
        original_gate_count: cluster.len(),
        mat_re,
        mat_im,
    }
}

/// Greedily fuse sequential 1Q/2Q gates in `dag` into `max_fusion_qubits`-qubit dense blocks (`2..=4`).
pub fn fuse_dag_gates(
    dag: &DagCircuit,
    max_fusion_qubits: usize,
) -> (Vec<FusedGateBlock>, GateFusionReport) {
    let cap = max_fusion_qubits.clamp(1, 4);
    let gates = extract_unitary_gates(dag);
    let orig_count = gates.len();
    let mut blocks = Vec::new();
    let mut cur_cluster: Vec<ExtractedGate> = Vec::new();
    let mut cur_qubits: Vec<usize> = Vec::new();

    for g in gates {
        let gq = g.qubits();
        let mut union = cur_qubits.clone();
        for &q in &gq {
            if !union.contains(&q) {
                union.push(q);
            }
        }
        union.sort_unstable();

        if union.len() <= cap {
            cur_qubits = union;
            cur_cluster.push(g);
        } else {
            if !cur_cluster.is_empty() {
                blocks.push(build_fused_block(&cur_cluster, cur_qubits));
                cur_cluster.clear();
            }
            cur_qubits = gq;
            cur_qubits.sort_unstable();
            cur_qubits.dedup();
            cur_cluster.push(g);
        }
    }
    if !cur_cluster.is_empty() {
        blocks.push(build_fused_block(&cur_cluster, cur_qubits));
    }

    let max_blk_q = blocks.iter().map(|b| b.qubits.len()).max().unwrap_or(0);
    let ratio = if blocks.is_empty() {
        1.0
    } else {
        (orig_count as f64) / (blocks.len() as f64)
    };

    let report = GateFusionReport {
        max_fusion_qubits: cap,
        original_gate_count: orig_count,
        fused_block_count: blocks.len(),
        max_block_qubits: max_blk_q,
        compression_ratio: ratio,
    };
    (blocks, report)
}

// ---------------------------------------------------------------------------
// Safe Split-SoA Statevector Engine (4-Wide SIMD Microkernel + Scalar Fallback)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SoaStatevector {
    pub num_qubits: usize,
    pub re: Vec<f64>,
    pub im: Vec<f64>,
    pub backend: SimdBackend,
}

impl SoaStatevector {
    /// Allocate $|0\dots0\rangle$ after fail-closed admission check through `ep-core`.
    pub fn new_admitted(
        controller: &AdmissionController,
        num_qubits: usize,
        backend: SimdBackend,
    ) -> Result<Self, String> {
        let dec = admit_statevector_trajectory(controller, num_qubits);
        if !dec.admitted {
            return Err(dec.reason);
        }
        let dim = 1usize << num_qubits;
        let mut re = vec![0.0_f64; dim];
        let im = vec![0.0_f64; dim];
        re[0] = 1.0;
        Ok(Self {
            num_qubits,
            re,
            im,
            backend,
        })
    }

    pub fn reset_zero(&mut self) {
        self.re.fill(0.0);
        self.im.fill(0.0);
        self.re[0] = 1.0;
    }

    /// Apply a 1-qubit 2x2 complex operator using either the 4-wide SoA SIMD microkernel
    /// (on contiguous stride >= 4 blocks) or the scalar fallback.
    pub fn apply_1q(&mut self, q: usize, u_re: [f64; 4], u_im: [f64; 4]) {
        let dim = self.re.len();
        let bit = 1usize << q;
        let step = bit << 1;

        if self.backend == SimdBackend::NativeSoaVector4 && bit >= 4 {
            let (u00r, u01r, u10r, u11r) = (u_re[0], u_re[1], u_re[2], u_re[3]);
            let (u00i, u01i, u10i, u11i) = (u_im[0], u_im[1], u_im[2], u_im[3]);

            for base in (0..dim).step_by(step) {
                let (re_blk0, re_blk1) = self.re[base..(base + step)].split_at_mut(bit);
                let (im_blk0, im_blk1) = self.im[base..(base + step)].split_at_mut(bit);
                let (r0_chunks, _) = re_blk0.as_chunks_mut::<4>();
                let (r1_chunks, _) = re_blk1.as_chunks_mut::<4>();
                let (i0_chunks, _) = im_blk0.as_chunks_mut::<4>();
                let (i1_chunks, _) = im_blk1.as_chunks_mut::<4>();

                for (((a_r, b_r), a_i), b_i) in r0_chunks
                    .iter_mut()
                    .zip(r1_chunks.iter_mut())
                    .zip(i0_chunks.iter_mut())
                    .zip(i1_chunks.iter_mut())
                {
                    let mut nr0 = [0.0_f64; 4];
                    let mut ni0 = [0.0_f64; 4];
                    let mut nr1 = [0.0_f64; 4];
                    let mut ni1 = [0.0_f64; 4];
                    for lane in 0..4 {
                        let ar = a_r[lane];
                        let ai = a_i[lane];
                        let br = b_r[lane];
                        let bi = b_i[lane];
                        nr0[lane] = u00r * ar - u00i * ai + u01r * br - u01i * bi;
                        ni0[lane] = u00r * ai + u00i * ar + u01r * bi + u01i * br;
                        nr1[lane] = u10r * ar - u10i * ai + u11r * br - u11i * bi;
                        ni1[lane] = u10r * ai + u10i * ar + u11r * bi + u11i * br;
                    }
                    *a_r = nr0;
                    *a_i = ni0;
                    *b_r = nr1;
                    *b_i = ni1;
                }
            }
        } else {
            for base in (0..dim).step_by(step) {
                for off in 0..bit {
                    let i0 = base + off;
                    let i1 = i0 | bit;
                    let ar = self.re[i0];
                    let ai = self.im[i0];
                    let br = self.re[i1];
                    let bi = self.im[i1];
                    self.re[i0] = u_re[0] * ar - u_im[0] * ai + u_re[1] * br - u_im[1] * bi;
                    self.im[i0] = u_re[0] * ai + u_im[0] * ar + u_re[1] * bi + u_im[1] * br;
                    self.re[i1] = u_re[2] * ar - u_im[2] * ai + u_re[3] * br - u_im[3] * bi;
                    self.im[i1] = u_re[2] * ai + u_im[2] * ar + u_re[3] * bi + u_im[3] * br;
                }
            }
        }
    }

    /// Apply a fused 1Q–4Q dense unitary block. When `backend == NativeSoaVector4` and the
    /// lowest qubit in the block is `>= 2`, processes 4 consecutive outer basis states at a time
    /// in fixed `[f64; 4]` SIMD lanes.
    pub fn apply_fused_block(&mut self, block: &FusedGateBlock) {
        let k = block.qubits.len();
        if k == 1 {
            self.apply_1q(
                block.qubits[0],
                [
                    block.mat_re[0],
                    block.mat_re[1],
                    block.mat_re[2],
                    block.mat_re[3],
                ],
                [
                    block.mat_im[0],
                    block.mat_im[1],
                    block.mat_im[2],
                    block.mat_im[3],
                ],
            );
            return;
        }

        let m = block.dim;
        debug_assert!(m <= 16);
        let dim = self.re.len();

        // Precompute local index offsets for all 0..m basis states of `block.qubits`
        let mut local_offs = [0usize; 16];
        for (loc, slot) in local_offs.iter_mut().enumerate().take(m) {
            let mut off = 0usize;
            for (bit_idx, &q) in block.qubits.iter().enumerate() {
                if ((loc >> bit_idx) & 1) != 0 {
                    off |= 1usize << q;
                }
            }
            *slot = off;
        }

        // Collect all non-target qubit bit masks so we iterate over exactly 2^(n-k) outer indices
        let mut outer_bits = Vec::with_capacity(self.num_qubits - k);
        for q in 0..self.num_qubits {
            if !block.qubits.contains(&q) {
                outer_bits.push(1usize << q);
            }
        }

        let lowest_q = block.qubits[0];
        let can_simd4 =
            self.backend == SimdBackend::NativeSoaVector4 && lowest_q >= 2 && outer_bits.len() >= 2;

        if can_simd4 {
            // Since lowest_q >= 2, bits 0 and 1 are outer bits -> 4 contiguous indices (base..base+4)
            let high_outer_bits = &outer_bits[2..];
            let high_count = 1usize << high_outer_bits.len();
            let mut in_re = [[0.0_f64; 4]; 16];
            let mut in_im = [[0.0_f64; 4]; 16];

            for h in 0..high_count {
                let mut base = 0usize;
                for (b_idx, &mask) in high_outer_bits.iter().enumerate() {
                    if ((h >> b_idx) & 1) != 0 {
                        base |= mask;
                    }
                }
                for (loc, &off) in local_offs.iter().enumerate().take(m) {
                    let p = base | off;
                    in_re[loc] = [self.re[p], self.re[p + 1], self.re[p + 2], self.re[p + 3]];
                    in_im[loc] = [self.im[p], self.im[p + 1], self.im[p + 2], self.im[p + 3]];
                }
                for (r, &off_r) in local_offs.iter().enumerate().take(m) {
                    let mut acc_r = [0.0_f64; 4];
                    let mut acc_i = [0.0_f64; 4];
                    let row_off = r * m;
                    for c in 0..m {
                        let mr = block.mat_re[row_off + c];
                        let mi = block.mat_im[row_off + c];
                        if mr == 0.0 && mi == 0.0 {
                            continue;
                        }
                        let vr = in_re[c];
                        let vi = in_im[c];
                        for lane in 0..4 {
                            acc_r[lane] += mr * vr[lane] - mi * vi[lane];
                            acc_i[lane] += mr * vi[lane] + mi * vr[lane];
                        }
                    }
                    let p = base | off_r;
                    self.re[p..(p + 4)].copy_from_slice(&acc_r);
                    self.im[p..(p + 4)].copy_from_slice(&acc_i);
                }
            }
        } else {
            let outer_count = 1usize << outer_bits.len();
            let mut in_re = [0.0_f64; 16];
            let mut in_im = [0.0_f64; 16];
            for o in 0..outer_count {
                let mut base = 0usize;
                for (b_idx, &mask) in outer_bits.iter().enumerate() {
                    if ((o >> b_idx) & 1) != 0 {
                        base |= mask;
                    }
                }
                for (loc, &off) in local_offs.iter().enumerate().take(m) {
                    let p = base | off;
                    in_re[loc] = self.re[p];
                    in_im[loc] = self.im[p];
                }
                for (r, &off_r) in local_offs.iter().enumerate().take(m) {
                    let mut acc_r = 0.0;
                    let mut acc_i = 0.0;
                    let row_off = r * m;
                    for c in 0..m {
                        let mr = block.mat_re[row_off + c];
                        let mi = block.mat_im[row_off + c];
                        acc_r += mr * in_re[c] - mi * in_im[c];
                        acc_i += mr * in_im[c] + mi * in_re[c];
                    }
                    let p = base | off_r;
                    self.re[p] = acc_r;
                    self.im[p] = acc_i;
                }
            }
            let _ = dim;
        }
    }

    /// Execute every unitary gate in `dag` directly (unfused baseline).
    pub fn apply_dag_unfused(&mut self, dag: &DagCircuit) {
        let (blocks, _) = fuse_dag_gates(dag, 1);
        for blk in &blocks {
            self.apply_fused_block(blk);
        }
    }

    /// Probability $P(q = 1)$ for qubit `q`.
    pub fn prob_one(&self, q: usize) -> f64 {
        let bit = 1usize << q;
        let mut p1 = 0.0;
        for i in 0..self.re.len() {
            if (i & bit) != 0 {
                p1 += self.re[i] * self.re[i] + self.im[i] * self.im[i];
            }
        }
        p1
    }

    /// Expectation value $\langle Z_q \rangle = 1 - 2 P(q = 1)$.
    pub fn expectation_z(&self, q: usize) -> f64 {
        1.0 - 2.0 * self.prob_one(q)
    }

    /// Overlap fidelity $|\langle \psi | \phi \rangle|^2$ with another `SoaStatevector`.
    pub fn fidelity(&self, other: &Self) -> f64 {
        let mut acc_r = 0.0;
        let mut acc_i = 0.0;
        for i in 0..self.re.len().min(other.re.len()) {
            acc_r += self.re[i] * other.re[i] + self.im[i] * other.im[i];
            acc_i += self.re[i] * other.im[i] - self.im[i] * other.re[i];
        }
        acc_r * acc_r + acc_i * acc_i
    }

    /// Apply a Kraus quantum-jump amplitude damping step ($T_1$) on qubit `q` with decay probability `gamma`.
    /// Returns `true` if a quantum jump $|1\rangle \to |0\rangle$ occurred.
    pub fn apply_amplitude_damping_jump(
        &mut self,
        q: usize,
        gamma: f64,
        rng: &mut SplitMix64,
    ) -> bool {
        let g = gamma.clamp(0.0, 1.0);
        if g <= 0.0 {
            return false;
        }
        let p1 = self.prob_one(q);
        let p_jump = g * p1;
        let r = rng.next_f64();
        let bit = 1usize << q;
        let dim = self.re.len();

        if r < p_jump && p_jump > 1e-15 {
            // Jump operator K1 = sqrt(g) * |0><1|, renormalized by 1/sqrt(p_jump) = 1/sqrt(g*p1) -> 1/sqrt(p1)
            let inv_norm = 1.0 / p1.sqrt().max(1e-15);
            for i in 0..dim {
                if (i & bit) == 0 {
                    let i1 = i | bit;
                    self.re[i] = self.re[i1] * inv_norm;
                    self.im[i] = self.im[i1] * inv_norm;
                    self.re[i1] = 0.0;
                    self.im[i1] = 0.0;
                }
            }
            true
        } else {
            // No-jump operator K0 = diag(1, sqrt(1 - g)), renormalized by 1/sqrt(1 - p_jump)
            let s1 = (1.0 - g).sqrt();
            let inv_norm = 1.0 / (1.0 - p_jump).sqrt().max(1e-15);
            let s0_n = inv_norm;
            let s1_n = s1 * inv_norm;
            for i in 0..dim {
                let scale = if (i & bit) != 0 { s1_n } else { s0_n };
                self.re[i] *= scale;
                self.im[i] *= scale;
            }
            false
        }
    }

    /// Apply a pure dephasing jump ($Z$ kick with probability `p_z`) on qubit `q`.
    pub fn apply_dephasing_jump(&mut self, q: usize, p_z: f64, rng: &mut SplitMix64) -> bool {
        let pz = p_z.clamp(0.0, 0.5);
        if pz <= 0.0 || rng.next_f64() >= pz {
            return false;
        }
        let bit = 1usize << q;
        for i in 0..self.re.len() {
            if (i & bit) != 0 {
                self.re[i] = -self.re[i];
                self.im[i] = -self.im[i];
            }
        }
        true
    }

    /// Apply a 1-qubit depolarizing Pauli jump (`X`, `Y`, or `Z` each with prob `p / 3`).
    pub fn apply_depolarizing_1q(&mut self, q: usize, p: f64, rng: &mut SplitMix64) -> bool {
        let p_c = p.clamp(0.0, 0.75);
        if p_c <= 0.0 {
            return false;
        }
        let r = rng.next_f64();
        if r >= p_c {
            return false;
        }
        let third = p_c / 3.0;
        if r < third {
            self.apply_1q(q, [0.0, 1.0, 1.0, 0.0], [0.0; 4]);
        } else if r < 2.0 * third {
            self.apply_1q(q, [0.0; 4], [0.0, -1.0, 1.0, 0.0]);
        } else {
            self.apply_1q(q, [1.0, 0.0, 0.0, -1.0], [0.0; 4]);
        }
        true
    }

    /// Sample a computational basis measurement bitstring from the current pure trajectory state.
    pub fn sample_bitstring(&self, rng: &mut SplitMix64) -> String {
        let r = rng.next_f64();
        let mut cdf = 0.0;
        let mut chosen = self.re.len().saturating_sub(1);
        for i in 0..self.re.len() {
            cdf += self.re[i] * self.re[i] + self.im[i] * self.im[i];
            if r <= cdf {
                chosen = i;
                break;
            }
        }
        let mut s = String::with_capacity(self.num_qubits);
        for q in (0..self.num_qubits).rev() {
            s.push(if ((chosen >> q) & 1) != 0 { '1' } else { '0' });
        }
        s
    }
}

// ---------------------------------------------------------------------------
// Deterministic Seeded PRNG (SplitMix64 — Zero Dependencies)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_f64(&mut self) -> f64 {
        // 53-bit uniform float in [0, 1)
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

// ---------------------------------------------------------------------------
// Monte Carlo Quantum-Trajectory Unravelling Runner
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrajectoryNoiseConfig {
    /// Amplitude damping probability per fused block / noise layer (`1 - exp(-dt/T1)`).
    pub amplitude_damping_gamma: f64,
    /// Pure dephasing Z-flip probability per fused block / noise layer.
    pub dephasing_prob: f64,
    /// Single-qubit depolarizing error probability per fused block on touched qubits.
    pub depolarizing_1q: f64,
}

impl Default for TrajectoryNoiseConfig {
    fn default() -> Self {
        Self {
            amplitude_damping_gamma: 0.004,
            dephasing_prob: 0.002,
            depolarizing_1q: 0.001,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrajectorySimConfig {
    pub max_fusion_qubits: usize,
    pub num_trajectories: usize,
    pub seed: u64,
    pub backend: SimdBackend,
    pub noise: TrajectoryNoiseConfig,
}

impl Default for TrajectorySimConfig {
    fn default() -> Self {
        Self {
            max_fusion_qubits: 4,
            num_trajectories: 64,
            seed: 42,
            backend: SimdBackend::default_for_target(),
            noise: TrajectoryNoiseConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrajectorySimReport {
    pub num_qubits: usize,
    pub working_set_bytes: u64,
    pub backend: SimdBackend,
    pub num_trajectories: usize,
    pub fusion: GateFusionReport,
    pub mean_p1: Vec<f64>,
    pub mean_z: Vec<f64>,
    pub total_quantum_jumps: usize,
    pub mean_jumps_per_trajectory: f64,
    pub top_bitstrings: BTreeMap<String, usize>,
}

/// Run admission-gated Monte Carlo quantum-trajectory unravelling with 2Q–4Q gate fusion
/// and SoA SIMD vectorization.
pub fn simulate_noisy_trajectories(
    controller: &AdmissionController,
    dag: &DagCircuit,
    cfg: &TrajectorySimConfig,
) -> Result<TrajectorySimReport, String> {
    if cfg.num_trajectories == 0 {
        return Err("num_trajectories must be >= 1".into());
    }
    if cfg.max_fusion_qubits > 6 {
        return Err(format!(
            "max_fusion_qubits must be in 1..=6, got {}",
            cfg.max_fusion_qubits
        ));
    }
    if cfg.max_fusion_qubits >= 5 {
        return simulate_noisy_trajectories_prefused_6q(controller, dag, cfg);
    }
    let bytes = statevector_working_set_bytes(dag.num_qubits).ok_or_else(|| {
        format!(
            "quantum trajectory: {} qubits exceeds shift ceiling",
            dag.num_qubits
        )
    })?;
    let mut sv = SoaStatevector::new_admitted(controller, dag.num_qubits, cfg.backend)?;
    let (blocks, fusion) = fuse_dag_gates(dag, cfg.max_fusion_qubits);

    let mut sum_p1 = vec![0.0_f64; dag.num_qubits];
    let mut sum_z = vec![0.0_f64; dag.num_qubits];
    let mut total_jumps = 0usize;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut rng = SplitMix64::new(cfg.seed);

    for _traj in 0..cfg.num_trajectories {
        sv.reset_zero();
        for blk in &blocks {
            sv.apply_fused_block(blk);
            for &q in &blk.qubits {
                if sv.apply_amplitude_damping_jump(q, cfg.noise.amplitude_damping_gamma, &mut rng) {
                    total_jumps += 1;
                }
                if sv.apply_dephasing_jump(q, cfg.noise.dephasing_prob, &mut rng) {
                    total_jumps += 1;
                }
                if sv.apply_depolarizing_1q(q, cfg.noise.depolarizing_1q, &mut rng) {
                    total_jumps += 1;
                }
            }
        }
        for q in 0..dag.num_qubits {
            let p1 = sv.prob_one(q);
            sum_p1[q] += p1;
            sum_z[q] += 1.0 - 2.0 * p1;
        }
        let bits = sv.sample_bitstring(&mut rng);
        *counts.entry(bits).or_insert(0) += 1;
    }

    let inv_n = 1.0 / (cfg.num_trajectories as f64);
    let mean_p1: Vec<f64> = sum_p1.into_iter().map(|v| v * inv_n).collect();
    let mean_z: Vec<f64> = sum_z.into_iter().map(|v| v * inv_n).collect();

    // Keep top 8 most frequent bitstrings for compact IPC telemetry
    let mut pairs: Vec<(String, usize)> = counts.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let top_bitstrings: BTreeMap<String, usize> = pairs.into_iter().take(8).collect();

    Ok(TrajectorySimReport {
        num_qubits: dag.num_qubits,
        working_set_bytes: bytes,
        backend: cfg.backend,
        num_trajectories: cfg.num_trajectories,
        fusion,
        mean_p1,
        mean_z,
        total_quantum_jumps: total_jumps,
        mean_jumps_per_trajectory: (total_jumps as f64) * inv_n,
        top_bitstrings,
    })
}

// ---------------------------------------------------------------------------
// Built-in Live Presets for V2-5.2
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "presetKind", rename_all = "snake_case")]
pub enum QuantumTrajectoryPresetReport {
    FusionParity {
        preset: String,
        num_qubits: usize,
        original_gates: usize,
        fused_2q_blocks: usize,
        fused_4q_blocks: usize,
        fidelity_4q_vs_unfused: f64,
        simd_vs_scalar_max_diff: f64,
    },
    NoisyTrajectory {
        preset: String,
        report: TrajectorySimReport,
        analytic_expected_p1_q0: Option<f64>,
    },
}

/// Build an n-qubit GHZ + entangling brickwork DAG for scaling and fusion tests.
pub fn build_ghz_brickwork_dag(n_qubits: usize) -> Result<DagCircuit, String> {
    let mut dag = DagCircuit::new(n_qubits);
    dag.add_op(DagGateOp::H, vec![0])?;
    for q in 0..(n_qubits - 1) {
        dag.add_op(DagGateOp::Cx, vec![q, q + 1])?;
        dag.add_op(DagGateOp::Rz { theta: 0.15 }, vec![q + 1])?;
    }
    Ok(dag)
}

/// Execute built-in V2-5.2 gate-fusion, SIMD parity, and 16-qubit noisy trajectory presets.
pub fn run_quantum_trajectory_preset(
    preset: &str,
) -> Result<QuantumTrajectoryPresetReport, String> {
    let ctrl = AdmissionController::new();
    match preset {
        "fusion_parity_4q" => {
            let mut dag = DagCircuit::new(6);
            for q in 0..6 {
                dag.add_op(DagGateOp::H, vec![q])?;
                dag.add_op(
                    DagGateOp::Ry {
                        theta: 0.31 + 0.17 * (q as f64),
                    },
                    vec![q],
                )?;
            }
            for &(a, b) in &[(0, 1), (1, 2), (2, 3), (0, 2), (3, 4), (4, 5), (3, 5)] {
                dag.add_op(DagGateOp::Cx, vec![a, b])?;
                dag.add_op(DagGateOp::Rz { theta: 0.27 }, vec![b])?;
                dag.add_op(DagGateOp::Rx { theta: -0.19 }, vec![a])?;
            }

            let mut sv_unfused =
                SoaStatevector::new_admitted(&ctrl, 6, SimdBackend::WasmScalarFallback)?;
            sv_unfused.apply_dag_unfused(&dag);

            let (blks2, rep2) = fuse_dag_gates(&dag, 2);
            let _ = blks2;
            let (blks4, rep4) = fuse_dag_gates(&dag, 4);

            let mut sv_simd =
                SoaStatevector::new_admitted(&ctrl, 6, SimdBackend::NativeSoaVector4)?;
            let mut sv_scalar =
                SoaStatevector::new_admitted(&ctrl, 6, SimdBackend::WasmScalarFallback)?;
            for b in &blks4 {
                sv_simd.apply_fused_block(b);
                sv_scalar.apply_fused_block(b);
            }

            let mut max_diff = 0.0_f64;
            for i in 0..sv_simd.re.len() {
                let dr = (sv_simd.re[i] - sv_scalar.re[i]).abs();
                let di = (sv_simd.im[i] - sv_scalar.im[i]).abs();
                max_diff = max_diff.max(dr).max(di);
            }

            Ok(QuantumTrajectoryPresetReport::FusionParity {
                preset: preset.into(),
                num_qubits: 6,
                original_gates: rep4.original_gate_count,
                fused_2q_blocks: rep2.fused_block_count,
                fused_4q_blocks: rep4.fused_block_count,
                fidelity_4q_vs_unfused: sv_unfused.fidelity(&sv_simd),
                simd_vs_scalar_max_diff: max_diff,
            })
        }
        "noisy_trajectory_vs_exact" => {
            // Prepare |1> on q0 and apply a known amplitude-damping gamma = 0.30 -> exact P(1) = 0.70
            let mut dag = DagCircuit::new(2);
            dag.add_op(DagGateOp::X, vec![0])?;
            dag.add_op(DagGateOp::H, vec![1])?;
            let cfg = TrajectorySimConfig {
                max_fusion_qubits: 2,
                num_trajectories: 2000,
                seed: 1337,
                backend: SimdBackend::default_for_target(),
                noise: TrajectoryNoiseConfig {
                    amplitude_damping_gamma: 0.30,
                    dephasing_prob: 0.0,
                    depolarizing_1q: 0.0,
                },
            };
            let report = simulate_noisy_trajectories(&ctrl, &dag, &cfg)?;
            Ok(QuantumTrajectoryPresetReport::NoisyTrajectory {
                preset: preset.into(),
                report,
                analytic_expected_p1_q0: Some(0.70),
            })
        }
        "noisy_16q_scale" => {
            let dag = build_ghz_brickwork_dag(16)?;
            let cfg = TrajectorySimConfig {
                max_fusion_qubits: 4,
                num_trajectories: 16,
                seed: 2026,
                backend: SimdBackend::default_for_target(),
                noise: TrajectoryNoiseConfig {
                    amplitude_damping_gamma: 0.005,
                    dephasing_prob: 0.003,
                    depolarizing_1q: 0.002,
                },
            };
            let report = simulate_noisy_trajectories(&ctrl, &dag, &cfg)?;
            Ok(QuantumTrajectoryPresetReport::NoisyTrajectory {
                preset: preset.into(),
                report,
                analytic_expected_p1_q0: None,
            })
        }
        other => Err(format!("unsupported quantumTrajectory preset '{other}'")),
    }
}

/// Pre-fused 2Q–6Q Monte Carlo Kraus quantum-jump trajectory runner backed by
/// [`crate::statevector_simd::WideSoaStatevector`]. Fuses unitary layers once and streams
/// deterministic per-shot `SplitMix64` trajectories without re-fusing per shot.
pub fn simulate_noisy_trajectories_prefused_6q(
    controller: &AdmissionController,
    dag: &DagCircuit,
    cfg: &TrajectorySimConfig,
) -> Result<TrajectorySimReport, String> {
    if cfg.num_trajectories == 0 {
        return Err("num_trajectories must be >= 1".into());
    }
    let bytes = statevector_working_set_bytes(dag.num_qubits).ok_or_else(|| {
        format!(
            "quantum trajectory: {} qubits exceeds shift ceiling",
            dag.num_qubits
        )
    })?;
    let (blocks, stats) =
        crate::statevector_simd::fuse_dag_topological(dag, cfg.max_fusion_qubits)?;
    let mut sv = crate::statevector_simd::WideSoaStatevector::new_admitted(
        controller,
        dag.num_qubits,
        None,
    )?;

    let mut sum_p1 = vec![0.0_f64; dag.num_qubits];
    let mut sum_z = vec![0.0_f64; dag.num_qubits];
    let mut total_jumps = 0usize;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut rng = SplitMix64::new(cfg.seed);

    let prob_one = |re: &[f64], im: &[f64], q: usize| -> f64 {
        let bit = 1usize << q;
        let mut p1 = 0.0;
        for i in 0..re.len() {
            if (i & bit) != 0 {
                p1 += re[i] * re[i] + im[i] * im[i];
            }
        }
        p1
    };

    for _traj in 0..cfg.num_trajectories {
        sv.reset_zero();
        for blk in &blocks {
            sv.apply_fused_block(blk);
            for &q in &blk.qubits {
                // Amplitude damping jump
                let g = cfg.noise.amplitude_damping_gamma.clamp(0.0, 1.0);
                if g > 0.0 {
                    let p1 = prob_one(&sv.re, &sv.im, q);
                    let p_jump = g * p1;
                    let r = rng.next_f64();
                    let bit = 1usize << q;
                    if r < p_jump && p_jump > 1e-15 {
                        let inv_norm = 1.0 / p1.sqrt().max(1e-15);
                        for i in 0..sv.re.len() {
                            if (i & bit) == 0 {
                                let i1 = i | bit;
                                sv.re[i] = sv.re[i1] * inv_norm;
                                sv.im[i] = sv.im[i1] * inv_norm;
                                sv.re[i1] = 0.0;
                                sv.im[i1] = 0.0;
                            }
                        }
                        total_jumps += 1;
                    } else {
                        let s1 = (1.0 - g).sqrt();
                        let inv_norm = 1.0 / (1.0 - p_jump).sqrt().max(1e-15);
                        let s0_n = inv_norm;
                        let s1_n = s1 * inv_norm;
                        for i in 0..sv.re.len() {
                            let scale = if (i & bit) != 0 { s1_n } else { s0_n };
                            sv.re[i] *= scale;
                            sv.im[i] *= scale;
                        }
                    }
                }
                // Pure dephasing jump
                let pz = cfg.noise.dephasing_prob.clamp(0.0, 0.5);
                if pz > 0.0 && rng.next_f64() < pz {
                    let bit = 1usize << q;
                    for i in 0..sv.re.len() {
                        if (i & bit) != 0 {
                            sv.re[i] = -sv.re[i];
                            sv.im[i] = -sv.im[i];
                        }
                    }
                    total_jumps += 1;
                }
                // 1Q depolarizing jump
                let pd = cfg.noise.depolarizing_1q.clamp(0.0, 0.75);
                if pd > 0.0 {
                    let r = rng.next_f64();
                    if r < pd {
                        let third = pd / 3.0;
                        if r < third {
                            sv.apply_1q(q, [0.0, 1.0, 1.0, 0.0], [0.0; 4]);
                        } else if r < 2.0 * third {
                            sv.apply_1q(q, [0.0; 4], [0.0, -1.0, 1.0, 0.0]);
                        } else {
                            sv.apply_1q(q, [1.0, 0.0, 0.0, -1.0], [0.0; 4]);
                        }
                        total_jumps += 1;
                    }
                }
            }
        }
        for q in 0..dag.num_qubits {
            let p1 = prob_one(&sv.re, &sv.im, q);
            sum_p1[q] += p1;
            sum_z[q] += 1.0 - 2.0 * p1;
        }
        let r = rng.next_f64();
        let mut cdf = 0.0;
        let mut chosen = sv.re.len().saturating_sub(1);
        for i in 0..sv.re.len() {
            cdf += sv.re[i] * sv.re[i] + sv.im[i] * sv.im[i];
            if r <= cdf {
                chosen = i;
                break;
            }
        }
        let mut s = String::with_capacity(dag.num_qubits);
        for q in (0..dag.num_qubits).rev() {
            s.push(if ((chosen >> q) & 1) != 0 { '1' } else { '0' });
        }
        *counts.entry(s).or_insert(0) += 1;
    }

    let inv_n = 1.0 / (cfg.num_trajectories as f64);
    let mean_p1: Vec<f64> = sum_p1.into_iter().map(|v| v * inv_n).collect();
    let mean_z: Vec<f64> = sum_z.into_iter().map(|v| v * inv_n).collect();
    let mut pairs: Vec<(String, usize)> = counts.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let top_bitstrings: BTreeMap<String, usize> = pairs.into_iter().take(8).collect();

    Ok(TrajectorySimReport {
        num_qubits: dag.num_qubits,
        working_set_bytes: bytes,
        backend: cfg.backend,
        num_trajectories: cfg.num_trajectories,
        fusion: GateFusionReport {
            max_fusion_qubits: stats.max_fusion_qubits,
            original_gate_count: stats.original_gate_count,
            fused_block_count: stats.fused_block_count,
            max_block_qubits: stats.max_block_qubits,
            compression_ratio: stats.estimated_bandwidth_reduction,
        },
        mean_p1,
        mean_z,
        total_quantum_jumps: total_jumps,
        mean_jumps_per_trajectory: (total_jumps as f64) * inv_n,
        top_bitstrings,
    })
}
