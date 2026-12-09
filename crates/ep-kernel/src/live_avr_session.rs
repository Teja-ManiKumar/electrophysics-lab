//! v9.0 Track 2 — Persistent Real-Time ATmega328P Session Runtime for WASM & Tauri.
//!
//! Keeps an active `Atmega328p`, virtual SSD1306 128x64 I2C OLED (`0x3C`), 74HC595 SPI latch,
//! and incremental USART0 RX/TX cursors alive across browser animation frames.

use super::live_v6::AvrAdcChannelInput;
use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_avr::regs::{ADCH, ADCL, MCUSR};
use ep_avr::{
    extract_board_pins, extract_pwm_duties, parse_arduino_pin_name, Atmega328p, BoardProfile,
    BodLevel, Ssd1306Oled, StepStatus,
};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

pub struct AvrSession {
    pub id: u64,
    pub profile: BoardProfile,
    pub mcu: Atmega328p,
    pub flash_sha256: Option<String>,
    pub oled: Ssd1306Oled,
    pub usart_tx_cursor: usize,
    pub twi_oled_cursor: usize,
    pub spi_tx_cursor: usize,
    pub shift_reg_byte: u8,
}

static SESSION_STORE: OnceLock<Mutex<Option<AvrSession>>> = OnceLock::new();
static NEXT_SESSION_ID: OnceLock<Mutex<u64>> = OnceLock::new();

fn session_mutex() -> &'static Mutex<Option<AvrSession>> {
    SESSION_STORE.get_or_init(|| Mutex::new(None))
}

fn next_id() -> u64 {
    let m = NEXT_SESSION_ID.get_or_init(|| Mutex::new(0));
    let mut guard = m.lock().unwrap();
    *guard += 1;
    *guard
}

impl AvrSession {
    fn sync_oled_if_transaction_closed(&mut self, force_flush: bool) {
        let addr = self.oled.addr_7bit;
        let in_tx = self.mcu.twi.active_addr == Some(addr);
        if in_tx && !force_flush {
            return;
        }
        if let Some(buf) = self.mcu.twi.slave_tx.get(&addr) {
            if buf.len() > self.twi_oled_cursor {
                let slice = buf[self.twi_oled_cursor..].to_vec();
                self.twi_oled_cursor = buf.len();
                self.oled.feed_packet(&slice);
            }
        }
    }

    fn sync_spi_shift_reg(&mut self) {
        if self.mcu.spi.last_tx.len() > self.spi_tx_cursor {
            if let Some(&last) = self.mcu.spi.last_tx.last() {
                self.shift_reg_byte = last;
            }
            self.spi_tx_cursor = self.mcu.spi.last_tx.len();
        }
    }

    fn build_snapshot(
        &mut self,
        serial_tx_delta: String,
        breakpoint_hit: Option<u16>,
    ) -> serde_json::Value {
        let pins = extract_board_pins(&self.mcu);
        let pwm = extract_pwm_duties(&self.mcu);
        let adc_last = ((self.mcu.data[ADCH] as u16) << 8) | (self.mcu.data[ADCL] as u16);
        let regs: Vec<u8> = (0..32).map(|r| self.mcu.reg(r)).collect();
        let sram_preview: Vec<u8> = self.mcu.data[0x0100..0x0140].to_vec();

        let tx_total_slice = if self.mcu.usart0.tx_log.len() > 4096 {
            &self.mcu.usart0.tx_log[self.mcu.usart0.tx_log.len() - 4096..]
        } else {
            &self.mcu.usart0.tx_log[..]
        };

        let oled_b64 = if self.oled.dirty {
            self.oled.dirty = false;
            Some(self.oled.gddram_base64())
        } else {
            None
        };

        let sim_time_ms = (self.mcu.cycles as f64) / (self.mcu.f_cpu_hz as f64) * 1000.0;

        serde_json::json!({
            "sessionId": self.id,
            "boardProfile": self.profile.as_str(),
            "fCpuHz": self.mcu.f_cpu_hz,
            "vCcV": self.mcu.v_cc_v,
            "flashSha256": self.flash_sha256,
            "cycles": self.mcu.cycles,
            "simTimeMs": sim_time_ms,
            "instructionsExecuted": self.mcu.instructions_executed,
            "halted": self.mcu.halted,
            "breakpointHit": breakpoint_hit,
            "pc": self.mcu.pc,
            "sp": self.mcu.sp(),
            "sreg": self.mcu.sreg(),
            "mcusr": self.mcu.data[MCUSR],
            "registers": regs,
            "sramPreview": sram_preview,
            "serialTxDelta": serial_tx_delta,
            "serialTxTotal": String::from_utf8_lossy(tx_total_slice),
            "pins": pins,
            "pwm": pwm,
            "adcLastCode": adc_last,
            "shiftRegisterByte": self.shift_reg_byte,
            "spiTxCount": self.mcu.spi.last_tx.len(),
            "oled": {
                "addr": self.oled.addr_7bit,
                "displayOn": self.oled.display_on,
                "inverted": self.oled.inverted,
                "width": 128,
                "height": 64,
                "litPixels": self.oled.lit_pixel_count(),
                "transactions": self.oled.transactions_received,
                "gddramBase64": oled_b64,
            },
            "bodEvents": self.mcu.bod_events,
        })
    }
}

