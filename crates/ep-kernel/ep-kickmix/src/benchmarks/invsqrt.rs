//! Benchmark I (Fusion Energy) — Reversible Fixed-Point 1/sqrt(x) Phasing Compiler.
//!
//! Compiles `|x> -> exp(2*pi*i * phase_scale / sqrt(x)) |x>` using:
//! 1. In-place leading-zero-pair normalization (0 extra copy register qubits)
//! 2. Piecewise Chebyshev degree-2 minimax polynomial (`a0 - a1*t + a2*t^2`) over `[1, 4)`
//! 3. Clean QROM/QROAM coefficient loading, reversible truncated multiplication, and HMR uncomputation
//! 4. In-place shift scaling + `phase_register` + peephole optimization.

use crate::ir::{Circuit, CircuitBuilder, CircuitStats};
use crate::synth::arith::{
    add_shorter_inplace, compute_leading_zero_pairs, ctrl_cyclic_rotate_left,
    ctrl_cyclic_rotate_right, mul_accumulate, mul_unaccumulate, phase_register,
    sub_shorter_inplace, uncompute_leading_zero_pairs,
};
use crate::synth::peephole::optimize_peephole;
use crate::synth::qrom::{qroam_load, qroam_optimal_k};
use crate::verify::{invsqrt_cost, verify_phase_oracle, VerificationReport};
use serde::{Deserialize, Serialize};

/// Official Benchmark I maximum input domain: x in [1, 3_133_452] on a 22-qubit register.
pub const OFFICIAL_INVSQRT_MAX_X: u64 = 3_133_452;
pub const OFFICIAL_INVSQRT_QUBITS: usize = 22;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvSqrtCompileConfig {
    /// Even input register width `2*k` (22 for full benchmark, 8..16 for fast tests).
    pub input_bits: usize,
    /// Number of top normalized bits indexing the piecewise table (`>= 4`, e.g. 8 or 9).
    pub index_bits: usize,
    /// Fractional delta bits used for the linear/quadratic interpolation.
    pub delta_bits: usize,
    /// Fixed-point output precision bits `P` for `1/sqrt(u)` (`u in [1, 4)`).
    pub frac_bits: usize,
    /// Multiplicative phase constant `beta` in `exp(2*pi*i * beta / sqrt(x))`.
    pub phase_scale: f64,
    /// Hard logical qubit ceiling (optional).
    pub max_qubits: Option<u32>,
    /// SelectSwap QROAM copy factor (0 = auto-select within budget, 1 = plain QROM).
    pub qroam_copy_factor: usize,
    /// Synthesis precision epsilon for pricing non-Clifford `ZPow` gates.
    pub z_pow_eps: f64,
}

impl InvSqrtCompileConfig {
    /// Full 22-bit competition-scale configuration targeting `< 2^-24 / sqrt(x)` error.
    pub fn competition_22bit() -> Self {
        Self {
            input_bits: OFFICIAL_INVSQRT_QUBITS,
            index_bits: 9,
            delta_bits: 13,
            frac_bits: 27,
            phase_scale: 1.0,
            max_qubits: Some(256),
            qroam_copy_factor: 1,
            z_pow_eps: 2.0_f64.powi(-28),
        }
    }

