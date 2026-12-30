//! Physical ATmega328P peripherals: GPIO driver impedance + pull-ups, Timer0/1/2 PWM,
//! 10-bit SAR ADC (with 14 pF sample-and-hold RC settling physics), USART0, SPI, TWI, and BOD.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// ATmega328P pin drive state exposed to `ep-mixed` / analog Board Lab nets.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PinElectricalMode {
    OutputHigh { r_on_ohm: f64 },
    OutputLow { r_on_ohm: f64 },
    InputHighZ,
    InputPullUp { r_pullup_ohm: f64 },
}

/// ATmega328P datasheet pin electrical model:
/// ~25 Ohm at Vcc = 5.0 V, ~40 Ohm at Vcc = 3.3 V, rising with die temperature.
pub fn gpio_r_on_ohm(v_cc: f64, die_temp_c: f64) -> f64 {
    let v_clamped = v_cc.clamp(1.8, 5.5);
    let r_25c = if v_clamped >= 5.0 {
        25.0
    } else if v_clamped <= 3.3 {
        40.0 + (3.3 - v_clamped) * 18.0
    } else {
        40.0 - (v_clamped - 3.3) * (15.0 / 1.7)
    };
    let t_factor = 1.0 + 0.0035 * (die_temp_c - 25.0);
    (r_25c * t_factor).max(10.0)
}

pub const ATMEGA328P_PULLUP_OHM: f64 = 35_000.0;
pub const ATMEGA328P_PIN_MAX_MA: f64 = 40.0;
pub const ATMEGA328P_PACKAGE_MAX_MA: f64 = 200.0;
pub const ATMEGA328P_ADC_CSH_F: f64 = 14e-12;
pub const ATMEGA328P_ADC_RMUX_OHM: f64 = 10_000.0;
pub const ATMEGA328P_BANDGAP_V: f64 = 1.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodLevel {
    Disabled,
    V1_8,
    V2_7,
    V4_3,
}

