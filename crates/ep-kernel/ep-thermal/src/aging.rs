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
