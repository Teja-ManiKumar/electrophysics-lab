//! TODO V3-077 — High-Performance SIMD/Parallel Statevector & Hybrid Schrödinger–Feynman Engine.
//!
//! Provides:
//! - Greedy DAG-topological multi-qubit gate fusion (`2Q..=6Q`) into sparse-row dense SoA operators
//! - Cache-blocked Structure-of-Arrays `(re[], im[])` butterfly kernels with safe 4/8-wide unrolling
//!   and deterministic native multi-threading (`#![forbid(unsafe_code)]`, portable `wasm32` fallback)
//! - Exact Hybrid Schrödinger–Feynman circuit slicing via Schmidt decomposition of cut 2Q gates
//!   (`O(2^{n/2})` memory scaling to 32+ qubits)
//! - Cross-entropy benchmarking (XEB) Porter–Thomas distribution & KS statistic verifier

use crate::dag_transpiler::{Cpx, DagCircuit, DagGateOp, Mat2x2, Mat4x4};
use crate::mps::{svd_complex, C64};
use crate::trajectory_sim::{
    admit_statevector_trajectory, statevector_working_set_bytes, SplitMix64,
};
use ep_core::admission::AdmissionController;
#[cfg(not(target_arch = "wasm32"))]
use ep_core::compute::default_num_threads;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

/// L1-resident low-qubit cache-blocking width (`2^10 = 1024` complex amps = `16 KiB`).
const L1_CACHE_BITS: usize = 10;
const L1_CACHE_SIZE: usize = 1usize << L1_CACHE_BITS;

/// Active safe-SoA vector execution backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimdVectorBackend {
    NativeParallelSoa8,
    NativeSoa4,
    WasmScalar,
}

impl SimdVectorBackend {
    pub fn for_target(threads: usize) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = threads;
            Self::WasmScalar
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if threads > 1 {
                Self::NativeParallelSoa8
            } else {
                Self::NativeSoa4
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Greedy Topological Multi-Qubit Gate Fusion (2Q–6Q)
// ---------------------------------------------------------------------------

/// Fused unitary block acting on `1..=6` sorted qubits (`qubits[0]` = local LSB bit 0).
/// Stores both the dense SoA matrix `(mat_re, mat_im)` and an exact nonzero row index list
/// for zero-approximation sparse-row fast application.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FusedBlockSoa {
    pub qubits: Vec<usize>,
    pub dim: usize,
    pub original_gate_count: usize,
    pub mat_re: Vec<f64>,
    pub mat_im: Vec<f64>,
    row_nz: Vec<Vec<(usize, f64, f64)>>,
}

impl FusedBlockSoa {
    fn from_dense(
        qubits: Vec<usize>,
        original_gate_count: usize,
        mat_re: Vec<f64>,
        mat_im: Vec<f64>,
    ) -> Self {
        let dim = 1usize << qubits.len();
        let mut row_nz = Vec::with_capacity(dim);
        for r in 0..dim {
            let off = r * dim;
            let mut nz = Vec::new();
            for c in 0..dim {
                let vr = mat_re[off + c];
                let vi = mat_im[off + c];
                if vr != 0.0 || vi != 0.0 {
                    nz.push((c, vr, vi));
                }
            }
            row_nz.push(nz);
        }
        Self {
            qubits,
            dim,
            original_gate_count,
            mat_re,
            mat_im,
            row_nz,
        }
    }

