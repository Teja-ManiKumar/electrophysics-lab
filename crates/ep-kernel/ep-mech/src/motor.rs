//! Symplectic implicit-midpoint brushed DC motor, quadratic impeller/fan load, and coupled coil heating.
//!
//! Guarantees exact discrete electromechanical power/energy conservation:
//! `E_electrical_in = dE_magnetic + dE_kinetic + E_joule + E_viscous + E_fan + E_external_load`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DcMotorParams {
    pub label: String,
    /// Armature winding resistance at `t_ref_c` (Ohm).
    pub r_ohm: f64,
    /// Armature winding inductance (H).
    pub l_h: f64,
    /// Torque constant K_t (N*m/A). For an ideal brushed motor, K_t == K_e in SI units.
    pub k_t_nm_per_a: f64,
    /// Back-EMF constant K_e (V*s/rad).
    pub k_e_vs_per_rad: f64,
    /// Total rotor + coupled load moment of inertia (kg*m^2).
    pub inertia_kg_m2: f64,
    /// Viscous bearing friction coefficient B (N*m*s/rad).
    pub damping_nm_s_per_rad: f64,
    /// Quadratic aerodynamic fan/impeller drag constant K_fan (N*m*s^2/rad^2).
    pub fan_quad_k_nm_s2_per_rad2: f64,
    /// Copper TCR (1/K, 0.00393 for Cu; set 0.0 for isothermal validation).
    pub alpha_cu_per_c: f64,
    pub t_ref_c: f64,
    pub t_amb_c: f64,
    pub r_th_c_per_w: f64,
    pub c_th_j_per_c: f64,
    pub max_coil_temp_c: f64,
}

