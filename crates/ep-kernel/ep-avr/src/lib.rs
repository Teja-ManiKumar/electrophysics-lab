//! `ep-avr` — Sprint 2 Cycle-Accurate ATmega328P (Arduino Uno/Nano) Core.
//!
//! Zero external runtime dependencies (Law 8), `#![forbid(unsafe_code)]`, wasm32-compatible.

#![forbid(unsafe_code)]

pub mod asm;
pub mod cpu;
pub mod debugger;
pub mod devices;
pub mod hex_loader;
pub mod peripherals;
pub mod regs;

pub use cpu::{Atmega328p, AvrError, PortId, StepStatus};
pub use devices::{
    extract_board_pins, extract_pwm_duties, parse_arduino_pin_name, ArduinoPinState, BoardProfile,
    Ssd1306Oled,
};
pub use hex_loader::{encode_words_to_intel_hex, parse_intel_hex, FlashImage, HexError};
pub use peripherals::{
    gpio_r_on_ohm, AnalogChannelInput, BodLevel, BodResetEvent, PinElectricalMode,
    ATMEGA328P_ADC_CSH_F, ATMEGA328P_ADC_RMUX_OHM, ATMEGA328P_BANDGAP_V, ATMEGA328P_PACKAGE_MAX_MA,
    ATMEGA328P_PIN_MAX_MA, ATMEGA328P_PULLUP_OHM,
};

pub use debugger::{
    load_elf32_into_avr, AvrDebugStepReport, AvrDebugStopReason, AvrDebugger, AvrSourceLocation,
    AvrWatchpoint, AvrWatchpointHit,
};
