//! `ep-pcb` — Sprint 4 Physically Predictive PCB & Solderless Breadboard Engine.
//!
//! Zero external runtime dependencies (Law 8), `#![forbid(unsafe_code)]`, wasm32-compatible.

#![forbid(unsafe_code)]

pub mod breadboard;
pub mod drc;
pub mod kicad_io;
pub mod parasitics;
pub mod pdn_thermal;
pub mod footprints;
pub mod manufacturing;
pub mod pours;
pub mod stackup;

pub use breadboard::{BreadboardNetParasitics, BreadboardProfile};
pub use drc::{ipc2221_min_clearance_mm, run_drc, DrcRules, DrcViolation, DrcViolationKind};
pub use kicad_io::{export_fabrication_bundle, export_kicad_pcb, parse_kicad_pcb, FabricationBundle};
pub use parasitics::{
    copper_resistivity, extract_parallel_crosstalk, extract_trace_parasitics,
    extract_via_parasitics, microstrip_hammerstad_jensen, skin_depth_m,
    stamp_trace_into_transient, trace_ac_resistance_ohm, trace_dc_resistance_ohm, CrosstalkPair,
    StampModel, TraceParasitics, ViaParasitics,
};
pub use pdn_thermal::{evaluate_trace_pdn_thermal, TraceThermalReport};
pub use footprints::{place_footprint, AbsolutePad, FootprintPackage, LocalPad, PadKind, PadShape, PlacedFootprint, SilkLine};
pub use manufacturing::{export_bom_csv, export_cpl_csv, export_manufacturing_bundle, run_assembly_drc, validate_excellon_drl, validate_gerber_rs274x, AssemblyDrcKind, AssemblyDrcReport, AssemblyDrcViolation, PcbAssembly, PcbManufacturingBundle};
pub use pours::{evaluate_copper_pour, AntiPadVoid, CopperPour, PourAnalysis, ThermalReliefSpec};
pub use stackup::{CopperLayer, PcbBoard, PcbStackup, TraceSegment, Via};