    /// Compact 10-bit configuration for fast exhaustive verification in unit tests.
    pub fn compact_10bit() -> Self {
        Self {
            input_bits: 10,
            index_bits: 6,
            delta_bits: 4,
            frac_bits: 18,
            phase_scale: 1.0,
            max_qubits: Some(128),
            qroam_copy_factor: 1,
            z_pow_eps: 2.0_f64.powi(-24),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvSqrtCompileOutput {
    pub config: InvSqrtCompileConfig,
    pub stats: CircuitStats,
    pub cost_q_times_c: f64,
    pub max_theoretical_approx_err: f64,
}

/// Computes Chebyshev degree-2 minimax coefficients `(a0, a1, a2)` for `1/sqrt(u0 + h*t)` on `t in [0, 1]`,
/// represented as `a0 - a1*t + a2*t^2` with all three coefficients strictly positive on `[1, 4)`.
fn chebyshev_quad_invsqrt(u0: f64, h: f64) -> (f64, f64, f64) {
    // Chebyshev nodes on [0, 1]: t_k = 0.5 * (1 - cos((2k+1)*pi/6)) for k=0,1,2
    let s = (std::f64::consts::PI / 6.0).cos(); // sqrt(3)/2
    let t0 = 0.5 * (1.0 - s);
    let t1 = 0.5;
    let t2 = 0.5 * (1.0 + s);

    let y0 = 1.0 / (u0 + h * t0).sqrt();
    let y1 = 1.0 / (u0 + h * t1).sqrt();
    let y2 = 1.0 / (u0 + h * t2).sqrt();

    // Lagrange / Newton divided differences at (t0, t1, t2)
    let d01 = (y1 - y0) / (t1 - t0);
    let d12 = (y2 - y1) / (t2 - t1);
    let c2 = (d12 - d01) / (t2 - t0); // > 0
    let c1 = d01 - c2 * (t0 + t1); // < 0
    let c0 = y0 - d01 * t0 + c2 * t0 * t1; // > 0

    (c0.max(0.0), (-c1).max(0.0), c2.max(0.0))
}

fn bits_needed(max_val: u64) -> usize {
    if max_val == 0 {
        1
    } else {
        (64 - max_val.leading_zeros()) as usize
    }
}

/// Compiles a verified reversible `invsqrt` kickmix circuit and optimizes it with `optimize_peephole`.
pub fn compile_invsqrt(
    cfg: &InvSqrtCompileConfig,
) -> Result<(Circuit, Vec<u32>, InvSqrtCompileOutput), String> {
    if cfg.input_bits < 4 || !cfg.input_bits.is_multiple_of(2) || cfg.input_bits > 30 {
        return Err(format!(
            "input_bits must be even in 4..=30, got {}",
            cfg.input_bits
        ));
    }
    if cfg.index_bits < 4 || cfg.index_bits > cfg.input_bits || cfg.index_bits > 12 {
        return Err(format!(
            "index_bits ({}) must be in 4..=min(12, input_bits={})",
            cfg.index_bits, cfg.input_bits
        ));
    }
    if cfg.frac_bits < 8 || cfg.frac_bits > 44 {
        return Err(format!(
            "frac_bits must be in 8..=44, got {}",
            cfg.frac_bits
        ));
    }

    let k = cfg.input_bits / 2;
    let s_bits = bits_needed((k - 1) as u64);
    let avail_delta = cfg.input_bits - cfg.index_bits;
    let w_d = cfg.delta_bits.min(avail_delta);
    let table_len = 1usize << cfg.index_bits;
    let min_norm_idx = 1usize << (cfg.index_bits - 2);
    let h = 2.0_f64.powi(2 - (cfg.index_bits as i32));
    let scale_p = 2.0_f64.powi(cfg.frac_bits as i32);

    let mut table_a0 = vec![0u64; table_len];
    let mut table_a1 = vec![0u64; table_len];
    let mut table_a2 = vec![0u64; table_len];
    let mut max_a1 = 0u64;
    let mut max_a2 = 0u64;
    let mut max_approx_err = 0.0f64;

    for idx in min_norm_idx..table_len {
        let u0 = (idx as f64) * h;
        let (a0, a1, a2) = chebyshev_quad_invsqrt(u0, h);
        // Check worst error on 9 sample points inside [u0, u0 + h]
        for m in 0..=8 {
            let t = (m as f64) / 8.0;
            let exact = 1.0 / (u0 + h * t).sqrt();
            let poly = a0 - a1 * t + a2 * t * t;
            let err = (exact - poly).abs();
            if err > max_approx_err {
                max_approx_err = err;
            }
        }
        let q0 = (a0 * scale_p).round().max(0.0) as u64;
        let q1 = (a1 * scale_p).round().max(0.0) as u64;
        let q2 = (a2 * scale_p).round().max(0.0) as u64;
        table_a0[idx] = q0;
        table_a1[idx] = q1;
        table_a2[idx] = q2;
        max_a1 = max_a1.max(q1);
        max_a2 = max_a2.max(q2);
    }

    let w_a0 = cfg.frac_bits + 1;
    let w_a1 = bits_needed(max_a1);
    let w_a2 = bits_needed(max_a2);
    let w_y_total = w_a0 + (k - 1);

    let copy_factor = if cfg.qroam_copy_factor == 0 {
        qroam_optimal_k(
            table_len,
            cfg.index_bits,
            w_a0,
            cfg.max_qubits.unwrap_or(128) as usize,
        )
    } else {
        cfg.qroam_copy_factor
    };

    let mut b = CircuitBuilder::new(cfg.max_qubits);
    let x = b.alloc_reg(cfg.input_bits)?;

    // 1. Normalize x in-place via leading-zero-pair count + controlled cyclic rotation
    let shift_onehot = b.alloc_reg(k)?;
    let (pair_nz, seen) = b.with_scope("normalize_detect", |b| {
        compute_leading_zero_pairs(b, &x, &shift_onehot)
    })?;
    let s_bin = b.alloc_reg(s_bits)?;
    for (s, &oh) in shift_onehot.iter().enumerate() {
        for (bit, &sb) in s_bin.iter().enumerate() {
            if ((s >> bit) & 1) == 1 {
                b.cx(oh, sb);
            }
        }
    }

    b.with_scope("normalize_rotate", |b| -> Result<(), String> {
        for (bit, &sb) in s_bin.iter().enumerate() {
            ctrl_cyclic_rotate_left(b, sb, &x, 2usize << bit)?;
        }
        Ok(())
    })?;

    // Address = top `index_bits` of rotated x; delta = next `w_d` bits below address
    let addr = x[(cfg.input_bits - cfg.index_bits)..cfg.input_bits].to_vec();
    let delta_reg =
        x[(cfg.input_bits - cfg.index_bits - w_d)..(cfg.input_bits - cfg.index_bits)].to_vec();

    // 2. Allocate accumulator `y_acc` directly at full scaled width `w_a0 + (k - 1)` for in-place scaling
    let y_acc = b.alloc_reg(w_y_total)?;
    let y_base = y_acc[0..w_a0].to_vec();

    // Helper closure to evaluate polynomial into `y_base` (and exact inverse to uncompute)
    let eval_poly = |b: &mut CircuitBuilder, uncompute: bool| -> Result<(), String> {
        if !uncompute {
            b.with_scope("qrom_a0", |b| {
                qroam_load(b, &addr, &y_base, &table_a0, copy_factor)
            })?;
        }

        // Linear term: - (A1 * delta) >> w_d
        if w_d > 0 && max_a1 > 0 {
            b.with_scope("poly_linear", |b| -> Result<(), String> {
                let c1 = b.alloc_reg(w_a1)?;
                let prod = b.alloc_reg(w_a1 + w_d)?;
                qroam_load(b, &addr, &c1, &table_a1, copy_factor)?;
                mul_accumulate(b, &c1, &delta_reg, &prod)?;
                if !uncompute {
                    sub_shorter_inplace(b, &prod[w_d..], &y_base)?;
                } else {
                    add_shorter_inplace(b, &prod[w_d..], &y_base)?;
                }
                mul_unaccumulate(b, &c1, &delta_reg, &prod)?;
                qroam_load(b, &addr, &c1, &table_a1, copy_factor)?;
                for q in prod.into_iter().rev() {
                    b.free_qubit(q);
                }
                for q in c1.into_iter().rev() {
                    b.free_qubit(q);
                }
                Ok(())
            })?;
        }

        // Quadratic term: + (A2 * floor(delta^2 / 2^(2*w_d - w_d2))) >> w_d2
        if w_d > 0 && max_a2 > 0 {
            let w_d2 = w_d.min(10);
            b.with_scope("poly_quadratic", |b| -> Result<(), String> {
                let d2_full = b.alloc_reg(2 * w_d)?;
                mul_accumulate(b, &delta_reg, &delta_reg, &d2_full)?;
                let t2 = d2_full[(2 * w_d - w_d2)..(2 * w_d)].to_vec();
                let c2 = b.alloc_reg(w_a2)?;
                let qprod = b.alloc_reg(w_a2 + w_d2)?;
                qroam_load(b, &addr, &c2, &table_a2, copy_factor)?;
                mul_accumulate(b, &c2, &t2, &qprod)?;
                if !uncompute {
                    add_shorter_inplace(b, &qprod[w_d2..], &y_base)?;
                } else {
                    sub_shorter_inplace(b, &qprod[w_d2..], &y_base)?;
                }
                mul_unaccumulate(b, &c2, &t2, &qprod)?;
                qroam_load(b, &addr, &c2, &table_a2, copy_factor)?;
                mul_unaccumulate(b, &delta_reg, &delta_reg, &d2_full)?;
                for q in qprod.into_iter().rev() {
                    b.free_qubit(q);
                }
                for q in c2.into_iter().rev() {
                    b.free_qubit(q);
                }
                for q in d2_full.into_iter().rev() {
                    b.free_qubit(q);
                }
                Ok(())
            })?;
        }

        if uncompute {
            b.with_scope("qrom_a0_uncompute", |b| {
                qroam_load(b, &addr, &y_base, &table_a0, copy_factor)
            })?;
        }
        Ok(())
    };

    eval_poly(&mut b, false)?;

    // 3. In-place shift `y_acc` left by `s` bits -> `y_acc = round(2^P / sqrt(u)) * 2^s`, apply phase, unshift
    b.with_scope("phase_kickback", |b| -> Result<(), String> {
        for (bit, &sb) in s_bin.iter().enumerate() {
            ctrl_cyclic_rotate_left(b, sb, &y_acc, 1usize << bit)?;
        }
        let lsb_weight = cfg.phase_scale / 2.0_f64.powi((cfg.frac_bits + k - 1) as i32);
        phase_register(b, &y_acc, lsb_weight);
        for (bit, &sb) in s_bin.iter().enumerate().rev() {
            ctrl_cyclic_rotate_right(b, sb, &y_acc, 1usize << bit)?;
        }
        Ok(())
    })?;

    // 4. Cleanly uncompute polynomial, free `y_acc`, un-rotate `x`, and uncompute `s_bin` & `shift_onehot`
    eval_poly(&mut b, true)?;
    for q in y_acc.into_iter().rev() {
        b.free_qubit(q);
    }

    b.with_scope("unnormalize_rotate", |b| -> Result<(), String> {
        for (bit, &sb) in s_bin.iter().enumerate().rev() {
            ctrl_cyclic_rotate_right(b, sb, &x, 2usize << bit)?;
        }
        Ok(())
    })?;

    for (s, &oh) in shift_onehot.iter().enumerate().rev() {
        for (bit, &sb) in s_bin.iter().enumerate().rev() {
            if ((s >> bit) & 1) == 1 {
                b.cx(oh, sb);
            }
        }
    }
    for q in s_bin.into_iter().rev() {
        b.free_qubit(q);
    }

    b.with_scope("unnormalize_detect", |b| {
        uncompute_leading_zero_pairs(b, &x, &shift_onehot, pair_nz, seen)
    })?;
    for q in shift_onehot.into_iter().rev() {
        b.free_qubit(q);
    }

    let raw = b.build()?;
    let opt = optimize_peephole(&raw)?;
    let stats = opt.stats(cfg.z_pow_eps);
    let cost = invsqrt_cost(stats.num_qubits, stats.toffoli_equivalent);

    Ok((
        opt,
        x,
        InvSqrtCompileOutput {
            config: cfg.clone(),
            stats,
            cost_q_times_c: cost,
            max_theoretical_approx_err: max_approx_err,
        },
    ))
}

/// Verifies a compiled `invsqrt` circuit on the supplied inputs using Fiat-Shamir bit-sliced simulation.
pub fn verify_invsqrt_circuit(
    circuit: &Circuit,
    input_reg: &[u32],
    inputs: &[u64],
    shots_per_input: usize,
    phase_scale: f64,
    rel_tol_turns: f64,
    z_pow_eps: f64,
) -> Result<VerificationReport, String> {
    verify_phase_oracle(
        circuit,
        input_reg,
        inputs,
        shots_per_input,
        b"benchmark-1-invsqrt",
        z_pow_eps,
        |x| {
            let inv_sqrt = 1.0 / (x as f64).sqrt();
            (phase_scale * inv_sqrt, rel_tol_turns * inv_sqrt)
        },
    )
}
fn apply_shifted_phase(
    b: &mut CircuitBuilder,
    term_reg: &[u32],
    s_bin: &[u32],
    k: usize,
    base_weight: f64,
) -> Result<(), String> {
    let pad = b.alloc_reg(k - 1)?;
    let mut wide = Vec::with_capacity(term_reg.len() + k - 1);
    wide.extend_from_slice(term_reg);
    wide.extend_from_slice(&pad);

    for (bit, &sb) in s_bin.iter().enumerate() {
        ctrl_cyclic_rotate_left(b, sb, &wide, 1usize << bit)?;
    }
    phase_register(b, &wide, base_weight);
    for (bit, &sb) in s_bin.iter().enumerate().rev() {
        ctrl_cyclic_rotate_right(b, sb, &wide, 1usize << bit)?;
    }

    for q in pad.into_iter().rev() {
        b.free_qubit(q);
    }
    Ok(())
}

/// Low-qubit sequential phase-kickback `invsqrt` compiler:
/// Eliminates the persistent `y_acc` register by phasing `a0`, `-a1*delta`, and `+a2*delta^2`
/// sequentially with shared ancilla reuse — producing identical phase precision with substantially
/// fewer logical qubits and Toffoli gates.
pub fn compile_invsqrt_compact(
    cfg: &InvSqrtCompileConfig,
) -> Result<(Circuit, Vec<u32>, InvSqrtCompileOutput), String> {
    if cfg.input_bits < 4 || !cfg.input_bits.is_multiple_of(2) || cfg.input_bits > 30 {
        return Err(format!(
            "input_bits must be even in 4..=30, got {}",
            cfg.input_bits
        ));
    }
    if cfg.index_bits < 4 || cfg.index_bits > cfg.input_bits || cfg.index_bits > 12 {
        return Err(format!(
            "index_bits ({}) must be in 4..=min(12, input_bits={})",
            cfg.index_bits, cfg.input_bits
        ));
    }
    if cfg.frac_bits < 8 || cfg.frac_bits > 44 {
        return Err(format!(
            "frac_bits must be in 8..=44, got {}",
            cfg.frac_bits
        ));
    }

    let k = cfg.input_bits / 2;
    let s_bits = bits_needed((k - 1) as u64);
    let avail_delta = cfg.input_bits - cfg.index_bits;
    let w_d = cfg.delta_bits.min(avail_delta);
    let table_len = 1usize << cfg.index_bits;
    let min_norm_idx = 1usize << (cfg.index_bits - 2);
    let h = 2.0_f64.powi(2 - (cfg.index_bits as i32));
    let scale_p = 2.0_f64.powi(cfg.frac_bits as i32);

    let mut table_a0 = vec![0u64; table_len];
    let mut table_a1 = vec![0u64; table_len];
    let mut table_a2 = vec![0u64; table_len];
    let mut max_a1 = 0u64;
    let mut max_a2 = 0u64;
    let mut max_approx_err = 0.0f64;

    for idx in min_norm_idx..table_len {
        let u0 = (idx as f64) * h;
        let (a0, a1, a2) = chebyshev_quad_invsqrt(u0, h);
        for m in 0..=8 {
            let t = (m as f64) / 8.0;
            let exact = 1.0 / (u0 + h * t).sqrt();
            let poly = a0 - a1 * t + a2 * t * t;
            let err = (exact - poly).abs();
            if err > max_approx_err {
                max_approx_err = err;
            }
        }
        let q0 = (a0 * scale_p).round().max(0.0) as u64;
        let q1 = (a1 * scale_p).round().max(0.0) as u64;
        let q2 = (a2 * scale_p).round().max(0.0) as u64;
        table_a0[idx] = q0;
        table_a1[idx] = q1;
        table_a2[idx] = q2;
        max_a1 = max_a1.max(q1);
        max_a2 = max_a2.max(q2);
    }

    let w_a0 = cfg.frac_bits + 1;
    let w_a1 = bits_needed(max_a1);
    let w_a2 = bits_needed(max_a2);
    let lsb_weight = cfg.phase_scale / 2.0_f64.powi((cfg.frac_bits + k - 1) as i32);

    let copy_factor = if cfg.qroam_copy_factor == 0 {
        qroam_optimal_k(
            table_len,
            cfg.index_bits,
            w_a0,
            cfg.max_qubits.unwrap_or(128) as usize,
        )
    } else {
        cfg.qroam_copy_factor
    };

    let mut b = CircuitBuilder::new(cfg.max_qubits);
    let x = b.alloc_reg(cfg.input_bits)?;
    let shift_onehot = b.alloc_reg(k)?;
    let (pair_nz, seen) = b.with_scope("normalize_detect", |b| {
        compute_leading_zero_pairs(b, &x, &shift_onehot)
    })?;
    let s_bin = b.alloc_reg(s_bits)?;
    for (s, &oh) in shift_onehot.iter().enumerate() {
        for (bit, &sb) in s_bin.iter().enumerate() {
            if ((s >> bit) & 1) == 1 {
                b.cx(oh, sb);
            }
        }
    }
    b.with_scope("normalize_rotate", |b| -> Result<(), String> {
        for (bit, &sb) in s_bin.iter().enumerate() {
            ctrl_cyclic_rotate_left(b, sb, &x, 2usize << bit)?;
        }
        Ok(())
    })?;

    let addr = x[(cfg.input_bits - cfg.index_bits)..cfg.input_bits].to_vec();
    let delta_reg =
        x[(cfg.input_bits - cfg.index_bits - w_d)..(cfg.input_bits - cfg.index_bits)].to_vec();

    // Term 0: +a0 * 2^s (loaded, phased, immediately uncomputed & freed!)
    b.with_scope("compact_term0_a0", |b| -> Result<(), String> {
        let c0 = b.alloc_reg(w_a0)?;
        qroam_load(b, &addr, &c0, &table_a0, copy_factor)?;
        apply_shifted_phase(b, &c0, &s_bin, k, lsb_weight)?;
        qroam_load(b, &addr, &c0, &table_a0, copy_factor)?;
        for q in c0.into_iter().rev() {
            b.free_qubit(q);
        }
        Ok(())
    })?;

    // Term 1: -(a1 * delta >> w_d) * 2^s
    if w_d > 0 && max_a1 > 0 {
        b.with_scope("compact_term1_linear", |b| -> Result<(), String> {
            let c1 = b.alloc_reg(w_a1)?;
            let prod = b.alloc_reg(w_a1 + w_d)?;
            qroam_load(b, &addr, &c1, &table_a1, copy_factor)?;
            mul_accumulate(b, &c1, &delta_reg, &prod)?;
            apply_shifted_phase(b, &prod[w_d..], &s_bin, k, -lsb_weight)?;
            mul_unaccumulate(b, &c1, &delta_reg, &prod)?;
            qroam_load(b, &addr, &c1, &table_a1, copy_factor)?;
            for q in prod.into_iter().rev() {
                b.free_qubit(q);
            }
            for q in c1.into_iter().rev() {
                b.free_qubit(q);
            }
            Ok(())
        })?;
    }

    // Term 2: +(a2 * delta^2 >> w_d2) * 2^s
    if w_d > 0 && max_a2 > 0 {
        let w_d2 = w_d.min(10);
        b.with_scope("compact_term2_quad", |b| -> Result<(), String> {
            let d2_full = b.alloc_reg(2 * w_d)?;
            mul_accumulate(b, &delta_reg, &delta_reg, &d2_full)?;
            let t2 = d2_full[(2 * w_d - w_d2)..(2 * w_d)].to_vec();
            let c2 = b.alloc_reg(w_a2)?;
            let qprod = b.alloc_reg(w_a2 + w_d2)?;
            qroam_load(b, &addr, &c2, &table_a2, copy_factor)?;
            mul_accumulate(b, &c2, &t2, &qprod)?;
            apply_shifted_phase(b, &qprod[w_d2..], &s_bin, k, lsb_weight)?;
            mul_unaccumulate(b, &c2, &t2, &qprod)?;
            qroam_load(b, &addr, &c2, &table_a2, copy_factor)?;
            mul_unaccumulate(b, &delta_reg, &delta_reg, &d2_full)?;
            for q in qprod.into_iter().rev() {
                b.free_qubit(q);
            }
            for q in c2.into_iter().rev() {
                b.free_qubit(q);
            }
            for q in d2_full.into_iter().rev() {
                b.free_qubit(q);
            }
            Ok(())
        })?;
    }

    // Unnormalize & cleanly free all control registers
    b.with_scope("unnormalize_rotate", |b| -> Result<(), String> {
        for (bit, &sb) in s_bin.iter().enumerate().rev() {
            ctrl_cyclic_rotate_right(b, sb, &x, 2usize << bit)?;
        }
        Ok(())
    })?;
    for (s, &oh) in shift_onehot.iter().enumerate().rev() {
        for (bit, &sb) in s_bin.iter().enumerate().rev() {
            if ((s >> bit) & 1) == 1 {
                b.cx(oh, sb);
            }
        }
    }
    for q in s_bin.into_iter().rev() {
        b.free_qubit(q);
    }
    b.with_scope("unnormalize_detect", |b| {
        uncompute_leading_zero_pairs(b, &x, &shift_onehot, pair_nz, seen)
    })?;
    for q in shift_onehot.into_iter().rev() {
        b.free_qubit(q);
    }

    let raw = b.build()?;
    let opt = optimize_peephole(&raw)?;
    let stats = opt.stats(cfg.z_pow_eps);
    let cost = invsqrt_cost(stats.num_qubits, stats.toffoli_equivalent);

    Ok((
        opt,
        x,
        InvSqrtCompileOutput {
            config: cfg.clone(),
            stats,
            cost_q_times_c: cost,
            max_theoretical_approx_err: max_approx_err,
        },
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvSqrtParetoPoint {
    pub index_bits: usize,
    pub frac_bits: usize,
    pub num_qubits: u32,
    pub toffoli_equivalent: f64,
    pub cost_q_times_c: f64,
    pub max_theoretical_approx_err: f64,
}

/// Automated Pareto search over `(index_bits, frac_bits)` using `compile_invsqrt_compact`
/// to minimize `Q * C_eq` subject to `max_theoretical_approx_err <= max_rel_err`.
pub fn search_invsqrt_pareto(
    input_bits: usize,
    max_rel_err: f64,
) -> Result<
    (
        Circuit,
        Vec<u32>,
        InvSqrtCompileOutput,
        Vec<InvSqrtParetoPoint>,
    ),
    String,
> {
    let candidates: Vec<(usize, usize)> = if input_bits >= 22 {
        vec![(8, 26), (9, 26), (9, 27), (10, 27)]
    } else {
        vec![(5, 16), (6, 17), (6, 18), (7, 18)]
    };

    let mut frontier = Vec::new();
    let mut best: Option<(Circuit, Vec<u32>, InvSqrtCompileOutput)> = None;

    for (idx_b, frac_b) in candidates {
        let cfg = InvSqrtCompileConfig {
            input_bits,
            index_bits: idx_b,
            delta_bits: input_bits - idx_b,
            frac_bits: frac_b,
            phase_scale: 1.0,
            max_qubits: Some(256),
            qroam_copy_factor: 1,
            z_pow_eps: 2.0_f64.powi(if input_bits >= 22 { -28 } else { -24 }),
        };
        let (circ, reg, out) = compile_invsqrt_compact(&cfg)?;
        frontier.push(InvSqrtParetoPoint {
            index_bits: idx_b,
            frac_bits: frac_b,
            num_qubits: out.stats.num_qubits,
            toffoli_equivalent: out.stats.toffoli_equivalent,
            cost_q_times_c: out.cost_q_times_c,
            max_theoretical_approx_err: out.max_theoretical_approx_err,
        });
        if out.max_theoretical_approx_err <= max_rel_err {
            let take = match &best {
                None => true,
                Some((_, _, cur)) => out.cost_q_times_c < cur.cost_q_times_c,
            };
            if take {
                best = Some((circ, reg, out));
            }
        }
    }

    let (c, r, o) = best.ok_or_else(|| {
        format!("No invsqrt compact candidate met approximation bound {max_rel_err:.3e}")
    })?;
    Ok((c, r, o, frontier))
}
