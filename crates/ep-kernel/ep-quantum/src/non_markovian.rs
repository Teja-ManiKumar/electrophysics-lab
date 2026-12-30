//! TODO V3-068 — Non-Markovian & Strong-Drive Open-System Bath Physics:
//! - Bloch-Redfield master equation (secular & non-secular) for arbitrary bath PSDs `S(ω)`.
//! - Floquet-Markov strong periodic-drive master equation (exact unitary modes/quasienergies
//!   via commuting Hermitian decomposition + micromotion FFT sideband rates).
//! - Bosonic HEOM (Drude-Lorentz + Matsubara multi-index ADO hierarchy with Ishizaki-Tanimura
//!   terminator).
//! - Fermionic HEOM (exact Jin-Zheng-Yan Grassmann hierarchy up to tier 2 with Pauli exclusion
//!   for a single-level quantum dot coupled to a Lorentzian lead, cross-checked against exact
//!   Landauer-Keldysh occupation).
//!
//! Zero external dependencies, wasm32-compatible, `#![forbid(unsafe_code)]`.

use crate::open_system::{fft_radix2, integrate_ode_complex, AdaptiveOdeConfig, RkSolver};
use crate::qobj::{QComplex, QObj};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};

// ---------------------------------------------------------------------------
// Bath Power Spectral Densities S(omega) with Detailed Balance
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BathSpectralDensity {
    Ohmic {
        alpha: f64,
        omega_c: f64,
        /// Temperature in energy units (`k_B T / ħ`; `0.0` for zero temperature).
        temp_k: f64,
    },
    DrudeLorentz {
        lambda: f64,
        gamma: f64,
        temp_k: f64,
    },
    OneOverF {
        a_flux: f64,
        omega_ir: f64,
        omega_uv: f64,
    },
    LorentzianTls {
        g_tls: f64,
        omega_tls: f64,
        gamma_tls: f64,
        temp_k: f64,
    },
    CustomSamples(Vec<(f64, f64)>),
}

impl BathSpectralDensity {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Ohmic {
                alpha,
                omega_c,
                temp_k,
            } => {
                if !alpha.is_finite()
                    || *alpha < 0.0
                    || !omega_c.is_finite()
                    || *omega_c <= 0.0
                    || !temp_k.is_finite()
                    || *temp_k < 0.0
                {
                    return Err("Ohmic bath requires alpha>=0, omega_c>0, temp_k>=0".into());
                }
            }
            Self::DrudeLorentz {
                lambda,
                gamma,
                temp_k,
            } => {
                if !lambda.is_finite()
                    || *lambda < 0.0
                    || !gamma.is_finite()
                    || *gamma <= 0.0
                    || !temp_k.is_finite()
                    || *temp_k < 0.0
                {
                    return Err("DrudeLorentz bath requires lambda>=0, gamma>0, temp_k>=0".into());
                }
            }
            Self::OneOverF {
                a_flux,
                omega_ir,
                omega_uv,
            } => {
                if !a_flux.is_finite()
                    || *a_flux < 0.0
                    || !omega_ir.is_finite()
                    || *omega_ir <= 0.0
                    || !omega_uv.is_finite()
                    || *omega_uv <= *omega_ir
                {
                    return Err("OneOverF bath requires a_flux>=0, 0<omega_ir<omega_uv".into());
                }
            }
            Self::LorentzianTls {
                g_tls,
                omega_tls,
                gamma_tls,
                temp_k,
            } => {
                if !g_tls.is_finite()
                    || *g_tls < 0.0
                    || !omega_tls.is_finite()
                    || *omega_tls <= 0.0
                    || !gamma_tls.is_finite()
                    || *gamma_tls <= 0.0
                    || !temp_k.is_finite()
                    || *temp_k < 0.0
                {
                    return Err(
                        "LorentzianTls requires g_tls>=0, omega_tls>0, gamma_tls>0, temp_k>=0"
                            .into(),
                    );
                }
            }
            Self::CustomSamples(pts) => {
                if pts.is_empty() {
                    return Err("CustomSamples cannot be empty".into());
                }
                for &(w, s) in pts {
                    if !w.is_finite() || !s.is_finite() || s < 0.0 {
                        return Err("CustomSamples requires finite w and S(w)>=0".into());
                    }
                }
            }
        }
        Ok(())
    }

    /// Evaluate two-sided quantum noise PSD `S(ω) = ∫_{-∞}^{∞} C(t) e^{iωt} dt`.
    /// Satisfies exact KMS detailed balance `S(-ω) = exp(-ω / temp_k) S(ω)`.
    pub fn eval_psd(&self, omega: f64) -> f64 {
        match self {
            Self::Ohmic {
                alpha,
                omega_c,
                temp_k,
            } => {
                let j_fn = |w: f64| alpha * w * (-w / omega_c).exp();
                bose_psd(omega, *temp_k, j_fn, 2.0 * alpha * temp_k)
            }
            Self::DrudeLorentz {
                lambda,
                gamma,
                temp_k,
            } => {
                let j_fn = |w: f64| 2.0 * lambda * gamma * w / (w * w + gamma * gamma);
                bose_psd(omega, *temp_k, j_fn, 4.0 * lambda * temp_k / gamma)
            }
            Self::OneOverF {
                a_flux,
                omega_ir,
                omega_uv,
            } => {
                let aw = omega.abs();
                if aw > *omega_uv {
                    0.0
                } else {
                    a_flux / aw.max(*omega_ir)
                }
            }
            Self::LorentzianTls {
                g_tls,
                omega_tls,
                gamma_tls,
                temp_k,
            } => {
                let hw = 0.5 * gamma_tls;
                let j_fn = |w: f64| {
                    let dp = w - omega_tls;
                    let dm = w + omega_tls;
                    g_tls * g_tls * (hw / (dp * dp + hw * hw) - hw / (dm * dm + hw * hw)).max(0.0)
                };
                let slope0 = {
                    let d = omega_tls * omega_tls + hw * hw;
                    g_tls * g_tls * 4.0 * hw * omega_tls / (d * d)
                };
                bose_psd(omega, *temp_k, j_fn, 2.0 * slope0 * temp_k)
            }
            Self::CustomSamples(pts) => {
                if omega <= pts[0].0 {
                    return pts[0].1;
                }
                if omega >= pts[pts.len() - 1].0 {
                    return pts[pts.len() - 1].1;
                }
                let idx = pts.partition_point(|&(w, _)| w < omega);
                let (w0, s0) = pts[idx - 1];
                let (w1, s1) = pts[idx];
                let t = (omega - w0) / (w1 - w0).max(1e-30);
                s0 + t * (s1 - s0)
            }
        }
    }
}