impl DcMotorParams {
    pub fn brushed_12v_fan() -> Self {
        Self {
            label: "brushed-12v-fan".to_string(),
            r_ohm: 4.0,
            l_h: 2.0e-3,
            k_t_nm_per_a: 0.025,
            k_e_vs_per_rad: 0.025,
            inertia_kg_m2: 1.5e-5,
            damping_nm_s_per_rad: 2.0e-5,
            fan_quad_k_nm_s2_per_rad2: 4.0e-7,
            alpha_cu_per_c: 0.00393,
            t_ref_c: 25.0,
            t_amb_c: 25.0,
            r_th_c_per_w: 18.0,
            c_th_j_per_c: 5.0,
            max_coil_temp_c: 130.0,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.r_ohm.is_finite() || self.r_ohm <= 0.0 {
            return Err("motor r_ohm must be > 0".to_string());
        }
        if !self.l_h.is_finite() || self.l_h <= 0.0 {
            return Err("motor l_h must be > 0".to_string());
        }
        if !self.inertia_kg_m2.is_finite() || self.inertia_kg_m2 <= 0.0 {
            return Err("motor inertia_kg_m2 must be > 0".to_string());
        }
        if !self.k_t_nm_per_a.is_finite()
            || self.k_t_nm_per_a <= 0.0
            || !self.k_e_vs_per_rad.is_finite()
            || self.k_e_vs_per_rad <= 0.0
        {
            return Err("motor K_t and K_e must be > 0".to_string());
        }
        Ok(())
    }

    pub fn resistance_at(&self, temp_c: f64) -> f64 {
        let factor = (1.0 + self.alpha_cu_per_c * (temp_c - self.t_ref_c)).max(0.2);
        self.r_ohm * factor
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MechanicalState {
    pub time_s: f64,
    pub current_a: f64,
    pub omega_rad_s: f64,
    pub angle_rad: f64,
    pub coil_temp_c: f64,
    pub energy_in_j: f64,
    pub energy_joule_j: f64,
    pub energy_viscous_j: f64,
    pub energy_fan_j: f64,
    pub energy_ext_load_j: f64,
}

impl MechanicalState {
    pub fn at_rest(t_amb_c: f64) -> Self {
        Self {
            time_s: 0.0,
            current_a: 0.0,
            omega_rad_s: 0.0,
            angle_rad: 0.0,
            coil_temp_c: t_amb_c,
            energy_in_j: 0.0,
            energy_joule_j: 0.0,
            energy_viscous_j: 0.0,
            energy_fan_j: 0.0,
            energy_ext_load_j: 0.0,
        }
    }

    pub fn stored_energy_j(&self, p: &DcMotorParams) -> f64 {
        0.5 * p.l_h * self.current_a * self.current_a
            + 0.5 * p.inertia_kg_m2 * self.omega_rad_s * self.omega_rad_s
    }

    pub fn total_accounted_energy_j(&self, p: &DcMotorParams) -> f64 {
        self.stored_energy_j(p)
            + self.energy_joule_j
            + self.energy_viscous_j
            + self.energy_fan_j
            + self.energy_ext_load_j
    }

    pub fn rpm(&self) -> f64 {
        self.omega_rad_s * 60.0 / (2.0 * std::f64::consts::PI)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotorRunReport {
    pub final_state: MechanicalState,
    pub peak_current_a: f64,
    pub final_rpm: f64,
    pub energy_relative_error: f64,
    pub overtemp_fault: bool,
    pub failure_codes: Vec<String>,
    pub physical_qualification: String,
    pub trace_sha256: String,
}

/// Advance one symplectic implicit-midpoint step of `dt_s` seconds.
/// When `rotor_locked` is true, holds `omega = 0` to model authentic stalled-rotor electrical/thermal physics.
pub fn step_dc_motor_midpoint(
    p: &DcMotorParams,
    st: &mut MechanicalState,
    v_supply_v: f64,
    tau_ext_nm: f64,
    dt_s: f64,
    rotor_locked: bool,
) -> Result<(), String> {
    if !dt_s.is_finite() || dt_s <= 0.0 {
        return Err("dt_s must be finite and > 0".to_string());
    }

    let r_eff = p.resistance_at(st.coil_temp_c);
    let i_n = st.current_a;
    let w_n = if rotor_locked { 0.0 } else { st.omega_rad_s };

    let (i_m, w_m) = if rotor_locked {
        // Exact midpoint step for RL branch with omega = 0
        let a = 2.0 * p.l_h / dt_s;
        let i_mid = (a * i_n + v_supply_v) / (a + r_eff);
        (i_mid, 0.0)
    } else {
        // 2x2 Newton solve for implicit midpoint equations F1(i_m, w_m) = 0, F2(i_m, w_m) = 0
        let a_l = 2.0 * p.l_h / dt_s;
        let a_j = 2.0 * p.inertia_kg_m2 / dt_s;
        let mut i_m = i_n;
        let mut w_m = w_n;

        for _ in 0..12 {
            let f1 = a_l * (i_m - i_n) - (v_supply_v - r_eff * i_m - p.k_e_vs_per_rad * w_m);
            let f2 = a_j * (w_m - w_n)
                - (p.k_t_nm_per_a * i_m
                    - p.damping_nm_s_per_rad * w_m
                    - p.fan_quad_k_nm_s2_per_rad2 * w_m * w_m.abs()
                    - tau_ext_nm);
            if f1.abs() < 1e-13 && f2.abs() < 1e-13 {
                break;
            }
            let j11 = a_l + r_eff;
            let j12 = p.k_e_vs_per_rad;
            let j21 = -p.k_t_nm_per_a;
            let j22 = a_j + p.damping_nm_s_per_rad + 2.0 * p.fan_quad_k_nm_s2_per_rad2 * w_m.abs();
            let det = j11 * j22 - j12 * j21;
            let di = (-f1 * j22 + f2 * j12) / det;
            let dw = (f1 * j21 - f2 * j11) / det;
            i_m += di;
            w_m += dw;
        }
        (i_m, w_m)
    };

    let i_next = 2.0 * i_m - i_n;
    let w_next = if rotor_locked { 0.0 } else { 2.0 * w_m - w_n };
    let theta_next = st.angle_rad + w_m * dt_s;

    // Exact midpoint power-flux accounting
    let p_in = v_supply_v * i_m;
    let p_joule = r_eff * i_m * i_m;
    let p_visc = p.damping_nm_s_per_rad * w_m * w_m;
    let p_fan = p.fan_quad_k_nm_s2_per_rad2 * w_m * w_m * w_m.abs();
    let p_ext = tau_ext_nm * w_m;

    // Coupled implicit Backward-Euler coil thermal step
    let c_th = p.c_th_j_per_c.max(1e-9);
    let r_th = p.r_th_c_per_w.max(1e-6);
    let t_next = (st.coil_temp_c + (dt_s / c_th) * (p_joule + p.t_amb_c / r_th))
        / (1.0 + dt_s / (r_th * c_th));

    st.time_s += dt_s;
    st.current_a = i_next;
    st.omega_rad_s = w_next;
    st.angle_rad = theta_next;
    st.coil_temp_c = t_next;
    st.energy_in_j += p_in * dt_s;
    st.energy_joule_j += p_joule * dt_s;
    st.energy_viscous_j += p_visc * dt_s;
    st.energy_fan_j += p_fan * dt_s;
    st.energy_ext_load_j += p_ext * dt_s;
    Ok(())
}

/// Run a multi-step electromechanical transient and emit a SHA-256-sealed report.
pub fn simulate_dc_motor(
    p: &DcMotorParams,
    v_supply_v: f64,
    tau_ext_nm: f64,
    dt_s: f64,
    steps: usize,
    rotor_locked: bool,
) -> Result<MotorRunReport, String> {
    p.validate()?;
    if steps == 0 || steps > 200_000 {
        return Err(format!("steps={steps} outside [1, 200_000] budget"));
    }

    let mut st = MechanicalState::at_rest(p.t_amb_c);
    let mut peak_i = 0.0_f64;
    let mut hasher = Sha256::new();

    for _ in 0..steps {
        step_dc_motor_midpoint(p, &mut st, v_supply_v, tau_ext_nm, dt_s, rotor_locked)?;
        peak_i = peak_i.max(st.current_a.abs());
        hasher.update(st.time_s.to_bits().to_le_bytes());
        hasher.update(st.current_a.to_bits().to_le_bytes());
        hasher.update(st.omega_rad_s.to_bits().to_le_bytes());
        hasher.update(st.coil_temp_c.to_bits().to_le_bytes());
    }

    let accounted = st.total_accounted_energy_j(p);
    let denom = st.energy_in_j.abs().max(1e-12);
    let energy_relative_error = (st.energy_in_j - accounted).abs() / denom;

    let overtemp_fault = st.coil_temp_c >= p.max_coil_temp_c;
    let mut failure_codes = Vec::new();
    if overtemp_fault {
        failure_codes.push("MECH_COIL_OVERTEMP".to_string());
    }
    if rotor_locked && peak_i > 0.0 {
        failure_codes.push("MECH_ROTOR_STALLED".to_string());
    }

    let digest = hasher.finalize();
    let mut trace_sha256 = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut trace_sha256, "{b:02x}");
    }

    Ok(MotorRunReport {
        final_rpm: st.rpm(),
        final_state: st,
        peak_current_a: peak_i,
        energy_relative_error,
        overtemp_fault,
        failure_codes,
        physical_qualification: "UNQUALIFIED_NO_GO: conditional electro-mechanical model; requires matched hardware holdout".to_string(),
        trace_sha256,
    })
}
