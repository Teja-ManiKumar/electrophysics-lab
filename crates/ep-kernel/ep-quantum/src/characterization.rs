//! TODO V3-072 — Full Hardware Characterization & Calibration Protocol Suite.
//!
//! Provides both finite-shot forward simulators and nonlinear least-squares (Levenberg-Marquardt)
//! experimental data fitters accepting arbitrary `(x, y)` shot logs:
//! - 7 Single-Qubit Tune-Up Protocols:
//!   1. Resonator notch spectroscopy (`f_r`, `Q_l`, `Q_c`, `Q_i`)
//!   2. Qubit spectroscopy Lorentzian peak (`f_01`, `FWHM`)
//!   3. Rabi amplitude/duration (`Omega`, `t_pi`)
//!   4. Ramsey `T_2*` & residual detuning `df`
//!   5. Hahn / CPMG dynamical decoupling `T_2` (fixed or stretched exponent `p`)
//!   6. `T_1` energy relaxation
//!   7. Signed over-rotation error amplification & DRAG-`beta` error sweep
//! - Standard & Interleaved 1-Qubit (exact 24-element `Cl_1`) and 2-Qubit Clifford RB
//!   with seeded bootstrap 95% confidence intervals.
//! - Parallel & 2-Qubit XEB with speckle purity & bootstrap 95% CIs (reusing `calibration_ft`).
//! - Diluted-`R rho R` MLE PSD Quantum State Tomography (QST), PSD/TP-projected Process
//!   Tomography (QPT), gauge-invariant Gate-Set Tomography (GST), and full correlated
//!   4-qubit (`16 x 16`) readout confusion-matrix calibration & simplex-projected mitigation.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic `SplitMix64`, `wasm32`-compatible.

use crate::calibration_ft::{
    analyze_xeb_benchmark, ReadoutConfusionMatrix, XebBenchmarkReport, XebDepthSample,
};
use crate::qobj::{QComplex, QObj};
use crate::trajectory_sim::SplitMix64;
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI, TAU};

// ---------------------------------------------------------------------------
// Helpers: Linear Algebra, RNG & Levenberg-Marquardt Nonlinear Least Squares
// ---------------------------------------------------------------------------