fn bose_psd(omega: f64, temp_k: f64, j_pos: impl Fn(f64) -> f64, zero_limit: f64) -> f64 {
    if omega.abs() < 1e-12 {
        return zero_limit;
    }
    if temp_k <= 1e-15 {
        return if omega > 0.0 { 2.0 * j_pos(omega) } else { 0.0 };
    }
    let aw = omega.abs();
    let x = aw / temp_k;
    let n_b = if x > 200.0 {
        0.0
    } else {
        1.0 / (x.exp() - 1.0)
    };
    if omega > 0.0 {
        2.0 * j_pos(aw) * (n_b + 1.0)
    } else {
        2.0 * j_pos(aw) * n_b
    }
}

// ---------------------------------------------------------------------------
// Bloch-Redfield Master Equation (Secular & Non-Secular)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct BathTrajectory {
    pub times: Vec<f64>,
    pub states: Vec<QObj>,
    pub max_trace_err: f64,
    pub max_herm_err: f64,
    pub min_eigenvalue: f64,
}

/// Evolve a density matrix under the Bloch-Redfield master equation in the system eigenbasis.
/// When `secular = true`, retains only energy-difference-conserving terms (`|w_ab - w_cd| <= tol`),
/// guaranteeing exact CPTP GKSL positivity.
pub fn bloch_redfield_evolve(
    h_sys: &QObj,
    couplings: &[(QObj, BathSpectralDensity)],
    rho0: &QObj,
    t_eval: &[f64],
    secular: bool,
    secular_tol: f64,
) -> Result<BathTrajectory, String> {
    if !h_sys.is_hermitian(1e-9 * (1.0 + h_sys.frobenius_norm())) {
        return Err("Bloch-Redfield requires Hermitian H_sys".into());
    }
    if rho0.dims != h_sys.dims {
        return Err("Bloch-Redfield rho0 dims mismatch".into());
    }
    for (op, bath) in couplings {
        if op.dims != h_sys.dims {
            return Err("Bloch-Redfield coupling operator dims mismatch".into());
        }
        bath.validate()?;
    }

    let d = h_sys.dim;
    let d2 = d * d;
    let (evals, evecs) = h_sys.eigh()?;
    let mut v_mat = vec![QComplex::ZERO; d2];
    for (col, ev) in evecs.iter().enumerate() {
        for (row, &val) in ev.iter().enumerate() {
            v_mat[row * d + col] = val;
        }
    }
    let v_obj = QObj::dense(h_sys.dims.clone(), v_mat)?;
    let v_dag = v_obj.dag();

    // Transform coupling operators into eigenbasis: A_eig = V^dag A V.
    let mut a_eigs: Vec<(Vec<QComplex>, &BathSpectralDensity)> =
        Vec::with_capacity(couplings.len());
    for (op, bath) in couplings {
        let ae = v_dag.mul(op)?.mul(&v_obj)?.to_dense_vec();
        a_eigs.push((ae, bath));
    }

    // Build Liouvillian superoperator R_{ab, cd} in eigenbasis.
    let mut r_mat = vec![QComplex::ZERO; d2 * d2];
    for a in 0..d {
        for b in 0..d {
            let ab = a * d + b;
            let w_ab = evals[a] - evals[b];
            // Unitary part -i (E_a - E_b) rho_{ab}
            r_mat[ab * d2 + ab] = QComplex::new(0.0, -w_ab);

            for c in 0..d {
                for dd in 0..d {
                    let w_cd = evals[c] - evals[dd];
                    if secular && (w_ab - w_cd).abs() > secular_tol {
                        continue;
                    }
                    let cd = c * d + dd;
                    let mut val = QComplex::ZERO;
                    for (ae, bath) in &a_eigs {
                        // + A_{ac} A_{db} (Gamma(w_{ca}) + Gamma*(w_{db}))
                        let g_ca = 0.5 * bath.eval_psd(evals[c] - evals[a]);
                        let g_db = 0.5 * bath.eval_psd(evals[dd] - evals[b]);
                        val = val.c_add(ae[a * d + c].c_mul(ae[dd * d + b]).scale(g_ca + g_db));
                        // - delta_{bd} sum_e A_{ae} A_{ec} Gamma(w_{ce})
                        if b == dd {
                            let mut sum_c = QComplex::ZERO;
                            for (e, &e_val) in evals.iter().enumerate() {
                                let g = 0.5 * bath.eval_psd(evals[c] - e_val);
                                sum_c = sum_c.c_add(ae[a * d + e].c_mul(ae[e * d + c]).scale(g));
                            }
                            val = val.c_sub(sum_c);
                        }
                        // - delta_{ac} sum_e A_{de} A_{eb} Gamma*(w_{de})
                        if a == c {
                            let mut sum_c = QComplex::ZERO;
                            for (e, &e_val) in evals.iter().enumerate() {
                                let g = 0.5 * bath.eval_psd(evals[dd] - e_val);
                                sum_c = sum_c.c_add(ae[dd * d + e].c_mul(ae[e * d + b]).scale(g));
                            }
                            val = val.c_sub(sum_c);
                        }
                    }
                    r_mat[ab * d2 + cd] = r_mat[ab * d2 + cd].c_add(val);
                }
            }
        }
    }

    let rho0_eig = v_dag.mul(rho0)?.mul(&v_obj)?.to_dense_vec();
    let cfg = AdaptiveOdeConfig {
        solver: RkSolver::Tsit5,
        rtol: 1e-9,
        atol: 1e-11,
        ..AdaptiveOdeConfig::default()
    };
    let sol = integrate_ode_complex(
        |_t, y, out| {
            for r in 0..d2 {
                let mut s = QComplex::ZERO;
                for c in 0..d2 {
                    s = s.c_add(r_mat[r * d2 + c].c_mul(y[c]));
                }
                out[r] = s;
            }
            Ok(())
        },
        &rho0_eig,
        t_eval,
        &cfg,
    )?;

    let mut states = Vec::with_capacity(sol.states.len());
    let mut max_trace_err = 0.0_f64;
    let mut max_herm_err = 0.0_f64;
    let mut min_eigenvalue = f64::INFINITY;
    for sv in sol.states {
        let rho_eig = QObj::dense(h_sys.dims.clone(), sv)?;
        let rho_lab = v_obj.mul(&rho_eig)?.mul(&v_dag)?;
        max_trace_err = max_trace_err.max((rho_lab.tr().re - 1.0).abs().hypot(rho_lab.tr().im));
        max_herm_err = max_herm_err.max(rho_lab.hermiticity_error());
        if let Ok((evs, _)) = rho_lab.eigh() {
            min_eigenvalue = min_eigenvalue.min(evs[0]);
        }
        states.push(rho_lab);
    }

    Ok(BathTrajectory {
        times: sol.times,
        states,
        max_trace_err,
        max_herm_err,
        min_eigenvalue,
    })
}

