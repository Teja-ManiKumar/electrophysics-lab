//! TODO V3-068 — 1/f Flux Noise, TLS Defect Fluctuators & Stochastic Master Equations (SME).
//!
//! Implements:
//! - Logarithmic-decade Random Telegraph Noise (RTN) bank + discrete TLS fluctuators
//!   reproducing exact `1/f` Gaussian Ramsey free induction decay `exp(-(t/T_φ)^2)` and
//!   Hahn echo refocusing extension (`T_echo > T_ramsey`).
//! - Positivity-preserving **Rouchon** Kraus SME (homodyne & heterodyne continuous measurement)
//!   guaranteeing `Tr(ρ_c) = 1` and `ρ_c ⪰ 0` on 100% of shots & timesteps.
//! - Strong-order-1.0 **Ito-Taylor (Milstein)** SDE solver for validation & cross-check.
//!
//! Deterministic across native and `wasm32` via `SplitMix64`, `#![forbid(unsafe_code)]`.

use crate::open_system::{mesolve_adaptive, AdaptiveOdeConfig, RkSolver};
use crate::qobj::{QComplex, QObj};
use crate::trajectory_sim::SplitMix64;
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

// ---------------------------------------------------------------------------
// 1/f Flux Noise RTN Bank & Discrete TLS Fluctuators
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TlsDefect {
    pub coupling_rad_s: f64,
    pub switching_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneOverFEchoReport {
    pub times: Vec<f64>,
    pub ramsey_coherence: Vec<f64>,
    pub echo_coherence: Vec<f64>,
    pub ramsey_log_slope: f64,
    pub ramsey_gaussian_r2: f64,
    pub t_phi_ramsey: f64,
    pub ramsey_at_t_phi: f64,
    pub echo_at_t_phi: f64,
}

/// Simulate Ramsey free induction decay vs Hahn echo (`π`-pulse at `t/2`) under a `1/f`
/// flux-noise ensemble of log-spaced Random Telegraph Noise (RTN) switchers + discrete TLS defects.
#[allow(clippy::too_many_arguments)]
pub fn simulate_1f_ramsey_and_hahn_echo(
    n_fluctuators: usize,
    gamma_min: f64,
    gamma_max: f64,
    v_coupling: f64,
    tls_defects: &[TlsDefect],
    t_end: f64,
    n_steps: usize,
    n_shots: usize,
    seed: u64,
) -> Result<OneOverFEchoReport, String> {
    if n_fluctuators == 0
        || gamma_min <= 0.0
        || gamma_max <= gamma_min
        || v_coupling < 0.0
        || t_end <= 0.0
        || n_steps < 4
        || n_shots == 0
    {
        return Err("Invalid 1/f RTN simulation parameters".into());
    }
    let dt = t_end / (n_steps as f64);
    let mut rates = Vec::with_capacity(n_fluctuators + tls_defects.len());
    let mut amps = Vec::with_capacity(n_fluctuators + tls_defects.len());
    let log_span = (gamma_max / gamma_min).ln();
    for k in 0..n_fluctuators {
        let frac = if n_fluctuators == 1 {
            0.5
        } else {
            k as f64 / (n_fluctuators - 1) as f64
        };
        rates.push(gamma_min * (frac * log_span).exp());
        amps.push(v_coupling);
    }
    for tls in tls_defects {
        if tls.switching_rate < 0.0 || !tls.coupling_rad_s.is_finite() {
            return Err("Invalid TLS defect parameter".into());
        }
        rates.push(tls.switching_rate);
        amps.push(tls.coupling_rad_s);
    }
    let p_flip: Vec<f64> = rates
        .iter()
        .map(|&g| 0.5 * (1.0 - (-2.0 * g * dt).exp()))
        .collect();
    let n_total = rates.len();
    let mut rng = SplitMix64::new(seed);

    let mut ramsey_cos_sum = vec![0.0_f64; n_steps + 1];
    let mut echo_cos_sum = vec![0.0_f64; n_steps + 1];
    let mut dw_hist = vec![0.0_f64; n_steps];
    let mut states = vec![1.0_f64; n_total];

    for _shot in 0..n_shots {
        for s in &mut states {
            *s = if rng.next_f64() < 0.5 { 1.0 } else { -1.0 };
        }
        let mut phi_r = 0.0_f64;
        for step in 0..n_steps {
            let mut dw = 0.0_f64;
            for f in 0..n_total {
                dw += amps[f] * states[f];
                if rng.next_f64() < p_flip[f] {
                    states[f] = -states[f];
                }
            }
            dw_hist[step] = dw;
            phi_r += dw * dt;
            ramsey_cos_sum[step + 1] += phi_r.cos();
        }
        // Hahn echo evaluated at every even step (exact π-pulse at t/2 = step/2).
        for step in (2..=n_steps).step_by(2) {
            let half = step / 2;
            let mut phi_e = 0.0_f64;
            for &dw in &dw_hist[..half] {
                phi_e += dw * dt;
            }
            for &dw in &dw_hist[half..step] {
                phi_e -= dw * dt;
            }
            echo_cos_sum[step] += phi_e.cos();
        }
    }

    let inv_n = 1.0 / (n_shots as f64);
    let times: Vec<f64> = (0..=n_steps).map(|i| i as f64 * dt).collect();
    let mut ramsey_coherence = vec![1.0_f64; n_steps + 1];
    let mut echo_coherence = vec![1.0_f64; n_steps + 1];
    for i in 1..=n_steps {
        ramsey_coherence[i] = ramsey_cos_sum[i] * inv_n;
    }
    for i in (2..=n_steps).step_by(2) {
        echo_coherence[i] = echo_cos_sum[i] * inv_n;
        if i >= 2 {
            echo_coherence[i - 1] = 0.5 * (echo_coherence[i - 2] + echo_coherence[i]);
        }
    }
    if n_steps % 2 == 1 {
        echo_coherence[n_steps] = echo_coherence[n_steps - 1];
    }

    // Fit ln(-ln C_ramsey) = slope * ln(t) + intercept over 0.15 < C < 0.90.
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for i in 1..=n_steps {
        let c = ramsey_coherence[i];
        if c > 0.15 && c < 0.90 {
            xs.push(times[i].ln());
            ys.push((-c.ln()).ln());
        }
    }
    let ramsey_log_slope = if xs.len() >= 2 {
        let mx = xs.iter().sum::<f64>() / xs.len() as f64;
        let my = ys.iter().sum::<f64>() / ys.len() as f64;
        let num: f64 = xs.iter().zip(&ys).map(|(x, y)| (x - mx) * (y - my)).sum();
        let den: f64 = xs.iter().map(|x| (x - mx) * (x - mx)).sum();
        if den > 1e-18 {
            num / den
        } else {
            0.0
        }
    } else {
        0.0
    };

    // Fit exact Gaussian exp(-(t/T_phi)^2) via linear regression on -ln C vs t^2.
    let (mut t2_sum, mut y_t2_sum) = (0.0_f64, 0.0_f64);
    for i in 1..=n_steps {
        let c = ramsey_coherence[i];
        if c > 0.10 && c < 0.98 {
            let t2 = times[i] * times[i];
            t2_sum += t2 * t2;
            y_t2_sum += t2 * (-c.ln());
        }
    }
    let alpha_g = if t2_sum > 1e-30 {
        (y_t2_sum / t2_sum).max(1e-12)
    } else {
        1.0
    };
    let t_phi_ramsey = 1.0 / alpha_g.sqrt();

    let mean_c = ramsey_coherence.iter().sum::<f64>() / ramsey_coherence.len() as f64;
    let ss_tot: f64 = ramsey_coherence.iter().map(|c| (c - mean_c).powi(2)).sum();
    let ss_res: f64 = times
        .iter()
        .zip(&ramsey_coherence)
        .map(|(&t, &c)| (c - (-(t / t_phi_ramsey).powi(2)).exp()).powi(2))
        .sum();
    let ramsey_gaussian_r2 = if ss_tot > 1e-18 {
        1.0 - ss_res / ss_tot
    } else {
        0.0
    };

    // Interpolate coherence at T_phi (clamped to simulation window).
    let t_probe = t_phi_ramsey.min(t_end);
    let idx_p = ((t_probe / dt).round() as usize).min(n_steps);
    let ramsey_at_t_phi = ramsey_coherence[idx_p];
    let echo_at_t_phi = echo_coherence[idx_p];

    Ok(OneOverFEchoReport {
        times,
        ramsey_coherence,
        echo_coherence,
        ramsey_log_slope,
        ramsey_gaussian_r2,
        t_phi_ramsey,
        ramsey_at_t_phi,
        echo_at_t_phi,
    })
}

// ---------------------------------------------------------------------------
// Positivity-Preserving Rouchon Kraus SME & Strong-Order-1.0 Ito-Taylor SDE
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementKind {
    Homodyne,
    Heterodyne,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmeReport {
    pub times: Vec<f64>,
    pub n_trajectories: usize,
    pub eta: f64,
    pub ensemble_error_vs_lindblad: f64,
    pub max_trace_err: f64,
    pub min_eigenvalue: f64,
    pub sample_record_i: Vec<f64>,
    pub sample_record_q: Option<Vec<f64>>,
    pub final_mean_z: f64,
    pub lindblad_final_z: f64,
}

fn next_gaussian(rng: &mut SplitMix64) -> f64 {
    let u1 = rng.next_f64().clamp(1e-15, 1.0);
    let u2 = rng.next_f64();
    (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
}

/// Positivity-preserving Rouchon Kraus stochastic master equation (homodyne or heterodyne).
/// Guarantees `Tr(ρ_c) = 1` and `ρ_c ⪰ 0` identically on every trajectory & timestep.
#[allow(clippy::too_many_arguments)]
pub fn simulate_rouchon_sme(
    h_sys: &QObj,
    l_op: &QObj,
    eta: f64,
    rho0: &QObj,
    t_end: f64,
    n_steps: usize,
    n_trajectories: usize,
    kind: MeasurementKind,
    seed: u64,
) -> Result<SmeReport, String> {
    if !eta.is_finite() || !(0.0..=1.0).contains(&eta) {
        return Err(format!(
            "SME measurement efficiency eta={eta} must be in [0, 1]"
        ));
    }
    if !h_sys.is_hermitian(1e-9 * (1.0 + h_sys.frobenius_norm()))
        || l_op.dims != h_sys.dims
        || rho0.dims != h_sys.dims
    {
        return Err("SME invalid Hamiltonian/operator/rho0 dimensions".into());
    }
    if !t_end.is_finite() || t_end <= 0.0 || n_steps == 0 || n_trajectories == 0 {
        return Err("SME requires t_end>0, n_steps>=1, n_trajectories>=1".into());
    }

    let d = h_sys.dim;
    let d2 = d * d;
    let dt = t_end / (n_steps as f64);
    let sqrt_dt = dt.sqrt();
    let times: Vec<f64> = (0..=n_steps).map(|i| i as f64 * dt).collect();

    // Unconditional Lindblad reference (exact adaptive solver).
    let lind = mesolve_adaptive(
        |_| h_sys.clone(),
        &[(1.0, l_op.clone())],
        rho0,
        &times,
        &AdaptiveOdeConfig {
            solver: RkSolver::Tsit5,
            rtol: 1e-9,
            atol: 1e-11,
            ..AdaptiveOdeConfig::default()
        },
    )?;

    let hd = h_sys.to_dense_vec();
    let ld = l_op.to_dense_vec();
    let ldl = l_op.dag().mul(l_op)?.to_dense_vec();
    let l_sq = l_op.mul(l_op)?.to_dense_vec();
    let l_plus_ldag: Vec<QComplex> = (0..d2)
        .map(|i| {
            let r = i / d;
            let c = i % d;
            ld[i].c_add(ld[c * d + r].conj())
        })
        .collect();
    let l_minus_ldag: Vec<QComplex> = (0..d2)
        .map(|i| {
            let r = i / d;
            let c = i % d;
            // For L_2 = -i L / sqrt(2), L_2 + L_2^dag = (-i L + i L^dag) / sqrt(2)
            ld[i]
                .c_sub(ld[c * d + r].conj())
                .c_mul(QComplex::new(0.0, -1.0))
        })
        .collect();

    // Base drift matrix: I - (i H + 0.5 L^dag L) dt.
    let mut drift_base = vec![QComplex::ZERO; d2];
    for r in 0..d {
        for c in 0..d {
            let i = r * d + c;
            let eye = if r == c {
                QComplex::ONE
            } else {
                QComplex::ZERO
            };
            let i_h = QComplex::new(-hd[i].im, hd[i].re);
            drift_base[i] = eye.c_sub(i_h.c_add(ldl[i].scale(0.5)).scale(dt));
        }
    }
    let sqrt_eta = eta.sqrt();
    let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;

    let mut mean_states = vec![vec![QComplex::ZERO; d2]; n_steps + 1];
    let rho0_d = rho0.to_dense_vec();
    let mut max_trace_err = 0.0_f64;
    let mut min_eigenvalue = f64::INFINITY;
    let mut sample_record_i = Vec::with_capacity(n_steps);
    let mut sample_record_q =
        (kind == MeasurementKind::Heterodyne).then(|| Vec::with_capacity(n_steps));
    let mut rng = SplitMix64::new(seed);

    let mut m_mat = vec![QComplex::ZERO; d2];
    let mut k_rho = vec![QComplex::ZERO; d2];
    let mut rho_next = vec![QComplex::ZERO; d2];
    let mut unmon = vec![QComplex::ZERO; d2];

    for traj in 0..n_trajectories {
        let mut rho = rho0_d.clone();
        for i in 0..d2 {
            mean_states[0][i] = mean_states[0][i].c_add(rho[i]);
        }
        for step in 0..n_steps {
            match kind {
                MeasurementKind::Homodyne => {
                    let exp_x = tr_prod(&l_plus_ldag, &rho, d).re;
                    let dw = next_gaussian(&mut rng) * sqrt_dt;
                    let dy = sqrt_eta * exp_x * dt + dw;
                    if traj == 0 {
                        sample_record_i.push(dy);
                    }
                    let c1 = sqrt_eta * dy;
                    let c2 = 0.5 * eta * (dy * dy - dt);
                    for i in 0..d2 {
                        m_mat[i] = drift_base[i]
                            .c_add(ld[i].scale(c1))
                            .c_add(l_sq[i].scale(c2));
                    }
                }
                MeasurementKind::Heterodyne => {
                    let exp_i = tr_prod(&l_plus_ldag, &rho, d).re * inv_sqrt2;
                    let exp_q = tr_prod(&l_minus_ldag, &rho, d).re * inv_sqrt2;
                    let dw1 = next_gaussian(&mut rng) * sqrt_dt;
                    let dw2 = next_gaussian(&mut rng) * sqrt_dt;
                    let di = sqrt_eta * exp_i * dt + dw1;
                    let dq = sqrt_eta * exp_q * dt + dw2;
                    if traj == 0 {
                        sample_record_i.push(di);
                        if let Some(ref mut sq) = sample_record_q {
                            sq.push(dq);
                        }
                    }
                    // Combined complex measurement increment: sqrt(eta/2) * (dI - i dQ) * L
                    let c1 = QComplex::new(di, -dq).scale(sqrt_eta * inv_sqrt2);
                    for i in 0..d2 {
                        m_mat[i] = drift_base[i].c_add(ld[i].c_mul(c1));
                    }
                }
            }

            // Rouchon Kraus sandwich: M rho M^dag + (1 - eta) L rho L^dag dt
            kraus_sandwich(&m_mat, &rho, d, &mut k_rho, &mut rho_next);
            if eta < 1.0 {
                kraus_sandwich(&ld, &rho, d, &mut k_rho, &mut unmon);
                let w_un = (1.0 - eta) * dt;
                for i in 0..d2 {
                    rho_next[i] = rho_next[i].c_add(unmon[i].scale(w_un));
                }
            }
            let tr: f64 = (0..d).map(|i| rho_next[i * d + i].re).sum();
            if !tr.is_finite() || tr <= 0.0 {
                return Err(format!(
                    "Rouchon SME non-positive trace {tr} at step {step}"
                ));
            }
            let inv_tr = 1.0 / tr;
            for v in &mut rho_next {
                *v = v.scale(inv_tr);
            }
            rho.copy_from_slice(&rho_next);

            let tr_err = ((0..d).map(|i| rho[i * d + i].re).sum::<f64>() - 1.0).abs();
            max_trace_err = max_trace_err.max(tr_err);
            let lmin = min_eig_hermitian(&rho, d);
            min_eigenvalue = min_eigenvalue.min(lmin);

            for i in 0..d2 {
                mean_states[step + 1][i] = mean_states[step + 1][i].c_add(rho[i]);
            }
        }
    }

    let inv_nt = 1.0 / (n_trajectories as f64);
    let mut err_sum = 0.0_f64;
    for s in 0..=n_steps {
        for v in &mut mean_states[s] {
            *v = v.scale(inv_nt);
        }
        let ref_d = lind.states[s].to_dense_vec();
        let diff_f: f64 = mean_states[s]
            .iter()
            .zip(&ref_d)
            .map(|(a, b)| a.c_sub(*b).norm_sq())
            .sum::<f64>()
            .sqrt();
        err_sum += diff_f;
    }
    let ensemble_error_vs_lindblad = err_sum / ((n_steps + 1) as f64);
    let final_mean_z = if d == 2 {
        mean_states[n_steps][0].re - mean_states[n_steps][3].re
    } else {
        mean_states[n_steps][0].re
    };
    let lind_last = lind.states[n_steps].to_dense_vec();
    let lindblad_final_z = if d == 2 {
        lind_last[0].re - lind_last[3].re
    } else {
        lind_last[0].re
    };

    Ok(SmeReport {
        times,
        n_trajectories,
        eta,
        ensemble_error_vs_lindblad,
        max_trace_err,
        min_eigenvalue,
        sample_record_i,
        sample_record_q,
        final_mean_z,
        lindblad_final_z,
    })
}

/// Strong-order-1.0 Ito-Taylor (Milstein) homodyne SME solver for cross-checking Rouchon Kraus.
#[allow(clippy::too_many_arguments)]
pub fn simulate_ito_taylor_sme(
    h_sys: &QObj,
    l_op: &QObj,
    eta: f64,
    rho0: &QObj,
    t_end: f64,
    n_steps: usize,
    n_trajectories: usize,
    seed: u64,
) -> Result<SmeReport, String> {
    if !eta.is_finite() || !(0.0..=1.0).contains(&eta) {
        return Err(format!(
            "Ito-Taylor SME efficiency eta={eta} must be in [0, 1]"
        ));
    }
    if !h_sys.is_hermitian(1e-9 * (1.0 + h_sys.frobenius_norm()))
        || l_op.dims != h_sys.dims
        || rho0.dims != h_sys.dims
    {
        return Err("Ito-Taylor SME invalid dims".into());
    }
    if !t_end.is_finite() || t_end <= 0.0 || n_steps == 0 || n_trajectories == 0 {
        return Err("Ito-Taylor SME invalid time/steps/trajectories".into());
    }

    let d = h_sys.dim;
    let d2 = d * d;
    let dt = t_end / (n_steps as f64);
    let sqrt_dt = dt.sqrt();
    let sqrt_eta = eta.sqrt();
    let times: Vec<f64> = (0..=n_steps).map(|i| i as f64 * dt).collect();
    let lind = mesolve_adaptive(
        |_| h_sys.clone(),
        &[(1.0, l_op.clone())],
        rho0,
        &times,
        &AdaptiveOdeConfig {
            solver: RkSolver::Tsit5,
            rtol: 1e-9,
            atol: 1e-11,
            ..AdaptiveOdeConfig::default()
        },
    )?;

    let hd = h_sys.to_dense_vec();
    let ld = l_op.to_dense_vec();
    let ld_dag = l_op.dag().to_dense_vec();
    let ldl = l_op.dag().mul(l_op)?.to_dense_vec();
    let l_plus_ldag: Vec<QComplex> = (0..d2).map(|i| ld[i].c_add(ld_dag[i])).collect();

    let h_super = |r: &[QComplex], out: &mut [QComplex]| {
        let ex = tr_prod(&l_plus_ldag, r, d).re;
        for row in 0..d {
            for col in 0..d {
                let mut s = QComplex::ZERO;
                for k in 0..d {
                    s = s
                        .c_add(ld[row * d + k].c_mul(r[k * d + col]))
                        .c_add(r[row * d + k].c_mul(ld_dag[k * d + col]));
                }
                out[row * d + col] = s.c_sub(r[row * d + col].scale(ex));
            }
        }
    };

    let mut mean_states = vec![vec![QComplex::ZERO; d2]; n_steps + 1];
    let rho0_d = rho0.to_dense_vec();
    let mut rng = SplitMix64::new(seed);
    let mut max_trace_err = 0.0_f64;
    let mut min_eigenvalue = f64::INFINITY;
    let mut sample_record_i = Vec::with_capacity(n_steps);
    let mut drho = vec![QComplex::ZERO; d2];
    let mut hr = vec![QComplex::ZERO; d2];
    let mut hhr = vec![QComplex::ZERO; d2];

    for traj in 0..n_trajectories {
        let mut rho = rho0_d.clone();
        for i in 0..d2 {
            mean_states[0][i] = mean_states[0][i].c_add(rho[i]);
        }
        for _step in 0..n_steps {
            let ex = tr_prod(&l_plus_ldag, &rho, d).re;
            let dw = next_gaussian(&mut rng) * sqrt_dt;
            if traj == 0 {
                sample_record_i.push(sqrt_eta * ex * dt + dw);
            }
            // Drift L(rho) dt
            eval_drift(&hd, &ld, &ld_dag, &ldl, &rho, d, &mut drho);
            // Diffusion H[L](rho)
            h_super(&rho, &mut hr);
            // Milstein term: exact directional derivative D_H(rho)[H(rho)]
            let ex_hr = tr_prod(&l_plus_ldag, &hr, d).re;
            for row in 0..d {
                for col in 0..d {
                    let mut s = QComplex::ZERO;
                    for k in 0..d {
                        s = s
                            .c_add(ld[row * d + k].c_mul(hr[k * d + col]))
                            .c_add(hr[row * d + k].c_mul(ld_dag[k * d + col]));
                    }
                    hhr[row * d + col] = s
                        .c_sub(hr[row * d + col].scale(ex))
                        .c_sub(rho[row * d + col].scale(ex_hr));
                }
            }
            let mil = 0.5 * eta * (dw * dw - dt);
            for i in 0..d2 {
                rho[i] = rho[i]
                    .c_add(drho[i].scale(dt))
                    .c_add(hr[i].scale(sqrt_eta * dw))
                    .c_add(hhr[i].scale(mil));
            }
            let tr_err = ((0..d).map(|i| rho[i * d + i].re).sum::<f64>() - 1.0).abs();
            max_trace_err = max_trace_err.max(tr_err);
            min_eigenvalue = min_eigenvalue.min(min_eig_hermitian(&rho, d));
            for i in 0..d2 {
                mean_states[_step + 1][i] = mean_states[_step + 1][i].c_add(rho[i]);
            }
        }
    }

    let inv_nt = 1.0 / (n_trajectories as f64);
    let mut err_sum = 0.0_f64;
    for s in 0..=n_steps {
        for v in &mut mean_states[s] {
            *v = v.scale(inv_nt);
        }
        let ref_d = lind.states[s].to_dense_vec();
        let diff_f: f64 = mean_states[s]
            .iter()
            .zip(&ref_d)
            .map(|(a, b)| a.c_sub(*b).norm_sq())
            .sum::<f64>()
            .sqrt();
        err_sum += diff_f;
    }
    let final_mean_z = if d == 2 {
        mean_states[n_steps][0].re - mean_states[n_steps][3].re
    } else {
        mean_states[n_steps][0].re
    };
    let lind_last = lind.states[n_steps].to_dense_vec();
    let lindblad_final_z = if d == 2 {
        lind_last[0].re - lind_last[3].re
    } else {
        lind_last[0].re
    };

    Ok(SmeReport {
        times,
        n_trajectories,
        eta,
        ensemble_error_vs_lindblad: err_sum / ((n_steps + 1) as f64),
        max_trace_err,
        min_eigenvalue,
        sample_record_i,
        sample_record_q: None,
        final_mean_z,
        lindblad_final_z,
    })
}

// ---------------------------------------------------------------------------
// Internal Matrix Helpers
// ---------------------------------------------------------------------------

fn tr_prod(a: &[QComplex], b: &[QComplex], d: usize) -> QComplex {
    let mut s = QComplex::ZERO;
    for r in 0..d {
        for c in 0..d {
            s = s.c_add(a[r * d + c].c_mul(b[c * d + r]));
        }
    }
    s
}

fn kraus_sandwich(
    k_mat: &[QComplex],
    rho: &[QComplex],
    d: usize,
    tmp: &mut [QComplex],
    out: &mut [QComplex],
) {
    for r in 0..d {
        for c in 0..d {
            let mut s = QComplex::ZERO;
            for m in 0..d {
                s = s.c_add(k_mat[r * d + m].c_mul(rho[m * d + c]));
            }
            tmp[r * d + c] = s;
        }
    }
    for r in 0..d {
        for c in 0..d {
            let mut s = QComplex::ZERO;
            for m in 0..d {
                s = s.c_add(tmp[r * d + m].c_mul(k_mat[c * d + m].conj()));
            }
            out[r * d + c] = s;
        }
    }
}

fn eval_drift(
    h: &[QComplex],
    l: &[QComplex],
    l_dag: &[QComplex],
    ldl: &[QComplex],
    rho: &[QComplex],
    d: usize,
    out: &mut [QComplex],
) {
    let mut lrho = vec![QComplex::ZERO; d * d];
    for r in 0..d {
        for c in 0..d {
            let mut s = QComplex::ZERO;
            for k in 0..d {
                s = s.c_add(l[r * d + k].c_mul(rho[k * d + c]));
            }
            lrho[r * d + c] = s;
        }
    }
    for r in 0..d {
        for c in 0..d {
            let mut comm = QComplex::ZERO;
            let mut jump = QComplex::ZERO;
            let mut anti = QComplex::ZERO;
            for k in 0..d {
                comm = comm
                    .c_add(h[r * d + k].c_mul(rho[k * d + c]))
                    .c_sub(rho[r * d + k].c_mul(h[k * d + c]));
                jump = jump.c_add(lrho[r * d + k].c_mul(l_dag[k * d + c]));
                anti = anti
                    .c_add(ldl[r * d + k].c_mul(rho[k * d + c]))
                    .c_add(rho[r * d + k].c_mul(ldl[k * d + c]));
            }
            out[r * d + c] = QComplex::new(comm.im, -comm.re)
                .c_add(jump)
                .c_sub(anti.scale(0.5));
        }
    }
}

fn min_eig_hermitian(rho: &[QComplex], d: usize) -> f64 {
    if d == 2 {
        let a = rho[0].re;
        let b = rho[3].re;
        let off = rho[1].norm_sq();
        let tr = 0.5 * (a + b);
        let rad = (0.25 * (a - b) * (a - b) + off).sqrt();
        return tr - rad;
    }
    QObj::dense(vec![d], rho.to_vec())
        .and_then(|q| q.eigh())
        .map(|(ev, _)| ev[0])
        .unwrap_or(f64::NAN)
}
