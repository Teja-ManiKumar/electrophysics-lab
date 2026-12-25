//! TODO V3-018 — Emerging Device Compact Models:
//! - Physical TEAM / Yakopcic Memristor
//! - ReRAM Filamentary Gap State ODE
//! - Landau-Khalatnikov Ferroelectric Capacitor (E = 2*alpha*P + 4*beta*P^3 + 6*gamma*P^5 + rho*dP/dt)

use serde::{Deserialize, Serialize};

/// TEAM / Yakopcic physical memristor parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMemristorParams {
    pub r_on_ohm: f64,
    pub r_off_ohm: f64,
    pub v_on_v: f64,
    pub v_off_v: f64,
    pub k_on: f64,
    pub k_off: f64,
    pub alpha_on: f64,
    pub alpha_off: f64,
}

impl Default for TeamMemristorParams {
    fn default() -> Self {
        Self {
            r_on_ohm: 100.0,
            r_off_ohm: 10_000.0,
            v_on_v: 0.25,
            v_off_v: -0.25,
            k_on: 5.0e3,
            k_off: 5.0e3,
            alpha_on: 2.0,
            alpha_off: 2.0,
        }
    }
}

/// Evaluate memristor current `I(v, x)` (strictly passive: `v * I >= 0`) and advance state `x in [0, 1]`.
pub fn step_team_memristor(p: &TeamMemristorParams, v: f64, x: f64, dt_s: f64) -> (f64, f64) {
    let xc = x.clamp(0.0, 1.0);
    let r_eff = p.r_on_ohm * xc + p.r_off_ohm * (1.0 - xc);
    let i = v / r_eff.max(1e-3);
    let dx_dt = if v > p.v_on_v {
        p.k_on * ((v / p.v_on_v) - 1.0).powf(p.alpha_on) * (1.0 - xc)
    } else if v < p.v_off_v {
        -p.k_off * ((v / p.v_off_v) - 1.0).powf(p.alpha_off) * xc
    } else {
        0.0
    };
    let x_next = (xc + dx_dt * dt_s).clamp(0.0, 1.0);
    (i, x_next)
}

/// ReRAM filamentary gap ODE parameters (Stanford-PKU class).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReramParams {
    pub g_min_m: f64,
    pub g_max_m: f64,
    pub i0_a: f64,
    pub g0_m: f64,
    pub v0_v: f64,
    pub vel0_m_s: f64,
}

impl Default for ReramParams {
    fn default() -> Self {
        Self {
            g_min_m: 0.2e-9,
            g_max_m: 1.7e-9,
            i0_a: 1.0e-3,
            g0_m: 0.25e-9,
            v0_v: 0.25,
            vel0_m_s: 1.0e-3,
        }
    }
}

/// Evaluate ReRAM filamentary current `I = I0 * exp(-g/g0) * sinh(V/V0)` and advance gap `g`.
pub fn step_reram_filament(p: &ReramParams, v: f64, gap_m: f64, dt_s: f64) -> (f64, f64) {
    let g = gap_m.clamp(p.g_min_m, p.g_max_m);
    let i = p.i0_a * (-g / p.g0_m).exp() * (v / p.v0_v).clamp(-20.0, 20.0).sinh();
    let dg_dt = -p.vel0_m_s * (v / p.v0_v).clamp(-10.0, 10.0).sinh();
    let g_next = (g + dg_dt * dt_s).clamp(p.g_min_m, p.g_max_m);
    (i, g_next)
}

/// Landau-Khalatnikov ferroelectric capacitor parameters (HZO / PZT class):
///   `E = 2*alpha*P + 4*beta*P^3 + 6*gamma*P^5 + rho * dP/dt`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FerroelectricLkParams {
    pub alpha: f64, // < 0 for ferroelectric double-well
    pub beta: f64,  // > 0
    pub gamma: f64, // >= 0
    pub rho: f64,   // > 0 viscosity (Ohm*m)
    pub thickness_m: f64,
    pub area_m2: f64,
}

impl Default for FerroelectricLkParams {
    fn default() -> Self {
        // HZO-class ferroelectric: Pr ~ 0.22 C/m^2, Ec ~ 1.0e8 V/m
        Self {
            alpha: -3.5e8,
            beta: 3.6e9,
            gamma: 0.0,
            rho: 0.5,
            thickness_m: 10.0e-9,
            area_m2: 1.0e-12,
        }
    }
}

/// Integrate one Landau-Khalatnikov step: `dP/dt = (E - (2*alpha*P + 4*beta*P^3 + 6*gamma*P^5)) / rho`.
/// Returns `(p_next_c_m2, i_cap_a)`.
pub fn step_landau_khalatnikov(
    p: &FerroelectricLkParams,
    v_applied: f64,
    pol_c_m2: f64,
    dt_s: f64,
) -> (f64, f64) {
    let e_field = v_applied / p.thickness_m.max(1e-12);
    let e_int = 2.0 * p.alpha * pol_c_m2
        + 4.0 * p.beta * pol_c_m2.powi(3)
        + 6.0 * p.gamma * pol_c_m2.powi(5);
    let dp_dt = (e_field - e_int) / p.rho.max(1e-9);
    let p_next = (pol_c_m2 + dp_dt * dt_s).clamp(-1.0, 1.0);
    let i_cap = p.area_m2 * dp_dt;
    (p_next, i_cap)
}
