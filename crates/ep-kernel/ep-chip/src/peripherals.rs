//! WP-10.2 — Standalone, deterministic MCU peripheral bus in Rust.
//!
//! Exposes cycle-accurate memory-mapped peripheral registers (`0x4000_0000..=0x4000_07FF`)
//! to an RV32IM core with zero external emulator dependencies:
//! - GPIO (16 pins, input/output/pull-up, mechanical contact debounce, 3.3 V vs 5 V over-voltage faults)
//! - 12-bit ADC (8 channels coupled directly to `ep-circuit` node voltages)
//! - Hardware PWM (4 channels with exact duty cycle & frequency)
//! - Microsecond Pulse / Echo Timer (trigger + echo capture)
//! - 1-Wire, I2C, SPI, and UART (8N1) deterministic transaction engines
//! - Live serial console capture and protocol logic-analyzer event stream emission.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;

pub const MMIO_BASE: u32 = 0x4000_0000;
pub const MMIO_END: u32 = 0x4000_07FF;

// Memory-mapped register offsets from MMIO_BASE
pub const REG_GPIO_DIR: u32 = 0x4000_0000; // bitmask: 1=output, 0=input
pub const REG_GPIO_OUT: u32 = 0x4000_0004; // output latch bitmask
pub const REG_GPIO_IN: u32 = 0x4000_0008; // debounced input bitmask (RO)
pub const REG_GPIO_PULLUP: u32 = 0x4000_000C; // pull-up bitmask
pub const REG_GPIO_DEBOUNCE: u32 = 0x4000_0010; // debounce window in cycles
pub const REG_GPIO_FAULT: u32 = 0x4000_0014; // over-voltage fault pin bitmask (RO)

pub const REG_ADC_BASE: u32 = 0x4000_0100; // 8 channels @ +0x00..+0x1C (RO 12-bit code)
pub const REG_ADC_FAULT: u32 = 0x4000_0120; // ADC over-voltage fault channel bitmask (RO)

pub const REG_PWM_PERIOD_BASE: u32 = 0x4000_0200; // 4 channels @ +0x00, +0x08, +0x10, +0x18
pub const REG_PWM_DUTY_BASE: u32 = 0x4000_0204; // 4 channels @ +0x04, +0x0C, +0x14, +0x1C

pub const REG_TIMER_CTRL: u32 = 0x4000_0300; // write 1 to emit trigger pulse
pub const REG_TIMER_ECHO_US: u32 = 0x4000_0304; // captured echo width in microseconds (RO)

pub const REG_OW_CMD: u32 = 0x4000_0400; // write byte to 1-Wire bus
pub const REG_OW_RX: u32 = 0x4000_0404; // last 1-Wire read byte (RO)

pub const REG_I2C_ADDR: u32 = 0x4000_0500; // 7-bit slave address
pub const REG_I2C_TX: u32 = 0x4000_0504; // write triggers 1-byte write+read transfer
pub const REG_I2C_RX: u32 = 0x4000_0508; // last read byte from I2C slave (RO)

pub const REG_SPI_CS: u32 = 0x4000_0600; // active chip-select index (0..3)
pub const REG_SPI_TXRX: u32 = 0x4000_0604; // write shifts 1 byte; read returns last MISO byte

pub const REG_UART_TX: u32 = 0x4000_0700; // write low byte transmits 8N1 UART frame
pub const REG_UART_RX: u32 = 0x4000_0704; // read pops next RX byte (or 0xFFFF_FFFF if empty)
pub const REG_UART_BAUD: u32 = 0x4000_0708; // baud rate (default 115200)

pub const DEFAULT_CLOCK_HZ: u64 = 16_000_000;
pub const DEFAULT_GPIO_MAX_V: f64 = 3.3;
pub const GPIO_ABS_TOLERANCE_V: f64 = 0.3; // 3.3 V CMOS absolute max = 3.6 V

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeripheralError {
    UnmappedAddress(u32),
    UnmappedI2cAddress(u8),
    UnmappedSpiDevice(u8),
    OneWireNoPresence,
    InvalidPin(usize),
    InvalidChannel(usize),
    InvalidProgram(String),
    StepLimitExceeded(u64),
}

impl fmt::Display for PeripheralError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnmappedAddress(a) => write!(f, "unmapped MMIO peripheral address 0x{a:08x}"),
            Self::UnmappedI2cAddress(a) => {
                write!(f, "I2C NACK: unmapped 7-bit slave address 0x{a:02x}")
            }
            Self::UnmappedSpiDevice(cs) => write!(f, "SPI refused: unmapped chip-select CS{cs}"),
            Self::OneWireNoPresence => write!(f, "1-Wire bus refused: no device presence pulse"),
            Self::InvalidPin(p) => write!(f, "invalid GPIO pin {p} (valid 0..15)"),
            Self::InvalidChannel(c) => write!(f, "invalid peripheral channel {c}"),
            Self::InvalidProgram(m) => write!(f, "invalid MCU firmware: {m}"),
            Self::StepLimitExceeded(n) => write!(f, "MCU firmware exceeded step limit ({n})"),
        }
    }
}

impl std::error::Error for PeripheralError {}

/// Electrical over-voltage or pin-level safety fault (never silently clamped).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElectricalPinFault {
    pub kind: String,
    pub pin_label: String,
    pub applied_v: f64,
    pub max_safe_v: f64,
    pub message: String,
}

