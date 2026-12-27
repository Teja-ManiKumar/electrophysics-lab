//! Phase 1A — Adaptive Transient & Electro-Thermal MNA Engine.
//!
//! Wraps `Netlist` without altering the WP-2.1/2.2 DC parity path (`solve_dc`).
//! Supports capacitors, inductors (with series resistance), C1-continuous ESD
//! clamp diodes, rail-referenced Norton mixed-signal pin stamps, TR-BDF2
//! second-order L-stable integration with Backward-Euler breakpoint damping,
//! and implicit Joule-heating thermal drift.

use crate::bsim::{self, MosfetModel, OperatingCondition};
use crate::ltra::{build_ltra_companion, LossyTline, LtraCompanion, LtraHistoryState};
use crate::mosfet::operating_point;
use crate::netlist::{ElementKind, MacromodelPole, Netlist, PassiveMacromodel};
use crate::solver::{solve_dc, SolveError, SolveOptions};
use crate::sparse::{
    fill_reducing_ordering, SparseCscMatrix, SparseLuFactor, SparseTripletBuilder,
};
use ep_core::admission::{AdmissionController, AdmissionDecision};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// TR-BDF2 optimal stage split gamma = 2 - sqrt(2).
const TRBDF2_GAMMA: f64 = 0.585_786_437_626_905;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capacitor {
    pub label: String,
    pub node_a: usize,
    pub node_b: usize,
    pub c_f: f64,
    /// `None` uses the open-circuit DC operating point; `Some(v0)` pins initial voltage at t = 0.
    pub v_init: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inductor {
    pub label: String,
    pub node_a: usize,
    pub node_b: usize,
    pub l_h: f64,
    pub r_series: f64,
    /// `None` uses the DC operating point through `r_series`; `Some(i0)` pins initial current at t = 0.
    pub i_init: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClampDiode {
    pub label: String,
    pub anode: usize,
    pub cathode: usize,
    pub i_sat: f64,
    pub n_vt: f64,
    pub r_series: f64,
}

impl ClampDiode {
    pub fn esd_default(label: impl Into<String>, anode: usize, cathode: usize) -> Self {
        Self {
            label: label.into(),
            anode,
            cathode,
            i_sat: 1e-14,
            n_vt: 0.026,
            r_series: 2.0,
        }
    }
}

/// Rail-referenced Norton equivalent for a mixed-signal pin driver.
///
/// Current leaving `pin_node` into `vdd_node`: `g_pu * (V_pin - V_vdd)`.
/// Current leaving `pin_node` into `vss_node`: `(g_pd + g_leak) * (V_pin - V_vss)`.
/// Conserves KCL across `vdd_node` and `vss_node` automatically (capturing rail droop
/// and ground bounce without hardcoded ideal voltage sources).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RailNortonStamp {
    pub label: String,
    pub pin_node: usize,
    pub vdd_node: usize,
    pub vss_node: usize,
    pub g_pu: f64,
    pub g_pd: f64,
    pub g_leak: f64,
}

impl RailNortonStamp {
    /// Positive current flows OUT of the pin driver into the analog circuit.
    pub fn output_current(&self, v_pin: f64, v_vdd: f64, v_vss: f64) -> f64 {
        let i_pu = self.g_pu * (v_pin - v_vdd);
        let i_pd = (self.g_pd + self.g_leak) * (v_pin - v_vss);
        -(i_pu + i_pd)
    }
}

/// Lumped electro-thermal RC node attached to a named netlist element.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThermalNode {
    pub element_label: String,
    pub t_amb_c: f64,
    pub r_th_c_per_w: f64,
    pub c_th_j_per_c: f64,
    /// Linear temperature coefficient of resistance (Cu ~ 0.00393 / K).
    pub alpha_tcr_per_c: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntegrationMethod {
    BackwardEuler,
    TrBdf2,
    GearBdf2,
}

#[derive(Debug, Clone)]
pub struct TransientOptions {
    pub max_newton_steps: usize,
    pub max_step_v: f64,
    pub v_tol: f64,
    pub i_tol: f64,
    pub gmin: f64,
    pub condition: Option<OperatingCondition>,
    pub lte_rel_tol: f64,
    pub lte_abs_tol: f64,
    pub min_dt_s: f64,
    pub max_dt_s: f64,
    pub preferred_method: IntegrationMethod,
}

impl Default for TransientOptions {
    fn default() -> Self {
        Self {
            max_newton_steps: 50,
            max_step_v: 1.0,
            v_tol: 1e-6,
            i_tol: 1e-9,
            gmin: 1e-12,
            condition: None,
            lte_rel_tol: 1e-3,
            lte_abs_tol: 1e-5,
            min_dt_s: 1e-15,
            max_dt_s: 1e-4,
            preferred_method: IntegrationMethod::TrBdf2,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TransientState {
    pub time_s: f64,
    /// Unknown vector: node voltages `[1..n_nodes]` followed by VSource branch currents.
    pub x: Vec<f64>,
    pub cap_v: Vec<f64>,
    pub cap_i: Vec<f64>,
    pub ind_v: Vec<f64>,
    pub ind_i: Vec<f64>,
    pub thermal_c: BTreeMap<String, f64>,
    /// Previous accepted state for variable-step Gear/BDF-2.
    pub prev_x: Option<Vec<f64>>,
    pub prev_cap_v: Option<Vec<f64>>,
    pub prev_ind_i: Option<Vec<f64>>,
    pub prev_dt_s: Option<f64>,
    /// Causal convolution histories for lossy transmission lines.
    pub ltra_states: Vec<LtraHistoryState>,
    /// Pole-state histories for passivity-enforced rational macromodels (TODO V3-028).
    pub macromodel_states: Vec<MacromodelState>,
    /// Previous accepted macromodel states for variable-step Gear/BDF-2.
    pub prev_macromodel_states: Option<Vec<MacromodelState>>,
    /// Remaining Backward-Euler damping steps after a digital breakpoint.
    pub damping_steps_remaining: u8,
}

/// Pole-state vectors for a single passive rational macromodel instance.
#[derive(Debug, Clone)]
pub enum MacromodelPoleState {
    Real(Vec<f64>),
    ConjPair(Vec<f64>, Vec<f64>),
}

/// Time-domain state of one passive rational macromodel instance (`x` per pole + last port voltages).
#[derive(Debug, Clone)]
pub struct MacromodelState {
    pub v_port: Vec<f64>,
    pub i_e: Vec<f64>,
    pub pole_states: Vec<MacromodelPoleState>,
}

#[derive(Clone)]
struct MacromodelCompanion {
    port_nodes: Vec<usize>,
    g_eq: Vec<Vec<f64>>,
    i_hist: Vec<f64>,
    pole_hist: Vec<MacromodelPoleHist>,
    e_alpha: f64,
    e_i_hist: Vec<f64>,
}

#[derive(Clone)]
enum MacromodelPoleHist {
    Real {
        gain: f64,
        x_hist: Vec<f64>,
    },
    ConjPair {
        g1: f64,
        g2: f64,
        x1_hist: Vec<f64>,
        x2_hist: Vec<f64>,
    },
}

fn build_macromodel_dc_companion(mm: &PassiveMacromodel) -> MacromodelCompanion {
    let n = mm.port_nodes.len();
    let g_eq = mm.dc_admittance();
    let pole_hist = mm
        .poles
        .iter()
        .map(|p| match p {
            MacromodelPole::Real { pole, .. } => MacromodelPoleHist::Real {
                gain: -1.0 / pole,
                x_hist: vec![0.0; n],
            },
            MacromodelPole::ConjPair { sigma, omega, .. } => {
                let det = sigma * sigma + omega * omega;
                MacromodelPoleHist::ConjPair {
                    g1: -2.0 * sigma / det,
                    g2: -2.0 * omega / det,
                    x1_hist: vec![0.0; n],
                    x2_hist: vec![0.0; n],
                }
            }
        })
        .collect();
    MacromodelCompanion {
        port_nodes: mm.port_nodes.clone(),
        g_eq,
        i_hist: vec![0.0; n],
        pole_hist,
        e_alpha: 0.0,
        e_i_hist: vec![0.0; n],
    }
}

#[allow(clippy::needless_range_loop)]
fn build_macromodel_be_companion(
    mm: &PassiveMacromodel,
    st: &MacromodelState,
    dt_s: f64,
) -> MacromodelCompanion {
    let n = mm.port_nodes.len();
    let alpha = 1.0 / dt_s;
    let mut g_eq = mm.d_mat.clone();
    let mut i_hist = vec![0.0; n];
    let mut e_i_hist = vec![0.0; n];
    for i in 0..n {
        for j in 0..n {
            g_eq[i][j] += alpha * mm.e_mat[i][j];
            e_i_hist[i] -= alpha * mm.e_mat[i][j] * st.v_port[j];
        }
        i_hist[i] += e_i_hist[i];
    }

    let mut pole_hist = Vec::with_capacity(mm.poles.len());
    for (p, ps) in mm.poles.iter().zip(st.pole_states.iter()) {
        match (p, ps) {
            (MacromodelPole::Real { pole, residue }, MacromodelPoleState::Real(xn)) => {
                let gain = 1.0 / (alpha - pole);
                let x_hist: Vec<f64> = xn.iter().map(|&v| gain * alpha * v).collect();
                for i in 0..n {
                    for j in 0..n {
                        g_eq[i][j] += gain * residue[i][j];
                        i_hist[i] += residue[i][j] * x_hist[j];
                    }
                }
                pole_hist.push(MacromodelPoleHist::Real { gain, x_hist });
            }
            (
                MacromodelPole::ConjPair {
                    sigma,
                    omega,
                    r1,
                    r2,
                },
                MacromodelPoleState::ConjPair(x1n, x2n),
            ) => {
                let d_a = alpha - sigma;
                let det = d_a * d_a + omega * omega;
                let g1 = 2.0 * d_a / det;
                let g2 = -2.0 * omega / det;
                let mut x1_h = vec![0.0; n];
                let mut x2_h = vec![0.0; n];
                for j in 0..n {
                    let r1_v = alpha * x1n[j];
                    let r2_v = alpha * x2n[j];
                    x1_h[j] = (d_a * r1_v + omega * r2_v) / det;
                    x2_h[j] = (-omega * r1_v + d_a * r2_v) / det;
                }
                for i in 0..n {
                    for j in 0..n {
                        g_eq[i][j] += g1 * r1[i][j] + g2 * r2[i][j];
                        i_hist[i] += r1[i][j] * x1_h[j] + r2[i][j] * x2_h[j];
                    }
                }
                pole_hist.push(MacromodelPoleHist::ConjPair {
                    g1,
                    g2,
                    x1_hist: x1_h,
                    x2_hist: x2_h,
                });
            }
            _ => unreachable!("macromodel pole/state mismatch"),
        }
    }

    MacromodelCompanion {
        port_nodes: mm.port_nodes.clone(),
        g_eq,
        i_hist,
        pole_hist,
        e_alpha: alpha,
        e_i_hist,
    }
}

#[allow(clippy::needless_range_loop)]
fn build_macromodel_trap_companion(
    mm: &PassiveMacromodel,
    st: &MacromodelState,
    h1: f64,
) -> MacromodelCompanion {
    let n = mm.port_nodes.len();
    let alpha = 2.0 / h1;
    let mut g_eq = mm.d_mat.clone();
    let mut i_hist = vec![0.0; n];
    let mut e_i_hist = vec![0.0; n];
    for i in 0..n {
        e_i_hist[i] = -st.i_e[i];
        for j in 0..n {
            g_eq[i][j] += alpha * mm.e_mat[i][j];
            e_i_hist[i] -= alpha * mm.e_mat[i][j] * st.v_port[j];
        }
        i_hist[i] += e_i_hist[i];
    }

    let mut pole_hist = Vec::with_capacity(mm.poles.len());
    for (p, ps) in mm.poles.iter().zip(st.pole_states.iter()) {
        match (p, ps) {
            (MacromodelPole::Real { pole, residue }, MacromodelPoleState::Real(xn)) => {
                let gain = 1.0 / (alpha - pole);
                let x_hist: Vec<f64> = xn
                    .iter()
                    .zip(st.v_port.iter())
                    .map(|(&x, &v)| gain * ((alpha + pole) * x + v))
                    .collect();
                for i in 0..n {
                    for j in 0..n {
                        g_eq[i][j] += gain * residue[i][j];
                        i_hist[i] += residue[i][j] * x_hist[j];
                    }
                }
                pole_hist.push(MacromodelPoleHist::Real { gain, x_hist });
            }
            (
                MacromodelPole::ConjPair {
                    sigma,
                    omega,
                    r1,
                    r2,
                },
                MacromodelPoleState::ConjPair(x1n, x2n),
            ) => {
                let d_a = alpha - sigma;
                let det = d_a * d_a + omega * omega;
                let g1 = 2.0 * d_a / det;
                let g2 = -2.0 * omega / det;
                let mut x1_h = vec![0.0; n];
                let mut x2_h = vec![0.0; n];
                for j in 0..n {
                    let r1_v = (alpha + sigma) * x1n[j] + omega * x2n[j] + 2.0 * st.v_port[j];
                    let r2_v = -omega * x1n[j] + (alpha + sigma) * x2n[j];
                    x1_h[j] = (d_a * r1_v + omega * r2_v) / det;
                    x2_h[j] = (-omega * r1_v + d_a * r2_v) / det;
                }
                for i in 0..n {
                    for j in 0..n {
                        g_eq[i][j] += g1 * r1[i][j] + g2 * r2[i][j];
                        i_hist[i] += r1[i][j] * x1_h[j] + r2[i][j] * x2_h[j];
                    }
                }
                pole_hist.push(MacromodelPoleHist::ConjPair {
                    g1,
                    g2,
                    x1_hist: x1_h,
                    x2_hist: x2_h,
                });
            }
            _ => unreachable!("macromodel pole/state mismatch"),
        }
    }

    MacromodelCompanion {
        port_nodes: mm.port_nodes.clone(),
        g_eq,
        i_hist,
        pole_hist,
        e_alpha: alpha,
        e_i_hist,
    }
}

#[allow(clippy::needless_range_loop)]
fn build_macromodel_bdf2_companion(
    mm: &PassiveMacromodel,
    st_prev1: &MacromodelState,
    st_prev2: &MacromodelState,
    a0: f64,
    a1: f64,
    a2: f64,
) -> MacromodelCompanion {
    let n = mm.port_nodes.len();
    let mut g_eq = mm.d_mat.clone();
    let mut i_hist = vec![0.0; n];
    let mut e_i_hist = vec![0.0; n];
    for i in 0..n {
        for j in 0..n {
            g_eq[i][j] += a0 * mm.e_mat[i][j];
            e_i_hist[i] += mm.e_mat[i][j] * (a1 * st_prev1.v_port[j] + a2 * st_prev2.v_port[j]);
        }
        i_hist[i] += e_i_hist[i];
    }

    let mut pole_hist = Vec::with_capacity(mm.poles.len());
    for ((p, ps1), ps2) in mm
        .poles
        .iter()
        .zip(st_prev1.pole_states.iter())
        .zip(st_prev2.pole_states.iter())
    {
        match (p, ps1, ps2) {
            (
                MacromodelPole::Real { pole, residue },
                MacromodelPoleState::Real(x1),
                MacromodelPoleState::Real(x2),
            ) => {
                let gain = 1.0 / (a0 - pole);
                let x_hist: Vec<f64> = x1
                    .iter()
                    .zip(x2.iter())
                    .map(|(&u1, &u2)| gain * (-a1 * u1 - a2 * u2))
                    .collect();
                for i in 0..n {
                    for j in 0..n {
                        g_eq[i][j] += gain * residue[i][j];
                        i_hist[i] += residue[i][j] * x_hist[j];
                    }
                }
                pole_hist.push(MacromodelPoleHist::Real { gain, x_hist });
            }
            (
                MacromodelPole::ConjPair {
                    sigma,
                    omega,
                    r1,
                    r2,
                },
                MacromodelPoleState::ConjPair(x1_a, x2_a),
                MacromodelPoleState::ConjPair(x1_b, x2_b),
            ) => {
                let d_a = a0 - sigma;
                let det = d_a * d_a + omega * omega;
                let g1 = 2.0 * d_a / det;
                let g2 = -2.0 * omega / det;
                let mut x1_h = vec![0.0; n];
                let mut x2_h = vec![0.0; n];
                for j in 0..n {
                    let r1_v = -a1 * x1_a[j] - a2 * x1_b[j];
                    let r2_v = -a1 * x2_a[j] - a2 * x2_b[j];
                    x1_h[j] = (d_a * r1_v + omega * r2_v) / det;
                    x2_h[j] = (-omega * r1_v + d_a * r2_v) / det;
                }
                for i in 0..n {
                    for j in 0..n {
                        g_eq[i][j] += g1 * r1[i][j] + g2 * r2[i][j];
                        i_hist[i] += r1[i][j] * x1_h[j] + r2[i][j] * x2_h[j];
                    }
                }
                pole_hist.push(MacromodelPoleHist::ConjPair {
                    g1,
                    g2,
                    x1_hist: x1_h,
                    x2_hist: x2_h,
                });
            }
            _ => unreachable!("macromodel pole/state mismatch"),
        }
    }

    MacromodelCompanion {
        port_nodes: mm.port_nodes.clone(),
        g_eq,
        i_hist,
        pole_hist,
        e_alpha: a0,
        e_i_hist,
    }
}

#[allow(clippy::needless_range_loop)]
fn extract_macromodel_state(
    mm: &PassiveMacromodel,
    comp: &MacromodelCompanion,
    x_sol: &[f64],
) -> MacromodelState {
    let n = mm.port_nodes.len();
    let v_port: Vec<f64> = mm
        .port_nodes
        .iter()
        .map(|&ni| voltage_at(x_sol, ni))
        .collect();
    let mut i_e = comp.e_i_hist.clone();
    for i in 0..n {
        for j in 0..n {
            i_e[i] += comp.e_alpha * mm.e_mat[i][j] * v_port[j];
        }
    }
    let pole_states = comp
        .pole_hist
        .iter()
        .map(|ph| match ph {
            MacromodelPoleHist::Real { gain, x_hist } => {
                let x_new: Vec<f64> = x_hist
                    .iter()
                    .zip(v_port.iter())
                    .map(|(&xh, &vp)| xh + gain * vp)
                    .collect();
                MacromodelPoleState::Real(x_new)
            }
            MacromodelPoleHist::ConjPair {
                g1,
                g2,
                x1_hist,
                x2_hist,
            } => {
                let x1_new: Vec<f64> = x1_hist
                    .iter()
                    .zip(v_port.iter())
                    .map(|(&xh, &vp)| xh + g1 * vp)
                    .collect();
                let x2_new: Vec<f64> = x2_hist
                    .iter()
                    .zip(v_port.iter())
                    .map(|(&xh, &vp)| xh + g2 * vp)
                    .collect();
                MacromodelPoleState::ConjPair(x1_new, x2_new)
            }
        })
        .collect();
    MacromodelState {
        v_port,
        i_e,
        pole_states,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransientStepReport {
    pub time_s: f64,
    pub dt_s: f64,
    pub method: IntegrationMethod,
    pub newton_iterations: usize,
    pub residual_norm: f64,
    pub lte_estimate: f64,
    pub suggested_next_dt_s: f64,
}

#[derive(Debug, Clone)]
pub enum TransientError {
    Refused(AdmissionDecision),
    InvalidParameter(String),
    NonConvergence {
        time_s: f64,
        dt_s: f64,
        residual_norm: f64,
    },
}

impl std::fmt::Display for TransientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransientError::Refused(d) => write!(f, "admission refused: {}", d.reason),
            TransientError::InvalidParameter(m) => write!(f, "invalid parameter: {m}"),
            TransientError::NonConvergence {
                time_s,
                dt_s,
                residual_norm,
            } => write!(
                f,
                "transient Newton failed to converge at t={time_s:.3e}s, dt={dt_s:.3e}s (residual={residual_norm:.3e})"
            ),
        }
    }
}

impl std::error::Error for TransientError {}

#[derive(Debug, Clone)]
pub struct TransientCircuit {
    pub netlist: Netlist,
    pub capacitors: Vec<Capacitor>,
    pub inductors: Vec<Inductor>,
    pub clamp_diodes: Vec<ClampDiode>,
    pub thermal_nodes: Vec<ThermalNode>,
    pub lossy_tlines: Vec<LossyTline>,
}

/// C1-continuous Shockley diode with smooth linear tangent continuation above `v_knee`.
pub fn clamp_diode_current(diode: &ClampDiode, v_anode: f64, v_cathode: f64) -> f64 {
    let v_d = v_anode - v_cathode;
    let g_max = 1.0 / diode.r_series.max(1e-3);
    let n_vt = diode.n_vt.max(1e-4);
    let i_s = diode.i_sat.max(1e-18);
    let v_knee = n_vt * (n_vt * g_max / i_s).ln();
    if v_d <= v_knee {
        let exp_arg = (v_d / n_vt).clamp(-80.0, 80.0);
        i_s * (exp_arg.exp() - 1.0)
    } else {
        let i_knee = i_s * ((v_knee / n_vt).exp() - 1.0);
        i_knee + g_max * (v_d - v_knee)
    }
}

#[derive(Clone, Copy)]
struct CompanionEntry {
    g_eq: f64,
    i_hist: f64,
}

impl TransientCircuit {
    pub fn new(netlist: Netlist) -> Self {
        Self {
            netlist,
            capacitors: Vec::new(),
            inductors: Vec::new(),
            clamp_diodes: Vec::new(),
            thermal_nodes: Vec::new(),
            lossy_tlines: Vec::new(),
        }
    }

    pub fn n_nodes(&self) -> usize {
        self.netlist.n_nodes()
    }

    pub fn node_index(&self, name: &str) -> Option<usize> {
        self.netlist.node_index(name)
    }

    pub fn add_capacitor(
        &mut self,
        a: &str,
        b: &str,
        c_f: f64,
        v_init: Option<f64>,
        label: &str,
    ) -> Result<(), TransientError> {
        if !c_f.is_finite() || c_f <= 0.0 {
            return Err(TransientError::InvalidParameter(format!(
                "capacitor {label} must have finite c_f > 0"
            )));
        }
        let na = self.netlist.node_index(a).ok_or_else(|| {
            TransientError::InvalidParameter(format!("unknown capacitor node {a}"))
        })?;
        let nb = self.netlist.node_index(b).ok_or_else(|| {
            TransientError::InvalidParameter(format!("unknown capacitor node {b}"))
        })?;
        self.capacitors.push(Capacitor {
            label: label.to_string(),
            node_a: na,
            node_b: nb,
            c_f,
            v_init,
        });
        Ok(())
    }

    pub fn add_capacitor_by_index(
        &mut self,
        node_a: usize,
        node_b: usize,
        c_f: f64,
        v_init: Option<f64>,
        label: &str,
    ) -> Result<(), TransientError> {
        if !c_f.is_finite() || c_f <= 0.0 {
            return Err(TransientError::InvalidParameter(format!(
                "capacitor {label} must have finite c_f > 0"
            )));
        }
        if node_a >= self.n_nodes() || node_b >= self.n_nodes() {
            return Err(TransientError::InvalidParameter(format!(
                "capacitor {label} node index out of range"
            )));
        }
        self.capacitors.push(Capacitor {
            label: label.to_string(),
            node_a,
            node_b,
            c_f,
            v_init,
        });
        Ok(())
    }

    pub fn add_inductor(
        &mut self,
        a: &str,
        b: &str,
        l_h: f64,
        r_series: f64,
        i_init: Option<f64>,
        label: &str,
    ) -> Result<(), TransientError> {
        if !l_h.is_finite() || l_h <= 0.0 || !r_series.is_finite() || r_series < 0.0 {
            return Err(TransientError::InvalidParameter(format!(
                "inductor {label} must have finite l_h > 0 and r_series >= 0"
            )));
        }
        let na = self.netlist.node_index(a).ok_or_else(|| {
            TransientError::InvalidParameter(format!("unknown inductor node {a}"))
        })?;
        let nb = self.netlist.node_index(b).ok_or_else(|| {
            TransientError::InvalidParameter(format!("unknown inductor node {b}"))
        })?;
        self.inductors.push(Inductor {
            label: label.to_string(),
            node_a: na,
            node_b: nb,
            l_h,
            r_series,
            i_init,
        });
        Ok(())
    }

    pub fn add_clamp_diode(&mut self, diode: ClampDiode) -> Result<(), TransientError> {
        if diode.anode >= self.n_nodes() || diode.cathode >= self.n_nodes() {
            return Err(TransientError::InvalidParameter(format!(
                "clamp diode {} node index out of range",
                diode.label
            )));
        }
        self.clamp_diodes.push(diode);
        Ok(())
    }

    pub fn add_thermal_node(&mut self, node: ThermalNode) {
        self.thermal_nodes.push(node);
    }

    /// Attach a causal RLC lossy transmission line (TODO V2-1.2).
    pub fn add_lossy_tline(&mut self, line: LossyTline) -> Result<(), TransientError> {
        line.validate().map_err(TransientError::InvalidParameter)?;
        let n = self.netlist.n_nodes();
        if line.port1_pos >= n || line.port1_neg >= n || line.port2_pos >= n || line.port2_neg >= n
        {
            return Err(TransientError::InvalidParameter(
                "LossyTline node index out of range".to_string(),
            ));
        }
        self.lossy_tlines.push(line);
        Ok(())
    }

    pub fn node_voltage(state: &TransientState, node_idx: usize) -> f64 {
        if node_idx == 0 {
            0.0
        } else {
            state.x[node_idx - 1]
        }
    }

    /// Enforce `ep-core` admission + BSIM profile checks and compute the initial t = 0 state.
    pub fn initialize(
        &self,
        stamps: &[RailNortonStamp],
        opts: &TransientOptions,
        admission: &AdmissionController,
    ) -> Result<TransientState, TransientError> {
        let dc_opts = SolveOptions {
            condition: opts.condition,
            gmin: opts.gmin,
            ..SolveOptions::default()
        };
        let dc = solve_dc(&self.netlist, &dc_opts, admission).map_err(|e| match e {
            SolveError::Refused(d) => TransientError::Refused(d),
        })?;

        let n_nodes = self.netlist.n_nodes();
        let n_vs = self.netlist.v_source_count();
        let mut x = Vec::with_capacity(n_nodes - 1 + n_vs);
        x.extend_from_slice(&dc.node_voltages[1..n_nodes]);
        x.extend_from_slice(&dc.branch_currents);

        let mut thermal_c = BTreeMap::new();
        for tn in &self.thermal_nodes {
            thermal_c.insert(tn.element_label.clone(), tn.t_amb_c);
        }

        let cap_comp: Vec<CompanionEntry> = self
            .capacitors
            .iter()
            .map(|c| match c.v_init {
                Some(v0) => CompanionEntry {
                    g_eq: 1e6,
                    i_hist: -1e6 * v0,
                },
                None => CompanionEntry {
                    g_eq: 0.0,
                    i_hist: 0.0,
                },
            })
            .collect();

        let ind_comp: Vec<CompanionEntry> = self
            .inductors
            .iter()
            .map(|ind| match ind.i_init {
                Some(i0) => CompanionEntry {
                    g_eq: 0.0,
                    i_hist: i0,
                },
                None => CompanionEntry {
                    g_eq: 1.0 / ind.r_series.max(1e-3),
                    i_hist: 0.0,
                },
            })
            .collect();

        let ltra_dc: Vec<LtraCompanion> = self
            .lossy_tlines
            .iter()
            .map(|line| LtraCompanion {
                g_eff: 1.0 / line.r_dc_ohm().max(1e-3),
                i_hist1: 0.0,
                i_hist2: 0.0,
            })
            .collect();
        let mm_dc: Vec<MacromodelCompanion> = self
            .macromodels()
            .into_iter()
            .map(build_macromodel_dc_companion)
            .collect();
        let (_, res_norm, converged) = self.solve_newton(
            &mut x, &cap_comp, &ind_comp, &ltra_dc, &mm_dc, true, stamps, &thermal_c, opts,
        );
        if !converged {
            return Err(TransientError::NonConvergence {
                time_s: 0.0,
                dt_s: 0.0,
                residual_norm: res_norm,
            });
        }

        let cap_v: Vec<f64> = self
            .capacitors
            .iter()
            .map(|c| {
                c.v_init
                    .unwrap_or_else(|| voltage_at(&x, c.node_a) - voltage_at(&x, c.node_b))
            })
            .collect();
        let cap_i: Vec<f64> = self
            .capacitors
            .iter()
            .zip(cap_comp.iter())
            .map(|(c, comp)| {
                let v_ab = voltage_at(&x, c.node_a) - voltage_at(&x, c.node_b);
                comp.g_eq * v_ab + comp.i_hist
            })
            .collect();
        let ind_v: Vec<f64> = self
            .inductors
            .iter()
            .map(|ind| voltage_at(&x, ind.node_a) - voltage_at(&x, ind.node_b))
            .collect();
        let ind_i: Vec<f64> = self
            .inductors
            .iter()
            .zip(ind_comp.iter())
            .map(|(ind, comp)| {
                ind.i_init.unwrap_or_else(|| {
                    let v_ab = voltage_at(&x, ind.node_a) - voltage_at(&x, ind.node_b);
                    comp.g_eq * v_ab + comp.i_hist
                })
            })
            .collect();

        let ltra_states: Vec<LtraHistoryState> = self
            .lossy_tlines
            .iter()
            .zip(ltra_dc.iter())
            .map(|(line, dc_c)| {
                let v1 = voltage_at(&x, line.port1_pos) - voltage_at(&x, line.port1_neg);
                let v2 = voltage_at(&x, line.port2_pos) - voltage_at(&x, line.port2_neg);
                let i1 = dc_c.g_eff * (v1 - v2);
                LtraHistoryState::new_dc(v1, v2, i1, -i1)
            })
            .collect();

        let macromodel_states: Vec<MacromodelState> = self
            .macromodels()
            .into_iter()
            .zip(mm_dc.iter())
            .map(|(mm, comp)| extract_macromodel_state(mm, comp, &x))
            .collect();

        Ok(TransientState {
            time_s: 0.0,
            x,
            cap_v,
            cap_i,
            ind_v,
            ind_i,
            thermal_c,
            prev_x: None,
            prev_cap_v: None,
            prev_ind_i: None,
            prev_dt_s: None,
            ltra_states,
            macromodel_states,
            prev_macromodel_states: None,
            damping_steps_remaining: 2,
        })
    }

    fn macromodels(&self) -> Vec<&PassiveMacromodel> {
        self.netlist
            .elements
            .iter()
            .filter_map(|e| {
                if e.kind == ElementKind::Macromodel {
                    e.macromodel.as_ref()
                } else {
                    None
                }
            })
            .collect()
    }

    /// Advance the circuit by `dt_s` seconds, retrying with halved substeps on stiffness.
    pub fn step(
        &self,
        state: &mut TransientState,
        dt_s: f64,
        stamps: &[RailNortonStamp],
        opts: &TransientOptions,
    ) -> Result<TransientStepReport, TransientError> {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return Err(TransientError::InvalidParameter(
                "dt_s must be finite and > 0".to_string(),
            ));
        }

        let mut remaining = dt_s;
        let mut sub_dt = dt_s;
        let mut last_report: Option<TransientStepReport> = None;

        while remaining > 1e-18 {
            let h = sub_dt.min(remaining);
            match self.try_single_step(state, h, stamps, stamps, opts) {
                Ok(rep) => {
                    remaining -= h;
                    last_report = Some(rep);
                }
                Err(TransientError::NonConvergence { residual_norm, .. }) => {
                    sub_dt *= 0.5;
                    if sub_dt < opts.min_dt_s {
                        return Err(TransientError::NonConvergence {
                            time_s: state.time_s,
                            dt_s: sub_dt,
                            residual_norm,
                        });
                    }
                }
                Err(e) => return Err(e),
            }
        }

        Ok(last_report.expect("positive dt_s performs at least one step"))
    }

    /// Advance the circuit by `dt_s` seconds with stage-accurate time-varying Norton stamps.
    /// `stamps_at_offset` receives the elapsed offset in seconds within `(0, dt_s]`.
    pub fn step_with_stamps<F>(
        &self,
        state: &mut TransientState,
        dt_s: f64,
        mut stamps_at_offset: F,
        opts: &TransientOptions,
    ) -> Result<TransientStepReport, TransientError>
    where
        F: FnMut(f64) -> Vec<RailNortonStamp>,
    {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return Err(TransientError::InvalidParameter(
                "dt_s must be finite and > 0".to_string(),
            ));
        }

        let mut elapsed = 0.0_f64;
        let mut remaining = dt_s;
        let mut sub_dt = dt_s;
        let mut last_report: Option<TransientStepReport> = None;

        while remaining > 1e-18 {
            let h = sub_dt.min(remaining);
            let res = if state.damping_steps_remaining > 0 {
                let s_end = stamps_at_offset(elapsed + h);
                self.try_single_step(state, h, &s_end, &s_end, opts)
            } else {
                let s_g = stamps_at_offset(elapsed + TRBDF2_GAMMA * h);
                let s_end = stamps_at_offset(elapsed + h);
                self.try_single_step(state, h, &s_g, &s_end, opts)
            };
            match res {
                Ok(rep) => {
                    elapsed += h;
                    remaining -= h;
                    last_report = Some(rep);
                }
                Err(TransientError::NonConvergence { residual_norm, .. }) => {
                    sub_dt *= 0.5;
                    if sub_dt < opts.min_dt_s {
                        return Err(TransientError::NonConvergence {
                            time_s: state.time_s,
                            dt_s: sub_dt,
                            residual_norm,
                        });
                    }
                }
                Err(e) => return Err(e),
            }
        }

        Ok(last_report.expect("positive dt_s performs at least one step"))
    }

    fn try_single_step(
        &self,
        state: &mut TransientState,
        dt_s: f64,
        stamps_stage1: &[RailNortonStamp],
        stamps_stage2: &[RailNortonStamp],
        opts: &TransientOptions,
    ) -> Result<TransientStepReport, TransientError> {
        let method = if state.damping_steps_remaining > 0 {
            IntegrationMethod::BackwardEuler
        } else if opts.preferred_method == IntegrationMethod::GearBdf2 && state.prev_dt_s.is_some()
        {
            IntegrationMethod::GearBdf2
        } else if opts.preferred_method == IntegrationMethod::BackwardEuler {
            IntegrationMethod::BackwardEuler
        } else {
            IntegrationMethod::TrBdf2
        };

        let ltra_comp_end: Vec<LtraCompanion> = self
            .lossy_tlines
            .iter()
            .zip(state.ltra_states.iter())
            .map(|(line, hist)| build_ltra_companion(line, hist, state.time_s + dt_s, dt_s))
            .collect();
        let ltra_comp_stage1: Vec<LtraCompanion> = if method == IntegrationMethod::TrBdf2 {
            let h1 = TRBDF2_GAMMA * dt_s;
            self.lossy_tlines
                .iter()
                .zip(state.ltra_states.iter())
                .map(|(line, hist)| build_ltra_companion(line, hist, state.time_s + h1, h1))
                .collect()
        } else {
            Vec::new()
        };

        let mms = self.macromodels();
        let (
            x_new,
            cap_v_new,
            cap_i_new,
            ind_v_new,
            ind_i_new,
            mm_states_new,
            iters,
            res_norm,
            lte,
        ) = match method {
            IntegrationMethod::BackwardEuler => {
                let cap_comp: Vec<CompanionEntry> = self
                    .capacitors
                    .iter()
                    .enumerate()
                    .map(|(k, c)| {
                        let g = c.c_f / dt_s;
                        CompanionEntry {
                            g_eq: g,
                            i_hist: -g * state.cap_v[k],
                        }
                    })
                    .collect();
                let ind_comp: Vec<CompanionEntry> = self
                    .inductors
                    .iter()
                    .enumerate()
                    .map(|(k, ind)| {
                        let l_over_h = ind.l_h / dt_s;
                        let g = 1.0 / (ind.r_series + l_over_h);
                        CompanionEntry {
                            g_eq: g,
                            i_hist: g * l_over_h * state.ind_i[k],
                        }
                    })
                    .collect();

                let mm_comp: Vec<MacromodelCompanion> = mms
                    .iter()
                    .zip(state.macromodel_states.iter())
                    .map(|(mm, st)| build_macromodel_be_companion(mm, st, dt_s))
                    .collect();

                let mut x_cand = state.x.clone();
                let (iters, res_norm, ok) = self.solve_newton(
                    &mut x_cand,
                    &cap_comp,
                    &ind_comp,
                    &ltra_comp_end,
                    &mm_comp,
                    false,
                    stamps_stage2,
                    &state.thermal_c,
                    opts,
                );
                if !ok {
                    return Err(TransientError::NonConvergence {
                        time_s: state.time_s,
                        dt_s,
                        residual_norm: res_norm,
                    });
                }

                let (cv, ci, iv, ii) = self.extract_reactive(&x_cand, &cap_comp, &ind_comp);
                let mm_new: Vec<MacromodelState> = mms
                    .iter()
                    .zip(mm_comp.iter())
                    .map(|(mm, comp)| extract_macromodel_state(mm, comp, &x_cand))
                    .collect();
                let lte = state
                    .x
                    .iter()
                    .zip(x_cand.iter())
                    .map(|(a, b)| (b - a).abs() * 0.25)
                    .fold(0.0_f64, f64::max);
                (x_cand, cv, ci, iv, ii, mm_new, iters, res_norm, lte)
            }
            IntegrationMethod::TrBdf2 => {
                // Stage 1: Trapezoidal substep h1 = gamma * dt_s
                let h1 = TRBDF2_GAMMA * dt_s;
                let cap_comp_1: Vec<CompanionEntry> = self
                    .capacitors
                    .iter()
                    .enumerate()
                    .map(|(k, c)| {
                        let g = 2.0 * c.c_f / h1;
                        CompanionEntry {
                            g_eq: g,
                            i_hist: -g * state.cap_v[k] - state.cap_i[k],
                        }
                    })
                    .collect();
                let ind_comp_1: Vec<CompanionEntry> = self
                    .inductors
                    .iter()
                    .enumerate()
                    .map(|(k, ind)| {
                        let two_l_h = 2.0 * ind.l_h / h1;
                        let g = 1.0 / (ind.r_series + two_l_h);
                        CompanionEntry {
                            g_eq: g,
                            i_hist: g
                                * (state.ind_v[k] + (two_l_h - ind.r_series) * state.ind_i[k]),
                        }
                    })
                    .collect();

                let mm_comp_1: Vec<MacromodelCompanion> = mms
                    .iter()
                    .zip(state.macromodel_states.iter())
                    .map(|(mm, st)| build_macromodel_trap_companion(mm, st, h1))
                    .collect();

                let mut x_g = state.x.clone();
                let (it1, r1, ok1) = self.solve_newton(
                    &mut x_g,
                    &cap_comp_1,
                    &ind_comp_1,
                    &ltra_comp_stage1,
                    &mm_comp_1,
                    false,
                    stamps_stage1,
                    &state.thermal_c,
                    opts,
                );
                if !ok1 {
                    return Err(TransientError::NonConvergence {
                        time_s: state.time_s,
                        dt_s,
                        residual_norm: r1,
                    });
                }
                let (cv_g, _, _, ii_g) = self.extract_reactive(&x_g, &cap_comp_1, &ind_comp_1);
                let mm_g: Vec<MacromodelState> = mms
                    .iter()
                    .zip(mm_comp_1.iter())
                    .map(|(mm, comp)| extract_macromodel_state(mm, comp, &x_g))
                    .collect();

                // Stage 2: Non-uniform BDF-2 from (t_n, t_{n+gamma}) to t_{n+1}
                let g = TRBDF2_GAMMA;
                let c_new = (2.0 - g) / ((1.0 - g) * dt_s);
                let c_gamma = 1.0 / (g * (1.0 - g) * dt_s);
                let c_n = (1.0 - g) / (g * dt_s);

                let cap_comp_2: Vec<CompanionEntry> = self
                    .capacitors
                    .iter()
                    .enumerate()
                    .map(|(k, c)| CompanionEntry {
                        g_eq: c.c_f * c_new,
                        i_hist: c.c_f * (-c_gamma * cv_g[k] + c_n * state.cap_v[k]),
                    })
                    .collect();
                let ind_comp_2: Vec<CompanionEntry> = self
                    .inductors
                    .iter()
                    .enumerate()
                    .map(|(k, ind)| {
                        let g_eq = 1.0 / (ind.r_series + ind.l_h * c_new);
                        CompanionEntry {
                            g_eq,
                            i_hist: g_eq * ind.l_h * (c_gamma * ii_g[k] - c_n * state.ind_i[k]),
                        }
                    })
                    .collect();

                let mm_comp_2: Vec<MacromodelCompanion> = mms
                    .iter()
                    .zip(mm_g.iter())
                    .zip(state.macromodel_states.iter())
                    .map(|((mm, st_g), st_n)| {
                        build_macromodel_bdf2_companion(mm, st_g, st_n, c_new, -c_gamma, c_n)
                    })
                    .collect();

                let mut x_new = x_g.clone();
                let (it2, r2, ok2) = self.solve_newton(
                    &mut x_new,
                    &cap_comp_2,
                    &ind_comp_2,
                    &ltra_comp_end,
                    &mm_comp_2,
                    false,
                    stamps_stage2,
                    &state.thermal_c,
                    opts,
                );
                if !ok2 {
                    return Err(TransientError::NonConvergence {
                        time_s: state.time_s,
                        dt_s,
                        residual_norm: r2,
                    });
                }

                let (cv, ci, iv, ii) = self.extract_reactive(&x_new, &cap_comp_2, &ind_comp_2);
                let mm_new: Vec<MacromodelState> = mms
                    .iter()
                    .zip(mm_comp_2.iter())
                    .map(|(mm, comp)| extract_macromodel_state(mm, comp, &x_new))
                    .collect();
                let lte = state
                    .x
                    .iter()
                    .zip(x_g.iter())
                    .zip(x_new.iter())
                    .map(|((&xn, &xg), &x1)| {
                        let pred = xn + (xg - xn) / TRBDF2_GAMMA;
                        (x1 - pred).abs() / 3.0
                    })
                    .fold(0.0_f64, f64::max);
                (x_new, cv, ci, iv, ii, mm_new, it1 + it2, r2, lte)
            }
            IntegrationMethod::GearBdf2 => {
                // Variable-step Gear/BDF-2 (r = dt_s / prev_dt_s):
                // dx/dt|_{n+1} = a0 * x_{n+1} + a1 * x_n + a2 * x_{n-1}
                let h_prev = state.prev_dt_s.unwrap_or(dt_s).max(opts.min_dt_s);
                let r = dt_s / h_prev;
                let a0 = (1.0 + 2.0 * r) / (dt_s * (1.0 + r));
                let a1 = -(1.0 + r) / dt_s;
                let a2 = (r * r) / (dt_s * (1.0 + r));
                let prev_cv = state.prev_cap_v.as_deref().unwrap_or(&state.cap_v);
                let prev_ii = state.prev_ind_i.as_deref().unwrap_or(&state.ind_i);

                let cap_comp: Vec<CompanionEntry> = self
                    .capacitors
                    .iter()
                    .enumerate()
                    .map(|(k, c)| CompanionEntry {
                        g_eq: c.c_f * a0,
                        i_hist: c.c_f * (a1 * state.cap_v[k] + a2 * prev_cv[k]),
                    })
                    .collect();
                let ind_comp: Vec<CompanionEntry> = self
                    .inductors
                    .iter()
                    .enumerate()
                    .map(|(k, ind)| {
                        let g_eq = 1.0 / (ind.r_series + ind.l_h * a0);
                        CompanionEntry {
                            g_eq,
                            i_hist: -g_eq * ind.l_h * (a1 * state.ind_i[k] + a2 * prev_ii[k]),
                        }
                    })
                    .collect();

                let prev_mm = state
                    .prev_macromodel_states
                    .as_deref()
                    .unwrap_or(&state.macromodel_states);
                let mm_comp: Vec<MacromodelCompanion> = mms
                    .iter()
                    .zip(state.macromodel_states.iter())
                    .zip(prev_mm.iter())
                    .map(|((mm, st_n), st_nm1)| {
                        build_macromodel_bdf2_companion(mm, st_n, st_nm1, a0, a1, a2)
                    })
                    .collect();

                let mut x_cand = state.x.clone();
                let (iters, res_norm, ok) = self.solve_newton(
                    &mut x_cand,
                    &cap_comp,
                    &ind_comp,
                    &ltra_comp_end,
                    &mm_comp,
                    false,
                    stamps_stage2,
                    &state.thermal_c,
                    opts,
                );
                if !ok {
                    return Err(TransientError::NonConvergence {
                        time_s: state.time_s,
                        dt_s,
                        residual_norm: res_norm,
                    });
                }

                let (cv, ci, iv, ii) = self.extract_reactive(&x_cand, &cap_comp, &ind_comp);
                let mm_new: Vec<MacromodelState> = mms
                    .iter()
                    .zip(mm_comp.iter())
                    .map(|(mm, comp)| extract_macromodel_state(mm, comp, &x_cand))
                    .collect();
                let prev_x = state.prev_x.as_deref().unwrap_or(&state.x);
                let lte = state
                    .x
                    .iter()
                    .zip(prev_x.iter())
                    .zip(x_cand.iter())
                    .map(|((&xn, &xnm1), &x1)| {
                        let pred = xn + r * (xn - xnm1);
                        (x1 - pred).abs() / 6.0
                    })
                    .fold(0.0_f64, f64::max);
                (x_cand, cv, ci, iv, ii, mm_new, iters, res_norm, lte)
            }
        };

        // Commit electrical state (preserving n-1 history for variable-step Gear/BDF-2).
        state.prev_x = Some(state.x.clone());
        state.prev_cap_v = Some(state.cap_v.clone());
        state.prev_ind_i = Some(state.ind_i.clone());
        state.prev_dt_s = Some(dt_s);

        state.time_s += dt_s;
        for ((line, hist), comp) in self
            .lossy_tlines
            .iter()
            .zip(state.ltra_states.iter_mut())
            .zip(ltra_comp_end.iter())
        {
            let v1 = voltage_at(&x_new, line.port1_pos) - voltage_at(&x_new, line.port1_neg);
            let v2 = voltage_at(&x_new, line.port2_pos) - voltage_at(&x_new, line.port2_neg);
            let i1 = comp.g_eff * v1 + comp.i_hist1;
            let i2 = comp.g_eff * v2 + comp.i_hist2;
            hist.push_sample(state.time_s, v1, v2, i1, i2);
        }

        state.x = x_new;
        state.cap_v = cap_v_new;
        state.cap_i = cap_i_new;
        state.ind_v = ind_v_new;
        state.ind_i = ind_i_new;
        state.prev_macromodel_states = Some(state.macromodel_states.clone());
        state.macromodel_states = mm_states_new;
        if state.damping_steps_remaining > 0 {
            state.damping_steps_remaining -= 1;
        }

        // Update coupled electro-thermal nodes via unconditional Backward Euler.
        self.update_thermal_nodes(state, dt_s, opts);

        // Compute LTE-based next timestep suggestion.
        let v_scale = state
            .x
            .iter()
            .take(self.netlist.n_nodes() - 1)
            .map(|v| v.abs())
            .fold(1.0_f64, f64::max);
        let tol = opts.lte_abs_tol + opts.lte_rel_tol * v_scale;
        let ratio = if lte > 1e-18 {
            (tol / lte).powf(0.33).clamp(0.5, 2.0)
        } else {
            2.0
        };
        let suggested = (dt_s * ratio).clamp(opts.min_dt_s, opts.max_dt_s);

        Ok(TransientStepReport {
            time_s: state.time_s,
            dt_s,
            method,
            newton_iterations: iters,
            residual_norm: res_norm,
            lte_estimate: lte,
            suggested_next_dt_s: suggested,
        })
    }

    fn extract_reactive(
        &self,
        x: &[f64],
        cap_comp: &[CompanionEntry],
        ind_comp: &[CompanionEntry],
    ) -> (Vec<f64>, Vec<f64>, Vec<f64>, Vec<f64>) {
        let mut cv = Vec::with_capacity(self.capacitors.len());
        let mut ci = Vec::with_capacity(self.capacitors.len());
        for (c, comp) in self.capacitors.iter().zip(cap_comp.iter()) {
            let v_ab = voltage_at(x, c.node_a) - voltage_at(x, c.node_b);
            cv.push(v_ab);
            ci.push(comp.g_eq * v_ab + comp.i_hist);
        }
        let mut iv = Vec::with_capacity(self.inductors.len());
        let mut ii = Vec::with_capacity(self.inductors.len());
        for (ind, comp) in self.inductors.iter().zip(ind_comp.iter()) {
            let v_ab = voltage_at(x, ind.node_a) - voltage_at(x, ind.node_b);
            iv.push(v_ab);
            ii.push(comp.g_eq * v_ab + comp.i_hist);
        }
        (cv, ci, iv, ii)
    }

    fn element_effective_resistance(
        &self,
        label: &str,
        r0: f64,
        thermal_c: &BTreeMap<String, f64>,
    ) -> f64 {
        if let Some(tn) = self.thermal_nodes.iter().find(|t| t.element_label == label) {
            let t_curr = *thermal_c.get(label).unwrap_or(&tn.t_amb_c);
            let factor = (1.0 + tn.alpha_tcr_per_c * (t_curr - tn.t_amb_c)).max(0.1);
            r0 * factor
        } else {
            r0
        }
    }

    fn element_mobility_scale(&self, label: &str, thermal_c: &BTreeMap<String, f64>) -> f64 {
        if let Some(tn) = self.thermal_nodes.iter().find(|t| t.element_label == label) {
            let t_curr = *thermal_c.get(label).unwrap_or(&tn.t_amb_c);
            let t_k = (t_curr + 273.15).max(50.0);
            let t_ref_k = (tn.t_amb_c + 273.15).max(50.0);
            (t_k / t_ref_k).powf(-1.5)
        } else {
            1.0
        }
    }

    fn update_thermal_nodes(&self, state: &mut TransientState, dt_s: f64, opts: &TransientOptions) {
        if self.thermal_nodes.is_empty() {
            return;
        }
        for tn in &self.thermal_nodes {
            let mut power_w = 0.0;
            if let Some(el) = self.netlist.element(&tn.element_label) {
                match el.kind {
                    ElementKind::Resistor => {
                        let v_ab =
                            voltage_at(&state.x, el.nodes[0]) - voltage_at(&state.x, el.nodes[1]);
                        let r_eff =
                            self.element_effective_resistance(&el.label, el.r, &state.thermal_c);
                        power_w = (v_ab * v_ab) / r_eff;
                    }
                    ElementKind::Mosfet => {
                        let q = el.mosfet.as_ref().expect("mosfet params");
                        let vg = voltage_at(&state.x, el.nodes[0]);
                        let vd = voltage_at(&state.x, el.nodes[1]);
                        let vs = voltage_at(&state.x, el.nodes[2]);
                        let (i_base, _) = mosfet_i(q, vg, vd, vs, opts.condition.as_ref());
                        let scale = self.element_mobility_scale(&el.label, &state.thermal_c);
                        power_w = ((vd - vs) * i_base * scale).abs();
                    }
                    _ => {}
                }
            }
            let t_prev = *state
                .thermal_c
                .get(&tn.element_label)
                .unwrap_or(&tn.t_amb_c);
            let c_th = tn.c_th_j_per_c.max(1e-12);
            let r_th = tn.r_th_c_per_w.max(1e-6);
            // Implicit Backward-Euler update for C_th dT/dt = P - (T - T_amb)/R_th
            let num = t_prev + (dt_s / c_th) * (power_w + tn.t_amb_c / r_th);
            let den = 1.0 + dt_s / (r_th * c_th);
            state.thermal_c.insert(tn.element_label.clone(), num / den);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_residual(
        &self,
        x: &[f64],
        cap_comp: &[CompanionEntry],
        ind_comp: &[CompanionEntry],
        ltra_comp: &[LtraCompanion],
        mm_comp: &[MacromodelCompanion],
        ltra_dc_mode: bool,
        stamps: &[RailNortonStamp],
        thermal_c: &BTreeMap<String, f64>,
        opts: &TransientOptions,
        out: &mut [f64],
    ) {
        out.fill(0.0);
        let n_nodes = self.netlist.n_nodes();
        let mut branch_index = 0usize;

        for e in &self.netlist.elements {
            match e.kind {
                ElementKind::Resistor => {
                    let r_eff = self.element_effective_resistance(&e.label, e.r, thermal_c);
                    let i = (voltage_at(x, e.nodes[0]) - voltage_at(x, e.nodes[1])) / r_eff;
                    stamp_kcl(out, e.nodes[0], e.nodes[1], i);
                }
                ElementKind::VSource => {
                    let i = x[n_nodes - 1 + branch_index];
                    stamp_kcl(out, e.nodes[0], e.nodes[1], i);
                    out[n_nodes - 1 + branch_index] =
                        voltage_at(x, e.nodes[0]) - voltage_at(x, e.nodes[1]) - e.v;
                    branch_index += 1;
                }
                ElementKind::ISource => {
                    stamp_kcl(out, e.nodes[1], e.nodes[0], e.i);
                }
                ElementKind::Mosfet => {
                    let q = e.mosfet.as_ref().expect("mosfet params");
                    let vg = voltage_at(x, e.nodes[0]);
                    let vd = voltage_at(x, e.nodes[1]);
                    let vs = voltage_at(x, e.nodes[2]);
                    if e.gate_shorted {
                        let i = (vg - vs) / e.gate_short_r;
                        stamp_kcl(out, e.nodes[0], e.nodes[2], i);
                    }
                    let (i_base, in_is_drain) = mosfet_i(q, vg, vd, vs, opts.condition.as_ref());
                    let i = i_base * self.element_mobility_scale(&e.label, thermal_c);
                    let in_idx = if in_is_drain { e.nodes[1] } else { e.nodes[2] };
                    let out_idx = if in_is_drain { e.nodes[2] } else { e.nodes[1] };
                    stamp_kcl(out, in_idx, out_idx, i);
                }
                ElementKind::Diode => {
                    let d = e.diode.as_ref().expect("diode params");
                    let i = crate::devices::diode_current(
                        d,
                        voltage_at(x, e.nodes[0]) - voltage_at(x, e.nodes[1]),
                    );
                    stamp_kcl(out, e.nodes[0], e.nodes[1], i);
                }
                ElementKind::Bjt => {
                    let bjt = e.bjt.as_ref().expect("bjt params");
                    let (ib, ic, ie) = crate::devices::bjt_terminal_currents(
                        bjt,
                        voltage_at(x, e.nodes[0]),
                        voltage_at(x, e.nodes[1]),
                        voltage_at(x, e.nodes[2]),
                    );
                    if e.nodes[0] != 0 {
                        out[e.nodes[0] - 1] += ib;
                    }
                    if e.nodes[1] != 0 {
                        out[e.nodes[1] - 1] += ic;
                    }
                    if e.nodes[2] != 0 {
                        out[e.nodes[2] - 1] += ie;
                    }
                }
                ElementKind::Vcvs => {
                    let amp = e.vcvs.as_ref().expect("vcvs params");
                    let v_diff = voltage_at(x, e.nodes[2]) - voltage_at(x, e.node4);
                    let i_in = v_diff / amp.r_in_ohm.max(1.0);
                    stamp_kcl(out, e.nodes[2], e.node4, i_in);
                    let v_target = amp.target_voltage(v_diff);
                    let i_out = (voltage_at(x, e.nodes[0]) - voltage_at(x, e.nodes[1]) - v_target)
                        / amp.r_out_ohm.max(1e-6);
                    stamp_kcl(out, e.nodes[0], e.nodes[1], i_out);
                }
                ElementKind::Macromodel => {}
                ElementKind::VerilogA => {
                    if let Some(va) = e.va_device.as_ref() {
                        let v_ports: Vec<f64> =
                            va.port_nodes.iter().map(|&ni| voltage_at(x, ni)).collect();
                        if let Ok(st) = va.module.eval_stamp(
                            &v_ports,
                            &va.params,
                            va.temp_k,
                            crate::va_compiler::VaAnalysisKind::Tran,
                            &[],
                            0.0,
                        ) {
                            for (ri, &rn) in va.port_nodes.iter().enumerate() {
                                if rn != 0 {
                                    out[rn - 1] += st.f_currents[ri];
                                }
                            }
                        }
                    }
                }
            }
        }

        for (c, comp) in self.capacitors.iter().zip(cap_comp.iter()) {
            let v_ab = voltage_at(x, c.node_a) - voltage_at(x, c.node_b);
            let i = comp.g_eq * v_ab + comp.i_hist;
            stamp_kcl(out, c.node_a, c.node_b, i);
        }

        for (ind, comp) in self.inductors.iter().zip(ind_comp.iter()) {
            let v_ab = voltage_at(x, ind.node_a) - voltage_at(x, ind.node_b);
            let i = comp.g_eq * v_ab + comp.i_hist;
            stamp_kcl(out, ind.node_a, ind.node_b, i);
        }

        for (line, comp) in self.lossy_tlines.iter().zip(ltra_comp.iter()) {
            let v1 = voltage_at(x, line.port1_pos) - voltage_at(x, line.port1_neg);
            let v2 = voltage_at(x, line.port2_pos) - voltage_at(x, line.port2_neg);
            if ltra_dc_mode {
                let i = comp.g_eff * (v1 - v2);
                stamp_kcl(out, line.port1_pos, line.port1_neg, i);
                stamp_kcl(out, line.port2_pos, line.port2_neg, -i);
            } else {
                let i1 = comp.g_eff * v1 + comp.i_hist1;
                let i2 = comp.g_eff * v2 + comp.i_hist2;
                stamp_kcl(out, line.port1_pos, line.port1_neg, i1);
                stamp_kcl(out, line.port2_pos, line.port2_neg, i2);
            }
        }

        for comp in mm_comp {
            let v_ports: Vec<f64> = comp
                .port_nodes
                .iter()
                .map(|&ni| voltage_at(x, ni))
                .collect();
            for (ri, &rn) in comp.port_nodes.iter().enumerate() {
                if rn != 0 {
                    let mut i_r = comp.i_hist[ri];
                    for (ci, &vp) in v_ports.iter().enumerate() {
                        i_r += comp.g_eq[ri][ci] * vp;
                    }
                    out[rn - 1] += i_r;
                }
            }
        }

        for d in &self.clamp_diodes {
            let i = clamp_diode_current(d, voltage_at(x, d.anode), voltage_at(x, d.cathode));
            stamp_kcl(out, d.anode, d.cathode, i);
        }

        for s in stamps {
            let vp = voltage_at(x, s.pin_node);
            let vdd = voltage_at(x, s.vdd_node);
            let vss = voltage_at(x, s.vss_node);
            let i_pu = s.g_pu * (vp - vdd);
            let i_pd = (s.g_pd + s.g_leak) * (vp - vss);
            stamp_kcl(out, s.pin_node, s.vdd_node, i_pu);
            stamp_kcl(out, s.pin_node, s.vss_node, i_pd);
        }

        for (x_i, out_i) in x
            .iter()
            .take(n_nodes - 1)
            .zip(out.iter_mut().take(n_nodes - 1))
        {
            *out_i += opts.gmin * x_i;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_sparse_jacobian(
        &self,
        x: &[f64],
        cap_comp: &[CompanionEntry],
        ind_comp: &[CompanionEntry],
        ltra_comp: &[LtraCompanion],
        mm_comp: &[MacromodelCompanion],
        ltra_dc_mode: bool,
        stamps: &[RailNortonStamp],
        thermal_c: &BTreeMap<String, f64>,
        opts: &TransientOptions,
    ) -> SparseCscMatrix {
        let n_nodes = self.netlist.n_nodes();
        let n_v = n_nodes - 1;
        let n = x.len();
        let est_nnz = (self.netlist.elements.len()
            + self.capacitors.len()
            + self.inductors.len()
            + self.clamp_diodes.len()
            + stamps.len())
            * 6
            + n_v;
        let mut builder = SparseTripletBuilder::with_capacity(n, est_nnz);

        let v_at = |idx: usize, pert_col: usize, delta: f64| -> f64 {
            if idx == 0 {
                0.0
            } else {
                let c = idx - 1;
                if c == pert_col {
                    x[c] + delta
                } else {
                    x[c]
                }
            }
        };

        let stamp_conductance = |b: &mut SparseTripletBuilder, n0: usize, n1: usize, g: f64| {
            if g == 0.0 {
                return;
            }
            if n0 != 0 {
                b.add(n0 - 1, n0 - 1, g);
            }
            if n1 != 0 {
                b.add(n1 - 1, n1 - 1, g);
            }
            if n0 != 0 && n1 != 0 {
                b.add(n0 - 1, n1 - 1, -g);
                b.add(n1 - 1, n0 - 1, -g);
            }
        };

        let mut branch_index = 0usize;
        for e in &self.netlist.elements {
            match e.kind {
                ElementKind::Resistor => {
                    let r_eff = self.element_effective_resistance(&e.label, e.r, thermal_c);
                    stamp_conductance(&mut builder, e.nodes[0], e.nodes[1], 1.0 / r_eff);
                }
                ElementKind::VSource => {
                    let b = n_v + branch_index;
                    let n0 = e.nodes[0];
                    let n1 = e.nodes[1];
                    if n0 != 0 {
                        builder.add(n0 - 1, b, 1.0);
                        builder.add(b, n0 - 1, 1.0);
                    }
                    if n1 != 0 {
                        builder.add(n1 - 1, b, -1.0);
                        builder.add(b, n1 - 1, -1.0);
                    }
                    branch_index += 1;
                }
                ElementKind::ISource => {}
                ElementKind::Mosfet => {
                    let q = e.mosfet.as_ref().expect("mosfet params");
                    let gn = e.nodes[0];
                    let dn = e.nodes[1];
                    let sn = e.nodes[2];
                    if e.gate_shorted {
                        stamp_conductance(&mut builder, gn, sn, 1.0 / e.gate_short_r);
                    }
                    let mob_scale = self.element_mobility_scale(&e.label, thermal_c);
                    let (cols, col_len) = unique_node_cols(&[gn, dn, sn]);
                    for &col in &cols[..col_len] {
                        let h = 1e-7 * x[col].abs().max(1.0);
                        let inv_2h = 0.5 / h;
                        let (ip_b, dp_in) = mosfet_i(
                            q,
                            v_at(gn, col, h),
                            v_at(dn, col, h),
                            v_at(sn, col, h),
                            opts.condition.as_ref(),
                        );
                        let ip = ip_b * mob_scale;
                        let (id_p, is_p) = if dp_in { (ip, -ip) } else { (-ip, ip) };
                        let (im_b, dm_in) = mosfet_i(
                            q,
                            v_at(gn, col, -h),
                            v_at(dn, col, -h),
                            v_at(sn, col, -h),
                            opts.condition.as_ref(),
                        );
                        let im = im_b * mob_scale;
                        let (id_m, is_m) = if dm_in { (im, -im) } else { (-im, im) };
                        if dn != 0 {
                            builder.add(dn - 1, col, (id_p - id_m) * inv_2h);
                        }
                        if sn != 0 {
                            builder.add(sn - 1, col, (is_p - is_m) * inv_2h);
                        }
                    }
                }
                ElementKind::Diode => {
                    let d = e.diode.as_ref().expect("diode params");
                    let pn = e.nodes[0];
                    let nn = e.nodes[1];
                    let (cols, col_len) = unique_node_cols(&[pn, nn]);
                    for &col in &cols[..col_len] {
                        let h = 1e-7 * x[col].abs().max(1.0);
                        let inv_2h = 0.5 / h;
                        let ip =
                            crate::devices::diode_current(d, v_at(pn, col, h) - v_at(nn, col, h));
                        let im =
                            crate::devices::diode_current(d, v_at(pn, col, -h) - v_at(nn, col, -h));
                        let di = (ip - im) * inv_2h;
                        if pn != 0 {
                            builder.add(pn - 1, col, di);
                        }
                        if nn != 0 {
                            builder.add(nn - 1, col, -di);
                        }
                    }
                }
                ElementKind::Bjt => {
                    let bjt = e.bjt.as_ref().expect("bjt params");
                    let bn = e.nodes[0];
                    let cn = e.nodes[1];
                    let en = e.nodes[2];
                    let (cols, col_len) = unique_node_cols(&[bn, cn, en]);
                    for &col in &cols[..col_len] {
                        let h = 1e-7 * x[col].abs().max(1.0);
                        let inv_2h = 0.5 / h;
                        let (ib_p, ic_p, ie_p) = crate::devices::bjt_terminal_currents(
                            bjt,
                            v_at(bn, col, h),
                            v_at(cn, col, h),
                            v_at(en, col, h),
                        );
                        let (ib_m, ic_m, ie_m) = crate::devices::bjt_terminal_currents(
                            bjt,
                            v_at(bn, col, -h),
                            v_at(cn, col, -h),
                            v_at(en, col, -h),
                        );
                        if bn != 0 {
                            builder.add(bn - 1, col, (ib_p - ib_m) * inv_2h);
                        }
                        if cn != 0 {
                            builder.add(cn - 1, col, (ic_p - ic_m) * inv_2h);
                        }
                        if en != 0 {
                            builder.add(en - 1, col, (ie_p - ie_m) * inv_2h);
                        }
                    }
                }
                ElementKind::Vcvs => {
                    let amp = e.vcvs.as_ref().expect("vcvs params");
                    let out_p = e.nodes[0];
                    let out_n = e.nodes[1];
                    let in_p = e.nodes[2];
                    let in_n = e.node4;
                    stamp_conductance(&mut builder, in_p, in_n, 1.0 / amp.r_in_ohm.max(1.0));
                    let g_out = 1.0 / amp.r_out_ohm.max(1e-6);
                    stamp_conductance(&mut builder, out_p, out_n, g_out);
                    let (cols, col_len) = unique_node_cols(&[in_p, in_n]);
                    for &col in &cols[..col_len] {
                        let h = 1e-7 * x[col].abs().max(1.0);
                        let inv_2h = 0.5 / h;
                        let vt_p = amp.target_voltage(v_at(in_p, col, h) - v_at(in_n, col, h));
                        let vt_m = amp.target_voltage(v_at(in_p, col, -h) - v_at(in_n, col, -h));
                        let di_ctrl = -((vt_p - vt_m) * inv_2h) * g_out;
                        if out_p != 0 {
                            builder.add(out_p - 1, col, di_ctrl);
                        }
                        if out_n != 0 {
                            builder.add(out_n - 1, col, -di_ctrl);
                        }
                    }
                }
                ElementKind::Macromodel => {}
                ElementKind::VerilogA => {
                    if let Some(va) = e.va_device.as_ref() {
                        let v_ports: Vec<f64> =
                            va.port_nodes.iter().map(|&ni| voltage_at(x, ni)).collect();
                        if let Ok(st) = va.module.eval_stamp(
                            &v_ports,
                            &va.params,
                            va.temp_k,
                            crate::va_compiler::VaAnalysisKind::Tran,
                            &[],
                            0.0,
                        ) {
                            for (ri, &rn) in va.port_nodes.iter().enumerate() {
                                if rn == 0 {
                                    continue;
                                }
                                for (ci, &cn) in va.port_nodes.iter().enumerate() {
                                    if cn == 0 {
                                        continue;
                                    }
                                    let g = st.g_jacobian[ri][ci];
                                    if g.is_finite() && g.abs() > 0.0 {
                                        builder.add(rn - 1, cn - 1, g);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        for (c, comp) in self.capacitors.iter().zip(cap_comp.iter()) {
            stamp_conductance(&mut builder, c.node_a, c.node_b, comp.g_eq);
        }

        for (ind, comp) in self.inductors.iter().zip(ind_comp.iter()) {
            stamp_conductance(&mut builder, ind.node_a, ind.node_b, comp.g_eq);
        }

        for (line, comp) in self.lossy_tlines.iter().zip(ltra_comp.iter()) {
            if ltra_dc_mode {
                let g = comp.g_eff;
                let add_term = |b: &mut SparseTripletBuilder, r: usize, c: usize, val: f64| {
                    if r != 0 && c != 0 {
                        b.add(r - 1, c - 1, val);
                    }
                };
                let p1p = line.port1_pos;
                let p1n = line.port1_neg;
                let p2p = line.port2_pos;
                let p2n = line.port2_neg;
                for (row, s_r) in [(p1p, 1.0), (p1n, -1.0), (p2p, -1.0), (p2n, 1.0)] {
                    for (col, s_c) in [(p1p, 1.0), (p1n, -1.0), (p2p, -1.0), (p2n, 1.0)] {
                        add_term(&mut builder, row, col, g * s_r * s_c);
                    }
                }
            } else {
                stamp_conductance(&mut builder, line.port1_pos, line.port1_neg, comp.g_eff);
                stamp_conductance(&mut builder, line.port2_pos, line.port2_neg, comp.g_eff);
            }
        }

        for comp in mm_comp {
            for (ri, &rn) in comp.port_nodes.iter().enumerate() {
                if rn == 0 {
                    continue;
                }
                for (ci, &cn) in comp.port_nodes.iter().enumerate() {
                    if cn == 0 {
                        continue;
                    }
                    let g = comp.g_eq[ri][ci];
                    if g.is_finite() && g.abs() > 0.0 {
                        builder.add(rn - 1, cn - 1, g);
                    }
                }
            }
        }

        for d in &self.clamp_diodes {
            let (cols, col_len) = unique_node_cols(&[d.anode, d.cathode]);
            for &col in &cols[..col_len] {
                let h = 1e-7 * x[col].abs().max(1.0);
                let inv_2h = 0.5 / h;
                let ip = clamp_diode_current(d, v_at(d.anode, col, h), v_at(d.cathode, col, h));
                let im = clamp_diode_current(d, v_at(d.anode, col, -h), v_at(d.cathode, col, -h));
                let di = (ip - im) * inv_2h;
                if d.anode != 0 {
                    builder.add(d.anode - 1, col, di);
                }
                if d.cathode != 0 {
                    builder.add(d.cathode - 1, col, -di);
                }
            }
        }

        for s in stamps {
            stamp_conductance(&mut builder, s.pin_node, s.vdd_node, s.g_pu);
            stamp_conductance(&mut builder, s.pin_node, s.vss_node, s.g_pd + s.g_leak);
        }

        if opts.gmin != 0.0 {
            for r in 0..n_v {
                builder.add(r, r, opts.gmin);
            }
        }

        builder.to_csc()
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_newton(
        &self,
        x: &mut [f64],
        cap_comp: &[CompanionEntry],
        ind_comp: &[CompanionEntry],
        ltra_comp: &[LtraCompanion],
        mm_comp: &[MacromodelCompanion],
        ltra_dc_mode: bool,
        stamps: &[RailNortonStamp],
        thermal_c: &BTreeMap<String, f64>,
        opts: &TransientOptions,
    ) -> (usize, f64, bool) {
        let n = x.len();
        let mut f = vec![0.0; n];
        let mut x_try = vec![0.0; n];
        let mut f_try = vec![0.0; n];
        let mut cached_perm: Option<Vec<usize>> = None;

        let mut res_norm = f64::INFINITY;
        for iter in 1..=opts.max_newton_steps {
            self.eval_residual(
                x,
                cap_comp,
                ind_comp,
                ltra_comp,
                mm_comp,
                ltra_dc_mode,
                stamps,
                thermal_c,
                opts,
                &mut f,
            );
            res_norm = f.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
            if !res_norm.is_finite() {
                return (iter, res_norm, false);
            }
            if res_norm < opts.i_tol {
                return (iter, res_norm, true);
            }

            let j_csc = self.assemble_sparse_jacobian(
                x,
                cap_comp,
                ind_comp,
                ltra_comp,
                mm_comp,
                ltra_dc_mode,
                stamps,
                thermal_c,
                opts,
            );
            let perm = cached_perm.get_or_insert_with(|| fill_reducing_ordering(&j_csc));
            let lu = SparseLuFactor::factorize_with_ordering(&j_csc, perm, 0.1);
            let neg_f: Vec<f64> = f.iter().map(|v| -v).collect();
            let mut dx = lu.solve(&neg_f);

            let max_dx = dx.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
            if !max_dx.is_finite() {
                return (iter, res_norm, false);
            }
            if max_dx > opts.max_step_v {
                let s = opts.max_step_v / max_dx;
                for d in &mut dx {
                    *d *= s;
                }
            }

            // Backtracking line search to protect nonlinear diode/MOSFET steps.
            let mut alpha = 1.0;
            let mut accepted = false;
            for _ in 0..8 {
                for i in 0..n {
                    x_try[i] = x[i] + alpha * dx[i];
                }
                self.eval_residual(
                    &x_try,
                    cap_comp,
                    ind_comp,
                    ltra_comp,
                    mm_comp,
                    ltra_dc_mode,
                    stamps,
                    thermal_c,
                    opts,
                    &mut f_try,
                );
                let try_norm = f_try.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
                if try_norm.is_finite() && (try_norm < res_norm || alpha <= 0.0625) {
                    x.copy_from_slice(&x_try);
                    res_norm = try_norm;
                    accepted = true;
                    break;
                }
                alpha *= 0.5;
            }
            if !accepted {
                return (iter, res_norm, false);
            }

            let step_norm = dx.iter().map(|v| (v * alpha).abs()).fold(0.0_f64, f64::max);
            if res_norm < opts.i_tol && step_norm < opts.v_tol {
                return (iter, res_norm, true);
            }
        }
        (opts.max_newton_steps, res_norm, res_norm < opts.i_tol)
    }
}

#[inline]
fn voltage_at(x: &[f64], idx: usize) -> f64 {
    if idx == 0 {
        0.0
    } else {
        x[idx - 1]
    }
}

#[inline]
fn stamp_kcl(out: &mut [f64], from: usize, to: usize, current: f64) {
    if from != 0 {
        out[from - 1] += current;
    }
    if to != 0 {
        out[to - 1] -= current;
    }
}

fn mosfet_i(
    q: &crate::mosfet::MosfetParams,
    vg: f64,
    vd: f64,
    vs: f64,
    condition: Option<&OperatingCondition>,
) -> (f64, bool) {
    match q.model {
        MosfetModel::ShichmanHodges => {
            let op = operating_point(q, vg, vd, vs);
            (op.i, op.in_is_drain)
        }
        MosfetModel::Bsim(id) => {
            let p = bsim::profile(id);
            let op = match condition {
                Some(cond) => {
                    bsim::operating_point_at_condition(p, vg, vd, vs, q.w_um, q.l_um, cond)
                        .expect("bsim condition gated by initialize")
                }
                None => bsim::operating_point(p, vg, vd, vs, q.w_um, q.l_um)
                    .expect("bsim profile gated by initialize"),
            };
            (op.i, op.in_is_drain)
        }
    }
}

#[inline]
fn unique_node_cols(nodes: &[usize]) -> ([usize; 4], usize) {
    let mut cols = [0usize; 4];
    let mut len = 0usize;
    for &nd in nodes {
        if nd == 0 {
            continue;
        }
        let c = nd - 1;
        if !cols[..len].contains(&c) {
            cols[len] = c;
            len += 1;
        }
    }
    (cols, len)
}

// ============================================================================
// TODO V3-022 — Adaptive High-Order Stiff DAE Transient Integrator
// (BDF-1..5 Nordsieck, L-stable TR-BDF2, LTE WRMS, BreakpointQueue & Brent)
// ============================================================================

/// Fixed-step BDF-1..5 coefficients `(beta_0, alpha[1..=order])` for
/// `x_n - sum_{k=1..=p} alpha_k * x_{n-k} = h * beta_0 * f(t_n, x_n)`.
pub fn bdf_coefficients(order: usize) -> (f64, &'static [f64]) {
    match order {
        1 => (1.0, &[1.0]),
        2 => (2.0 / 3.0, &[4.0 / 3.0, -1.0 / 3.0]),
        3 => (6.0 / 11.0, &[18.0 / 11.0, -9.0 / 11.0, 2.0 / 11.0]),
        4 => (
            12.0 / 25.0,
            &[48.0 / 25.0, -36.0 / 25.0, 16.0 / 25.0, -3.0 / 25.0],
        ),
        _ => (
            60.0 / 137.0,
            &[
                300.0 / 137.0,
                -300.0 / 137.0,
                200.0 / 137.0,
                -75.0 / 137.0,
                12.0 / 137.0,
            ],
        ),
    }
}

/// Weighted RMS norm `||e||_WRMS = sqrt( (1/N) * sum (e_i / (atol + rtol * |x_i|))^2 )`.
pub fn lte_wrms_norm(err: &[f64], x: &[f64], rtol: f64, atol: f64) -> f64 {
    if err.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0_f64;
    for (e, xi) in err.iter().zip(x.iter()) {
        let w = atol + rtol * xi.abs();
        let r = e / w;
        sum_sq += r * r;
    }
    (sum_sq / (err.len() as f64)).sqrt()
}

/// Adaptive LTE step-size controller: `h_new = 0.85 * h * (tol / ||LTE||_WRMS)^(1 / (p + 1))`.
pub fn lte_next_step_size(h: f64, lte_wrms: f64, order: usize, min_h: f64, max_h: f64) -> f64 {
    let p = order.clamp(1, 5) as f64;
    let ratio = if lte_wrms <= 1e-16 {
        2.0
    } else {
        (0.85 * (1.0 / lte_wrms).powf(1.0 / (p + 1.0))).clamp(0.2, 2.0)
    };
    (h * ratio).clamp(min_h, max_h)
}

/// Exact sorted breakpoint queue for PWL / PULSE source corners and switching instants.
#[derive(Debug, Clone, Default)]
pub struct BreakpointQueue {
    points: Vec<f64>,
    cursor: usize,
}

impl BreakpointQueue {
    pub fn new(mut times: Vec<f64>) -> Self {
        times.retain(|t| t.is_finite() && *t >= 0.0);
        times.sort_by(|a, b| a.total_cmp(b));
        times.dedup_by(|a, b| (*a - *b).abs() <= 1e-15);
        Self {
            points: times,
            cursor: 0,
        }
    }

    /// Return the next breakpoint strictly greater than `t_now + 1e-15`.
    pub fn next_after(&mut self, t_now: f64) -> Option<f64> {
        while self.cursor < self.points.len() && self.points[self.cursor] <= t_now + 1e-15 {
            self.cursor += 1;
        }
        self.points.get(self.cursor).copied()
    }

    /// Clamp a proposed step `h` so `t_now + h` lands exactly on the next breakpoint if crossed.
    /// Returns `(clamped_h, hit_breakpoint)`.
    pub fn clamp_step(&mut self, t_now: f64, h: f64) -> (f64, bool) {
        if let Some(bp) = self.next_after(t_now) {
            if t_now + h >= bp - 1e-15 {
                return ((bp - t_now).max(1e-15), true);
            }
        }
        (h, false)
    }
}

/// Brent's method zero-crossing root finder for exact switching-event localization on `[a, b]`.
pub fn brent_zero_crossing<F>(
    mut f: F,
    mut a: f64,
    mut b: f64,
    tol: f64,
    max_iters: usize,
) -> Option<f64>
where
    F: FnMut(f64) -> f64,
{
    let mut fa = f(a);
    let mut fb = f(b);
    if fa * fb > 0.0 {
        return None;
    }
    if fa.abs() < fb.abs() {
        std::mem::swap(&mut a, &mut b);
        std::mem::swap(&mut fa, &mut fb);
    }
    let mut c = a;
    let mut fc = fa;
    let mut d = b - a;
    let mut mflag = true;

    for _ in 0..max_iters {
        if fb.abs() <= tol || (b - a).abs() <= tol {
            return Some(b);
        }
        let mut s = if (fa - fc).abs() > 1e-30 && (fb - fc).abs() > 1e-30 {
            // Inverse quadratic interpolation
            a * fb * fc / ((fa - fb) * (fa - fc))
                + b * fa * fc / ((fb - fa) * (fb - fc))
                + c * fa * fb / ((fc - fa) * (fc - fb))
        } else {
            // Secant step
            b - fb * (b - a) / (fb - fa)
        };
        let cond1 =
            !((3.0 * a + b) / 4.0..=b).contains(&s) && !(b..=(3.0 * a + b) / 4.0).contains(&s);
        let cond2 = mflag && (s - b).abs() >= (b - c).abs() * 0.5;
        let cond3 = !mflag && (s - b).abs() >= (c - d).abs() * 0.5;
        let cond4 = mflag && (b - c).abs() < tol;
        let cond5 = !mflag && (c - d).abs() < tol;
        if cond1 || cond2 || cond3 || cond4 || cond5 {
            s = 0.5 * (a + b);
            mflag = true;
        } else {
            mflag = false;
        }
        let fs = f(s);
        d = c;
        c = b;
        fc = fb;
        if fa * fs < 0.0 {
            b = s;
            fb = fs;
        } else {
            a = s;
            fa = fs;
        }
        if fa.abs() < fb.abs() {
            std::mem::swap(&mut a, &mut b);
            std::mem::swap(&mut fa, &mut fb);
        }
    }
    Some(b)
}

/// Configuration for the high-order stiff DAE integrator (`BDF-1..5` & `TR-BDF2`).
#[derive(Debug, Clone, Copy)]
pub struct StiffDaeConfig {
    pub max_order: usize,
    pub rtol: f64,
    pub atol: f64,
    pub h_init: f64,
    pub h_min: f64,
    pub h_max: f64,
    pub max_steps: usize,
}

impl Default for StiffDaeConfig {
    fn default() -> Self {
        Self {
            max_order: 5,
            rtol: 1e-6,
            atol: 1e-9,
            h_init: 1e-4,
            h_min: 1e-12,
            h_max: 1e-1,
            max_steps: 200_000,
        }
    }
}

/// Result of a stiff DAE transient integration.
#[derive(Debug, Clone)]
pub struct StiffDaeResult {
    pub t: f64,
    pub x: Vec<f64>,
    pub steps_accepted: usize,
    pub steps_rejected: usize,
    pub max_order_used: usize,
    pub breakpoints_hit: usize,
}

fn solve_small_dense(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let mut m = a.to_vec();
    let mut rhs = b.to_vec();
    for k in 0..n {
        let mut piv = k;
        let mut max_v = m[k][k].abs();
        for (i, row) in m.iter().enumerate().skip(k + 1) {
            if row[k].abs() > max_v {
                max_v = row[k].abs();
                piv = i;
            }
        }
        if max_v < 1e-15 || !max_v.is_finite() {
            return None;
        }
        if piv != k {
            m.swap(k, piv);
            rhs.swap(k, piv);
        }
        let diag = m[k][k];
        for i in (k + 1)..n {
            let fac = m[i][k] / diag;
            if fac != 0.0 {
                for j in k..n {
                    m[i][j] -= fac * m[k][j];
                }
                rhs[i] -= fac * rhs[k];
            }
        }
    }
    let mut x = vec![0.0_f64; n];
    for i in (0..n).rev() {
        let mut s = rhs[i];
        for j in (i + 1)..n {
            s -= m[i][j] * x[j];
        }
        x[i] = s / m[i][i];
    }
    Some(x)
}

/// Integrate `dx/dt = f(t, x)` on `[t0, t_end]` using fixed-step high-order BDF-`order` (1..=5)
/// bootstrapped with L-stable TR-BDF2 for the initial `order - 1` history points.
pub fn integrate_bdf_fixed_order<F, J>(
    x0: &[f64],
    t0: f64,
    t_end: f64,
    order: usize,
    h: f64,
    mut rhs: F,
    mut jac: J,
) -> Result<Vec<f64>, String>
where
    F: FnMut(f64, &[f64]) -> Vec<f64>,
    J: FnMut(f64, &[f64]) -> Vec<Vec<f64>>,
{
    let p = order.clamp(1, 5);
    let n = x0.len();
    let n_steps = ((t_end - t0) / h).round().max(1.0) as usize;
    let dt = (t_end - t0) / (n_steps as f64);

    let mut history: Vec<Vec<f64>> = Vec::with_capacity(p + 1);
    history.push(x0.to_vec());
    let mut t = t0;

    let gamma = 2.0_f64 - 2.0_f64.sqrt();
    let d_coeff = gamma * 0.5;
    let w_coeff = (1.0 - gamma) / (2.0 - gamma);
    let c1 = 1.0 / (gamma * (2.0 - gamma));
    let c0 = (1.0 - gamma) * (1.0 - gamma) / (gamma * (2.0 - gamma));
    let (beta0, alphas) = bdf_coefficients(p);

    for step in 1..=n_steps {
        let t_next = t + dt;
        let x_new = if step < p {
            // High-accuracy L-stable TR-BDF2 sub-stepped bootstrap for initial p - 1 history points
            let sub_steps = 512usize;
            let h_sub = dt / (sub_steps as f64);
            let mut ts = t;
            let mut xs = history.last().unwrap().clone();
            for _ in 0..sub_steps {
                let t_g = ts + gamma * h_sub;
                let f0 = rhs(ts, &xs);
                let mut x_g = xs.clone();
                for _ in 0..12 {
                    let fg = rhs(t_g, &x_g);
                    let mut g = vec![0.0_f64; n];
                    let mut g_inf = 0.0_f64;
                    for i in 0..n {
                        g[i] = x_g[i] - xs[i] - d_coeff * h_sub * (f0[i] + fg[i]);
                        g_inf = g_inf.max(g[i].abs());
                    }
                    if g_inf < 1e-14 {
                        break;
                    }
                    let jf = jac(t_g, &x_g);
                    let mut jg = vec![vec![0.0_f64; n]; n];
                    for i in 0..n {
                        for j in 0..n {
                            jg[i][j] =
                                (if i == j { 1.0 } else { 0.0 }) - d_coeff * h_sub * jf[i][j];
                        }
                    }
                    let neg_g: Vec<f64> = g.iter().map(|v| -v).collect();
                    let dx = solve_small_dense(&jg, &neg_g).ok_or_else(|| {
                        format!("singular Jacobian in TR-BDF2 bootstrap at t={t_g:.6e}")
                    })?;
                    for i in 0..n {
                        x_g[i] += dx[i];
                    }
                }
                let ts_next = ts + h_sub;
                let mut xn = x_g.clone();
                for _ in 0..12 {
                    let fn1 = rhs(ts_next, &xn);
                    let mut g = vec![0.0_f64; n];
                    let mut g_inf = 0.0_f64;
                    for i in 0..n {
                        g[i] = xn[i] - c1 * x_g[i] + c0 * xs[i] - w_coeff * h_sub * fn1[i];
                        g_inf = g_inf.max(g[i].abs());
                    }
                    if g_inf < 1e-14 {
                        break;
                    }
                    let jf = jac(ts_next, &xn);
                    let mut jg = vec![vec![0.0_f64; n]; n];
                    for i in 0..n {
                        for j in 0..n {
                            jg[i][j] =
                                (if i == j { 1.0 } else { 0.0 }) - w_coeff * h_sub * jf[i][j];
                        }
                    }
                    let neg_g: Vec<f64> = g.iter().map(|v| -v).collect();
                    let dx = solve_small_dense(&jg, &neg_g).ok_or_else(|| {
                        format!("singular Jacobian in TR-BDF2 bootstrap at t={ts_next:.6e}")
                    })?;
                    for i in 0..n {
                        xn[i] += dx[i];
                    }
                }
                xs = xn;
                ts = ts_next;
            }
            xs
        } else {
            // History combination: sum_{k=1..=p} alpha_k * x_{n-k}
            let mut hist_sum = vec![0.0_f64; n];
            for (k, &ak) in alphas.iter().enumerate() {
                let xk = &history[history.len() - 1 - k];
                for i in 0..n {
                    hist_sum[i] += ak * xk[i];
                }
            }

            // Implicit Newton solve for G(x) = x - hist_sum - dt * beta0 * f(t_next, x) = 0
            let mut xn = history.last().unwrap().clone();
            for _ in 0..16 {
                let f_val = rhs(t_next, &xn);
                let mut g = vec![0.0_f64; n];
                let mut g_inf = 0.0_f64;
                for i in 0..n {
                    g[i] = xn[i] - hist_sum[i] - dt * beta0 * f_val[i];
                    g_inf = g_inf.max(g[i].abs());
                }
                if g_inf < 1e-14 {
                    break;
                }
                let jf = jac(t_next, &xn);
                let mut jg = vec![vec![0.0_f64; n]; n];
                for i in 0..n {
                    for j in 0..n {
                        jg[i][j] = (if i == j { 1.0 } else { 0.0 }) - dt * beta0 * jf[i][j];
                    }
                }
                let neg_g: Vec<f64> = g.iter().map(|v| -v).collect();
                let dx = solve_small_dense(&jg, &neg_g)
                    .ok_or_else(|| format!("singular Jacobian in BDF-{p} at t={t_next:.6e}"))?;
                for i in 0..n {
                    xn[i] += dx[i];
                }
            }
            xn
        };

        history.push(x_new);
        if history.len() > p + 1 {
            history.remove(0);
        }
        t = t_next;
    }

    Ok(history.pop().unwrap())
}

/// Adaptive L-stable TR-BDF2 (`gamma = 2 - sqrt(2)`) stiff DAE integrator with
/// LTE WRMS step-size control and exact breakpoint clamping.
pub fn integrate_tr_bdf2_adaptive<F, J>(
    x0: &[f64],
    t0: f64,
    t_end: f64,
    cfg: StiffDaeConfig,
    mut breakpoints: BreakpointQueue,
    mut rhs: F,
    mut jac: J,
) -> Result<StiffDaeResult, String>
where
    F: FnMut(f64, &[f64]) -> Vec<f64>,
    J: FnMut(f64, &[f64]) -> Vec<Vec<f64>>,
{
    let n = x0.len();
    let gamma = 2.0_f64 - 2.0_f64.sqrt();
    let d_coeff = gamma * 0.5;
    let w_coeff = (1.0 - gamma) / (2.0 - gamma);

    let mut t = t0;
    let mut x = x0.to_vec();
    let mut h = cfg.h_init.clamp(cfg.h_min, cfg.h_max);
    let mut accepted = 0usize;
    let mut rejected = 0usize;
    let mut breakpoints_hit = 0usize;

    for _ in 0..cfg.max_steps {
        if t >= t_end - 1e-14 {
            return Ok(StiffDaeResult {
                t,
                x,
                steps_accepted: accepted,
                steps_rejected: rejected,
                max_order_used: 2,
                breakpoints_hit,
            });
        }
        let mut h_try = h.min(t_end - t);
        let (h_clamped, hit_bp) = breakpoints.clamp_step(t, h_try);
        h_try = h_clamped;

        // Stage 1: Trapezoidal step to t_g = t + gamma * h_try
        let t_g = t + gamma * h_try;
        let f0 = rhs(t, &x);
        let mut x_g = x.clone();
        let mut ok1 = false;
        for _ in 0..16 {
            let fg = rhs(t_g, &x_g);
            let mut g = vec![0.0_f64; n];
            let mut g_inf = 0.0_f64;
            for i in 0..n {
                g[i] = x_g[i] - x[i] - d_coeff * h_try * (f0[i] + fg[i]);
                g_inf = g_inf.max(g[i].abs());
            }
            if g_inf < 1e-12 {
                ok1 = true;
                break;
            }
            let jf = jac(t_g, &x_g);
            let mut jg = vec![vec![0.0_f64; n]; n];
            for i in 0..n {
                for j in 0..n {
                    jg[i][j] = (if i == j { 1.0 } else { 0.0 }) - d_coeff * h_try * jf[i][j];
                }
            }
            let neg_g: Vec<f64> = g.iter().map(|v| -v).collect();
            let Some(dx) = solve_small_dense(&jg, &neg_g) else {
                break;
            };
            for i in 0..n {
                x_g[i] += dx[i];
            }
        }
        if !ok1 {
            rejected += 1;
            h = (h_try * 0.5).max(cfg.h_min);
            continue;
        }

        // Stage 2: BDF-2 step to t_next = t + h_try
        let t_next = t + h_try;
        let c1 = 1.0 / (gamma * (2.0 - gamma));
        let c0 = (1.0 - gamma) * (1.0 - gamma) / (gamma * (2.0 - gamma));
        let mut x_next = x_g.clone();
        let mut ok2 = false;
        for _ in 0..16 {
            let fn1 = rhs(t_next, &x_next);
            let mut g = vec![0.0_f64; n];
            let mut g_inf = 0.0_f64;
            for i in 0..n {
                g[i] = x_next[i] - c1 * x_g[i] + c0 * x[i] - w_coeff * h_try * fn1[i];
                g_inf = g_inf.max(g[i].abs());
            }
            if g_inf < 1e-12 {
                ok2 = true;
                break;
            }
            let jf = jac(t_next, &x_next);
            let mut jg = vec![vec![0.0_f64; n]; n];
            for i in 0..n {
                for j in 0..n {
                    jg[i][j] = (if i == j { 1.0 } else { 0.0 }) - w_coeff * h_try * jf[i][j];
                }
            }
            let neg_g: Vec<f64> = g.iter().map(|v| -v).collect();
            let Some(dx) = solve_small_dense(&jg, &neg_g) else {
                break;
            };
            for i in 0..n {
                x_next[i] += dx[i];
            }
        }
        if !ok2 {
            rejected += 1;
            h = (h_try * 0.5).max(cfg.h_min);
            continue;
        }

        // Embedded TR-BDF2 LTE estimate (Bank et al. / Hosea & Shampine)
        let fg = rhs(t_g, &x_g);
        let fn1 = rhs(t_next, &x_next);
        let k_err = (-3.0 * gamma * gamma + 4.0 * gamma - 2.0) / (12.0 * (2.0 - gamma));
        let mut lte = vec![0.0_f64; n];
        for i in 0..n {
            lte[i] = k_err
                * h_try
                * ((1.0 / gamma) * f0[i] - (1.0 / (gamma * (1.0 - gamma))) * fg[i]
                    + (1.0 / (1.0 - gamma)) * fn1[i]);
        }
        let wrms = lte_wrms_norm(&lte, &x_next, cfg.rtol, cfg.atol);
        if wrms <= 1.0 || h_try <= cfg.h_min * 1.01 {
            t = t_next;
            x = x_next;
            accepted += 1;
            if hit_bp {
                breakpoints_hit += 1;
                // Clamp step gently after discontinuity to prevent ringing
                h = h_try.min(cfg.h_init);
            } else {
                h = lte_next_step_size(h_try, wrms, 2, cfg.h_min, cfg.h_max);
            }
        } else {
            rejected += 1;
            h = lte_next_step_size(h_try, wrms, 2, cfg.h_min, cfg.h_max).min(h_try * 0.5);
        }
    }

    Err(format!(
        "TR-BDF2 exceeded {} steps at t={t:.6e}/{t_end:.6e}",
        cfg.max_steps
    ))
}

#[cfg(test)]
mod transient_tests {
    use super::*;
    use crate::admission;

    #[test]
    fn rc_step_response_matches_analytic_exponential() {
        let mut nl = Netlist::new(&["gnd", "vin", "vout"]);
        nl.add_v_source("vin", "gnd", 5.0, "V1");
        nl.add_resistor("vin", "vout", 1_000.0, "R1");

        let mut tc = TransientCircuit::new(nl);
        tc.add_capacitor("vout", "gnd", 100e-12, Some(0.0), "C1")
            .unwrap();

        let opts = TransientOptions::default();
        let mut state = tc.initialize(&[], &opts, admission()).unwrap();
        let out_idx = tc.node_index("vout").unwrap();
        assert!(TransientCircuit::node_voltage(&state, out_idx).abs() < 1e-4);

        // Step 100 ns (= 1 tau = RC) in 2 ns increments.
        let dt = 2e-9;
        for _ in 0..50 {
            tc.step(&mut state, dt, &[], &opts).unwrap();
        }
        let v_sim = TransientCircuit::node_voltage(&state, out_idx);
        let v_exact = 5.0 * (1.0 - (-1.0_f64).exp());
        let rel_err = (v_sim - v_exact).abs() / v_exact;
        assert!(
            rel_err < 5e-3,
            "RC 1-tau mismatch: sim={v_sim:.6}, exact={v_exact:.6}, rel_err={rel_err:.4e}"
        );
    }

    #[test]
    fn rl_step_current_matches_analytic_exponential() {
        let mut nl = Netlist::new(&["gnd", "vin", "mid"]);
        nl.add_v_source("vin", "gnd", 5.0, "V1");
        nl.add_resistor("vin", "mid", 100.0, "R1");

        let mut tc = TransientCircuit::new(nl);
        // L = 10 uH, R_total = 100 Ohm -> tau = L/R = 100 ns
        tc.add_inductor("mid", "gnd", 10e-6, 0.0, Some(0.0), "L1")
            .unwrap();

        let opts = TransientOptions::default();
        let mut state = tc.initialize(&[], &opts, admission()).unwrap();
        for _ in 0..50 {
            tc.step(&mut state, 2e-9, &[], &opts).unwrap();
        }
        let i_sim = state.ind_i[0];
        let i_exact = (5.0 / 100.0) * (1.0 - (-1.0_f64).exp());
        let rel_err = (i_sim - i_exact).abs() / i_exact;
        assert!(
            rel_err < 5e-3,
            "RL 1-tau mismatch: sim={i_sim:.6}, exact={i_exact:.6}, rel_err={rel_err:.4e}"
        );
    }

    #[test]
    fn electro_thermal_joule_heating_raises_temperature_and_resistance() {
        let mut nl = Netlist::new(&["gnd", "vdd"]);
        nl.add_v_source("vdd", "gnd", 5.0, "V1");
        nl.add_resistor("vdd", "gnd", 10.0, "R_heater");

        let mut tc = TransientCircuit::new(nl);
        tc.add_thermal_node(ThermalNode {
            element_label: "R_heater".to_string(),
            t_amb_c: 25.0,
            r_th_c_per_w: 40.0, // 40 C/W
            c_th_j_per_c: 1e-3, // 1 mJ/C -> thermal tau = 40 ms
            alpha_tcr_per_c: 0.004,
        });

        let opts = TransientOptions::default();
        let mut state = tc.initialize(&[], &opts, admission()).unwrap();
        for _ in 0..20 {
            tc.step(&mut state, 2e-3, &[], &opts).unwrap();
        }
        let t_final = *state.thermal_c.get("R_heater").unwrap();
        assert!(
            t_final > 70.0 && t_final < 130.0,
            "expected coupled self-limiting Joule rise, got {t_final:.2} C"
        );
    }
    #[test]
    fn wave4a_sparse_transient_solves_over_500_node_rc_diode_ladder() {
        use crate::devices::DiodeParams;
        use ep_core::admission::{AdmissionBudgets, AdmissionController};
        use std::time::Instant;

        let n_stages = 550usize;
        let mut nl = Netlist::new(&["gnd"]);
        for k in 1..=n_stages {
            nl.ensure_node(&format!("n{k}"));
        }
        nl.add_v_source("n1", "gnd", 3.3, "V_IN");
        for k in 1..n_stages {
            nl.add_resistor(
                &format!("n{k}"),
                &format!("n{}", k + 1),
                50.0,
                &format!("R_{k}"),
            );
            if k % 25 == 0 {
                nl.add_diode(
                    &format!("n{}", k + 1),
                    "gnd",
                    DiodeParams::default(),
                    &format!("D_{k}"),
                );
            }
        }
        nl.add_resistor(&format!("n{n_stages}"), "gnd", 1000.0, "R_END");

        let mut tc = TransientCircuit::new(nl);
        for k in (10..=n_stages).step_by(10) {
            tc.add_capacitor(
                &format!("n{k}"),
                "gnd",
                10e-12,
                Some(0.0),
                &format!("C_{k}"),
            )
            .unwrap();
        }

        let ctrl = AdmissionController {
            budgets: AdmissionBudgets {
                mna_max_nodes: 2048,
                mna_max_voltage_sources: 64,
                ..AdmissionBudgets::default()
            },
        };
        let opts = TransientOptions::default();
        let t0 = Instant::now();
        let mut state = tc
            .initialize(&[], &opts, &ctrl)
            .expect("550-node transient initialized");
        for _ in 0..10 {
            let rep = tc
                .step(&mut state, 5e-9, &[], &opts)
                .expect("550-node transient step");
            assert!(
                rep.newton_iterations > 0,
                "expected at least one Newton iteration"
            );
            assert!(
                rep.residual_norm.is_finite() && rep.residual_norm < 1e-7,
                "high KCL residual: {}",
                rep.residual_norm
            );
        }
        let elapsed = t0.elapsed();
        let v_mid = TransientCircuit::node_voltage(&state, tc.node_index("n250").unwrap());
        assert!(
            v_mid.is_finite() && v_mid > 0.0 && v_mid < 3.3,
            "unexpected mid voltage {v_mid}"
        );
        eprintln!("[Wave 4A Sparse Transient] 550-node nonlinear RC+diode ladder (init + 10 TR-BDF2 steps): {:?}, V(n250)={:.4}V", elapsed, v_mid);
    }
}
