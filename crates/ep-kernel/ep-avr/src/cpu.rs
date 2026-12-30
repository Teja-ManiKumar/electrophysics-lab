//! Cycle-accurate ATmega328P (AVR8) CPU core, peripherals, interrupts, and brownout detector.

use crate::hex_loader::{parse_intel_hex, FlashImage, HexError, FLASH_WORDS};
use crate::peripherals::{
    gpio_r_on_ohm, AdcState, AnalogChannelInput, BodLevel, BodResetEvent, EepromState,
    PinElectricalMode, PwmOverrides, SpiState, Timer16State, Timer8State, TwiState, UsartState,
    WdtState, ATMEGA328P_PULLUP_OHM,
};
use crate::regs::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PortId {
    B,
    C,
    D,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepStatus {
    Executed { cycles: u64 },
    BreakHit,
    Sleeping { cycles: u64 },
    BrownoutReset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvrError {
    Hex(HexError),
    IllegalOpcode { pc: u16, opcode: u16 },
    FlashOutOfBounds { pc: u16 },
}

impl std::fmt::Display for AvrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AvrError::Hex(e) => write!(f, "hex error: {e}"),
            AvrError::IllegalOpcode { pc, opcode } => {
                write!(
                    f,
                    "illegal/unsupported AVR opcode 0x{opcode:04X} at PC=0x{pc:04X}"
                )
            }
            AvrError::FlashOutOfBounds { pc } => {
                write!(f, "AVR PC 0x{pc:04X} out of 32 KB flash range")
            }
        }
    }
}

impl std::error::Error for AvrError {}

pub struct Atmega328p {
    pub f_cpu_hz: u64,
    pub flash: Vec<u16>,
    pub data: Vec<u8>,
    pub eeprom: Vec<u8>,
    pub pc: u16,
    pub cycles: u64,
    pub instructions_executed: u64,
    pub halted: bool,
    pub v_cc_v: f64,
    pub v_aref_v: f64,
    pub die_temp_c: f64,
    pub bod_level: BodLevel,
    pub bod_events: Vec<BodResetEvent>,
    /// External analog pin voltages for Ports B, C, D (8 pins each).
    pub ext_pin_v: [[Option<f64>; 8]; 3],
    /// Synchronized external PINx input latches (1-cycle synchronizer delay).
    pin_sync: [u8; 3],
    /// 8 analog ADC input channels (A0..A7) with Thevenin source impedance.
    pub adc_inputs: [AnalogChannelInput; 8],
    pub timer0: Timer8State,
    pub timer1: Timer16State,
    pub timer2: Timer8State,
    pub adc: AdcState,
    pub usart0: UsartState,
    pub spi: SpiState,
    pub twi: TwiState,
    pub eeprom_ctrl: EepromState,
    pub wdt: WdtState,
    pub pwm: PwmOverrides,
    sei_delay: bool,
}

impl Default for Atmega328p {
    fn default() -> Self {
        Self::new(16_000_000)
    }
}

impl Atmega328p {
    pub fn new(f_cpu_hz: u64) -> Self {
        let mut mcu = Self {
            f_cpu_hz,
            flash: vec![0xFFFF; FLASH_WORDS],
            data: vec![0; DATA_SPACE_SIZE],
            eeprom: vec![0xFF; 1024],
            pc: 0,
            cycles: 0,
            instructions_executed: 0,
            halted: false,
            v_cc_v: 5.0,
            v_aref_v: 5.0,
            die_temp_c: 25.0,
            bod_level: BodLevel::V4_3,
            bod_events: Vec::new(),
            ext_pin_v: [[None; 8]; 3],
            pin_sync: [0; 3],
            adc_inputs: [AnalogChannelInput::default(); 8],
            timer0: Timer8State::default(),
            timer1: Timer16State::default(),
            timer2: Timer8State::default(),
            adc: AdcState::default(),
            usart0: UsartState::default(),
            spi: SpiState::default(),
            twi: TwiState::default(),
            eeprom_ctrl: EepromState::default(),
            wdt: WdtState::default(),
            pwm: PwmOverrides::default(),
            sei_delay: false,
        };
        mcu.reset(MCUSR_PORF);
        mcu
    }

    pub fn reset(&mut self, mcusr_flag: u8) {
        self.data.fill(0);
        self.pc = 0;
        self.halted = false;
        self.sei_delay = false;
        self.set_sp(RAM_END);
        self.data[MCUSR] = mcusr_flag;
        // USART0 UDRE0 = 1 (data register empty ready for TX)
        self.data[UCSR0A] = 1 << 5;
        // TWI TWSR idle state = 0xF8 (ATmega328P datasheet §22.9.2)
        self.data[TWSR] = 0xF8;
        self.timer0 = Timer8State::default();
        self.timer1 = Timer16State::default();
        self.timer2 = Timer8State::default();
        self.adc = AdcState::default();
        self.eeprom_ctrl = EepromState::default();
        self.twi.active_addr = None;
        self.twi.bus_active = false;
        self.twi.expecting_addr = false;
        self.twi.read_mode = false;
        self.twi.bus_error = false;
        let prev_wdt_resets = self.wdt.reset_count;
        let prev_wdr_count = self.wdt.wdr_count;
        self.wdt = WdtState {
            reset_count: prev_wdt_resets,
            wdr_count: prev_wdr_count,
            ..WdtState::default()
        };
        if (mcusr_flag & MCUSR_WDRF) != 0 {
            // Datasheet §10.9.2: WDRF forces WDE=1 until software clears WDRF
            self.data[WDTCSR] = 1 << 3;
            let period = WdtState::timeout_cycles(self.data[WDTCSR], self.f_cpu_hz);
            self.wdt.period_cycles = period;
            self.wdt.cycles_remaining = period;
        }
        self.pwm = PwmOverrides::default();
    }

    pub fn load_words(&mut self, base_word: u16, words: &[u16]) {
        for (i, &w) in words.iter().enumerate() {
            let idx = (base_word as usize) + i;
            if idx < self.flash.len() {
                self.flash[idx] = w;
            }
        }
    }

    pub fn load_intel_hex(&mut self, hex_str: &str) -> Result<FlashImage, AvrError> {
        let img = parse_intel_hex(hex_str).map_err(AvrError::Hex)?;
        self.flash = img.words.clone();
        self.reset(MCUSR_PORF);
        Ok(img)
    }

    pub fn reg(&self, r: usize) -> u8 {
        self.data[r & 0x1F]
    }

    pub fn set_reg(&mut self, r: usize, val: u8) {
        self.data[r & 0x1F] = val;
    }

    pub fn sreg(&self) -> u8 {
        self.data[SREG]
    }

    pub fn set_sreg(&mut self, val: u8) {
        self.data[SREG] = val;
    }

    pub fn flag(&self, bit: u8) -> bool {
        (self.data[SREG] & (1 << bit)) != 0
    }

    pub fn set_flag(&mut self, bit: u8, on: bool) {
        if on {
            self.data[SREG] |= 1 << bit;
        } else {
            self.data[SREG] &= !(1 << bit);
        }
    }

    pub fn sp(&self) -> u16 {
        ((self.data[SPH] as u16) << 8) | (self.data[SPL] as u16)
    }

    pub fn set_sp(&mut self, val: u16) {
        self.data[SPL] = (val & 0xFF) as u8;
        self.data[SPH] = ((val >> 8) & 0xFF) as u8;
    }

    fn read_pair(&self, lo_reg: usize) -> u16 {
        ((self.data[lo_reg + 1] as u16) << 8) | (self.data[lo_reg] as u16)
    }

    fn write_pair(&mut self, lo_reg: usize, val: u16) {
        self.data[lo_reg] = (val & 0xFF) as u8;
        self.data[lo_reg + 1] = ((val >> 8) & 0xFF) as u8;
    }

    fn push_byte(&mut self, b: u8) {
        let sp = self.sp() as usize;
        if sp < self.data.len() {
            self.data[sp] = b;
        }
        self.set_sp(self.sp().wrapping_sub(1));
    }

    fn pop_byte(&mut self) -> u8 {
        let sp = self.sp().wrapping_add(1);
        self.set_sp(sp);
        if (sp as usize) < self.data.len() {
            self.data[sp as usize]
        } else {
            0
        }
    }

    fn push_pc(&mut self, ret_pc: u16) {
        self.push_byte((ret_pc & 0xFF) as u8);
        self.push_byte(((ret_pc >> 8) & 0xFF) as u8);
    }

    fn pop_pc(&mut self) -> u16 {
        let hi = self.pop_byte() as u16;
        let lo = self.pop_byte() as u16;
        (hi << 8) | lo
    }

    /// Physical drive mode of any ATmega328P GPIO pin for `ep-mixed` DAC stamping.
    pub fn pin_electrical_mode(&self, port: PortId, bit: u8) -> PinElectricalMode {
        let (ddr_addr, port_addr) = match port {
            PortId::B => (DDRB, PORTB),
            PortId::C => (DDRC, PORTC),
            PortId::D => (DDRD, PORTD),
        };
        let mask = 1u8 << (bit & 7);
        let is_out = (self.data[ddr_addr] & mask) != 0;
        let mut out_val = (self.data[port_addr] & mask) != 0;

        // Hardware timer PWM alternate-function pin override when DDR=1.
        if is_out {
            match (port, bit) {
                (PortId::D, 6) if self.pwm.oc0a_active => out_val = self.pwm.oc0a_level,
                (PortId::D, 5) if self.pwm.oc0b_active => out_val = self.pwm.oc0b_level,
                (PortId::B, 1) if self.pwm.oc1a_active => out_val = self.pwm.oc1a_level,
                (PortId::B, 2) if self.pwm.oc1b_active => out_val = self.pwm.oc1b_level,
                (PortId::B, 3) if self.pwm.oc2a_active => out_val = self.pwm.oc2a_level,
                (PortId::D, 3) if self.pwm.oc2b_active => out_val = self.pwm.oc2b_level,
                _ => {}
            }
            let r_on = gpio_r_on_ohm(self.v_cc_v, self.die_temp_c);
            if out_val {
                PinElectricalMode::OutputHigh { r_on_ohm: r_on }
            } else {
                PinElectricalMode::OutputLow { r_on_ohm: r_on }
            }
        } else {
            let pud = (self.data[MCUCR] & (1 << 4)) != 0;
            if !pud && out_val {
                PinElectricalMode::InputPullUp {
                    r_pullup_ohm: ATMEGA328P_PULLUP_OHM,
                }
            } else {
                PinElectricalMode::InputHighZ
            }
        }
    }