// ---------------------------------------------------------------------------
// Floquet Modes & Floquet-Markov Master Equation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct FloquetModes {
    pub period: f64,
    pub propagator_t: QObj,
    pub quasienergies: Vec<f64>,
    pub modes_t0: Vec<Vec<QComplex>>,
}

/// Compute exact one-period propagator `U(T, 0)`, Floquet modes `|Φ_a(0)⟩`, and quasienergies `ε_a`
/// in `[-π/T, π/T]` using commuting Hermitian decomposition `(U+U†)/2` and `(U-U†)/(2i)`.
pub fn compute_floquet_modes(
    h_fn: impl Fn(f64) -> QObj,
    dim: usize,
    period: f64,
    n_check_samples: usize,
) -> Result<FloquetModes, String> {
    if dim == 0 || !period.is_finite() || period <= 0.0 {
        return Err("compute_floquet_modes requires dim>=1 and finite period>0".into());
    }
    let cfg = AdaptiveOdeConfig {
        solver: RkSolver::Vern7,
        rtol: 1e-12,
        atol: 1e-14,
        ..AdaptiveOdeConfig::default()
    };
    let mut u_data = vec![QComplex::ZERO; dim * dim];
    let _ = n_check_samples;
    for col in 0..dim {
        let mut e_col = vec![QComplex::ZERO; dim];
        e_col[col] = QComplex::ONE;
        let sol = integrate_ode_complex(
            |t, psi, out| {
                let h = h_fn(t);
                let hp = h.mat_vec(psi)?;
                for (o, &v) in out.iter_mut().zip(&hp) {
                    *o = QComplex::new(v.im, -v.re);
                }
                Ok(())
            },
            &e_col,
            &[0.0, period],
            &cfg,
        )?;
        let final_col = &sol.states[1];
        for row in 0..dim {
            u_data[row * dim + col] = final_col[row];
        }
    }
    let u_obj = QObj::dense(vec![dim], u_data)?;
    let (evals_u, modes_t0) = unitary_eigh(&u_obj)?;
    let quasienergies: Vec<f64> = evals_u
        .iter()
        .map(|lam| -lam.im.atan2(lam.re) / period)
        .collect();
    Ok(FloquetModes {
        period,
        propagator_t: u_obj,
        quasienergies,
        modes_t0,
    })
}

/// Exact eigendecomposition of a unitary matrix `U` via commuting Hermitian pair `(U+U†)/2` and
/// `(U-U†)/(2i)` (handles conjugate pairs `cos(θ) = cos(-θ)` cleanly inside degenerate blocks).
fn unitary_eigh(u: &QObj) -> Result<(Vec<QComplex>, Vec<Vec<QComplex>>), String> {
    let d = u.dim;
    let ud = u.dag();
    let hc = u.add(&ud)?.scale(QComplex::from_re(0.5));
    let hs = u.sub(&ud)?.scale(QComplex::new(0.0, -0.5));
    let (c_vals, c_vecs) = hc.eigh()?;

    // Group degenerate eigenvalues of H_c and resolve each subspace via H_s.
    let mut final_vecs = Vec::with_capacity(d);
    let mut i = 0usize;
    while i < d {
        let mut j = i + 1;
        while j < d && (c_vals[j] - c_vals[i]).abs() < 1e-7 {
            j += 1;
        }
        if j - i == 1 {
            final_vecs.push(c_vecs[i].clone());
        } else {
            let m = j - i;
            let mut hs_sub = vec![QComplex::ZERO; m * m];
            let mut hs_cols = Vec::with_capacity(m);
            for cv in c_vecs.iter().take(j).skip(i) {
                hs_cols.push(hs.mat_vec(cv)?);
            }
            for r in 0..m {
                for c in 0..m {
                    hs_sub[r * m + c] = cvec_inner(&c_vecs[i + r], &hs_cols[c]);
                }
            }
            let (_, sub_evecs) = QObj::dense(vec![m], hs_sub)?.eigh()?;
            for sv in sub_evecs {
                let mut vec_full = vec![QComplex::ZERO; d];
                for (local, &coeff) in sv.iter().enumerate() {
                    for (idx, &bv) in c_vecs[i + local].iter().enumerate() {
                        vec_full[idx] = vec_full[idx].c_add(bv.c_mul(coeff));
                    }
                }
                final_vecs.push(vec_full);
            }
        }
        i = j;
    }

    let mut evals = Vec::with_capacity(d);
    for v in &final_vecs {
        let uv = u.mat_vec(v)?;
        evals.push(cvec_inner(v, &uv));
    }
    Ok((evals, final_vecs))
}

