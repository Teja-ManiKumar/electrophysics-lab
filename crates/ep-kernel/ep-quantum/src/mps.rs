//! Matrix Product State (MPS) engine — the offline low-entanglement path
//! (WP-5.3, 03 §4 / 02 §2.3).
//!
//! Exact representation of low-entanglement states up to
//! [`MPS_MAX_QUBITS`] = 500 qubits with a configurable bond-dimension cap
//! `chi_max`. Open-boundary MPS in the mixed canonical (Vidal) form with a
//! tracked orthogonality center; gates are applied by contracting the
//! supporting tensors and re-factorizing with an in-house complex
//! one-sided-Jacobi SVD ([`svd_complex`]).
//!
//! # Truncation
//!
//! Every factorization discards singular values below `s₀·1e-12` (lossless
//! numerical-zero compression) and enforces `chi_max`. Discarding NON-zero
//! weight is a truncation: its exact discarded weight `Σ s²` is accumulated
//! into [`TruncationTelemetry`] (reported as a 2-norm error) and flips the
//! provenance badge from [`MPS_PROVENANCE_EXACT`] (`SIMULATED_PHYSICS_MODEL`)
//! to [`MPS_PROVENANCE_TRUNCATED`] (`SIMULATED_NOISY_QUANTUM`, Builder Rule
//! 5) — the telemetry is never hidden.
//!
//! # Gates
//!
//! - 1-qubit gates at any site (exact tensor contraction).
//! - Nearest-neighbor 2-qubit gates via the two-site tensor + SVD.
//! - Long-range 2-qubit gates routed by explicit SWAP chains there and back
//!   (each SWAP itself an NN two-site gate; all truncations reported).
//!
//! # Observables
//!
//! Local expectation values `⟨ψ|O_k|ψ⟩` via full transfer-matrix
//! contraction, seeded sequential measurement sampling (exact conditional
//! projection per site), and full state-vector amplitudes for small `n`
//! (bounded: `2^n ≤ 2^16`) — the parity oracle against the exact
//! density-matrix solver ([`crate::lindblad::DensityMatrix`]) is asserted in
//! `tests/mps_oracle.rs` (≤ 1e-9 on 6-qubit seeded random circuits).
//!
//! # Admission (fail-closed, 02 §2.3)
//!
//! Construction is refused — with the honest `{ admitted, reason }` payload —
//! when `n > 500`, `chi_max = 0`, or the estimated working set
//! ([`mps_working_set_bytes`]: `n·(2·chi²)·16` bytes + header) exceeds the
//! ep-core arena budget (`AdmissionRequest::Arena`, ≤ 512 MB). Nothing is
//! allocated before admission.
//!
//! No unsafe; no I/O; wasm32-compatible.

use crate::lindblad::{Mulberry32, Op2};
use crate::trajectory_sim::SplitMix64;
use ep_core::admission::{AdmissionController, AdmissionDecision, AdmissionRequest};
use std::collections::BTreeMap;
use std::ops::{Add, Mul};

/// Structural ceiling of the MPS offline path (02 §2.3: up to 500 qubits).
pub const MPS_MAX_QUBITS: usize = 500;

/// Badge for an untruncated (exact) MPS representation.
pub const MPS_PROVENANCE_EXACT: &str = "SIMULATED_PHYSICS_MODEL";
/// Badge once any non-zero truncation weight has been discarded.
pub const MPS_PROVENANCE_TRUNCATED: &str = "SIMULATED_NOISY_QUANTUM";

/// Numerical-zero threshold relative to the largest singular value.
const S_REL_ZERO: f64 = 1e-12;

/// Estimated working-set bytes for an `n`-qubit MPS with cap `chi`:
/// `n·(2·chi²)·16` (complex f64 tensors, worst-case bonds) + header.
/// `None` on arithmetic overflow (refused upstream).
pub fn mps_working_set_bytes(n_qubits: usize, chi_max: usize) -> Option<u64> {
    let per_tensor = chi_max
        .checked_mul(2)?
        .checked_mul(chi_max)?
        .checked_mul(16)?;
    u64::try_from(n_qubits.checked_mul(per_tensor)?)
        .ok()?
        .checked_add(64)
}

/// Fail-closed ep-core admission for an MPS allocation (arena budget).
pub fn admit_mps(
    controller: &AdmissionController,
    n_qubits: usize,
    chi_max: usize,
) -> AdmissionDecision {
    if n_qubits == 0 {
        return AdmissionDecision {
            admitted: false,
            reason: "MPS: nQubits must be ≥ 1".into(),
        };
    }
    if n_qubits > MPS_MAX_QUBITS {
        return AdmissionDecision {
            admitted: false,
            reason: format!(
                "MPS cap: {n_qubits} qubits > {MPS_MAX_QUBITS} (the MPS offline path is bounded at 500; the interactive exact path covers ≤ 6)"
            ),
        };
    }
    if chi_max == 0 {
        return AdmissionDecision {
            admitted: false,
            reason: "MPS: chi_max must be ≥ 1".into(),
        };
    }
    let Some(bytes) = mps_working_set_bytes(n_qubits, chi_max) else {
        return AdmissionDecision {
            admitted: false,
            reason: format!(
                "MPS: working-set estimate overflows for {n_qubits} qubits × chi {chi_max} (refused, never clamped)"
            ),
        };
    };
    controller.admit(&AdmissionRequest::Arena { bytes })
}

/// Double-precision complex scalar.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct C64 {
    pub re: f64,
    pub im: f64,
}