/// Logic-analyzer bus event emitted by peripheral transactions (WP-1.6 stream shape).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusTraceEvent {
    pub t: f64,
    pub channel: String,
    pub value: u8,
    pub edge: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpioMode {
    Input,
    Output,
    InputPullUp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpioPinState {
    pub pin: usize,
    pub mode: GpioMode,
    pub output_high: bool,
    pub raw_input_high: bool,
    pub debounced_high: bool,
    pub stable_cycles: u32,
    pub applied_v: f64,
    pub max_v: f64,
    pub over_voltage: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PwmChannelState {
    pub channel: usize,
    pub period_cycles: u32,
    pub duty_cycles: u32,
    pub duty_ratio: f64,
    pub frequency_hz: f64,
}

/// Deterministic standalone MCU peripheral bus.
#[derive(Debug, Clone)]
pub struct PeripheralBus {
    pub clock_hz: u64,
    pub cycle: u64,
    pub debounce_cycles: u32,
    pub v_ref_v: f64,
    pub gpio: Vec<GpioPinState>,
    pub adc_voltages_v: [f64; 8],
    pub adc_codes: [u16; 8],
    pub adc_fault_mask: u32,
    pub pwm: Vec<PwmChannelState>,
    pub timer_echo_us: u32,
    pub timer_trigger_count: u32,
    pub onewire_devices: BTreeMap<u8, Vec<u8>>,
    pub onewire_last_rx: u8,
    pub i2c_devices: BTreeMap<u8, Vec<u8>>,
    pub i2c_selected_addr: u8,
    pub i2c_last_rx: u8,
    pub spi_devices: BTreeMap<u8, Vec<u8>>,
    pub spi_selected_cs: u8,
    pub spi_mode: u8,
    pub spi_last_rx: u8,
    pub uart_baud: u32,
    pub uart_tx_bytes: Vec<u8>,
    pub uart_rx_queue: VecDeque<u8>,
    pub faults: Vec<ElectricalPinFault>,
    pub trace_events: Vec<BusTraceEvent>,
}

impl Default for PeripheralBus {
    fn default() -> Self {
        Self::new(DEFAULT_CLOCK_HZ, DEFAULT_GPIO_MAX_V)
    }
}

impl PeripheralBus {
    pub fn new(clock_hz: u64, v_ref_v: f64) -> Self {
        let gpio = (0..16)
            .map(|pin| GpioPinState {
                pin,
                mode: GpioMode::Input,
                output_high: false,
                raw_input_high: false,
                debounced_high: false,
                stable_cycles: 0,
                applied_v: 0.0,
                max_v: v_ref_v,
                over_voltage: false,
            })
            .collect();
        let pwm = (0..4)
            .map(|channel| PwmChannelState {
                channel,
                period_cycles: 1000,
                duty_cycles: 0,
                duty_ratio: 0.0,
                frequency_hz: (clock_hz as f64) / 1000.0,
            })
            .collect();
        Self {
            clock_hz: clock_hz.max(1_000),
            cycle: 0,
            debounce_cycles: 4,
            v_ref_v,
            gpio,
            adc_voltages_v: [0.0; 8],
            adc_codes: [0; 8],
            adc_fault_mask: 0,
            pwm,
            timer_echo_us: 0,
            timer_trigger_count: 0,
            onewire_devices: BTreeMap::new(),
            onewire_last_rx: 0,
            i2c_devices: BTreeMap::new(),
            i2c_selected_addr: 0,
            i2c_last_rx: 0,
            spi_devices: BTreeMap::new(),
            spi_selected_cs: 0,
            spi_mode: 0,
            spi_last_rx: 0,
            uart_baud: 115_200,
            uart_tx_bytes: Vec::new(),
            uart_rx_queue: VecDeque::new(),
            faults: Vec::new(),
            trace_events: Vec::new(),
        }
    }

    pub fn time_s(&self) -> f64 {
        (self.cycle as f64) / (self.clock_hz as f64)
    }

    fn emit_event(&mut self, channel: &str, value: u8, edge: &str) {
        if self.trace_events.len() < 4096 {
            self.trace_events.push(BusTraceEvent {
                t: self.time_s(),
                channel: channel.to_string(),
                value,
                edge: edge.to_string(),
            });
        }
    }

    /// Configure a GPIO pin mode and max voltage rating.
    pub fn configure_gpio(
        &mut self,
        pin: usize,
        mode: GpioMode,
        max_v: f64,
    ) -> Result<(), PeripheralError> {
        let p = self
            .gpio
            .get_mut(pin)
            .ok_or(PeripheralError::InvalidPin(pin))?;
        p.mode = mode;
        p.max_v = max_v;
        if mode == GpioMode::InputPullUp && p.applied_v == 0.0 {
            p.raw_input_high = true;
            p.debounced_high = true;
        }
        Ok(())
    }

    /// Apply an external electrical voltage onto a GPIO pin (checks 5 V -> 3.3 V over-voltage).
    pub fn apply_gpio_voltage(
        &mut self,
        pin: usize,
        voltage_v: f64,
    ) -> Result<(), PeripheralError> {
        let (max_v, mode) = {
            let p = self.gpio.get(pin).ok_or(PeripheralError::InvalidPin(pin))?;
            (p.max_v, p.mode)
        };
        let abs_max = max_v + GPIO_ABS_TOLERANCE_V;
        let over = voltage_v > abs_max;
        let logic_high = if mode == GpioMode::InputPullUp && voltage_v < 0.01 {
            false
        } else {
            voltage_v >= max_v * 0.5
        };

        {
            let p = &mut self.gpio[pin];
            p.applied_v = voltage_v;
            if p.raw_input_high != logic_high {
                p.raw_input_high = logic_high;
                p.stable_cycles = 0;
            }
            p.over_voltage = over;
        }

        if over {
            let label = format!("GPIO{pin}");
            let msg = format!(
                "OVER_VOLTAGE_FAULT: {voltage_v:.2} V applied directly to {label} ({max_v:.1} V logic, abs max {abs_max:.1} V) — insert a resistor divider or level shifter"
            );
            if !self
                .faults
                .iter()
                .any(|f| f.kind == "gpio_over_voltage" && f.pin_label == label)
            {
                self.faults.push(ElectricalPinFault {
                    kind: "gpio_over_voltage".into(),
                    pin_label: label,
                    applied_v: voltage_v,
                    max_safe_v: abs_max,
                    message: msg,
                });
            }
        }
        Ok(())
    }

    /// Advance the peripheral bus by `cycles`, updating GPIO mechanical debounce filters.
    pub fn tick(&mut self, cycles: u64) {
        for _ in 0..cycles {
            self.cycle += 1;
            let debounce = self.debounce_cycles;
            let mut transitioned: Vec<(usize, bool)> = Vec::new();
            for p in &mut self.gpio {
                if p.mode == GpioMode::Output {
                    continue;
                }
                if p.raw_input_high != p.debounced_high {
                    p.stable_cycles = p.stable_cycles.saturating_add(1);
                    if p.stable_cycles >= debounce {
                        p.debounced_high = p.raw_input_high;
                        p.stable_cycles = 0;
                        transitioned.push((p.pin, p.debounced_high));
                    }
                } else {
                    p.stable_cycles = 0;
                }
            }
            for (pin, val) in transitioned {
                let ch = format!("GPIO{pin}");
                self.emit_event(&ch, u8::from(val), if val { "rise" } else { "fall" });
            }
        }
    }

    /// Couple an `ep-circuit` analog node voltage to one of the 8 12-bit ADC channels.
    pub fn set_adc_voltage(
        &mut self,
        channel: usize,
        voltage_v: f64,
    ) -> Result<u16, PeripheralError> {
        if channel >= 8 {
            return Err(PeripheralError::InvalidChannel(channel));
        }
        self.adc_voltages_v[channel] = voltage_v;
        let abs_max = self.v_ref_v + GPIO_ABS_TOLERANCE_V;
        if voltage_v > abs_max {
            self.adc_fault_mask |= 1u32 << channel;
            let label = format!("ADC{channel}");
            if !self
                .faults
                .iter()
                .any(|f| f.kind == "adc_over_voltage" && f.pin_label == label)
            {
                self.faults.push(ElectricalPinFault {
                    kind: "adc_over_voltage".into(),
                    pin_label: label.clone(),
                    applied_v: voltage_v,
                    max_safe_v: abs_max,
                    message: format!(
                        "OVER_VOLTAGE_FAULT: {voltage_v:.2} V on {label} exceeds Vref {:.1} V (+0.3 V abs max)",
                        self.v_ref_v
                    ),
                });
            }
            self.adc_codes[channel] = 4095;
            return Ok(4095);
        }
        let ratio = (voltage_v / self.v_ref_v).clamp(0.0, 1.0);
        let code = (ratio * 4095.0).round() as u16;
        self.adc_codes[channel] = code;
        Ok(code)
    }

    /// Configure PWM channel period & duty and emit a logic-analyzer pulse cycle.
    pub fn set_pwm(
        &mut self,
        channel: usize,
        period_cycles: u32,
        duty_cycles: u32,
    ) -> Result<PwmChannelState, PeripheralError> {
        if channel >= self.pwm.len() {
            return Err(PeripheralError::InvalidChannel(channel));
        }
        let period = period_cycles.max(1);
        let duty = duty_cycles.min(period);
        let ratio = (duty as f64) / (period as f64);
        let freq = (self.clock_hz as f64) / (period as f64);
        self.pwm[channel] = PwmChannelState {
            channel,
            period_cycles: period,
            duty_cycles: duty,
            duty_ratio: ratio,
            frequency_hz: freq,
        };
        let ch_name = format!("PWM{channel}");
        self.emit_event(&ch_name, 1, "rise");
        self.cycle += u64::from(duty.max(1));
        self.emit_event(&ch_name, 0, "fall");
        self.cycle += u64::from((period - duty).max(1));
        Ok(self.pwm[channel].clone())
    }

    /// Trigger the microsecond pulse timer and capture a deterministic echo pulse width.
    pub fn trigger_echo_timer(&mut self, echo_us: u32) {
        self.timer_trigger_count += 1;
        self.timer_echo_us = echo_us;
        let ticks_per_us = (self.clock_hz / 1_000_000).max(1);
        self.emit_event("TIMER_TRIG", 1, "rise");
        self.cycle += 10 * ticks_per_us; // 10 us trigger pulse
        self.emit_event("TIMER_TRIG", 0, "fall");
        self.emit_event("TIMER_ECHO", 1, "rise");
        self.cycle += u64::from(echo_us) * ticks_per_us;
        self.emit_event("TIMER_ECHO", 0, "fall");
    }

    /// Register a 1-Wire slave response payload keyed by command byte (e.g. 0xBE scratchpad).
    pub fn attach_onewire_device(&mut self, cmd: u8, response: Vec<u8>) {
        self.onewire_devices.insert(cmd, response);
    }

    /// Execute a deterministic 1-Wire reset + command + read transaction (fail-closed if no slave).
    pub fn onewire_transaction(&mut self, cmd: u8) -> Result<Vec<u8>, PeripheralError> {
        if self.onewire_devices.is_empty() {
            return Err(PeripheralError::OneWireNoPresence);
        }
        let ticks_per_us = (self.clock_hz / 1_000_000).max(1);
        // Reset low (480 us) + presence pulse (60 us)
        self.emit_event("OW_DQ", 0, "fall");
        self.cycle += 480 * ticks_per_us;
        self.emit_event("OW_DQ", 1, "rise");
        self.cycle += 60 * ticks_per_us;
        self.emit_event("OW_DQ", 0, "fall"); // slave presence ACK
        self.cycle += 60 * ticks_per_us;
        self.emit_event("OW_DQ", 1, "rise");

        let resp = self
            .onewire_devices
            .get(&cmd)
            .cloned()
            .ok_or(PeripheralError::OneWireNoPresence)?;
        self.onewire_last_rx = *resp.first().unwrap_or(&0);
        Ok(resp)
    }

    /// Dallas/Maxim 1-Wire CRC-8 (polynomial x^8 + x^5 + x^4 + 1, reflected 0x8C).
    pub fn onewire_crc8(bytes: &[u8]) -> u8 {
        let mut crc = 0u8;
        for &b in bytes {
            let mut cur = b;
            for _ in 0..8 {
                let mix = (crc ^ cur) & 0x01;
                crc >>= 1;
                if mix != 0 {
                    crc ^= 0x8C;
                }
                cur >>= 1;
            }
        }
        crc
    }

    /// Register an I2C slave register file at 7-bit address `addr`.
    pub fn attach_i2c_device(&mut self, addr: u8, registers: Vec<u8>) {
        self.i2c_devices.insert(addr & 0x7F, registers);
    }

    /// Execute a deterministic I2C master write-register + read-bytes transaction (fail-closed on NACK).
    pub fn i2c_transfer(
        &mut self,
        addr: u8,
        reg_offset: u8,
        read_len: usize,
    ) -> Result<Vec<u8>, PeripheralError> {
        let addr7 = addr & 0x7F;
        let regs = self
            .i2c_devices
            .get(&addr7)
            .cloned()
            .ok_or(PeripheralError::UnmappedI2cAddress(addr7))?;
        self.i2c_selected_addr = addr7;

        // START condition (SDA falls while SCL high)
        self.emit_event("I2C_SCL", 1, "rise");
        self.emit_event("I2C_SDA", 0, "fall");
        self.cycle += 40;
        // 8 address+RW clocks
        for bit in (0..8).rev() {
            let b = ((addr7 << 1) >> bit) & 1;
            self.emit_event("I2C_SDA", b, if b == 1 { "rise" } else { "fall" });
            self.emit_event("I2C_SCL", 1, "rise");
            self.cycle += 20;
            self.emit_event("I2C_SCL", 0, "fall");
            self.cycle += 20;
        }
        let mut out = Vec::with_capacity(read_len);
        for i in 0..read_len {
            let idx = (reg_offset as usize + i) % regs.len().max(1);
            out.push(*regs.get(idx).unwrap_or(&0));
        }
        // STOP condition (SDA rises while SCL high)
        self.emit_event("I2C_SCL", 1, "rise");
        self.emit_event("I2C_SDA", 1, "rise");
        self.cycle += 40;
        self.i2c_last_rx = *out.first().unwrap_or(&0);
        Ok(out)
    }

    /// Register an SPI slave MISO response sequence on chip-select `cs` (0..3).
    pub fn attach_spi_device(&mut self, cs: u8, miso_bytes: Vec<u8>) {
        self.spi_devices.insert(cs, miso_bytes);
    }

    /// Execute a deterministic full-duplex SPI transaction (fail-closed on unmapped CS).
    pub fn spi_transfer(&mut self, cs: u8, mosi: &[u8]) -> Result<Vec<u8>, PeripheralError> {
        let slave = self
            .spi_devices
            .get(&cs)
            .cloned()
            .ok_or(PeripheralError::UnmappedSpiDevice(cs))?;
        self.spi_selected_cs = cs;
        self.emit_event("SPI_CS", 0, "fall");
        let mut miso = Vec::with_capacity(mosi.len());
        for (i, &tx) in mosi.iter().enumerate() {
            let rx = *slave.get(i % slave.len().max(1)).unwrap_or(&0);
            for bit in (0..8).rev() {
                let mosi_bit = (tx >> bit) & 1;
                let miso_bit = (rx >> bit) & 1;
                self.emit_event(
                    "SPI_MOSI",
                    mosi_bit,
                    if mosi_bit == 1 { "rise" } else { "fall" },
                );
                self.emit_event(
                    "SPI_MISO",
                    miso_bit,
                    if miso_bit == 1 { "rise" } else { "fall" },
                );
                self.emit_event("SPI_SCK", 1, "rise");
                self.cycle += 4;
                self.emit_event("SPI_SCK", 0, "fall");
                self.cycle += 4;
            }
            miso.push(rx);
            self.spi_last_rx = rx;
        }
        self.emit_event("SPI_CS", 1, "rise");
        Ok(miso)
    }

    /// Transmit one 8N1 UART byte (1 start bit = 0, 8 LSB-first data bits, 1 stop bit = 1).
    pub fn uart_write_byte(&mut self, byte: u8) {
        self.uart_tx_bytes.push(byte);
        let bit_cycles = (self.clock_hz / u64::from(self.uart_baud.max(300))).max(1);
        // Start bit (0)
        self.emit_event("UART_TX", 0, "fall");
        self.cycle += bit_cycles;
        let mut prev = 0u8;
        for bit in 0..8 {
            let v = (byte >> bit) & 1;
            if v != prev {
                self.emit_event("UART_TX", v, if v == 1 { "rise" } else { "fall" });
                prev = v;
            }
            self.cycle += bit_cycles;
        }
        // Stop bit (1)
        if prev != 1 {
            self.emit_event("UART_TX", 1, "rise");
        }
        self.cycle += bit_cycles;
    }

    pub fn uart_write_str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            self.uart_write_byte(b);
        }
    }

    pub fn serial_monitor(&self) -> String {
        String::from_utf8_lossy(&self.uart_tx_bytes).into_owned()
    }

    /// Fail-closed 32-bit MMIO read.
    pub fn mmio_read(&mut self, addr: u32) -> Result<u32, PeripheralError> {
        match addr {
            REG_GPIO_DIR => {
                let mut m = 0u32;
                for p in &self.gpio {
                    if p.mode == GpioMode::Output {
                        m |= 1u32 << p.pin;
                    }
                }
                Ok(m)
            }
            REG_GPIO_OUT => {
                let mut m = 0u32;
                for p in &self.gpio {
                    if p.output_high {
                        m |= 1u32 << p.pin;
                    }
                }
                Ok(m)
            }
            REG_GPIO_IN => {
                let mut m = 0u32;
                for p in &self.gpio {
                    if p.debounced_high {
                        m |= 1u32 << p.pin;
                    }
                }
                Ok(m)
            }
            REG_GPIO_PULLUP => {
                let mut m = 0u32;
                for p in &self.gpio {
                    if p.mode == GpioMode::InputPullUp {
                        m |= 1u32 << p.pin;
                    }
                }
                Ok(m)
            }
            REG_GPIO_DEBOUNCE => Ok(self.debounce_cycles),
            REG_GPIO_FAULT => {
                let mut m = 0u32;
                for p in &self.gpio {
                    if p.over_voltage {
                        m |= 1u32 << p.pin;
                    }
                }
                Ok(m)
            }
            a if (REG_ADC_BASE..REG_ADC_BASE + 32).contains(&a)
                && (a - REG_ADC_BASE).is_multiple_of(4) =>
            {
                let ch = ((a - REG_ADC_BASE) / 4) as usize;
                Ok(u32::from(self.adc_codes[ch]))
            }
            REG_ADC_FAULT => Ok(self.adc_fault_mask),
            a if (REG_PWM_PERIOD_BASE..REG_PWM_PERIOD_BASE + 32).contains(&a)
                && a.is_multiple_of(4) =>
            {
                let offset = (a - REG_PWM_PERIOD_BASE) as usize;
                let ch = offset / 8;
                if offset.is_multiple_of(8) {
                    Ok(self.pwm[ch].period_cycles)
                } else {
                    Ok(self.pwm[ch].duty_cycles)
                }
            }
            REG_TIMER_ECHO_US => Ok(self.timer_echo_us),
            REG_OW_RX => Ok(u32::from(self.onewire_last_rx)),
            REG_I2C_ADDR => Ok(u32::from(self.i2c_selected_addr)),
            REG_I2C_RX => Ok(u32::from(self.i2c_last_rx)),
            REG_SPI_CS => Ok(u32::from(self.spi_selected_cs)),
            REG_SPI_TXRX => Ok(u32::from(self.spi_last_rx)),
            REG_UART_RX => Ok(self
                .uart_rx_queue
                .pop_front()
                .map(u32::from)
                .unwrap_or(u32::MAX)),
            REG_UART_BAUD => Ok(self.uart_baud),
            _ => Err(PeripheralError::UnmappedAddress(addr)),
        }
    }

    /// Fail-closed 32-bit MMIO write.
    pub fn mmio_write(&mut self, addr: u32, val: u32) -> Result<(), PeripheralError> {
        match addr {
            REG_GPIO_DIR => {
                for p in &mut self.gpio {
                    if (val >> p.pin) & 1 == 1 {
                        p.mode = GpioMode::Output;
                    } else if p.mode == GpioMode::Output {
                        p.mode = GpioMode::Input;
                    }
                }
                Ok(())
            }
            REG_GPIO_OUT => {
                let mut changes = Vec::new();
                for p in &mut self.gpio {
                    let next = ((val >> p.pin) & 1) == 1;
                    if p.mode == GpioMode::Output && p.output_high != next {
                        p.output_high = next;
                        changes.push((p.pin, next));
                    }
                }
                for (pin, high) in changes {
                    let ch = format!("GPIO{pin}");
                    self.emit_event(&ch, u8::from(high), if high { "rise" } else { "fall" });
                }
                Ok(())
            }
            REG_GPIO_PULLUP => {
                for p in &mut self.gpio {
                    if p.mode != GpioMode::Output {
                        p.mode = if ((val >> p.pin) & 1) == 1 {
                            GpioMode::InputPullUp
                        } else {
                            GpioMode::Input
                        };
                    }
                }
                Ok(())
            }
            REG_GPIO_DEBOUNCE => {
                self.debounce_cycles = val.max(1);
                Ok(())
            }
            a if (REG_PWM_PERIOD_BASE..REG_PWM_PERIOD_BASE + 32).contains(&a)
                && a.is_multiple_of(4) =>
            {
                let offset = (a - REG_PWM_PERIOD_BASE) as usize;
                let ch = offset / 8;
                if offset.is_multiple_of(8) {
                    let duty = self.pwm[ch].duty_cycles;
                    self.set_pwm(ch, val.max(1), duty)?;
                } else {
                    let period = self.pwm[ch].period_cycles;
                    self.set_pwm(ch, period, val)?;
                }
                Ok(())
            }
            REG_TIMER_CTRL => {
                if val != 0 {
                    let echo = self.timer_echo_us;
                    self.trigger_echo_timer(echo);
                }
                Ok(())
            }
            REG_OW_CMD => {
                self.onewire_transaction((val & 0xFF) as u8)?;
                Ok(())
            }
            REG_I2C_ADDR => {
                self.i2c_selected_addr = (val & 0x7F) as u8;
                Ok(())
            }
            REG_I2C_TX => {
                let addr7 = self.i2c_selected_addr;
                self.i2c_transfer(addr7, (val & 0xFF) as u8, 1)?;
                Ok(())
            }
            REG_SPI_CS => {
                self.spi_selected_cs = (val & 0x03) as u8;
                Ok(())
            }
            REG_SPI_TXRX => {
                let cs = self.spi_selected_cs;
                self.spi_transfer(cs, &[(val & 0xFF) as u8])?;
                Ok(())
            }
            REG_UART_TX => {
                self.uart_write_byte((val & 0xFF) as u8);
                Ok(())
            }
            REG_UART_BAUD => {
                self.uart_baud = val.clamp(300, 2_000_000);
                Ok(())
            }
            _ => Err(PeripheralError::UnmappedAddress(addr)),
        }
    }
}