    /// Number of exact nonzero entries across the `2^k x 2^k` unitary block.
    pub fn nnz(&self) -> usize {
        self.row_nz.iter().map(Vec::len).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FusionStats {
    pub max_fusion_qubits: usize,
    pub original_gate_count: usize,
    pub fused_block_count: usize,
    pub max_block_qubits: usize,
    pub width_histogram: BTreeMap<usize, usize>,
    pub estimated_bandwidth_reduction: f64,
}

#[derive(Debug, Clone)]
enum UnitOp {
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
    NonUnitary,
}

impl UnitOp {
    fn qubits(&self, raw: &[usize]) -> Vec<usize> {
        match *self {
            Self::OneQ { q, .. } => vec![q],
            Self::TwoQ { q0, q1, .. } => vec![q0, q1],
            Self::NonUnitary => raw.to_vec(),
        }
    }
}

fn mat2_to_soa(m: &Mat2x2) -> ([f64; 4], [f64; 4]) {
    (
        [m[0][0].re, m[0][1].re, m[1][0].re, m[1][1].re],
        [m[0][0].im, m[0][1].im, m[1][0].im, m[1][1].im],
    )
}

fn mat4_to_soa(m: &Mat4x4) -> ([f64; 16], [f64; 16]) {
    let mut re = [0.0_f64; 16];
    let mut im = [0.0_f64; 16];
    for r in 0..4 {
        for c in 0..4 {
            re[r * 4 + c] = m[r][c].re;
            im[r * 4 + c] = m[r][c].im;
        }
    }
    (re, im)
}

fn validate_dag_qubits(dag: &DagCircuit) -> Result<(), String> {
    if dag.num_qubits == 0 {
        return Err("statevector circuit must have >= 1 qubit".into());
    }
    for nd in &dag.nodes {
        for &q in &nd.qubits {
            if q >= dag.num_qubits {
                return Err(format!(
                    "gate {} references out-of-bounds qubit {q} (num_qubits={})",
                    nd.id, dag.num_qubits
                ));
            }
        }
    }
    Ok(())
}

fn compose_cluster(ops: &[UnitOp], sorted_qubits: Vec<usize>) -> FusedBlockSoa {
    let k = sorted_qubits.len();
    let dim = 1usize << k;
    let mut mat_re = vec![0.0_f64; dim * dim];
    let mut mat_im = vec![0.0_f64; dim * dim];
    for i in 0..dim {
        mat_re[i * dim + i] = 1.0;
    }

    let pos = |q: usize| -> usize {
        sorted_qubits
            .iter()
            .position(|&x| x == q)
            .expect("cluster qubit present")
    };

    for g in ops {
        match g {
            UnitOp::OneQ { q, re, im } => {
                let bit = 1usize << pos(*q);
                for row in 0..dim {
                    if (row & bit) != 0 {
                        continue;
                    }
                    let off0 = row * dim;
                    let off1 = (row | bit) * dim;
                    for col in 0..dim {
                        let ar = mat_re[off0 + col];
                        let ai = mat_im[off0 + col];
                        let br = mat_re[off1 + col];
                        let bi = mat_im[off1 + col];
                        mat_re[off0 + col] = re[0] * ar - im[0] * ai + re[1] * br - im[1] * bi;
                        mat_im[off0 + col] = re[0] * ai + im[0] * ar + re[1] * bi + im[1] * br;
                        mat_re[off1 + col] = re[2] * ar - im[2] * ai + re[3] * br - im[3] * bi;
                        mat_im[off1 + col] = re[2] * ai + im[2] * ar + re[3] * bi + im[3] * br;
                    }
                }
            }
            UnitOp::TwoQ { q0, q1, re, im } => {
                // DagCircuit convention: q0 is MSB (bit 1 of 4x4 index), q1 is LSB (bit 0).
                let b0 = 1usize << pos(*q0);
                let b1 = 1usize << pos(*q1);
                for row in 0..dim {
                    if (row & b0) != 0 || (row & b1) != 0 {
                        continue;
                    }
                    let rows = [row, row | b1, row | b0, row | b0 | b1];
                    for col in 0..dim {
                        let vr = [
                            mat_re[rows[0] * dim + col],
                            mat_re[rows[1] * dim + col],
                            mat_re[rows[2] * dim + col],
                            mat_re[rows[3] * dim + col],
                        ];
                        let vi = [
                            mat_im[rows[0] * dim + col],
                            mat_im[rows[1] * dim + col],
                            mat_im[rows[2] * dim + col],
                            mat_im[rows[3] * dim + col],
                        ];
                        for (r_i, &r_row) in rows.iter().enumerate() {
                            let mut ar = 0.0;
                            let mut ai = 0.0;
                            let ro = r_i * 4;
                            for c_i in 0..4 {
                                let ur = re[ro + c_i];
                                let ui = im[ro + c_i];
                                ar += ur * vr[c_i] - ui * vi[c_i];
                                ai += ur * vi[c_i] + ui * vr[c_i];
                            }
                            mat_re[r_row * dim + col] = ar;
                            mat_im[r_row * dim + col] = ai;
                        }
                    }
                }
            }
            UnitOp::NonUnitary => {}
        }
    }

    FusedBlockSoa::from_dense(sorted_qubits, ops.len(), mat_re, mat_im)
}

/// Partition `dag` topologically into fused dense SoA blocks up to `max_fusion_qubits` (`1..=6`).
/// Uses DAG-readiness frontier selection: absorbs zero-expansion ready gates first, then minimal
/// qubit-expansion ready gates while strictly preserving causal predecessor dependencies.
pub fn fuse_dag_topological(
    dag: &DagCircuit,
    max_fusion_qubits: usize,
) -> Result<(Vec<FusedBlockSoa>, FusionStats), String> {
    if max_fusion_qubits == 0 || max_fusion_qubits > 6 {
        return Err(format!(
            "max_fusion_qubits must be in 1..=6, got {max_fusion_qubits}"
        ));
    }
    validate_dag_qubits(dag)?;

    let n_nodes = dag.nodes.len();
    let mut unit_ops = Vec::with_capacity(n_nodes);
    let mut orig_unitary = 0usize;
    for nd in &dag.nodes {
        if let Some(m2) = nd.op.to_mat2() {
            let (re, im) = mat2_to_soa(&m2);
            orig_unitary += 1;
            unit_ops.push(UnitOp::OneQ {
                q: nd.qubits[0],
                re,
                im,
            });
        } else if let Some(m4) = nd.op.to_mat4() {
            let (re, im) = mat4_to_soa(&m4);
            orig_unitary += 1;
            unit_ops.push(UnitOp::TwoQ {
                q0: nd.qubits[0],
                q1: nd.qubits[1],
                re,
                im,
            });
        } else {
            unit_ops.push(UnitOp::NonUnitary);
        }
    }

    let mut rem_indeg: Vec<usize> = dag.nodes.iter().map(|nd| nd.predecessors.len()).collect();
    let mut ready: BTreeSet<usize> = BTreeSet::new();
    for (id, &d) in rem_indeg.iter().enumerate() {
        if d == 0 {
            ready.insert(id);
        }
    }

    let mut blocks: Vec<FusedBlockSoa> = Vec::new();
    let mut width_histogram: BTreeMap<usize, usize> = BTreeMap::new();

    // Advance all non-unitary ready nodes immediately when encountered.
    let pop_non_unitary = |ready: &mut BTreeSet<usize>, rem_indeg: &mut [usize]| -> bool {
        let nu = ready
            .iter()
            .copied()
            .find(|&id| matches!(unit_ops[id], UnitOp::NonUnitary));
        if let Some(id) = nu {
            ready.remove(&id);
            for &succ in &dag.nodes[id].successors {
                rem_indeg[succ] -= 1;
                if rem_indeg[succ] == 0 {
                    ready.insert(succ);
                }
            }
            true
        } else {
            false
        }
    };

    while !ready.is_empty() {
        while pop_non_unitary(&mut ready, &mut rem_indeg) {}
        let Some(&seed) = ready.first() else {
            break;
        };
        ready.remove(&seed);

        let mut cluster_ops: Vec<UnitOp> = Vec::new();
        let mut cluster_qubits: Vec<usize> = unit_ops[seed].qubits(&dag.nodes[seed].qubits);
        cluster_qubits.sort_unstable();
        cluster_qubits.dedup();
        cluster_ops.push(unit_ops[seed].clone());

        for &succ in &dag.nodes[seed].successors {
            rem_indeg[succ] -= 1;
            if rem_indeg[succ] == 0 {
                ready.insert(succ);
            }
        }

        // Greedily absorb ready gates that fit inside `max_fusion_qubits`.
        // Note: any newly unlocked successor of a merged gate enters `ready`, so it can also
        // be absorbed directly into the same block!
        loop {
            while pop_non_unitary(&mut ready, &mut rem_indeg) {}
            if max_fusion_qubits == 1 {
                // Only fuse consecutive 1Q gates on the exact same qubit.
                let pick = ready.iter().copied().find(|&id| {
                    let qs = unit_ops[id].qubits(&dag.nodes[id].qubits);
                    qs.len() == 1 && qs[0] == cluster_qubits[0]
                });
                let Some(id) = pick else { break };
                ready.remove(&id);
                cluster_ops.push(unit_ops[id].clone());
                for &succ in &dag.nodes[id].successors {
                    rem_indeg[succ] -= 1;
                    if rem_indeg[succ] == 0 {
                        ready.insert(succ);
                    }
                }
                continue;
            }

            let mut best_pick: Option<(usize, usize, Vec<usize>)> = None;
            for &id in &ready {
                let qs = unit_ops[id].qubits(&dag.nodes[id].qubits);
                let mut union = cluster_qubits.clone();
                for &q in &qs {
                    if !union.contains(&q) {
                        union.push(q);
                    }
                }
                if union.len() <= max_fusion_qubits {
                    let added = union.len() - cluster_qubits.len();
                    let better = best_pick
                        .as_ref()
                        .is_none_or(|(_, b_added, _)| added < *b_added);
                    if better {
                        union.sort_unstable();
                        best_pick = Some((id, added, union));
                        if added == 0 {
                            break;
                        }
                    }
                }
            }

            let Some((id, _, next_qubits)) = best_pick else {
                break;
            };
            ready.remove(&id);
            cluster_qubits = next_qubits;
            cluster_ops.push(unit_ops[id].clone());
            for &succ in &dag.nodes[id].successors {
                rem_indeg[succ] -= 1;
                if rem_indeg[succ] == 0 {
                    ready.insert(succ);
                }
            }
        }

        let w = cluster_qubits.len();
        *width_histogram.entry(w).or_insert(0) += 1;
        blocks.push(compose_cluster(&cluster_ops, cluster_qubits));
    }

    let max_block_qubits = blocks.iter().map(|b| b.qubits.len()).max().unwrap_or(0);
    let bw_red = if blocks.is_empty() {
        1.0
    } else {
        (orig_unitary as f64) / (blocks.len() as f64)
    };
    let stats = FusionStats {
        max_fusion_qubits,
        original_gate_count: orig_unitary,
        fused_block_count: blocks.len(),
        max_block_qubits,
        width_histogram,
        estimated_bandwidth_reduction: bw_red,
    };
    Ok((blocks, stats))
}

// ---------------------------------------------------------------------------
// Cache-Blocked SoA SIMD + Multi-Threaded Statevector Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct WideSoaStatevector {
    pub num_qubits: usize,
    pub re: Vec<f64>,
    pub im: Vec<f64>,
    pub num_threads: usize,
    pub backend: SimdVectorBackend,
}

#[inline]
fn apply_1q_slice_pair(
    re0: &mut [f64],
    im0: &mut [f64],
    re1: &mut [f64],
    im1: &mut [f64],
    u_re: [f64; 4],
    u_im: [f64; 4],
) {
    let (u00r, u01r, u10r, u11r) = (u_re[0], u_re[1], u_re[2], u_re[3]);
    let (u00i, u01i, u10i, u11i) = (u_im[0], u_im[1], u_im[2], u_im[3]);

    let (r0c, r0_rem) = re0.as_chunks_mut::<8>();
    let (r1c, r1_rem) = re1.as_chunks_mut::<8>();
    let (i0c, i0_rem) = im0.as_chunks_mut::<8>();
    let (i1c, i1_rem) = im1.as_chunks_mut::<8>();
    for (((ar, br), ai), bi) in r0c
        .iter_mut()
        .zip(r1c.iter_mut())
        .zip(i0c.iter_mut())
        .zip(i1c.iter_mut())
    {
        for lane in 0..8 {
            let a_r = ar[lane];
            let a_i = ai[lane];
            let b_r = br[lane];
            let b_i = bi[lane];
            ar[lane] = u00r * a_r - u00i * a_i + u01r * b_r - u01i * b_i;
            ai[lane] = u00r * a_i + u00i * a_r + u01r * b_i + u01i * b_r;
            br[lane] = u10r * a_r - u10i * a_i + u11r * b_r - u11i * b_i;
            bi[lane] = u10r * a_i + u10i * a_r + u11r * b_i + u11i * b_r;
        }
    }
    for (((ar, br), ai), bi) in r0_rem
        .iter_mut()
        .zip(r1_rem.iter_mut())
        .zip(i0_rem.iter_mut())
        .zip(i1_rem.iter_mut())
    {
        let a_r = *ar;
        let a_i = *ai;
        let b_r = *br;
        let b_i = *bi;
        *ar = u00r * a_r - u00i * a_i + u01r * b_r - u01i * b_i;
        *ai = u00r * a_i + u00i * a_r + u01r * b_i + u01i * b_r;
        *br = u10r * a_r - u10i * a_i + u11r * b_r - u11i * b_i;
        *bi = u10r * a_i + u10i * a_r + u11r * b_i + u11i * b_r;
    }
}

#[inline]
fn apply_1q_in_slab(re: &mut [f64], im: &mut [f64], bit: usize, u_re: [f64; 4], u_im: [f64; 4]) {
    let step = bit << 1;
    let len = re.len();
    for base in (0..len).step_by(step) {
        let (re0, re1) = re[base..(base + step)].split_at_mut(bit);
        let (im0, im1) = im[base..(base + step)].split_at_mut(bit);
        apply_1q_slice_pair(re0, im0, re1, im1, u_re, u_im);
    }
}

#[inline]
fn apply_block_in_slab(
    re: &mut [f64],
    im: &mut [f64],
    block: &FusedBlockSoa,
    local_offs: &[usize; 64],
    outer_bits: &[usize],
) {
    let m = block.dim;
    let can_vec4 = block.qubits[0] >= 2 && outer_bits.len() >= 2;
    if can_vec4 {
        let hi_bits = &outer_bits[2..];
        let hi_count = 1usize << hi_bits.len();
        if m == 4 {
            let (o0, o1, o2, o3) = (local_offs[0], local_offs[1], local_offs[2], local_offs[3]);
            let r0 = &block.row_nz[0];
            let r1 = &block.row_nz[1];
            let r2 = &block.row_nz[2];
            let r3 = &block.row_nz[3];
            let rows_nz = [r0, r1, r2, r3];
            let offs4 = [o0, o1, o2, o3];
            for h in 0..hi_count {
                let mut base = 0usize;
                for (bi, &mask) in hi_bits.iter().enumerate() {
                    if ((h >> bi) & 1) != 0 {
                        base |= mask;
                    }
                }
                let mut in_re = [[0.0_f64; 4]; 4];
                let mut in_im = [[0.0_f64; 4]; 4];
                for loc in 0..4 {
                    let p = base | offs4[loc];
                    in_re[loc] = [re[p], re[p + 1], re[p + 2], re[p + 3]];
                    in_im[loc] = [im[p], im[p + 1], im[p + 2], im[p + 3]];
                }
                for r in 0..4 {
                    let mut ar0 = 0.0;
                    let mut ar1 = 0.0;
                    let mut ar2 = 0.0;
                    let mut ar3 = 0.0;
                    let mut ai0 = 0.0;
                    let mut ai1 = 0.0;
                    let mut ai2 = 0.0;
                    let mut ai3 = 0.0;
                    for &(c, mr, mi) in rows_nz[r] {
                        let vr = in_re[c];
                        let vi = in_im[c];
                        ar0 += mr * vr[0] - mi * vi[0];
                        ai0 += mr * vi[0] + mi * vr[0];
                        ar1 += mr * vr[1] - mi * vi[1];
                        ai1 += mr * vi[1] + mi * vr[1];
                        ar2 += mr * vr[2] - mi * vi[2];
                        ai2 += mr * vi[2] + mi * vr[2];
                        ar3 += mr * vr[3] - mi * vi[3];
                        ai3 += mr * vi[3] + mi * vr[3];
                    }
                    let p = base | offs4[r];
                    re[p] = ar0;
                    re[p + 1] = ar1;
                    re[p + 2] = ar2;
                    re[p + 3] = ar3;
                    im[p] = ai0;
                    im[p + 1] = ai1;
                    im[p + 2] = ai2;
                    im[p + 3] = ai3;
                }
            }
            return;
        }
        let mut in_re = [[0.0_f64; 4]; 64];
        let mut in_im = [[0.0_f64; 4]; 64];
        for h in 0..hi_count {
            let mut base = 0usize;
            for (bi, &mask) in hi_bits.iter().enumerate() {
                if ((h >> bi) & 1) != 0 {
                    base |= mask;
                }
            }
            for (loc, &off) in local_offs.iter().enumerate().take(m) {
                let p = base | off;
                in_re[loc] = [re[p], re[p + 1], re[p + 2], re[p + 3]];
                in_im[loc] = [im[p], im[p + 1], im[p + 2], im[p + 3]];
            }
            for (r, &off_r) in local_offs.iter().enumerate().take(m) {
                let mut ar = [0.0_f64; 4];
                let mut ai = [0.0_f64; 4];
                for &(c, mr, mi) in &block.row_nz[r] {
                    let vr = in_re[c];
                    let vi = in_im[c];
                    for lane in 0..4 {
                        ar[lane] += mr * vr[lane] - mi * vi[lane];
                        ai[lane] += mr * vi[lane] + mi * vr[lane];
                    }
                }
                let p = base | off_r;
                re[p] = ar[0];
                re[p + 1] = ar[1];
                re[p + 2] = ar[2];
                re[p + 3] = ar[3];
                im[p] = ai[0];
                im[p + 1] = ai[1];
                im[p + 2] = ai[2];
                im[p + 3] = ai[3];
            }
        }
    } else {
        let outer_count = 1usize << outer_bits.len();
        let mut in_re = [0.0_f64; 64];
        let mut in_im = [0.0_f64; 64];
        for o in 0..outer_count {
            let mut base = 0usize;
            for (bi, &mask) in outer_bits.iter().enumerate() {
                if ((o >> bi) & 1) != 0 {
                    base |= mask;
                }
            }
            for (loc, &off) in local_offs.iter().enumerate().take(m) {
                let p = base | off;
                in_re[loc] = re[p];
                in_im[loc] = im[p];
            }
            for (r, &off_r) in local_offs.iter().enumerate().take(m) {
                let mut ar = 0.0;
                let mut ai = 0.0;
                for &(c, mr, mi) in &block.row_nz[r] {
                    ar += mr * in_re[c] - mi * in_im[c];
                    ai += mr * in_im[c] + mi * in_re[c];
                }
                let p = base | off_r;
                re[p] = ar;
                im[p] = ai;
            }
        }
    }
}

fn build_block_offsets(block: &FusedBlockSoa, slab_qubits: usize) -> ([usize; 64], Vec<usize>) {
    let m = block.dim;
    let mut local_offs = [0usize; 64];
    for (loc, slot) in local_offs.iter_mut().enumerate().take(m) {
        let mut off = 0usize;
        for (bit_idx, &q) in block.qubits.iter().enumerate() {
            if ((loc >> bit_idx) & 1) != 0 {
                off |= 1usize << q;
            }
        }
        *slot = off;
    }
    let mut outer_bits = Vec::with_capacity(slab_qubits.saturating_sub(block.qubits.len()));
    for q in 0..slab_qubits {
        if !block.qubits.contains(&q) {
            outer_bits.push(1usize << q);
        }
    }
    (local_offs, outer_bits)
}

impl WideSoaStatevector {
    /// Allocate $|0\dots0\rangle$ strictly gated through `ep-core` arena admission.
    pub fn new_admitted(
        controller: &AdmissionController,
        num_qubits: usize,
        num_threads: Option<usize>,
    ) -> Result<Self, String> {
        let dec = admit_statevector_trajectory(controller, num_qubits);
        if !dec.admitted {
            return Err(dec.reason);
        }
        if let Some(t) = num_threads {
            if t == 0 {
                return Err("num_threads must be >= 1".into());
            }
        }
        let threads = {
            #[cfg(target_arch = "wasm32")]
            {
                let _ = num_threads;
                1
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                num_threads.unwrap_or_else(default_num_threads).max(1)
            }
        };
        let dim = 1usize << num_qubits;
        let mut re = vec![0.0_f64; dim];
        let im = vec![0.0_f64; dim];
        re[0] = 1.0;
        Ok(Self {
            num_qubits,
            re,
            im,
            num_threads: threads,
            backend: SimdVectorBackend::for_target(threads),
        })
    }

