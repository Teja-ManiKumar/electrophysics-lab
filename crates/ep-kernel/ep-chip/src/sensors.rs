//! WP-10.3 — Sealed 38-module embedded sensor and actuator physics & protocol models.
//!
//! Every module produces deterministic electrical/protocol outputs from physical
//! environment stimuli (`EnvironmentState`) with zero external runtimes and strict
//! fail-closed validation (non-finite stimuli refused, unknown IDs refused, and
//! hazardous relay load voltages without galvanic isolation flagged explicitly).

#![forbid(unsafe_code)]

use crate::peripherals::PeripheralBus;
use serde::{Deserialize, Serialize};
use std::fmt;

/// All 38 sealed WP-10.3 sensor and actuator module identifiers.
pub const ALL_SENSOR_IDS: [&str; 38] = [
    // Analog & Environmental (12)
    "joystick_2axis",
    "ntc_thermistor",
    "ldr_light",
    "mq2_gas",
    "flame_sensor",
    "linear_hall",
    "sound_high_sens",
    "heartbeat_pulse",
    "soil_moisture",
    "rain_sensor",
    "hx711_load_cell",
    "flex_sensor",
    // Digital, Timing & Motion (17)
    "push_button",
    "hcsr04_ultrasonic",
    "ir_receiver",
    "ir_transmitter",
    "laser_transmitter",
    "optical_light_barrier",
    "obstacle_avoidance",
    "line_tracking",
    "reed_switch",
    "pir_motion",
    "digital_hall",
    "vibration_sensor",
    "tilt_switch",
    "rotary_encoder",
    "capacitive_touch",
    "knock_sensor",
    "rcwl0516_radar",
    // Bus & Output (9)
    "ds18b20_temp",
    "dht11_temp_hum",
    "tcs3200_color",
    "rc522_rfid",
    "fingerprint_uart",
    "active_buzzer",
    "passive_buzzer",
    "rgb_led_pwm",
    "relay_module",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SensorError {
    UnknownModule(String),
    NonPhysicalInput(String),
}

impl fmt::Display for SensorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownModule(id) => write!(f, "unknown sensor/actuator module '{id}'"),
            Self::NonPhysicalInput(msg) => write!(f, "non-physical sensor stimulus: {msg}"),
        }
    }
}

impl std::error::Error for SensorError {}

/// Live 3D environment stimuli driving all 38 sensors & actuators.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentState {
    #[serde(default = "d_vcc")]
    pub vcc_v: f64,
    #[serde(default = "d_temp")]
    pub ambient_temp_c: f64,
    #[serde(default = "d_hum")]
    pub humidity_pct: f64,
    #[serde(default = "d_lux")]
    pub light_lux: f64,
    #[serde(default = "d_dist")]
    pub obstacle_cm: f64,
    #[serde(default = "d_mag")]
    pub magnet_mt: f64,
    #[serde(default = "d_gas")]
    pub gas_ppm: f64,
    #[serde(default = "d_force")]
    pub force_g: f64,
    #[serde(default = "d_sound")]
    pub sound_db: f64,
    #[serde(default)]
    pub motion_detected: bool,
    #[serde(default = "d_soil")]
    pub moisture_pct: f64,
    #[serde(default)]
    pub rain_pct: f64,
    #[serde(default)]
    pub flex_deg: f64,
    #[serde(default)]
    pub joystick_x: f64,
    #[serde(default)]
    pub joystick_y: f64,
    #[serde(default)]
    pub button_pressed: bool,
    #[serde(default = "d_bpm")]
    pub heart_bpm: f64,
    #[serde(default)]
    pub flame_detected: bool,
    #[serde(default = "d_line")]
    pub line_dark: bool,
    #[serde(default = "d_ir")]
    pub ir_code: u32,
    #[serde(default)]
    pub encoder_step: i32,
    #[serde(default)]
    pub touch_active: bool,
    #[serde(default)]
    pub vibration_g: f64,
    #[serde(default)]
    pub tilt_deg: f64,
    #[serde(default)]
    pub knock_detected: bool,
    #[serde(default = "d_rgb")]
    pub color_rgb: [u8; 3],
    #[serde(default = "d_uid")]
    pub rfid_uid: [u8; 4],
    #[serde(default = "d_fp")]
    pub fingerprint_id: u16,
    #[serde(default = "d_pwm")]
    pub rgb_pwm: [f64; 3],
    #[serde(default = "d_freq")]
    pub buzzer_freq_hz: f64,
    #[serde(default)]
    pub actuator_on: bool,
    #[serde(default = "d_relay_v")]
    pub relay_load_v: f64,
    #[serde(default = "d_true")]
    pub relay_isolated: bool,
}