/// Summary returned after executing RV32IM firmware against the standalone MCU peripheral bus.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McuRunReport {
    pub steps_executed: u64,
    pub total_cycles: u64,
    pub clock_hz: u64,
    pub registers: Vec<u32>,
    pub serial_monitor: String,
    pub adc_codes: Vec<u16>,
    pub pwm_channels: Vec<PwmChannelState>,
    pub gpio_out_mask: u32,
    pub gpio_in_mask: u32,
    pub timer_echo_us: u32,
    pub onewire_last_rx: u8,
    pub i2c_last_rx: u8,
    pub spi_last_rx: u8,
    pub faults: Vec<ElectricalPinFault>,
    pub trace_events: Vec<BusTraceEvent>,
}

/// Cycle-accurate RV32IM + MMIO peripheral bus microcontroller core.
pub struct McuCore {
    pub regs: [u32; 32],
    pub pc: u32,
    pub ram: Vec<u8>,
    pub bus: PeripheralBus,
}

impl McuCore {
    pub fn new(program_words: &[u32], bus: PeripheralBus) -> Self {
        let mut ram = vec![0u8; 16 * 1024];
        for (i, &w) in program_words.iter().enumerate() {
            let off = i * 4;
            if off + 4 <= ram.len() {
                ram[off..off + 4].copy_from_slice(&w.to_le_bytes());
            }
        }
        Self {
            regs: [0u32; 32],
            pc: 0,
            ram,
            bus,
        }
    }

