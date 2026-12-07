//! v9.0 Track 2 — Virtual Hardware Peripherals (SSD1306 128x64 I2C OLED, 74HC595 Shift Register),
//! Board Variants (Uno R3 / Nano / Pro Mini 3.3V), 20-Pin GPIO & 6-Channel PWM Telemetry.

use crate::cpu::{Atmega328p, PortId};
use crate::regs::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Supported ATmega328P board profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardProfile {
    UnoR3,
    Nano,
    ProMini3v3,
}

impl BoardProfile {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.to_ascii_lowercase().as_str() {
            "uno" | "uno_r3" | "arduino_uno" => Ok(Self::UnoR3),
            "nano" | "arduino_nano" => Ok(Self::Nano),
            "pro_mini_3v3" | "promini_3v3" | "pro_mini" => Ok(Self::ProMini3v3),
            other => Err(format!(
                "unsupported boardProfile '{other}' (expected uno_r3|nano|pro_mini_3v3)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnoR3 => "uno_r3",
            Self::Nano => "nano",
            Self::ProMini3v3 => "pro_mini_3v3",
        }
    }

    pub fn f_cpu_hz(self) -> u64 {
        match self {
            Self::UnoR3 | Self::Nano => 16_000_000,
            Self::ProMini3v3 => 8_000_000,
        }
    }

    pub fn nominal_vcc_v(self) -> f64 {
        match self {
            Self::UnoR3 | Self::Nano => 5.0,
            Self::ProMini3v3 => 3.3,
        }
    }
}

/// Canonical Arduino Uno/Nano pin descriptor (`D0..D13`, `A0..A5`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArduinoPinState {
    pub name: String,
    pub port: String,
    pub bit: u8,
    pub mode: String,
    pub is_output: bool,
    pub high: bool,
    pub voltage_v: f64,
    pub pwm_duty: Option<f64>,
}

/// Map `"D0".."D13"` or `"A0".."A5"` (case-insensitive) to `(PortId, bit)`.
pub fn parse_arduino_pin_name(name: &str) -> Option<(PortId, u8)> {
    let up = name.trim().to_ascii_uppercase();
    if let Some(rest) = up.strip_prefix('D') {
        let n: u8 = rest.parse().ok()?;
        return match n {
            0..=7 => Some((PortId::D, n)),
            8..=13 => Some((PortId::B, n - 8)),
            _ => None,
        };
    }
    if let Some(rest) = up.strip_prefix('A') {
        let n: u8 = rest.parse().ok()?;
        return match n {
            0..=5 => Some((PortId::C, n)),
            _ => None,
        };
    }
    None
}

/// Extract active hardware PWM duty cycles (`0.0..=1.0`) for all 6 ATmega328P PWM pins.
pub fn extract_pwm_duties(mcu: &Atmega328p) -> BTreeMap<String, f64> {
    const ADDR_TCCR0A: usize = 0x44;
    const ADDR_OCR0A: usize = 0x47;
    const ADDR_OCR0B: usize = 0x48;
    const ADDR_TCCR1A: usize = 0x80;
    const ADDR_OCR1AL: usize = 0x88;
    const ADDR_OCR1BL: usize = 0x8A;
    const ADDR_TCCR2A: usize = 0xB0;
    const ADDR_OCR2A: usize = 0xB3;
    const ADDR_OCR2B: usize = 0xB4;

    let mut out = BTreeMap::new();
    let ddrb = mcu.data[DDRB];
    let ddrd = mcu.data[DDRD];
    let tccr0a = mcu.data[ADDR_TCCR0A];
    let tccr1a = mcu.data[ADDR_TCCR1A];
    let tccr2a = mcu.data[ADDR_TCCR2A];

    if (tccr0a & 0xC0) != 0 && (ddrd & (1 << 6)) != 0 {
        out.insert("D6".into(), (mcu.data[ADDR_OCR0A] as f64) / 255.0);
    }
    if (tccr0a & 0x30) != 0 && (ddrd & (1 << 5)) != 0 {
        out.insert("D5".into(), (mcu.data[ADDR_OCR0B] as f64) / 255.0);
    }
    if (tccr1a & 0xC0) != 0 && (ddrb & (1 << 1)) != 0 {
        out.insert("D9".into(), (mcu.data[ADDR_OCR1AL] as f64) / 255.0);
    }
    if (tccr1a & 0x30) != 0 && (ddrb & (1 << 2)) != 0 {
        out.insert("D10".into(), (mcu.data[ADDR_OCR1BL] as f64) / 255.0);
    }
    if (tccr2a & 0xC0) != 0 && (ddrb & (1 << 3)) != 0 {
        out.insert("D11".into(), (mcu.data[ADDR_OCR2A] as f64) / 255.0);
    }
    if (tccr2a & 0x30) != 0 && (ddrd & (1 << 3)) != 0 {
        out.insert("D3".into(), (mcu.data[ADDR_OCR2B] as f64) / 255.0);
    }
    out
}

