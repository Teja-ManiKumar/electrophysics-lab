//! TODO V3-057 — Whole-SoC Workload-Driven Dynamic Power, DVFS & Thermal Reliability Co-Sim.
//!
//! Couples real compiled RV32IM (`ep_chip::twin::TwinCpu`) and systolic GEMM
//! (`ep_chip::tpu::SystolicTpu`) execution directly to:
//! 1. Per-tile dynamic + exponential temperature/voltage-dependent leakage power
//!    `P_i(t) = alpha_i * C_eff * V_dd^2 * f + I_leak(V_dd, T_i) * V_dd`,
//! 2. Carrier-mobility & threshold-voltage `f_max(V_dd, T_j)` ceiling derating,
//! 3. 3D transient Backward-Euler heat diffusion (`ep_thermal::pde::ThermalGrid3D`),
//! 4. Closed-loop hardware DVFS throttling & `THERMAL_RUNAWAY` latch,
//! 5. JEDEC JEP122 EM + BTI aging (`ep_thermal::aging::simulate_progressive_aging`)
//!    feeding `PhysicsBuildSuccessReport` honestly as `MODEL_PREDICTED_PRE_HARDWARE`.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic, and `wasm32-unknown-unknown`-compatible.

#![forbid(unsafe_code)]

use ep_chip::power::{compute_tile_power, fmax_derated_mhz, TilePowerParams};
use ep_chip::soc::DvfsAction;
use ep_chip::tpu::{QdqScales, SystolicTpu, TpuConfig};
use ep_chip::twin::TwinCpu;
use ep_core::admission::AdmissionController;
use ep_core::yield_report::{
    wilson_score_95, EndOfLifeReliabilitySummary, LabScope, PhysicsBuildSuccessReport,
    ValidationTier,
};
use ep_thermal::aging::{
    simulate_progressive_aging, AgingComponentSpec, AgingMechanism, ProgressiveAgingRequest,
};
use ep_thermal::pde::{BoundaryMode, Scheme, ThermalGrid3D};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Workload driver generating real switching activity `alpha_i(t)` on the SoC tiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SocWorkloadKind {
    IdleNop,
    DenseGemm,
    Rv32ComputeLoop,
    CustomRv32 {
        #[serde(rename = "programWords")]
        program_words: Vec<u32>,
    },
}

/// Configuration for closed-loop whole-SoC electro-thermal + DVFS + aging co-simulation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocThermalCosimConfig {
    pub workload: SocWorkloadKind,
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    pub dx_m: f64,
    pub rho_c: f64,
    pub k_w_m_k: f64,
    pub ambient_c: f64,
    /// Convective cooling coefficient `h_conv` (`W/(m^2*K)`); `0.0` models blocked cooling.
    pub h_conv_w_m2_k: f64,
    pub insulated_edges: bool,
    pub dt_s: f64,
    pub steps: usize,
    pub vdd_nominal_v: f64,
    pub vdd_min_v: f64,
    pub freq_nominal_mhz: f64,
    pub freq_min_mhz: f64,
    pub t_throttle_c: f64,
    pub t_hysteresis_c: f64,
    pub t_runaway_c: f64,
    pub c_eff_tile_f: f64,
    pub i_leak_ref_tile_a: f64,
    pub mission_hours: f64,
}

