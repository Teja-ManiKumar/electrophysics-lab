//! v8.0 Phase 6 — Coupled Electro-Thermal-Mechanical Transient Co-Simulation & Signoff Engine.
//!
//! Couples electrical driver/trace Joule losses (`R_drv(T_pcb)`), DC motor electro-mechanics
//! (`ep-mech::step_dc_motor_midpoint`), temperature-dependent copper winding resistance
//! (`R_coil(T_coil)`), and an unconditionally stable 2-body implicit Backward-Euler thermal
//! network with dynamic rotor-speed forced-convection cooling (`G_amb(omega)`).

use ep_mech::{step_dc_motor_midpoint, DcMotorParams, MechanicalState};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiphysicsConfig {
    pub motor: DcMotorParams,
    /// DC rail voltage feeding the driver stage (V).
    pub v_supply_v: f64,
    /// PWM duty cycle in `[0.0, 1.0]`.
    pub pwm_duty: f64,
    /// Driver MOSFET Rds(on) + PCB trace resistance at 25 C (Ohm).
    pub r_driver_25c_ohm: f64,
    /// External mechanical shaft load torque (N*m).
    pub tau_ext_nm: f64,
    /// If true, rotor is mechanically stalled (`omega = 0`, zero forced airflow).
    pub rotor_locked: bool,
    /// Ambient temperature (C).
    pub t_amb_c: f64,
    /// Still-air coil-to-ambient thermal resistance (C/W).
    pub r_th_coil_amb_c_per_w: f64,
    /// Still-air PCB/driver-to-ambient thermal resistance (C/W).
    pub r_th_pcb_amb_c_per_w: f64,
    /// Thermal coupling conductance between motor housing and PCB (W/C).
    pub g_th_couple_w_per_c: f64,
    /// Motor coil thermal capacitance (J/C).
    pub c_th_coil_j_per_c: f64,
    /// Driver/PCB local thermal capacitance (J/C).
    pub c_th_pcb_j_per_c: f64,
    /// Forced-convection cooling gain per rad/s of rotor angular velocity.
    pub airflow_gain_s_per_rad: f64,
    /// Transient timestep (s) and step count.
    pub dt_s: f64,
    pub steps: usize,
    /// Signoff limits: FR-4 Tg (C), Class-F coil (C), Si driver junction (C), max current (A).
    pub max_pcb_temp_c: f64,
    pub max_coil_temp_c: f64,
    pub max_current_a: f64,
}