fn d_vcc() -> f64 {
    3.3
}
fn d_temp() -> f64 {
    25.0
}
fn d_hum() -> f64 {
    50.0
}
fn d_lux() -> f64 {
    300.0
}
fn d_dist() -> f64 {
    25.0
}
fn d_mag() -> f64 {
    0.0
}
fn d_gas() -> f64 {
    150.0
}
fn d_force() -> f64 {
    500.0
}
fn d_sound() -> f64 {
    45.0
}
fn d_soil() -> f64 {
    40.0
}
fn d_bpm() -> f64 {
    72.0
}
fn d_line() -> bool {
    true
}
fn d_ir() -> u32 {
    0x00FF_A25D
}
fn d_rgb() -> [u8; 3] {
    [180, 90, 45]
}
fn d_uid() -> [u8; 4] {
    [0xDE, 0xAD, 0xBE, 0xEF]
}
fn d_fp() -> u16 {
    1
}
fn d_pwm() -> [f64; 3] {
    [0.8, 0.3, 0.1]
}
fn d_freq() -> f64 {
    1000.0
}
fn d_relay_v() -> f64 {
    12.0
}
fn d_true() -> bool {
    true
}

impl Default for EnvironmentState {
    fn default() -> Self {
        Self {
            vcc_v: d_vcc(),
            ambient_temp_c: d_temp(),
            humidity_pct: d_hum(),
            light_lux: d_lux(),
            obstacle_cm: d_dist(),
            magnet_mt: d_mag(),
            gas_ppm: d_gas(),
            force_g: d_force(),
            sound_db: d_sound(),
            motion_detected: false,
            moisture_pct: d_soil(),
            rain_pct: 0.0,
            flex_deg: 0.0,
            joystick_x: 0.0,
            joystick_y: 0.0,
            button_pressed: false,
            heart_bpm: d_bpm(),
            flame_detected: false,
            line_dark: d_line(),
            ir_code: d_ir(),
            encoder_step: 0,
            touch_active: false,
            vibration_g: 0.0,
            tilt_deg: 0.0,
            knock_detected: false,
            color_rgb: d_rgb(),
            rfid_uid: d_uid(),
            fingerprint_id: d_fp(),
            rgb_pwm: d_pwm(),
            buzzer_freq_hz: d_freq(),
            actuator_on: false,
            relay_load_v: d_relay_v(),
            relay_isolated: true,
        }
    }
}

