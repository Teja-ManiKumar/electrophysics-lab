//! Gearboxes, quadrature optical encoders, 2-phase hybrid steppers, and PWM hobby servos.

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Gearbox {
    /// Reduction ratio N = omega_in / omega_out (> 0).
    pub ratio: f64,
    /// Mechanical efficiency eta in (0, 1].
    pub efficiency: f64,
}

impl Gearbox {
    pub fn new(ratio: f64, efficiency: f64) -> Result<Self, String> {
        if !ratio.is_finite()
            || ratio <= 0.0
            || !efficiency.is_finite()
            || !(0.05..=1.0).contains(&efficiency)
        {
            return Err("invalid gearbox ratio or efficiency".to_string());
        }
        Ok(Self { ratio, efficiency })
    }

    pub fn output_torque_nm(&self, input_torque_nm: f64) -> f64 {
        input_torque_nm * self.ratio * self.efficiency
    }

    pub fn output_omega_rad_s(&self, input_omega_rad_s: f64) -> f64 {
        input_omega_rad_s / self.ratio
    }

    /// Reflected inertia seen at the motor shaft: J_ref = J_load / N^2.
    pub fn reflected_inertia_kg_m2(&self, load_inertia_kg_m2: f64) -> f64 {
        load_inertia_kg_m2 / (self.ratio * self.ratio)
    }

    /// Reflected load torque seen at the motor shaft: tau_ref = tau_load / (N * eta).
    pub fn reflected_torque_nm(&self, load_torque_nm: f64) -> f64 {
        load_torque_nm / (self.ratio * self.efficiency)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuadratureReading {
    pub count: i64,
    pub channel_a: bool,
    pub channel_b: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpticalEncoder {
    /// Cycles (4x quadrature counts) per revolution.
    pub cpr: u32,
}

impl OpticalEncoder {
    pub fn read(&self, angle_rad: f64) -> QuadratureReading {
        let total_states = (self.cpr.max(1) as f64) * 4.0;
        let count = (angle_rad * total_states / (2.0 * PI)).floor() as i64;
        let phase = count.rem_euclid(4);
        let (a, b) = match phase {
            0 => (false, false),
            1 => (true, false),
            2 => (true, true),
            _ => (false, true),
        };
        QuadratureReading {
            count,
            channel_a: a,
            channel_b: b,
        }
    }
}

/// 2-phase bipolar hybrid stepper motor (standard 1.8 deg = 200 full steps/rev -> 50 rotor teeth).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepperMotor {
    pub rotor_teeth: u32,
    pub holding_torque_nm: f64,
    pub inertia_kg_m2: f64,
    pub damping_nm_s_per_rad: f64,
    pub angle_rad: f64,
    pub omega_rad_s: f64,
    pub step_index: i64,
    pub stalled: bool,
}

impl StepperMotor {
    pub fn nema17_default() -> Self {
        Self {
            rotor_teeth: 50, // 200 full steps / rev
            holding_torque_nm: 0.45,
            inertia_kg_m2: 5.5e-5,
            damping_nm_s_per_rad: 0.015,
            angle_rad: 0.0,
            omega_rad_s: 0.0,
            step_index: 0,
            stalled: false,
        }
    }

    pub fn step_angle_rad(&self) -> f64 {
        2.0 * PI / ((self.rotor_teeth.max(1) * 4) as f64)
    }

    /// Command one full step (+1 CW / -1 CCW) and integrate physical rotor dynamics for `step_period_s`.
    pub fn command_step(
        &mut self,
        dir: i8,
        load_torque_nm: f64,
        step_period_s: f64,
    ) -> Result<(), String> {
        if !step_period_s.is_finite() || step_period_s <= 0.0 {
            return Err("step_period_s must be > 0".to_string());
        }
        self.step_index += i64::from(dir.signum());
        let phase = self.step_index.rem_euclid(4);
        // Full-step 2-phase excitation (normalized I_a, I_b in {-1, 0, +1})
        let (ia, ib): (f64, f64) = match phase {
            0 => (1.0, 0.0),
            1 => (0.0, 1.0),
            2 => (-1.0, 0.0),
            _ => (0.0, -1.0),
        };

        let substeps = 40usize;
        let dt = step_period_s / (substeps as f64);
        let nr = self.rotor_teeth as f64;
        for _ in 0..substeps {
            let elec_angle: f64 = nr * self.angle_rad;
            let tau_em = self.holding_torque_nm * (-ia * elec_angle.sin() + ib * elec_angle.cos());
            let accel = (tau_em - self.damping_nm_s_per_rad * self.omega_rad_s - load_torque_nm)
                / self.inertia_kg_m2;
            self.omega_rad_s += accel * dt;
            self.angle_rad += self.omega_rad_s * dt;
        }

        let target_rad = (self.step_index as f64) * self.step_angle_rad();
        if (self.angle_rad - target_rad).abs() > 1.8 * self.step_angle_rad() {
            self.stalled = true;
        }
        Ok(())
    }
}

/// Standard hobby PWM servo (1000..2000 us pulse -> 0..180 deg) with slew & stall-current model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServoActuator {
    pub angle_deg: f64,
    pub max_speed_deg_per_s: f64,
    pub stall_torque_nm: f64,
    pub idle_current_a: f64,
    pub stall_current_a: f64,
    pub last_current_a: f64,
    pub overloaded: bool,
}

impl Default for ServoActuator {
    fn default() -> Self {
        Self {
            angle_deg: 0.0,
            max_speed_deg_per_s: 360.0, // ~0.167 s / 60 deg
            stall_torque_nm: 0.25,
            idle_current_a: 0.015,
            stall_current_a: 0.90,
            last_current_a: 0.015,
            overloaded: false,
        }
    }
}

impl ServoActuator {
    pub fn pulse_us_to_target_deg(pulse_us: f64) -> f64 {
        ((pulse_us - 1_000.0) / 1_000.0 * 180.0).clamp(0.0, 180.0)
    }

    pub fn step_pwm(
        &mut self,
        pulse_us: f64,
        load_torque_nm: f64,
        dt_s: f64,
    ) -> Result<(), String> {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return Err("dt_s must be > 0".to_string());
        }
        let target = Self::pulse_us_to_target_deg(pulse_us);
        let load_frac = (load_torque_nm.abs() / self.stall_torque_nm.max(1e-6)).min(1.5);
        if load_frac >= 1.0 {
            self.overloaded = true;
            self.last_current_a = self.stall_current_a;
            return Ok(());
        }
        self.overloaded = false;
        let eff_speed = self.max_speed_deg_per_s * (1.0 - load_frac);
        let max_delta = eff_speed * dt_s;
        let err = target - self.angle_deg;
        if err.abs() <= max_delta {
            self.angle_deg = target;
            self.last_current_a =
                self.idle_current_a + load_frac * (self.stall_current_a - self.idle_current_a);
        } else {
            self.angle_deg += err.signum() * max_delta;
            self.last_current_a = self.idle_current_a
                + (0.35 + 0.65 * load_frac).min(1.0) * (self.stall_current_a - self.idle_current_a);
        }
        Ok(())
    }
}