/// Extract canonical electrical state for all 20 Uno/Nano pins (`D0..D13`, `A0..A5`).
pub fn extract_board_pins(mcu: &Atmega328p) -> Vec<ArduinoPinState> {
    let pwm = extract_pwm_duties(mcu);
    let mut pins = Vec::with_capacity(20);

    let specs: [(&str, PortId, u8, usize, &str); 20] = [
        ("D0", PortId::D, 0, 2, "PD0"),
        ("D1", PortId::D, 1, 2, "PD1"),
        ("D2", PortId::D, 2, 2, "PD2"),
        ("D3", PortId::D, 3, 2, "PD3"),
        ("D4", PortId::D, 4, 2, "PD4"),
        ("D5", PortId::D, 5, 2, "PD5"),
        ("D6", PortId::D, 6, 2, "PD6"),
        ("D7", PortId::D, 7, 2, "PD7"),
        ("D8", PortId::B, 0, 0, "PB0"),
        ("D9", PortId::B, 1, 0, "PB1"),
        ("D10", PortId::B, 2, 0, "PB2"),
        ("D11", PortId::B, 3, 0, "PB3"),
        ("D12", PortId::B, 4, 0, "PB4"),
        ("D13", PortId::B, 5, 0, "PB5"),
        ("A0", PortId::C, 0, 1, "PC0"),
        ("A1", PortId::C, 1, 1, "PC1"),
        ("A2", PortId::C, 2, 1, "PC2"),
        ("A3", PortId::C, 3, 1, "PC3"),
        ("A4", PortId::C, 4, 1, "PC4"),
        ("A5", PortId::C, 5, 1, "PC5"),
    ];

    for (name, port, bit, port_idx, port_label) in specs {
        let mode_dbg = format!("{:?}", mcu.pin_electrical_mode(port, bit));
        let is_output = mode_dbg.contains("Output");
        let pwm_duty = pwm.get(name).copied();
        let (high, voltage_v) = if let Some(duty) = pwm_duty {
            (duty >= 0.5, duty * mcu.v_cc_v)
        } else if mode_dbg.contains("OutputHigh") {
            (true, mcu.v_cc_v)
        } else if mode_dbg.contains("OutputLow") {
            (false, 0.0)
        } else if let Some(ext_v) = mcu.ext_pin_v[port_idx][bit as usize] {
            (ext_v >= 0.5 * mcu.v_cc_v, ext_v)
        } else if mode_dbg.contains("Pullup") {
            (true, mcu.v_cc_v)
        } else {
            (false, 0.0)
        };

        pins.push(ArduinoPinState {
            name: name.into(),
            port: port_label.into(),
            bit,
            mode: mode_dbg,
            is_output,
            high,
            voltage_v,
            pwm_duty,
        });
    }
    pins
}

/// Virtual SSD1306 128x64 Monochrome I2C OLED Display (`0x3C`).
#[derive(Debug, Clone)]
pub struct Ssd1306Oled {
    pub addr_7bit: u8,
    pub display_on: bool,
    pub inverted: bool,
    pub contrast: u8,
    /// Addressing mode: 0 = Horizontal, 1 = Vertical, 2 = Page (reset default).
    pub addr_mode: u8,
    pub col: u8,
    pub col_start: u8,
    pub col_end: u8,
    pub page: u8,
    pub page_start: u8,
    pub page_end: u8,
    /// 8 pages x 128 columns = 1024 bytes (bit 0 = top pixel of page).
    pub gddram: Vec<u8>,
    pub dirty: bool,
    pub transactions_received: u64,
}

impl Default for Ssd1306Oled {
    fn default() -> Self {
        Self::new(0x3C)
    }
}