impl std::ops::Mul for C64 {
    type Output = C64;
    fn mul(self, o: C64) -> C64 {
        C64 {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
}

impl std::ops::Add for C64 {
    type Output = C64;
    fn add(self, o: C64) -> C64 {
        C64 {
            re: self.re + o.re,
            im: self.im + o.im,
        }
    }
}
impl C64 {
    pub const ZERO: C64 = C64 { re: 0.0, im: 0.0 };
    pub const ONE: C64 = C64 { re: 1.0, im: 0.0 };

    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    pub fn conj(self) -> C64 {
        C64 {
            re: self.re,
            im: -self.im,
        }
    }

    pub fn scale(self, s: f64) -> C64 {
        C64 {
            re: self.re * s,
            im: self.im * s,
        }
    }

    pub fn norm2(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
}

/// One MPS site tensor: shape `(left_bond, 2, right_bond)`, row-major
/// complex storage.
#[derive(Debug, Clone)]
struct Tensor {
    dl: usize,
    dr: usize,
    data: Vec<C64>, // ((l·2 + phys)·dr + r)
}

impl Tensor {
    fn zeros(dl: usize, dr: usize) -> Self {
        Self {
            dl,
            dr,
            data: vec![C64::ZERO; dl * 2 * dr],
        }
    }

    #[inline]
    fn at(&self, l: usize, phys: usize, r: usize) -> C64 {
        self.data[(l * 2 + phys) * self.dr + r]
    }

    #[inline]
    fn set(&mut self, l: usize, phys: usize, r: usize, v: C64) {
        self.data[(l * 2 + phys) * self.dr + r] = v;
    }
}

/// Exact truncation telemetry (03 §4 "honest truncation-error reporting").
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TruncationTelemetry {
    /// Number of factorizations that discarded non-zero weight.
    pub truncations: usize,
    /// Σ of every discarded singular-value weight (Σ s²). The accumulated
    /// 2-norm error bound is [`Self::error_norm`].
    pub discarded_weight: f64,
    /// Largest single-truncation discarded weight.
    pub max_discarded_weight: f64,
}

impl TruncationTelemetry {
    /// Accumulated truncation error as a 2-norm: `sqrt(Σ discarded weights)`.
    pub fn error_norm(&self) -> f64 {
        self.discarded_weight.sqrt()
    }
}

fn col_norm2(w: &[C64], rows: usize, cols: usize, col: usize) -> f64 {
    let mut s = 0.0;
    for i in 0..rows {
        s += w[i * cols + col].norm2();
    }
    s
}

/// ⟨w_p, w_q⟩ = Σ_i w_p[i]·conj(w_q[i]).
fn gram(w: &[C64], rows: usize, cols: usize, p: usize, q: usize) -> C64 {
    let mut s = C64::ZERO;
    for i in 0..rows {
        s = s.add(w[i * cols + p].mul(w[i * cols + q].conj()));
    }
    s
}

/// Complex SVD of a `rows×cols` row-major matrix via one-sided Jacobi.
/// Returns `(u, s, vt)` with `u` (rows×k), singular values `s` descending
/// (k = min(rows, cols)) and `vt` (k×cols): `g = u·diag(s)·vt`.
///
/// Wide matrices (`cols > rows`) are routed through the conjugate transpose
/// — one-sided Jacobi column orthogonalization is only reliable when the
/// column count does not exceed the ambient dimension (a wide matrix's
/// excess columns cannot be driven to zero by rotations alone).
pub fn svd_complex(g: &[C64], rows: usize, cols: usize) -> (Vec<C64>, Vec<f64>, Vec<C64>) {
    assert!(rows > 0 && cols > 0, "svd of empty matrix");
    let k = rows.min(cols);
    if cols > rows {
        // M = G† is tall: svd(M) = U_M·S·V_M† ⇒ G = V_M·S·U_M†.
        let m: Vec<C64> = (0..cols)
            .flat_map(|j| (0..rows).map(move |i| g[i * cols + j].conj()))
            .collect();
        let (u_m, s, vt_m) = svd_tall_core(&m, cols, rows);
        // u_G = V_M = conj-T(vt_m) — vt_m is (k × rows_G): conj-T → (rows_G × k).
        let u = conj_transpose(&vt_m, k, rows);
        // vt_G = U_M† = conj-T(u_m) — u_m is (cols_G × k): conj-T → (k × cols_G).
        let vt = conj_transpose(&u_m, cols, k);
        return (u, s, vt);
    }
    svd_tall_core(g, rows, cols)
}

/// `conj-transpose` of an R×C row-major matrix → C×R.
fn conj_transpose(m: &[C64], r: usize, c: usize) -> Vec<C64> {
    let mut out = vec![C64::ZERO; c * r];
    for i in 0..r {
        for j in 0..c {
            out[j * r + i] = m[i * c + j].conj();
        }
    }
    out
}

/// One-sided Jacobi core (requires `cols ≤ rows` — see [`svd_complex`]).
fn svd_tall_core(g: &[C64], rows: usize, cols: usize) -> (Vec<C64>, Vec<f64>, Vec<C64>) {
    let k = rows.min(cols);
    let mut w = g.to_vec();
    let mut v = vec![C64::ZERO; cols * cols];
    for j in 0..cols {
        v[j * cols + j] = C64::ONE;
    }
    for _sweep in 0..100 {
        let mut diag2 = 0.0f64;
        let mut off2 = 0.0f64;
        for p in 0..cols {
            diag2 += col_norm2(&w, rows, cols, p);
            for q in (p + 1)..cols {
                off2 += gram(&w, rows, cols, p, q).norm2();
            }
        }
        if off2 <= 1e-15 * diag2.max(1e-300) {
            break;
        }
        for p in 0..cols {
            for q in (p + 1)..cols {
                let a = col_norm2(&w, rows, cols, p);
                let b = col_norm2(&w, rows, cols, q);
                let gamma = gram(&w, rows, cols, p, q); // ⟨w_p, w_q⟩
                if gamma.norm2() <= 1e-30 * a.max(1e-300) * b.max(1e-300) {
                    continue; // already orthogonal
                }
                // 2×2 Hermitian [[a, γ],[conj γ, b]] — rotate to diagonal.
                let m = (a + b) / 2.0;
                let r = (((a - b) / 2.0).powi(2) + gamma.norm2()).sqrt();
                let l1 = m + r;
                let diff = l1 - a;
                let n1 = (gamma.norm2() + diff * diff).sqrt();
                if n1 == 0.0 {
                    continue;
                }
                // The Hermitian matrix in the J†·H·J sense carries the
                // conjugation on the FIRST factor: H01 = conj(⟨w_p, w_q⟩).
                // Eigenvectors: v1 = (H01, λ1−a), v2 = (λ1−a, −H01̄).
                let j11 = gamma.conj().scale(1.0 / n1);
                let j21 = C64::new(diff / n1, 0.0);
                let j12 = C64::new(diff / n1, 0.0);
                let j22 = gamma.scale(-1.0 / n1);
                for i in 0..rows {
                    let wp = w[i * cols + p];
                    let wq = w[i * cols + q];
                    w[i * cols + p] = wp.mul(j11).add(wq.mul(j21));
                    w[i * cols + q] = wp.mul(j12).add(wq.mul(j22));
                }
                for i in 0..cols {
                    let vp = v[i * cols + p];
                    let vq = v[i * cols + q];
                    v[i * cols + p] = vp.mul(j11).add(vq.mul(j21));
                    v[i * cols + q] = vp.mul(j12).add(vq.mul(j22));
                }
            }
        }
    }
    // Singular values = column norms; sort descending.
    let mut order: Vec<usize> = (0..cols).collect();
    let s_all: Vec<f64> = (0..cols)
        .map(|c| col_norm2(&w, rows, cols, c).sqrt())
        .collect();
    order.sort_by(|&x, &y| s_all[y].partial_cmp(&s_all[x]).expect("finite norms"));
    let s: Vec<f64> = order.iter().map(|&c| s_all[c]).collect();
    let mut u = vec![C64::ZERO; rows * k];
    for t in 0..k {
        let col = order[t];
        let st = s[t];
        if st <= 0.0 {
            continue;
        }
        for i in 0..rows {
            u[i * k + t] = w[i * cols + col].scale(1.0 / st);
        }
    }
    let mut vt = vec![C64::ZERO; k * cols];
    for t in 0..k {
        let col = order[t];
        for j in 0..cols {
            vt[t * cols + j] = v[j * cols + col].conj();
        }
    }
    (u, s, vt)
}

/// Truncated SVD of the two-site matrix with explicit relative singular-value
/// cutoff `eps_svd` in addition to `chi_max`. Returns
/// `(u, sv_carrier, kept, discarded_weight, total_weight)`.
pub fn svd_truncate_with_cutoff(
    m: &[C64],
    rows: usize,
    cols: usize,
    chi_max: usize,
    eps_svd: f64,
) -> (Vec<C64>, Vec<C64>, usize, f64, f64) {
    let k = rows.min(cols);
    let (u, s, vt) = svd_complex(m, rows, cols);
    let total_sq: f64 = s.iter().map(|v| v * v).sum();
    let s_max = s[0];
    if s_max <= 0.0 {
        return (
            vec![C64::ZERO; rows],
            vec![C64::ZERO; cols],
            1,
            0.0,
            total_sq,
        );
    }
    let nonzero = s.iter().filter(|&&v| v > s_max * S_REL_ZERO).count().max(1);
    let thresh = eps_svd.max(S_REL_ZERO);
    let above_eps = s.iter().filter(|&&v| v > s_max * thresh).count().max(1);
    let kept = above_eps.min(chi_max).max(1);
    let discarded: f64 = s[kept..nonzero].iter().map(|v| v * v).sum();
    let mut uc = vec![C64::ZERO; rows * kept];
    for i in 0..rows {
        for t in 0..kept {
            uc[i * kept + t] = u[i * k + t];
        }
    }
    let mut carrier = vec![C64::ZERO; kept * cols];
    for t in 0..kept {
        for j in 0..cols {
            carrier[t * cols + j] = vt[t * cols + j].scale(s[t]);
        }
    }
    (uc, carrier, kept, discarded, total_sq)
}

/// Truncated SVD of the two-site matrix: returns `(u, sv_carrier, kept,
/// discarded_weight)` with `u` (rows×kept) and the carrier `S·V†`
/// (kept×cols). Non-zero weight beyond `chi_max` is discarded and reported.
pub fn svd_truncate(
    m: &[C64],
    rows: usize,
    cols: usize,
    chi_max: usize,
) -> (Vec<C64>, Vec<C64>, usize, f64) {
    let (u, carrier, kept, discarded, _) =
        svd_truncate_with_cutoff(m, rows, cols, chi_max, S_REL_ZERO);
    (u, carrier, kept, discarded)
}

/// Exact thin column-pivoted Modified Gram-Schmidt QR with 2-pass Kahan-Parlett
/// reorthogonalization: `M (rows x cols) = Q (rows x kept) * R (kept x cols)`
/// where `Q† Q = I_kept` and rank-deficient zero columns are pruned cleanly.
fn qr_left_canonical(m: &[C64], rows: usize, cols: usize) -> (Vec<C64>, Vec<C64>, usize) {
    let k = rows.min(cols);
    let mut work: Vec<Vec<C64>> = (0..cols)
        .map(|j| (0..rows).map(|i| m[i * cols + j]).collect())
        .collect();
    let mut perm: Vec<usize> = (0..cols).collect();
    let max_col_norm = work
        .iter()
        .map(|col| col.iter().map(|v| v.norm2()).sum::<f64>().sqrt())
        .fold(0.0_f64, f64::max);
    let tol = (max_col_norm * S_REL_ZERO).max(1e-300);

    let mut q_cols: Vec<Vec<C64>> = Vec::with_capacity(k);
    let mut r_mat = vec![C64::ZERO; k * cols];

    for t in 0..k {
        let mut best_idx = t;
        let mut best_norm2 = -1.0_f64;
        for (j, col) in work.iter().enumerate().skip(t) {
            let n2: f64 = col.iter().map(|v| v.norm2()).sum();
            if n2 > best_norm2 {
                best_norm2 = n2;
                best_idx = j;
            }
        }
        let best_norm = best_norm2.max(0.0).sqrt();
        if best_norm <= tol && t >= 1 {
            break;
        }
        if best_idx != t {
            work.swap(t, best_idx);
            perm.swap(t, best_idx);
        }
        let mut q_t = work[t].clone();
        if best_norm > 0.0 {
            let inv = 1.0 / best_norm;
            for v in &mut q_t {
                *v = v.scale(inv);
            }
        }
        r_mat[t * cols + perm[t]] = C64::new(best_norm, 0.0);

        for j in (t + 1)..cols {
            let mut h_tot = C64::ZERO;
            // Two-pass reorthogonalization preserves orthogonality to ~1e-15.
            for _pass in 0..2 {
                let mut dot = C64::ZERO;
                for i in 0..rows {
                    dot = dot.add(q_t[i].conj().mul(work[j][i]));
                }
                for i in 0..rows {
                    let sub = q_t[i].mul(dot);
                    work[j][i] = C64::new(work[j][i].re - sub.re, work[j][i].im - sub.im);
                }
                h_tot = h_tot.add(dot);
            }
            r_mat[t * cols + perm[j]] = h_tot;
        }
        q_cols.push(q_t);
    }

    let kept = q_cols.len().max(1);
    if q_cols.is_empty() {
        let mut q_out = vec![C64::ZERO; rows];
        q_out[0] = C64::ONE;
        return (q_out, vec![C64::ZERO; cols], 1);
    }
    let mut q_out = vec![C64::ZERO; rows * kept];
    for t in 0..kept {
        for i in 0..rows {
            q_out[i * kept + t] = q_cols[t][i];
        }
    }
    r_mat.truncate(kept * cols);
    (q_out, r_mat, kept)
}

/// Exact thin LQ factorization via transposed QR: `M (rows x cols) = L (rows x kept) * Q_r (kept x cols)`
/// where `Q_r Q_r† = I_kept`.
fn lq_right_canonical(m: &[C64], rows: usize, cols: usize) -> (Vec<C64>, Vec<C64>, usize) {
    let mt = conj_transpose(m, rows, cols);
    let (q, r, kept) = qr_left_canonical(&mt, cols, rows);
    let l = conj_transpose(&r, kept, rows);
    let q_r = conj_transpose(&q, cols, kept);
    (l, q_r, kept)
}

/// 4×4 two-qubit gate, row-major: `m[(out·4 + in)]` with
/// `out = 2·out_a + out_b`, `in = 2·in_a + in_b` (|a b⟩ ordering).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gate2 {
    pub m: [C64; 16],
}

impl Gate2 {
    /// SWAP: |a b⟩ → |b a⟩.
    pub const SWAP: Gate2 = Gate2 {
        m: [
            C64::ONE,
            C64::ZERO,
            C64::ZERO,
            C64::ZERO, //
            C64::ZERO,
            C64::ZERO,
            C64::ONE,
            C64::ZERO, //
            C64::ZERO,
            C64::ONE,
            C64::ZERO,
            C64::ZERO, //
            C64::ZERO,
            C64::ZERO,
            C64::ZERO,
            C64::ONE,
        ],
    };

    /// Identity.
    pub fn identity() -> Gate2 {
        let mut g = Gate2 { m: [C64::ZERO; 16] };
        for d in 0..4 {
            g.m[d * 4 + d] = C64::ONE;
        }
        g
    }

    /// CNOT with `a` control, `b` target: |10⟩→|11⟩, |11⟩→|10⟩.
    pub fn cnot() -> Gate2 {
        let mut g = Gate2 { m: [C64::ZERO; 16] };
        g.m[0] = C64::ONE; // out |00⟩ ← in |00⟩
        g.m[5] = C64::ONE; // out |01⟩ ← in |01⟩
        g.m[3 * 4 + 2] = C64::ONE; // out |11⟩ ← in |10⟩
        g.m[2 * 4 + 3] = C64::ONE; // out |10⟩ ← in |11⟩
        g
    }

    /// Controlled-Z: diag(1, 1, 1, −1).
    pub fn cz() -> Gate2 {
        let mut g = Gate2 { m: [C64::ZERO; 16] };
        for d in 0..3 {
            g.m[d * 4 + d] = C64::ONE;
        }
        g.m[3 * 4 + 3] = C64::new(-1.0, 0.0);
        g
    }

    /// Controlled `R_axis(θ)`: the target rotates iff the control is |1⟩
    /// (block-diagonal: identity on control-0, R(θ) on control-1).
    pub fn controlled_rotation(axis: crate::lindblad::Axis, theta: f64) -> Gate2 {
        let r = crate::lindblad::rotation(axis, theta);
        let mut g = Gate2 { m: [C64::ZERO; 16] };
        g.m[0] = C64::ONE; // control-0 block: identity
        g.m[5] = C64::ONE;
        for u in 0..2 {
            for v in 0..2 {
                g.m[(2 + u) * 4 + (2 + v)] = C64::new(r.re[u * 2 + v], r.im[u * 2 + v]);
            }
        }
        g
    }
}

/// Convert a 2×2 [`Op2`] into a 1-qubit gate matrix (4 C64 entries).
pub fn op2_to_mat(op: &Op2) -> [C64; 4] {
    let mut out = [C64::ZERO; 4];
    for (o, (re, im)) in out.iter_mut().zip(op.re.iter().zip(op.im.iter())) {
        *o = C64::new(*re, *im);
    }
    out
}

/// Transpose a 2-qubit gate's qubit order (qubit 0 ↔ 1).
fn transposed_gate(g: &Gate2) -> Gate2 {
    let mut out = Gate2 { m: [C64::ZERO; 16] };
    for row in 0..4 {
        for col in 0..4 {
            let r_t = (row % 2) * 2 + row / 2;
            let c_t = (col % 2) * 2 + col / 2;
            out.m[r_t * 4 + c_t] = g.m[row * 4 + col];
        }
    }
    out
}

/// Truncation telemetry + provenance badge carrier (WP-5.3, upgraded TODO V3-078).
#[derive(Debug, Clone)]
pub struct MpsSim {
    n: usize,
    chi_max: usize,
    eps_svd: f64,
    tensors: Vec<Tensor>,
    center: usize,
    telemetry: TruncationTelemetry,
    fidelity_lower_bound: f64,
    truncated: bool,
}

impl MpsSim {
    /// Admission-gated constructor: all-zero product state |00…0⟩. Refuses
    /// (honest `{ admitted, reason }`) before any allocation when the ep-core
    /// arena budget cannot hold `n·(2·chi²)·16` bytes, when `n > 500`, or
    /// when `chi_max = 0`.
    pub fn new_admitted(
        n_qubits: usize,
        chi_max: usize,
        controller: &AdmissionController,
    ) -> Result<Self, AdmissionDecision> {
        let decision = admit_mps(controller, n_qubits, chi_max);
        if !decision.admitted {
            return Err(decision);
        }
        Ok(Self::build(n_qubits, chi_max, &[]))
    }

    /// Admission-gated product state: `bits[i] == true` puts qubit `i` in |1⟩.
    pub fn from_product_admitted(
        n_qubits: usize,
        bits: &[bool],
        chi_max: usize,
        controller: &AdmissionController,
    ) -> Result<Self, AdmissionDecision> {
        let decision = admit_mps(controller, n_qubits, chi_max);
        if !decision.admitted {
            return Err(decision);
        }
        assert_eq!(bits.len(), n_qubits, "one bit per qubit");
        Ok(Self::build(n_qubits, chi_max, bits))
    }

    fn build(n: usize, chi_max: usize, bits: &[bool]) -> Self {
        let mut tensors = Vec::with_capacity(n);
        for i in 0..n {
            let mut t = Tensor::zeros(1, 1);
            let phys = if i < bits.len() && bits[i] { 1 } else { 0 };
            t.set(0, phys, 0, C64::ONE);
            tensors.push(t);
        }
        Self {
            n,
            chi_max,
            eps_svd: S_REL_ZERO,
            tensors,
            center: 0,
            telemetry: TruncationTelemetry::default(),
            fidelity_lower_bound: 1.0,
            truncated: false,
        }
    }

    /// Admission-gated constructor with explicit relative SVD singular-value cutoff `eps_svd`.
    pub fn new_admitted_with_cutoff(
        n_qubits: usize,
        chi_max: usize,
        eps_svd: f64,
        controller: &AdmissionController,
    ) -> Result<Self, String> {
        if !eps_svd.is_finite() || eps_svd < 0.0 {
            return Err(format!("eps_svd must be finite and >= 0, got {eps_svd}"));
        }
        let mut sim = Self::new_admitted(n_qubits, chi_max, controller).map_err(|d| d.reason)?;
        sim.eps_svd = eps_svd;
        Ok(sim)
    }

    pub fn set_svd_cutoff(&mut self, eps_svd: f64) -> Result<(), String> {
        if !eps_svd.is_finite() || eps_svd < 0.0 {
            return Err(format!("eps_svd must be finite and >= 0, got {eps_svd}"));
        }
        self.eps_svd = eps_svd;
        Ok(())
    }

    pub fn center(&self) -> usize {
        self.center
    }

    pub fn canonicalize(&mut self, target: usize) -> Result<(), String> {
        if target >= self.n {
            return Err(format!(
                "canonicalization target {target} out of range for {}-qubit MPS",
                self.n
            ));
        }
        self.move_center_to(target);
        Ok(())
    }

    pub fn is_exact(&self) -> bool {
        !self.truncated && self.telemetry.discarded_weight == 0.0
    }

    /// Honest lower bound `prod_t (1 - eps_t)` over all SVD truncation steps.
    pub fn fidelity_lower_bound(&self) -> f64 {
        self.fidelity_lower_bound
    }

    pub fn n_qubits(&self) -> usize {
        self.n
    }

    pub fn chi_max(&self) -> usize {
        self.chi_max
    }

    pub fn telemetry(&self) -> &TruncationTelemetry {
        &self.telemetry
    }

    /// Accumulated truncation error (2-norm over discarded weights).
    pub fn truncation_error_norm(&self) -> f64 {
        self.telemetry.error_norm()
    }

    /// Provenance badge: exact until any non-zero weight is discarded.
    pub fn provenance_badge(&self) -> &'static str {
        if self.truncated {
            MPS_PROVENANCE_TRUNCATED
        } else {
            MPS_PROVENANCE_EXACT
        }
    }

    /// Current bond dimensions (bond between site i and i+1 at index i).
    pub fn bond_dims(&self) -> Vec<usize> {
        (0..self.n.saturating_sub(1))
            .map(|i| self.tensors[i].dr)
            .collect()
    }

    fn record_truncation_with_total(&mut self, discarded: f64, total_sq: f64) {
        if discarded > 0.0 {
            self.truncated = true;
            self.telemetry.truncations += 1;
            self.telemetry.discarded_weight += discarded;
            self.telemetry.max_discarded_weight =
                self.telemetry.max_discarded_weight.max(discarded);
            if total_sq > 0.0 {
                let rel_eps = (discarded / total_sq).clamp(0.0, 1.0);
                self.fidelity_lower_bound *= (1.0 - rel_eps).max(0.0);
            }
        }
    }

    /// Move the orthogonality center to `target` using exact column-pivoted
    /// Modified Gram-Schmidt QR (rightward) and LQ (leftward) canonicalization.
    fn move_center_to(&mut self, target: usize) {
        while self.center < target {
            let c = self.center;
            let dl = self.tensors[c].dl;
            let dr = self.tensors[c].dr;
            let (q, r_mat, kept) = qr_left_canonical(&self.tensors[c].data, dl * 2, dr);
            let mut a_c = Tensor::zeros(dl, kept);
            for l in 0..dl {
                for ph in 0..2 {
                    for kk in 0..kept {
                        a_c.set(l, ph, kk, q[(l * 2 + ph) * kept + kk]);
                    }
                }
            }
            let dr_n = self.tensors[c + 1].dr;
            let mut updated = Tensor::zeros(kept, dr_n);
            for kk in 0..kept {
                for r in 0..dr {
                    let rv = r_mat[kk * dr + r];
                    if rv.re == 0.0 && rv.im == 0.0 {
                        continue;
                    }
                    for ph in 0..2 {
                        for r_n in 0..dr_n {
                            let v = self.tensors[c + 1].at(r, ph, r_n);
                            let idx = (kk * 2 + ph) * dr_n + r_n;
                            updated.data[idx] = updated.data[idx].add(rv.mul(v));
                        }
                    }
                }
            }
            self.tensors[c] = a_c;
            self.tensors[c + 1] = updated;
            self.center = c + 1;
        }
        while self.center > target {
            let c = self.center;
            let dl = self.tensors[c].dl;
            let dr = self.tensors[c].dr;
            let (l_mat, q_r, kept) = lq_right_canonical(&self.tensors[c].data, dl, 2 * dr);
            let mut a_c = Tensor::zeros(kept, dr);
            for kk in 0..kept {
                for ph in 0..2 {
                    for r in 0..dr {
                        a_c.set(kk, ph, r, q_r[kk * 2 * dr + ph * dr + r]);
                    }
                }
            }
            let dl_p = self.tensors[c - 1].dl;
            debug_assert_eq!(self.tensors[c - 1].dr, dl);
            let mut updated = Tensor::zeros(dl_p, kept);
            for l_p in 0..dl_p {
                for ph in 0..2 {
                    for m_i in 0..dl {
                        let a_val = self.tensors[c - 1].at(l_p, ph, m_i);
                        if a_val.re == 0.0 && a_val.im == 0.0 {
                            continue;
                        }
                        for kk in 0..kept {
                            let idx = (l_p * 2 + ph) * kept + kk;
                            updated.data[idx] =
                                updated.data[idx].add(a_val.mul(l_mat[m_i * kept + kk]));
                        }
                    }
                }
            }
            self.tensors[c] = a_c;
            self.tensors[c - 1] = updated;
            self.center = c - 1;
        }
    }

    /// Apply a 1-qubit gate at `site` (exact; moves the center there).
    pub fn apply_one_qubit(&mut self, site: usize, op: &Op2) {
        assert!(site < self.n, "site out of range");
        self.move_center_to(site);
        let mat = op2_to_mat(op);
        let (dl, dr) = (self.tensors[site].dl, self.tensors[site].dr);
        let mut updated = Tensor::zeros(dl, dr);
        for l in 0..dl {
            for a_out in 0..2 {
                for a_in in 0..2 {
                    let g = mat[a_out * 2 + a_in];
                    if g.norm2() == 0.0 {
                        continue;
                    }
                    for r in 0..dr {
                        let v = self.tensors[site].at(l, a_in, r);
                        updated.set(l, a_out, r, updated.at(l, a_out, r).add(g.mul(v)));
                    }
                }
            }
        }
        self.tensors[site] = updated;
    }

    /// Contract the two-site tensors at (a, a+1) into a (dl·2, 2·dr) matrix.
    fn contract_two_site(&self, a: usize) -> Vec<C64> {
        let (dl, dmid, dr) = (
            self.tensors[a].dl,
            self.tensors[a].dr,
            self.tensors[a + 1].dr,
        );
        let mut theta = vec![C64::ZERO; dl * 4 * dr];
        for l in 0..dl {
            for a_in in 0..2 {
                for b_in in 0..2 {
                    for r2 in 0..dr {
                        let mut acc = C64::ZERO;
                        for r in 0..dmid {
                            acc = acc.add(
                                self.tensors[a]
                                    .at(l, a_in, r)
                                    .mul(self.tensors[a + 1].at(r, b_in, r2)),
                            );
                        }
                        theta[((l * 2 + a_in) * 2 + b_in) * dr + r2] = acc;
                    }
                }
            }
        }
        theta
    }

    /// Apply a nearest-neighbor 2-qubit gate on sites `(a, a+1)`: gate
    /// qubit 0 → site `a`, gate qubit 1 → site `a+1`. Truncation to
    /// `chi_max` is reported in the telemetry.
    /// Apply a nearest-neighbor 2-qubit gate on sites `(a, a+1)`: gate
    /// qubit 0 → site `a`, gate qubit 1 → site `a+1`. Truncation to
    /// `chi_max` is reported in the telemetry.
    pub fn apply_two_qubit_nn(&mut self, a: usize, gate: &Gate2) {
        assert!(a + 1 < self.n, "NN gate needs a right neighbor");
        self.move_center_to(a);
        let dl = self.tensors[a].dl;
        let dr = self.tensors[a + 1].dr;
        let theta = self.contract_two_site(a);
        // Apply the gate on the physical pair: Θ'[(l α') (β' r)] =
        // Σ G[(α'β')(αβ)]·Θ[(l α)(β r)].
        let mut gated = vec![C64::ZERO; dl * 4 * dr];
        for l in 0..dl {
            for a_out in 0..2 {
                for b_out in 0..2 {
                    for r in 0..dr {
                        let mut acc = C64::ZERO;
                        for a_in in 0..2 {
                            for b_in in 0..2 {
                                acc = acc.add(
                                    gate.m[(a_out * 2 + b_out) * 4 + (a_in * 2 + b_in)]
                                        .mul(theta[((l * 2 + a_in) * 2 + b_in) * dr + r]),
                                );
                            }
                        }
                        gated[((l * 2 + a_out) * 2 + b_out) * dr + r] = acc;
                    }
                }
            }
        }
        // SVD-truncate: rows = dl·2, cols = 2·dr.
        let (u, mut carrier, kept, discarded, total_sq) =
            svd_truncate_with_cutoff(&gated, dl * 2, 2 * dr, self.chi_max, self.eps_svd);
        self.record_truncation_with_total(discarded, total_sq);
        if discarded > 0.0 {
            let kept_sq = (total_sq - discarded).max(1e-300);
            let renorm = (total_sq / kept_sq).sqrt();
            for v in &mut carrier {
                *v = v.scale(renorm);
            }
        }
        // Rebuild: A_a = U reshaped (dl, 2, kept); A_b = S·V† reshaped (kept, 2, dr).
        let mut a_new = Tensor::zeros(dl, kept);
        for l in 0..dl {
            for ph in 0..2 {
                for kk in 0..kept {
                    a_new.set(l, ph, kk, u[(l * 2 + ph) * kept + kk]);
                }
            }
        }
        let mut b_new = Tensor::zeros(kept, dr);
        for kk in 0..kept {
            for ph in 0..2 {
                for r in 0..dr {
                    b_new.set(kk, ph, r, carrier[(kk * 2 + ph) * dr + r]);
                }
            }
        }
        self.tensors[a] = a_new;
        self.tensors[a + 1] = b_new;
        self.center = a + 1;
    }

    /// Apply a SWAP between sites `(a, a+1)`.
    pub fn swap(&mut self, a: usize) {
        self.apply_two_qubit_nn(a, &Gate2::SWAP);
    }

    /// Apply a 2-qubit gate on arbitrary sites `(qa, qb)` — routes by explicit
    /// SWAP chains there and back (all truncations reported). Gate qubit 0
    /// always acts on `qa`, qubit 1 on `qb`.
    pub fn apply_two_qubit(&mut self, qa: usize, qb: usize, gate: &Gate2) {
        assert!(qa != qb, "distinct qubits required");
        let (lo, hi) = if qa < qb { (qa, qb) } else { (qb, qa) };
        // Route the low qubit up to hi−1.
        let mut pos = lo;
        while pos + 1 < hi {
            self.swap(pos);
            pos += 1;
        }
        // The routed (originally-lo) qubit now sits at site hi−1. The gate's
        // qubit 0 must act on it — transpose when the routed qubit was qb.
        let gate_here = if qa == lo {
            *gate
        } else {
            transposed_gate(gate)
        };
        self.apply_two_qubit_nn(hi - 1, &gate_here);
        // Route back down, restoring the original site ordering.
        for s in (lo..hi - 1).rev() {
            self.swap(s);
        }
    }

    /// Local expectation `⟨ψ|O_site|ψ⟩` via full transfer-matrix contraction
    /// (no canonical-form assumptions — exact for any MPS state).
    pub fn expectation_local(&self, site: usize, op: &Op2) -> C64 {
        assert!(site < self.n, "site out of range");
        let mat = op2_to_mat(op);
        let mut env = vec![C64::ONE];
        let mut dl_pair = 1usize;
        for (j, t) in self.tensors.iter().enumerate().take(self.n) {
            let dr = t.dr;
            let mut next = vec![C64::ZERO; dr * dr];
            for l in 0..t.dl {
                for l2 in 0..t.dl {
                    let e = env[l * dl_pair + l2];
                    if e.norm2() == 0.0 {
                        continue;
                    }
                    for a_out in 0..2 {
                        for a_in in 0..2 {
                            let o = if j == site {
                                mat[a_out * 2 + a_in]
                            } else if a_out == a_in {
                                C64::ONE
                            } else {
                                C64::ZERO
                            };
                            if o.norm2() == 0.0 {
                                continue;
                            }
                            for r in 0..dr {
                                for r2 in 0..dr {
                                    let ket = t.at(l, a_in, r);
                                    let bra = t.at(l2, a_out, r2).conj();
                                    next[r * dr + r2] =
                                        next[r * dr + r2].add(e.mul(ket).mul(o).mul(bra));
                                }
                            }
                        }
                    }
                }
            }
            env = next;
            dl_pair = dr;
        }
        env[0]
    }

    /// `⟨ψ|ψ⟩`.
    pub fn norm_squared(&self) -> f64 {
        self.expectation_local(0, &crate::lindblad::ops::I).re
    }

    /// Full state-vector amplitudes (2^n, computational basis). Bounded:
    /// refuses `n > 16` — the offline path's observables do not need dense
    /// amplitudes; this exists for the exact-parity oracle.
    pub fn amplitudes(&self) -> Result<Vec<C64>, String> {
        if self.n > 16 {
            return Err(format!(
                "amplitudes: 2^{} exceeds the dense vector cap 2^16 (use observables/sampling for large n)",
                self.n
            ));
        }
        let mut v: Vec<C64> = vec![C64::ONE]; // (2^j states) × (left bond)
        let mut dl = 1usize;
        for t in &self.tensors {
            let states = v.len() / dl.max(1);
            let mut next = vec![C64::ZERO; states * 2 * t.dr];
            for b in 0..states {
                for l in 0..t.dl {
                    let amp = v[b * dl + l];
                    if amp.norm2() == 0.0 {
                        continue;
                    }
                    for a in 0..2 {
                        for r in 0..t.dr {
                            let out = b * 2 + a;
                            next[out * t.dr + r] = next[out * t.dr + r].add(amp.mul(t.at(l, a, r)));
                        }
                    }
                }
            }
            v = next;
            dl = t.dr;
        }
        debug_assert_eq!(dl, 1);
        Ok(v)
    }

    /// Seeded sequential measurement sampling: exact conditional projection
    /// per site (`p₀ = ⟨Π₀⟩/⟨I⟩`), one bit per qubit (true = |1⟩).
    /// Non-destructive — the projection runs on an internal clone (ESM
    /// `measure` parity: repeated shots sample the same state).
    pub fn sample_bits(&self, rng: &mut Mulberry32) -> Vec<bool> {
        let mut work = self.clone();
        let p0_op = Op2::new([1.0, 0.0, 0.0, 0.0], [0.0; 4]); // |0⟩⟨0|
        let p1_op = Op2::new([0.0, 0.0, 0.0, 1.0], [0.0; 4]); // |1⟩⟨1|
        let mut bits = Vec::with_capacity(work.n);
        for i in 0..work.n {
            let norm = work.norm_squared().max(1e-300);
            let p0 = (work.expectation_local(i, &p0_op).re / norm).clamp(0.0, 1.0);
            let bit = if rng.next_f64() < p0 { 0usize } else { 1usize };
            work.apply_one_qubit(i, if bit == 0 { &p0_op } else { &p1_op });
            bits.push(bit == 1);
        }
        bits
    }

    /// `sample_bits` packed into a u64 (n ≤ 64; bit i = qubit i).
    pub fn sample_u64(&self, rng: &mut Mulberry32) -> Result<u64, String> {
        if self.n > 64 {
            return Err(format!(
                "sample_u64: {} qubits > 64 — use sample_bits",
                self.n
            ));
        }
        let bits = self.sample_bits(rng);
        let mut out = 0u64;
        for (i, b) in bits.iter().enumerate() {
            if *b {
                out |= 1u64 << i;
            }
        }
        Ok(out)
    }
}

/// Apply a 4×4 two-qubit gate to the exact density matrix (bit `qa` = gate
/// qubit 0, bit `qb` = gate qubit 1) — the MPS↔exact cross-check helper.
pub fn apply_two_qubit_to_density(
    rho: &mut crate::lindblad::DensityMatrix,
    qa: usize,
    qb: usize,
    gate: &Gate2,
) {
    let d = rho.d;
    let ba = 1usize << qa;
    let bb = 1usize << qb;
    let mut n_re = vec![0.0; d * d];
    let mut n_im = vec![0.0; d * d];
    for i in 0..d {
        for j in 0..d {
            let ai = ((i & ba) != 0) as usize;
            let bi = ((i & bb) != 0) as usize;
            let aj = ((j & ba) != 0) as usize;
            let bj = ((j & bb) != 0) as usize;
            let v = C64::new(rho.re[i * d + j], rho.im[i * d + j]);
            for a_out in 0..2usize {
                for b_out in 0..2usize {
                    let i2 = (i & !(ba | bb)) | ((a_out << qa) & ba) | ((b_out << qb) & bb);
                    for a_out_j in 0..2usize {
                        for b_out_j in 0..2usize {
                            let j2 =
                                (j & !(ba | bb)) | ((a_out_j << qa) & ba) | ((b_out_j << qb) & bb);
                            let k_out = gate.m[(a_out * 2 + b_out) * 4 + (ai * 2 + bi)];
                            let k_out_j = gate.m[(a_out_j * 2 + b_out_j) * 4 + (aj * 2 + bj)];
                            let prod = v.mul(k_out).mul(k_out_j.conj());
                            n_re[i2 * d + j2] += prod.re;
                            n_im[i2 * d + j2] += prod.im;
                        }
                    }
                }
            }
        }
    }
    rho.re = n_re;
    rho.im = n_im;
}

// ---------------------------------------------------------------------------
// TODO V3-078 — Checked Gates, Pauli/MPO Expectations, TEBD & Fast Sampling
// ---------------------------------------------------------------------------

fn pauli_char_to_op2(ch: char) -> Result<Op2, String> {
    match ch.to_ascii_uppercase() {
        'I' => Ok(crate::lindblad::ops::I),
        'X' => Ok(crate::lindblad::ops::X),
        'Y' => Ok(crate::lindblad::ops::Y),
        'Z' => Ok(crate::lindblad::ops::Z),
        other => Err(format!(
            "unsupported Pauli operator '{other}' (expected I/X/Y/Z)"
        )),
    }
}

fn mat2_mul_c64(a: &[C64; 4], b: &[C64; 4]) -> [C64; 4] {
    [
        a[0].mul(b[0]).add(a[1].mul(b[2])),
        a[0].mul(b[1]).add(a[1].mul(b[3])),
        a[2].mul(b[0]).add(a[3].mul(b[2])),
        a[2].mul(b[1]).add(a[3].mul(b[3])),
    ]
}

fn gate2_zz_exp(alpha: f64) -> Gate2 {
    // exp(+i * alpha * Z \otimes Z) = diag(e^{i alpha}, e^{-i alpha}, e^{-i alpha}, e^{i alpha})
    let ep = C64::new(alpha.cos(), alpha.sin());
    let em = C64::new(alpha.cos(), -alpha.sin());
    let mut g = Gate2 { m: [C64::ZERO; 16] };
    g.m[0] = ep;
    g.m[5] = em;
    g.m[10] = em;
    g.m[15] = ep;
    g
}

fn op2_x_exp(alpha: f64) -> Op2 {
    // exp(+i * alpha * X) = cos(alpha) I + i sin(alpha) X
    let c = alpha.cos();
    let s = alpha.sin();
    Op2::new([c, 0.0, 0.0, c], [0.0, s, s, 0.0])
}

impl MpsSim {
    /// Checked 1-qubit gate application (refuses out-of-bounds site fail-closed).
    pub fn apply_one_qubit_checked(&mut self, site: usize, op: &Op2) -> Result<(), String> {
        if site >= self.n {
            return Err(format!(
                "site {site} out of bounds for {}-qubit MPS",
                self.n
            ));
        }
        self.apply_one_qubit(site, op);
        Ok(())
    }

