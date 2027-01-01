//! `ep-circuit` — kernel MNA DC solver (WP-2.1) with BSIM-level calibrated
//! MOSFET evaluation (WP-2.2).
//!
//! Stamps: R, V, I sources, symmetric drain/source Shichman–Hodges MOSFET
//! (default, parity oracle `packages/physics-engine/src/mna.mjs`) or the
//! ngspice-calibrated BSIM level (`bsim`/`bsim_tables` — SKY130A
//! `nfet_01v8`/`pfet_01v8` and FreePDK45 PTM profiles, charge-conserving
//! Cgs/Cgd, 1.95 V SKY130 core SOA telemetry). Newton–Raphson with numeric
//! Jacobian, damped stepping, source stepping (λ ∈ {0.05..1.0}), consistent
//! gmin escalation. Admission is enforced through `ep-core` (≤64 nodes /
//! ≤32 voltage sources, fail-closed) before any allocation; uncharacterized
//! BSIM profiles are refused fail-closed. Parity oracle:
//! `packages/physics-engine/src/mna.mjs`.

pub mod acausal_dae;
pub mod acausal_lang;
pub mod analysis;
pub mod bjt_vbic;
pub mod bsim;
pub mod bsim4;
pub mod bsim_cmg;
pub mod bsim_tables;
#[cfg(test)]
mod bsim_tests;
pub mod dae_codegen;
pub mod dae_runtime;
pub mod devices;
pub mod emerging;
pub mod expr_device;
pub mod foundry_models;
pub mod harmonic_balance;
pub mod homotopy;
pub mod industrial;
pub mod invention_engine;
pub mod ltra;
pub mod monte_carlo;
pub mod mosfet;
pub mod netlist;
pub mod power_devices;
pub mod psp;
pub mod rf_pss;
pub mod sensitivity;
pub mod solver;
pub mod sparse;
pub mod spice_io;
pub mod tcad_2d;
#[cfg(test)]
mod tests;
pub mod transient;
pub mod va_compiler;