    pub fn reset_zero(&mut self) {
        self.re.fill(0.0);
        self.im.fill(0.0);
        self.re[0] = 1.0;
    }

    pub fn apply_1q(&mut self, q: usize, u_re: [f64; 4], u_im: [f64; 4]) {
        assert!(q < self.num_qubits, "qubit {q} out of bounds");
        let bit = 1usize << q;

        #[cfg(not(target_arch = "wasm32"))]
        if self.num_threads > 1 && self.re.len() >= (1 << 14) {
            let step = bit << 1;
            let dim = self.re.len();
            if step == dim {
                // MSB qubit: split into two halves and parallelize across contiguous sub-chunks.
                let (re0, re1) = self.re.split_at_mut(bit);
                let (im0, im1) = self.im.split_at_mut(bit);
                let chunk = bit.div_ceil(self.num_threads).max(1024);
                std::thread::scope(|s| {
                    for (((r0, r1), i0), i1) in re0
                        .chunks_mut(chunk)
                        .zip(re1.chunks_mut(chunk))
                        .zip(im0.chunks_mut(chunk))
                        .zip(im1.chunks_mut(chunk))
                    {
                        s.spawn(move || apply_1q_slice_pair(r0, i0, r1, i1, u_re, u_im));
                    }
                });
                return;
            }
            let n_slabs = dim / step;
            if n_slabs >= 2 {
                let slabs_per = n_slabs.div_ceil(self.num_threads);
                let chunk_len = slabs_per * step;
                std::thread::scope(|s| {
                    for (rc, ic) in self
                        .re
                        .chunks_mut(chunk_len)
                        .zip(self.im.chunks_mut(chunk_len))
                    {
                        s.spawn(move || apply_1q_in_slab(rc, ic, bit, u_re, u_im));
                    }
                });
                return;
            }
        }
        apply_1q_in_slab(&mut self.re, &mut self.im, bit, u_re, u_im);
    }

