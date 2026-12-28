//! Wave 7A (#179 / audit Sec. 14) — Progressive Aging & Fault-Propagation Failure Physics.
//!
//! Models JEDEC JEP122 wearout mechanisms with coupled electro-thermal feedback and
//! directed multi-component fault propagation:
//! - Black's electromigration equation with Blech short-length immortality threshold
//! - Oxide Time-Dependent Dielectric Breakdown (TDDB) E-model
//! - Bias Temperature Instability (BTI) threshold-voltage drift
//! - Miner's cumulative damage law feeding trace resistance growth -> Joule self-heating
//! - Deterministic fault-propagation cascade graph (current redistribution, thermal coupling,
//!   voltage surge, and rail dependency collapse)

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const KB_EV_PER_K: f64 = 8.617_333_262e-5;
const MAX_COMPONENTS: usize = 32;
const MAX_STEPS: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgingMechanism {
    InterconnectEm,
    GateOxideTddb,
    MosfetBti,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgingComponentSpec {
    pub id: String,
    pub mechanism: AgingMechanism,
    #[serde(rename = "r0Ohm", default = "default_r0")]
    pub r0_ohm: f64,
    #[serde(rename = "currentA", default)]
    pub current_a: f64,
    #[serde(rename = "crossSectionUm2", default = "default_area")]
    pub cross_section_um2: f64,
    #[serde(rename = "lengthUm", default = "default_len")]
    pub length_um: f64,
    /// Blech critical product `(J * L)_crit` in A/cm (Cu ~3000 A/cm, Al ~1000 A/cm).
    #[serde(rename = "blechCritAPerCm", default = "default_blech")]
    pub blech_crit_a_per_cm: f64,
    /// Black's equation pre-factor in hours * (A/cm^2)^n.
    #[serde(rename = "emAHours", default = "default_em_a")]
    pub em_a_hours: f64,
    #[serde(rename = "emN", default = "default_em_n")]
    pub em_n: f64,
    #[serde(rename = "emEaEv", default = "default_em_ea")]
    pub em_ea_ev: f64,
    #[serde(rename = "oxideFieldMvPerCm", default = "default_eox")]
    pub oxide_field_mv_per_cm: f64,
    #[serde(rename = "tddbAHours", default = "default_tddb_a")]
    pub tddb_a_hours: f64,
    #[serde(rename = "tddbGammaCmPerMv", default = "default_tddb_gamma")]
    pub tddb_gamma_cm_per_mv: f64,
    #[serde(rename = "tddbEaEv", default = "default_tddb_ea")]
    pub tddb_ea_ev: f64,
    #[serde(rename = "btiAV", default = "default_bti_a")]
    pub bti_a_v: f64,
    #[serde(rename = "btiTimeExp", default = "default_bti_n")]
    pub bti_time_exp: f64,
    #[serde(rename = "btiEaEv", default = "default_bti_ea")]
    pub bti_ea_ev: f64,
    #[serde(rename = "vthShiftLimitV", default = "default_vth_lim")]
    pub vth_shift_limit_v: f64,
    #[serde(rename = "rThCPerW", default = "default_rth")]
    pub r_th_c_per_w: f64,
    #[serde(rename = "tMaxC", default = "default_tmax")]
    pub t_max_c: f64,
    #[serde(rename = "emResistanceGain", default = "default_em_rgain")]
    pub em_resistance_gain: f64,
}

fn default_r0() -> f64 {
    0.2
}
fn default_area() -> f64 {
    2.0
}
fn default_len() -> f64 {
    500.0
}
fn default_blech() -> f64 {
    3000.0
}
fn default_em_a() -> f64 {
    1.0e5
}
fn default_em_n() -> f64 {
    1.5
}
fn default_em_ea() -> f64 {
    0.80
}
fn default_eox() -> f64 {
    5.0
}
fn default_tddb_a() -> f64 {
    1.0e4
}
fn default_tddb_gamma() -> f64 {
    1.2
}
fn default_tddb_ea() -> f64 {
    0.70
}
fn default_bti_a() -> f64 {
    0.45
}
fn default_bti_n() -> f64 {
    0.25
}
fn default_bti_ea() -> f64 {
    0.12
}
fn default_vth_lim() -> f64 {
    0.10
}
fn default_rth() -> f64 {
    25.0
}
fn default_tmax() -> f64 {
    175.0
}
fn default_em_rgain() -> f64 {
    0.75
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FaultCoupling {
    CurrentRedistribution {
        multiplier: f64,
    },
    ThermalCoupling {
        #[serde(rename = "deltaTCPerW")]
        delta_t_c_per_w: f64,
    },
    VoltageSurge {
        #[serde(rename = "fieldMultiplier")]
        field_multiplier: f64,
    },
    RailDependency,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaultEdgeSpec {
    pub from: String,
    pub to: String,
    pub coupling: FaultCoupling,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressiveAgingRequest {
    #[serde(rename = "tAmbC", default = "default_tamb")]
    pub t_amb_c: f64,
    #[serde(rename = "dtHours", default = "default_dt_hr")]
    pub dt_hours: f64,
    #[serde(default = "default_steps")]
    pub steps: usize,
    pub components: Vec<AgingComponentSpec>,
    #[serde(default)]
    pub edges: Vec<FaultEdgeSpec>,
}

fn default_tamb() -> f64 {
    40.0
}
fn default_dt_hr() -> f64 {
    100.0
}
fn default_steps() -> usize {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaultCascadeEvent {
    #[serde(rename = "timeHours")]
    pub time_hours: f64,
    #[serde(rename = "componentId")]
    pub component_id: String,
    pub mode: String,
    #[serde(rename = "causedBy")]
    pub caused_by: Option<String>,
    #[serde(rename = "tempC")]
    pub temp_c: f64,
    pub damage: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentAgingSummary {
    pub id: String,
    pub mechanism: AgingMechanism,
    #[serde(rename = "blechImmortal")]
    pub blech_immortal: bool,
    #[serde(rename = "initialMttfHours")]
    pub initial_mttf_hours: Option<f64>,
    #[serde(rename = "finalDamage")]
    pub final_damage: f64,
    #[serde(rename = "finalTempC")]
    pub final_temp_c: f64,
    #[serde(rename = "finalResistanceOhm")]
    pub final_resistance_ohm: f64,
    #[serde(rename = "vthShiftV")]
    pub vth_shift_v: f64,
    pub failed: bool,
    #[serde(rename = "failureMode")]
    pub failure_mode: Option<String>,
    #[serde(rename = "failureTimeHours")]
    pub failure_time_hours: Option<f64>,
    #[serde(rename = "remainingUsefulLifeHours")]
    pub remaining_useful_life_hours: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgingTrajectoryPoint {
    #[serde(rename = "timeHours")]
    pub time_hours: f64,
    pub damage: BTreeMap<String, f64>,
    #[serde(rename = "tempC")]
    pub temp_c: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressiveAgingReport {
    #[serde(rename = "horizonHours")]
    pub horizon_hours: f64,
    #[serde(rename = "failedCount")]
    pub failed_count: usize,
    #[serde(rename = "firstFailureHours")]
    pub first_failure_hours: Option<f64>,
    pub components: Vec<ComponentAgingSummary>,
    #[serde(rename = "faultCascade")]
    pub fault_cascade: Vec<FaultCascadeEvent>,
    pub trajectory: Vec<AgingTrajectoryPoint>,
}

/// Black's equation MTTF in hours, returning `None` if Blech-immortal (`J * L < (JL)_crit`).
pub fn black_em_mttf_hours(
    j_a_per_cm2: f64,
    length_um: f64,
    blech_crit_a_per_cm: f64,
    em_a_hours: f64,
    em_n: f64,
    ea_ev: f64,
    temp_k: f64,
) -> Option<f64> {
    if !j_a_per_cm2.is_finite()
        || j_a_per_cm2 <= 0.0
        || !length_um.is_finite()
        || length_um <= 0.0
        || !blech_crit_a_per_cm.is_finite()
        || !em_a_hours.is_finite()
        || em_a_hours <= 0.0
        || !em_n.is_finite()
        || !ea_ev.is_finite()
        || !temp_k.is_finite()
        || temp_k <= 0.0
    {
        return None;
    }
    let length_cm = length_um * 1e-4;
    let jl_product = j_a_per_cm2 * length_cm;
    if jl_product < blech_crit_a_per_cm {
        return None;
    }
    let arrhenius = (ea_ev / (KB_EV_PER_K * temp_k)).min(80.0).exp();
    Some(em_a_hours * j_a_per_cm2.powf(-em_n) * arrhenius)
}

/// Oxide TDDB E-model MTTF in hours.
pub fn tddb_mttf_hours(
    oxide_field_mv_per_cm: f64,
    tddb_a_hours: f64,
    gamma_cm_per_mv: f64,
    ea_ev: f64,
    temp_k: f64,
) -> f64 {
    if !oxide_field_mv_per_cm.is_finite()
        || !tddb_a_hours.is_finite()
        || tddb_a_hours <= 0.0
        || !gamma_cm_per_mv.is_finite()
        || !ea_ev.is_finite()
        || !temp_k.is_finite()
        || temp_k <= 0.0
    {
        return f64::INFINITY;
    }
    let field_term = (-gamma_cm_per_mv * oxide_field_mv_per_cm)
        .clamp(-80.0, 80.0)
        .exp();
    let arrhenius = (ea_ev / (KB_EV_PER_K * temp_k)).min(80.0).exp();
    tddb_a_hours * field_term * arrhenius
}

/// Simulate coupled progressive wearout, electro-thermal runaway, and directed fault propagation.
pub fn simulate_progressive_aging(
    req: &ProgressiveAgingRequest,
) -> Result<ProgressiveAgingReport, String> {
    if !req.t_amb_c.is_finite()
        || req.t_amb_c <= -273.15
        || !req.dt_hours.is_finite()
        || req.dt_hours <= 0.0
    {
        return Err("tAmbC must be finite > -273.15 C and dtHours must be finite > 0".to_string());
    }
    if req.steps == 0 || req.steps > MAX_STEPS {
        return Err(format!(
            "steps must be in 1..={MAX_STEPS} (got {})",
            req.steps
        ));
    }
    if req.components.is_empty() || req.components.len() > MAX_COMPONENTS {
        return Err(format!(
            "components count must be in 1..={MAX_COMPONENTS} (got {})",
            req.components.len()
        ));
    }

    let mut id_to_idx = BTreeMap::new();
    for (idx, c) in req.components.iter().enumerate() {
        if c.id.trim().is_empty() {
            return Err("component id must be non-empty".to_string());
        }
        if id_to_idx.insert(c.id.clone(), idx).is_some() {
            return Err(format!("duplicate component id '{}'", c.id));
        }
        if !c.r0_ohm.is_finite()
            || c.r0_ohm <= 0.0
            || !c.cross_section_um2.is_finite()
            || c.cross_section_um2 <= 0.0
            || !c.length_um.is_finite()
            || c.length_um <= 0.0
            || !c.current_a.is_finite()
            || c.current_a < 0.0
            || !c.r_th_c_per_w.is_finite()
            || c.r_th_c_per_w < 0.0
        {
            return Err(format!(
                "invalid physical parameters on component '{}'",
                c.id
            ));
        }
    }

    for edge in &req.edges {
        if !id_to_idx.contains_key(&edge.from) || !id_to_idx.contains_key(&edge.to) {
            return Err(format!(
                "fault edge '{} -> {}' references unknown component",
                edge.from, edge.to
            ));
        }
        if edge.from == edge.to {
            return Err(format!("self-loop fault edge on '{}' refused", edge.from));
        }
    }

    let n = req.components.len();
    let mut damage = vec![0.0_f64; n];
    let mut vth_shift = vec![0.0_f64; n];
    let mut eff_temp_c = vec![req.t_amb_c; n];
    let mut eff_r_ohm: Vec<f64> = req.components.iter().map(|c| c.r0_ohm).collect();
    let mut current_mult = vec![1.0_f64; n];
    let mut field_mult = vec![1.0_f64; n];
    let mut failed = vec![false; n];
    let mut failure_mode: Vec<Option<String>> = vec![None; n];
    let mut failure_time: Vec<Option<f64>> = vec![None; n];
    let mut initial_mttf: Vec<Option<f64>> = vec![None; n];
    let mut blech_immortal = vec![false; n];
    let mut last_mttf: Vec<Option<f64>> = vec![None; n];
    let mut fault_cascade = Vec::new();
    let mut trajectory = Vec::new();

    // Sample at most ~100 trajectory points to keep payload compact
    let sample_stride = (req.steps / 100).max(1);

    for step in 0..req.steps {
        let time_hr = (step + 1) as f64 * req.dt_hours;

        // 1. Compute electrical power & coupled self-heating + thermal edges
        let mut power_w = vec![0.0_f64; n];
        for (i, c) in req.components.iter().enumerate() {
            let d_clamped = damage[i].clamp(0.0, 0.99);
            eff_r_ohm[i] = if c.mechanism == AgingMechanism::InterconnectEm {
                c.r0_ohm * (1.0 + c.em_resistance_gain * d_clamped / (1.0 - 0.85 * d_clamped))
            } else {
                c.r0_ohm
            };
            let i_eff = if failed[i] {
                0.0
            } else {
                c.current_a * current_mult[i]
            };
            power_w[i] = i_eff * i_eff * eff_r_ohm[i];
        }

        for (i, c) in req.components.iter().enumerate() {
            let mut t_c = req.t_amb_c + c.r_th_c_per_w * power_w[i];
            for edge in &req.edges {
                if edge.to == c.id {
                    if let FaultCoupling::ThermalCoupling { delta_t_c_per_w } = edge.coupling {
                        let src_idx = id_to_idx[&edge.from];
                        t_c += delta_t_c_per_w * power_w[src_idx];
                    }
                }
            }
            eff_temp_c[i] = t_c;
        }

        // 2. Accumulate Miner's damage / BTI drift & detect primary failures
        let mut newly_failed: Vec<(usize, String, Option<String>)> = Vec::new();
        for (i, c) in req.components.iter().enumerate() {
            if failed[i] {
                continue;
            }
            let temp_k = (eff_temp_c[i] + 273.15).max(1.0);
            if eff_temp_c[i] >= c.t_max_c {
                damage[i] = damage[i].max(1.0);
                newly_failed.push((i, "THERMAL_RUNAWAY".to_string(), None));
                continue;
            }
            match c.mechanism {
                AgingMechanism::InterconnectEm => {
                    let i_eff = c.current_a * current_mult[i];
                    let j_a_cm2 = i_eff / (c.cross_section_um2 * 1e-8);
                    let mttf = black_em_mttf_hours(
                        j_a_cm2,
                        c.length_um,
                        c.blech_crit_a_per_cm,
                        c.em_a_hours,
                        c.em_n,
                        c.em_ea_ev,
                        temp_k,
                    );
                    if step == 0 {
                        initial_mttf[i] = mttf;
                        blech_immortal[i] = mttf.is_none();
                    }
                    last_mttf[i] = mttf;
                    if let Some(m) = mttf {
                        damage[i] += req.dt_hours / m.max(1e-9);
                        if damage[i] >= 1.0 {
                            newly_failed.push((i, "EM_VOID_OPEN".to_string(), None));
                        }
                    }
                }
                AgingMechanism::GateOxideTddb => {
                    let e_eff = c.oxide_field_mv_per_cm * field_mult[i];
                    let mttf = tddb_mttf_hours(
                        e_eff,
                        c.tddb_a_hours,
                        c.tddb_gamma_cm_per_mv,
                        c.tddb_ea_ev,
                        temp_k,
                    );
                    if step == 0 {
                        initial_mttf[i] = Some(mttf);
                    }
                    last_mttf[i] = Some(mttf);
                    damage[i] += req.dt_hours / mttf.max(1e-9);
                    if damage[i] >= 1.0 {
                        newly_failed.push((i, "OXIDE_TDDB_SHORT".to_string(), None));
                    }
                }
                AgingMechanism::MosfetBti => {
                    let e_eff = c.oxide_field_mv_per_cm * field_mult[i];
                    let arr = (-c.bti_ea_ev / (KB_EV_PER_K * temp_k))
                        .clamp(-80.0, 80.0)
                        .exp();
                    let dv_prev = vth_shift[i];
                    let dv_target =
                        c.bti_a_v * (e_eff / 5.0).max(0.1) * arr * time_hr.powf(c.bti_time_exp);
                    vth_shift[i] = dv_prev.max(dv_target);
                    damage[i] = vth_shift[i] / c.vth_shift_limit_v.max(1e-6);
                    if step == 0 {
                        let coeff = c.bti_a_v * (e_eff / 5.0).max(0.1) * arr;
                        if coeff > 0.0 && c.bti_time_exp > 0.0 {
                            let m = (c.vth_shift_limit_v / coeff).powf(1.0 / c.bti_time_exp);
                            initial_mttf[i] = Some(m);
                            last_mttf[i] = Some(m);
                        }
                    }
                    if damage[i] >= 1.0 {
                        newly_failed.push((i, "BTI_VTH_DRIFT".to_string(), None));
                    }
                }
            }
        }

        // 3. Propagate newly failed nodes across directed fault edges
        let mut queue = newly_failed;
        let mut head = 0usize;
        while head < queue.len() {
            let (idx, mode, caused_by) = queue[head].clone();
            head += 1;
            if failed[idx] {
                continue;
            }
            failed[idx] = true;
            failure_mode[idx] = Some(mode.clone());
            failure_time[idx] = Some(time_hr);
            let src_id = req.components[idx].id.clone();
            fault_cascade.push(FaultCascadeEvent {
                time_hours: time_hr,
                component_id: src_id.clone(),
                mode,
                caused_by,
                temp_c: eff_temp_c[idx],
                damage: damage[idx],
            });

            for edge in &req.edges {
                if edge.from != src_id {
                    continue;
                }
                let dst = id_to_idx[&edge.to];
                if failed[dst] {
                    continue;
                }
                match edge.coupling {
                    FaultCoupling::CurrentRedistribution { multiplier } => {
                        current_mult[dst] *= multiplier.max(1.0);
                    }
                    FaultCoupling::VoltageSurge { field_multiplier } => {
                        field_mult[dst] *= field_multiplier.max(1.0);
                    }
                    FaultCoupling::RailDependency => {
                        damage[dst] = damage[dst].max(1.0);
                        queue.push((dst, "RAIL_COLLAPSE".to_string(), Some(src_id.clone())));
                    }
                    FaultCoupling::ThermalCoupling { .. } => {}
                }
            }
        }

        if step % sample_stride == 0 || step + 1 == req.steps {
            let dmg_map: BTreeMap<String, f64> = req
                .components
                .iter()
                .enumerate()
                .map(|(i, c)| (c.id.clone(), damage[i]))
                .collect();
            let tmp_map: BTreeMap<String, f64> = req
                .components
                .iter()
                .enumerate()
                .map(|(i, c)| (c.id.clone(), eff_temp_c[i]))
                .collect();
            trajectory.push(AgingTrajectoryPoint {
                time_hours: time_hr,
                damage: dmg_map,
                temp_c: tmp_map,
            });
        }
    }

    let mut summaries = Vec::with_capacity(n);
    let mut failed_count = 0usize;
    let mut first_failure_hours: Option<f64> = None;
    for (i, c) in req.components.iter().enumerate() {
        if failed[i] {
            failed_count += 1;
            if let Some(ft) = failure_time[i] {
                first_failure_hours = Some(match first_failure_hours {
                    Some(prev) => prev.min(ft),
                    None => ft,
                });
            }
        }
        let rul = if failed[i] {
            Some(0.0)
        } else {
            last_mttf[i].map(|m| (1.0 - damage[i]).max(0.0) * m)
        };
        summaries.push(ComponentAgingSummary {
            id: c.id.clone(),
            mechanism: c.mechanism,
            blech_immortal: blech_immortal[i],
            initial_mttf_hours: initial_mttf[i],
            final_damage: damage[i],
            final_temp_c: eff_temp_c[i],
            final_resistance_ohm: eff_r_ohm[i],
            vth_shift_v: vth_shift[i],
            failed: failed[i],
            failure_mode: failure_mode[i].clone(),
            failure_time_hours: failure_time[i],
            remaining_useful_life_hours: rul,
        });
    }

    Ok(ProgressiveAgingReport {
        horizon_hours: req.dt_hours * req.steps as f64,
        failed_count,
        first_failure_hours,
        components: summaries,
        fault_cascade,
        trajectory,
    })
}

// ============================================================================
// TODO V3-031 — Silicon & Interconnect Wear-Out Reliability Physics
// ============================================================================
// - Black's Law + Blech Length Electromigration with Arrhenius acceleration
// - Field- and temperature-driven Area-Scaled Weibull TDDB
// - Mission-profile-integrated NBTI / PBTI (with AC duty recovery) & HCI
// - End-of-life STA timing delay & analog differential-pair offset drift
// - Propagation into `ep_core::EndOfLifeReliabilitySummary` & `PhysicsBuildSuccessReport`
//   with strict `MODEL_PREDICTED_PRE_HARDWARE` provenance for uncalibrated constants.

/// Exact Arrhenius temperature acceleration factor `AF(T_use -> T_stress) = exp((Ea/kB)*(1/T_use - 1/T_stress))`.
pub fn arrhenius_acceleration_factor(
    ea_ev: f64,
    t_use_k: f64,
    t_stress_k: f64,
) -> Result<f64, String> {
    if !ea_ev.is_finite() || ea_ev < 0.0 {
        return Err("activation energy ea_ev must be finite and >= 0".into());
    }
    if !t_use_k.is_finite() || t_use_k <= 0.0 || !t_stress_k.is_finite() || t_stress_k <= 0.0 {
        return Err("temperatures t_use_k and t_stress_k must be finite and > 0 K".into());
    }
    let exponent = ((ea_ev / KB_EV_PER_K) * (1.0 / t_use_k - 1.0 / t_stress_k)).clamp(-80.0, 80.0);
    Ok(exponent.exp())
}

/// One piecewise-constant operating regime in a silicon/interconnect mission profile.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionProfileSegment {
    pub duration_hours: f64,
    pub temp_k: f64,
    /// Active stress duty cycle `alpha in [0, 1]` (fraction of time gate is under BTI stress).
    pub duty_cycle: f64,
    /// Gate overdrive voltage `V_ov = |V_gs - V_th0|` (V).
    pub v_ov_v: f64,
    /// Drain-source switching stress voltage `V_ds` (V).
    pub v_ds_v: f64,
    /// Oxide electric field `E_ox` (MV/cm).
    pub oxide_field_mv_per_cm: f64,
    /// Interconnect DC/effective current density `J` (A/cm^2).
    pub current_density_a_per_cm2: f64,
    /// MOSFET drain current per unit width `I_ds / W` (A/m) for HCI.
    pub ids_per_width_a_per_m: f64,
    /// Switching activity factor * clock frequency (Hz) for HCI.
    pub switching_freq_hz: f64,
}

impl MissionProfileSegment {
    pub fn validate(&self) -> Result<(), String> {
        if !self.duration_hours.is_finite() || self.duration_hours < 0.0 {
            return Err("mission segment duration_hours must be finite and >= 0".into());
        }
        if !self.temp_k.is_finite() || self.temp_k <= 0.0 {
            return Err("mission segment temp_k must be finite and > 0 K".into());
        }
        if !self.duty_cycle.is_finite() || !(0.0..=1.0).contains(&self.duty_cycle) {
            return Err("mission segment duty_cycle must be in [0, 1]".into());
        }
        for (name, val) in [
            ("v_ov_v", self.v_ov_v),
            ("v_ds_v", self.v_ds_v),
            ("oxide_field_mv_per_cm", self.oxide_field_mv_per_cm),
            ("current_density_a_per_cm2", self.current_density_a_per_cm2),
            ("ids_per_width_a_per_m", self.ids_per_width_a_per_m),
            ("switching_freq_hz", self.switching_freq_hz),
        ] {
            if !val.is_finite() || val < 0.0 {
                return Err(format!(
                    "mission segment field '{name}' must be finite and >= 0"
                ));
            }
        }
        Ok(())
    }
}

/// Electromigration interconnect reliability parameters (Black's Law + Blech cutoff).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmInterconnectModel {
    pub id: String,
    pub length_um: f64,
    /// Blech critical product `(J * L)_crit` in A/cm (Cu ~3000 A/cm).
    pub blech_crit_a_per_cm: f64,
    /// Black's equation pre-factor `A` in `hours * (A/cm^2)^n`.
    pub em_a_hours: f64,
    /// Current-density exponent `n` (`> 0`, typically `1.1..2.0`).
    pub em_n: f64,
    /// Activation energy `E_a` in eV (`> 0`, Cu ~0.8..0.9 eV).
    pub ea_ev: f64,
    /// Weibull shape slope `beta` for mission-life EM failure probability (`> 0`, typically `2.0..3.0`).
    pub weibull_beta: f64,
    /// Explicit calibration provenance (defaults to `MODEL_PREDICTED_PRE_HARDWARE`).
    pub provenance: ep_core::ValidationTier,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmMissionResult {
    pub id: String,
    pub blech_immortal: bool,
    pub max_jl_product_a_per_cm: f64,
    pub min_segment_mttf_hours: Option<f64>,
    pub cumulative_damage: f64,
    pub failure_prob: f64,
    pub survival_prob: f64,
    pub provenance: ep_core::ValidationTier,
}

/// Evaluate Black's Law + Blech length cutoff across a multi-segment mission profile.
pub fn evaluate_em_mission_profile(
    model: &EmInterconnectModel,
    segments: &[MissionProfileSegment],
) -> Result<EmMissionResult, String> {
    if !model.length_um.is_finite()
        || model.length_um <= 0.0
        || !model.blech_crit_a_per_cm.is_finite()
        || model.blech_crit_a_per_cm < 0.0
        || !model.em_a_hours.is_finite()
        || model.em_a_hours <= 0.0
        || !model.em_n.is_finite()
        || model.em_n <= 0.0
        || !model.ea_ev.is_finite()
        || model.ea_ev < 0.0
        || !model.weibull_beta.is_finite()
        || model.weibull_beta <= 0.0
    {
        return Err(format!("invalid EM model parameters for '{}'", model.id));
    }

    let length_cm = model.length_um * 1e-4;
    let mut max_jl = 0.0_f64;
    let mut min_mttf: Option<f64> = None;
    let mut damage = 0.0_f64;

    for seg in segments {
        seg.validate()?;
        if seg.duration_hours == 0.0 || seg.current_density_a_per_cm2 == 0.0 {
            continue;
        }
        let jl = seg.current_density_a_per_cm2 * length_cm;
        max_jl = max_jl.max(jl);
        if let Some(mttf) = black_em_mttf_hours(
            seg.current_density_a_per_cm2,
            model.length_um,
            model.blech_crit_a_per_cm,
            model.em_a_hours,
            model.em_n,
            model.ea_ev,
            seg.temp_k,
        ) {
            min_mttf = Some(min_mttf.map_or(mttf, |prev| prev.min(mttf)));
            damage += seg.duration_hours / mttf.max(1e-18);
        }
    }

    let blech_immortal = min_mttf.is_none();
    let fail_prob = if blech_immortal || damage <= 0.0 {
        0.0
    } else {
        1.0 - (-damage.powf(model.weibull_beta).min(700.0)).exp()
    };

    Ok(EmMissionResult {
        id: model.id.clone(),
        blech_immortal,
        max_jl_product_a_per_cm: max_jl,
        min_segment_mttf_hours: min_mttf,
        cumulative_damage: damage,
        failure_prob: fail_prob.clamp(0.0, 1.0),
        survival_prob: (1.0 - fail_prob).clamp(0.0, 1.0),
        provenance: model.provenance,
    })
}

/// Area-scaled Weibull TDDB gate-oxide breakdown model (JEDEC JEP122 E-model).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TddbWeibullModel {
    pub id: String,
    /// Total active gate oxide area `A_gate` (cm^2).
    pub active_gate_area_cm2: f64,
    /// Reference characterization capacitor area `A_ref` (cm^2).
    pub reference_area_cm2: f64,
    /// Characteristic 63.2% life pre-factor `eta_0` at `A_ref` (hours).
    pub eta0_hours: f64,
    /// Electric-field acceleration factor `gamma` (cm/MV, `>= 0`).
    pub gamma_cm_per_mv: f64,
    /// Activation energy `E_a` (eV, `>= 0`).
    pub ea_ev: f64,
    /// Weibull shape parameter `beta` (`> 0`).
    pub weibull_beta: f64,
    pub provenance: ep_core::ValidationTier,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TddbWeibullResult {
    pub id: String,
    pub min_area_scaled_eta_hours: f64,
    pub cumulative_hazard: f64,
    pub failure_prob: f64,
    pub survival_prob: f64,
    pub provenance: ep_core::ValidationTier,
}

/// Evaluate area-scaled Weibull gate-oxide TDDB failure probability `F(t) = 1 - exp(-H(t))`
/// with `eta(E_ox, T, A) = eta_ref(E_ox, T) * (A_ref / A_gate)^(1/beta)`.
pub fn evaluate_tddb_weibull_mission(
    model: &TddbWeibullModel,
    segments: &[MissionProfileSegment],
) -> Result<TddbWeibullResult, String> {
    if !model.active_gate_area_cm2.is_finite()
        || model.active_gate_area_cm2 <= 0.0
        || !model.reference_area_cm2.is_finite()
        || model.reference_area_cm2 <= 0.0
        || !model.eta0_hours.is_finite()
        || model.eta0_hours <= 0.0
        || !model.gamma_cm_per_mv.is_finite()
        || model.gamma_cm_per_mv < 0.0
        || !model.ea_ev.is_finite()
        || model.ea_ev < 0.0
        || !model.weibull_beta.is_finite()
        || model.weibull_beta <= 0.0
    {
        return Err(format!(
            "invalid TDDB Weibull parameters for '{}'",
            model.id
        ));
    }

    let area_ratio = model.active_gate_area_cm2 / model.reference_area_cm2;
    let area_eta_scale = (1.0 / area_ratio).powf(1.0 / model.weibull_beta);
    let mut min_eta = f64::INFINITY;
    // Equivalent-age Weibull hazard integration: H_{k} = (t_eq_k / eta_k)^beta with t_eq_k = eta_k * H_{k-1}^{1/beta} + dt_k
    let mut hazard = 0.0_f64;

    for seg in segments {
        seg.validate()?;
        if seg.duration_hours == 0.0 || seg.oxide_field_mv_per_cm == 0.0 {
            continue;
        }
        let eta_ref = tddb_mttf_hours(
            seg.oxide_field_mv_per_cm,
            model.eta0_hours,
            model.gamma_cm_per_mv,
            model.ea_ev,
            seg.temp_k,
        );
        let eta_scaled = (eta_ref * area_eta_scale).max(1e-18);
        min_eta = min_eta.min(eta_scaled);
        let t_eq_prev = if hazard > 0.0 {
            eta_scaled * hazard.powf(1.0 / model.weibull_beta)
        } else {
            0.0
        };
        hazard = ((t_eq_prev + seg.duration_hours) / eta_scaled).powf(model.weibull_beta);
    }

    let fail_prob = 1.0 - (-hazard.min(700.0)).exp();
    Ok(TddbWeibullResult {
        id: model.id.clone(),
        min_area_scaled_eta_hours: min_eta,
        cumulative_hazard: hazard,
        failure_prob: fail_prob.clamp(0.0, 1.0),
        survival_prob: (1.0 - fail_prob).clamp(0.0, 1.0),
        provenance: model.provenance,
    })
}

/// Bias Temperature Instability flavor (PMOS NBTI vs NMOS PBTI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BtiFlavor {
    Nbti,
    Pbti,
}

/// Reaction-diffusion / trapping NBTI or PBTI threshold-shift model:
/// `Delta V_th = A_BTI * exp(-E_a / (k_B * T)) * V_ov^gamma * t^n * f_recovery(duty)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BtiWearoutModel {
    pub id: String,
    pub flavor: BtiFlavor,
    /// Pre-factor `A_BTI` in `V / (V^gamma * hours^n)`.
    pub a_bti: f64,
    /// Activation energy `E_a` (eV, `>= 0`).
    pub ea_ev: f64,
    /// Overdrive voltage exponent `gamma` (`> 0`).
    pub voltage_exp_gamma: f64,
    /// Time power-law exponent `n` (`in (0, 1]`, typically `0.16..0.25`).
    pub time_exp_n: f64,
    /// Dynamic AC recovery strength `r_rec in [0, 0.95]` (`0` = no extra off-state recovery).
    pub recovery_strength: f64,
    /// Maximum tolerable `Delta V_th` (V) before transistor reliability failure.
    pub vth_shift_limit_v: f64,
    pub provenance: ep_core::ValidationTier,
}

/// Strictly monotone non-decreasing AC duty-cycle recovery factor `f_recovery(duty) in [0, 1]`:
/// `f_recovery(duty) = duty^n * (1 - r_rec * (1 - duty))`.
#[inline]
pub fn bti_recovery_factor(duty: f64, time_exp_n: f64, recovery_strength: f64) -> f64 {
    let d = duty.clamp(0.0, 1.0);
    let r = recovery_strength.clamp(0.0, 0.95);
    if d <= 0.0 {
        0.0
    } else {
        d.powf(time_exp_n) * (1.0 - r * (1.0 - d))
    }
}

/// Evaluate mission-profile-integrated NBTI or PBTI threshold shift `Delta V_th` (V)
/// using exact effective-age superposition.
pub fn evaluate_bti_mission_profile(
    model: &BtiWearoutModel,
    segments: &[MissionProfileSegment],
) -> Result<f64, String> {
    if !model.a_bti.is_finite()
        || model.a_bti < 0.0
        || !model.ea_ev.is_finite()
        || model.ea_ev < 0.0
        || !model.voltage_exp_gamma.is_finite()
        || model.voltage_exp_gamma <= 0.0
        || !model.time_exp_n.is_finite()
        || model.time_exp_n <= 0.0
        || model.time_exp_n > 1.0
        || !model.recovery_strength.is_finite()
        || !(0.0..=0.95).contains(&model.recovery_strength)
        || !model.vth_shift_limit_v.is_finite()
        || model.vth_shift_limit_v <= 0.0
    {
        return Err(format!(
            "invalid BTI wear-out model parameters for '{}'",
            model.id
        ));
    }

    let mut dv = 0.0_f64;
    for seg in segments {
        seg.validate()?;
        if seg.duration_hours == 0.0
            || seg.v_ov_v == 0.0
            || seg.duty_cycle == 0.0
            || model.a_bti == 0.0
        {
            continue;
        }
        let f_rec = bti_recovery_factor(seg.duty_cycle, model.time_exp_n, model.recovery_strength);
        let arr = (-model.ea_ev / (KB_EV_PER_K * seg.temp_k))
            .clamp(-80.0, 80.0)
            .exp();
        let k_seg = model.a_bti * arr * seg.v_ov_v.powf(model.voltage_exp_gamma) * f_rec;
        if k_seg <= 0.0 {
            continue;
        }
        let t_eq = if dv > 0.0 {
            (dv / k_seg).powf(1.0 / model.time_exp_n)
        } else {
            0.0
        };
        dv = k_seg * (t_eq + seg.duration_hours).powf(model.time_exp_n);
    }
    Ok(dv)
}

/// Hot-Carrier Injection (HCI) threshold-voltage shift model:
/// `Delta V_th_HCI = A_HCI * exp(-E_a / (k_B * T)) * (I_ds/W)^m * exp(-B_HCI / V_ds) * (f_sw * t_s)^n`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HciWearoutModel {
    pub id: String,
    pub a_hci: f64,
    /// Non-negative activation energy (eV) ensuring monotone non-decreasing temperature aging.
    pub ea_ev: f64,
    pub current_exp_m: f64,
    /// Drain-field exponential barrier `B_HCI` (V, `>= 0`).
    pub b_vds_v: f64,
    pub time_exp_n: f64,
    pub provenance: ep_core::ValidationTier,
}

/// Evaluate mission-profile-integrated HCI threshold shift `Delta V_th` (V) via effective-age superposition.
pub fn evaluate_hci_mission_profile(
    model: &HciWearoutModel,
    segments: &[MissionProfileSegment],
) -> Result<f64, String> {
    if !model.a_hci.is_finite()
        || model.a_hci < 0.0
        || !model.ea_ev.is_finite()
        || model.ea_ev < 0.0
        || !model.current_exp_m.is_finite()
        || model.current_exp_m < 0.0
        || !model.b_vds_v.is_finite()
        || model.b_vds_v < 0.0
        || !model.time_exp_n.is_finite()
        || model.time_exp_n <= 0.0
        || model.time_exp_n > 1.0
    {
        return Err(format!(
            "invalid HCI wear-out model parameters for '{}'",
            model.id
        ));
    }

    let mut dv = 0.0_f64;
    for seg in segments {
        seg.validate()?;
        if seg.duration_hours == 0.0
            || seg.v_ds_v == 0.0
            || seg.ids_per_width_a_per_m == 0.0
            || seg.switching_freq_hz == 0.0
            || model.a_hci == 0.0
        {
            continue;
        }
        let arr = (-model.ea_ev / (KB_EV_PER_K * seg.temp_k))
            .clamp(-80.0, 80.0)
            .exp();
        let field = (-model.b_vds_v / seg.v_ds_v).clamp(-80.0, 0.0).exp();
        let cur = seg.ids_per_width_a_per_m.powf(model.current_exp_m);
        let k_seg = model.a_hci * arr * field * cur;
        if k_seg <= 0.0 {
            continue;
        }
        let cycles = seg.switching_freq_hz * seg.duration_hours * 3600.0;
        let c_eq = if dv > 0.0 {
            (dv / k_seg).powf(1.0 / model.time_exp_n)
        } else {
            0.0
        };
        dv = k_seg * (c_eq + cycles).powf(model.time_exp_n);
    }
    Ok(dv)
}

/// End-of-life STA timing & analog offset feedback parameters.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EolCircuitSensitivity {
    pub vdd_v: f64,
    pub vth0_v: f64,
    /// Sakurai-Newton velocity-saturation alpha-power exponent (typically `1.2..1.6`).
    pub alpha_power: f64,
    /// Fresh (`t = 0`) critical-path propagation delay (ps).
    pub fresh_path_delay_ps: f64,
    /// Clock period / setup arrival budget (ps).
    pub clock_period_ps: f64,
    /// Asymmetric stress mismatch factor for analog differential-pair offset drift (e.g. `0.25..1.0`).
    pub diff_pair_asymmetry_factor: f64,
    /// Maximum allowable end-of-life analog offset drift (mV).
    pub max_analog_offset_drift_mv: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EolCircuitImpact {
    pub eol_path_delay_ps: f64,
    pub sta_delay_degradation_pct: f64,
    pub eol_setup_slack_ps: f64,
    pub timing_violated: bool,
    pub analog_offset_drift_mv: f64,
    pub analog_offset_violated: bool,
}

/// Map total end-of-life `Delta V_th` (V) into STA timing degradation (Sakurai-Newton alpha-power law)
/// and differential-pair analog input-referred offset drift.
pub fn evaluate_eol_circuit_impact(
    sens: &EolCircuitSensitivity,
    delta_vth_total_v: f64,
) -> Result<EolCircuitImpact, String> {
    if !sens.vdd_v.is_finite()
        || !sens.vth0_v.is_finite()
        || sens.vdd_v <= sens.vth0_v
        || !sens.alpha_power.is_finite()
        || sens.alpha_power <= 0.0
        || !sens.fresh_path_delay_ps.is_finite()
        || sens.fresh_path_delay_ps <= 0.0
        || !sens.clock_period_ps.is_finite()
        || sens.clock_period_ps <= 0.0
        || !delta_vth_total_v.is_finite()
        || delta_vth_total_v < 0.0
    {
        return Err("invalid EOL circuit sensitivity inputs".into());
    }
    let ov_fresh = sens.vdd_v - sens.vth0_v;
    let ov_eol = (ov_fresh - delta_vth_total_v).max(1e-6 * ov_fresh);
    let eol_delay = sens.fresh_path_delay_ps * (ov_fresh / ov_eol).powf(sens.alpha_power);
    let deg_pct = ((eol_delay - sens.fresh_path_delay_ps) / sens.fresh_path_delay_ps) * 100.0;
    let slack_ps = sens.clock_period_ps - eol_delay;
    let offset_mv = (delta_vth_total_v * sens.diff_pair_asymmetry_factor.clamp(0.0, 2.0)) * 1e3;

    Ok(EolCircuitImpact {
        eol_path_delay_ps: eol_delay,
        sta_delay_degradation_pct: deg_pct,
        eol_setup_slack_ps: slack_ps,
        timing_violated: slack_ps < 0.0,
        analog_offset_drift_mv: offset_mv,
        analog_offset_violated: offset_mv > sens.max_analog_offset_drift_mv,
    })
}

/// Complete mission-profile wear-out reliability assessment combining EM, TDDB, NBTI/PBTI, HCI,
/// and EOL STA timing + analog offset feedback.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionReliabilityAssessment {
    pub em_results: Vec<EmMissionResult>,
    pub tddb_results: Vec<TddbWeibullResult>,
    pub nbti_shift_v: f64,
    pub pbti_shift_v: f64,
    pub hci_shift_v: f64,
    pub total_delta_vth_v: f64,
    pub circuit_impact: EolCircuitImpact,
    pub eol_summary: ep_core::EndOfLifeReliabilitySummary,
    pub trial_flags: Vec<ep_core::TrialFailureFlag>,
}

/// Evaluate coupled silicon & interconnect wear-out reliability across a mission profile and
/// build an `ep_core::EndOfLifeReliabilitySummary` + `TrialFailureFlag` list for `PhysicsBuildSuccessReport`.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_silicon_interconnect_reliability(
    segments: &[MissionProfileSegment],
    em_models: &[EmInterconnectModel],
    tddb_models: &[TddbWeibullModel],
    nbti_model: &BtiWearoutModel,
    pbti_model: &BtiWearoutModel,
    hci_model: &HciWearoutModel,
    circuit_sens: &EolCircuitSensitivity,
    corner: &str,
) -> Result<MissionReliabilityAssessment, String> {
    let mission_hours: f64 = segments.iter().map(|s| s.duration_hours).sum();
    let mut uncalibrated = Vec::new();
    let mut trial_flags = Vec::new();

    // 1. Electromigration (Black + Blech)
    let mut em_results = Vec::with_capacity(em_models.len());
    let mut em_surv = 1.0_f64;
    for m in em_models {
        let r = evaluate_em_mission_profile(m, segments)?;
        em_surv *= r.survival_prob;
        if m.provenance == ep_core::ValidationTier::ModelPredictedPreHardware {
            uncalibrated.push(format!("EM:{}", m.id));
        }
        if !r.blech_immortal && r.cumulative_damage >= 1.0 {
            trial_flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::ElectromigrationWearout,
                component_id: m.id.clone(),
                node_id: "interconnect_em".into(),
                corner: corner.into(),
                margin_shortfall: r.cumulative_damage - 1.0,
                unit: "damage_ratio".into(),
            });
        }
        em_results.push(r);
    }

    // 2. Area-scaled Weibull TDDB
    let mut tddb_results = Vec::with_capacity(tddb_models.len());
    let mut tddb_surv = 1.0_f64;
    for m in tddb_models {
        let r = evaluate_tddb_weibull_mission(m, segments)?;
        tddb_surv *= r.survival_prob;
        if m.provenance == ep_core::ValidationTier::ModelPredictedPreHardware {
            uncalibrated.push(format!("TDDB:{}", m.id));
        }
        if r.failure_prob >= 0.01 {
            trial_flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::GateOxideTddbWearout,
                component_id: m.id.clone(),
                node_id: "gate_oxide".into(),
                corner: corner.into(),
                margin_shortfall: (r.failure_prob - 0.01) * 100.0,
                unit: "pct_fail".into(),
            });
        }
        tddb_results.push(r);
    }

    // 3. Mission-profile NBTI, PBTI & HCI
    let nbti_shift_v = evaluate_bti_mission_profile(nbti_model, segments)?;
    let pbti_shift_v = evaluate_bti_mission_profile(pbti_model, segments)?;
    let hci_shift_v = evaluate_hci_mission_profile(hci_model, segments)?;
    if nbti_model.provenance == ep_core::ValidationTier::ModelPredictedPreHardware {
        uncalibrated.push(format!("NBTI:{}", nbti_model.id));
    }
    if pbti_model.provenance == ep_core::ValidationTier::ModelPredictedPreHardware {
        uncalibrated.push(format!("PBTI:{}", pbti_model.id));
    }
    if hci_model.provenance == ep_core::ValidationTier::ModelPredictedPreHardware {
        uncalibrated.push(format!("HCI:{}", hci_model.id));
    }

    let worst_bti_v = nbti_shift_v.max(pbti_shift_v);
    let total_delta_vth_v = worst_bti_v + hci_shift_v;
    let vth_lim = nbti_model
        .vth_shift_limit_v
        .min(pbti_model.vth_shift_limit_v);
    let circuit_impact = evaluate_eol_circuit_impact(circuit_sens, total_delta_vth_v)?;

    // Smooth Weibull-like survival proxy for BTI/HCI margin + hard flag on limit breach
    let bti_ratio = (total_delta_vth_v / vth_lim.max(1e-6)).max(0.0);
    let bti_hci_surv = (-0.01 * bti_ratio.powi(3)).exp().clamp(0.0, 1.0);

    if total_delta_vth_v > vth_lim {
        trial_flags.push(ep_core::TrialFailureFlag {
            domain: ep_core::FailureDomain::BtiHciAgingWearout,
            component_id: nbti_model.id.clone(),
            node_id: "mosfet_vth".into(),
            corner: corner.into(),
            margin_shortfall: (total_delta_vth_v - vth_lim) * 1e3,
            unit: "mV".into(),
        });
    }
    if circuit_impact.timing_violated {
        trial_flags.push(ep_core::TrialFailureFlag {
            domain: ep_core::FailureDomain::TimingSetupViolation,
            component_id: "eol_critical_path".into(),
            node_id: "sta_setup".into(),
            corner: corner.into(),
            margin_shortfall: -circuit_impact.eol_setup_slack_ps,
            unit: "ps".into(),
        });
    }
    if circuit_impact.analog_offset_violated {
        trial_flags.push(ep_core::TrialFailureFlag {
            domain: ep_core::FailureDomain::BtiHciAgingWearout,
            component_id: "analog_diff_pair".into(),
            node_id: "vos_drift".into(),
            corner: corner.into(),
            margin_shortfall: circuit_impact.analog_offset_drift_mv
                - circuit_sens.max_analog_offset_drift_mv,
            unit: "mV".into(),
        });
    }

    let provenance = if uncalibrated.is_empty() {
        ep_core::ValidationTier::HardwareCalibrated
    } else {
        ep_core::ValidationTier::ModelPredictedPreHardware
    };
    let combined = (em_surv * tddb_surv * bti_hci_surv).clamp(0.0, 1.0);

    let eol_summary = ep_core::EndOfLifeReliabilitySummary {
        mission_hours,
        parameter_provenance: provenance,
        uncalibrated_models: uncalibrated,
        em_survival_prob: em_surv.clamp(0.0, 1.0),
        tddb_survival_prob: tddb_surv.clamp(0.0, 1.0),
        bti_hci_survival_prob: bti_hci_surv,
        combined_wearout_survival_prob: combined,
        max_delta_vth_mv: total_delta_vth_v * 1e3,
        sta_delay_degradation_pct: circuit_impact.sta_delay_degradation_pct,
        analog_offset_drift_mv: circuit_impact.analog_offset_drift_mv,
        eol_predicted_build_success_pct: combined * 100.0,
        eol_wilson_95_lower_pct: combined * 100.0,
        eol_wilson_95_upper_pct: combined * 100.0,
    };

    Ok(MissionReliabilityAssessment {
        em_results,
        tddb_results,
        nbti_shift_v,
        pbti_shift_v,
        hci_shift_v,
        total_delta_vth_v,
        circuit_impact,
        eol_summary,
        trial_flags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blech_short_interconnect_is_immortal_while_long_high_j_line_cascades() {
        let short_immortal = AgingComponentSpec {
            id: "short_stub".to_string(),
            mechanism: AgingMechanism::InterconnectEm,
            r0_ohm: 0.1,
            current_a: 0.002, // J = 1e5 A/cm^2 on 2 um^2
            cross_section_um2: 2.0,
            length_um: 10.0, // J*L = 1e5 * 1e-3 = 100 A/cm < 3000 A/cm
            blech_crit_a_per_cm: 3000.0,
            em_a_hours: 1e6,
            em_n: 1.5,
            em_ea_ev: 0.75,
            oxide_field_mv_per_cm: 5.0,
            tddb_a_hours: 1e4,
            tddb_gamma_cm_per_mv: 1.2,
            tddb_ea_ev: 0.7,
            bti_a_v: 0.45,
            bti_time_exp: 0.25,
            bti_ea_ev: 0.12,
            vth_shift_limit_v: 0.1,
            r_th_c_per_w: 15.0,
            t_max_c: 175.0,
            em_resistance_gain: 0.75,
        };
        let trace_a = AgingComponentSpec {
            id: "rail_a".to_string(),
            current_a: 0.20, // J = 1e7 A/cm^2 on 2 um^2 -> J*L = 5e5 A/cm >> 3000
            length_um: 500.0,
            em_a_hours: 5e3,
            ..short_immortal.clone()
        };
        let trace_b = AgingComponentSpec {
            id: "rail_b".to_string(),
            current_a: 0.10, // starts below trace_a, then inherits 2x current on cascade
            length_um: 500.0,
            em_a_hours: 5e3,
            ..short_immortal.clone()
        };
        let downstream = AgingComponentSpec {
            id: "core_logic".to_string(),
            mechanism: AgingMechanism::GateOxideTddb,
            current_a: 0.01,
            ..short_immortal.clone()
        };

        let rep = simulate_progressive_aging(&ProgressiveAgingRequest {
            t_amb_c: 85.0,
            dt_hours: 50.0,
            steps: 400,
            components: vec![short_immortal, trace_a, trace_b, downstream],
            edges: vec![
                FaultEdgeSpec {
                    from: "rail_a".to_string(),
                    to: "rail_b".to_string(),
                    coupling: FaultCoupling::CurrentRedistribution { multiplier: 2.0 },
                },
                FaultEdgeSpec {
                    from: "rail_b".to_string(),
                    to: "core_logic".to_string(),
                    coupling: FaultCoupling::RailDependency,
                },
            ],
        })
        .expect("aging simulation must succeed");

        let stub = rep
            .components
            .iter()
            .find(|c| c.id == "short_stub")
            .unwrap();
        assert!(stub.blech_immortal);
        assert_eq!(stub.final_damage, 0.0);
        assert!(!stub.failed);

        let ra = rep.components.iter().find(|c| c.id == "rail_a").unwrap();
        let rb = rep.components.iter().find(|c| c.id == "rail_b").unwrap();
        let core = rep
            .components
            .iter()
            .find(|c| c.id == "core_logic")
            .unwrap();
        assert!(ra.failed && rb.failed && core.failed);
        assert!(ra.failure_time_hours.unwrap() < rb.failure_time_hours.unwrap());
        assert_eq!(core.failure_mode.as_deref(), Some("RAIL_COLLAPSE"));
    }
}
