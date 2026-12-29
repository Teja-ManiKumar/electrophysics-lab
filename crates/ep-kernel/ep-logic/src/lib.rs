//! `ep-logic` — kernel event-driven multi-radix logic simulator (WP-3.1).
//!
//! Deterministic digital simulation for Binary (R=2), balanced Ternary (R=3),
//! Quaternary Q4 (R=4) and general Custom-Radix (`R ≥ 2`) logic families:
//!
//! - `(time, seq)`-ordered event queue (1 tick = 1 ps nominal) — the exact
//!   ordering contract of Phase 0 `js/core/events.js`,
//! - radix-parameterized gate algebra (min/max/mod-sum, threshold detectors),
//!   `'Z'` propagation, contention + oscillation detection,
//! - the four Phase 0 verified SKY130A Q4 primitives (`q4_thresh_det`,
//!   `q4_inv`, `q4_mux4`, `q4_half_adder`) and the named ternary cells, with
//!   constants embedded byte-exactly from `data/reference-library/03` + `/08`
//!   and SHA-256-verified through `ep-core` (Law 5: nothing invented),
//! - level maps `L_k = k·VDD/(R−1)`, noise-margin bounds
//!   `NM ≥ VDD/(2·(R−1))` + verified per-level margins, radix economy
//!   `E(R) = R/ln(R)`,
//! - structured event-stream output (`RunResult::events`) for WP-1.6's Logic
//!   Analyzer — the same pop sequence as the oracle.
//!
//! Parity oracle (03_PHYSICS §5 CI table): Phase 0 `js/labs/logic` —
//! **identical truth tables, identical event order**. Golden fixtures in
//! `tests/fixtures/*.json` were produced by the real Phase 0 engine
//! (`tests/generate_fixtures.mjs`); `cargo test` replays them event-for-event.
//!
//! Fail-closed honesty: unconnected inputs read `'Z'` (warning), `'Z'`
//! propagates, bus contention warns (last-write-wins by event order), and
//! oscillation aborts with the oracle's explicit event-storm error.

pub mod aig_mapper;
pub mod aig_synth;
pub mod algebra7;
pub mod alu;
pub mod asic_signoff;
pub mod characterize;
pub mod compiled_sim;
pub mod components;
pub mod custom_algebra;
pub mod engine;
pub mod equivalence;
pub mod formal_bmc;
pub mod hazard_synth;
pub mod liberty;
pub mod packager;
pub mod queue;
pub mod radix;
pub mod radix_synth;
pub mod rtl_ir;
pub mod rtl_opt;
pub mod sat_cdcl;
pub mod sv_frontend;
pub mod timing;
pub mod truth_table;
pub mod value;
pub mod verilog_io;
pub mod verilog_synth;

#[cfg(test)]
mod tests;