    pub fn set_external_pin_voltage(&mut self, port: PortId, bit: u8, v: Option<f64>) {
        let idx = match port {
            PortId::B => 0,
            PortId::C => 1,
            PortId::D => 2,
        };
        self.ext_pin_v[idx][(bit & 7) as usize] = v;
    }

    pub fn set_adc_channel(&mut self, ch: usize, voltage_v: f64, source_impedance_ohm: f64) {
        if ch < 8 {
            self.adc_inputs[ch] = AnalogChannelInput {
                voltage_v,
                source_impedance_ohm,
            };
        }
    }

    /// Enable or disable hardware SPI MOSI->MISO loopback for self-test & shift-register verification.
    pub fn set_spi_loopback(&mut self, enabled: bool) {
        self.spi.loopback = enabled;
    }

    /// Register a virtual 7-bit I2C (TWI) slave device with preloaded response bytes for SLA+R.
    pub fn register_twi_slave(&mut self, addr_7bit: u8, rx_bytes: &[u8]) {
        let entry = self.twi.slave_rx.entry(addr_7bit & 0x7F).or_default();
        entry.extend(rx_bytes.iter().copied());
        self.twi.slave_tx.entry(addr_7bit & 0x7F).or_default();
    }

    /// Configure a registered virtual TWI slave to NACK (0x30) MT writes after `ack_limit` bytes.
    pub fn set_twi_slave_nack_after(&mut self, addr_7bit: u8, ack_limit: usize) {
        self.twi
            .slave_nack_after
            .insert(addr_7bit & 0x7F, ack_limit);
    }

    /// Inject a TWI illegal START/STOP bus error (`TWSR = 0x00`, `TWINT = 1`).
    /// Software recovers by writing `TWINT | TWSTO | TWEN` to `TWCR`.
    pub fn inject_twi_bus_error(&mut self) {
        self.twi.bus_error = true;
        self.twi.bus_active = false;
        self.twi.active_addr = None;
        self.twi.expecting_addr = false;
        self.twi.read_mode = false;
        let presc = self.data[TWSR] & 0x03;
        self.data[TWSR] = presc; // status bits 7:3 = 0x00 (Bus Error)
        self.data[TWCR] |= 1 << 7; // TWINT
    }

    /// Set analog voltage and Thevenin source impedance on an ADC channel (A0..A7).
    pub fn set_adc_input(&mut self, channel: usize, voltage_v: f64, source_impedance_ohm: f64) {
        if channel < self.adc_inputs.len() {
            self.adc_inputs[channel].voltage_v = voltage_v;
            self.adc_inputs[channel].source_impedance_ohm = source_impedance_ohm.max(0.0);
        }
    }

    pub fn push_usart_rx(&mut self, byte: u8) {
        self.usart0.rx_queue.push_back(byte);
        self.data[UCSR0A] |= 1 << 7; // RXC0
    }

    /// Update supply voltage; triggers authentic hardware brownout reset if below BODLEVEL.
    pub fn update_supply_voltage(&mut self, v_cc_v: f64) -> bool {
        self.v_cc_v = v_cc_v;
        if let Some(th) = self.bod_level.threshold_v() {
            if v_cc_v < th {
                self.bod_events.push(BodResetEvent {
                    cycle: self.cycles,
                    v_cc_v,
                    threshold_v: th,
                });
                self.reset(MCUSR_BORF);
                return true;
            }
        }
        false
    }

    pub fn read_data(&mut self, addr: usize) -> u8 {
        match addr {
            PINB => self.compute_pin_read(PortId::B, 0, DDRB, PORTB),
            PINC => self.compute_pin_read(PortId::C, 1, DDRC, PORTC),
            PIND => self.compute_pin_read(PortId::D, 2, DDRD, PORTD),
            // Timer1 16-bit atomic reads via shared TEMP register (ATmega328P §16.3)
            TCNT1L => {
                self.timer1.temp_reg = self.data[TCNT1H];
                self.data[TCNT1L]
            }
            TCNT1H => self.timer1.temp_reg,
            ICR1L => {
                self.timer1.temp_reg = self.data[ICR1H];
                self.data[ICR1L]
            }
            ICR1H => self.timer1.temp_reg,
            ADCL => {
                self.adc.latched_low_read = true;
                self.data[ADCL]
            }
            ADCH => {
                self.adc.latched_low_read = false;
                self.data[ADCH]
            }
            UDR0 => {
                if let Some(b) = self.usart0.rx_queue.pop_front() {
                    if self.usart0.rx_queue.is_empty() {
                        self.data[UCSR0A] &= !(1 << 7);
                    }
                    b
                } else {
                    0
                }
            }
            SPSR => {
                let spsr = self.data[SPSR];
                if (spsr & ((1 << 7) | (1 << 6))) != 0 {
                    self.spi.spif_clear_armed = true;
                }
                spsr
            }
            SPDR => {
                if self.spi.spif_clear_armed {
                    self.data[SPSR] &= !((1 << 7) | (1 << 6));
                    self.spi.spif_clear_armed = false;
                }
                self.data[SPDR]
            }
            _ => {
                if addr < self.data.len() {
                    self.data[addr]
                } else {
                    0
                }
            }
        }
    }

    fn compute_pin_read(&self, port: PortId, p_idx: usize, ddr_a: usize, port_a: usize) -> u8 {
        let mut val = 0u8;
        for b in 0..8u8 {
            let mask = 1u8 << b;
            let bit_hi = if (self.data[ddr_a] & mask) != 0 {
                matches!(
                    self.pin_electrical_mode(port, b),
                    PinElectricalMode::OutputHigh { .. }
                )
            } else {
                (self.pin_sync[p_idx] & mask) != 0
            };
            if bit_hi {
                val |= mask;
            }
        }
        let _ = port_a;
        val
    }

    fn latch_pin_synchronizers(&mut self) {
        let ports = [
            (0usize, DDRB, PORTB),
            (1usize, DDRC, PORTC),
            (2usize, DDRD, PORTD),
        ];
        let v_th = 0.5 * self.v_cc_v;
        let pud = (self.data[MCUCR] & (1 << 4)) != 0;
        for (p_idx, ddr_a, port_a) in ports {
            let mut latched = 0u8;
            for b in 0..8u8 {
                let mask = 1u8 << b;
                let hi = if let Some(v_ext) = self.ext_pin_v[p_idx][b as usize] {
                    v_ext >= v_th
                } else if (self.data[ddr_a] & mask) != 0 {
                    (self.data[port_a] & mask) != 0
                } else {
                    !pud && (self.data[port_a] & mask) != 0
                };
                if hi {
                    latched |= mask;
                }
            }
            self.pin_sync[p_idx] = latched;
        }
    }