    /// Checked 2-qubit gate application with SWAP-network routing (refuses OOB or duplicate qubits).
    pub fn apply_two_qubit_checked(
        &mut self,
        qa: usize,
        qb: usize,
        gate: &Gate2,
    ) -> Result<(), String> {
        if qa >= self.n || qb >= self.n {
            return Err(format!(
                "2Q gate qubits ({qa}, {qb}) out of bounds for {}-qubit MPS",
                self.n
            ));
        }
        if qa == qb {
            return Err(format!(
                "2Q gate requires distinct qubits, got ({qa}, {qb})"
            ));
        }
        self.apply_two_qubit(qa, qb, gate);
        Ok(())
    }

    /// Exact overlap `<self|other>` via factorized transfer-matrix contraction `O(n * chi^3)`.
    pub fn inner_product(&self, other: &Self) -> Result<C64, String> {
        if self.n != other.n {
            return Err(format!(
                "inner_product qubit count mismatch: {} vs {}",
                self.n, other.n
            ));
        }
        let mut env = vec![C64::ONE]; // (dl_bra, dl_ket)
        let mut db_l = 1usize;
        let mut dk_l = 1usize;
        for (tb, tk) in self.tensors.iter().zip(other.tensors.iter()) {
            let db_r = tb.dr;
            let dk_r = tk.dr;
            // t1[lb, ph, rk] = sum_{lk} env[lb, lk] * tk[lk, ph, rk]
            let mut t1 = vec![C64::ZERO; db_l * 2 * dk_r];
            for lb in 0..db_l {
                for lk in 0..dk_l {
                    let e = env[lb * dk_l + lk];
                    if e.re == 0.0 && e.im == 0.0 {
                        continue;
                    }
                    for ph in 0..2 {
                        for rk in 0..dk_r {
                            let idx = (lb * 2 + ph) * dk_r + rk;
                            t1[idx] = t1[idx].add(e.mul(tk.at(lk, ph, rk)));
                        }
                    }
                }
            }
            // next[rb, rk] = sum_{lb, ph} conj(tb[lb, ph, rb]) * t1[lb, ph, rk]
            let mut next = vec![C64::ZERO; db_r * dk_r];
            for lb in 0..db_l {
                for ph in 0..2 {
                    for rb in 0..db_r {
                        let b_conj = tb.at(lb, ph, rb).conj();
                        if b_conj.re == 0.0 && b_conj.im == 0.0 {
                            continue;
                        }
                        for rk in 0..dk_r {
                            let idx = rb * dk_r + rk;
                            next[idx] = next[idx].add(b_conj.mul(t1[(lb * 2 + ph) * dk_r + rk]));
                        }
                    }
                }
            }
            env = next;
            db_l = db_r;
            dk_l = dk_r;
        }
        Ok(env[0])
    }

