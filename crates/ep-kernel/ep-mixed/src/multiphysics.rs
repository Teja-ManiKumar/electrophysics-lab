//! Coupled Electro-Thermal Driver & PCB Load Transient Co-Simulation Engine.
//!
//! Couples driver MOSFET `Rds(on)(T_pcb)` and copper load trace/coil resistance
//! `R_load(T_load)` with an unconditionally stable 2-body implicit Backward-Euler
//! thermal network and fail-closed FR-4 / copper / current signoff limits.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

const ALPHA_CU_PER_C: f64 = 0.00393;
const T_REF_C: f64 = 25.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiphysicsConfig {
    /// DC rail voltage feeding the driver stage (V).
    pub v_supply_v: f64,
    /// PWM duty cycle in `[0.0, 1.0]`.
    pub pwm_duty: f64,
    /// Driver MOSFET Rds(on) + PCB trace resistance at 25 C (Ohm).
    pub r_driver_25c_ohm: f64,
    /// Nominal copper load resistance at 25 C (Ohm).
    pub r_load_25c_ohm: f64,
    /// Ambient temperature (C).
    pub t_amb_c: f64,
    /// Load-to-ambient thermal resistance (C/W).
    pub r_th_load_amb_c_per_w: f64,
    /// PCB/driver-to-ambient thermal resistance (C/W).
    pub r_th_pcb_amb_c_per_w: f64,
    /// Thermal coupling conductance between load and PCB (W/C).
    pub g_th_couple_w_per_c: f64,
    /// Load thermal capacitance (J/C).
    pub c_th_load_j_per_c: f64,
    /// Driver/PCB local thermal capacitance (J/C).
    pub c_th_pcb_j_per_c: f64,
    /// Transient timestep (s) and step count.
    pub dt_s: f64,
    pub steps: usize,
    /// Signoff limits: FR-4 Tg (C), load insulation (C), max current (A).
    pub max_pcb_temp_c: f64,
    pub max_load_temp_c: f64,
    pub max_current_a: f64,
}