    pub fn write_data(&mut self, addr: usize, val: u8) {
        match addr {
            // Real ATmega328P hardware behavior: writing 1 to PINx toggles PORTx!
            PINB => self.data[PORTB] ^= val,
            PINC => self.data[PORTC] ^= val,
            PIND => self.data[PORTD] ^= val,
            // Write-1-to-clear interrupt flag registers
            TIFR0 => self.data[TIFR0] &= !val,
            TIFR1 => self.data[TIFR1] &= !val,
            TIFR2 => self.data[TIFR2] &= !val,
            EIFR => self.data[EIFR] &= !val,
            PCIFR => self.data[PCIFR] &= !val,
            // Timer1 16-bit atomic writes via shared TEMP register (ATmega328P §16.3)
            TCNT1H | OCR1AH | OCR1BH | ICR1H => {
                self.timer1.temp_reg = val;
            }
            TCNT1L => {
                self.data[TCNT1L] = val;
                self.data[TCNT1H] = self.timer1.temp_reg;
            }
            OCR1AL => {
                self.data[OCR1AL] = val;
                self.data[OCR1AH] = self.timer1.temp_reg;
            }
            OCR1BL => {
                self.data[OCR1BL] = val;
                self.data[OCR1BH] = self.timer1.temp_reg;
            }
            ICR1L => {
                self.data[ICR1L] = val;
                self.data[ICR1H] = self.timer1.temp_reg;
            }
            EEARH => {
                // ATmega328P has 1024 bytes of EEPROM (10-bit address: EEARH[1:0])
                self.data[EEARH] = val & 0x03;
            }
            EECR => {
                let busy = self.eeprom_ctrl.write_cycles_remaining > 0;
                // Bits 5:3 (EEPM1, EEPM0, EERIE) are software-writable; bits 7:6 are reserved (0).
                let mut next_eecr = (self.data[EECR] & 0x06) | (val & 0x38);
                let req_eere = (val & (1 << 0)) != 0;
                let req_eepe = (val & (1 << 1)) != 0;
                let req_eempe = (val & (1 << 2)) != 0;

                if !busy {
                    if req_eempe && !req_eepe {
                        next_eecr |= 1 << 2;
                        self.eeprom_ctrl.eempe_cycles_remaining = 4;
                        self.eeprom_ctrl.eempe_just_armed = true;
                    }
                    if req_eepe
                        && (self.data[EECR] & (1 << 2)) != 0
                        && self.eeprom_ctrl.eempe_cycles_remaining > 0
                    {
                        let ee_addr = ((((self.data[EEARH] & 0x03) as usize) << 8)
                            | (self.data[EEARL] as usize))
                            & 0x3FF;
                        let eepm = (next_eecr >> 4) & 0x03;
                        match eepm {
                            0b00 => {
                                // Atomic Erase and Write (3.4 ms)
                                self.eeprom[ee_addr] = self.data[EEDR];
                                self.eeprom_ctrl.write_cycles_remaining =
                                    ((self.f_cpu_hz as f64) * 3.4e-3).round().max(1.0) as u64;
                                next_eecr |= 1 << 1;
                            }
                            0b01 => {
                                // Erase Only (1.8 ms)
                                self.eeprom[ee_addr] = 0xFF;
                                self.eeprom_ctrl.write_cycles_remaining =
                                    ((self.f_cpu_hz as f64) * 1.8e-3).round().max(1.0) as u64;
                                next_eecr |= 1 << 1;
                            }
                            0b10 => {
                                // Write Only (1.8 ms): clears programmed 0 bits without erasing
                                self.eeprom[ee_addr] &= self.data[EEDR];
                                self.eeprom_ctrl.write_cycles_remaining =
                                    ((self.f_cpu_hz as f64) * 1.8e-3).round().max(1.0) as u64;
                                next_eecr |= 1 << 1;
                            }
                            _ => {}
                        }
                        // EEMPE is cleared once write commences
                        next_eecr &= !(1 << 2);
                        self.eeprom_ctrl.eempe_cycles_remaining = 0;
                        self.eeprom_ctrl.eempe_just_armed = false;
                    } else if req_eere {
                        // Synchronous EEPROM read (EERE clears immediately)
                        let ee_addr = ((((self.data[EEARH] & 0x03) as usize) << 8)
                            | (self.data[EEARL] as usize))
                            & 0x3FF;
                        self.data[EEDR] = self.eeprom[ee_addr];
                    }
                }
                self.data[EECR] = next_eecr;
            }
            ADCSRA => {
                // Bit 4 (ADIF) is write-1-to-clear
                let prev_adif = self.data[ADCSRA] & (1 << 4);
                let new_adif = if (val & (1 << 4)) != 0 { 0 } else { prev_adif };
                if (val & (1 << 7)) == 0 {
                    // Disabling ADEN resets first-conversion 25-clock behavior per datasheet.
                    self.adc.first_conversion_done = false;
                    self.adc.converting = false;
                    self.adc.cycles_remaining = 0;
                }
                let start = (val & (1 << 7)) != 0 && (val & (1 << 6)) != 0 && !self.adc.converting;
                self.data[ADCSRA] = (val & !(1 << 4)) | new_adif;
                if start {
                    self.adc.start_conversion(self.data[ADCSRA]);
                }
            }
            WDTCSR => {
                let prev = self.data[WDTCSR];
                let wdif = if (val & (1 << 7)) != 0 {
                    0
                } else {
                    prev & (1 << 7)
                };
                let wdrf_set = (self.data[MCUSR] & MCUSR_WDRF) != 0;
                // Arming 4-cycle WDCE window: writing WDCE=1 and WDE=1
                if (val & ((1 << 4) | (1 << 3))) == ((1 << 4) | (1 << 3))
                    && self.wdt.wdce_cycles_remaining == 0
                {
                    let next = (prev & 0x27) | wdif | (val & (1 << 6)) | (1 << 4) | (1 << 3);
                    self.data[WDTCSR] = next;
                    self.wdt.wdce_cycles_remaining = 4;
                    self.wdt.wdce_just_armed = true;
                } else if self.wdt.wdce_cycles_remaining > 0 {
                    // Within 4-cycle WDCE change window: allow changing WDE and WDP[3:0]
                    let mut next = (val & 0x6F) | wdif;
                    if wdrf_set {
                        next |= 1 << 3;
                    }
                    self.data[WDTCSR] = next;
                    self.wdt.wdce_cycles_remaining = 0;
                    self.wdt.wdce_just_armed = false;
                    if (next & ((1 << 6) | (1 << 3))) != 0 {
                        let period = WdtState::timeout_cycles(next, self.f_cpu_hz);
                        self.wdt.period_cycles = period;
                        self.wdt.cycles_remaining = period;
                    } else {
                        self.wdt.period_cycles = 0;
                        self.wdt.cycles_remaining = 0;
                    }
                } else {
                    // Outside WDCE window: WDP[3:0] locked, WDE cannot be cleared, WDIE & WDIF(W1C) writable
                    let wde =
                        (prev & (1 << 3)) | (val & (1 << 3)) | if wdrf_set { 1 << 3 } else { 0 };
                    let next = (prev & 0x27) | wdif | (val & (1 << 6)) | wde;
                    self.data[WDTCSR] = next;
                    if (next & ((1 << 6) | (1 << 3))) != 0 && self.wdt.cycles_remaining == 0 {
                        let period = WdtState::timeout_cycles(next, self.f_cpu_hz);
                        self.wdt.period_cycles = period;
                        self.wdt.cycles_remaining = period;
                    }
                }
            }
            UCSR0A => {
                // RXC0 (7), UDRE0 (5), FE0 (4), DOR0 (3), UPE0 (2) are read-only; TXC0 (6) is write-1-to-clear;
                // U2X0 (1) and MPCM0 (0) are writable (ATmega328P §20.11.2).
                let prev = self.data[UCSR0A];
                let new_txc = if (val & (1 << 6)) != 0 {
                    0
                } else {
                    prev & (1 << 6)
                };
                self.data[UCSR0A] = (prev & 0xBC) | new_txc | (val & 0x03);
            }
            UDR0 => {
                self.data[UDR0] = val;
                if (self.data[UCSR0B] & (1 << 3)) != 0 {
                    self.usart0.tx_log.push(val);
                    let ubrr =
                        (((self.data[UBRR0H] as u64) & 0x0F) << 8) | (self.data[UBRR0L] as u64);
                    let mult = if (self.data[UCSR0A] & (1 << 1)) != 0 {
                        8
                    } else {
                        16
                    };
                    self.usart0.tx_cycles_remaining = 10 * mult * (ubrr + 1);
                    self.data[UCSR0A] &= !(1 << 5); // clear UDRE0 while shifting
                    self.data[UCSR0A] &= !(1 << 6); // clear TXC0
                }
            }
            SREG => {
                let was_i = (self.data[SREG] & (1 << SREG_I)) != 0;
                let now_i = (val & (1 << SREG_I)) != 0;
                if !was_i && now_i {
                    self.sei_delay = true;
                }
                self.data[SREG] = val;
            }
            SPSR => {
                // SPIF (bit 7) and WCOL (bit 6) are read-only hardware flags; only SPI2X (bit 0) is writable.
                self.data[SPSR] = (self.data[SPSR] & 0xC0) | (val & 0x01);
            }
            SPDR => {
                if self.spi.spif_clear_armed {
                    self.data[SPSR] &= !((1 << 7) | (1 << 6));
                    self.spi.spif_clear_armed = false;
                }
                self.data[SPDR] = val;
                if (self.data[SPCR] & (1 << 6)) != 0 {
                    if self.spi.transfer_cycles_remaining > 0 {
                        self.data[SPSR] |= 1 << 6; // WCOL write collision
                    } else {
                        self.spi.last_tx.push(val);
                        if self.spi.loopback && self.spi.rx_queue.is_empty() {
                            self.spi.rx_queue.push_back(val);
                        }
                        self.data[SPSR] &= !(1 << 7);
                        self.spi.transfer_cycles_remaining =
                            SpiState::transfer_cycles(self.data[SPCR], self.data[SPSR]);
                    }
                }
            }
            TWSR => {
                // Status bits [7:3] are read-only; only TWPS[1:0] prescaler bits are writable.
                self.data[TWSR] = (self.data[TWSR] & 0xF8) | (val & 0x03);
            }
            TWCR => {
                self.data[TWCR] = val;
                let twint = (val & (1 << 7)) != 0;
                let twea = (val & (1 << 6)) != 0;
                let twsta = (val & (1 << 5)) != 0;
                let twsto = (val & (1 << 4)) != 0;
                let twen = (val & (1 << 2)) != 0;
                let presc = self.data[TWSR] & 0x03;
                if twint && twen {
                    if self.twi.bus_error {
                        if twsto {
                            // Datasheet §22.7.1: TWINT | TWSTO | TWEN releases bus from error (0x00 -> 0xF8)
                            self.twi.bus_error = false;
                            self.twi.bus_active = false;
                            self.twi.active_addr = None;
                            self.twi.expecting_addr = false;
                            self.twi.read_mode = false;
                            self.data[TWSR] = 0xF8 | presc;
                            self.data[TWCR] = val & !(1 << 4) & !(1 << 7);
                        } else {
                            // Remain in Bus Error state until STOP recovery is issued
                            self.data[TWSR] = presc;
                            self.data[TWCR] = (val & !(1 << 5) & !(1 << 4)) | (1 << 7);
                        }
                    } else if twsta && twsto {
                        // Datasheet Table 22-2: STOP followed immediately by fresh START (0x08)
                        self.twi.active_addr = None;
                        self.twi.bus_active = true;
                        self.twi.expecting_addr = true;
                        self.twi.read_mode = false;
                        self.data[TWSR] = 0x08 | presc;
                        self.data[TWCR] = (val & !(1 << 5) & !(1 << 4)) | (1 << 7);
                    } else if twsta {
                        let status = if self.twi.bus_active { 0x10 } else { 0x08 };
                        self.twi.bus_active = true;
                        self.twi.expecting_addr = true;
                        self.twi.read_mode = false;
                        self.data[TWSR] = status | presc;
                        self.data[TWCR] = (val & !(1 << 5) & !(1 << 4)) | (1 << 7);
                    } else if twsto {
                        self.twi.active_addr = None;
                        self.twi.bus_active = false;
                        self.twi.expecting_addr = false;
                        self.twi.read_mode = false;
                        self.data[TWSR] = 0xF8 | presc;
                        self.data[TWCR] = val & !(1 << 4) & !(1 << 7);
                    } else if !self.twi.slave_rx.is_empty() {
                        if self.twi.expecting_addr {
                            let raw = self.data[TWDR];
                            let addr7 = raw >> 1;
                            let is_read = (raw & 1) != 0;
                            self.twi.expecting_addr = false;
                            self.twi.tx_log.push(raw);
                            if self.twi.slave_rx.contains_key(&addr7) {
                                self.twi.active_addr = Some(addr7);
                                self.twi.read_mode = is_read;
                                let st = if is_read { 0x40 } else { 0x18 };
                                self.data[TWSR] = st | presc;
                            } else {
                                self.twi.active_addr = None;
                                let st = if is_read { 0x48 } else { 0x20 };
                                self.data[TWSR] = st | presc;
                            }
                        } else if self.twi.read_mode {
                            let byte = self
                                .twi
                                .active_addr
                                .and_then(|a| self.twi.slave_rx.get_mut(&a))
                                .and_then(|q| q.pop_front())
                                .or_else(|| self.twi.rx_queue.pop_front())
                                .unwrap_or(0xFF);
                            self.data[TWDR] = byte;
                            let st = if twea { 0x50 } else { 0x58 };
                            self.data[TWSR] = st | presc;
                        } else {
                            let d = self.data[TWDR];
                            self.twi.tx_log.push(d);
                            if let Some(a) = self.twi.active_addr {
                                let nack_limit = self.twi.slave_nack_after.get(&a).copied();
                                let tx_vec = self.twi.slave_tx.entry(a).or_default();
                                if nack_limit.is_some_and(|lim| tx_vec.len() >= lim) {
                                    self.data[TWSR] = 0x30 | presc; // Data transmitted, NACK received
                                } else {
                                    tx_vec.push(d);
                                    self.data[TWSR] = 0x28 | presc; // Data transmitted, ACK received
                                }
                            } else {
                                self.data[TWSR] = 0x30 | presc; // Unaddressed MT write -> NACK
                            }
                        }
                        self.data[TWCR] = (val & !(1 << 5) & !(1 << 4)) | (1 << 7);
                    } else {
                        // Legacy direct TX mode (backwards-compatible with Sprint 2 oracle)
                        self.twi.tx_log.push(self.data[TWDR]);
                        self.data[TWSR] = 0x28 | presc;
                        self.data[TWCR] = (val & !(1 << 5) & !(1 << 4)) | (1 << 7);
                    }
                }
            }
            _ => {
                if addr < self.data.len() {
                    self.data[addr] = val;
                }
            }
        }
    }

