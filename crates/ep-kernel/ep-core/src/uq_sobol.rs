//! TODO V3-093 — Global Uncertainty Quantification & Sobol Variance Sensitivity Engine.
//!
//! Provides:
//! 1. Authentic Joe–Kuo Sobol QMC generator (`d <= 21`) with nested Owen scrambling
//!    and Cranley–Patterson digital shift (`sobol_sequence`).
//! 2. Stratified Latin Hypercube Sampling (`sample_lhs`).
//! 3. Saltelli (2010) / Jansen (1999) variance-based first-order `S_i` and total-effect `S_Ti`
//!    Sobol sensitivity indices with deterministic bootstrap 95% CIs and ranked failure
//!    variance attribution percentages (`compute_sobol_indices`).
//! 4. Non-Intrusive Polynomial Chaos Expansion (PCE) using exact probabilists' Hermite and
//!    Legendre orthonormal polynomials, Golub–Welsch 1D Gauss quadrature (symmetric tridiagonal
//!    Jacobi eigendecomposition), and Smolyak sparse-grid multi-index quadrature extracting
//!    exact analytic PCE mean, variance, `S_i^PCE`, and `S_Ti^PCE` (`compute_pce_sobol`).
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic (`BTreeMap` + `SplitMix64`),
//! zero external dependencies beyond `ep-core`, `wasm32`-compatible.

#![forbid(unsafe_code)]

use crate::det_math::det_ln;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::PI;

/// Maximum native Sobol dimensionality supported by the embedded Joe–Kuo table.
pub const MAX_SOBOL_DIM: usize = 21;

/// Authentic Joe & Kuo (2008) primitive polynomials and initial odd direction numbers
/// for Sobol dimensions 2..=21 (dimension 0 is van der Corput `x + 1`).
/// Tuple layout: `(degree_s, poly_bits_a, &[m_1, ..., m_s])`.
const JOE_KUO_DIM2_TO_21: [(u32, u32, &[u32]); 20] = [
    (1, 0, &[1]),
    (2, 1, &[1, 3]),
    (3, 1, &[1, 3, 1]),
    (3, 2, &[1, 1, 1]),
    (4, 1, &[1, 1, 3, 3]),
    (4, 4, &[1, 3, 5, 13]),
    (5, 2, &[1, 1, 5, 5, 17]),
    (5, 4, &[1, 1, 5, 5, 5]),
    (5, 7, &[1, 1, 7, 11, 19]),
    (5, 11, &[1, 1, 5, 1, 1]),
    (5, 13, &[1, 1, 1, 3, 11]),
    (5, 14, &[1, 3, 5, 5, 31]),
    (6, 1, &[1, 3, 3, 9, 7, 49]),
    (6, 13, &[1, 1, 1, 15, 21, 21]),
    (6, 16, &[1, 3, 1, 13, 27, 49]),
    (6, 19, &[1, 1, 1, 15, 7, 5]),
    (6, 22, &[1, 3, 1, 15, 13, 25]),
    (6, 25, &[1, 1, 5, 5, 19, 61]),
    (7, 1, &[1, 3, 7, 11, 23, 15, 103]),
    (7, 4, &[1, 3, 7, 13, 13, 15, 69]),
];

#[inline]
fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[inline]
fn mix_u64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[inline]
fn u64_to_open01(bits: u64) -> f64 {
    (((bits >> 11) as f64) + 0.5) / ((1u64 << 53) as f64)
}