pub use acausal_dae::{
    build_electro_thermal_loop_spec, build_index2_parallel_capacitors_spec,
    build_index3_pendulum_spec, compile_acausal_dae, run_acausal_dae_preset, AcausalCompileReport,
    AcausalEquationSpec, AcausalIntegratorKind, AcausalSimOptions, AcausalSimReport,
    AcausalSimSample, AcausalSystemSpec, BltBlockSummary, CompiledAcausalDae, ConnectorDomain,
    ConnectorTerminal, ConservationNode, HybridAcausalSystem, HybridEventSpec,
};
pub use acausal_lang::{
    compile_acausal_language, connector_domain_dims, preset_acausal_bouncing_ball_src,
    preset_acausal_dc_motor_src, preset_acausal_hydraulic_actuator_src, simulate_acausal_language,
    AcausalDiagnostic, AcausalLangSample, AcausalLangSimOptions, AcausalLangSimReport,
    CompiledAcausalLangModel, FlattenedConnector,
};
pub use analysis::{
    run_spice_ac_bode, run_spice_dc_sweep, run_spice_op, run_spice_tran, run_spice_tran_adaptive,
    run_spice_tran_exact, AcBodePoint, AcBodeReport, AdaptiveTranOptions, AdaptiveTranReport,
    DcSweepPoint, DcSweepReport, MultiNodeTranReport, TranPoint, TranReport,
};
pub use bjt_vbic::{eval_vbic, VbicEval, VbicParams};
pub use bsim::{
    bsim_junction_capacitances, bsim_junction_charges, capacitance_matrix,
    corner_table as bsim_corner_table, gate_capacitances, mosfet_current as bsim_mosfet_current,
    mosfet_current_at_condition as bsim_mosfet_current_at_condition,
    operating_point as bsim_operating_point,
    operating_point_at_condition as bsim_operating_point_at_condition,
    operating_point_self_heating, profile as bsim_profile, sample_device_perturbation,
    sample_passive_multiplier, sample_supply_multiplier, soa_check as bsim_soa_check,
    terminal_charges, terminal_charges_at_condition, verify_multicorner_anchor, BsimError,
    BsimJunctionCapParams, BsimModelId, BsimOp, BsimSelfHeatingOp, DeterministicSampler,
    DevicePerturbation, MosfetModel, OperatingCondition, PassiveToleranceClass, ProcessCorner,
    Region, SoaTelemetry, SupplyRippleClass,
};
pub use bsim4::{
    bsim4_card_for, bsim4_freepdk45_nfet, bsim4_freepdk45_pfet, bsim4_ihp_sg13g2_nfet,
    bsim4_ihp_sg13g2_pfet, bsim4_sky130a_nfet, bsim4_sky130a_nfet_wafer_cal, bsim4_sky130a_pfet,
    bsim4_sky130a_pfet_wafer_cal, eval_bsim4, select_bsim4_bin, Bsim4Bin, Bsim4Card, Bsim4Error,
    Bsim4Eval, Bsim4Instance,
};
pub use bsim_cmg::{
    bsim_cmg_asap7_nfet_rvt, bsim_cmg_asap7_pfet_rvt, bsim_cmg_card_for, eval_bsim_cmg,
    solve_asap7_inverter_vout, solve_cmg_surface_potential_halley, BsimCmgCard, BsimCmgError,
    BsimCmgEval, BsimCmgInstance, MultiGateArch,
};
pub use dae_codegen::{
    build_thermal_electrical_ladder_spec, compile_dae_scalable,
    simulate_dynamic_dummy_deriv_pendulum, AliasEliminationReport, CompiledScalableDae,
    DynamicPendulumReport, DynamicPivotRecord, ScalableSccSummary,
};
pub use dae_runtime::{
    consistent_initialize_dae, radau_iia5_fixed_step, run_bouncing_ball_hybrid_benchmark,
    run_index3_pendulum_radau_benchmark, run_robertson_benchmark,
    run_switched_buck_hybrid_benchmark, solve_stiff_dae_adaptive, ConsistentInitResult,
    ConsistentInitSpec, DaeJacobianFn, DaeResidualFn, DaeRuntimeConfig, DaeRuntimeReport,
    HybridBouncingBallReport, HybridSwitchedBuckReport, Index3PendulumRadauReport,
    RadauFixedStepConfig, StiffDaeMethod,
};
pub use devices::{
    bjt_terminal_currents, diode_current, diode_current_and_conductance,
    diode_current_self_heating, diode_junction_charge_cap, BjtParams, BjtPolarity,
    DiodeJunctionCapParams, DiodeParams, DiodeSelfHeatingOp, SelfHeatingParams, VcvsParams,
};
pub use emerging::{
    step_landau_khalatnikov, step_reram_filament, step_team_memristor, FerroelectricLkParams,
    ReramParams, TeamMemristorParams,
};
pub use expr_device::{CustomDeviceExpr, CustomDeviceStamp, Dual, CUSTOM_DEVICE_PROVENANCE};
pub use foundry_models::{
    characterize_foundry_device, lookup_foundry_device, FoundryCharResult, FoundryDeviceClass,
    FoundryDeviceSpec, FoundryModelError, FoundryPdk, FourTerminalSoa, GF180MCU_FAMILIES,
    SKY130A_FAMILIES,
};
pub use harmonic_balance::{
    preset_rf_diode_rectifier_100mhz, preset_sky130_rf_pa_1ghz, solve_harmonic_balance,
    HarmonicBalanceReport, HbCapacitor, HbCircuitSpec, HbDiode, HbHarmonicBin, HbInductor,
    HbMosfet, HbOptions, HbResistor, HbRfSource, NodeHarmonicSpectrum,
};
pub use homotopy::{
    compute_voltage_limiting_scale, fetlim, pn_vcrit, pnjlim, HomotopyConvergenceInfo,
    HomotopyStage, VT_300K,
};
pub use industrial::{
    compute_bode_meas, compute_tran_meas, extract_step_directive, resolve_spice_params,
    run_spice_fourier, run_spice_noise, run_spice_step, BodeMeas, FourierReport, HarmonicBin,
    NoiseContributor, NoisePoint, NoiseReport, StepCornerRun, StepSweepReport, TranMeas,
};
pub use invention_engine::{
    run_component_invention, AlgebraicDecl, ComponentInventionReport, ComponentInventionRequest,
    Dim, DriveWaveformSpec, InventionComponentSpec, ParamDecl, StateDecl,
};
pub use ltra::{
    bessel_i0e, bessel_i1e, build_coupled_tline2_companion, build_ltra_companion, CoupledTline2,
    CoupledTline2State, LossyTline, LtraCompanion, LtraHistoryState,
};
pub use monte_carlo::{
    inv_normal_cdf, run_monte_carlo, run_monte_carlo_range, CornerSweepMode, FailureBreakdown,
    HistogramBin, MetricSummary, MonteCarloConfig, MonteCarloDeviceFamily, MonteCarloError,
    MonteCarloResult, TrialOutcome,
};
pub use mosfet::{mosfet_current, operating_point, MosfetParams, MosfetType, OperatingPoint};
pub use netlist::{Element, ElementKind, Netlist};
pub use power_devices::{
    eval_vdmos, simulate_vdmos_inductive_turn_on, vdmos_crss_f, VdmosBuckTurnOnReport, VdmosEval,
    VdmosParams,
};
pub use psp::{eval_psp, psp_nominal_nmos, PspCard, PspError, PspEval};
pub use solver::{
    kcl_max_residual, solve_dc, solve_dc_batch, solve_dc_default, solve_dc_homotopy,
    solve_dc_ser_ptc, solve_dc_warm, validate_dc_topology, BsimDeviceTelemetry, SolveError,
    SolveOptions, SolveResult, TopologyReport,
};
pub use sparse::{
    fill_reducing_ordering, SparseCscMatrix, SparseCsrMatrix, SparseLuFactor, SparseTripletBuilder,
};
pub use spice_io::{
    expand_subcircuits, export_spice, join_continuation_lines, parse_spice, parse_spice_value,
    parse_spice_with_veriloga, SpiceParseError,
};
pub use transient::{
    clamp_diode_current, Capacitor, ClampDiode, Inductor, IntegrationMethod, RailNortonStamp,
    ThermalNode, TransientCircuit, TransientError, TransientOptions, TransientState,
    TransientStepReport,
};
pub use va_compiler::{
    compile_veriloga, limexp_val_deriv, run_va_compile_and_sim, run_va_transient_series_r,
    CompiledVaModule, VaAnalysisKind, VaDcPoint, VaDeviceStamp, VaError, VaInstance, VaNoiseSource,
    VaParamBound, VaParamSpec, VaSimReport, VaSimRequest, VaTranSample, VA_DEFAULT_TEMP_K,
    VA_PRESET_EKV_MOSFET, VA_PRESET_RESISTOR, VA_PRESET_SHOCKLEY_DIODE, VA_PRESET_TUNNEL_DIODE,
};

use ep_core::admission::AdmissionController;
use std::sync::OnceLock;

static ADMISSION: OnceLock<AdmissionController> = OnceLock::new();

/// Process-wide admission controller with the default WP-1.2 budgets.
pub fn admission() -> &'static AdmissionController {
    ADMISSION.get_or_init(AdmissionController::new)
}

/// Convenience: solve against the process-wide default admission controller.
pub fn solve(netlist: &Netlist) -> Result<SolveResult, SolveError> {
    solve_dc(netlist, &SolveOptions::default(), admission())
}