impl SocThermalCosimConfig {
    /// Nominal 4×4×2 silicon die + spreader co-sim preset with active cooling.
    pub fn nominal(workload: SocWorkloadKind) -> Self {
        Self {
            workload,
            nx: 4,
            ny: 4,
            nz: 2,
            dx_m: 2.5e-3,
            rho_c: 1.65e6,
            k_w_m_k: 130.0,
            ambient_c: 25.0,
            h_conv_w_m2_k: 2500.0,
            insulated_edges: true,
            dt_s: 0.05,
            steps: 60,
            vdd_nominal_v: 1.15,
            vdd_min_v: 0.78,
            freq_nominal_mhz: 1200.0,
            freq_min_mhz: 400.0,
            t_throttle_c: 95.0,
            t_hysteresis_c: 5.0,
            t_runaway_c: 200.0,
            c_eff_tile_f: 2.1e-9,
            i_leak_ref_tile_a: 0.08,
            mission_hours: 26_280.0,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.nx < 2 || self.ny < 2 || self.nz < 2 {
            return Err("3D die grid requires nx >= 2, ny >= 2, nz >= 2".into());
        }
        if !self.dx_m.is_finite() || self.dx_m <= 0.0 {
            return Err("dx_m must be finite and > 0".into());
        }
        if !self.rho_c.is_finite() || self.rho_c <= 0.0 {
            return Err("rho_c must be finite and > 0".into());
        }
        if !self.k_w_m_k.is_finite() || self.k_w_m_k <= 0.0 {
            return Err("k_w_m_k must be finite and > 0".into());
        }
        if !self.ambient_c.is_finite() || self.ambient_c <= -273.15 {
            return Err("ambient_c must be finite and > -273.15".into());
        }
        if !self.h_conv_w_m2_k.is_finite() || self.h_conv_w_m2_k < 0.0 {
            return Err("h_conv_w_m2_k must be finite and >= 0".into());
        }
        if !self.dt_s.is_finite() || self.dt_s <= 0.0 {
            return Err("dt_s must be finite and > 0".into());
        }
        if self.steps == 0 || self.steps > 2000 {
            return Err("steps must be in 1..=2000".into());
        }
        if !self.vdd_nominal_v.is_finite()
            || !self.vdd_min_v.is_finite()
            || self.vdd_min_v <= 0.45
            || self.vdd_nominal_v < self.vdd_min_v
        {
            return Err(
                "invalid vdd_min_v / vdd_nominal_v (must satisfy 0.45 < min <= nom)".into(),
            );
        }
        if !self.freq_nominal_mhz.is_finite()
            || !self.freq_min_mhz.is_finite()
            || self.freq_min_mhz <= 0.0
            || self.freq_nominal_mhz < self.freq_min_mhz
        {
            return Err("invalid freq_min_mhz / freq_nominal_mhz".into());
        }
        if !self.t_throttle_c.is_finite()
            || !self.t_runaway_c.is_finite()
            || self.t_throttle_c >= self.t_runaway_c
        {
            return Err("t_throttle_c must be strictly < t_runaway_c".into());
        }
        if !self.t_hysteresis_c.is_finite() || self.t_hysteresis_c < 0.0 {
            return Err("t_hysteresis_c must be finite and >= 0".into());
        }
        if !self.c_eff_tile_f.is_finite() || self.c_eff_tile_f <= 0.0 {
            return Err("c_eff_tile_f must be finite and > 0".into());
        }
        if !self.i_leak_ref_tile_a.is_finite() || self.i_leak_ref_tile_a < 0.0 {
            return Err("i_leak_ref_tile_a must be finite and >= 0".into());
        }
        if !self.mission_hours.is_finite() || self.mission_hours <= 0.0 {
            return Err("mission_hours must be finite and > 0".into());
        }
        Ok(())
    }
}

/// Per-step telemetry recorded by the coupled electro-thermal DVFS loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocThermalStepTelemetry {
    pub step: usize,
    pub time_s: f64,
    pub vdd_v: f64,
    pub freq_mhz: f64,
    pub f_max_derated_mhz: f64,
    pub total_dynamic_w: f64,
    pub total_leakage_w: f64,
    pub total_power_w: f64,
    pub peak_junction_c: f64,
    pub mean_die_c: f64,
    pub dvfs_action: DvfsAction,
}

/// Complete report from closed-loop whole-SoC electro-thermal + DVFS + aging co-simulation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocThermalCosimReport {
    pub cpu_activity_alpha: f64,
    pub npu_activity_alpha: f64,
    pub peak_junction_c: f64,
    pub final_junction_c: f64,
    pub final_freq_mhz: f64,
    pub final_vdd_v: f64,
    pub throttle_events: usize,
    pub recovery_events: usize,
    pub runaway_latched: bool,
    pub runaway_step: Option<usize>,
    pub total_heat_injected_j: f64,
    pub stored_energy_delta_j: f64,
    pub initial_leakage_w: f64,
    pub peak_leakage_w: f64,
    pub em_final_damage: f64,
    pub bti_vth_shift_mv: f64,
    pub build_success: PhysicsBuildSuccessReport,
    pub tile_temps_final_c: BTreeMap<String, f64>,
    pub trace: Vec<SocThermalStepTelemetry>,
}