/// Acklam rational approximation to inverse standard normal CDF `Phi^-1(p)`.
/// Pure f64 using `det_ln` for bit-exact cross-platform native/WASM parity.
pub fn inv_normal_cdf_det(p: f64) -> f64 {
    let p = p.clamp(1e-12, 1.0 - 1e-12);
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
    ];
    const P_LOW: f64 = 0.02425;
    const P_HIGH: f64 = 1.0 - P_LOW;

    if p < P_LOW {
        let q = (-2.0 * det_ln(p)).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= P_HIGH {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * det_ln(1.0 - p)).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// Build the 32-bit Sobol direction numbers `V[0..32]` for dimension `dim` in `0..MAX_SOBOL_DIM`.
pub fn sobol_direction_numbers(dim: usize) -> [u32; 32] {
    let mut v = [0u32; 32];
    let d = dim % MAX_SOBOL_DIM;
    if d == 0 {
        for (i, slot) in v.iter_mut().enumerate() {
            *slot = 1u32 << (31 - i);
        }
        return v;
    }
    let (s, a, m_init) = JOE_KUO_DIM2_TO_21[d - 1];
    let su = s as usize;
    for (i, &m) in m_init.iter().enumerate() {
        v[i] = m << (31 - i);
    }
    for i in su..32 {
        let mut val = v[i - su] ^ (v[i - su] >> s);
        for k in 1..su {
            if ((a >> (su - 1 - k)) & 1) != 0 {
                val ^= v[i - k];
            }
        }
        v[i] = val;
    }
    v
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SobolScrambleKind {
    None,
    DigitalShift,
    OwenNested,
}

/// Exact hash-based nested Owen bit scrambling of a 32-bit Sobol integer.
#[inline]
fn owen_scramble_u32(raw: u32, dim_seed: u64) -> u32 {
    let mut out = 0u32;
    for bit in 0..32u32 {
        let shift = 31 - bit;
        let prefix = if bit == 0 {
            0u64
        } else {
            (raw >> (shift + 1)) as u64
        };
        let flip = (mix_u64(dim_seed ^ ((bit as u64) << 40) ^ prefix) & 1) as u32;
        let orig = (raw >> shift) & 1;
        out |= (orig ^ flip) << shift;
    }
    out
}

/// Single Sobol point in `(0, 1)` for sample `index` (`0..`), dimension `dim < MAX_SOBOL_DIM`.
pub fn sobol_point_unit(index: usize, dim: usize, scramble: SobolScrambleKind, seed: u64) -> f64 {
    let v = sobol_direction_numbers(dim);
    let n = (index as u32).wrapping_add(1);
    let mut g = n ^ (n >> 1);
    let mut raw = 0u32;
    let mut bit = 0usize;
    while g != 0 && bit < 32 {
        if (g & 1) != 0 {
            raw ^= v[bit];
        }
        g >>= 1;
        bit += 1;
    }
    let dim_seed = mix_u64(seed ^ ((dim as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)));
    let u = match scramble {
        SobolScrambleKind::None => (raw as f64) / ((1u64 << 32) as f64),
        SobolScrambleKind::DigitalShift => {
            let shift = u64_to_open01(dim_seed);
            ((raw as f64) / ((1u64 << 32) as f64) + shift) % 1.0
        }
        SobolScrambleKind::OwenNested => {
            let sc = owen_scramble_u32(raw, dim_seed);
            ((sc as f64) + 0.5) / ((1u64 << 32) as f64)
        }
    };
    u.clamp(1e-12, 1.0 - 1e-12)
}

/// Generate an `n x dim` scrambled Joe–Kuo Sobol QMC matrix in `(0, 1)`.
pub fn generate_sobol_matrix(
    n: usize,
    dim: usize,
    scramble: SobolScrambleKind,
    seed: u64,
) -> Result<Vec<Vec<f64>>, String> {
    if n == 0 {
        return Err("Sobol sequence requires n >= 1".into());
    }
    if dim == 0 || dim > MAX_SOBOL_DIM {
        return Err(format!(
            "Sobol dimension {dim} out of supported range 1..={MAX_SOBOL_DIM}"
        ));
    }
    let dirs: Vec<[u32; 32]> = (0..dim).map(sobol_direction_numbers).collect();
    let dim_seeds: Vec<u64> = (0..dim)
        .map(|d| mix_u64(seed ^ ((d as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))))
        .collect();
    let shifts: Vec<f64> = dim_seeds.iter().map(|&s| u64_to_open01(s)).collect();

    let mut out = Vec::with_capacity(n);
    let mut state = vec![0u32; dim];
    for idx in 0..n {
        // Gray-code incremental update: trailing zeros of (idx + 1).
        let c = (idx as u32).wrapping_add(1).trailing_zeros() as usize;
        let mut row = Vec::with_capacity(dim);
        for d in 0..dim {
            state[d] ^= dirs[d][c.min(31)];
            let raw = state[d];
            let u = match scramble {
                SobolScrambleKind::None => (raw as f64) / ((1u64 << 32) as f64),
                SobolScrambleKind::DigitalShift => {
                    ((raw as f64) / ((1u64 << 32) as f64) + shifts[d]) % 1.0
                }
                SobolScrambleKind::OwenNested => {
                    let sc = owen_scramble_u32(raw, dim_seeds[d]);
                    ((sc as f64) + 0.5) / ((1u64 << 32) as f64)
                }
            };
            row.push(u.clamp(1e-12, 1.0 - 1e-12));
        }
        out.push(row);
    }
    Ok(out)
}

/// Generate a stratified `n x dim` Latin Hypercube Sample matrix in `(0, 1)`.
pub fn sample_lhs(n: usize, dim: usize, seed: u64) -> Result<Vec<Vec<f64>>, String> {
    if n == 0 || dim == 0 {
        return Err("LHS requires n >= 1 and dim >= 1".into());
    }
    let mut rng_state = seed ^ 0x243f_6a88_85a3_08d3;
    let mut cols: Vec<Vec<f64>> = Vec::with_capacity(dim);
    for d in 0..dim {
        let mut perm: Vec<usize> = (0..n).collect();
        let mut prng = mix_u64(rng_state ^ ((d as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)));
        for i in (1..n).rev() {
            let j = (splitmix64_next(&mut prng) as usize) % (i + 1);
            perm.swap(i, j);
        }
        let mut col = Vec::with_capacity(n);
        for &bin in &perm {
            let jitter = u64_to_open01(splitmix64_next(&mut rng_state));
            col.push((((bin as f64) + jitter) / (n as f64)).clamp(1e-12, 1.0 - 1e-12));
        }
        cols.push(col);
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let mut row = Vec::with_capacity(dim);
        for col in &cols {
            row.push(col[i]);
        }
        out.push(row);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Input Distributions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "dist", rename_all = "snake_case")]
pub enum InputDistribution {
    Uniform { lo: f64, hi: f64 },
    Normal { mean: f64, std: f64 },
}

impl InputDistribution {
    pub fn validate(&self) -> Result<(), String> {
        match *self {
            Self::Uniform { lo, hi } => {
                if !lo.is_finite() || !hi.is_finite() || lo >= hi {
                    return Err(format!(
                        "Uniform distribution requires finite lo < hi (got [{lo}, {hi}])"
                    ));
                }
            }
            Self::Normal { mean, std } => {
                if !mean.is_finite() || !std.is_finite() || std <= 0.0 {
                    return Err(format!("Normal distribution requires finite mean and std > 0 (got mean={mean}, std={std})"));
                }
            }
        }
        Ok(())
    }

    pub fn map_unit(&self, u: f64) -> f64 {
        match *self {
            Self::Uniform { lo, hi } => lo + (hi - lo) * u,
            Self::Normal { mean, std } => mean + std * inv_normal_cdf_det(u),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UqParameterSpec {
    pub name: String,
    pub distribution: InputDistribution,
}

// ---------------------------------------------------------------------------
// Saltelli / Jansen Variance-Based Sobol Sensitivity Indices
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SobolParameterSensitivity {
    pub name: String,
    pub first_order_s: f64,
    pub first_order_ci95_lo: f64,
    pub first_order_ci95_hi: f64,
    pub total_effect_st: f64,
    pub total_effect_ci95_lo: f64,
    pub total_effect_ci95_hi: f64,
    /// Normalized share of total variance effects summing to 100%.
    pub failure_attribution_pct: f64,
    pub rank: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SobolSensitivityReport {
    pub method: String,
    pub n_base_samples: usize,
    pub total_evaluations: usize,
    pub mean: f64,
    pub variance: f64,
    pub degenerate_zero_variance: bool,
    pub sum_first_order: f64,
    pub sum_total_effect: f64,
    pub parameters: Vec<SobolParameterSensitivity>,
}

fn saltelli_s_and_st(ya: &[f64], yb: &[f64], yab: &[f64], indices: &[usize]) -> (f64, f64, f64) {
    let n = indices.len() as f64;
    let mut sum = 0.0;
    let mut sum_sq = 0.0;
    for &j in indices {
        sum += ya[j] + yb[j];
        sum_sq += ya[j] * ya[j] + yb[j] * yb[j];
    }
    let m = 2.0 * n;
    let mean = sum / m;
    let var = (sum_sq / m - mean * mean).max(0.0);
    if var <= 1e-30 {
        return (0.0, 0.0, 0.0);
    }
    let mut s_acc = 0.0;
    let mut st_acc = 0.0;
    for &j in indices {
        s_acc += yb[j] * (yab[j] - ya[j]);
        let d = ya[j] - yab[j];
        st_acc += d * d;
    }
    let s_raw = (s_acc / n) / var;
    let st_raw = (0.5 * st_acc / n) / var;
    (s_raw, st_raw, var)
}

fn quantile_sorted(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = q.clamp(0.0, 1.0) * ((sorted.len() - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    let frac = pos - (lo as f64);
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

/// Compute Saltelli (2010) first-order `S_i` and Jansen (1999) total-effect `S_Ti` Sobol
/// indices with deterministic bootstrap 95% confidence intervals and failure-attribution %.
pub fn compute_sobol_indices<F>(
    params: &[UqParameterSpec],
    n_base: usize,
    seed: u64,
    n_bootstrap: usize,
    eval_fn: F,
) -> Result<SobolSensitivityReport, String>
where
    F: Fn(&[f64]) -> Result<f64, String>,
{
    let dim = params.len();
    if dim == 0 {
        return Err("Sobol analysis requires at least 1 uncertain parameter".into());
    }
    if dim > MAX_SOBOL_DIM {
        return Err(format!(
            "Sobol analysis supports up to {MAX_SOBOL_DIM} parameters (got {dim})"
        ));
    }
    if n_base < 16 {
        return Err("Sobol analysis requires n_base >= 16".into());
    }
    for p in params {
        if p.name.trim().is_empty() {
            return Err("Sobol parameter name must be non-empty".into());
        }
        p.distribution.validate()?;
    }

    // Joint 2*d Sobol matrix when 2*d <= MAX_SOBOL_DIM; otherwise independent Owen seeds.
    let (mat_a, mat_b) = if 2 * dim <= MAX_SOBOL_DIM {
        let joint = generate_sobol_matrix(n_base, 2 * dim, SobolScrambleKind::OwenNested, seed)?;
        let mut a = Vec::with_capacity(n_base);
        let mut b = Vec::with_capacity(n_base);
        for row in joint {
            a.push(row[..dim].to_vec());
            b.push(row[dim..].to_vec());
        }
        (a, b)
    } else {
        let a = generate_sobol_matrix(n_base, dim, SobolScrambleKind::OwenNested, seed)?;
        let b = generate_sobol_matrix(
            n_base,
            dim,
            SobolScrambleKind::OwenNested,
            seed ^ 0x517c_c1b7_2722_0a95,
        )?;
        (a, b)
    };

    let mut x = vec![0.0; dim];
    let map_row = |u_row: &[f64], out: &mut [f64]| {
        for (i, (&u, p)) in u_row.iter().zip(params.iter()).enumerate() {
            out[i] = p.distribution.map_unit(u);
        }
    };

    let mut ya = Vec::with_capacity(n_base);
    let mut yb = Vec::with_capacity(n_base);
    for j in 0..n_base {
        map_row(&mat_a[j], &mut x);
        let va = eval_fn(&x)?;
        if !va.is_finite() {
            return Err(format!("non-finite model output on A[{j}]"));
        }
        ya.push(va);
        map_row(&mat_b[j], &mut x);
        let vb = eval_fn(&x)?;
        if !vb.is_finite() {
            return Err(format!("non-finite model output on B[{j}]"));
        }
        yb.push(vb);
    }

    let mut yab_all: Vec<Vec<f64>> = Vec::with_capacity(dim);
    for i in 0..dim {
        let mut col = Vec::with_capacity(n_base);
        for j in 0..n_base {
            map_row(&mat_a[j], &mut x);
            x[i] = params[i].distribution.map_unit(mat_b[j][i]);
            let v = eval_fn(&x)?;
            if !v.is_finite() {
                return Err(format!("non-finite model output on A_B^{i}[{j}]"));
            }
            col.push(v);
        }
        yab_all.push(col);
    }

    let all_idx: Vec<usize> = (0..n_base).collect();
    let mean = ya.iter().chain(yb.iter()).sum::<f64>() / ((2 * n_base) as f64);
    let var = ya
        .iter()
        .chain(yb.iter())
        .map(|&v| (v - mean) * (v - mean))
        .sum::<f64>()
        / ((2 * n_base) as f64);

    if var <= 1e-30 {
        let zero_params = params
            .iter()
            .enumerate()
            .map(|(idx, p)| SobolParameterSensitivity {
                name: p.name.clone(),
                first_order_s: 0.0,
                first_order_ci95_lo: 0.0,
                first_order_ci95_hi: 0.0,
                total_effect_st: 0.0,
                total_effect_ci95_lo: 0.0,
                total_effect_ci95_hi: 0.0,
                failure_attribution_pct: 0.0,
                rank: idx + 1,
            })
            .collect();
        return Ok(SobolSensitivityReport {
            method: "Saltelli-Jansen Owen-Scrambled Sobol QMC".into(),
            n_base_samples: n_base,
            total_evaluations: n_base * (dim + 2),
            mean,
            variance: 0.0,
            degenerate_zero_variance: true,
            sum_first_order: 0.0,
            sum_total_effect: 0.0,
            parameters: zero_params,
        });
    }

    let mut raw_entries = Vec::with_capacity(dim);
    let n_boot = n_bootstrap.min(400);
    let mut boot_rng = seed ^ 0xd1b5_4a32_d192_ed03;
    let mut boot_idx = vec![0usize; n_base];

    for (i, p) in params.iter().enumerate() {
        let (s_raw, st_raw, _) = saltelli_s_and_st(&ya, &yb, &yab_all[i], &all_idx);
        let st = st_raw.clamp(0.0, 1.0);
        let s = s_raw.clamp(0.0, st);

        let (s_lo, s_hi, st_lo, st_hi) = if n_boot >= 10 {
            let mut s_bs = Vec::with_capacity(n_boot);
            let mut st_bs = Vec::with_capacity(n_boot);
            for _ in 0..n_boot {
                for slot in &mut boot_idx {
                    *slot = (splitmix64_next(&mut boot_rng) as usize) % n_base;
                }
                let (sb, stb, _) = saltelli_s_and_st(&ya, &yb, &yab_all[i], &boot_idx);
                let stb_c = stb.clamp(0.0, 1.0);
                s_bs.push(sb.clamp(0.0, stb_c));
                st_bs.push(stb_c);
            }
            s_bs.sort_by(|a, b| a.total_cmp(b));
            st_bs.sort_by(|a, b| a.total_cmp(b));
            (
                quantile_sorted(&s_bs, 0.025),
                quantile_sorted(&s_bs, 0.975),
                quantile_sorted(&st_bs, 0.025),
                quantile_sorted(&st_bs, 0.975),
            )
        } else {
            (s, s, st, st)
        };

        raw_entries.push(SobolParameterSensitivity {
            name: p.name.clone(),
            first_order_s: s,
            first_order_ci95_lo: s_lo,
            first_order_ci95_hi: s_hi,
            total_effect_st: st,
            total_effect_ci95_lo: st_lo,
            total_effect_ci95_hi: st_hi,
            failure_attribution_pct: 0.0,
            rank: 0,
        });
    }

    let sum_first_order: f64 = raw_entries.iter().map(|e| e.first_order_s).sum();
    let sum_total_effect: f64 = raw_entries.iter().map(|e| e.total_effect_st).sum();
    let norm_denom = sum_total_effect.max(1e-18);
    for e in &mut raw_entries {
        e.failure_attribution_pct = (e.total_effect_st / norm_denom) * 100.0;
    }

    let mut ranked = raw_entries;
    ranked.sort_by(|a, b| {
        b.total_effect_st
            .total_cmp(&a.total_effect_st)
            .then_with(|| a.name.cmp(&b.name))
    });
    for (r, item) in ranked.iter_mut().enumerate() {
        item.rank = r + 1;
    }

    Ok(SobolSensitivityReport {
        method: "Saltelli-Jansen Owen-Scrambled Sobol QMC".into(),
        n_base_samples: n_base,
        total_evaluations: n_base * (dim + 2),
        mean,
        variance: var,
        degenerate_zero_variance: false,
        sum_first_order,
        sum_total_effect,
        parameters: ranked,
    })
}

// ---------------------------------------------------------------------------
// Orthogonal Polynomials, Golub–Welsch 1D Quadrature & Smolyak Sparse-Grid PCE
// ---------------------------------------------------------------------------

/// Orthonormal Legendre polynomial `P_hat_k(u)` on `[-1, 1]` with probability measure `0.5 du`.
pub fn eval_orthonormal_legendre(deg: usize, u: f64) -> f64 {
    if deg == 0 {
        return 1.0;
    }
    let mut p0 = 1.0;
    let mut p1 = u;
    for k in 1..deg {
        let kf = k as f64;
        let pk = ((2.0 * kf + 1.0) * u * p1 - kf * p0) / (kf + 1.0);
        p0 = p1;
        p1 = pk;
    }
    ((2 * deg + 1) as f64).sqrt() * p1
}

/// Orthonormal probabilists' Hermite polynomial `He_hat_k(z)` under `N(0, 1)`.
pub fn eval_orthonormal_hermite(deg: usize, z: f64) -> f64 {
    if deg == 0 {
        return 1.0;
    }
    let mut h0 = 1.0;
    let mut h1 = z;
    for k in 1..deg {
        let hk = z * h1 - (k as f64) * h0;
        h0 = h1;
        h1 = hk;
    }
    let mut fact = 1.0;
    for k in 2..=deg {
        fact *= k as f64;
    }
    h1 / fact.sqrt()
}

/// Symmetric tridiagonal Jacobi eigendecomposition (Golub–Welsch quadrature rule).
fn symmetric_tridiagonal_eigen(diag: &[f64], off: &[f64]) -> (Vec<f64>, Vec<Vec<f64>>) {
    let n = diag.len();
    let mut a = vec![vec![0.0; n]; n];
    for i in 0..n {
        a[i][i] = diag[i];
        if i + 1 < n {
            a[i][i + 1] = off[i];
            a[i + 1][i] = off[i];
        }
    }
    let mut v = vec![vec![0.0; n]; n];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    let max_sweeps = 60 * n * n + 40;
    for _ in 0..max_sweeps {
        let mut max_off = 0.0f64;
        let mut p = 0usize;
        let mut q = 1usize;
        for (i, row) in a.iter().enumerate() {
            for (j, &val) in row.iter().enumerate().skip(i + 1) {
                let av = val.abs();
                if av > max_off {
                    max_off = av;
                    p = i;
                    q = j;
                }
            }
        }
        let scale = (0..n).fold(1.0f64, |acc, i| acc.max(a[i][i].abs()));
        if n == 1 || max_off <= 1e-14 * scale {
            break;
        }
        let app = a[p][p];
        let aqq = a[q][q];
        let apq = a[p][q];
        let tau = (aqq - app) / (2.0 * apq);
        let t = if tau >= 0.0 {
            1.0 / (tau + (1.0 + tau * tau).sqrt())
        } else {
            -1.0 / (-tau + (1.0 + tau * tau).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;
        a[p][p] = app - t * apq;
        a[q][q] = aqq + t * apq;
        a[p][q] = 0.0;
        a[q][p] = 0.0;
        for r in 0..n {
            if r != p && r != q {
                let rp = a[r][p];
                let rq = a[r][q];
                let nrp = c * rp - s * rq;
                let nrq = s * rp + c * rq;
                a[r][p] = nrp;
                a[p][r] = nrp;
                a[r][q] = nrq;
                a[q][r] = nrq;
            }
        }
        for row in &mut v {
            let rp = row[p];
            let rq = row[q];
            row[p] = c * rp - s * rq;
            row[q] = s * rp + c * rq;
        }
    }
    let mut pairs: Vec<(f64, usize)> = (0..n).map(|i| (a[i][i], i)).collect();
    pairs.sort_by(|x, y| x.0.total_cmp(&y.0));
    let nodes = pairs.iter().map(|p| p.0).collect();
    let mut vecs = vec![vec![0.0; n]; n];
    for (nc, &(_, oc)) in pairs.iter().enumerate() {
        for r in 0..n {
            vecs[r][nc] = v[r][oc];
        }
    }
    (nodes, vecs)
}

/// Exact probability-weighted `m`-point Gauss–Legendre rule on `[-1, 1]` (`sum w = 1`).
pub fn gauss_legendre_prob_rule(m: usize) -> Vec<(f64, f64)> {
    if m <= 1 {
        return vec![(0.0, 1.0)];
    }
    let diag = vec![0.0; m];
    let off: Vec<f64> = (1..m)
        .map(|k| {
            let kf = k as f64;
            kf / (4.0 * kf * kf - 1.0).sqrt()
        })
        .collect();
    let (nodes, vecs) = symmetric_tridiagonal_eigen(&diag, &off);
    (0..m)
        .map(|j| {
            let v0 = vecs[0][j];
            (nodes[j], v0 * v0)
        })
        .collect()
}

/// Exact probability-weighted `m`-point Gauss–Hermite rule under `N(0, 1)` (`sum w = 1`).
pub fn gauss_hermite_prob_rule(m: usize) -> Vec<(f64, f64)> {
    if m <= 1 {
        return vec![(0.0, 1.0)];
    }
    let diag = vec![0.0; m];
    let off: Vec<f64> = (1..m).map(|k| (k as f64).sqrt()).collect();
    let (nodes, vecs) = symmetric_tridiagonal_eigen(&diag, &off);
    (0..m)
        .map(|j| {
            let v0 = vecs[0][j];
            (nodes[j], v0 * v0)
        })
        .collect()
}

fn binomial(n: usize, k: usize) -> i64 {
    if k > n {
        return 0;
    }
    let kk = k.min(n - k);
    let mut num = 1i64;
    let mut den = 1i64;
    for i in 1..=kk {
        num *= (n - kk + i) as i64;
        den *= i as i64;
    }
    num / den
}

fn enum_level_indices(
    dim: usize,
    target_sum: usize,
    cur: &mut Vec<usize>,
    out: &mut Vec<Vec<usize>>,
) {
    if cur.len() == dim {
        out.push(cur.clone());
        return;
    }
    let rem_dims = dim - cur.len() - 1;
    if rem_dims == 0 {
        cur.push(target_sum);
        out.push(cur.clone());
        cur.pop();
        return;
    }
    for v in 0..=target_sum {
        cur.push(v);
        enum_level_indices(dim, target_sum - v, cur, out);
        cur.pop();
    }
}

fn enum_multi_indices(dim: usize, cur: &mut Vec<usize>, rem: usize, out: &mut Vec<Vec<usize>>) {
    if cur.len() == dim {
        out.push(cur.clone());
        return;
    }
    for d in 0..=rem {
        cur.push(d);
        enum_multi_indices(dim, cur, rem - d, out);
        cur.pop();
    }
}

fn smolyak_1d_order(level: usize) -> usize {
    if level == 0 {
        1
    } else {
        (1usize << level) + 1
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PceSobolReport {
    pub sparse_grid_level: usize,
    pub max_total_degree: usize,
    pub sparse_grid_points: usize,
    pub basis_size: usize,
    pub mean: f64,
    pub variance: f64,
    pub parameter_names: Vec<String>,
    pub first_order_s: Vec<f64>,
    pub total_effect_st: Vec<f64>,
}

/// Non-intrusive Polynomial Chaos Expansion (PCE) using Smolyak sparse-grid Gauss–Legendre /
/// Gauss–Hermite quadrature to extract exact analytic mean, variance, `S_i^PCE`, and `S_Ti^PCE`.
pub fn compute_pce_sobol<F>(
    params: &[UqParameterSpec],
    sparse_level: usize,
    max_total_degree: usize,
    eval_fn: F,
) -> Result<PceSobolReport, String>
where
    F: Fn(&[f64]) -> Result<f64, String>,
{
    let dim = params.len();
    if dim == 0 || dim > 8 {
        return Err(format!("Smolyak PCE supports dimension 1..=8 (got {dim})"));
    }
    if sparse_level == 0 || sparse_level > 6 {
        return Err(format!(
            "Smolyak sparse_level must be in 1..=6 (got {sparse_level})"
        ));
    }
    if max_total_degree == 0 || max_total_degree > 14 {
        return Err(format!(
            "PCE max_total_degree must be in 1..=14 (got {max_total_degree})"
        ));
    }
    for p in params {
        p.distribution.validate()?;
    }

    // Cache 1D quadrature rules per (dim, level).
    let mut rules_1d: Vec<Vec<Vec<(f64, f64)>>> = Vec::with_capacity(dim);
    for p in params {
        let mut per_lvl = Vec::with_capacity(sparse_level + 1);
        for l in 0..=sparse_level {
            let m = smolyak_1d_order(l);
            let rule = match p.distribution {
                InputDistribution::Uniform { .. } => gauss_legendre_prob_rule(m),
                InputDistribution::Normal { .. } => gauss_hermite_prob_rule(m),
            };
            per_lvl.push(rule);
        }
        rules_1d.push(per_lvl);
    }

    // Combine tensor rules via Constantine–Eldred–Phipps (2012) Smolyak pseudo-spectral
    // projection: evaluate each sub-grid on cached unique nodes, then project onto each
    // sub-grid's alias-free tensor basis (alpha_k < m(l_k)) weighted by Smolyak coefficients.
    let q_min = sparse_level.saturating_sub(dim - 1);
    let mut node_cache: BTreeMap<Vec<u64>, f64> = BTreeMap::new();
    let mut phi_cache_by_node: BTreeMap<Vec<u64>, Vec<Vec<f64>>> = BTreeMap::new();
    let mut coeff_map: BTreeMap<Vec<usize>, f64> = BTreeMap::new();
    let mut cur_lvl = Vec::with_capacity(dim);

    // Precompute candidate total-degree multi-indices `|alpha| <= max_total_degree`.
    let mut basis = Vec::new();
    let mut cur_a = Vec::with_capacity(dim);
    enum_multi_indices(dim, &mut cur_a, max_total_degree, &mut basis);

    let mut x_phys = vec![0.0; dim];
    for s in q_min..=sparse_level {
        let mut lvl_vecs = Vec::new();
        enum_level_indices(dim, s, &mut cur_lvl, &mut lvl_vecs);
        let diff = sparse_level - s;
        let sign = if diff.is_multiple_of(2) { 1.0 } else { -1.0 };
        let smol_coeff = sign * (binomial(dim - 1, diff) as f64);
        if smol_coeff == 0.0 {
            continue;
        }
        for lv in lvl_vecs {
            let lens: Vec<usize> = (0..dim).map(|d| rules_1d[d][lv[d]].len()).collect();
            let sub_basis: Vec<&Vec<usize>> = basis
                .iter()
                .filter(|alpha| (0..dim).all(|d| alpha[d] < lens[d]))
                .collect();
            if sub_basis.is_empty() {
                continue;
            }
            let mut local_c = vec![0.0; sub_basis.len()];
            let mut idx_stack = vec![0usize; dim];
            loop {
                let mut key = Vec::with_capacity(dim);
                let mut xi = Vec::with_capacity(dim);
                let mut wt_prod = 1.0;
                for d in 0..dim {
                    let (node, wt) = rules_1d[d][lv[d]][idx_stack[d]];
                    let snapped = ((node * 1e12).round() as i64) as u64;
                    key.push(snapped);
                    xi.push(node);
                    wt_prod *= wt;
                }
                let y = if let Some(&cached) = node_cache.get(&key) {
                    cached
                } else {
                    for (d, (&z, p)) in xi.iter().zip(params.iter()).enumerate() {
                        x_phys[d] = match p.distribution {
                            InputDistribution::Uniform { lo, hi } => {
                                0.5 * (lo + hi) + 0.5 * (hi - lo) * z
                            }
                            InputDistribution::Normal { mean, std } => mean + std * z,
                        };
                    }
                    let val = eval_fn(&x_phys)?;
                    if !val.is_finite() {
                        return Err("non-finite function evaluation on Smolyak sparse grid".into());
                    }
                    let mut per_dim = Vec::with_capacity(dim);
                    for (d, p) in params.iter().enumerate() {
                        let z = xi[d];
                        let mut per_deg = Vec::with_capacity(max_total_degree + 1);
                        for deg in 0..=max_total_degree {
                            let pv = match p.distribution {
                                InputDistribution::Uniform { .. } => {
                                    eval_orthonormal_legendre(deg, z)
                                }
                                InputDistribution::Normal { .. } => {
                                    eval_orthonormal_hermite(deg, z)
                                }
                            };
                            per_deg.push(pv);
                        }
                        per_dim.push(per_deg);
                    }
                    phi_cache_by_node.insert(key.clone(), per_dim);
                    node_cache.insert(key.clone(), val);
                    val
                };
                let phi_node = &phi_cache_by_node[&key];
                let wy = wt_prod * y;
                for (bi, alpha) in sub_basis.iter().enumerate() {
                    let mut psi = 1.0;
                    for (d, &deg) in alpha.iter().enumerate() {
                        if deg > 0 {
                            psi *= phi_node[d][deg];
                        }
                    }
                    local_c[bi] += wy * psi;
                }

                let mut pos = dim;
                while pos > 0 {
                    pos -= 1;
                    idx_stack[pos] += 1;
                    if idx_stack[pos] < lens[pos] {
                        break;
                    }
                    idx_stack[pos] = 0;
                    if pos == 0 {
                        pos = dim + 1;
                        break;
                    }
                }
                if pos == dim + 1 {
                    break;
                }
            }
            for (bi, alpha) in sub_basis.iter().enumerate() {
                *coeff_map.entry((*alpha).clone()).or_insert(0.0) += smol_coeff * local_c[bi];
            }
        }
    }

    let mut mean = 0.0;
    let mut var = 0.0;
    let mut s_num = vec![0.0; dim];
    let mut st_num = vec![0.0; dim];

    for (alpha, c) in &coeff_map {
        let non_zero_dims: Vec<usize> = alpha
            .iter()
            .enumerate()
            .filter_map(|(d, &deg)| if deg > 0 { Some(d) } else { None })
            .collect();
        if non_zero_dims.is_empty() {
            mean = *c;
        } else {
            let c2 = c * c;
            var += c2;
            if non_zero_dims.len() == 1 {
                s_num[non_zero_dims[0]] += c2;
            }
            for &d in &non_zero_dims {
                st_num[d] += c2;
            }
        }
    }

    let (first_order_s, total_effect_st) = if var <= 1e-30 {
        (vec![0.0; dim], vec![0.0; dim])
    } else {
        let mut s_out = Vec::with_capacity(dim);
        let mut st_out = Vec::with_capacity(dim);
        for d in 0..dim {
            let st = (st_num[d] / var).clamp(0.0, 1.0);
            let s = (s_num[d] / var).clamp(0.0, st);
            s_out.push(s);
            st_out.push(st);
        }
        (s_out, st_out)
    };

    Ok(PceSobolReport {
        sparse_grid_level: sparse_level,
        max_total_degree,
        sparse_grid_points: node_cache.len(),
        basis_size: basis.len(),
        mean,
        variance: var,
        parameter_names: params.iter().map(|p| p.name.clone()).collect(),
        first_order_s,
        total_effect_st,
    })
}

/// Request envelope for `LivePayload::GlobalUqSobol`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalUqSobolRequest {
    /// "ishigami" | "linear_additive" | "bandgap_ptat" | "pcb_zdiff" | "transmon_f01"
    pub benchmark: String,
    #[serde(default = "default_sobol_n")]
    pub n_base_samples: usize,
    #[serde(default = "default_sobol_seed")]
    pub seed: u64,
    #[serde(default = "default_boot")]
    pub n_bootstrap: usize,
}

fn default_sobol_n() -> usize {
    512
}
fn default_sobol_seed() -> u64 {
    2_026_093
}
fn default_boot() -> usize {
    60
}

/// Compute Saltelli Sobol indices for the standard Ishigami benchmark
/// `f(x1, x2, x3) = sin(x1) + 7 sin^2(x2) + 0.1 x3^4 sin(x1)` on `[-pi, pi]^3`.
pub fn ishigami_eval(x: &[f64]) -> f64 {
    let s1 = x[0].sin();
    let s2 = x[1].sin();
    let x3 = x[2];
    s1 + 7.0 * s2 * s2 + 0.1 * x3 * x3 * x3 * x3 * s1
}

/// Canonical `UqParameterSpec` list for Ishigami on `[-pi, pi]^3`.
pub fn ishigami_params() -> Vec<UqParameterSpec> {
    vec![
        UqParameterSpec {
            name: "x1".into(),
            distribution: InputDistribution::Uniform { lo: -PI, hi: PI },
        },
        UqParameterSpec {
            name: "x2".into(),
            distribution: InputDistribution::Uniform { lo: -PI, hi: PI },
        },
        UqParameterSpec {
            name: "x3".into(),
            distribution: InputDistribution::Uniform { lo: -PI, hi: PI },
        },
    ]
}
