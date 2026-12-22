//! Section 2.1.1 — Full 4-Level Quaternary Voltage-Margin & Eye-Collapse Verifier
//! (`0 V / 1.1 V / 2.2 V / 3.3 V` nominal rail).
//!
//! Simulates all 16 ordered quaternary symbol transitions `(prev -> next)` through a
//! coupled nonlinear Backward-Euler RC + PDN supply-droop + upper/lower ESD clamp
//! transient solver, evaluates the 3 PAM-4 / Q4 eyes (`0-1`, `1-2`, `2-3`) against
//! hysteretic multi-radix receiver thresholds (`0.55 V / 1.65 V / 2.75 V`), monitors
//! pin SOA/clamp currents via `SoaGuard`, and aggregates multi-corner sweeps into
//! `ep_core::PhysicsBuildSuccessReport` (`LabScope::Logic`).
//!
//! No unsafe; no I/O; wasm32-compatible.

use crate::adc_bridge::{AdcPinConfig, AdcPinState};
use crate::dac_bridge::RadixProfile;
use crate::soa_guard::{SoaGuard, SoaPinLimits};
use ep_core::{
    aggregate_yield_report_for_lab, FailureDomain, LabScope, PhysicsBuildSuccessReport,
    TestedEnvelope, TrialDomainRecord, TrialFailureFlag, YieldReport,
};
use serde::{Deserialize, Serialize};

pub const QUATERNARY_MARGIN_PROVENANCE: &str = "SIMULATED_PHYSICS_MODEL";

/// Physical corner specification for a 4-level quaternary (`0 / 1.1 / 2.2 / 3.3 V`) channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuaternaryCornerConfig {
    pub corner_name: String,
    /// Nominal receiver reference rail (default `3.3 V` -> levels `0 / 1.1 / 2.2 / 3.3 V`).
    #[serde(default = "default_vdd_nom")]
    pub vdd_nominal_v: f64,
    /// Static IR / regulator supply droop subtracted from transmitter VDD (V).
    #[serde(default)]
    pub supply_droop_v: f64,
    /// Dynamic PDN series resistance on transmitter VDD rail (Ohm).
    #[serde(default = "default_r_pdn")]
    pub r_pdn_ohm: f64,
    /// Pull-up / pull-down driver on-resistance (Ohm).
    #[serde(default = "default_r_on")]
    pub r_on_high_ohm: f64,
    #[serde(default = "default_r_on")]
    pub r_on_low_ohm: f64,
    /// Total interconnect + receiver capacitive load (pF).
    #[serde(default = "default_c_load_pf")]
    pub c_load_pf: f64,
    /// Driver linear slew transition time (ns).
    #[serde(default = "default_tau_rise_ns")]
    pub tau_rise_ns: f64,
    /// Symbol unit interval (UI) in nanoseconds.
    #[serde(default = "default_t_sym_ns")]
    pub symbol_period_ns: f64,
    /// Sampling phase fraction within the symbol period (e.g. `0.85`).
    #[serde(default = "default_sample_phase")]
    pub sample_phase: f64,
    /// Upper clamp knee voltage (V). Default `vdd_nominal + 0.55 V` (non-interfering ESD).
    /// Setting this below `3.3 V` models an aggressive / leaky upper clamp corner.
    #[serde(default)]
    pub clamp_high_v: Option<f64>,
    /// Lower clamp knee voltage (V). Default `-0.55 V` (non-interfering ESD).
    /// Setting this above `0.0 V` models ground-bounce / forward-biased lower clamp corners.
    #[serde(default)]
    pub clamp_low_v: Option<f64>,
    /// Clamp diode dynamic on-resistance once conducting (Ohm).
    #[serde(default = "default_r_clamp")]
    pub r_clamp_ohm: f64,
    /// Receiver multi-radix hysteresis half-band (V, default `0.025 V`).
    #[serde(default = "default_hyst_v")]
    pub receiver_hysteresis_v: f64,
    /// Minimum acceptable eye height (V) required to pass signoff (default `0.25 V`).
    #[serde(default = "default_min_eye_v")]
    pub min_eye_height_v: f64,
    /// Transient solver timestep in nanoseconds (default `0.02 ns`).
    #[serde(default = "default_dt_ns")]
    pub dt_ns: f64,
}