    fn read_word(&mut self, addr: u32) -> Result<u32, PeripheralError> {
        if (MMIO_BASE..=MMIO_END).contains(&addr) {
            return self.bus.mmio_read(addr);
        }
        let idx = addr as usize;
        if addr.is_multiple_of(4) && idx + 4 <= self.ram.len() {
            Ok(u32::from_le_bytes([
                self.ram[idx],
                self.ram[idx + 1],
                self.ram[idx + 2],
                self.ram[idx + 3],
            ]))
        } else {
            Err(PeripheralError::UnmappedAddress(addr))
        }
    }

    fn write_word(&mut self, addr: u32, val: u32) -> Result<(), PeripheralError> {
        if (MMIO_BASE..=MMIO_END).contains(&addr) {
            return self.bus.mmio_write(addr, val);
        }
        let idx = addr as usize;
        if addr.is_multiple_of(4) && idx + 4 <= self.ram.len() {
            self.ram[idx..idx + 4].copy_from_slice(&val.to_le_bytes());
            Ok(())
        } else {
            Err(PeripheralError::UnmappedAddress(addr))
        }
    }

    pub fn run(&mut self, max_steps: u64) -> Result<McuRunReport, PeripheralError> {
        let mut steps = 0u64;
        while steps < max_steps {
            let word = self.read_word(self.pc)?;
            let opcode = word & 0x7F;
            let rd = ((word >> 7) & 0x1F) as usize;
            let funct3 = (word >> 12) & 0x07;
            let rs1 = ((word >> 15) & 0x1F) as usize;
            let rs2 = ((word >> 20) & 0x1F) as usize;
            let funct7 = (word >> 25) & 0x7F;
            let imm_i = ((word as i32) >> 20) as u32;
            let imm_s = (((((word >> 25) & 0x7F) << 5) | ((word >> 7) & 0x1F)) as i32)
                .wrapping_shl(20)
                .wrapping_shr(20) as u32;
            let imm_u = word & 0xFFFF_F000;

            let mut next_pc = self.pc.wrapping_add(4);
            match opcode {
                0x37 => {
                    // LUI
                    if rd != 0 {
                        self.regs[rd] = imm_u;
                    }
                    self.bus.tick(1);
                }
                0x13 => {
                    // OP-IMM (ADDI, ORI, ANDI, SLLI, SRLI)
                    let a = self.regs[rs1];
                    let res = match funct3 {
                        0 => a.wrapping_add(imm_i),
                        6 => a | imm_i,
                        7 => a & imm_i,
                        1 => a << (imm_i & 0x1F),
                        5 => a >> (imm_i & 0x1F),
                        _ => {
                            return Err(PeripheralError::InvalidProgram(format!(
                                "unsupported OP-IMM funct3={funct3}"
                            )))
                        }
                    };
                    if rd != 0 {
                        self.regs[rd] = res;
                    }
                    self.bus.tick(1);
                }
                0x33 => {
                    // OP (ADD, SUB, MUL, OR, AND)
                    let a = self.regs[rs1];
                    let b = self.regs[rs2];
                    let res = match (funct7, funct3) {
                        (0x00, 0) => a.wrapping_add(b),
                        (0x20, 0) => a.wrapping_sub(b),
                        (0x01, 0) => a.wrapping_mul(b),
                        (0x00, 6) => a | b,
                        (0x00, 7) => a & b,
                        _ => {
                            return Err(PeripheralError::InvalidProgram(format!(
                                "unsupported OP funct7={funct7:#x} funct3={funct3}"
                            )))
                        }
                    };
                    if rd != 0 {
                        self.regs[rd] = res;
                    }
                    self.bus.tick(1);
                }
                0x03 => {
                    // LW (funct3 == 2)
                    if funct3 != 2 {
                        return Err(PeripheralError::InvalidProgram("only LW supported".into()));
                    }
                    let addr = self.regs[rs1].wrapping_add(imm_i);
                    let val = self.read_word(addr)?;
                    if rd != 0 {
                        self.regs[rd] = val;
                    }
                    self.bus.tick(2);
                }
                0x23 => {
                    // SW (funct3 == 2)
                    if funct3 != 2 {
                        return Err(PeripheralError::InvalidProgram("only SW supported".into()));
                    }
                    let addr = self.regs[rs1].wrapping_add(imm_s);
                    let val = self.regs[rs2];
                    self.write_word(addr, val)?;
                    self.bus.tick(2);
                }
                0x63 => {
                    // BEQ / BNE
                    let b12 = (word >> 31) & 1;
                    let b11 = (word >> 7) & 1;
                    let b10_5 = (word >> 25) & 0x3F;
                    let b4_1 = (word >> 8) & 0x0F;
                    let raw = (b12 << 12) | (b11 << 11) | (b10_5 << 5) | (b4_1 << 1);
                    let imm_b = (((raw as i32) << 19) >> 19) as u32;
                    let taken = match funct3 {
                        0 => self.regs[rs1] == self.regs[rs2],
                        1 => self.regs[rs1] != self.regs[rs2],
                        _ => false,
                    };
                    if taken {
                        next_pc = self.pc.wrapping_add(imm_b);
                    }
                    self.bus.tick(if taken { 2 } else { 1 });
                }
                0x73 => {
                    // ECALL / EBREAK halt
                    steps += 1;
                    self.bus.tick(1);
                    return Ok(self.snapshot(steps));
                }
                _ => {
                    return Err(PeripheralError::InvalidProgram(format!(
                        "unsupported RV32 opcode 0x{opcode:02x} at pc=0x{:04x}",
                        self.pc
                    )));
                }
            }
            self.regs[0] = 0;
            self.pc = next_pc;
            steps += 1;
        }
        Err(PeripheralError::StepLimitExceeded(max_steps))
    }