    /// Execute one AVR instruction (plus peripheral & interrupt advancement).
    pub fn step(&mut self) -> Result<StepStatus, AvrError> {
        if let Some(th) = self.bod_level.threshold_v() {
            if self.v_cc_v < th {
                self.update_supply_voltage(self.v_cc_v);
                return Ok(StepStatus::BrownoutReset);
            }
        }

        if self.halted {
            return Ok(StepStatus::BreakHit);
        }

        // Check pending interrupts before fetch (unless SEI delay is active).
        let suppress_irq = self.sei_delay;
        self.sei_delay = false;
        if !suppress_irq && self.flag(SREG_I) {
            if let Some(vec_pc) = self.take_highest_priority_interrupt() {
                self.set_flag(SREG_I, false);
                self.push_pc(self.pc);
                self.pc = vec_pc;
                self.advance_peripherals(4);
                return Ok(StepStatus::Executed { cycles: 4 });
            }
        }

        if (self.pc as usize) >= self.flash.len() {
            return Err(AvrError::FlashOutOfBounds { pc: self.pc });
        }

        let op = self.flash[self.pc as usize];
        let pc_cur = self.pc;
        self.pc = self.pc.wrapping_add(1);
        self.instructions_executed += 1;

        let cycles = self.exec_opcode(pc_cur, op)?;
        self.advance_peripherals(cycles);

        if op == 0x9598 {
            self.halted = true;
            return Ok(StepStatus::BreakHit);
        }
        if op == 0x9588 {
            return Ok(StepStatus::Sleeping { cycles });
        }
        Ok(StepStatus::Executed { cycles })
    }

    pub fn run_cycles(&mut self, budget_cycles: u64) -> Result<u64, AvrError> {
        let target = self.cycles.saturating_add(budget_cycles);
        while self.cycles < target && !self.halted {
            if matches!(
                self.step()?,
                StepStatus::BreakHit | StepStatus::BrownoutReset
            ) {
                break;
            }
        }
        Ok(self.cycles)
    }

    /// Execute up to `budget_cycles`, checking `cancel` cooperatively every 256 steps.
    /// Returns `(total_cycles, was_cancelled)`.
    pub fn run_cycles_cancelable(
        &mut self,
        budget_cycles: u64,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<(u64, bool), AvrError> {
        let target = self.cycles.saturating_add(budget_cycles);
        let mut iter = 0u64;
        while self.cycles < target && !self.halted {
            if (iter & 255) == 0 && cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok((self.cycles, true));
            }
            iter += 1;
            if matches!(
                self.step()?,
                StepStatus::BreakHit | StepStatus::BrownoutReset
            ) {
                break;
            }
        }
        Ok((self.cycles, false))
    }

    fn take_highest_priority_interrupt(&mut self) -> Option<u16> {
        // External Interrupts (INT0, INT1): level mode (ISC == 0b00) triggers from live low pin; edge modes consume EIFR
        let eimsk = self.data[EIMSK];
        let eicra = self.data[EICRA];
        let eifr = self.data[EIFR];
        if (eimsk & 1) != 0 {
            if (eicra & 0x03) == 0 {
                if (self.pin_sync[2] & (1 << 2)) == 0 {
                    return Some(VEC_INT0);
                }
            } else if (eifr & 1) != 0 {
                self.data[EIFR] &= !1;
                return Some(VEC_INT0);
            }
        }
        if (eimsk & 2) != 0 {
            if ((eicra >> 2) & 0x03) == 0 {
                if (self.pin_sync[2] & (1 << 3)) == 0 {
                    return Some(VEC_INT1);
                }
            } else if (eifr & 2) != 0 {
                self.data[EIFR] &= !2;
                return Some(VEC_INT1);
            }
        }
        // Pin-Change Interrupts (PCINT0..2)
        let pcicr = self.data[PCICR];
        let pcifr = self.data[PCIFR];
        if (pcicr & 1) != 0 && (pcifr & 1) != 0 {
            self.data[PCIFR] &= !1;
            return Some(VEC_PCINT0);
        }
        if (pcicr & 2) != 0 && (pcifr & 2) != 0 {
            self.data[PCIFR] &= !2;
            return Some(VEC_PCINT1);
        }
        if (pcicr & 4) != 0 && (pcifr & 4) != 0 {
            self.data[PCIFR] &= !4;
            return Some(VEC_PCINT2);
        }
        // Watchdog Time-out Interrupt (WDTCSR: WDIE=bit 6, WDIF=bit 7 auto-cleared on vector entry;
        // in Interrupt+SystemReset mode WDE=1, hardware clears WDIE so the next timeout resets)
        if (self.data[WDTCSR] & (1 << 6)) != 0 && (self.data[WDTCSR] & (1 << 7)) != 0 {
            self.data[WDTCSR] &= !(1 << 7);
            if (self.data[WDTCSR] & (1 << 3)) != 0 {
                self.data[WDTCSR] &= !(1 << 6);
            }
            return Some(VEC_WDT);
        }
        // Timer2
        let t2m = self.data[TIMSK2];
        let t2f = self.data[TIFR2];
        if (t2m & 2) != 0 && (t2f & 2) != 0 {
            self.data[TIFR2] &= !2;
            return Some(VEC_TIMER2_COMPA);
        }
        if (t2m & 4) != 0 && (t2f & 4) != 0 {
            self.data[TIFR2] &= !4;
            return Some(VEC_TIMER2_COMPB);
        }
        if (t2m & 1) != 0 && (t2f & 1) != 0 {
            self.data[TIFR2] &= !1;
            return Some(VEC_TIMER2_OVF);
        }
        // Timer1
        let t1m = self.data[TIMSK1];
        let t1f = self.data[TIFR1];
        if (t1m & (1 << 5)) != 0 && (t1f & (1 << 5)) != 0 {
            self.data[TIFR1] &= !(1 << 5);
            return Some(VEC_TIMER1_CAPT);
        }
        if (t1m & 2) != 0 && (t1f & 2) != 0 {
            self.data[TIFR1] &= !2;
            return Some(VEC_TIMER1_COMPA);
        }
        if (t1m & 4) != 0 && (t1f & 4) != 0 {
            self.data[TIFR1] &= !4;
            return Some(VEC_TIMER1_COMPB);
        }
        if (t1m & 1) != 0 && (t1f & 1) != 0 {
            self.data[TIFR1] &= !1;
            return Some(VEC_TIMER1_OVF);
        }
        // Timer0
        let t0m = self.data[TIMSK0];
        let t0f = self.data[TIFR0];
        if (t0m & 2) != 0 && (t0f & 2) != 0 {
            self.data[TIFR0] &= !2;
            return Some(VEC_TIMER0_COMPA);
        }
        if (t0m & 4) != 0 && (t0f & 4) != 0 {
            self.data[TIFR0] &= !4;
            return Some(VEC_TIMER0_COMPB);
        }
        if (t0m & 1) != 0 && (t0f & 1) != 0 {
            self.data[TIFR0] &= !1;
            return Some(VEC_TIMER0_OVF);
        }
        // SPI Serial Transfer Complete
        if (self.data[SPCR] & (1 << 7)) != 0 && (self.data[SPSR] & (1 << 7)) != 0 {
            self.data[SPSR] &= !(1 << 7);
            self.spi.spif_clear_armed = false;
            return Some(VEC_SPI_STC);
        }
        // USART0 RX
        if (self.data[UCSR0B] & (1 << 7)) != 0 && (self.data[UCSR0A] & (1 << 7)) != 0 {
            return Some(VEC_USART_RX);
        }
        // ADC Conversion Complete
        if (self.data[ADCSRA] & (1 << 3)) != 0 && (self.data[ADCSRA] & (1 << 4)) != 0 {
            self.data[ADCSRA] &= !(1 << 4);
            return Some(VEC_ADC);
        }
        // EEPROM Ready Interrupt (EERIE=1 and EEPE=0)
        if (self.data[EECR] & (1 << 3)) != 0 && (self.data[EECR] & (1 << 1)) == 0 {
            return Some(VEC_EE_READY);
        }
        // TWI (I2C) Interrupt
        if (self.data[TWCR] & 1) != 0 && (self.data[TWCR] & (1 << 7)) != 0 {
            return Some(VEC_TWI);
        }
        None
    }

