//! TODO V2-1.3 — Pure-Rust Alternating-Frequency-Time (AFT) Harmonic Balance RF Solver.
//!
//! Solves periodic steady-state nonlinear RF circuits directly in the real Fourier basis:
//!   `v(t) = a_0 + sum_{k=1..H} [ a_k cos(k * w0 * t) + b_k sin(k * w0 * t) ]`
//! with alias-free oversampling `N_t = max(4*H + 2, 16)`.
//!
//! Linear R/L/C elements and sinusoidal sources are stamped directly in frequency domain;
//! nonlinear diodes (with depletion + diffusion junction charge `dQ/dt`) and BSIM4 /
//! Shichman-Hodges MOSFETs (with charge-conserving `Qg/Qd/Qs`) are evaluated in the time
//! domain and projected back with exact AFT Jacobian blocks:
//!   `J_nl = Gamma * diag(g_t) * Gamma_inv + Omega * Gamma * diag(c_t) * Gamma_inv`.

use crate::bsim::{self, BsimModelId, MosfetModel, OperatingCondition};
use crate::devices::{
    diode_current_and_conductance, diode_junction_charge_cap, DiodeJunctionCapParams, DiodeParams,
};
use crate::mosfet::{operating_point as sh_op, MosfetParams, MosfetType};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::PI;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbResistor {
    pub label: String,
    pub node_a: usize,
    pub node_b: usize,
    pub r_ohm: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbCapacitor {
    pub label: String,
    pub node_a: usize,
    pub node_b: usize,
    pub c_f: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbInductor {
    pub label: String,
    pub node_a: usize,
    pub node_b: usize,
    pub l_h: f64,
    #[serde(default = "default_ind_rs")]
    pub r_series_ohm: f64,
}

fn default_ind_rs() -> f64 {
    1e-3
}

/// Sinusoidal RF source with series impedance `r_series_ohm` (Thevenin -> Norton stamp):
/// `v_s(t) = v_dc + v_cos1 * cos(w0*t) + v_sin1 * sin(w0*t)` plus optional extra harmonics.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbRfSource {
    pub label: String,
    pub node_pos: usize,
    pub node_neg: usize,
    pub r_series_ohm: f64,
    pub v_dc: f64,
    pub v_cos1: f64,
    #[serde(default)]
    pub v_sin1: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbDiode {
    pub label: String,
    pub anode: usize,
    pub cathode: usize,
    #[serde(default = "default_diode_is")]
    pub is_a: f64,
    #[serde(default = "default_diode_n")]
    pub n: f64,
    #[serde(default = "default_diode_rs")]
    pub rs_ohm: f64,
    #[serde(default)]
    pub junction_cap: Option<DiodeJunctionCapParams>,
}

fn default_diode_is() -> f64 {
    2.52e-9
}
fn default_diode_n() -> f64 {
    1.752
}
fn default_diode_rs() -> f64 {
    0.568
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbMosfet {
    pub label: String,
    pub gate: usize,
    pub drain: usize,
    pub source: usize,
    pub is_pmos: bool,
    pub w_um: f64,
    pub l_um: f64,
    /// Optional BSIM model ID (`"sky130_nfet_01v8"` / `"sky130_pfet_01v8"`). `None` uses Shichman-Hodges.
    #[serde(default)]
    pub bsim_model: Option<String>,
    #[serde(default = "default_mos_vth")]
    pub vth_v: f64,
    #[serde(default = "default_mos_kp")]
    pub kp_a_per_v2: f64,
}

fn default_mos_vth() -> f64 {
    0.55
}
fn default_mos_kp() -> f64 {
    1.2e-3
}

/// Complete RF Harmonic Balance circuit specification (node 0 = GND).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbCircuitSpec {
    pub name: String,
    /// Node names with index 0 = ground (`"gnd"`).
    pub node_names: Vec<String>,
    pub fundamental_hz: f64,
    pub harmonics: usize,
    #[serde(default)]
    pub resistors: Vec<HbResistor>,
    #[serde(default)]
    pub capacitors: Vec<HbCapacitor>,
    #[serde(default)]
    pub inductors: Vec<HbInductor>,
    #[serde(default)]
    pub rf_sources: Vec<HbRfSource>,
    #[serde(default)]
    pub diodes: Vec<HbDiode>,
    #[serde(default)]
    pub mosfets: Vec<HbMosfet>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbOptions {
    pub max_newton_iters: usize,
    pub residual_tol: f64,
    pub gmin: f64,
    pub max_step_v: f64,
}

impl Default for HbOptions {
    fn default() -> Self {
        Self {
            max_newton_iters: 60,
            residual_tol: 1e-10,
            gmin: 1e-12,
            max_step_v: 0.75,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HbHarmonicBin {
    pub harmonic: usize,
    pub freq_hz: f64,
    pub cos_v: f64,
    pub sin_v: f64,
    pub mag_v: f64,
    pub phase_deg: f64,
    pub power_dbm_50ohm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeHarmonicSpectrum {
    pub node: String,
    pub dc_v: f64,
    pub harmonics: Vec<HbHarmonicBin>,
    pub thd_pct: f64,
    pub v_min_v: f64,
    pub v_max_v: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarmonicBalanceReport {
    pub circuit_name: String,
    pub fundamental_hz: f64,
    pub harmonics: usize,
    pub time_samples: usize,
    pub converged: bool,
    pub iterations: usize,
    pub residual_norm: f64,
    pub spectra: BTreeMap<String, NodeHarmonicSpectrum>,
}

struct DftPlan {
    h: usize,
    m_coeffs: usize,
    n_t: usize,
    /// `gamma[row * n_t + t]` maps time samples -> Fourier coefficients.
    gamma: Vec<f64>,
    /// `gamma_inv[t * m_coeffs + col]` maps Fourier coefficients -> time samples.
    gamma_inv: Vec<f64>,
}

impl DftPlan {
    fn new(h: usize) -> Self {
        let m_coeffs = 2 * h + 1;
        let n_t = (4 * h + 2).max(16);
        let mut gamma = vec![0.0; m_coeffs * n_t];
        let mut gamma_inv = vec![0.0; n_t * m_coeffs];

        for t in 0..n_t {
            let theta = 2.0 * PI * (t as f64) / (n_t as f64);
            gamma_inv[t * m_coeffs] = 1.0;
            gamma[t] = 1.0 / (n_t as f64);
            for k in 1..=h {
                let c = ((k as f64) * theta).cos();
                let s = ((k as f64) * theta).sin();
                gamma_inv[t * m_coeffs + (2 * k - 1)] = c;
                gamma_inv[t * m_coeffs + (2 * k)] = s;
                gamma[(2 * k - 1) * n_t + t] = (2.0 / (n_t as f64)) * c;
                gamma[(2 * k) * n_t + t] = (2.0 / (n_t as f64)) * s;
            }
        }
        Self {
            h,
            m_coeffs,
            n_t,
            gamma,
            gamma_inv,
        }
    }

    fn idft(&self, freq: &[f64], time_out: &mut [f64]) {
        for (t, out_val) in time_out.iter_mut().enumerate().take(self.n_t) {
            let row = t * self.m_coeffs;
            let mut sum = 0.0;
            for (c, &fc) in freq.iter().enumerate().take(self.m_coeffs) {
                sum += self.gamma_inv[row + c] * fc;
            }
            *out_val = sum;
        }
    }

    fn dft(&self, time: &[f64], freq_out: &mut [f64]) {
        for (r, out_val) in freq_out.iter_mut().enumerate().take(self.m_coeffs) {
            let row = r * self.n_t;
            let mut sum = 0.0;
            for (t, &tv) in time.iter().enumerate().take(self.n_t) {
                sum += self.gamma[row + t] * tv;
            }
            *out_val = sum;
        }
    }

    /// Compute frequency-domain AFT Jacobian block `Y = Gamma * diag(g_t) * Gamma_inv + Omega * Gamma * diag(c_t) * Gamma_inv`.
    fn aft_block(&self, w0: f64, g_t: &[f64], c_t: &[f64], out: &mut [f64]) {
        let m = self.m_coeffs;
        let nt = self.n_t;
        out.fill(0.0);

        // Conduction part: G_mat = Gamma * diag(g_t) * Gamma_inv
        for r in 0..m {
            let gr = r * nt;
            for c in 0..m {
                let mut sum = 0.0;
                for t in 0..nt {
                    sum += self.gamma[gr + t] * g_t[t] * self.gamma_inv[t * m + c];
                }
                out[r * m + c] = sum;
            }
        }

        // Reactive charge part: Omega * (Gamma * diag(c_t) * Gamma_inv)
        if c_t.iter().any(|&v| v.abs() > 1e-24) {
            for k in 1..=self.h {
                let kw = (k as f64) * w0;
                let ra = 2 * k - 1;
                let rb = 2 * k;
                let gra = ra * nt;
                let grb = rb * nt;
                for c in 0..m {
                    let mut c_a = 0.0;
                    let mut c_b = 0.0;
                    for t in 0..nt {
                        let iv = self.gamma_inv[t * m + c] * c_t[t];
                        c_a += self.gamma[gra + t] * iv;
                        c_b += self.gamma[grb + t] * iv;
                    }
                    // (Omega @ C)[ra, c] = +k*w0 * C[rb, c]
                    // (Omega @ C)[rb, c] = -k*w0 * C[ra, c]
                    out[ra * m + c] += kw * c_b;
                    out[rb * m + c] -= kw * c_a;
                }
            }
        }
    }
}

fn dense_solve_pivoted(a: &mut [f64], b: &mut [f64], n: usize) -> Option<Vec<f64>> {
    for k in 0..n {
        let mut piv_row = k;
        let mut piv_val = a[k * n + k].abs();
        for i in (k + 1)..n {
            let v = a[i * n + k].abs();
            if v > piv_val {
                piv_val = v;
                piv_row = i;
            }
        }
        if !piv_val.is_finite() || piv_val < 1e-18 {
            return None;
        }
        if piv_row != k {
            for j in k..n {
                a.swap(k * n + j, piv_row * n + j);
            }
            b.swap(k, piv_row);
        }
        let diag = a[k * n + k];
        for i in (k + 1)..n {
            let factor = a[i * n + k] / diag;
            if factor == 0.0 {
                continue;
            }
            for j in (k + 1)..n {
                a[i * n + j] -= factor * a[k * n + j];
            }
            b[i] -= factor * b[k];
        }
    }
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let mut sum = b[i];
        for j in (i + 1)..n {
            sum -= a[i * n + j] * x[j];
        }
        let val = sum / a[i * n + i];
        if !val.is_finite() {
            return None;
        }
        x[i] = val;
    }
    Some(x)
}

fn resolve_bsim_id(name: &str) -> Result<BsimModelId, String> {
    match name {
        "sky130_nfet_01v8" | "sky130_fd_pr__nfet_01v8" => Ok(BsimModelId::Sky130aNfet01v8),
        "sky130_pfet_01v8" | "sky130_fd_pr__pfet_01v8" => Ok(BsimModelId::Sky130aPfet01v8),
        "freepdk45_nfet" => Ok(BsimModelId::FreePdk45Nfet),
        "freepdk45_pfet" => Ok(BsimModelId::FreePdk45Pfet),
        other => Err(format!(
            "unsupported BSIM model '{other}' in HarmonicBalance"
        )),
    }
}

/// Evaluate one MOSFET's terminal currents `(i_d, i_s)` and terminal charges `(q_g, q_d, q_s)`
/// (positive current flows INTO the terminal).
fn eval_hb_mosfet(
    m: &HbMosfet,
    bsim_id: Option<BsimModelId>,
    vg: f64,
    vd: f64,
    vs: f64,
) -> (f64, f64, f64, f64, f64) {
    if let Some(id) = bsim_id {
        let p = bsim::profile(id);
        let cond = OperatingCondition::nominal_for(id);
        if let Ok(op) = bsim::operating_point_at_condition(p, vg, vd, vs, m.w_um, m.l_um, &cond) {
            let (id_in, is_in) = if op.in_is_drain {
                (op.i, -op.i)
            } else {
                (-op.i, op.i)
            };
            let (vgs_eff, vds_eff, sign_q) = if m.is_pmos {
                ((vs - vg).max(0.0), (vs - vd).max(0.0), -1.0)
            } else {
                ((vg - vs).max(0.0), (vd - vs).max(0.0), 1.0)
            };
            let (qg, qd, qs) = bsim::terminal_charges(p, vgs_eff, vds_eff, m.w_um, m.l_um)
                .unwrap_or((0.0, 0.0, 0.0));
            return (id_in, is_in, sign_q * qg, sign_q * qd, sign_q * qs);
        }
    }
    let mp = MosfetParams {
        mosfet_type: if m.is_pmos {
            MosfetType::P
        } else {
            MosfetType::N
        },
        vth: m.vth_v,
        kp: m.kp_a_per_v2,
        lambda: 0.02,
        w_um: m.w_um,
        l_um: m.l_um,
        model: MosfetModel::ShichmanHodges,
    };
    let op = sh_op(&mp, vg, vd, vs);
    let (id_in, is_in) = if op.in_is_drain {
        (op.i, -op.i)
    } else {
        (-op.i, op.i)
    };
    (id_in, is_in, 0.0, 0.0, 0.0)
}

/// Solve an RF circuit in periodic steady state via Alternating-Frequency-Time Harmonic Balance.
pub fn solve_harmonic_balance(
    spec: &HbCircuitSpec,
    opts: &HbOptions,
) -> Result<HarmonicBalanceReport, String> {
    if !spec.fundamental_hz.is_finite() || spec.fundamental_hz <= 0.0 {
        return Err("HarmonicBalance: fundamental_hz must be finite and > 0".into());
    }
    if spec.harmonics == 0 || spec.harmonics > 31 {
        return Err("HarmonicBalance: harmonics must be in 1..=31".into());
    }
    let n_nodes = spec.node_names.len();
    if !(2..=32).contains(&n_nodes) {
        return Err(format!(
            "HarmonicBalance: node count {n_nodes} must be in 2..=32"
        ));
    }

    let mut bsim_ids = Vec::with_capacity(spec.mosfets.len());
    for mos in &spec.mosfets {
        match &mos.bsim_model {
            Some(name) => bsim_ids.push(Some(resolve_bsim_id(name)?)),
            None => bsim_ids.push(None),
        }
    }

    let plan = DftPlan::new(spec.harmonics);
    let m = plan.m_coeffs;
    let nv = n_nodes - 1;
    let total_dim = nv * m;
    let w0 = 2.0 * PI * spec.fundamental_hz;

    let mut x = vec![0.0; total_dim];
    let mut f_vec = vec![0.0; total_dim];
    let mut jac = vec![0.0; total_dim * total_dim];

    let mut v1_t = vec![0.0; plan.n_t];
    let mut v2_t = vec![0.0; plan.n_t];
    let mut v3_t = vec![0.0; plan.n_t];
    let mut i_t = vec![0.0; plan.n_t];
    let mut g_t = vec![0.0; plan.n_t];
    let mut q_t = vec![0.0; plan.n_t];
    let mut c_t = vec![0.0; plan.n_t];
    let mut i_f = vec![0.0; m];
    let mut q_f = vec![0.0; m];
    let mut y_blk = vec![0.0; m * m];

    let stamp_block =
        |jac: &mut [f64], row_node: usize, col_node: usize, blk: &[f64], sign: f64| {
            if row_node == 0 || col_node == 0 {
                return;
            }
            let r0 = (row_node - 1) * m;
            let c0 = (col_node - 1) * m;
            for r in 0..m {
                let row_off = (r0 + r) * total_dim + c0;
                let b_off = r * m;
                for c in 0..m {
                    jac[row_off + c] += sign * blk[b_off + c];
                }
            }
        };

    let stamp_kcl_freq = |f_vec: &mut [f64], na: usize, nb: usize, cur: &[f64]| {
        if na != 0 {
            let r0 = (na - 1) * m;
            for k in 0..m {
                f_vec[r0 + k] += cur[k];
            }
        }
        if nb != 0 {
            let r0 = (nb - 1) * m;
            for k in 0..m {
                f_vec[r0 + k] -= cur[k];
            }
        }
    };

    let mut converged = false;
    let mut iters_used = 0usize;
    let mut res_norm = f64::INFINITY;

    for iter in 1..=opts.max_newton_iters {
        iters_used = iter;
        f_vec.fill(0.0);
        jac.fill(0.0);

        // 1. Gmin on every node & harmonic for nonsingular DC/harmonic diagonal
        for r in 0..total_dim {
            f_vec[r] += opts.gmin * x[r];
            jac[r * total_dim + r] += opts.gmin;
        }

        // 2. Linear Resistors
        for res in &spec.resistors {
            let g = 1.0 / res.r_ohm.max(1e-9);
            for k in 0..m {
                let va = if res.node_a == 0 {
                    0.0
                } else {
                    x[(res.node_a - 1) * m + k]
                };
                let vb = if res.node_b == 0 {
                    0.0
                } else {
                    x[(res.node_b - 1) * m + k]
                };
                let i = g * (va - vb);
                if res.node_a != 0 {
                    let ra = (res.node_a - 1) * m + k;
                    f_vec[ra] += i;
                    jac[ra * total_dim + ra] += g;
                }
                if res.node_b != 0 {
                    let rb = (res.node_b - 1) * m + k;
                    f_vec[rb] -= i;
                    jac[rb * total_dim + rb] += g;
                }
                if res.node_a != 0 && res.node_b != 0 {
                    let ra = (res.node_a - 1) * m + k;
                    let rb = (res.node_b - 1) * m + k;
                    jac[ra * total_dim + rb] -= g;
                    jac[rb * total_dim + ra] -= g;
                }
            }
        }

        // 3. Linear Capacitors: I_ak = +k*w0*C*V_bk, I_bk = -k*w0*C*V_ak
        for cap in &spec.capacitors {
            for k in 1..=spec.harmonics {
                let wc = (k as f64) * w0 * cap.c_f;
                let ka = 2 * k - 1;
                let kb = 2 * k;
                let v_ak = (if cap.node_a == 0 {
                    0.0
                } else {
                    x[(cap.node_a - 1) * m + ka]
                }) - (if cap.node_b == 0 {
                    0.0
                } else {
                    x[(cap.node_b - 1) * m + ka]
                });
                let v_bk = (if cap.node_a == 0 {
                    0.0
                } else {
                    x[(cap.node_a - 1) * m + kb]
                }) - (if cap.node_b == 0 {
                    0.0
                } else {
                    x[(cap.node_b - 1) * m + kb]
                });
                let i_ak = wc * v_bk;
                let i_bk = -wc * v_ak;
                if cap.node_a != 0 {
                    let r_a = (cap.node_a - 1) * m;
                    f_vec[r_a + ka] += i_ak;
                    f_vec[r_a + kb] += i_bk;
                    jac[(r_a + ka) * total_dim + (r_a + kb)] += wc;
                    jac[(r_a + kb) * total_dim + (r_a + ka)] -= wc;
                }
                if cap.node_b != 0 {
                    let r_b = (cap.node_b - 1) * m;
                    f_vec[r_b + ka] -= i_ak;
                    f_vec[r_b + kb] -= i_bk;
                    jac[(r_b + ka) * total_dim + (r_b + kb)] += wc;
                    jac[(r_b + kb) * total_dim + (r_b + ka)] -= wc;
                }
                if cap.node_a != 0 && cap.node_b != 0 {
                    let r_a = (cap.node_a - 1) * m;
                    let r_b = (cap.node_b - 1) * m;
                    jac[(r_a + ka) * total_dim + (r_b + kb)] -= wc;
                    jac[(r_a + kb) * total_dim + (r_b + ka)] += wc;
                    jac[(r_b + ka) * total_dim + (r_a + kb)] -= wc;
                    jac[(r_b + kb) * total_dim + (r_a + ka)] += wc;
                }
            }
        }

        // 4. Linear Inductors (with series resistance Rs): exact 2x2 harmonic admittance
        for ind in &spec.inductors {
            let rs = ind.r_series_ohm.max(1e-6);
            // DC component (k = 0)
            let g_dc = 1.0 / rs;
            let v0 = (if ind.node_a == 0 {
                0.0
            } else {
                x[(ind.node_a - 1) * m]
            }) - (if ind.node_b == 0 {
                0.0
            } else {
                x[(ind.node_b - 1) * m]
            });
            if ind.node_a != 0 {
                let ra = (ind.node_a - 1) * m;
                f_vec[ra] += g_dc * v0;
                jac[ra * total_dim + ra] += g_dc;
            }
            if ind.node_b != 0 {
                let rb = (ind.node_b - 1) * m;
                f_vec[rb] -= g_dc * v0;
                jac[rb * total_dim + rb] += g_dc;
            }
            if ind.node_a != 0 && ind.node_b != 0 {
                let ra = (ind.node_a - 1) * m;
                let rb = (ind.node_b - 1) * m;
                jac[ra * total_dim + rb] -= g_dc;
                jac[rb * total_dim + ra] -= g_dc;
            }
            // Harmonics k = 1..H
            for k in 1..=spec.harmonics {
                let xl = (k as f64) * w0 * ind.l_h;
                let denom = rs * rs + xl * xl;
                let gr = rs / denom;
                let gx = xl / denom;
                let ka = 2 * k - 1;
                let kb = 2 * k;
                let v_ak = (if ind.node_a == 0 {
                    0.0
                } else {
                    x[(ind.node_a - 1) * m + ka]
                }) - (if ind.node_b == 0 {
                    0.0
                } else {
                    x[(ind.node_b - 1) * m + ka]
                });
                let v_bk = (if ind.node_a == 0 {
                    0.0
                } else {
                    x[(ind.node_a - 1) * m + kb]
                }) - (if ind.node_b == 0 {
                    0.0
                } else {
                    x[(ind.node_b - 1) * m + kb]
                });
                // I_ak = gr * V_ak - gx * V_bk; I_bk = gx * V_ak + gr * V_bk
                let i_ak = gr * v_ak - gx * v_bk;
                let i_bk = gx * v_ak + gr * v_bk;
                let pairs = [(ind.node_a, 1.0), (ind.node_b, -1.0)];
                for &(rn, sr) in &pairs {
                    if rn == 0 {
                        continue;
                    }
                    let r0 = (rn - 1) * m;
                    f_vec[r0 + ka] += sr * i_ak;
                    f_vec[r0 + kb] += sr * i_bk;
                    for &(cn, sc) in &pairs {
                        if cn == 0 {
                            continue;
                        }
                        let c0 = (cn - 1) * m;
                        let s = sr * sc;
                        jac[(r0 + ka) * total_dim + (c0 + ka)] += s * gr;
                        jac[(r0 + ka) * total_dim + (c0 + kb)] += s * (-gx);
                        jac[(r0 + kb) * total_dim + (c0 + ka)] += s * gx;
                        jac[(r0 + kb) * total_dim + (c0 + kb)] += s * gr;
                    }
                }
            }
        }

        // 5. RF Sources (Norton equivalent: current leaving pos into neg = (V_pos - V_neg - V_src)/Rs)
        for src in &spec.rf_sources {
            let g = 1.0 / src.r_series_ohm.max(1e-6);
            for k in 0..m {
                let vs_k = if k == 0 {
                    src.v_dc
                } else if k == 1 {
                    src.v_cos1
                } else if k == 2 {
                    src.v_sin1
                } else {
                    0.0
                };
                let vp = if src.node_pos == 0 {
                    0.0
                } else {
                    x[(src.node_pos - 1) * m + k]
                };
                let vn = if src.node_neg == 0 {
                    0.0
                } else {
                    x[(src.node_neg - 1) * m + k]
                };
                let i = g * (vp - vn - vs_k);
                if src.node_pos != 0 {
                    let rp = (src.node_pos - 1) * m + k;
                    f_vec[rp] += i;
                    jac[rp * total_dim + rp] += g;
                }
                if src.node_neg != 0 {
                    let rn = (src.node_neg - 1) * m + k;
                    f_vec[rn] -= i;
                    jac[rn * total_dim + rn] += g;
                }
                if src.node_pos != 0 && src.node_neg != 0 {
                    let rp = (src.node_pos - 1) * m + k;
                    let rn = (src.node_neg - 1) * m + k;
                    jac[rp * total_dim + rn] -= g;
                    jac[rn * total_dim + rp] -= g;
                }
            }
        }

        // 6. Nonlinear RF Diodes (AFT conduction + nonlinear junction charge dQ/dt)
        for d in &spec.diodes {
            let dp = DiodeParams {
                is_a: d.is_a,
                n: d.n,
                rs_ohm: d.rs_ohm,
                ..DiodeParams::default()
            };
            if d.anode == 0 {
                v1_t.fill(0.0);
            } else {
                plan.idft(&x[(d.anode - 1) * m..(d.anode * m)], &mut v1_t);
            }
            if d.cathode == 0 {
                v2_t.fill(0.0);
            } else {
                plan.idft(&x[(d.cathode - 1) * m..(d.cathode * m)], &mut v2_t);
            }
            for t in 0..plan.n_t {
                let vd = v1_t[t] - v2_t[t];
                let (id, gd) = diode_current_and_conductance(&dp, vd);
                i_t[t] = id;
                g_t[t] = gd;
                if let Some(cap) = &d.junction_cap {
                    let (q, c) = diode_junction_charge_cap(cap, vd, id, gd);
                    q_t[t] = q;
                    c_t[t] = c;
                } else {
                    q_t[t] = 0.0;
                    c_t[t] = 0.0;
                }
            }
            plan.dft(&i_t, &mut i_f);
            plan.dft(&q_t, &mut q_f);
            for k in 1..=spec.harmonics {
                let kw = (k as f64) * w0;
                i_f[2 * k - 1] += kw * q_f[2 * k];
                i_f[2 * k] -= kw * q_f[2 * k - 1];
            }
            stamp_kcl_freq(&mut f_vec, d.anode, d.cathode, &i_f);

            plan.aft_block(w0, &g_t, &c_t, &mut y_blk);
            stamp_block(&mut jac, d.anode, d.anode, &y_blk, 1.0);
            stamp_block(&mut jac, d.anode, d.cathode, &y_blk, -1.0);
            stamp_block(&mut jac, d.cathode, d.anode, &y_blk, -1.0);
            stamp_block(&mut jac, d.cathode, d.cathode, &y_blk, 1.0);
        }

        // 7. Nonlinear RF MOSFETs (AFT conduction + charge-conserving Qg/Qd/Qs)
        for (mos, &bsim_id) in spec.mosfets.iter().zip(bsim_ids.iter()) {
            if mos.gate == 0 {
                v1_t.fill(0.0);
            } else {
                plan.idft(&x[(mos.gate - 1) * m..(mos.gate * m)], &mut v1_t);
            }
            if mos.drain == 0 {
                v2_t.fill(0.0);
            } else {
                plan.idft(&x[(mos.drain - 1) * m..(mos.drain * m)], &mut v2_t);
            }
            if mos.source == 0 {
                v3_t.fill(0.0);
            } else {
                plan.idft(&x[(mos.source - 1) * m..(mos.source * m)], &mut v3_t);
            }

            let mut id_t = vec![0.0; plan.n_t];
            let mut is_t = vec![0.0; plan.n_t];
            let mut qg_t = vec![0.0; plan.n_t];
            let mut qd_t = vec![0.0; plan.n_t];
            let mut qs_t = vec![0.0; plan.n_t];
            for t in 0..plan.n_t {
                let (id, is_, qg, qd, qs) = eval_hb_mosfet(mos, bsim_id, v1_t[t], v2_t[t], v3_t[t]);
                id_t[t] = id;
                is_t[t] = is_;
                qg_t[t] = qg;
                qd_t[t] = qd;
                qs_t[t] = qs;
            }
            // Stamp terminal frequency-domain KCL currents (conduction + dQ/dt)
            let stamp_term = |f_vec: &mut [f64],
                              node: usize,
                              it_opt: Option<&[f64]>,
                              qt: &[f64],
                              i_f: &mut [f64],
                              q_f: &mut [f64]| {
                if node == 0 {
                    return;
                }
                if let Some(it) = it_opt {
                    plan.dft(it, i_f);
                } else {
                    i_f.fill(0.0);
                }
                plan.dft(qt, q_f);
                for k in 1..=spec.harmonics {
                    let kw = (k as f64) * w0;
                    i_f[2 * k - 1] += kw * q_f[2 * k];
                    i_f[2 * k] -= kw * q_f[2 * k - 1];
                }
                let r0 = (node - 1) * m;
                for k in 0..m {
                    f_vec[r0 + k] += i_f[k];
                }
            };
            stamp_term(&mut f_vec, mos.gate, None, &qg_t, &mut i_f, &mut q_f);
            stamp_term(
                &mut f_vec,
                mos.drain,
                Some(&id_t),
                &qd_t,
                &mut i_f,
                &mut q_f,
            );
            stamp_term(
                &mut f_vec,
                mos.source,
                Some(&is_t),
                &qs_t,
                &mut i_f,
                &mut q_f,
            );

            // Central-difference time-domain partials for exact 3x3 AFT Jacobian blocks
            let h_fd = 1e-5;
            let term_nodes = [mos.gate, mos.drain, mos.source];
            for (col_idx, &col_node) in term_nodes.iter().enumerate() {
                if col_node == 0 {
                    continue;
                }
                let mut g_col = [
                    vec![0.0; plan.n_t],
                    vec![0.0; plan.n_t],
                    vec![0.0; plan.n_t],
                ];
                let mut c_col = [
                    vec![0.0; plan.n_t],
                    vec![0.0; plan.n_t],
                    vec![0.0; plan.n_t],
                ];
                for t in 0..plan.n_t {
                    let (dg, dd, ds) = match col_idx {
                        0 => (h_fd, 0.0, 0.0),
                        1 => (0.0, h_fd, 0.0),
                        _ => (0.0, 0.0, h_fd),
                    };
                    let (idp, isp, qgp, qdp, qsp) =
                        eval_hb_mosfet(mos, bsim_id, v1_t[t] + dg, v2_t[t] + dd, v3_t[t] + ds);
                    let (idm, ism, qgm, qdm, qsm) =
                        eval_hb_mosfet(mos, bsim_id, v1_t[t] - dg, v2_t[t] - dd, v3_t[t] - ds);
                    let inv2h = 0.5 / h_fd;
                    g_col[1][t] = (idp - idm) * inv2h;
                    g_col[2][t] = (isp - ism) * inv2h;
                    c_col[0][t] = (qgp - qgm) * inv2h;
                    c_col[1][t] = (qdp - qdm) * inv2h;
                    c_col[2][t] = (qsp - qsm) * inv2h;
                }
                for (row_idx, &row_node) in term_nodes.iter().enumerate() {
                    if row_node == 0 {
                        continue;
                    }
                    plan.aft_block(w0, &g_col[row_idx], &c_col[row_idx], &mut y_blk);
                    stamp_block(&mut jac, row_node, col_node, &y_blk, 1.0);
                }
            }
        }

        res_norm = f_vec.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
        if !res_norm.is_finite() {
            return Err("HarmonicBalance: non-finite residual encountered".into());
        }
        if res_norm <= opts.residual_tol {
            converged = true;
            break;
        }

        let mut rhs: Vec<f64> = f_vec.iter().map(|v| -v).collect();
        let dx = dense_solve_pivoted(&mut jac, &mut rhs, total_dim)
            .ok_or_else(|| "HarmonicBalance: singular Jacobian matrix".to_string())?;
        let max_dx = dx.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
        let step_scale = if max_dx > opts.max_step_v {
            opts.max_step_v / max_dx
        } else {
            1.0
        };
        for i in 0..total_dim {
            x[i] += step_scale * dx[i];
        }
    }

    let mut spectra = BTreeMap::new();
    for node_idx in 1..n_nodes {
        let coeffs = &x[(node_idx - 1) * m..(node_idx * m)];
        plan.idft(coeffs, &mut v1_t);
        let v_min = v1_t.iter().copied().fold(f64::INFINITY, f64::min);
        let v_max = v1_t.iter().copied().fold(f64::NEG_INFINITY, f64::max);

        let mut bins = Vec::with_capacity(spec.harmonics);
        let mut h1_mag = 0.0;
        let mut harm_sq_sum = 0.0;
        for k in 1..=spec.harmonics {
            let a_k = coeffs[2 * k - 1];
            let b_k = coeffs[2 * k];
            let mag = a_k.hypot(b_k);
            let phase_deg = (-b_k).atan2(a_k).to_degrees();
            // Peak sinusoid power into 50 Ohm: P = V_peak^2 / (2 * 50) = V_peak^2 / 100
            let p_w = (mag * mag / 100.0).max(1e-24);
            let power_dbm_50ohm = 10.0 * (p_w * 1e3).log10();
            if k == 1 {
                h1_mag = mag;
            } else {
                harm_sq_sum += mag * mag;
            }
            bins.push(HbHarmonicBin {
                harmonic: k,
                freq_hz: (k as f64) * spec.fundamental_hz,
                cos_v: a_k,
                sin_v: b_k,
                mag_v: mag,
                phase_deg,
                power_dbm_50ohm,
            });
        }
        let thd_pct = if h1_mag > 1e-12 {
            100.0 * harm_sq_sum.sqrt() / h1_mag
        } else {
            0.0
        };
        let node_name = spec.node_names[node_idx].clone();
        spectra.insert(
            node_name.clone(),
            NodeHarmonicSpectrum {
                node: node_name,
                dc_v: coeffs[0],
                harmonics: bins,
                thd_pct,
                v_min_v: v_min,
                v_max_v: v_max,
            },
        );
    }

    Ok(HarmonicBalanceReport {
        circuit_name: spec.name.clone(),
        fundamental_hz: spec.fundamental_hz,
        harmonics: spec.harmonics,
        time_samples: plan.n_t,
        converged,
        iterations: iters_used,
        residual_norm: res_norm,
        spectra,
    })
}

/// Built-in 100 MHz nonlinear 1N4148 + 4 pF junction-capacitance RF rectifier preset.
pub fn preset_rf_diode_rectifier_100mhz() -> HbCircuitSpec {
    HbCircuitSpec {
        name: "rf_diode_rectifier_100mhz".into(),
        node_names: vec!["gnd".into(), "rf_in".into(), "vout".into()],
        fundamental_hz: 100e6,
        harmonics: 7,
        resistors: vec![HbResistor {
            label: "R_LOAD".into(),
            node_a: 2,
            node_b: 0,
            r_ohm: 1_000.0,
        }],
        capacitors: vec![HbCapacitor {
            label: "C_LOAD".into(),
            node_a: 2,
            node_b: 0,
            c_f: 50e-12,
        }],
        inductors: vec![],
        rf_sources: vec![HbRfSource {
            label: "V_RF".into(),
            node_pos: 1,
            node_neg: 0,
            r_series_ohm: 50.0,
            v_dc: 0.0,
            v_cos1: 2.0,
            v_sin1: 0.0,
        }],
        diodes: vec![HbDiode {
            label: "D_RF".into(),
            anode: 1,
            cathode: 2,
            is_a: 2.52e-9,
            n: 1.752,
            rs_ohm: 0.568,
            junction_cap: Some(DiodeJunctionCapParams {
                cjo_f: 4.0e-12,
                vj_v: 0.7,
                m_grading: 0.5,
                fc: 0.5,
                tt_s: 0.0,
            }),
        }],
        mosfets: vec![],
    }
}

/// Built-in 1 GHz SKY130A BSIM4 common-source RF amplifier preset.
pub fn preset_sky130_rf_pa_1ghz() -> HbCircuitSpec {
    HbCircuitSpec {
        name: "sky130_rf_pa_1ghz".into(),
        node_names: vec!["gnd".into(), "gate".into(), "drain".into()],
        fundamental_hz: 1.0e9,
        harmonics: 5,
        resistors: vec![],
        capacitors: vec![HbCapacitor {
            label: "C_OUT".into(),
            node_a: 2,
            node_b: 0,
            c_f: 50e-15,
        }],
        inductors: vec![],
        rf_sources: vec![
            HbRfSource {
                label: "V_GATE_RF".into(),
                node_pos: 1,
                node_neg: 0,
                r_series_ohm: 50.0,
                v_dc: 0.95,
                v_cos1: 0.25,
                v_sin1: 0.0,
            },
            HbRfSource {
                label: "V_VDD_LOAD".into(),
                node_pos: 2,
                node_neg: 0,
                r_series_ohm: 1_500.0,
                v_dc: 1.8,
                v_cos1: 0.0,
                v_sin1: 0.0,
            },
        ],
        diodes: vec![],
        mosfets: vec![HbMosfet {
            label: "M_RF".into(),
            gate: 1,
            drain: 2,
            source: 0,
            is_pmos: false,
            w_um: 10.0,
            l_um: 0.15,
            bsim_model: Some("sky130_nfet_01v8".into()),
            vth_v: 0.55,
            kp_a_per_v2: 1.2e-3,
        }],
    }
}

// ============================================================================
// TODO V3-023 — Multi-Tone Harmonic Balance, Matrix-Free GMRES & Autonomous HB
// ============================================================================

/// Frequency truncation strategy for multidimensional Harmonic Balance grids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiToneTruncation {
    /// Rectangular box truncation: |k1| <= K1, |k2| <= K2.
    Box,
    /// Diamond truncation: |k1| + |k2| <= K_max.
    Diamond,
}

/// 2-tone frequency-domain index pair (k1, k2) representing omega = k1*w1 + k2*w2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TwoToneIndex {
    pub k1: i32,
    pub k2: i32,
}

/// Multidimensional 2-tone frequency grid with 2D real-to-complex DFT/IDFT.
#[derive(Debug, Clone)]
pub struct MultiToneGrid {
    pub f1_hz: f64,
    pub f2_hz: f64,
    pub n1: usize,
    pub n2: usize,
    pub truncation: MultiToneTruncation,
    pub bins: Vec<TwoToneIndex>,
}

impl MultiToneGrid {
    /// Construct a 2-tone HB grid with `(k1_max, k2_max)` and oversampled 2D time torus `(n1, n2)`.
    pub fn new_two_tone(
        f1_hz: f64,
        f2_hz: f64,
        k1_max: i32,
        k2_max: i32,
        truncation: MultiToneTruncation,
    ) -> Self {
        let k_max = k1_max.max(k2_max);
        let n1 = ((2 * k1_max + 2) as usize).next_power_of_two().max(8);
        let n2 = ((2 * k2_max + 2) as usize).next_power_of_two().max(8);
        let mut bins = Vec::new();
        // Half-spectrum canonical ordering: (0,0), then k1 > 0 with all k2, and k1 == 0 with k2 > 0
        for k1 in 0..=k1_max {
            let k2_lo = if k1 == 0 { 0 } else { -k2_max };
            for k2 in k2_lo..=k2_max {
                let keep = match truncation {
                    MultiToneTruncation::Box => k1.abs() <= k1_max && k2.abs() <= k2_max,
                    MultiToneTruncation::Diamond => k1.abs() + k2.abs() <= k_max,
                };
                if keep {
                    bins.push(TwoToneIndex { k1, k2 });
                }
            }
        }
        Self {
            f1_hz,
            f2_hz,
            n1,
            n2,
            truncation,
            bins,
        }
    }

    /// Angular frequency `omega_k = 2*pi*(k1*f1 + k2*f2)` in rad/s.
    pub fn omega(&self, idx: TwoToneIndex) -> f64 {
        2.0 * std::f64::consts::PI * ((idx.k1 as f64) * self.f1_hz + (idx.k2 as f64) * self.f2_hz)
    }

    /// Number of real unknowns in the half-spectrum cosine/sine representation:
    /// DC has 1 real unknown; each non-DC bin has 2 real unknowns `(c_cos, c_sin)`.
    pub fn real_dim(&self) -> usize {
        if self.bins.is_empty() {
            0
        } else {
            1 + 2 * (self.bins.len() - 1)
        }
    }

    /// Inverse 2D DFT: synthesize real time-domain waveform on the `n1 x n2` phase torus
    /// from half-spectrum cosine/sine coefficients `x`.
    pub fn idft_2d(&self, x: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0_f64; self.n1 * self.n2];
        let two_pi = 2.0 * std::f64::consts::PI;
        for m1 in 0..self.n1 {
            let phi1 = two_pi * (m1 as f64) / (self.n1 as f64);
            for m2 in 0..self.n2 {
                let phi2 = two_pi * (m2 as f64) / (self.n2 as f64);
                let mut val = x[0];
                for (b, bin) in self.bins.iter().enumerate().skip(1) {
                    let arg = (bin.k1 as f64) * phi1 + (bin.k2 as f64) * phi2;
                    let c = x[1 + 2 * (b - 1)];
                    let s = x[1 + 2 * (b - 1) + 1];
                    val += c * arg.cos() + s * arg.sin();
                }
                out[m1 * self.n2 + m2] = val;
            }
        }
        out
    }

    /// Forward 2D DFT: project real time-domain samples on the `n1 x n2` phase torus
    /// onto half-spectrum cosine/sine coefficients matching `idft_2d`.
    pub fn dft_2d(&self, samples: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0_f64; self.real_dim()];
        let inv_n = 1.0 / ((self.n1 * self.n2) as f64);
        let two_pi = 2.0 * std::f64::consts::PI;

        let mut dc = 0.0_f64;
        for &v in samples {
            dc += v;
        }
        out[0] = dc * inv_n;

        for (b, bin) in self.bins.iter().enumerate().skip(1) {
            let mut acc_c = 0.0_f64;
            let mut acc_s = 0.0_f64;
            for m1 in 0..self.n1 {
                let phi1 = two_pi * (m1 as f64) / (self.n1 as f64);
                for m2 in 0..self.n2 {
                    let phi2 = two_pi * (m2 as f64) / (self.n2 as f64);
                    let arg = (bin.k1 as f64) * phi1 + (bin.k2 as f64) * phi2;
                    let v = samples[m1 * self.n2 + m2];
                    acc_c += v * arg.cos();
                    acc_s += v * arg.sin();
                }
            }
            out[1 + 2 * (b - 1)] = 2.0 * acc_c * inv_n;
            out[1 + 2 * (b - 1) + 1] = 2.0 * acc_s * inv_n;
        }
        out
    }

    /// Peak amplitude `sqrt(c^2 + s^2)` of harmonic bin `(k1, k2)` (handles conjugate sign flip).
    pub fn bin_amplitude(&self, x: &[f64], k1: i32, k2: i32) -> f64 {
        let (tk1, tk2) = if k1 < 0 || (k1 == 0 && k2 < 0) {
            (-k1, -k2)
        } else {
            (k1, k2)
        };
        for (b, bin) in self.bins.iter().enumerate() {
            if bin.k1 == tk1 && bin.k2 == tk2 {
                if b == 0 {
                    return x[0].abs();
                }
                let c = x[1 + 2 * (b - 1)];
                let s = x[1 + 2 * (b - 1) + 1];
                return (c * c + s * s).sqrt();
            }
        }
        0.0
    }
}

/// Matrix-free GMRES solver (Arnoldi + Givens rotations) for `A * x = b`.
/// Used by multi-tone Harmonic Balance when forming dense block-Toeplitz Jacobians is expensive.
pub fn gmres_solve<F>(
    mut matvec: F,
    b: &[f64],
    max_iters: usize,
    tol: f64,
) -> Result<(Vec<f64>, usize, f64), String>
where
    F: FnMut(&[f64]) -> Vec<f64>,
{
    let n = b.len();
    let b_norm = b.iter().map(|v| v * v).sum::<f64>().sqrt();
    if b_norm <= 1e-30 {
        return Ok((vec![0.0; n], 0, 0.0));
    }

    let m_max = max_iters.clamp(1, n);
    let mut v_basis: Vec<Vec<f64>> = Vec::with_capacity(m_max + 1);
    v_basis.push(b.iter().map(|v| v / b_norm).collect());

    let mut h = vec![vec![0.0_f64; m_max]; m_max + 1];
    let mut cs = vec![0.0_f64; m_max];
    let mut sn = vec![0.0_f64; m_max];
    let mut g = vec![0.0_f64; m_max + 1];
    g[0] = b_norm;

    let mut final_k = 0usize;
    let mut rel_res = 1.0_f64;

    for k in 0..m_max {
        let mut w = matvec(&v_basis[k]);
        // Modified Gram-Schmidt orthogonalization
        for i in 0..=k {
            let dot: f64 = w.iter().zip(v_basis[i].iter()).map(|(a, b)| a * b).sum();
            h[i][k] = dot;
            for (wj, &vij) in w.iter_mut().zip(v_basis[i].iter()) {
                *wj -= dot * vij;
            }
        }
        let h_next = w.iter().map(|v| v * v).sum::<f64>().sqrt();
        h[k + 1][k] = h_next;
        if h_next > 1e-30 {
            v_basis.push(w.iter().map(|v| v / h_next).collect());
        } else {
            v_basis.push(vec![0.0; n]);
        }

        // Apply prior Givens rotations to column k
        for i in 0..k {
            let tmp = cs[i] * h[i][k] + sn[i] * h[i + 1][k];
            h[i + 1][k] = -sn[i] * h[i][k] + cs[i] * h[i + 1][k];
            h[i][k] = tmp;
        }

        // Compute new Givens rotation to eliminate h[k+1][k]
        let r = h[k][k].hypot(h[k + 1][k]);
        if r > 1e-30 {
            cs[k] = h[k][k] / r;
            sn[k] = h[k + 1][k] / r;
        } else {
            cs[k] = 1.0;
            sn[k] = 0.0;
        }
        h[k][k] = cs[k] * h[k][k] + sn[k] * h[k + 1][k];
        h[k + 1][k] = 0.0;

        let gk = g[k];
        g[k] = cs[k] * gk;
        g[k + 1] = -sn[k] * gk;

        final_k = k + 1;
        rel_res = g[k + 1].abs() / b_norm;
        if rel_res <= tol || h_next <= 1e-30 {
            break;
        }
    }

    // Back-substitution on upper-triangular H[0..final_k, 0..final_k]
    let mut y = vec![0.0_f64; final_k];
    for i in (0..final_k).rev() {
        let mut s = g[i];
        for j in (i + 1)..final_k {
            s -= h[i][j] * y[j];
        }
        if h[i][i].abs() < 1e-30 {
            return Err("GMRES encountered singular Hessenberg diagonal".to_string());
        }
        y[i] = s / h[i][i];
    }

    let mut x = vec![0.0_f64; n];
    for (k, &yk) in y.iter().enumerate() {
        for (xj, &vkj) in x.iter_mut().zip(v_basis[k].iter()) {
            *xj += yk * vkj;
        }
    }
    Ok((x, final_k, rel_res))
}

/// Specification for a 2-tone nonlinear RF mixer / intermodulation circuit:
/// `g_load * v(t) + c_load * dv/dt + a2 * v(t)^2 + a3 * v(t)^3 = g_load * (a1*cos(w1*t) + a2_in*cos(w2*t))`.
#[derive(Debug, Clone, Copy)]
pub struct TwoToneMixerSpec {
    pub f1_hz: f64,
    pub f2_hz: f64,
    pub amp1_v: f64,
    pub amp2_v: f64,
    pub g_load_s: f64,
    pub c_load_f: f64,
    pub alpha2_a_per_v2: f64,
    pub alpha3_a_per_v3: f64,
    pub r_ref_ohm: f64,
}

/// Result of a 2-tone Harmonic Balance solve with GMRES Jacobian action.
#[derive(Debug, Clone)]
pub struct TwoToneHbResult {
    pub grid: MultiToneGrid,
    pub spectrum: Vec<f64>,
    pub iterations: usize,
    pub residual_inf: f64,
    pub fund1_v: f64,
    pub fund2_v: f64,
    pub if_diff_v: f64,
    pub im3_lower_v: f64,
    pub conversion_gain_db: f64,
    pub iip3_dbm: f64,
}

/// Solve a 2-tone nonlinear RF mixer / intermodulation circuit via Newton-GMRES Harmonic Balance
/// using the exact matrix-free block-Toeplitz Jacobian `J_HB = F * dF/dx * F^{-1} + j*Omega * F * dQ/dx * F^{-1}`.
pub fn solve_two_tone_hb(
    spec: &TwoToneMixerSpec,
    k_max: i32,
    truncation: MultiToneTruncation,
) -> Result<TwoToneHbResult, String> {
    let grid = MultiToneGrid::new_two_tone(spec.f1_hz, spec.f2_hz, k_max, k_max, truncation);
    let dim = grid.real_dim();

    // Build frequency-domain RHS I_src
    let mut rhs_freq = vec![0.0_f64; dim];
    for (b, bin) in grid.bins.iter().enumerate().skip(1) {
        if bin.k1 == 1 && bin.k2 == 0 {
            rhs_freq[1 + 2 * (b - 1)] = spec.g_load_s * spec.amp1_v;
        } else if bin.k1 == 0 && bin.k2 == 1 {
            rhs_freq[1 + 2 * (b - 1)] = spec.g_load_s * spec.amp2_v;
        }
    }

    let eval_residual = |x: &[f64]| -> Vec<f64> {
        let vt = grid.idft_2d(x);
        let it_nl: Vec<f64> = vt
            .iter()
            .map(|&v| spec.alpha2_a_per_v2 * v * v + spec.alpha3_a_per_v3 * v * v * v)
            .collect();
        let i_nl_freq = grid.dft_2d(&it_nl);

        let mut res = vec![0.0_f64; dim];
        // DC component
        res[0] = spec.g_load_s * x[0] + i_nl_freq[0] - rhs_freq[0];
        // Non-DC cosine/sine components: d/dt (c cos(wt) + s sin(wt)) = w*s cos(wt) - w*c sin(wt)
        for (b, &bin) in grid.bins.iter().enumerate().skip(1) {
            let w = grid.omega(bin);
            let idx_c = 1 + 2 * (b - 1);
            let idx_s = idx_c + 1;
            let c = x[idx_c];
            let s = x[idx_s];
            res[idx_c] =
                spec.g_load_s * c + w * spec.c_load_f * s + i_nl_freq[idx_c] - rhs_freq[idx_c];
            res[idx_s] =
                spec.g_load_s * s - w * spec.c_load_f * c + i_nl_freq[idx_s] - rhs_freq[idx_s];
        }
        res
    };

    // Initial guess from linear approximation
    let mut x = vec![0.0_f64; dim];
    for (b, &bin) in grid.bins.iter().enumerate().skip(1) {
        let idx_c = 1 + 2 * (b - 1);
        if bin.k1 == 1 && bin.k2 == 0 {
            x[idx_c] = spec.amp1_v;
        } else if bin.k1 == 0 && bin.k2 == 1 {
            x[idx_c] = spec.amp2_v;
        }
    }

    let mut residual_inf = f64::INFINITY;
    let mut iters = 0usize;

    for iter in 1..=25 {
        iters = iter;
        let res = eval_residual(&x);
        residual_inf = res.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));
        if residual_inf < 1e-12 {
            break;
        }

        // Time-domain instantaneous nonlinear conductance g_nl(t) = di_nl/dv(v(t))
        let vt = grid.idft_2d(&x);
        let gt: Vec<f64> = vt
            .iter()
            .map(|&v| 2.0 * spec.alpha2_a_per_v2 * v + 3.0 * spec.alpha3_a_per_v3 * v * v)
            .collect();

        // Matrix-free block-Toeplitz Jacobian action: J_HB * dx
        let matvec = |dx: &[f64]| -> Vec<f64> {
            let dvt = grid.idft_2d(dx);
            let dit: Vec<f64> = gt.iter().zip(dvt.iter()).map(|(&g, &dv)| g * dv).collect();
            let di_freq = grid.dft_2d(&dit);
            let mut y = vec![0.0_f64; dim];
            y[0] = spec.g_load_s * dx[0] + di_freq[0];
            for (b, &bin) in grid.bins.iter().enumerate().skip(1) {
                let w = grid.omega(bin);
                let idx_c = 1 + 2 * (b - 1);
                let idx_s = idx_c + 1;
                y[idx_c] =
                    spec.g_load_s * dx[idx_c] + w * spec.c_load_f * dx[idx_s] + di_freq[idx_c];
                y[idx_s] =
                    spec.g_load_s * dx[idx_s] - w * spec.c_load_f * dx[idx_c] + di_freq[idx_s];
            }
            y
        };

        let neg_res: Vec<f64> = res.iter().map(|v| -v).collect();
        let (dx, _, _) = gmres_solve(matvec, &neg_res, dim, 1e-12)?;
        for (xi, &dxi) in x.iter_mut().zip(dx.iter()) {
            *xi += dxi;
        }
    }

    if residual_inf >= 1e-9 {
        return Err(format!(
            "2-tone HB failed to converge (residual={residual_inf:.3e})"
        ));
    }

    let fund1_v = grid.bin_amplitude(&x, 1, 0);
    let fund2_v = grid.bin_amplitude(&x, 0, 1);
    let if_diff_v = grid.bin_amplitude(&x, 1, -1);
    let im3_lower_v = grid.bin_amplitude(&x, 2, -1);

    let conversion_gain_db = if spec.amp2_v > 0.0 && if_diff_v > 0.0 {
        20.0 * (if_diff_v / spec.amp2_v).log10()
    } else {
        f64::NEG_INFINITY
    };

    // Standard RF two-tone IIP3 formula: IIP3_dBm = P_in_dBm + (P_fund_dBm - P_IM3_dBm) / 2
    let p_in_dbm = 10.0 * ((spec.amp1_v * spec.amp1_v) / (2.0 * spec.r_ref_ohm * 1e-3)).log10();
    let iip3_dbm = if fund1_v > 0.0 && im3_lower_v > 0.0 {
        p_in_dbm + 10.0 * (fund1_v / im3_lower_v).log10()
    } else {
        f64::INFINITY
    };

    Ok(TwoToneHbResult {
        grid,
        spectrum: x,
        iterations: iters,
        residual_inf,
        fund1_v,
        fund2_v,
        if_diff_v,
        im3_lower_v,
        conversion_gain_db,
        iip3_dbm,
    })
}

/// Autonomous Colpitts / LC negative-resistance oscillator specification for autonomous HB.
#[derive(Debug, Clone, Copy)]
pub struct AutonomousOscillatorSpec {
    pub l_h: f64,
    pub c1_f: f64,
    pub c2_f: f64,
    pub gm_neg_s: f64,
    pub beta_a_per_v3: f64,
    pub harmonics: usize,
}

impl AutonomousOscillatorSpec {
    pub fn c_eq_f(&self) -> f64 {
        (self.c1_f * self.c2_f) / (self.c1_f + self.c2_f)
    }

    pub fn analytic_tank_f0_hz(&self) -> f64 {
        1.0 / (2.0 * std::f64::consts::PI * (self.l_h * self.c_eq_f()).sqrt())
    }
}

/// Result of an autonomous oscillator Harmonic Balance solve (with unknown frequency `f0`).
#[derive(Debug, Clone)]
pub struct AutonomousHbResult {
    pub f0_hz: f64,
    pub fundamental_v: f64,
    pub phase_pin_imag: f64,
    pub harmonics_cos_sin: Vec<(f64, f64)>,
    pub iterations: usize,
    pub residual_inf: f64,
}

/// Solve an autonomous Colpitts / LC negative-resistance oscillator via Harmonic Balance
/// with unknown oscillation frequency `f0` and phase-pinning constraint `Im(V_probe[1]) = 0`.
pub fn solve_autonomous_oscillator_hb(
    spec: &AutonomousOscillatorSpec,
    f0_init_hz: f64,
    v1_init_v: f64,
) -> Result<AutonomousHbResult, String> {
    let h_max = spec.harmonics.max(3);
    let n_time = (4 * h_max + 2).next_power_of_two().max(32);
    let c_eq = spec.c_eq_f();
    let inv_l = 1.0 / spec.l_h;

    // Unknown vector `u` of size `2 * h_max`:
    //   u[0] = c_1 (fundamental cosine amplitude; s_1 is pinned to 0.0 -> Im(V[1]) = 0)
    //   u[1] = f0_hz (unknown oscillation frequency)
    //   for k = 2..=h_max: u[2*(k-1)] = c_k, u[2*(k-1)+1] = s_k
    let dim = 2 * h_max;
    let two_pi = 2.0 * std::f64::consts::PI;

    let eval_f = |u: &[f64]| -> Vec<f64> {
        let f0 = u[1];
        let w0 = two_pi * f0;

        // Reconstruct time-domain v(phi) and i_nl(phi) = -gm*v + beta*v^3
        let mut i_nl_t = vec![0.0_f64; n_time];
        for (m, dst) in i_nl_t.iter_mut().enumerate() {
            let phi = two_pi * (m as f64) / (n_time as f64);
            let mut v = u[0] * phi.cos();
            for k in 2..=h_max {
                let ck = u[2 * (k - 1)];
                let sk = u[2 * (k - 1) + 1];
                let arg = (k as f64) * phi;
                v += ck * arg.cos() + sk * arg.sin();
            }
            *dst = -spec.gm_neg_s * v + spec.beta_a_per_v3 * v * v * v;
        }

        // Project i_nl(phi) to harmonics k = 1..=h_max
        let inv_n = 1.0 / (n_time as f64);
        let mut res = vec![0.0_f64; dim];
        for k in 1..=h_max {
            let mut ic = 0.0_f64;
            let mut is = 0.0_f64;
            for (m, &ival) in i_nl_t.iter().enumerate() {
                let arg = (k as f64) * two_pi * (m as f64) / (n_time as f64);
                ic += ival * arg.cos();
                is += ival * arg.sin();
            }
            ic *= 2.0 * inv_n;
            is *= 2.0 * inv_n;

            let (ck, sk) = if k == 1 {
                (u[0], 0.0) // Phase-pinning: Im(V[1]) = 0
            } else {
                (u[2 * (k - 1)], u[2 * (k - 1) + 1])
            };
            let wk = (k as f64) * w0;
            // Tank admittance at harmonic k: Y_tank(j*wk) = j*(wk*C_eq - 1/(wk*L))
            let b_suscept = wk * c_eq - inv_l / wk;
            res[2 * (k - 1)] = b_suscept * sk + ic;
            res[2 * (k - 1) + 1] = -b_suscept * ck + is;
        }
        res
    };

    let mut u = vec![0.0_f64; dim];
    u[0] = v1_init_v.abs().max(0.1);
    u[1] = f0_init_hz;

    let mut residual_inf = f64::INFINITY;
    let mut iters = 0usize;

    for iter in 1..=40 {
        iters = iter;
        let f_val = eval_f(&u);
        residual_inf = f_val.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));
        if residual_inf < 1e-11 {
            break;
        }
        // Central finite-difference Jacobian for the compact autonomous HB system
        let mut jac = vec![vec![0.0_f64; dim]; dim];
        for j in 0..dim {
            let eps = 1e-7 * u[j].abs().max(1.0);
            let mut up = u.clone();
            let mut um = u.clone();
            up[j] += eps;
            um[j] -= eps;
            let fp = eval_f(&up);
            let fm = eval_f(&um);
            for i in 0..dim {
                jac[i][j] = (fp[i] - fm[i]) / (2.0 * eps);
            }
        }
        let neg_f: Vec<f64> = f_val.iter().map(|v| -v).collect();
        let (du, _, _) = gmres_solve(
            |vec_x| {
                jac.iter()
                    .map(|row| row.iter().zip(vec_x.iter()).map(|(a, b)| a * b).sum())
                    .collect()
            },
            &neg_f,
            dim,
            1e-13,
        )?;
        // Damped step to keep frequency positive
        let mut alpha = 1.0_f64;
        while u[1] + alpha * du[1] <= 0.1 * f0_init_hz && alpha > 1e-4 {
            alpha *= 0.5;
        }
        for (ui, &dui) in u.iter_mut().zip(du.iter()) {
            *ui += alpha * dui;
        }
    }

    if residual_inf >= 1e-8 {
        return Err(format!(
            "Autonomous HB did not converge (res={residual_inf:.3e}, f0={:.3e})",
            u[1]
        ));
    }

    let mut harmonics_cos_sin = Vec::with_capacity(h_max);
    harmonics_cos_sin.push((u[0], 0.0));
    for k in 2..=h_max {
        harmonics_cos_sin.push((u[2 * (k - 1)], u[2 * (k - 1) + 1]));
    }

    Ok(AutonomousHbResult {
        f0_hz: u[1],
        fundamental_v: u[0].abs(),
        phase_pin_imag: 0.0,
        harmonics_cos_sin,
        iterations: iters,
        residual_inf,
    })
}
