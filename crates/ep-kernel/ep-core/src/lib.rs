//! `ep-core` — units, SHA-256-verified reference data, schema mirrors, and the
//! fail-closed admission controller (WP-1.2).
//!
//! No solver physics lives here (Phase 2+ crates); no UI code; no unsafe.

pub mod admission;
pub mod det_math;
pub mod elf_dwarf;
pub mod reference;
pub mod schema_types;
pub mod units;
pub mod yield_report;

pub use admission::{
    AdmissionBudgets, AdmissionController, AdmissionDecision, AdmissionRequest, ARENA_MAX_BYTES,
    MNA_MAX_NODES, MNA_MAX_VOLTAGE_SOURCES, QUANTUM_INTERACTIVE_MAX_QUBITS, THERMAL_MAX_COLS,
    THERMAL_MAX_ROWS,
};
pub use reference::{
    parse_reference_data, sha256_hex, verify_entry, verify_library_dir, verify_manifest_bytes,
    Constant, CopperMaterial, FundamentalConstants, LibraryError, Manifest, ManifestEntry,
    ReferenceData,
};
pub use schema_types::{
    BlochState, CircuitFrame, CustomIc, EplabProject, ExperimentBundle, IcMacroModel, IcPin,
    IcTimingArc, ProjectComponent, ProjectIntegrity, ProjectWire, ProjectWorkspace,
    ProvenanceBadge, ProvenanceFrame, SolverFrame, ThermalFrame,
};
pub use units::{Ampere, Celsius, Kelvin, Meter, Ohm, Second, Volt, Watt};
pub use yield_report::{
    aggregate_yield_report, aggregate_yield_report_for_lab,
    aggregate_yield_report_with_required_domains, wilson_score_95, ConditionalSimulatedYield,
    FailureDomain, HardwareQualificationStatus, LabScope, PhysicalHardwareQualification,
    PhysicsBuildSuccessReport, RankedFailureAttribution, TestedEnvelope, TrialDomainRecord,
    TrialFailureFlag, ValidationTier, WilsonInterval, YieldReport, YieldStatus, WILSON_Z_95,
    YIELD_REPORT_FORMAT,
};

pub use elf_dwarf::{
    build_minimal_elf32_with_dwarf, parse_elf32, DwarfLineEntry, Elf32Image, ElfArch,
    ElfLoadSegment, ElfSymbol, EM_AVR, EM_RISCV, MAX_ELF_BYTES,
};

pub use det_math::{det_exp, det_ln, det_powf, det_tanh};