#[derive(Debug, Clone, PartialEq)]
pub struct FloquetMarkovResult {
    pub quasienergies: Vec<f64>,
    pub times: Vec<f64>,
    pub populations: Vec<Vec<f64>>,
    pub steady_state_populations: Vec<f64>,
    pub transition_rates: Vec<Vec<f64>>,
    pub nonzero_sideband_rates: usize,
}

/// Secular Floquet-Markov rate-equation evolution for periodic `H(t + T) = H(t)` coupled to bath.
pub fn floquet_markov_evolve(
    h_fn: impl Fn(f64) -> QObj,
    coupling_op: &QObj,
    bath: &BathSpectralDensity,
    period: f64,
    initial_pops: &[f64],
    t_eval: &[f64],
) -> Result<FloquetMarkovResult, String> {
    bath.validate()?;
    let d = coupling_op.dim;
    if initial_pops.len() != d || t_eval.is_empty() {
        return Err("Floquet-Markov dimension/t_eval mismatch".into());
    }
    let floq = compute_floquet_modes(&h_fn, d, period, 64)?;
    let n_fft = 64usize;
    let dt_s = period / (n_fft as f64);
    let ts: Vec<f64> = (0..n_fft).map(|k| k as f64 * dt_s).collect();
    let omega_d = TAU / period;

    // Sample periodic micromotion |phi_a(t_m)> = exp(+i eps_a t_m) U(t_m, 0) |Phi_a(0)>.
    let ode_cfg = AdaptiveOdeConfig {
        solver: RkSolver::Tsit5,
        rtol: 1e-10,
        atol: 1e-12,
        ..AdaptiveOdeConfig::default()
    };
    let mut phi_samples: Vec<Vec<Vec<QComplex>>> = vec![vec![Vec::new(); n_fft]; d];
    for a in 0..d {
        let sol = integrate_ode_complex(
            |t, psi, out| {
                let hp = h_fn(t).mat_vec(psi)?;
                for (o, &v) in out.iter_mut().zip(&hp) {
                    *o = QComplex::new(v.im, -v.re);
                }
                Ok(())
            },
            &floq.modes_t0[a],
            &ts,
            &ode_cfg,
        )?;
        for (m, &tm) in ts.iter().enumerate() {
            let phase = QComplex::new(
                (floq.quasienergies[a] * tm).cos(),
                (floq.quasienergies[a] * tm).sin(),
            );
            phi_samples[a][m] = sol.states[m].iter().map(|z| z.c_mul(phase)).collect();
        }
    }

    // Fourier transform X_{ab}(t) = <phi_a(t)|A|phi_b(t)> -> X_{ab,k} for sideband rates.
    let mut rates = vec![vec![0.0_f64; d]; d]; // rates[to][from]
    let mut nonzero_sideband_rates = 0usize;
    for a in 0..d {
        for b in 0..d {
            let mut buf = Vec::with_capacity(n_fft);
            for m in 0..n_fft {
                let a_phi_b = coupling_op.mat_vec(&phi_samples[b][m])?;
                buf.push(cvec_inner(&phi_samples[a][m], &a_phi_b));
            }
            fft_radix2(&mut buf, false)?;
            let inv_n = 1.0 / (n_fft as f64);
            let mut total_rate = 0.0_f64;
            for (idx, x_val) in buf.iter().enumerate() {
                let k = if idx < n_fft / 2 {
                    idx as isize
                } else {
                    idx as isize - n_fft as isize
                };
                let x_amp_sq = (x_val.scale(inv_n)).norm_sq();
                if x_amp_sq < 1e-18 {
                    continue;
                }
                let delta_w = floq.quasienergies[b] - floq.quasienergies[a] - (k as f64) * omega_d;
                let s_val = bath.eval_psd(delta_w);
                let contrib = x_amp_sq * s_val;
                if contrib > 1e-12 {
                    if k != 0 && a != b {
                        nonzero_sideband_rates += 1;
                    }
                    total_rate += contrib;
                }
            }
            rates[a][b] = total_rate;
        }
    }

    // Build rate matrix M * p = dp/dt.
    let mut m_mat = vec![0.0_f64; d * d];
    for from in 0..d {
        let mut out_sum = 0.0_f64;
        for to in 0..d {
            if to != from {
                m_mat[to * d + from] = rates[to][from];
                out_sum += rates[to][from];
            }
        }
        m_mat[from * d + from] = -out_sum;
    }

    let p0: Vec<QComplex> = initial_pops.iter().map(|&p| QComplex::from_re(p)).collect();
    let sol = integrate_ode_complex(
        |_t, y, out| {
            for r in 0..d {
                let mut s = 0.0_f64;
                for c in 0..d {
                    s += m_mat[r * d + c] * y[c].re;
                }
                out[r] = QComplex::from_re(s);
            }
            Ok(())
        },
        &p0,
        t_eval,
        &ode_cfg,
    )?;
    let populations: Vec<Vec<f64>> = sol
        .states
        .into_iter()
        .map(|sv| sv.into_iter().map(|z| z.re).collect())
        .collect();

    // Exact steady-state populations via M_aug * p_ss = e_0.
    let mut m_aug = m_mat.clone();
    for val in m_aug.iter_mut().take(d) {
        *val = 1.0;
    }
    let mut rhs = vec![0.0_f64; d];
    rhs[0] = 1.0;
    let steady_state_populations = solve_real_lu(&m_aug, &rhs, d)?;

    Ok(FloquetMarkovResult {
        quasienergies: floq.quasienergies,
        times: sol.times,
        populations,
        steady_state_populations,
        transition_rates: rates,
        nonzero_sideband_rates,
    })
}