    /// Exact squared overlap fidelity `|<self|other>|^2`.
    pub fn fidelity(&self, other: &Self) -> Result<f64, String> {
        Ok(self.inner_product(other)?.norm2())
    }

    /// Exact expectation value `<psi|P|psi>` for a sparse Pauli string `[(site, 'X'|'Y'|'Z'|'I')]`
    /// in factorized `O(n * chi^3)` time.
    pub fn expectation_pauli_string(&self, ops: &[(usize, char)]) -> Result<C64, String> {
        let mut local: BTreeMap<usize, [C64; 4]> = BTreeMap::new();
        for &(site, ch) in ops {
            if site >= self.n {
                return Err(format!(
                    "Pauli site {site} out of bounds for {}-qubit MPS",
                    self.n
                ));
            }
            let mat = op2_to_mat(&pauli_char_to_op2(ch)?);
            local
                .entry(site)
                .and_modify(|cur| *cur = mat2_mul_c64(cur, &mat))
                .or_insert(mat);
        }

        let mut env = vec![C64::ONE];
        let mut d_l = 1usize;
        for (site, t) in self.tensors.iter().enumerate() {
            let d_r = t.dr;
            let op_opt = local.get(&site);
            // t1[lb, a_in, rk] = sum_{lk} env[lb, lk] * A[lk, a_in, rk]
            let mut t1 = vec![C64::ZERO; d_l * 2 * d_r];
            for lb in 0..d_l {
                for lk in 0..d_l {
                    let e = env[lb * d_l + lk];
                    if e.re == 0.0 && e.im == 0.0 {
                        continue;
                    }
                    for ph in 0..2 {
                        for rk in 0..d_r {
                            let idx = (lb * 2 + ph) * d_r + rk;
                            t1[idx] = t1[idx].add(e.mul(t.at(lk, ph, rk)));
                        }
                    }
                }
            }
            // next[rb, rk] = sum_{lb, a_out, a_in} conj(A[lb, a_out, rb]) * O[a_out, a_in] * t1[lb, a_in, rk]
            let mut next = vec![C64::ZERO; d_r * d_r];
            for lb in 0..d_l {
                for a_out in 0..2 {
                    for a_in in 0..2 {
                        let o = if let Some(mat) = op_opt {
                            mat[a_out * 2 + a_in]
                        } else if a_out == a_in {
                            C64::ONE
                        } else {
                            C64::ZERO
                        };
                        if o.re == 0.0 && o.im == 0.0 {
                            continue;
                        }
                        for rb in 0..d_r {
                            let bo = t.at(lb, a_out, rb).conj().mul(o);
                            if bo.re == 0.0 && bo.im == 0.0 {
                                continue;
                            }
                            for rk in 0..d_r {
                                let idx = rb * d_r + rk;
                                next[idx] = next[idx].add(bo.mul(t1[(lb * 2 + a_in) * d_r + rk]));
                            }
                        }
                    }
                }
            }
            env = next;
            d_l = d_r;
        }
        Ok(env[0])
    }

