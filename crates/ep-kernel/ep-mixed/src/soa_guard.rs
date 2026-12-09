//! Real-time pin Safe Operating Area (SOA), ESD clamp, and bus contention monitor.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoaPinLimits {
    /// Maximum allowed per-pin current in amperes (40 mA default for ATmega328P / 5 V GPIO).
    pub max_pin_current_a: f64,
    /// ESD diode activation threshold above Vdd / below Vss (V).
    pub esd_margin_v: f64,
    /// Cumulative thermal fusing I^2*t ceiling (A^2*s).
    pub max_i2t_a2s: f64,
}

impl Default for SoaPinLimits {
    fn default() -> Self {
        Self {
            max_pin_current_a: 0.040,
            esd_margin_v: 0.50,
            max_i2t_a2s: 1e-3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoaViolationKind {
    PinOvercurrentFail,
    EsdClampActive,
    ThermalI2tExceeded,
    BusContentionDetected,
}

impl SoaViolationKind {
    pub fn code(self) -> &'static str {
        match self {
            SoaViolationKind::PinOvercurrentFail => "SOA_PIN_OVERCURRENT_FAIL",
            SoaViolationKind::EsdClampActive => "SOA_ESD_CLAMP_ACTIVE",
            SoaViolationKind::ThermalI2tExceeded => "SOA_THERMAL_I2T_EXCEEDED",
            SoaViolationKind::BusContentionDetected => "SOA_BUS_CONTENTION",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoaViolation {
    pub time_ps: u64,
    pub pin_id: String,
    pub kind: SoaViolationKind,
    pub code: String,
    pub measured: f64,
    pub limit: f64,
    pub unit: String,
}

#[derive(Debug, Clone, Default)]
pub struct SoaGuard {
    pub limits: SoaPinLimits,
    pub peak_current_a: BTreeMap<String, f64>,
    pub cumulative_i2t: BTreeMap<String, f64>,
    pub violations: Vec<SoaViolation>,
    latched: BTreeMap<(String, &'static str), bool>,
}

impl SoaGuard {
    pub fn new(limits: SoaPinLimits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn observe_pin(
        &mut self,
        time_ps: u64,
        dt_s: f64,
        pin_id: &str,
        i_pin_a: f64,
        v_pin: f64,
        v_dd: f64,
        v_ss: f64,
    ) {
        let i_abs = i_pin_a.abs();
        let entry = self.peak_current_a.entry(pin_id.to_string()).or_insert(0.0);
        if i_abs > *entry {
            *entry = i_abs;
        }
        let i2t = self.cumulative_i2t.entry(pin_id.to_string()).or_insert(0.0);
        *i2t += i_abs * i_abs * dt_s.max(0.0);
        let i2t_now = *i2t;

        if i_abs > self.limits.max_pin_current_a {
            self.record_once(
                time_ps,
                pin_id,
                SoaViolationKind::PinOvercurrentFail,
                i_abs,
                self.limits.max_pin_current_a,
                "A",
            );
        }
        if v_pin > v_dd + self.limits.esd_margin_v || v_pin < v_ss - self.limits.esd_margin_v {
            let overshoot = (v_pin - v_dd).max(v_ss - v_pin);
            self.record_once(
                time_ps,
                pin_id,
                SoaViolationKind::EsdClampActive,
                overshoot,
                self.limits.esd_margin_v,
                "V",
            );
        }
        if i2t_now > self.limits.max_i2t_a2s {
            self.record_once(
                time_ps,
                pin_id,
                SoaViolationKind::ThermalI2tExceeded,
                i2t_now,
                self.limits.max_i2t_a2s,
                "A^2*s",
            );
        }
    }

    pub fn observe_contention(&mut self, time_ps: u64, pin_id: &str, delta_alpha: f64) {
        self.record_once(
            time_ps,
            pin_id,
            SoaViolationKind::BusContentionDetected,
            delta_alpha,
            0.0,
            "rail_frac",
        );
    }

    pub fn has_violation(&self, kind: SoaViolationKind) -> bool {
        self.violations.iter().any(|v| v.kind == kind)
    }

    fn record_once(
        &mut self,
        time_ps: u64,
        pin_id: &str,
        kind: SoaViolationKind,
        measured: f64,
        limit: f64,
        unit: &str,
    ) {
        let code = kind.code();
        let key = (pin_id.to_string(), code);
        if *self.latched.get(&key).unwrap_or(&false) {
            return;
        }
        self.latched.insert(key, true);
        self.violations.push(SoaViolation {
            time_ps,
            pin_id: pin_id.to_string(),
            kind,
            code: code.to_string(),
            measured,
            limit,
            unit: unit.to_string(),
        });
    }
}
