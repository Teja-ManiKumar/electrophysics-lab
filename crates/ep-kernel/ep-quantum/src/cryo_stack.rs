//! Phase 2A — Cryogenic Quantum Control Hardware Stack.
//!
//! Models cascaded dilution-refrigerator microwave drive lines (300 K -> 50 K -> 4 K ->
//! 100 mK -> 15 mK), Bose-Einstein thermal photon propagation, stage heat-load quench
//! limits, IQ mixer gain/phase imbalance, and dispersive readout Purcell/dephasing physics.

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub const PLANCK_H_JS: f64 = 6.626_070_15e-34;
pub const BOLTZMANN_KB_JK: f64 = 1.380_649e-23;

/// Exact Bose-Einstein thermal photon occupancy n_th(f, T) = [exp(h*f / (k_B*T)) - 1]^(-1).
pub fn bose_einstein_photons(freq_hz: f64, temp_k: f64) -> f64 {
    if !freq_hz.is_finite() || freq_hz <= 0.0 || !temp_k.is_finite() || temp_k <= 0.0 {
        return 0.0;
    }
    let x: f64 = (PLANCK_H_JS * freq_hz) / (BOLTZMANN_KB_JK * temp_k);
    if x > 700.0 {
        0.0
    } else if x < 1e-6 {
        (1.0 / x) - 0.5
    } else {
        1.0 / x.exp_m1()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CryoStageConfig {
    pub name: String,
    pub temp_k: f64,
    pub attenuation_db: f64,
    /// Stage cooling capacity ceiling (W). Exceeding this triggers a fail-closed thermal quench.
    pub cooling_capacity_w: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CryoStageTelemetry {
    pub name: String,
    pub temp_k: f64,
    pub attenuation_db: f64,
    pub n_photons_out: f64,
    pub rf_dissipated_w: f64,
    pub total_stage_load_w: f64,
    pub cooling_capacity_w: f64,
    pub quenched: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CryoDriveLineConfig {
    pub qubit_freq_hz: f64,
    pub room_temp_k: f64,
    /// Input RF power per drive line at room-temperature flange (dBm).
    pub input_power_dbm: f64,
    /// Number of active identical microwave drive lines sharing the cryostat stages.
    pub active_lines: usize,
    pub stages: Vec<CryoStageConfig>,
}

impl CryoDriveLineConfig {
    /// Standard 60 dB superconducting transmon drive line (Krinner et al., 2019).
    pub fn standard_60db_transmon() -> Self {
        Self {
            qubit_freq_hz: 5.0e9,
            room_temp_k: 300.0,
            input_power_dbm: -10.0,
            active_lines: 1,
            stages: vec![
                CryoStageConfig {
                    name: "50K".to_string(),
                    temp_k: 50.0,
                    attenuation_db: 0.0,
                    cooling_capacity_w: 40.0,
                },
                CryoStageConfig {
                    name: "4K".to_string(),
                    temp_k: 4.0,
                    attenuation_db: 20.0,
                    cooling_capacity_w: 1.5,
                },
                CryoStageConfig {
                    name: "100mK".to_string(),
                    temp_k: 0.100,
                    attenuation_db: 20.0,
                    cooling_capacity_w: 2.0e-4,
                },
                CryoStageConfig {
                    name: "15mK".to_string(),
                    temp_k: 0.015,
                    attenuation_db: 20.0,
                    cooling_capacity_w: 12.0e-3, // matches ep-thermal vault 12 mW MXC cap
                },
            ],
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.qubit_freq_hz.is_finite() || self.qubit_freq_hz <= 0.0 {
            return Err("qubit_freq_hz must be finite and > 0".to_string());
        }
        if !self.room_temp_k.is_finite() || self.room_temp_k <= 0.0 {
            return Err("room_temp_k must be finite and > 0".to_string());
        }
        if self.active_lines == 0 || self.stages.is_empty() {
            return Err("cryo drive line requires active_lines >= 1 and >= 1 stage".to_string());
        }
        for s in &self.stages {
            if !s.temp_k.is_finite()
                || s.temp_k <= 0.0
                || !s.attenuation_db.is_finite()
                || s.attenuation_db < 0.0
                || !s.cooling_capacity_w.is_finite()
                || s.cooling_capacity_w <= 0.0
            {
                return Err(format!("invalid cryogenic stage parameters for {}", s.name));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CryoDriveLineReport {
    pub n_photons_300k: f64,
    pub n_photons_mxc: f64,
    pub total_attenuation_db: f64,
    pub power_at_mxc_w: f64,
    pub quench_triggered: bool,
    pub quench_stage: Option<String>,
    pub stages: Vec<CryoStageTelemetry>,
}

/// Propagate room-temperature thermal noise and RF drive power down all cryogenic stages.
pub fn analyze_cryo_drive_line(cfg: &CryoDriveLineConfig) -> Result<CryoDriveLineReport, String> {
    cfg.validate()?;
    let n_300k = bose_einstein_photons(cfg.qubit_freq_hz, cfg.room_temp_k);
    let mut n_curr = n_300k;
    let mut p_line_w: f64 = 1e-3 * 10.0_f64.powf(cfg.input_power_dbm / 10.0);
    let mut total_att_db = 0.0;
    let mut quench_triggered = false;
    let mut quench_stage: Option<String> = None;
    let mut stages_out = Vec::with_capacity(cfg.stages.len());

    for s in &cfg.stages {
        let a_lin: f64 = 10.0_f64.powf(s.attenuation_db / 10.0);
        let n_stage_th = bose_einstein_photons(cfg.qubit_freq_hz, s.temp_k);
        let n_next = (n_curr / a_lin) + (1.0 - 1.0 / a_lin) * n_stage_th;

        let p_diss_single = p_line_w * (1.0 - 1.0 / a_lin);
        let p_next_single = p_line_w / a_lin;
        let total_load_w = p_diss_single * (cfg.active_lines as f64);
        let quenched = total_load_w > s.cooling_capacity_w;
        if quenched && !quench_triggered {
            quench_triggered = true;
            quench_stage = Some(s.name.clone());
        }

        stages_out.push(CryoStageTelemetry {
            name: s.name.clone(),
            temp_k: s.temp_k,
            attenuation_db: s.attenuation_db,
            n_photons_out: n_next,
            rf_dissipated_w: p_diss_single,
            total_stage_load_w: total_load_w,
            cooling_capacity_w: s.cooling_capacity_w,
            quenched,
        });

        n_curr = n_next;
        p_line_w = p_next_single;
        total_att_db += s.attenuation_db;
    }

    Ok(CryoDriveLineReport {
        n_photons_300k: n_300k,
        n_photons_mxc: n_curr,
        total_attenuation_db: total_att_db,
        power_at_mxc_w: p_line_w,
        quench_triggered,
        quench_stage,
        stages: stages_out,
    })
}

/// Room-temperature or cryo-CMOS IQ mixer impairment model.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct IqMixerImbalance {
    /// Fractional Q/I amplitude mismatch epsilon (0.0 = ideal).
    pub gain_mismatch: f64,
    /// Quadrature phase skew phi in radians (0.0 = ideal 90 deg).
    pub phase_skew_rad: f64,
    pub dc_offset_i: f64,
    pub dc_offset_q: f64,
}

impl IqMixerImbalance {
    pub fn ideal() -> Self {
        Self {
            gain_mismatch: 0.0,
            phase_skew_rad: 0.0,
            dc_offset_i: 0.0,
            dc_offset_q: 0.0,
        }
    }

    /// Apply hardware IQ mixer distortion to an ideal DRAG baseband `(i, q)` sample.
    pub fn distort_sample(&self, i_in: f64, q_in: f64) -> (f64, f64) {
        let g = 1.0 + self.gain_mismatch;
        let i_out = i_in + self.dc_offset_i;
        let q_out = g * (q_in * self.phase_skew_rad.cos() + i_in * self.phase_skew_rad.sin())
            + self.dc_offset_q;
        (i_out, q_out)
    }

    /// Sideband Image Rejection Ratio (IRR in dB). Higher is cleaner; capped at 140 dB for ideal.
    pub fn image_rejection_db(&self) -> f64 {
        let g = 1.0 + self.gain_mismatch;
        let c = self.phase_skew_rad.cos();
        let num = 1.0 + g * g + 2.0 * g * c;
        let den = (1.0 + g * g - 2.0 * g * c).max(1e-14);
        (10.0 * (num / den).log10()).min(140.0)
    }
}

/// Dispersive resonator readout & Purcell / thermal-photon decoherence parameters.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct DispersiveReadoutParams {
    /// Resonator linewidth kappa / 2pi (Hz).
    pub kappa_hz: f64,
    /// Dispersive shift chi / 2pi (Hz).
    pub chi_hz: f64,
    /// Jaynes-Cummings qubit-resonator coupling g / 2pi (Hz).
    pub coupling_g_hz: f64,
    /// Qubit-resonator detuning Delta / 2pi (Hz).
    pub detuning_delta_hz: f64,
    /// Intrinsic qubit T1 (us) before Purcell limit.
    pub t1_intrinsic_us: f64,
    /// Intrinsic qubit T2 (us) before thermal-photon dephasing.
    pub t2_intrinsic_us: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispersiveDecoherenceReport {
    pub t1_purcell_us: f64,
    pub t1_effective_us: f64,
    pub gamma_phi_thermal_hz: f64,
    pub t2_effective_us: f64,
}

/// Compute Purcell-limited T1 and Clerk-Utami thermal-photon dephasing into effective T2.
pub fn evaluate_dispersive_decoherence(
    p: &DispersiveReadoutParams,
    n_photons_mxc: f64,
) -> Result<DispersiveDecoherenceReport, String> {
    if p.kappa_hz <= 0.0
        || p.detuning_delta_hz.abs() <= 0.0
        || p.t1_intrinsic_us <= 0.0
        || p.t2_intrinsic_us <= 0.0
    {
        return Err("non-physical dispersive readout parameters".to_string());
    }
    let kappa = 2.0 * PI * p.kappa_hz;
    let two_chi = 2.0 * (2.0 * PI * p.chi_hz);
    let g_over_delta = p.coupling_g_hz / p.detuning_delta_hz;

    let gamma_purcell = kappa * g_over_delta * g_over_delta;
    let t1_purcell_us = if gamma_purcell > 0.0 {
        1e6 / gamma_purcell
    } else {
        f64::INFINITY
    };

    let gamma_1_eff = (1e6 / p.t1_intrinsic_us) + gamma_purcell;
    let t1_effective_us = 1e6 / gamma_1_eff;

    // Exact weak-thermal-occupancy dispersive dephasing rate (Clerk & Utami 2007 / Krinner 2019)
    let gamma_phi_thermal =
        (kappa * n_photons_mxc.max(0.0) * two_chi * two_chi) / (kappa * kappa + two_chi * two_chi);
    let gamma_2_int = 1e6 / p.t2_intrinsic_us;
    let gamma_2_eff =
        (gamma_2_int + 0.5 * gamma_purcell + gamma_phi_thermal).max(0.5 * gamma_1_eff);
    let t2_effective_us = 1e6 / gamma_2_eff;

    Ok(DispersiveDecoherenceReport {
        t1_purcell_us,
        t1_effective_us,
        gamma_phi_thermal_hz: gamma_phi_thermal / (2.0 * PI),
        t2_effective_us,
    })
}

// ============================================================================
// TODO V3-032 — Full 6-Stage Coupled Thermal/Photon Cryo Stack &
// Mattis-Bardeen / London Superconducting Kinetic Inductance Engine
// ============================================================================

pub const HBAR_JS: f64 = PLANCK_H_JS / (2.0 * PI);
pub const MU0_H_PER_M: f64 = 4.0e-7 * PI;
/// Weak-coupling BCS zero-temperature energy gap ratio `Delta_0 / (k_B * T_c) = 1.76388`.
pub const BCS_GAP_RATIO: f64 = 1.763_877_212;

/// Coupled 6-stage dilution-refrigerator thermal + coaxial attenuation + Bose-Einstein noise stack.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryoFullStackConfig {
    pub freq_hz: f64,
    /// Room-temperature input RF drive power per drive line (dBm).
    pub input_power_dbm: f64,
    pub n_drive_lines: usize,
    pub n_readout_lines: usize,
    /// Active electrical power dissipated by each 4 K cryogenic HEMT LNA (W).
    pub hemt_power_w_per_line: f64,
    /// Discrete microwave attenuators installed at `[300K, 50K, 4K, 1K, 100mK, 15mK]` (dB).
    pub stage_attenuation_db: [f64; 6],
    /// Distributed coaxial + IR/LPF microwave insertion loss at `[300K, 50K, 4K, 1K, 100mK, 15mK]` (dB).
    pub coax_insertion_loss_db: [f64; 6],
    /// Underlying 6-stage nonlinear thermal cryostat model (coax materials, areas, cooling curves).
    pub thermal_config: ep_thermal::MultiStageCryoConfig,
}

impl CryoFullStackConfig {
    /// Standard 60 dB superconducting transmon drive-line stack on a Bluefors XLD400
    /// (`10 dB @ 4 K + 20 dB @ 100 mK + 30 dB @ 15 mK` discrete attenuators + UT-085 SS304/NbTi
    /// coax insertion loss and MXC Eccosorb filter), achieving `n_th < 1e-3` at 5 GHz / 15 mK.
    pub fn standard_60db_xld400(n_drive_lines: usize, n_readout_lines: usize) -> Self {
        let hemt_w = 4.0e-3; // Low-noise 4 K HEMT (~4 mW per readout chain)
        Self {
            freq_hz: 5.0e9,
            input_power_dbm: -10.0,
            n_drive_lines,
            n_readout_lines,
            hemt_power_w_per_line: hemt_w,
            // 60 dB total discrete attenuation distributed for < 1e-3 photon floor at 5 GHz, 15 mK
            stage_attenuation_db: [0.0, 0.0, 10.0, 0.0, 20.0, 30.0],
            // Realistic UT-085 coax insertion loss (~1.0 dB @ 50K, 1.0 dB @ 4K, 0.5 dB @ 1K, 0.5 dB @ 100mK, 1.0 dB MXC filter)
            coax_insertion_loss_db: [0.0, 1.0, 1.0, 0.5, 0.5, 1.0],
            thermal_config: ep_thermal::MultiStageCryoConfig::standard_xld400(
                n_drive_lines,
                n_readout_lines,
                hemt_w,
            ),
        }
    }
}

/// Per-stage coupled thermal + photon occupation telemetry across the 6-stage cryostat.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryoFullStageTelemetry {
    pub label: String,
    pub equilibrium_temp_k: f64,
    pub discrete_attenuation_db: f64,
    pub coax_loss_db: f64,
    pub n_bose_einstein_stage: f64,
    pub n_photons_out: f64,
    pub rf_dissipated_w: f64,
    pub passive_coax_inflow_w: f64,
    pub total_stage_load_w: f64,
    pub quenched: bool,
}

/// Complete coupled 6-stage thermal balance + microwave photon occupation report.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryoFullStackReport {
    pub thermal_report: ep_thermal::MultiStageCryoReport,
    pub stages: [CryoFullStageTelemetry; 6],
    pub n_photons_300k: f64,
    pub n_photons_mxc: f64,
    pub effective_noise_temp_k: f64,
    pub total_discrete_attenuation_db: f64,
    pub total_insertion_loss_db: f64,
    pub mxc_quenched: bool,
    pub any_stage_quenched: bool,
}

/// Solve coupled 6-stage thermal balance (coax conduction + HEMT + RF attenuator heat) and
/// propagate exact cascaded Bose-Einstein thermal photon occupation down to the 15 mK MXC.
pub fn analyze_full_cryo_stack(cfg: &CryoFullStackConfig) -> Result<CryoFullStackReport, String> {
    if !cfg.freq_hz.is_finite() || cfg.freq_hz <= 0.0 {
        return Err("freq_hz must be finite and > 0".into());
    }
    if !cfg.input_power_dbm.is_finite() {
        return Err("input_power_dbm must be finite".into());
    }
    for i in 0..6 {
        if !cfg.stage_attenuation_db[i].is_finite()
            || cfg.stage_attenuation_db[i] < 0.0
            || !cfg.coax_insertion_loss_db[i].is_finite()
            || cfg.coax_insertion_loss_db[i] < 0.0
        {
            return Err(format!(
                "negative or non-finite attenuation at stage index {i}"
            ));
        }
    }

    // 1. Compute per-stage RF heat dissipated in attenuators + coax across all active drive lines
    let mut p_line_w = 1e-3 * 10.0_f64.powf(cfg.input_power_dbm / 10.0);
    let mut rf_stage_w = [0.0_f64; 6];
    for i in 0..6 {
        let total_att_db = cfg.stage_attenuation_db[i] + cfg.coax_insertion_loss_db[i];
        let a_lin = 10.0_f64.powf(total_att_db / 10.0);
        let p_diss_single = p_line_w * (1.0 - 1.0 / a_lin);
        rf_stage_w[i] = p_diss_single * (cfg.n_drive_lines as f64);
        p_line_w /= a_lin;
    }

    // 2. Inject RF attenuator dissipation into the nonlinear 6-stage thermal balance config
    let mut th_cfg = cfg.thermal_config.clone();
    for i in 0..6 {
        th_cfg.plates[i].active_load_w += rf_stage_w[i];
    }
    let thermal_report = ep_thermal::solve_multistage_cryo_balance(&th_cfg)?;

    // 3. Propagate cascaded Bose-Einstein thermal photon occupation using solved equilibrium T_stage
    let n_300k = bose_einstein_photons(cfg.freq_hz, thermal_report.plates[0].equilibrium_temp_k);
    let mut n_curr = n_300k;
    let mut stages_vec = Vec::with_capacity(6);
    for i in 0..6 {
        let p_rep = &thermal_report.plates[i];
        let t_stage = p_rep.equilibrium_temp_k;
        let n_be_stage = bose_einstein_photons(cfg.freq_hz, t_stage);
        let total_att_db = cfg.stage_attenuation_db[i] + cfg.coax_insertion_loss_db[i];
        let a_lin = 10.0_f64.powf(total_att_db / 10.0);
        let n_next = (n_curr / a_lin) + (1.0 - 1.0 / a_lin) * n_be_stage;
        stages_vec.push(CryoFullStageTelemetry {
            label: p_rep.label.clone(),
            equilibrium_temp_k: t_stage,
            discrete_attenuation_db: cfg.stage_attenuation_db[i],
            coax_loss_db: cfg.coax_insertion_loss_db[i],
            n_bose_einstein_stage: n_be_stage,
            n_photons_out: n_next,
            rf_dissipated_w: rf_stage_w[i],
            passive_coax_inflow_w: p_rep.passive_coax_inflow_w,
            total_stage_load_w: p_rep.total_net_heat_load_w,
            quenched: p_rep.quenched,
        });
        n_curr = n_next;
    }
    let stages: [CryoFullStageTelemetry; 6] = stages_vec
        .try_into()
        .map_err(|_| "internal 6-stage telemetry size mismatch".to_string())?;

    // Effective microwave noise temperature T_eff from Bose-Einstein inversion
    let t_eff = if n_curr > 1e-30 {
        (PLANCK_H_JS * cfg.freq_hz) / (BOLTZMANN_KB_JK * (1.0 + 1.0 / n_curr).ln())
    } else {
        0.0
    };

    Ok(CryoFullStackReport {
        mxc_quenched: thermal_report.mxc_quenched,
        any_stage_quenched: thermal_report.any_stage_quenched,
        thermal_report,
        stages,
        n_photons_300k: n_300k,
        n_photons_mxc: n_curr,
        effective_noise_temp_k: t_eff,
        total_discrete_attenuation_db: cfg.stage_attenuation_db.iter().sum(),
        total_insertion_loss_db: cfg.coax_insertion_loss_db.iter().sum(),
    })
}

/// Superconducting thin-film material parameters for Mattis-Bardeen / London kinetic inductance.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperconductorFilm {
    /// Critical temperature `T_c` (K).
    pub tc_k: f64,
    /// Low-temperature normal-state resistivity `rho_n` just above `T_c` (`Ohm * m`).
    pub rho_n_ohm_m: f64,
    /// Film thickness `d` (m).
    pub thickness_m: f64,
    /// BCS energy gap ratio `Delta_0 / (k_B * T_c)` (weak-coupling BCS = `1.76388`).
    pub bcs_gap_ratio: f64,
}

impl SuperconductorFilm {
    /// Sputtered Niobium (Nb) thin film (`T_c = 9.2 K`, `rho_n = 5.0e-8 Ohm*m`).
    pub fn niobium(thickness_nm: f64) -> Self {
        Self {
            tc_k: 9.2,
            rho_n_ohm_m: 5.0e-8,
            thickness_m: thickness_nm * 1e-9,
            bcs_gap_ratio: BCS_GAP_RATIO,
        }
    }

    /// Evaporated Aluminum (Al) thin film (`T_c = 1.2 K`, `rho_n = 2.5e-8 Ohm*m`).
    pub fn aluminum(thickness_nm: f64) -> Self {
        Self {
            tc_k: 1.2,
            rho_n_ohm_m: 2.5e-8,
            thickness_m: thickness_nm * 1e-9,
            bcs_gap_ratio: BCS_GAP_RATIO,
        }
    }

    /// High-kinetic-inductance Titanium Nitride (TiN) thin film (`T_c = 4.5 K`, `rho_n = 1.0e-6 Ohm*m`).
    pub fn titanium_nitride(thickness_nm: f64) -> Self {
        Self {
            tc_k: 4.5,
            rho_n_ohm_m: 1.0e-6,
            thickness_m: thickness_nm * 1e-9,
            bcs_gap_ratio: BCS_GAP_RATIO,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.tc_k.is_finite() || self.tc_k <= 0.0 {
            return Err("superconductor tc_k must be finite and > 0 K".into());
        }
        if !self.rho_n_ohm_m.is_finite() || self.rho_n_ohm_m <= 0.0 {
            return Err("normal-state resistivity rho_n_ohm_m must be finite and > 0".into());
        }
        if !self.thickness_m.is_finite() || self.thickness_m <= 0.0 {
            return Err("film thickness_m must be finite and > 0".into());
        }
        if !self.bcs_gap_ratio.is_finite() || self.bcs_gap_ratio <= 0.0 {
            return Err("bcs_gap_ratio must be finite and > 0".into());
        }
        Ok(())
    }

    /// Normal-state sheet resistance `R_sq = rho_n / d` (`Ohm / sq`).
    #[must_use]
    pub fn sheet_resistance_ohm_per_sq(&self) -> f64 {
        self.rho_n_ohm_m / self.thickness_m
    }
}

/// Mattis-Bardeen & London kinetic inductance evaluation result for a superconducting thin film.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KineticInductanceResult {
    pub temp_k: f64,
    pub sheet_resistance_ohm_per_sq: f64,
    pub bcs_gap_j: f64,
    /// Dirty-limit Mattis-Bardeen kinetic inductance per square:
    /// `L_k_sq = hbar * R_sq / (pi * Delta(T) * tanh(Delta(T) / (2 * k_B * T)))` (H/sq).
    pub lk_mattis_bardeen_h_per_sq: f64,
    /// Finite-thickness London kinetic inductance per square:
    /// `L_k_London = mu_0 * lambda_eff(T) * coth(d / lambda_eff(T))` (H/sq).
    pub lk_london_finite_h_per_sq: f64,
    /// Effective dirty-limit penetration depth `lambda_eff(T)` (m).
    pub london_penetration_depth_m: f64,
}

/// Compute superconducting kinetic inductance per square via both dirty-limit Mattis-Bardeen
/// and finite-thickness London penetration-depth theory.
///
/// Fails closed if `temp_k >= film.tc_k` (film has transitioned to normal state).
pub fn kinetic_inductance_per_square_h(
    film: &SuperconductorFilm,
    temp_k: f64,
) -> Result<KineticInductanceResult, String> {
    film.validate()?;
    if !temp_k.is_finite() || temp_k <= 0.0 {
        return Err("temperature temp_k must be finite and > 0 K".into());
    }
    if temp_k >= film.tc_k {
        return Err(format!(
            "superconducting state collapsed: T = {temp_k:.4} K >= Tc = {:.4} K",
            film.tc_k
        ));
    }

    let delta_0 = film.bcs_gap_ratio * BOLTZMANN_KB_JK * film.tc_k;
    // Muhlschlegel / Tinkham BCS gap interpolation accurate to < 1% across 0 <= T < Tc
    let delta_t = delta_0 * (1.74 * (film.tc_k / temp_k - 1.0).sqrt()).tanh();
    let r_sq = film.sheet_resistance_ohm_per_sq();
    let arg = (delta_t / (2.0 * BOLTZMANN_KB_JK * temp_k)).min(350.0);
    let tanh_arg = arg.tanh();

    let lk_mb = (HBAR_JS * r_sq) / (PI * delta_t * tanh_arg);
    let lambda_eff =
        ((HBAR_JS * film.rho_n_ohm_m) / (PI * MU0_H_PER_M * delta_t * tanh_arg)).sqrt();
    let x = film.thickness_m / lambda_eff;
    let coth_x = if x > 30.0 { 1.0 } else { 1.0 / x.tanh() };
    let lk_london = MU0_H_PER_M * lambda_eff * coth_x;

    Ok(KineticInductanceResult {
        temp_k,
        sheet_resistance_ohm_per_sq: r_sq,
        bcs_gap_j: delta_t,
        lk_mattis_bardeen_h_per_sq: lk_mb,
        lk_london_finite_h_per_sq: lk_london,
        london_penetration_depth_m: lambda_eff,
    })
}

/// Resonator kinetic inductance fraction `alpha_k = L_k / (L_g + L_k)` and shifted frequency
/// `f_r = f_0 / sqrt(1 + L_k / L_g)` for a CPW resonator of geometric inductance per unit length `lg_h_per_m`
/// and center-conductor width `center_width_m`.
pub fn resonator_kinetic_inductance_shift(
    f0_geometric_hz: f64,
    lg_h_per_m: f64,
    center_width_m: f64,
    lk_h_per_sq: f64,
) -> Result<(f64, f64), String> {
    if !f0_geometric_hz.is_finite()
        || f0_geometric_hz <= 0.0
        || !lg_h_per_m.is_finite()
        || lg_h_per_m <= 0.0
        || !center_width_m.is_finite()
        || center_width_m <= 0.0
        || !lk_h_per_sq.is_finite()
        || lk_h_per_sq < 0.0
    {
        return Err("invalid resonator kinetic inductance parameters".into());
    }
    let lk_per_m = lk_h_per_sq / center_width_m;
    let alpha_k = lk_per_m / (lg_h_per_m + lk_per_m);
    let f_shifted = f0_geometric_hz / (1.0 + lk_per_m / lg_h_per_m).sqrt();
    Ok((alpha_k, f_shifted))
}

/// Phase-insensitive Caves standard quantum noise temperature floor `h * f / (2 * k_B)` (K).
#[must_use]
pub fn rf_link_caves_floor_k(freq_hz: f64) -> f64 {
    if !freq_hz.is_finite() || freq_hz <= 0.0 {
        return 0.0;
    }
    (PLANCK_H_JS * freq_hz) / (2.0 * BOLTZMANN_KB_JK)
}