// ---------------------------------------------------------------------------
// Bosonic HEOM (Drude-Lorentz + Matsubara + Ishizaki-Tanimura Terminator)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BosonicHeomConfig {
    pub lambda: f64,
    pub gamma: f64,
    pub temp_k: f64,
    pub n_matsubara: usize,
    pub hierarchy_depth: usize,
    pub rtol: f64,
    pub atol: f64,
}

/// Bosonic Hierarchical Equations of Motion (Ishizaki-Tanimura 2005) with Drude-Lorentz pole,
/// `n_matsubara - 1` Matsubara correction poles, and residual terminator `-Δ_IT [Q, [Q, ρ_n]]`.
pub fn heom_bosonic_evolve(
    h_sys: &QObj,
    q_op: &QObj,
    rho0: &QObj,
    t_eval: &[f64],
    cfg: &BosonicHeomConfig,
) -> Result<BathTrajectory, String> {
    if cfg.hierarchy_depth == 0 || cfg.n_matsubara == 0 {
        return Err("HEOM requires hierarchy_depth >= 1 and n_matsubara >= 1".into());
    }
    if !cfg.lambda.is_finite()
        || cfg.lambda < 0.0
        || !cfg.gamma.is_finite()
        || cfg.gamma <= 0.0
        || !cfg.temp_k.is_finite()
        || cfg.temp_k <= 0.0
    {
        return Err("Bosonic HEOM requires lambda>=0, gamma>0, temp_k>0".into());
    }
    if !h_sys.is_hermitian(1e-9 * (1.0 + h_sys.frobenius_norm())) || rho0.dims != h_sys.dims {
        return Err("Bosonic HEOM invalid Hamiltonian/rho0".into());
    }
    let d = h_sys.dim;
    let d2 = d * d;
    let beta = 1.0 / cfg.temp_k;

    // Bath correlation expansion C(t) = sum_{k=0}^{M-1} c_k exp(-nu_k t).
    let m = cfg.n_matsubara;
    let mut nus = Vec::with_capacity(m);
    let mut cs = Vec::with_capacity(m);
    let cot_bg = (0.5 * beta * cfg.gamma).cos() / (0.5 * beta * cfg.gamma).sin();
    nus.push(cfg.gamma);
    cs.push(QComplex::new(
        cfg.lambda * cfg.gamma * cot_bg,
        -cfg.lambda * cfg.gamma,
    ));
    for k in 1..m {
        let nu_k = TAU * (k as f64) / beta;
        let denom = nu_k * nu_k - cfg.gamma * cfg.gamma;
        let c_k = if denom.abs() > 1e-12 {
            (4.0 * cfg.lambda * cfg.gamma / beta) * nu_k / denom
        } else {
            0.0
        };
        nus.push(nu_k);
        cs.push(QComplex::from_re(c_k));
    }
    let sum_ratio: f64 = cs.iter().zip(&nus).map(|(c, &nu)| c.re / nu).sum();
    let delta_it = (2.0 * cfg.lambda / (beta * cfg.gamma) - sum_ratio).max(0.0);

    // Enumerate multi-indices with sum(n_k) <= hierarchy_depth.
    let mut indices = Vec::new();
    let mut cur = vec![0u8; m];
    enumerate_heom_indices(0, cfg.hierarchy_depth as u8, &mut cur, &mut indices);
    let mut index_map = BTreeMap::new();
    for (idx, multi) in indices.iter().enumerate() {
        index_map.insert(multi.clone(), idx);
    }
    let n_ados = indices.len();
    let decays: Vec<f64> = indices
        .iter()
        .map(|mv| mv.iter().zip(&nus).map(|(&nk, &nu)| (nk as f64) * nu).sum())
        .collect();
    let mut up_idx = vec![vec![None; m]; n_ados];
    let mut dn_idx = vec![vec![None; m]; n_ados];
    for (i, mv) in indices.iter().enumerate() {
        for k in 0..m {
            let mut up = mv.clone();
            up[k] = up[k].saturating_add(1);
            up_idx[i][k] = index_map.get(&up).copied();
            if mv[k] > 0 {
                let mut dn = mv.clone();
                dn[k] -= 1;
                dn_idx[i][k] = index_map.get(&dn).copied();
            }
        }
    }

    let hd = h_sys.to_dense_vec();
    let qd = q_op.to_dense_vec();
    let mut y0 = vec![QComplex::ZERO; n_ados * d2];
    y0[..d2].copy_from_slice(&rho0.to_dense_vec());

    let mut tmp1 = vec![QComplex::ZERO; d2];
    let mut tmp2 = vec![QComplex::ZERO; d2];
    let ode_cfg = AdaptiveOdeConfig {
        solver: RkSolver::Tsit5,
        rtol: cfg.rtol,
        atol: cfg.atol,
        ..AdaptiveOdeConfig::default()
    };

    let sol = integrate_ode_complex(
        |_t, y, out| {
            out.fill(QComplex::ZERO);
            for a in 0..n_ados {
                let off = a * d2;
                let rho_a = &y[off..off + d2];
                let out_a = &mut out[off..off + d2];
                let decay = decays[a];
                // -i [H, rho_a] - decay * rho_a
                mat_comm_scale_add(&hd, rho_a, d, QComplex::new(0.0, -1.0), out_a);
                if decay > 0.0 {
                    for (oi, &ri) in out_a.iter_mut().zip(rho_a) {
                        *oi = oi.c_sub(ri.scale(decay));
                    }
                }
                // Ishizaki-Tanimura terminator: -delta_it [Q, [Q, rho_a]]
                if delta_it > 0.0 {
                    tmp1.fill(QComplex::ZERO);
                    mat_comm_scale_add(&qd, rho_a, d, QComplex::ONE, &mut tmp1);
                    mat_comm_scale_add(&qd, &tmp1, d, QComplex::from_re(-delta_it), out_a);
                }
                // Couple up: -i sum_k [Q, rho_{n + e_k}]
                for &u in &up_idx[a] {
                    if let Some(ui) = u {
                        let rho_u = &y[ui * d2..(ui + 1) * d2];
                        mat_comm_scale_add(&qd, rho_u, d, QComplex::new(0.0, -1.0), out_a);
                    }
                }
                // Couple down: -i sum_k n_k (c_k Q rho_{n-e_k} - c_k* rho_{n-e_k} Q)
                for k in 0..m {
                    let nk = indices[a][k] as f64;
                    if nk == 0.0 {
                        continue;
                    }
                    if let Some(di) = dn_idx[a][k] {
                        let rho_d = &y[di * d2..(di + 1) * d2];
                        let ck = cs[k];
                        let ckc = ck.conj();
                        dense_mul_into(&qd, rho_d, d, &mut tmp1);
                        dense_mul_into(rho_d, &qd, d, &mut tmp2);
                        let neg_i_n = QComplex::new(0.0, -nk);
                        for idx in 0..d2 {
                            let term = tmp1[idx].c_mul(ck).c_sub(tmp2[idx].c_mul(ckc));
                            out_a[idx] = out_a[idx].c_add(neg_i_n.c_mul(term));
                        }
                    }
                }
            }
            Ok(())
        },
        &y0,
        t_eval,
        &ode_cfg,
    )?;

    let mut states = Vec::with_capacity(sol.states.len());
    let mut max_trace_err = 0.0_f64;
    let mut max_herm_err = 0.0_f64;
    let mut min_eigenvalue = f64::INFINITY;
    for sv in sol.states {
        let rho = QObj::dense(h_sys.dims.clone(), sv[..d2].to_vec())?;
        max_trace_err = max_trace_err.max((rho.tr().re - 1.0).abs().hypot(rho.tr().im));
        max_herm_err = max_herm_err.max(rho.hermiticity_error());
        if let Ok((evs, _)) = rho.eigh() {
            min_eigenvalue = min_eigenvalue.min(evs[0]);
        }
        states.push(rho);
    }
    Ok(BathTrajectory {
        times: sol.times,
        states,
        max_trace_err,
        max_herm_err,
        min_eigenvalue,
    })
}

