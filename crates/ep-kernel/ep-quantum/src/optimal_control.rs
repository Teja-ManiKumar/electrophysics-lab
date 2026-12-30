//! TODO V3-070 — Gradient-Based Optimal Quantum Pulse Control (GRAPE & CRAB)
//! with Exact Spectral Fréchet Derivative, Hardware Cable-Filter Adjoint Chain Rule,
//! Leakage Suppression, Robustness Ensembles & OpenPulse QASM 3.0 Export.
//!
//! Zero external dependencies, wasm32-compatible, `#![forbid(unsafe_code)]`.

use crate::openpulse::export_optimal_control_qasm3;
use crate::optimizer::{lbfgs_b_minimize, LbfgsbOpts, ParamBound};
use crate::qobj::{create, destroy, QComplex, QObj};
use crate::trajectory_sim::SplitMix64;
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RobustnessPoint {
    pub amp_scale: f64,
    pub detune_offset: f64,
    pub weight: f64,
}

/// Complete piecewise-constant GRAPE optimal control problem specification.
#[derive(Debug, Clone)]
pub struct GrapeProblem {
    pub h_drift: QObj,
    pub h_controls: Vec<QObj>,
    pub u_target: QObj,
    pub comp_indices: Vec<usize>,
    pub dt: f64,
    pub n_slices: usize,
    pub u_max: f64,
    /// Causal FIR hardware AWG/cable impulse-response filter (`h_line`, length >= 1).
    pub filter_kernel: Vec<f64>,
    pub leakage_weight: f64,
    pub smoothness_weight: f64,
    pub robustness_ensemble: Vec<RobustnessPoint>,
    pub detune_op: Option<QObj>,
}

impl GrapeProblem {
    pub fn validate(&self, u_len: usize) -> Result<(), String> {
        let d = self.h_drift.dim;
        if self.n_slices == 0 || !self.dt.is_finite() || self.dt <= 0.0 {
            return Err("GrapeProblem requires n_slices >= 1 and finite dt > 0".into());
        }
        if !self.u_max.is_finite() || self.u_max <= 0.0 {
            return Err("GrapeProblem requires finite u_max > 0".into());
        }
        if self.h_controls.is_empty() {
            return Err("GrapeProblem requires at least one control Hamiltonian".into());
        }
        if self.filter_kernel.is_empty() || self.filter_kernel.iter().any(|v| !v.is_finite()) {
            return Err("GrapeProblem filter_kernel must be non-empty finite".into());
        }
        if self.u_target.dims != self.h_drift.dims {
            return Err("GrapeProblem u_target dims mismatch with h_drift".into());
        }
        for hc in &self.h_controls {
            if hc.dims != self.h_drift.dims {
                return Err("GrapeProblem control Hamiltonian dims mismatch".into());
            }
            if !hc.is_hermitian(1e-9 * (1.0 + hc.frobenius_norm())) {
                return Err("GrapeProblem control Hamiltonian must be Hermitian".into());
            }
        }
        if !self
            .h_drift
            .is_hermitian(1e-9 * (1.0 + self.h_drift.frobenius_norm()))
        {
            return Err("GrapeProblem drift Hamiltonian must be Hermitian".into());
        }
        if self.comp_indices.is_empty() || self.comp_indices.iter().any(|&i| i >= d) {
            return Err("GrapeProblem comp_indices empty or out of range".into());
        }
        if u_len != self.h_controls.len() * self.n_slices {
            return Err(format!(
                "GrapeProblem control vector len {u_len} != {} * {}",
                self.h_controls.len(),
                self.n_slices
            ));
        }
        if let Some(ref dop) = self.detune_op {
            if dop.dims != self.h_drift.dims {
                return Err("GrapeProblem detune_op dims mismatch".into());
            }
        }
        Ok(())
    }
}

/// Apply causal FIR filter `ũ[m, k] = Σ_l h[l] * u[m, k - l]`.
pub fn apply_causal_fir(u: &[f64], n_ctrl: usize, n_slices: usize, kernel: &[f64]) -> Vec<f64> {
    let mut out = vec![0.0_f64; n_ctrl * n_slices];
    for m in 0..n_ctrl {
        let base = m * n_slices;
        for k in 0..n_slices {
            let mut s = 0.0_f64;
            for (l, &hl) in kernel.iter().enumerate() {
                if l > k {
                    break;
                }
                s += hl * u[base + (k - l)];
            }
            out[base + k] = s;
        }
    }
    out
}