    fn advance_peripherals(&mut self, cycles: u64) {
        self.cycles = self.cycles.saturating_add(cycles);
        let prev_pins = self.pin_sync;
        self.latch_pin_synchronizers();
        let curr_pins = self.pin_sync;

        // INT0 (PD2) & INT1 (PD3) sense control via EICRA (datasheet §13.2.3: level mode keeps EIFR cleared)
        let eicra = self.data[EICRA];
        for (idx, bit) in [(0u8, 2u8), (1u8, 3u8)] {
            let isc = (eicra >> (idx * 2)) & 0x03;
            if isc == 0b00 {
                self.data[EIFR] &= !(1 << idx);
                continue;
            }
            let prev = ((prev_pins[2] >> bit) & 1) != 0;
            let curr = ((curr_pins[2] >> bit) & 1) != 0;
            let edge_hit = match isc {
                0b01 => prev != curr,
                0b10 => prev && !curr,
                0b11 => !prev && curr,
                _ => false,
            };
            if edge_hit {
                self.data[EIFR] |= 1 << idx;
            }
        }
        // Pin-Change Interrupts PCINT0 (Port B), PCINT1 (Port C), PCINT2 (Port D)
        for (port_idx, pcmsk_addr) in [(0usize, PCMSK0), (1usize, PCMSK1), (2usize, PCMSK2)] {
            let changed = prev_pins[port_idx] ^ curr_pins[port_idx];
            if (changed & self.data[pcmsk_addr]) != 0 {
                self.data[PCIFR] |= 1 << port_idx;
            }
        }
        // Timer1 Input Capture (ICP1 = PB0) with optional 4-cycle noise canceler (ICNC1) and edge select (ICES1).
        let icp_raw = (curr_pins[0] & 1) != 0;
        let tccr1b = self.data[TCCR1B];
        let icnc1 = (tccr1b & (1 << 7)) != 0;
        let ices1 = (tccr1b & (1 << 6)) != 0;
        if icnc1 {
            if icp_raw != self.timer1.icp1_filtered {
                self.timer1.icp1_noise_cnt = self
                    .timer1
                    .icp1_noise_cnt
                    .saturating_add(cycles.min(4) as u8);
                if self.timer1.icp1_noise_cnt >= 4 {
                    self.timer1.icp1_filtered = icp_raw;
                    self.timer1.icp1_noise_cnt = 0;
                }
            } else {
                self.timer1.icp1_noise_cnt = 0;
            }
        } else {
            self.timer1.icp1_filtered = icp_raw;
            self.timer1.icp1_noise_cnt = 0;
        }
        let icp_edge = if ices1 {
            !self.timer1.icp1_prev && self.timer1.icp1_filtered
        } else {
            self.timer1.icp1_prev && !self.timer1.icp1_filtered
        };
        if icp_edge {
            self.data[ICR1L] = self.data[TCNT1L];
            self.data[ICR1H] = self.data[TCNT1H];
            self.data[TIFR1] |= 1 << 5; // ICF1
        }
        self.timer1.icp1_prev = self.timer1.icp1_filtered;
        self.advance_timer0(cycles);
        self.advance_timer1(cycles);
        self.advance_timer2(cycles);
        self.advance_adc(cycles);
        self.advance_usart(cycles);
        self.advance_spi(cycles);
        self.advance_eeprom(cycles);
        self.advance_wdt(cycles);
    }

    fn advance_timer0(&mut self, cycles: u64) {
        let tccr_a = self.data[TCCR0A];
        let tccr_b = self.data[TCCR0B];
        let com_a = (tccr_a >> 6) & 0x03;
        let com_b = (tccr_a >> 4) & 0x03;
        let wgm = ((tccr_b & 0x08) >> 1) | (tccr_a & 0x03);
        self.pwm.oc0a_active = com_a != 0;
        self.pwm.oc0b_active = com_b != 0;

        let Some(div) = Timer8State::divisor(tccr_b) else {
            return;
        };
        self.timer0.presc_accum += cycles;
        let ticks = self.timer0.presc_accum / div;
        self.timer0.presc_accum %= div;
        if ticks == 0 {
            return;
        }

        let mut tcnt = self.data[TCNT0];
        let ocra = self.data[OCR0A];
        let ocrb = self.data[OCR0B];

        for _ in 0..ticks {
            let next = tcnt.wrapping_add(1);
            // CTC mode (WGM=2): clear on OCR0A match without double-firing OCF0A
            if wgm == 2 && tcnt == ocra {
                if com_a == 1 {
                    self.timer0.oc_a_out = !self.timer0.oc_a_out;
                }
                if tcnt == 0xFF {
                    self.data[TIFR0] |= 1 << 0; // TOV0 on MAX wrap
                }
                tcnt = 0;
                if tcnt == ocra {
                    self.data[TIFR0] |= 1 << 1;
                }
                if tcnt == ocrb {
                    self.data[TIFR0] |= 1 << 2;
                }
                continue;
            }
            if next == ocra {
                self.data[TIFR0] |= 1 << 1;
            }
            if next == ocrb {
                self.data[TIFR0] |= 1 << 2;
            }
            if next == 0 {
                self.data[TIFR0] |= 1 << 0; // TOV0
            }
            tcnt = next;
        }
        self.data[TCNT0] = tcnt;

        // Fast PWM (WGM = 3): non-inverting (COM=2) HIGH for TCNT <= OCR, inverting (COM=3) opposite.
        if wgm == 3 {
            if com_a == 2 {
                self.timer0.oc_a_out = tcnt <= ocra;
            } else if com_a == 3 {
                self.timer0.oc_a_out = tcnt > ocra;
            }
            if com_b == 2 {
                self.timer0.oc_b_out = tcnt <= ocrb;
            } else if com_b == 3 {
                self.timer0.oc_b_out = tcnt > ocrb;
            }
        }
        self.pwm.oc0a_level = self.timer0.oc_a_out;
        self.pwm.oc0b_level = self.timer0.oc_b_out;
    }

    fn advance_timer1(&mut self, cycles: u64) {
        let tccr_a = self.data[TCCR1A];
        let tccr_b = self.data[TCCR1B];
        let com_a = (tccr_a >> 6) & 0x03;
        let com_b = (tccr_a >> 4) & 0x03;
        self.pwm.oc1a_active = com_a != 0;
        self.pwm.oc1b_active = com_b != 0;

        let Some(div) = Timer8State::divisor(tccr_b) else {
            return;
        };
        self.timer1.presc_accum += cycles;
        let ticks = self.timer1.presc_accum / div;
        self.timer1.presc_accum %= div;
        if ticks == 0 {
            return;
        }

        let mut tcnt = ((self.data[TCNT1H] as u16) << 8) | (self.data[TCNT1L] as u16);
        let ocra = ((self.data[OCR1AH] as u16) << 8) | (self.data[OCR1AL] as u16);
        let ocrb = ((self.data[OCR1BH] as u16) << 8) | (self.data[OCR1BL] as u16);
        let wgm = ((tccr_b & 0x18) >> 1) | (tccr_a & 0x03);
        let icr1 = ((self.data[ICR1H] as u16) << 8) | (self.data[ICR1L] as u16);
        let is_ctc = matches!(wgm, 4 | 12);
        let is_phase_correct = matches!(wgm, 1 | 2 | 3 | 10 | 11);
        let top: u16 = match wgm {
            1 => 0x00FF,
            2 => 0x01FF,
            3 => 0x03FF,
            4 => ocra,
            5 => 0x00FF,
            6 => 0x01FF,
            7 => 0x03FF,
            10 => icr1.max(1),
            11 => ocra.max(1),
            12 => icr1,
            14 => icr1.max(1),
            15 => ocra.max(1),
            _ => 0xFFFF,
        };

        for _ in 0..ticks {
            if is_phase_correct {
                if self.timer1.counting_down {
                    if tcnt == 0 {
                        self.timer1.counting_down = false;
                        tcnt = 1.min(top);
                    } else {
                        tcnt -= 1;
                        if tcnt == 0 {
                            self.data[TIFR1] |= 1 << 0; // TOV1 at BOTTOM
                            self.timer1.counting_down = false;
                        }
                    }
                } else if tcnt >= top {
                    self.timer1.counting_down = true;
                    tcnt = tcnt.saturating_sub(1);
                } else {
                    tcnt += 1;
                }
            } else if is_ctc {
                if tcnt == top {
                    if tcnt == 0xFFFF {
                        self.data[TIFR1] |= 1 << 0;
                    }
                    tcnt = 0;
                } else {
                    tcnt = tcnt.wrapping_add(1);
                    if tcnt == 0 {
                        self.data[TIFR1] |= 1 << 0;
                    }
                }
            } else if tcnt >= top {
                tcnt = 0;
                self.data[TIFR1] |= 1 << 0;
            } else {
                tcnt = tcnt.wrapping_add(1);
            }
            if tcnt == ocra {
                self.data[TIFR1] |= 1 << 1;
            }
            if tcnt == ocrb {
                self.data[TIFR1] |= 1 << 2;
            }
        }
        self.data[TCNT1L] = (tcnt & 0xFF) as u8;
        self.data[TCNT1H] = ((tcnt >> 8) & 0xFF) as u8;

        if matches!(wgm, 1 | 2 | 3 | 5 | 6 | 7 | 10 | 11 | 14 | 15) {
            if com_a == 2 {
                self.timer1.oc_a_out = tcnt < ocra;
            } else if com_a == 3 {
                self.timer1.oc_a_out = tcnt >= ocra;
            }
            if com_b == 2 {
                self.timer1.oc_b_out = tcnt < ocrb;
            } else if com_b == 3 {
                self.timer1.oc_b_out = tcnt >= ocrb;
            }
        }
        self.pwm.oc1a_level = self.timer1.oc_a_out;
        self.pwm.oc1b_level = self.timer1.oc_b_out;
    }