    /// Exact expectation value `<psi|H|psi>` of a Matrix Product Operator via factorized
    /// `O(n * chi^3 * D)` transfer-matrix contraction.
    pub fn expectation_mpo(&self, mpo: &Mpo) -> Result<C64, String> {
        if mpo.n != self.n {
            return Err(format!(
                "MPO length {} does not match MPS qubit count {}",
                mpo.n, self.n
            ));
        }
        let mut env = vec![C64::ONE]; // (lb, w, lk)
        let mut d_l = 1usize;
        let mut w_l = 1usize;
        for (a, w) in self.tensors.iter().zip(mpo.tensors.iter()) {
            let d_r = a.dr;
            let w_r = w.dr;
            // t1[lb, wl, a_in, rk] = sum_{lk} env[lb, wl, lk] * A[lk, a_in, rk]
            let mut t1 = vec![C64::ZERO; d_l * w_l * 2 * d_r];
            for lb in 0..d_l {
                for wl in 0..w_l {
                    for lk in 0..d_l {
                        let e = env[(lb * w_l + wl) * d_l + lk];
                        if e.re == 0.0 && e.im == 0.0 {
                            continue;
                        }
                        for a_in in 0..2 {
                            for rk in 0..d_r {
                                let idx = (((lb * w_l + wl) * 2 + a_in) * d_r) + rk;
                                t1[idx] = t1[idx].add(e.mul(a.at(lk, a_in, rk)));
                            }
                        }
                    }
                }
            }
            // t2[lb, a_out, wr, rk] = sum_{wl, a_in} t1[lb, wl, a_in, rk] * W[wl, a_out, a_in, wr]
            let mut t2 = vec![C64::ZERO; d_l * 2 * w_r * d_r];
            for wl in 0..w_l {
                for a_out in 0..2 {
                    for a_in in 0..2 {
                        for wr in 0..w_r {
                            let wv = w.at(wl, a_out, a_in, wr);
                            if wv.re == 0.0 && wv.im == 0.0 {
                                continue;
                            }
                            for lb in 0..d_l {
                                for rk in 0..d_r {
                                    let s = t1[(((lb * w_l + wl) * 2 + a_in) * d_r) + rk];
                                    if s.re == 0.0 && s.im == 0.0 {
                                        continue;
                                    }
                                    let idx = (((lb * 2 + a_out) * w_r + wr) * d_r) + rk;
                                    t2[idx] = t2[idx].add(s.mul(wv));
                                }
                            }
                        }
                    }
                }
            }
            // next[rb, wr, rk] = sum_{lb, a_out} conj(A[lb, a_out, rb]) * t2[lb, a_out, wr, rk]
            let mut next = vec![C64::ZERO; d_r * w_r * d_r];
            for lb in 0..d_l {
                for a_out in 0..2 {
                    for rb in 0..d_r {
                        let bc = a.at(lb, a_out, rb).conj();
                        if bc.re == 0.0 && bc.im == 0.0 {
                            continue;
                        }
                        for wr in 0..w_r {
                            for rk in 0..d_r {
                                let v = t2[(((lb * 2 + a_out) * w_r + wr) * d_r) + rk];
                                let idx = (rb * w_r + wr) * d_r + rk;
                                next[idx] = next[idx].add(bc.mul(v));
                            }
                        }
                    }
                }
            }
            env = next;
            d_l = d_r;
            w_l = w_r;
        }
        Ok(env[0])
    }

    /// Exact `O(n * chi^2)` per-shot left-to-right conditional bitstring sampling.
    /// Right-canonicalizes a single working clone once, then samples all `shots`
    /// using only a 1D bond vector `v` per site (scales cleanly to 64+ qubits).
    pub fn sample_bitstrings(&self, shots: usize, seed: u64) -> Vec<Vec<bool>> {
        if self.n == 0 || shots == 0 {
            return Vec::new();
        }
        let mut work = self.clone();
        work.move_center_to(0);
        let mut rng = SplitMix64::new(seed);
        let mut out = Vec::with_capacity(shots);

        for _ in 0..shots {
            let mut bits = Vec::with_capacity(work.n);
            let mut v = vec![C64::ONE];
            for t in &work.tensors {
                let mut v0 = vec![C64::ZERO; t.dr];
                let mut v1 = vec![C64::ZERO; t.dr];
                for (l, &vl) in v.iter().enumerate() {
                    if vl.re == 0.0 && vl.im == 0.0 {
                        continue;
                    }
                    for r in 0..t.dr {
                        v0[r] = v0[r].add(vl.mul(t.at(l, 0, r)));
                        v1[r] = v1[r].add(vl.mul(t.at(l, 1, r)));
                    }
                }
                let p0: f64 = v0.iter().map(|c| c.norm2()).sum();
                let p1: f64 = v1.iter().map(|c| c.norm2()).sum();
                let tot = (p0 + p1).max(1e-300);
                let pick0 = rng.next_f64() * tot < p0;
                if pick0 {
                    bits.push(false);
                    let inv = 1.0 / p0.sqrt().max(1e-300);
                    for c in &mut v0 {
                        *c = c.scale(inv);
                    }
                    v = v0;
                } else {
                    bits.push(true);
                    let inv = 1.0 / p1.sqrt().max(1e-300);
                    for c in &mut v1 {
                        *c = c.scale(inv);
                    }
                    v = v1;
                }
            }
            out.push(bits);
        }
        out
    }

    /// Evolve under the 1D Transverse-Field Ising Hamiltonian
    /// `H = -J sum Z_i Z_{i+1} - h sum X_i` using 2nd-order Suzuki–Trotter TEBD.
    /// Returns the MPO energy `<psi(t)|H|psi(t)>` after each step (`steps` entries).
    pub fn evolve_tebd_ising(
        &mut self,
        j: f64,
        h: f64,
        dt: f64,
        steps: usize,
    ) -> Result<Vec<f64>, String> {
        if !j.is_finite() || !h.is_finite() || !dt.is_finite() || dt <= 0.0 {
            return Err("TEBD Ising parameters (J, h, dt) must be finite with dt > 0".into());
        }
        let mpo = Mpo::transverse_field_ising(self.n, j, h)?;
        let rx_half = op2_x_exp(h * dt * 0.5);
        let zz_half = gate2_zz_exp(j * dt * 0.5);
        let zz_full = gate2_zz_exp(j * dt);
        let mut energies = Vec::with_capacity(steps);

        for _ in 0..steps {
            for q in 0..self.n {
                self.apply_one_qubit(q, &rx_half);
            }
            for q in (0..self.n.saturating_sub(1)).step_by(2) {
                self.apply_two_qubit_nn(q, &zz_half);
            }
            for q in (1..self.n.saturating_sub(1)).step_by(2) {
                self.apply_two_qubit_nn(q, &zz_full);
            }
            for q in (0..self.n.saturating_sub(1)).step_by(2).rev() {
                self.apply_two_qubit_nn(q, &zz_half);
            }
            for q in (0..self.n).rev() {
                self.apply_one_qubit(q, &rx_half);
            }
            energies.push(self.expectation_mpo(&mpo)?.re);
        }
        Ok(energies)
    }
}

// ---------------------------------------------------------------------------
// Matrix Product Operator (MPO) Representation & Builders
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct MpoTensor {
    pub dl: usize,
    pub dr: usize,
    pub data: Vec<C64>, // (((l * 2 + o) * 2 + i) * dr + r)
}

impl MpoTensor {
    pub fn zeros(dl: usize, dr: usize) -> Self {
        Self {
            dl,
            dr,
            data: vec![C64::ZERO; dl * 4 * dr],
        }
    }

    #[inline]
    pub fn at(&self, l: usize, out_s: usize, in_s: usize, r: usize) -> C64 {
        self.data[((l * 2 + out_s) * 2 + in_s) * self.dr + r]
    }

