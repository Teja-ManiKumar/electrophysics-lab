//! `ep-core` — units, SHA-256-verified reference data, schema mirrors, and the
//! fail-closed admission controller (WP-1.2).
//!
//! No solver physics lives here (Phase 2+ crates); no UI code; no unsafe.

pub mod admission;
pub mod compute;
pub mod det_math;
pub mod elf_dwarf;
pub mod reference;
pub mod schema_types;
pub mod units;
pub mod uq_sobol;
pub mod yield_report;

pub use admission::{
    estimate_mna_sparse_bytes, estimate_pde_mesh_bytes, estimate_quantum_density_matrix_bytes,
    estimate_quantum_statevector_bytes, safe_memory_budget_bytes, AdmissionBudgets,
    AdmissionController, AdmissionDecision, AdmissionRequest, ExecutionProfile, ARENA_MAX_BYTES,
    MNA_MAX_NODES, MNA_MAX_VOLTAGE_SOURCES, NATIVE_DESKTOP_ARENA_MAX_BYTES,
    NATIVE_DESKTOP_MNA_MAX_NODES, NATIVE_DESKTOP_MNA_MAX_VOLTAGE_SOURCES,
    NATIVE_DESKTOP_MONTE_CARLO_MAX_TRIALS, NATIVE_DESKTOP_QUANTUM_DM_MAX_QUBITS,
    NATIVE_DESKTOP_QUANTUM_SV_MAX_QUBITS, NATIVE_DESKTOP_THERMAL_MAX_COLS,
    NATIVE_DESKTOP_THERMAL_MAX_ROWS, NATIVE_SIGNOFF_ARENA_MAX_BYTES, NATIVE_SIGNOFF_MNA_MAX_NODES,
    NATIVE_SIGNOFF_MNA_MAX_VOLTAGE_SOURCES, NATIVE_SIGNOFF_MONTE_CARLO_MAX_TRIALS,
    NATIVE_SIGNOFF_QUANTUM_DM_MAX_QUBITS, NATIVE_SIGNOFF_QUANTUM_SV_MAX_QUBITS,
    NATIVE_SIGNOFF_THERMAL_MAX_COLS, NATIVE_SIGNOFF_THERMAL_MAX_ROWS,
    QUANTUM_INTERACTIVE_MAX_QUBITS, QUANTUM_STATEVECTOR_BROWSER_MAX_QUBITS, THERMAL_MAX_COLS,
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
pub use units::{Ampere, Celsius, Kelvin, Meter, Ohm, Second, SiDim, Volt, Watt};
pub use yield_report::{
    aggregate_yield_report, aggregate_yield_report_for_lab,
    aggregate_yield_report_with_required_domains, ipc2221_copper_ampacity_a,
    resolve_validation_tier, unknown_insufficient_data_report, wilson_score_95, ActiveDesignDevice,
    ActiveDesignSpec, ActiveDesignTrace, ConditionalSimulatedYield, EndOfLifeReliabilitySummary,
    FailureDomain, HardwareQualificationStatus, LabScope, PcbTraceAmpacitySummary,
    PerQubitCollisionMetric, PhysicalHardwareQualification, PhysicsBuildSuccessReport,
    QuantumYieldAttribution, RankedFailureAttribution, TestedEnvelope, TrialDomainRecord,
    TrialFailureFlag, ValidationTier, WilsonInterval, YieldReport, YieldStatus, WILSON_Z_95,
    YIELD_REPORT_FORMAT,
};

pub use elf_dwarf::{
    build_minimal_elf32_with_dwarf, parse_elf32, DwarfLineEntry, Elf32Image, ElfArch,
    ElfLoadSegment, ElfSymbol, EM_AVR, EM_RISCV, MAX_ELF_BYTES,
};

pub use compute::{
    axpy, check_all_finite, complex_axpy, complex_dot_conj, default_num_threads, dot,
    gemm_complex_soa, gemm_f64, is_all_finite, neumaier_sum, nrm2, set_default_num_threads,
    spmv_csr, spmv_csr_complex, ComplexCsrMatrixRef, ComplexSoaMut, ComplexSoaSlice, ComputeConfig,
    ComputeError, CsrMatrixRef, DEFAULT_GEMM_TILE, DET_REDUCE_BLOCK,
};
pub use det_math::{det_exp, det_ln, det_powf, det_tanh};
pub use uq_sobol::{
    compute_pce_sobol, compute_sobol_indices, eval_orthonormal_hermite, eval_orthonormal_legendre,
    gauss_hermite_prob_rule, gauss_legendre_prob_rule, generate_sobol_matrix, inv_normal_cdf_det,
    ishigami_eval, ishigami_params, sample_lhs, sobol_direction_numbers, sobol_point_unit,
    GlobalUqSobolRequest, InputDistribution, PceSobolReport, SobolParameterSensitivity,
    SobolScrambleKind, SobolSensitivityReport, UqParameterSpec, MAX_SOBOL_DIM,
};