fn default_vdd_nom() -> f64 {
    3.3
}
fn default_r_pdn() -> f64 {
    2.0
}
fn default_r_on() -> f64 {
    45.0
}
fn default_c_load_pf() -> f64 {
    15.0
}
fn default_tau_rise_ns() -> f64 {
    0.5
}
fn default_t_sym_ns() -> f64 {
    4.0
}
fn default_sample_phase() -> f64 {
    0.85
}
fn default_r_clamp() -> f64 {
    8.0
}
fn default_hyst_v() -> f64 {
    0.025
}
fn default_min_eye_v() -> f64 {
    0.25
}
fn default_dt_ns() -> f64 {
    0.02
}

impl QuaternaryCornerConfig {
    /// Nominal 3.3 V Q4 channel (`0 V / 1.1 V / 2.2 V / 3.3 V`, 15 pF load, 4 ns UI).
    pub fn nominal_3v3() -> Self {
        Self {
            corner_name: "nominal_3v3".to_string(),
            vdd_nominal_v: 3.3,
            supply_droop_v: 0.0,
            r_pdn_ohm: 2.0,
            r_on_high_ohm: 45.0,
            r_on_low_ohm: 45.0,
            c_load_pf: 15.0,
            tau_rise_ns: 0.5,
            symbol_period_ns: 4.0,
            sample_phase: 0.85,
            clamp_high_v: None,
            clamp_low_v: None,
            r_clamp_ohm: 8.0,
            receiver_hysteresis_v: 0.025,
            min_eye_height_v: 0.25,
            dt_ns: 0.02,
        }
    }
}

/// Metrics for one of the three quaternary eyes (`0-1`, `1-2`, or `2-3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuaternaryEyeMetrics {
    pub low_digit: u8,
    pub high_digit: u8,
    pub threshold_v: f64,
    pub lower_envelope_max_v: f64,
    pub upper_envelope_min_v: f64,
    /// Raw vertical separation `v_min(high) - v_max(low)` at the sampling instant (V).
    pub raw_eye_height_v: f64,
    /// Worst-case distance from either envelope to the receiver's hysteretic threshold (V).
    pub slicer_margin_v: f64,
    /// Symmetric effective eye opening `2 * slicer_margin_v` referenced to the slicer (V).
    pub effective_eye_height_v: f64,
    /// Fraction of symbol period `[0, 1]` where this eye remains open above required margin.
    pub eye_width_ui_frac: f64,
    pub collapsed: bool,
}

/// Complete single-corner quaternary voltage-margin verification report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuaternaryMarginReport {
    pub provenance: String,
    pub corner_name: String,
    pub nominal_levels_v: [f64; 4],
    pub decision_thresholds_v: [f64; 3],
    pub level_min_v: [f64; 4],
    pub level_max_v: [f64; 4],
    pub eyes: [QuaternaryEyeMetrics; 3],
    pub worst_raw_eye_height_v: f64,
    pub worst_slicer_margin_v: f64,
    pub worst_effective_eye_height_v: f64,
    pub composite_eye_width_ui_frac: f64,
    pub misclassified_transitions: usize,
    pub total_transitions: usize,
    pub peak_clamp_current_ma: f64,
    pub peak_pin_current_ma: f64,
    pub soa_violation_count: usize,
    pub eye_collapsed: bool,
    pub collapse_reasons: Vec<String>,
}