    pub fn set_op2(&mut self, l: usize, r: usize, op: &Op2, scale: C64) {
        let m = op2_to_mat(op);
        for o in 0..2 {
            for i in 0..2 {
                self.data[((l * 2 + o) * 2 + i) * self.dr + r] = m[o * 2 + i].mul(scale);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Mpo {
    pub n: usize,
    pub tensors: Vec<MpoTensor>,
}

impl Mpo {
    /// Exact bond-dimension `D = 3` MPO for 1D Transverse-Field Ising Model:
    /// `H = -J sum Z_i Z_{i+1} - h sum X_i`.
    pub fn transverse_field_ising(n: usize, j: f64, h: f64) -> Result<Self, String> {
        if n < 2 {
            return Err("TFIM MPO requires >= 2 qubits".into());
        }
        if !j.is_finite() || !h.is_finite() {
            return Err("TFIM couplings must be finite".into());
        }
        let op_i = crate::lindblad::ops::I;
        let op_x = crate::lindblad::ops::X;
        let op_z = crate::lindblad::ops::Z;
        let mut tensors = Vec::with_capacity(n);
        for site in 0..n {
            if site == 0 {
                let mut t = MpoTensor::zeros(1, 3);
                t.set_op2(0, 0, &op_x, C64::new(-h, 0.0));
                t.set_op2(0, 1, &op_z, C64::new(-j, 0.0));
                t.set_op2(0, 2, &op_i, C64::ONE);
                tensors.push(t);
            } else if site + 1 == n {
                let mut t = MpoTensor::zeros(3, 1);
                t.set_op2(0, 0, &op_i, C64::ONE);
                t.set_op2(1, 0, &op_z, C64::ONE);
                t.set_op2(2, 0, &op_x, C64::new(-h, 0.0));
                tensors.push(t);
            } else {
                let mut t = MpoTensor::zeros(3, 3);
                t.set_op2(0, 0, &op_i, C64::ONE);
                t.set_op2(1, 0, &op_z, C64::ONE);
                t.set_op2(2, 0, &op_x, C64::new(-h, 0.0));
                t.set_op2(2, 1, &op_z, C64::new(-j, 0.0));
                t.set_op2(2, 2, &op_i, C64::ONE);
                tensors.push(t);
            }
        }
        Ok(Self { n, tensors })
    }

    /// Exact bond-dimension `D = 5` MPO for 1D Heisenberg XXZ chain:
    /// `H = sum [jxy (X_i X_{i+1} + Y_i Y_{i+1}) + jz Z_i Z_{i+1}] + hz sum Z_i`.
    pub fn heisenberg_xxz(n: usize, jxy: f64, jz: f64, hz: f64) -> Result<Self, String> {
        if n < 2 {
            return Err("XXZ MPO requires >= 2 qubits".into());
        }
        let op_i = crate::lindblad::ops::I;
        let op_x = crate::lindblad::ops::X;
        let op_y = crate::lindblad::ops::Y;
        let op_z = crate::lindblad::ops::Z;
        let mut tensors = Vec::with_capacity(n);
        for site in 0..n {
            if site == 0 {
                let mut t = MpoTensor::zeros(1, 5);
                t.set_op2(0, 0, &op_z, C64::new(hz, 0.0));
                t.set_op2(0, 1, &op_x, C64::new(jxy, 0.0));
                t.set_op2(0, 2, &op_y, C64::new(jxy, 0.0));
                t.set_op2(0, 3, &op_z, C64::new(jz, 0.0));
                t.set_op2(0, 4, &op_i, C64::ONE);
                tensors.push(t);
            } else if site + 1 == n {
                let mut t = MpoTensor::zeros(5, 1);
                t.set_op2(0, 0, &op_i, C64::ONE);
                t.set_op2(1, 0, &op_x, C64::ONE);
                t.set_op2(2, 0, &op_y, C64::ONE);
                t.set_op2(3, 0, &op_z, C64::ONE);
                t.set_op2(4, 0, &op_z, C64::new(hz, 0.0));
                tensors.push(t);
            } else {
                let mut t = MpoTensor::zeros(5, 5);
                t.set_op2(0, 0, &op_i, C64::ONE);
                t.set_op2(1, 0, &op_x, C64::ONE);
                t.set_op2(2, 0, &op_y, C64::ONE);
                t.set_op2(3, 0, &op_z, C64::ONE);
                t.set_op2(4, 0, &op_z, C64::new(hz, 0.0));
                t.set_op2(4, 1, &op_x, C64::new(jxy, 0.0));
                t.set_op2(4, 2, &op_y, C64::new(jxy, 0.0));
                t.set_op2(4, 3, &op_z, C64::new(jz, 0.0));
                t.set_op2(4, 4, &op_i, C64::ONE);
                tensors.push(t);
            }
        }
        Ok(Self { n, tensors })
    }

    /// Construct an exact direct-sum MPO from an arbitrary list of weighted Pauli strings.
    pub fn from_pauli_sum(n: usize, terms: &[(f64, Vec<(usize, char)>)]) -> Result<Self, String> {
        if n == 0 || terms.is_empty() {
            return Err("Pauli-sum MPO requires n >= 1 and >= 1 term".into());
        }
        let d = terms.len();
        let mut tensors = Vec::with_capacity(n);
        for site in 0..n {
            let dl = if site == 0 { 1 } else { d };
            let dr = if site + 1 == n { 1 } else { d };
            let mut t = MpoTensor::zeros(dl, dr);
            for (k, (coeff, ops)) in terms.iter().enumerate() {
                if !coeff.is_finite() {
                    return Err("Pauli-sum coefficient must be finite".into());
                }
                let mut local = crate::lindblad::ops::I;
                for &(s, ch) in ops {
                    if s >= n {
                        return Err(format!("Pauli site {s} out of range for {n}-qubit MPO"));
                    }
                    if s == site {
                        let op_m = pauli_char_to_op2(ch)?;
                        let prod = mat2_mul_c64(&op2_to_mat(&local), &op2_to_mat(&op_m));
                        local = Op2::new(
                            [prod[0].re, prod[1].re, prod[2].re, prod[3].re],
                            [prod[0].im, prod[1].im, prod[2].im, prod[3].im],
                        );
                    }
                }
                let scale = if site == 0 {
                    C64::new(*coeff, 0.0)
                } else {
                    C64::ONE
                };
                let l_idx = if site == 0 { 0 } else { k };
                let r_idx = if site + 1 == n { 0 } else { k };
                t.set_op2(l_idx, r_idx, &local, scale);
            }
            tensors.push(t);
        }
        Ok(Self { n, tensors })
    }
}

// ---------------------------------------------------------------------------
// Optimal Pairwise Tensor Contraction-Path Finder (Exact DP <= 10, Greedy > 10)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ContractionStep {
    pub tensor_a: usize,
    pub tensor_b: usize,
    pub result_tensor: usize,
    pub flops: f64,
    pub output_size: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContractionPathReport {
    pub steps: Vec<ContractionStep>,
    pub total_flops: f64,
    pub naive_left_to_right_flops: f64,
    pub speedup_ratio: f64,
}

fn contract_legs_cost(
    legs_a: &[usize],
    legs_b: &[usize],
    dim_sizes: &BTreeMap<usize, usize>,
    external_union: &[usize],
) -> (Vec<usize>, f64, f64) {
    let mut union = legs_a.to_vec();
    for &l in legs_b {
        if !union.contains(&l) {
            union.push(l);
        }
    }
    union.sort_unstable();
    let mut flops = 2.0_f64;
    for &l in &union {
        flops *= dim_sizes[&l] as f64;
    }
    let out_legs: Vec<usize> = union
        .into_iter()
        .filter(|l| external_union.contains(l))
        .collect();
    let mut out_size = 1.0_f64;
    for &l in &out_legs {
        out_size *= dim_sizes[&l] as f64;
    }
    (out_legs, flops, out_size)
}

/// Find a minimum-FLOP pairwise tensor contraction tree for arbitrary hyperedge networks.
/// Uses exact subset dynamic programming for `n <= 10` tensors and greedy min-FLOP selection
/// for larger networks, reporting speedup vs sequential left-to-right contraction.
pub fn find_optimal_contraction_path(
    tensor_legs: &[Vec<usize>],
    dim_sizes: &BTreeMap<usize, usize>,
) -> Result<ContractionPathReport, String> {
    let n = tensor_legs.len();
    if n == 0 {
        return Err("contraction network must contain >= 1 tensor".into());
    }
    for (ti, legs) in tensor_legs.iter().enumerate() {
        for &l in legs {
            let Some(&d) = dim_sizes.get(&l) else {
                return Err(format!("tensor {ti} references unknown leg index {l}"));
            };
            if d == 0 {
                return Err(format!("leg index {l} has invalid dimension 0"));
            }
        }
    }
    if n == 1 {
        return Ok(ContractionPathReport {
            steps: Vec::new(),
            total_flops: 0.0,
            naive_left_to_right_flops: 0.0,
            speedup_ratio: 1.0,
        });
    }

    // Helper: legs remaining after contracting a set of tensors (those appearing in remaining tensors).
    let ext_legs_for_remaining =
        |active: &[Vec<usize>], skip_a: usize, skip_b: usize| -> Vec<usize> {
            let mut ext = Vec::new();
            for (idx, legs) in active.iter().enumerate() {
                if idx == skip_a || idx == skip_b {
                    continue;
                }
                for &l in legs {
                    if !ext.contains(&l) {
                        ext.push(l);
                    }
                }
            }
            // Keep unique indices that appear strictly inside {a, b} ONLY if they also appear outside.
            ext.sort_unstable();
            ext
        };

    // Naive sequential left-to-right cost: (((T0 * T1) * T2) * ...)
    let mut naive_flops = 0.0_f64;
    let mut cur_legs = tensor_legs[0].clone();
    for i in 1..n {
        let mut rest = Vec::new();
        for t in tensor_legs.iter().skip(i + 1) {
            for &l in t {
                if !rest.contains(&l) {
                    rest.push(l);
                }
            }
        }
        // Also keep dangling free legs that occur only once in the entire network
        for &l in &cur_legs {
            let count = tensor_legs.iter().filter(|tl| tl.contains(&l)).count();
            if count == 1 && !rest.contains(&l) {
                rest.push(l);
            }
        }
        for &l in &tensor_legs[i] {
            let count = tensor_legs.iter().filter(|tl| tl.contains(&l)).count();
            if count == 1 && !rest.contains(&l) {
                rest.push(l);
            }
        }
        let (out, flops, _) = contract_legs_cost(&cur_legs, &tensor_legs[i], dim_sizes, &rest);
        naive_flops += flops;
        cur_legs = out;
    }

    // Optimal contraction: exact subset DP for n <= 10, greedy min-FLOP for n > 10.
    let mut steps = Vec::with_capacity(n - 1);
    let mut total_flops = 0.0_f64;

    // Identify global free legs (appear in exactly 1 tensor).
    let mut leg_freq: BTreeMap<usize, usize> = BTreeMap::new();
    for legs in tensor_legs {
        for &l in legs {
            *leg_freq.entry(l).or_insert(0) += 1;
        }
    }

    if n <= 10 {
        let full_mask = (1usize << n) - 1;
        let mut dp_cost = vec![f64::INFINITY; 1usize << n];
        let mut dp_split = vec![(0usize, 0usize); 1usize << n];
        let mut dp_legs: Vec<Vec<usize>> = vec![Vec::new(); 1usize << n];
        for (i, legs) in tensor_legs.iter().enumerate() {
            let m = 1usize << i;
            dp_cost[m] = 0.0;
            dp_legs[m] = legs.clone();
        }
        for mask in 1..=full_mask {
            if (mask & (mask - 1)) == 0 {
                continue;
            }
            let comp = full_mask ^ mask;
            let mut ext = Vec::new();
            for (ti, legs) in tensor_legs.iter().enumerate() {
                if ((comp >> ti) & 1) != 0 {
                    for &l in legs {
                        if !ext.contains(&l) {
                            ext.push(l);
                        }
                    }
                }
            }
            for (&l, &cnt) in &leg_freq {
                if cnt == 1 && !ext.contains(&l) {
                    ext.push(l);
                }
            }
            let mut sub = (mask - 1) & mask;
            while sub > 0 {
                let other = mask ^ sub;
                if sub < other {
                    let (out, step_flops, _) =
                        contract_legs_cost(&dp_legs[sub], &dp_legs[other], dim_sizes, &ext);
                    let cand = dp_cost[sub] + dp_cost[other] + step_flops;
                    if cand < dp_cost[mask] {
                        dp_cost[mask] = cand;
                        dp_split[mask] = (sub, other);
                        dp_legs[mask] = out;
                    }
                }
                sub = (sub - 1) & mask;
            }
        }

        // Reconstruct pairwise contraction tree post-order.
        fn emit(
            mask: usize,
            dp_split: &[(usize, usize)],
            dp_legs: &[Vec<usize>],
            dim_sizes: &BTreeMap<usize, usize>,
            next_id: &mut usize,
            steps: &mut Vec<ContractionStep>,
            total_flops: &mut f64,
        ) -> usize {
            if (mask & (mask - 1)) == 0 {
                return mask.trailing_zeros() as usize;
            }
            let (a_m, b_m) = dp_split[mask];
            let id_a = emit(
                a_m,
                dp_split,
                dp_legs,
                dim_sizes,
                next_id,
                steps,
                total_flops,
            );
            let id_b = emit(
                b_m,
                dp_split,
                dp_legs,
                dim_sizes,
                next_id,
                steps,
                total_flops,
            );
            let res_id = *next_id;
            *next_id += 1;
            let mut union = dp_legs[a_m].clone();
            for &l in &dp_legs[b_m] {
                if !union.contains(&l) {
                    union.push(l);
                }
            }
            let flops = 2.0 * union.iter().map(|l| dim_sizes[l] as f64).product::<f64>();
            let out_size = dp_legs[mask]
                .iter()
                .map(|l| dim_sizes[l] as f64)
                .product::<f64>();
            *total_flops += flops;
            steps.push(ContractionStep {
                tensor_a: id_a,
                tensor_b: id_b,
                result_tensor: res_id,
                flops,
                output_size: out_size,
            });
            res_id
        }

        let mut next_id = n;
        emit(
            full_mask,
            &dp_split,
            &dp_legs,
            dim_sizes,
            &mut next_id,
            &mut steps,
            &mut total_flops,
        );
    } else {
        let mut active: Vec<Vec<usize>> = tensor_legs.to_vec();
        let mut ids: Vec<usize> = (0..n).collect();
        let mut next_id = n;
        while active.len() > 1 {
            let mut best: Option<(usize, usize, Vec<usize>, f64, f64)> = None;
            for i in 0..active.len() {
                for j in (i + 1)..active.len() {
                    let mut ext = ext_legs_for_remaining(&active, i, j);
                    for (&l, &cnt) in &leg_freq {
                        if cnt == 1 && !ext.contains(&l) {
                            ext.push(l);
                        }
                    }
                    let (out, flops, out_sz) =
                        contract_legs_cost(&active[i], &active[j], dim_sizes, &ext);
                    if best.as_ref().is_none_or(|b| flops < b.3) {
                        best = Some((i, j, out, flops, out_sz));
                    }
                }
            }
            let (i, j, out, flops, out_sz) = best.expect("at least one pair");
            let id_a = ids[i];
            let id_b = ids[j];
            let res_id = next_id;
            next_id += 1;
            total_flops += flops;
            steps.push(ContractionStep {
                tensor_a: id_a,
                tensor_b: id_b,
                result_tensor: res_id,
                flops,
                output_size: out_sz,
            });
            active.remove(j);
            ids.remove(j);
            active[i] = out;
            ids[i] = res_id;
        }
    }

    let speedup_ratio = if total_flops > 0.0 {
        naive_flops / total_flops
    } else {
        1.0
    };
    Ok(ContractionPathReport {
        steps,
        total_flops,
        naive_left_to_right_flops: naive_flops,
        speedup_ratio,
    })
}

// ---------------------------------------------------------------------------
// Density-Matrix MPDO / PEPO Noisy Evolution (Vectorized d_phys = 4)
// ---------------------------------------------------------------------------

/// Built-in CPTP Kraus operators for 1-qubit amplitude damping (`T1` decay).
pub fn kraus_amplitude_damping(gamma: f64) -> Result<Vec<Op2>, String> {
    if !gamma.is_finite() || !(0.0..=1.0).contains(&gamma) {
        return Err(format!(
            "amplitude damping gamma must be in [0, 1], got {gamma}"
        ));
    }
    let k0 = Op2::new([1.0, 0.0, 0.0, (1.0 - gamma).sqrt()], [0.0; 4]);
    let k1 = Op2::new([0.0, gamma.sqrt(), 0.0, 0.0], [0.0; 4]);
    Ok(vec![k0, k1])
}

/// Built-in CPTP Kraus operators for 1-qubit pure dephasing (`Z` phase flip with probability `p`).
pub fn kraus_dephasing(p: f64) -> Result<Vec<Op2>, String> {
    if !p.is_finite() || !(0.0..=1.0).contains(&p) {
        return Err(format!(
            "dephasing probability p must be in [0, 1], got {p}"
        ));
    }
    let k0 = Op2::new([(1.0 - p).sqrt(), 0.0, 0.0, (1.0 - p).sqrt()], [0.0; 4]);
    let s = p.sqrt();
    let k1 = Op2::new([s, 0.0, 0.0, -s], [0.0; 4]);
    Ok(vec![k0, k1])
}

/// Built-in CPTP Kraus operators for 1-qubit depolarizing noise.
pub fn kraus_depolarizing_1q(p: f64) -> Result<Vec<Op2>, String> {
    if !p.is_finite() || !(0.0..=1.0).contains(&p) {
        return Err(format!(
            "depolarizing probability p must be in [0, 1], got {p}"
        ));
    }
    let s0 = (1.0 - p).sqrt();
    let sp = (p / 3.0).sqrt();
    let k0 = Op2::new([s0, 0.0, 0.0, s0], [0.0; 4]);
    let k1 = Op2::new([0.0, sp, sp, 0.0], [0.0; 4]);
    let k2 = Op2::new([0.0; 4], [0.0, -sp, sp, 0.0]);
    let k3 = Op2::new([sp, 0.0, 0.0, -sp], [0.0; 4]);
    Ok(vec![k0, k1, k2, k3])
}

fn validate_cptp_kraus_1q(kraus: &[Op2]) -> Result<(), String> {
    if kraus.is_empty() {
        return Err("Kraus channel must contain >= 1 operator".into());
    }
    let mut sum = [C64::ZERO; 4];
    for op in kraus {
        let m = op2_to_mat(op);
        let mdag = [m[0].conj(), m[2].conj(), m[1].conj(), m[3].conj()];
        let prod = mat2_mul_c64(&mdag, &m);
        for (dst, &src) in sum.iter_mut().zip(prod.iter()) {
            *dst = dst.add(src);
        }
    }
    let target = [C64::ONE, C64::ZERO, C64::ZERO, C64::ONE];
    for (i, (&s, &t)) in sum.iter().zip(target.iter()).enumerate() {
        if (s.re - t.re).abs() > 1e-10 || (s.im - t.im).abs() > 1e-10 {
            return Err(format!(
                "non-CPTP Kraus channel: (sum K†K)[{i}] = ({:.3e}, {:.3e}) != ({}, {})",
                s.re, s.im, t.re, t.im
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct MpdoTensor {
    dl: usize,
    dr: usize,
    data: Vec<C64>, // ((l * 4 + p) * dr + r), p = 2 * ket + bra
}

impl MpdoTensor {
    fn zeros(dl: usize, dr: usize) -> Self {
        Self {
            dl,
            dr,
            data: vec![C64::ZERO; dl * 4 * dr],
        }
    }

    #[inline]
    fn at(&self, l: usize, p: usize, r: usize) -> C64 {
        self.data[(l * 4 + p) * self.dr + r]
    }

    #[inline]
    fn set(&mut self, l: usize, p: usize, r: usize, v: C64) {
        self.data[(l * 4 + p) * self.dr + r] = v;
    }
}

/// Matrix Product Density Operator (MPDO) / 1D PEPO simulator representing mixed states
/// `rho` in vectorized local dimension `d^2 = 4` (`p = 2 * ket + bra`).
#[derive(Debug, Clone)]
pub struct MpdoSim {
    n: usize,
    chi_max: usize,
    tensors: Vec<MpdoTensor>,
    center: usize,
    telemetry: TruncationTelemetry,
    fidelity_lower_bound: f64,
    truncated: bool,
}

/// Alias matching tensor-network PEPO naming for 1D noisy density-operator evolution.
pub type PepoSim = MpdoSim;

impl MpdoSim {
    /// Allocate `|0...0><0...0|` gated through `ep-core` arena admission (`4` physical levels/site).
    pub fn new_admitted(
        n_qubits: usize,
        chi_max: usize,
        controller: &AdmissionController,
    ) -> Result<Self, String> {
        let dec = admit_mps(controller, n_qubits, chi_max.saturating_mul(2));
        if !dec.admitted {
            return Err(dec.reason);
        }
        let mut tensors = Vec::with_capacity(n_qubits);
        for _ in 0..n_qubits {
            let mut t = MpdoTensor::zeros(1, 1);
            t.set(0, 0, 0, C64::ONE); // |0><0|
            tensors.push(t);
        }
        Ok(Self {
            n: n_qubits,
            chi_max,
            tensors,
            center: 0,
            telemetry: TruncationTelemetry::default(),
            fidelity_lower_bound: 1.0,
            truncated: false,
        })
    }

    pub fn is_exact(&self) -> bool {
        !self.truncated && self.telemetry.discarded_weight == 0.0
    }

    pub fn fidelity_lower_bound(&self) -> f64 {
        self.fidelity_lower_bound
    }

    pub fn telemetry(&self) -> &TruncationTelemetry {
        &self.telemetry
    }

    fn move_center_to(&mut self, target: usize) {
        while self.center < target {
            let c = self.center;
            let (dl, dr) = (self.tensors[c].dl, self.tensors[c].dr);
            let (q, r_mat, kept) = qr_left_canonical(&self.tensors[c].data, dl * 4, dr);
            let mut a_c = MpdoTensor::zeros(dl, kept);
            for l in 0..dl {
                for p in 0..4 {
                    for kk in 0..kept {
                        a_c.set(l, p, kk, q[(l * 4 + p) * kept + kk]);
                    }
                }
            }
            let dr_n = self.tensors[c + 1].dr;
            let mut updated = MpdoTensor::zeros(kept, dr_n);
            for kk in 0..kept {
                for r in 0..dr {
                    let rv = r_mat[kk * dr + r];
                    if rv.re == 0.0 && rv.im == 0.0 {
                        continue;
                    }
                    for p in 0..4 {
                        for r_n in 0..dr_n {
                            let idx = (kk * 4 + p) * dr_n + r_n;
                            updated.data[idx] =
                                updated.data[idx].add(rv.mul(self.tensors[c + 1].at(r, p, r_n)));
                        }
                    }
                }
            }
            self.tensors[c] = a_c;
            self.tensors[c + 1] = updated;
            self.center = c + 1;
        }
        while self.center > target {
            let c = self.center;
            let (dl, dr) = (self.tensors[c].dl, self.tensors[c].dr);
            let (l_mat, q_r, kept) = lq_right_canonical(&self.tensors[c].data, dl, 4 * dr);
            let mut a_c = MpdoTensor::zeros(kept, dr);
            for kk in 0..kept {
                for p in 0..4 {
                    for r in 0..dr {
                        a_c.set(kk, p, r, q_r[kk * 4 * dr + p * dr + r]);
                    }
                }
            }
            let dl_p = self.tensors[c - 1].dl;
            let mut updated = MpdoTensor::zeros(dl_p, kept);
            for l_p in 0..dl_p {
                for p in 0..4 {
                    for m_i in 0..dl {
                        let av = self.tensors[c - 1].at(l_p, p, m_i);
                        if av.re == 0.0 && av.im == 0.0 {
                            continue;
                        }
                        for kk in 0..kept {
                            let idx = (l_p * 4 + p) * kept + kk;
                            updated.data[idx] =
                                updated.data[idx].add(av.mul(l_mat[m_i * kept + kk]));
                        }
                    }
                }
            }
            self.tensors[c] = a_c;
            self.tensors[c - 1] = updated;
            self.center = c - 1;
        }
    }

    fn apply_superop_1q(&mut self, site: usize, superop: &[C64; 16]) {
        self.move_center_to(site);
        let (dl, dr) = (self.tensors[site].dl, self.tensors[site].dr);
        let mut updated = MpdoTensor::zeros(dl, dr);
        for l in 0..dl {
            for p_out in 0..4 {
                for p_in in 0..4 {
                    let s = superop[p_out * 4 + p_in];
                    if s.re == 0.0 && s.im == 0.0 {
                        continue;
                    }
                    for r in 0..dr {
                        let idx = (l * 4 + p_out) * dr + r;
                        updated.data[idx] =
                            updated.data[idx].add(s.mul(self.tensors[site].at(l, p_in, r)));
                    }
                }
            }
        }
        self.tensors[site] = updated;
    }

    /// Apply a 1-qubit unitary channel `rho -> U rho U†`.
    pub fn apply_1q_unitary(&mut self, site: usize, op: &Op2) -> Result<(), String> {
        if site >= self.n {
            return Err(format!(
                "site {site} out of bounds for {}-qubit MPDO",
                self.n
            ));
        }
        let m = op2_to_mat(op);
        let mut sop = [C64::ZERO; 16];
        for ko in 0..2 {
            for bo in 0..2 {
                for ki in 0..2 {
                    for bi in 0..2 {
                        sop[(ko * 2 + bo) * 4 + (ki * 2 + bi)] =
                            m[ko * 2 + ki].mul(m[bo * 2 + bi].conj());
                    }
                }
            }
        }
        self.apply_superop_1q(site, &sop);
        Ok(())
    }

    /// Apply a validated CPTP 1-qubit Kraus channel `rho -> sum_m K_m rho K_m†`.
    pub fn apply_1q_kraus(&mut self, site: usize, kraus: &[Op2]) -> Result<(), String> {
        if site >= self.n {
            return Err(format!(
                "site {site} out of bounds for {}-qubit MPDO",
                self.n
            ));
        }
        validate_cptp_kraus_1q(kraus)?;
        let mut sop = [C64::ZERO; 16];
        for op in kraus {
            let m = op2_to_mat(op);
            for ko in 0..2 {
                for bo in 0..2 {
                    for ki in 0..2 {
                        for bi in 0..2 {
                            let idx = (ko * 2 + bo) * 4 + (ki * 2 + bi);
                            sop[idx] = sop[idx].add(m[ko * 2 + ki].mul(m[bo * 2 + bi].conj()));
                        }
                    }
                }
            }
        }
        self.apply_superop_1q(site, &sop);
        Ok(())
    }

    /// Apply a nearest-neighbor 2-qubit unitary channel `rho -> G rho G†` using factorized
    /// ket-then-bra contraction (`O(16)` instead of `256` per bond entry).
    fn apply_2q_unitary_nn(&mut self, a: usize, gate: &Gate2) {
        self.move_center_to(a);
        let (dl, dmid, dr) = (
            self.tensors[a].dl,
            self.tensors[a].dr,
            self.tensors[a + 1].dr,
        );
        let mut theta = vec![C64::ZERO; dl * 16 * dr];
        for l in 0..dl {
            for pa in 0..4 {
                for pb in 0..4 {
                    for r in 0..dr {
                        let mut acc = C64::ZERO;
                        for m_i in 0..dmid {
                            acc = acc.add(
                                self.tensors[a]
                                    .at(l, pa, m_i)
                                    .mul(self.tensors[a + 1].at(m_i, pb, r)),
                            );
                        }
                        theta[((l * 4 + pa) * 4 + pb) * dr + r] = acc;
                    }
                }
            }
        }

        // Factorized step 1: G on ket pair (ka, kb) holding bra pair (ba, bb) fixed.
        let mut mid = vec![C64::ZERO; dl * 16 * dr];
        for l in 0..dl {
            for ba in 0..2 {
                for bb in 0..2 {
                    for ko in 0..4 {
                        let (kao, kbo) = (ko >> 1, ko & 1);
                        let pao = kao * 2 + ba;
                        let pbo = kbo * 2 + bb;
                        for r in 0..dr {
                            let mut acc = C64::ZERO;
                            for ki in 0..4 {
                                let g = gate.m[ko * 4 + ki];
                                if g.re == 0.0 && g.im == 0.0 {
                                    continue;
                                }
                                let (kai, kbi) = (ki >> 1, ki & 1);
                                let pai = kai * 2 + ba;
                                let pbi = kbi * 2 + bb;
                                acc = acc.add(g.mul(theta[((l * 4 + pai) * 4 + pbi) * dr + r]));
                            }
                            mid[((l * 4 + pao) * 4 + pbo) * dr + r] = acc;
                        }
                    }
                }
            }
        }

        // Factorized step 2: G* on bra pair (ba, bb) holding ket pair (ka, kb) fixed.
        let mut out = vec![C64::ZERO; dl * 16 * dr];
        for l in 0..dl {
            for ka in 0..2 {
                for kb in 0..2 {
                    for bo in 0..4 {
                        let (bao, bbo) = (bo >> 1, bo & 1);
                        let pao = ka * 2 + bao;
                        let pbo = kb * 2 + bbo;
                        for r in 0..dr {
                            let mut acc = C64::ZERO;
                            for bi in 0..4 {
                                let gc = gate.m[bo * 4 + bi].conj();
                                if gc.re == 0.0 && gc.im == 0.0 {
                                    continue;
                                }
                                let (bai, bbi) = (bi >> 1, bi & 1);
                                let pai = ka * 2 + bai;
                                let pbi = kb * 2 + bbi;
                                acc = acc.add(gc.mul(mid[((l * 4 + pai) * 4 + pbi) * dr + r]));
                            }
                            out[((l * 4 + pao) * 4 + pbo) * dr + r] = acc;
                        }
                    }
                }
            }
        }

        let (u, carrier, kept, discarded, total_sq) =
            svd_truncate_with_cutoff(&out, dl * 4, 4 * dr, self.chi_max, S_REL_ZERO);
        if discarded > 0.0 {
            self.truncated = true;
            self.telemetry.truncations += 1;
            self.telemetry.discarded_weight += discarded;
            self.telemetry.max_discarded_weight =
                self.telemetry.max_discarded_weight.max(discarded);
            if total_sq > 0.0 {
                let rel_eps = (discarded / total_sq).clamp(0.0, 1.0);
                self.fidelity_lower_bound *= (1.0 - rel_eps).max(0.0);
            }
        }
        let mut a_new = MpdoTensor::zeros(dl, kept);
        for l in 0..dl {
            for p in 0..4 {
                for kk in 0..kept {
                    a_new.set(l, p, kk, u[(l * 4 + p) * kept + kk]);
                }
            }
        }
        let mut b_new = MpdoTensor::zeros(kept, dr);
        for kk in 0..kept {
            for p in 0..4 {
                for r in 0..dr {
                    b_new.set(kk, p, r, carrier[(kk * 4 + p) * dr + r]);
                }
            }
        }
        self.tensors[a] = a_new;
        self.tensors[a + 1] = b_new;
        self.center = a + 1;
    }

    /// Apply a 2-qubit unitary channel on arbitrary distinct sites `(qa, qb)` via SWAP routing.
    pub fn apply_2q_unitary(&mut self, qa: usize, qb: usize, gate: &Gate2) -> Result<(), String> {
        if qa >= self.n || qb >= self.n {
            return Err(format!(
                "MPDO 2Q qubits ({qa}, {qb}) out of bounds for {}-qubit MPDO",
                self.n
            ));
        }
        if qa == qb {
            return Err(format!(
                "MPDO 2Q gate requires distinct qubits, got ({qa}, {qb})"
            ));
        }
        let (lo, hi) = if qa < qb { (qa, qb) } else { (qb, qa) };
        let mut pos = lo;
        while pos + 1 < hi {
            self.apply_2q_unitary_nn(pos, &Gate2::SWAP);
            pos += 1;
        }
        let gate_here = if qa == lo {
            *gate
        } else {
            transposed_gate(gate)
        };
        self.apply_2q_unitary_nn(hi - 1, &gate_here);
        for s in (lo..hi - 1).rev() {
            self.apply_2q_unitary_nn(s, &Gate2::SWAP);
        }
        Ok(())
    }

    /// Exact trace `Tr(rho)`.
    pub fn trace(&self) -> C64 {
        let mut env = vec![C64::ONE];
        for t in &self.tensors {
            let mut next = vec![C64::ZERO; t.dr];
            for (l, &ev) in env.iter().enumerate() {
                for (r, slot) in next.iter_mut().enumerate().take(t.dr) {
                    *slot = slot.add(ev.mul(t.at(l, 0, r).add(t.at(l, 3, r))));
                }
            }
            env = next;
        }
        env[0]
    }

    /// Exact purity `Tr(rho^2)` via vectorized inner product `<rho|rho>`.
    pub fn purity(&self) -> f64 {
        let mut env = vec![C64::ONE];
        let mut d_l = 1usize;
        for t in &self.tensors {
            let d_r = t.dr;
            let mut t1 = vec![C64::ZERO; d_l * 4 * d_r];
            for lb in 0..d_l {
                for lk in 0..d_l {
                    let e = env[lb * d_l + lk];
                    if e.re == 0.0 && e.im == 0.0 {
                        continue;
                    }
                    for p in 0..4 {
                        for rk in 0..d_r {
                            let idx = (lb * 4 + p) * d_r + rk;
                            t1[idx] = t1[idx].add(e.mul(t.at(lk, p, rk)));
                        }
                    }
                }
            }
            let mut next = vec![C64::ZERO; d_r * d_r];
            for lb in 0..d_l {
                for p in 0..4 {
                    for rb in 0..d_r {
                        let bc = t.at(lb, p, rb).conj();
                        for rk in 0..d_r {
                            let idx = rb * d_r + rk;
                            next[idx] = next[idx].add(bc.mul(t1[(lb * 4 + p) * d_r + rk]));
                        }
                    }
                }
            }
            env = next;
            d_l = d_r;
        }
        env[0].re
    }

    /// Exact local expectation `Tr(O_site rho)`.
    pub fn expectation_local(&self, site: usize, op: &Op2) -> Result<C64, String> {
        if site >= self.n {
            return Err(format!(
                "site {site} out of bounds for {}-qubit MPDO",
                self.n
            ));
        }
        let m = op2_to_mat(op);
        let mut env = vec![C64::ONE];
        for (idx, t) in self.tensors.iter().enumerate() {
            let mut next = vec![C64::ZERO; t.dr];
            for (l, &ev) in env.iter().enumerate() {
                for (r, slot) in next.iter_mut().enumerate().take(t.dr) {
                    let local_tr = if idx == site {
                        let mut acc = C64::ZERO;
                        for k in 0..2 {
                            for b in 0..2 {
                                acc = acc.add(m[b * 2 + k].mul(t.at(l, k * 2 + b, r)));
                            }
                        }
                        acc
                    } else {
                        t.at(l, 0, r).add(t.at(l, 3, r))
                    };
                    *slot = slot.add(ev.mul(local_tr));
                }
            }
            env = next;
        }
        Ok(env[0])
    }

    /// Export full dense `2^n x 2^n` density matrix (qubit 0 MSB convention), capped at `n <= 6`.
    pub fn to_dense_matrix(&self) -> Result<Vec<C64>, String> {
        if self.n > 6 {
            return Err(format!(
                "MPDO dense export capped at 6 qubits, got {}",
                self.n
            ));
        }
        let mut cur = vec![C64::ONE]; // (d_cur * d_cur, dl)
        let mut d_cur = 1usize;
        let mut dl = 1usize;
        for t in &self.tensors {
            let d_next = d_cur * 2;
            let mut next = vec![C64::ZERO; d_next * d_next * t.dr];
            for r_prev in 0..d_cur {
                for c_prev in 0..d_cur {
                    for l in 0..t.dl {
                        let amp = cur[(r_prev * d_cur + c_prev) * dl + l];
                        if amp.re == 0.0 && amp.im == 0.0 {
                            continue;
                        }
                        for ket in 0..2 {
                            for bra in 0..2 {
                                let row = r_prev * 2 + ket;
                                let col = c_prev * 2 + bra;
                                let p = ket * 2 + bra;
                                for r in 0..t.dr {
                                    let idx = (row * d_next + col) * t.dr + r;
                                    next[idx] = next[idx].add(amp.mul(t.at(l, p, r)));
                                }
                            }
                        }
                    }
                }
            }
            cur = next;
            d_cur = d_next;
            dl = t.dr;
        }
        Ok(cur)
    }
}
