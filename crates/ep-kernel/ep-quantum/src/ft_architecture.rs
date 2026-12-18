//! Track 12 M3 — Magic State Cultivation (Gidney-Shutty-Jones), Hybrid 8T-to-CCZ Factories
//! & Full Logical-to-Cryostat Physical Hardware Bridge.
//!
//! No unsafe; no I/O; wasm32-compatible.

use crate::cryo_stack::{analyze_cryo_drive_line, CryoDriveLineConfig, CryoDriveLineReport};
use crate::full_stack_physics::{ExtractedGateNoise, HardwareModalityProfile};
use serde::{Deserialize, Serialize};

pub const FT_RESOURCE_PROVENANCE: &str = "SIMULATED_RESOURCE_ESTIMATE";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MagicStateCultivationEstimate {
    pub cultivation_distance: usize,
    pub survival_probability: f64,
    pub cultivated_t_infidelity: f64,
    pub cultivated_spacetime_qubit_rounds: f64,
    pub uses_8t_to_ccz_distillation: bool,
    pub ccz_output_infidelity: f64,
    pub factory_physical_qubits: usize,
    pub ccz_cycle_time_us: f64,
}

/// Estimates 3-stage Magic State Cultivation (inject -> post-selected checks -> escape/graft)
/// plus optional second-stage 8T-to-CCZ distillation to hit `target_ccz_error`.
pub fn estimate_magic_state_cultivation(
    p_phys: f64,
    erasure_fraction: f64,
    cycle_time_us: f64,
    target_ccz_error: f64,
) -> Result<MagicStateCultivationEstimate, String> {
    if !p_phys.is_finite() || p_phys <= 0.0 || p_phys >= 0.02 {
        return Err(format!(
            "Magic state cultivation fail-closed: physical error {p_phys:.5} outside valid below-threshold range (0, 0.02)"
        ));
    }
    let ef = erasure_fraction.clamp(0.0, 0.99);
    // Heralded erasures are cleanly post-selected during cultivation parity checks
    let p_eff = p_phys * (1.0 - ef) + 0.15 * p_phys * ef;

    let eval_dc = |dc: usize| -> (f64, f64, f64) {
        let (c_vol, a_scale, v_base) = if dc == 3 {
            (42.0, 2.0e-6, 3_500.0)
        } else {
            (135.0, 2.0e-9, 28_000.0)
        };
        let p_keep = (-c_vol * p_phys).exp().clamp(1e-4, 1.0);
        let eps_t = (a_scale * (p_eff / 1.0e-3).powi(dc as i32)).clamp(1e-18, 0.5);
        let vol = v_base / p_keep;
        (p_keep, eps_t, vol)
    };

    let (p_keep_3, eps_t_3, vol_3) = eval_dc(3);
    let (p_keep_5, eps_t_5, vol_5) = eval_dc(5);

    // Choose d_c = 5 if d_c = 3 alone cannot satisfy target, otherwise compare efficiency
    let (dc, survival_probability, cultivated_t_infidelity, cultivated_spacetime_qubit_rounds) =
        if 4.0 * eps_t_3 <= target_ccz_error {
            (3, p_keep_3, eps_t_3, vol_3)
        } else {
            (5, p_keep_5, eps_t_5, vol_5)
        };

    // Direct 4-T CCZ synthesis error vs 8T-to-CCZ distillation (output error ~ 28 * eps_T^2)
    let direct_ccz_err = (4.0 * cultivated_t_infidelity).min(0.5);
    let uses_distill = direct_ccz_err > target_ccz_error;
    let ccz_output_infidelity = if uses_distill {
        (28.0 * cultivated_t_infidelity * cultivated_t_infidelity).min(0.5)
    } else {
        direct_ccz_err
    };

    let t_states_per_ccz = if uses_distill { 8.0 } else { 4.0 };
    let total_vol = cultivated_spacetime_qubit_rounds * t_states_per_ccz;
    // Factory spatial footprint (~15-30 cycles per distilled CCZ output)
    let factory_cycles = if uses_distill { 30.0 } else { 15.0 };
    let factory_physical_qubits = (total_vol / factory_cycles).ceil().max(120.0) as usize;
    let ccz_cycle_time_us = factory_cycles * cycle_time_us;

    Ok(MagicStateCultivationEstimate {
        cultivation_distance: dc,
        survival_probability,
        cultivated_t_infidelity,
        cultivated_spacetime_qubit_rounds,
        uses_8t_to_ccz_distillation: uses_distill,
        ccz_output_infidelity,
        factory_physical_qubits,
        ccz_cycle_time_us,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogicalCircuitWorkload {
    pub name: String,
    pub logical_qubits: u32,
    pub toffoli_equivalent: f64,
    pub reaction_depth: u64,
    pub target_algorithm_error: f64,
    pub num_magic_factories: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullStackFootprintReport {
    pub provenance: String,
    pub workload_name: String,
    pub modality_name: String,
    pub feasible: bool,
    pub refusal_reason: Option<String>,
    pub effective_physical_error: f64,
    pub code_threshold: f64,
    pub surface_code_distance: usize,
    pub logical_error_per_cycle: f64,
    pub data_and_routing_physical_qubits: usize,
    pub factory_physical_qubits: usize,
    pub total_physical_qubits: usize,
    pub estimated_runtime_s: f64,
    pub reaction_limited_runtime_s: f64,
    pub magic_state_limited_runtime_s: f64,
    pub cultivation: Option<MagicStateCultivationEstimate>,
    pub cryo_single_fridge: Option<CryoDriveLineReport>,
    pub cryostats_required: usize,
    pub total_mxc_heat_load_mw: f64,
}

/// Bridges a compiled logical circuit `(Q, T_eq, reaction_depth)` directly to physical qubits,
/// magic-state cultivation/distillation factories, runtime, and dilution-refrigerator thermal limits.
pub fn estimate_full_stack_footprint(
    workload: &LogicalCircuitWorkload,
    profile: &HardwareModalityProfile,
    noise: &ExtractedGateNoise,
) -> Result<FullStackFootprintReport, String> {
    if workload.logical_qubits == 0
        || workload.toffoli_equivalent < 0.0
        || !workload.toffoli_equivalent.is_finite()
    {
        return Err("invalid LogicalCircuitWorkload parameters".to_string());
    }
    if !(1e-18..0.5).contains(&workload.target_algorithm_error) {
        return Err("target_algorithm_error must be in (1e-18, 0.5)".to_string());
    }

    // Surface-code circuit-level threshold (boosted by heralded erasures)
    let code_threshold = 0.01 + 0.035 * profile.erasure_fraction.clamp(0.0, 0.95);
    let p_leak_eff = noise.p_leakage.max(
        noise
            .cz_2q_report
            .as_ref()
            .map(|c| c.p_leakage_2q)
            .unwrap_or(0.0),
    );
    let p_eff = (noise.p_2q_total * (1.0 - 0.65 * profile.erasure_fraction) + 2.0 * p_leak_eff)
        .clamp(1e-9, 1.0);

    // Fail closed if physical error exceeds surface-code threshold
    if p_eff >= code_threshold {
        return Ok(FullStackFootprintReport {
            provenance: FT_RESOURCE_PROVENANCE.to_string(),
            workload_name: workload.name.clone(),
            modality_name: profile.name.clone(),
            feasible: false,
            refusal_reason: Some(format!(
                "Physical error {p_eff:.5} >= code threshold {code_threshold:.5}; fault-tolerant suppression impossible without lower hardware noise."
            )),
            effective_physical_error: p_eff,
            code_threshold,
            surface_code_distance: 0,
            logical_error_per_cycle: 0.5,
            data_and_routing_physical_qubits: 0,
            factory_physical_qubits: 0,
            total_physical_qubits: 0,
            estimated_runtime_s: 0.0,
            reaction_limited_runtime_s: 0.0,
            magic_state_limited_runtime_s: 0.0,
            cultivation: None,
            cryo_single_fridge: None,
            cryostats_required: 0,
            total_mxc_heat_load_mw: 0.0,
        });
    }

    // One QEC stabilizer cycle = 4 x 2Q gates + 2 x 1Q gates + readout
    let cycle_time_us =
        (4.0 * profile.gate_2q_ns + 2.0 * profile.gate_1q_ns + profile.readout_ns) * 1.0e-3;
    let factories = workload.num_magic_factories.max(1);
    let target_ccz_err =
        (0.5 * workload.target_algorithm_error) / workload.toffoli_equivalent.max(1.0);
    let cult = estimate_magic_state_cultivation(
        p_eff,
        profile.erasure_fraction,
        cycle_time_us,
        target_ccz_err,
    )?;

    let magic_time_s =
        (workload.toffoli_equivalent * cult.ccz_cycle_time_us * 1.0e-6) / (factories as f64);
    let react_time_s = (workload.reaction_depth as f64) * (profile.reaction_time_us * 1.0e-6);
    let runtime_s = magic_time_s.max(react_time_s).max(cycle_time_us * 1.0e-6);
    let total_cycles = (runtime_s / (cycle_time_us * 1.0e-6)).ceil().max(1.0);

    // Find minimum odd code distance d in 3..=99 keeping memory + routing error <= 0.5 * target
    let memory_budget = 0.5 * workload.target_algorithm_error;
    let mut chosen_d = 0usize;
    let mut chosen_eps_l = 0.5f64;
    for d in (3..=99).step_by(2) {
        let eps_l = 0.1 * (p_eff / code_threshold).powf(((d + 1) as f64) * 0.5);
        let mem_err = (workload.logical_qubits as f64) * 1.5 * total_cycles * eps_l;
        if mem_err <= memory_budget {
            chosen_d = d;
            chosen_eps_l = eps_l;
            break;
        }
    }

    if chosen_d == 0 {
        return Ok(FullStackFootprintReport {
            provenance: FT_RESOURCE_PROVENANCE.to_string(),
            workload_name: workload.name.clone(),
            modality_name: profile.name.clone(),
            feasible: false,
            refusal_reason: Some(
                "Required surface-code distance exceeds d=99 cap for target error budget."
                    .to_string(),
            ),
            effective_physical_error: p_eff,
            code_threshold,
            surface_code_distance: 99,
            logical_error_per_cycle: chosen_eps_l,
            data_and_routing_physical_qubits: 0,
            factory_physical_qubits: 0,
            total_physical_qubits: 0,
            estimated_runtime_s: runtime_s,
            reaction_limited_runtime_s: react_time_s,
            magic_state_limited_runtime_s: magic_time_s,
            cultivation: Some(cult),
            cryo_single_fridge: None,
            cryostats_required: 0,
            total_mxc_heat_load_mw: 0.0,
        });
    }

    // Rotated surface code patch = 2*d^2 physical qubits; x1.5 accounts for lattice-surgery routing corridors
    let data_routing_phys =
        ((workload.logical_qubits as f64) * (2 * chosen_d * chosen_d) as f64 * 1.5).ceil() as usize;
    let factory_phys = factories * cult.factory_physical_qubits;
    let total_phys = data_routing_phys + factory_phys;

    // Couple directly to dilution-refrigerator thermal model for wired cryogenic modalities
    let (cryo_rep, cryostats_required, total_mxc_mw) = if profile.cryogenic_wired {
        let total_lines = ((total_phys as f64) * profile.lines_per_qubit)
            .ceil()
            .max(1.0) as usize;
        let mut cfg = CryoDriveLineConfig::standard_60db_transmon();
        cfg.qubit_freq_hz = profile.qubit_freq_ghz * 1.0e9;
        cfg.active_lines = total_lines;
        if profile.operating_temp_k >= 1.0 {
            // Silicon-spin 1.2 K stage has ~100x higher cooling power (~1.0 W vs 12 mW at 15 mK)
            if let Some(last) = cfg.stages.last_mut() {
                last.name = "1.2K".to_string();
                last.temp_k = profile.operating_temp_k;
                last.cooling_capacity_w = 1.0;
            }
        }
        let rep = analyze_cryo_drive_line(&cfg)?;
        let mxc_w = rep
            .stages
            .last()
            .map(|s| s.total_stage_load_w)
            .unwrap_or(0.0);
        // Compute minimum number of cryostats so no stage exceeds its cooling capacity
        let mut needed = 1usize;
        for st in &rep.stages {
            if st.cooling_capacity_w > 0.0 {
                let ratio = (st.total_stage_load_w / st.cooling_capacity_w).ceil() as usize;
                if ratio > needed {
                    needed = ratio;
                }
            }
        }
        (Some(rep), needed, mxc_w * 1.0e3)
    } else {
        (None, 0, 0.0)
    };

    Ok(FullStackFootprintReport {
        provenance: FT_RESOURCE_PROVENANCE.to_string(),
        workload_name: workload.name.clone(),
        modality_name: profile.name.clone(),
        feasible: true,
        refusal_reason: None,
        effective_physical_error: p_eff,
        code_threshold,
        surface_code_distance: chosen_d,
        logical_error_per_cycle: chosen_eps_l,
        data_and_routing_physical_qubits: data_routing_phys,
        factory_physical_qubits: factory_phys,
        total_physical_qubits: total_phys,
        estimated_runtime_s: runtime_s,
        reaction_limited_runtime_s: react_time_s,
        magic_state_limited_runtime_s: magic_time_s,
        cultivation: Some(cult),
        cryo_single_fridge: cryo_rep,
        cryostats_required,
        total_mxc_heat_load_mw: total_mxc_mw,
    })
}
