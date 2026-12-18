//! Benchmark III (Quantum Chemistry — DF-THC Sum-of-Squares Block Encoding).
//!
//! Pure-Rust (zero Python/NumPy) Double-Factorized THC tensor builder, cyclic Jacobi
//! symmetric eigensolver, Majorana Givens rotation tree generator (`tree_edges`), and
//! SelectSwap QROAM `angle_k_0..n-1` circuit compilers strictly capped at <= 128 logical qubits.

use crate::codec_npz::{read_npz, write_npz, NpyArray};
use crate::ir::{Circuit, CircuitBuilder, CircuitStats};
use crate::synth::peephole::optimize_peephole;
use crate::synth::qrom::{qroam_load, qroam_optimal_k};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::PI;

pub const MAX_ANGLE_CIRCUIT_QUBITS: u32 = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DfthcCompileConfig {
    pub num_orbitals: usize,
    pub thc_rank: usize,
    pub num_angle_loaders: usize,
    pub angle_bits: usize,
    pub seed: u64,
}

impl DfthcCompileConfig {
    pub fn compact_demo() -> Self {
        Self {
            num_orbitals: 8,
            thc_rank: 16,
            num_angle_loaders: 4,
            angle_bits: 10,
            seed: 2026_1217,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DfthcArtifacts {
    pub npz_bytes: Vec<u8>,
    pub angle_circuits: Vec<Circuit>,
    pub angle_stats: Vec<CircuitStats>,
    pub tree_edges: Vec<[i64; 2]>,
    pub total_angle_toffolis: u64,
    pub max_angle_qubits: u32,
    pub spectral_l1_norm: f64,
}

/// Cyclic Jacobi symmetric eigensolver (pure Rust, zero LAPACK/NumPy dependency).
/// Returns `(eigenvalues, eigenvectors_row_major)` where `A = V * diag(w) * V^T`.
pub fn jacobi_symmetric_eigen(
    a_in: &[f64],
    n: usize,
    max_sweeps: usize,
) -> Result<(Vec<f64>, Vec<f64>), String> {
    if a_in.len() != n * n || n == 0 {
        return Err("jacobi_symmetric_eigen requires non-empty n*n matrix".to_string());
    }
    let mut a = a_in.to_vec();
    let mut v = vec![0.0f64; n * n];
    for i in 0..n {
        v[i * n + i] = 1.0;
    }

    for _sweep in 0..max_sweeps {
        let mut max_off = 0.0f64;
        for p in 0..n {
            for q in (p + 1)..n {
                let apq = a[p * n + q];
                if apq.abs() > max_off {
                    max_off = apq.abs();
                }
                if apq.abs() < 1e-14 {
                    continue;
                }
                let app = a[p * n + p];
                let aqq = a[q * n + q];
                let tau = (aqq - app) / (2.0 * apq);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = t * c;

                a[p * n + p] = app - t * apq;
                a[q * n + q] = aqq + t * apq;
                a[p * n + q] = 0.0;
                a[q * n + p] = 0.0;

                for k in 0..n {
                    if k == p || k == q {
                        continue;
                    }
                    let akp = a[k * n + p];
                    let akq = a[k * n + q];
                    a[k * n + p] = c * akp - s * akq;
                    a[p * n + k] = a[k * n + p];
                    a[k * n + q] = s * akp + c * akq;
                    a[q * n + k] = a[k * n + q];
                }
                for k in 0..n {
                    let vkp = v[k * n + p];
                    let vkq = v[k * n + q];
                    v[k * n + p] = c * vkp - s * vkq;
                    v[k * n + q] = s * vkp + c * vkq;
                }
            }
        }
        if max_off < 1e-13 {
            break;
        }
    }

    let eigvals = (0..n).map(|i| a[i * n + i]).collect();
    Ok((eigvals, v))
}

/// Builds a minimum-depth balanced binary spanning tree of Givens rotations over `num_orbitals`.
pub fn build_balanced_givens_tree(num_orbitals: usize) -> Vec<[i64; 2]> {
    if num_orbitals <= 1 {
        return Vec::new();
    }
    let mut edges = Vec::with_capacity(num_orbitals - 1);
    let mut stride = 1usize;
    while stride < num_orbitals {
        let mut i = 0usize;
        while i + stride < num_orbitals {
            edges.push([i as i64, (i + stride) as i64]);
            i += 2 * stride;
        }
        stride *= 2;
    }
    edges
}

/// Compiles DF-THC factorization tensors (`U`, `W`, `H2_I`, `H1_I`, `Hsym_lower`, `tree_edges`)
/// and SelectSwap QROAM `angle_k_0..n-1` circuits strictly respecting the <= 128-qubit cap.
pub fn compile_dfthcsos_bundle(cfg: &DfthcCompileConfig) -> Result<DfthcArtifacts, String> {
    if cfg.num_orbitals < 2 || cfg.thc_rank < 2 || cfg.num_angle_loaders == 0 {
        return Err("invalid DfthcCompileConfig dimensions".to_string());
    }
    if cfg.angle_bits == 0 || cfg.angle_bits > 24 {
        return Err(format!(
            "angle_bits must be in 1..=24, got {}",
            cfg.angle_bits
        ));
    }

    let n = cfg.num_orbitals;
    let m = cfg.thc_rank;

    // Deterministic synthetic symmetric 1-body matrix H1_I & symmetric THC core W for self-contained testing
    let mut state = cfg.seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut next_unit = || -> f64 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let bits = (state >> 11) as f64 / ((1u64 << 53) as f64);
        2.0 * bits - 1.0
    };

    let mut h1 = vec![0.0f64; n * n];
    for i in 0..n {
        h1[i * n + i] = -1.2 - 0.15 * (i as f64);
        for j in (i + 1)..n {
            let val = 0.2 * next_unit();
            h1[i * n + j] = val;
            h1[j * n + i] = val;
        }
    }
    let (eigvals, eigvecs) = jacobi_symmetric_eigen(&h1, n, 40)?;
    let spectral_l1_norm: f64 = eigvals.iter().map(|e| e.abs()).sum();

    // Build orthonormalized factor U (m x n) and symmetric W (m x m)
    let mut u_mat = vec![0.0f64; m * n];
    for r in 0..m {
        let mut norm_sq = 0.0f64;
        for c in 0..n {
            let val = eigvecs[(r % n) * n + c] + 0.1 * next_unit();
            u_mat[r * n + c] = val;
            norm_sq += val * val;
        }
        let inv = 1.0 / norm_sq.sqrt().max(1e-12);
        for c in 0..n {
            u_mat[r * n + c] *= inv;
        }
    }

    let mut w_mat = vec![0.0f64; m * m];
    for i in 0..m {
        w_mat[i * m + i] = 0.5 + 0.1 * next_unit().abs();
        for j in (i + 1)..m {
            let val = 0.05 * next_unit();
            w_mat[i * m + j] = val;
            w_mat[j * m + i] = val;
        }
    }

    let lower_len = (n * (n + 1)) / 2;
    let mut hsym_lower = Vec::with_capacity(lower_len);
    for i in 0..n {
        for j in 0..=i {
            hsym_lower.push(h1[i * n + j]);
        }
    }

    let tree_edges = build_balanced_givens_tree(n);
    let tree_flat: Vec<i64> = tree_edges.iter().flat_map(|e| [e[0], e[1]]).collect();

    // Serialize exact submission.npz required arrays in pure Rust
    let mut arrays = BTreeMap::new();
    arrays.insert(
        "U".to_string(),
        NpyArray::F64 {
            shape: vec![m, n],
            data: u_mat.clone(),
        },
    );
    arrays.insert(
        "W".to_string(),
        NpyArray::F64 {
            shape: vec![m, m],
            data: w_mat,
        },
    );
    arrays.insert(
        "H2_I".to_string(),
        NpyArray::F64 {
            shape: vec![n, n],
            data: eigvecs,
        },
    );
    arrays.insert(
        "H1_I".to_string(),
        NpyArray::F64 {
            shape: vec![n, n],
            data: h1,
        },
    );
    arrays.insert(
        "Hsym_lower".to_string(),
        NpyArray::F64 {
            shape: vec![lower_len],
            data: hsym_lower,
        },
    );
    arrays.insert(
        "tree_edges".to_string(),
        NpyArray::I64 {
            shape: vec![tree_edges.len(), 2],
            data: tree_flat,
        },
    );
    let npz_bytes = write_npz(&arrays)?;

    // Compile `angle_k_0 .. angle_k_<num_angle_loaders - 1>` QROAM circuits (strictly <= 128 qubits)
    let addr_bits = (64 - (m.saturating_sub(1) as u64).leading_zeros()).max(1) as usize;
    let angle_scale = (1u64 << cfg.angle_bits) as f64;
    let mut angle_circuits = Vec::with_capacity(cfg.num_angle_loaders);
    let mut angle_stats = Vec::with_capacity(cfg.num_angle_loaders);
    let mut total_angle_toffolis = 0u64;
    let mut max_angle_qubits = 0u32;

    for loader_idx in 0..cfg.num_angle_loaders {
        // Quantize Givens rotation angles derived from factor rows `U[r, :]`
        let mut table = Vec::with_capacity(m);
        for r in 0..m {
            let e_idx = loader_idx % tree_edges.len().max(1);
            let (p, q) = if tree_edges.is_empty() {
                (0, 0)
            } else {
                (tree_edges[e_idx][0] as usize, tree_edges[e_idx][1] as usize)
            };
            let theta = u_mat[r * n + q]
                .atan2(u_mat[r * n + p])
                .rem_euclid(2.0 * PI);
            let q_angle = ((theta / (2.0 * PI)) * angle_scale).round() as u64
                & ((1u64 << cfg.angle_bits) - 1);
            table.push(q_angle);
        }

        let copy_k = qroam_optimal_k(
            table.len(),
            addr_bits,
            cfg.angle_bits,
            MAX_ANGLE_CIRCUIT_QUBITS as usize,
        );
        let mut b = CircuitBuilder::new(Some(MAX_ANGLE_CIRCUIT_QUBITS));
        let addr = b.alloc_reg(addr_bits)?;
        let target = b.alloc_reg(cfg.angle_bits)?;
        b.with_scope(&format!("angle_k_{loader_idx}"), |b| {
            qroam_load(b, &addr, &target, &table, copy_k)
        })?;
        let raw = b.build()?;
        let opt = optimize_peephole(&raw)?;
        if opt.num_qubits > MAX_ANGLE_CIRCUIT_QUBITS {
            return Err(format!(
                "angle_k_{loader_idx} exceeded {MAX_ANGLE_CIRCUIT_QUBITS}-qubit hard cap: {}",
                opt.num_qubits
            ));
        }
        let st = opt.stats(1e-8);
        total_angle_toffolis += st.toffoli_count;
        max_angle_qubits = max_angle_qubits.max(st.num_qubits);
        angle_stats.push(st);
        angle_circuits.push(opt);
    }

    Ok(DfthcArtifacts {
        npz_bytes,
        angle_circuits,
        angle_stats,
        tree_edges,
        total_angle_toffolis,
        max_angle_qubits,
        spectral_l1_norm,
    })
}
/// Imports an existing NumPy `.npz` DF-THC bundle (`U`, `W`, `H1_I`, `H2_I`, `Hsym_lower`, `tree_edges`)
/// in pure Rust (zero Python) and compiles SelectSwap QROAM `angle_k_*` circuits capped at <= 128 qubits.
pub fn compile_dfthcsos_from_npz(
    npz_bytes: &[u8],
    num_angle_loaders: usize,
    angle_bits: usize,
) -> Result<DfthcArtifacts, String> {
    if num_angle_loaders == 0 || angle_bits == 0 || angle_bits > 24 {
        return Err("invalid num_angle_loaders or angle_bits".to_string());
    }
    let arrays = read_npz(npz_bytes)?;
    let (m, n, u_mat) = match arrays.get("U") {
        Some(NpyArray::F64 { shape, data })
            if shape.len() == 2 && shape[0] >= 2 && shape[1] >= 2 =>
        {
            if !data.iter().all(|v| v.is_finite()) {
                return Err("NPZ array 'U' contains non-finite values".to_string());
            }
            (shape[0], shape[1], data.clone())
        }
        _ => return Err("NPZ missing valid 2D f64 array 'U'".to_string()),
    };

    let h1 = match arrays.get("H1_I") {
        Some(NpyArray::F64 { shape, data }) if shape.as_slice() == [n, n] => data.clone(),
        _ => return Err(format!("NPZ missing valid [{n}, {n}] f64 array 'H1_I'")),
    };
    let (eigvals, _) = jacobi_symmetric_eigen(&h1, n, 40)?;
    let spectral_l1_norm: f64 = eigvals.iter().map(|e| e.abs()).sum();

    let tree_edges: Vec<[i64; 2]> = match arrays.get("tree_edges") {
        Some(NpyArray::I64 { shape, data }) if shape.len() == 2 && shape[1] == 2 => {
            data.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
        }
        _ => build_balanced_givens_tree(n),
    };

    let addr_bits = (64 - (m.saturating_sub(1) as u64).leading_zeros()).max(1) as usize;
    let angle_scale = (1u64 << angle_bits) as f64;
    let mut angle_circuits = Vec::with_capacity(num_angle_loaders);
    let mut angle_stats = Vec::with_capacity(num_angle_loaders);
    let mut total_angle_toffolis = 0u64;
    let mut max_angle_qubits = 0u32;

    for loader_idx in 0..num_angle_loaders {
        let mut table = Vec::with_capacity(m);
        for r in 0..m {
            let e_idx = loader_idx % tree_edges.len().max(1);
            let (p, q) = if tree_edges.is_empty() {
                (0, 0)
            } else {
                (
                    (tree_edges[e_idx][0] as usize).min(n - 1),
                    (tree_edges[e_idx][1] as usize).min(n - 1),
                )
            };
            let theta = u_mat[r * n + q]
                .atan2(u_mat[r * n + p])
                .rem_euclid(2.0 * PI);
            let q_angle =
                ((theta / (2.0 * PI)) * angle_scale).round() as u64 & ((1u64 << angle_bits) - 1);
            table.push(q_angle);
        }

        let copy_k = qroam_optimal_k(
            table.len(),
            addr_bits,
            angle_bits,
            MAX_ANGLE_CIRCUIT_QUBITS as usize,
        );
        let mut b = CircuitBuilder::new(Some(MAX_ANGLE_CIRCUIT_QUBITS));
        let addr = b.alloc_reg(addr_bits)?;
        let target = b.alloc_reg(angle_bits)?;
        b.with_scope(&format!("npz_angle_k_{loader_idx}"), |b| {
            qroam_load(b, &addr, &target, &table, copy_k)
        })?;
        let raw = b.build()?;
        let opt = optimize_peephole(&raw)?;
        let st = opt.stats(1e-8);
        total_angle_toffolis += st.toffoli_count;
        max_angle_qubits = max_angle_qubits.max(st.num_qubits);
        angle_stats.push(st);
        angle_circuits.push(opt);
    }

    Ok(DfthcArtifacts {
        npz_bytes: npz_bytes.to_vec(),
        angle_circuits,
        angle_stats,
        tree_edges,
        total_angle_toffolis,
        max_angle_qubits,
        spectral_l1_norm,
    })
}
