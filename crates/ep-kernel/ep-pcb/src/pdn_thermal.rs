//! Coupled PDN IR-drop & IPC-2152/2221 copper trace temperature rise with `ep-thermal` flags.

use crate::parasitics::trace_dc_resistance_ohm;
use crate::stackup::{PcbStackup, TraceSegment};
use ep_core::TrialFailureFlag;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceThermalReport {
    pub segment_id: String,
    pub net: String,
    pub current_rms_a: f64,
    pub r_hot_ohm: f64,
    pub ir_drop_v: f64,
    pub power_w: f64,
    pub delta_t_c: f64,
    pub steady_temp_c: f64,
    pub exceeds_tg_warning: bool,
    pub thermal_delamination_fail: bool,
    pub failure_codes: Vec<String>,
    pub vault_flags: Vec<TrialFailureFlag>,
}

/// Evaluate self-consistent trace temperature rise, hot copper resistance, and IR drop.
/// Uses IPC-2221/2152 cross-section law coupled with `ep-thermal` SHA-256-sealed limits.
pub fn evaluate_trace_pdn_thermal(
    seg: &TraceSegment,
    stackup: &PcbStackup,
    current_rms_a: f64,
    t_amb_c: f64,
) -> Result<TraceThermalReport, String> {
    let i_abs = current_rms_a.abs();
    let width_mils: f64 = seg.width_mm / 0.0254;
    let thick_m = stackup.copper_thickness_m(seg.layer);
    let thick_mils: f64 = (thick_m * 1e3) / 0.0254;
    let area_mils2: f64 = (width_mils * thick_mils).max(1e-6);

    // IPC-2221 / IPC-2152 thermal constant (external = 0.048, internal = 0.024)
    let k: f64 = if seg.layer.is_external() {
        0.048
    } else {
        0.024
    };
    let delta_t_c: f64 = if i_abs > 0.0 {
        ep_core::det_powf(
            i_abs / (k * ep_core::det_powf(area_mils2, 0.725)),
            1.0 / 0.44,
        )
    } else {
        0.0
    };
    let steady_temp_c = t_amb_c + delta_t_c;

    // Self-consistent hot resistance at steady_temp_c
    let r_hot_ohm =
        trace_dc_resistance_ohm(seg.length_m(), seg.width_mm * 1e-3, thick_m, steady_temp_c);
    let ir_drop_v = i_abs * r_hot_ohm;
    let power_w = i_abs * i_abs * r_hot_ohm;

    let thresholds = ep_thermal::verified_thresholds()
        .map_err(|e| format!("thermal threshold vault error: {e}"))?;
    let vault_flags = ep_thermal::evaluate_multidomain_thermal_flags(
        Some(steady_temp_c),
        &seg.id,
        Some(steady_temp_c),
        &seg.id,
        None,
        "none",
        None,
        "none",
        "TT",
    )?;

    let exceeds_tg_warning = steady_temp_c > stackup.tg_c;
    let thermal_delamination_fail =
        steady_temp_c >= thresholds.fr4_delamination_c || exceeds_tg_warning;

    let mut failure_codes = Vec::new();
    if exceeds_tg_warning {
        failure_codes.push("PCB_TRACE_THERMAL_DELAMINATION".to_string());
    }
    if steady_temp_c >= thresholds.fr4_delamination_c {
        failure_codes.push("FR4_VAULT_DELAMINATION_LIMIT".to_string());
    }
    if steady_temp_c >= thresholds.cu_melting_c {
        failure_codes.push("PCB_COPPER_FUSING".to_string());
    }

    Ok(TraceThermalReport {
        segment_id: seg.id.clone(),
        net: seg.net.clone(),
        current_rms_a: i_abs,
        r_hot_ohm,
        ir_drop_v,
        power_w,
        delta_t_c,
        steady_temp_c,
        exceeds_tg_warning,
        thermal_delamination_fail,
        failure_codes,
        vault_flags,
    })
}
