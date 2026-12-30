//! Multi-radix hysteretic Schmitt-trigger ADC bridge with secant threshold crossing.

use crate::dac_bridge::{MixedLogicLevel, RadixProfile};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdcPinConfig {
    pub id: String,
    pub pin_node: usize,
    pub vdd_node: usize,
    pub vss_node: usize,
    pub radix: RadixProfile,
    pub c_in_f: f64,
    /// Binary Schmitt low/high threshold fractions of (Vdd - Vss).
    pub v_il_frac: f64,
    pub v_ih_frac: f64,
    /// Multi-radix hysteresis half-band in volts (default +/-25 mV).
    pub hysteresis_v: f64,
    /// Optional forbidden-region dwell limit (ps) before emitting `MetastableX`.
    /// `None` for true Schmitt-trigger inputs where [V_IL, V_IH] is a valid hysteresis band.
    pub metastable_dwell_ps: Option<u64>,
}

impl AdcPinConfig {
    pub fn cmos_binary(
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
            c_in_f: 5e-12,
            v_il_frac: 0.30,
            v_ih_frac: 0.70,
            hysteresis_v: 0.025,
            metastable_dwell_ps: None,
        }
    }

    pub fn multi_radix(
        id: impl Into<String>,
        pin_node: usize,
        vdd_node: usize,
        vss_node: usize,
        radix: RadixProfile,
    ) -> Self {
        Self {
            id: id.into(),
            pin_node,
            vdd_node,
            vss_node,
            radix,
            c_in_f: 5e-12,
            v_il_frac: 0.30,
            v_ih_frac: 0.70,
            hysteresis_v: 0.025,
            metastable_dwell_ps: None,
        }
    }

    pub fn with_metastable_dwell(mut self, dwell_ps: u64) -> Self {
        self.metastable_dwell_ps = Some(dwell_ps);
        self
    }
}

#[derive(Debug, Clone)]
pub struct AdcPinState {
    pub config: AdcPinConfig,
    pub level: MixedLogicLevel,
    ambiguous_since_ps: Option<u64>,
    pub metastable_events: u64,
}

impl AdcPinState {
    pub fn new(config: AdcPinConfig) -> Self {
        Self {
            config,
            level: MixedLogicLevel::Digit(0),
            ambiguous_since_ps: None,
            metastable_events: 0,
        }
    }

    /// Compute active upward and downward switching thresholds (relative to `v_ss`).
    pub fn active_thresholds(&self, span_v: f64) -> (Option<f64>, Option<f64>) {
        let span = span_v.max(1e-3);
        let levels = self.config.radix.levels();
        if levels == 2 {
            let v_il = self.config.v_il_frac * span;
            let v_ih = self.config.v_ih_frac * span;
            return match self.level {
                MixedLogicLevel::Digit(0) => (Some(v_ih), None),
                MixedLogicLevel::Digit(1) => (None, Some(v_il)),
                _ => (Some(v_ih), Some(v_il)),
            };
        }

        let step = span / ((levels - 1) as f64);
        let hyst = self.config.hysteresis_v.min(0.2 * step);
        match self.level {
            MixedLogicLevel::Digit(d) => {
                let up = if d + 1 < levels {
                    Some((d as f64 + 0.5) * step + hyst)
                } else {
                    None
                };
                let down = if d > 0 {
                    Some((d as f64 - 0.5) * step - hyst)
                } else {
                    None
                };
                (up, down)
            }
            _ => (Some(0.5 * step + hyst), Some(0.5 * step - hyst)),
        }
    }

    /// Secant root fraction `u in (0, 1]` if `(v_prev, v_curr)` crosses an active threshold.
    pub fn crossing_fraction(&self, v_prev_rel: f64, v_curr_rel: f64, span_v: f64) -> Option<f64> {
        let (up, down) = self.active_thresholds(span_v);
        let dv = v_curr_rel - v_prev_rel;
        if dv.abs() < 1e-12 {
            return None;
        }
        if let Some(th_up) = up {
            if v_prev_rel < th_up && v_curr_rel >= th_up {
                return Some(((th_up - v_prev_rel) / dv).clamp(1e-6, 1.0));
            }
        }
        if let Some(th_dn) = down {
            if v_prev_rel > th_dn && v_curr_rel <= th_dn {
                return Some(((th_dn - v_prev_rel) / dv).clamp(1e-6, 1.0));
            }
        }
        None
    }