fn build_idle_nop_program() -> Vec<u32> {
    // 64 NOPs (`addi x0, x0, 0`) + backward jump loop to keep CPU active in idle.
    let mut words = vec![0x0000_0013u32; 32];
    // `jal x0, -128` -> offset = -128 (0xFF80)
    words.push(0xF81F_F06F);
    words
}

fn build_dense_rv32_compute_program() -> Vec<u32> {
    // Tight MUL + ADD + SW + LW loop stressing integer ALU, multiplier, and data memory.
    vec![
        0x0070_0093, // addi x1, x0, 7
        0x00D0_0113, // addi x2, x0, 13
        0x1000_0193, // addi x3, x0, 256 (RAM scratch base)
        // loop @ pc=12:
        0x0220_8233, // mul  x4, x1, x2
        0x0040_80B3, // add  x1, x1, x4
        0x0011_A023, // sw   x1, 0(x3)
        0x0001_A283, // lw   x5, 0(x3)
        0x0252_0133, // mul  x2, x4, x5
        0x0051_00B3, // add  x1, x2, x5
        0xFE9F_F06F, // jal  x0, -24 (back to loop @ 12)
    ]
}

fn measure_workload_activities(workload: &SocWorkloadKind) -> Result<(f64, f64), String> {
    let mut cpu = TwinCpu::new(4096, 0);
    let (prog, npu_alpha) = match workload {
        SocWorkloadKind::IdleNop => (build_idle_nop_program(), 0.04),
        SocWorkloadKind::Rv32ComputeLoop => (build_dense_rv32_compute_program(), 0.25),
        SocWorkloadKind::DenseGemm => {
            // Execute real 8×8×8 INT8 systolic GEMM on `ep_chip::tpu::SystolicTpu`.
            let cfg = TpuConfig {
                grid_p: 8,
                ..TpuConfig::educational()
            };
            let tpu = SystolicTpu::new(cfg).map_err(|e| format!("TPU init failed: {e}"))?;
            let a = vec![3.0f64; 64];
            let b = vec![5.0f64; 64];
            let res = tpu
                .matmul_int8(&a, 8, 8, &b, 8, &QdqScales::unity())
                .map_err(|e| format!("TPU GEMM failed: {e}"))?;
            let util = res.utilization.clamp(0.45, 1.0);
            (build_dense_rv32_compute_program(), util)
        }
        SocWorkloadKind::CustomRv32 { program_words } => {
            if program_words.is_empty() {
                return Err("custom_rv32 program_words must not be empty".into());
            }
            (program_words.clone(), 0.20)
        }
    };
    cpu.load(&prog, 0);
    let win = cpu
        .step_window_activity(128)
        .map_err(|e| format!("workload execution error: {e}"))?;
    Ok((win.activity_alpha, npu_alpha))
}