    fn snapshot(&mut self, steps: u64) -> McuRunReport {
        let gpio_out_mask = self.bus.mmio_read(REG_GPIO_OUT).unwrap_or(0);
        let gpio_in_mask = self.bus.mmio_read(REG_GPIO_IN).unwrap_or(0);
        McuRunReport {
            steps_executed: steps,
            total_cycles: self.bus.cycle,
            clock_hz: self.bus.clock_hz,
            registers: self.regs.to_vec(),
            serial_monitor: self.bus.serial_monitor(),
            adc_codes: self.bus.adc_codes.to_vec(),
            pwm_channels: self.bus.pwm.clone(),
            gpio_out_mask,
            gpio_in_mask,
            timer_echo_us: self.bus.timer_echo_us,
            onewire_last_rx: self.bus.onewire_last_rx,
            i2c_last_rx: self.bus.i2c_last_rx,
            spi_last_rx: self.bus.spi_last_rx,
            faults: self.bus.faults.clone(),
            trace_events: self.bus.trace_events.clone(),
        }
    }
}

// --- RV32I encoders for deterministic firmware compilation ---
pub fn enc_lui(rd: u32, imm20: u32) -> u32 {
    (imm20 & 0xFFFF_F000) | ((rd & 0x1F) << 7) | 0x37
}
pub fn enc_addi(rd: u32, rs1: u32, imm12: i32) -> u32 {
    (((imm12 as u32) & 0xFFF) << 20) | ((rs1 & 0x1F) << 15) | ((rd & 0x1F) << 7) | 0x13
}
pub fn enc_lw(rd: u32, rs1: u32, imm12: i32) -> u32 {
    (((imm12 as u32) & 0xFFF) << 20) | ((rs1 & 0x1F) << 15) | (2 << 12) | ((rd & 0x1F) << 7) | 0x03
}
pub fn enc_sw(rs1: u32, rs2: u32, imm12: i32) -> u32 {
    let imm = (imm12 as u32) & 0xFFF;
    ((imm >> 5) << 25)
        | ((rs2 & 0x1F) << 20)
        | ((rs1 & 0x1F) << 15)
        | (2 << 12)
        | ((imm & 0x1F) << 7)
        | 0x23
}
pub fn enc_ecall() -> u32 {
    0x0000_0073
}