impl EnvironmentState {
    pub fn validate(&self) -> Result<(), SensorError> {
        let nums = [
            ("vccV", self.vcc_v),
            ("ambientTempC", self.ambient_temp_c),
            ("humidityPct", self.humidity_pct),
            ("lightLux", self.light_lux),
            ("obstacleCm", self.obstacle_cm),
            ("magnetMt", self.magnet_mt),
            ("gasPpm", self.gas_ppm),
            ("forceG", self.force_g),
            ("soundDb", self.sound_db),
            ("moisturePct", self.moisture_pct),
            ("rainPct", self.rain_pct),
            ("flexDeg", self.flex_deg),
            ("joystickX", self.joystick_x),
            ("joystickY", self.joystick_y),
            ("heartBpm", self.heart_bpm),
            ("vibrationG", self.vibration_g),
            ("tiltDeg", self.tilt_deg),
            ("buzzerFreqHz", self.buzzer_freq_hz),
            ("relayLoadV", self.relay_load_v),
        ];
        for (name, v) in nums {
            if !v.is_finite() {
                return Err(SensorError::NonPhysicalInput(format!(
                    "{name} must be finite"
                )));
            }
        }
        if self.vcc_v < 1.8 || self.vcc_v > 5.5 {
            return Err(SensorError::NonPhysicalInput(format!(
                "vccV={} outside 1.8..=5.5 V",
                self.vcc_v
            )));
        }
        if self.ambient_temp_c < -55.0 || self.ambient_temp_c > 150.0 {
            return Err(SensorError::NonPhysicalInput(format!(
                "ambientTempC={} outside -55..=150 C",
                self.ambient_temp_c
            )));
        }
        if self.light_lux < 0.0
            || self.obstacle_cm < 0.0
            || self.gas_ppm < 0.0
            || self.force_g < 0.0
        {
            return Err(SensorError::NonPhysicalInput(
                "negative lux, distance, ppm, or mass not allowed".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SensorEvalResult {
    pub id: String,
    pub name: String,
    pub category: String,
    pub interface: String,
    pub pins: Vec<String>,
    pub analog_v: Option<f64>,
    pub analog_aux_v: Option<f64>,
    pub adc_12bit: Option<u16>,
    pub adc_24bit: Option<i32>,
    pub digital_high: Option<bool>,
    pub quadrature_ab: Option<[u8; 2]>,
    pub echo_us: Option<u32>,
    pub protocol_bytes: Vec<u8>,
    pub readout_summary: String,
    pub safety_warnings: Vec<String>,
    pub citation: String,
}

fn adc12(v: f64, vcc: f64) -> u16 {
    ((v / vcc).clamp(0.0, 1.0) * 4095.0).round() as u16
}

/// Evaluate one of the 38 sealed WP-10.3 modules under `env`.
pub fn evaluate_sensor(
    module_id: &str,
    env: &EnvironmentState,
) -> Result<SensorEvalResult, SensorError> {
    env.validate()?;
    let vcc = env.vcc_v;
    let mut warnings: Vec<String> = Vec::new();

    let res = match module_id {
        // --- 1..12: Analog & Environmental ---
        "joystick_2axis" => {
            let vx = (vcc * (0.5 + 0.5 * env.joystick_x.clamp(-1.0, 1.0))).clamp(0.0, vcc);
            let vy = (vcc * (0.5 + 0.5 * env.joystick_y.clamp(-1.0, 1.0))).clamp(0.0, vcc);
            SensorEvalResult {
                id: module_id.into(),
                name: "Joystick (2-Axis Pot + Switch)".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec![
                    "VCC".into(),
                    "GND".into(),
                    "VRX".into(),
                    "VRY".into(),
                    "SW".into(),
                ],
                analog_v: Some(vx),
                analog_aux_v: Some(vy),
                adc_12bit: Some(adc12(vx, vcc)),
                adc_24bit: None,
                digital_high: Some(!env.button_pressed),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "VRX={vx:.2}V VRY={vy:.2}V SW={}",
                    if env.button_pressed {
                        "PRESSED"
                    } else {
                        "OPEN"
                    }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#joystick_2axis".into(),
            }
        }
        "ntc_thermistor" => {
            // Steinhart-Hart Beta equation: R0=10k @ 298.15K, B=3950K, R_pull=10k
            let t_k = env.ambient_temp_c + 273.15;
            let r_ntc = 10_000.0 * (3950.0 * (1.0 / t_k - 1.0 / 298.15)).exp();
            let v_out = vcc * (r_ntc / (10_000.0 + r_ntc));
            SensorEvalResult {
                id: module_id.into(),
                name: "NTC Thermistor (Steinhart-Hart)".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "T={:.1}C R_ntc={:.0}Ohm V_ao={v_out:.3}V",
                    env.ambient_temp_c, r_ntc
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#ntc_thermistor".into(),
            }
        }
        "ldr_light" => {
            let lux = env.light_lux.max(0.5);
            let r_ldr = 10_000.0 * (10.0 / lux).powf(0.7);
            let v_out = vcc * (10_000.0 / (r_ldr + 10_000.0));
            SensorEvalResult {
                id: module_id.into(),
                name: "LDR Light Sensor (CdS Photoresistor)".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into(), "DO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: Some(lux >= 200.0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "{:.0} lux R_ldr={:.0}Ohm V_ao={v_out:.3}V",
                    env.light_lux, r_ldr
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#ldr_light".into(),
            }
        }
        "mq2_gas" => {
            let ppm = env.gas_ppm.max(10.0);
            let ratio = 10.0_f64.powf(-0.47 * (ppm / 200.0).log10() + 0.35);
            let r_s = 10_000.0 * ratio;
            let v_out = vcc * (5_000.0 / (r_s + 5_000.0));
            SensorEvalResult {
                id: module_id.into(),
                name: "MQ-2 Gas / Smoke Sensor".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into(), "DO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: Some(ppm >= 500.0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("{ppm:.0} ppm Rs={:.0}Ohm V_ao={v_out:.3}V", r_s),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#mq2_gas".into(),
            }
        }
        "flame_sensor" => {
            let v_out = if env.flame_detected { 0.25 } else { vcc * 0.94 };
            SensorEvalResult {
                id: module_id.into(),
                name: "IR Flame Sensor (760-1100 nm)".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into(), "DO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: Some(!env.flame_detected),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("flame={} V_ao={v_out:.2}V", env.flame_detected),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#flame_sensor".into(),
            }
        }
        "linear_hall" => {
            let v_out = (vcc * 0.5 + 0.018 * env.magnet_mt).clamp(0.05, vcc - 0.05);
            SensorEvalResult {
                id: module_id.into(),
                name: "Linear Hall Effect Sensor (49E)".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("B={:.1}mT V_ao={v_out:.3}V", env.magnet_mt),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#linear_hall".into(),
            }
        }
        "sound_high_sens" => {
            let norm = ((env.sound_db - 30.0) / 80.0).clamp(0.0, 1.0);
            let v_out = vcc * (0.1 + 0.85 * norm);
            SensorEvalResult {
                id: module_id.into(),
                name: "High-Sensitivity Sound Sensor (KY-037)".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into(), "DO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: Some(env.sound_db >= 70.0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("{:.1} dB V_ao={v_out:.3}V", env.sound_db),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#sound_high_sens".into(),
            }
        }
        "heartbeat_pulse" => {
            let bpm = env.heart_bpm.clamp(30.0, 220.0);
            let v_out = (vcc * (0.5 + 0.25 * (bpm / 120.0).sin())).clamp(0.1, vcc - 0.1);
            SensorEvalResult {
                id: module_id.into(),
                name: "Heartbeat / Optical Pulse Sensor".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "SIG".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("{bpm:.0} BPM PPG={v_out:.3}V"),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#heartbeat_pulse".into(),
            }
        }
        "soil_moisture" => {
            let m = env.moisture_pct.clamp(0.0, 100.0);
            let v_out = vcc * (1.0 - 0.85 * (m / 100.0));
            SensorEvalResult {
                id: module_id.into(),
                name: "Soil Moisture Sensor".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into(), "DO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: Some(m < 30.0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("Moisture={m:.0}% V_ao={v_out:.3}V"),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#soil_moisture".into(),
            }
        }
        "rain_sensor" => {
            let r = env.rain_pct.clamp(0.0, 100.0);
            let v_out = vcc * (1.0 - 0.88 * (r / 100.0));
            SensorEvalResult {
                id: module_id.into(),
                name: "Rain Drop Detection Sensor".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into(), "DO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: Some(r >= 25.0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("Rain={r:.0}% V_ao={v_out:.3}V"),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#rain_sensor".into(),
            }
        }
        "hx711_load_cell" => {
            // 5 kg load cell (2 mV/V @ 5000 g), Gain = 128 -> +/-20 mV full scale into 24-bit signed ADC
            let v_diff_v = vcc * 0.002 * (env.force_g / 5000.0);
            let full_scale_v = 0.5 * vcc / 128.0;
            let code = ((v_diff_v / full_scale_v).clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
            let b = code.to_be_bytes();
            SensorEvalResult {
                id: module_id.into(),
                name: "HX711 Load Cell (Wheatstone + 24-bit ADC)".into(),
                category: "analog_environmental".into(),
                interface: "hx711_24bit".into(),
                pins: vec!["VCC".into(), "GND".into(), "DT".into(), "SCK".into()],
                analog_v: Some(v_diff_v),
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: Some(code),
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![b[1], b[2], b[3]],
                readout_summary: format!(
                    "{:.1} g V_bridge={:.3}mV ADC24={code}",
                    env.force_g,
                    v_diff_v * 1e3
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#hx711_load_cell".into(),
            }
        }
        "flex_sensor" => {
            let deg = env.flex_deg.clamp(0.0, 120.0);
            let r_flex = 25_000.0 + 65_000.0 * (deg / 90.0);
            let v_out = vcc * (47_000.0 / (r_flex + 47_000.0));
            SensorEvalResult {
                id: module_id.into(),
                name: "Flex / Bend Sensor (2.2 in)".into(),
                category: "analog_environmental".into(),
                interface: "analog".into(),
                pins: vec!["VCC".into(), "GND".into(), "AO".into()],
                analog_v: Some(v_out),
                analog_aux_v: None,
                adc_12bit: Some(adc12(v_out, vcc)),
                adc_24bit: None,
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("Bend={deg:.0}deg R={:.0}Ohm V_ao={v_out:.3}V", r_flex),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#flex_sensor".into(),
            }
        }

        // --- 13..29: Digital, Timing & Motion ---
        "push_button" => SensorEvalResult {
            id: module_id.into(),
            name: "Tactile Push Button (Debounced)".into(),
            category: "digital_timing_motion".into(),
            interface: "digital".into(),
            pins: vec!["VCC".into(), "GND".into(), "OUT".into()],
            analog_v: Some(if env.button_pressed { 0.0 } else { vcc }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(!env.button_pressed),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: vec![],
            readout_summary: format!(
                "Button={}",
                if env.button_pressed {
                    "PRESSED (LOW)"
                } else {
                    "RELEASED (HIGH)"
                }
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#push_button".into(),
        },
        "hcsr04_ultrasonic" => {
            let d_cm = env.obstacle_cm.clamp(2.0, 400.0);
            let c_m_s = 331.3 + 0.606 * env.ambient_temp_c;
            let c_cm_per_us = c_m_s * 1e-4;
            let echo_us = ((2.0 * d_cm) / c_cm_per_us).round() as u32;
            if vcc <= 3.6 {
                warnings.push(
                    "HC-SR04 ECHO outputs 5.0 V logic — use a 1 kOhm / 2 kOhm resistor divider before feeding a 3.3 V MCU GPIO.".into(),
                );
            }
            SensorEvalResult {
                id: module_id.into(),
                name: "HC-SR04 Ultrasonic Distance Sensor".into(),
                category: "digital_timing_motion".into(),
                interface: "echo_timer".into(),
                pins: vec!["VCC".into(), "TRIG".into(), "ECHO".into(), "GND".into()],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(echo_us > 0),
                quadrature_ab: None,
                echo_us: Some(echo_us),
                protocol_bytes: echo_us.to_be_bytes().to_vec(),
                readout_summary: format!("d={d_cm:.1}cm echo={echo_us}us (c={c_m_s:.1}m/s)"),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#hcsr04_ultrasonic".into(),
            }
        }
        "ir_receiver" => {
            let bytes = env.ir_code.to_be_bytes().to_vec();
            SensorEvalResult {
                id: module_id.into(),
                name: "IR Receiver (38 kHz NEC Demodulator)".into(),
                category: "digital_timing_motion".into(),
                interface: "digital".into(),
                pins: vec!["VCC".into(), "GND".into(), "OUT".into()],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(env.ir_code != 0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: bytes,
                readout_summary: format!("NEC=0x{:08X}", env.ir_code),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#ir_receiver".into(),
            }
        }
        "ir_transmitter" => SensorEvalResult {
            id: module_id.into(),
            name: "IR Transmitter (940 nm LED)".into(),
            category: "digital_timing_motion".into(),
            interface: "digital".into(),
            pins: vec!["VCC".into(), "GND".into(), "SIG".into()],
            analog_v: Some(if env.actuator_on { 1.25 } else { 0.0 }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(env.actuator_on),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: env.ir_code.to_be_bytes().to_vec(),
            readout_summary: format!(
                "940nm TX={} code=0x{:08X}",
                if env.actuator_on { "38kHz ON" } else { "IDLE" },
                env.ir_code
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#ir_transmitter".into(),
        },
        "laser_transmitter" => SensorEvalResult {
            id: module_id.into(),
            name: "Laser Transmitter (650 nm 5 mW Diode)".into(),
            category: "digital_timing_motion".into(),
            interface: "digital".into(),
            pins: vec!["VCC".into(), "GND".into(), "SIG".into()],
            analog_v: Some(if env.actuator_on { 2.2 } else { 0.0 }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(env.actuator_on),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: vec![],
            readout_summary: format!(
                "650nm Laser={}",
                if env.actuator_on {
                    "EMITTING (5 mW)"
                } else {
                    "OFF"
                }
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#laser_transmitter".into(),
        },
        "optical_light_barrier" => {
            let blocked = env.obstacle_cm < 5.0;
            SensorEvalResult {
                id: module_id.into(),
                name: "Optical Light Barrier (Photo-Interrupter)".into(),
                category: "digital_timing_motion".into(),
                interface: "digital".into(),
                pins: vec!["VCC".into(), "GND".into(), "OUT".into()],
                analog_v: Some(if blocked { vcc } else { 0.1 }),
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(blocked),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "Beam={}",
                    if blocked {
                        "BLOCKED (HIGH)"
                    } else {
                        "CLEAR (LOW)"
                    }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#optical_light_barrier".into(),
            }
        }
        "obstacle_avoidance" => {
            let near = env.obstacle_cm <= 15.0;
            SensorEvalResult {
                id: module_id.into(),
                name: "IR Obstacle Avoidance Module".into(),
                category: "digital_timing_motion".into(),
                interface: "digital".into(),
                pins: vec!["VCC".into(), "GND".into(), "OUT".into()],
                analog_v: Some(if near { 0.1 } else { vcc }),
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(!near),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "Obstacle={}",
                    if near {
                        "DETECTED (LOW)"
                    } else {
                        "CLEAR (HIGH)"
                    }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#obstacle_avoidance".into(),
            }
        }
        "line_tracking" => SensorEvalResult {
            id: module_id.into(),
            name: "IR Line Tracking Sensor (TCRT5000)".into(),
            category: "digital_timing_motion".into(),
            interface: "digital".into(),
            pins: vec!["VCC".into(), "GND".into(), "OUT".into()],
            analog_v: Some(if env.line_dark { vcc } else { 0.2 }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(env.line_dark),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: vec![],
            readout_summary: format!(
                "Surface={}",
                if env.line_dark {
                    "DARK LINE (HIGH)"
                } else {
                    "WHITE FLOOR (LOW)"
                }
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#line_tracking".into(),
        },
        "reed_switch" => {
            let closed = env.magnet_mt.abs() >= 12.0;
            SensorEvalResult {
                id: module_id.into(),
                name: "Magnetic Reed Switch Module".into(),
                category: "digital_timing_motion".into(),
                interface: "digital".into(),
                pins: vec!["VCC".into(), "GND".into(), "DO".into(), "AO".into()],
                analog_v: Some(if closed { 0.05 } else { vcc }),
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(closed),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "B={:.1}mT Reed={}",
                    env.magnet_mt,
                    if closed { "CLOSED" } else { "OPEN" }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#reed_switch".into(),
            }
        }
        "pir_motion" => SensorEvalResult {
            id: module_id.into(),
            name: "PIR Passive Infrared Motion (HC-SR501)".into(),
            category: "digital_timing_motion".into(),
            interface: "digital".into(),
            pins: vec!["VCC".into(), "OUT".into(), "GND".into()],
            analog_v: Some(if env.motion_detected { 3.3 } else { 0.0 }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(env.motion_detected),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: vec![],
            readout_summary: format!(
                "PIR={}",
                if env.motion_detected {
                    "MOTION HIGH"
                } else {
                    "IDLE LOW"
                }
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#pir_motion".into(),
        },
        "digital_hall" => {
            let latched = env.magnet_mt >= 15.0;
            SensorEvalResult {
                id: module_id.into(),
                name: "Digital Hall Effect Switch (A3144)".into(),
                category: "digital_timing_motion".into(),
                interface: "digital".into(),
                pins: vec!["VCC".into(), "GND".into(), "OUT".into()],
                analog_v: Some(if latched { 0.1 } else { vcc }),
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(!latched),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "B={:.1}mT Hall={}",
                    env.magnet_mt,
                    if latched { "ACTIVE LOW" } else { "HIGH" }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#digital_hall".into(),
            }
        }
        "vibration_sensor" => {
            let trig = env.vibration_g >= 1.5;
            SensorEvalResult {
                id: module_id.into(),
                name: "Vibration Sensor (SW-420)".into(),
                category: "digital_timing_motion".into(),
                interface: "digital".into(),
                pins: vec!["VCC".into(), "GND".into(), "DO".into()],
                analog_v: Some(if trig { vcc } else { 0.0 }),
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(trig),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "{:.2}g Vib={}",
                    env.vibration_g,
                    if trig { "TRIGGERED" } else { "QUIET" }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#vibration_sensor".into(),
            }
        }
        "tilt_switch" => {
            let tilted = env.tilt_deg.abs() >= 45.0;
            SensorEvalResult {
                id: module_id.into(),
                name: "Ball Tilt Switch Module (SW-520D)".into(),
                category: "digital_timing_motion".into(),
                interface: "digital".into(),
                pins: vec!["VCC".into(), "GND".into(), "DO".into()],
                analog_v: Some(if tilted { vcc } else { 0.0 }),
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(tilted),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "Tilt={:.0}deg {}",
                    env.tilt_deg,
                    if tilted { "TILTED" } else { "LEVEL" }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#tilt_switch".into(),
            }
        }
        "rotary_encoder" => {
            let phase = env.encoder_step.rem_euclid(4);
            let ab = match phase {
                0 => [0u8, 0u8],
                1 => [0u8, 1u8],
                2 => [1u8, 1u8],
                _ => [1u8, 0u8],
            };
            SensorEvalResult {
                id: module_id.into(),
                name: "Incremental Rotary Encoder (KY-040)".into(),
                category: "digital_timing_motion".into(),
                interface: "quadrature".into(),
                pins: vec![
                    "VCC".into(),
                    "GND".into(),
                    "CLK".into(),
                    "DT".into(),
                    "SW".into(),
                ],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(!env.button_pressed),
                quadrature_ab: Some(ab),
                echo_us: None,
                protocol_bytes: vec![ab[0], ab[1], u8::from(env.button_pressed)],
                readout_summary: format!(
                    "Step={} A={} B={} SW={}",
                    env.encoder_step,
                    ab[0],
                    ab[1],
                    if env.button_pressed { "DN" } else { "UP" }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#rotary_encoder".into(),
            }
        }
        "capacitive_touch" => SensorEvalResult {
            id: module_id.into(),
            name: "Capacitive Touch Sensor (TTP223)".into(),
            category: "digital_timing_motion".into(),
            interface: "digital".into(),
            pins: vec!["VCC".into(), "GND".into(), "IO".into()],
            analog_v: Some(if env.touch_active { vcc } else { 0.0 }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(env.touch_active),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: vec![],
            readout_summary: format!(
                "Touch={}",
                if env.touch_active {
                    "TOUCHED (HIGH)"
                } else {
                    "IDLE (LOW)"
                }
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#capacitive_touch".into(),
        },
        "knock_sensor" => SensorEvalResult {
            id: module_id.into(),
            name: "Piezo Knock / Impact Sensor (KY-031)".into(),
            category: "digital_timing_motion".into(),
            interface: "digital".into(),
            pins: vec!["VCC".into(), "GND".into(), "SIG".into()],
            analog_v: Some(if env.knock_detected { 0.05 } else { vcc }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(!env.knock_detected),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: vec![],
            readout_summary: format!(
                "Knock={}",
                if env.knock_detected {
                    "IMPACT PULSE"
                } else {
                    "IDLE"
                }
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#knock_sensor".into(),
        },
        "rcwl0516_radar" => SensorEvalResult {
            id: module_id.into(),
            name: "Microwave Doppler Radar (RCWL-0516)".into(),
            category: "digital_timing_motion".into(),
            interface: "digital".into(),
            pins: vec!["VIN".into(), "GND".into(), "OUT".into(), "3V3".into()],
            analog_v: Some(if env.motion_detected { 3.3 } else { 0.0 }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(env.motion_detected),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: vec![],
            readout_summary: format!(
                "3.18GHz Radar={}",
                if env.motion_detected {
                    "TARGET DETECTED"
                } else {
                    "CLEAR"
                }
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#rcwl0516_radar".into(),
        },

        // --- 30..38: Bus & Output ---
        "ds18b20_temp" => {
            let raw_q12_4 = (env.ambient_temp_c * 16.0).round() as i16;
            let [lsb, msb] = raw_q12_4.to_le_bytes();
            let mut scratch = [lsb, msb, 0x4B, 0x46, 0x7F, 0xFF, 0x0C, 0x10, 0x00];
            scratch[8] = PeripheralBus::onewire_crc8(&scratch[..8]);
            SensorEvalResult {
                id: module_id.into(),
                name: "DS18B20 Digital Thermometer (1-Wire)".into(),
                category: "bus_output".into(),
                interface: "onewire".into(),
                pins: vec!["VDD".into(), "DQ".into(), "GND".into()],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: scratch.to_vec(),
                readout_summary: format!(
                    "1-Wire T={:.2}C scratch=[{:02X},{:02X}] CRC=0x{:02X}",
                    f64::from(raw_q12_4) / 16.0,
                    lsb,
                    msb,
                    scratch[8]
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#ds18b20_temp".into(),
            }
        }
        "dht11_temp_hum" => {
            let rh = env.humidity_pct.clamp(20.0, 90.0).round() as u8;
            let tc = env.ambient_temp_c.clamp(0.0, 50.0).round() as u8;
            let chk = rh.wrapping_add(tc);
            let frame = vec![rh, 0, tc, 0, chk];
            SensorEvalResult {
                id: module_id.into(),
                name: "DHT11 Temp & Humidity Sensor".into(),
                category: "bus_output".into(),
                interface: "onewire".into(),
                pins: vec!["VCC".into(), "DATA".into(), "GND".into()],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: frame,
                readout_summary: format!("RH={rh}% T={tc}C chk=0x{chk:02X}"),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#dht11_temp_hum".into(),
            }
        }
        "tcs3200_color" => {
            let scale = (env.light_lux / 300.0).clamp(0.05, 10.0);
            let r16 = ((f64::from(env.color_rgb[0]) * 256.0 * scale).min(65535.0)) as u16;
            let g16 = ((f64::from(env.color_rgb[1]) * 256.0 * scale).min(65535.0)) as u16;
            let b16 = ((f64::from(env.color_rgb[2]) * 256.0 * scale).min(65535.0)) as u16;
            let mut bytes = Vec::with_capacity(6);
            bytes.extend_from_slice(&r16.to_le_bytes());
            bytes.extend_from_slice(&g16.to_le_bytes());
            bytes.extend_from_slice(&b16.to_le_bytes());
            SensorEvalResult {
                id: module_id.into(),
                name: "TCS3200 / TCS34725 Color Sensor (I2C)".into(),
                category: "bus_output".into(),
                interface: "i2c".into(),
                pins: vec!["VCC".into(), "GND".into(), "SDA".into(), "SCL".into()],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: bytes,
                readout_summary: format!("I2C(0x29) R={r16} G={g16} B={b16}"),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#tcs3200_color".into(),
            }
        }
        "rc522_rfid" => {
            let u = env.rfid_uid;
            let bcc = u[0] ^ u[1] ^ u[2] ^ u[3];
            if vcc > 3.6 {
                warnings.push(
                    "RC522_OVER_VOLTAGE: MFRC522 is strictly 3.3 V rated — do not power from 5 V rail.".into(),
                );
            }
            SensorEvalResult {
                id: module_id.into(),
                name: "RC522 13.56 MHz RFID Reader (SPI)".into(),
                category: "bus_output".into(),
                interface: "spi".into(),
                pins: vec![
                    "VCC".into(),
                    "RST".into(),
                    "GND".into(),
                    "MISO".into(),
                    "MOSI".into(),
                    "SCK".into(),
                    "SDA".into(),
                ],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: None,
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![u[0], u[1], u[2], u[3], bcc],
                readout_summary: format!(
                    "SPI UID={:02X}:{:02X}:{:02X}:{:02X} BCC=0x{bcc:02X}",
                    u[0], u[1], u[2], u[3]
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#rc522_rfid".into(),
            }
        }
        "fingerprint_uart" => {
            // AS608 UART acknowledgement frame: 0xEF 0x01 header, addr, PID=0x07, len=7, conf=0x00, pageId, score, checksum
            let id_hi = (env.fingerprint_id >> 8) as u8;
            let id_lo = (env.fingerprint_id & 0xFF) as u8;
            let score = 0x0064u16; // confidence 100
            let sum: u16 = 0x07 + 0x07 + u16::from(id_hi) + u16::from(id_lo) + score;
            let frame = vec![
                0xEF,
                0x01,
                0xFF,
                0xFF,
                0xFF,
                0xFF,
                0x07,
                0x00,
                0x07,
                0x00,
                id_hi,
                id_lo,
                0x00,
                0x64,
                (sum >> 8) as u8,
                (sum & 0xFF) as u8,
            ];
            SensorEvalResult {
                id: module_id.into(),
                name: "Optical Fingerprint Sensor (AS608 UART)".into(),
                category: "bus_output".into(),
                interface: "uart".into(),
                pins: vec!["VCC".into(), "GND".into(), "TX".into(), "RX".into()],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(env.fingerprint_id > 0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: frame,
                readout_summary: format!("UART MATCH ID={} score=100", env.fingerprint_id),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#fingerprint_uart".into(),
            }
        }
        "active_buzzer" => SensorEvalResult {
            id: module_id.into(),
            name: "Active Piezo Buzzer (2.3 kHz)".into(),
            category: "bus_output".into(),
            interface: "output_digital".into(),
            pins: vec!["VCC".into(), "GND".into(), "IO".into()],
            analog_v: Some(if env.actuator_on { vcc } else { 0.0 }),
            analog_aux_v: None,
            adc_12bit: None,
            adc_24bit: None,
            digital_high: Some(env.actuator_on),
            quadrature_ab: None,
            echo_us: None,
            protocol_bytes: vec![],
            readout_summary: format!(
                "Buzzer={}",
                if env.actuator_on {
                    "2300 Hz ON (85 dB)"
                } else {
                    "SILENT"
                }
            ),
            safety_warnings: warnings,
            citation: "09_embedded_sensors_actuators.json#active_buzzer".into(),
        },
        "passive_buzzer" => {
            let hz = env.buzzer_freq_hz.clamp(0.0, 20_000.0);
            SensorEvalResult {
                id: module_id.into(),
                name: "Passive Piezo Buzzer (PWM Tone)".into(),
                category: "bus_output".into(),
                interface: "pwm".into(),
                pins: vec!["VCC".into(), "GND".into(), "SIG".into()],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(hz >= 50.0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!("PWM Tone={hz:.0} Hz"),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#passive_buzzer".into(),
            }
        }
        "rgb_led_pwm" => {
            let r = (env.rgb_pwm[0].clamp(0.0, 1.0) * 100.0).round() as u8;
            let g = (env.rgb_pwm[1].clamp(0.0, 1.0) * 100.0).round() as u8;
            let b = (env.rgb_pwm[2].clamp(0.0, 1.0) * 100.0).round() as u8;
            SensorEvalResult {
                id: module_id.into(),
                name: "RGB LED Module (3-Channel PWM)".into(),
                category: "bus_output".into(),
                interface: "pwm".into(),
                pins: vec!["R".into(), "G".into(), "B".into(), "GND".into()],
                analog_v: None,
                analog_aux_v: None,
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(r > 0 || g > 0 || b > 0),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![r, g, b],
                readout_summary: format!("RGB PWM R={r}% G={g}% B={b}%"),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#rgb_led_pwm".into(),
            }
        }
        "relay_module" => {
            if env.relay_load_v > 48.0 && !env.relay_isolated {
                warnings.push(format!(
                    "MAINS_ISOLATION_WARNING: {:.0} V load switched on COM/NO without galvanic optocoupler isolation (IEC 61010-1 > 48 V limit)!",
                    env.relay_load_v
                ));
            }
            SensorEvalResult {
                id: module_id.into(),
                name: "Electromechanical Relay Module (5 V Coil)".into(),
                category: "bus_output".into(),
                interface: "relay_output".into(),
                pins: vec![
                    "VCC".into(),
                    "GND".into(),
                    "IN".into(),
                    "COM".into(),
                    "NO".into(),
                    "NC".into(),
                ],
                analog_v: Some(if env.actuator_on { 5.0 } else { 0.0 }),
                analog_aux_v: Some(env.relay_load_v),
                adc_12bit: None,
                adc_24bit: None,
                digital_high: Some(env.actuator_on),
                quadrature_ab: None,
                echo_us: None,
                protocol_bytes: vec![],
                readout_summary: format!(
                    "Coil={} Contact={} Load={:.0}V ({})",
                    if env.actuator_on { "ENERGIZED" } else { "OFF" },
                    if env.actuator_on {
                        "COM->NO"
                    } else {
                        "COM->NC"
                    },
                    env.relay_load_v,
                    if env.relay_isolated {
                        "OPTO-ISOLATED"
                    } else {
                        "UNISOLATED"
                    }
                ),
                safety_warnings: warnings,
                citation: "09_embedded_sensors_actuators.json#relay_module".into(),
            }
        }
        other => return Err(SensorError::UnknownModule(other.to_string())),
    };

    Ok(res)
}

/// Evaluate all 38 sealed WP-10.3 modules deterministically under one environment snapshot.
pub fn evaluate_all_sensors(env: &EnvironmentState) -> Result<Vec<SensorEvalResult>, SensorError> {
    env.validate()?;
    let mut out = Vec::with_capacity(ALL_SENSOR_IDS.len());
    for id in ALL_SENSOR_IDS {
        out.push(evaluate_sensor(id, env)?);
    }
    Ok(out)
}