    fn advance_timer2(&mut self, cycles: u64) {
        let tccr_a = self.data[TCCR2A];
        let tccr_b = self.data[TCCR2B];
        let com_a = (tccr_a >> 6) & 0x03;
        let com_b = (tccr_a >> 4) & 0x03;
        let wgm = ((tccr_b & 0x08) >> 1) | (tccr_a & 0x03);
        self.pwm.oc2a_active = com_a != 0;
        self.pwm.oc2b_active = com_b != 0;

        let div: u64 = match tccr_b & 0x07 {
            1 => 1,
            2 => 8,
            3 => 32,
            4 => 64,
            5 => 128,
            6 => 256,
            7 => 1024,
            _ => return,
        };
        self.timer2.presc_accum += cycles;
        let ticks = self.timer2.presc_accum / div;
        self.timer2.presc_accum %= div;
        if ticks == 0 {
            return;
        }
        let mut tcnt = self.data[TCNT2];
        let ocra = self.data[OCR2A];
        let ocrb = self.data[OCR2B];
        for _ in 0..ticks {
            let next = tcnt.wrapping_add(1);
            // CTC mode (WGM=2): clear on OCR2A match without double-firing OCF2A
            if wgm == 2 && tcnt == ocra {
                if com_a == 1 {
                    self.timer2.oc_a_out = !self.timer2.oc_a_out;
                }
                if tcnt == 0xFF {
                    self.data[TIFR2] |= 1 << 0; // TOV2 on MAX wrap
                }
                tcnt = 0;
                if tcnt == ocra {
                    self.data[TIFR2] |= 1 << 1;
                }
                if tcnt == ocrb {
                    self.data[TIFR2] |= 1 << 2;
                }
                continue;
            }
            if next == ocra {
                self.data[TIFR2] |= 1 << 1;
            }
            if next == ocrb {
                self.data[TIFR2] |= 1 << 2;
            }
            if next == 0 {
                self.data[TIFR2] |= 1 << 0;
            }
            tcnt = next;
        }
        self.data[TCNT2] = tcnt;
        if wgm == 3 {
            if com_a == 2 {
                self.timer2.oc_a_out = tcnt <= ocra;
            } else if com_a == 3 {
                self.timer2.oc_a_out = tcnt > ocra;
            }
            if com_b == 2 {
                self.timer2.oc_b_out = tcnt <= ocrb;
            } else if com_b == 3 {
                self.timer2.oc_b_out = tcnt > ocrb;
            }
        }
        self.pwm.oc2a_level = self.timer2.oc_a_out;
        self.pwm.oc2b_level = self.timer2.oc_b_out;
    }

    fn advance_adc(&mut self, cycles: u64) {
        if !self.adc.converting {
            return;
        }
        if cycles >= self.adc.cycles_remaining {
            self.adc.converting = false;
            self.adc.cycles_remaining = 0;
            let admux = self.data[ADMUX];
            let adcsra = self.data[ADCSRA];
            let res = self.adc.sample_and_quantize(
                admux,
                adcsra,
                self.f_cpu_hz,
                self.v_cc_v,
                self.v_aref_v,
                &self.adc_inputs,
            );
            let adlar = (admux & (1 << 5)) != 0;
            if adlar {
                self.data[ADCL] = ((res & 0x03) << 6) as u8;
                self.data[ADCH] = (res >> 2) as u8;
            } else {
                self.data[ADCL] = (res & 0xFF) as u8;
                self.data[ADCH] = ((res >> 8) & 0x03) as u8;
            }
            // Clear ADSC (bit 6), set ADIF (bit 4)
            self.data[ADCSRA] = (self.data[ADCSRA] & !(1 << 6)) | (1 << 4);
        } else {
            self.adc.cycles_remaining -= cycles;
        }
    }

    fn advance_usart(&mut self, cycles: u64) {
        if self.usart0.tx_cycles_remaining > 0 {
            if cycles >= self.usart0.tx_cycles_remaining {
                self.usart0.tx_cycles_remaining = 0;
                self.data[UCSR0A] |= (1 << 5) | (1 << 6); // UDRE0 | TXC0
            } else {
                self.usart0.tx_cycles_remaining -= cycles;
            }
        }
    }

    fn advance_spi(&mut self, cycles: u64) {
        if self.spi.transfer_cycles_remaining > 0 {
            if cycles >= self.spi.transfer_cycles_remaining {
                self.spi.transfer_cycles_remaining = 0;
                if let Some(miso) = self.spi.rx_queue.pop_front() {
                    self.data[SPDR] = miso;
                }
                self.data[SPSR] |= 1 << 7; // SPIF
            } else {
                self.spi.transfer_cycles_remaining -= cycles;
            }
        }
    }

    fn advance_eeprom(&mut self, cycles: u64) {
        if self.eeprom_ctrl.eempe_just_armed {
            self.eeprom_ctrl.eempe_just_armed = false;
        } else if self.eeprom_ctrl.eempe_cycles_remaining > 0 {
            if cycles >= self.eeprom_ctrl.eempe_cycles_remaining {
                self.eeprom_ctrl.eempe_cycles_remaining = 0;
                self.data[EECR] &= !(1 << 2); // Clear EEMPE after 4-cycle window
            } else {
                self.eeprom_ctrl.eempe_cycles_remaining -= cycles;
            }
        }
        if self.eeprom_ctrl.write_cycles_remaining > 0 {
            if cycles >= self.eeprom_ctrl.write_cycles_remaining {
                self.eeprom_ctrl.write_cycles_remaining = 0;
                self.data[EECR] &= !(1 << 1); // Clear EEPE on completion
            } else {
                self.eeprom_ctrl.write_cycles_remaining -= cycles;
            }
        }
    }

    fn advance_wdt(&mut self, cycles: u64) {
        if self.wdt.wdce_just_armed {
            self.wdt.wdce_just_armed = false;
        } else if self.wdt.wdce_cycles_remaining > 0 {
            if cycles >= self.wdt.wdce_cycles_remaining {
                self.wdt.wdce_cycles_remaining = 0;
                self.data[WDTCSR] &= !(1 << 4); // Clear WDCE after 4-cycle window
            } else {
                self.wdt.wdce_cycles_remaining -= cycles;
            }
        }

        let wdtcsr = self.data[WDTCSR];
        let wdie = (wdtcsr & (1 << 6)) != 0;
        let wde = (wdtcsr & (1 << 3)) != 0;
        if !wdie && !wde {
            return;
        }
        if self.wdt.period_cycles == 0 {
            let period = WdtState::timeout_cycles(wdtcsr, self.f_cpu_hz);
            self.wdt.period_cycles = period;
            self.wdt.cycles_remaining = period;
        }
        if cycles >= self.wdt.cycles_remaining {
            if wdie {
                // Escalate to System Reset if a prior WDIF was never serviced (e.g. interrupts masked)
                if wde && (self.data[WDTCSR] & (1 << 7)) != 0 {
                    self.wdt.reset_count += 1;
                    self.reset(MCUSR_WDRF);
                } else {
                    self.data[WDTCSR] |= 1 << 7; // WDIF
                    self.wdt.cycles_remaining = self.wdt.period_cycles;
                }
            } else if wde {
                // System Reset Mode: latch WDRF and reboot to reset vector 0x0000
                self.wdt.reset_count += 1;
                self.reset(MCUSR_WDRF);
            }
        } else {
            self.wdt.cycles_remaining -= cycles;
        }
    }

    fn is_two_word_opcode(w: u16) -> bool {
        (w & 0xFE0F) == 0x9000
            || (w & 0xFE0F) == 0x9200
            || (w & 0xFE0E) == 0x940C
            || (w & 0xFE0E) == 0x940E
    }

    fn skip_next_instruction(&mut self) -> u64 {
        let next_w = self.flash.get(self.pc as usize).copied().unwrap_or(0);
        if Self::is_two_word_opcode(next_w) {
            self.pc = self.pc.wrapping_add(2);
            3
        } else {
            self.pc = self.pc.wrapping_add(1);
            2
        }
    }

    fn update_add_flags(&mut self, a: u8, b: u8, res: u8) {
        let h = (((a & b) | (b & !res) | (!res & a)) & 0x08) != 0;
        let c = (((a & b) | (b & !res) | (!res & a)) & 0x80) != 0;
        let v = (((a & b & !res) | (!a & !b & res)) & 0x80) != 0;
        let n = (res & 0x80) != 0;
        let z = res == 0;
        self.set_flag(SREG_H, h);
        self.set_flag(SREG_C, c);
        self.set_flag(SREG_V, v);
        self.set_flag(SREG_N, n);
        self.set_flag(SREG_Z, z);
        self.set_flag(SREG_S, n ^ v);
    }

    fn update_sub_flags(&mut self, a: u8, b: u8, res: u8, sticky_z: bool) {
        let h = (((!a & b) | (b & res) | (res & !a)) & 0x08) != 0;
        let c = (((!a & b) | (b & res) | (res & !a)) & 0x80) != 0;
        let v = (((a & !b & !res) | (!a & b & res)) & 0x80) != 0;
        let n = (res & 0x80) != 0;
        let z = if sticky_z {
            res == 0 && self.flag(SREG_Z)
        } else {
            res == 0
        };
        self.set_flag(SREG_H, h);
        self.set_flag(SREG_C, c);
        self.set_flag(SREG_V, v);
        self.set_flag(SREG_N, n);
        self.set_flag(SREG_Z, z);
        self.set_flag(SREG_S, n ^ v);
    }

    fn update_logic_flags(&mut self, res: u8) {
        let n = (res & 0x80) != 0;
        self.set_flag(SREG_V, false);
        self.set_flag(SREG_N, n);
        self.set_flag(SREG_Z, res == 0);
        self.set_flag(SREG_S, n);
    }

