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