impl Ssd1306Oled {
    pub fn new(addr_7bit: u8) -> Self {
        Self {
            addr_7bit: addr_7bit & 0x7F,
            display_on: false,
            inverted: false,
            contrast: 0x7F,
            addr_mode: 2,
            col: 0,
            col_start: 0,
            col_end: 127,
            page: 0,
            page_start: 0,
            page_end: 7,
            gddram: vec![0u8; 1024],
            dirty: true,
            transactions_received: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.addr_7bit);
    }

    /// Decode one I2C write transaction payload sent to the SSD1306 address (`[ctrl, bytes...]`).
    pub fn feed_packet(&mut self, pkt: &[u8]) {
        if pkt.len() < 2 {
            return;
        }
        self.transactions_received += 1;
        let ctrl = pkt[0];
        let payload = &pkt[1..];

        // D/C# bit (bit 6): 1 = GDDRAM data stream, 0 = command stream
        if (ctrl & 0x40) != 0 {
            for &b in payload {
                let idx = (self.page as usize) * 128 + (self.col as usize);
                if idx < self.gddram.len() {
                    self.gddram[idx] = b;
                }
                match self.addr_mode {
                    0 => {
                        // Horizontal addressing
                        if self.col >= self.col_end {
                            self.col = self.col_start;
                            self.page = if self.page >= self.page_end {
                                self.page_start
                            } else {
                                self.page + 1
                            };
                        } else {
                            self.col += 1;
                        }
                    }
                    1 => {
                        // Vertical addressing
                        if self.page >= self.page_end {
                            self.page = self.page_start;
                            self.col = if self.col >= self.col_end {
                                self.col_start
                            } else {
                                self.col + 1
                            };
                        } else {
                            self.page += 1;
                        }
                    }
                    _ => {
                        // Page addressing (wraps column within current page)
                        self.col = (self.col + 1) & 0x7F;
                    }
                }
            }
            self.dirty = true;
            return;
        }

        // Command stream parser
        let mut i = 0usize;
        while i < payload.len() {
            let cmd = payload[i];
            i += 1;
            match cmd {
                0xAE => {
                    self.display_on = false;
                    self.dirty = true;
                }
                0xAF => {
                    self.display_on = true;
                    self.dirty = true;
                }
                0xA6 => {
                    self.inverted = false;
                    self.dirty = true;
                }
                0xA7 => {
                    self.inverted = true;
                    self.dirty = true;
                }
                0x00..=0x0F => {
                    self.col = (self.col & 0xF0) | (cmd & 0x0F);
                }
                0x10..=0x1F => {
                    self.col = (self.col & 0x0F) | ((cmd & 0x07) << 4);
                }
                0xB0..=0xB7 => {
                    self.page = cmd & 0x07;
                }
                0x20 => {
                    if i < payload.len() {
                        self.addr_mode = payload[i] & 0x03;
                        i += 1;
                    }
                }
                0x21 => {
                    if i + 1 < payload.len() {
                        self.col_start = payload[i] & 0x7F;
                        self.col_end = payload[i + 1] & 0x7F;
                        self.col = self.col_start;
                        i += 2;
                    }
                }
                0x22 => {
                    if i + 1 < payload.len() {
                        self.page_start = payload[i] & 0x07;
                        self.page_end = payload[i + 1] & 0x07;
                        self.page = self.page_start;
                        i += 2;
                    }
                }
                0x81 => {
                    if i < payload.len() {
                        self.contrast = payload[i];
                        i += 1;
                    }
                }
                // Standard 1-argument SSD1306 setup commands
                0x8D | 0xA8 | 0xD3 | 0xD5 | 0xD9 | 0xDA | 0xDB => {
                    if i < payload.len() {
                        i += 1;
                    }
                }
                _ => {}
            }
        }
    }

    pub fn pixel_at(&self, x: usize, y: usize) -> bool {
        if x >= 128 || y >= 64 {
            return false;
        }
        let page = y / 8;
        let bit = y % 8;
        let raw = (self.gddram[page * 128 + x] & (1 << bit)) != 0;
        if self.inverted { !raw } else { raw }
    }

    pub fn lit_pixel_count(&self) -> usize {
        self.gddram.iter().map(|b| b.count_ones() as usize).sum()
    }

    pub fn gddram_base64(&self) -> String {
        encode_base64(&self.gddram)
    }
}

/// Minimal RFC 4648 Base64 encoder for zero-dependency WASM transport.
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}