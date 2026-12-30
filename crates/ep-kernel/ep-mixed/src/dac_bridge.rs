//! Rail-referenced Norton DAC pin driver supporting Binary, Ternary, and Q4 radices.

use ep_circuit::RailNortonStamp;
use ep_logic::LogicValue;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RadixProfile {
    Binary,
    BalancedTernary,
    UnbalancedTernary,
    QuaternaryQ4,
    Custom(u8),
}

impl RadixProfile {
    pub fn levels(self) -> u8 {
        match self {
            RadixProfile::Binary => 2,
            RadixProfile::BalancedTernary | RadixProfile::UnbalancedTernary => 3,
            RadixProfile::QuaternaryQ4 => 4,
            RadixProfile::Custom(r) => r.max(2),
        }
    }

    /// Map a discrete digit `0..R-1` to normalized rail fraction alpha in `[0.0, 1.0]`.
    pub fn digit_to_alpha(self, digit: u8) -> f64 {
        let max_d = (self.levels() - 1) as f64;
        (digit.min(self.levels() - 1) as f64) / max_d
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MixedLogicLevel {
    Digit(u8),
    HighZ,
    MetastableX,
}

impl MixedLogicLevel {
    pub fn to_ep_logic(self) -> LogicValue {
        match self {
            MixedLogicLevel::Digit(d) => LogicValue::Digit(d),
            MixedLogicLevel::HighZ | MixedLogicLevel::MetastableX => LogicValue::Z,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DacPinConfig {
    pub id: String,
    pub pin_node: usize,
    pub vdd_node: usize,
    pub vss_node: usize,
    pub radix: RadixProfile,
    pub r_on_high_ohm: f64,
    pub r_on_low_ohm: f64,
    pub r_leak_ohm: f64,
    pub c_pin_f: f64,
    pub tau_rise_ps: u64,
    pub esd_clamps_enabled: bool,
}

impl DacPinConfig {
    pub fn cmos_5v(
        id: impl Into<String>,
        pin_node: usize,
        vdd_node: usize,
        vss_node: usize,
    ) -> Self {
        Self {
            id: id.into(),
            pin_node,
            vdd_node,
            vss_node,
            radix: RadixProfile::Binary,
            r_on_high_ohm: 25.0,
            r_on_low_ohm: 25.0,
            r_leak_ohm: 100e6,
            c_pin_f: 5e-12,
            tau_rise_ps: 1_000,
            esd_clamps_enabled: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DacPinState {
    pub config: DacPinConfig,
    pub level: MixedLogicLevel,
    prev_alpha: f64,
    target_alpha: f64,
    transition_start_ps: u64,
    transition_end_ps: u64,
    high_z: bool,
    enabling_from_hz: bool,
}

impl DacPinState {
    pub fn new(config: DacPinConfig, initial: MixedLogicLevel) -> Self {
        let (alpha, hz) = match initial {
            MixedLogicLevel::Digit(d) => (config.radix.digit_to_alpha(d), false),
            MixedLogicLevel::HighZ | MixedLogicLevel::MetastableX => (0.0, true),
        };
        Self {
            config,
            level: initial,
            prev_alpha: alpha,
            target_alpha: alpha,
            transition_start_ps: 0,
            transition_end_ps: 0,
            high_z: hz,
            enabling_from_hz: false,
        }
    }

    pub fn is_high_z(&self) -> bool {
        self.high_z
    }

    fn alpha_at_f64(&self, now_ps: f64) -> f64 {
        let start = self.transition_start_ps as f64;
        let end = self.transition_end_ps as f64;
        if now_ps >= end || end <= start {
            self.target_alpha
        } else if now_ps <= start {
            self.prev_alpha
        } else {
            let frac = ((now_ps - start) / (end - start)).clamp(0.0, 1.0);
            self.prev_alpha + (self.target_alpha - self.prev_alpha) * frac
        }
    }

    pub fn alpha_at(&self, now_ps: u64) -> f64 {
        self.alpha_at_f64(now_ps as f64)
    }

    pub fn target_alpha(&self) -> f64 {
        self.target_alpha
    }

    pub fn is_ramping(&self, now_ps: u64) -> bool {
        !self.high_z && now_ps < self.transition_end_ps
    }

    pub fn next_ramp_end_ps(&self, now_ps: u64) -> Option<u64> {
        if self.is_ramping(now_ps) {
            Some(self.transition_end_ps)
        } else {
            None
        }
    }

    /// Initiate a smooth linear transition from the instantaneous `alpha(now_ps)` to `new_level`.
    pub fn set_level(&mut self, now_ps: u64, new_level: MixedLogicLevel) -> bool {
        if self.level == new_level {
            return false;
        }
        let was_high_z = self.high_z;
        let current = self.alpha_at(now_ps);
        self.level = new_level;
        match new_level {
            MixedLogicLevel::Digit(d) => {
                let target = self.config.radix.digit_to_alpha(d);
                self.high_z = false;
                if was_high_z {
                    self.enabling_from_hz = true;
                    self.prev_alpha = target;
                } else {
                    self.enabling_from_hz = false;
                    self.prev_alpha = current;
                }
                self.target_alpha = target;
                self.transition_start_ps = now_ps;
                self.transition_end_ps = now_ps.saturating_add(self.config.tau_rise_ps);
            }
            MixedLogicLevel::HighZ | MixedLogicLevel::MetastableX => {
                self.high_z = true;
                self.enabling_from_hz = false;
                self.prev_alpha = 0.0;
                self.target_alpha = 0.0;
                self.transition_start_ps = now_ps;
                self.transition_end_ps = now_ps;
            }
        }
        true
    }

    pub fn stamp_at_f64(&self, now_ps: f64) -> RailNortonStamp {
        let g_leak = 1.0 / self.config.r_leak_ohm.max(1e3);
        if self.high_z {
            return RailNortonStamp {
                label: self.config.id.clone(),
                pin_node: self.config.pin_node,
                vdd_node: self.config.vdd_node,
                vss_node: self.config.vss_node,
                g_pu: 0.0,
                g_pd: 0.0,
                g_leak,
            };
        }
        let alpha = self.alpha_at_f64(now_ps).clamp(0.0, 1.0);
        let r_on = (alpha * self.config.r_on_high_ohm + (1.0 - alpha) * self.config.r_on_low_ohm)
            .max(1e-3);
        let scale = if self.enabling_from_hz {
            let start = self.transition_start_ps as f64;
            let end = self.transition_end_ps as f64;
            if now_ps >= end || end <= start {
                1.0
            } else if now_ps <= start {
                0.0
            } else {
                ((now_ps - start) / (end - start)).clamp(0.0, 1.0)
            }
        } else {
            1.0
        };
        RailNortonStamp {
            label: self.config.id.clone(),
            pin_node: self.config.pin_node,
            vdd_node: self.config.vdd_node,
            vss_node: self.config.vss_node,
            g_pu: scale * alpha / r_on,
            g_pd: scale * (1.0 - alpha) / r_on,
            g_leak,
        }
    }

    pub fn stamp_at(&self, now_ps: u64) -> RailNortonStamp {
        self.stamp_at_f64(now_ps as f64)
    }
}

/// Half-bridge rail-referenced Norton gate-driver configuration with hardware dead-time guard.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateDriverBridgeConfig {
    pub v_drive_v: f64,
    pub r_pullup_ohm: f64,
    pub r_pulldown_ohm: f64,
    pub dead_time_s: f64,
}

impl Default for GateDriverBridgeConfig {
    fn default() -> Self {
        Self {
            v_drive_v: 10.0,
            r_pullup_ohm: 2.5,
            r_pulldown_ohm: 1.5,
            dead_time_s: 40.0e-9,
        }
    }
}

/// Instantaneous complementary gate-drive command enforcing zero shoot-through dead-time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HalfBridgePhase {
    HighSideOn,
    DeadTimeFreewheel,
    LowSideOn,
}

impl GateDriverBridgeConfig {
    pub fn phase_at(&self, t_in_cycle_s: f64, period_s: f64, duty: f64) -> HalfBridgePhase {
        let d = duty.clamp(0.0, 1.0);
        if d <= 0.0 || period_s <= 0.0 {
            return HalfBridgePhase::LowSideOn;
        }
        if d >= 1.0 {
            return HalfBridgePhase::HighSideOn;
        }
        let t_on = d * period_s;
        let dt = self.dead_time_s.clamp(0.0, 0.25 * period_s);
        if t_in_cycle_s < t_on {
            HalfBridgePhase::HighSideOn
        } else if t_in_cycle_s < (t_on + dt).min(period_s)
            || t_in_cycle_s >= (period_s - dt).max(t_on + dt)
        {
            HalfBridgePhase::DeadTimeFreewheel
        } else {
            HalfBridgePhase::LowSideOn
        }
    }
}