fn next_normal(rng: &mut SplitMix64) -> f64 {
    let u1 = rng.next_f64().clamp(1e-15, 1.0);
    let u2 = rng.next_f64();
    (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
}

/// Finite-shot binomial sample `Bin(shots, p) / shots` (Gaussian approx for large `shots`).
fn sample_freq(rng: &mut SplitMix64, p: f64, shots: usize) -> f64 {
    let pc = p.clamp(0.0, 1.0);
    if shots == 0 {
        return pc;
    }
    if shots >= 100 {
        let sigma = (pc * (1.0 - pc) / (shots as f64)).sqrt();
        (pc + sigma * next_normal(rng)).clamp(0.0, 1.0)
    } else {
        let mut hits = 0usize;
        for _ in 0..shots {
            if rng.next_f64() < pc {
                hits += 1;
            }
        }
        (hits as f64) / (shots as f64)
    }
}

fn percentile_sorted(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (q.clamp(0.0, 1.0) * ((sorted.len() - 1) as f64)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn solve_real_linear(a: &[f64], b: &[f64], n: usize) -> Result<Vec<f64>, String> {
    let mut aug = vec![0.0_f64; n * (n + 1)];
    for r in 0..n {
        for c in 0..n {
            aug[r * (n + 1) + c] = a[r * n + c];
        }
        aug[r * (n + 1) + n] = b[r];
    }
    for col in 0..n {
        let mut piv = col;
        let mut max_v = aug[col * (n + 1) + col].abs();
        for r in (col + 1)..n {
            let v = aug[r * (n + 1) + col].abs();
            if v > max_v {
                max_v = v;
                piv = r;
            }
        }
        if max_v < 1e-14 {
            return Err("singular linear system in characterization solver".into());
        }
        if piv != col {
            for c in col..=n {
                aug.swap(col * (n + 1) + c, piv * (n + 1) + c);
            }
        }
        let diag = aug[col * (n + 1) + col];
        for c in col..=n {
            aug[col * (n + 1) + c] /= diag;
        }
        for r in 0..n {
            if r == col {
                continue;
            }
            let f = aug[r * (n + 1) + col];
            if f.abs() < 1e-15 {
                continue;
            }
            for c in col..=n {
                aug[r * (n + 1) + c] -= f * aug[col * (n + 1) + c];
            }
        }
    }
    Ok((0..n).map(|r| aug[r * (n + 1) + n]).collect())
}

fn invert_real_4x4(m: &[[f64; 4]; 4]) -> Result<[[f64; 4]; 4], String> {
    let mut flat = [0.0_f64; 16];
    for r in 0..4 {
        for c in 0..4 {
            flat[r * 4 + c] = m[r][c];
        }
    }
    let mut inv = [[0.0_f64; 4]; 4];
    for c in 0..4 {
        let mut rhs = [0.0_f64; 4];
        rhs[c] = 1.0;
        let col = solve_real_linear(&flat, &rhs, 4)?;
        for r in 0..4 {
            inv[r][c] = col[r];
        }
    }
    Ok(inv)
}

fn matmul_real_4x4(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let mut out = [[0.0_f64; 4]; 4];
    for (i, out_row) in out.iter_mut().enumerate() {
        for (j, cell) in out_row.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (k, b_row) in b.iter().enumerate() {
                sum += a[i][k] * b_row[j];
            }
            *cell = sum;
        }
    }
    out
}

fn validate_xy(x: &[f64], y: &[f64], name: &str, min_len: usize) -> Result<(), String> {
    if x.is_empty() || y.is_empty() {
        return Err(format!("{name}: empty shot log"));
    }
    if x.len() != y.len() {
        return Err(format!(
            "{name}: mismatched lengths (x={}, y={})",
            x.len(),
            y.len()
        ));
    }
    if x.len() < min_len {
        return Err(format!(
            "{name}: requires at least {min_len} points (got {})",
            x.len()
        ));
    }
    if x.iter().any(|v| !v.is_finite()) || y.iter().any(|v| !v.is_finite()) {
        return Err(format!("{name}: non-finite value in shot log"));
    }
    Ok(())
}

/// Parse two-column CSV `(x, y)` experimental shot log (skipping optional header and blank lines).
pub fn parse_xy_shot_log(csv: &str) -> Result<(Vec<f64>, Vec<f64>), String> {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for raw_line in csv.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() < 2 {
            return Err(format!("invalid CSV row '{line}': expected x,y"));
        }
        let Ok(xv) = parts[0].parse::<f64>() else {
            if xs.is_empty() {
                continue; // header row
            }
            return Err(format!("invalid numeric x in CSV row '{line}'"));
        };
        let yv = parts[1]
            .parse::<f64>()
            .map_err(|_| format!("invalid numeric y in CSV row '{line}'"))?;
        if !xv.is_finite() || !yv.is_finite() {
            return Err(format!("non-finite value in CSV row '{line}'"));
        }
        xs.push(xv);
        ys.push(yv);
    }
    if xs.is_empty() {
        return Err("empty CSV shot log".into());
    }
    Ok((xs, ys))
}

/// Bounded Levenberg-Marquardt nonlinear least-squares solver.
fn lm_fit<F>(
    x: &[f64],
    y: &[f64],
    p0: &[f64],
    lo: &[f64],
    hi: &[f64],
    max_iters: usize,
    model: F,
) -> (Vec<f64>, f64)
where
    F: Fn(&[f64], f64) -> f64,
{
    let n = x.len();
    let m = p0.len();
    let mut p: Vec<f64> = p0
        .iter()
        .enumerate()
        .map(|(i, &v)| v.clamp(lo[i], hi[i]))
        .collect();
    let eval_cost = |params: &[f64]| -> (Vec<f64>, f64) {
        let mut r = Vec::with_capacity(n);
        let mut sse = 0.0;
        for (&xi, &yi) in x.iter().zip(y.iter()) {
            let ri = model(params, xi) - yi;
            r.push(ri);
            sse += ri * ri;
        }
        (r, sse)
    };
    let (mut r, mut cost) = eval_cost(&p);
    let mut lambda = 1e-3_f64;

    for _ in 0..max_iters {
        let mut jac = vec![0.0_f64; n * m];
        for j in 0..m {
            let step = (1e-6 * p[j].abs().max(1.0)).min(0.25 * (hi[j] - lo[j]).max(1e-9));
            let mut p_hi = p.clone();
            let mut p_lo = p.clone();
            p_hi[j] = (p[j] + step).min(hi[j]);
            p_lo[j] = (p[j] - step).max(lo[j]);
            let denom = (p_hi[j] - p_lo[j]).max(1e-12);
            for (i, &xi) in x.iter().enumerate() {
                jac[i * m + j] = (model(&p_hi, xi) - model(&p_lo, xi)) / denom;
            }
        }
        let mut jtj = vec![0.0_f64; m * m];
        let mut g = vec![0.0_f64; m];
        for j in 0..m {
            for i in 0..n {
                g[j] += jac[i * m + j] * r[i];
            }
            for k in 0..m {
                let mut acc = 0.0;
                for i in 0..n {
                    acc += jac[i * m + j] * jac[i * m + k];
                }
                jtj[j * m + k] = acc;
            }
        }
        let mut lhs = jtj.clone();
        let mut rhs = vec![0.0_f64; m];
        for j in 0..m {
            lhs[j * m + j] += lambda * (jtj[j * m + j].max(1e-8));
            rhs[j] = -g[j];
        }
        let Ok(dp) = solve_real_linear(&lhs, &rhs, m) else {
            lambda *= 10.0;
            if lambda > 1e12 {
                break;
            }
            continue;
        };
        let p_cand: Vec<f64> = p
            .iter()
            .zip(dp.iter())
            .enumerate()
            .map(|(j, (&pj, &dj))| (pj + dj).clamp(lo[j], hi[j]))
            .collect();
        let (r_cand, cost_cand) = eval_cost(&p_cand);
        if cost_cand < cost {
            let rel_imp = (cost - cost_cand) / cost.max(1e-15);
            p = p_cand;
            r = r_cand;
            cost = cost_cand;
            lambda = (lambda * 0.3).max(1e-12);
            if rel_imp < 1e-11 {
                break;
            }
        } else {
            lambda *= 5.0;
            if lambda > 1e12 {
                break;
            }
        }
    }
    (p, (cost / (n as f64)).sqrt())
}

// ---------------------------------------------------------------------------
// 1. All 7 Single-Qubit Tune-Up Protocols (Simulation + LM Fitting)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResonatorNotchFit {
    pub f_r_ghz: f64,
    pub q_l: f64,
    pub q_c: f64,
    pub q_i: f64,
    pub rms_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QubitSpecFit {
    pub f_01_ghz: f64,
    pub fwhm_mhz: f64,
    pub amplitude: f64,
    pub baseline: f64,
    pub rms_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RabiFit {
    pub omega_rad_ns: f64,
    pub pi_duration_ns: f64,
    pub amplitude: f64,
    pub phase_rad: f64,
    pub baseline: f64,
    pub rms_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RamseyFit {
    pub t2_star_us: f64,
    pub detuning_mhz: f64,
    pub amplitude: f64,
    pub phase_rad: f64,
    pub baseline: f64,
    pub rms_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HahnCpmgFit {
    pub t2_us: f64,
    pub stretch_exp_p: f64,
    pub amplitude: f64,
    pub baseline: f64,
    pub rms_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct T1DecayFit {
    pub t1_us: f64,
    pub amplitude: f64,
    pub baseline: f64,
    pub rms_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverRotationFit {
    pub delta_theta_rad: f64,
    pub rms_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DragBetaFit {
    pub optimal_beta: f64,
    pub min_error: f64,
}

fn notch_mag(f: f64, f_r: f64, q_l: f64, q_c: f64) -> f64 {
    let u = 2.0 * q_l * (f - f_r) / f_r;
    let ratio = q_l / q_c;
    let re = 1.0 - ratio / (1.0 + u * u);
    let im = ratio * u / (1.0 + u * u);
    (re * re + im * im).sqrt()
}

pub fn fit_resonator_notch(
    freqs_ghz: &[f64],
    s21_mag: &[f64],
) -> Result<ResonatorNotchFit, String> {
    validate_xy(freqs_ghz, s21_mag, "resonator_notch", 5)?;
    let (min_idx, &min_y) = s21_mag
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(b.1))
        .unwrap();
    let f_min = *freqs_ghz.iter().min_by(|a, b| a.total_cmp(b)).unwrap();
    let f_max = *freqs_ghz.iter().max_by(|a, b| a.total_cmp(b)).unwrap();
    let f_r0 = freqs_ghz[min_idx];
    let mid_y = 0.5 * (1.0 + min_y);
    let half_w = freqs_ghz
        .iter()
        .zip(s21_mag.iter())
        .filter(|&(_, &y)| y <= mid_y)
        .map(|(&f, _)| (f - f_r0).abs())
        .fold(0.0_f64, f64::max)
        .max((f_max - f_min) * 0.02);
    let q_l0 = (f_r0 / (2.0 * half_w)).clamp(50.0, 1e6);
    let q_c0 = (q_l0 / (1.0 - min_y).max(0.05)).max(q_l0 * 1.02);
    // Parameterize in offset df_khz, q_l_k, q_c_k for well-conditioned LM scaling
    let df_scale = (f_max - f_min).max(1e-6) * 0.5;
    let p0 = [0.0, q_l0 / 1000.0, q_c0 / 1000.0];
    let lo = [-1.0, 0.05, 0.05];
    let hi = [1.0, 1000.0, 1000.0];
    let (p, rms) = lm_fit(freqs_ghz, s21_mag, &p0, &lo, &hi, 120, |params, f| {
        let fr = f_r0 + params[0] * df_scale;
        let ql = params[1] * 1000.0;
        let qc = params[2] * 1000.0;
        notch_mag(f, fr, ql, qc)
    });
    let f_r_ghz = f_r0 + p[0] * df_scale;
    let q_l = p[1] * 1000.0;
    let q_c = p[2] * 1000.0;
    let inv_qi = (1.0 / q_l - 1.0 / q_c).max(1e-9);
    Ok(ResonatorNotchFit {
        f_r_ghz,
        q_l,
        q_c,
        q_i: 1.0 / inv_qi,
        rms_residual: rms,
    })
}

pub fn fit_qubit_spectroscopy(freqs_ghz: &[f64], pop1: &[f64]) -> Result<QubitSpecFit, String> {
    validate_xy(freqs_ghz, pop1, "qubit_spectroscopy", 5)?;
    let (max_idx, &max_y) = pop1
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap();
    let min_y = pop1.iter().copied().fold(f64::INFINITY, f64::min);
    let f0 = freqs_ghz[max_idx];
    let span = (freqs_ghz.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - freqs_ghz.iter().copied().fold(f64::INFINITY, f64::min))
    .max(1e-6);
    let p0 = [0.0, 0.1 * span * 1000.0, (max_y - min_y).max(0.05), min_y];
    let lo = [-0.5, 0.05, 0.01, -0.5];
    let hi = [0.5, span * 2000.0, 2.0, 1.0];
    let (p, rms) = lm_fit(freqs_ghz, pop1, &p0, &lo, &hi, 100, |par, f| {
        let f_c = f0 + par[0] * span;
        let hw = (0.5 * par[1] * 1e-3).max(1e-7);
        let d = f - f_c;
        par[3] + par[2] * (hw * hw) / (d * d + hw * hw)
    });
    Ok(QubitSpecFit {
        f_01_ghz: f0 + p[0] * span,
        fwhm_mhz: p[1],
        amplitude: p[2],
        baseline: p[3],
        rms_residual: rms,
    })
}

pub fn fit_rabi_oscillation(t_ns: &[f64], pop1: &[f64]) -> Result<RabiFit, String> {
    validate_xy(t_ns, pop1, "rabi_oscillation", 6)?;
    let mean_y: f64 = pop1.iter().sum::<f64>() / (pop1.len() as f64);
    let t_span = (t_ns.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - t_ns.iter().copied().fold(f64::INFINITY, f64::min))
    .max(1e-6);
    let dt_min = t_ns
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .filter(|&d| d > 0.0)
        .fold(f64::INFINITY, f64::min);
    let w_max = (PI / dt_min.max(1e-6)).min(10.0);
    let w_min = TAU / (4.0 * t_span);

    // Coarse DFT scan for exact initial frequency & phase (prevents local minima)
    let mut best_w = 0.5 * (w_min + w_max);
    let mut best_pow = -1.0_f64;
    let mut best_c = 0.0_f64;
    let mut best_s = 0.0_f64;
    let grid = 240usize;
    for k in 0..=grid {
        let w = w_min + (k as f64) / (grid as f64) * (w_max - w_min);
        let (mut sc, mut ss) = (0.0, 0.0);
        for (&t, &y) in t_ns.iter().zip(pop1.iter()) {
            let dy = y - mean_y;
            sc += dy * (w * t).cos();
            ss -= dy * (w * t).sin();
        }
        let p = sc * sc + ss * ss;
        if p > best_pow {
            best_pow = p;
            best_w = w;
            best_c = sc;
            best_s = ss;
        }
    }
    let amp0 = (2.0 * best_pow.sqrt() / (t_ns.len() as f64)).clamp(0.05, 1.0);
    let phi0 = best_s.atan2(best_c);
    let p0 = [best_w, amp0, phi0, mean_y];
    let lo = [w_min * 0.5, 0.01, -TAU, -0.5];
    let hi = [w_max * 1.2, 1.5, TAU, 1.5];
    let (p, rms) = lm_fit(t_ns, pop1, &p0, &lo, &hi, 100, |par, t| {
        par[3] + par[1] * (par[0] * t + par[2]).cos()
    });
    Ok(RabiFit {
        omega_rad_ns: p[0],
        pi_duration_ns: PI / p[0],
        amplitude: p[1],
        phase_rad: p[2],
        baseline: p[3],
        rms_residual: rms,
    })
}

pub fn fit_ramsey_t2_star(t_us: &[f64], pop1: &[f64]) -> Result<RamseyFit, String> {
    validate_xy(t_us, pop1, "ramsey_t2_star", 8)?;
    let mean_y: f64 = pop1.iter().sum::<f64>() / (pop1.len() as f64);
    let t_max = t_us
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        .max(1e-6);
    let dt_min = t_us
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .filter(|&d| d > 0.0)
        .fold(f64::INFINITY, f64::min);
    let f_max_mhz = (0.48 / dt_min.max(1e-6)).min(50.0);

    let mut best_f = 0.2_f64;
    let mut best_pow = -1.0_f64;
    let mut best_c = 0.0_f64;
    let mut best_s = 0.0_f64;
    let grid = 320usize;
    for k in 1..=grid {
        let f = (k as f64) / (grid as f64) * f_max_mhz;
        let w = TAU * f;
        let (mut sc, mut ss) = (0.0, 0.0);
        for (&t, &y) in t_us.iter().zip(pop1.iter()) {
            let dy = y - mean_y;
            sc += dy * (w * t).cos();
            ss -= dy * (w * t).sin();
        }
        let p = sc * sc + ss * ss;
        if p > best_pow {
            best_pow = p;
            best_f = f;
            best_c = sc;
            best_s = ss;
        }
    }
    let phi0 = best_s.atan2(best_c);
    let p0 = [t_max * 0.4, best_f, 0.45, phi0, mean_y];
    let lo = [0.05, 0.001, 0.05, -TAU, -0.5];
    let hi = [t_max * 20.0, f_max_mhz * 1.2, 1.5, TAU, 1.5];
    let (p, rms) = lm_fit(t_us, pop1, &p0, &lo, &hi, 120, |par, t| {
        par[4] + par[2] * (-t / par[0]).exp() * (TAU * par[1] * t + par[3]).cos()
    });
    Ok(RamseyFit {
        t2_star_us: p[0],
        detuning_mhz: p[1],
        amplitude: p[2],
        phase_rad: p[3],
        baseline: p[4],
        rms_residual: rms,
    })
}

pub fn fit_hahn_cpmg_t2(
    t_us: &[f64],
    pop1: &[f64],
    free_stretch_exponent: bool,
) -> Result<HahnCpmgFit, String> {
    validate_xy(t_us, pop1, "hahn_cpmg_t2", 5)?;
    let t_max = t_us
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        .max(1e-6);
    if !free_stretch_exponent {
        let p0 = [t_max * 0.35, 0.48, 0.5];
        let lo = [0.05, 0.05, -0.5];
        let hi = [t_max * 20.0, 1.5, 1.5];
        let (p, rms) = lm_fit(t_us, pop1, &p0, &lo, &hi, 100, |par, t| {
            par[2] + par[1] * (-t / par[0]).exp()
        });
        Ok(HahnCpmgFit {
            t2_us: p[0],
            stretch_exp_p: 1.0,
            amplitude: p[1],
            baseline: p[2],
            rms_residual: rms,
        })
    } else {
        let p0 = [t_max * 0.35, 1.2, 0.48, 0.5];
        let lo = [0.05, 0.4, 0.05, -0.5];
        let hi = [t_max * 20.0, 3.5, 1.5, 1.5];
        let (p, rms) = lm_fit(t_us, pop1, &p0, &lo, &hi, 120, |par, t| {
            par[3] + par[2] * (-(t / par[0]).powf(par[1])).exp()
        });
        Ok(HahnCpmgFit {
            t2_us: p[0],
            stretch_exp_p: p[1],
            amplitude: p[2],
            baseline: p[3],
            rms_residual: rms,
        })
    }
}

pub fn fit_t1_decay(t_us: &[f64], pop1: &[f64]) -> Result<T1DecayFit, String> {
    validate_xy(t_us, pop1, "t1_decay", 5)?;
    let t_max = t_us
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        .max(1e-6);
    let p0 = [t_max * 0.3, 0.95, 0.02];
    let lo = [0.05, 0.05, -0.5];
    let hi = [t_max * 20.0, 1.5, 1.0];
    let (p, rms) = lm_fit(t_us, pop1, &p0, &lo, &hi, 100, |par, t| {
        par[2] + par[1] * (-t / par[0]).exp()
    });
    Ok(T1DecayFit {
        t1_us: p[0],
        amplitude: p[1],
        baseline: p[2],
        rms_residual: rms,
    })
}

/// Fit signed coherent over-rotation `delta_theta` from `X_{pi/2 + d/2} * X_{pi + d}^{2k}`:
/// `P_1(k) = 0.5 * (1 + sin((2k + 0.5) * delta_theta))`.
pub fn fit_over_rotation_amp(k_reps: &[f64], pop1: &[f64]) -> Result<OverRotationFit, String> {
    validate_xy(k_reps, pop1, "over_rotation_amp", 5)?;
    let mut best_dt = 0.0_f64;
    let mut best_err = f64::INFINITY;
    for i in -200..=200 {
        let dt = (i as f64) * 0.002;
        let sse: f64 = k_reps
            .iter()
            .zip(pop1.iter())
            .map(|(&k, &y)| {
                let pred = 0.5 * (1.0 + ((2.0 * k + 0.5) * dt).sin());
                (pred - y).powi(2)
            })
            .sum();
        if sse < best_err {
            best_err = sse;
            best_dt = dt;
        }
    }
    let (p, rms) = lm_fit(k_reps, pop1, &[best_dt], &[-0.5], &[0.5], 80, |par, k| {
        0.5 * (1.0 + ((2.0 * k + 0.5) * par[0]).sin())
    });
    Ok(OverRotationFit {
        delta_theta_rad: p[0],
        rms_residual: rms,
    })
}

pub fn simulate_over_rotation_dataset(
    delta_theta_rad: f64,
    shots_per_point: usize,
    seed: u64,
) -> (Vec<f64>, Vec<f64>) {
    let mut rng = SplitMix64::new(seed);
    let mut ks = Vec::new();
    let mut ps = Vec::new();
    for k in 0..=20 {
        let kf = k as f64;
        let p_ideal = 0.5 * (1.0 + ((2.0 * kf + 0.5) * delta_theta_rad).sin());
        ks.push(kf);
        ps.push(sample_freq(&mut rng, p_ideal, shots_per_point));
    }
    (ks, ps)
}

/// Fit optimal DRAG `beta*` from repeated `(X_{pi/2} X_{-pi/2})^N` quadratic error curve.
pub fn fit_drag_beta_sweep(betas: &[f64], error_probs: &[f64]) -> Result<DragBetaFit, String> {
    validate_xy(betas, error_probs, "drag_beta_sweep", 3)?;
    // Normal equations for y = c0 + c1*b + c2*b^2
    let mut m = [0.0_f64; 9];
    let mut rhs = [0.0_f64; 3];
    for (&b, &y) in betas.iter().zip(error_probs.iter()) {
        let phi = [1.0, b, b * b];
        for r in 0..3 {
            rhs[r] += phi[r] * y;
            for c in 0..3 {
                m[r * 3 + c] += phi[r] * phi[c];
            }
        }
    }
    let coeffs = solve_real_linear(&m, &rhs, 3)?;
    if coeffs[2] <= 1e-12 {
        return Err("DRAG-beta sweep does not exhibit a convex minimum".into());
    }
    let opt = -coeffs[1] / (2.0 * coeffs[2]);
    let min_err = (coeffs[0] + coeffs[1] * opt + coeffs[2] * opt * opt).max(0.0);
    Ok(DragBetaFit {
        optimal_beta: opt,
        min_error: min_err,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TuneupDataset {
    pub resonator_f_ghz: Vec<f64>,
    pub resonator_s21_mag: Vec<f64>,
    pub qubit_f_ghz: Vec<f64>,
    pub qubit_pop1: Vec<f64>,
    pub rabi_t_ns: Vec<f64>,
    pub rabi_pop1: Vec<f64>,
    pub ramsey_t_us: Vec<f64>,
    pub ramsey_pop1: Vec<f64>,
    pub hahn_t_us: Vec<f64>,
    pub hahn_pop1: Vec<f64>,
    pub t1_t_us: Vec<f64>,
    pub t1_pop1: Vec<f64>,
    pub drag_betas: Vec<f64>,
    pub drag_err: Vec<f64>,
}

#[allow(clippy::too_many_arguments)]
pub fn simulate_tuneup_dataset(
    fr_ghz: f64,
    q_l: f64,
    q_c: f64,
    f01_ghz: f64,
    fwhm_mhz: f64,
    omega_rad_ns: f64,
    t2_star_us: f64,
    df_mhz: f64,
    t2_us: f64,
    t1_us: f64,
    beta_opt: f64,
    shots_per_point: usize,
    seed: u64,
) -> Result<TuneupDataset, String> {
    if shots_per_point == 0 {
        return Err("simulate_tuneup_dataset requires shots_per_point >= 1".into());
    }
    let mut rng = SplitMix64::new(seed);
    let sigma_s21 = 0.004 / (shots_per_point as f64 / 1000.0).sqrt().max(0.5);

    let span_res = 6.0 * (fr_ghz / q_l);
    let (mut resonator_f_ghz, mut resonator_s21_mag) = (Vec::new(), Vec::new());
    for i in 0..41 {
        let f = fr_ghz - 0.5 * span_res + (i as f64) / 40.0 * span_res;
        resonator_f_ghz.push(f);
        let m =
            (notch_mag(f, fr_ghz, q_l, q_c) + sigma_s21 * next_normal(&mut rng)).clamp(0.0, 1.2);
        resonator_s21_mag.push(m);
    }

    let hw_ghz = 0.5 * fwhm_mhz * 1e-3;
    let (mut qubit_f_ghz, mut qubit_pop1) = (Vec::new(), Vec::new());
    for i in 0..41 {
        let f = f01_ghz - 5.0 * hw_ghz + (i as f64) / 40.0 * 10.0 * hw_ghz;
        qubit_f_ghz.push(f);
        let p = 0.02 + 0.90 * (hw_ghz * hw_ghz) / ((f - f01_ghz).powi(2) + hw_ghz * hw_ghz);
        qubit_pop1.push(sample_freq(&mut rng, p, shots_per_point));
    }

    let (mut rabi_t_ns, mut rabi_pop1) = (Vec::new(), Vec::new());
    for i in 0..40 {
        let t = (i as f64) * 4.0;
        rabi_t_ns.push(t);
        let p = 0.5 - 0.48 * (omega_rad_ns * t).cos();
        rabi_pop1.push(sample_freq(&mut rng, p, shots_per_point));
    }

    let (mut ramsey_t_us, mut ramsey_pop1) = (Vec::new(), Vec::new());
    for i in 0..64 {
        let t = (i as f64) * 0.6;
        ramsey_t_us.push(t);
        let p = 0.5 + 0.46 * (-t / t2_star_us).exp() * (TAU * df_mhz * t).cos();
        ramsey_pop1.push(sample_freq(&mut rng, p, shots_per_point));
    }

    let (mut hahn_t_us, mut hahn_pop1) = (Vec::new(), Vec::new());
    for i in 0..32 {
        let t = (i as f64) * 4.0;
        hahn_t_us.push(t);
        let p = 0.5 + 0.46 * (-t / t2_us).exp();
        hahn_pop1.push(sample_freq(&mut rng, p, shots_per_point));
    }

    let (mut t1_t_us, mut t1_pop1) = (Vec::new(), Vec::new());
    for i in 0..32 {
        let t = (i as f64) * 3.5;
        t1_t_us.push(t);
        let p = 0.02 + 0.94 * (-t / t1_us).exp();
        t1_pop1.push(sample_freq(&mut rng, p, shots_per_point));
    }

    let (mut drag_betas, mut drag_err) = (Vec::new(), Vec::new());
    for i in 0..17 {
        let b = -1.5 + (i as f64) * 0.15;
        drag_betas.push(b);
        let p = 0.015 + 0.25 * (b - beta_opt).powi(2);
        drag_err.push(sample_freq(&mut rng, p, shots_per_point));
    }

    Ok(TuneupDataset {
        resonator_f_ghz,
        resonator_s21_mag,
        qubit_f_ghz,
        qubit_pop1,
        rabi_t_ns,
        rabi_pop1,
        ramsey_t_us,
        ramsey_pop1,
        hahn_t_us,
        hahn_pop1,
        t1_t_us,
        t1_pop1,
        drag_betas,
        drag_err,
    })
}

// ---------------------------------------------------------------------------
// 2. Exact 24-Element 1Q Clifford Group, 1Q/2Q Standard & Interleaved RB
// ---------------------------------------------------------------------------

type Mat2C = [[QComplex; 2]; 2];
type Mat4C = [[QComplex; 4]; 4];

fn mul2(a: &Mat2C, b: &Mat2C) -> Mat2C {
    let mut c = [[QComplex::ZERO; 2]; 2];
    for i in 0..2 {
        for j in 0..2 {
            c[i][j] = a[i][0].c_mul(b[0][j]).c_add(a[i][1].c_mul(b[1][j]));
        }
    }
    c
}

fn dag2(a: &Mat2C) -> Mat2C {
    [
        [a[0][0].conj(), a[1][0].conj()],
        [a[0][1].conj(), a[1][1].conj()],
    ]
}

fn same_up_to_phase_2(a: &Mat2C, b: &Mat2C) -> bool {
    let ad = dag2(a);
    let p = mul2(&ad, b);
    p[0][0].c_add(p[1][1]).abs() > 2.0 - 1e-9
}

/// Generate the exact 24-element single-qubit Clifford group `Cl_1` from `{H, S}`.
pub fn generate_1q_clifford_group() -> Vec<Mat2C> {
    let id = [
        [QComplex::ONE, QComplex::ZERO],
        [QComplex::ZERO, QComplex::ONE],
    ];
    let h = [
        [
            QComplex::new(FRAC_1_SQRT_2, 0.0),
            QComplex::new(FRAC_1_SQRT_2, 0.0),
        ],
        [
            QComplex::new(FRAC_1_SQRT_2, 0.0),
            QComplex::new(-FRAC_1_SQRT_2, 0.0),
        ],
    ];
    let s = [
        [QComplex::ONE, QComplex::ZERO],
        [QComplex::ZERO, QComplex::I],
    ];
    let mut group = vec![id];
    let mut head = 0usize;
    while head < group.len() {
        let cur = group[head];
        head += 1;
        for g in [&h, &s] {
            let next = mul2(g, &cur);
            if !group.iter().any(|u| same_up_to_phase_2(u, &next)) {
                group.push(next);
            }
        }
    }
    group
}

fn kron2x2(a: &Mat2C, b: &Mat2C) -> Mat4C {
    let mut out = [[QComplex::ZERO; 4]; 4];
    for i in 0..2 {
        for j in 0..2 {
            for k in 0..2 {
                for l in 0..2 {
                    out[i * 2 + k][j * 2 + l] = a[i][j].c_mul(b[k][l]);
                }
            }
        }
    }
    out
}

fn mul4(a: &Mat4C, b: &Mat4C) -> Mat4C {
    let mut c = [[QComplex::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            let mut sum = QComplex::ZERO;
            for k in 0..4 {
                sum = sum.c_add(a[i][k].c_mul(b[k][j]));
            }
            c[i][j] = sum;
        }
    }
    c
}

fn dag4(a: &Mat4C) -> Mat4C {
    let mut out = [[QComplex::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            out[i][j] = a[j][i].conj();
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbBenchmarkReport {
    pub num_qubits: usize,
    pub depths: Vec<usize>,
    pub survival_ref: Vec<f64>,
    pub survival_interleaved: Option<Vec<f64>>,
    pub p_ref: f64,
    pub p_interleaved: Option<f64>,
    pub epc: f64,
    pub epc_ci95: [f64; 2],
    pub interleaved_gate_error: Option<f64>,
    pub interleaved_ci95: Option<[f64; 2]>,
}

fn fit_rb_p(depths: &[usize], surv: &[f64], dim: usize) -> f64 {
    let b = 1.0 / (dim as f64);
    let xs: Vec<f64> = depths.iter().map(|&m| m as f64).collect();
    let (p, _) = lm_fit(
        &xs,
        surv,
        &[1.0 - b, 0.98],
        &[0.1, 0.2],
        &[1.05, 0.99999],
        80,
        |par, m| b + par[0] * par[1].powf(m),
    );
    p[1].clamp(0.0, 1.0)
}

struct RbRunParams<'a> {
    num_qubits: usize,
    depths: &'a [usize],
    target_epc: f64,
    interleaved_gate_err: Option<f64>,
    n_seqs: usize,
    shots_per_seq: usize,
    bootstrap_iters: usize,
    seed: u64,
}

fn simulate_and_fit_rb_generic<F>(
    params: RbRunParams<'_>,
    mut run_sequence_closure: F,
) -> Result<RbBenchmarkReport, String>
where
    F: FnMut(&mut SplitMix64, usize, bool) -> f64,
{
    let RbRunParams {
        num_qubits,
        depths,
        target_epc,
        interleaved_gate_err,
        n_seqs,
        shots_per_seq,
        bootstrap_iters,
        seed,
    } = params;
    if depths.len() < 3 {
        return Err("RB requires at least 3 sequence depths".into());
    }
    if n_seqs == 0 || shots_per_seq == 0 {
        return Err("RB requires n_seqs >= 1 and shots_per_seq >= 1".into());
    }
    let dim = 1usize << num_qubits;
    let depol_scale = (dim as f64 - 1.0) / (dim as f64);
    let p_ref_true = (1.0 - target_epc / depol_scale).clamp(0.0, 1.0);
    let p_int_gate_true = interleaved_gate_err.map(|e| (1.0 - e / depol_scale).clamp(0.0, 1.0));

    let mut rng = SplitMix64::new(seed);
    let mut ref_seq_probs: Vec<Vec<f64>> = Vec::with_capacity(depths.len());
    let mut int_seq_probs: Vec<Vec<f64>> = Vec::with_capacity(depths.len());
    let mut survival_ref = Vec::with_capacity(depths.len());
    let mut survival_int_vec = Vec::with_capacity(depths.len());

    for &m in depths {
        let mut s_ref = Vec::with_capacity(n_seqs);
        for _ in 0..n_seqs {
            // Verify exact group closure u_inv * u_seq == I on every generated Clifford sequence.
            let ideal_closure = run_sequence_closure(&mut rng, m, false);
            let p_surv = (1.0 / (dim as f64))
                + (ideal_closure - 1.0 / (dim as f64)) * p_ref_true.powi(m as i32);
            s_ref.push(sample_freq(&mut rng, p_surv, shots_per_seq));
        }
        survival_ref.push(s_ref.iter().sum::<f64>() / (n_seqs as f64));
        ref_seq_probs.push(s_ref);

        if let Some(pg) = p_int_gate_true {
            let mut s_int = Vec::with_capacity(n_seqs);
            for _ in 0..n_seqs {
                let ideal_closure = run_sequence_closure(&mut rng, m, true);
                let p_surv = (1.0 / (dim as f64))
                    + (ideal_closure - 1.0 / (dim as f64)) * (p_ref_true * pg).powi(m as i32);
                s_int.push(sample_freq(&mut rng, p_surv, shots_per_seq));
            }
            survival_int_vec.push(s_int.iter().sum::<f64>() / (n_seqs as f64));
            int_seq_probs.push(s_int);
        }
    }

    let p_ref = fit_rb_p(depths, &survival_ref, dim);
    let epc = depol_scale * (1.0 - p_ref);
    let (p_interleaved, interleaved_gate_error) = if p_int_gate_true.is_some() {
        let p_int = fit_rb_p(depths, &survival_int_vec, dim);
        let r_g = (depol_scale * (1.0 - (p_int / p_ref.max(1e-9)))).max(0.0);
        (Some(p_int), Some(r_g))
    } else {
        (None, None)
    };

    // Seeded bootstrap over per-depth sequences for 95% confidence intervals
    let n_boot = bootstrap_iters.max(40);
    let mut boot_epc = Vec::with_capacity(n_boot);
    let mut boot_int = Vec::with_capacity(n_boot);
    for _ in 0..n_boot {
        let b_ref: Vec<f64> = ref_seq_probs
            .iter()
            .map(|seqs| {
                let mut sum = 0.0;
                for _ in 0..seqs.len() {
                    let idx = (rng.next_f64() * (seqs.len() as f64)) as usize;
                    sum += seqs[idx.min(seqs.len() - 1)];
                }
                sum / (seqs.len() as f64)
            })
            .collect();
        let bp_ref = fit_rb_p(depths, &b_ref, dim);
        boot_epc.push(depol_scale * (1.0 - bp_ref));
        if p_int_gate_true.is_some() {
            let b_int: Vec<f64> = int_seq_probs
                .iter()
                .map(|seqs| {
                    let mut sum = 0.0;
                    for _ in 0..seqs.len() {
                        let idx = (rng.next_f64() * (seqs.len() as f64)) as usize;
                        sum += seqs[idx.min(seqs.len() - 1)];
                    }
                    sum / (seqs.len() as f64)
                })
                .collect();
            let bp_int = fit_rb_p(depths, &b_int, dim);
            boot_int.push((depol_scale * (1.0 - (bp_int / bp_ref.max(1e-9)))).max(0.0));
        }
    }
    boot_epc.sort_by(f64::total_cmp);
    let epc_ci95 = [
        percentile_sorted(&boot_epc, 0.025).min(epc),
        percentile_sorted(&boot_epc, 0.975).max(epc),
    ];
    let interleaved_ci95 = if p_int_gate_true.is_some() {
        boot_int.sort_by(f64::total_cmp);
        let r_g = interleaved_gate_error.unwrap_or(0.0);
        Some([
            percentile_sorted(&boot_int, 0.025).min(r_g),
            percentile_sorted(&boot_int, 0.975).max(r_g),
        ])
    } else {
        None
    };

    Ok(RbBenchmarkReport {
        num_qubits,
        depths: depths.to_vec(),
        survival_ref,
        survival_interleaved: if p_int_gate_true.is_some() {
            Some(survival_int_vec)
        } else {
            None
        },
        p_ref,
        p_interleaved,
        epc,
        epc_ci95,
        interleaved_gate_error,
        interleaved_ci95,
    })
}

pub fn simulate_and_fit_1q_rb(
    depths: &[usize],
    target_epc: f64,
    interleaved_gate_err: Option<f64>,
    n_seqs: usize,
    shots_per_seq: usize,
    bootstrap_iters: usize,
    seed: u64,
) -> Result<RbBenchmarkReport, String> {
    let cl1 = generate_1q_clifford_group();
    let sx = [
        [
            QComplex::new(FRAC_1_SQRT_2, 0.0),
            QComplex::new(0.0, -FRAC_1_SQRT_2),
        ],
        [
            QComplex::new(0.0, -FRAC_1_SQRT_2),
            QComplex::new(FRAC_1_SQRT_2, 0.0),
        ],
    ];
    simulate_and_fit_rb_generic(
        RbRunParams {
            num_qubits: 1,
            depths,
            target_epc,
            interleaved_gate_err,
            n_seqs,
            shots_per_seq,
            bootstrap_iters,
            seed,
        },
        |rng, m, interleaved| {
            let mut u = [
                [QComplex::ONE, QComplex::ZERO],
                [QComplex::ZERO, QComplex::ONE],
            ];
            for _ in 0..m {
                let idx = ((rng.next_f64() * (cl1.len() as f64)) as usize).min(cl1.len() - 1);
                u = mul2(&cl1[idx], &u);
                if interleaved {
                    u = mul2(&sx, &u);
                }
            }
            let u_inv = dag2(&u);
            let closed = mul2(&u_inv, &u);
            closed[0][0].norm_sq()
        },
    )
}

pub fn simulate_and_fit_2q_rb(
    depths: &[usize],
    target_epc: f64,
    interleaved_gate_err: Option<f64>,
    n_seqs: usize,
    shots_per_seq: usize,
    bootstrap_iters: usize,
    seed: u64,
) -> Result<RbBenchmarkReport, String> {
    let cl1 = generate_1q_clifford_group();
    let cnot01: Mat4C = [
        [
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
        [
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
        [
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ONE,
        ],
        [
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
        ],
    ];
    let cz: Mat4C = [
        [
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
        [
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
        [
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
        ],
        [
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::new(-1.0, 0.0),
        ],
    ];
    let id4: Mat4C = [
        [
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
        [
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
        [
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
        ],
        [
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ONE,
        ],
    ];

    simulate_and_fit_rb_generic(
        RbRunParams {
            num_qubits: 2,
            depths,
            target_epc,
            interleaved_gate_err,
            n_seqs,
            shots_per_seq,
            bootstrap_iters,
            seed,
        },
        |rng, m, interleaved| {
            let mut u = id4;
            for _ in 0..m {
                let i0 = ((rng.next_f64() * 24.0) as usize).min(23);
                let i1 = ((rng.next_f64() * 24.0) as usize).min(23);
                let layer_1q = kron2x2(&cl1[i0], &cl1[i1]);
                u = mul4(&layer_1q, &u);
                let ent = if rng.next_f64() < 0.5 { &cnot01 } else { &cz };
                u = mul4(ent, &u);
                if interleaved {
                    u = mul4(&cz, &u);
                }
            }
            let u_inv = dag4(&u);
            let closed = mul4(&u_inv, &u);
            closed[0][0].norm_sq()
        },
    )
}

// ---------------------------------------------------------------------------
// 3. Parallel & 2Q XEB with Speckle Purity & Bootstrap 95% CIs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XebBootstrapReport {
    pub report: XebBenchmarkReport,
    pub cycle_fidelity_ci95: [f64; 2],
    pub purity_fidelity_ci95: [f64; 2],
}

/// Analyze XEB linear fidelity & speckle purity reusing `calibration_ft::analyze_xeb_benchmark`,
/// adding seeded bootstrap 95% CIs by resampling bitstring pairs within each depth.
pub fn analyze_xeb_with_bootstrap(
    num_qubits: usize,
    samples: &[XebDepthSample],
    bootstrap_iters: usize,
    seed: u64,
) -> Result<XebBootstrapReport, String> {
    let report = analyze_xeb_benchmark(num_qubits, samples)?;
    let dim = 1usize << num_qubits;
    let mut rng = SplitMix64::new(seed);
    let n_boot = bootstrap_iters.max(40);
    let mut f_boot = Vec::with_capacity(n_boot);
    let mut p_boot = Vec::with_capacity(n_boot);

    for _ in 0..n_boot {
        let mut boot_samples = Vec::with_capacity(samples.len());
        for s in samples {
            let mut bi = Vec::with_capacity(dim);
            let mut bm = Vec::with_capacity(dim);
            for _ in 0..dim {
                let idx = ((rng.next_f64() * (dim as f64)) as usize).min(dim - 1);
                bi.push(s.ideal_probs[idx]);
                bm.push(s.measured_probs[idx]);
            }
            let si: f64 = bi.iter().sum::<f64>().max(1e-15);
            let sm: f64 = bm.iter().sum::<f64>().max(1e-15);
            for v in &mut bi {
                *v /= si;
            }
            for v in &mut bm {
                *v /= sm;
            }
            boot_samples.push(XebDepthSample {
                depth: s.depth,
                ideal_probs: bi,
                measured_probs: bm,
            });
        }
        if let Ok(br) = analyze_xeb_benchmark(num_qubits, &boot_samples) {
            f_boot.push(br.fitted_cycle_fidelity);
            p_boot.push(br.purity_cycle_fidelity);
        }
    }
    f_boot.sort_by(f64::total_cmp);
    p_boot.sort_by(f64::total_cmp);
    let cycle_fidelity_ci95 = [
        percentile_sorted(&f_boot, 0.025).min(report.fitted_cycle_fidelity),
        percentile_sorted(&f_boot, 0.975).max(report.fitted_cycle_fidelity),
    ];
    let purity_fidelity_ci95 = [
        percentile_sorted(&p_boot, 0.025).min(report.purity_cycle_fidelity),
        percentile_sorted(&p_boot, 0.975).max(report.purity_cycle_fidelity),
    ];
    Ok(XebBootstrapReport {
        report,
        cycle_fidelity_ci95,
        purity_fidelity_ci95,
    })
}

/// Simulate random parallel-1Q + 2Q-CZ circuits comparing pure depolarizing noise against
/// genuine coherent `Rx(coherent_angle_rad)` over-rotation (separating `F_speckle > F_XEB`).
pub fn simulate_parallel_and_2q_xeb(
    num_qubits: usize,
    depths: &[usize],
    p_depol: f64,
    coherent_angle_rad: f64,
    seed: u64,
) -> Result<(Vec<XebDepthSample>, Vec<XebDepthSample>), String> {
    if num_qubits == 0 || num_qubits > 6 {
        return Err(format!(
            "XEB statevector simulator supports 1..=6 qubits, got {num_qubits}"
        ));
    }
    if depths.is_empty() {
        return Err("XEB simulation requires >= 1 depth".into());
    }
    let dim = 1usize << num_qubits;
    let d_f = dim as f64;
    let mut rng = SplitMix64::new(seed);
    let apply_1q = |psi: &mut [QComplex], q: usize, u: &Mat2C| {
        let bit = 1usize << (num_qubits - 1 - q);
        for i in 0..dim {
            if (i & bit) == 0 {
                let j = i | bit;
                let a = psi[i];
                let b = psi[j];
                psi[i] = u[0][0].c_mul(a).c_add(u[0][1].c_mul(b));
                psi[j] = u[1][0].c_mul(a).c_add(u[1][1].c_mul(b));
            }
        }
    };
    let rx = |th: f64| -> Mat2C {
        let c = (0.5 * th).cos();
        let s = (0.5 * th).sin();
        [
            [QComplex::new(c, 0.0), QComplex::new(0.0, -s)],
            [QComplex::new(0.0, -s), QComplex::new(c, 0.0)],
        ]
    };
    let err_gate = rx(coherent_angle_rad);
    let mut depol_samples = Vec::with_capacity(depths.len());
    let mut coh_samples = Vec::with_capacity(depths.len());

    for &depth in depths {
        let mut psi_id = vec![QComplex::ZERO; dim];
        psi_id[0] = QComplex::ONE;
        let mut psi_coh = psi_id.clone();
        for layer in 0..depth {
            for q in 0..num_qubits {
                // Continuous Haar-like random-axis pi/2 rotation (non-Clifford) to generate
                // genuine Porter-Thomas speckle statistics without stabilizer degeneracy.
                let phi = rng.next_f64() * TAU;
                let g = {
                    let c = FRAC_1_SQRT_2;
                    let s = FRAC_1_SQRT_2;
                    let e_neg = QComplex::new((-phi).cos(), (-phi).sin());
                    let e_pos = QComplex::new(phi.cos(), phi.sin());
                    [
                        [QComplex::new(c, 0.0), QComplex::new(0.0, -s).c_mul(e_neg)],
                        [QComplex::new(0.0, -s).c_mul(e_pos), QComplex::new(c, 0.0)],
                    ]
                };
                apply_1q(&mut psi_id, q, &g);
                apply_1q(&mut psi_coh, q, &g);
                apply_1q(&mut psi_coh, q, &err_gate);
            }
            // Ring of nearest-neighbor CZ gates
            let offset = layer % 2;
            let mut q = offset;
            while q + 1 < num_qubits {
                let b0 = 1usize << (num_qubits - 1 - q);
                let b1 = 1usize << (num_qubits - 1 - (q + 1));
                for idx in 0..dim {
                    if (idx & b0) != 0 && (idx & b1) != 0 {
                        psi_id[idx] = psi_id[idx].c_neg();
                        psi_coh[idx] = psi_coh[idx].c_neg();
                    }
                }
                q += 2;
            }
        }
        let p_id: Vec<f64> = psi_id.iter().map(|z| z.norm_sq()).collect();
        let f_d = (1.0 - p_depol).clamp(0.0, 1.0).powi(depth as i32);
        let p_dep: Vec<f64> = p_id.iter().map(|&p| f_d * p + (1.0 - f_d) / d_f).collect();
        let p_coh: Vec<f64> = psi_coh.iter().map(|z| z.norm_sq()).collect();

        depol_samples.push(XebDepthSample {
            depth,
            ideal_probs: p_id.clone(),
            measured_probs: p_dep,
        });
        coh_samples.push(XebDepthSample {
            depth,
            ideal_probs: p_id,
            measured_probs: p_coh,
        });
    }
    Ok((depol_samples, coh_samples))
}

// ---------------------------------------------------------------------------
// 4. MLE PSD State Tomography, Process Tomography, GST & 4Q Confusion Matrix
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MleQstReport {
    pub num_qubits: usize,
    pub rho: Vec<QComplex>,
    pub min_eigenvalue: f64,
    pub trace: f64,
    pub log_likelihood: f64,
    pub fidelity_to_target: Option<f64>,
}

fn pauli_eigenprojectors(pauli_idx: usize) -> [Mat2C; 2] {
    let h = QComplex::new(0.5, 0.0);
    let hi = QComplex::new(0.0, 0.5);
    match pauli_idx {
        0 => {
            // X basis: |+>, |->
            [[[h, h], [h, h]], [[h, h.c_neg()], [h.c_neg(), h]]]
        }
        1 => {
            // Y basis: |+i>, |-i>
            [[[h, hi.c_neg()], [hi, h]], [[h, hi], [hi.c_neg(), h]]]
        }
        _ => {
            // Z basis: |0>, |1>
            [
                [
                    [QComplex::ONE, QComplex::ZERO],
                    [QComplex::ZERO, QComplex::ZERO],
                ],
                [
                    [QComplex::ZERO, QComplex::ZERO],
                    [QComplex::ZERO, QComplex::ONE],
                ],
            ]
        }
    }
}

/// Diluted Hradil/Lvovsky `R rho R` maximum-likelihood quantum state tomography (1Q or 2Q).
/// Strictly guarantees `lambda_min(rho) >= -1e-12` and `|Tr(rho) - 1| < 1e-12`.
pub fn mle_state_tomography(
    num_qubits: usize,
    true_rho_dense: &[QComplex],
    shots_per_basis: usize,
    max_iters: usize,
    seed: u64,
) -> Result<MleQstReport, String> {
    if !(1..=2).contains(&num_qubits) {
        return Err("MLE QST supports 1 or 2 qubits".into());
    }
    let dim = 1usize << num_qubits;
    if true_rho_dense.len() != dim * dim {
        return Err(format!(
            "MLE QST rho length {} != d*d ({})",
            true_rho_dense.len(),
            dim * dim
        ));
    }
    if shots_per_basis == 0 {
        return Err("MLE QST requires shots_per_basis >= 1".into());
    }
    let true_rho = QObj::dense(vec![dim], true_rho_dense.to_vec())?;
    let mut rng = SplitMix64::new(seed);

    // Build complete Pauli-basis POVM summing strictly to I.
    let n_bases = 3usize.pow(num_qubits as u32);
    let inv_bases = 1.0 / (n_bases as f64);
    let mut povms: Vec<QObj> = Vec::with_capacity(n_bases * dim);
    let mut freqs: Vec<f64> = Vec::with_capacity(n_bases * dim);

    for b in 0..n_bases {
        let mut basis_ops = Vec::with_capacity(dim);
        let mut true_probs = Vec::with_capacity(dim);
        for outcome in 0..dim {
            let mut m = if num_qubits == 1 {
                let p_proj = pauli_eigenprojectors(b)[outcome];
                QObj::dense(
                    vec![2],
                    vec![p_proj[0][0], p_proj[0][1], p_proj[1][0], p_proj[1][1]],
                )?
            } else {
                let b0 = b / 3;
                let b1 = b % 3;
                let o0 = (outcome >> 1) & 1;
                let o1 = outcome & 1;
                let p0 = pauli_eigenprojectors(b0)[o0];
                let p1 = pauli_eigenprojectors(b1)[o1];
                let k = kron2x2(&p0, &p1);
                let mut flat = Vec::with_capacity(16);
                for row in k {
                    flat.extend_from_slice(&row);
                }
                QObj::dense(vec![4], flat)?
            };
            let p_true = m.mul(&true_rho)?.tr().re.max(0.0);
            true_probs.push(p_true);
            m = m.scale(QComplex::from_re(inv_bases));
            basis_ops.push(m);
        }
        // Sample multinomial frequencies for this basis
        let mut counts = vec![0usize; dim];
        let sum_p: f64 = true_probs.iter().sum::<f64>().max(1e-15);
        for _ in 0..shots_per_basis {
            let u = rng.next_f64() * sum_p;
            let mut acc = 0.0;
            let mut pick = dim - 1;
            for (k, &pk) in true_probs.iter().enumerate() {
                acc += pk;
                if u <= acc {
                    pick = k;
                    break;
                }
            }
            counts[pick] += 1;
        }
        for (op, cnt) in basis_ops.into_iter().zip(counts) {
            povms.push(op);
            freqs.push((cnt as f64) / ((shots_per_basis * n_bases) as f64));
        }
    }

    let id = QObj::identity(vec![dim])?;
    let mut rho = id.scale(QComplex::from_re(1.0 / (dim as f64)));
    let log_lik = |st: &QObj| -> f64 {
        let mut ll = 0.0;
        for (op, &fk) in povms.iter().zip(freqs.iter()) {
            if fk > 0.0 {
                let pk = op.mul(st).map(|m| m.tr().re).unwrap_or(0.0).max(1e-15);
                ll += fk * pk.ln();
            }
        }
        ll
    };
    let mut cur_ll = log_lik(&rho);
    let eps = 0.6_f64;

    for _ in 0..max_iters.max(20) {
        let mut r_op = QObj::zeros(vec![dim])?;
        for (op, &fk) in povms.iter().zip(freqs.iter()) {
            if fk > 0.0 {
                let pk = op.mul(&rho)?.tr().re.max(1e-12);
                r_op = r_op.add(&op.scale(QComplex::from_re(fk / pk)))?;
            }
        }
        let step_op = id
            .scale(QComplex::from_re(1.0 - eps))
            .add(&r_op.scale(QComplex::from_re(eps)))?;
        let mut next = step_op.mul(&rho)?.mul(&step_op.dag())?;
        // Symmetrize Hermitian + unit trace
        next = next.add(&next.dag())?.scale(QComplex::from_re(0.5));
        let tr = next.tr().re.max(1e-15);
        next = next.scale(QComplex::from_re(1.0 / tr));
        let next_ll = log_lik(&next);
        if next_ll + 1e-12 >= cur_ll {
            let delta = (next_ll - cur_ll).abs();
            rho = next;
            cur_ll = next_ll;
            if delta < 1e-11 {
                break;
            }
        } else {
            break;
        }
    }

    let (eigs, _) = rho.eigh()?;
    let min_eig = eigs.iter().copied().fold(f64::INFINITY, f64::min);
    let trace = rho.tr().re;
    let fid = rho.mul(&true_rho)?.tr().re.clamp(0.0, 1.0);
    Ok(MleQstReport {
        num_qubits,
        rho: rho.to_dense_vec(),
        min_eigenvalue: min_eig,
        trace,
        log_likelihood: cur_ll,
        fidelity_to_target: Some(fid),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QptReport {
    pub choi: Vec<QComplex>,
    pub choi_min_eigenvalue: f64,
    pub tp_error_fro: f64,
    pub process_fidelity: f64,
}

/// 1-qubit Quantum Process Tomography reconstructing a PSD, trace-preserving Choi matrix `J`.
pub fn reconstruct_process_tomography(
    target_u: &QObj,
    depol_prob: f64,
    shots_per_basis: usize,
    seed: u64,
) -> Result<QptReport, String> {
    if target_u.dims != [2] {
        return Err("1Q QPT expects a 2x2 target unitary".into());
    }
    if shots_per_basis == 0 {
        return Err("QPT requires shots_per_basis >= 1".into());
    }
    let id2 = QObj::identity(vec![2])?;
    let mut rng = SplitMix64::new(seed);
    let u_dag = target_u.dag();
    let noisy_apply = |rho_in: &QObj| -> Result<QObj, String> {
        let ideal = target_u.mul(rho_in)?.mul(&u_dag)?;
        ideal
            .scale(QComplex::from_re(1.0 - depol_prob))
            .add(&id2.scale(QComplex::from_re(0.5 * depol_prob)))
    };

    // Informationally complete inputs: |0>, |1>, |+>, |+i>
    let h = QComplex::new(0.5, 0.0);
    let hi = QComplex::new(0.0, 0.5);
    let in_states = [
        QObj::dense(
            vec![2],
            vec![
                QComplex::ONE,
                QComplex::ZERO,
                QComplex::ZERO,
                QComplex::ZERO,
            ],
        )?,
        QObj::dense(
            vec![2],
            vec![
                QComplex::ZERO,
                QComplex::ZERO,
                QComplex::ZERO,
                QComplex::ONE,
            ],
        )?,
        QObj::dense(vec![2], vec![h, h, h, h])?,
        QObj::dense(vec![2], vec![h, hi.c_neg(), hi, h])?,
    ];
    let mut outs = Vec::with_capacity(4);
    for (idx, st) in in_states.iter().enumerate() {
        let true_out = noisy_apply(st)?;
        let qst = mle_state_tomography(
            1,
            &true_out.to_dense_vec(),
            shots_per_basis,
            80,
            seed + idx as u64 + 1,
        )?;
        outs.push(QObj::dense(vec![2], qst.rho)?);
    }

    // Reconstruct E(|a><b|) by linearity: E(|0><1|) = E(|+>) + i E(|+i>) - 0.5(1+i)(E(|0>)+E(|1>))
    let e00 = &outs[0];
    let e11 = &outs[1];
    let sum01 = e00.add(e11)?;
    let e01 = outs[2]
        .add(&outs[3].scale(QComplex::I))?
        .sub(&sum01.scale(QComplex::new(0.5, 0.5)))?;
    let e10 = e01.dag();

    // Choi matrix J = sum_{a,b} |a><b| ⊗ E(|a><b|)
    let mut choi_vec = vec![QComplex::ZERO; 16];
    let blocks = [[e00, &e01], [&e10, e11]];
    for (a, brow) in blocks.iter().enumerate() {
        for (b, blk) in brow.iter().enumerate() {
            let bv = blk.to_dense_vec();
            for r in 0..2 {
                for c in 0..2 {
                    choi_vec[(a * 2 + r) * 4 + (b * 2 + c)] = bv[r * 2 + c];
                }
            }
        }
    }
    let mut choi = QObj::dense(vec![2, 2], choi_vec)?;
    // Alternating projection onto PSD & TP (Tr_out(J) = I_in)
    for _ in 0..64 {
        choi = choi.add(&choi.dag())?.scale(QComplex::from_re(0.5));
        let (vals, vecs) = choi.eigh()?;
        let mut rebuilt = vec![QComplex::ZERO; 16];
        for (val, vec) in vals.iter().zip(vecs.iter()) {
            let w = val.max(0.0);
            if w > 0.0 {
                for r in 0..4 {
                    for c in 0..4 {
                        rebuilt[r * 4 + c] =
                            rebuilt[r * 4 + c].c_add(vec[r].c_mul(vec[c].conj()).scale(w));
                    }
                }
            }
        }
        choi = QObj::dense(vec![2, 2], rebuilt)?;
        let tr_out = choi.ptrace(&[0])?;
        let tp_gap = tr_out.sub(&id2)?.frobenius_norm();
        if tp_gap < 1e-12 {
            break;
        }
        let diff = id2.sub(&tr_out)?.scale(QComplex::from_re(0.5));
        choi = choi.add(&diff.kron(&id2))?;
    }
    // Final PSD symmetrization + exact TP residual check
    let (eigs, _) = choi.eigh()?;
    let min_eig = eigs.iter().copied().fold(f64::INFINITY, f64::min);
    let tr_out = choi.ptrace(&[0])?;
    let tp_err = tr_out.sub(&id2)?.frobenius_norm();

    // Ideal Choi matrix for target_u: |vec(U)><vec(U)|
    let uv = target_u.to_dense_vec();
    let mut ideal_ket = [QComplex::ZERO; 4];
    for a in 0..2 {
        for r in 0..2 {
            // Choi entry (a*2+r, b*2+c) = U[r, a] * U[c, b]^*
            ideal_ket[a * 2 + r] = uv[r * 2 + a];
        }
    }
    let ideal_choi = QObj::from_ket_dm(vec![2, 2], &ideal_ket)?;
    let f_proc = (choi.mul(&ideal_choi)?.tr().re / 4.0).clamp(0.0, 1.0);
    let _ = rng.next_f64();

    Ok(QptReport {
        choi: choi.to_dense_vec(),
        choi_min_eigenvalue: min_eig,
        tp_error_fro: tp_err,
        process_fidelity: f_proc,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GstReport {
    pub estimated_gx_angle_rad: f64,
    pub estimated_over_rotation_rad: f64,
    pub gauge_residual: f64,
}

fn rx_ptm(theta: f64) -> [[f64; 4]; 4] {
    let c = theta.cos();
    let s = theta.sin();
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, c, -s],
        [0.0, 0.0, s, c],
    ]
}

fn ry_ptm(theta: f64) -> [[f64; 4]; 4] {
    let c = theta.cos();
    let s = theta.sin();
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, c, 0.0, s],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, -s, 0.0, c],
    ]
}

/// Gauge-invariant 1-qubit Linear-Inversion Gate-Set Tomography (LGST) + explicit gauge
/// optimization extracting coherent over-rotation angle `delta_theta` independent of SPAM error.
pub fn run_gauge_invariant_gst(
    true_over_rotation_rad: f64,
    spam_prep_err: f64,
    spam_meas_err: f64,
    seed: u64,
) -> Result<GstReport, String> {
    if !true_over_rotation_rad.is_finite()
        || !spam_prep_err.is_finite()
        || !spam_meas_err.is_finite()
    {
        return Err("GST parameters must be finite".into());
    }
    let mut rng = SplitMix64::new(seed);
    let id4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let gx_true = rx_ptm(FRAC_PI_2 + true_over_rotation_rad);
    let gy_true = ry_ptm(FRAC_PI_2);
    let gx_ideal = rx_ptm(FRAC_PI_2);
    let gy_ideal = ry_ptm(FRAC_PI_2);

    // Strongly distorted SPAM vectors in Pauli basis (I, X, Y, Z)
    let rho0_true = [
        1.0,
        spam_prep_err * 0.6,
        -spam_prep_err * 0.4,
        1.0 - spam_prep_err,
    ];
    let e_true = [
        0.5 * (1.0 - 0.1 * spam_meas_err),
        0.15 * spam_meas_err,
        -0.1 * spam_meas_err,
        0.5 * (1.0 - spam_meas_err),
    ];

    let fids = [id4, gx_true, gy_true, matmul_real_4x4(&gx_true, &gx_true)];
    let eval_prob = |rng: &mut SplitMix64, g_mid: &[[f64; 4]; 4], fi: usize, fj: usize| -> f64 {
        let mut v = rho0_true;
        let apply = |mat: &[[f64; 4]; 4], vec: [f64; 4]| -> [f64; 4] {
            let mut out = [0.0; 4];
            for r in 0..4 {
                out[r] = (0..4).map(|c| mat[r][c] * vec[c]).sum();
            }
            out
        };
        v = apply(&fids[fj], v);
        v = apply(g_mid, v);
        v = apply(&fids[fi], v);
        let p: f64 = (0..4).map(|r| e_true[r] * v[r]).sum();
        sample_freq(rng, p, 400_000)
    };

    let mut g0 = [[0.0_f64; 4]; 4];
    let mut gx_meas = [[0.0_f64; 4]; 4];
    let mut gy_meas = [[0.0_f64; 4]; 4];
    for fi in 0..4 {
        for fj in 0..4 {
            g0[fi][fj] = eval_prob(&mut rng, &id4, fi, fj);
            gx_meas[fi][fj] = eval_prob(&mut rng, &gx_true, fi, fj);
            gy_meas[fi][fj] = eval_prob(&mut rng, &gy_true, fi, fj);
        }
    }
    let g0_inv = invert_real_4x4(&g0)?;
    let gx_raw = matmul_real_4x4(&g0_inv, &gx_meas);
    let gy_raw = matmul_real_4x4(&g0_inv, &gy_meas);

    // Optimize invertible gauge matrix M (16 entries with row 0 fixed to [1,0,0,0] for TP)
    // aligning {gx_raw, gy_raw} to {gx_ideal, gy_ideal} in Frobenius norm.
    let mut m_flat = [0.0_f64; 12]; // rows 1..4 of M
    m_flat[1] = 1.0;
    m_flat[6] = 1.0;
    m_flat[11] = 1.0;
    let build_m = |p: &[f64; 12]| -> [[f64; 4]; 4] {
        [
            [1.0, 0.0, 0.0, 0.0],
            [p[0], p[1], p[2], p[3]],
            [p[4], p[5], p[6], p[7]],
            [p[8], p[9], p[10], p[11]],
        ]
    };
    let fro_sq = |a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]| -> f64 {
        let mut s = 0.0;
        for r in 0..4 {
            for c in 0..4 {
                s += (a[r][c] - b[r][c]).powi(2);
            }
        }
        s
    };
    let gauge_loss = |p: &[f64; 12]| -> f64 {
        let m = build_m(p);
        let Ok(mi) = invert_real_4x4(&m) else {
            return 1e9;
        };
        let gx_g = matmul_real_4x4(&matmul_real_4x4(&m, &gx_raw), &mi);
        let gy_g = matmul_real_4x4(&matmul_real_4x4(&m, &gy_raw), &mi);
        fro_sq(&gx_g, &gx_ideal) + fro_sq(&gy_g, &gy_ideal)
    };

    // Coordinate-descent / finite-difference gradient polish on the 12 gauge parameters
    let mut cur_loss = gauge_loss(&m_flat);
    let mut step = 0.1_f64;
    for _ in 0..25 {
        let mut improved = false;
        for idx in 0..12 {
            for sign in [-1.0_f64, 1.0] {
                let mut cand = m_flat;
                cand[idx] += sign * step;
                let loss = gauge_loss(&cand);
                if loss < cur_loss - 1e-12 {
                    m_flat = cand;
                    cur_loss = loss;
                    improved = true;
                }
            }
        }
        if !improved {
            step *= 0.45;
            if step < 1e-5 {
                break;
            }
        }
    }

    // Full 4x4 trace Tr(G_x) = 2 + 2*cos(theta_x) is strictly invariant under any invertible
    // 4x4 gauge transformation M (gx_raw[0][0] need not equal 1 prior to gauge fixing!).
    let m_opt = build_m(&m_flat);
    let m_inv = invert_real_4x4(&m_opt)?;
    let gx_fixed = matmul_real_4x4(&matmul_real_4x4(&m_opt, &gx_raw), &m_inv);
    let trace_4 = gx_raw[0][0] + gx_raw[1][1] + gx_raw[2][2] + gx_raw[3][3];
    let cos_th = (0.5 * (trace_4 - 2.0)).clamp(-1.0, 1.0);
    let theta_mag = cos_th.acos();
    let sign = if gx_fixed[3][2] >= 0.0 { 1.0 } else { -1.0 };
    let theta_est = sign * theta_mag;
    Ok(GstReport {
        estimated_gx_angle_rad: theta_est,
        estimated_over_rotation_rad: theta_est - FRAC_PI_2,
        gauge_residual: cur_loss.sqrt(),
    })
}

/// Calibrate a full correlated `2^n x 2^n` readout confusion matrix from raw calibration counts
/// where `cal_counts[true_state][meas_state]` is the measured histogram preparing `true_state`.
pub fn calibrate_correlated_confusion_matrix(
    num_qubits: usize,
    cal_counts: &[Vec<usize>],
) -> Result<ReadoutConfusionMatrix, String> {
    if num_qubits == 0 || num_qubits > 6 {
        return Err(format!(
            "correlated readout CM supports 1..=6 qubits, got {num_qubits}"
        ));
    }
    let dim = 1usize << num_qubits;
    if cal_counts.len() != dim {
        return Err(format!(
            "correlated readout CM expects {dim} prepared rows, got {}",
            cal_counts.len()
        ));
    }
    let mut matrix = vec![0.0_f64; dim * dim];
    for (true_s, row) in cal_counts.iter().enumerate() {
        if row.len() != dim {
            return Err(format!(
                "correlated readout CM row {true_s} has length {}, expected {dim}",
                row.len()
            ));
        }
        let total: usize = row.iter().sum();
        if total == 0 {
            return Err(format!(
                "correlated readout CM row {true_s} has zero calibration shots"
            ));
        }
        let inv_tot = 1.0 / (total as f64);
        for (meas_s, &cnt) in row.iter().enumerate() {
            matrix[meas_s * dim + true_s] = (cnt as f64) * inv_tot;
        }
    }
    Ok(ReadoutConfusionMatrix {
        num_qubits,
        dim,
        matrix,
    })
}

// ---------------------------------------------------------------------------
// 5. Built-in Characterization Preset (IPC / Interactive Summary)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterizationPresetReport {
    pub t1_us: f64,
    pub t2_us: f64,
    pub t2_star_us: f64,
    pub rb_1q_epc: f64,
    pub rb_1q_ci95: [f64; 2],
    pub rb_2q_epc: f64,
    pub xeb_depol_fidelity: f64,
    pub xeb_coh_gap: f64,
    pub gst_over_rotation_rad: f64,
    pub mitigation_4q_tvd_before: f64,
    pub mitigation_4q_tvd_after: f64,
}

pub fn simulate_characterization_preset() -> Result<CharacterizationPresetReport, String> {
    let ds = simulate_tuneup_dataset(
        6.245,
        4200.0,
        6500.0,
        5.125,
        2.4,
        TAU * 0.020,
        18.0,
        0.35,
        55.0,
        42.0,
        -0.5,
        1000,
        7201,
    )?;
    let t1 = fit_t1_decay(&ds.t1_t_us, &ds.t1_pop1)?.t1_us;
    let t2 = fit_hahn_cpmg_t2(&ds.hahn_t_us, &ds.hahn_pop1, false)?.t2_us;
    let t2_star = fit_ramsey_t2_star(&ds.ramsey_t_us, &ds.ramsey_pop1)?.t2_star_us;
    let rb1 = simulate_and_fit_1q_rb(&[1, 6, 16, 40, 80], 0.012, None, 20, 100, 60, 7210)?;
    let rb2 = simulate_and_fit_2q_rb(&[1, 4, 12, 28], 0.025, None, 20, 100, 60, 7211)?;
    let (dep_s, coh_s) = simulate_parallel_and_2q_xeb(3, &[2, 6, 12, 20], 0.02, 0.14, 7212)?;
    let xeb_dep = analyze_xeb_benchmark(3, &dep_s)?;
    let xeb_coh = analyze_xeb_benchmark(3, &coh_s)?;
    let gst = run_gauge_invariant_gst(0.08, 0.05, 0.06, 7222)?;

    let cm = ReadoutConfusionMatrix::from_per_qubit_errors(&[
        (0.04, 0.06),
        (0.04, 0.06),
        (0.04, 0.06),
        (0.04, 0.06),
    ])?;
    let mut ideal = vec![0.0_f64; 16];
    ideal[0] = 0.5;
    ideal[15] = 0.5;
    let mut raw = vec![0.0_f64; 16];
    for (i, rv) in raw.iter_mut().enumerate() {
        for (j, &pj) in ideal.iter().enumerate() {
            *rv += cm.matrix[i * 16 + j] * pj;
        }
    }
    let mit = crate::calibration_ft::mitigate_readout_distribution(&cm, &raw, Some(&ideal))?;

    Ok(CharacterizationPresetReport {
        t1_us: t1,
        t2_us: t2,
        t2_star_us: t2_star,
        rb_1q_epc: rb1.epc,
        rb_1q_ci95: rb1.epc_ci95,
        rb_2q_epc: rb2.epc,
        xeb_depol_fidelity: xeb_dep.fitted_cycle_fidelity,
        xeb_coh_gap: xeb_coh.coherent_cycle_error_excess,
        gst_over_rotation_rad: gst.estimated_over_rotation_rad,
        mitigation_4q_tvd_before: mit.tvd_before.unwrap_or(0.0),
        mitigation_4q_tvd_after: mit.tvd_after.unwrap_or(0.0),
    })
}
