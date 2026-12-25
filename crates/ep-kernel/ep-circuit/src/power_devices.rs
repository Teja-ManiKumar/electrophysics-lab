//! TODO V3-018 — Power VDMOS Compact Model & Inductive Buck Switching Evaluator.
//!
//! Models nonlinear drain-gate Miller capacitance Crss(Vdg), nonlinear output capacitance
//! Coss(Vds), avalanche breakdown, and integrated body diode with reverse-recovery charge Qrr.

use crate::devices::{safe_exp_m1, VT_300K};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VdmosParams {
    pub vth_v: f64,
    pub kp_a_v2: f64,
    pub rds_on_ohm: f64,
    pub bv_dss_v: f64,
    pub cgs_f: f64,
    pub cgd_max_f: f64,
    pub cgd_min_f: f64,
    pub cgd_a: f64,
    pub cjo_body_f: f64,
    pub vj_body_v: f64,
    pub is_body_a: f64,
    pub tau_rr_s: f64,
}

impl VdmosParams {
    pub fn power_60v_nmos() -> Self {
        Self {
            vth_v: 3.0,
            kp_a_v2: 8.0,
            rds_on_ohm: 0.025,
            bv_dss_v: 60.0,
            cgs_f: 1.8e-9,
            cgd_max_f: 1.2e-9,
            cgd_min_f: 45.0e-12,
            cgd_a: 0.35,
            cjo_body_f: 900.0e-12,
            vj_body_v: 0.8,
            is_body_a: 1.0e-11,
            tau_rr_s: 35.0e-9,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VdmosEval {
    pub id_a: f64,
    pub i_body_a: f64,
    pub i_aval_a: f64,
    pub crss_f: f64,
    pub coss_f: f64,
    pub ciss_f: f64,
}

/// Smooth VDMOS nonlinear drain-gate Miller capacitance `Crss(Vdg)` (LTspice/VDMOS atan law).
#[inline]
pub fn vdmos_crss_f(p: &VdmosParams, vdg: f64) -> f64 {
    let frac = 0.5 - (p.cgd_a * vdg).atan() / std::f64::consts::PI;
    p.cgd_min_f + (p.cgd_max_f - p.cgd_min_f) * frac.clamp(0.0, 1.0)
}

/// Evaluate Power VDMOS channel current, body diode, avalanche breakdown, and Crss/Coss/Ciss.
pub fn eval_vdmos(p: &VdmosParams, vgs: f64, vds: f64) -> VdmosEval {
    let vov = (vgs - p.vth_v).max(0.0);
    let i_ch = if vds >= 0.0 {
        let i_raw = if vds < vov {
            p.kp_a_v2 * (vov * vds - 0.5 * vds * vds)
        } else {
            0.5 * p.kp_a_v2 * vov * vov
        };
        i_raw / (1.0 + p.rds_on_ohm * (i_raw / vds.max(1e-3)))
    } else {
        0.0
    };

    // Integrated body diode conducts for Vds < 0 (Vsd = -Vds > 0)
    let i_body = if vds < 0.0 {
        -p.is_body_a * safe_exp_m1((-vds) / (1.2 * VT_300K), 35.0)
    } else {
        0.0
    };

    // Avalanche breakdown for Vds > BV_dss
    let i_aval = if vds > p.bv_dss_v {
        1.0e-3 * safe_exp_m1((vds - p.bv_dss_v) / 0.5, 25.0)
    } else {
        0.0
    };

    let crss = vdmos_crss_f(p, vds - vgs);
    let cds = p.cjo_body_f / (1.0 + vds.max(0.0) / p.vj_body_v).sqrt();
    VdmosEval {
        id_a: i_ch + i_body + i_aval,
        i_body_a: i_body,
        i_aval_a: i_aval,
        crss_f: crss,
        coss_f: cds + crss,
        ciss_f: p.cgs_f + crss,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VdmosBuckTurnOnReport {
    pub miller_plateau_detected: bool,
    pub miller_plateau_vgs_v: f64,
    pub peak_reverse_recovery_a: f64,
    pub recovered_charge_c: f64,
    pub final_vds_v: f64,
}

/// Simulate VDMOS inductive buck turn-on (gate drive through `rg_ohm`, clamped load `i_load_a`
/// at bus `v_bus_v`), capturing the nonlinear `Crss` Miller plateau and body-diode `Qrr` spike.
pub fn simulate_vdmos_inductive_turn_on(
    p: &VdmosParams,
    v_bus_v: f64,
    i_load_a: f64,
    v_drive_v: f64,
    rg_ohm: f64,
    dt_s: f64,
    steps: usize,
) -> VdmosBuckTurnOnReport {
    let mut vgs = 0.0_f64;
    let mut vds = v_bus_v;
    let mut q_rr_stored = i_load_a * p.tau_rr_s;
    let mut miller_steps = 0usize;
    let mut miller_vgs_sum = 0.0_f64;
    let mut peak_irr = 0.0_f64;
    let mut q_rec = 0.0_f64;

    for _ in 0..steps {
        let ig = (v_drive_v - vgs) / rg_ohm.max(0.1);
        let ev = eval_vdmos(p, vgs, vds);
        if ev.id_a < i_load_a && vds >= v_bus_v - 1e-3 {
            // Phase 1: Ciss charging up to Miller threshold
            let dvgs = (ig / ev.ciss_f) * dt_s;
            vgs = (vgs + dvgs).min(v_drive_v);
            // Reverse recovery current spike as channel takes over freewheeling diode current
            if ev.id_a > 0.2 * i_load_a && q_rr_stored > 0.0 {
                let i_rr = (q_rr_stored / p.tau_rr_s).min(0.6 * i_load_a);
                peak_irr = peak_irr.max(i_rr);
                let dq = (i_rr * dt_s).min(q_rr_stored);
                q_rr_stored -= dq;
                q_rec += dq;
            }
        } else if vds > 0.5 {
            // Phase 2: Miller plateau — gate current discharges nonlinear Crss(Vdg)
            let dvds = -(ig / ev.crss_f.max(1e-12)) * dt_s;
            vds = (vds + dvds).max(i_load_a * p.rds_on_ohm);
            miller_steps += 1;
            miller_vgs_sum += vgs;
            // Drain any remaining Qrr
            if q_rr_stored > 0.0 {
                let i_rr = q_rr_stored / p.tau_rr_s;
                peak_irr = peak_irr.max(i_rr);
                let dq = (i_rr * dt_s).min(q_rr_stored);
                q_rr_stored -= dq;
                q_rec += dq;
            }
        } else {
            // Phase 3: Post-Miller enhancement
            let dvgs = (ig / ev.ciss_f) * dt_s;
            vgs = (vgs + dvgs).min(v_drive_v);
            vds = i_load_a * p.rds_on_ohm;
        }
    }

    VdmosBuckTurnOnReport {
        miller_plateau_detected: miller_steps >= 5,
        miller_plateau_vgs_v: if miller_steps > 0 {
            miller_vgs_sum / (miller_steps as f64)
        } else {
            0.0
        },
        peak_reverse_recovery_a: peak_irr,
        recovered_charge_c: q_rec,
        final_vds_v: vds,
    }
}