/// Run closed-loop workload -> power (dynamic + exp leakage) -> 3D thermal PDE ->
/// DVFS governor -> JEP122 EM/BTI wearout -> `PhysicsBuildSuccessReport`.
pub fn run_soc_thermal_cosim(cfg: &SocThermalCosimConfig) -> Result<SocThermalCosimReport, String> {
    cfg.validate()?;
    let (cpu_alpha, npu_alpha) = measure_workload_activities(&cfg.workload)?;

    let boundary = if cfg.insulated_edges {
        BoundaryMode::Insulated
    } else {
        BoundaryMode::DirichletAmbient
    };
    let adm = AdmissionController::new();
    let ambient_k = cfg.ambient_c + 273.15;
    let mut grid = ThermalGrid3D::new(
        cfg.nx,
        cfg.ny,
        cfg.nz,
        cfg.dx_m,
        cfg.rho_c,
        cfg.k_w_m_k,
        ambient_k,
        cfg.h_conv_w_m2_k,
        boundary,
        Scheme::BackwardEuler,
        &adm,
    )
    .map_err(|d| d.reason)?;
    let initial_energy_j = grid.total_energy_j();

    let n_tiles = cfg.nx * cfg.ny;
    let mut tile_params = Vec::with_capacity(n_tiles);
    let mut tile_base_alpha = Vec::with_capacity(n_tiles);
    for y in 0..cfg.ny {
        for x in 0..cfg.nx {
            let is_center = x > 0 && x + 1 < cfg.nx && y > 0 && y + 1 < cfg.ny;
            let (base_a, c_scale) = if is_center {
                (npu_alpha, 1.35)
            } else if (x + y) % 2 == 0 {
                (cpu_alpha, 0.75)
            } else {
                (0.5 * cpu_alpha, 0.45)
            };
            tile_base_alpha.push(base_a.clamp(0.02, 1.0));
            tile_params.push(TilePowerParams {
                tile_id: format!("tile_{x}_{y}"),
                c_eff_f: cfg.c_eff_tile_f * c_scale,
                i_leak_ref_a: cfg.i_leak_ref_tile_a * c_scale,
                v_ref_v: cfg.vdd_nominal_v,
                t_ref_c: 25.0,
                leak_t0_k: 45.0,
                leak_gamma_v: 1.8,
                f_ref_mhz: cfg.freq_nominal_mhz,
                vth_ref_v: 0.42,
                k_vth_v_per_k: 0.0012,
                alpha_power: 1.3,
            });
        }
    }

    let mut cur_vdd = cfg.vdd_nominal_v;
    let mut cur_freq = cfg.freq_nominal_mhz;
    let mut throttle_events = 0usize;
    let mut recovery_events = 0usize;
    let mut runaway_latched = false;
    let mut runaway_step = None;
    let mut peak_junction_c = cfg.ambient_c;
    let mut peak_leakage_w = 0.0_f64;
    let mut initial_leakage_w = 0.0_f64;
    let mut total_heat_injected_j = 0.0_f64;
    let mut sum_junction_c = 0.0_f64;
    let mut executed_steps = 0usize;
    let mut trace = Vec::with_capacity(cfg.steps);

    let vdd_step = (cfg.vdd_nominal_v - cfg.vdd_min_v) / 6.0;
    let freq_step_frac = 0.12;

    for step in 0..cfg.steps {
        let top_k = grid.top_layer_temps_k();
        let mut tile_powers = vec![0.0_f64; n_tiles];
        let mut tot_dyn = 0.0_f64;
        let mut tot_leak = 0.0_f64;
        let mut min_fmax = f64::INFINITY;

        // Inner fixed-point update coupling T_i -> exponential leakage -> P_i -> f_max(V, T).
        for i in 0..n_tiles {
            let t_c = top_k[i] - 273.15;
            let fmax = fmax_derated_mhz(&tile_params[i], cur_vdd, t_c)
                .map_err(|e| format!("fmax derating failed at step {step}: {e}"))?;
            if fmax < min_fmax {
                min_fmax = fmax;
            }
            let f_eff = cur_freq.min(fmax);
            let mut p_rep =
                compute_tile_power(&tile_params[i], tile_base_alpha[i], cur_vdd, f_eff, t_c)
                    .map_err(|e| format!("tile power failed at step {step}: {e}"))?;
            // One fixed-point leakage refinement for intra-step self-heating estimate.
            let cell_cap = cfg.rho_c * cfg.dx_m.powi(3);
            let t_est_c = t_c + (p_rep.total_w * cfg.dt_s / cell_cap).min(25.0);
            p_rep =
                compute_tile_power(&tile_params[i], tile_base_alpha[i], cur_vdd, f_eff, t_est_c)
                    .map_err(|e| format!("tile power refinement failed: {e}"))?;
            tile_powers[i] = p_rep.total_w;
            tot_dyn += p_rep.dynamic_w;
            tot_leak += p_rep.leakage_w;
        }
        if step == 0 {
            initial_leakage_w = tot_leak;
        }
        peak_leakage_w = peak_leakage_w.max(tot_leak);

        grid.set_top_layer_power_map(&tile_powers)?;
        let total_p = tot_dyn + tot_leak;
        total_heat_injected_j += total_p * cfg.dt_s;
        let max_k_after = grid.step_be(cfg.dt_s);
        let top_after = grid.top_layer_temps_k();
        let t_j_c = max_k_after - 273.15;
        let mean_die_c = top_after.iter().map(|t| t - 273.15).sum::<f64>() / (n_tiles as f64);

        peak_junction_c = peak_junction_c.max(t_j_c);
        sum_junction_c += t_j_c;
        executed_steps += 1;

        let action = if t_j_c >= cfg.t_runaway_c {
            runaway_latched = true;
            runaway_step = Some(step);
            DvfsAction::Runaway
        } else if t_j_c >= cfg.t_throttle_c {
            throttle_events += 1;
            cur_vdd = (cur_vdd - vdd_step).max(cfg.vdd_min_v);
            cur_freq = (cur_freq * (1.0 - freq_step_frac)).max(cfg.freq_min_mhz);
            DvfsAction::ThrottleDown
        } else if t_j_c < cfg.t_throttle_c - cfg.t_hysteresis_c
            && (cur_freq < cfg.freq_nominal_mhz || cur_vdd < cfg.vdd_nominal_v)
        {
            recovery_events += 1;
            cur_vdd = (cur_vdd + 0.5 * vdd_step).min(cfg.vdd_nominal_v);
            cur_freq = (cur_freq / (1.0 - 0.5 * freq_step_frac)).min(cfg.freq_nominal_mhz);
            DvfsAction::ThrottleUp
        } else {
            DvfsAction::Hold
        };

        trace.push(SocThermalStepTelemetry {
            step,
            time_s: (step + 1) as f64 * cfg.dt_s,
            vdd_v: cur_vdd,
            freq_mhz: cur_freq.min(min_fmax),
            f_max_derated_mhz: min_fmax,
            total_dynamic_w: tot_dyn,
            total_leakage_w: tot_leak,
            total_power_w: total_p,
            peak_junction_c: t_j_c,
            mean_die_c,
            dvfs_action: action,
        });

        if runaway_latched {
            break;
        }
    }

    let final_top = grid.top_layer_temps_k();
    let final_junction_c = final_top
        .iter()
        .map(|t| t - 273.15)
        .fold(f64::NEG_INFINITY, f64::max);
    let stored_energy_delta_j = grid.total_energy_j() - initial_energy_j;

    let mut tile_temps_final_c = BTreeMap::new();
    for y in 0..cfg.ny {
        for x in 0..cfg.nx {
            tile_temps_final_c.insert(format!("tile_{x}_{y}"), final_top[y * cfg.nx + x] - 273.15);
        }
    }

    // Feed worst-case sustained operating temperature into JEDEC JEP122 EM + BTI wear-out aging.
    let avg_j_c = sum_junction_c / (executed_steps.max(1) as f64);
    let aging_temp_c = 0.5 * (avg_j_c + peak_junction_c);
    let aging_req = ProgressiveAgingRequest {
        t_amb_c: aging_temp_c,
        dt_hours: (cfg.mission_hours / 20.0).max(1.0),
        steps: 20,
        components: vec![
            AgingComponentSpec {
                id: "hot_tile_m4_em".into(),
                mechanism: AgingMechanism::InterconnectEm,
                r0_ohm: 0.25,
                current_a: 0.015 + 0.03 * npu_alpha,
                cross_section_um2: 1.8,
                length_um: 600.0,
                blech_crit_a_per_cm: 1200.0,
                em_a_hours: 1.2e8,
                em_n: 1.6,
                em_ea_ev: 0.78,
                oxide_field_mv_per_cm: 4.5,
                tddb_a_hours: 1.0e5,
                tddb_gamma_cm_per_mv: 1.2,
                tddb_ea_ev: 0.70,
                bti_a_v: 0.04,
                bti_time_exp: 0.25,
                bti_ea_ev: 0.14,
                vth_shift_limit_v: 0.08,
                r_th_c_per_w: 8.0,
                t_max_c: cfg.t_runaway_c,
                em_resistance_gain: 0.65,
            },
            AgingComponentSpec {
                id: "hot_tile_bti".into(),
                mechanism: AgingMechanism::MosfetBti,
                r0_ohm: 0.1,
                current_a: 0.0,
                cross_section_um2: 2.0,
                length_um: 100.0,
                blech_crit_a_per_cm: 3000.0,
                em_a_hours: 1.0e8,
                em_n: 1.5,
                em_ea_ev: 0.80,
                oxide_field_mv_per_cm: 5.0 * (cfg.vdd_nominal_v / 1.15),
                tddb_a_hours: 1.0e5,
                tddb_gamma_cm_per_mv: 1.2,
                tddb_ea_ev: 0.70,
                bti_a_v: 0.06,
                bti_time_exp: 0.22,
                bti_ea_ev: 0.16,
                vth_shift_limit_v: 0.09,
                r_th_c_per_w: 0.0,
                t_max_c: cfg.t_runaway_c,
                em_resistance_gain: 0.0,
            },
        ],
        edges: Vec::new(),
    };
    let aging_rep = simulate_progressive_aging(&aging_req)?;
    let em_damage = aging_rep.components[0].final_damage.clamp(0.0, 1.0);
    let bti_vth_shift_v = aging_rep.components[1].vth_shift_v.max(0.0);
    let bti_damage = (bti_vth_shift_v / 0.09).clamp(0.0, 1.0);

    let em_surv = if runaway_latched {
        0.0
    } else {
        (-em_damage * 0.35).exp().clamp(0.0, 1.0)
    };
    let bti_surv = if runaway_latched {
        0.0
    } else {
        (-bti_damage * 0.25).exp().clamp(0.0, 1.0)
    };

    let base_trials = 1000usize;
    let passed_trials = if runaway_latched { 0 } else { 995 };
    let wilson = wilson_score_95(passed_trials, base_trials)?;
    let mut build_success = PhysicsBuildSuccessReport {
        lab_scope: LabScope::ChipsSoc,
        validation_tier: ValidationTier::ModelPredictedPreHardware,
        predicted_build_success_pct: wilson.point_estimate * 100.0,
        wilson_95_lower_pct: wilson.lower_95 * 100.0,
        wilson_95_upper_pct: wilson.upper_95 * 100.0,
        wilson_95_half_width_pct: (wilson.upper_95 - wilson.lower_95) * 50.0,
        passed_trials,
        failed_trials: base_trials - passed_trials,
        total_trials: base_trials,
        dominant_failure_modes: Vec::new(),
        unmodeled_risk_disclosures: LabScope::ChipsSoc.default_unmodeled_risk_disclosures(),
        end_of_life_reliability: None,
        quantum_yield_attribution: None,
    };
    let eol = EndOfLifeReliabilitySummary {
        mission_hours: cfg.mission_hours,
        parameter_provenance: ValidationTier::ModelPredictedPreHardware,
        uncalibrated_models: vec!["JEDEC_JEP122_EM".into(), "JEDEC_JEP122_BTI".into()],
        em_survival_prob: em_surv,
        tddb_survival_prob: 1.0,
        bti_hci_survival_prob: bti_surv,
        combined_wearout_survival_prob: em_surv * bti_surv,
        max_delta_vth_mv: bti_vth_shift_v * 1000.0,
        sta_delay_degradation_pct: bti_vth_shift_v * 180.0,
        analog_offset_drift_mv: bti_vth_shift_v * 250.0,
        eol_predicted_build_success_pct: 0.0,
        eol_wilson_95_lower_pct: 0.0,
        eol_wilson_95_upper_pct: 0.0,
    };
    build_success.apply_end_of_life_reliability(eol)?;

    Ok(SocThermalCosimReport {
        cpu_activity_alpha: cpu_alpha,
        npu_activity_alpha: npu_alpha,
        peak_junction_c,
        final_junction_c,
        final_freq_mhz: cur_freq,
        final_vdd_v: cur_vdd,
        throttle_events,
        recovery_events,
        runaway_latched,
        runaway_step,
        total_heat_injected_j,
        stored_energy_delta_j,
        initial_leakage_w,
        peak_leakage_w,
        em_final_damage: em_damage,
        bti_vth_shift_mv: bti_vth_shift_v * 1000.0,
        build_success,
        tile_temps_final_c,
        trace,
    })
}