fn enumerate_heom_indices(pos: usize, rem: u8, cur: &mut Vec<u8>, out: &mut Vec<Vec<u8>>) {
    if pos == cur.len() {
        out.push(cur.clone());
        return;
    }
    for v in 0..=rem {
        cur[pos] = v;
        enumerate_heom_indices(pos + 1, rem - v, cur, out);
    }
    cur[pos] = 0;
}

// ---------------------------------------------------------------------------
// Fermionic HEOM (Single-Level Quantum Dot, Lorentzian Lead, Exact Tier-2)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FermionicHeomConfig {
    pub epsilon_d: f64,
    pub mu: f64,
    pub gamma_lead: f64,
    pub bandwidth_w: f64,
    pub temp_k: f64,
    pub n_matsubara: usize,
    pub t_end: f64,
    pub n_steps: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FermionicHeomReport {
    pub steady_occupation: f64,
    pub exact_keldysh_occupation: f64,
    pub max_trace_err: f64,
    pub times: Vec<f64>,
    pub occupations: Vec<f64>,
}

/// Exact Jin-Zheng-Yan Grassmann fermionic HEOM for a single-level spinless quantum dot coupled
/// to a Lorentzian fermionic reservoir (`n_k ∈ {0, 1}` Pauli exclusion, exact closure at tier 2).
pub fn heom_fermionic_single_dot(cfg: &FermionicHeomConfig) -> Result<FermionicHeomReport, String> {
    if cfg.gamma_lead <= 0.0
        || cfg.bandwidth_w <= 0.0
        || cfg.temp_k <= 0.0
        || cfg.t_end <= 0.0
        || cfg.n_steps == 0
    {
        return Err(
            "Fermionic HEOM requires positive gamma, bandwidth, temp, t_end, n_steps".into(),
        );
    }
    let beta = 1.0 / cfg.temp_k;
    let m_tot = 1 + cfg.n_matsubara;

    // Poles of C_+(t) (upper half-plane) and C_-(t) (lower half-plane).
    let mut eta_p = Vec::with_capacity(m_tot);
    let mut eta_m = Vec::with_capacity(m_tot);
    let mut gam_p = Vec::with_capacity(m_tot);
    let mut gam_m = Vec::with_capacity(m_tot);

    let bw = cfg.bandwidth_w;
    let f_plus_iw = {
        let x = beta * bw;
        let exp_ix = QComplex::new(x.cos(), x.sin());
        QComplex::ONE.c_div(QComplex::ONE.c_add(exp_ix))
    };
    eta_p.push(f_plus_iw.scale(0.5 * cfg.gamma_lead * bw));
    gam_p.push(QComplex::new(bw, -cfg.mu));

    // f_-(mu - iW) = 1 / (1 + e^{+i beta W}) = f_+(mu + iW)
    eta_m.push(f_plus_iw.scale(0.5 * cfg.gamma_lead * bw));
    gam_m.push(QComplex::new(bw, cfg.mu));

    for k in 0..cfg.n_matsubara {
        let nu_k = PI * ((2 * k + 1) as f64) / beta;
        let denom = bw * bw - nu_k * nu_k;
        let coeff = if denom.abs() > 1e-10 {
            -(cfg.gamma_lead * bw * bw) / (beta * denom)
        } else {
            0.0
        };
        eta_p.push(QComplex::new(0.0, coeff));
        gam_p.push(QComplex::new(nu_k, -cfg.mu));
        eta_m.push(QComplex::new(0.0, coeff));
        gam_m.push(QComplex::new(nu_k, cfg.mu));
    }

    // Operators: d = |0><1|, d^dag = |1><0|, H_S = eps_d * |1><1|.
    let d_op = [
        QComplex::ZERO,
        QComplex::ONE,
        QComplex::ZERO,
        QComplex::ZERO,
    ];
    let dd_op = [
        QComplex::ZERO,
        QComplex::ZERO,
        QComplex::ONE,
        QComplex::ZERO,
    ];
    let h_op = [
        QComplex::ZERO,
        QComplex::ZERO,
        QComplex::ZERO,
        QComplex::from_re(cfg.epsilon_d),
    ];

    // Layout: [rho_0 (4), rho_{+,k} (4*m), rho_{-,k} (4*m), rho_{+,k1,-,k2} (4*m*m)]
    let off_p = 4usize;
    let off_m = off_p + 4 * m_tot;
    let off_2 = off_m + 4 * m_tot;
    let total_len = off_2 + 4 * m_tot * m_tot;

    let mut y0 = vec![QComplex::ZERO; total_len];
    y0[0] = QComplex::ONE; // start empty |0><0|

    let dt = cfg.t_end / (cfg.n_steps as f64);
    let t_eval: Vec<f64> = (0..=cfg.n_steps).map(|i| i as f64 * dt).collect();
    let cfg_ode = AdaptiveOdeConfig {
        solver: RkSolver::Tsit5,
        rtol: 1e-8,
        atol: 1e-10,
        ..AdaptiveOdeConfig::default()
    };

    let mut t1 = [QComplex::ZERO; 4];
    let mut t2 = [QComplex::ZERO; 4];
    let sol = integrate_ode_complex(
        |_t, y, out| {
            out.fill(QComplex::ZERO);
            let r0 = &y[0..4];
            let o0 = &mut out[0..4];
            mat_comm_scale_add(&h_op, r0, 2, QComplex::new(0.0, -1.0), o0);
            for k in 0..m_tot {
                let rp = &y[off_p + 4 * k..off_p + 4 * (k + 1)];
                let rm = &y[off_m + 4 * k..off_m + 4 * (k + 1)];
                mat_comm_scale_add(&d_op, rp, 2, QComplex::new(0.0, -1.0), o0);
                mat_comm_scale_add(&dd_op, rm, 2, QComplex::new(0.0, -1.0), o0);
            }
            // Tier 1 (+, k) and (-, k)
            for k in 0..m_tot {
                let rp = &y[off_p + 4 * k..off_p + 4 * (k + 1)];
                let op = &mut out[off_p + 4 * k..off_p + 4 * (k + 1)];
                mat_comm_scale_add(&h_op, rp, 2, QComplex::new(0.0, -1.0), op);
                for j in 0..4 {
                    op[j] = op[j].c_sub(gam_p[k].c_mul(rp[j]));
                }
                dense_mul_into(&dd_op, r0, 2, &mut t1);
                dense_mul_into(r0, &dd_op, 2, &mut t2);
                let neg_i = QComplex::new(0.0, -1.0);
                for j in 0..4 {
                    let src = t1[j].c_mul(eta_p[k]).c_sub(t2[j].c_mul(eta_m[k].conj()));
                    op[j] = op[j].c_add(neg_i.c_mul(src));
                }
                for k2 in 0..m_tot {
                    let r2 = &y[off_2 + 4 * (k * m_tot + k2)..off_2 + 4 * (k * m_tot + k2 + 1)];
                    mat_comm_scale_add(&dd_op, r2, 2, QComplex::new(0.0, -1.0), op);
                }

                let rm = &y[off_m + 4 * k..off_m + 4 * (k + 1)];
                let om = &mut out[off_m + 4 * k..off_m + 4 * (k + 1)];
                mat_comm_scale_add(&h_op, rm, 2, QComplex::new(0.0, -1.0), om);
                for j in 0..4 {
                    om[j] = om[j].c_sub(gam_m[k].c_mul(rm[j]));
                }
                dense_mul_into(&d_op, r0, 2, &mut t1);
                dense_mul_into(r0, &d_op, 2, &mut t2);
                for j in 0..4 {
                    let src = t1[j].c_mul(eta_m[k]).c_sub(t2[j].c_mul(eta_p[k].conj()));
                    om[j] = om[j].c_add(neg_i.c_mul(src));
                }
                for k1 in 0..m_tot {
                    let r2 = &y[off_2 + 4 * (k1 * m_tot + k)..off_2 + 4 * (k1 * m_tot + k + 1)];
                    mat_comm_scale_add(&d_op, r2, 2, QComplex::new(0.0, 1.0), om);
                }
            }
            // Tier 2 (+, k1, -, k2)
            let neg_i = QComplex::new(0.0, -1.0);
            let pos_i = QComplex::new(0.0, 1.0);
            for k1 in 0..m_tot {
                let rp1 = &y[off_p + 4 * k1..off_p + 4 * (k1 + 1)];
                for k2 in 0..m_tot {
                    let rm2 = &y[off_m + 4 * k2..off_m + 4 * (k2 + 1)];
                    let r2 = &y[off_2 + 4 * (k1 * m_tot + k2)..off_2 + 4 * (k1 * m_tot + k2 + 1)];
                    let o2 =
                        &mut out[off_2 + 4 * (k1 * m_tot + k2)..off_2 + 4 * (k1 * m_tot + k2 + 1)];
                    mat_comm_scale_add(&h_op, r2, 2, neg_i, o2);
                    let gsum = gam_p[k1].c_add(gam_m[k2]);
                    for j in 0..4 {
                        o2[j] = o2[j].c_sub(gsum.c_mul(r2[j]));
                    }
                    // From (-, k2) adding (+, k1): -i (eta_p[k1] d^dag rm2 + eta_m[k1]* rm2 d^dag)
                    dense_mul_into(&dd_op, rm2, 2, &mut t1);
                    dense_mul_into(rm2, &dd_op, 2, &mut t2);
                    for j in 0..4 {
                        let s = t1[j].c_mul(eta_p[k1]).c_add(t2[j].c_mul(eta_m[k1].conj()));
                        o2[j] = o2[j].c_add(neg_i.c_mul(s));
                    }
                    // From (+, k1) adding (-, k2): +i (eta_m[k2] d rp1 + eta_p[k2]* rp1 d)
                    dense_mul_into(&d_op, rp1, 2, &mut t1);
                    dense_mul_into(rp1, &d_op, 2, &mut t2);
                    for j in 0..4 {
                        let s = t1[j].c_mul(eta_m[k2]).c_add(t2[j].c_mul(eta_p[k2].conj()));
                        o2[j] = o2[j].c_add(pos_i.c_mul(s));
                    }
                }
            }
            Ok(())
        },
        &y0,
        &t_eval,
        &cfg_ode,
    )?;

    let mut max_trace_err = 0.0_f64;
    let mut occupations = Vec::with_capacity(sol.states.len());
    for sv in &sol.states {
        let tr = sv[0].c_add(sv[3]);
        max_trace_err = max_trace_err.max((tr.re - 1.0).abs().hypot(tr.im));
        occupations.push(sv[3].re);
    }
    let steady_occupation = *occupations.last().unwrap_or(&0.0);

    // Exact Landauer-Keldysh resonant-level occupation integral via midpoint rule.
    let w_lim = (4.0 * bw).max(20.0 * cfg.temp_k).max(16.0);
    let n_quad = 2000usize;
    let dw = (2.0 * w_lim) / (n_quad as f64);
    let mut n_exact = 0.0_f64;
    for i in 0..n_quad {
        let w = -w_lim + (i as f64 + 0.5) * dw;
        let dmu = w - cfg.mu;
        let denom_l = dmu * dmu + bw * bw;
        let j_w = cfg.gamma_lead * bw * bw / denom_l;
        let lambda_w = 0.5 * cfg.gamma_lead * bw * dmu / denom_l;
        let x = (beta * dmu).clamp(-200.0, 200.0);
        let f_w = 1.0 / (x.exp() + 1.0);
        let a_w = j_w / ((w - cfg.epsilon_d - lambda_w).powi(2) + 0.25 * j_w * j_w);
        n_exact += a_w * f_w * dw / TAU;
    }

    Ok(FermionicHeomReport {
        steady_occupation,
        exact_keldysh_occupation: n_exact,
        max_trace_err,
        times: sol.times,
        occupations,
    })
}