impl MultiphysicsConfig {
    pub fn driver_pcb_12v_nominal() -> Self {
        Self {
            v_supply_v: 12.0,
            pwm_duty: 0.75,
            r_driver_25c_ohm: 0.35,
            r_load_25c_ohm: 8.0,
            t_amb_c: 25.0,
            r_th_load_amb_c_per_w: 12.0,
            r_th_pcb_amb_c_per_w: 35.0,
            g_th_couple_w_per_c: 0.015,
            c_th_load_j_per_c: 2.5,
            c_th_pcb_j_per_c: 1.2,
            dt_s: 1.0e-3,
            steps: 1500,
            max_pcb_temp_c: 130.0,
            max_load_temp_c: 155.0,
            max_current_a: 3.5,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.v_supply_v.is_finite() || self.v_supply_v < 0.0 {
            return Err("v_supply_v must be finite and >= 0".into());
        }
        if !(0.0..=1.0).contains(&self.pwm_duty) {
            return Err("pwm_duty must lie in [0.0, 1.0]".into());
        }
        if !self.r_driver_25c_ohm.is_finite()
            || self.r_driver_25c_ohm <= 0.0
            || !self.r_load_25c_ohm.is_finite()
            || self.r_load_25c_ohm <= 0.0
        {
            return Err("r_driver_25c_ohm and r_load_25c_ohm must be finite and > 0".into());
        }
        if !self.dt_s.is_finite() || self.dt_s <= 0.0 || self.steps == 0 || self.steps > 200_000 {
            return Err("dt_s must be > 0 and steps in 1..=200000".into());
        }
        if self.c_th_load_j_per_c <= 0.0
            || self.c_th_pcb_j_per_c <= 0.0
            || self.r_th_load_amb_c_per_w <= 0.0
            || self.r_th_pcb_amb_c_per_w <= 0.0
        {
            return Err("thermal resistances and capacitances must be > 0".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiphysicsSample {
    pub time_s: f64,
    pub current_a: f64,
    pub load_temp_c: f64,
    pub pcb_temp_c: f64,
    pub driver_loss_w: f64,
    pub load_loss_w: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiphysicsSignoffReport {
    pub signoff_passed: bool,
    pub failure_codes: Vec<String>,
    pub peak_current_a: f64,
    pub max_load_temp_c: f64,
    pub max_pcb_temp_c: f64,
    pub total_electrical_energy_j: f64,
    pub trace_sha256: String,
    pub samples: Vec<MultiphysicsSample>,
}

/// Runs a coupled 2-body electro-thermal driver + copper load transient.
pub fn run_coupled_multiphysics(
    cfg: &MultiphysicsConfig,
) -> Result<MultiphysicsSignoffReport, String> {
    cfg.validate()?;

    let mut t_load = cfg.t_amb_c;
    let mut t_pcb = cfg.t_amb_c;
    let mut peak_i = 0.0_f64;
    let mut max_t_load = t_load;
    let mut max_t_pcb = t_pcb;
    let mut energy_in_j = 0.0_f64;

    let stride = (cfg.steps / 100).max(1);
    let mut samples = Vec::with_capacity(102);
    let mut hasher = Sha256::new();
    let v_eff = cfg.v_supply_v * cfg.pwm_duty;
    let g_load_amb = 1.0 / cfg.r_th_load_amb_c_per_w;
    let g_pcb_amb = 1.0 / cfg.r_th_pcb_amb_c_per_w;
    let g_c = cfg.g_th_couple_w_per_c.max(0.0);

    for step in 1..=cfg.steps {
        let r_drv = cfg.r_driver_25c_ohm * (1.0 + ALPHA_CU_PER_C * (t_pcb - T_REF_C)).max(0.2);
        let r_load = cfg.r_load_25c_ohm * (1.0 + ALPHA_CU_PER_C * (t_load - T_REF_C)).max(0.2);
        let current_a = v_eff / (r_drv + r_load);
        let p_drv = current_a * current_a * r_drv;
        let p_load = current_a * current_a * r_load;
        energy_in_j += (p_drv + p_load) * cfg.dt_s;

        // Implicit 2x2 Backward-Euler thermal step: (C/dt + G) T_next = (C/dt) T + G_amb T_amb + P
        let a11 = cfg.c_th_load_j_per_c / cfg.dt_s + g_load_amb + g_c;
        let a12 = -g_c;
        let a21 = -g_c;
        let a22 = cfg.c_th_pcb_j_per_c / cfg.dt_s + g_pcb_amb + g_c;
        let b1 = (cfg.c_th_load_j_per_c / cfg.dt_s) * t_load + g_load_amb * cfg.t_amb_c + p_load;
        let b2 = (cfg.c_th_pcb_j_per_c / cfg.dt_s) * t_pcb + g_pcb_amb * cfg.t_amb_c + p_drv;
        let det = a11 * a22 - a12 * a21;
        t_load = (b1 * a22 - a12 * b2) / det;
        t_pcb = (a11 * b2 - b1 * a21) / det;

        peak_i = peak_i.max(current_a.abs());
        max_t_load = max_t_load.max(t_load);
        max_t_pcb = max_t_pcb.max(t_pcb);

        if step % stride == 0 || step == cfg.steps {
            let time_s = (step as f64) * cfg.dt_s;
            let mut row = String::new();
            let _ = writeln!(row, "{time_s:.6},{current_a:.6},{t_load:.4},{t_pcb:.4}");
            hasher.update(row.as_bytes());
            samples.push(MultiphysicsSample {
                time_s,
                current_a,
                load_temp_c: t_load,
                pcb_temp_c: t_pcb,
                driver_loss_w: p_drv,
                load_loss_w: p_load,
            });
        }
    }

    let mut failure_codes = Vec::new();
    if max_t_pcb > cfg.max_pcb_temp_c {
        failure_codes.push("MP_PCB_OVERTEMP".to_string());
    }
    if max_t_load > cfg.max_load_temp_c {
        failure_codes.push("MP_LOAD_OVERTEMP".to_string());
    }
    if peak_i > cfg.max_current_a {
        failure_codes.push("MP_OVERCURRENT".to_string());
    }

    let digest = hasher.finalize();
    let mut trace_sha256 = String::with_capacity(64);
    for b in digest {
        let _ = write!(trace_sha256, "{b:02x}");
    }

    Ok(MultiphysicsSignoffReport {
        signoff_passed: failure_codes.is_empty(),
        failure_codes,
        peak_current_a: peak_i,
        max_load_temp_c: max_t_load,
        max_pcb_temp_c: max_t_pcb,
        total_electrical_energy_j: energy_in_j,
        trace_sha256,
        samples,
    })
}
