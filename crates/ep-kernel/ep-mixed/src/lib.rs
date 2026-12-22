//! `ep-mixed` — Phase 1A Mixed-Signal Co-Simulation Backplane.
//!
//! Synchronizes discrete-event multi-radix logic (`u64` picoseconds) with
//! continuous adaptive `ep-circuit` transient MNA via rail-referenced Norton
//! DAC drivers, hysteretic Schmitt/multi-radix ADC samplers with secant
//! threshold-crossing rollback, and real-time SOA/ESD guards.

#![forbid(unsafe_code)]

pub mod adc_bridge;
pub mod dac_bridge;
pub mod multiphysics;
pub mod quaternary_margin;
pub mod scheduler;
pub mod soa_guard;

pub use adc_bridge::{AdcPinConfig, AdcPinState};
pub use dac_bridge::{DacPinConfig, DacPinState, MixedLogicLevel, RadixProfile};
pub use multiphysics::{
    run_coupled_multiphysics, MultiphysicsConfig, MultiphysicsSample, MultiphysicsSignoffReport,
};
pub use scheduler::{
    waveform_sha256_hex, DigitalGate, GateKind, MixedError, MixedEvent, MixedEventQueue,
    MixedRunSummary, MixedScheduler, WaveformSample,
};
pub use soa_guard::{SoaGuard, SoaPinLimits, SoaViolation, SoaViolationKind};

pub use quaternary_margin::{
    run_quaternary_corner_matrix, verify_quaternary_voltage_margins, QuaternaryCornerConfig,
    QuaternaryCornerMatrixReport, QuaternaryEyeMetrics, QuaternaryMarginReport,
    QUATERNARY_MARGIN_PROVENANCE,
};