    pub fn apply_fused_block(&mut self, block: &FusedBlockSoa) {
        if block.qubits.is_empty() {
            return;
        }
        if block.qubits.len() == 1 {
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

        let max_q = *block.qubits.last().expect("non-empty block");
        let slab_qubits = max_q + 1;
        let slab_len = 1usize << slab_qubits;
        let (local_offs, outer_bits) = build_block_offsets(block, slab_qubits);

        #[cfg(not(target_arch = "wasm32"))]
        if self.num_threads > 1 && self.re.len() >= (1 << 14) {
            let dim = self.re.len();
            let n_slabs = dim / slab_len;
            if n_slabs >= 2 {
                let slabs_per = n_slabs.div_ceil(self.num_threads);
                let chunk_len = slabs_per * slab_len;
                let lo_ref = &local_offs;
                let ob_ref = &outer_bits;
                std::thread::scope(|s| {
                    for (rc, ic) in self
                        .re
                        .chunks_mut(chunk_len)
                        .zip(self.im.chunks_mut(chunk_len))
                    {
                        s.spawn(move || {
                            for (r_slab, i_slab) in
                                rc.chunks_mut(slab_len).zip(ic.chunks_mut(slab_len))
                            {
                                apply_block_in_slab(r_slab, i_slab, block, lo_ref, ob_ref);
                            }
                        });
                    }
                });
                return;
            }
            // MSB-touching block (n_slabs == 1): split on the highest outer bit below `max_q` if
            // present, otherwise split on `max_q` and pair halves cleanly with zero unsafe!
            if outer_bits.len() >= 2 && block.qubits[0] >= 2 {
                // Fast safe split across `max_q` (`split_at_mut(dim/2)`) handles pairs for blocks
                // that contain the MSB qubit by running half-basis chunks on the remaining low bits.
                let half = dim >> 1;
                let m = block.dim;
                let half_m = m >> 1;
                let mut sub_offs = [0usize; 32];
                for (loc, slot) in sub_offs.iter_mut().enumerate().take(half_m) {
                    *slot = local_offs[loc];
                }
                let (re_lo, re_hi) = self.re.split_at_mut(half);
                let (im_lo, im_hi) = self.im.split_at_mut(half);
                let sub_slab_len = 1usize << block.qubits[block.qubits.len() - 2].saturating_add(1);
                let can_sub_chunk = sub_slab_len <= (half >> 1);
                if can_sub_chunk {
                    let sub_q = block.qubits[block.qubits.len() - 2] + 1;
                    let mut sub_outer = Vec::new();
                    for q in 0..sub_q {
                        if !block.qubits.contains(&q) {
                            sub_outer.push(1usize << q);
                        }
                    }
                    let n_sub = half / sub_slab_len;
                    let per = n_sub.div_ceil(self.num_threads);
                    let clen = per * sub_slab_len;
                    let so_ref = &sub_offs;
                    let sout_ref = &sub_outer;
                    std::thread::scope(|s| {
                        for (((rl, rh), il), ih) in re_lo
                            .chunks_mut(clen)
                            .zip(re_hi.chunks_mut(clen))
                            .zip(im_lo.chunks_mut(clen))
                            .zip(im_hi.chunks_mut(clen))
                        {
                            s.spawn(move || {
                                for (((r0, r1), i0), i1) in rl
                                    .chunks_mut(sub_slab_len)
                                    .zip(rh.chunks_mut(sub_slab_len))
                                    .zip(il.chunks_mut(sub_slab_len))
                                    .zip(ih.chunks_mut(sub_slab_len))
                                {
                                    let oc = 1usize << sout_ref.len();
                                    let mut ir = [0.0_f64; 64];
                                    let mut ii = [0.0_f64; 64];
                                    for o in 0..oc {
                                        let mut base = 0usize;
                                        for (bi, &mask) in sout_ref.iter().enumerate() {
                                            if ((o >> bi) & 1) != 0 {
                                                base |= mask;
                                            }
                                        }
                                        for (loc, &off) in so_ref.iter().enumerate().take(half_m) {
                                            let p = base | off;
                                            ir[loc] = r0[p];
                                            ii[loc] = i0[p];
                                            ir[half_m + loc] = r1[p];
                                            ii[half_m + loc] = i1[p];
                                        }
                                        for r in 0..m {
                                            let mut ar = 0.0;
                                            let mut ai = 0.0;
                                            for &(c, mr, mi) in &block.row_nz[r] {
                                                ar += mr * ir[c] - mi * ii[c];
                                                ai += mr * ii[c] + mi * ir[c];
                                            }
                                            if r < half_m {
                                                let p = base | so_ref[r];
                                                r0[p] = ar;
                                                i0[p] = ai;
                                            } else {
                                                let p = base | so_ref[r - half_m];
                                                r1[p] = ar;
                                                i1[p] = ai;
                                            }
                                        }
                                    }
                                }
                            });
                        }
                    });
                    return;
                }
            }
        }

        for (r_slab, i_slab) in self
            .re
            .chunks_mut(slab_len)
            .zip(self.im.chunks_mut(slab_len))
        {
            apply_block_in_slab(r_slab, i_slab, block, &local_offs, &outer_bits);
        }
    }

    /// Execute a schedule of fused blocks with L1 cache-blocking: consecutive blocks touching only
    /// qubits `< L1_CACHE_BITS` run back-to-back inside L1-resident `1024`-amplitude slices.
    pub fn apply_fused_schedule(&mut self, blocks: &[FusedBlockSoa]) {
        let mut idx = 0usize;
        while idx < blocks.len() {
            if self.num_qubits > L1_CACHE_BITS
                && blocks[idx].qubits.iter().all(|&q| q < L1_CACHE_BITS)
            {
                let start = idx;
                while idx < blocks.len() && blocks[idx].qubits.iter().all(|&q| q < L1_CACHE_BITS) {
                    idx += 1;
                }
                let run = &blocks[start..idx];
                if run.len() >= 2 {
                    let meta: Vec<([usize; 64], Vec<usize>)> = run
                        .iter()
                        .map(|b| build_block_offsets(b, L1_CACHE_BITS))
                        .collect();
                    let run_slice = |re_c: &mut [f64], im_c: &mut [f64]| {
                        for (r_slab, i_slab) in re_c
                            .chunks_mut(L1_CACHE_SIZE)
                            .zip(im_c.chunks_mut(L1_CACHE_SIZE))
                        {
                            for (blk, (lo, ob)) in run.iter().zip(meta.iter()) {
                                if blk.qubits.len() == 1 {
                                    apply_1q_in_slab(
                                        r_slab,
                                        i_slab,
                                        1usize << blk.qubits[0],
                                        [
                                            blk.mat_re[0],
                                            blk.mat_re[1],
                                            blk.mat_re[2],
                                            blk.mat_re[3],
                                        ],
                                        [
                                            blk.mat_im[0],
                                            blk.mat_im[1],
                                            blk.mat_im[2],
                                            blk.mat_im[3],
                                        ],
                                    );
                                } else {
                                    apply_block_in_slab(r_slab, i_slab, blk, lo, ob);
                                }
                            }
                        }
                    };
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.num_threads > 1 && self.re.len() >= L1_CACHE_SIZE * 4 {
                        let n_blocks = self.re.len() / L1_CACHE_SIZE;
                        let chunk = n_blocks.div_ceil(self.num_threads) * L1_CACHE_SIZE;
                        std::thread::scope(|s| {
                            for (rc, ic) in self.re.chunks_mut(chunk).zip(self.im.chunks_mut(chunk))
                            {
                                s.spawn(move || run_slice(rc, ic));
                            }
                        });
                        continue;
                    }
                    run_slice(&mut self.re, &mut self.im);
                    continue;
                }
                idx = start;
            }
            self.apply_fused_block(&blocks[idx]);
            idx += 1;
        }
    }

    pub fn apply_dag_fused(
        &mut self,
        dag: &DagCircuit,
        max_fusion_qubits: usize,
    ) -> Result<FusionStats, String> {
        if dag.num_qubits != self.num_qubits {
            return Err(format!(
                "DAG qubit count {} does not match statevector {}",
                dag.num_qubits, self.num_qubits
            ));
        }
        let (blocks, stats) = fuse_dag_topological(dag, max_fusion_qubits)?;
        self.apply_fused_schedule(&blocks);
        Ok(stats)
    }

    /// Unfused scalar reference execution of `dag`.
    pub fn apply_dag_unfused_scalar(&mut self, dag: &DagCircuit) -> Result<(), String> {
        if dag.num_qubits != self.num_qubits {
            return Err(format!(
                "DAG qubit count {} does not match statevector {}",
                dag.num_qubits, self.num_qubits
            ));
        }
        validate_dag_qubits(dag)?;
        for id in dag.topological_order() {
            let nd = &dag.nodes[id];
            if let Some(m2) = nd.op.to_mat2() {
                let (re, im) = mat2_to_soa(&m2);
                apply_1q_in_slab(&mut self.re, &mut self.im, 1usize << nd.qubits[0], re, im);
            } else if let Some(m4) = nd.op.to_mat4() {
                let (re, im) = mat4_to_soa(&m4);
                let mut qs = vec![nd.qubits[0], nd.qubits[1]];
                qs.sort_unstable();
                let blk = compose_cluster(
                    &[UnitOp::TwoQ {
                        q0: nd.qubits[0],
                        q1: nd.qubits[1],
                        re,
                        im,
                    }],
                    qs,
                );
                let (lo, ob) = build_block_offsets(&blk, self.num_qubits);
                apply_block_in_slab(&mut self.re, &mut self.im, &blk, &lo, &ob);
            }
        }
        Ok(())
    }

    /// Deterministic Neumaier-compensated squared norm `<psi|psi>`.
    pub fn norm_squared(&self) -> f64 {
        const BLK: usize = 1024;
        let n_blk = self.re.len().div_ceil(BLK);
        let mut partials = vec![0.0_f64; n_blk];
        let eval_chunk = |lo: usize, hi: usize| -> f64 {
            let mut sum = 0.0_f64;
            let mut comp = 0.0_f64;
            for i in lo..hi {
                let x = self.re[i] * self.re[i] + self.im[i] * self.im[i];
                let t = sum + x;
                if sum.abs() >= x.abs() {
                    comp += (sum - t) + x;
                } else {
                    comp += (x - t) + sum;
                }
                sum = t;
            }
            sum + comp
        };

        #[cfg(not(target_arch = "wasm32"))]
        if self.num_threads > 1 && n_blk >= 16 {
            let per = n_blk.div_ceil(self.num_threads);
            let re_ref = &self.re;
            let im_ref = &self.im;
            std::thread::scope(|s| {
                for (ti, slot_chunk) in partials.chunks_mut(per).enumerate() {
                    let b0 = ti * per;
                    s.spawn(move || {
                        for (off, slot) in slot_chunk.iter_mut().enumerate() {
                            let b = b0 + off;
                            let lo = b * BLK;
                            let hi = (lo + BLK).min(re_ref.len());
                            let mut sum = 0.0_f64;
                            let mut comp = 0.0_f64;
                            for i in lo..hi {
                                let x = re_ref[i] * re_ref[i] + im_ref[i] * im_ref[i];
                                let t = sum + x;
                                if sum.abs() >= x.abs() {
                                    comp += (sum - t) + x;
                                } else {
                                    comp += (x - t) + sum;
                                }
                                sum = t;
                            }
                            *slot = sum + comp;
                        }
                    });
                }
            });
        } else {
            for (b, slot) in partials.iter_mut().enumerate() {
                let lo = b * BLK;
                let hi = (lo + BLK).min(self.re.len());
                *slot = eval_chunk(lo, hi);
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            for (b, slot) in partials.iter_mut().enumerate() {
                let lo = b * BLK;
                let hi = (lo + BLK).min(self.re.len());
                *slot = eval_chunk(lo, hi);
            }
        }

        // Pairwise binary-tree sum for high accuracy.
        while partials.len() > 1 {
            let mut next = Vec::with_capacity(partials.len().div_ceil(2));
            let mut i = 0;
            while i + 1 < partials.len() {
                next.push(partials[i] + partials[i + 1]);
                i += 2;
            }
            if i < partials.len() {
                next.push(partials[i]);
            }
            partials = next;
        }
        partials.first().copied().unwrap_or(0.0)
    }

    pub fn max_abs_diff(&self, other: &Self) -> f64 {
        let len = self.re.len().min(other.re.len());
        let mut mx = 0.0_f64;
        for i in 0..len {
            let dr = self.re[i] - other.re[i];
            let di = self.im[i] - other.im[i];
            let d = (dr * dr + di * di).sqrt();
            if d > mx {
                mx = d;
            }
        }
        mx
    }

    pub fn probabilities(&self) -> Vec<f64> {
        self.re
            .iter()
            .zip(self.im.iter())
            .map(|(&r, &i)| r * r + i * i)
            .collect()
    }

    pub fn amplitude(&self, basis_index: usize) -> Result<Cpx, String> {
        if basis_index >= self.re.len() {
            return Err(format!(
                "basis index {basis_index} out of bounds (dim={})",
                self.re.len()
            ));
        }
        Ok(Cpx::new(self.re[basis_index], self.im[basis_index]))
    }
}

// ---------------------------------------------------------------------------
// Hybrid Schrödinger–Feynman Slicing via Schmidt Decomposition (O(2^{n/2}))
// ---------------------------------------------------------------------------

/// One term `coeff * (op_a ⊗ op_b)` in the operator Schmidt decomposition of a 2Q gate.
#[derive(Debug, Clone, PartialEq)]
pub struct SchmidtTerm {
    pub coeff: Cpx,
    pub op_a: Mat2x2,
    pub op_b: Mat2x2,
}

/// Exact operator Schmidt decomposition `G_{ab} = sum_alpha c_alpha (A_alpha ⊗ B_alpha)` (`rank <= 4`).
/// Fast analytic rank-2 decomposition for `CZ` and `CNOT`; exact SVD via `crate::mps::svd_complex`
/// for arbitrary `SU(4)` gates.
pub fn schmidt_decompose_2q(g: &Mat4x4) -> Vec<SchmidtTerm> {
    let is_close = |a: Cpx, b: Cpx| (a.re - b.re).abs() < 1e-13 && (a.im - b.im).abs() < 1e-13;
    let m2_i = [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::ONE]];
    let m2_x = [[Cpx::ZERO, Cpx::ONE], [Cpx::ONE, Cpx::ZERO]];
    let m2_z = [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::new(-1.0, 0.0)]];
    let p0 = [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::ZERO]];
    let p1 = [[Cpx::ZERO, Cpx::ZERO], [Cpx::ZERO, Cpx::ONE]];