pub fn default_board_profile() -> String {
    "uno_r3".to_string()
}

pub fn default_session_step_cycles() -> u64 {
    50_000
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_avr_session_start(
    req: &LiveRequest,
    backend: &str,
    intel_hex: &str,
    board_profile: &str,
    v_cc_v: Option<f64>,
    bod_level_str: &str,
    spi_loopback: bool,
    twi_slaves: &BTreeMap<u8, Vec<u8>>,
) -> LiveResponse {
    let profile = match BoardProfile::parse(board_profile) {
        Ok(p) => p,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                err,
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    };
    let bod_level = match bod_level_str {
        "disabled" => BodLevel::Disabled,
        "1.8" => BodLevel::V1_8,
        "2.7" => BodLevel::V2_7,
        "4.3" => BodLevel::V4_3,
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!("unsupported bodLevel '{other}'"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    };

    let supply_v = v_cc_v.unwrap_or_else(|| profile.nominal_vcc_v());
    if !supply_v.is_finite() || !(0.0..=6.0).contains(&supply_v) {
        return LiveResponse::refused(
            req,
            backend,
            format!("vCcV={supply_v} outside [0.0, 6.0] V"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }

    let mut mcu = Atmega328p::new(profile.f_cpu_hz());
    let flash_sha256 = match mcu.load_intel_hex(intel_hex) {
        Ok(img) => Some(img.sha256),
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    };

    mcu.bod_level = bod_level;
    mcu.v_cc_v = supply_v;
    mcu.v_aref_v = supply_v;
    mcu.set_spi_loopback(spi_loopback);
    // Register virtual SSD1306 128x64 OLED at 0x3C by default
    mcu.register_twi_slave(0x3C, &[]);
    for (&addr, bytes) in twi_slaves {
        mcu.register_twi_slave(addr, bytes);
    }

    let mut session = AvrSession {
        id: next_id(),
        profile,
        mcu,
        flash_sha256,
        oled: Ssd1306Oled::new(0x3C),
        usart_tx_cursor: 0,
        twi_oled_cursor: 0,
        spi_tx_cursor: 0,
        shift_reg_byte: 0,
    };

    let data = session.build_snapshot(String::new(), None);
    let mut guard = session_mutex().lock().unwrap();
    *guard = Some(session);

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-avr/v9-realtime-session",
        None,
        data,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_avr_session_step(
    req: &LiveRequest,
    backend: &str,
    cycles: u64,
    single_step: bool,
    serial_rx: Option<&str>,
    digital_inputs: &BTreeMap<String, Option<bool>>,
    adc_channels: &[AvrAdcChannelInput],
    v_cc_v: Option<f64>,
    breakpoints: &[u16],
) -> LiveResponse {
    if !single_step && (cycles == 0 || cycles > 2_000_000) {
        return LiveResponse::refused(
            req,
            backend,
            format!("cycles={cycles} outside [1, 2_000_000] budget"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }

    let mut guard = session_mutex().lock().unwrap();
    let Some(session) = guard.as_mut() else {
        return LiveResponse::refused(
            req,
            backend,
            "no active AVR session — call avrSessionStart first".into(),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    };

    // 1. Apply supply voltage updates
    if let Some(v) = v_cc_v {
        if !v.is_finite() || !(0.0..=6.0).contains(&v) {
            return LiveResponse::refused(
                req,
                backend,
                format!("vCcV={v} outside [0.0, 6.0] V"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
        session.mcu.update_supply_voltage(v);
    }

    // 2. Apply external digital pin states ("D0".."D13", "A0".."A5")
    for (pin_name, state) in digital_inputs {
        if let Some((port, bit)) = parse_arduino_pin_name(pin_name) {
            let v_opt = state.map(|high| if high { session.mcu.v_cc_v } else { 0.0 });
            session.mcu.set_external_pin_voltage(port, bit, v_opt);
        }
    }

    // 3. Apply external analog ADC inputs
    for ch in adc_channels {
        if ch.channel < 8 && ch.voltage_v.is_finite() && ch.source_impedance_ohm.is_finite() {
            session
                .mcu
                .set_adc_channel(ch.channel, ch.voltage_v, ch.source_impedance_ohm);
        }
    }

    // 4. Push incoming Serial Monitor RX bytes into USART0
    if let Some(rx_str) = serial_rx {
        for &b in rx_str.as_bytes() {
            session.mcu.push_usart_rx(b);
        }
    }

    // 5. Execute either 1 instruction (singleStep) or up to `cycles` with hardware breakpoints
    let mut breakpoint_hit: Option<u16> = None;
    if single_step {
        if !session.mcu.halted {
            if let Err(err) = session.mcu.step() {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("{err}"),
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
            session.sync_oled_if_transaction_closed(false);
        }
    } else {
        let target = session.mcu.cycles.saturating_add(cycles);
        let mut first = true;
        while session.mcu.cycles < target && !session.mcu.halted {
            if !first && !breakpoints.is_empty() && breakpoints.contains(&session.mcu.pc) {
                breakpoint_hit = Some(session.mcu.pc);
                break;
            }
            first = false;
            match session.mcu.step() {
                Ok(StepStatus::BreakHit) => {
                    session.sync_oled_if_transaction_closed(true);
                    break;
                }
                Ok(_) => {
                    session.sync_oled_if_transaction_closed(false);
                }
                Err(err) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("{err}"),
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            }
        }
    }

    session.sync_spi_shift_reg();

    let delta_bytes = if session.mcu.usart0.tx_log.len() > session.usart_tx_cursor {
        let s = session.mcu.usart0.tx_log[session.usart_tx_cursor..].to_vec();
        session.usart_tx_cursor = session.mcu.usart0.tx_log.len();
        s
    } else {
        Vec::new()
    };
    let serial_tx_delta = String::from_utf8_lossy(&delta_bytes).into_owned();
    let data = session.build_snapshot(serial_tx_delta, breakpoint_hit);

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-avr/v9-realtime-session",
        None,
        data,
    )
}

pub fn dispatch_avr_session_reset(req: &LiveRequest, backend: &str) -> LiveResponse {
    let mut guard = session_mutex().lock().unwrap();
    let Some(session) = guard.as_mut() else {
        return LiveResponse::refused(
            req,
            backend,
            "no active AVR session to reset".into(),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    };

    session.mcu.reset(ep_avr::regs::MCUSR_EXTRF);
    session.mcu.cycles = 0;
    session.mcu.instructions_executed = 0;
    session.mcu.usart0.tx_log.clear();
    session.mcu.usart0.rx_queue.clear();
    session.mcu.spi.last_tx.clear();
    session.mcu.twi.tx_log.clear();
    for v in session.mcu.twi.slave_tx.values_mut() {
        v.clear();
    }
    session.mcu.bod_events.clear();
    session.oled.reset();
    session.usart_tx_cursor = 0;
    session.twi_oled_cursor = 0;
    session.spi_tx_cursor = 0;
    session.shift_reg_byte = 0;

    let data = session.build_snapshot(String::new(), None);
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-avr/v9-realtime-session",
        None,
        data,
    )
}