/// Emit RV32I instructions to load a 32-bit constant into register `rd`.
fn emit_li(out: &mut Vec<u32>, rd: u32, value: u32) {
    let lo = (value & 0xFFF) as i32;
    let lo_signed = if lo >= 0x800 { lo - 0x1000 } else { lo };
    let hi = value.wrapping_sub(lo_signed as u32) & 0xFFFF_F000;
    if hi != 0 {
        out.push(enc_lui(rd, hi));
        if lo_signed != 0 {
            out.push(enc_addi(rd, rd, lo_signed));
        }
    } else {
        out.push(enc_addi(rd, 0, lo_signed));
    }
}

/// Compile Board Studio high-level firmware directives into real RV32I MMIO instructions.
/// Supported statements (one per line, `#` comments ignored):
/// - `GPIO_DIR <mask>`
/// - `GPIO_OUT <mask>`
/// - `ADC_READ <ch>` (stores 12-bit code in x10)
/// - `PWM_SET <ch> <period> <duty>`
/// - `TIMER_TRIG`
/// - `OW_CMD <hex_or_dec>` (stores RX in x11)
/// - `I2C_READ <addr> <reg>` (stores RX in x12)
/// - `SPI_XFER <cs> <byte>` (stores RX in x13)
/// - `UART_PRINT <text>`
pub fn compile_board_firmware(source: &str) -> Result<Vec<u32>, PeripheralError> {
    let mut words = Vec::new();
    // x1 = MMIO_BASE (0x4000_0000)
    emit_li(&mut words, 1, MMIO_BASE);

    let parse_u32 = |s: &str| -> Result<u32, PeripheralError> {
        let t = s.trim();
        if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16)
                .map_err(|_| PeripheralError::InvalidProgram(format!("invalid hex '{t}'")))
        } else {
            t.parse::<u32>()
                .map_err(|_| PeripheralError::InvalidProgram(format!("invalid integer '{t}'")))
        }
    };

    for raw_line in source.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("UART_PRINT ") {
            let msg = rest.trim().trim_matches('"');
            for &b in msg.as_bytes() {
                emit_li(&mut words, 2, u32::from(b));
                words.push(enc_sw(1, 2, (REG_UART_TX - MMIO_BASE) as i32));
            }
            emit_li(&mut words, 2, u32::from(b'\n'));
            words.push(enc_sw(1, 2, (REG_UART_TX - MMIO_BASE) as i32));
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts[0].to_ascii_uppercase().as_str() {
            "GPIO_DIR" if parts.len() == 2 => {
                emit_li(&mut words, 2, parse_u32(parts[1])?);
                words.push(enc_sw(1, 2, (REG_GPIO_DIR - MMIO_BASE) as i32));
            }
            "GPIO_OUT" if parts.len() == 2 => {
                emit_li(&mut words, 2, parse_u32(parts[1])?);
                words.push(enc_sw(1, 2, (REG_GPIO_OUT - MMIO_BASE) as i32));
            }
            "ADC_READ" if parts.len() == 2 => {
                let ch = parse_u32(parts[1])?;
                if ch >= 8 {
                    return Err(PeripheralError::InvalidChannel(ch as usize));
                }
                let off = (REG_ADC_BASE - MMIO_BASE + ch * 4) as i32;
                words.push(enc_lw(10, 1, off));
            }
            "PWM_SET" if parts.len() == 4 => {
                let ch = parse_u32(parts[1])?;
                if ch >= 4 {
                    return Err(PeripheralError::InvalidChannel(ch as usize));
                }
                let period = parse_u32(parts[2])?;
                let duty = parse_u32(parts[3])?;
                let p_off = (REG_PWM_PERIOD_BASE - MMIO_BASE + ch * 8) as i32;
                let d_off = (REG_PWM_DUTY_BASE - MMIO_BASE + ch * 8) as i32;
                emit_li(&mut words, 2, period);
                words.push(enc_sw(1, 2, p_off));
                emit_li(&mut words, 2, duty);
                words.push(enc_sw(1, 2, d_off));
            }
            "TIMER_TRIG" => {
                emit_li(&mut words, 2, 1);
                words.push(enc_sw(1, 2, (REG_TIMER_CTRL - MMIO_BASE) as i32));
                words.push(enc_lw(14, 1, (REG_TIMER_ECHO_US - MMIO_BASE) as i32));
            }
            "OW_CMD" if parts.len() == 2 => {
                emit_li(&mut words, 2, parse_u32(parts[1])?);
                words.push(enc_sw(1, 2, (REG_OW_CMD - MMIO_BASE) as i32));
                words.push(enc_lw(11, 1, (REG_OW_RX - MMIO_BASE) as i32));
            }
            "I2C_READ" if parts.len() == 3 => {
                emit_li(&mut words, 2, parse_u32(parts[1])?);
                words.push(enc_sw(1, 2, (REG_I2C_ADDR - MMIO_BASE) as i32));
                emit_li(&mut words, 2, parse_u32(parts[2])?);
                words.push(enc_sw(1, 2, (REG_I2C_TX - MMIO_BASE) as i32));
                words.push(enc_lw(12, 1, (REG_I2C_RX - MMIO_BASE) as i32));
            }
            "SPI_XFER" if parts.len() == 3 => {
                emit_li(&mut words, 2, parse_u32(parts[1])?);
                words.push(enc_sw(1, 2, (REG_SPI_CS - MMIO_BASE) as i32));
                emit_li(&mut words, 2, parse_u32(parts[2])?);
                words.push(enc_sw(1, 2, (REG_SPI_TXRX - MMIO_BASE) as i32));
                words.push(enc_lw(13, 1, (REG_SPI_TXRX - MMIO_BASE) as i32));
            }
            other => {
                return Err(PeripheralError::InvalidProgram(format!(
                    "unknown or malformed firmware statement '{other}'"
                )));
            }
        }
    }
    words.push(enc_ecall());
    Ok(words)
}