    // Check CZ = diag(1, 1, 1, -1)
    let cz_ok = (0..4).all(|r| {
        (0..4).all(|c| {
            let target = if r == c {
                if r == 3 {
                    Cpx::new(-1.0, 0.0)
                } else {
                    Cpx::ONE
                }
            } else {
                Cpx::ZERO
            };
            is_close(g[r][c], target)
        })
    });
    if cz_ok {
        return vec![
            SchmidtTerm {
                coeff: Cpx::ONE,
                op_a: p0,
                op_b: m2_i,
            },
            SchmidtTerm {
                coeff: Cpx::ONE,
                op_a: p1,
                op_b: m2_z,
            },
        ];
    }

    // Check CNOT (control = qubit 0, target = qubit 1)
    let cx_ok = (0..4).all(|r| {
        (0..4).all(|c| {
            let target = if (r == 0 && c == 0)
                || (r == 1 && c == 1)
                || (r == 2 && c == 3)
                || (r == 3 && c == 2)
            {
                Cpx::ONE
            } else {
                Cpx::ZERO
            };
            is_close(g[r][c], target)
        })
    });
    if cx_ok {
        return vec![
            SchmidtTerm {
                coeff: Cpx::ONE,
                op_a: p0,
                op_b: m2_i,
            },
            SchmidtTerm {
                coeff: Cpx::ONE,
                op_a: p1,
                op_b: m2_x,
            },
        ];
    }