impl MultiphysicsConfig {
    pub fn brushed_fan_12v_nominal() -> Self {
        Self {
            motor: DcMotorParams::brushed_12v_fan(),
            v_supply_v: 12.0,
            pwm_duty: 1.0,
            r_driver_25c_ohm: 0.35,
            tau_ext_nm: 0.0,
            rotor_locked: false,
            t_amb_c: 25.0,
            r_th_coil_amb_c_per_w: 18.0,
            r_th_pcb_amb_c_per_w: 35.0,
            g_th_couple_w_per_c: 0.015,
            c_th_coil_j_per_c: 2.5,
            c_th_pcb_j_per_c: 1.2,
            airflow_gain_s_per_rad: 0.008,
            dt_s: 1.0e-3,
            steps: 1500,
            max_pcb_temp_c: 130.0,  // FR-4 Tg limit
            max_coil_temp_c: 155.0, // Class-F winding insulation
            max_current_a: 3.5,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        self.motor.validate()?;
        if !self.v_supply_v.is_finite() || self.v_supply_v < 0.0 {
            return Err("v_supply_v must be finite and >= 0".into());
        }
        if !(0.0..=1.0).contains(&self.pwm_duty) {
            return Err("pwm_duty must lie in [0.0, 1.0]".into());
        }
        if !self.dt_s.is_finite() || self.dt_s <= 0.0 || self.steps == 0 || self.steps > 200_000 {
            return Err("invalid dt_s or steps budget".into());
        }
        if self.c_th_coil_j_per_c <= 0.0 || self.c_th_pcb_j_per_c <= 0.0 {
            return Err("thermal capacitances must be > 0".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiphysicsSample {
    pub time_s: f64,
    pub current_a: f64,
    pub rpm: f64,
    pub coil_temp_c: f64,
    pub pcb_temp_c: f64,
    pub power_coil_w: f64,
    pub power_pcb_w: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiphysicsSignoffReport {
    pub signoff_pass: bool,
    pub failure_codes: Vec<String>,
    pub final_time_s: f64,
    pub final_rpm: f64,
    pub peak_current_a: f64,
    pub peak_coil_temp_c: f64,
    pub peak_pcb_temp_c: f64,
    pub final_coil_temp_c: f64,
    pub final_pcb_temp_c: f64,
    pub final_r_coil_ohm: f64,
    pub final_r_driver_ohm: f64,
    pub energy_relative_error: f64,
    pub samples: Vec<MultiphysicsSample>,
    pub signoff_sha256: String,
}

/// Run a coupled electro-thermal-mechanical transient co-simulation and produce a
/// SHA-256 sealed multi-physics signoff report.
pub fn run_coupled_multiphysics(
    cfg: &MultiphysicsConfig,
) -> Result<MultiphysicsSignoffReport, String> {
    cfg.validate()?;

    let mut mech = MechanicalState::at_rest(cfg.t_amb_c);
    let mut t_coil = cfg.t_amb_c;
    let mut t_pcb = cfg.t_amb_c;

    let mut peak_i = 0.0_f64;
    let mut peak_coil = t_coil;
    let mut peak_pcb = t_pcb;

    let stride = (cfg.steps / 50).max(1);
    let mut samples = Vec::with_capacity(52);
    let mut hasher = Sha256::new();

    let v_eff = cfg.v_supply_v * cfg.pwm_duty;

    for step in 0..cfg.steps {
        // 1. Electrical driver resistance with copper/silicon positive TCR
        let r_drv = cfg.r_driver_25c_ohm * (1.0 + 0.00393 * (t_pcb - 25.0)).max(0.2);
        let v_motor = (v_eff - mech.current_a * r_drv).max(0.0);

        // 2. Advance electro-mechanical state with current coupled coil temperature
        mech.coil_temp_c = t_coil;
        let i_prev = mech.current_a;
        step_dc_motor_midpoint(
            &cfg.motor,
            &mut mech,
            v_motor,
            cfg.tau_ext_nm,
            cfg.dt_s,
            cfg.rotor_locked,
        )?;
        let i_mid = 0.5 * (i_prev + mech.current_a);

        // 3. Coupled Joule dissipation into 2-body Backward-Euler thermal solver
        let r_coil = cfg.motor.resistance_at(t_coil);
        let p_coil = i_mid * i_mid * r_coil;
        let p_pcb = i_mid * i_mid * r_drv;

        // Rotor-driven forced convection scales ambient conductance with |omega|
        let airflow_mult = if cfg.rotor_locked {
            1.0
        } else {
            1.0 + cfg.airflow_gain_s_per_rad * mech.omega_rad_s.abs()
        };
        let g_coil_amb = airflow_mult / cfg.r_th_coil_amb_c_per_w.max(0.1);
        let g_pcb_amb = (1.0 + 0.4 * (airflow_mult - 1.0)) / cfg.r_th_pcb_amb_c_per_w.max(0.1);
        let g12 = cfg.g_th_couple_w_per_c.max(0.0);

        // Solve 2x2 strictly diagonally dominant Backward-Euler linear system
        let a11 = (cfg.c_th_coil_j_per_c / cfg.dt_s) + g_coil_amb + g12;
        let a22 = (cfg.c_th_pcb_j_per_c / cfg.dt_s) + g_pcb_amb + g12;
        let a12 = -g12;
        let b1 = (cfg.c_th_coil_j_per_c / cfg.dt_s) * (t_coil - cfg.t_amb_c) + p_coil;
        let b2 = (cfg.c_th_pcb_j_per_c / cfg.dt_s) * (t_pcb - cfg.t_amb_c) + p_pcb;

        let det = a11 * a22 - a12 * a12;
        let d_coil = (a22 * b1 - a12 * b2) / det;
        let d_pcb = (-a12 * b1 + a11 * b2) / det;
        t_coil = cfg.t_amb_c + d_coil;
        t_pcb = cfg.t_amb_c + d_pcb;
        mech.coil_temp_c = t_coil;

        peak_i = peak_i.max(mech.current_a.abs());
        peak_coil = peak_coil.max(t_coil);
        peak_pcb = peak_pcb.max(t_pcb);

        if step % stride == 0 || step + 1 == cfg.steps {
            let s = MultiphysicsSample {
                time_s: mech.time_s,
                current_a: mech.current_a,
                rpm: mech.rpm(),
                coil_temp_c: t_coil,
                pcb_temp_c: t_pcb,
                power_coil_w: p_coil,
                power_pcb_w: p_pcb,
            };
            hasher.update(
                format!(
                    "{:.6},{:.6},{:.4},{:.4},{:.4}\n",
                    s.time_s, s.current_a, s.rpm, s.coil_temp_c, s.pcb_temp_c
                )
                .as_bytes(),
            );
            samples.push(s);
        }
    }

    let mut failure_codes = Vec::new();
    if cfg.rotor_locked && peak_i > 0.5 {
        failure_codes.push("LOCKED_ROTOR_STALL".into());
    }
    if peak_coil >= cfg.max_coil_temp_c {
        failure_codes.push("COIL_INSULATION_OVERTEMP".into());
    }
    if peak_pcb >= cfg.max_pcb_temp_c {
        failure_codes.push("PCB_FR4_TG_EXCEEDED".into());
    }
    if peak_i > cfg.max_current_a {
        failure_codes.push("DRIVER_OVERCURRENT_SOA".into());
    }

    let accounted = mech.total_accounted_energy_j(&cfg.motor);
    let energy_relative_error = if mech.energy_in_j.abs() > 1e-9 {
        ((mech.energy_in_j - accounted) / mech.energy_in_j).abs()
    } else {
        0.0
    };

    let digest = hasher.finalize();
    let mut signoff_sha256 = String::with_capacity(64);
    for b in digest {
        let _ = write!(signoff_sha256, "{b:02x}");
    }

    Ok(MultiphysicsSignoffReport {
        signoff_pass: failure_codes.is_empty(),
        failure_codes,
        final_time_s: mech.time_s,
        final_rpm: mech.rpm(),
        peak_current_a: peak_i,
        peak_coil_temp_c: peak_coil,
        peak_pcb_temp_c: peak_pcb,
        final_coil_temp_c: t_coil,
        final_pcb_temp_c: t_pcb,
        final_r_coil_ohm: cfg.motor.resistance_at(t_coil),
        final_r_driver_ohm: cfg.r_driver_25c_ohm * (1.0 + 0.00393 * (t_pcb - 25.0)).max(0.2),
        energy_relative_error,
        samples,
        signoff_sha256,
    })
}