// ---------------------------------------------------------------------------
// Internal Linear Algebra Helpers
// ---------------------------------------------------------------------------

fn cvec_inner(a: &[QComplex], b: &[QComplex]) -> QComplex {
    a.iter().zip(b).fold(QComplex::ZERO, |acc, (ai, bi)| {
        acc.c_add(ai.conj().c_mul(*bi))
    })
}

fn dense_mul_into(a: &[QComplex], b: &[QComplex], d: usize, out: &mut [QComplex]) {
    for r in 0..d {
        for c in 0..d {
            let mut s = QComplex::ZERO;
            for k in 0..d {
                s = s.c_add(a[r * d + k].c_mul(b[k * d + c]));
            }
            out[r * d + c] = s;
        }
    }
}

fn mat_comm_scale_add(
    a: &[QComplex],
    b: &[QComplex],
    d: usize,
    scale: QComplex,
    out: &mut [QComplex],
) {
    for r in 0..d {
        for c in 0..d {
            let mut comm = QComplex::ZERO;
            for k in 0..d {
                comm = comm
                    .c_add(a[r * d + k].c_mul(b[k * d + c]))
                    .c_sub(b[r * d + k].c_mul(a[k * d + c]));
            }
            out[r * d + c] = out[r * d + c].c_add(scale.c_mul(comm));
        }
    }
}

fn solve_real_lu(a_in: &[f64], b_in: &[f64], n: usize) -> Result<Vec<f64>, String> {
    let mut a = a_in.to_vec();
    let mut b = b_in.to_vec();
    for k in 0..n {
        let mut piv = k;
        let mut best = a[k * n + k].abs();
        for r in (k + 1)..n {
            if a[r * n + k].abs() > best {
                best = a[r * n + k].abs();
                piv = r;
            }
        }
        if best < 1e-18 || !best.is_finite() {
            return Err("Singular matrix in Floquet steady-state solve".into());
        }
        if piv != k {
            for c in 0..n {
                a.swap(k * n + c, piv * n + c);
            }
            b.swap(k, piv);
        }
        let d = a[k * n + k];
        for r in (k + 1)..n {
            let f = a[r * n + k] / d;
            for c in k..n {
                a[r * n + c] -= f * a[k * n + c];
            }
            b[r] -= f * b[k];
        }
    }
    let mut x = vec![0.0_f64; n];
    for r in (0..n).rev() {
        let mut s = b[r];
        for c in (r + 1)..n {
            s -= a[r * n + c] * x[c];
        }
        x[r] = s / a[r * n + r];
    }
    Ok(x)
}