/// Multi-corner quaternary verification matrix + unified `PhysicsBuildSuccessReport`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuaternaryCornerMatrixReport {
    pub provenance: String,
    pub corners: Vec<QuaternaryMarginReport>,
    pub passing_corners: usize,
    pub collapsed_corners: usize,
    pub worst_corner_name: String,
    pub worst_effective_eye_height_v: f64,
    pub yield_report: YieldReport,
    pub physics_build_success: PhysicsBuildSuccessReport,
}

fn validate_corner(cfg: &QuaternaryCornerConfig) -> Result<(), String> {
    if ![
        cfg.vdd_nominal_v,
        cfg.supply_droop_v,
        cfg.r_pdn_ohm,
        cfg.r_on_high_ohm,
        cfg.r_on_low_ohm,
        cfg.c_load_pf,
        cfg.tau_rise_ns,
        cfg.symbol_period_ns,
        cfg.sample_phase,
        cfg.r_clamp_ohm,
        cfg.receiver_hysteresis_v,
        cfg.min_eye_height_v,
        cfg.dt_ns,
    ]
    .iter()
    .all(|v| v.is_finite())
    {
        return Err("quaternary corner parameters must all be finite".into());
    }
    if cfg.vdd_nominal_v <= 0.0
        || cfg.supply_droop_v < 0.0
        || cfg.supply_droop_v >= cfg.vdd_nominal_v
    {
        return Err("require vddNominalV > 0 and 0 <= supplyDroopV < vddNominalV".into());
    }
    if cfg.r_pdn_ohm < 0.0
        || cfg.r_on_high_ohm <= 0.0
        || cfg.r_on_low_ohm <= 0.0
        || cfg.c_load_pf <= 0.0
        || cfg.r_clamp_ohm <= 0.0
    {
        return Err("resistances and cLoadPf must be positive (rPdnOhm >= 0)".into());
    }
    if cfg.tau_rise_ns < 0.0
        || cfg.symbol_period_ns <= 0.0
        || cfg.dt_ns <= 0.0
        || !(0.25..=0.98).contains(&cfg.sample_phase)
    {
        return Err(
            "invalid timing parameters (symbolPeriodNs > 0, dtNs > 0, samplePhase in 0.25..=0.98)"
                .into(),
        );
    }
    if cfg.receiver_hysteresis_v < 0.0 || cfg.min_eye_height_v < 0.0 {
        return Err("receiverHysteresisV and minEyeHeightV must be >= 0".into());
    }
    if let Some(ch) = cfg.clamp_high_v {
        if !ch.is_finite() {
            return Err("clampHighV must be finite".into());
        }
    }
    if let Some(cl) = cfg.clamp_low_v {
        if !cl.is_finite() {
            return Err("clampLowV must be finite".into());
        }
    }
    let ch = cfg.clamp_high_v.unwrap_or(cfg.vdd_nominal_v + 0.55);
    let cl = cfg.clamp_low_v.unwrap_or(-0.55);
    if ch <= cl {
        return Err(format!("clampHighV ({ch}) must exceed clampLowV ({cl})"));
    }
    Ok(())
}

/// Solve DC equilibrium for a steady quaternary digit under static droop + PDN + clamp diodes.
fn solve_steady_voltage(
    alpha: f64,
    vdd_static: f64,
    clamp_high_v: f64,
    clamp_low_v: f64,
    cfg: &QuaternaryCornerConfig,
) -> f64 {
    let r_on = (alpha * cfg.r_on_high_ohm + (1.0 - alpha) * cfg.r_on_low_ohm).max(1e-3);
    let g_pu = alpha / r_on;
    let g_pd = (1.0 - alpha) / r_on;
    let g_pu_eff = if cfg.r_pdn_ohm > 1e-6 {
        let g_pdn = 1.0 / cfg.r_pdn_ohm;
        (g_pu * g_pdn) / (g_pdn + g_pu)
    } else {
        g_pu
    };
    let mut v = (alpha * vdd_static).clamp(clamp_low_v, clamp_high_v);
    for _ in 0..12 {
        let (i_ch, g_ch) = if v > clamp_high_v {
            ((v - clamp_high_v) / cfg.r_clamp_ohm, 1.0 / cfg.r_clamp_ohm)
        } else {
            (0.0, 0.0)
        };
        let (i_cl, g_cl) = if v < clamp_low_v {
            ((v - clamp_low_v) / cfg.r_clamp_ohm, 1.0 / cfg.r_clamp_ohm)
        } else {
            (0.0, 0.0)
        };
        let f_val = g_pu_eff * (v - vdd_static) + g_pd * v + i_ch + i_cl;
        let df = (g_pu_eff + g_pd + g_ch + g_cl).max(1e-12);
        let dv = -f_val / df;
        v += dv;
        if dv.abs() < 1e-12 {
            break;
        }
    }
    v
}