impl BodLevel {
    pub fn threshold_v(self) -> Option<f64> {
        match self {
            BodLevel::Disabled => None,
            BodLevel::V1_8 => Some(1.8),
            BodLevel::V2_7 => Some(2.7),
            BodLevel::V4_3 => Some(4.3),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BodResetEvent {
    pub cycle: u64,
    pub v_cc_v: f64,
    pub threshold_v: f64,
}

/// 10-bit SAR ADC channel input: open-circuit voltage and Thevenin source impedance.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AnalogChannelInput {
    pub voltage_v: f64,
    pub source_impedance_ohm: f64,
}

impl Default for AnalogChannelInput {
    fn default() -> Self {
        Self {
            voltage_v: 0.0,
            source_impedance_ohm: 1_000.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AdcState {
    pub converting: bool,
    pub first_conversion_done: bool,
    pub cycles_remaining: u64,
    /// Voltage held on the internal 14 pF sample-and-hold capacitor across channel switches.
    pub v_cap_sh_v: f64,
    pub last_result: u16,
    pub latched_low_read: bool,
}

impl Default for AdcState {
    fn default() -> Self {
        Self {
            converting: false,
            first_conversion_done: false,
            cycles_remaining: 0,
            v_cap_sh_v: 0.0,
            last_result: 0,
            latched_low_read: false,
        }
    }
}

impl AdcState {
    pub fn prescaler(adcsra: u8) -> u64 {
        let bits = adcsra & 0x07;
        if bits <= 1 {
            2
        } else {
            1u64 << bits
        }
    }

    pub fn start_conversion(&mut self, adcsra: u8) {
        let presc = Self::prescaler(adcsra);
        let adc_clocks = if self.first_conversion_done { 13 } else { 25 };
        self.converting = true;
        self.cycles_remaining = adc_clocks * presc;
    }

    /// Execute the physical 14 pF S&H RC settling equation over the 1.5-ADC-clock sample window.
    pub fn sample_and_quantize(
        &mut self,
        admux: u8,
        adcsra: u8,
        f_cpu_hz: u64,
        v_cc: f64,
        v_aref: f64,
        channels: &[AnalogChannelInput; 8],
    ) -> u16 {
        let mux = admux & 0x0F;
        let (v_target, r_src) = match mux {
            0..=7 => (
                channels[mux as usize].voltage_v,
                channels[mux as usize].source_impedance_ohm.max(0.0),
            ),
            0x0E => (ATMEGA328P_BANDGAP_V, 100.0), // internal 1.1V bandgap
            0x0F => (0.0, 10.0),                   // GND
            _ => (0.0, 10_000.0),
        };

        let presc = Self::prescaler(adcsra) as f64;
        let t_sample_s: f64 = 1.5 * presc / (f_cpu_hz.max(1) as f64);
        let r_total: f64 = ATMEGA328P_ADC_RMUX_OHM + r_src;
        let tau_s: f64 = r_total * ATMEGA328P_ADC_CSH_F;
        let decay: f64 = (-t_sample_s / tau_s.max(1e-18)).exp();
        let v_sampled = self.v_cap_sh_v + (v_target - self.v_cap_sh_v) * (1.0 - decay);
        self.v_cap_sh_v = v_sampled;

        let refs = (admux >> 6) & 0x03;
        let v_ref = match refs {
            0b00 => v_aref,
            0b01 => v_cc,
            0b11 => ATMEGA328P_BANDGAP_V,
            _ => v_cc,
        }
        .max(1e-3);

        let code = ((v_sampled / v_ref) * 1024.0).floor() as i32;
        let clamped = code.clamp(0, 1023) as u16;
        self.last_result = clamped;
        self.first_conversion_done = true;
        clamped
    }
}

#[derive(Debug, Clone, Default)]
pub struct Timer8State {
    pub presc_accum: u64,
    pub oc_a_out: bool,
    pub oc_b_out: bool,
}

impl Timer8State {
    pub fn divisor(cs_bits: u8) -> Option<u64> {
        match cs_bits & 0x07 {
            0 => None,
            1 => Some(1),
            2 => Some(8),
            3 => Some(64),
            4 => Some(256),
            5 => Some(1024),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Timer16State {
    pub presc_accum: u64,
    pub oc_a_out: bool,
    pub oc_b_out: bool,
    /// Shared 8-bit TEMP register for atomic 16-bit Timer1 reads/writes (ATmega328P §16.3).
    pub temp_reg: u8,
    /// Direction flag for dual-slope Phase-Correct PWM (`true` = counting down `TOP -> 0`).
    pub counting_down: bool,
    /// Previous filtered `ICP1` (PB0) input capture level.
    pub icp1_prev: bool,
    /// 4-cycle noise canceler (`ICNC1`) consecutive sample counter.
    pub icp1_noise_cnt: u8,
    /// Filtered `ICP1` level after optional `ICNC1` qualification.
    pub icp1_filtered: bool,
}

#[derive(Debug, Clone, Default)]
pub struct EepromState {
    /// Remaining CPU cycles before hardware clears EECR[EEMPE] (4-cycle window).
    pub eempe_cycles_remaining: u64,
    /// Suppresses decrement on the exact instruction that armed EEMPE.
    pub eempe_just_armed: bool,
    /// Remaining CPU cycles for an active EEPROM erase/write operation (EECR[EEPE] = 1).
    pub write_cycles_remaining: u64,
}

#[derive(Debug, Clone, Default)]
pub struct UsartState {
    pub tx_log: Vec<u8>,
    pub rx_queue: VecDeque<u8>,
    pub tx_cycles_remaining: u64,
    pub rx_cycles_remaining: u64,
}

#[derive(Debug, Clone, Default)]
pub struct SpiState {
    pub last_tx: Vec<u8>,
    pub rx_queue: VecDeque<u8>,
    pub transfer_cycles_remaining: u64,
    /// When enabled, MOSI loops directly into MISO if `rx_queue` is empty.
    pub loopback: bool,
    /// Armed after reading SPSR with SPIF/WCOL set; cleared on subsequent SPDR access.
    pub spif_clear_armed: bool,
}

impl SpiState {
    /// ATmega328P SPI 8-bit shift duration in CPU cycles from `SPCR[1:0]` & `SPSR[SPI2X]`.
    pub fn transfer_cycles(spcr: u8, spsr: u8) -> u64 {
        let spr = spcr & 0x03;
        let spi2x = (spsr & 0x01) != 0;
        let sck_div = match (spr, spi2x) {
            (0, false) => 4,
            (0, true) => 2,
            (1, false) => 16,
            (1, true) => 8,
            (2, false) => 64,
            (2, true) => 32,
            (3, false) => 128,
            (3, true) => 64,
            _ => 4,
        };
        8 * sck_div
    }
}

#[derive(Debug, Clone, Default)]
pub struct TwiState {
    pub tx_log: Vec<u8>,
    pub rx_queue: VecDeque<u8>,
    /// Virtual 7-bit I2C slave devices (addr -> canned RX bytes & recorded TX log).
    pub slave_rx: BTreeMap<u8, VecDeque<u8>>,
    pub slave_tx: BTreeMap<u8, Vec<u8>>,
    /// Optional MT data byte cap per slave after which subsequent writes receive NACK (0x30).
    pub slave_nack_after: BTreeMap<u8, usize>,
    pub active_addr: Option<u8>,
    pub bus_active: bool,
    pub expecting_addr: bool,
    pub read_mode: bool,
    pub bus_error: bool,
}

#[derive(Debug, Clone, Default)]
pub struct WdtState {
    /// Remaining CPU cycles before hardware clears WDTCSR[WDCE] (4-cycle change window).
    pub wdce_cycles_remaining: u64,
    /// Suppresses decrement on the exact instruction that armed WDCE.
    pub wdce_just_armed: bool,
    /// Remaining CPU cycles until the next Watchdog timeout event.
    pub cycles_remaining: u64,
    /// Configured timeout period in CPU cycles.
    pub period_cycles: u64,
    /// Total Watchdog system resets triggered since construction.
    pub reset_count: u64,
    /// Total WDR instructions executed since construction.
    pub wdr_count: u64,
}

impl WdtState {
    /// ATmega328P Watchdog timeout in CPU cycles from `WDTCSR` (`WDP[3:0]`, nominal 128 kHz WDT osc).
    pub fn timeout_cycles(wdtcsr: u8, f_cpu_hz: u64) -> u64 {
        let wdp = (((wdtcsr & 0x20) >> 2) | (wdtcsr & 0x07)).min(9);
        let wdt_ticks = 2048u64 << wdp;
        ((wdt_ticks as u128 * f_cpu_hz.max(128_000) as u128) / 128_000u128) as u64
    }
}

/// Snapshot of Timer0/1/2 PWM output pin overrides for a single cycle.
#[derive(Debug, Clone, Copy, Default)]
pub struct PwmOverrides {
    pub oc0a_active: bool,
    pub oc0a_level: bool,
    pub oc0b_active: bool,
    pub oc0b_level: bool,
    pub oc1a_active: bool,
    pub oc1a_level: bool,
    pub oc1b_active: bool,
    pub oc1b_level: bool,
    pub oc2a_active: bool,
    pub oc2a_level: bool,
    pub oc2b_active: bool,
    pub oc2b_level: bool,
}
