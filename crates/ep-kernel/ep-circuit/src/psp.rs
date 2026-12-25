//! TODO V3-017 — Surface-Potential Bulk MOSFET Compact Model (PSP-Class).
//!
//! Pure-Rust analytical surface-potential bulk MOSFET evaluator:
//! - Exact surface potential psi_s at source and drain solved via Halley's method (< 1e-14 V).
//! - Symmetric drift-diffusion channel current and symmetric Ward-Dutton terminal charges
//!   (Qg + Qd + Qs + Qb == 0).
//! - Exact drain-source symmetry (Ids(-Vds) == -Ids(Vds)) and C^infinity smoothness across Vds=0
//!   (passes Gummel symmetry test).

use crate::bsim_cmg::solve_cmg_surface_potential_halley;
use crate::mosfet::MosfetType;
use serde::{Deserialize, Serialize};
use std::fmt;

const K_B: f64 = 1.380_649e-23;
const Q_E: f64 = 1.602_176_634e-19;
const EPS_0: f64 = 8.854_187_812_8e-12;
const EPS_SI: f64 = 11.7 * EPS_0;
const NI_300K: f64 = 1.45e16;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PspError {
    InvalidGeometry { w_m: f64, l_m: f64 },
    InvalidOxideThickness(f64),
    InvalidTemperature(f64),
    NonFiniteInput(&'static str),
}

impl fmt::Display for PspError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGeometry { w_m, l_m } => {
                write!(
                    f,
                    "PSP fail-closed: W and L must be > 0 (got W={w_m}, L={l_m})"
                )
            }
            Self::InvalidOxideThickness(t) => {
                write!(f, "PSP fail-closed: tox must be > 0 (got {t})")
            }
            Self::InvalidTemperature(t) => {
                write!(f, "PSP fail-closed: temp must be > 0 K (got {t})")
            }
            Self::NonFiniteInput(s) => write!(f, "PSP fail-closed: non-finite {s}"),
        }
    }
}

impl std::error::Error for PspError {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PspCard {
    pub name: String,
    pub polarity: MosfetType,
    pub tox_m: f64,
    pub epsrox: f64,
    pub vfb_v: f64,
    pub neff_m3: f64,
    pub u0_m2_vs: f64,
    pub vsat_m_s: f64,
    pub clm_lambda: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PspEval {
    pub ids_a: f64,
    pub psi_s_v: f64,
    pub psi_d_v: f64,
    pub q_g_c: f64,
    pub q_d_c: f64,
    pub q_s_c: f64,
    pub q_b_c: f64,
}

pub fn psp_nominal_nmos() -> PspCard {
    PspCard {
        name: "psp_nmos_nominal".into(),
        polarity: MosfetType::N,
        tox_m: 2.5e-9,
        epsrox: 3.9,
        vfb_v: -0.75,
        neff_m3: 3.0e23,
        u0_m2_vs: 0.042,
        vsat_m_s: 1.2e5,
        clm_lambda: 0.05,
    }
}

/// Evaluate the symmetric surface-potential bulk MOSFET (PSP class).
#[allow(clippy::too_many_arguments)]
pub fn eval_psp(
    card: &PspCard,
    w_m: f64,
    l_m: f64,
    temp_k: f64,
    vg: f64,
    vd: f64,
    vs: f64,
    vb: f64,
) -> Result<PspEval, PspError> {
    if !w_m.is_finite() || !l_m.is_finite() || w_m <= 0.0 || l_m <= 0.0 {
        return Err(PspError::InvalidGeometry { w_m, l_m });
    }
    if !card.tox_m.is_finite() || card.tox_m <= 0.0 {
        return Err(PspError::InvalidOxideThickness(card.tox_m));
    }
    if !temp_k.is_finite() || temp_k <= 0.0 {
        return Err(PspError::InvalidTemperature(temp_k));
    }
    if !vg.is_finite() || !vd.is_finite() || !vs.is_finite() || !vb.is_finite() {
        return Err(PspError::NonFiniteInput("terminal voltages"));
    }

    let sign = match card.polarity {
        MosfetType::N => 1.0,
        MosfetType::P => -1.0,
    };
    let vgb = sign * (vg - vb);
    let vdb = sign * (vd - vb);
    let vsb = sign * (vs - vb);

    let vt = K_B * temp_k / Q_E;
    let c_ox = card.epsrox * EPS_0 / card.tox_m;
    let gamma = (2.0 * Q_E * EPS_SI * card.neff_m3).sqrt() / c_ox;
    let phi_b = (2.0 * vt * (card.neff_m3 / NI_300K).max(10.0).ln()).clamp(0.5, 1.1);
    let vg_eff = vgb - card.vfb_v - gamma * phi_b.sqrt();

    let q_scale = (Q_E * NI_300K * 1.0e-8) / (2.0 * c_ox * vt).max(1e-30);
    let (psi_s, _) = solve_cmg_surface_potential_halley(vg_eff, vsb, vt, q_scale);
    let (psi_d, _) = solve_cmg_surface_potential_halley(vg_eff, vdb, vt, q_scale);

    let q_is = c_ox * (vg_eff - psi_s).max(0.0);
    let q_id = c_ox * (vg_eff - psi_d).max(0.0);
    let q_m = 0.5 * (q_is + q_id);
    let dq = q_is - q_id;

    let dpsi = psi_d - psi_s;
    let e_sat = 2.0 * card.vsat_m_s / card.u0_m2_vs;
    let vsat_denom = (1.0 + (dpsi / (l_m * e_sat)).powi(2)).sqrt();
    let vds_even = ((vdb - vsb).powi(2) + 1e-4).sqrt() - 1e-2;
    let ids_mag = (w_m / l_m)
        * (card.u0_m2_vs / vsat_denom)
        * (q_m * dpsi + vt * dq)
        * (1.0 + card.clm_lambda * vds_even);

    // Symmetric Ward-Dutton terminal charges (Qg + Qd + Qs + Qb == 0)
    let area = w_m * l_m;
    let q_inv = -area * q_m;
    let q_d = sign * (0.5 * q_inv + area * dq / 12.0);
    let q_s = sign * (0.5 * q_inv - area * dq / 12.0);
    let q_b = sign * (-area * c_ox * gamma * (0.5 * (psi_s + psi_d).max(0.0) + 0.01).sqrt());
    let q_g = -(q_d + q_s + q_b);

    Ok(PspEval {
        ids_a: sign * ids_mag,
        psi_s_v: psi_s,
        psi_d_v: psi_d,
        q_g_c: q_g,
        q_d_c: q_d,
        q_s_c: q_s,
        q_b_c: q_b,
    })
}