/// Exact transpose adjoint of causal FIR filter `g_u[m, j] = Σ_l h[l] * g_ũ[m, j + l]`.
pub fn apply_causal_fir_adjoint(
    g_tilde: &[f64],
    n_ctrl: usize,
    n_slices: usize,
    kernel: &[f64],
) -> Vec<f64> {
    let mut g_u = vec![0.0_f64; n_ctrl * n_slices];
    for m in 0..n_ctrl {
        let base = m * n_slices;
        for j in 0..n_slices {
            let mut s = 0.0_f64;
            for (l, &hl) in kernel.iter().enumerate() {
                if j + l >= n_slices {
                    break;
                }
                s += hl * g_tilde[base + (j + l)];
            }
            g_u[base + j] = s;
        }
    }
    g_u
}

/// Evaluate the GRAPE objective `(cost, grad_u, avg_gate_fidelity, avg_leakage_l1)`
/// using exact spectral Fréchet derivatives of `exp(-i H_k dt)` and exact transpose-adjoint
/// backpropagation through the causal hardware transfer filter `filter_kernel`.
pub fn evaluate_grape_objective(
    prob: &GrapeProblem,
    u_raw: &[f64],
) -> Result<(f64, Vec<f64>, f64, f64), String> {
    prob.validate(u_raw.len())?;
    let n_ctrl = prob.h_controls.len();
    let n_s = prob.n_slices;
    let d = prob.h_drift.dim;
    let dc = prob.comp_indices.len();
    let dt = prob.dt;

    let u_filt = apply_causal_fir(u_raw, n_ctrl, n_s, &prob.filter_kernel);
    let h0_d = prob.h_drift.to_dense_vec();
    let hc_d: Vec<Vec<QComplex>> = prob.h_controls.iter().map(|h| h.to_dense_vec()).collect();
    let target_d = prob.u_target.to_dense_vec();
    let det_d = prob.detune_op.as_ref().map(|h| h.to_dense_vec());

    // Build projected target matrix W = P_C U_target P_C.
    let mut w_mat = vec![QComplex::ZERO; d * d];
    for &r in &prob.comp_indices {
        for &c in &prob.comp_indices {
            w_mat[r * d + c] = target_d[r * d + c];
        }
    }

    let default_pt = [RobustnessPoint {
        amp_scale: 1.0,
        detune_offset: 0.0,
        weight: 1.0,
    }];
    let ensemble = if prob.robustness_ensemble.is_empty() {
        &default_pt[..]
    } else {
        &prob.robustness_ensemble[..]
    };
    let w_sum: f64 = ensemble.iter().map(|p| p.weight).sum();
    if !w_sum.is_finite() || w_sum <= 0.0 {
        return Err("GrapeProblem robustness ensemble weights must sum to > 0".into());
    }

    let mut total_cost = 0.0_f64;
    let mut total_fid = 0.0_f64;
    let mut total_leak = 0.0_f64;
    let mut g_filt = vec![0.0_f64; n_ctrl * n_s];

    let mut hk_data = vec![QComplex::ZERO; d * d];
    let mut tmp = vec![QComplex::ZERO; d * d];
    let mut x_chain = vec![vec![QComplex::ZERO; d * d]; n_s + 1];
    let mut u_list = vec![vec![QComplex::ZERO; d * d]; n_s];
    let mut eig_vals = vec![vec![0.0_f64; d]; n_s];
    let mut eig_vecs = vec![vec![QComplex::ZERO; d * d]; n_s];
    let mut v_hm_v = vec![QComplex::ZERO; d * d];
    let mut q_mat = vec![QComplex::ZERO; d * d];
    let mut q_prev = vec![QComplex::ZERO; d * d];
    let mut qx = vec![QComplex::ZERO; d * d];
    let mut b_eig = vec![QComplex::ZERO; d * d];

    for pt in ensemble {
        let wt = pt.weight / w_sum;
        // Initialize X_0 = I.
        x_chain[0].fill(QComplex::ZERO);
        for i in 0..d {
            x_chain[0][i * d + i] = QComplex::ONE;
        }

        // Forward pass: diagonalize Hermitian H_k -> U_k and X_{k+1} = U_k X_k.
        for k in 0..n_s {
            hk_data.copy_from_slice(&h0_d);
            if let Some(ref dd) = det_d {
                if pt.detune_offset != 0.0 {
                    for (hi, &di) in hk_data.iter_mut().zip(dd) {
                        *hi = hi.c_add(di.scale(pt.detune_offset));
                    }
                }
            }
            for (m, hm) in hc_d.iter().enumerate() {
                let amp = pt.amp_scale * u_filt[m * n_s + k];
                if amp != 0.0 {
                    for (hi, &mi) in hk_data.iter_mut().zip(hm) {
                        *hi = hi.c_add(mi.scale(amp));
                    }
                }
            }
            let h_q = QObj::dense(prob.h_drift.dims.clone(), hk_data.clone())?;
            let (evals, evecs) = h_q.eigh()?;
            let mut v_mat = vec![QComplex::ZERO; d * d];
            for (col, ev) in evecs.iter().enumerate() {
                for (row, &val) in ev.iter().enumerate() {
                    v_mat[row * d + col] = val;
                }
            }
            // U_k = V * diag(exp(-i lambda dt)) * V^dag
            let mut uk = vec![QComplex::ZERO; d * d];
            for a in 0..d {
                let ph = QComplex::new((evals[a] * dt).cos(), -(evals[a] * dt).sin());
                for r in 0..d {
                    let vp = v_mat[r * d + a].c_mul(ph);
                    for c in 0..d {
                        uk[r * d + c] = uk[r * d + c].c_add(vp.c_mul(v_mat[c * d + a].conj()));
                    }
                }
            }
            let (left, right) = x_chain.split_at_mut(k + 1);
            dense_mul_c(&uk, &left[k], d, &mut right[0]);
            u_list[k] = uk;
            eig_vals[k] = evals;
            eig_vecs[k] = v_mat;
        }

        // Subspace gate fidelity F_gate and leakage L_1.
        let u_tot = &x_chain[n_s];
        let mut m_mat = vec![QComplex::ZERO; d * d];
        let mut tr_mm = 0.0_f64;
        let mut z_wm = QComplex::ZERO;
        for &r in &prob.comp_indices {
            for &c in &prob.comp_indices {
                let mv = u_tot[r * d + c];
                m_mat[r * d + c] = mv;
                tr_mm += mv.norm_sq();
                z_wm = z_wm.c_add(w_mat[r * d + c].conj().c_mul(mv));
            }
        }
        let dc_f = dc as f64;
        let f_gate = (tr_mm + z_wm.norm_sq()) / (dc_f * (dc_f + 1.0));
        let l1 = (1.0 - tr_mm / dc_f).max(0.0);
        let cost_pt = (1.0 - f_gate) + prob.leakage_weight * l1;
        total_cost += wt * cost_pt;
        total_fid += wt * f_gate;
        total_leak += wt * l1;

        // Terminal adjoint Q_N = dJ / dU = -(2 / (d_c (d_c + 1))) (M + z W) - (2 w_L / d_c) M.
        let c_m = -2.0 / (dc_f * (dc_f + 1.0)) - 2.0 * prob.leakage_weight / dc_f;
        let c_w = -2.0 / (dc_f * (dc_f + 1.0));
        q_mat.fill(QComplex::ZERO);
        for &r in &prob.comp_indices {
            for &c in &prob.comp_indices {
                let idx = r * d + c;
                q_mat[idx] = m_mat[idx]
                    .scale(c_m)
                    .c_add(w_mat[idx].c_mul(z_wm).scale(c_w));
            }
        }

        // Backward pass with exact spectral Fréchet divided-difference kernel D_{ab}.
        for k in (0..n_s).rev() {
            let v_mat = &eig_vecs[k];
            let evals = &eig_vals[k];
            // qx = Q_{k+1} * X_k^dag
            dense_mul_dag_b(&q_mat, &x_chain[k], d, &mut qx);
            // b_eig = V^dag * qx * V
            dense_mul_dag_a(v_mat, &qx, d, &mut tmp);
            dense_mul_c(&tmp, v_mat, d, &mut b_eig);

            for (m, hm) in hc_d.iter().enumerate() {
                // v_hm_v = V^dag * H_m * V
                dense_mul_dag_a(v_mat, hm, d, &mut tmp);
                dense_mul_c(&tmp, v_mat, d, &mut v_hm_v);

                let mut grad_mk = 0.0_f64;
                for a in 0..d {
                    let ea = QComplex::new((evals[a] * dt).cos(), -(evals[a] * dt).sin());
                    for b in 0..d {
                        let diff = evals[b] - evals[a];
                        let d_ab = if (diff * dt).abs() < 1e-7 {
                            // -i dt exp(-i lambda_a dt) * exprel(-i diff dt)
                            let x = -diff * dt; // delta = -i (lambda_b - lambda_a) dt
                            let exprel =
                                QComplex::new(1.0 - x * x / 6.0, 0.5 * x - x * x * x / 24.0);
                            ea.c_mul(QComplex::new(0.0, -dt)).c_mul(exprel)
                        } else {
                            let eb = QComplex::new((evals[b] * dt).cos(), -(evals[b] * dt).sin());
                            eb.c_sub(ea).scale(1.0 / diff)
                        };
                        let prod = d_ab.c_mul(v_hm_v[a * d + b]);
                        grad_mk += b_eig[a * d + b].conj().c_mul(prod).re;
                    }
                }
                g_filt[m * n_s + k] += wt * pt.amp_scale * grad_mk;
            }

            // Propagate co-state backward: Q_k = U_k^dag * Q_{k+1}.
            dense_mul_dag_a(&u_list[k], &q_mat, d, &mut q_prev);
            q_mat.copy_from_slice(&q_prev);
        }
    }

    // Backpropagate gradient through causal FIR hardware transfer filter.
    let mut grad_u = apply_causal_fir_adjoint(&g_filt, n_ctrl, n_s, &prob.filter_kernel);

    // Smoothness regularization: lambda_s * sum (u_{m, k+1} - u_{m, k})^2.
    if prob.smoothness_weight > 0.0 {
        let lam = prob.smoothness_weight;
        for m in 0..n_ctrl {
            let base = m * n_s;
            for k in 0..(n_s - 1) {
                let d_u = u_raw[base + k + 1] - u_raw[base + k];
                total_cost += lam * d_u * d_u;
                grad_u[base + k] -= 2.0 * lam * d_u;
                grad_u[base + k + 1] += 2.0 * lam * d_u;
            }
        }
    }

    Ok((total_cost, grad_u, total_fid, total_leak))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimalPulseReport {
    pub gate_name: String,
    pub method: String,
    pub n_controls: usize,
    pub n_slices: usize,
    pub dt_ns: f64,
    pub u_max: f64,
    pub max_abs_control: f64,
    pub gate_fidelity: f64,
    pub leakage_l1: f64,
    pub worst_case_robust_fidelity: f64,
    pub iterations: usize,
    pub controls: Vec<Vec<f64>>,
    pub openpulse_qasm3: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TwoQubitTargetKind {
    Cz,
    Iswap,
}

fn transmon_3level_problem(
    alpha_rad_ns: f64,
    duration_ns: f64,
    n_slices: usize,
    u_max: f64,
    filter_kernel: &[f64],
    robust: bool,
) -> Result<(GrapeProblem, Vec<f64>), String> {
    if n_slices == 0 || !duration_ns.is_finite() || duration_ns <= 0.0 || u_max <= 0.0 {
        return Err("Invalid transmon optimal-control parameters".into());
    }
    if filter_kernel.is_empty() {
        return Err("filter_kernel cannot be empty".into());
    }
    let dt = duration_ns / (n_slices as f64);
    let h0 = QObj::diagonal(
        vec![3],
        vec![
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::from_re(alpha_rad_ns),
        ],
    )?;
    let a = destroy(3)?.to_dense();
    let ad = create(3)?.to_dense();
    let hx = a.add(&ad)?.scale(QComplex::from_re(0.5));
    let hy = a.sub(&ad)?.scale(QComplex::new(0.0, 0.5));
    let s = FRAC_1_SQRT_2;
    let target = QObj::dense(
        vec![3],
        vec![
            QComplex::from_re(s),
            QComplex::new(0.0, -s),
            QComplex::ZERO,
            QComplex::new(0.0, -s),
            QComplex::from_re(s),
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ONE,
        ],
    )?;

    // Gaussian + first-order DRAG initial seed.
    let mut u0 = vec![0.0_f64; 2 * n_slices];
    let sigma = duration_ns / 5.0;
    let t0 = 0.5 * duration_ns;
    let mut area = 0.0_f64;
    for (k, val) in u0.iter_mut().enumerate().take(n_slices) {
        let t = (k as f64 + 0.5) * dt;
        let x = t - t0;
        let g = (-0.5 * x * x / (sigma * sigma)).exp();
        *val = g;
        area += g * dt;
    }
    let amp = (0.5 * PI) / area.max(1e-12); // H_x has 0.5 * sigma_x -> integral u_x dt = pi/2
    for k in 0..n_slices {
        let t = (k as f64 + 0.5) * dt;
        let x = t - t0;
        let g = amp * (-0.5 * x * x / (sigma * sigma)).exp();
        let dg = -g * x / (sigma * sigma);
        u0[k] = g.clamp(-u_max, u_max);
        u0[n_slices + k] = (-0.5 * dg / alpha_rad_ns).clamp(-u_max, u_max);
    }

    let ensemble = if robust {
        vec![
            RobustnessPoint {
                amp_scale: 0.94,
                detune_offset: -TAU * 0.008,
                weight: 0.15,
            },
            RobustnessPoint {
                amp_scale: 0.94,
                detune_offset: TAU * 0.008,
                weight: 0.15,
            },
            RobustnessPoint {
                amp_scale: 1.0,
                detune_offset: 0.0,
                weight: 0.40,
            },
            RobustnessPoint {
                amp_scale: 1.06,
                detune_offset: -TAU * 0.008,
                weight: 0.15,
            },
            RobustnessPoint {
                amp_scale: 1.06,
                detune_offset: TAU * 0.008,
                weight: 0.15,
            },
        ]
    } else {
        vec![]
    };

    let prob = GrapeProblem {
        h_drift: h0,
        h_controls: vec![hx, hy],
        u_target: target,
        comp_indices: vec![0, 1],
        dt,
        n_slices,
        u_max,
        filter_kernel: filter_kernel.to_vec(),
        leakage_weight: 0.4,
        smoothness_weight: 1e-4,
        robustness_ensemble: ensemble,
        detune_op: Some(QObj::diagonal(
            vec![3],
            vec![QComplex::ZERO, QComplex::ONE, QComplex::from_re(2.0)],
        )?),
    };
    Ok((prob, u0))
}

fn eval_worst_case_robust_fidelity(base_prob: &GrapeProblem, u: &[f64]) -> Result<f64, String> {
    let corners = [
        (0.94, -TAU * 0.008),
        (0.94, TAU * 0.008),
        (1.06, -TAU * 0.008),
        (1.06, TAU * 0.008),
    ];
    let mut worst = 1.0_f64;
    for (amp_scale, detune_offset) in corners {
        let mut p = base_prob.clone();
        p.robustness_ensemble = vec![RobustnessPoint {
            amp_scale,
            detune_offset,
            weight: 1.0,
        }];
        let (_, _, f, _) = evaluate_grape_objective(&p, u)?;
        worst = worst.min(f);
    }
    Ok(worst)
}

/// Synthesize a hardware-filtered 3-level transmon `X_{π/2}` pulse using analytical GRAPE + L-BFGS-B.
pub fn synthesize_3level_transmon_x_pi2_grape(
    alpha_rad_ns: f64,
    duration_ns: f64,
    n_slices: usize,
    u_max: f64,
    filter_kernel: &[f64],
    robust: bool,
) -> Result<OptimalPulseReport, String> {
    let (prob, u0) = transmon_3level_problem(
        alpha_rad_ns,
        duration_ns,
        n_slices,
        u_max,
        filter_kernel,
        robust,
    )?;
    let bounds = vec![ParamBound::new(-u_max, u_max); u0.len()];
    let out = lbfgs_b_minimize(
        |u| {
            let (j, g, _, _) = evaluate_grape_objective(&prob, u)?;
            Ok((j, g))
        },
        &u0,
        &bounds,
        LbfgsbOpts {
            max_iter: 120,
            history_m: 12,
            grad_tol: 1e-9,
            f_tol: 1e-13,
        },
    )?;

    let mut nom_prob = prob.clone();
    nom_prob.robustness_ensemble = vec![];
    nom_prob.smoothness_weight = 0.0;
    let (_, _, f_nom, l1_nom) = evaluate_grape_objective(&nom_prob, &out.x)?;
    let worst_f = eval_worst_case_robust_fidelity(&nom_prob, &out.x)?;
    let max_abs = out.x.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    let ui = out.x[..n_slices].to_vec();
    let uq = out.x[n_slices..2 * n_slices].to_vec();
    let qasm = export_optimal_control_qasm3("sx_grape", 0, 5.0, prob.dt, &ui, &uq)?;

    Ok(OptimalPulseReport {
        gate_name: "sx_xpi2".into(),
        method: if robust {
            "GRAPE-LBFGSB-ROBUST".into()
        } else {
            "GRAPE-LBFGSB".into()
        },
        n_controls: 2,
        n_slices,
        dt_ns: prob.dt,
        u_max,
        max_abs_control: max_abs,
        gate_fidelity: f_nom,
        leakage_l1: l1_nom,
        worst_case_robust_fidelity: worst_f,
        iterations: out.iterations,
        controls: vec![ui, uq],
        openpulse_qasm3: qasm.qasm3,
    })
}

/// Synthesize a hardware-filtered 3-level transmon `X_{π/2}` pulse via CRAB randomized Fourier
/// parameterization (`u(t) = u_0(t) + s(t) Σ_r [a_r sin(ω_r t) + b_r cos(ω_r t)]`) + L-BFGS-B.
pub fn synthesize_3level_transmon_x_pi2_crab(
    alpha_rad_ns: f64,
    duration_ns: f64,
    n_slices: usize,
    u_max: f64,
    filter_kernel: &[f64],
    n_harmonics: usize,
    seed: u64,
) -> Result<OptimalPulseReport, String> {
    if n_harmonics == 0 {
        return Err("CRAB requires n_harmonics >= 1".into());
    }
    let (prob, u0) = transmon_3level_problem(
        alpha_rad_ns,
        duration_ns,
        n_slices,
        u_max,
        filter_kernel,
        false,
    )?;
    let mut rng = SplitMix64::new(seed);
    let mut omegas = Vec::with_capacity(n_harmonics);
    for r in 0..n_harmonics {
        let jitter = rng.next_f64() - 0.5;
        omegas.push(PI * ((r + 1) as f64 + 0.4 * jitter) / duration_ns);
    }
    let win: Vec<f64> = (0..n_slices)
        .map(|k| {
            let t = (k as f64 + 0.5) * prob.dt;
            (PI * t / duration_ns).sin().powi(2)
        })
        .collect();

    let decode_u = |params: &[f64]| -> Vec<f64> {
        let mut u = u0.clone();
        for m in 0..2 {
            let pbase = m * 2 * n_harmonics;
            for k in 0..n_slices {
                let t = (k as f64 + 0.5) * prob.dt;
                let mut mod_v = 0.0_f64;
                for (r, &wr) in omegas.iter().enumerate() {
                    let a_r = params[pbase + 2 * r];
                    let b_r = params[pbase + 2 * r + 1];
                    mod_v += a_r * (wr * t).sin() + b_r * (wr * t).cos();
                }
                u[m * n_slices + k] = (u0[m * n_slices + k] + win[k] * mod_v).clamp(-u_max, u_max);
            }
        }
        u
    };

    let p_dim = 4 * n_harmonics;
    let bounds = vec![ParamBound::new(-u_max, u_max); p_dim];
    let out = lbfgs_b_minimize(
        |params| {
            let u = decode_u(params);
            let (j, g_u, _, _) = evaluate_grape_objective(&prob, &u)?;
            let mut g_p = vec![0.0_f64; p_dim];
            for m in 0..2 {
                let pbase = m * 2 * n_harmonics;
                for k in 0..n_slices {
                    let t = (k as f64 + 0.5) * prob.dt;
                    let w_g = win[k] * g_u[m * n_slices + k];
                    for (r, &wr) in omegas.iter().enumerate() {
                        g_p[pbase + 2 * r] += w_g * (wr * t).sin();
                        g_p[pbase + 2 * r + 1] += w_g * (wr * t).cos();
                    }
                }
            }
            Ok((j, g_p))
        },
        &vec![0.0_f64; p_dim],
        &bounds,
        LbfgsbOpts {
            max_iter: 120,
            history_m: 10,
            grad_tol: 1e-8,
            f_tol: 1e-12,
        },
    )?;

    let u_final = decode_u(&out.x);
    let (_, _, f_nom, l1_nom) = evaluate_grape_objective(&prob, &u_final)?;
    let worst_f = eval_worst_case_robust_fidelity(&prob, &u_final)?;
    let max_abs = u_final.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    let ui = u_final[..n_slices].to_vec();
    let uq = u_final[n_slices..2 * n_slices].to_vec();
    let qasm = export_optimal_control_qasm3("sx_crab", 0, 5.0, prob.dt, &ui, &uq)?;

    Ok(OptimalPulseReport {
        gate_name: "sx_xpi2".into(),
        method: "CRAB-LBFGSB".into(),
        n_controls: 2,
        n_slices,
        dt_ns: prob.dt,
        u_max,
        max_abs_control: max_abs,
        gate_fidelity: f_nom,
        leakage_l1: l1_nom,
        worst_case_robust_fidelity: worst_f,
        iterations: out.iterations,
        controls: vec![ui, uq],
        openpulse_qasm3: qasm.qasm3,
    })
}

/// Synthesize a 6-level coupled-transmon (`{|00⟩, |01⟩, |10⟩, |11⟩, |02⟩, |20⟩}`) **CZ** or
/// **iSWAP** gate with static parasitic ZZ drift suppression via GRAPE + L-BFGS-B.
pub fn synthesize_6level_coupled_cz_or_iswap(
    kind: TwoQubitTargetKind,
    zz_ghz: f64,
    duration_ns: f64,
    n_slices: usize,
) -> Result<OptimalPulseReport, String> {
    if n_slices == 0 || !duration_ns.is_finite() || duration_ns <= 0.0 || !zz_ghz.is_finite() {
        return Err("Invalid 6-level coupled-transmon optimal control parameters".into());
    }
    let alpha = -TAU * 0.280;
    let zeta = TAU * zz_ghz;
    let dt = duration_ns / (n_slices as f64);
    let u_max = 2.2_f64;

    // Basis: [00, 01, 10, 11, 02, 20]
    let h0 = QObj::diagonal(
        vec![6],
        vec![
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::from_re(zeta),
            QComplex::from_re(alpha),
            QComplex::from_re(alpha),
        ],
    )?;
    let hz1 = QObj::diagonal(
        vec![6],
        vec![
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::from_re(2.0),
        ],
    )?;
    let hz2 = QObj::diagonal(
        vec![6],
        vec![
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::from_re(2.0),
            QComplex::ZERO,
        ],
    )?;
    let mut hj_data = vec![QComplex::ZERO; 36];
    let s2 = 2.0_f64.sqrt();
    // |01> <-> |10>
    hj_data[6 + 2] = QComplex::ONE;
    hj_data[2 * 6 + 1] = QComplex::ONE;
    // sqrt(2) (|11> <-> |02>, |11> <-> |20>)
    hj_data[3 * 6 + 4] = QComplex::from_re(s2);
    hj_data[4 * 6 + 3] = QComplex::from_re(s2);
    hj_data[3 * 6 + 5] = QComplex::from_re(s2);
    hj_data[5 * 6 + 3] = QComplex::from_re(s2);
    let hj = QObj::dense(vec![6], hj_data)?;

    let mut t_data = vec![QComplex::ZERO; 36];
    t_data[0] = QComplex::ONE;
    t_data[4 * 6 + 4] = QComplex::ONE;
    t_data[5 * 6 + 5] = QComplex::ONE;
    let mut u0 = vec![0.0_f64; 3 * n_slices];
    match kind {
        TwoQubitTargetKind::Cz => {
            t_data[6 + 1] = QComplex::ONE;
            t_data[2 * 6 + 2] = QComplex::ONE;
            t_data[3 * 6 + 3] = QComplex::from_re(-1.0);
            // Bring |11> near |02> with smooth flux ramp + tunable coupling pulse.
            for k in 0..n_slices {
                let s = (PI * (k as f64 + 0.5) / n_slices as f64).sin();
                u0[k] = (-0.95 * alpha * s * s).clamp(-u_max, u_max);
                u0[n_slices + k] =
                    (0.04 * (TAU * k as f64 / n_slices as f64).sin()).clamp(-u_max, u_max);
                u0[2 * n_slices + k] = (0.14 * s).clamp(-u_max, u_max);
            }
        }
        TwoQubitTargetKind::Iswap => {
            t_data[6 + 2] = QComplex::I;
            t_data[2 * 6 + 1] = QComplex::I;
            t_data[3 * 6 + 3] = QComplex::ONE;
            // Half-pi XY exchange pulse + symmetry-breaking detuning to cancel static ZZ.
            let j_amp = PI / duration_ns;
            for k in 0..n_slices {
                let s = (PI * (k as f64 + 0.5) / n_slices as f64).sin();
                u0[k] = (0.25 * s * s).clamp(-u_max, u_max);
                u0[n_slices + k] = (0.25 * s * s).clamp(-u_max, u_max);
                u0[2 * n_slices + k] = (j_amp * (1.57 * s)).clamp(-u_max, u_max);
            }
        }
    }
    let u_target = QObj::dense(vec![6], t_data)?;

    let prob = GrapeProblem {
        h_drift: h0,
        h_controls: vec![hz1, hz2, hj],
        u_target,
        comp_indices: vec![0, 1, 2, 3],
        dt,
        n_slices,
        u_max,
        filter_kernel: vec![1.0],
        leakage_weight: 0.35,
        smoothness_weight: 1e-4,
        robustness_ensemble: vec![],
        detune_op: None,
    };

    let bounds = vec![ParamBound::new(-u_max, u_max); u0.len()];
    let out = lbfgs_b_minimize(
        |u| {
            let (j, g, _, _) = evaluate_grape_objective(&prob, u)?;
            Ok((j, g))
        },
        &u0,
        &bounds,
        LbfgsbOpts {
            max_iter: 160,
            history_m: 14,
            grad_tol: 1e-8,
            f_tol: 1e-12,
        },
    )?;

    let mut eval_p = prob.clone();
    eval_p.smoothness_weight = 0.0;
    let (_, _, f_nom, l1_nom) = evaluate_grape_objective(&eval_p, &out.x)?;
    let max_abs = out.x.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    let c0 = out.x[..n_slices].to_vec();
    let c1 = out.x[n_slices..2 * n_slices].to_vec();
    let c2 = out.x[2 * n_slices..3 * n_slices].to_vec();
    let gate_name = match kind {
        TwoQubitTargetKind::Cz => "cz_6lvl",
        TwoQubitTargetKind::Iswap => "iswap_6lvl",
    };
    let qasm = export_optimal_control_qasm3(gate_name, 0, 5.2, dt, &c0, &c2)?;

    Ok(OptimalPulseReport {
        gate_name: gate_name.into(),
        method: "GRAPE-LBFGSB-6LVL".into(),
        n_controls: 3,
        n_slices,
        dt_ns: dt,
        u_max,
        max_abs_control: max_abs,
        gate_fidelity: f_nom,
        leakage_l1: l1_nom,
        worst_case_robust_fidelity: f_nom,
        iterations: out.iterations,
        controls: vec![c0, c1, c2],
        openpulse_qasm3: qasm.qasm3,
    })
}

// ---------------------------------------------------------------------------
// Internal Dense Complex Matrix Helpers
// ---------------------------------------------------------------------------

fn dense_mul_c(a: &[QComplex], b: &[QComplex], d: usize, out: &mut [QComplex]) {
    out.fill(QComplex::ZERO);
    for r in 0..d {
        for m in 0..d {
            let av = a[r * d + m];
            if av.norm_sq() == 0.0 {
                continue;
            }
            for c in 0..d {
                out[r * d + c] = out[r * d + c].c_add(av.c_mul(b[m * d + c]));
            }
        }
    }
}

fn dense_mul_dag_a(a: &[QComplex], b: &[QComplex], d: usize, out: &mut [QComplex]) {
    out.fill(QComplex::ZERO);
    for m in 0..d {
        for r in 0..d {
            let av = a[m * d + r].conj();
            if av.norm_sq() == 0.0 {
                continue;
            }
            for c in 0..d {
                out[r * d + c] = out[r * d + c].c_add(av.c_mul(b[m * d + c]));
            }
        }
    }
}

fn dense_mul_dag_b(a: &[QComplex], b: &[QComplex], d: usize, out: &mut [QComplex]) {
    out.fill(QComplex::ZERO);
    for r in 0..d {
        for c in 0..d {
            let mut s = QComplex::ZERO;
            for m in 0..d {
                s = s.c_add(a[r * d + m].c_mul(b[c * d + m].conj()));
            }
            out[r * d + c] = s;
        }
    }
}
