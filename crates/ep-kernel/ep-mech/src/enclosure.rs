//! Heatsink & 3D enclosure natural/forced-convection thermal boundary model.

use ep_core::TrialFailureFlag;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeatsinkEnclosure {
    pub label: String,
    pub t_amb_c: f64,
    /// Junction-to-case thermal resistance (C/W).
    pub r_jc_c_per_w: f64,
    /// Thermal interface material (TIM) resistance (C/W).
    pub r_cs_c_per_w: f64,
    /// Natural-convection heatsink-to-ambient resistance at 0 m/s airflow (C/W).
    pub r_sa_still_c_per_w: f64,
    /// Minimum asymptotic R_sa under strong forced airflow (C/W).
    pub r_sa_min_c_per_w: f64,
    /// Airflow velocity sensitivity constant (m/s).
    pub v_char_m_per_s: f64,
}

impl Default for HeatsinkEnclosure {
    fn default() -> Self {
        Self {
            label: "aluminum-fin-enclosure".to_string(),
            t_amb_c: 25.0,
            r_jc_c_per_w: 1.5,
            r_cs_c_per_w: 0.5,
            r_sa_still_c_per_w: 14.0,
            r_sa_min_c_per_w: 2.5,
            v_char_m_per_s: 1.5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnclosureThermalResult {
    pub r_sa_effective_c_per_w: f64,
    pub r_ja_total_c_per_w: f64,
    pub heatsink_temp_c: f64,
    pub junction_temp_c: f64,
    pub vault_flags: Vec<TrialFailureFlag>,
}

impl HeatsinkEnclosure {
    /// Evaluate steady-state heatsink & silicon junction temperature under `power_w` and `airflow_m_per_s`.
    pub fn evaluate_steady_state(
        &self,
        power_w: f64,
        airflow_m_per_s: f64,
    ) -> Result<EnclosureThermalResult, String> {
        if !power_w.is_finite()
            || power_w < 0.0
            || !airflow_m_per_s.is_finite()
            || airflow_m_per_s < 0.0
        {
            return Err("power_w and airflow_m_per_s must be finite and >= 0".to_string());
        }
        let v_norm: f64 = airflow_m_per_s / self.v_char_m_per_s.max(1e-3);
        // Forced convection improves heat transfer ~ sqrt(Re) -> R_sa drops smoothly toward r_sa_min
        let r_sa_eff = self.r_sa_min_c_per_w
            + (self.r_sa_still_c_per_w - self.r_sa_min_c_per_w) / (1.0 + v_norm.sqrt());
        let r_ja = self.r_jc_c_per_w + self.r_cs_c_per_w + r_sa_eff;
        let heatsink_temp_c = self.t_amb_c + power_w * r_sa_eff;
        let junction_temp_c = self.t_amb_c + power_w * r_ja;

        let vault_flags = ep_thermal::evaluate_multidomain_thermal_flags(
            None,
            "none",
            None,
            "none",
            Some(junction_temp_c),
            &self.label,
            None,
            "none",
            "TT",
        )?;

        Ok(EnclosureThermalResult {
            r_sa_effective_c_per_w: r_sa_eff,
            r_ja_total_c_per_w: r_ja,
            heatsink_temp_c,
            junction_temp_c,
            vault_flags,
        })
    }
}