    // General SU(4) via reshaped SVD: M[(a_out, a_in), (b_out, b_in)] = G[(a_out, b_out), (a_in, b_in)]
    let mut m = [C64::ZERO; 16];
    for a_out in 0..2 {
        for a_in in 0..2 {
            let row = a_out * 2 + a_in;
            for b_out in 0..2 {
                for b_in in 0..2 {
                    let col = b_out * 2 + b_in;
                    let v = g[a_out * 2 + b_out][a_in * 2 + b_in];
                    m[row * 4 + col] = C64::new(v.re, v.im);
                }
            }
        }
    }
    let (u, s, vt) = svd_complex(&m, 4, 4);
    let s0 = s[0].max(1e-300);
    let mut terms = Vec::new();
    for (alpha, &sv) in s.iter().enumerate() {
        if sv <= 1e-13 * s0 {
            continue;
        }
        let op_a = [
            [
                Cpx::new(u[alpha].re, u[alpha].im),
                Cpx::new(u[4 + alpha].re, u[4 + alpha].im),
            ],
            [
                Cpx::new(u[8 + alpha].re, u[8 + alpha].im),
                Cpx::new(u[12 + alpha].re, u[12 + alpha].im),
            ],
        ];
        let off = alpha * 4;
        let op_b = [
            [
                Cpx::new(vt[off].re, vt[off].im),
                Cpx::new(vt[off + 1].re, vt[off + 1].im),
            ],
            [
                Cpx::new(vt[off + 2].re, vt[off + 2].im),
                Cpx::new(vt[off + 3].re, vt[off + 3].im),
            ],
        ];
        terms.push(SchmidtTerm {
            coeff: Cpx::new(sv, 0.0),
            op_a,
            op_b,
        });
    }
    terms
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridFeynmanConfig {
    pub split_qubit: Option<usize>,
    pub max_paths: usize,
    pub num_threads: Option<usize>,
}

impl Default for HybridFeynmanConfig {
    fn default() -> Self {
        Self {
            split_qubit: None,
            max_paths: 65_536,
            num_threads: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridFeynmanReport {
    pub num_qubits: usize,
    pub qubits_a: usize,
    pub qubits_b: usize,
    pub cut_gate_count: usize,
    pub feynman_path_count: usize,
    pub half_state_bytes_each: u64,
    pub amplitudes: Vec<(u64, Cpx)>,
}

type PackedSchmidtTerm = (Cpx, [f64; 4], [f64; 4], [f64; 4], [f64; 4]);

enum SliceStep {
    Local1A(usize, [f64; 4], [f64; 4]),
    Local2A(usize, usize, [f64; 16], [f64; 16]),
    Local1B(usize, [f64; 4], [f64; 4]),
    Local2B(usize, usize, [f64; 16], [f64; 16]),
    Cut {
        q_a: usize,
        q_b: usize,
        terms: Vec<PackedSchmidtTerm>,
    },
}

#[inline]
fn apply_2q_in_half(
    re: &mut [f64],
    im: &mut [f64],
    q0: usize,
    q1: usize,
    u_re: &[f64; 16],
    u_im: &[f64; 16],
) {
    let b0 = 1usize << q0;
    let b1 = 1usize << q1;
    let (lo, hi) = if q0 < q1 { (q0, q1) } else { (q1, q0) };
    let b_lo = 1usize << lo;
    let b_hi = 1usize << hi;
    let dim = re.len();
    // Iterate strictly over the 2^(n-2) base indices with bits `q0` and `q1` cleared.
    let outer_hi = b_hi << 1;
    let outer_lo = b_lo << 1;
    let mut base_hi = 0usize;
    while base_hi < dim {
        let mut base_mid = base_hi;
        while base_mid < base_hi + b_hi {
            for off in 0..b_lo {
                let idx = base_mid + off;
                let p = [idx, idx | b1, idx | b0, idx | b0 | b1];
                let vr = [re[p[0]], re[p[1]], re[p[2]], re[p[3]]];
                let vi = [im[p[0]], im[p[1]], im[p[2]], im[p[3]]];
                for r in 0..4 {
                    let mut ar = 0.0;
                    let mut ai = 0.0;
                    let ro = r * 4;
                    for c in 0..4 {
                        let ur = u_re[ro + c];
                        let ui = u_im[ro + c];
                        if ur == 0.0 && ui == 0.0 {
                            continue;
                        }
                        ar += ur * vr[c] - ui * vi[c];
                        ai += ur * vi[c] + ui * vr[c];
                    }
                    re[p[r]] = ar;
                    im[p[r]] = ai;
                }
            }
            base_mid += outer_lo;
        }
        base_hi += outer_hi;
    }
}

/// Evaluate exact target computational-basis amplitudes of `dag` using Hybrid Schrödinger–Feynman
/// slicing (`O(2^{n/2})` memory per half).
pub fn hybrid_schrodinger_feynman_amplitudes(
    controller: &AdmissionController,
    dag: &DagCircuit,
    target_bitstrings: &[u64],
    cfg: &HybridFeynmanConfig,
) -> Result<HybridFeynmanReport, String> {
    validate_dag_qubits(dag)?;
    if dag.num_qubits < 2 || dag.num_qubits > 64 {
        return Err(format!(
            "Hybrid Feynman requires 2..=64 qubits, got {}",
            dag.num_qubits
        ));
    }
    if cfg.max_paths == 0 {
        return Err("max_paths must be >= 1".into());
    }
    let split = cfg.split_qubit.unwrap_or(dag.num_qubits / 2);
    if split == 0 || split >= dag.num_qubits {
        return Err(format!(
            "split_qubit {split} must be in 1..{}",
            dag.num_qubits
        ));
    }
    let n_a = split;
    let n_b = dag.num_qubits - split;
    let dec_a = admit_statevector_trajectory(controller, n_a);
    if !dec_a.admitted {
        return Err(format!("Hybrid Feynman half A refused: {}", dec_a.reason));
    }
    let dec_b = admit_statevector_trajectory(controller, n_b);
    if !dec_b.admitted {
        return Err(format!("Hybrid Feynman half B refused: {}", dec_b.reason));
    }
    let half_bytes = statevector_working_set_bytes(n_a.max(n_b))
        .ok_or_else(|| "Hybrid Feynman half statevector exceeds shift ceiling".to_string())?;

    if dag.num_qubits < 64 {
        let mask_hi = !((1u64 << dag.num_qubits) - 1);
        for &b in target_bitstrings {
            if (b & mask_hi) != 0 {
                return Err(format!(
                    "target bitstring {b:#x} out of range for {}-qubit circuit",
                    dag.num_qubits
                ));
            }
        }
    }

    let mut steps: Vec<SliceStep> = Vec::new();
    let mut cut_radices: Vec<usize> = Vec::new();
    let mut total_paths: usize = 1;

    for id in dag.topological_order() {
        let nd = &dag.nodes[id];
        if let Some(m2) = nd.op.to_mat2() {
            let (re, im) = mat2_to_soa(&m2);
            let q = nd.qubits[0];
            if q < split {
                steps.push(SliceStep::Local1A(q, re, im));
            } else {
                steps.push(SliceStep::Local1B(q - split, re, im));
            }
        } else if let Some(m4) = nd.op.to_mat4() {
            let q0 = nd.qubits[0];
            let q1 = nd.qubits[1];
            match (q0 < split, q1 < split) {
                (true, true) => {
                    let (re, im) = mat4_to_soa(&m4);
                    steps.push(SliceStep::Local2A(q0, q1, re, im));
                }
                (false, false) => {
                    let (re, im) = mat4_to_soa(&m4);
                    steps.push(SliceStep::Local2B(q0 - split, q1 - split, re, im));
                }
                (true, false) | (false, true) => {
                    let terms = schmidt_decompose_2q(&m4);
                    let r = terms.len();
                    total_paths = total_paths
                        .checked_mul(r)
                        .ok_or_else(|| "Hybrid Feynman path count overflowed usize".to_string())?;
                    if total_paths > cfg.max_paths {
                        return Err(format!(
                            "Hybrid Feynman requires >= {total_paths} paths (> max_paths={})",
                            cfg.max_paths
                        ));
                    }
                    cut_radices.push(r);
                    let packed = if q0 < split {
                        terms
                            .into_iter()
                            .map(|t| {
                                let (ar, ai) = mat2_to_soa(&t.op_a);
                                let (br, bi) = mat2_to_soa(&t.op_b);
                                (t.coeff, ar, ai, br, bi)
                            })
                            .collect()
                    } else {
                        // Gate had (q0 in B, q1 in A): swap op_a and op_b when applying to halves!
                        terms
                            .into_iter()
                            .map(|t| {
                                let (ar, ai) = mat2_to_soa(&t.op_b);
                                let (br, bi) = mat2_to_soa(&t.op_a);
                                (t.coeff, ar, ai, br, bi)
                            })
                            .collect()
                    };
                    let (q_a, q_b) = if q0 < split {
                        (q0, q1 - split)
                    } else {
                        (q1, q0 - split)
                    };
                    steps.push(SliceStep::Cut {
                        q_a,
                        q_b,
                        terms: packed,
                    });
                }
            }
        }
    }

    let mask_a = (1u64 << n_a) - 1;
    let target_pairs: Vec<(usize, usize)> = target_bitstrings
        .iter()
        .map(|&b| ((b & mask_a) as usize, (b >> n_a) as usize))
        .collect();

    let dim_a = 1usize << n_a;
    let dim_b = 1usize << n_b;
    let run_range = |p_start: usize, p_end: usize| -> Vec<Cpx> {
        let mut acc = vec![Cpx::ZERO; target_pairs.len()];
        let mut ra = vec![0.0_f64; dim_a];
        let mut ia = vec![0.0_f64; dim_a];
        let mut rb = vec![0.0_f64; dim_b];
        let mut ib = vec![0.0_f64; dim_b];

        for mut p_idx in p_start..p_end {
            ra.fill(0.0);
            ia.fill(0.0);
            rb.fill(0.0);
            ib.fill(0.0);
            ra[0] = 1.0;
            rb[0] = 1.0;

            let mut weight = Cpx::ONE;
            let mut cut_cursor = 0usize;
            for step in &steps {
                match step {
                    SliceStep::Local1A(q, ur, ui) => {
                        apply_1q_in_slab(&mut ra, &mut ia, 1usize << q, *ur, *ui);
                    }
                    SliceStep::Local2A(q0, q1, ur, ui) => {
                        apply_2q_in_half(&mut ra, &mut ia, *q0, *q1, ur, ui);
                    }
                    SliceStep::Local1B(q, ur, ui) => {
                        apply_1q_in_slab(&mut rb, &mut ib, 1usize << q, *ur, *ui);
                    }
                    SliceStep::Local2B(q0, q1, ur, ui) => {
                        apply_2q_in_half(&mut rb, &mut ib, *q0, *q1, ur, ui);
                    }
                    SliceStep::Cut { q_a, q_b, terms } => {
                        let rad = cut_radices[cut_cursor];
                        let choice = p_idx % rad;
                        p_idx /= rad;
                        cut_cursor += 1;
                        let (c, ar, ai, br, bi) = &terms[choice];
                        weight = weight * *c;
                        apply_1q_in_slab(&mut ra, &mut ia, 1usize << q_a, *ar, *ai);
                        apply_1q_in_slab(&mut rb, &mut ib, 1usize << q_b, *br, *bi);
                    }
                }
            }
            for (t_i, &(xa, xb)) in target_pairs.iter().enumerate() {
                let amp_a = Cpx::new(ra[xa], ia[xa]);
                let amp_b = Cpx::new(rb[xb], ib[xb]);
                acc[t_i] = acc[t_i] + weight * amp_a * amp_b;
            }
        }
        acc
    };

    let threads = {
        #[cfg(target_arch = "wasm32")]
        {
            1
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            cfg.num_threads
                .unwrap_or_else(default_num_threads)
                .max(1)
                .min(total_paths)
        }
    };

    let totals = {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if threads > 1 && total_paths >= 2 {
                let per = total_paths.div_ceil(threads);
                let partials: Vec<Vec<Cpx>> = std::thread::scope(|s| {
                    let mut handles = Vec::new();
                    let mut start = 0usize;
                    while start < total_paths {
                        let end = (start + per).min(total_paths);
                        handles.push(s.spawn(move || run_range(start, end)));
                        start = end;
                    }
                    handles
                        .into_iter()
                        .map(|h| h.join().expect("feynman worker panicked"))
                        .collect()
                });
                let mut sum = vec![Cpx::ZERO; target_pairs.len()];
                for p in partials {
                    for (dst, src) in sum.iter_mut().zip(p) {
                        *dst = *dst + src;
                    }
                }
                sum
            } else {
                run_range(0, total_paths)
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = threads;
            run_range(0, total_paths)
        }
    };

    let amplitudes = target_bitstrings.iter().copied().zip(totals).collect();

    Ok(HybridFeynmanReport {
        num_qubits: dag.num_qubits,
        qubits_a: n_a,
        qubits_b: n_b,
        cut_gate_count: cut_radices.len(),
        feynman_path_count: total_paths,
        half_state_bytes_each: half_bytes,
        amplitudes,
    })
}

// ---------------------------------------------------------------------------
// XEB Porter–Thomas Verifier & Deterministic Benchmark Circuit Builders
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PorterThomasReport {
    pub num_qubits: usize,
    pub dim: usize,
    pub mean_dp: f64,
    pub second_moment_dp: f64,
    pub variance_dp: f64,
    pub speckle_purity: f64,
    pub linear_xeb: f64,
    pub ks_statistic: f64,
}

/// Verify whether an output probability vector obeys the Porter–Thomas exponential law
/// `P(p) = D * exp(-D * p)`: `E[D*p] = 1`, `E[(D*p)^2] = 2`, `sqrt(Var(D*p)) = 1`.
pub fn analyze_porter_thomas(probs: &[f64]) -> Result<PorterThomasReport, String> {
    if probs.is_empty() || !probs.len().is_power_of_two() {
        return Err(format!(
            "probability vector length {} must be a positive power of 2",
            probs.len()
        ));
    }
    let dim = probs.len();
    let d_f = dim as f64;
    let num_qubits = dim.trailing_zeros() as usize;

    let mut xs = Vec::with_capacity(dim);
    let mut sum1 = 0.0_f64;
    let mut sum2 = 0.0_f64;
    for (i, &p) in probs.iter().enumerate() {
        if !p.is_finite() || p < -1e-12 {
            return Err(format!("invalid probability {p} at basis state {i}"));
        }
        let x = (d_f * p).max(0.0);
        xs.push(x);
        sum1 += x;
        sum2 += x * x;
    }
    let mean_dp = sum1 / d_f;
    let second_moment_dp = sum2 / d_f;
    let variance_dp = (second_moment_dp - mean_dp * mean_dp).max(0.0);
    let speckle_purity = variance_dp.sqrt();
    let linear_xeb = second_moment_dp - 1.0;

    xs.sort_by(|a, b| a.total_cmp(b));
    let mut ks = 0.0_f64;
    for (i, &x) in xs.iter().enumerate() {
        let cdf_theo = 1.0 - (-x).exp();
        let f_lo = (i as f64) / d_f;
        let f_hi = ((i + 1) as f64) / d_f;
        ks = ks.max((f_hi - cdf_theo).abs()).max((f_lo - cdf_theo).abs());
    }

    Ok(PorterThomasReport {
        num_qubits,
        dim,
        mean_dp,
        second_moment_dp,
        variance_dp,
        speckle_purity,
        linear_xeb,
        ks_statistic: ks,
    })
}

/// Deterministic deep scrambling random quantum circuit (Haar-like 1Q + staggered 2Q entanglers).
pub fn build_deep_random_circuit(
    n_qubits: usize,
    depth: usize,
    seed: u64,
) -> Result<DagCircuit, String> {
    if n_qubits < 2 {
        return Err("random circuit requires >= 2 qubits".into());
    }
    let mut dag = DagCircuit::new(n_qubits);
    let mut rng = SplitMix64::new(seed);
    for layer in 0..depth {
        for q in 0..n_qubits {
            let a = (rng.next_f64() - 0.5) * 2.0 * PI;
            // Exact Haar SU(2) polar angle distribution P(theta) = 0.5 sin(theta).
            let b = (1.0 - 2.0 * rng.next_f64()).clamp(-1.0, 1.0).acos();
            let c = (rng.next_f64() - 0.5) * 2.0 * PI;
            dag.add_op(DagGateOp::Rz { theta: a }, vec![q])?;
            dag.add_op(DagGateOp::Ry { theta: b }, vec![q])?;
            dag.add_op(DagGateOp::Rz { theta: c }, vec![q])?;
        }
        let start = layer % 2;
        let mut q = start;
        while q + 1 < n_qubits {
            match (layer + q) % 3 {
                0 => dag.add_op(DagGateOp::Cz, vec![q, q + 1])?,
                1 => dag.add_op(DagGateOp::Cx, vec![q, q + 1])?,
                _ => {
                    let th = (rng.next_f64() * 0.6 + 0.2) * PI;
                    let c = th.cos();
                    let s = th.sin();
                    let mat = [
                        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
                        [Cpx::ZERO, Cpx::new(c, 0.0), Cpx::new(0.0, -s), Cpx::ZERO],
                        [Cpx::ZERO, Cpx::new(0.0, -s), Cpx::new(c, 0.0), Cpx::ZERO],
                        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::ONE],
                    ];
                    dag.add_op(
                        DagGateOp::Unitary2Q {
                            matrix: Box::new(mat),
                        },
                        vec![q, q + 1],
                    )?
                }
            };
            q += 2;
        }
    }
    Ok(dag)
}

/// Compact 24Q (256 MiB SoA) multi-layer entangling benchmark circuit designed to execute cleanly
/// under `NativeDesktop` admission in unoptimized debug builds.
pub fn build_24q_benchmark_circuit(
    n_qubits: usize,
    layers: usize,
    seed: u64,
) -> Result<DagCircuit, String> {
    if n_qubits < 2 {
        return Err("benchmark circuit requires >= 2 qubits".into());
    }
    let mut dag = DagCircuit::new(n_qubits);
    let mut rng = SplitMix64::new(seed);
    for q in 0..n_qubits {
        dag.add_op(DagGateOp::H, vec![q])?;
    }
    for layer in 0..layers {
        let start = layer % 2;
        let mut q = start;
        while q + 1 < n_qubits {
            if layer % 2 == 0 {
                dag.add_op(DagGateOp::Cx, vec![q, q + 1])?;
            } else {
                dag.add_op(DagGateOp::Cz, vec![q, q + 1])?;
            }
            q += 2;
        }
        if layer + 1 < layers {
            for q in (0..n_qubits).step_by(2) {
                let ang = (rng.next_f64() - 0.5) * PI;
                dag.add_op(DagGateOp::Rz { theta: ang }, vec![q])?;
            }
        }
    }
    Ok(dag)
}