    fn exec_opcode(&mut self, pc_cur: u16, op: u16) -> Result<u64, AvrError> {
        // Exact fixed opcodes
        match op {
            0x0000 | 0x9588 | 0x9598 => return Ok(1),
            0x95A8 => {
                // WDR: Watchdog Timer Reset
                self.wdt.wdr_count += 1;
                if self.wdt.period_cycles > 0 {
                    self.wdt.cycles_remaining = self.wdt.period_cycles;
                }
                return Ok(1);
            }
            0x9508 => {
                self.pc = self.pop_pc();
                return Ok(4);
            }
            0x9518 => {
                self.pc = self.pop_pc();
                self.sei_delay = true;
                self.set_flag(SREG_I, true);
                return Ok(4);
            }
            0x9409 => {
                // IJMP
                self.pc = self.read_pair(30);
                return Ok(2);
            }
            0x9509 => {
                // ICALL
                let ret = self.pc;
                self.push_pc(ret);
                self.pc = self.read_pair(30);
                return Ok(3);
            }
            0x95C8 => {
                // LPM R0, Z
                let z = self.read_pair(30) as usize;
                let w = self.flash.get(z >> 1).copied().unwrap_or(0xFFFF);
                self.data[0] = if (z & 1) == 0 {
                    (w & 0xFF) as u8
                } else {
                    (w >> 8) as u8
                };
                return Ok(3);
            }
            _ => {}
        }

        // BSET / BCLR (SEI, CLI, SEC, CLC, etc.)
        if (op & 0xFF8F) == 0x9408 {
            let s = ((op >> 4) & 7) as u8;
            if s == SREG_I && !self.flag(SREG_I) {
                self.sei_delay = true;
            }
            self.set_flag(s, true);
            return Ok(1);
        }
        if (op & 0xFF8F) == 0x9488 {
            let s = ((op >> 4) & 7) as u8;
            self.set_flag(s, false);
            return Ok(1);
        }

        // MOVW
        if (op & 0xFF00) == 0x0100 {
            let d = (((op >> 4) & 0x0F) * 2) as usize;
            let r = ((op & 0x0F) * 2) as usize;
            let v = self.read_pair(r);
            self.write_pair(d, v);
            return Ok(1);
        }

        // MULS
        if (op & 0xFF00) == 0x0200 {
            let d = 16 + (((op >> 4) & 0x0F) as usize);
            let r = 16 + ((op & 0x0F) as usize);
            let prod =
                ((self.data[d] as i8) as i16).wrapping_mul((self.data[r] as i8) as i16) as u16;
            self.write_pair(0, prod);
            self.set_flag(SREG_C, (prod & 0x8000) != 0);
            self.set_flag(SREG_Z, prod == 0);
            return Ok(2);
        }

        // 2-register ALU & MUL
        let top6 = op & 0xFC00;
        let d5 = ((op >> 4) & 0x1F) as usize;
        let r5 = ((((op >> 5) & 0x10) | (op & 0x0F)) & 0x1F) as usize;
        match top6 {
            0x0400 => {
                // CPC
                let (a, b) = (self.data[d5], self.data[r5]);
                let c = u8::from(self.flag(SREG_C));
                let res = a.wrapping_sub(b).wrapping_sub(c);
                self.update_sub_flags(a, b, res, true);
                return Ok(1);
            }
            0x0800 => {
                // SBC
                let (a, b) = (self.data[d5], self.data[r5]);
                let c = u8::from(self.flag(SREG_C));
                let res = a.wrapping_sub(b).wrapping_sub(c);
                self.data[d5] = res;
                self.update_sub_flags(a, b, res, true);
                return Ok(1);
            }
            0x0C00 => {
                // ADD
                let (a, b) = (self.data[d5], self.data[r5]);
                let res = a.wrapping_add(b);
                self.data[d5] = res;
                self.update_add_flags(a, b, res);
                return Ok(1);
            }
            0x1000 => {
                // CPSE
                if self.data[d5] == self.data[r5] {
                    return Ok(self.skip_next_instruction());
                }
                return Ok(1);
            }
            0x1400 => {
                // CP
                let (a, b) = (self.data[d5], self.data[r5]);
                let res = a.wrapping_sub(b);
                self.update_sub_flags(a, b, res, false);
                return Ok(1);
            }
            0x1800 => {
                // SUB
                let (a, b) = (self.data[d5], self.data[r5]);
                let res = a.wrapping_sub(b);
                self.data[d5] = res;
                self.update_sub_flags(a, b, res, false);
                return Ok(1);
            }
            0x1C00 => {
                // ADC
                let (a, b) = (self.data[d5], self.data[r5]);
                let c = u8::from(self.flag(SREG_C));
                let res = a.wrapping_add(b).wrapping_add(c);
                self.data[d5] = res;
                self.update_add_flags(a, b, res);
                return Ok(1);
            }
            0x2000 => {
                let res = self.data[d5] & self.data[r5];
                self.data[d5] = res;
                self.update_logic_flags(res);
                return Ok(1);
            }
            0x2400 => {
                let res = self.data[d5] ^ self.data[r5];
                self.data[d5] = res;
                self.update_logic_flags(res);
                return Ok(1);
            }
            0x2800 => {
                let res = self.data[d5] | self.data[r5];
                self.data[d5] = res;
                self.update_logic_flags(res);
                return Ok(1);
            }
            0x2C00 => {
                self.data[d5] = self.data[r5];
                return Ok(1);
            }
            0x9C00 => {
                // MUL unsigned
                let prod = (self.data[d5] as u16) * (self.data[r5] as u16);
                self.write_pair(0, prod);
                self.set_flag(SREG_C, (prod & 0x8000) != 0);
                self.set_flag(SREG_Z, prod == 0);
                return Ok(2);
            }
            _ => {}
        }

        // Immediate ALU (R16..R31)
        let imm_d = 16 + (((op >> 4) & 0x0F) as usize);
        let imm_k = (((op & 0x0F00) >> 4) | (op & 0x000F)) as u8;
        match op & 0xF000 {
            0x3000 => {
                let a = self.data[imm_d];
                let res = a.wrapping_sub(imm_k);
                self.update_sub_flags(a, imm_k, res, false);
                return Ok(1);
            }
            0x4000 => {
                let a = self.data[imm_d];
                let c = u8::from(self.flag(SREG_C));
                let res = a.wrapping_sub(imm_k).wrapping_sub(c);
                self.data[imm_d] = res;
                self.update_sub_flags(a, imm_k, res, true);
                return Ok(1);
            }
            0x5000 => {
                let a = self.data[imm_d];
                let res = a.wrapping_sub(imm_k);
                self.data[imm_d] = res;
                self.update_sub_flags(a, imm_k, res, false);
                return Ok(1);
            }
            0x6000 => {
                let res = self.data[imm_d] | imm_k;
                self.data[imm_d] = res;
                self.update_logic_flags(res);
                return Ok(1);
            }
            0x7000 => {
                let res = self.data[imm_d] & imm_k;
                self.data[imm_d] = res;
                self.update_logic_flags(res);
                return Ok(1);
            }
            0xE000 => {
                self.data[imm_d] = imm_k;
                return Ok(1);
            }
            0xC000 => {
                // RJMP k12
                let mut k = (op & 0x0FFF) as i16;
                if (k & 0x0800) != 0 {
                    k |= !0x0FFF;
                }
                self.pc = self.pc.wrapping_add(k as u16);
                return Ok(2);
            }
            0xD000 => {
                // RCALL k12
                let mut k = (op & 0x0FFF) as i16;
                if (k & 0x0800) != 0 {
                    k |= !0x0FFF;
                }
                let ret = self.pc;
                self.push_pc(ret);
                self.pc = self.pc.wrapping_add(k as u16);
                return Ok(3);
            }
            _ => {}
        }

        // LDD / STD (Y+q, Z+q) — 0x8000..0x8FFF and 0xA000..0xAFFF
        if (op & 0xD000) == 0x8000 {
            let q = ((op & 0x2000) >> 8) | ((op & 0x0C00) >> 7) | (op & 0x0007);
            let base = if (op & 0x0008) != 0 {
                self.read_pair(28) // Y
            } else {
                self.read_pair(30) // Z
            };
            let addr = base.wrapping_add(q) as usize;
            if (op & 0x0200) == 0 {
                let v = self.read_data(addr);
                self.data[d5] = v;
            } else {
                let v = self.data[d5];
                self.write_data(addr, v);
            }
            return Ok(2);
        }

        // IN / OUT (0xB000..0xBFFF)
        if (op & 0xF800) == 0xB000 {
            let io_a = ((((op & 0x0600) >> 5) | (op & 0x000F)) as usize) + 0x20;
            let v = self.read_data(io_a);
            self.data[d5] = v;
            return Ok(1);
        }
        if (op & 0xF800) == 0xB800 {
            let io_a = ((((op & 0x0600) >> 5) | (op & 0x000F)) as usize) + 0x20;
            let v = self.data[d5];
            self.write_data(io_a, v);
            return Ok(1);
        }

        // ADIW / SBIW
        if (op & 0xFF00) == 0x9600 || (op & 0xFF00) == 0x9700 {
            let lo = 24 + 2 * (((op >> 4) & 3) as usize);
            let k = ((op & 0x00C0) >> 2) | (op & 0x000F);
            let a = self.read_pair(lo);
            let is_add = (op & 0xFF00) == 0x9600;
            let res = if is_add {
                a.wrapping_add(k)
            } else {
                a.wrapping_sub(k)
            };
            self.write_pair(lo, res);
            let c = if is_add {
                (res & 0x8000) == 0 && (a & 0x8000) != 0
            } else {
                (res & 0x8000) != 0 && (a & 0x8000) == 0
            };
            let v = if is_add {
                (a & 0x8000) == 0 && (res & 0x8000) != 0
            } else {
                (a & 0x8000) != 0 && (res & 0x8000) == 0
            };
            let n = (res & 0x8000) != 0;
            self.set_flag(SREG_C, c);
            self.set_flag(SREG_V, v);
            self.set_flag(SREG_N, n);
            self.set_flag(SREG_Z, res == 0);
            self.set_flag(SREG_S, n ^ v);
            return Ok(2);
        }

        // CBI / SBIC / SBI / SBIS
        match op & 0xFF00 {
            0x9800 => {
                let addr = (((op >> 3) & 0x1F) as usize) + 0x20;
                let mask = 1u8 << (op & 7);
                let v = self.read_data(addr) & !mask;
                self.write_data(addr, v);
                return Ok(2);
            }
            0x9A00 => {
                let addr = (((op >> 3) & 0x1F) as usize) + 0x20;
                let mask = 1u8 << (op & 7);
                let v = self.read_data(addr) | mask;
                self.write_data(addr, v);
                return Ok(2);
            }
            0x9900 => {
                let addr = (((op >> 3) & 0x1F) as usize) + 0x20;
                let mask = 1u8 << (op & 7);
                if (self.read_data(addr) & mask) == 0 {
                    return Ok(self.skip_next_instruction());
                }
                return Ok(1);
            }
            0x9B00 => {
                let addr = (((op >> 3) & 0x1F) as usize) + 0x20;
                let mask = 1u8 << (op & 7);
                if (self.read_data(addr) & mask) != 0 {
                    return Ok(self.skip_next_instruction());
                }
                return Ok(1);
            }
            _ => {}
        }

        // 0x9000..=0x95FF load/store, stack, unary, JMP/CALL
        match op & 0xFE0F {
            0x9000 => {
                // LDS
                let addr = self.flash[self.pc as usize] as usize;
                self.pc = self.pc.wrapping_add(1);
                let v = self.read_data(addr);
                self.data[d5] = v;
                return Ok(2);
            }
            0x9200 => {
                // STS
                let addr = self.flash[self.pc as usize] as usize;
                self.pc = self.pc.wrapping_add(1);
                let v = self.data[d5];
                self.write_data(addr, v);
                return Ok(2);
            }
            0x900F => {
                self.data[d5] = self.pop_byte();
                return Ok(2);
            }
            0x920F => {
                let v = self.data[d5];
                self.push_byte(v);
                return Ok(2);
            }
            0x900C => {
                let addr = self.read_pair(26) as usize;
                self.data[d5] = self.read_data(addr);
                return Ok(2);
            }
            0x900D => {
                let p = self.read_pair(26);
                self.data[d5] = self.read_data(p as usize);
                self.write_pair(26, p.wrapping_add(1));
                return Ok(2);
            }
            0x900E => {
                let p = self.read_pair(26).wrapping_sub(1);
                self.write_pair(26, p);
                self.data[d5] = self.read_data(p as usize);
                return Ok(2);
            }
            0x920C => {
                let addr = self.read_pair(26) as usize;
                let v = self.data[d5];
                self.write_data(addr, v);
                return Ok(2);
            }
            0x920D => {
                let p = self.read_pair(26);
                let v = self.data[d5];
                self.write_data(p as usize, v);
                self.write_pair(26, p.wrapping_add(1));
                return Ok(2);
            }
            0x920E => {
                let p = self.read_pair(26).wrapping_sub(1);
                self.write_pair(26, p);
                let v = self.data[d5];
                self.write_data(p as usize, v);
                return Ok(2);
            }
            0x9009 => {
                let p = self.read_pair(28);
                self.data[d5] = self.read_data(p as usize);
                self.write_pair(28, p.wrapping_add(1));
                return Ok(2);
            }
            0x900A => {
                let p = self.read_pair(28).wrapping_sub(1);
                self.write_pair(28, p);
                self.data[d5] = self.read_data(p as usize);
                return Ok(2);
            }
            0x9209 => {
                let p = self.read_pair(28);
                let v = self.data[d5];
                self.write_data(p as usize, v);
                self.write_pair(28, p.wrapping_add(1));
                return Ok(2);
            }
            0x920A => {
                let p = self.read_pair(28).wrapping_sub(1);
                self.write_pair(28, p);
                let v = self.data[d5];
                self.write_data(p as usize, v);
                return Ok(2);
            }
            0x9001 => {
                let p = self.read_pair(30);
                self.data[d5] = self.read_data(p as usize);
                self.write_pair(30, p.wrapping_add(1));
                return Ok(2);
            }
            0x9002 => {
                let p = self.read_pair(30).wrapping_sub(1);
                self.write_pair(30, p);
                self.data[d5] = self.read_data(p as usize);
                return Ok(2);
            }
            0x9201 => {
                let p = self.read_pair(30);
                let v = self.data[d5];
                self.write_data(p as usize, v);
                self.write_pair(30, p.wrapping_add(1));
                return Ok(2);
            }
            0x9202 => {
                let p = self.read_pair(30).wrapping_sub(1);
                self.write_pair(30, p);
                let v = self.data[d5];
                self.write_data(p as usize, v);
                return Ok(2);
            }
            0x9004 | 0x9005 => {
                let z = self.read_pair(30);
                let w = self.flash.get((z as usize) >> 1).copied().unwrap_or(0xFFFF);
                self.data[d5] = if (z & 1) == 0 {
                    (w & 0xFF) as u8
                } else {
                    (w >> 8) as u8
                };
                if (op & 1) != 0 {
                    self.write_pair(30, z.wrapping_add(1));
                }
                return Ok(3);
            }
            _ => {}
        }

        // JMP / CALL (2-word)
        if (op & 0xFE0E) == 0x940C {
            let target = self.flash[self.pc as usize];
            self.pc = target;
            return Ok(3);
        }
        if (op & 0xFE0E) == 0x940E {
            let target = self.flash[self.pc as usize];
            let ret = self.pc.wrapping_add(1);
            self.push_pc(ret);
            self.pc = target;
            return Ok(4);
        }

        // Unary ALU ops (0x9400..0x95FF)
        if (op & 0xFE00) == 0x9400 {
            let a = self.data[d5];
            match op & 0x0F {
                0x0 => {
                    // COM
                    let res = !a;
                    self.data[d5] = res;
                    self.set_flag(SREG_C, true);
                    self.update_logic_flags(res);
                    return Ok(1);
                }
                0x1 => {
                    // NEG
                    let res = 0u8.wrapping_sub(a);
                    self.data[d5] = res;
                    self.update_sub_flags(0, a, res, false);
                    return Ok(1);
                }
                0x2 => {
                    // SWAP
                    self.data[d5] = a.rotate_left(4);
                    return Ok(1);
                }
                0x3 => {
                    // INC
                    let res = a.wrapping_add(1);
                    self.data[d5] = res;
                    let v = a == 0x7F;
                    let n = (res & 0x80) != 0;
                    self.set_flag(SREG_V, v);
                    self.set_flag(SREG_N, n);
                    self.set_flag(SREG_Z, res == 0);
                    self.set_flag(SREG_S, n ^ v);
                    return Ok(1);
                }
                0x5 => {
                    // ASR
                    let c = (a & 1) != 0;
                    let res = ((a as i8) >> 1) as u8;
                    self.data[d5] = res;
                    let n = (res & 0x80) != 0;
                    let v = n ^ c;
                    self.set_flag(SREG_C, c);
                    self.set_flag(SREG_N, n);
                    self.set_flag(SREG_V, v);
                    self.set_flag(SREG_Z, res == 0);
                    self.set_flag(SREG_S, n ^ v);
                    return Ok(1);
                }
                0x6 => {
                    // LSR
                    let c = (a & 1) != 0;
                    let res = a >> 1;
                    self.data[d5] = res;
                    self.set_flag(SREG_C, c);
                    self.set_flag(SREG_N, false);
                    self.set_flag(SREG_V, c);
                    self.set_flag(SREG_Z, res == 0);
                    self.set_flag(SREG_S, c);
                    return Ok(1);
                }
                0x7 => {
                    // ROR
                    let old_c = u8::from(self.flag(SREG_C));
                    let new_c = (a & 1) != 0;
                    let res = (a >> 1) | (old_c << 7);
                    self.data[d5] = res;
                    let n = (res & 0x80) != 0;
                    let v = n ^ new_c;
                    self.set_flag(SREG_C, new_c);
                    self.set_flag(SREG_N, n);
                    self.set_flag(SREG_V, v);
                    self.set_flag(SREG_Z, res == 0);
                    self.set_flag(SREG_S, n ^ v);
                    return Ok(1);
                }
                0xA => {
                    // DEC
                    let res = a.wrapping_sub(1);
                    self.data[d5] = res;
                    let v = a == 0x80;
                    let n = (res & 0x80) != 0;
                    self.set_flag(SREG_V, v);
                    self.set_flag(SREG_N, n);
                    self.set_flag(SREG_Z, res == 0);
                    self.set_flag(SREG_S, n ^ v);
                    return Ok(1);
                }
                _ => {}
            }
        }

        // Branches & bit tests (0xF000..=0xFFFF)
        match op & 0xFC00 {
            0xF000 | 0xF400 => {
                let s = (op & 7) as u8;
                let expect_set = (op & 0xFC00) == 0xF000;
                if self.flag(s) == expect_set {
                    let mut k = ((op >> 3) & 0x7F) as i8;
                    if (k & 0x40) != 0 {
                        k |= !0x7F;
                    }
                    self.pc = self.pc.wrapping_add(k as i16 as u16);
                    return Ok(2);
                }
                return Ok(1);
            }
            0xF800 => {
                let b = (op & 7) as u8;
                if (op & 0x0200) == 0 {
                    // BLD
                    if self.flag(SREG_T) {
                        self.data[d5] |= 1 << b;
                    } else {
                        self.data[d5] &= !(1 << b);
                    }
                } else {
                    // BST
                    self.set_flag(SREG_T, (self.data[d5] & (1 << b)) != 0);
                }
                return Ok(1);
            }
            0xFC00 => {
                let b = (op & 7) as u8;
                let want_set = (op & 0x0200) != 0;
                let bit_set = (self.data[d5] & (1 << b)) != 0;
                if bit_set == want_set {
                    return Ok(self.skip_next_instruction());
                }
                return Ok(1);
            }
            _ => {}
        }

        Err(AvrError::IllegalOpcode {
            pc: pc_cur,
            opcode: op,
        })
    }
}