pub use aig_mapper::{
    bitblast_rtl_module, liberty_comb_cell_names, simulate_mapped_netlist,
    synthesize_and_techmap_rtl, synthesize_and_techmap_verilog, techmap_aig,
    techmap_preset_verilog, techmap_verilog, AigDff, AigGraph, AigLit, AigNode, MapObjective,
    MappedCell, MappedNetlist, SynthesisTechMapResult, TechMapSummary,
};
pub use aig_synth::{
    aig_balance, aig_fraig, aig_levels, aig_refactor, aig_rewrite, aig_strash, aig_to_mig,
    cec_verify_aig_vs_mapped, cec_verify_aigs, mapped_netlist_to_aig, mig_optimize, mig_to_aig,
    npn4_canonical, optimize_aig_mig, AigSynthReport, CecReport, FraigStats, MigDff, MigGraph,
    MigLit, MigNode, SatResult, SatSolver,
};
pub use algebra7::{
    eval_gate7, resolve_bus, resolve_multiradix_bus, resolve_multiradix_strength_bus,
    simulate_7state_network, voltage_to_multiradix_state_with_margins, BusResolution,
    DriveStrength, Gate7Spec, Logic7, MultiRadixBusReport, MultiRadixDriver, MultiRadixState,
    Network7Result,
};
pub use asic_signoff::{
    analyze_combinational_hazards, asic_signoff_preset_verilog, check_and_repair_antennas,
    check_ir_drop, estimate_clock_tree_skew, export_aiger_aag, export_smt2_miter,
    run_asic_signoff_pipeline, run_mcmm_sta_signoff, verify_formal_equivalence, AntennaNetReport,
    AntennaSignoffReport, AsicSignoffConfig, AsicSignoffIpcSummary, AsicSignoffReport, CtsReport,
    FormalEquivReport, FormalEquivStatus, HazardFinding, HazardKind, HazardReport, IrDropReport,
    IrDropTile, McmmSignoffBundle,
};
pub use characterize::{
    characterize_cell_arcs, half_adder_binary_cell, inv1_cell, nand2_cell, noise_margins,
    q4_level_margins_v, run_arc, sweep_vtc, worst_leakage_w, ArcProvenance, ArcRow, ArcRun,
    CellTiming, CharError, CharLevel, CharacterizationConfig, CharacterizedArc, Device,
    OperatingCorner, OutDir, TimingLibrary, TransNetlist, TransientConfig, INV_W_N_UM, INV_W_P_UM,
    L_UM,
};
pub use compiled_sim::{
    decode_fst, encode_fst, parse_sdf, AssertionFailure, BusContentionWarning, CompiledCycleSim,
    DelayPairPs, EventGateSim, EventSimSummary, FstWaveform, SdfCorner, SdfDatabase,
    SdfInterconnect, SdfIoPath, SdfTimingCheck, SdfTriplet, SimAssertionSpec, SimGate, SimGateKind,
    SimNetDecl, SimNetlist, TimingCheckKind, TimingCheckViolation, VcdStreamWriter,
};
pub use components::FsmTransition;
pub use custom_algebra::{
    analyze_operator_laws, builtin_algebra_preset, compile_custom_operator, eval_custom_dag,
    CompiledOperator, CustomAlphabet, CustomDagGate, CustomOperatorSpec, OperatorDef, OperatorLaws,
};
pub use engine::{
    run_logic, Block, CallbackTag, EventRecord, InputTag, LogicDiagram, PortRef, ProbeRecord,
    RunError, RunOptions, RunResult, RunStats, Wire,
};
pub use equivalence::{
    check_symbolic_equivalence, CounterexampleWitness, EquivalenceReport, MddManager,
    OutputEquivalence, SymbolicCircuit, SymbolicGate,
};
pub use formal_bmc::{
    export_btor2, export_smt2_bmc, independently_verify_trace, parse_btor2, run_bmc,
    run_k_induction, solve_smt2_qfbv, BvNode, BvOp, CounterexampleTrace, ExprId, FormalBmcReport,
    FormalVerdict, InputDecl, SafetyProperty, Smt2SolveResult, StateDecl, TraceCycle,
    TransitionSystem,
};
pub use hazard_synth::{
    minimize_boolean_qm, simulate_hazards_and_oscillation, synthesize_fsm, DelayModel,
    FsmMachineKind, FsmStateDef, FsmSynthRequest, FsmSynthResult, FsmTraceStep, FsmTransitionDef,
    GlitchEvent, GlitchKind, HazardSimReport, HazardSimRequest, PrimeImplicant, QmMinimizeRequest,
    QmMinimizeResult, SignalTransition, TimingGateSpec, WaveformPoint,
};
pub use liberty::{
    eval_liberty_function_scalar, eval_liberty_function_tt4, eval_liberty_function_tt6,
    gf180mcu_fd_sc_mcu7t5v0_builtin_liberty, gf180mcu_fd_sc_mcu7t5v0_builtin_liberty_source,
    parse_liberty, sky130a_hd_builtin_liberty, sky130a_hd_builtin_liberty_source,
    validate_liberty_functional_completeness, CcsReceiverCap, CeffDelayResult, LibCell, LibFfSpec,
    LibInternalPower, LibPin, LibPinDir, LibTimingArc, LibertyCompletenessReport, LibertyError,
    LibertyLibrary, LutTemplate, NldmLut2d, PiLoadModel,
};
pub use queue::{
    EventPayload, EventQueue, EventRegion, StratifiedTimingWheel, WheelEvent,
    DEFAULT_MAX_DELTAS_PER_TICK,
};
pub use radix::{
    radix_economy, radix_economy_log2, verify_multiradix_pvt_noise_margins, InterLevelMargin,
    MultiRadixCellStyle, MultiRadixMarginCornerReport, MultiRadixMarginSignoffReport,
    MultiRadixPvtCorner, Radix, RadixConstants,
};
pub use radix_synth::{
    find_nradix_counterexamples, generate_nradix_boundary_vectors, map_mvl_gate_to_cells,
    synthesize_multidigit_radix_alu, synthesize_mvl_qm_cover, synthesize_nradix_truth_table,
    synthesize_ternary_full_adder, verify_gate_romdd_equivalence, verify_mvl_mna_voltage_margins,
    CounterexampleSearchConfig, CounterexampleSearchReport, MappedMvlCell, MvlMinimizeStrategy,
    MvlMnaBoundaryCheck, MvlMnaMarginReport, MvlPhysicalMapReport, NRadixCounterexample,
    NRadixFunction, NRadixSynthRequest, PostImplicantCube, RomddEquivReport,
    SynthesizedMultiDigitAlu, SynthesizedNRadixGate, SynthesizedTernaryFullAdder, TernaryEncoding,
    VerificationCoverageMode,
};
pub use rtl_ir::{
    compile_verilog_to_rtl_ir, compile_verilog_to_rtl_ir_with_opt, extract_fsms,
    infer_registers_and_memories, lower_processes, optimize_rtl_module, parse_verilog_to_rtl_ir,
    rtl_ir_preset_verilog, simulate_rtl_ir, BinaryOp, ExtractedFsm, FsmArc, InferredMemory,
    InferredRegister, PortDir, RtlCell, RtlCellKind, RtlCompileReport, RtlExpr, RtlIrError,
    RtlModule, RtlOptStats, RtlProcess, RtlStmt, RtlWire, Sensitivity, SignalRef, UnaryOp,
};
pub use rtl_opt::{
    detect_async_set_reset_conflicts, detect_combinational_loops, estimate_rtl_gate_area,
    extract_advanced_fsms, infer_advanced_memories, pass_opt_expr, pass_opt_merge,
    pass_opt_muxtree, pass_opt_share, pass_proc_dffe_and_classify, recode_fsm_in_module,
    run_rtl_opt_pipeline, topological_sort_comb_cells, validate_rtl_netlist, AdvancedFsmInfo,
    AdvancedMemoryReport, ClassifiedFlipFlop, FlipFlopKind, FsmEncoding, FsmRecodeReport,
    MemoryMappingKind, MemoryPortTopology, RtlOptError, RtlOptPipelineConfig, RtlOptPipelineReport,
    SigChunk, SigSpec,
};
pub use sat_cdcl::{
    cdcl_cec_aigs, luby, solve_cnf, verify_cnf_model, verify_drat_proof, CdclCecCounterexample,
    CdclCecReport, CdclCecVerdict, CdclConfig, CdclSatResult, CdclSolver, CdclStats, DratProof,
    DratStep, Lit, TseitinEncoder,
};
pub use sv_frontend::{
    compile_sv_to_rtl_ir, elaborate_sv_project, elaborate_sv_project_with_opt, parse_sv_design,
    parse_sv_project, preprocess_sv_project, tokenize_sv, ExprType, SourceLoc, SvConstVal,
    SvDesignAst, SvDiagSeverity, SvDiagnostic, SvElaboratedDesign, SvFrontendError, SvProject,
    TimescaleSpec,
};
pub use timing::{
    analyze_cdc_rdc, analyze_mcmm_sta, analyze_spef_net_rc, analyze_sta_scenario,
    analyze_static_timing, check_dynamic_timing, combine_wire_slew_peri, parse_sdc, parse_spef,
    CdcFinding, CdcRdcReport, CdcViolationKind, ClockTreeSpec, ClockTreeStage, DynamicTimingReport,
    McmmStaReport, RcSinkMetrics, SdcClock, SdcClockGroup, SdcClockGroupKind, SdcClockUncertainty,
    SdcConstraints, SdcFalsePath, SdcGeneratedClock, SdcMulticyclePath, SdcPortDelay, SpefCap,
    SpefConn, SpefDatabase, SpefNet, SpefNetRcModel, SpefResistor, StaCornerConfig,
    StaEndpointPath, StaModeConfig, StaPathStage, StaScenarioReport, StaticTimingReport,
    TimingPath, TimingViolation, TimingViolationKind,
};
pub use truth_table::{truth_table, TruthRow, TruthTable};
pub use value::{
    resolve_strength7_bus, Bit4, Logic4Vec, LogicValue, Strength7, Strength7Resolution,
};
pub use verilog_io::{export_rtl_module_systemverilog, export_vcd, export_verilog, VerilogError};
pub use verilog_synth::{
    synthesize_systemverilog_project, synthesize_verilog, SynthSummary, SynthesizedRtl,
    VerilogSynthError, VerilogSynthOptions,
};

#[cfg(test)]
mod sanity {
    use super::*;

    /// The verified reference data behind every constant in this crate must
    /// verify against its sealed manifest (fail-closed, Law 5).
    #[test]
    fn embedded_reference_library_is_sealed() {
        radix::verify_embedded_reference().expect("03 + 08 reference data sealed by MANIFEST.json");
    }
}
