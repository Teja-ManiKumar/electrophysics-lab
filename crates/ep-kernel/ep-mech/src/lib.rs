//! `ep-mech` — Phase 2 Electro-Mechanical & Thermal Enclosure Engine.
//!
//! Zero external runtime dependencies (Law 8), `#![forbid(unsafe_code)]`, wasm32-compatible.

#![forbid(unsafe_code)]

pub mod drivetrain;
pub mod enclosure;
pub mod motor;

pub use drivetrain::{Gearbox, OpticalEncoder, QuadratureReading, ServoActuator, StepperMotor};
pub use enclosure::{EnclosureThermalResult, HeatsinkEnclosure};
pub use motor::{
    simulate_dc_motor, step_dc_motor_midpoint, DcMotorParams, MechanicalState, MotorRunReport,
};