/// Verify full 4-level quaternary voltage margins (`0 V / 1.1 V / 2.2 V / 3.3 V`) and
/// eye collapse across all 16 symbol transitions for one physical corner.
pub fn verify_quaternary_voltage_margins(
    cfg: &QuaternaryCornerConfig,
) -> Result<QuaternaryMarginReport, String> {
    validate_corner(cfg)?;

    let vdd_nom = cfg.vdd_nominal_v;
    let step_nom = vdd_nom / 3.0;
    let nominal_levels_v = [0.0, step_nom, 2.0 * step_nom, vdd_nom];
    let decision_thresholds_v = [0.5 * step_nom, 1.5 * step_nom, 2.5 * step_nom];

    // Cross-check nominal Q4 thresholds against ep-mixed's AdcPinState hysteresis contract
    let mut adc_cfg = AdcPinConfig::multi_radix("q4_rx", 2, 1, 0, RadixProfile::QuaternaryQ4);
    adc_cfg.hysteresis_v = cfg.receiver_hysteresis_v;
    let adc_probe = AdcPinState::new(adc_cfg);
    let (up_0, _) = adc_probe.active_thresholds(vdd_nom);
    let hyst_eff = up_0
        .map(|u| (u - decision_thresholds_v[0]).max(0.0))
        .unwrap_or(cfg.receiver_hysteresis_v);

    let vdd_static = vdd_nom - cfg.supply_droop_v;
    let clamp_high_v = cfg.clamp_high_v.unwrap_or(vdd_static + 0.55);
    let clamp_low_v = cfg.clamp_low_v.unwrap_or(-0.55);

    let steps = ((cfg.symbol_period_ns / cfg.dt_ns).round() as usize).clamp(40, 4000);
    let dt_ns = cfg.symbol_period_ns / (steps as f64);
    let dt_s = dt_ns * 1e-9;
    let c_f = cfg.c_load_pf * 1e-12;
    let g_c = c_f / dt_s;
    let sample_idx = ((cfg.sample_phase * (steps as f64)).round() as usize).clamp(1, steps);

    let mut v_min_t = vec![vec![f64::INFINITY; steps + 1]; 4];
    let mut v_max_t = vec![vec![f64::NEG_INFINITY; steps + 1]; 4];
    let mut misclassified_transitions = 0usize;
    let mut peak_clamp_current_a = 0.0_f64;
    let mut peak_pin_current_a = 0.0_f64;

    let mut soa = SoaGuard::new(SoaPinLimits {
        max_pin_current_a: 0.080,
        esd_margin_v: 0.50,
        max_i2t_a2s: 1e-3,
    });

    for prev_d in 0u8..4 {
        let a0 = RadixProfile::QuaternaryQ4.digit_to_alpha(prev_d);
        let v_init = solve_steady_voltage(a0, vdd_static, clamp_high_v, clamp_low_v, cfg);
        for next_d in 0u8..4 {
            let a1 = RadixProfile::QuaternaryQ4.digit_to_alpha(next_d);
            let mut v = v_init;
            let dst = usize::from(next_d);
            v_min_t[dst][0] = v_min_t[dst][0].min(v);
            v_max_t[dst][0] = v_max_t[dst][0].max(v);

            for s in 1..=steps {
                let t_ns = (s as f64) * dt_ns;
                let frac = if cfg.tau_rise_ns > 1e-9 {
                    (t_ns / cfg.tau_rise_ns).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let alpha = a0 + (a1 - a0) * frac;
                let r_on = (alpha * cfg.r_on_high_ohm + (1.0 - alpha) * cfg.r_on_low_ohm).max(1e-3);
                let g_pu = alpha / r_on;
                let g_pd = (1.0 - alpha) / r_on;
                let g_pu_eff = if cfg.r_pdn_ohm > 1e-6 {
                    let g_pdn = 1.0 / cfg.r_pdn_ohm;
                    (g_pu * g_pdn) / (g_pdn + g_pu)
                } else {
                    g_pu
                };

                let v_prev = v;
                for _ in 0..10 {
                    let (i_ch, g_ch) = if v > clamp_high_v {
                        ((v - clamp_high_v) / cfg.r_clamp_ohm, 1.0 / cfg.r_clamp_ohm)
                    } else {
                        (0.0, 0.0)
                    };
                    let (i_cl, g_cl) = if v < clamp_low_v {
                        ((v - clamp_low_v) / cfg.r_clamp_ohm, 1.0 / cfg.r_clamp_ohm)
                    } else {
                        (0.0, 0.0)
                    };
                    let f_val =
                        g_c * (v - v_prev) + g_pu_eff * (v - vdd_static) + g_pd * v + i_ch + i_cl;
                    let df = (g_c + g_pu_eff + g_pd + g_ch + g_cl).max(1e-12);
                    let dv = -f_val / df;
                    v += dv;
                    if dv.abs() < 1e-12 {
                        break;
                    }
                }

                let i_clamp = if v > clamp_high_v {
                    (v - clamp_high_v) / cfg.r_clamp_ohm
                } else if v < clamp_low_v {
                    (clamp_low_v - v) / cfg.r_clamp_ohm
                } else {
                    0.0
                };
                let i_driver = g_pu_eff * (vdd_static - v) - g_pd * v;
                peak_clamp_current_a = peak_clamp_current_a.max(i_clamp);
                peak_pin_current_a = peak_pin_current_a.max(i_driver.abs());
                let t_ps = (t_ns * 1e3).round() as u64;
                soa.observe_pin(t_ps, dt_s, "q4_tx", i_driver, v, vdd_static, 0.0);

                v_min_t[dst][s] = v_min_t[dst][s].min(v);
                v_max_t[dst][s] = v_max_t[dst][s].max(v);

                if s == sample_idx {
                    // Classify sampled voltage against nominal hysteretic receiver thresholds
                    let classified = if v < decision_thresholds_v[0] - hyst_eff {
                        Some(0u8)
                    } else if v > decision_thresholds_v[0] + hyst_eff
                        && v < decision_thresholds_v[1] - hyst_eff
                    {
                        Some(1u8)
                    } else if v > decision_thresholds_v[1] + hyst_eff
                        && v < decision_thresholds_v[2] - hyst_eff
                    {
                        Some(2u8)
                    } else if v > decision_thresholds_v[2] + hyst_eff {
                        Some(3u8)
                    } else {
                        None // Inside receiver hysteresis/metastable dead-zone
                    };
                    if classified != Some(next_d) {
                        misclassified_transitions += 1;
                    }
                }
            }
        }
    }

    let level_min_v = [
        v_min_t[0][sample_idx],
        v_min_t[1][sample_idx],
        v_min_t[2][sample_idx],
        v_min_t[3][sample_idx],
    ];
    let level_max_v = [
        v_max_t[0][sample_idx],
        v_max_t[1][sample_idx],
        v_max_t[2][sample_idx],
        v_max_t[3][sample_idx],
    ];

    let min_half_eye = 0.5 * cfg.min_eye_height_v;
    let mut eyes_vec = Vec::with_capacity(3);
    let mut eye_open_masks = vec![vec![false; steps + 1]; 3];

    for e in 0..3 {
        let th = decision_thresholds_v[e];
        let raw_h = level_min_v[e + 1] - level_max_v[e];
        let margin_hi = level_min_v[e + 1] - (th + hyst_eff);
        let margin_lo = (th - hyst_eff) - level_max_v[e];
        let slicer_margin_v = margin_hi.min(margin_lo);
        let eff_h = 2.0 * slicer_margin_v;

        let mut open_steps = 0usize;
        for s in 0..=steps {
            let r_s = v_min_t[e + 1][s] - v_max_t[e][s];
            let m_hi = v_min_t[e + 1][s] - (th + hyst_eff);
            let m_lo = (th - hyst_eff) - v_max_t[e][s];
            let is_open = r_s >= cfg.min_eye_height_v && m_hi.min(m_lo) >= min_half_eye;
            eye_open_masks[e][s] = is_open;
            if is_open {
                open_steps += 1;
            }
        }
        let width_frac = (open_steps as f64) / ((steps + 1) as f64);
        let collapsed = raw_h < cfg.min_eye_height_v || eff_h < cfg.min_eye_height_v;
        eyes_vec.push(QuaternaryEyeMetrics {
            low_digit: e as u8,
            high_digit: (e + 1) as u8,
            threshold_v: th,
            lower_envelope_max_v: level_max_v[e],
            upper_envelope_min_v: level_min_v[e + 1],
            raw_eye_height_v: raw_h,
            slicer_margin_v,
            effective_eye_height_v: eff_h,
            eye_width_ui_frac: width_frac,
            collapsed,
        });
    }

    let eyes: [QuaternaryEyeMetrics; 3] = [
        eyes_vec[0].clone(),
        eyes_vec[1].clone(),
        eyes_vec[2].clone(),
    ];

    let mut composite_open = 0usize;
    for s in 0..=steps {
        if eye_open_masks[0][s] && eye_open_masks[1][s] && eye_open_masks[2][s] {
            composite_open += 1;
        }
    }
    let composite_eye_width_ui_frac = (composite_open as f64) / ((steps + 1) as f64);

    let worst_raw_eye_height_v = eyes
        .iter()
        .map(|e| e.raw_eye_height_v)
        .fold(f64::INFINITY, f64::min);
    let worst_slicer_margin_v = eyes
        .iter()
        .map(|e| e.slicer_margin_v)
        .fold(f64::INFINITY, f64::min);
    let worst_effective_eye_height_v = eyes
        .iter()
        .map(|e| e.effective_eye_height_v)
        .fold(f64::INFINITY, f64::min);

    let mut collapse_reasons = Vec::new();
    for eye in &eyes {
        if eye.collapsed {
            collapse_reasons.push(format!(
                "eye {}-{} collapsed (raw={:.3} V, eff={:.3} V < min {:.3} V)",
                eye.low_digit,
                eye.high_digit,
                eye.raw_eye_height_v,
                eye.effective_eye_height_v,
                cfg.min_eye_height_v
            ));
        }
    }
    if misclassified_transitions > 0 {
        collapse_reasons.push(format!(
            "{misclassified_transitions}/16 symbol transitions misclassified at sample phase {:.2}",
            cfg.sample_phase
        ));
    }
    if peak_clamp_current_a > 1e-4 {
        collapse_reasons.push(format!(
            "clamp conduction active (peak {:.2} mA)",
            peak_clamp_current_a * 1e3
        ));
    }

    let eye_collapsed = eyes.iter().any(|e| e.collapsed) || misclassified_transitions > 0;

    Ok(QuaternaryMarginReport {
        provenance: QUATERNARY_MARGIN_PROVENANCE.to_string(),
        corner_name: cfg.corner_name.clone(),
        nominal_levels_v,
        decision_thresholds_v,
        level_min_v,
        level_max_v,
        eyes,
        worst_raw_eye_height_v,
        worst_slicer_margin_v,
        worst_effective_eye_height_v,
        composite_eye_width_ui_frac,
        misclassified_transitions,
        total_transitions: 16,
        peak_clamp_current_ma: peak_clamp_current_a * 1e3,
        peak_pin_current_ma: peak_pin_current_a * 1e3,
        soa_violation_count: soa.violations.len(),
        eye_collapsed,
        collapse_reasons,
    })
}

/// Evaluate a matrix of quaternary corners (e.g. nominal, capacitive load, supply droop,
/// upper/lower clamp corners) and emit a unified `ep_core::PhysicsBuildSuccessReport`.
pub fn run_quaternary_corner_matrix(
    corners_cfg: &[QuaternaryCornerConfig],
    seed: u64,
) -> Result<QuaternaryCornerMatrixReport, String> {
    if corners_cfg.is_empty() {
        return Err("quaternary corner matrix requires at least 1 corner".into());
    }

    let mut reports = Vec::with_capacity(corners_cfg.len());
    let mut records = Vec::with_capacity(corners_cfg.len());
    let mut passing = 0usize;
    let mut collapsed = 0usize;
    let mut worst_name = String::new();
    let mut worst_eff = f64::INFINITY;
    let mut max_droop_pct = 0.0_f64;

    let required = [FailureDomain::MultiRadixNoiseMarginCollapse];

    for (idx, cfg) in corners_cfg.iter().enumerate() {
        let rep = verify_quaternary_voltage_margins(cfg)?;
        let droop_pct = (cfg.supply_droop_v / cfg.vdd_nominal_v) * 100.0;
        max_droop_pct = max_droop_pct.max(droop_pct);
        if rep.worst_effective_eye_height_v < worst_eff {
            worst_eff = rep.worst_effective_eye_height_v;
            worst_name = rep.corner_name.clone();
        }
        let mut flags = Vec::new();
        if rep.eye_collapsed {
            collapsed += 1;
            flags.push(TrialFailureFlag {
                domain: FailureDomain::MultiRadixNoiseMarginCollapse,
                component_id: "q4_channel".to_string(),
                node_id: "q4_rx_pad".to_string(),
                corner: rep.corner_name.clone(),
                margin_shortfall: (cfg.min_eye_height_v - rep.worst_effective_eye_height_v)
                    .max(1e-4),
                unit: "V".to_string(),
            });
        } else {
            passing += 1;
        }
        records.push(TrialDomainRecord {
            trial_index: idx,
            flags,
            evaluated_domains: required.to_vec(),
        });
        reports.push(rep);
    }

    let envelope = TestedEnvelope {
        pdk: "Q4-3.3V-MultiRadix-Eye".to_string(),
        corners: corners_cfg.iter().map(|c| c.corner_name.clone()).collect(),
        temp_min_c: 25.0,
        temp_max_c: 85.0,
        vdd_nominal_v: corners_cfg[0].vdd_nominal_v,
        supply_ripple_pct: max_droop_pct,
        seed,
    };

    let yield_report = aggregate_yield_report_for_lab(
        corners_cfg.len(),
        &records,
        &required,
        &[],
        envelope,
        LabScope::Logic,
    )?;
    let physics_build_success = yield_report.physics_build_success.clone();

    Ok(QuaternaryCornerMatrixReport {
        provenance: QUATERNARY_MARGIN_PROVENANCE.to_string(),
        corners: reports,
        passing_corners: passing,
        collapsed_corners: collapsed,
        worst_corner_name: worst_name,
        worst_effective_eye_height_v: worst_eff,
        yield_report,
        physics_build_success,
    })
}