    /// Quantize current voltage relative to `(v_dd, v_ss)`; returns `Some(new_level)` on change.
    pub fn sample(
        &mut self,
        now_ps: u64,
        v_pin: f64,
        v_dd: f64,
        v_ss: f64,
        force_init: bool,
    ) -> Option<MixedLogicLevel> {
        let span = (v_dd - v_ss).max(1e-3);
        let v_rel = v_pin - v_ss;
        let levels = self.config.radix.levels();

        let next = if levels == 2 {
            let v_il = self.config.v_il_frac * span;
            let v_ih = self.config.v_ih_frac * span;
            if v_rel >= v_ih {
                self.ambiguous_since_ps = None;
                MixedLogicLevel::Digit(1)
            } else if v_rel <= v_il {
                self.ambiguous_since_ps = None;
                MixedLogicLevel::Digit(0)
            } else if force_init {
                if v_rel >= 0.5 * span {
                    MixedLogicLevel::Digit(1)
                } else {
                    MixedLogicLevel::Digit(0)
                }
            } else if let Some(dwell_ps) = self.config.metastable_dwell_ps {
                let start = *self.ambiguous_since_ps.get_or_insert(now_ps);
                if now_ps.saturating_sub(start) >= dwell_ps {
                    self.metastable_events += 1;
                    MixedLogicLevel::MetastableX
                } else {
                    self.level
                }
            } else {
                self.level
            }
        } else {
            let step = span / ((levels - 1) as f64);
            let hyst = self.config.hysteresis_v.min(0.2 * step);
            if force_init {
                let d = ((v_rel / step).round() as i32).clamp(0, (levels - 1) as i32) as u8;
                MixedLogicLevel::Digit(d)
            } else {
                let mut cur = match self.level {
                    MixedLogicLevel::Digit(d) => d,
                    _ => ((v_rel / step).round() as i32).clamp(0, (levels - 1) as i32) as u8,
                };
                while cur + 1 < levels && v_rel >= (cur as f64 + 0.5) * step + hyst {
                    cur += 1;
                }
                while cur > 0 && v_rel <= (cur as f64 - 0.5) * step - hyst {
                    cur -= 1;
                }
                MixedLogicLevel::Digit(cur)
            }
        };

        if force_init || next != self.level {
            self.level = next;
            Some(next)
        } else {
            None
        }
    }
}

/// N-bit SAR ADC sample-and-hold stage with finite switch/source RC acquisition settling.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SarAdcSampler {
    pub bits: u8,
    pub v_ref_v: f64,
    pub c_sh_f: f64,
    pub r_mux_ohm: f64,
    pub v_sh_held_v: f64,
}

impl SarAdcSampler {
    pub fn new(bits: u8, v_ref_v: f64, c_sh_f: f64, r_mux_ohm: f64) -> Result<Self, String> {
        if bits == 0 || bits > 16 || !v_ref_v.is_finite() || v_ref_v <= 0.0 || c_sh_f <= 0.0 {
            return Err("invalid SAR ADC sampler parameters".into());
        }
        Ok(Self {
            bits,
            v_ref_v,
            c_sh_f,
            r_mux_ohm: r_mux_ohm.max(0.0),
            v_sh_held_v: 0.0,
        })
    }

    /// Track input voltage over `t_acq_s` through `r_src_ohm + r_mux_ohm` and quantize to integer code.
    pub fn sample_code(&mut self, v_in_v: f64, r_src_ohm: f64, t_acq_s: f64) -> u16 {
        let r_tot = (r_src_ohm.max(0.0) + self.r_mux_ohm).max(1.0);
        let tau = r_tot * self.c_sh_f;
        let frac = 1.0 - (-(t_acq_s.max(0.0) / tau).min(60.0)).exp();
        self.v_sh_held_v += (v_in_v - self.v_sh_held_v) * frac;
        let max_code = ((1u32 << self.bits) - 1) as f64;
        ((self.v_sh_held_v / self.v_ref_v).clamp(0.0, 1.0) * max_code).round() as u16
    }
}

/// Analog comparator threshold detector (OCP/OTP/UVLO) with hysteresis for `< 1 ps` rollback.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalogComparatorThreshold {
    pub threshold: f64,
    pub hysteresis: f64,
    pub tripped: bool,
}

impl AnalogComparatorThreshold {
    pub fn new(threshold: f64, hysteresis: f64) -> Self {
        Self {
            threshold,
            hysteresis: hysteresis.max(0.0),
            tripped: false,
        }
    }

    /// Signed crossing function `f(x)` for Brent/secant root finding (`f > 0` when crossing active trip).
    pub fn eval_residual(&self, value: f64) -> f64 {
        if self.tripped {
            value - (self.threshold - self.hysteresis)
        } else {
            value - self.threshold
        }
    }

    pub fn update(&mut self, value: f64) -> bool {
        let prev = self.tripped;
        if !self.tripped && value >= self.threshold {
            self.tripped = true;
        } else if self.tripped && value <= self.threshold - self.hysteresis {
            self.tripped = false;
        }
        self.tripped != prev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schmitt_holds_state_across_slow_ramp_inside_hysteresis_band() {
        let mut adc = AdcPinState::new(AdcPinConfig::cmos_binary("in", 2, 1, 0));
        assert_eq!(
            adc.sample(0, 0.0, 5.0, 0.0, true),
            Some(MixedLogicLevel::Digit(0))
        );
        assert_eq!(adc.sample(100_000, 2.5, 5.0, 0.0, false), None);
        assert_eq!(adc.level, MixedLogicLevel::Digit(0));
        assert_eq!(
            adc.sample(200_000, 3.6, 5.0, 0.0, false),
            Some(MixedLogicLevel::Digit(1))
        );
    }

    #[test]
    fn opt_in_metastable_dwell_flags_forbidden_band() {
        let cfg = AdcPinConfig::cmos_binary("in", 2, 1, 0).with_metastable_dwell(50_000);
        let mut adc = AdcPinState::new(cfg);
        assert_eq!(
            adc.sample(0, 0.0, 5.0, 0.0, true),
            Some(MixedLogicLevel::Digit(0))
        );
        assert_eq!(adc.sample(10_000, 2.5, 5.0, 0.0, false), None);
        assert_eq!(
            adc.sample(65_000, 2.5, 5.0, 0.0, false),
            Some(MixedLogicLevel::MetastableX)
        );
        assert_eq!(adc.metastable_events, 1);
    }
}
