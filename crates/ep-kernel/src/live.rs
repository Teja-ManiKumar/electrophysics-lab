//! WP-8.1 shared live kernel dispatcher for native Tauri IPC and `ep-kernel-wasm`.
//!
//! Both transports serialize the exact same `LiveRequest` / `LiveResponse` wire
//! contract and enforce `ep-core` admission before allocating solver state.

use ep_chip::gpu::{GpuConfig, LaneOutcome, WarpScheduler};
use ep_chip::soc::{compare_architectures, CompareOptions, DvfsAction, DvfsController};
use ep_chip::tpu::{Q4DequantTable, QdqScales, SystolicTpu, TpuConfig};
use ep_chip::twin::TwinCpu;
use ep_circuit::{solve_dc, ElementKind, MosfetParams, MosfetType, Netlist, SolveOptions};
use ep_core::admission::{AdmissionController, AdmissionRequest, ExecutionProfile};
use ep_core::schema_types::{
    CircuitFrame, ProvenanceBadge, ProvenanceFrame, SolverFrame, ThermalFrame,
};
use ep_logic::alu::{AluComposer, AluFamily};
use ep_logic::characterize::{CharacterizationConfig, OperatingCorner, TimingLibrary};
use ep_logic::components::ComponentKind;
use ep_logic::packager::{Conditions, Footprint};
use ep_logic::radix::{radix_economy, Radix, RadixConstants};
use ep_logic::{truth_table, LogicValue};
use ep_quantum::hybrid::{
    bell_control_program, feedback_control_program, ghz_control_program, run_hybrid, HybridConfig,
};
use ep_quantum::lindblad::{ops, rotation, Axis, Mulberry32};
use ep_quantum::mps::{admit_mps, mps_working_set_bytes, Gate2, MpsSim};
use ep_quantum::optimizer::{
    build_experiment_bundle, run_coinventor, validate_experiment_bundle, BundleMeta,
    DragGateObjective, GateKind, NmOpts, ObjectiveFn, ParamBound, SpsaOpts,
};
use ep_quantum::qasm::{parse_qasm, run_qasm_with_noise, QasmNoiseConfig};
use ep_quantum::qec::{
    admit_qec_frame, esm_bit_flip_logical_error_rate, esm_surface_logical_error_rate,
    qec_frame_working_set_bytes, CircuitLevelNoise, DecoderKind, PauliFrame, RotatedSurfaceCode,
};
use ep_thermal::cryo::{verified_cryostat, DilutionCryostat};
use ep_thermal::pde::{BoundaryMode, Scheme, ThermalGrid2D};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

#[path = "live_avr_session.rs"]
mod live_avr_session;
#[path = "live_cosim.rs"]
mod live_cosim;
#[path = "live_logic_silicon.rs"]
mod live_logic_silicon;
#[path = "live_logic_wave5.rs"]
mod live_logic_wave5;
#[path = "live_mcu_cosim.rs"]
pub mod live_mcu_cosim;
pub use live_mcu_cosim::{
    assemble_buck_pid_firmware_words, run_closed_loop_buck_firmware_cosim,
    run_closed_loop_buck_firmware_from_hex, ClosedLoopPowerCosimReport,
    ClosedLoopPowerCosimRequest,
};
#[path = "live_spice.rs"]
mod live_spice;
#[path = "live_track12.rs"]
mod live_track12;
#[path = "live_v3_arbitrary.rs"]
mod live_v3_arbitrary;
#[path = "live_v6.rs"]
mod live_v6;
#[path = "live_v6_phase2.rs"]
mod live_v6_phase2;
#[path = "live_wave10.rs"]
mod live_wave10;
#[path = "live_wave7.rs"]
mod live_wave7;
#[path = "live_wave8.rs"]
mod live_wave8;
#[path = "live_wave9.rs"]
mod live_wave9;

pub const KERNEL_PROTOCOL_VERSION: &str = "ep-kernel/live/1";
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024; // 1 MiB browser interactive bound
pub const MAX_NATIVE_RESPONSE_BYTES: usize = 64 * 1024 * 1024; // 64 MiB native desktop/signoff bound

static FRAME_COUNTER: AtomicU64 = AtomicU64::new(1);
static TIMING_LIB: OnceLock<Result<TimingLibrary, String>> = OnceLock::new();

fn cached_timing_library() -> Result<&'static TimingLibrary, String> {
    let res = TIMING_LIB.get_or_init(|| {
        TimingLibrary::characterize(&CharacterizationConfig::default())
            .map_err(|e| format!("timing library characterization failed: {e:?}"))
    });
    match res {
        Ok(lib) => Ok(lib),
        Err(e) => Err(e.clone()),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveRequest {
    pub version: String,
    pub request_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub execution_profile: Option<ExecutionProfile>,
    pub payload: LivePayload,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LivePayload {
    Idle,
    AdmissionCheck {
        request: AdmissionRequest,
    },
    CircuitDc {
        nodes: Vec<String>,
        elements: Vec<CircuitElementInput>,
    },
    ThermalStep {
        cols: usize,
        rows: usize,
        #[serde(rename = "dtS")]
        dt_s: f64,
        steps: usize,
        #[serde(rename = "powerW")]
        power_w: f64,
        #[serde(rename = "drivePowerW", default = "default_drive_w")]
        drive_power_w: f64,
        #[serde(rename = "dxM", default)]
        dx_m: Option<f64>,
        #[serde(rename = "thicknessM", default)]
        thickness_m: Option<f64>,
        #[serde(rename = "rhoCpJM3k", default)]
        rho_cp_j_m3k: Option<f64>,
        #[serde(rename = "kWMk", default)]
        k_w_mk: Option<f64>,
        #[serde(rename = "tAmbK", default)]
        t_amb_k: Option<f64>,
        #[serde(rename = "hWM2k", default)]
        h_w_m2k: Option<f64>,
    },
    LogicAnalyze {
        radix: u32,
        gate: String,
    },
    LogicAlu {
        family: String,
    },
    ChipStep {
        #[serde(rename = "programWords", default)]
        program_words: Vec<u32>,
        #[serde(rename = "maxCycles", default = "default_max_cycles")]
        max_cycles: usize,
        #[serde(default = "default_dim")]
        m: u64,
        #[serde(default = "default_dim")]
        n: u64,
        #[serde(default = "default_dim")]
        k: u64,
        #[serde(rename = "tileTempsC", default)]
        tile_temps_c: Vec<f64>,
    },
    ChipGpu {
        lanes: usize,
        #[serde(rename = "warpWidth", default = "default_warp_width")]
        warp_width: usize,
        #[serde(default = "default_seed")]
        seed: u32,
        #[serde(rename = "divergentMod", default)]
        divergent_mod: usize,
    },
    ChipTpu {
        mode: String,
        #[serde(default = "default_tpu_dim")]
        m: usize,
        #[serde(default = "default_tpu_dim")]
        n: usize,
        #[serde(default = "default_tpu_dim")]
        k: usize,
        #[serde(rename = "gridP", default = "default_grid_p")]
        grid_p: usize,
    },
    QuantumQasm {
        qasm: String,
        #[serde(default = "default_seed")]
        seed: u32,
        #[serde(rename = "readoutFidelity", default = "default_fidelity")]
        readout_fidelity: f64,
        #[serde(rename = "depol1q", default)]
        depol_1q: Option<f64>,
        #[serde(rename = "depol2q", default)]
        depol_2q: Option<f64>,
        #[serde(rename = "leakage2", default)]
        leakage_2: Option<f64>,
        #[serde(rename = "zzCrosstalkRad", default)]
        zz_crosstalk_rad: Option<f64>,
        #[serde(rename = "t1S", default)]
        t1_s: Option<f64>,
        #[serde(rename = "t2S", default)]
        t2_s: Option<f64>,
    },
    QuantumHybrid {
        #[serde(default = "default_hybrid_program")]
        program: String,
        #[serde(rename = "nQubits", default = "default_hybrid_qubits")]
        n_qubits: usize,
        #[serde(rename = "clockMhz", default = "default_hybrid_clock")]
        clock_mhz: f64,
        #[serde(rename = "drivePowerW", default = "default_hybrid_drive_w")]
        drive_power_w: f64,
        #[serde(default = "default_seed")]
        seed: u32,
        #[serde(rename = "readoutFidelity")]
        readout_fidelity: Option<f64>,
    },
    QuantumQec {
        code: String,
        p: f64,
        trials: usize,
        #[serde(default = "default_seed")]
        seed: u32,
        #[serde(default = "default_qec_distance")]
        distance: usize,
        #[serde(rename = "nQubits", default)]
        n_qubits: usize,
        #[serde(default = "default_qec_decoder")]
        decoder: String,
        #[serde(rename = "circuitLevelNoise", default)]
        circuit_level_noise: bool,
        #[serde(rename = "readoutError", default)]
        readout_error: Option<f64>,
        #[serde(rename = "crosstalkError", default)]
        crosstalk_error: Option<f64>,
        #[serde(rename = "twoQubitError", default)]
        two_qubit_error: Option<f64>,
    },
    QuantumMps {
        #[serde(rename = "nQubits")]
        n_qubits: usize,
        #[serde(rename = "chiMax")]
        chi_max: usize,
        #[serde(default = "default_mps_circuit")]
        circuit: String,
        #[serde(default = "default_mps_layers")]
        layers: usize,
        #[serde(default = "default_seed")]
        seed: u32,
    },
    CoInventor {
        domain: String,
        #[serde(default = "default_coinventor_seed")]
        seed: u32,
        #[serde(rename = "spsaIterations", default = "default_coinventor_spsa")]
        spsa_iterations: usize,
        #[serde(rename = "nmIterations", default = "default_coinventor_nm")]
        nm_iterations: usize,
        #[serde(rename = "evalBudget", default = "default_coinventor_budget")]
        eval_budget: usize,
        #[serde(rename = "initialParams", default)]
        initial_params: Option<Vec<f64>>,
    },
    CircuitCornerEval {
        #[serde(default = "default_corner_device")]
        device: String,
        #[serde(default = "default_corner_name")]
        corner: String,
        #[serde(rename = "tempC", default = "default_corner_temp_c")]
        temp_c: f64,
        #[serde(rename = "vgsV", default = "default_corner_bias_v")]
        vgs_v: f64,
        #[serde(rename = "vdsV", default = "default_corner_bias_v")]
        vds_v: f64,
        #[serde(rename = "vbsV", default)]
        vbs_v: Option<f64>,
        #[serde(rename = "wUm")]
        w_um: Option<f64>,
        #[serde(rename = "lUm")]
        l_um: Option<f64>,
        #[serde(default)]
        seed: Option<u64>,
        #[serde(rename = "resistorTol", default)]
        resistor_tol: Option<String>,
        #[serde(rename = "supplyRipple", default)]
        supply_ripple: Option<String>,
    },
    MonteCarloSweep {
        #[serde(rename = "deviceFamily", default = "default_mc_device_family")]
        device_family: String,
        #[serde(default = "default_mc_trials")]
        trials: usize,
        #[serde(default = "default_mc_seed")]
        seed: u64,
        #[serde(rename = "cornerMode", default = "default_mc_corner_mode")]
        corner_mode: String,
        #[serde(rename = "nominalTempC", default = "default_corner_temp_c")]
        nominal_temp_c: f64,
        #[serde(rename = "tempSigmaC", default = "default_mc_temp_sigma")]
        temp_sigma_c: f64,
        #[serde(rename = "nominalVddV", default = "default_corner_bias_v")]
        nominal_vdd_v: f64,
        #[serde(rename = "supplyRipple", default = "default_mc_tol")]
        supply_ripple: Option<String>,
        #[serde(rename = "resistorTol", default = "default_mc_tol")]
        resistor_tol: Option<String>,
        #[serde(rename = "capacitorTol", default = "default_mc_tol")]
        capacitor_tol: Option<String>,
        #[serde(rename = "includeMismatch", default = "default_true")]
        include_mismatch: bool,
        #[serde(rename = "loadROhm", default = "default_mc_load_r")]
        load_r_ohm: f64,
        #[serde(rename = "loadCFf", default = "default_mc_load_c")]
        load_c_ff: f64,
        #[serde(rename = "clockMhz", default = "default_mc_clock_mhz")]
        clock_mhz: f64,
        #[serde(rename = "maxDelayPs", default = "default_mc_max_delay")]
        max_delay_ps: f64,
        #[serde(rename = "maxPowerUw", default = "default_mc_max_power")]
        max_power_uw: f64,
        #[serde(default = "default_mc_nodes")]
        nodes: usize,
        #[serde(rename = "voltageSources", default = "default_mc_vsources")]
        voltage_sources: usize,
        #[serde(rename = "startTrial", default)]
        start_trial: usize,
        #[serde(rename = "chunkSize", default)]
        chunk_size: Option<usize>,
        #[serde(rename = "includeSamples", default)]
        include_samples: bool,
        #[serde(rename = "maxWorkers", default)]
        max_workers: Option<usize>,
        #[serde(rename = "arenaBytesOverride", default)]
        arena_bytes_override: Option<u64>,
    },
    YieldReport {
        #[serde(rename = "deviceFamily", default = "default_mc_device_family")]
        device_family: String,
        #[serde(default = "default_mc_trials")]
        trials: usize,
        #[serde(default = "default_mc_seed")]
        seed: u64,
        #[serde(rename = "cornerMode", default = "default_mc_corner_mode")]
        corner_mode: String,
        #[serde(rename = "nominalTempC", default = "default_corner_temp_c")]
        nominal_temp_c: f64,
        #[serde(rename = "tempSigmaC", default = "default_mc_temp_sigma")]
        temp_sigma_c: f64,
        #[serde(rename = "nominalVddV", default = "default_corner_bias_v")]
        nominal_vdd_v: f64,
        #[serde(rename = "supplyRipple", default = "default_mc_tol")]
        supply_ripple: Option<String>,
        #[serde(rename = "resistorTol", default = "default_mc_tol")]
        resistor_tol: Option<String>,
        #[serde(rename = "capacitorTol", default = "default_mc_tol")]
        capacitor_tol: Option<String>,
        #[serde(rename = "maxDelayPs", default = "default_mc_max_delay")]
        max_delay_ps: f64,
        #[serde(default = "default_yr_radix")]
        radix: u32,
        #[serde(rename = "minNoiseMarginV", default = "default_yr_min_nm")]
        min_noise_margin_v: f64,
        #[serde(rename = "traceTempC", default)]
        trace_temp_c: Option<f64>,
        #[serde(rename = "pcbTempC", default)]
        pcb_temp_c: Option<f64>,
        #[serde(rename = "junctionTempC", default)]
        junction_temp_c: Option<f64>,
        #[serde(rename = "cryoLoadW", default)]
        cryo_load_w: Option<f64>,
        #[serde(rename = "uncalibratedComponents", default)]
        uncalibrated_components: Vec<String>,
        #[serde(rename = "labScope", default)]
        lab_scope: Option<String>,
        #[serde(rename = "drcLvsViolations", default)]
        drc_lvs_violations: Option<u32>,
        #[serde(rename = "socMaxPowerW", default)]
        soc_max_power_w: Option<f64>,
        #[serde(rename = "socPowerBudgetW", default)]
        soc_power_budget_w: Option<f64>,
        #[serde(rename = "pcbSiPiViolations", default)]
        pcb_si_pi_violations: Option<u32>,
        #[serde(rename = "qecPhysicalErrorRate", default)]
        qec_physical_error_rate: Option<f64>,
        #[serde(rename = "qecThresholdRate", default)]
        qec_threshold_rate: Option<f64>,
        #[serde(rename = "activeDesign", default)]
        active_design: Option<ep_core::ActiveDesignSpec>,
        #[serde(rename = "verifiedCalibrationSha256", default)]
        verified_calibration_sha256: Option<String>,
    },
    McuRun {
        #[serde(default = "default_mcu_firmware")]
        firmware: String,
        #[serde(rename = "vRefV", default = "default_mcu_vref")]
        v_ref_v: f64,
        #[serde(rename = "adcVoltagesV", default)]
        adc_voltages_v: Vec<f64>,
        #[serde(rename = "gpioInputsV", default)]
        gpio_inputs_v: std::collections::BTreeMap<String, f64>,
        #[serde(rename = "echoUs", default = "default_mcu_echo_us")]
        echo_us: u32,
        #[serde(rename = "maxSteps", default = "default_mcu_max_steps")]
        max_steps: u64,
    },
    SensorEval {
        #[serde(rename = "moduleId", default)]
        module_id: Option<String>,
        #[serde(default)]
        environment: ep_chip::EnvironmentState,
    },
    MixedSignalRun {
        #[serde(default = "live_v6::default_mixed_preset")]
        preset: String,
        #[serde(rename = "endPs", default = "live_v6::default_mixed_end_ps")]
        end_ps: u64,
        #[serde(rename = "vddV", default = "live_v6::default_vdd_5v")]
        vdd_v: f64,
        #[serde(rename = "rOhm", default = "live_v6::default_r_1k")]
        r_ohm: f64,
        #[serde(rename = "cF", default = "live_v6::default_c_100pf")]
        c_f: f64,
        #[serde(rename = "maxPinCurrentA", default = "live_v6::default_pin_max_a")]
        max_pin_current_a: f64,
    },
    AvrRun {
        #[serde(rename = "intelHex", default)]
        intel_hex: Option<String>,
        #[serde(default = "live_v6::default_avr_preset")]
        preset: String,
        #[serde(rename = "maxCycles", default = "live_v6::default_avr_cycles")]
        max_cycles: u64,
        #[serde(rename = "vCcV", default = "live_v6::default_vdd_5v")]
        v_cc_v: f64,
        #[serde(rename = "bodLevel", default = "live_v6::default_bod_level")]
        bod_level: String,
        #[serde(rename = "adcChannels", default)]
        adc_channels: Vec<live_v6::AvrAdcChannelInput>,
    },
    AvrSessionStart {
        #[serde(rename = "intelHex")]
        intel_hex: String,
        #[serde(
            rename = "boardProfile",
            default = "live_avr_session::default_board_profile"
        )]
        board_profile: String,
        #[serde(rename = "vCcV", default)]
        v_cc_v: Option<f64>,
        #[serde(rename = "bodLevel", default = "live_v6::default_bod_level")]
        bod_level: String,
        #[serde(rename = "spiLoopback", default)]
        spi_loopback: bool,
        #[serde(rename = "twiSlaves", default)]
        twi_slaves: BTreeMap<u8, Vec<u8>>,
    },
    AvrSessionStep {
        #[serde(default = "live_avr_session::default_session_step_cycles")]
        cycles: u64,
        #[serde(rename = "singleStep", default)]
        single_step: bool,
        #[serde(rename = "serialRx", default)]
        serial_rx: Option<String>,
        #[serde(rename = "digitalInputs", default)]
        digital_inputs: BTreeMap<String, Option<bool>>,
        #[serde(rename = "adcChannels", default)]
        adc_channels: Vec<live_v6::AvrAdcChannelInput>,
        #[serde(rename = "vCcV", default)]
        v_cc_v: Option<f64>,
        #[serde(default)]
        breakpoints: Vec<u16>,
    },
    AvrSessionReset,
    SpiceAnalyze {
        #[serde(default = "live_spice::default_spice_mode")]
        mode: String,
        #[serde(rename = "spiceSource")]
        spice_source: String,
        #[serde(rename = "sweepSource", default = "live_spice::default_sweep_source")]
        sweep_source: String,
        #[serde(rename = "probeNode", default = "live_spice::default_probe_node")]
        probe_node: String,
        #[serde(rename = "startV", default = "live_spice::default_sweep_start")]
        start_v: f64,
        #[serde(rename = "stopV", default = "live_spice::default_sweep_stop")]
        stop_v: f64,
        #[serde(default = "live_spice::default_sweep_points")]
        points: usize,
        #[serde(rename = "fStartHz", default = "live_spice::default_ac_start")]
        f_start_hz: f64,
        #[serde(rename = "fStopHz", default = "live_spice::default_ac_stop")]
        f_stop_hz: f64,
        #[serde(rename = "tStopS", default = "live_spice::default_t_stop_s")]
        t_stop_s: f64,
        #[serde(rename = "dtS", default = "live_spice::default_dt_s")]
        dt_s: f64,
        #[serde(rename = "tempC", default = "live_spice::default_temp_c")]
        temp_c: f64,
        #[serde(rename = "fundamentalHz", default)]
        fundamental_hz: Option<f64>,
        #[serde(rename = "stepParam", default)]
        step_param: Option<String>,
        #[serde(rename = "stepValues", default)]
        step_values: Vec<f64>,
        #[serde(rename = "stepAnalysis", default)]
        step_analysis: Option<String>,
    },
    LogicTimingHdl {
        #[serde(default = "live_logic_silicon::default_logic_preset")]
        preset: String,
        #[serde(rename = "verilogSource", default)]
        verilog_source: Option<String>,
        #[serde(
            rename = "clockPeriodPs",
            default = "live_logic_silicon::default_clock_period_ps"
        )]
        clock_period_ps: u64,
        #[serde(
            rename = "gateDelayPs",
            default = "live_logic_silicon::default_gate_delay_ps"
        )]
        gate_delay_ps: u64,
        #[serde(rename = "tHoldPs", default = "live_logic_silicon::default_t_hold_ps")]
        t_hold_ps: u64,
        #[serde(rename = "maxTicks", default = "live_logic_silicon::default_max_ticks")]
        max_ticks: u64,
    },
    SiliconTapeout {
        #[serde(
            rename = "cellKind",
            default = "live_logic_silicon::default_silicon_cell"
        )]
        cell_kind: String,
        #[serde(rename = "wNNm", default = "live_logic_silicon::default_w_n_nm")]
        w_n_nm: i32,
        #[serde(rename = "wPNm", default = "live_logic_silicon::default_w_p_nm")]
        w_p_nm: i32,
        #[serde(rename = "lNm", default = "live_logic_silicon::default_l_nm")]
        l_nm: i32,
        #[serde(rename = "injectDrcDefect", default)]
        inject_drc_defect: bool,
        #[serde(rename = "injectLvsMismatch", default)]
        inject_lvs_mismatch: bool,
    },
    RtlToGds {
        #[serde(rename = "verilogSource")]
        verilog_source: String,
        #[serde(
            rename = "clockPeriodPs",
            default = "live_logic_silicon::default_rtl_clock_period_ps"
        )]
        clock_period_ps: u64,
        #[serde(rename = "targetRows", default)]
        target_rows: usize,
        #[serde(rename = "wNNm", default = "live_logic_silicon::default_w_n_nm")]
        w_n_nm: i32,
        #[serde(rename = "wPNm", default = "live_logic_silicon::default_w_p_nm")]
        w_p_nm: i32,
        #[serde(rename = "lNm", default = "live_logic_silicon::default_l_nm")]
        l_nm: i32,
        #[serde(rename = "injectDrcDefect", default)]
        inject_drc_defect: bool,
    },
    Logic7State {
        #[serde(default)]
        inputs: std::collections::BTreeMap<String, ep_logic::algebra7::Logic7>,
        #[serde(default)]
        gates: Vec<ep_logic::algebra7::Gate7Spec>,
    },
    LogicCustomAlgebra {
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        alphabet: Option<ep_logic::custom_algebra::CustomAlphabet>,
        #[serde(default)]
        operators: Vec<ep_logic::custom_algebra::CustomOperatorSpec>,
        #[serde(default)]
        gates: Vec<ep_logic::custom_algebra::CustomDagGate>,
        #[serde(default)]
        inputs: std::collections::BTreeMap<String, u8>,
    },
    LogicEquivalence {
        radix: usize,
        lhs: ep_logic::equivalence::SymbolicCircuit,
        rhs: ep_logic::equivalence::SymbolicCircuit,
        #[serde(default)]
        alphabet: Option<ep_logic::custom_algebra::CustomAlphabet>,
        #[serde(rename = "customOperators", default)]
        custom_operators: Vec<ep_logic::custom_algebra::CustomOperatorSpec>,
    },
    MixedSignalCosim {
        #[serde(rename = "driverKind", default = "live_cosim::default_driver_kind")]
        driver_kind: String,
        #[serde(rename = "intelHex", default)]
        intel_hex: Option<String>,
        #[serde(rename = "avrPort", default = "live_cosim::default_avr_port")]
        avr_port: String,
        #[serde(rename = "pwmDuty", default = "live_cosim::default_pwm_duty")]
        pwm_duty: u8,
        #[serde(rename = "avrCycles", default = "live_cosim::default_avr_cycles")]
        avr_cycles: u64,
        #[serde(rename = "verilogSource", default)]
        verilog_source: Option<String>,
        #[serde(rename = "rtlOutputPin", default)]
        rtl_output_pin: Option<String>,
        #[serde(rename = "clockPeriodPs", default = "live_cosim::default_rtl_clock_ps")]
        clock_period_ps: u64,
        #[serde(rename = "endPs", default = "live_cosim::default_cosim_end_ps")]
        end_ps: u64,
        #[serde(rename = "vddV", default = "live_cosim::default_vdd_5v")]
        vdd_v: f64,
        #[serde(rename = "loadTopology", default = "live_cosim::default_load_topology")]
        load_topology: String,
        #[serde(rename = "rOhm", default = "live_cosim::default_r_1k")]
        r_ohm: f64,
        #[serde(rename = "cF", default = "live_cosim::default_c_47nf")]
        c_f: f64,
        #[serde(rename = "lH", default = "live_cosim::default_l_100uh")]
        l_h: f64,
        #[serde(rename = "ambientTempC", default = "live_cosim::default_ambient_c")]
        ambient_temp_c: f64,
        #[serde(rename = "rThetaCW", default = "live_cosim::default_r_theta")]
        r_theta_c_per_w: f64,
        #[serde(rename = "cThermalJPerC", default = "live_cosim::default_c_thermal")]
        c_thermal_j_per_c: f64,
    },
    PcbAnalyze {
        board: ep_pcb::PcbBoard,
        #[serde(rename = "tempC", default = "live_v6::default_temp_25c")]
        temp_c: f64,
        #[serde(rename = "signalRiseTimeNs", default = "live_v6::default_rise_1ns")]
        signal_rise_time_ns: f64,
        #[serde(rename = "segmentCurrentsA", default)]
        segment_currents_a: BTreeMap<String, f64>,
        #[serde(rename = "includeFabricationBundle", default)]
        include_fabrication_bundle: bool,
        #[serde(rename = "breadboardMode", default)]
        breadboard_mode: bool,
    },
    PcbManufacture {
        assembly: ep_pcb::PcbAssembly,
        #[serde(default)]
        rules: Option<ep_pcb::DrcRules>,
        #[serde(rename = "includeZipBase64", default)]
        include_zip_base64: bool,
    },
    PcbSipiSignoff {
        assembly: Box<ep_pcb::PcbAssembly>,
        #[serde(default)]
        config: Option<Box<ep_pcb::PcbSipiSignoffConfig>>,
        #[serde(default)]
        rules: Option<Box<ep_pcb::DrcRules>>,
        #[serde(rename = "includeZipBase64", default)]
        include_zip_base64: bool,
    },
    PcbKicadRoundtrip {
        #[serde(default = "live_v6::default_kicad_mode")]
        mode: String,
        #[serde(default)]
        assembly: Option<ep_pcb::PcbAssembly>,
        #[serde(rename = "kicadPcb", default)]
        kicad_pcb: Option<String>,
        #[serde(rename = "boardName", default = "live_v6::default_kicad_board_name")]
        board_name: String,
    },
    SchematicErc {
        components: Vec<ep_pcb::SchematicComponent>,
        #[serde(rename = "supplyV", default = "live_v6::default_vdd_5v")]
        supply_v: f64,
    },
    PcbRoute45 {
        #[serde(rename = "idPrefix", default = "live_v6::default_route_prefix")]
        id_prefix: String,
        net: String,
        layer: ep_pcb::CopperLayer,
        #[serde(rename = "widthMm", default = "live_v6::default_route_width")]
        width_mm: f64,
        #[serde(rename = "isPowerNet", default)]
        is_power_net: bool,
        #[serde(rename = "maxVoltageV", default = "live_v6::default_vdd_5v")]
        max_voltage_v: f64,
        #[serde(rename = "x1Mm")]
        x1_mm: f64,
        #[serde(rename = "y1Mm")]
        y1_mm: f64,
        #[serde(rename = "x2Mm")]
        x2_mm: f64,
        #[serde(rename = "y2Mm")]
        y2_mm: f64,
        #[serde(rename = "horizFirst", default)]
        horiz_first: bool,
    },
    PackagerCompile {
        #[serde(default = "live_v6::default_pkg_name")]
        name: String,
        #[serde(default = "live_v6::default_pkg_radix")]
        radix: String,
        #[serde(default = "live_v6::default_pkg_footprint")]
        footprint: String,
        #[serde(rename = "vDdV", default = "live_v6::default_vdd_1v8")]
        v_dd_v: f64,
        #[serde(rename = "rOnTt25cOhm", default = "live_v6::default_ron_200")]
        r_on_tt_25c_ohm: f64,
        #[serde(rename = "cIntF", default = "live_v6::default_cint_20ff")]
        c_int_f: f64,
        #[serde(rename = "leakageW", default = "live_v6::default_leakage_1uw")]
        leakage_w: f64,
        #[serde(
            rename = "ssoSwitchingOutputs",
            default = "live_v6::default_sso_outputs"
        )]
        sso_switching_outputs: usize,
        #[serde(rename = "aluReceipts", default)]
        alu_receipts: Vec<ep_packager::AluPhysicalReceipt>,
    },

    QuantumCryoStack {
        #[serde(rename = "driveLine", default = "live_v6_phase2::default_cryo_config")]
        drive_line: ep_quantum::CryoDriveLineConfig,
        #[serde(
            rename = "iqImbalance",
            default = "live_v6_phase2::default_iq_imbalance"
        )]
        iq_imbalance: ep_quantum::IqMixerImbalance,
        #[serde(rename = "readoutParams", default)]
        readout_params: Option<ep_quantum::DispersiveReadoutParams>,
    },

    CustomDeviceSweep {
        name: String,
        equation: String,
        #[serde(rename = "vMin", default = "live_v6_phase2::default_v_min")]
        v_min: f64,
        #[serde(rename = "vMax", default = "live_v6_phase2::default_v_max")]
        v_max: f64,
        #[serde(default = "live_v6_phase2::default_sweep_points")]
        points: usize,
        #[serde(default)]
        state: f64,
        #[serde(default)]
        params: std::collections::BTreeMap<String, f64>,
    },
    McuCircuitCosim {
        #[serde(rename = "intelHex")]
        intel_hex: String,
        #[serde(
            rename = "boardProfile",
            default = "live_mcu_cosim::default_board_profile"
        )]
        board_profile: String,
        #[serde(rename = "supplyV", default)]
        supply_v: Option<f64>,
        #[serde(
            rename = "supplySeriesOhm",
            default = "live_mcu_cosim::default_supply_series_ohm"
        )]
        supply_series_ohm: f64,
        #[serde(rename = "bodLevel", default = "live_mcu_cosim::default_bod_level")]
        bod_level: String,
        #[serde(rename = "dieTempC", default = "live_mcu_cosim::default_die_temp_c")]
        die_temp_c: f64,
        nodes: Vec<String>,
        #[serde(default)]
        elements: Vec<CircuitElementInput>,
        #[serde(rename = "pinMap", default)]
        pin_map: BTreeMap<String, String>,
        #[serde(rename = "probeNets", default)]
        probe_nets: Vec<String>,
        #[serde(
            rename = "windowCount",
            default = "live_mcu_cosim::default_window_count"
        )]
        window_count: usize,
        #[serde(
            rename = "cyclesPerWindow",
            default = "live_mcu_cosim::default_cycles_per_window"
        )]
        cycles_per_window: u64,
    },
    ComponentInventionSim {
        #[serde(flatten)]
        request: Box<ep_circuit::ComponentInventionRequest>,
    },
    ProgressiveAgingSim {
        #[serde(flatten)]
        request: Box<ep_thermal::ProgressiveAgingRequest>,
    },
    CustomArchSim {
        #[serde(flatten)]
        request: Box<ep_chip::CustomArchRequest>,
    },
    FreeformLayoutSim {
        #[serde(flatten)]
        request: Box<ep_chip::FreeformLayoutRequest>,
    },
    HierarchicalPcbSystemSim {
        #[serde(flatten)]
        request: Box<ep_pcb::HierarchicalPcbSystemRequest>,
    },
    ArbitraryHamiltonianSim {
        #[serde(flatten)]
        request: Box<ep_quantum::ArbitraryHamiltonianRequest>,
    },
    QpuDesignSim {
        #[serde(flatten)]
        request: Box<ep_quantum::QpuPhysicalDesignRequest>,
    },
    TopologyCoInventorSim {
        #[serde(flatten)]
        request: Box<crate::topology_coinventor::TopologyCoInventorRequest>,
    },
    EmFieldSolve {
        #[serde(flatten)]
        request: Box<live_wave10::EmFieldSolveRequest>,
    },
    SpiceBatchSolve {
        #[serde(flatten)]
        request: Box<live_wave10::SpiceBatchSolveRequest>,
    },
    HierarchicalAluCompile {
        #[serde(flatten)]
        request: Box<ep_chip::HierarchicalAluRequest>,
    },
    PcbBooleanPour {
        #[serde(flatten)]
        request: Box<live_wave10::PcbBooleanPourRequest>,
    },
    PcbAstarRoute {
        #[serde(flatten)]
        request: Box<live_wave10::PcbAstarRouteRequest>,
    },
    PcbStepRoundtrip {
        #[serde(flatten)]
        request: Box<live_wave10::PcbStepRoundtripRequest>,
    },
    PcbKicadSchRoundtrip {
        #[serde(flatten)]
        request: Box<live_wave10::PcbKicadSchRoundtripRequest>,
    },
    ElfDebugInspect {
        #[serde(flatten)]
        request: Box<live_wave10::ElfDebugInspectRequest>,
    },
    ElfDebugRun {
        #[serde(flatten)]
        request: Box<live_wave10::ElfDebugRunRequest>,
    },
    QuantumFullStack {
        #[serde(flatten)]
        request: Box<live_track12::QuantumFullStackRequest>,
    },
    FabExport {
        #[serde(flatten)]
        request: Box<crate::fab_export::FabExportRequest>,
    },
    BenchProtocol {
        #[serde(flatten)]
        request: Box<crate::bench_protocol::BenchProtocolRequest>,
    },
    HardwareCalibrate {
        #[serde(flatten)]
        request: Box<crate::hardware_ingestion::HardwareCalibrationRequest>,
    },
    FoundrySignoff {
        #[serde(default = "default_foundry_preset")]
        preset: String,
        #[serde(default, rename = "met5TailLengthNm")]
        met5_tail_length_nm: i32,
        #[serde(default, rename = "includeAntennaDiode")]
        include_antenna_diode: bool,
        #[serde(default)]
        cell: Option<ep_chip::LayoutCell>,
    },
    FoundryFullDrc {
        #[serde(default = "default_foundry_process_node", rename = "processNode")]
        process_node: String,
        #[serde(default = "default_foundry_preset")]
        preset: String,
        #[serde(default, rename = "met5TailLengthNm")]
        met5_tail_length_nm: i32,
        #[serde(default, rename = "includeAntennaDiode")]
        include_antenna_diode: bool,
        #[serde(default)]
        options: Option<ep_chip::FullDrcOptions>,
        #[serde(default)]
        cell: Option<ep_chip::LayoutCell>,
    },
    FloorplanPdnSignoff {
        #[serde(default = "default_floorplan_pdn_preset")]
        preset: String,
        #[serde(
            default = "default_pdn_static_current_a",
            rename = "totalStaticCurrentA"
        )]
        total_static_current_a: f64,
        #[serde(default = "default_pdn_peak_mult", rename = "dynamicPeakMultiplier")]
        dynamic_peak_multiplier: f64,
        #[serde(default, rename = "met4StripeWidthNm")]
        met4_stripe_width_nm: Option<i64>,
        #[serde(default, rename = "omitCenterViaPillars")]
        omit_center_via_pillars: bool,
        #[serde(default, rename = "vddV")]
        vdd_v: Option<f64>,
        #[serde(default, rename = "floorplanConfig")]
        floorplan_config: Option<ep_chip::FloorplanConfig>,
        #[serde(default, rename = "pdnConfig")]
        pdn_config: Option<ep_chip::PdnConfig>,
        #[serde(default, rename = "signoffConfig")]
        signoff_config: Option<ep_chip::PdnSignoffConfig>,
    },
    PlacementCts {
        #[serde(default = "default_placement_cts_preset")]
        preset: String,
        #[serde(default, rename = "cellCount")]
        cell_count: Option<usize>,
        #[serde(default, rename = "netCount")]
        net_count: Option<usize>,
        #[serde(default, rename = "sinkCount")]
        sink_count: Option<usize>,
        #[serde(default, rename = "targetSkewPs")]
        target_skew_ps: Option<f64>,
        #[serde(default, rename = "maxSlewPs")]
        max_slew_ps: Option<f64>,
        #[serde(default)]
        seed: Option<u64>,
        #[serde(default, rename = "floorplanConfig")]
        floorplan_config: Option<ep_chip::FloorplanConfig>,
        #[serde(default)]
        cells: Option<Vec<ep_chip::PlacementCellSpec>>,
        #[serde(default)]
        nets: Option<Vec<ep_chip::PlacementNet>>,
        #[serde(default, rename = "placementConfig")]
        placement_config: Option<ep_chip::PlacementConfig>,
        #[serde(default, rename = "clockSinks")]
        clock_sinks: Option<Vec<ep_chip::ClockSink>>,
        #[serde(default, rename = "ctsConfig")]
        cts_config: Option<ep_chip::CtsConfig>,
    },
    AsicRoute {
        #[serde(default = "default_asic_route_preset")]
        preset: String,
        #[serde(default, rename = "netCount")]
        net_count: Option<usize>,
        #[serde(default, rename = "bitWidth")]
        bit_width: Option<usize>,
        #[serde(default)]
        nets: Option<Vec<ep_chip::RouteNet>>,
        #[serde(default, rename = "routerConfig")]
        router_config: Option<ep_chip::RouterConfig>,
    },
    TimingClosure {
        #[serde(default = "default_timing_closure_preset")]
        preset: String,
        #[serde(default, rename = "clockPeriodPs")]
        clock_period_ps: Option<f64>,
        #[serde(default, rename = "maxCapFf")]
        max_cap_ff: Option<f64>,
        #[serde(default, rename = "maxSlewPs")]
        max_slew_ps: Option<f64>,
        #[serde(default)]
        nodes: Option<Vec<ep_chip::TimingNode>>,
        #[serde(default)]
        nets: Option<Vec<ep_chip::TimingNet>>,
        #[serde(default, rename = "closureConfig")]
        closure_config: Option<ep_chip::TimingClosureConfig>,
    },
    HierarchicalLvs {
        #[serde(default = "default_hierarchical_lvs_preset")]
        preset: String,
        #[serde(default, rename = "bitWidth")]
        bit_width: Option<usize>,
        #[serde(default, rename = "reductionConfig")]
        reduction_config: Option<ep_chip::LvsReductionConfig>,
    },
    RcxExtract {
        #[serde(default = "default_rcx_extract_preset")]
        preset: String,
        #[serde(default = "default_rcx_extract_corner")]
        corner: String,
        #[serde(default = "default_true")]
        include_coupling: bool,
    },
    HierarchicalAluSignoff {
        #[serde(default = "default_alu_signoff_bits", rename = "bitWidth")]
        bit_width: usize,
        #[serde(default = "default_alu_signoff_arch")]
        arch: String,
    },
    StatisticalPdkCampaign {
        #[serde(default = "default_pdk_stats_pdk")]
        pdk: String,
        #[serde(default = "default_pdk_stats_switch", rename = "mcMmSwitch")]
        mc_mm_switch: String,
        #[serde(default = "default_pdk_prim_trials", rename = "primitiveTrials")]
        primitive_trials: usize,
        #[serde(default = "default_pdk_alu_trials", rename = "aluTrials")]
        alu_trials: usize,
        #[serde(default = "default_pdk_seed")]
        seed: u64,
    },
    SocFabricCompose {
        #[serde(default = "default_soc_fabric_preset")]
        preset: String,
        #[serde(default = "default_soc_stress_rounds", rename = "stressRounds")]
        stress_rounds: usize,
    },
    RiscvCoreBoot {
        #[serde(default = "default_rv64_boot_banner")]
        banner: String,
        #[serde(default = "default_rv64_max_steps", rename = "maxSteps")]
        max_steps: u64,
    },
    CustomHdlEmit {
        #[serde(default = "default_custom_hdl_preset")]
        preset: String,
        #[serde(default = "default_custom_hdl_clock_mhz", rename = "clockMhz")]
        clock_mhz: f64,
    },
    SimtTensorRun {
        #[serde(default = "default_simt_tensor_kernel")]
        kernel: String,
        #[serde(default = "default_simt_tensor_dtype")]
        dtype: String,
        #[serde(default = "default_simt_tensor_dim")]
        dim: usize,
    },
    LockstepDvCampaign {
        #[serde(default = "default_dv_seed")]
        seed: u64,
        #[serde(default = "default_dv_target", rename = "targetInstructions")]
        target_instructions: usize,
    },
    McuPeripheralBench {
        #[serde(default = "default_mcu_bench_dead_time", rename = "deadTimeCycles")]
        dead_time_cycles: u32,
        #[serde(default = "default_mcu_bench_can_bytes", rename = "canPayloadBytes")]
        can_payload_bytes: usize,
    },
    FpgaPrototypeExport {
        #[serde(default)]
        soc: Option<ep_chip::SocTopModuleSpec>,
        #[serde(default)]
        board: Option<ep_chip::FpgaBoardSpec>,
        #[serde(default, rename = "socRtl")]
        soc_rtl: Option<String>,
    },
    SocThermalDvfsCosim {
        #[serde(default)]
        config: Option<Box<crate::soc_thermal_cosim::SocThermalCosimConfig>>,
    },
    PcbStackupAnalyze {
        #[serde(default, rename = "copperLayers")]
        copper_layers: Option<usize>,
        #[serde(default, rename = "highSpeed")]
        high_speed: Option<bool>,
        #[serde(default, rename = "stackupSexpr")]
        stackup_sexpr: Option<String>,
        #[serde(default, rename = "targetZ0Ohm")]
        target_z0_ohm: Option<f64>,
        #[serde(default, rename = "targetZDiffOhm")]
        target_z_diff_ohm: Option<f64>,
        #[serde(default, rename = "backdrillStubMm")]
        backdrill_stub_mm: Option<f64>,
    },
    PcbAutoroutePns {
        #[serde(default)]
        preset: Option<String>,
        #[serde(default, rename = "boardWidthMm")]
        board_width_mm: Option<f64>,
        #[serde(default, rename = "boardHeightMm")]
        board_height_mm: Option<f64>,
        #[serde(default)]
        nets: Option<Vec<ep_pcb::MultiLayerRouteNetRequest>>,
        #[serde(default)]
        keepouts: Option<Vec<ep_pcb::KeepoutZoneNm>>,
    },
    PcbDrcDfmSignoff {
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        board: Option<Box<ep_pcb::SignoffBoardSpec>>,
        #[serde(default)]
        rules: Option<Box<ep_pcb::SignoffRuleConfig>>,
    },
    SiEyeIbisAnalyze {
        #[serde(default)]
        preset: Option<String>,
        #[serde(default, rename = "bitRateGbps")]
        bit_rate_gbps: Option<f64>,
        #[serde(default, rename = "aggressorCount")]
        aggressor_count: Option<usize>,
        #[serde(default, rename = "mismatchOhm")]
        mismatch_ohm: Option<f64>,
    },
    PcbPdnOptimize {
        #[serde(default)]
        config: Option<Box<ep_pcb::PdnAcConfig>>,
        #[serde(default, rename = "initialDecaps")]
        initial_decaps: Option<Vec<ep_pcb::PdnDecapCandidate>>,
        #[serde(default)]
        catalog: Option<Vec<ep_pcb::PdnDecapCandidate>>,
    },
    PackageInterposerCoDesign {
        #[serde(default)]
        style: Option<String>,
        #[serde(default, rename = "signalToGndRatio")]
        signal_to_gnd_ratio: Option<usize>,
        #[serde(default, rename = "hasExposedThermalPad")]
        has_exposed_thermal_pad: Option<bool>,
        #[serde(default, rename = "siConductivitySPerM")]
        si_conductivity_s_per_m: Option<f64>,
        #[serde(default, rename = "freqHz")]
        freq_hz: Option<f64>,
        #[serde(default, rename = "ssnConfig")]
        ssn_config: Option<Box<ep_packager::SsnScenarioConfig>>,
    },
    PcbFabPackageExport {
        #[serde(default, rename = "layerCount")]
        layer_count: Option<usize>,
        #[serde(default, rename = "injectShort")]
        inject_short: Option<bool>,
        #[serde(default, rename = "allowUnverifiedDraft")]
        allow_unverified_draft: Option<bool>,
        #[serde(default, rename = "stepAp242")]
        step_ap242: Option<bool>,
    },
    ClosedLoopPowerCosim {
        #[serde(default)]
        config: Option<Box<live_mcu_cosim::ClosedLoopPowerCosimRequest>>,
    },
    QuantumHamiltonianSpectrum {
        modality: String,
        #[serde(default, rename = "ecGhz")]
        ec_ghz: Option<f64>,
        #[serde(default, rename = "ejGhz")]
        ej_ghz: Option<f64>,
        #[serde(default, rename = "elGhz")]
        el_ghz: Option<f64>,
        #[serde(default, rename = "phiExtRad")]
        phi_ext_rad: Option<f64>,
        #[serde(default, rename = "nG")]
        n_g: Option<f64>,
        #[serde(default)]
        cutoff: Option<usize>,
    },
    QuantumOpenSystem {
        preset: String,
        #[serde(default)]
        g: Option<f64>,
        #[serde(default)]
        kappa: Option<f64>,
        #[serde(default)]
        gamma: Option<f64>,
        #[serde(default)]
        probe: Option<f64>,
        #[serde(default, rename = "nCav")]
        n_cav: Option<usize>,
        #[serde(default, rename = "omegaRabi")]
        omega_rabi: Option<f64>,
    },
    QuantumNonMarkovian {
        preset: String,
        #[serde(default)]
        eta: Option<f64>,
    },
    QpuEmQuantize {
        preset: String,
        #[serde(default, rename = "ljNh")]
        lj_nh: Option<f64>,
    },
    QuantumOptimalControl {
        preset: String,
        #[serde(default, rename = "uMax")]
        u_max: Option<f64>,
    },
    QuantumRfReadoutDsp {
        #[serde(default = "default_rf_dsp_mode")]
        mode: String,
        #[serde(default, rename = "paNAddPhotons")]
        pa_n_add_photons: Option<f64>,
        #[serde(default, rename = "phaseSensitive")]
        phase_sensitive: Option<bool>,
        #[serde(default, rename = "freqHz")]
        freq_hz: Option<f64>,
    },
    QuantumCharacterization {
        #[serde(default = "default_char_mode")]
        mode: String,
        #[serde(default, rename = "csvLog")]
        csv_log: Option<String>,
    },
    QuantumPtmExtract {
        #[serde(default = "default_ptm_mode")]
        mode: String,
        #[serde(default, rename = "gamma1")]
        gamma_1: Option<f64>,
        #[serde(default, rename = "gammaPhi")]
        gamma_phi: Option<f64>,
        #[serde(default, rename = "gammaLeak")]
        gamma_leak: Option<f64>,
        #[serde(default)]
        duration: Option<f64>,
    },
    QpuYieldSignoff {
        #[serde(default = "default_qpu_sigma_rn", rename = "sigmaRn")]
        sigma_rn: f64,
        #[serde(default = "default_qpu_trials", rename = "nTrials")]
        n_trials: usize,
        #[serde(default = "default_qpu_seed")]
        seed: u64,
        #[serde(default, rename = "pTh")]
        p_th: Option<f64>,
        #[serde(default, rename = "forceQuench")]
        force_quench: Option<bool>,
    },
    QuantumCircuitIr {
        #[serde(default = "default_circuit_ir_mode")]
        mode: String,
        qasm: String,
        #[serde(default)]
        bindings: Option<std::collections::BTreeMap<String, f64>>,
    },
    QuantumTranspileSynth {
        #[serde(default = "default_transpile_synth_mode")]
        mode: String,
        #[serde(default = "default_transpile_synth_trials")]
        trials: usize,
        #[serde(default = "default_transpile_synth_seed")]
        seed: u64,
        #[serde(default)]
        theta: Option<f64>,
        #[serde(default)]
        epsilon: Option<f64>,
    },
    QuantumStatevectorHybrid {
        #[serde(default = "default_sv_hybrid_mode")]
        mode: String,
        #[serde(default = "default_sv_hybrid_qubits", rename = "numQubits")]
        num_qubits: usize,
        #[serde(default = "default_sv_hybrid_depth")]
        depth: usize,
        #[serde(default = "default_sv_hybrid_fusion", rename = "maxFusionQubits")]
        max_fusion_qubits: usize,
        #[serde(default = "default_sv_hybrid_seed")]
        seed: u64,
    },
    QuantumTensorNetwork {
        #[serde(default = "default_tn_mode")]
        mode: String,
        #[serde(default = "default_tn_qubits", rename = "numQubits")]
        num_qubits: usize,
        #[serde(default = "default_tn_seed")]
        seed: u64,
        #[serde(default)]
        gamma: Option<f64>,
        #[serde(default)]
        depolarizing: Option<f64>,
    },
    QuantumTableauQec {
        #[serde(default = "default_tableau_qec_mode")]
        mode: String,
        #[serde(default = "default_tableau_qec_distance")]
        distance: usize,
        #[serde(default = "default_tableau_qec_rounds")]
        rounds: usize,
        #[serde(default = "default_tableau_qec_shots")]
        shots: usize,
        #[serde(default = "default_tableau_qec_p", rename = "pData")]
        p_data: f64,
        #[serde(default = "default_tableau_qec_p", rename = "pMeas")]
        p_meas: f64,
        #[serde(default = "default_tn_seed")]
        seed: u64,
        #[serde(default, rename = "circuitText")]
        circuit_text: Option<String>,
    },
    QuantumQecDecodeSuite {
        #[serde(default = "default_qec_suite_mode")]
        mode: String,
        #[serde(default = "default_qec_suite_distance")]
        distance: usize,
        #[serde(default = "default_qec_suite_rounds")]
        rounds: usize,
        #[serde(default = "default_tableau_qec_p", rename = "pError")]
        p_error: f64,
        #[serde(default = "default_qec_suite_shots")]
        shots: usize,
        #[serde(default = "default_tn_seed")]
        seed: u64,
    },
    QuantumLatticeSurgery {
        #[serde(default = "default_ls_mode")]
        mode: String,
        #[serde(default = "default_ls_distance")]
        distance: usize,
        #[serde(default = "default_ls_rounds")]
        rounds: usize,
        #[serde(default, rename = "brokenHookSchedule")]
        broken_hook_schedule: bool,
        #[serde(default = "default_ls_max_weight", rename = "maxWeight")]
        max_weight: usize,
    },
    QuantumFtChemCompile {
        #[serde(default = "default_ft_chem_mode")]
        mode: String,
        #[serde(default = "default_ft_chem_width", rename = "bitWidth")]
        bit_width: usize,
        #[serde(default = "default_ft_chem_qrom_entries", rename = "qromEntries")]
        qrom_entries: usize,
        #[serde(default = "default_ft_chem_qrom_lambda", rename = "qromLambda")]
        qrom_lambda: usize,
    },
    QuantumFtArchOptimize {
        #[serde(default = "default_ft_arch_workload")]
        workload: String,
        #[serde(default = "default_ft_arch_p_phys", rename = "pPhys")]
        p_phys: f64,
        #[serde(default = "default_ft_arch_p_th", rename = "pTh")]
        p_th: f64,
        #[serde(default = "default_ft_arch_eps_total", rename = "epsTotal")]
        eps_total: f64,
        #[serde(default = "default_ft_arch_max_factories", rename = "maxFactories")]
        max_factories: usize,
        #[serde(default = "default_ft_arch_cycle_ns", rename = "cycleTimeNs")]
        cycle_time_ns: f64,
        #[serde(default, rename = "maxMxcPowerUw")]
        max_mxc_power_uw: Option<f64>,
        #[serde(default, rename = "maxWallPlugWatts")]
        max_wall_plug_watts: Option<f64>,
        #[serde(default = "default_ft_arch_trials")]
        trials: usize,
    },
    HarmonicBalance {
        #[serde(default = "default_hb_preset")]
        preset: String,
        #[serde(default)]
        circuit: Option<Box<ep_circuit::HbCircuitSpec>>,
    },
    RtlCompile {
        #[serde(default = "default_rtl_preset")]
        preset: String,
        #[serde(default, alias = "verilogSource")]
        verilog: Option<String>,
        #[serde(default)]
        files: Option<std::collections::BTreeMap<String, String>>,
        #[serde(default, rename = "rootFiles")]
        root_files: Option<Vec<String>>,
        #[serde(default)]
        defines: Option<std::collections::BTreeMap<String, String>>,
        #[serde(default, rename = "strictSynthesis")]
        strict_synthesis: Option<bool>,
        #[serde(default, rename = "fsmEncoding")]
        fsm_encoding: Option<String>,
        #[serde(default, rename = "topModule")]
        top_module: Option<String>,
        #[serde(default, rename = "clockPeriodPs")]
        clock_period_ps: Option<f64>,
    },
    TechMap {
        #[serde(default = "default_techmap_preset")]
        preset: String,
        #[serde(default)]
        verilog: Option<String>,
        #[serde(default)]
        liberty: Option<String>,
        #[serde(default)]
        library_preset: Option<String>,
        #[serde(default = "default_techmap_objective")]
        objective: ep_logic::MapObjective,
        #[serde(default)]
        synthesize_and_verify: bool,
    },
    MultiRadixSynth {
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        request: Option<ep_logic::NRadixSynthRequest>,
        #[serde(default)]
        style: Option<ep_logic::MultiRadixCellStyle>,
        #[serde(default)]
        strategy: ep_logic::MvlMinimizeStrategy,
        #[serde(default)]
        corners: Option<Vec<ep_logic::MultiRadixPvtCorner>>,
        #[serde(default)]
        verify_mna: bool,
    },
    CompiledSim {
        #[serde(default)]
        preset: Option<String>,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        netlist: Option<ep_logic::SimNetlist>,
        #[serde(default)]
        sdf_source: Option<String>,
        #[serde(default)]
        sdf_corner: ep_logic::SdfCorner,
        #[serde(default)]
        stimulus: Vec<live_logic_wave5::CompiledSimVector>,
        #[serde(default)]
        assertions: Vec<ep_logic::SimAssertionSpec>,
        #[serde(default)]
        max_time_ps: Option<u64>,
    },
    McmmSta {
        #[serde(default)]
        verilog: Option<String>,
        #[serde(default)]
        netlist: Option<Box<ep_logic::MappedNetlist>>,
        #[serde(default)]
        liberty_source: Option<String>,
        #[serde(default)]
        spef_source: Option<String>,
        #[serde(default)]
        sdc_source: Option<String>,
        #[serde(default)]
        clock_tree: Option<ep_logic::ClockTreeSpec>,
        #[serde(default)]
        corners: Option<Vec<ep_logic::StaCornerConfig>>,
        #[serde(default)]
        mode_name: Option<String>,
    },
    FormalVerify {
        mode: String,
        #[serde(default)]
        spec_verilog: Option<String>,
        #[serde(default)]
        impl_verilog: Option<String>,
        #[serde(default)]
        btor2_source: Option<String>,
        #[serde(default)]
        smt2_source: Option<String>,
        #[serde(default)]
        max_k: Option<usize>,
        #[serde(default)]
        max_conflicts: Option<u64>,
        #[serde(default)]
        record_drat: Option<bool>,
    },
    AsicSignoff {
        #[serde(default = "default_asic_signoff_preset")]
        preset: String,
        #[serde(default)]
        verilog: Option<String>,
        #[serde(default)]
        clock_period_ns: Option<f64>,
        #[serde(default)]
        antenna_extra_route_um: f64,
        #[serde(default = "default_true_flag")]
        auto_repair_antenna: bool,
    },
    RvfiCompliance {
        #[serde(default = "default_rvfi_suite")]
        suite: String,
    },
    AccelPipeline {
        #[serde(default = "default_accel_preset")]
        preset: String,
        #[serde(default)]
        tpu: Option<Box<live_v3_arbitrary::CustomTpuAccelInput>>,
        #[serde(default)]
        gpu: Option<Box<live_v3_arbitrary::CustomSimtGpuInput>>,
    },
    BusFabricDebug {
        #[serde(default = "default_bus_fabric_preset")]
        preset: String,
        #[serde(default, rename = "fabricSpec")]
        fabric_spec: Option<Box<ep_chip::BusFabricSpec>>,
        #[serde(default, rename = "gdbSession")]
        gdb_session: Option<Box<live_v3_arbitrary::CustomGdbSessionInput>>,
    },
    PnsRoute {
        #[serde(default = "default_pns_route_preset")]
        preset: String,
        #[serde(default, rename = "customRoute")]
        custom_route: Option<Box<live_v3_arbitrary::CustomPnsRouteInput>>,
    },
    DrcConstraints {
        #[serde(default = "default_drc_constraints_preset")]
        preset: String,
        #[serde(default, rename = "customDrc")]
        custom_drc: Option<Box<live_v3_arbitrary::CustomDrcConstraintsInput>>,
    },
    QuantumTranspile {
        #[serde(default = "default_quantum_transpile_preset")]
        preset: String,
        #[serde(default, rename = "qasmSource")]
        qasm_source: Option<String>,
        #[serde(default, rename = "customGates")]
        custom_gates: Option<Box<live_v3_arbitrary::CustomDagCircuitInput>>,
        #[serde(default)]
        target: Option<Box<ep_quantum::HardwareTarget>>,
        #[serde(default)]
        config: Option<ep_quantum::TranspileConfig>,
    },
    QuantumTrajectory {
        #[serde(default = "default_quantum_trajectory_preset")]
        preset: String,
        #[serde(default, rename = "qasmSource")]
        qasm_source: Option<String>,
        #[serde(default, rename = "customGates")]
        custom_gates: Option<Box<live_v3_arbitrary::CustomDagCircuitInput>>,
        #[serde(default, rename = "simConfig")]
        sim_config: Option<ep_quantum::TrajectorySimConfig>,
    },
    QecDemDecode {
        #[serde(default = "default_qec_dem_preset")]
        preset: String,
        #[serde(default, rename = "circuitText")]
        circuit_text: Option<String>,
        #[serde(default, rename = "demText")]
        dem_text: Option<String>,
        #[serde(default, rename = "detectorEvents")]
        detector_events: Option<Vec<usize>>,
        #[serde(default)]
        shots: Option<usize>,
        #[serde(default)]
        seed: Option<u64>,
        #[serde(default)]
        distance: Option<usize>,
        #[serde(default)]
        rounds: Option<usize>,
    },
    QuantumCalibrationFt {
        #[serde(default = "default_quantum_cal_ft_preset")]
        preset: String,
        #[serde(default)]
        xeb: Option<Box<live_v3_arbitrary::CustomXebInput>>,
        #[serde(default, rename = "readoutMitigation")]
        readout_mitigation: Option<Box<live_v3_arbitrary::CustomReadoutMitigationInput>>,
        #[serde(default, rename = "ftProgram")]
        ft_program: Option<Box<live_v3_arbitrary::CustomFtProgramInput>>,
    },
    AcausalDaeCompile {
        #[serde(default = "default_acausal_dae_preset")]
        preset: String,
        #[serde(default)]
        spec: Option<Box<ep_circuit::AcausalSystemSpec>>,
        #[serde(default)]
        options: Option<ep_circuit::AcausalSimOptions>,
        #[serde(default, rename = "sourceText")]
        source_text: Option<String>,
        #[serde(default, rename = "tEndS")]
        t_end_s: Option<f64>,
        #[serde(default, rename = "dtS")]
        dt_s: Option<f64>,
    },
    DaeSymbolicCompile {
        #[serde(default = "default_dae_codegen_mode")]
        mode: String,
        #[serde(default = "default_dae_codegen_stages")]
        stages: usize,
        #[serde(default = "default_dae_codegen_revs")]
        revolutions: usize,
    },
    HybridDaeSolve {
        #[serde(default = "default_hybrid_dae_mode")]
        mode: String,
    },
    Fmi3MasterCosim {
        #[serde(default = "default_fmi3_mode")]
        mode: String,
    },
    FlowEngineRun {
        #[serde(default = "default_flow_mode")]
        mode: String,
        #[serde(default, rename = "clockPeriodNs")]
        clock_period_ns: Option<f64>,
    },
    VerificationAdapterAudit {
        #[serde(default = "default_adapter_audit_mode")]
        mode: String,
    },
    LabMeasurementImport {
        format: String,
        payload: String,
        #[serde(default, rename = "nPorts")]
        n_ports: Option<usize>,
    },
    /// TODO V3-091: Bayesian & constrained nonlinear parameter identification.
    BayesianCalibrateFit {
        #[serde(flatten)]
        request: Box<crate::calibration_fit::BayesianCalibrateRequest>,
    },
    /// TODO V3-092: Public calibration benchmark suite & honest residual scorecards.
    PublicCalibrationScorecard,
    /// Phase B: Real SKY130 & IHP SG13G2 wafer BSIM4 calibration + Touchstone VNA benchmark suite.
    SiliconWaferCalibration {
        #[serde(default, rename = "deviceId")]
        device_id: Option<String>,
    },
    /// Phase B3: Parse `.s1p`/`.s2p` Touchstone VNA data and compare against simulated S-parameters.
    PcbTouchstoneCompare {
        #[serde(rename = "touchstoneText")]
        touchstone_text: String,
        #[serde(default, rename = "ports")]
        ports: Option<usize>,
        #[serde(default, rename = "simPoints")]
        sim_points: Option<Vec<ep_pcb::SParamPoint>>,
    },
    /// TODO V3-093: Global uncertainty quantification & Sobol variance sensitivity attribution.
    GlobalUqSobol {
        #[serde(flatten)]
        request: Box<ep_core::uq_sobol::GlobalUqSobolRequest>,
    },
    /// TODO V3-094: Authentic physics-driven multi-objective yield & tolerance-centering optimizer.
    YieldToleranceCentering {
        #[serde(flatten)]
        request: Box<crate::topology_coinventor::YieldCenteringRequest>,
    },
    FmiCoSim {
        #[serde(default = "default_fmi_cosim_preset")]
        preset: String,
        #[serde(default, rename = "modelDescriptionXml")]
        model_description_xml: Option<String>,
        #[serde(default, rename = "customSpec")]
        custom_spec: Option<Box<ep_circuit::AcausalSystemSpec>>,
        #[serde(default, rename = "tEndS")]
        t_end_s: Option<f64>,
        #[serde(default, rename = "stepSizeS")]
        step_size_s: Option<f64>,
        #[serde(default)]
        integrator: Option<ep_circuit::AcausalIntegratorKind>,
        #[serde(default, rename = "probeVariables")]
        probe_variables: Vec<String>,
    },
    /// TODO V3-010: Live bidirectional multi-scale boundary handoff solver.
    MultiScaleHandoff {
        #[serde(flatten)]
        request: Box<crate::multiscale_handoff::MultiScaleHandoffRequest>,
    },
    /// TODO V3-012: Live digital hazard/oscillation simulator, QM minimizer & FSM synthesizer.
    LogicHazardSynth {
        #[serde(default, rename = "hazardSim")]
        hazard_sim: Option<Box<ep_logic::HazardSimRequest>>,
        #[serde(default, rename = "qmMinimize")]
        qm_minimize: Option<Box<ep_logic::QmMinimizeRequest>>,
        #[serde(default, rename = "fsmSynth")]
        fsm_synth: Option<Box<ep_logic::FsmSynthRequest>>,
    },
    /// TODO V3-015: Sovereign Verilog-A frontend & analytical-Jacobian compiler.
    VerilogACompile {
        #[serde(flatten)]
        request: Box<ep_circuit::VaSimRequest>,
    },
    /// TODO V3-098: Canonical engineering signoff dossier generator & verifier.
    SignoffDossierGenerate {
        #[serde(default)]
        dossier: Option<Box<crate::dossier::SignoffDossier>>,
        #[serde(default, rename = "projectId")]
        project_id: Option<String>,
        #[serde(default, rename = "labScope")]
        lab_scope: Option<String>,
        #[serde(default, rename = "commitSha")]
        commit_sha: Option<String>,
    },
}

fn default_fmi_cosim_preset() -> String {
    "fmi2_coupled_electro_thermal".into()
}

fn default_acausal_dae_preset() -> String {
    "index3_pendulum".into()
}

fn default_circuit_ir_mode() -> String {
    "roundtrip".to_string()
}

fn default_transpile_synth_mode() -> String {
    "route_heavy_hex_20q".to_string()
}

fn default_transpile_synth_trials() -> usize {
    8
}

fn default_transpile_synth_seed() -> u64 {
    2026
}

fn default_sv_hybrid_mode() -> String {
    "fused_porter_thomas".to_string()
}

fn default_sv_hybrid_qubits() -> usize {
    10
}

fn default_sv_hybrid_depth() -> usize {
    12
}

fn default_sv_hybrid_fusion() -> usize {
    4
}

fn default_sv_hybrid_seed() -> u64 {
    2026
}

fn default_tn_mode() -> String {
    "ghz_cluster_ising_64q".to_string()
}

fn default_tn_qubits() -> usize {
    64
}

fn default_tn_seed() -> u64 {
    2026
}

fn default_tableau_qec_mode() -> String {
    "surface_d17_throughput".to_string()
}

fn default_tableau_qec_distance() -> usize {
    17
}

fn default_tableau_qec_rounds() -> usize {
    17
}

fn default_tableau_qec_shots() -> usize {
    2048
}

fn default_tableau_qec_p() -> f64 {
    0.002
}

fn default_qec_suite_mode() -> String {
    "surface_d50_sparse_blossom".to_string()
}

fn default_qec_suite_distance() -> usize {
    50
}

fn default_qec_suite_rounds() -> usize {
    42
}

fn default_qec_suite_shots() -> usize {
    1
}

fn default_ls_mode() -> String {
    "hook_distance_check".to_string()
}

fn default_ls_distance() -> usize {
    3
}

fn default_ls_rounds() -> usize {
    3
}

fn default_ls_max_weight() -> usize {
    6
}

fn default_ft_chem_mode() -> String {
    "subroutine_scaling".to_string()
}

fn default_ft_chem_width() -> usize {
    2048
}

fn default_ft_chem_qrom_entries() -> usize {
    64
}

fn default_ft_chem_qrom_lambda() -> usize {
    8
}

fn default_ft_arch_workload() -> String {
    "chemistry_lih".to_string()
}

fn default_ft_arch_p_phys() -> f64 {
    1.0e-4
}

fn default_ft_arch_p_th() -> f64 {
    0.01
}

fn default_ft_arch_eps_total() -> f64 {
    1.0e-3
}

fn default_ft_arch_max_factories() -> usize {
    16
}

fn default_ft_arch_cycle_ns() -> f64 {
    1_000.0
}

fn default_ft_arch_trials() -> usize {
    16
}

fn default_dae_codegen_mode() -> String {
    "pendulum_360".to_string()
}

fn default_dae_codegen_stages() -> usize {
    500
}

fn default_dae_codegen_revs() -> usize {
    10
}

fn default_hybrid_dae_mode() -> String {
    "robertson_radau".to_string()
}

/// Cross-check exact hypergraph QEC distance using Track 4 `ep_logic::sat_cdcl::CdclSolver`
/// (exact XOR parity Tseitin chains + Sinz sequential-counter cardinality bound `sum e_j <= k`).
fn verify_hypergraph_distance_cdcl(
    problem: &ep_quantum::HypergraphDistanceProblem,
    max_search_weight: usize,
) -> Result<(usize, Vec<usize>), String> {
    let m = problem.mech_detectors.len();
    if m == 0 {
        return Err("empty hypergraph problem".into());
    }
    let cap = max_search_weight.min(m);
    for k in 1..=cap {
        let mut enc =
            ep_logic::sat_cdcl::TseitinEncoder::new(ep_logic::sat_cdcl::CdclConfig::default());
        let e_lits: Vec<ep_logic::sat_cdcl::Lit> = (0..m).map(|_| enc.new_lit()).collect();

        // Detector parity constraints: XOR_{j covering d} e_j == 0
        for d in 0..problem.num_detectors {
            let covering: Vec<ep_logic::sat_cdcl::Lit> = problem
                .mech_detectors
                .iter()
                .enumerate()
                .filter(|(_, ds)| ds.contains(&d))
                .map(|(j, _)| e_lits[j])
                .collect();
            if covering.is_empty() {
                continue;
            }
            let mut acc = covering[0];
            for &lit in &covering[1..] {
                acc = enc.encode_xor(acc, lit);
            }
            enc.add_clause(&[acc.invert()]);
        }

        // Observable parity constraint: XOR_{j flipping obs} e_j == 1
        let obs_lits: Vec<ep_logic::sat_cdcl::Lit> = problem
            .mech_flips_obs
            .iter()
            .enumerate()
            .filter(|(_, &flips)| flips)
            .map(|(j, _)| e_lits[j])
            .collect();
        if obs_lits.is_empty() {
            return Err("no mechanism flips target observable".into());
        }
        let mut obs_acc = obs_lits[0];
        for &lit in &obs_lits[1..] {
            obs_acc = enc.encode_xor(obs_acc, lit);
        }
        enc.add_clause(&[obs_acc]);

        // Sequential counter cardinality constraint: sum_{i=0..m-1} e_i <= k
        let mut s: Vec<Vec<ep_logic::sat_cdcl::Lit>> = Vec::with_capacity(m);
        for _ in 0..m {
            s.push((0..k).map(|_| enc.new_lit()).collect());
        }
        // Row 0: e_0 => s[0][0], and !s[0][j] for j >= 1
        enc.add_clause(&[e_lits[0].invert(), s[0][0]]);
        for lit in s[0].iter().take(k).skip(1) {
            enc.add_clause(&[lit.invert()]);
        }
        for i in 1..m {
            enc.add_clause(&[e_lits[i].invert(), s[i][0]]);
            enc.add_clause(&[s[i - 1][0].invert(), s[i][0]]);
            for j in 1..k {
                enc.add_clause(&[e_lits[i].invert(), s[i - 1][j - 1].invert(), s[i][j]]);
                enc.add_clause(&[s[i - 1][j].invert(), s[i][j]]);
            }
            // Overflow guard: !(e_i && s[i-1][k-1])
            enc.add_clause(&[e_lits[i].invert(), s[i - 1][k - 1].invert()]);
        }

        match enc.solver.solve() {
            ep_logic::sat_cdcl::CdclSatResult::Sat { model, .. } => {
                let mut witness = Vec::new();
                for (j, &lit) in e_lits.iter().enumerate() {
                    if model.get(lit.var()).copied().unwrap_or(false) {
                        witness.push(j);
                    }
                }
                return Ok((witness.len(), witness));
            }
            ep_logic::sat_cdcl::CdclSatResult::Unsat { .. } => continue,
            ep_logic::sat_cdcl::CdclSatResult::UnknownBudgetExhausted { .. } => {
                return Err(format!("CDCL SAT solver exhausted budget at weight k={k}"));
            }
        }
    }
    Err(format!("no logical error found by CDCL up to weight {cap}"))
}

fn default_quantum_cal_ft_preset() -> String {
    "ft_build_success_report".into()
}

fn default_qec_dem_preset() -> String {
    "surface_dem_d5_blossom".into()
}

fn default_quantum_trajectory_preset() -> String {
    "noisy_16q_scale".into()
}

fn default_quantum_transpile_preset() -> String {
    "sabre_heavy_hex".into()
}

fn default_drc_constraints_preset() -> String {
    "declarative_drc_clean".into()
}

fn default_pns_route_preset() -> String {
    "push_and_shove_demo".into()
}

fn default_bus_fabric_preset() -> String {
    "soc_fabric_rtl".into()
}

fn default_accel_preset() -> String {
    "tpu_os_16x16".into()
}

fn default_rvfi_suite() -> String {
    "all".into()
}

fn default_asic_signoff_preset() -> String {
    "gcd8".into()
}
fn default_true_flag() -> bool {
    true
}

fn default_fmi3_mode() -> String {
    "coupled_3fmu".into()
}

fn default_flow_mode() -> String {
    "silicon_replay".into()
}

fn default_adapter_audit_mode() -> String {
    "manifest_seal_audit".into()
}

fn default_techmap_preset() -> String {
    "mul8x8".into()
}
fn default_techmap_objective() -> ep_logic::MapObjective {
    ep_logic::MapObjective::MinDelay
}

fn default_rtl_preset() -> String {
    "fsm_controller".into()
}

fn default_hb_preset() -> String {
    "rf_diode_rectifier_100mhz".into()
}

fn default_floorplan_pdn_preset() -> String {
    "sky130a_rv32_tile".to_string()
}

fn default_placement_cts_preset() -> String {
    "sky130a_demo_block".to_string()
}

fn default_asic_route_preset() -> String {
    "alu8_multilayer".to_string()
}

fn default_timing_closure_preset() -> String {
    "sky130a_underbuffered_setup".to_string()
}

fn default_hierarchical_lvs_preset() -> String {
    "alu8_hierarchical".to_string()
}

fn default_rcx_extract_preset() -> String {
    "sky130a_5metal_coupon".to_string()
}

fn default_rcx_extract_corner() -> String {
    "nom".to_string()
}

fn default_alu_signoff_bits() -> usize {
    8
}

fn default_alu_signoff_arch() -> String {
    "prefix".to_string()
}

fn default_pdk_stats_pdk() -> String {
    "sky130a".to_string()
}

fn default_pdk_stats_switch() -> String {
    "process_and_mismatch".to_string()
}

fn default_pdk_prim_trials() -> usize {
    4_000
}

fn default_pdk_alu_trials() -> usize {
    2_400
}

fn default_pdk_seed() -> u64 {
    0x51A7_2026
}

fn default_soc_fabric_preset() -> String {
    "ep_v3_reference_soc".to_string()
}

fn default_soc_stress_rounds() -> usize {
    120
}

fn default_rv64_boot_banner() -> String {
    "EP_RV64GC_SV39_OK\n".to_string()
}

fn default_rv64_max_steps() -> u64 {
    5000
}

fn default_custom_hdl_preset() -> String {
    "mac_crc_bitperm_8bit".to_string()
}

fn default_custom_hdl_clock_mhz() -> f64 {
    100.0
}

fn default_simt_tensor_kernel() -> String {
    "tiled_gemm".to_string()
}

fn default_simt_tensor_dtype() -> String {
    "fp16".to_string()
}

fn default_simt_tensor_dim() -> usize {
    16
}

fn default_dv_seed() -> u64 {
    0x0540_2026_1230
}

fn default_dv_target() -> usize {
    100_000
}

fn default_mcu_bench_dead_time() -> u32 {
    4
}

fn default_mcu_bench_can_bytes() -> usize {
    64
}

fn default_pdn_static_current_a() -> f64 {
    0.0025
}

fn default_pdn_peak_mult() -> f64 {
    2.0
}
fn default_foundry_process_node() -> String {
    "SKY130A".to_string()
}
fn default_foundry_preset() -> String {
    "sky130a_5m_coupon".into()
}

fn default_mcu_firmware() -> String {
    [
        "GPIO_DIR 0x0001",
        "GPIO_OUT 0x0001",
        "ADC_READ 0",
        "PWM_SET 0 1000 500",
        "TIMER_TRIG",
        "OW_CMD 0xBE",
        "I2C_READ 0x48 0x00",
        "SPI_XFER 0 0x9F",
        "UART_PRINT \"EP_MCU_READY\"",
    ]
    .join("\n")
}
fn default_mcu_vref() -> f64 {
    3.3
}
fn default_mcu_echo_us() -> u32 {
    580
}
fn default_mcu_max_steps() -> u64 {
    20_000
}

fn default_yr_radix() -> u32 {
    4
}
fn default_yr_min_nm() -> f64 {
    0.20
}

fn default_mc_device_family() -> String {
    "sky130a".to_string()
}
fn default_mc_trials() -> usize {
    1_000
}
fn default_mc_seed() -> u64 {
    2026
}
fn default_mc_corner_mode() -> String {
    "ALL".to_string()
}
fn default_mc_temp_sigma() -> f64 {
    15.0
}
fn default_mc_tol() -> Option<String> {
    Some("pct_5".to_string())
}
fn default_true() -> bool {
    true
}
fn default_mc_load_r() -> f64 {
    100_000.0
}
fn default_mc_load_c() -> f64 {
    25.0
}
fn default_mc_clock_mhz() -> f64 {
    100.0
}
fn default_mc_max_delay() -> f64 {
    95.0
}
fn default_mc_max_power() -> f64 {
    500.0
}
fn default_mc_nodes() -> usize {
    4
}
fn default_mc_vsources() -> usize {
    2
}

fn default_corner_device() -> String {
    "sky130a_nfet".to_string()
}
fn default_corner_name() -> String {
    "TT".to_string()
}
fn default_corner_temp_c() -> f64 {
    30.0
}
fn default_corner_bias_v() -> f64 {
    1.8
}

fn default_coinventor_seed() -> u32 {
    2024
}
fn default_coinventor_spsa() -> usize {
    18
}
fn default_coinventor_nm() -> usize {
    40
}
fn default_coinventor_budget() -> usize {
    240
}
fn default_drive_w() -> f64 {
    0.005
}
fn default_hybrid_program() -> String {
    "feedback".to_string()
}
fn default_hybrid_qubits() -> usize {
    2
}
fn default_hybrid_clock() -> f64 {
    500.0
}
fn default_hybrid_drive_w() -> f64 {
    1.0e-6
}
fn default_qec_distance() -> usize {
    3
}
fn default_qec_decoder() -> String {
    "mwpm".to_string()
}
fn default_rf_dsp_mode() -> String {
    "full_preset".to_string()
}
fn default_char_mode() -> String {
    "full_preset".to_string()
}
fn default_ptm_mode() -> String {
    "full_preset".to_string()
}
fn default_qpu_sigma_rn() -> f64 {
    0.015
}
fn default_qpu_trials() -> usize {
    500
}
fn default_qpu_seed() -> u64 {
    7401
}
fn default_mps_circuit() -> String {
    "ghz".to_string()
}
fn default_mps_layers() -> usize {
    2
}
fn default_max_cycles() -> usize {
    64
}
fn default_dim() -> u64 {
    16
}
fn default_seed() -> u32 {
    42
}
fn default_fidelity() -> f64 {
    0.99
}
fn default_warp_width() -> usize {
    32
}
fn default_tpu_dim() -> usize {
    8
}
fn default_grid_p() -> usize {
    8
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CircuitElementInput {
    Resistor {
        a: String,
        b: String,
        r: f64,
        label: String,
    },
    VSource {
        a: String,
        b: String,
        v: f64,
        label: String,
    },
    ISource {
        a: String,
        b: String,
        i: f64,
        label: String,
    },
    Mosfet {
        #[serde(rename = "mosType")]
        mos_type: String,
        g: String,
        d: String,
        s: String,
        vth: f64,
        kp: f64,
        lambda: f64,
        label: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveResponse {
    pub version: String,
    pub request_id: String,
    pub workspace_id: String,
    pub backend: String,
    pub admitted: bool,
    pub reason: Option<String>,
    pub reference_verified: bool,
    pub provenance: ProvenanceFrame,
    pub frame: Option<SolverFrame>,
    pub data: serde_json::Value,
}

impl LiveResponse {
    fn refused(req: &LiveRequest, backend: &str, reason: String, badge: ProvenanceBadge) -> Self {
        Self {
            version: KERNEL_PROTOCOL_VERSION.into(),
            request_id: req.request_id.clone(),
            workspace_id: req.workspace_id.clone(),
            backend: backend.into(),
            admitted: false,
            reason: Some(reason),
            reference_verified: true,
            provenance: ProvenanceFrame {
                badge,
                solver: format!("ep-kernel/{backend}"),
            },
            frame: None,
            data: serde_json::Value::Null,
        }
    }

    fn ok(
        req: &LiveRequest,
        backend: &str,
        badge: ProvenanceBadge,
        solver_detail: &str,
        frame: Option<SolverFrame>,
        data: serde_json::Value,
    ) -> Self {
        Self {
            version: KERNEL_PROTOCOL_VERSION.into(),
            request_id: req.request_id.clone(),
            workspace_id: req.workspace_id.clone(),
            backend: backend.into(),
            admitted: true,
            reason: None,
            reference_verified: true,
            provenance: ProvenanceFrame {
                badge,
                solver: format!("ep-kernel/{backend} ({solver_detail})"),
            },
            frame,
            data,
        }
    }
}

fn next_frame_id() -> u64 {
    FRAME_COUNTER.fetch_add(1, Ordering::Relaxed)
}

fn verify_embedded_vaults() -> Result<(), String> {
    ep_thermal::verified_thresholds().map_err(|e| format!("thermal vault: {e}"))?;
    ep_logic::radix::verify_embedded_reference().map_err(|e| format!("logic vault: {e}"))?;
    ep_quantum::devices::verify_embedded_reference().map_err(|e| format!("quantum vault: {e}"))?;
    Ok(())
}

/// Dispatch a typed `LiveRequest` through the shared Rust engines.
pub fn dispatch(req: &LiveRequest, backend: &str) -> LiveResponse {
    if req.version != KERNEL_PROTOCOL_VERSION {
        return LiveResponse::refused(
            req,
            backend,
            format!(
                "protocol version mismatch: expected {KERNEL_PROTOCOL_VERSION}, got {}",
                req.version
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if req.request_id.trim().is_empty() || req.workspace_id.trim().is_empty() {
        return LiveResponse::refused(
            req,
            backend,
            "requestId and workspaceId must be non-empty".into(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if let Err(e) = verify_embedded_vaults() {
        return LiveResponse::refused(
            req,
            backend,
            format!("reference vault verification failed: {e}"),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let active_profile = req
        .execution_profile
        .unwrap_or(ExecutionProfile::BrowserInteractive);
    let controller = match AdmissionController::for_profile(active_profile) {
        Ok(c) => c,
        Err(reason) => {
            return LiveResponse::refused(
                req,
                backend,
                reason,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };
    match &req.payload {
        LivePayload::Idle => {
            let frame = SolverFrame {
                format: SolverFrame::FORMAT.into(),
                frame_id: next_frame_id(),
                t_sim_s: 0.0,
                live: false,
                circuits: Vec::new(),
                thermal: ThermalFrame {
                    grid_max_c: 26.85,
                    tiles: BTreeMap::new(),
                    trace_c: 26.85,
                    junction_c: 26.85,
                    cryo_k: 0.015,
                },
                provenance: ProvenanceFrame {
                    badge: ProvenanceBadge::SimulatedPhysicsModel,
                    solver: format!("ep-kernel/{backend} (idle)"),
                },
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "idle",
                Some(frame),
                serde_json::json!({ "status": "ready" }),
            )
        }
        LivePayload::AdmissionCheck { request } => {
            let dec = controller.admit(request);
            if dec.admitted {
                LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-core::admission",
                    None,
                    serde_json::json!({
                        "admitted": true,
                        "reason": dec.reason,
                        "executionProfile": active_profile.as_str(),
                    }),
                )
            } else {
                LiveResponse::refused(
                    req,
                    backend,
                    dec.reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                )
            }
        }
        LivePayload::CircuitDc { nodes, elements } => {
            dispatch_circuit_dc(req, backend, &controller, nodes, elements)
        }
        LivePayload::ThermalStep {
            cols,
            rows,
            dt_s,
            steps,
            power_w,
            drive_power_w,
            dx_m,
            thickness_m,
            rho_cp_j_m3k,
            k_w_mk,
            t_amb_k,
            h_w_m2k,
        } => dispatch_thermal_step(
            req,
            backend,
            &controller,
            *cols,
            *rows,
            *dt_s,
            *steps,
            *power_w,
            *drive_power_w,
            *dx_m,
            *thickness_m,
            *rho_cp_j_m3k,
            *k_w_mk,
            *t_amb_k,
            *h_w_m2k,
        ),
        LivePayload::LogicAnalyze { radix, gate } => {
            dispatch_logic_analyze(req, backend, *radix, gate)
        }
        LivePayload::LogicAlu { family } => dispatch_logic_alu(req, backend, family),
        LivePayload::ChipStep {
            program_words,
            max_cycles,
            m,
            n,
            k,
            tile_temps_c,
        } => dispatch_chip_step(
            req,
            backend,
            program_words,
            *max_cycles,
            *m,
            *n,
            *k,
            tile_temps_c,
        ),
        LivePayload::ChipGpu {
            lanes,
            warp_width,
            seed,
            divergent_mod,
        } => dispatch_chip_gpu(req, backend, *lanes, *warp_width, *seed, *divergent_mod),
        LivePayload::ChipTpu {
            mode,
            m,
            n,
            k,
            grid_p,
        } => dispatch_chip_tpu(req, backend, mode, *m, *n, *k, *grid_p),
        LivePayload::QuantumQasm {
            qasm,
            seed,
            readout_fidelity,
            depol_1q,
            depol_2q,
            leakage_2,
            zz_crosstalk_rad,
            t1_s,
            t2_s,
        } => {
            let has_noise = depol_1q.is_some()
                || depol_2q.is_some()
                || leakage_2.is_some()
                || zz_crosstalk_rad.is_some()
                || t1_s.is_some()
                || t2_s.is_some();
            let noise_cfg = has_noise.then_some(QasmNoiseConfig {
                depol_1q: depol_1q.unwrap_or(0.0),
                depol_2q: depol_2q.unwrap_or(0.0),
                leakage_2: leakage_2.unwrap_or(0.0),
                zz_crosstalk_rad: zz_crosstalk_rad.unwrap_or(0.0),
                t1_s: *t1_s,
                t2_s: *t2_s,
            });
            dispatch_quantum_qasm(
                req,
                backend,
                &controller,
                qasm,
                *seed,
                *readout_fidelity,
                noise_cfg.as_ref(),
            )
        }
        LivePayload::QuantumHybrid {
            program,
            n_qubits,
            clock_mhz,
            drive_power_w,
            seed,
            readout_fidelity,
        } => dispatch_quantum_hybrid(
            req,
            backend,
            &controller,
            program,
            *n_qubits,
            *clock_mhz,
            *drive_power_w,
            *seed,
            *readout_fidelity,
        ),
        LivePayload::QuantumQec {
            code,
            p,
            trials,
            seed,
            distance,
            n_qubits,
            decoder,
            circuit_level_noise,
            readout_error,
            crosstalk_error,
            two_qubit_error,
        } => dispatch_quantum_qec(
            req,
            backend,
            &controller,
            code,
            *p,
            *trials,
            *seed,
            *distance,
            *n_qubits,
            decoder,
            *circuit_level_noise,
            *readout_error,
            *crosstalk_error,
            *two_qubit_error,
        ),
        LivePayload::QuantumMps {
            n_qubits,
            chi_max,
            circuit,
            layers,
            seed,
        } => dispatch_quantum_mps(
            req,
            backend,
            &controller,
            *n_qubits,
            *chi_max,
            circuit,
            *layers,
            *seed,
        ),
        LivePayload::CoInventor {
            domain,
            seed,
            spsa_iterations,
            nm_iterations,
            eval_budget,
            initial_params,
        } => dispatch_coinventor(
            req,
            backend,
            domain,
            *seed,
            *spsa_iterations,
            *nm_iterations,
            *eval_budget,
            initial_params.as_deref(),
        ),
        LivePayload::CircuitCornerEval {
            device,
            corner,
            temp_c,
            vgs_v,
            vds_v,
            vbs_v,
            w_um,
            l_um,
            seed,
            resistor_tol,
            supply_ripple,
        } => dispatch_circuit_corner_eval(
            req,
            backend,
            device,
            corner,
            *temp_c,
            *vgs_v,
            *vds_v,
            *vbs_v,
            *w_um,
            *l_um,
            *seed,
            resistor_tol.as_deref(),
            supply_ripple.as_deref(),
        ),
        LivePayload::MonteCarloSweep {
            device_family,
            trials,
            seed,
            corner_mode,
            nominal_temp_c,
            temp_sigma_c,
            nominal_vdd_v,
            supply_ripple,
            resistor_tol,
            capacitor_tol,
            include_mismatch,
            load_r_ohm,
            load_c_ff,
            clock_mhz,
            max_delay_ps,
            max_power_uw,
            nodes,
            voltage_sources,
            start_trial,
            chunk_size,
            include_samples,
            max_workers,
            arena_bytes_override,
        } => dispatch_monte_carlo_sweep(
            req,
            backend,
            &controller,
            device_family,
            *trials,
            *seed,
            corner_mode,
            *nominal_temp_c,
            *temp_sigma_c,
            *nominal_vdd_v,
            supply_ripple.as_deref(),
            resistor_tol.as_deref(),
            capacitor_tol.as_deref(),
            *include_mismatch,
            *load_r_ohm,
            *load_c_ff,
            *clock_mhz,
            *max_delay_ps,
            *max_power_uw,
            *nodes,
            *voltage_sources,
            *start_trial,
            *chunk_size,
            *include_samples,
            *max_workers,
            *arena_bytes_override,
        ),
        LivePayload::YieldReport {
            device_family,
            trials,
            seed,
            corner_mode,
            nominal_temp_c,
            temp_sigma_c,
            nominal_vdd_v,
            supply_ripple,
            resistor_tol,
            capacitor_tol,
            max_delay_ps,
            radix,
            min_noise_margin_v,
            trace_temp_c,
            pcb_temp_c,
            junction_temp_c,
            cryo_load_w,
            uncalibrated_components,
            lab_scope,
            drc_lvs_violations,
            soc_max_power_w,
            soc_power_budget_w,
            pcb_si_pi_violations,
            qec_physical_error_rate,
            qec_threshold_rate,
            active_design,
            verified_calibration_sha256,
        } => dispatch_yield_report(
            req,
            backend,
            &controller,
            device_family,
            *trials,
            *seed,
            corner_mode,
            *nominal_temp_c,
            *temp_sigma_c,
            *nominal_vdd_v,
            supply_ripple.as_deref(),
            resistor_tol.as_deref(),
            capacitor_tol.as_deref(),
            *max_delay_ps,
            *radix,
            *min_noise_margin_v,
            *trace_temp_c,
            *pcb_temp_c,
            *junction_temp_c,
            *cryo_load_w,
            uncalibrated_components,
            lab_scope.as_deref(),
            *drc_lvs_violations,
            *soc_max_power_w,
            *soc_power_budget_w,
            *pcb_si_pi_violations,
            *qec_physical_error_rate,
            *qec_threshold_rate,
            active_design.as_ref(),
            verified_calibration_sha256.as_deref(),
        ),
        LivePayload::McuRun {
            firmware,
            v_ref_v,
            adc_voltages_v,
            gpio_inputs_v,
            echo_us,
            max_steps,
        } => dispatch_mcu_run(
            req,
            backend,
            firmware,
            *v_ref_v,
            adc_voltages_v,
            gpio_inputs_v,
            *echo_us,
            *max_steps,
        ),
        LivePayload::SensorEval {
            module_id,
            environment,
        } => dispatch_sensor_eval(req, backend, module_id.as_deref(), environment),
        LivePayload::MixedSignalRun {
            preset,
            end_ps,
            vdd_v,
            r_ohm,
            c_f,
            max_pin_current_a,
        } => live_v6::dispatch_mixed_signal_run(
            req,
            backend,
            preset,
            *end_ps,
            *vdd_v,
            *r_ohm,
            *c_f,
            *max_pin_current_a,
        ),
        LivePayload::AvrRun {
            intel_hex,
            preset,
            max_cycles,
            v_cc_v,
            bod_level,
            adc_channels,
        } => live_v6::dispatch_avr_run(
            req,
            backend,
            intel_hex.as_deref(),
            preset,
            *max_cycles,
            *v_cc_v,
            bod_level,
            adc_channels,
        ),
        LivePayload::AvrSessionStart {
            intel_hex,
            board_profile,
            v_cc_v,
            bod_level,
            spi_loopback,
            twi_slaves,
        } => live_avr_session::dispatch_avr_session_start(
            req,
            backend,
            intel_hex,
            board_profile,
            *v_cc_v,
            bod_level,
            *spi_loopback,
            twi_slaves,
        ),
        LivePayload::AvrSessionStep {
            cycles,
            single_step,
            serial_rx,
            digital_inputs,
            adc_channels,
            v_cc_v,
            breakpoints,
        } => live_avr_session::dispatch_avr_session_step(
            req,
            backend,
            *cycles,
            *single_step,
            serial_rx.as_deref(),
            digital_inputs,
            adc_channels,
            *v_cc_v,
            breakpoints,
        ),
        LivePayload::AvrSessionReset => live_avr_session::dispatch_avr_session_reset(req, backend),
        LivePayload::SpiceAnalyze {
            mode,
            spice_source,
            sweep_source,
            probe_node,
            start_v,
            stop_v,
            points,
            f_start_hz,
            f_stop_hz,
            t_stop_s,
            dt_s,
            temp_c,
            fundamental_hz,
            step_param,
            step_values,
            step_analysis,
        } => live_spice::dispatch_spice_analyze(
            req,
            backend,
            mode,
            spice_source,
            sweep_source,
            probe_node,
            *start_v,
            *stop_v,
            *points,
            *f_start_hz,
            *f_stop_hz,
            *t_stop_s,
            *dt_s,
            *temp_c,
            *fundamental_hz,
            step_param.as_deref(),
            step_values,
            step_analysis.as_deref(),
        ),
        LivePayload::LogicTimingHdl {
            preset,
            verilog_source,
            clock_period_ps,
            gate_delay_ps,
            t_hold_ps,
            max_ticks,
        } => live_logic_silicon::dispatch_logic_timing_hdl(
            req,
            backend,
            preset,
            verilog_source.as_deref(),
            *clock_period_ps,
            *gate_delay_ps,
            *t_hold_ps,
            *max_ticks,
        ),
        LivePayload::SiliconTapeout {
            cell_kind,
            w_n_nm,
            w_p_nm,
            l_nm,
            inject_drc_defect,
            inject_lvs_mismatch,
        } => live_logic_silicon::dispatch_silicon_tapeout(
            req,
            backend,
            cell_kind,
            *w_n_nm,
            *w_p_nm,
            *l_nm,
            *inject_drc_defect,
            *inject_lvs_mismatch,
        ),
        LivePayload::RtlToGds {
            verilog_source,
            clock_period_ps,
            target_rows,
            w_n_nm,
            w_p_nm,
            l_nm,
            inject_drc_defect,
        } => live_logic_silicon::dispatch_rtl_to_gds(
            req,
            backend,
            verilog_source,
            *clock_period_ps,
            *target_rows,
            *w_n_nm,
            *w_p_nm,
            *l_nm,
            *inject_drc_defect,
        ),
        LivePayload::Logic7State { inputs, gates } => {
            live_logic_wave5::dispatch_logic_7state(req, backend, inputs, gates)
        }
        LivePayload::LogicCustomAlgebra {
            preset,
            alphabet,
            operators,
            gates,
            inputs,
        } => live_logic_wave5::dispatch_logic_custom_algebra(
            req,
            backend,
            preset.as_deref(),
            alphabet.as_ref(),
            operators,
            gates,
            inputs,
        ),
        LivePayload::LogicEquivalence {
            radix,
            lhs,
            rhs,
            alphabet,
            custom_operators,
        } => live_logic_wave5::dispatch_logic_equivalence(
            req,
            backend,
            *radix,
            lhs,
            rhs,
            alphabet.as_ref(),
            custom_operators,
        ),
        LivePayload::MixedSignalCosim {
            driver_kind,
            intel_hex,
            avr_port,
            pwm_duty,
            avr_cycles,
            verilog_source,
            rtl_output_pin,
            clock_period_ps,
            end_ps,
            vdd_v,
            load_topology,
            r_ohm,
            c_f,
            l_h,
            ambient_temp_c,
            r_theta_c_per_w,
            c_thermal_j_per_c,
        } => live_cosim::dispatch_mixed_signal_cosim(
            req,
            backend,
            driver_kind,
            intel_hex.as_deref(),
            avr_port,
            *pwm_duty,
            *avr_cycles,
            verilog_source.as_deref(),
            rtl_output_pin.as_deref(),
            *clock_period_ps,
            *end_ps,
            *vdd_v,
            load_topology,
            *r_ohm,
            *c_f,
            *l_h,
            *ambient_temp_c,
            *r_theta_c_per_w,
            *c_thermal_j_per_c,
        ),
        LivePayload::PcbAnalyze {
            board,
            temp_c,
            signal_rise_time_ns,
            segment_currents_a,
            include_fabrication_bundle,
            breadboard_mode,
        } => live_v6::dispatch_pcb_analyze(
            req,
            backend,
            board,
            *temp_c,
            *signal_rise_time_ns,
            segment_currents_a,
            *include_fabrication_bundle,
            *breadboard_mode,
        ),
        LivePayload::PcbManufacture {
            assembly,
            rules,
            include_zip_base64,
        } => live_v6::dispatch_pcb_manufacture(
            req,
            backend,
            assembly,
            rules.as_ref(),
            *include_zip_base64,
        ),
        LivePayload::PcbSipiSignoff {
            assembly,
            config,
            rules,
            include_zip_base64,
        } => live_v6::dispatch_pcb_sipi_signoff(
            req,
            backend,
            assembly.as_ref(),
            config.as_deref(),
            rules.as_deref(),
            *include_zip_base64,
        ),
        LivePayload::PcbKicadRoundtrip {
            mode,
            assembly,
            kicad_pcb,
            board_name,
        } => live_v6::dispatch_pcb_kicad_roundtrip(
            req,
            backend,
            mode,
            assembly.as_ref(),
            kicad_pcb.as_deref(),
            board_name,
        ),
        LivePayload::SchematicErc {
            components,
            supply_v,
        } => live_v6::dispatch_schematic_erc(req, backend, components, *supply_v),
        LivePayload::PcbRoute45 {
            id_prefix,
            net,
            layer,
            width_mm,
            is_power_net,
            max_voltage_v,
            x1_mm,
            y1_mm,
            x2_mm,
            y2_mm,
            horiz_first,
        } => live_v6::dispatch_pcb_route45(
            req,
            backend,
            id_prefix,
            net,
            *layer,
            *width_mm,
            *is_power_net,
            *max_voltage_v,
            *x1_mm,
            *y1_mm,
            *x2_mm,
            *y2_mm,
            *horiz_first,
        ),
        LivePayload::PackagerCompile {
            name,
            radix,
            footprint,
            v_dd_v,
            r_on_tt_25c_ohm,
            c_int_f,
            leakage_w,
            sso_switching_outputs,
            alu_receipts,
        } => live_v6::dispatch_packager_compile(
            req,
            backend,
            name,
            radix,
            footprint,
            *v_dd_v,
            *r_on_tt_25c_ohm,
            *c_int_f,
            *leakage_w,
            *sso_switching_outputs,
            alu_receipts,
        ),

        LivePayload::QuantumCryoStack {
            drive_line,
            iq_imbalance,
            readout_params,
        } => live_v6_phase2::dispatch_quantum_cryo_stack(
            req,
            backend,
            drive_line,
            iq_imbalance,
            readout_params.as_ref(),
        ),

        LivePayload::CustomDeviceSweep {
            name,
            equation,
            v_min,
            v_max,
            points,
            state,
            params,
        } => live_v6_phase2::dispatch_custom_device_sweep(
            req, backend, name, equation, *v_min, *v_max, *points, *state, params,
        ),
        LivePayload::McuCircuitCosim {
            intel_hex,
            board_profile,
            supply_v,
            supply_series_ohm,
            bod_level,
            die_temp_c,
            nodes,
            elements,
            pin_map,
            probe_nets,
            window_count,
            cycles_per_window,
        } => live_mcu_cosim::dispatch_mcu_circuit_cosim(
            req,
            backend,
            &controller,
            intel_hex,
            board_profile,
            *supply_v,
            *supply_series_ohm,
            bod_level,
            *die_temp_c,
            nodes,
            elements,
            pin_map,
            probe_nets,
            *window_count,
            *cycles_per_window,
        ),
        LivePayload::ComponentInventionSim { request } => {
            live_wave7::dispatch_component_invention(req, backend, request)
        }
        LivePayload::ProgressiveAgingSim { request } => {
            live_wave7::dispatch_progressive_aging(req, backend, request)
        }
        LivePayload::CustomArchSim { request } => {
            live_wave8::dispatch_custom_arch(req, backend, request)
        }
        LivePayload::FreeformLayoutSim { request } => {
            live_wave8::dispatch_freeform_layout(req, backend, request)
        }
        LivePayload::HierarchicalPcbSystemSim { request } => {
            live_wave8::dispatch_hierarchical_pcb_system(req, backend, request)
        }
        LivePayload::ArbitraryHamiltonianSim { request } => {
            live_wave9::dispatch_arbitrary_hamiltonian(req, backend, request)
        }
        LivePayload::QpuDesignSim { request } => {
            live_wave9::dispatch_qpu_design(req, backend, request)
        }
        LivePayload::TopologyCoInventorSim { request } => {
            live_wave9::dispatch_topology_coinventor(req, backend, request)
        }
        LivePayload::EmFieldSolve { request } => {
            live_wave10::dispatch_em_field_solve(req, backend, request)
        }
        LivePayload::SpiceBatchSolve { request } => {
            live_wave10::dispatch_spice_batch_solve(req, backend, request)
        }
        LivePayload::HierarchicalAluCompile { request } => {
            live_wave10::dispatch_hierarchical_alu_compile(req, backend, request)
        }
        LivePayload::PcbBooleanPour { request } => {
            live_wave10::dispatch_pcb_boolean_pour(req, backend, request)
        }
        LivePayload::PcbAstarRoute { request } => {
            live_wave10::dispatch_pcb_astar_route(req, backend, request)
        }
        LivePayload::PcbStepRoundtrip { request } => {
            live_wave10::dispatch_pcb_step_roundtrip(req, backend, request)
        }
        LivePayload::PcbKicadSchRoundtrip { request } => {
            live_wave10::dispatch_pcb_kicad_sch_roundtrip(req, backend, request)
        }
        LivePayload::ElfDebugInspect { request } => {
            live_wave10::dispatch_elf_debug_inspect(req, backend, request)
        }
        LivePayload::ElfDebugRun { request } => {
            live_wave10::dispatch_elf_debug_run(req, backend, request)
        }
        LivePayload::QuantumFullStack { request } => {
            live_track12::dispatch_quantum_full_stack(req, backend, request)
        }
        LivePayload::FabExport { request } => {
            match crate::fab_export::export_coinventor_fabrication(request) {
                Ok(manifest) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "fab-export",
                    None,
                    serde_json::to_value(manifest).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::BenchProtocol { request } => {
            match crate::bench_protocol::generate_bench_protocol(request) {
                Ok(plan) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "bench-protocol",
                    None,
                    serde_json::to_value(plan).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::HardwareCalibrate { request } => {
            match crate::hardware_ingestion::ingest_heldout_hardware_calibration(request) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "hardware-calibrate",
                    None,
                    serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::FoundrySignoff {
            preset,
            met5_tail_length_nm,
            include_antenna_diode,
            cell,
        } => match ep_chip::Sky130FoundryRulePack::load_verified_default() {
            Ok(rules) => {
                let owned_coupon;
                let target_cell = match cell {
                    Some(custom) => custom,
                    None if preset == "sky130a_5m_coupon" => {
                        owned_coupon = ep_chip::build_sky130_foundry_5metal_coupon(
                            *met5_tail_length_nm,
                            *include_antenna_diode,
                        );
                        &owned_coupon
                    }
                    None => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            format!("unsupported foundrySignoff preset '{preset}'"),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                };
                let report = ep_chip::run_sky130a_foundry_signoff(target_cell, &rules);
                LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "sky130a-foundry-signoff",
                    None,
                    serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
                )
            }
            Err(reason) => {
                LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
            }
        },
        LivePayload::FoundryFullDrc {
            process_node,
            preset,
            met5_tail_length_nm,
            include_antenna_diode,
            options,
            cell,
        } => {
            let deck_res = match process_node.to_ascii_uppercase().as_str() {
                "SKY130A" => ep_chip::FullFoundryRuleDeck::load_sky130a_verified(),
                "GF180MCU" => ep_chip::FullFoundryRuleDeck::load_gf180mcu_verified(),
                other => Err(format!(
                    "unsupported foundryFullDrc processNode '{other}' (expected SKY130A or GF180MCU)"
                )),
            };
            match deck_res {
                Ok(deck) => {
                    let owned_cell;
                    let target_cell = match cell {
                        Some(custom) => custom,
                        None if preset == "sky130a_5m_coupon" => {
                            owned_cell = ep_chip::build_sky130_foundry_5metal_coupon(
                                *met5_tail_length_nm,
                                *include_antenna_diode,
                            );
                            &owned_cell
                        }
                        None if preset == "sky130a_5m_coupon_tapped" => {
                            let mut c = ep_chip::build_sky130_foundry_5metal_coupon(
                                *met5_tail_length_nm,
                                *include_antenna_diode,
                            );
                            c.add_rect(ep_chip::Sky130Layer::Tap, 400, 200, 1200, 600);
                            owned_cell = c;
                            &owned_cell
                        }
                        None if preset == "inv1" => {
                            owned_cell = ep_chip::build_sky130_inv1(420, 840, 150);
                            &owned_cell
                        }
                        None => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                format!("unsupported foundryFullDrc preset '{preset}'"),
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    let opts = options.clone().unwrap_or_default();
                    let report = ep_chip::run_full_foundry_drc(target_cell, &deck, &opts);
                    let overlays: Vec<serde_json::Value> = report
                        .violations
                        .iter()
                        .map(|v| {
                            serde_json::json!({
                                "ruleId": v.rule_id,
                                "layer": v.layer,
                                "bboxNm": [
                                    v.exact_bbox_nm.x0,
                                    v.exact_bbox_nm.y0,
                                    v.exact_bbox_nm.x1,
                                    v.exact_bbox_nm.y1
                                ],
                                "measuredNm": v.measured_nm,
                                "requiredNm": v.required_nm,
                                "severity": v.severity,
                                "detail": v.detail,
                            })
                        })
                        .collect();
                    let mut val = serde_json::to_value(&report).unwrap_or(serde_json::Value::Null);
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("drcOverlays".into(), serde_json::Value::Array(overlays));
                    }
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "foundry-full-drc-v3",
                        None,
                        val,
                    )
                }
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::StatisticalPdkCampaign {
            pdk,
            mc_mm_switch,
            primitive_trials,
            alu_trials,
            seed,
        } => {
            let profile = match pdk.to_ascii_lowercase().as_str() {
                "sky130a" | "sky130" => ep_chip::PdkStatsProfile::sky130a_default(),
                "gf180mcu" | "gf180" => ep_chip::PdkStatsProfile::gf180mcu_default(),
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported statisticalPdkCampaign pdk '{other}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let sw = match mc_mm_switch.to_ascii_lowercase().as_str() {
                "process_only" | "process" => ep_circuit::monte_carlo::McMmSwitch::ProcessOnly,
                "mismatch_only" | "mismatch" => ep_circuit::monte_carlo::McMmSwitch::MismatchOnly,
                "process_and_mismatch" | "both" => {
                    ep_circuit::monte_carlo::McMmSwitch::ProcessAndMismatch
                }
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported mcMmSwitch '{other}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let cfg = ep_chip::PdkCampaignConfig {
                profile,
                mc_mm_switch: sw,
                primitive_trials: *primitive_trials,
                alu_trials: *alu_trials,
                seed: *seed,
                ..ep_chip::PdkCampaignConfig::default()
            };
            let rep = match ep_chip::run_statistical_pdk_campaign(&cfg) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "correlated-process-cholesky-pelgrom-mismatch-sobol-campaign",
                None,
                serde_json::json!({
                    "pdkName": rep.pdk_name,
                    "mcMmSwitch": rep.mc_mm_switch,
                    "validationTier": rep.validation_tier,
                    "primitiveTrials": rep.primitive_trials,
                    "aluTrials": rep.alu_trials,
                    "primitiveSummary": rep.primitive_summary,
                    "aluSummary": rep.alu_summary,
                    "sramSnmMeanMv": rep.sram_snm_mean_mv,
                    "sramSnmSigmaMv": rep.sram_snm_sigma_mv,
                    "aluDelayMeanPs": rep.alu_delay_mean_ps,
                    "aluDelaySigmaPs": rep.alu_delay_sigma_ps,
                }),
            )
        }
        LivePayload::SocFabricCompose {
            preset,
            stress_rounds,
        } => {
            let regs = vec![ep_chip::CsrRegisterSpec {
                name: "CTRL".into(),
                offset: 0x00,
                description: "SoC control register".into(),
                fields: vec![
                    ep_chip::CsrBitFieldSpec {
                        name: "EN".into(),
                        bit_offset: 0,
                        bit_width: 1,
                        access: ep_chip::CsrBitAccess::Rw,
                        reset_value: 1,
                        description: "Enable".into(),
                    },
                    ep_chip::CsrBitFieldSpec {
                        name: "IRQ_PEND".into(),
                        bit_offset: 4,
                        bit_width: 4,
                        access: ep_chip::CsrBitAccess::W1c,
                        reset_value: 0,
                        description: "Pending IRQ W1C".into(),
                    },
                    ep_chip::CsrBitFieldSpec {
                        name: "REV".into(),
                        bit_offset: 24,
                        bit_width: 8,
                        access: ep_chip::CsrBitAccess::Ro,
                        reset_value: 0x50,
                        description: "Fabric revision".into(),
                    },
                ],
            }];
            let (soc_name, regions) = match preset.as_str() {
                "ep_v3_reference_soc" => (
                    "ep_v3_reference_soc",
                    vec![
                        ep_chip::MemoryRegionSpec {
                            name: "flash_xip".into(),
                            role: ep_chip::SocSlaveRole::FlashXip,
                            base_addr: Some(0x0000_0000),
                            size_bytes: 0x0004_0000,
                        },
                        ep_chip::MemoryRegionSpec {
                            name: "sram0".into(),
                            role: ep_chip::SocSlaveRole::Sram,
                            base_addr: Some(0x0010_0000),
                            size_bytes: 0x0001_0000,
                        },
                        ep_chip::MemoryRegionSpec {
                            name: "csr_bank".into(),
                            role: ep_chip::SocSlaveRole::CsrBank,
                            base_addr: Some(0x1000_0000),
                            size_bytes: 0x1000,
                        },
                    ],
                ),
                "overlap_negative_control" => (
                    "ep_v3_overlap_bad",
                    vec![
                        ep_chip::MemoryRegionSpec {
                            name: "sram_a".into(),
                            role: ep_chip::SocSlaveRole::Sram,
                            base_addr: Some(0x0000_1000),
                            size_bytes: 0x2000,
                        },
                        ep_chip::MemoryRegionSpec {
                            name: "mmio_b".into(),
                            role: ep_chip::SocSlaveRole::MmioPeripheral,
                            base_addr: Some(0x0000_2000),
                            size_bytes: 0x1000,
                        },
                    ],
                ),
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported socFabricCompose preset '{other}'"),
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            let bundle =
                match ep_chip::compile_csr_and_memory_map(soc_name, &regions, 0x1000_0000, &regs) {
                    Ok(b) => b,
                    Err(reason) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedArchitecturalModel,
                        );
                    }
                };
            let mesh_cdg = ep_chip::verify_noc_cdg_deadlock_free(ep_chip::NocTopology::Mesh2dXy {
                cols: 3,
                rows: 3,
            });
            let ring_cdg =
                ep_chip::verify_noc_cdg_deadlock_free(ep_chip::NocTopology::RingDateline2Vc {
                    nodes: 8,
                });
            let stress = match ep_chip::run_multi_master_contention_stress(*stress_rounds) {
                Ok(s) => s,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedArchitecturalModel,
                "wishbone-b4-axi4-wormhole-noc-cdg-csr-compiler",
                None,
                serde_json::json!({
                    "socName": bundle.soc_name,
                    "meshDeadlockFree": mesh_cdg.deadlock_free,
                    "ringDeadlockFree": ring_cdg.deadlock_free,
                    "readyValidLoopFree": bundle.ready_valid_loop_free,
                    "byteCoherenceOk": stress.byte_coherence_ok,
                    "lostTransactions": stress.lost_transactions,
                    "totalTransactions": stress.total_transactions,
                    "totalBeats": stress.total_beats,
                    "cHeader": bundle.c_header,
                    "svdXml": bundle.svd_xml,
                    "jsonMap": bundle.json_map,
                    "verilogInterconnect": bundle.verilog_interconnect,
                    "verilogCsrBank": bundle.verilog_csr_bank,
                }),
            )
        }
        LivePayload::RiscvCoreBoot { banner, max_steps } => {
            let elf = match ep_chip::build_sv39_uart_boot_elf64(banner) {
                Ok(b) => b,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            let img = match ep_chip::parse_elf64(&elf) {
                Ok(i) => i,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            let mut core =
                match ep_chip::Rv64GcCore::new(ep_chip::Rv64GcConfig::default(), img.entry_point) {
                    Ok(c) => c,
                    Err(reason) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedArchitecturalModel,
                        );
                    }
                };
            for seg in &img.segments {
                if let Err(reason) = core.load_bytes(seg.paddr, &seg.data) {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            }
            let steps = match core.run_until_stop(*max_steps) {
                Ok(s) => s,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            let tel = core.telemetry();
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedArchitecturalModel,
                "rv64gc-sv39-mmu-clint-plic-elf64-boot",
                None,
                serde_json::json!({
                    "elfSha256": img.sha256,
                    "dwarfVersion": img.dwarf_version,
                    "steps": steps,
                    "halted": core.halted,
                    "timerIrqHandled": core.x[28] == 1,
                    "uartTxUtf8": tel.uart_tx_utf8,
                    "ptwWalks": tel.mmu.ptw_walks,
                    "tlbHits": tel.mmu.itlb_hits + tel.mmu.dtlb_hits,
                    "superpageHits": tel.mmu.superpage_hits,
                    "l1iHits": tel.l1i.hits,
                    "l1iMisses": tel.l1i.misses,
                    "trapCount": tel.trap_count,
                }),
            )
        }
        LivePayload::CustomHdlEmit { preset, clock_mhz } => match preset.as_str() {
            "mac_crc_bitperm_8bit" => {
                let spec = ep_chip::reference_mac_crc_bitperm_spec();
                let stream = vec![
                    (0, 3, 5, 7),
                    (0, 12, 4, 9),
                    (1, 0xA5, 0x3C, 0),
                    (1, 0x55, 0x0F, 0),
                    (2, 0b1011_0010, 0, 0),
                    (2, 0b0001_1101, 0, 0),
                ];
                let rep = match crate::rtl_to_gds::compile_custom_isa_to_silicon(
                    &spec, &stream, *clock_mhz,
                ) {
                    Ok(r) => r,
                    Err(reason) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                };
                LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "custom-isa-verilog2005-sky130a-techmap-parity",
                    None,
                    serde_json::json!(rep),
                )
            }
            "systolic_2x2" => {
                let rep = match crate::rtl_to_gds::compile_systolic_mac_2x2_to_silicon(
                    "ep_sys",
                    3,
                    [1, 2, 3, 4],
                    [2, 0, 1, 3],
                ) {
                    Ok(r) => r,
                    Err(reason) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                };
                LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "systolic-2x2-verilog2005-sky130a-techmap-parity",
                    None,
                    serde_json::json!(rep),
                )
            }
            "overlap_negative_control" => {
                let mut bad = ep_chip::reference_mac_crc_bitperm_spec();
                bad.ops[1].funct3 = bad.ops[0].funct3;
                bad.ops[1].funct7 = bad.ops[0].funct7;
                match ep_chip::emit_custom_isa_hdl(&bad) {
                    Ok(_) => LiveResponse::refused(
                        req,
                        backend,
                        "expected encoding collision error".into(),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                    Err(reason) => LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                }
            }
            other => LiveResponse::refused(
                req,
                backend,
                format!("unsupported customHdlEmit preset '{other}'"),
                ProvenanceBadge::SimulatedPhysicsModel,
            ),
        },
        LivePayload::SimtTensorRun { kernel, dtype, dim } => {
            if *dim == 0 {
                return LiveResponse::refused(
                    req,
                    backend,
                    "simtTensorRun dim must be >= 1".into(),
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
            let dt = match dtype.to_ascii_lowercase().as_str() {
                "fp32" => ep_chip::TensorDtype::Fp32,
                "fp16" => ep_chip::TensorDtype::Fp16,
                "bf16" => ep_chip::TensorDtype::Bf16,
                "int8" => ep_chip::TensorDtype::Int8,
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported simtTensorRun dtype '{other}'"),
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            match kernel.as_str() {
                "vector_add" => {
                    let a: Vec<f32> = (0..*dim).map(|i| i as f32).collect();
                    let b: Vec<f32> = (0..*dim).map(|i| (i * 2) as f32).collect();
                    match ep_chip::run_simt_vector_add_fp32(
                        &a,
                        &b,
                        1,
                        &ep_chip::SimtCoreParams::default(),
                    ) {
                        Ok(r) => LiveResponse::ok(
                            req,
                            backend,
                            ProvenanceBadge::SimulatedArchitecturalModel,
                            "simt-vector-add-coalescing-roofline",
                            None,
                            serde_json::json!(r),
                        ),
                        Err(reason) => LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedArchitecturalModel,
                        ),
                    }
                }
                "tiled_gemm" => {
                    let n = *dim;
                    let a: Vec<f32> = (0..n * n).map(|i| ((i % 5) as f32) * 0.5).collect();
                    let b: Vec<f32> = (0..n * n).map(|i| ((i % 7) as f32) * 0.25).collect();
                    match ep_chip::run_tensor_tiled_gemm(&ep_chip::TiledGemmSpec {
                        m: n,
                        n,
                        k: n,
                        a_f32: &a,
                        b_f32: &b,
                        dtype: dt,
                        dataflow: ep_chip::TpuDataflow::WeightStationary,
                        array_dim: 4,
                        double_buffered: true,
                    }) {
                        Ok(r) => LiveResponse::ok(
                            req,
                            backend,
                            ProvenanceBadge::SimulatedArchitecturalModel,
                            "tensor-tiled-gemm-double-buffer-roofline",
                            None,
                            serde_json::json!(r),
                        ),
                        Err(reason) => LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedArchitecturalModel,
                        ),
                    }
                }
                other => LiveResponse::refused(
                    req,
                    backend,
                    format!("unsupported simtTensorRun kernel '{other}'"),
                    ProvenanceBadge::SimulatedArchitecturalModel,
                ),
            }
        }
        LivePayload::LockstepDvCampaign {
            seed,
            target_instructions,
        } => {
            let rep = match ep_chip::run_lockstep_dv_campaign(&ep_chip::LockstepDvConfig {
                seed: *seed,
                target_instructions: *target_instructions,
                mutant: None,
                trace_window_len: 16,
            }) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            let mutants = match ep_chip::run_mutant_kill_suite(*seed) {
                Ok(m) => m,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedArchitecturalModel,
                "rvfi64-lockstep-constrained-random-coverage-mutants",
                None,
                serde_json::json!({
                    "campaign": rep,
                    "mutants": mutants,
                }),
            )
        }
        LivePayload::McuPeripheralBench {
            dead_time_cycles,
            can_payload_bytes,
        } => {
            let mut pwm = match ep_chip::ComplementaryPwmUnit::new(40, 20, *dead_time_cycles, true)
            {
                Ok(p) => p,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            for _ in 0..160 {
                let _ = pwm.tick();
            }
            let payload: Vec<u8> = (0..*can_payload_bytes).map(|i| (i & 0xFF) as u8).collect();
            let frame = match ep_chip::CanFdFrame::build(0x1AB, false, true, payload) {
                Ok(f) => f,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            };
            let mut can = ep_chip::CanFdController::new(0x1AB, 0x7FF);
            let rx_ok = can.receive_wire(frame.clone());
            let mut dac = ep_chip::Dac12Bit::new(3.3).unwrap();
            dac.set_code(2048);
            let mut adc = ep_chip::SarAdc12Bit::new(3.3, 4).unwrap();
            adc.start_conversion(dac.voltage_v());
            let _ = adc.tick(16);
            let lsb_err = (i32::from(adc.last_code) - 2048).abs();

            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedArchitecturalModel,
                "avr-hardened-rv32-pwm-qdec-dma-canfd-adc-dac-pio",
                None,
                serde_json::json!({
                    "shootThroughEvents": pwm.shoot_through_events,
                    "deadTimeCycles": dead_time_cycles,
                    "canFdCrcBits": frame.crc_bits,
                    "canFdCrc": frame.crc,
                    "canFdRxOk": rx_ok,
                    "adcDacLsbError": lsb_err,
                }),
            )
        }
        LivePayload::FpgaPrototypeExport {
            soc,
            board,
            soc_rtl,
        } => {
            let (def_soc, def_board, def_rtl) = ep_chip::reference_rv32_uart_spi_soc_spec();
            let soc_spec = soc.as_ref().unwrap_or(&def_soc);
            let board_spec = board.as_ref().unwrap_or(&def_board);
            let rtl_src = soc_rtl.as_deref().unwrap_or(&def_rtl);
            match crate::fab_export::export_and_verify_fpga_bundle(soc_spec, board_spec, rtl_src) {
                Ok(exp) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                    "sovereign-fpga-export-track4-elab-sdc",
                    None,
                    serde_json::json!({
                        "topModule": exp.elaborated_top_module,
                        "elaboratedInstanceCount": exp.elaborated_instance_count,
                        "parsedSdcClocks": exp.parsed_sdc_clocks,
                        "validatedPortCount": exp.bundle.validated_port_count,
                        "validatedPinCount": exp.bundle.validated_pin_count,
                        "clockDivider": exp.bundle.clock_divider,
                        "bundleSha256": exp.bundle_sha256,
                        "wrapperVerilog": exp.bundle.wrapper_verilog,
                        "xdcConstraints": exp.bundle.xdc_constraints,
                        "pcfConstraints": exp.bundle.pcf_constraints,
                        "sdcConstraints": exp.bundle.sdc_constraints,
                    }),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                ),
            }
        }
        LivePayload::SocThermalDvfsCosim { config } => {
            let cfg = config.clone().unwrap_or_else(|| {
                Box::new(crate::soc_thermal_cosim::SocThermalCosimConfig::nominal(
                    crate::soc_thermal_cosim::SocWorkloadKind::DenseGemm,
                ))
            });
            match crate::soc_thermal_cosim::run_soc_thermal_cosim(&cfg) {
                Ok(rep) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "coupled-soc-power-3d-thermal-dvfs-jep122",
                    None,
                    serde_json::to_value(rep).unwrap_or_default(),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::PcbStackupAnalyze {
            copper_layers,
            high_speed,
            stackup_sexpr,
            target_z0_ohm,
            target_z_diff_ohm,
            backdrill_stub_mm,
        } => {
            let mut stack = if let Some(sexpr) = stackup_sexpr {
                match ep_pcb::MultiLayerStackup::from_sexpr(sexpr) {
                    Ok(s) => s,
                    Err(reason) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            } else {
                let n = copper_layers.unwrap_or(8);
                let hs = high_speed.unwrap_or(true);
                match ep_pcb::MultiLayerStackup::symmetric_preset(n, hs) {
                    Ok(s) => s,
                    Err(reason) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            };
            if let Some(bd) = backdrill_stub_mm {
                if let Some(vs) = stack.via_spans.first_mut() {
                    vs.backdrill_remaining_stub_mm = Some(*bd);
                }
            }
            if let Err(reason) = stack.validate() {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
            let warpage = stack.audit_warpage();
            let diel = stack
                .layers
                .iter()
                .find(|l| {
                    matches!(
                        l.kind,
                        ep_pcb::LayerMaterialKind::Prepreg | ep_pcb::LayerMaterialKind::Core
                    )
                })
                .unwrap_or(&stack.layers[1]);
            let cu_outer = &stack.layers[1];
            let h_mm = (diel.thickness_um * 1e-3).max(0.05);
            let t_mm = (cu_outer.thickness_um * 1e-3).max(0.01);
            let z0_target = target_z0_ohm.unwrap_or(50.0);
            let zd_target = target_z_diff_ohm.unwrap_or(100.0);
            let se = match ep_pcb::synthesize_single_ended_width(
                false,
                z0_target,
                h_mm,
                t_mm,
                diel.er_ref,
            ) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let diff = match ep_pcb::synthesize_diff_pair_width(
                zd_target,
                0.15,
                h_mm,
                t_mm,
                diel.er_ref,
            ) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let disp_10g = ep_pcb::djordjevic_sarkar_eps(
                diel.er_ref,
                diel.tan_delta_ref,
                diel.f_ref_ghz * 1e9,
                10e9,
            )
            .unwrap();
            let rough_10g = ep_pcb::compute_copper_roughness(
                10e9,
                25.0,
                cu_outer.roughness_rq_um,
                cu_outer.huray_radius_um,
                cu_outer.huray_ratio_n_a,
            )
            .unwrap();
            let exit_cu = (stack.copper_layer_count() / 2).max(1);
            let via_rep = ep_pcb::analyze_via_stub(
                &stack,
                &stack.via_spans[0],
                exit_cu,
                z0_target,
                diel.er_ref,
                60.0,
                240,
            )
            .ok();
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "multilayer-stackup-ds-huray-via-stub",
                None,
                serde_json::json!({
                    "stackupName": stack.name,
                    "copperLayers": stack.copper_layer_count(),
                    "warpage": warpage,
                    "singleEnded": se,
                    "differential": diff,
                    "dispersion10Ghz": disp_10g,
                    "roughness10Ghz": rough_10g,
                    "viaStub": via_rep,
                }),
            )
        }
        LivePayload::HierarchicalAluSignoff { bit_width, arch } => {
            let carry_arch = match arch.to_ascii_lowercase().as_str() {
                "ripple" => ep_chip::AluCarryArch::Ripple,
                "prefix" | "cla" | "brent_kung" | "kogge_stone" => ep_chip::AluCarryArch::Prefix,
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported hierarchicalAluSignoff arch '{other}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let spec = ep_chip::HierarchicalAluClosureSpec {
                id: format!("alu{bit_width}_{arch}"),
                bit_width: *bit_width,
                arch: carry_arch,
            };
            let rep = match ep_chip::run_hierarchical_alu_closure(&spec) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "hierarchical-alu-track5-drc-lvs-rcx-pdn-gds-lef-def",
                None,
                serde_json::json!({
                    "id": rep.id,
                    "bitWidth": rep.bit_width,
                    "arch": rep.arch,
                    "signoffPass": rep.signoff_pass,
                    "drcErrors": rep.drc_errors,
                    "lvsClean": rep.lvs_clean,
                    "verifiedBlackboxes": rep.verified_blackboxes,
                    "staSsWnsPs": rep.sta_ss_wns_ps,
                    "staTtWnsPs": rep.sta_tt_wns_ps,
                    "staFfWnsPs": rep.sta_ff_wns_ps,
                    "pdnMaxDropV": rep.pdn_max_drop_v,
                    "gdsRoundtripOk": rep.gds_roundtrip_ok,
                    "lefRoundtripOk": rep.lef_roundtrip_ok,
                    "defRoundtripOk": rep.def_roundtrip_ok,
                    "gdsSha256": rep.gds_sha256,
                    "lefSha256": rep.lef_sha256,
                    "defSha256": rep.def_sha256,
                    "spefSha256": rep.spef_sha256,
                }),
            )
        }
        LivePayload::RcxExtract {
            preset,
            corner,
            include_coupling,
        } => {
            let rcx_corner = match corner.to_ascii_lowercase().as_str() {
                "min" => ep_chip::RcxCorner::Min,
                "nom" | "nominal" | "tt" => ep_chip::RcxCorner::Nom,
                "max" => ep_chip::RcxCorner::Max,
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!(
                            "unsupported rcxExtract corner '{other}' (expected min, nom, or max)"
                        ),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let cell = match preset.as_str() {
                "sky130a_5metal_coupon" => ep_chip::build_sky130_foundry_5metal_coupon(0, false),
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported rcxExtract preset '{other}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let rules = match ep_chip::Sky130FoundryRulePack::load_verified_default() {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let ext = ep_chip::extract_layout_netlist(&cell);
            let report = match ep_chip::extract_rcx_25d(&ext, rcx_corner, &rules, None) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let ports: Vec<(String, char)> = report
                .nets
                .keys()
                .filter(|n| !matches!(n.as_str(), "VDD" | "VSS" | "GND"))
                .map(|n| (n.clone(), 'I'))
                .collect();
            let mut conns = std::collections::BTreeMap::new();
            for (p, dir) in &ports {
                conns.insert(
                    p.clone(),
                    vec![
                        ep_chip::SpefPinConn {
                            is_port: true,
                            name: p.clone(),
                            dir: *dir,
                        },
                        ep_chip::SpefPinConn {
                            is_port: false,
                            name: format!("U_{p}:A"),
                            dir: 'I',
                        },
                    ],
                );
            }
            let spef =
                ep_chip::export_spef_25d(&cell.name, &ports, &conns, &report, *include_coupling);
            let port_names: Vec<String> = ports.into_iter().map(|(p, _)| p).collect();
            let pex_spice = ep_chip::export_pex_spice_25d(&ext, &report, &port_names);
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "2.5d-3d-rcx-corner-corrected-ieee1481-spef-pex",
                None,
                serde_json::json!({
                    "preset": preset,
                    "corner": rcx_corner,
                    "tempC": report.temp_c,
                    "totalResistanceOhm": report.total_resistance_ohm,
                    "totalGroundCapFf": report.total_ground_cap_ff,
                    "totalCouplingCapFf": report.total_coupling_cap_ff,
                    "totalCapacitanceFf": report.total_capacitance_ff,
                    "worstElmoreDelayPs": report.worst_elmore_delay_ps,
                    "foundryPackSha256": report.foundry_pack_sha256,
                    "spef": spef,
                    "pexSpice": pex_spice,
                }),
            )
        }
        LivePayload::HierarchicalLvs {
            preset,
            bit_width,
            reduction_config,
        } => {
            let cfg = reduction_config.unwrap_or_default();
            match preset.as_str() {
                "alu8_hierarchical" => {
                    let bits = bit_width.unwrap_or(8);
                    let design = match ep_chip::build_hierarchical_alu_lvs_design(bits) {
                        Ok(d) => d,
                        Err(reason) => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    let report = match ep_chip::run_hierarchical_lvs(&design, &cfg) {
                        Ok(r) => r,
                        Err(reason) => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "hierarchical-bottom-up-1wl-backtracking-lvs",
                        None,
                        serde_json::json!({
                            "preset": preset,
                            "topCell": report.top_cell,
                            "clean": report.clean,
                            "verifiedBlackboxes": report.verified_blackboxes,
                            "flattenedCells": report.flattened_cells,
                            "matchedDevices": report.top_report.matched_devices,
                            "mismatches": report.top_report.mismatches,
                        }),
                    )
                }
                "sky130a_fingered_reduction" => {
                    let mut lay_devs = Vec::new();
                    for i in 0..4 {
                        lay_devs.push(ep_chip::MultiDevice {
                            name: format!("MN_F{i}"),
                            kind: ep_chip::ExtractedDeviceKind::Mosfet {
                                channel: ep_chip::MosChannelType::Nmos,
                                family: "sky130_fd_pr__nfet_01v8".into(),
                                gate: "G".into(),
                                src: if i % 2 == 0 { "S".into() } else { "D".into() },
                                drn: if i % 2 == 0 { "D".into() } else { "S".into() },
                                bulk: "VSS".into(),
                                w_nm: 420,
                                l_nm: 150,
                                as_nm2: 120_000,
                                ad_nm2: 120_000,
                                ps_nm: 1_200,
                                pd_nm: 1_200,
                                fingers: 1,
                            },
                            bbox_nm: ep_chip::BBoxNm::new(i * 600, 0, i * 600 + 500, 1_000),
                        });
                    }
                    let lay = ep_chip::MultiDeviceNetlist {
                        cell_name: "nfet_4f".into(),
                        ports: vec!["G".into(), "S".into(), "D".into(), "VSS".into()],
                        nets: vec!["G".into(), "S".into(), "D".into(), "VSS".into()],
                        devices: lay_devs,
                        shorted_labels: Vec::new(),
                        floating_wells: Vec::new(),
                        orphaned_vias: 0,
                        orphaned_via_boxes: Vec::new(),
                    };
                    let sch = ep_chip::MultiDeviceNetlist {
                        cell_name: "nfet_4f".into(),
                        ports: vec!["G".into(), "S".into(), "D".into(), "VSS".into()],
                        nets: vec!["G".into(), "S".into(), "D".into(), "VSS".into()],
                        devices: vec![ep_chip::MultiDevice {
                            name: "MN0".into(),
                            kind: ep_chip::ExtractedDeviceKind::Mosfet {
                                channel: ep_chip::MosChannelType::Nmos,
                                family: "sky130_fd_pr__nfet_01v8".into(),
                                gate: "G".into(),
                                src: "S".into(),
                                drn: "D".into(),
                                bulk: "VSS".into(),
                                w_nm: 1_680,
                                l_nm: 150,
                                as_nm2: 480_000,
                                ad_nm2: 480_000,
                                ps_nm: 4_800,
                                pd_nm: 4_800,
                                fingers: 4,
                            },
                            bbox_nm: ep_chip::BBoxNm::new(0, 0, 2_000, 1_000),
                        }],
                        shorted_labels: Vec::new(),
                        floating_wells: Vec::new(),
                        orphaned_vias: 0,
                        orphaned_via_boxes: Vec::new(),
                    };
                    let rep = match ep_chip::run_multi_device_lvs(&sch, &lay, &cfg) {
                        Ok(r) => r,
                        Err(reason) => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "parallel-finger-mos-reduction-1wl-lvs",
                        None,
                        serde_json::json!({
                            "preset": preset,
                            "clean": rep.clean,
                            "layoutDevicesRaw": rep.layout_devices_raw,
                            "layoutDevicesReduced": rep.layout_devices_reduced,
                            "matchedDevices": rep.matched_devices,
                            "mismatches": rep.mismatches,
                        }),
                    )
                }
                "sky130a_adversarial_width_mismatch" => {
                    let inv = ep_chip::build_sky130_inv1(420, 840, 150);
                    let ext = match ep_chip::extract_multi_device_netlist(&inv, &[]) {
                        Ok(e) => e,
                        Err(reason) => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    let sch = ep_chip::MultiDeviceNetlist {
                        cell_name: "sky130_inv1".into(),
                        ports: vec!["VDD".into(), "VSS".into(), "A".into(), "Y".into()],
                        nets: vec!["VDD".into(), "VSS".into(), "A".into(), "Y".into()],
                        devices: vec![
                            ep_chip::MultiDevice {
                                name: "MN0".into(),
                                kind: ep_chip::ExtractedDeviceKind::Mosfet {
                                    channel: ep_chip::MosChannelType::Nmos,
                                    family: "sky130_fd_pr__nfet_01v8".into(),
                                    gate: "A".into(),
                                    src: "VSS".into(),
                                    drn: "Y".into(),
                                    bulk: "VSS".into(),
                                    w_nm: 600,
                                    l_nm: 150,
                                    as_nm2: 100_000,
                                    ad_nm2: 100_000,
                                    ps_nm: 1_000,
                                    pd_nm: 1_000,
                                    fingers: 1,
                                },
                                bbox_nm: ep_chip::BBoxNm::new(0, 0, 1_000, 1_000),
                            },
                            ep_chip::MultiDevice {
                                name: "MP0".into(),
                                kind: ep_chip::ExtractedDeviceKind::Mosfet {
                                    channel: ep_chip::MosChannelType::Pmos,
                                    family: "sky130_fd_pr__pfet_01v8".into(),
                                    gate: "A".into(),
                                    src: "VDD".into(),
                                    drn: "Y".into(),
                                    bulk: "VDD".into(),
                                    w_nm: 840,
                                    l_nm: 150,
                                    as_nm2: 150_000,
                                    ad_nm2: 150_000,
                                    ps_nm: 1_500,
                                    pd_nm: 1_500,
                                    fingers: 1,
                                },
                                bbox_nm: ep_chip::BBoxNm::new(0, 1_200, 1_000, 2_400),
                            },
                        ],
                        shorted_labels: Vec::new(),
                        floating_wells: Vec::new(),
                        orphaned_vias: 0,
                        orphaned_via_boxes: Vec::new(),
                    };
                    let rep = match ep_chip::run_multi_device_lvs(&sch, &ext, &cfg) {
                        Ok(r) => r,
                        Err(reason) => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "multi-device-lvs-width-mismatch-diagnostic",
                        None,
                        serde_json::json!({
                            "preset": preset,
                            "clean": rep.clean,
                            "matchedDevices": rep.matched_devices,
                            "mismatches": rep.mismatches,
                        }),
                    )
                }
                "sky130a_multi_device_showcase" => {
                    let (cell, markers, sch) = match ep_chip::build_multi_device_showcase_coupon() {
                        Ok(v) => v,
                        Err(reason) => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    let ext = match ep_chip::extract_multi_device_netlist(&cell, &markers) {
                        Ok(e) => e,
                        Err(reason) => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    let rep = match ep_chip::run_multi_device_lvs(&sch, &ext, &cfg) {
                        Ok(r) => r,
                        Err(reason) => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    };
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "multi-device-extraction-mos-bjt-r-c-diode",
                        None,
                        serde_json::json!({
                            "preset": preset,
                            "clean": rep.clean,
                            "matchedDevices": rep.matched_devices,
                            "mismatches": rep.mismatches,
                        }),
                    )
                }
                other => LiveResponse::refused(
                    req,
                    backend,
                    format!("unsupported hierarchicalLvs preset '{other}'"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::TimingClosure {
            preset,
            clock_period_ps,
            max_cap_ff,
            max_slew_ps,
            nodes,
            nets,
            closure_config,
        } => {
            let (fp_cfg_opt, tc_nodes, tc_nets, mut tc_cfg) = match preset.as_str() {
                "sky130a_underbuffered_setup" => {
                    let (fc, ns, nts, c) = ep_chip::build_underbuffered_setup_benchmark();
                    (Some(fc), ns, nts, c)
                }
                "sky130a_setup_and_hold" => {
                    let (fc, ns, nts, c) = ep_chip::build_setup_plus_hold_benchmark();
                    (Some(fc), ns, nts, c)
                }
                "sky130a_impossible_period" => {
                    let (fc, ns, nts, mut c) = ep_chip::build_underbuffered_setup_benchmark();
                    c.clock_period_ps = 10.0;
                    c.enable_relegalization = false;
                    c.enable_eco_reroute = false;
                    (Some(fc), ns, nts, c)
                }
                "custom" => match (nodes, nets, closure_config) {
                    (Some(ns), Some(nts), Some(cc)) => (None, ns.clone(), nts.clone(), cc.clone()),
                    _ => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            "timingClosure preset 'custom' requires nodes, nets, and closureConfig"
                                .to_string(),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                },
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported timingClosure preset '{other}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            if let Some(p) = clock_period_ps {
                tc_cfg.clock_period_ps = *p;
            }
            if let Some(c) = max_cap_ff {
                tc_cfg.max_cap_ff = *c;
            }
            if let Some(s) = max_slew_ps {
                tc_cfg.max_slew_ps = *s;
            }

            let fp = match fp_cfg_opt.as_ref().map(ep_chip::synthesize_floorplan) {
                Some(Ok(f)) => Some(f),
                Some(Err(reason)) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
                None => None,
            };

            let res = match ep_chip::run_timing_closure(&tc_nodes, &tc_nets, fp.as_ref(), &tc_cfg) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "van-ginneken-buffering+sensitivity-sizing+cloning+pin-swap+hold-padding",
                None,
                serde_json::json!({
                    "preset": preset,
                    "converged": res.converged,
                    "ecoIters": res.eco_iters,
                    "preCorners": res.pre_corners,
                    "postCorners": res.post_corners,
                    "buffersInserted": res.buffers_inserted,
                    "gatesUpsized": res.gates_upsized,
                    "gatesDownsized": res.gates_downsized,
                    "clonesInserted": res.clones_inserted,
                    "pinsSwapped": res.pins_swapped,
                    "holdBuffersInserted": res.hold_buffers_inserted,
                    "equivalenceVerified": res.equivalence_verified,
                    "postEcoOverlaps": res.post_eco_overlaps,
                    "postEcoOpens": res.post_eco_opens,
                    "postEcoShorts": res.post_eco_shorts,
                    "postEcoDrcViolations": res.post_eco_drc_violations,
                    "diagnostics": res.diagnostics,
                }),
            )
        }
        LivePayload::AsicRoute {
            preset,
            net_count,
            bit_width,
            nets,
            router_config,
        } => {
            let (cfg, route_nets, verify_full_drc) = match preset.as_str() {
                "alu8_multilayer" => {
                    let (c, ns) =
                        ep_chip::build_hierarchical_alu_routing_netlist(bit_width.unwrap_or(8));
                    (c, ns, false)
                }
                "sky130a_antenna_repair" => {
                    let c = ep_chip::RouterConfig {
                        routing_bbox_nm: ep_chip::BBoxNm::new(0, 0, 140_000, 18_000),
                        enable_double_cut_vias: true,
                        enable_antenna_repair: true,
                        enable_shielding: true,
                        ..ep_chip::RouterConfig::default()
                    };
                    let ns = vec![ep_chip::RouteNet {
                        name: "LONG_GATE_ANT".into(),
                        pins: vec![
                            ep_chip::RoutePin {
                                name: "DRV".into(),
                                x_nm: 2_160,
                                y_nm: 4_320,
                                layer: ep_chip::RouteLayer::Met1,
                                is_gate_sink: false,
                                gate_area_um2: 0.0,
                            },
                            ep_chip::RoutePin {
                                name: "SINK_GATE".into(),
                                x_nm: 129_600,
                                y_nm: 4_320,
                                layer: ep_chip::RouteLayer::Met1,
                                is_gate_sink: true,
                                gate_area_um2: 0.063,
                            },
                        ],
                        shielded: false,
                        weight: 2.0,
                    }];
                    (c, ns, true)
                }
                "custom" => match (nets, router_config) {
                    (Some(ns), Some(rc)) => (rc.clone(), ns.clone(), false),
                    _ => {
                        let (c, ns) = ep_chip::build_synthetic_routing_benchmark(
                            net_count.unwrap_or(64).clamp(1, 3_000),
                            0x0044_C057,
                        );
                        (c, ns, false)
                    }
                },
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported asicRoute preset '{other}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            let routed = match ep_chip::route_asic(&route_nets, &cfg) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            let (full_drc_clean, cum_ant_clean, drc_error_count) = if verify_full_drc {
                match ep_chip::FullFoundryRuleDeck::load_sky130a_verified() {
                    Ok(deck) => {
                        let cell = ep_chip::materialize_routed_layout(
                            "asic_route_coupon",
                            &route_nets,
                            &routed,
                        );
                        let rep = ep_chip::run_full_foundry_drc(
                            &cell,
                            &deck,
                            &ep_chip::FullDrcOptions {
                                check_latchup: false,
                                check_metal_density: false,
                                check_metal_slotting: true,
                                check_cumulative_antenna: true,
                                check_hv_esd: true,
                                die_bbox_nm: None,
                            },
                        );
                        (rep.clean, rep.cumulative_antenna.clean, rep.error_count)
                    }
                    Err(reason) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            } else {
                (routed.drc_violations == 0, true, routed.drc_violations)
            };

            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "rsmt-pathfinder+track-ripup-reroute+double-cut-via+antenna-repair",
                None,
                serde_json::json!({
                    "preset": preset,
                    "netsRouted": routed.nets_routed,
                    "subnetsRouted": routed.subnets_routed,
                    "totalWirelengthNm": routed.total_wirelength_nm,
                    "globalOverflow": routed.global_overflow,
                    "pathfinderIters": routed.pathfinder_iters,
                    "ripupIters": routed.ripup_iters,
                    "openCount": routed.open_count,
                    "shortCount": routed.short_count,
                    "drcViolations": routed.drc_violations,
                    "totalViaCount": routed.total_via_count,
                    "doubleCutViaCount": routed.double_cut_via_count,
                    "doubleCutViaRate": routed.double_cut_via_rate,
                    "shieldedNetsVerified": routed.shielded_nets_verified,
                    "antennaViolationsBeforeRepair": routed.antenna_violations_before_repair,
                    "jumpersInserted": routed.jumpers_inserted,
                    "antennaDiodesInserted": routed.antenna_diodes_inserted,
                    "fullDrcClean": full_drc_clean,
                    "cumulativeAntennaClean": cum_ant_clean,
                    "drcErrorCount": drc_error_count,
                }),
            )
        }
        LivePayload::PlacementCts {
            preset,
            cell_count,
            net_count,
            sink_count,
            target_skew_ps,
            max_slew_ps,
            seed,
            floorplan_config,
            cells,
            nets,
            placement_config,
            clock_sinks,
            cts_config,
        } => {
            let (fp_cfg, cell_specs, net_specs, n_sinks) = match preset.as_str() {
                "sky130a_demo_block" => {
                    let (fc, cs, ns) = ep_chip::build_synthetic_placement_benchmark(
                        cell_count.unwrap_or(128),
                        net_count.unwrap_or(96),
                        seed.unwrap_or(0x0043_DE00),
                    );
                    (fc, cs, ns, sink_count.unwrap_or(32))
                }
                "custom" => {
                    if let (Some(fc), Some(cs), Some(ns)) = (floorplan_config, cells, nets) {
                        (
                            fc.clone(),
                            cs.clone(),
                            ns.clone(),
                            sink_count.unwrap_or(cs.len().min(32)),
                        )
                    } else {
                        let (fc, cs, ns) = ep_chip::build_synthetic_placement_benchmark(
                            cell_count.unwrap_or(64).clamp(2, 6_000),
                            net_count.unwrap_or(48).clamp(1, 4_000),
                            seed.unwrap_or(0x0043_C057),
                        );
                        (fc, cs, ns, sink_count.unwrap_or(16))
                    }
                }
                other => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported placementCts preset '{other}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            let fp = match ep_chip::synthesize_floorplan(&fp_cfg) {
                Ok(f) => f,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let p_cfg = placement_config.clone().unwrap_or_default();
            let placed = match ep_chip::place_and_legalize(&fp, &cell_specs, &net_specs, &p_cfg) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            let sinks: Vec<ep_chip::ClockSink> = if let Some(custom_sinks) = clock_sinks {
                custom_sinks.clone()
            } else {
                let take_n = n_sinks.clamp(1, placed.cells.len());
                let step = (placed.cells.len() / take_n).max(1);
                placed
                    .cells
                    .iter()
                    .step_by(step)
                    .take(take_n)
                    .enumerate()
                    .map(|(idx, c)| ep_chip::ClockSink {
                        name: format!("FF_{idx}_{}", c.id),
                        x_nm: (c.bbox_nm.x0 + c.bbox_nm.x1) / 2,
                        y_nm: (c.bbox_nm.y0 + c.bbox_nm.y1) / 2,
                        cap_ff: 2.0,
                    })
                    .collect()
            };

            let mut c_cfg = cts_config.clone().unwrap_or_else(|| ep_chip::CtsConfig {
                source_xy_nm: (
                    fp.core_bbox_nm.x0,
                    (fp.core_bbox_nm.y0 + fp.core_bbox_nm.y1) / 2,
                ),
                ..ep_chip::CtsConfig::default()
            });
            if let Some(sk) = target_skew_ps {
                c_cfg.target_skew_ps = *sk;
            }
            if let Some(sl) = max_slew_ps {
                c_cfg.max_slew_ps = *sl;
            }

            let cts = match ep_chip::synthesize_clock_tree(&sinks, &c_cfg) {
                Ok(r) => r,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "electrostatic-global-placement+abacus-legalization+dme-zero-skew-cts",
                None,
                serde_json::json!({
                    "preset": preset,
                    "coreBboxNm": placed.core_bbox_nm,
                    "placement": {
                        "cellCount": placed.cells.len(),
                        "infraCellCount": placed.infra_cells.len(),
                        "initialHpwlNm": placed.initial_hpwl_nm,
                        "globalHpwlNm": placed.global_hpwl_nm,
                        "legalizedHpwlNm": placed.legalized_hpwl_nm,
                        "finalHpwlNm": placed.final_hpwl_nm,
                        "globalIters": placed.global_iters,
                        "finalOverflow": placed.final_overflow,
                        "overlapCount": placed.overlap_count,
                        "outOfCoreCount": placed.out_of_core_count,
                        "maxTapDistanceNm": placed.max_tap_distance_nm,
                        "siteAlignedCount": placed.site_aligned_count,
                        "orientationMatchedCount": placed.orientation_matched_count,
                        "detailedSwapsAccepted": placed.detailed_swaps_accepted,
                        "freeSiteCapacity": placed.free_site_capacity,
                        "usedCellSites": placed.used_cell_sites,
                    },
                    "cts": {
                        "sinkCount": cts.sink_arrival_ps.len(),
                        "globalSkewPs": cts.global_skew_ps,
                        "minLatencyPs": cts.min_latency_ps,
                        "maxLatencyPs": cts.max_latency_ps,
                        "maxSlewPs": cts.max_slew_ps,
                        "totalWirelengthNm": cts.total_wirelength_nm,
                        "totalDetourNm": cts.total_detour_nm,
                        "bufferCount": cts.buffer_count,
                        "maxTreeDepth": cts.max_tree_depth,
                    },
                }),
            )
        }
        LivePayload::FloorplanPdnSignoff {
            preset,
            total_static_current_a,
            dynamic_peak_multiplier,
            met4_stripe_width_nm,
            omit_center_via_pillars,
            vdd_v,
            floorplan_config,
            pdn_config,
            signoff_config,
        } => {
            let fp_cfg = match floorplan_config {
                Some(custom) => custom.clone(),
                None if preset == "sky130a_rv32_tile"
                    || preset == "sky130a_starved_met4"
                    || preset == "sky130a_missing_vias" =>
                {
                    let mut c =
                        ep_chip::FloorplanConfig::sky130_default(preset.clone(), 900_000_000);
                    c.macros.push(ep_chip::MacroSpec {
                        name: "SRAM_0".into(),
                        width_nm: 8_280,
                        height_nm: 8_160,
                        halo_nm: 1_360,
                        origin_nm: Some((4_600, 5_440)),
                    });
                    c
                }
                None => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported floorplanPdnSignoff preset '{preset}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            let fp = match ep_chip::synthesize_floorplan(&fp_cfg) {
                Ok(f) => f,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            let mut p_cfg = pdn_config.clone().unwrap_or_else(|| ep_chip::PdnConfig {
                met4_stripe_pitch_nm: 12_000,
                met5_strap_pitch_nm: 12_000,
                ..ep_chip::PdnConfig::default()
            });
            if preset == "sky130a_starved_met4" {
                p_cfg.met4_stripe_width_nm = 200;
            }
            if let Some(w) = met4_stripe_width_nm {
                p_cfg.met4_stripe_width_nm = *w;
            }
            if *omit_center_via_pillars || preset == "sky130a_missing_vias" {
                let core = fp.core_bbox_nm;
                p_cfg.omit_via_pillars_in_bbox = Some(ep_chip::BBoxNm::new(
                    core.x0 + 10_000,
                    core.y0,
                    core.x1 - 10_000,
                    core.y1,
                ));
            }

            let mesh = match ep_chip::synthesize_pdn_mesh(&fp, &p_cfg) {
                Ok(m) => m,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            let taps = match ep_chip::generate_uniform_cell_taps(
                &fp,
                4,
                *total_static_current_a,
                *dynamic_peak_multiplier,
            ) {
                Ok(t) => t,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };

            let mut s_cfg = signoff_config.clone().unwrap_or_default();
            if let Some(v) = vdd_v {
                s_cfg.vdd_v = *v;
            }

            match ep_chip::run_pdn_ir_signoff(&mesh, &taps, &s_cfg) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "floorplan-pdn-ir-signoff-v3",
                    None,
                    serde_json::json!({
                        "floorplan": {
                            "designName": fp.design_name,
                            "dieBboxNm": fp.die_bbox_nm,
                            "coreBboxNm": fp.core_bbox_nm,
                            "rowCount": fp.rows.len(),
                            "macroCount": fp.macros.len(),
                            "ioPadCount": fp.io_pads.len(),
                            "totalStdCellSites": fp.total_std_cell_sites,
                            "achievedUtilization": fp.achieved_utilization,
                        },
                        "pdnSummary": {
                            "stripeCount": mesh.stripes.len(),
                            "viaPillarCount": mesh.via_pillars.len(),
                            "powerPadCount": mesh.power_pads.len(),
                        },
                        "irSignoff": report,
                    }),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::HarmonicBalance { preset, circuit } => {
            let owned_spec;
            let target_spec = match circuit {
                Some(custom) => custom.as_ref(),
                None if preset == "rf_diode_rectifier_100mhz" => {
                    owned_spec = ep_circuit::preset_rf_diode_rectifier_100mhz();
                    &owned_spec
                }
                None if preset == "sky130_rf_pa_1ghz" => {
                    owned_spec = ep_circuit::preset_sky130_rf_pa_1ghz();
                    &owned_spec
                }
                None => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported harmonicBalance preset '{preset}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            match ep_circuit::solve_harmonic_balance(target_spec, &ep_circuit::HbOptions::default())
            {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "rf-harmonic-balance",
                    None,
                    serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::RtlCompile {
            preset,
            verilog,
            files,
            root_files,
            defines,
            strict_synthesis,
            fsm_encoding,
            top_module,
            clock_period_ps,
        } => {
            if let Some(cp) = clock_period_ps {
                if !cp.is_finite() || *cp <= 0.0 {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("rtlCompile clockPeriodPs must be finite and > 0, got {cp}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            }
            let recode_fsms = match fsm_encoding
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                None => None,
                Some("binary") => Some(ep_logic::FsmEncoding::Binary),
                Some("one_hot" | "onehot") => Some(ep_logic::FsmEncoding::OneHot),
                Some("gray") => Some(ep_logic::FsmEncoding::Gray),
                Some(other) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!(
                            "unsupported rtlCompile fsmEncoding '{other}' (expected binary, one_hot, or gray)"
                        ),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let opt_cfg = ep_logic::RtlOptPipelineConfig {
                recode_fsms,
                ..ep_logic::RtlOptPipelineConfig::default()
            };
            let clean_top = top_module
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            // Multi-file IEEE 1800 SystemVerilog / Verilog-2005 project path (TODO V3-033)
            if let Some(file_map) = files {
                if file_map.is_empty() || file_map.values().all(|v| v.trim().is_empty()) {
                    return LiveResponse::refused(
                        req,
                        backend,
                        "rtlCompile files map must contain at least one non-empty HDL source"
                            .into(),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
                let proj = ep_logic::SvProject {
                    files: file_map.clone(),
                    root_files: root_files.clone().unwrap_or_default(),
                    defines: defines.clone().unwrap_or_default(),
                    top_module: clean_top,
                    strict_synthesis: strict_synthesis.unwrap_or(true),
                };
                return match ep_logic::elaborate_sv_project_with_opt(&proj, &opt_cfg) {
                    Ok(elab) => {
                        let mut payload = serde_json::to_value(&elab.compile_report)
                            .unwrap_or(serde_json::Value::Null);
                        if let Some(obj) = payload.as_object_mut() {
                            obj.insert(
                                "elaboratedInstances".into(),
                                serde_json::json!(elab.elaborated_instances),
                            );
                            obj.insert(
                                "diagnostics".into(),
                                serde_json::to_value(&elab.diagnostics)
                                    .unwrap_or(serde_json::Value::Null),
                            );
                            obj.insert(
                                "optPipeline".into(),
                                serde_json::to_value(&elab.opt_report)
                                    .unwrap_or(serde_json::Value::Null),
                            );
                            obj.insert(
                                "timescale".into(),
                                serde_json::to_value(&elab.timescale)
                                    .unwrap_or(serde_json::Value::Null),
                            );
                        }
                        LiveResponse::ok(
                            req,
                            backend,
                            ProvenanceBadge::SimulatedPhysicsModel,
                            "ieee1800-sv-rtl-compiler",
                            None,
                            payload,
                        )
                    }
                    Err(e) => LiveResponse::refused(
                        req,
                        backend,
                        e.to_string(),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                };
            }

            let source = match verilog {
                Some(src) => {
                    if src.trim().is_empty() {
                        return LiveResponse::refused(
                            req,
                            backend,
                            "rtlCompile verilogSource must be non-empty".into(),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                    src.as_str()
                }
                None => match ep_logic::rtl_ir_preset_verilog(preset) {
                    Some(src) => src,
                    None => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            format!("unsupported rtlCompile preset '{preset}'"),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                },
            };

            let uses_sv_features = source.contains('`')
                || source.contains("always_ff")
                || source.contains("always_comb")
                || source.contains("always_latch")
                || source.contains("package ")
                || source.contains("interface ")
                || source.contains("typedef ")
                || source.contains("generate")
                || source.contains("logic")
                || source.contains("fork");

            if uses_sv_features || defines.is_some() {
                let mut proj = ep_logic::SvProject::single_file("top.sv", source);
                proj.top_module = clean_top;
                proj.defines = defines.clone().unwrap_or_default();
                proj.strict_synthesis = strict_synthesis.unwrap_or(true);
                return match ep_logic::elaborate_sv_project_with_opt(&proj, &opt_cfg) {
                    Ok(elab) => {
                        let mut payload = serde_json::to_value(&elab.compile_report)
                            .unwrap_or(serde_json::Value::Null);
                        if let Some(obj) = payload.as_object_mut() {
                            obj.insert(
                                "elaboratedInstances".into(),
                                serde_json::json!(elab.elaborated_instances),
                            );
                            obj.insert(
                                "diagnostics".into(),
                                serde_json::to_value(&elab.diagnostics)
                                    .unwrap_or(serde_json::Value::Null),
                            );
                            obj.insert(
                                "optPipeline".into(),
                                serde_json::to_value(&elab.opt_report)
                                    .unwrap_or(serde_json::Value::Null),
                            );
                            obj.insert(
                                "timescale".into(),
                                serde_json::to_value(&elab.timescale)
                                    .unwrap_or(serde_json::Value::Null),
                            );
                        }
                        LiveResponse::ok(
                            req,
                            backend,
                            ProvenanceBadge::SimulatedPhysicsModel,
                            "ieee1800-sv-rtl-compiler",
                            None,
                            payload,
                        )
                    }
                    Err(e) => LiveResponse::refused(
                        req,
                        backend,
                        e.to_string(),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                };
            }

            match ep_logic::compile_verilog_to_rtl_ir_with_opt(source, &opt_cfg) {
                Ok((_, report, opt_report)) => {
                    if let Some(expected_top) = &clean_top {
                        if report.module_name != *expected_top {
                            return LiveResponse::refused(
                                req,
                                backend,
                                format!(
                                    "rtlCompile topModule mismatch: expected '{expected_top}', compiled '{}'",
                                    report.module_name
                                ),
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    }
                    let mut payload =
                        serde_json::to_value(report).unwrap_or(serde_json::Value::Null);
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert(
                            "optPipeline".into(),
                            serde_json::to_value(&opt_report).unwrap_or(serde_json::Value::Null),
                        );
                    }
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "word-level-rtl-compiler",
                        None,
                        payload,
                    )
                }
                Err(legacy_err) => {
                    // Fallback to IEEE 1800 elaborator for multi-module or parameterized Verilog-2005
                    let mut proj = ep_logic::SvProject::single_file("top.v", source);
                    proj.top_module = clean_top;
                    proj.strict_synthesis = strict_synthesis.unwrap_or(true);
                    match ep_logic::elaborate_sv_project_with_opt(&proj, &opt_cfg) {
                        Ok(elab) => LiveResponse::ok(
                            req,
                            backend,
                            ProvenanceBadge::SimulatedPhysicsModel,
                            "ieee1800-sv-rtl-compiler",
                            None,
                            serde_json::to_value(&elab.compile_report)
                                .unwrap_or(serde_json::Value::Null),
                        ),
                        Err(_) => LiveResponse::refused(
                            req,
                            backend,
                            legacy_err.to_string(),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        ),
                    }
                }
            }
        }
        LivePayload::TechMap {
            preset,
            verilog,
            liberty,
            library_preset,
            objective,
            synthesize_and_verify,
        } => {
            let source = match verilog {
                Some(src) => src.as_str(),
                None => match ep_logic::techmap_preset_verilog(preset) {
                    Some(src) => src,
                    None => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            format!("unsupported techMap preset '{preset}'"),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                },
            };
            let parsed_lib = match liberty {
                Some(lib_src) => match ep_logic::parse_liberty(lib_src) {
                    Ok(l) => Some(l),
                    Err(e) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            e.to_string(),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                },
                None => match library_preset.as_deref() {
                    Some("gf180mcu") => Some(ep_logic::gf180mcu_fd_sc_mcu7t5v0_builtin_liberty()),
                    Some("sky130a") | None => None,
                    Some(other) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            format!("unsupported techMap library_preset '{other}'"),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                },
            };
            if *synthesize_and_verify {
                match ep_logic::synthesize_and_techmap_verilog(
                    source,
                    parsed_lib.as_ref(),
                    *objective,
                ) {
                    Ok(res) => LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "aig-mig-synth-techmapper-cec",
                        None,
                        serde_json::to_value(res).unwrap_or(serde_json::Value::Null),
                    ),
                    Err(reason) => LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                }
            } else {
                match ep_logic::techmap_verilog(source, parsed_lib.as_ref(), *objective) {
                    Ok(mapped) => {
                        let summary = ep_logic::TechMapSummary::from(&mapped);
                        LiveResponse::ok(
                            req,
                            backend,
                            ProvenanceBadge::SimulatedPhysicsModel,
                            "aig-liberty-techmapper",
                            None,
                            serde_json::to_value(summary).unwrap_or(serde_json::Value::Null),
                        )
                    }
                    Err(reason) => LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                }
            }
        }
        LivePayload::MultiRadixSynth {
            preset,
            request,
            style,
            strategy,
            corners,
            verify_mna,
        } => live_logic_wave5::dispatch_multiradix_synth(
            req,
            backend,
            preset.as_deref(),
            request.as_ref(),
            *style,
            *strategy,
            corners.as_deref(),
            *verify_mna,
        ),
        LivePayload::CompiledSim {
            preset,
            mode,
            netlist,
            sdf_source,
            sdf_corner,
            stimulus,
            assertions,
            max_time_ps,
        } => live_logic_wave5::dispatch_compiled_sim(
            req,
            backend,
            preset.as_deref(),
            mode.as_deref(),
            netlist.as_ref(),
            sdf_source.as_deref(),
            *sdf_corner,
            stimulus,
            assertions,
            *max_time_ps,
        ),
        LivePayload::McmmSta {
            verilog,
            netlist,
            liberty_source,
            spef_source,
            sdc_source,
            clock_tree,
            corners,
            mode_name,
        } => live_logic_wave5::dispatch_mcmm_sta(
            req,
            backend,
            verilog.as_deref(),
            netlist.as_deref(),
            liberty_source.as_deref(),
            spef_source.as_deref(),
            sdc_source.as_deref(),
            clock_tree.as_ref(),
            corners.as_deref(),
            mode_name.as_deref(),
        ),
        LivePayload::FormalVerify {
            mode,
            spec_verilog,
            impl_verilog,
            btor2_source,
            smt2_source,
            max_k,
            max_conflicts,
            record_drat,
        } => live_logic_wave5::dispatch_formal_verify(
            req,
            backend,
            mode,
            spec_verilog.as_deref(),
            impl_verilog.as_deref(),
            btor2_source.as_deref(),
            smt2_source.as_deref(),
            *max_k,
            *max_conflicts,
            *record_drat,
        ),
        LivePayload::AsicSignoff {
            preset,
            verilog,
            clock_period_ns,
            antenna_extra_route_um,
            auto_repair_antenna,
        } => {
            let source = match verilog {
                Some(src) => src.as_str(),
                None => match ep_logic::asic_signoff_preset_verilog(preset) {
                    Some(src) => src,
                    None => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            format!("unsupported asicSignoff preset '{preset}'"),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                },
            };
            let mut cfg = ep_logic::AsicSignoffConfig::default();
            if let Some(cp) = clock_period_ns {
                if !cp.is_finite() || *cp <= 0.0 {
                    return LiveResponse::refused(
                        req,
                        backend,
                        "clock_period_ns must be finite and > 0".into(),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
                cfg.clock_period_ns = *cp;
            }
            cfg.antenna_extra_route_um = antenna_extra_route_um.max(0.0);
            cfg.auto_repair_antenna = *auto_repair_antenna;

            match ep_logic::run_asic_signoff_pipeline(
                source,
                None,
                ep_logic::MapObjective::MinDelay,
                &cfg,
            ) {
                Ok((_, report)) => {
                    let summary = ep_logic::AsicSignoffIpcSummary::from(&report);
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "sky130a-asic-signoff",
                        None,
                        serde_json::to_value(summary).unwrap_or(serde_json::Value::Null),
                    )
                }
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::RvfiCompliance { suite } => {
            match ep_chip::run_rv32im_compliance_suite(Some(suite.as_str())) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "rvfi-pmp-lockstep",
                    None,
                    serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::AccelPipeline { preset, tpu, gpu } => {
            let res = if let Some(custom_tpu) = tpu {
                live_v3_arbitrary::handle_custom_tpu(custom_tpu)
            } else if let Some(custom_gpu) = gpu {
                live_v3_arbitrary::handle_custom_simt_gpu(custom_gpu)
            } else {
                ep_chip::run_accel_pipeline_preset(preset.as_str())
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "decoupled-tpu-simt-gpu",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::BusFabricDebug {
            preset,
            fabric_spec,
            gdb_session,
        } => {
            if let Some(spec) = fabric_spec {
                match live_v3_arbitrary::handle_custom_fabric(spec) {
                    Ok(val) => LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "synthesizable-bus-fabric",
                        None,
                        val,
                    ),
                    Err(reason) => LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                }
            } else if let Some(gdb) = gdb_session {
                match live_v3_arbitrary::handle_custom_gdb_session(gdb) {
                    Ok(val) => LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "gdb-rsp-logic-capture",
                        None,
                        val,
                    ),
                    Err(reason) => LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                }
            } else {
                match preset.as_str() {
                    "soc_fabric_rtl" | "cdc_violation_audit" => {
                        let cdc_safe = preset == "soc_fabric_rtl";
                        let spec = ep_chip::default_soc_fabric_spec(cdc_safe);
                        match ep_chip::generate_fabric_rtl(&spec) {
                            Ok(art) => LiveResponse::ok(
                                req,
                                backend,
                                ProvenanceBadge::SimulatedPhysicsModel,
                                "synthesizable-bus-fabric",
                                None,
                                serde_json::to_value(art).unwrap_or(serde_json::Value::Null),
                            ),
                            Err(reason) => LiveResponse::refused(
                                req,
                                backend,
                                reason,
                                ProvenanceBadge::SimulatedPhysicsModel,
                            ),
                        }
                    }
                    "gdb_rsp_session" => match ep_chip::run_gdb_rsp_demo_session() {
                        Ok(summary) => LiveResponse::ok(
                            req,
                            backend,
                            ProvenanceBadge::SimulatedPhysicsModel,
                            "gdb-rsp-logic-capture",
                            None,
                            serde_json::to_value(summary).unwrap_or(serde_json::Value::Null),
                        ),
                        Err(reason) => LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        ),
                    },
                    other => LiveResponse::refused(
                        req,
                        backend,
                        format!("unsupported busFabricDebug preset '{other}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                }
            }
        }
        LivePayload::PnsRoute {
            preset,
            custom_route,
        } => {
            let res = if let Some(custom) = custom_route {
                live_v3_arbitrary::handle_custom_pns_route(custom)
            } else {
                ep_pcb::run_pns_router_preset(preset.as_str())
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "pns-router-diffpair-phase",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::PcbAutoroutePns {
            preset,
            board_width_mm,
            board_height_mm,
            nets,
            keepouts,
        } => {
            let outcome = if let Some(custom_nets) = nets {
                let mut board = ep_pcb::PcbBoard {
                    name: "ipc_autoroute_4l".into(),
                    width_mm: board_width_mm.unwrap_or(60.0),
                    height_mm: board_height_mm.unwrap_or(40.0),
                    stackup: ep_pcb::PcbStackup::fr4_4layer_1oz(),
                    segments: Vec::new(),
                    vias: Vec::new(),
                };
                if let Some(kos) = keepouts {
                    for ko in kos {
                        let bx0 = ep_pcb::nm_to_mm(ko.bbox_nm.min_x);
                        let by0 = ep_pcb::nm_to_mm(ko.bbox_nm.min_y);
                        let bx1 = ep_pcb::nm_to_mm(ko.bbox_nm.max_x);
                        let by1 = ep_pcb::nm_to_mm(ko.bbox_nm.max_y);
                        let cx = 0.5 * (bx0 + bx1);
                        let cy = 0.5 * (by0 + by1);
                        let hw = (bx1 - bx0).abs().max(0.4);
                        let hh = (by1 - by0).abs().max(0.4);
                        let layer = ko.layer.unwrap_or(ep_pcb::CopperLayer::FCu);
                        board.segments.push(ep_pcb::TraceSegment {
                            id: format!("ko_wall_{}", ko.id),
                            net: "__KEEPOUT__".into(),
                            layer,
                            x1_mm: cx - 0.5 * hw,
                            y1_mm: cy,
                            x2_mm: cx + 0.5 * hw,
                            y2_mm: cy,
                            width_mm: hh,
                            is_power_net: false,
                            max_voltage_v: 0.0,
                        });
                    }
                }
                ep_pcb::route_multinet_pathfinder(
                    &mut board,
                    custom_nets,
                    &ep_pcb::MultiNetPathfinderConfig::default(),
                )
                .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
                .map_err(|e| e.to_string())
            } else {
                match preset.as_deref().unwrap_or("mcu_ddr_spi_4layer") {
                    "mcu_ddr_spi_4layer" => ep_pcb::run_mcu_ddr_spi_4layer_benchmark()
                        .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null)),
                    other => Err(format!("unsupported pcbAutoroutePns preset '{other}'")),
                }
            };
            match outcome {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "pns-pathfinder-nm-autorouter",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::PcbDrcDfmSignoff {
            preset,
            board,
            rules,
        } => {
            let spec = if let Some(b) = board {
                Ok(b.as_ref().clone())
            } else {
                match preset.as_deref().unwrap_or("adversarial_dfm") {
                    "adversarial_dfm" => Ok(ep_pcb::build_adversarial_dfm_board()),
                    "benchmark_5000_8l" => Ok(ep_pcb::build_5000_seg_8layer_benchmark_board()),
                    other => Err(format!("unsupported pcbDrcDfmSignoff preset '{other}'")),
                }
            };
            let cfg = rules.as_deref().cloned().unwrap_or_default();
            let outcome = spec.and_then(|b| {
                ep_pcb::run_signoff_drc_dfm(&b, &cfg)
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            });
            match outcome {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "pcb-drc-dfm-ipc2152-signoff",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::SiEyeIbisAnalyze {
            preset,
            bit_rate_gbps,
            aggressor_count,
            mismatch_ohm,
        } => {
            let outcome = (|| -> Result<serde_json::Value, String> {
                let p = preset.as_deref().unwrap_or("coupled_channel_eye");
                if p != "coupled_channel_eye" {
                    return Err(format!("unsupported siEyeIbisAnalyze preset '{p}'"));
                }
                let br = bit_rate_gbps.unwrap_or(5.0);
                let k = aggressor_count.unwrap_or(2);
                let z_mid = mismatch_ohm.unwrap_or(65.0);
                if !br.is_finite() || br <= 0.0 || !z_mid.is_finite() || z_mid <= 1.0 {
                    return Err("bitRateGbps and mismatchOhm must be finite and positive".into());
                }
                let segs = vec![
                    ep_pcb::CoupledLineSegment::single_ended(0.04, 50.0, 3.6, 4.0, 1.5e-4),
                    ep_pcb::CoupledLineSegment::single_ended(0.03, z_mid, 3.6, 4.0, 1.5e-4),
                    ep_pcb::CoupledLineSegment::single_ended(0.04, 50.0, 3.6, 4.0, 1.5e-4),
                ];
                let eye = ep_pcb::simulate_prbs_eye_and_bathtub(
                    &segs,
                    50.0,
                    1.0,
                    br,
                    k,
                    0.02,
                    0.015,
                    ep_pcb::PrbsKind::Prbs15,
                )?;
                let ibis = ep_packager::IbisBufferModel::cmos_reference(
                    "LIVE_IO_50R",
                    1.8,
                    30.0,
                    1.5e-12,
                    120e-12,
                    ep_packager::PackageFootprint::Qfn32.typical_parasitics(),
                )?;
                let kf = ibis.solve_ku_kd_from_vt(true)?;
                Ok(serde_json::json!({
                    "eye": eye,
                    "ibisModel": ibis.model_name,
                    "ibisKFactorSamples": kf.len(),
                }))
            })();
            match outcome {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "si-telegrapher-tdr-eye-ibis",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::PcbPdnOptimize {
            config,
            initial_decaps,
            catalog,
        } => {
            let cfg = config.as_deref().cloned().unwrap_or(ep_pcb::PdnAcConfig {
                vdd_v: 1.0,
                ripple_frac: 0.05,
                i_transient_a: 0.5,
                vrm_r_ohm: 0.015,
                vrm_l_h: 5.0e-9,
                plane_cap_f: 2.0e-9,
                plane_spread_l_h: 0.15e-9,
                plane_tan_delta: 0.02,
                f_min_hz: 1.0e3,
                f_max_hz: 200.0e6,
                n_points: 180,
            });
            let init = initial_decaps.clone().unwrap_or_else(|| {
                vec![
                    ep_pcb::PdnDecapCandidate {
                        part_id: "C_BULK_10u".into(),
                        capacitance_f: 10e-6,
                        esr_ohm: 0.008,
                        esl_h: 1.0e-9,
                        l_mount_h: 0.5e-9,
                        unit_cost: 0.08,
                    },
                    ep_pcb::PdnDecapCandidate {
                        part_id: "C_HF_10n".into(),
                        capacitance_f: 10e-9,
                        esr_ohm: 0.005,
                        esl_h: 0.4e-9,
                        l_mount_h: 0.3e-9,
                        unit_cost: 0.02,
                    },
                ]
            });
            let cat = catalog.clone().unwrap_or_else(|| {
                vec![
                    ep_pcb::PdnDecapCandidate {
                        part_id: "C_1u_DAMP".into(),
                        capacitance_f: 1e-6,
                        esr_ohm: 0.06,
                        esl_h: 0.6e-9,
                        l_mount_h: 0.3e-9,
                        unit_cost: 0.04,
                    },
                    ep_pcb::PdnDecapCandidate {
                        part_id: "C_100n_DAMP".into(),
                        capacitance_f: 100e-9,
                        esr_ohm: 0.06,
                        esl_h: 0.5e-9,
                        l_mount_h: 0.3e-9,
                        unit_cost: 0.02,
                    },
                    ep_pcb::PdnDecapCandidate {
                        part_id: "C_22n_DAMP".into(),
                        capacitance_f: 22e-9,
                        esr_ohm: 0.08,
                        esl_h: 0.4e-9,
                        l_mount_h: 0.2e-9,
                        unit_cost: 0.02,
                    },
                ]
            });
            match ep_pcb::optimize_pdn_decaps(&cfg, &init, &cat, 16)
                .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "pcb-pdn-fvm-ac-optimizer",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::PackageInterposerCoDesign {
            style,
            signal_to_gnd_ratio,
            has_exposed_thermal_pad,
            si_conductivity_s_per_m,
            freq_hz,
            ssn_config,
        } => {
            let style_s = style.as_deref().unwrap_or("bga");
            let sig_gnd = signal_to_gnd_ratio.unwrap_or(2).max(1);
            let spec_res = match style_s {
                "qfn" => Ok(ep_packager::PackageGeometrySpec::qfn_sample(
                    has_exposed_thermal_pad.unwrap_or(true),
                )),
                "bga" => Ok(ep_packager::PackageGeometrySpec::bga_sample(
                    4, 4, sig_gnd, 1, 0.5,
                )),
                "wlcsp" => Ok(ep_packager::PackageGeometrySpec::wlcsp_sample()),
                "flip_chip_c4" => Ok(ep_packager::PackageGeometrySpec::flip_chip_c4_sample()),
                "interposer_2p5d" => Ok(ep_packager::PackageGeometrySpec::interposer_2p5d_sample(
                    si_conductivity_s_per_m.unwrap_or(10.0),
                )),
                other => Err(format!(
                    "unsupported package style '{other}'; expected qfn|bga|wlcsp|flip_chip_c4|interposer_2p5d"
                )),
            };
            let result = spec_res.and_then(|spec| {
                let rlgc = ep_packager::extract_package_rlgc(&spec)?;
                let interposer = if let Some(ip) = &spec.interposer {
                    Some(ep_packager::extract_interposer_tsv_rdl(
                        ip,
                        freq_hz.unwrap_or(5.0e9),
                    )?)
                } else {
                    None
                };
                let ssn = if let Some(cfg) = ssn_config.as_deref() {
                    Some(ep_packager::simulate_die_package_pcb_ssn(&rlgc, cfg)?)
                } else {
                    let default_ssn = ep_packager::SsnScenarioConfig {
                        switching_drivers: rlgc.signal_indices.len().clamp(1, 8),
                        v_dd_v: 1.8,
                        v_il_threshold_v: 0.63,
                        edge_ps: 250.0,
                        r_driver_ohm: 18.0,
                        c_load_per_pin_f: 15e-12,
                        pcb_trace_l_h: 2.5e-9,
                        pcb_trace_r_ohm: 0.15,
                        pcb_trace_c_f: 1.8e-12,
                    };
                    Some(ep_packager::simulate_die_package_pcb_ssn(
                        &rlgc,
                        &default_ssn,
                    )?)
                };
                Ok(serde_json::json!({
                    "rlgc": rlgc,
                    "interposer": interposer,
                    "ssn": ssn,
                }))
            });
            match result {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "packager-neumann-maxwell-ssn",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::PcbFabPackageExport {
            layer_count,
            inject_short,
            allow_unverified_draft,
            step_ap242,
        } => {
            let n_layers = layer_count.unwrap_or(4);
            let mut assembly = {
                let (_, _, asm) = ep_pcb::build_reference_eda_artifacts();
                asm
            };
            assembly.board.stackup.layer_count = n_layers.clamp(2, 16) as u8;
            if inject_short.unwrap_or(false) {
                assembly.board.segments.push(ep_pcb::TraceSegment {
                    id: "short_injected".into(),
                    net: "SHORT_FAULT".into(),
                    layer: ep_pcb::CopperLayer::FCu,
                    x1_mm: 5.0,
                    y1_mm: 16.0,
                    x2_mm: 20.0,
                    y2_mm: 16.0,
                    width_mm: 0.25,
                    is_power_net: false,
                    max_voltage_v: 3.3,
                });
            }
            let req_pkg = ep_pcb::FabPackageRequest {
                assembly,
                rules: ep_pcb::DrcRules::default(),
                layer_names: ep_pcb::default_copper_layer_names(n_layers),
                cutouts: vec![ep_pcb::BoardCutoutRect {
                    id: "SLOT_MECH".into(),
                    x0_mm: 28.0,
                    y0_mm: 4.0,
                    x1_mm: 32.0,
                    y1_mm: 6.0,
                }],
                npth_holes: vec![ep_pcb::NpthHole {
                    id: "MTG1".into(),
                    x_mm: 3.5,
                    y_mm: 3.5,
                    diameter_mm: 3.2,
                }],
                slots: vec![ep_pcb::BoardSlot {
                    id: "USBC_TAB".into(),
                    x1_mm: 30.0,
                    y1_mm: 11.0,
                    x2_mm: 30.0,
                    y2_mm: 13.0,
                    width_mm: 0.8,
                    plated: true,
                }],
                component_heights_mm: std::collections::BTreeMap::from([
                    ("R1".into(), 0.55),
                    ("R2".into(), 0.55),
                ]),
                allow_unverified_draft: allow_unverified_draft.unwrap_or(false),
                step_ap242: step_ap242.unwrap_or(true),
            };
            match ep_pcb::export_production_fab_package(&req_pkg) {
                Ok(pkg) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "pcb-open-fab-package-exporter",
                    None,
                    serde_json::json!({
                        "boardName": pkg.board_name,
                        "layerCount": pkg.layer_count,
                        "draftStatus": pkg.draft_status,
                        "blockingDrcViolations": pkg.blocking_drc_violations,
                        "zipBytesLen": pkg.zip_bytes.len(),
                        "zipCrcOk": pkg.zip_crc_ok,
                        "fileCount": pkg.sha256_by_file.len(),
                        "manifestSha256": pkg.manifest_sha256_txt,
                    }),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::ClosedLoopPowerCosim { config } => {
            let req_cfg =
                config
                    .as_deref()
                    .cloned()
                    .unwrap_or(live_mcu_cosim::ClosedLoopPowerCosimRequest {
                        v_in_v: 12.0,
                        v_target_v: 3.30,
                        r_load_initial_ohm: 3.30,
                        pre_step_cycles: 240,
                        post_step_cycles: 240,
                        inject_short: false,
                    });
            match live_mcu_cosim::run_closed_loop_buck_firmware_cosim(&req_cfg)
                .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "mixed-avr-buck-thermal-cosim",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumHamiltonianSpectrum {
            modality,
            ec_ghz,
            ej_ghz,
            el_ghz,
            phi_ext_rad,
            n_g,
            cutoff,
        } => {
            let res: Result<serde_json::Value, String> = match modality.as_str() {
                "transmon" => {
                    let ec = ec_ghz.unwrap_or(0.25);
                    let ej = ej_ghz.unwrap_or(12.5);
                    let ng = n_g.unwrap_or(0.0);
                    let nc = cutoff.unwrap_or(25);
                    ep_quantum::transmon_charge_hamiltonian(ec, ej, ng, nc).and_then(|h| {
                        let herm_err = h.hermiticity_error();
                        let (evals, _) = h.eigh()?;
                        let f01 = evals[1] - evals[0];
                        let f12 = evals[2] - evals[1];
                        Ok(serde_json::json!({
                            "modality": "transmon",
                            "dim": h.dim,
                            "hermiticityError": herm_err,
                            "eigenvaluesGhz": &evals[..evals.len().min(6)],
                            "f01Ghz": f01,
                            "anharmonicityGhz": f12 - f01,
                        }))
                    })
                }
                "fluxonium" => {
                    let ec = ec_ghz.unwrap_or(1.0);
                    let el = el_ghz.unwrap_or(0.5);
                    let ej = ej_ghz.unwrap_or(4.0);
                    let phi_ext = phi_ext_rad.unwrap_or(std::f64::consts::PI);
                    let n_ho = cutoff.unwrap_or(32);
                    ep_quantum::fluxonium_ho_hamiltonian(ec, el, ej, phi_ext, n_ho).and_then(|h| {
                        let herm_err = h.hermiticity_error();
                        let (evals, _) = h.eigh()?;
                        Ok(serde_json::json!({
                            "modality": "fluxonium",
                            "dim": h.dim,
                            "hermiticityError": herm_err,
                            "eigenvaluesGhz": &evals[..evals.len().min(6)],
                            "f01Ghz": evals[1] - evals[0],
                        }))
                    })
                }
                "rydberg" => ep_quantum::rydberg_array_csr_hamiltonian(
                    &[[0.0, 0.0], [3.0, 0.0], [6.0, 0.0], [9.0, 0.0]],
                    2.0,
                    0.0,
                    500.0,
                )
                .and_then(|h| {
                    let (evals, _) = h.lanczos_lowest_k(4, 16, 1e-10)?;
                    Ok(serde_json::json!({
                        "modality": "rydberg",
                        "dim": h.dim,
                        "hermiticityError": h.hermiticity_error(),
                        "eigenvaluesGhz": evals,
                    }))
                }),
                "spin_qubit" => ep_quantum::spin_qubit_exchange_zeeman_hamiltonian(
                    0.05,
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0],
                )
                .and_then(|h| {
                    let (evals, _) = h.eigh()?;
                    Ok(serde_json::json!({
                        "modality": "spin_qubit",
                        "dim": h.dim,
                        "hermiticityError": h.hermiticity_error(),
                        "eigenvaluesGhz": evals,
                        "singletTripletGapGhz": evals[1] - evals[0],
                    }))
                }),
                other => Err(format!(
                    "unsupported quantum modality '{other}'; expected transmon|fluxonium|rydberg|spin_qubit"
                )),
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-qobj-multi-modality-hamiltonian",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumOpenSystem {
            preset,
            g,
            kappa,
            gamma,
            probe,
            n_cav,
            omega_rabi,
        } => {
            let res: Result<serde_json::Value, String> = match preset.as_str() {
                "jaynes_cummings_rabi" => ep_quantum::jaynes_cummings_rabi_spectrum(
                    0.0,
                    g.unwrap_or(0.4),
                    kappa.unwrap_or(0.12),
                    gamma.unwrap_or(0.04),
                    probe.unwrap_or(0.005),
                    n_cav.unwrap_or(4),
                )
                .and_then(|rep| serde_json::to_value(rep).map_err(|e| e.to_string())),
                "mollow_triplet" => ep_quantum::mollow_triplet_spectrum(
                    omega_rabi.unwrap_or(30.0),
                    gamma.unwrap_or(1.0),
                )
                .and_then(|rep| serde_json::to_value(rep).map_err(|e| e.to_string())),
                other => Err(format!("unknown quantumOpenSystem preset '{other}'")),
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                    "quantum-open-system-qrt-spectrum",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                ),
            }
        }
        LivePayload::QuantumNonMarkovian { preset, eta } => {
            let res: Result<serde_json::Value, String> =
                match preset.as_str() {
                    "bosonic_heom" => {
                        let h = ep_quantum::pauli_x().scale(ep_quantum::QComplex::from_re(0.5));
                        let q = ep_quantum::pauli_z();
                        let rho0 = ep_quantum::QObj::from_ket_dm(
                            vec![2],
                            &[ep_quantum::QComplex::ONE, ep_quantum::QComplex::ZERO],
                        );
                        rho0.and_then(|r0| {
                            ep_quantum::heom_bosonic_evolve(
                                &h,
                                &q,
                                &r0,
                                &[0.0, 1.0, 2.0, 4.0],
                                &ep_quantum::BosonicHeomConfig {
                                    lambda: 0.2,
                                    gamma: 0.8,
                                    temp_k: 1.5,
                                    n_matsubara: 1,
                                    hierarchy_depth: 3,
                                    rtol: 1e-7,
                                    atol: 1e-9,
                                },
                            )
                        })
                        .map(|tr| {
                            let z_final = tr
                                .states
                                .last()
                                .unwrap()
                                .mul(&ep_quantum::pauli_z())
                                .unwrap()
                                .tr()
                                .re;
                            serde_json::json!({
                                "preset": "bosonic_heom",
                                "maxTraceErr": tr.max_trace_err,
                                "minEigenvalue": tr.min_eigenvalue,
                                "finalSz": z_final,
                            })
                        })
                    }
                    "floquet_markov" => {
                        let w_d = 1.5_f64;
                        let period = std::f64::consts::TAU / w_d;
                        let bath = ep_quantum::BathSpectralDensity::Ohmic {
                            alpha: 0.05,
                            omega_c: 10.0,
                            temp_k: 0.0,
                        };
                        ep_quantum::floquet_markov_evolve(
                            |t| {
                                ep_quantum::pauli_z()
                                    .scale(ep_quantum::QComplex::from_re(1.0))
                                    .add(&ep_quantum::pauli_x().scale(
                                        ep_quantum::QComplex::from_re(1.2 * (w_d * t).cos()),
                                    ))
                                    .unwrap()
                            },
                            &ep_quantum::pauli_x(),
                            &bath,
                            period,
                            &[1.0, 0.0],
                            &[0.0, 20.0],
                        )
                        .map(|fm| {
                            serde_json::json!({
                                "preset": "floquet_markov",
                                "quasienergies": fm.quasienergies,
                                "steadyStatePopulations": fm.steady_state_populations,
                                "nonzeroSidebandRates": fm.nonzero_sideband_rates,
                            })
                        })
                    }
                    "rouchon_sme" => {
                        let h = ep_quantum::pauli_x().scale(ep_quantum::QComplex::from_re(0.75));
                        let sm = ep_quantum::QObj::dense(
                            vec![2],
                            vec![
                                ep_quantum::QComplex::ZERO,
                                ep_quantum::QComplex::ONE,
                                ep_quantum::QComplex::ZERO,
                                ep_quantum::QComplex::ZERO,
                            ],
                        );
                        let rho0 = ep_quantum::QObj::from_ket_dm(
                            vec![2],
                            &[ep_quantum::QComplex::ONE, ep_quantum::QComplex::ZERO],
                        );
                        sm.and_then(|lop| {
                            rho0.and_then(|r0| {
                                ep_quantum::simulate_rouchon_sme(
                                    &h,
                                    &lop,
                                    eta.unwrap_or(0.7),
                                    &r0,
                                    1.0,
                                    40,
                                    60,
                                    ep_quantum::MeasurementKind::Homodyne,
                                    2_026_068,
                                )
                            })
                        })
                        .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string()))
                    }
                    "one_over_f_echo" => ep_quantum::simulate_1f_ramsey_and_hahn_echo(
                        24,
                        1e-3,
                        0.5,
                        0.35,
                        &[],
                        4.0,
                        32,
                        200,
                        4242,
                    )
                    .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
                    other => Err(format!("unknown quantumNonMarkovian preset '{other}'")),
                };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                    "quantum-non-markovian-bath-sme",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                ),
            }
        }
        LivePayload::QpuEmQuantize { preset, lj_nh } => {
            let res: Result<serde_json::Value, String> = match preset.as_str() {
                "coupled_transmon_resonator" => {
                    let lj = lj_nh.unwrap_or(12.0);
                    let cap_matrix = vec![vec![79.5, -4.5], vec![-4.5, 164.5]];
                    ep_quantum::run_epr_quantization(&ep_quantum::EprNetworkSpec {
                        node_cap_matrix_ff: cap_matrix.clone(),
                        linear_inductors: vec![(1, None, 3.2)],
                        junctions: vec![ep_quantum::EprJunctionSpec {
                            id: "JJ_Q0".into(),
                            l_j_nh: lj,
                            node_a: 0,
                            node_b: None,
                        }],
                        dielectric_tan_delta: vec![(0.92, 1e-5)],
                        conductor_loss_q_c: 2e6,
                    })
                    .and_then(|epr| {
                        ep_quantum::run_lom_quantization(&cap_matrix, lj, 3.2, 8, 4).and_then(
                            |lom| {
                                ep_quantum::analyze_purcell_and_box_modes(
                                    lom.dressed_freq_q_ghz,
                                    lom.dressed_freq_r_ghz,
                                    lom.coupling_g_mhz,
                                    2.0,
                                    200.0,
                                    [0.014, 0.012, 0.006],
                                    1.0,
                                    (5.0, 7.0),
                                )
                                .map(|purcell| {
                                    serde_json::json!({
                                        "preset": "coupled_transmon_resonator",
                                        "eprFreqsGhz": epr.mode_freqs_ghz,
                                        "eprMaxSumRuleErr": epr.max_sum_rule_err,
                                        "eprChiMhz": epr.dispersive_chi_mhz,
                                        "eprLossT1Us": epr.loss_t1_us,
                                        "capMatrixSpd": lom.cap_matrix_spd,
                                        "lomFreqQGhz": lom.dressed_freq_q_ghz,
                                        "lomFreqRGhz": lom.dressed_freq_r_ghz,
                                        "lomCouplingGMhz": lom.coupling_g_mhz,
                                        "lomChiMhz": lom.dispersive_chi_mhz,
                                        "purcellSuppressionFactor": purcell.purcell_suppression_factor,
                                        "boxModeCollision": purcell.box_mode_collision,
                                        "lowestFemModeGhz": purcell.lowest_fem_mode_ghz,
                                    })
                                })
                            },
                        )
                    })
                }
                other => Err(format!("unknown qpuEmQuantize preset '{other}'")),
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "qpu-epr-lom-3d-em-quantization",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumOptimalControl { preset, u_max } => {
            let filter = [0.65, 0.25, 0.10];
            let alpha = -std::f64::consts::TAU * 0.300;
            let res: Result<ep_quantum::OptimalPulseReport, String> = match preset.as_str() {
                "transmon_xpi2_grape" => ep_quantum::synthesize_3level_transmon_x_pi2_grape(
                    alpha,
                    20.0,
                    32,
                    u_max.unwrap_or(0.25),
                    &filter,
                    false,
                ),
                "transmon_xpi2_crab" => ep_quantum::synthesize_3level_transmon_x_pi2_crab(
                    alpha,
                    20.0,
                    32,
                    u_max.unwrap_or(0.25),
                    &filter,
                    4,
                    2026,
                ),
                "coupled_cz" => ep_quantum::synthesize_6level_coupled_cz_or_iswap(
                    ep_quantum::TwoQubitTargetKind::Cz,
                    0.004,
                    40.0,
                    36,
                ),
                "coupled_iswap" => ep_quantum::synthesize_6level_coupled_cz_or_iswap(
                    ep_quantum::TwoQubitTargetKind::Iswap,
                    0.004,
                    40.0,
                    36,
                ),
                other => Err(format!("unknown quantumOptimalControl preset '{other}'")),
            };
            match res.and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())) {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-optimal-control-grape-crab",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumRfReadoutDsp {
            mode,
            pa_n_add_photons,
            phase_sensitive,
            freq_hz,
        } => {
            let res: Result<serde_json::Value, String> = match mode.as_str() {
                "full_preset" | "eight_tone_pfb" => ep_quantum::build_rf_readout_dsp_preset()
                    .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
                "amp_cascade" => ep_quantum::evaluate_amp_cascade(&ep_quantum::AmpCascadeConfig {
                    freq_hz: freq_hz.unwrap_or(6.5e9),
                    phase_sensitive: phase_sensitive.unwrap_or(false),
                    pa_gain_db: 20.0,
                    pa_n_add_photons: pa_n_add_photons.unwrap_or(0.5),
                    hemt_gain_db: 35.0,
                    hemt_noise_temp_k: 2.2,
                    rt_lna_noise_temp_k: 120.0,
                    ambient_mxc_temp_k: 0.015,
                })
                .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
                other => Err(format!("unknown quantumRfReadoutDsp mode '{other}'")),
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-rf-control-pfb-dsp",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumCharacterization { mode, csv_log } => {
            let res: Result<serde_json::Value, String> = match mode.as_str() {
                "full_preset" => ep_quantum::simulate_characterization_preset()
                    .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
                "fit_t1_csv" => csv_log
                    .as_deref()
                    .ok_or_else(|| "fit_t1_csv requires csvLog".to_string())
                    .and_then(ep_quantum::parse_xy_shot_log)
                    .and_then(|(x, y)| ep_quantum::fit_t1_decay(&x, &y))
                    .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
                other => Err(format!("unknown quantumCharacterization mode '{other}'")),
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-characterization-rb-xeb-gst",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumPtmExtract {
            mode,
            gamma_1,
            gamma_phi,
            gamma_leak,
            duration,
        } => {
            let res: Result<serde_json::Value, String> = match mode.as_str() {
                "full_preset" => ep_quantum::extract_ptm_preset()
                    .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
                "lindblad_d3" => ep_quantum::extract_lindblad_channel_ptm(
                    3,
                    0.0,
                    gamma_1.unwrap_or(0.08),
                    gamma_phi.unwrap_or(0.05),
                    gamma_leak.unwrap_or(0.01),
                    duration.unwrap_or(0.4),
                )
                .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
                "leakage_hook_qec" => ep_quantum::extract_lindblad_channel_ptm(
                    3,
                    0.0,
                    gamma_1.unwrap_or(0.002),
                    gamma_phi.unwrap_or(0.002),
                    gamma_leak.unwrap_or(0.060),
                    duration.unwrap_or(1.0),
                )
                .and_then(|ptm| ep_quantum::compile_to_qec_gate_noise(&ptm, 0.0, 0.002, 0.002))
                .and_then(|cn| ep_quantum::evaluate_leakage_hook_qec(&cn, 5, 6, 2000, 7301))
                .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string())),
                other => Err(format!("unknown quantumPtmExtract mode '{other}'")),
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-ptm-choi-leakage-extractor",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QpuYieldSignoff {
            sigma_rn,
            n_trials,
            seed,
            p_th,
            force_quench,
        } => {
            let mut cfg =
                ep_quantum::QpuYieldConfig::standard_9q_surface_patch(*sigma_rn, *n_trials, *seed);
            if let Some(pth) = p_th {
                cfg.p_th = *pth;
            }
            if force_quench.unwrap_or(false) {
                cfg.cryo_stack.input_power_dbm = 20.0;
                cfg.cryo_stack.n_drive_lines = 40;
            }
            match ep_quantum::run_qpu_yield_signoff(&cfg)
                .and_then(|r| serde_json::to_value(r).map_err(|e| e.to_string()))
            {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "qpu-electro-thermal-em-yield-signoff",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumCircuitIr {
            mode,
            qasm,
            bindings,
        } => {
            let res: Result<serde_json::Value, String> = (|| {
                let ir = ep_quantum::circuit_ir::parse_qasm_ir(qasm).map_err(|e| e.to_string())?;
                match mode.as_str() {
                    "roundtrip" => {
                        let printed = ep_quantum::circuit_ir::print_qasm_ir(&ir)
                            .map_err(|e| e.to_string())?;
                        let reparsed = ep_quantum::circuit_ir::parse_qasm_ir(&printed)
                            .map_err(|e| e.to_string())?;
                        let block_dag = ir.to_block_dag();
                        Ok(serde_json::json!({
                            "version": ir.version.as_str(),
                            "totalQubits": ir.total_qubits(),
                            "statementCount": ir.body.len(),
                            "gateDefCount": ir.gate_defs.len(),
                            "defcalCount": ir.defcal_blocks.len(),
                            "blockDagNodes": block_dag.nodes.len(),
                            "roundTripExact": ir == reparsed,
                            "canonicalQasm": printed,
                        }))
                    }
                    "gradient" => {
                        let b = bindings.clone().unwrap_or_default();
                        let obs = ep_quantum::circuit_ir::PauliObservable {
                            terms: vec![(1.0, vec![(0, ep_quantum::circuit_ir::PauliAxis::Z)])],
                        };
                        let ps = ir.parameter_shift_gradient(&b, &obs)?;
                        let adj = ir.adjoint_gradient(&b, &obs)?;
                        let mut max_diff = 0.0_f64;
                        for (k, v_ps) in &ps {
                            let v_adj = adj.get(k).copied().unwrap_or(0.0);
                            max_diff = max_diff.max((v_ps - v_adj).abs());
                        }
                        Ok(serde_json::json!({
                            "parameterShift": ps,
                            "adjoint": adj,
                            "maxGradDiff": max_diff,
                        }))
                    }
                    other => Err(format!("unknown quantumCircuitIr mode '{other}'")),
                }
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-circuit-ir-qasm3-openpulse",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumTranspileSynth {
            mode,
            trials,
            seed,
            theta,
            epsilon,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "route_heavy_hex_20q" => {
                    let target = ep_quantum::HardwareTarget::heavy_hex(20);
                    let mut rng = ep_quantum::SplitMix64::new(*seed);
                    let mut dag = ep_quantum::DagCircuit::new(20);
                    for _ in 0..6 {
                        for q in 0..20 {
                            let a = (rng.next_f64() - 0.5) * std::f64::consts::TAU;
                            dag.add_op(ep_quantum::DagGateOp::Ry { theta: a }, vec![q])?;
                        }
                        for _ in 0..10 {
                            let a = (rng.next_u64() as usize) % 20;
                            let mut b = (rng.next_u64() as usize) % 20;
                            if b == a {
                                b = (a + 1) % 20;
                            }
                            dag.add_op(ep_quantum::DagGateOp::Cx, vec![a, b])?;
                        }
                    }
                    let cx_eq = |d: &ep_quantum::DagCircuit| -> usize {
                        d.nodes
                            .iter()
                            .map(|n| match n.op {
                                ep_quantum::DagGateOp::Swap => 3,
                                ep_quantum::DagGateOp::Cx
                                | ep_quantum::DagGateOp::Cz
                                | ep_quantum::DagGateOp::Unitary2Q { .. } => 1,
                                _ => 0,
                            })
                            .sum()
                    };
                    let naive = ep_quantum::naive_trivial_route(&dag, &target)?;
                    let opt =
                        ep_quantum::sabre_multitrial_noise_aware(&dag, &target, *trials, *seed)?;
                    let clean = ep_quantum::pass_consolidate_2q_blocks(
                        &ep_quantum::pass_commute_and_cancel(&opt.routed_dag)?,
                    )?;
                    let legal = clean
                        .nodes
                        .iter()
                        .filter(|n| n.op.is_2q() && n.qubits.len() == 2)
                        .all(|n| target.is_adjacent(n.qubits[0], n.qubits[1]));
                    let n2q = cx_eq(&naive.routed_dag);
                    let o2q = cx_eq(&clean);
                    let pct = 100.0 * ((n2q as f64) - (o2q as f64)) / (n2q.max(1) as f64);
                    Ok(serde_json::json!({
                        "naive2q": n2q,
                        "optimized2q": o2q,
                        "reductionPct": pct,
                        "all2qLegal": legal,
                        "swapsInserted": opt.swaps_inserted,
                    }))
                }
                "ross_selinger" => {
                    let th = theta.unwrap_or(0.73);
                    let eps = epsilon.unwrap_or(1e-3);
                    let rs = ep_quantum::ross_selinger_rz(th, eps)?;
                    serde_json::to_value(rs).map_err(|e| e.to_string())
                }
                other => Err(format!("unknown quantumTranspileSynth mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-layout-routing-unitary-synth",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumStatevectorHybrid {
            mode,
            num_qubits,
            depth,
            max_fusion_qubits,
            seed,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "fused_porter_thomas" => {
                    let ctrl = ep_core::admission::AdmissionController::for_profile(
                        ep_core::admission::ExecutionProfile::NativeDesktop,
                    )?;
                    let dag = ep_quantum::build_deep_random_circuit(*num_qubits, *depth, *seed)?;
                    let mut sv =
                        ep_quantum::WideSoaStatevector::new_admitted(&ctrl, *num_qubits, None)?;
                    let stats = sv.apply_dag_fused(&dag, *max_fusion_qubits)?;
                    let norm_drift = (sv.norm_squared() - 1.0).abs();
                    let probs = sv.probabilities();
                    let pt = ep_quantum::analyze_porter_thomas(&probs)?;
                    Ok(serde_json::json!({
                        "numQubits": *num_qubits,
                        "fusion": stats,
                        "normDrift": norm_drift,
                        "porterThomas": pt,
                        "backend": sv.backend,
                    }))
                }
                "hybrid_feynman_32q" => {
                    let ctrl = ep_core::admission::AdmissionController::for_profile(
                        ep_core::admission::ExecutionProfile::NativeDesktop,
                    )?;
                    let mut dag32 = ep_quantum::DagCircuit::new(32);
                    dag32.add_op(ep_quantum::DagGateOp::H, vec![0])?;
                    for q in 0..15 {
                        dag32.add_op(ep_quantum::DagGateOp::Cx, vec![q, q + 1])?;
                    }
                    dag32.add_op(ep_quantum::DagGateOp::H, vec![16])?;
                    for q in 16..31 {
                        dag32.add_op(ep_quantum::DagGateOp::Cx, vec![q, q + 1])?;
                    }
                    dag32.add_op(ep_quantum::DagGateOp::Cz, vec![0, 16])?;
                    dag32.add_op(ep_quantum::DagGateOp::Cx, vec![3, 19])?;
                    dag32.add_op(ep_quantum::DagGateOp::Cz, vec![15, 31])?;
                    let s_00 = 0u64;
                    let s_01 = 0xFFFF_0000_u64;
                    let s_10 = 0x0000_FFFF_u64 | (1u64 << 19);
                    let s_11 = 0xFFFF_FFFF_u64 ^ (1u64 << 19);
                    let rep = ep_quantum::hybrid_schrodinger_feynman_amplitudes(
                        &ctrl,
                        &dag32,
                        &[s_00, s_01, s_10, s_11],
                        &ep_quantum::HybridFeynmanConfig {
                            split_qubit: Some(16),
                            max_paths: 1024,
                            num_threads: None,
                        },
                    )?;
                    let expected = [0.5_f64, 0.5, 0.5, 0.5];
                    let mut max_err = 0.0_f64;
                    for (i, &(_, amp)) in rep.amplitudes.iter().enumerate() {
                        let dr = amp.re - expected[i];
                        let di = amp.im;
                        max_err = max_err.max((dr * dr + di * di).sqrt());
                    }
                    Ok(serde_json::json!({
                        "numQubits": rep.num_qubits,
                        "cutGateCount": rep.cut_gate_count,
                        "feynmanPathCount": rep.feynman_path_count,
                        "halfStateBytesEach": rep.half_state_bytes_each,
                        "maxError": max_err,
                    }))
                }
                other => Err(format!("unknown quantumStatevectorHybrid mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-statevector-simd-hybrid-feynman",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumTensorNetwork {
            mode,
            num_qubits,
            seed,
            gamma,
            depolarizing,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "ghz_cluster_ising_64q" => {
                    let ctrl = ep_core::admission::AdmissionController::for_profile(
                        ep_core::admission::ExecutionProfile::NativeDesktop,
                    )?;
                    let n = (*num_qubits).max(4);
                    let mut ghz =
                        ep_quantum::MpsSim::new_admitted(n, 4, &ctrl).map_err(|d| d.reason)?;
                    ghz.apply_one_qubit(0, &ep_quantum::ops::H);
                    for i in 0..(n - 1) {
                        ghz.apply_two_qubit_nn(i, &ep_quantum::Gate2::cnot());
                    }
                    let ghz_z0_zlast = ghz.expectation_pauli_string(&[(0, 'Z'), (n - 1, 'Z')])?.re;
                    let _shots = ghz.sample_bitstrings(64, *seed);

                    let mut cl =
                        ep_quantum::MpsSim::new_admitted(n, 4, &ctrl).map_err(|d| d.reason)?;
                    for i in 0..n {
                        cl.apply_one_qubit(i, &ep_quantum::ops::H);
                    }
                    for i in 0..(n - 1) {
                        cl.apply_two_qubit_nn(i, &ep_quantum::Gate2::cz());
                    }
                    let mid = n / 2;
                    let cluster_mid = cl
                        .expectation_pauli_string(&[(mid - 1, 'Z'), (mid, 'X'), (mid + 1, 'Z')])?
                        .re;

                    let mut ising =
                        ep_quantum::MpsSim::new_admitted(n, 8, &ctrl).map_err(|d| d.reason)?;
                    for i in 0..n {
                        ising.apply_one_qubit(i, &ep_quantum::ops::H);
                    }
                    let energies = ising.evolve_tebd_ising(1.0, 0.5, 0.05, 3)?;
                    Ok(serde_json::json!({
                        "numQubits": n,
                        "ghzExact": ghz.is_exact(),
                        "ghzZ0ZLast": ghz_z0_zlast,
                        "clusterExact": cl.is_exact(),
                        "clusterMidStab": cluster_mid,
                        "isingFidelityLowerBound": ising.fidelity_lower_bound(),
                        "isingEnergies": energies,
                    }))
                }
                "mpdo_noisy_4q" => {
                    let ctrl = ep_core::admission::AdmissionController::for_profile(
                        ep_core::admission::ExecutionProfile::NativeDesktop,
                    )?;
                    let g = gamma.unwrap_or(0.15);
                    let dep = depolarizing.unwrap_or(0.08);
                    let ad = ep_quantum::kraus_amplitude_damping(g)?;
                    let dp = ep_quantum::kraus_depolarizing_1q(dep)?;
                    let mut mpdo = ep_quantum::MpdoSim::new_admitted(4, 32, &ctrl)?;
                    for q in 0..4 {
                        mpdo.apply_1q_unitary(q, &ep_quantum::ops::H)?;
                    }
                    mpdo.apply_2q_unitary(0, 1, &ep_quantum::Gate2::cnot())?;
                    mpdo.apply_2q_unitary(2, 3, &ep_quantum::Gate2::cnot())?;
                    for q in 0..4 {
                        mpdo.apply_1q_kraus(q, &ad)?;
                        mpdo.apply_1q_kraus(q, &dp)?;
                    }
                    Ok(serde_json::json!({
                        "trace": mpdo.trace().re,
                        "purity": mpdo.purity(),
                        "isExact": mpdo.is_exact(),
                        "fidelityLowerBound": mpdo.fidelity_lower_bound(),
                    }))
                }
                other => Err(format!("unknown quantumTensorNetwork mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "quantum-tensor-network-mps-mpo-mpdo",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumTableauQec {
            mode,
            distance,
            rounds,
            shots,
            p_data,
            p_meas,
            seed,
            circuit_text,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "surface_d17_throughput" => {
                    let circ = ep_quantum::build_rotated_surface_qec_circuit(
                        *distance, *rounds, *p_data, *p_meas,
                    )?;
                    let stats = ep_quantum::sample_qec_pauli_frame_1024(&circ, *shots, *seed)?;
                    Ok(serde_json::json!({
                        "distance": distance,
                        "rounds": rounds,
                        "numShots": stats.num_shots,
                        "numDetectors": stats.num_detectors,
                        "numObservables": stats.num_observables,
                        "detectorRoundSamples": stats.detector_round_samples,
                        "erasureEventsTotal": stats.erasure_events_total,
                    }))
                }
                "dem_mc_verify" => {
                    let src = r#"
                        R 0 1 2 3
                        REPEAT 2 {
                            DEPOLARIZE1(0.015) 0 1
                            DEPOLARIZE2(0.012) 1 2
                            CORRELATED_ERROR(0.012) X0 X1
                            ELSE_CORRELATED_ERROR(0.010) X2 X3
                            MPP Z0*Z1 Z1*Z2 Z2*Z3
                            HERALDED_ERASE(0.015) 3
                            SHIFT_COORDS(0, 0, 1)
                            DETECTOR(0, 0, 0) rec[-4]
                            DETECTOR(1, 0, 0) rec[-3]
                            DETECTOR(2, 0, 0) rec[-2]
                            DETECTOR(3, 0, 0) rec[-1]
                            R 0 1 2 3
                        }
                        OBSERVABLE_INCLUDE(0) rec[-4]
                    "#;
                    let circ = ep_quantum::parse_qec_circuit(src)?;
                    let ver = ep_quantum::verify_noiseless_detectors(&circ, *seed)?;
                    let dem = ep_quantum::compile_qec_circuit_to_dem(&circ)?;
                    let exp = ep_quantum::dem_marginal_detector_probs(&dem);
                    let stats = ep_quantum::sample_qec_pauli_frame_1024(&circ, *shots, *seed)?;
                    let mut max_z = 0.0f64;
                    for (&hits, &pe) in stats.detector_hit_counts.iter().zip(exp.iter()) {
                        let po = (hits as f64) / (stats.num_shots as f64);
                        let sig = ((pe * (1.0 - pe)) / (stats.num_shots as f64))
                            .sqrt()
                            .max(1e-6);
                        let z = (po - pe).abs() / sig;
                        if z > max_z {
                            max_z = z;
                        }
                    }
                    Ok(serde_json::json!({
                        "allDetectorsZero": ver.all_detectors_zero,
                        "numDetectors": dem.num_detectors,
                        "numMechanisms": dem.mechanisms.len(),
                        "maxZScore": max_z,
                        "allWithin3Sigma": max_z <= 3.0,
                    }))
                }
                "circuit_text" => {
                    let src = circuit_text.as_deref().ok_or_else(|| {
                        "circuitText required for mode='circuit_text'".to_string()
                    })?;
                    let circ = ep_quantum::parse_qec_circuit(src)?;
                    let ver = ep_quantum::verify_noiseless_detectors(&circ, *seed)?;
                    let dem = ep_quantum::compile_qec_circuit_to_dem(&circ)?;
                    Ok(serde_json::json!({
                        "allDetectorsZero": ver.all_detectors_zero,
                        "numDetectors": dem.num_detectors,
                        "numObservables": dem.num_observables,
                        "numMechanisms": dem.mechanisms.len(),
                    }))
                }
                other => Err(format!("unknown quantumTableauQec mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                    "ep-quantum::tableau_simd",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                ),
            }
        }
        LivePayload::QuantumQecDecodeSuite {
            mode,
            distance,
            rounds,
            p_error,
            shots,
            seed,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "surface_d50_sparse_blossom" | "surface_d50_union_find" => {
                    let (g, checks_per_round) = ep_quantum::build_surface_spacetime_matching_graph(
                        *distance, *rounds, *p_error, *p_error, 100.0,
                    )?;
                    let use_uf = mode == "surface_d50_union_find";
                    let (logical_errors, verified, ler) =
                        ep_quantum::sample_graph_faults_and_decode_summary(
                            &g,
                            *p_error,
                            (*shots).max(1),
                            *seed,
                            use_uf,
                        )?;
                    Ok(serde_json::json!({
                        "mode": mode,
                        "distance": distance,
                        "rounds": rounds,
                        "checksPerRound": checks_per_round,
                        "numDetectors": g.num_nodes,
                        "shots": (*shots).max(1),
                        "verifiedSyndromes": verified,
                        "logicalErrors": logical_errors,
                        "logicalErrorRate": ler,
                    }))
                }
                "qldpc_bp_osd" => {
                    let code = ep_quantum::CssCode::bivariate_bicycle_72_12_6()?;
                    let n = code.num_qubits;
                    let probs = vec![(*p_error).clamp(1e-6, 0.45); n];
                    let mut rng = ep_quantum::SplitMix64::new(*seed);
                    let mut logical_fails = 0usize;
                    let mut syn_ok = 0usize;
                    let n_shots = (*shots).max(1);
                    for _ in 0..n_shots {
                        let mut err = vec![0u8; n];
                        for e in &mut err {
                            if rng.next_f64() < *p_error {
                                *e = 1;
                            }
                        }
                        let syn = code.hz.multiply_vec(&err);
                        let res = ep_quantum::decode_bp_osd(
                            &code.hz,
                            &syn,
                            &probs,
                            40,
                            0.85,
                            ep_quantum::OsdMode::OsdCs { order: 6 },
                        )?;
                        if code.hz.multiply_vec(&res.correction) == syn {
                            syn_ok += 1;
                        }
                        let residual: Vec<u8> = err
                            .iter()
                            .zip(res.correction.iter())
                            .map(|(&a, &b)| a ^ b)
                            .collect();
                        if code.has_logical_x_failure(&residual) {
                            logical_fails += 1;
                        }
                    }
                    Ok(serde_json::json!({
                        "code": code.name,
                        "numQubits": code.num_qubits,
                        "numLogical": code.num_logical,
                        "cssCommutes": code.hx.commutes_with(&code.hz),
                        "shots": n_shots,
                        "verifiedSyndromes": syn_ok,
                        "logicalFailures": logical_fails,
                        "logicalErrorRate": (logical_fails as f64) / (n_shots as f64),
                    }))
                }
                "negative_weight_check" => {
                    let mut g = ep_quantum::WeightedMatchingGraph::new(4);
                    g.add_edge(0, 1, -6, 1);
                    g.add_edge(1, 2, 3, 0);
                    g.add_edge(2, 3, 4, 0);
                    g.add_edge(0, 3, 5, 0);
                    g.add_boundary_edge(3, 9, 0);
                    let res = ep_quantum::decode_sparse_blossom_weighted(&g, &[1, 2])?;
                    let opt = ep_quantum::exact_optimal_matching_small(&g, &[1, 2])?;
                    Ok(serde_json::json!({
                        "totalWeight": res.total_weight,
                        "exactOptimalWeight": opt,
                        "syndromeValid": ep_quantum::verify_graph_syndrome(&g, &[1, 2], &res.decoded_edges),
                        "negativeEdgesFlipped": res.negative_edges_flipped,
                    }))
                }
                other => Err(format!("unknown quantumQecDecodeSuite mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                    "ep-quantum::qec_decoders",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                ),
            }
        }
        LivePayload::QuantumLatticeSurgery {
            mode,
            distance,
            rounds,
            broken_hook_schedule,
            max_weight,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "hook_distance_check" => {
                    let (_circ, dem) = ep_quantum::build_surface_hook_check_dem(
                        *distance,
                        *rounds,
                        *broken_hook_schedule,
                    )?;
                    let rep = ep_quantum::verify_graphlike_distance(&dem, 0, *distance)?;
                    Ok(serde_json::to_value(&rep).map_err(|e| e.to_string())?)
                }
                "spacetime_scene" => {
                    let (_circ, dem) = ep_quantum::build_surface_hook_check_dem(
                        *distance,
                        *rounds,
                        *broken_hook_schedule,
                    )?;
                    let rep = ep_quantum::verify_graphlike_distance(&dem, 0, *distance)?;
                    let lit: Vec<usize> = rep
                        .shortest_mechanism_indices
                        .iter()
                        .flat_map(|&mi| dem.mechanisms[mi].detectors.iter().copied())
                        .collect();
                    let scene = ep_quantum::export_spacetime_qec_scene(
                        if *broken_hook_schedule {
                            "surface_broken_hook"
                        } else {
                            "surface_valid_nz"
                        },
                        *distance,
                        *rounds,
                        &dem,
                        &lit,
                        &rep.shortest_mechanism_indices,
                    )?;
                    Ok(serde_json::to_value(&scene).map_err(|e| e.to_string())?)
                }
                "cnot_t_compile" => {
                    let gates = vec![
                        ep_quantum::LogicalCircuitGate::H { qubit: 0 },
                        ep_quantum::LogicalCircuitGate::Cnot {
                            control: 0,
                            target: 1,
                        },
                        ep_quantum::LogicalCircuitGate::T { qubit: 1 },
                        ep_quantum::LogicalCircuitGate::Cnot {
                            control: 1,
                            target: 0,
                        },
                        ep_quantum::LogicalCircuitGate::MeasureZ { qubit: 0 },
                        ep_quantum::LogicalCircuitGate::MeasureZ { qubit: 1 },
                    ];
                    let sched = ep_quantum::compile_lattice_surgery_schedule(2, *distance, &gates)?;
                    Ok(serde_json::to_value(&sched).map_err(|e| e.to_string())?)
                }
                "hypergraph_cdcl_verify" => {
                    // Non-graphlike 3-detector hyperedge test DEM where minimum undetected logical error has weight 3
                    let problem = ep_quantum::HypergraphDistanceProblem {
                        num_detectors: 4,
                        mech_detectors: vec![
                            vec![0, 1, 2],
                            vec![1, 2, 3],
                            vec![0, 3],
                            vec![0, 1],
                            vec![2, 3],
                        ],
                        mech_flips_obs: vec![true, false, false, false, true],
                    };
                    let bnb =
                        ep_quantum::verify_hypergraph_distance(&problem, 3, (*max_weight).max(3))?;
                    let (cdcl_d, cdcl_chain) =
                        verify_hypergraph_distance_cdcl(&problem, (*max_weight).max(3))?;
                    Ok(serde_json::json!({
                        "branchAndBoundDistance": bnb.effective_distance,
                        "branchAndBoundChain": bnb.shortest_mechanism_indices,
                        "cdclDistance": cdcl_d,
                        "cdclChain": cdcl_chain,
                        "agreed": bnb.effective_distance == cdcl_d,
                    }))
                }
                other => Err(format!("unknown quantumLatticeSurgery mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                    "ep-quantum::lattice_surgery+ep-logic::sat_cdcl",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                ),
            }
        }
        LivePayload::QuantumFtChemCompile {
            mode,
            bit_width,
            qrom_entries,
            qrom_lambda,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "subroutine_scaling" => {
                    let small_ver = ep_quantum::verify_all_subroutines_small()?;
                    let all_exact = small_ver.iter().all(|v| v.exact_match);
                    let gidney =
                        ep_quantum::compile_gidney_adder(*bit_width)?.aggregate_resources()?;
                    let unary =
                        ep_quantum::compile_unary_qrom(*qrom_entries, 1)?.aggregate_resources()?;
                    let sswap =
                        ep_quantum::compile_select_swap_qrom(*qrom_entries, 1, *qrom_lambda)?
                            .aggregate_resources()?;
                    Ok(serde_json::json!({
                        "allSmallVerified": all_exact,
                        "smallChecksCount": small_ver.len(),
                        "gidneyAdder": gidney,
                        "unaryQrom": unary,
                        "selectSwapQrom": sswap,
                    }))
                }
                "molecular_h2_lih" => {
                    let h2 = ep_quantum::build_h2_sto3g_hamiltonian()?;
                    let h2_fci = h2.exact_fci_ground_energy()?;
                    let h2_jw = h2.to_jordan_wigner()?;
                    let h2_bk = h2.to_bravyi_kitaev()?;
                    let h2_ejw = h2_jw.ground_state_energy()?;
                    let h2_ebk = h2_bk.ground_state_energy()?;
                    let h2_df = ep_quantum::compute_double_factorization(&h2, 1e-6)?;
                    let h2_thc = ep_quantum::compute_tensor_hypercontraction(&h2, 1e-6)?;
                    let h2_trot = ep_quantum::compute_trotter_commutator_bounds(&h2_jw);

                    let lih = ep_quantum::build_lih_sto3g_active_hamiltonian()?;
                    let lih_fci = lih.exact_fci_ground_energy()?;
                    let lih_jw = lih.to_jordan_wigner()?;
                    let lih_bk = lih.to_bravyi_kitaev()?;
                    let lih_ejw = lih_jw.ground_state_energy()?;
                    let lih_ebk = lih_bk.ground_state_energy()?;
                    let lih_df = ep_quantum::compute_double_factorization(&lih, 1e-6)?;
                    let lih_thc = ep_quantum::compute_tensor_hypercontraction(&lih, 1e-6)?;
                    let lih_trot = ep_quantum::compute_trotter_commutator_bounds(&lih_jw);

                    Ok(serde_json::json!({
                        "h2": {
                            "eFci": h2_fci,
                            "eJw": h2_ejw,
                            "eBk": h2_ebk,
                            "errJw": (h2_ejw - h2_fci).abs(),
                            "errBk": (h2_ebk - h2_fci).abs(),
                            "lambdaJw": h2_jw.one_norm_lambda(),
                            "lambdaBk": h2_bk.one_norm_lambda(),
                            "df": h2_df,
                            "thc": h2_thc,
                            "trotter": h2_trot,
                        },
                        "lih": {
                            "eFci": lih_fci,
                            "eJw": lih_ejw,
                            "eBk": lih_ebk,
                            "errJw": (lih_ejw - lih_fci).abs(),
                            "errBk": (lih_ebk - lih_fci).abs(),
                            "lambdaJw": lih_jw.one_norm_lambda(),
                            "lambdaBk": lih_bk.one_norm_lambda(),
                            "df": lih_df,
                            "thc": lih_thc,
                            "trotter": lih_trot,
                        }
                    }))
                }
                "full_ft_bridge" => {
                    let profile = ep_quantum::HardwareModalityProfile::from_kind(
                        ep_quantum::HardwareModalityKind::SuperconductingTransmon,
                    )?;
                    let cal = ep_quantum::run_calibration_suite(&profile)?;
                    let graph = ep_quantum::compile_gidney_adder(*bit_width)?;
                    let (compiled, footprint) =
                        ep_quantum::estimate_compiled_subroutine_ft_resources(
                            &graph,
                            1e-3,
                            2,
                            &profile,
                            &cal.extracted_noise,
                        )?;
                    Ok(serde_json::json!({
                        "compiled": compiled,
                        "feasible": footprint.feasible,
                        "surfaceCodeDistance": footprint.surface_code_distance,
                        "totalPhysicalQubits": footprint.total_physical_qubits,
                    }))
                }
                other => Err(format!("unknown quantumFtChemCompile mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-quantum::ft_subroutines+fermion_chem",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumFtArchOptimize {
            workload,
            p_phys,
            p_th,
            eps_total,
            max_factories,
            cycle_time_ns,
            max_mxc_power_uw,
            max_wall_plug_watts,
            trials,
        } => {
            let res: Result<serde_json::Value, String> = (|| {
                let wl = match workload.as_str() {
                    "chemistry_lih" => {
                        ep_quantum::CompiledFtWorkload::compiled_chemistry_df_workload(
                            true, 1.6e-3,
                        )?
                    }
                    "chemistry_h2" => {
                        ep_quantum::CompiledFtWorkload::compiled_chemistry_df_workload(
                            false, 1.6e-3,
                        )?
                    }
                    "factoring_256" => {
                        ep_quantum::CompiledFtWorkload::compiled_factoring_modexp_workload(256)?
                    }
                    "factoring_64" => {
                        ep_quantum::CompiledFtWorkload::compiled_factoring_modexp_workload(64)?
                    }
                    other => {
                        return Err(format!("unknown quantumFtArchOptimize workload '{other}'"));
                    }
                };
                let mut cryo = ep_quantum::CryostatConstraint::unbounded_xld400();
                cryo.max_mxc_power_uw = *max_mxc_power_uw;
                cryo.max_wall_plug_watts = *max_wall_plug_watts;
                let opt_req = ep_quantum::FtArchOptimizationRequest {
                    workload: wl,
                    p_phys: *p_phys,
                    ptm_noise: None,
                    p_th: *p_th,
                    erasure_fraction: 0.0,
                    eps_total: *eps_total,
                    decoder: ep_quantum::DecoderLatencyModel::default_sparse_blossom(
                        *cycle_time_ns,
                    ),
                    cryostat: cryo,
                    max_factories: *max_factories,
                    max_distance: 61,
                    reaction_time_us: 1.0,
                };
                let report = ep_quantum::evaluate_joint_ft_build_success(&opt_req, *trials, 8300)?;
                serde_json::to_value(report).map_err(|e| e.to_string())
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-quantum::ft_architecture+calibration_ft",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::DrcConstraints { preset, custom_drc } => {
            let res = if let Some(custom) = custom_drc {
                live_v3_arbitrary::handle_custom_drc_constraints(custom)
            } else {
                ep_pcb::run_drc_eda_preset(preset.as_str())
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "declarative-drc-eda-exchange",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumTranspile {
            preset,
            qasm_source,
            custom_gates,
            target,
            config,
        } => {
            let res = if qasm_source.is_some() || custom_gates.is_some() {
                live_v3_arbitrary::handle_custom_quantum_transpile(
                    qasm_source.as_deref(),
                    custom_gates.as_deref(),
                    target.as_deref(),
                    config.as_ref(),
                )
            } else {
                ep_quantum::run_quantum_transpile_preset(preset.as_str())
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "dag-hardware-transpiler",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::QuantumTrajectory {
            preset,
            qasm_source,
            custom_gates,
            sim_config,
        } => {
            let res = if qasm_source.is_some() || custom_gates.is_some() {
                live_v3_arbitrary::handle_custom_quantum_trajectory(
                    &controller,
                    qasm_source.as_deref(),
                    custom_gates.as_deref(),
                    sim_config.as_ref(),
                )
            } else {
                ep_quantum::run_quantum_trajectory_preset(preset.as_str())
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                    "fused-simd-quantum-trajectory",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                ),
            }
        }
        LivePayload::QecDemDecode {
            preset,
            circuit_text,
            dem_text,
            detector_events,
            shots,
            seed,
            distance,
            rounds,
        } => {
            let res = if circuit_text.is_some() || dem_text.is_some() {
                live_v3_arbitrary::handle_custom_qec_dem(
                    circuit_text.as_deref(),
                    dem_text.as_deref(),
                    detector_events.as_deref(),
                    *shots,
                    *seed,
                    *distance,
                    *rounds,
                )
            } else {
                ep_quantum::run_qec_dem_preset(preset.as_str())
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                    "circuit-to-dem-sparse-blossom",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                ),
            }
        }
        LivePayload::QuantumCalibrationFt {
            preset,
            xeb,
            readout_mitigation,
            ft_program,
        } => {
            let res = if let Some(x) = xeb {
                live_v3_arbitrary::handle_custom_xeb(x)
            } else if let Some(rm) = readout_mitigation {
                live_v3_arbitrary::handle_custom_readout_mitigation(rm)
            } else if let Some(ft) = ft_program {
                live_v3_arbitrary::handle_custom_ft_program(ft)
            } else {
                ep_quantum::run_quantum_calibration_ft_preset(preset.as_str())
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                    "quantum-xeb-readout-ft-costing",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                ),
            }
        }
        LivePayload::AcausalDaeCompile {
            preset,
            spec,
            options,
            source_text,
            t_end_s,
            dt_s,
        } => {
            let res = if let Some(src) = source_text {
                ep_circuit::compile_acausal_language(src)
                    .map_err(|d| d.to_string())
                    .and_then(|compiled| {
                        let sim_opts = ep_circuit::AcausalLangSimOptions {
                            t_end_s: t_end_s.unwrap_or(1.0),
                            dt_s: dt_s.unwrap_or(1.0e-3),
                            event_tol_s: 1.0e-12,
                        };
                        ep_circuit::simulate_acausal_language(&compiled, &sim_opts)
                    })
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            } else if let Some(custom_spec) = spec {
                live_v3_arbitrary::handle_custom_acausal_dae(custom_spec, options.as_ref())
            } else {
                match preset.as_str() {
                    "dc_motor_lang" => ep_circuit::compile_acausal_language(
                        &ep_circuit::preset_acausal_dc_motor_src(),
                    )
                    .map_err(|d| d.to_string())
                    .and_then(|c| {
                        ep_circuit::simulate_acausal_language(
                            &c,
                            &ep_circuit::AcausalLangSimOptions {
                                t_end_s: t_end_s.unwrap_or(0.5),
                                dt_s: dt_s.unwrap_or(1.0e-3),
                                event_tol_s: 1.0e-12,
                            },
                        )
                    })
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null)),
                    "bouncing_ball_lang" => ep_circuit::compile_acausal_language(
                        &ep_circuit::preset_acausal_bouncing_ball_src(),
                    )
                    .map_err(|d| d.to_string())
                    .and_then(|c| {
                        ep_circuit::simulate_acausal_language(
                            &c,
                            &ep_circuit::AcausalLangSimOptions {
                                t_end_s: t_end_s.unwrap_or(5.0),
                                dt_s: dt_s.unwrap_or(2.0e-3),
                                event_tol_s: 1.0e-12,
                            },
                        )
                    })
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null)),
                    "hydraulic_actuator_lang" => ep_circuit::compile_acausal_language(
                        &ep_circuit::preset_acausal_hydraulic_actuator_src(),
                    )
                    .map_err(|d| d.to_string())
                    .and_then(|c| {
                        ep_circuit::simulate_acausal_language(
                            &c,
                            &ep_circuit::AcausalLangSimOptions {
                                t_end_s: t_end_s.unwrap_or(0.2),
                                dt_s: dt_s.unwrap_or(2.0e-4),
                                event_tol_s: 1.0e-12,
                            },
                        )
                    })
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null)),
                    _ => ep_circuit::run_acausal_dae_preset(preset.as_str())
                        .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null)),
                }
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "acausal-dae-pantelides-blt-tearing",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::DaeSymbolicCompile {
            mode,
            stages,
            revolutions,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "pendulum_360" => {
                    let rep = ep_circuit::simulate_dynamic_dummy_deriv_pendulum(
                        1.0,
                        1.0,
                        9.81,
                        8.0,
                        *revolutions,
                        0.002,
                    )?;
                    serde_json::to_value(rep).map_err(|e| e.to_string())
                }
                "ladder_sparse" => {
                    let spec = ep_circuit::build_thermal_electrical_ladder_spec(*stages);
                    let compiled = ep_circuit::compile_dae_scalable(&spec)?;
                    let n = compiled.remaining_var_count;
                    let x = vec![0.5_f64; n];
                    let xdot = vec![0.0_f64; n];
                    let jac = compiled.evaluate_sparse_jacobian_csr(1.0, 0.0, &x, &xdot)?;
                    Ok(serde_json::json!({
                        "systemName": compiled.system_name,
                        "aliasReport": compiled.alias_report,
                        "sccCount": compiled.scc_count,
                        "maxSccSize": compiled.max_scc_size,
                        "totalTearingVars": compiled.total_tearing_vars,
                        "jacobianN": jac.n,
                        "jacobianNnz": jac.nnz(),
                    }))
                }
                other => Err(format!("unknown daeSymbolicCompile mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit::dae_codegen",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::HybridDaeSolve { mode } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "robertson_radau" => {
                    let rep = ep_circuit::run_robertson_benchmark(
                        ep_circuit::StiffDaeMethod::RadauIia5,
                        &[0.4, 1.0, 40.0, 1.0e2, 1.0e4, 1.0e5, 1.0e7, 1.0e11],
                    )?;
                    serde_json::to_value(rep).map_err(|e| e.to_string())
                }
                "robertson_bdf" => {
                    let rep = ep_circuit::run_robertson_benchmark(
                        ep_circuit::StiffDaeMethod::Bdf15,
                        &[0.4, 1.0, 40.0, 1.0e2, 1.0e4, 1.0e5, 1.0e7, 1.0e11],
                    )?;
                    serde_json::to_value(rep).map_err(|e| e.to_string())
                }
                "pendulum_index3" => {
                    let rep = ep_circuit::run_index3_pendulum_radau_benchmark(2.0)?;
                    serde_json::to_value(rep).map_err(|e| e.to_string())
                }
                "bouncing_ball" => {
                    let rep = ep_circuit::run_bouncing_ball_hybrid_benchmark(6.0)?;
                    serde_json::to_value(rep).map_err(|e| e.to_string())
                }
                "switched_buck" => {
                    let rep = ep_circuit::run_switched_buck_hybrid_benchmark(20)?;
                    serde_json::to_value(rep).map_err(|e| e.to_string())
                }
                other => Err(format!("unknown hybridDaeSolve mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit::dae_runtime",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::Fmi3MasterCosim { mode } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "coupled_3fmu" | "compare_schemes" => {
                    let cmp = crate::fmi3::run_coupled_3fmu_vs_monolithic_dae()?;
                    serde_json::to_value(cmp).map_err(|e| e.to_string())
                }
                "xml_roundtrip" => {
                    let params = crate::fmi3::MotorCoupledParams::default();
                    let md = crate::fmi3::build_electrical_fmu3_md(&params, true, true);
                    let bundle = crate::fmi3::seal_fmi3_bundle(&md)?;
                    let parsed = crate::fmi3::verify_fmi3_bundle(&bundle)?;
                    Ok(serde_json::json!({
                        "fmiVersion": parsed.fmi_version,
                        "xmlRoundTripExact": parsed == md,
                        "xmlSha256": bundle.xml_sha256,
                        "manifestSha256": bundle.manifest_sha256,
                        "variableCount": parsed.variables.len(),
                    }))
                }
                "model_exchange_clocked" => {
                    use crate::fmi3::{
                        Fmi3Instance, Fmi3InterfaceMode, MotorCoupledParams, MotorDomainFmu3,
                        VR_ELEC_OVERCURRENT, VR_ELEC_TICK_COUNT,
                    };
                    let params = MotorCoupledParams::default();
                    let mut me =
                        MotorDomainFmu3::electrical(params, Fmi3InterfaceMode::ModelExchange);
                    me.enter_initialization_mode(Some(1e-8), 0.0, Some(0.05))?;
                    me.exit_initialization_mode()?;
                    let _ = me.update_discrete_states()?;
                    me.enter_continuous_time_mode()?;
                    let mut ticks = 0i32;
                    let mut latched = false;
                    for k in 1..=5 {
                        me.set_time((k as f64) * 0.01)?;
                        me.enter_event_mode()?;
                        let _ = me.update_discrete_states()?;
                        ticks = me.get_int32(&[VR_ELEC_TICK_COUNT])?[0];
                        latched = me.get_boolean(&[VR_ELEC_OVERCURRENT])?[0];
                        me.enter_continuous_time_mode()?;
                    }
                    me.terminate()?;
                    me.free_instance()?;
                    Ok(serde_json::json!({
                        "fmiVersion": crate::fmi3::FMI_VERSION_3_0,
                        "mode": "model_exchange_clocked",
                        "ticksFired": ticks,
                        "overcurrentLatched": latched,
                    }))
                }
                other => Err(format!("unknown fmi3MasterCosim mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel::fmi3",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::FlowEngineRun {
            mode,
            clock_period_ns,
        } => {
            let res: Result<serde_json::Value, String> = (|| match mode.as_str() {
                "silicon_replay" => {
                    let mut cache = crate::flow_engine::ContentAddressedCache::new();
                    let p = clock_period_ns.unwrap_or(2.5);
                    let r1 = crate::flow_engine::run_silicon_rtl_to_gds_flow(
                        crate::flow_engine::DEFAULT_FLOW_VERILOG,
                        p,
                        &mut cache,
                    )?;
                    let r2 = crate::flow_engine::run_silicon_rtl_to_gds_flow(
                        crate::flow_engine::DEFAULT_FLOW_VERILOG,
                        p,
                        &mut cache,
                    )?;
                    Ok(serde_json::json!({
                        "coldExecuted": r1.executed_count,
                        "warmCacheHits": r2.cache_hits,
                        "warmExecuted": r2.executed_count,
                        "warmElapsedMs": r2.elapsed_ms,
                        "finalMetrics": r2.final_metrics,
                    }))
                }
                "cached_sweep" => {
                    let mut cache = crate::flow_engine::ContentAddressedCache::new();
                    let rep = crate::batch_runner::run_cached_silicon_sweep(
                        crate::flow_engine::DEFAULT_FLOW_VERILOG,
                        &[2.5, 2.0, 1.5],
                        &mut cache,
                    )?;
                    serde_json::to_value(rep).map_err(|e| e.to_string())
                }
                "six_domain" => {
                    let mut cache = crate::flow_engine::ContentAddressedCache::new();
                    let rep = crate::flow_engine::run_six_domain_flow(&mut cache, None)?;
                    serde_json::to_value(rep).map_err(|e| e.to_string())
                }
                other => Err(format!("unknown flowEngineRun mode '{other}'")),
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel::flow_engine",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::VerificationAdapterAudit { mode } => {
            let res: Result<serde_json::Value, String> = (|| {
                use crate::sidecar_gate::{
                    seal_adapter_manifest, validate_adapter_args, verify_adapter_manifest,
                    InterchangeFormat, SidecarToolKind, VerificationAdapterSpec,
                };
                match mode.as_str() {
                    "manifest_seal_audit" => {
                        let entry = VerificationAdapterSpec {
                            adapter_id: "local_spice_check".into(),
                            format: InterchangeFormat::SpiceCir,
                            tool_kind: SidecarToolKind::SpiceSolver,
                            executable_path: "local-verifier".into(),
                            executable_sha256: "a".repeat(64),
                            allowed_arg_prefix: vec!["--batch".into()],
                            allowed_extra_flags: vec!["-o".into()],
                            timeout_ms: 5_000,
                            description: "Sealed local interchange verifier".into(),
                        };
                        let manifest = seal_adapter_manifest("ep-kernel-audit", vec![entry])?;
                        let valid_ok = verify_adapter_manifest(&manifest).is_ok();
                        let mut tampered = manifest.clone();
                        tampered.adapters[0].timeout_ms = 999_999;
                        let tamper_refused = verify_adapter_manifest(&tampered).is_err();
                        Ok(serde_json::json!({
                            "manifestVersion": manifest.version,
                            "manifestSha256": manifest.manifest_sha256,
                            "validSealVerified": valid_ok,
                            "tamperedSealRefused": tamper_refused,
                            "formats": InterchangeFormat::all().iter().map(|f| f.as_str()).collect::<Vec<_>>(),
                        }))
                    }
                    "argument_guard_audit" => {
                        let entry = VerificationAdapterSpec {
                            adapter_id: "guard_audit".into(),
                            format: InterchangeFormat::VerilogV,
                            tool_kind: SidecarToolKind::HdlSimulator,
                            executable_path: "local-verifier".into(),
                            executable_sha256: "c".repeat(64),
                            allowed_arg_prefix: vec!["--check".into()],
                            allowed_extra_flags: vec!["-o".into()],
                            timeout_ms: 2_000,
                            description: "Argument guard self-audit".into(),
                        };
                        let ok = validate_adapter_args(
                            &entry,
                            &[
                                "--check".into(),
                                "top.v".into(),
                                "-o".into(),
                                "out.json".into(),
                            ],
                        )
                        .is_ok();
                        let bad_flag =
                            validate_adapter_args(&entry, &["--check".into(), "--evil".into()])
                                .is_err();
                        let bad_meta = validate_adapter_args(
                            &entry,
                            &["--check".into(), "top.v; whoami".into()],
                        )
                        .is_err();
                        let bad_trav = validate_adapter_args(
                            &entry,
                            &["--check".into(), "../escape.v".into()],
                        )
                        .is_err();
                        Ok(serde_json::json!({
                            "validArgsAccepted": ok,
                            "disallowedFlagRefused": bad_flag,
                            "metacharacterRefused": bad_meta,
                            "pathTraversalRefused": bad_trav,
                        }))
                    }
                    other => Err(format!("unknown verificationAdapterAudit mode '{other}'")),
                }
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel::sidecar_gate",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::LabMeasurementImport {
            format,
            payload,
            n_ports,
        } => {
            let res: Result<serde_json::Value, String> = (|| {
                let mut units = BTreeMap::new();
                units.insert("default".into(), "SI".into());
                let meta = crate::lab_importers::MeasurementMetadata::new(
                    "LIVE-IPC-IMPORT",
                    "2026-12-31",
                    300.0,
                    1e-4,
                    units,
                    payload.as_bytes(),
                )?;
                match format.as_str() {
                    "touchstone" => {
                        let ds = crate::lab_importers::parse_touchstone(payload, *n_ports, meta)?;
                        serde_json::to_value(ds).map_err(|e| e.to_string())
                    }
                    "mdm" => {
                        let ds = crate::lab_importers::parse_mdm(payload, meta)?;
                        serde_json::to_value(ds).map_err(|e| e.to_string())
                    }
                    "oscilloscope_csv" => {
                        let wf = crate::lab_importers::parse_oscilloscope_csv(payload, meta)?;
                        serde_json::to_value(wf).map_err(|e| e.to_string())
                    }
                    "scpi_trace" => {
                        let log = crate::lab_importers::parse_scpi_trace(payload, meta)?;
                        serde_json::to_value(log).map_err(|e| e.to_string())
                    }
                    "qpu_histogram" => {
                        let h = crate::lab_importers::parse_qpu_shot_histogram_json(payload)?;
                        Ok(serde_json::json!({ "histogram": h, "sha256": meta.sha256 }))
                    }
                    other => Err(format!("unsupported labMeasurementImport format '{other}'")),
                }
            })();
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel::lab_importers",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::BayesianCalibrateFit { request } => {
            match crate::calibration_fit::run_bayesian_calibration(
                &request.dataset,
                &request.model,
                &request.config,
            ) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel::calibration_fit",
                    None,
                    serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::PublicCalibrationScorecard => {
            match crate::public_calibration::run_public_calibration_suite() {
                Ok(scorecard) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel::public_calibration",
                    None,
                    serde_json::to_value(scorecard).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::SiliconWaferCalibration { device_id } => {
            match crate::phase_b_calibration::run_phase_b_calibration_suite() {
                Ok(mut rep) => {
                    if let Some(id) = device_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        rep.devices.retain(|d| d.device_id == id);
                        if rep.devices.is_empty() {
                            return LiveResponse::refused(
                                req,
                                backend,
                                format!("unknown siliconWaferCalibration deviceId '{id}'"),
                                ProvenanceBadge::SimulatedPhysicsModel,
                            );
                        }
                    }
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "ep-kernel::phase_b_calibration",
                        None,
                        serde_json::to_value(rep).unwrap_or(serde_json::Value::Null),
                    )
                }
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::PcbTouchstoneCompare {
            touchstone_text,
            ports,
            sim_points,
        } => {
            let n_ports = ports.unwrap_or(2);
            let sim = sim_points.as_deref().unwrap_or(&[]);
            match ep_pcb::compare_touchstone_to_simulated(touchstone_text, n_ports, sim) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-pcb::touchstone",
                    None,
                    serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::GlobalUqSobol { request } => match run_global_uq_sobol(request) {
            Ok(report) => LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-core::uq_sobol",
                None,
                serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
            ),
            Err(reason) => {
                LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
            }
        },
        LivePayload::YieldToleranceCentering { request } => {
            match crate::topology_coinventor::run_yield_tolerance_centering(request) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel::topology_coinventor",
                    None,
                    serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::FmiCoSim {
            preset,
            model_description_xml,
            custom_spec,
            t_end_s,
            step_size_s,
            integrator,
            probe_variables,
        } => {
            let res = if let Some(xml) = model_description_xml {
                live_v3_arbitrary::handle_custom_fmi_xml(xml)
            } else if let Some(spec) = custom_spec {
                live_v3_arbitrary::handle_custom_fmi_acausal_step(
                    spec,
                    t_end_s.unwrap_or(1.0),
                    step_size_s.unwrap_or(0.05),
                    integrator.unwrap_or(ep_circuit::AcausalIntegratorKind::Bdf1),
                    probe_variables,
                )
            } else {
                crate::fmi_cosim::run_fmi_cosim_preset(preset.as_str())
                    .map(|r| serde_json::to_value(r).unwrap_or(serde_json::Value::Null))
            };
            match res {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "fmi2-cosim-and-sidecar-gate",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::MultiScaleHandoff { request } => {
            match crate::multiscale_handoff::solve_multiscale_handoff(request) {
                Ok(res) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel/multiscale-boundary-handoff",
                    None,
                    serde_json::to_value(res).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::LogicHazardSynth {
            hazard_sim,
            qm_minimize,
            fsm_synth,
        } => {
            let res: Result<(serde_json::Value, &'static str), String> = if let Some(h) = hazard_sim
            {
                ep_logic::simulate_hazards_and_oscillation(h).map(|r| {
                    (
                        serde_json::to_value(r).unwrap_or(serde_json::Value::Null),
                        "ep-logic/hazard-oscillation-sim",
                    )
                })
            } else if let Some(q) = qm_minimize {
                ep_logic::minimize_boolean_qm(q).map(|r| {
                    (
                        serde_json::to_value(r).unwrap_or(serde_json::Value::Null),
                        "ep-logic/quine-mccluskey-petrick",
                    )
                })
            } else if let Some(f) = fsm_synth {
                ep_logic::synthesize_fsm(f).map(|r| {
                    (
                        serde_json::to_value(r).unwrap_or(serde_json::Value::Null),
                        "ep-logic/moore-mealy-fsm-synth",
                    )
                })
            } else {
                Err("logicHazardSynth requires one of hazardSim, qmMinimize, or fsmSynth".into())
            };
            match res {
                Ok((val, solver)) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    solver,
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::VerilogACompile { request } => {
            match ep_circuit::run_va_compile_and_sim(request) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit/veriloga-ad-compiler",
                    None,
                    serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        LivePayload::SignoffDossierGenerate {
            dossier,
            project_id,
            lab_scope,
            commit_sha,
        } => {
            let built = if let Some(d) = dossier {
                Ok((**d).clone())
            } else {
                let pid = project_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("live_dossier");
                let scope = lab_scope.as_deref().unwrap_or("full_system");
                let sha = commit_sha.as_deref().unwrap_or("live-ipc");
                let prof = req
                    .execution_profile
                    .map(|p| p.as_str())
                    .unwrap_or("browser_interactive");
                crate::dossier::build_live_summary_dossier(pid, scope, sha, prof)
            };
            match built.and_then(|d| {
                let bundle = crate::dossier::render_and_seal_dossier(&d)?;
                Ok(serde_json::json!({
                    "dossier": d,
                    "dossierJson": bundle.dossier_json,
                    "dossierMd": bundle.dossier_md,
                    "dossierHtml": bundle.dossier_html,
                    "manifestSha256Text": bundle.manifest_sha256_text,
                    "dossierJsonSha256": bundle.dossier_json_sha256,
                    "manifestSha256": bundle.manifest_sha256,
                    "verified": bundle.verified,
                }))
            }) {
                Ok(val) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kernel::dossier",
                    None,
                    val,
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
    }
}

/// Run Saltelli Owen-scrambled Sobol variance sensitivity over real multi-domain physics models
/// (TODO V3-093: Ishigami, Analog Bandgap MNA, PCB Differential Channel, Transmon Frequency Spread).
pub fn run_global_uq_sobol(
    req: &ep_core::uq_sobol::GlobalUqSobolRequest,
) -> Result<ep_core::uq_sobol::SobolSensitivityReport, String> {
    use ep_core::uq_sobol::{
        compute_sobol_indices, ishigami_eval, ishigami_params, InputDistribution, UqParameterSpec,
    };
    let n_base = req.n_base_samples.clamp(16, 4096);
    let n_boot = req.n_bootstrap.min(200);
    match req.benchmark.as_str() {
        "ishigami" => {
            let params = ishigami_params();
            compute_sobol_indices(&params, n_base, req.seed, n_boot, |x| Ok(ishigami_eval(x)))
        }
        "bandgap_ptat" => {
            // Real MNA DC solve for a CTAT+PTAT bandgap reference voltage divider.
            let params = vec![
                UqParameterSpec {
                    name: "v_th_mismatch_v".into(),
                    distribution: InputDistribution::Normal {
                        mean: 0.0,
                        std: 0.010,
                    },
                },
                UqParameterSpec {
                    name: "r_ratio_mult".into(),
                    distribution: InputDistribution::Normal {
                        mean: 1.0,
                        std: 0.015,
                    },
                },
                UqParameterSpec {
                    name: "ambient_temp_c".into(),
                    distribution: InputDistribution::Normal {
                        mean: 27.0,
                        std: 25.0,
                    },
                },
            ];
            let opts = SolveOptions::default();
            let adm = AdmissionController::new();
            compute_sobol_indices(&params, n_base, req.seed, n_boot, |x| {
                let dvth = x[0];
                let r_mult = x[1].clamp(0.5, 1.5);
                let temp_c = x[2].clamp(-55.0, 150.0);
                let t_k = temp_c + 273.15;
                let v_ctat = 0.72 - 0.001_85 * (temp_c - 27.0) + dvth;
                let k_ptat = 0.001_85; // temperature-compensation slope
                let v_ptat = 0.51 + k_ptat * (t_k - 300.15);
                let mut nl = Netlist::new(&["0", "n_ctat", "n_ptat", "v_ref"]);
                nl.add_v_source("n_ctat", "0", v_ctat, "Vctat");
                nl.add_v_source("n_ptat", "0", v_ptat, "Vptat");
                nl.add_resistor("n_ctat", "v_ref", 10_000.0, "R1");
                nl.add_resistor("n_ptat", "v_ref", 10_000.0 * r_mult, "R2");
                nl.add_resistor("v_ref", "0", 1.0e7, "Rload");
                let sol = solve_dc(&nl, &opts, &adm)
                    .map_err(|e| format!("bandgap MNA error: {e:?}"))?;
                // Return scaled bandgap voltage (2 * V_ref tracks V_ctat + V_ptat ~ 1.23 V)
                Ok(2.0 * sol.node_voltages[3])
            })
        }
        "pcb_zdiff" => {
            let params = vec![
                UqParameterSpec {
                    name: "trace_width_mm".into(),
                    distribution: InputDistribution::Normal {
                        mean: 0.25,
                        std: 0.015,
                    },
                },
                UqParameterSpec {
                    name: "dielectric_h_mm".into(),
                    distribution: InputDistribution::Normal {
                        mean: 0.20,
                        std: 0.022,
                    },
                },
                UqParameterSpec {
                    name: "eps_r".into(),
                    distribution: InputDistribution::Normal {
                        mean: 4.30,
                        std: 0.12,
                    },
                },
            ];
            compute_sobol_indices(&params, n_base, req.seed, n_boot, |x| {
                let w_m = x[0].clamp(0.05, 1.0) * 1e-3;
                let h_m = x[1].clamp(0.05, 1.0) * 1e-3;
                let er = x[2].clamp(2.0, 12.0);
                let s_m = 0.20e-3;
                let (_, _, _, z_diff) = ep_pcb::sipi::coupled_microstrip_z_diff(w_m, s_m, h_m, er);
                Ok(z_diff)
            })
        }
        "transmon_f01" => {
            // Ambegaokar-Baratoff Josephson energy E_J(R_n) & charging energy E_C(C_Sigma)
            // E_J[GHz] = (Phi_0 / (2 pi))^2 / (h * L_J) where L_J = hbar * R_n / (pi * Delta_Al)
            let params = vec![
                UqParameterSpec {
                    name: "jj_r_n_ohm".into(),
                    distribution: InputDistribution::Normal {
                        mean: 8_000.0,
                        std: 240.0,
                    },
                },
                UqParameterSpec {
                    name: "c_sigma_ff".into(),
                    distribution: InputDistribution::Normal {
                        mean: 75.0,
                        std: 0.75,
                    },
                },
            ];
            const H_PLANCK: f64 = 6.626_070_15e-34;
            const E_CHARGE: f64 = 1.602_176_634e-19;
            // Al superconducting gap Delta ~ 180 ueV -> I_c * R_n = pi * Delta / (2 e) ~ 282.7 uV
            const IC_RN_VOLTS: f64 = 2.827_4e-4;
            compute_sobol_indices(&params, n_base, req.seed, n_boot, |x| {
                let r_n = x[0].clamp(1_000.0, 30_000.0);
                let c_f = x[1].clamp(20.0, 200.0) * 1e-15;
                let i_c = IC_RN_VOLTS / r_n;
                let ej_j = i_c * (H_PLANCK / (4.0 * std::f64::consts::PI * E_CHARGE));
                let ej_ghz = (ej_j / H_PLANCK) * 1e-9;
                let ec_ghz = (E_CHARGE * E_CHARGE / (2.0 * c_f * H_PLANCK)) * 1e-9;
                let f01_ghz = (8.0 * ej_ghz * ec_ghz).sqrt() - ec_ghz;
                Ok(f01_ghz)
            })
        }
        other => Err(format!(
            "unsupported globalUqSobol benchmark '{other}' (expected 'ishigami', 'bandgap_ptat', 'pcb_zdiff', or 'transmon_f01')"
        )),
    }
}

/// JSON entry point shared by native Tauri IPC and WASM.
pub fn dispatch_json(request_json: &str, backend: &str) -> String {
    let parsed: Result<LiveRequest, _> = serde_json::from_str(request_json);
    let max_resp_bytes = match &parsed {
        Ok(req)
            if matches!(
                req.execution_profile,
                Some(ExecutionProfile::NativeDesktop | ExecutionProfile::NativeSignoff)
            ) =>
        {
            MAX_NATIVE_RESPONSE_BYTES
        }
        _ => MAX_RESPONSE_BYTES,
    };
    let resp = match parsed {
        Ok(req) => dispatch(&req, backend),
        Err(e) => LiveResponse {
            version: KERNEL_PROTOCOL_VERSION.into(),
            request_id: String::new(),
            workspace_id: String::new(),
            backend: backend.into(),
            admitted: false,
            reason: Some(format!("malformed live request JSON: {e}")),
            reference_verified: false,
            provenance: ProvenanceFrame {
                badge: ProvenanceBadge::SimulatedPhysicsModel,
                solver: format!("ep-kernel/{backend}"),
            },
            frame: None,
            data: serde_json::Value::Null,
        },
    };
    let out = serde_json::to_string(&resp)
        .unwrap_or_else(|e| format!(r#"{{"admitted":false,"reason":"serialize error: {e}"}}"#));
    if out.len() > max_resp_bytes {
        return serde_json::json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": resp.request_id,
            "workspaceId": resp.workspace_id,
            "backend": backend,
            "admitted": false,
            "reason": format!("response size {} bytes exceeds {} byte bound", out.len(), max_resp_bytes),
            "referenceVerified": resp.reference_verified,
            "provenance": resp.provenance,
            "frame": null,
            "data": null,
        })
        .to_string();
    }
    out
}

fn dispatch_circuit_dc(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    nodes: &[String],
    elements: &[CircuitElementInput],
) -> LiveResponse {
    let non_ground = nodes.len().saturating_sub(1);
    let v_sources = elements
        .iter()
        .filter(|e| matches!(e, CircuitElementInput::VSource { .. }))
        .count();
    let dec = controller.admit(&AdmissionRequest::Mna {
        nodes: non_ground,
        voltage_sources: v_sources,
    });
    if !dec.admitted {
        return LiveResponse::refused(
            req,
            backend,
            dec.reason,
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    let refs: Vec<&str> = nodes.iter().map(String::as_str).collect();
    let mut nl = Netlist::new(&refs);
    for el in elements {
        match el {
            CircuitElementInput::Resistor { a, b, r, label } => {
                if nl.node_index(a).is_none()
                    || nl.node_index(b).is_none()
                    || !r.is_finite()
                    || *r <= 0.0
                {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("invalid resistor '{label}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
                nl.add_resistor(a, b, *r, label);
            }
            CircuitElementInput::VSource { a, b, v, label } => {
                if nl.node_index(a).is_none() || nl.node_index(b).is_none() || !v.is_finite() {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("invalid voltage source '{label}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
                nl.add_v_source(a, b, *v, label);
            }
            CircuitElementInput::ISource { a, b, i, label } => {
                if nl.node_index(a).is_none() || nl.node_index(b).is_none() || !i.is_finite() {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("invalid current source '{label}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
                nl.add_i_source(a, b, *i, label);
            }
            CircuitElementInput::Mosfet {
                mos_type,
                g,
                d,
                s,
                vth,
                kp,
                lambda,
                label,
            } => {
                if nl.node_index(g).is_none()
                    || nl.node_index(d).is_none()
                    || nl.node_index(s).is_none()
                {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("unknown MOSFET node on '{label}'"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
                let kind = match mos_type.to_lowercase().as_str() {
                    "n" | "nmos" => MosfetType::N,
                    "p" | "pmos" => MosfetType::P,
                    _ => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            format!("unknown MOSFET type '{mos_type}'"),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                };
                nl.add_mosfet(
                    label,
                    g,
                    d,
                    s,
                    MosfetParams::square_law(kind, *vth, *kp, *lambda),
                );
            }
        }
    }

    match solve_dc(&nl, &SolveOptions::default(), controller) {
        Ok(res) => {
            let kcl = ep_circuit::kcl_max_residual(&nl, &res);
            let mut node_map = BTreeMap::new();
            for (idx, name) in nodes.iter().enumerate() {
                let v = res.node_voltages.get(idx).copied().unwrap_or(0.0);
                node_map.insert(name.clone(), v);
            }
            let mut vgs_max = 0.0_f64;
            let mut vgs_max_node: Option<String> = None;
            for el in &nl.elements {
                if el.kind == ElementKind::Mosfet {
                    let vg = res.node_voltages.get(el.nodes[0]).copied().unwrap_or(0.0);
                    let vs = res.node_voltages.get(el.nodes[2]).copied().unwrap_or(0.0);
                    let vgs = (vg - vs).abs();
                    if vgs > vgs_max {
                        vgs_max = vgs;
                        vgs_max_node = Some(el.label.clone());
                    }
                }
            }
            let currents: Vec<f64> = res.device_currents.values().copied().collect();
            let frame = SolverFrame {
                format: SolverFrame::FORMAT.into(),
                frame_id: next_frame_id(),
                t_sim_s: 0.0,
                live: true,
                circuits: vec![CircuitFrame {
                    id: req.workspace_id.clone(),
                    node_voltages: res.node_voltages.clone(),
                    currents,
                    vgs_max,
                    vgs_max_node: vgs_max_node.clone(),
                }],
                thermal: ThermalFrame {
                    grid_max_c: 26.85,
                    tiles: BTreeMap::new(),
                    trace_c: 26.85,
                    junction_c: 26.85,
                    cryo_k: 0.015,
                },
                provenance: ProvenanceFrame {
                    badge: ProvenanceBadge::SimulatedPhysicsModel,
                    solver: format!("ep-kernel/{backend} (ep-circuit::solve_dc)"),
                },
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-circuit::solve_dc",
                Some(frame),
                serde_json::json!({
                    "nodes": node_map,
                    "currents": res.device_currents,
                    "vgsMax": vgs_max,
                    "vgsMaxNode": vgs_max_node,
                    "kclMaxResidual": kcl,
                    "iterations": res.iterations,
                }),
            )
        }
        Err(e) => LiveResponse::refused(
            req,
            backend,
            format!("circuit solve failed: {e}"),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_circuit_corner_eval(
    req: &LiveRequest,
    backend: &str,
    device: &str,
    corner_str: &str,
    temp_c: f64,
    vgs_v: f64,
    vds_v: f64,
    vbs_v_opt: Option<f64>,
    w_um_opt: Option<f64>,
    l_um_opt: Option<f64>,
    seed: Option<u64>,
    resistor_tol: Option<&str>,
    supply_ripple: Option<&str>,
) -> LiveResponse {
    let model_id = match device.trim().to_ascii_lowercase().as_str() {
        "sky130a_nfet" | "sky130_nfet" | "nfet_01v8" => ep_circuit::BsimModelId::Sky130aNfet01v8,
        "sky130a_pfet" | "sky130_pfet" | "pfet_01v8" => ep_circuit::BsimModelId::Sky130aPfet01v8,
        "freepdk45_nfet" | "fp45_nfet" => ep_circuit::BsimModelId::FreePdk45Nfet,
        "freepdk45_pfet" | "fp45_pfet" => ep_circuit::BsimModelId::FreePdk45Pfet,
        "ihp_sg13g2_nmos" | "ihp_sg13g2_nfet" | "sg13_lv_nmos" => {
            ep_circuit::BsimModelId::IhpSg13g2Nfet
        }
        "ihp_sg13g2_pmos" | "ihp_sg13g2_pfet" | "sg13_lv_pmos" => {
            ep_circuit::BsimModelId::IhpSg13g2Pfet
        }
        "asap7_nfet" | "asap7_nmos" => ep_circuit::BsimModelId::Asap7NfetRvt,
        "asap7_pfet" | "asap7_pmos" => ep_circuit::BsimModelId::Asap7PfetRvt,
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!("INSUFFICIENT_MODEL_DATA: unknown device family '{other}'"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let corner = match ep_circuit::ProcessCorner::parse(corner_str) {
        Ok(c) => c,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let profile = ep_circuit::bsim_profile(model_id);
    let w_um = w_um_opt.unwrap_or(profile.w_cal_um);
    let l_um = l_um_opt.unwrap_or(profile.l_cal_um);
    let vbs_v = vbs_v_opt.unwrap_or(0.0);

    // Direct wafer-calibrated BSIM4 path for IHP SG13G2 (no tabulated corner deck).
    if matches!(
        model_id,
        ep_circuit::BsimModelId::IhpSg13g2Nfet | ep_circuit::BsimModelId::IhpSg13g2Pfet
    ) {
        let Some(card) = ep_circuit::bsim4_card_for(model_id) else {
            return LiveResponse::refused(
                req,
                backend,
                "INSUFFICIENT_MODEL_DATA: missing BSIM4 card for IHP SG13G2".into(),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        };
        let is_pmos = matches!(model_id, ep_circuit::BsimModelId::IhpSg13g2Pfet);
        let (vg, vd, vs, vb) = if is_pmos {
            (-vgs_v.abs(), -vds_v.abs(), 0.0, vbs_v)
        } else {
            (vgs_v, vds_v, 0.0, vbs_v)
        };
        let mut inst = ep_circuit::Bsim4Instance::new(w_um * 1e-6, l_um * 1e-6);
        inst.temp_k = temp_c + 273.15;
        let ev = match ep_circuit::eval_bsim4(&card, &inst, vg, vd, vs, vb) {
            Ok(ev) => ev,
            Err(e) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("{e}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        };
        let in_w = if is_pmos {
            (1.5..=2.5).contains(&w_um)
        } else {
            (1.5..=5.5).contains(&w_um)
        };
        let in_l = (0.11..=0.16).contains(&l_um);
        let in_t = (20.0..=35.0).contains(&temp_c);
        let in_vb = vbs_v.abs() < 1e-6;
        let in_corner = corner == ep_circuit::ProcessCorner::Tt;
        let in_envelope = !is_pmos && in_w && in_l && in_t && in_vb && in_corner;
        let validation_tier = if in_envelope {
            "HARDWARE_CALIBRATED"
        } else {
            "MODEL_PREDICTED_PRE_HARDWARE"
        };
        let envelope_flag = if in_envelope {
            "IN_CALIBRATED_ENVELOPE"
        } else {
            "EXTRAPOLATED_OUTSIDE_CAL_ENVELOPE"
        };
        let id_mag = ev.ids_a.abs();
        let cgs_f = ev.cap_matrix_f[0][2].abs();
        let cgd_f = ev.cap_matrix_f[0][1].abs();
        let soa = ep_circuit::bsim_soa_check(profile, vgs_v.abs());
        let frame = SolverFrame {
            format: SolverFrame::FORMAT.into(),
            frame_id: next_frame_id(),
            t_sim_s: 0.0,
            live: true,
            circuits: vec![CircuitFrame {
                id: format!("{}-{}", req.workspace_id, corner.as_str()),
                node_voltages: vec![vb, vg, vd, vs],
                currents: vec![id_mag],
                vgs_max: vgs_v.abs(),
                vgs_max_node: Some(profile.device.to_string()),
            }],
            thermal: ThermalFrame {
                grid_max_c: temp_c,
                tiles: BTreeMap::new(),
                trace_c: temp_c,
                junction_c: temp_c,
                cryo_k: 0.015,
            },
            provenance: ProvenanceFrame {
                badge: ProvenanceBadge::SimulatedPhysicsModel,
                solver: format!("ep-kernel/{backend} (ep-circuit::bsim4_wafer_cal)"),
            },
        };
        return LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-circuit::bsim4_wafer_cal",
            Some(frame),
            serde_json::json!({
                "device": device,
                "pdk": profile.pdk,
                "deviceLabel": card.name,
                "modelSource": "bsim4_wafer_cal",
                "validationTier": validation_tier,
                "envelopeFlag": envelope_flag,
                "corner": corner.as_str(),
                "tempC": temp_c,
                "vgsV": vgs_v,
                "vdsV": vds_v,
                "vbsV": vbs_v,
                "wUm": w_um,
                "lUm": l_um,
                "vthV": ev.vth_v,
                "idA": id_mag,
                "idUa": id_mag * 1e6,
                "gmS": ev.gm_s.abs(),
                "gmUs": ev.gm_s.abs() * 1e6,
                "gdsS": ev.gds_s.abs(),
                "gmbS": ev.gmb_s,
                "cgsF": cgs_f,
                "cgdF": cgd_f,
                "region": if vgs_v.abs() < ev.vth_v { "Subthreshold" } else if vds_v.abs() < ev.vdsat_v { "Linear" } else { "Saturation" },
                "soa": soa.map(|s| serde_json::json!({
                    "status": s.status(),
                    "vgsV": s.vgs_v,
                    "ceilingV": s.ceiling_v,
                    "marginV": s.margin_v,
                    "violated": s.violated,
                    "warn": s.warn,
                })),
                "citation": "IHP GmbH IHP-Open-PDK SG13G2 wafer MDM (Apache-2.0); T=300 K, Vbs=0 V.",
                "envelope": {
                    "tnomC": card.tnom_k - 273.15,
                    "tempMinC": 20.0,
                    "tempMaxC": 35.0,
                    "voltageMinV": 0.0,
                    "voltageMaxV": 1.35,
                },
            }),
        );
    }

    let corner_tbl = match ep_circuit::bsim_corner_table(model_id) {
        Ok(ct) => ct,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let perturbation = match seed {
        Some(s) => match ep_circuit::sample_device_perturbation(model_id, s) {
            Ok(pt) => pt,
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("{err}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        },
        None => ep_circuit::DevicePerturbation::default(),
    };

    let res_tol_norm = resistor_tol.map(|s| s.trim().to_ascii_lowercase());
    let res_tol_class = match res_tol_norm.as_deref() {
        None => None,
        Some("pct_1" | "1%" | "1") => Some(ep_circuit::PassiveToleranceClass::Pct1),
        Some("pct_5" | "5%" | "5") => Some(ep_circuit::PassiveToleranceClass::Pct5),
        Some("pct_10" | "10%" | "10") => Some(ep_circuit::PassiveToleranceClass::Pct10),
        Some(other) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("INSUFFICIENT_MODEL_DATA: unsupported passive tolerance '{other}'"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let ripple_norm = supply_ripple.map(|s| s.trim().to_ascii_lowercase());
    let ripple_class = match ripple_norm.as_deref() {
        None => None,
        Some("pct_5" | "5%" | "5") => Some(ep_circuit::SupplyRippleClass::Pct5),
        Some("pct_10" | "10%" | "10") => Some(ep_circuit::SupplyRippleClass::Pct10),
        Some(other) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("INSUFFICIENT_MODEL_DATA: unsupported supply ripple '{other}'"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let eff_seed = seed.unwrap_or(0);
    let passive_mult = match (seed, res_tol_class) {
        (Some(s), Some(tol)) => ep_circuit::sample_passive_multiplier(tol, s),
        _ => 1.0,
    };
    let supply_mult = match (seed, ripple_class) {
        (Some(s), Some(rip)) => ep_circuit::sample_supply_multiplier(rip, s),
        _ => 1.0,
    };

    let cond = ep_circuit::OperatingCondition::at(corner, temp_c).with_perturbation(perturbation);
    let (vg, vd, vs) = match profile.mosfet_type {
        MosfetType::N => (vgs_v, vds_v, 0.0),
        MosfetType::P => {
            let v_src = vgs_v.max(vds_v);
            (v_src - vgs_v, v_src - vds_v, v_src)
        }
    };

    let op =
        match ep_circuit::bsim_operating_point_at_condition(profile, vg, vd, vs, w_um, l_um, &cond)
        {
            Ok(op) => op,
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("{err}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        };

    let soa = ep_circuit::bsim_soa_check(profile, vgs_v.abs());
    let region_str = format!("{:?}", op.region);
    let frame = SolverFrame {
        format: SolverFrame::FORMAT.into(),
        frame_id: next_frame_id(),
        t_sim_s: 0.0,
        live: true,
        circuits: vec![CircuitFrame {
            id: format!("{}-{}", req.workspace_id, corner.as_str()),
            node_voltages: vec![0.0, vg, vd, vs],
            currents: vec![op.i],
            vgs_max: vgs_v.abs(),
            vgs_max_node: Some(profile.device.to_string()),
        }],
        thermal: ThermalFrame {
            grid_max_c: temp_c,
            tiles: BTreeMap::new(),
            trace_c: temp_c,
            junction_c: temp_c,
            cryo_k: 0.015,
        },
        provenance: ProvenanceFrame {
            badge: ProvenanceBadge::SimulatedPhysicsModel,
            solver: format!("ep-kernel/{backend} (ep-circuit::bsim_multicorner)"),
        },
    };

    let bsim4_wafer_cal = ep_circuit::bsim4_card_for(model_id).and_then(|card| {
        let mut inst = ep_circuit::Bsim4Instance::new(w_um * 1e-6, l_um * 1e-6);
        inst.temp_k = temp_c + 273.15;
        let vb = vbs_v;
        let ev = ep_circuit::eval_bsim4(&card, &inst, vg, vd, vs, vb).ok()?;
        let in_w = (0.40..=1.1).contains(&w_um);
        let in_l = (0.13..=0.18).contains(&l_um);
        let in_t = (20.0..=35.0).contains(&temp_c);
        let in_vb = vbs_v.abs() < 1e-6;
        let in_env = in_w && in_l && in_t && in_vb;
        Some(serde_json::json!({
            "card": card.name,
            "idA": ev.ids_a.abs(),
            "idUa": ev.ids_a.abs() * 1e6,
            "gmS": ev.gm_s.abs(),
            "gdsS": ev.gds_s.abs(),
            "gmbS": ev.gmb_s,
            "vthV": ev.vth_v,
            "vbsV": vbs_v,
            "envelopeFlag": if in_env { "IN_CALIBRATED_ENVELOPE" } else { "EXTRAPOLATED_OUTSIDE_CAL_ENVELOPE" },
            "validationTier": "MODEL_PREDICTED_PRE_HARDWARE",
        }))
    });

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-circuit::bsim_multicorner",
        Some(frame),
        serde_json::json!({
            "device": device,
            "pdk": profile.pdk,
            "deviceLabel": profile.device,
            "corner": corner.as_str(),
            "tempC": temp_c,
            "vgsV": vgs_v,
            "vdsV": vds_v,
            "vbsV": vbs_v,
            "wUm": w_um,
            "lUm": l_um,
            "idA": op.i,
            "idUa": op.i * 1e6,
            "gmS": op.gm,
            "gmUs": op.gm * 1e6,
            "gdsS": op.gds,
            "cgsF": op.cgs,
            "cgdF": op.cgd,
            "region": region_str,
            "bsim4WaferCal": bsim4_wafer_cal,
            "soa": soa.map(|s| serde_json::json!({
                "status": s.status(),
                "vgsV": s.vgs_v,
                "ceilingV": s.ceiling_v,
                "marginV": s.margin_v,
                "violated": s.violated,
                "warn": s.warn,
            })),
            "perturbation": {
                "deltaVthV": perturbation.delta_vth_v,
                "mobilityMult": perturbation.mobility_mult,
                "toxMult": perturbation.tox_mult,
            },
            "seed": seed,
            "effectiveSeed": eff_seed,
            "passiveMultiplier": passive_mult,
            "supplyMultiplier": supply_mult,
            "citation": corner_tbl.citation,
            "envelope": {
                "tnomC": corner_tbl.temp.tnom_c,
                "tempMinC": corner_tbl.temp.temp_min_c,
                "tempMaxC": corner_tbl.temp.temp_max_c,
                "voltageMinV": corner_tbl.temp.voltage_min_v,
                "voltageMaxV": corner_tbl.temp.voltage_max_v,
            },
        }),
    )
}

#[allow(clippy::too_many_arguments)]
fn dispatch_monte_carlo_sweep(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    device_family_str: &str,
    trials: usize,
    seed: u64,
    corner_mode_str: &str,
    nominal_temp_c: f64,
    temp_sigma_c: f64,
    nominal_vdd_v: f64,
    supply_ripple_str: Option<&str>,
    resistor_tol_str: Option<&str>,
    capacitor_tol_str: Option<&str>,
    include_mismatch: bool,
    load_r_ohm: f64,
    load_c_ff: f64,
    clock_mhz: f64,
    max_delay_ps: f64,
    max_power_uw: f64,
    nodes: usize,
    voltage_sources: usize,
    start_trial: usize,
    chunk_size: Option<usize>,
    include_samples: bool,
    max_workers: Option<usize>,
    arena_bytes_override: Option<u64>,
) -> LiveResponse {
    let device_family = match ep_circuit::MonteCarloDeviceFamily::parse(device_family_str) {
        Ok(f) => f,
        Err(msg) => {
            return LiveResponse::refused(
                req,
                backend,
                msg,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };
    let corner_mode = match ep_circuit::CornerSweepMode::parse(corner_mode_str) {
        Ok(m) => m,
        Err(msg) => {
            return LiveResponse::refused(
                req,
                backend,
                msg,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let parse_passive = |opt: Option<&str>,
                         label: &str|
     -> Result<Option<ep_circuit::PassiveToleranceClass>, String> {
        match opt.map(|s| s.trim().to_ascii_lowercase()) {
            None => Ok(None),
            Some(ref s) if s.is_empty() || s == "none" || s == "off" => Ok(None),
            Some(ref s) if s == "pct_1" || s == "1%" || s == "1" => {
                Ok(Some(ep_circuit::PassiveToleranceClass::Pct1))
            }
            Some(ref s) if s == "pct_5" || s == "5%" || s == "5" => {
                Ok(Some(ep_circuit::PassiveToleranceClass::Pct5))
            }
            Some(ref s) if s == "pct_10" || s == "10%" || s == "10" => {
                Ok(Some(ep_circuit::PassiveToleranceClass::Pct10))
            }
            Some(other) => Err(format!(
                "INSUFFICIENT_MODEL_DATA: unsupported {label} '{other}'"
            )),
        }
    };
    let parse_ripple =
        |opt: Option<&str>| -> Result<Option<ep_circuit::SupplyRippleClass>, String> {
            match opt.map(|s| s.trim().to_ascii_lowercase()) {
                None => Ok(None),
                Some(ref s) if s.is_empty() || s == "none" || s == "off" => Ok(None),
                Some(ref s) if s == "pct_5" || s == "5%" || s == "5" => {
                    Ok(Some(ep_circuit::SupplyRippleClass::Pct5))
                }
                Some(ref s) if s == "pct_10" || s == "10%" || s == "10" => {
                    Ok(Some(ep_circuit::SupplyRippleClass::Pct10))
                }
                Some(other) => Err(format!(
                    "INSUFFICIENT_MODEL_DATA: unsupported supply ripple '{other}'"
                )),
            }
        };

    let supply_ripple = match parse_ripple(supply_ripple_str) {
        Ok(v) => v,
        Err(msg) => {
            return LiveResponse::refused(req, backend, msg, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };
    let resistor_tol = match parse_passive(resistor_tol_str, "resistor tolerance") {
        Ok(v) => v,
        Err(msg) => {
            return LiveResponse::refused(req, backend, msg, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };
    let capacitor_tol = match parse_passive(capacitor_tol_str, "capacitor tolerance") {
        Ok(v) => v,
        Err(msg) => {
            return LiveResponse::refused(req, backend, msg, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };

    let (w_nmos_um, w_pmos_um, l_um) = match device_family {
        ep_circuit::MonteCarloDeviceFamily::Sky130a => (1.26, 2.52, 0.15),
        ep_circuit::MonteCarloDeviceFamily::FreePdk45 => (0.10, 0.20, 0.05),
        ep_circuit::MonteCarloDeviceFamily::Asap7 => (0.10, 0.20, 0.021),
    };

    let cfg = ep_circuit::MonteCarloConfig {
        device_family,
        trials,
        seed,
        corner_mode,
        nominal_temp_c,
        temp_sigma_c,
        nominal_vdd_v,
        supply_ripple,
        resistor_tol,
        capacitor_tol,
        include_mismatch,
        load_r_ohm,
        load_c_ff,
        clock_mhz,
        max_delay_ps,
        max_power_uw,
        w_nmos_um,
        w_pmos_um,
        l_um,
        nodes,
        voltage_sources,
        max_workers,
        arena_bytes_override,
    };

    let end_trial = match chunk_size {
        Some(cs) => start_trial.saturating_add(cs).min(trials),
        None => trials,
    };
    // Cap raw per-trial sample payloads to keep live JSON well below the 1 MiB bound.
    let emit_samples = include_samples && end_trial.saturating_sub(start_trial) <= 1_000;

    match ep_circuit::run_monte_carlo_range(
        &cfg,
        controller,
        start_trial,
        end_trial,
        None,
        emit_samples,
    ) {
        Ok(res) => {
            let delay_samples: Vec<f64> = if emit_samples {
                res.trials.iter().map(|t| t.delay_ps).collect()
            } else {
                Vec::new()
            };
            let power_samples: Vec<f64> = if emit_samples {
                res.trials.iter().map(|t| t.power_uw).collect()
            } else {
                Vec::new()
            };
            let pass_flags: Vec<bool> = if emit_samples {
                res.trials.iter().map(|t| t.passed).collect()
            } else {
                Vec::new()
            };

            let frame = SolverFrame {
                format: SolverFrame::FORMAT.into(),
                frame_id: next_frame_id(),
                t_sim_s: 0.0,
                live: true,
                circuits: vec![CircuitFrame {
                    id: format!("{}-mc-{}", req.workspace_id, res.pdk.to_ascii_lowercase()),
                    node_voltages: vec![0.0, nominal_vdd_v],
                    currents: vec![res.power_uw.p50 * 1e-6 / nominal_vdd_v.max(0.1)],
                    vgs_max: nominal_vdd_v,
                    vgs_max_node: Some(format!(
                        "{} Monte Carlo ({} trials)",
                        res.pdk, res.completed_trials
                    )),
                }],
                thermal: ThermalFrame {
                    grid_max_c: nominal_temp_c + 3.0 * temp_sigma_c,
                    tiles: BTreeMap::new(),
                    trace_c: nominal_temp_c,
                    junction_c: nominal_temp_c,
                    cryo_k: 0.015,
                },
                provenance: ProvenanceFrame {
                    badge: ProvenanceBadge::SimulatedPhysicsModel,
                    solver: format!("ep-kernel/{backend} (ep-circuit::monte_carlo)"),
                },
            };

            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-circuit::monte_carlo",
                Some(frame),
                serde_json::json!({
                    "pdk": res.pdk,
                    "seed": res.seed,
                    "totalTrials": res.total_trials,
                    "startTrial": res.start_trial,
                    "endTrial": res.end_trial,
                    "completedTrials": res.completed_trials,
                    "cancelled": res.cancelled,
                    "workersUsed": res.workers_used,
                    "passed": res.passed,
                    "failed": res.failed,
                    "survivalRate": res.survival_rate,
                    "failures": {
                        "soaOverstress": res.failures.soa_overstress,
                        "delayViolation": res.failures.delay_violation,
                        "powerViolation": res.failures.power_violation,
                        "envelopeViolation": res.failures.envelope_violation,
                    },
                    "delayPs": {
                        "min": res.delay_ps.min,
                        "p05": res.delay_ps.p05,
                        "p50": res.delay_ps.p50,
                        "p95": res.delay_ps.p95,
                        "max": res.delay_ps.max,
                        "mean": res.delay_ps.mean,
                        "stdDev": res.delay_ps.std_dev,
                    },
                    "powerUw": {
                        "min": res.power_uw.min,
                        "p05": res.power_uw.p05,
                        "p50": res.power_uw.p50,
                        "p95": res.power_uw.p95,
                        "max": res.power_uw.max,
                        "mean": res.power_uw.mean,
                        "stdDev": res.power_uw.std_dev,
                    },
                    "delayHistogram": res.delay_histogram.iter().map(|b| serde_json::json!({
                        "lo": b.lo,
                        "hi": b.hi,
                        "passCount": b.pass_count,
                        "failCount": b.fail_count,
                    })).collect::<Vec<_>>(),
                    "citation": res.citation,
                    "digestSha256": res.digest_sha256,
                    "delaySamples": delay_samples,
                    "powerSamples": power_samples,
                    "passFlags": pass_flags,
                }),
            )
        }
        Err(err) => LiveResponse::refused(
            req,
            backend,
            format!("{err}"),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}

fn dispatch_sensor_eval(
    req: &LiveRequest,
    backend: &str,
    module_id: Option<&str>,
    environment: &ep_chip::EnvironmentState,
) -> LiveResponse {
    if let Some(id) = module_id {
        match ep_chip::evaluate_sensor(id, environment) {
            Ok(result) => LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "data/reference-library/09_embedded_sensors_actuators.json",
                None,
                serde_json::json!({
                    "moduleCount": ep_chip::ALL_SENSOR_IDS.len(),
                    "result": result,
                }),
            ),
            Err(err) => LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedPhysicsModel,
            ),
        }
    } else {
        match ep_chip::evaluate_all_sensors(environment) {
            Ok(results) => LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "data/reference-library/09_embedded_sensors_actuators.json",
                None,
                serde_json::json!({
                    "moduleCount": results.len(),
                    "results": results,
                }),
            ),
            Err(err) => LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedPhysicsModel,
            ),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_mcu_run(
    req: &LiveRequest,
    backend: &str,
    firmware: &str,
    v_ref_v: f64,
    adc_voltages_v: &[f64],
    gpio_inputs_v: &std::collections::BTreeMap<String, f64>,
    echo_us: u32,
    max_steps: u64,
) -> LiveResponse {
    if !v_ref_v.is_finite() || v_ref_v <= 0.5 || v_ref_v > 5.5 {
        return LiveResponse::refused(
            req,
            backend,
            format!("invalid MCU vRefV {v_ref_v} (expected 0.5..=5.5 V)"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }
    if max_steps == 0 || max_steps > 200_000 {
        return LiveResponse::refused(
            req,
            backend,
            format!("MCU step budget {max_steps} outside 1..=200000"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }

    let program = match ep_chip::compile_board_firmware(firmware) {
        Ok(p) => p,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };

    let mut bus = ep_chip::PeripheralBus::new(ep_chip::DEFAULT_CLOCK_HZ, v_ref_v);
    bus.timer_echo_us = echo_us;
    // Standard on-board peripheral responders (DS18B20 1-Wire, TMP102 I2C, RFID/Flash SPI)
    bus.attach_onewire_device(0xBE, vec![0x90, 0x01, 0x4B, 0x46]);
    bus.attach_i2c_device(0x48, vec![0x19, 0x80]);
    bus.attach_spi_device(0, vec![0xA5, 0x5A]);

    for (ch, &v) in adc_voltages_v.iter().take(8).enumerate() {
        if let Err(err) = bus.set_adc_voltage(ch, v) {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    }
    for (pin_key, &v) in gpio_inputs_v {
        let pin = match pin_key.parse::<usize>() {
            Ok(p) => p,
            Err(_) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("invalid GPIO pin key '{pin_key}'"),
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        };
        if let Err(err) = bus.apply_gpio_voltage(pin, v) {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    }
    bus.tick(u64::from(bus.debounce_cycles));

    let mut core = ep_chip::McuCore::new(&program, bus);
    let report = match core.run(max_steps) {
        Ok(r) => r,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };

    let report_json = serde_json::to_value(&report).unwrap_or_else(|_| serde_json::json!({}));
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-chip::peripherals (standalone RV32IM MMIO MCU bus)",
        None,
        report_json,
    )
}

#[allow(clippy::too_many_arguments)]
fn dispatch_yield_report(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    device_family_str: &str,
    trials: usize,
    seed: u64,
    corner_mode_str: &str,
    nominal_temp_c: f64,
    temp_sigma_c: f64,
    nominal_vdd_v: f64,
    supply_ripple_str: Option<&str>,
    resistor_tol_str: Option<&str>,
    capacitor_tol_str: Option<&str>,
    max_delay_ps: f64,
    radix: u32,
    min_noise_margin_v: f64,
    trace_temp_c: Option<f64>,
    pcb_temp_c: Option<f64>,
    junction_temp_c: Option<f64>,
    cryo_load_w: Option<f64>,
    uncalibrated_components: &[String],
    lab_scope: Option<&str>,
    drc_lvs_violations: Option<u32>,
    soc_max_power_w: Option<f64>,
    soc_power_budget_w: Option<f64>,
    pcb_si_pi_violations: Option<u32>,
    qec_physical_error_rate: Option<f64>,
    qec_threshold_rate: Option<f64>,
    active_design: Option<&ep_core::ActiveDesignSpec>,
    verified_calibration_sha256: Option<&str>,
) -> LiveResponse {
    for (name, val) in [
        ("socMaxPowerW", soc_max_power_w),
        ("socPowerBudgetW", soc_power_budget_w),
        ("qecPhysicalErrorRate", qec_physical_error_rate),
        ("qecThresholdRate", qec_threshold_rate),
    ] {
        if let Some(v) = val {
            if !v.is_finite() || v < 0.0 {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("{name} must be finite and >= 0 (got {v})"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }
    }
    let device_family = match ep_circuit::MonteCarloDeviceFamily::parse(device_family_str) {
        Ok(f) => f,
        Err(msg) => {
            return LiveResponse::refused(req, backend, msg, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };
    let corner_mode = match ep_circuit::CornerSweepMode::parse(corner_mode_str) {
        Ok(m) => m,
        Err(msg) => {
            return LiveResponse::refused(req, backend, msg, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };
    let parse_ripple = |opt: Option<&str>| -> Option<ep_circuit::SupplyRippleClass> {
        match opt.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("pct_10" | "10%" | "10") => Some(ep_circuit::SupplyRippleClass::Pct10),
            Some("none" | "off" | "") => None,
            _ => Some(ep_circuit::SupplyRippleClass::Pct5),
        }
    };
    let parse_passive = |opt: Option<&str>| -> Option<ep_circuit::PassiveToleranceClass> {
        match opt.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("pct_1" | "1%" | "1") => Some(ep_circuit::PassiveToleranceClass::Pct1),
            Some("pct_10" | "10%" | "10") => Some(ep_circuit::PassiveToleranceClass::Pct10),
            Some("none" | "off" | "") => None,
            _ => Some(ep_circuit::PassiveToleranceClass::Pct5),
        }
    };
    let supply_ripple = parse_ripple(supply_ripple_str);
    let resistor_tol = parse_passive(resistor_tol_str);
    let capacitor_tol = parse_passive(capacitor_tol_str);

    let (w_nmos_um, w_pmos_um, l_um) = match device_family {
        ep_circuit::MonteCarloDeviceFamily::Sky130a => (1.26, 2.52, 0.15),
        ep_circuit::MonteCarloDeviceFamily::FreePdk45 => (0.10, 0.20, 0.05),
        ep_circuit::MonteCarloDeviceFamily::Asap7 => (0.10, 0.20, 0.021),
    };

    let mut effective_uncalibrated: Vec<String> = uncalibrated_components.to_vec();
    if let Some(design) = active_design {
        for dev in &design.devices {
            if !dev.calibrated && !effective_uncalibrated.contains(&dev.component_id) {
                effective_uncalibrated.push(dev.component_id.clone());
            }
        }
    }

    // Fail-closed negative control (TODO V3-013): n == 0 returns UNKNOWN (INSUFFICIENT_MODEL_DATA), never 100%.
    if trials == 0 {
        let corners_zero = match corner_mode {
            ep_circuit::CornerSweepMode::AllCorners => vec!["SS".into(), "TT".into(), "FF".into()],
            ep_circuit::CornerSweepMode::Fixed(c) => vec![c.as_str().into()],
        };
        let env_zero = ep_core::TestedEnvelope {
            pdk: device_family_str.to_string(),
            corners: corners_zero,
            temp_min_c: nominal_temp_c,
            temp_max_c: nominal_temp_c,
            vdd_nominal_v: nominal_vdd_v,
            supply_ripple_pct: supply_ripple.map(|r| r.rel_3sigma() * 100.0).unwrap_or(0.0),
            seed,
        };
        let scope = lab_scope
            .map(ep_core::LabScope::parse)
            .unwrap_or_else(|| ep_core::LabScope::parse(&req.workspace_id));
        let report = ep_core::unknown_insufficient_data_report(
            env_zero,
            scope,
            "INSUFFICIENT_MODEL_DATA: zero Monte Carlo trials (n == 0) cannot establish build confidence",
            effective_uncalibrated,
        );
        return LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-core::yield_report (multi-domain Wilson 95% CI)",
            None,
            serde_json::to_value(&report).unwrap_or_else(|_| serde_json::json!({})),
        );
    }

    let cfg = ep_circuit::MonteCarloConfig {
        device_family,
        trials,
        seed,
        corner_mode,
        nominal_temp_c,
        temp_sigma_c,
        nominal_vdd_v,
        supply_ripple,
        resistor_tol,
        capacitor_tol,
        include_mismatch: true,
        max_delay_ps,
        w_nmos_um,
        w_pmos_um,
        l_um,
        ..ep_circuit::MonteCarloConfig::default()
    };

    let mc = match ep_circuit::run_monte_carlo_range(&cfg, controller, 0, trials, None, true) {
        Ok(r) => r,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let mut records = Vec::with_capacity(mc.trials.len());
    for t in &mc.trials {
        let mut flags = Vec::new();
        let corner_str = t.corner.as_str();

        let v_scale = if nominal_vdd_v > 1e-9 {
            t.vdd_v / nominal_vdd_v
        } else {
            1.0
        };
        let default_soa_v = match device_family {
            ep_circuit::MonteCarloDeviceFamily::Sky130a => 1.95,
            ep_circuit::MonteCarloDeviceFamily::FreePdk45 => 1.20,
            ep_circuit::MonteCarloDeviceFamily::Asap7 => 0.85,
        };
        if let Some(design) = active_design.filter(|d| !d.devices.is_empty()) {
            for dev in &design.devices {
                let v_nom_dev = dev.v_stress_v.unwrap_or(nominal_vdd_v);
                let v_trial_dev = v_nom_dev * v_scale;
                let soa_lim = dev.soa_limit_v.unwrap_or(default_soa_v);
                if v_trial_dev > soa_lim {
                    flags.push(ep_core::TrialFailureFlag {
                        domain: ep_core::FailureDomain::Sky130SoaOverstress,
                        component_id: dev.component_id.clone(),
                        node_id: dev.net_id.clone(),
                        corner: corner_str.into(),
                        margin_shortfall: v_trial_dev - soa_lim,
                        unit: "V".into(),
                    });
                }
            }
        } else if t.soa_failed {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::Sky130SoaOverstress,
                component_id: "MN_Q4".into(),
                node_id: "vdd_rail".into(),
                corner: corner_str.into(),
                margin_shortfall: (t.vdd_v - 1.95).max(0.0),
                unit: "V".into(),
            });
        }
        if let Some(design) = active_design {
            for tr in &design.traces {
                let base_ampacity = tr.ampacity_limit_a.unwrap_or_else(|| {
                    ep_core::ipc2221_copper_ampacity_a(tr.width_mm, tr.thickness_um, 30.0)
                });
                let temp_derate = (1.0 - 0.003 * (t.temp_c - 25.0)).clamp(0.4, 1.2);
                let ampacity_trial = (base_ampacity * temp_derate).max(1e-6);
                let current_trial = tr.current_a * v_scale;
                if current_trial > ampacity_trial {
                    flags.push(ep_core::TrialFailureFlag {
                        domain: ep_core::FailureDomain::CopperFusing,
                        component_id: tr.trace_id.clone(),
                        node_id: tr.net_id.clone(),
                        corner: corner_str.into(),
                        margin_shortfall: current_trial - ampacity_trial,
                        unit: "A".into(),
                    });
                }
            }
        }
        if t.delay_failed {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::TimingSetupViolation,
                component_id: "Q4_INV_PATH".into(),
                node_id: "vout_q4".into(),
                corner: corner_str.into(),
                margin_shortfall: (t.delay_ps - max_delay_ps).max(0.0),
                unit: "ps".into(),
            });
        }

        // Multi-radix noise-margin collapse check (sealed 03/08 vault).
        let ripple_noise_v = (t.vdd_v - nominal_vdd_v).abs();
        match ep_logic::radix::evaluate_noise_margin_collapse(
            radix,
            t.vdd_v,
            ripple_noise_v,
            min_noise_margin_v,
            "Q4_THRESH_DET",
            "vout_q4",
            corner_str,
        ) {
            Ok(Some(f)) => flags.push(f),
            Ok(None) => {}
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    err,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }

        // Thermal & cryogenic multi-domain checks (sealed 06 vault).
        let dt_trial = t.temp_c - nominal_temp_c;
        let t_trace = trace_temp_c.map(|base| base + dt_trial);
        let t_pcb = pcb_temp_c.map(|base| base + dt_trial);
        let t_junc = junction_temp_c.map(|base| base + dt_trial);
        match ep_thermal::evaluate_multidomain_thermal_flags(
            t_trace,
            "RAIL_VDD",
            t_pcb,
            "PCB_FR4",
            t_junc,
            "DIE_SI",
            cryo_load_w,
            "CRYO_MX_15MK",
            corner_str,
        ) {
            Ok(mut tf) => flags.append(&mut tf),
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    err,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }

        if let Some(v_count) = drc_lvs_violations.filter(|&c| c > 0) {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::SiliconDrcLvsViolation,
                component_id: "SILICON_LAYOUT".into(),
                node_id: "drc_lvs_check".into(),
                corner: corner_str.into(),
                margin_shortfall: f64::from(v_count),
                unit: "violations".into(),
            });
        }

        if let (Some(p_nom), Some(p_budget)) = (soc_max_power_w, soc_power_budget_w) {
            let v_ratio = if nominal_vdd_v > 0.0 {
                t.vdd_v / nominal_vdd_v
            } else {
                1.0
            };
            let p_trial = p_nom * v_ratio * v_ratio * (1.0 + (dt_trial * 0.002).max(-0.2));
            if p_trial > p_budget {
                flags.push(ep_core::TrialFailureFlag {
                    domain: ep_core::FailureDomain::ChipSocDvfsThermalViolation,
                    component_id: "SOC_TILE_ARRAY".into(),
                    node_id: "dvfs_power_rail".into(),
                    corner: corner_str.into(),
                    margin_shortfall: p_trial - p_budget,
                    unit: "W".into(),
                });
            }
        }

        if let Some(pcb_v) = pcb_si_pi_violations.filter(|&c| c > 0) {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::PcbSiPiDrcViolation,
                component_id: "PCB_STACKUP".into(),
                node_id: "si_pi_net".into(),
                corner: corner_str.into(),
                margin_shortfall: f64::from(pcb_v),
                unit: "violations".into(),
            });
        }

        if let Some(p_phys) = qec_physical_error_rate {
            let p_th = qec_threshold_rate.unwrap_or(0.01);
            let p_trial = p_phys * (1.0 + (dt_trial / 300.0).max(-0.2));
            if p_trial >= p_th {
                flags.push(ep_core::TrialFailureFlag {
                    domain: ep_core::FailureDomain::QuantumQecLogicalThreshold,
                    component_id: "QPU_SURFACE_PATCH".into(),
                    node_id: "logical_qec_patch".into(),
                    corner: corner_str.into(),
                    margin_shortfall: (p_trial - p_th).max(1e-6),
                    unit: "p_err".into(),
                });
            }
        }

        records.push(ep_core::TrialDomainRecord {
            evaluated_domains: Vec::new(),
            trial_index: t.index,
            flags,
        });
    }

    let corners = match corner_mode {
        ep_circuit::CornerSweepMode::AllCorners => vec!["SS".into(), "TT".into(), "FF".into()],
        ep_circuit::CornerSweepMode::Fixed(c) => vec![c.as_str().into()],
    };
    let envelope = ep_core::TestedEnvelope {
        pdk: mc.pdk.clone(),
        corners,
        temp_min_c: (nominal_temp_c - 3.0 * temp_sigma_c).max(-40.0),
        temp_max_c: (nominal_temp_c + 3.0 * temp_sigma_c).min(125.0),
        vdd_nominal_v: nominal_vdd_v,
        supply_ripple_pct: supply_ripple.map(|r| r.rel_3sigma() * 100.0).unwrap_or(0.0),
        seed,
    };

    let resolved_scope = lab_scope
        .map(ep_core::LabScope::parse)
        .unwrap_or_else(|| ep_core::LabScope::parse(&req.workspace_id));
    let mut report = match ep_core::aggregate_yield_report_for_lab(
        trials,
        &records,
        &[],
        &effective_uncalibrated,
        envelope,
        resolved_scope,
    ) {
        Ok(r) => r,
        Err(err) => {
            return LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };

    report.physics_build_success.validation_tier =
        ep_core::resolve_validation_tier(verified_calibration_sha256);
    if report.conditional_simulated_yield.status == ep_core::YieldStatus::Unknown {
        report.physics_build_success.predicted_build_success_pct = 0.0;
        report.physics_build_success.wilson_95_lower_pct = 0.0;
        report.physics_build_success.wilson_95_upper_pct = 0.0;
        report.physics_build_success.wilson_95_half_width_pct = 0.0;
    }

    let report_json = serde_json::to_value(&report).unwrap_or_else(|_| serde_json::json!({}));
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-core::yield_report (multi-domain Wilson 95% CI)",
        None,
        report_json,
    )
}

#[allow(clippy::too_many_arguments)]
fn dispatch_thermal_step(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    cols: usize,
    rows: usize,
    dt_s: f64,
    steps: usize,
    power_w: f64,
    drive_power_w: f64,
    dx_m_opt: Option<f64>,
    thickness_m_opt: Option<f64>,
    rho_cp_opt: Option<f64>,
    k_w_mk_opt: Option<f64>,
    t_amb_k_opt: Option<f64>,
    h_w_m2k_opt: Option<f64>,
) -> LiveResponse {
    let dx_m = dx_m_opt.unwrap_or(4e-4);
    let thickness_m = thickness_m_opt.unwrap_or(5e-4);
    let rho_cp_j_m3k = rho_cp_opt.unwrap_or(2329.0 * 700.0);
    let k_w_mk = k_w_mk_opt.unwrap_or(148.0);
    let t_amb_k = t_amb_k_opt.unwrap_or(300.0);
    let h_w_m2k = h_w_m2k_opt.unwrap_or(40.0);

    if !dt_s.is_finite()
        || dt_s <= 0.0
        || !power_w.is_finite()
        || power_w < 0.0
        || !drive_power_w.is_finite()
        || drive_power_w < 0.0
        || !dx_m.is_finite()
        || dx_m <= 0.0
        || !thickness_m.is_finite()
        || thickness_m <= 0.0
        || !rho_cp_j_m3k.is_finite()
        || rho_cp_j_m3k <= 0.0
        || !k_w_mk.is_finite()
        || k_w_mk <= 0.0
        || !t_amb_k.is_finite()
        || t_amb_k <= 0.0
        || !h_w_m2k.is_finite()
        || h_w_m2k < 0.0
        || steps == 0
        || steps > 2000
    {
        return LiveResponse::refused(
            req,
            backend,
            "invalid thermal step parameters".into(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    let mut grid = match ThermalGrid2D::new(
        cols,
        rows,
        dx_m,
        thickness_m,
        rho_cp_j_m3k,
        k_w_mk,
        t_amb_k,
        h_w_m2k,
        BoundaryMode::DirichletAmbient,
        Scheme::BackwardEuler,
        controller,
    ) {
        Ok(g) => g,
        Err(dec) => {
            return LiveResponse::refused(
                req,
                backend,
                dec.reason,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };
    let mut p = vec![0.0; cols * rows];
    p[(rows / 2) * cols + (cols / 2)] = power_w;
    grid.power_w = Some(p);
    for _ in 0..steps {
        grid.step(dt_s);
    }
    let max_k = grid.temp.iter().copied().fold(300.0_f64, f64::max);
    let max_c = max_k - 273.15;

    let cryo_spec = match verified_cryostat() {
        Ok(s) => s,
        Err(e) => {
            return LiveResponse::refused(req, backend, e, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };
    let mut cryo = match DilutionCryostat::new(
        cryo_spec,
        DilutionCryostat::C_TH_DEFAULT,
        DilutionCryostat::FLOOR_K_DEFAULT,
        DilutionCryostat::INITIAL_K_DEFAULT,
    ) {
        Ok(c) => c,
        Err(e) => {
            return LiveResponse::refused(req, backend, e, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };
    for _ in 0..steps {
        let _ = cryo.step(drive_power_w, dt_s);
    }
    let cryo_k = cryo.temp_k();
    let cryo_quenched =
        cryo_k >= 1.2 || drive_power_w > cryo.cooling_power_w(DilutionCryostat::FLOOR_K_DEFAULT);

    let frame = SolverFrame {
        format: SolverFrame::FORMAT.into(),
        frame_id: next_frame_id(),
        t_sim_s: dt_s * (steps as f64),
        live: true,
        circuits: Vec::new(),
        thermal: ThermalFrame {
            grid_max_c: max_c,
            tiles: BTreeMap::new(),
            trace_c: max_c,
            junction_c: max_c,
            cryo_k,
        },
        provenance: ProvenanceFrame {
            badge: ProvenanceBadge::SimulatedPhysicsModel,
            solver: format!("ep-kernel/{backend} (ep-thermal::ThermalGrid2D+Cryo)"),
        },
    };
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-thermal::ThermalGrid2D+Cryo",
        Some(frame),
        serde_json::json!({
            "cols": cols,
            "rows": rows,
            "steps": steps,
            "dxM": dx_m,
            "thicknessM": thickness_m,
            "rhoCpJM3k": rho_cp_j_m3k,
            "kWMk": k_w_mk,
            "tAmbK": t_amb_k,
            "hWM2k": h_w_m2k,
            "gridMaxC": max_c,
            "cryoK": cryo_k,
            "quenched": cryo_quenched,
        }),
    )
}

fn dispatch_logic_analyze(
    req: &LiveRequest,
    backend: &str,
    radix_val: u32,
    gate: &str,
) -> LiveResponse {
    if let Err(e) = RadixConstants::embedded() {
        return LiveResponse::refused(
            req,
            backend,
            format!("radix reference error: {e}"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }
    let radix = match Radix::new(radix_val) {
        Ok(r) => r,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                e,
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };
    let kind = match gate.to_uppercase().as_str() {
        "AND" => ComponentKind::And,
        "OR" => ComponentKind::Or,
        "NAND" => ComponentKind::Nand,
        "NOR" => ComponentKind::Nor,
        "XOR" => ComponentKind::Xor,
        "NOT" => ComponentKind::Not,
        _ => {
            return LiveResponse::refused(
                req,
                backend,
                format!("unsupported logic gate '{gate}'"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    };
    let tt = truth_table(kind, radix, &|inputs: &[u8], r: Radix| {
        let r_u8 = r.get() as u8;
        let out = match kind {
            ComponentKind::And => inputs.iter().copied().min().unwrap_or(0),
            ComponentKind::Or => inputs.iter().copied().max().unwrap_or(0),
            ComponentKind::Nand => (r_u8 - 1) - inputs.iter().copied().min().unwrap_or(0),
            ComponentKind::Nor => (r_u8 - 1) - inputs.iter().copied().max().unwrap_or(0),
            ComponentKind::Xor => {
                (inputs.iter().map(|&d| u32::from(d)).sum::<u32>() % r.get()) as u8
            }
            ComponentKind::Not => (r_u8 - 1) - inputs.first().copied().unwrap_or(0),
            _ => 0,
        };
        vec![("y", LogicValue::Digit(out))]
    });
    let nominal_margin_v = 1.8 / (2.0 * f64::from(radix.get() - 1));
    let rows: Vec<serde_json::Value> = tt
        .rows
        .iter()
        .map(|row| {
            let outputs: Vec<serde_json::Value> = row
                .got
                .iter()
                .map(|(port, val)| serde_json::json!({ "port": port, "value": val }))
                .collect();
            serde_json::json!({
                "inputs": row.inputs,
                "outputs": outputs,
                "ok": row.ok,
            })
        })
        .collect();
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-logic::truth_table",
        None,
        serde_json::json!({
            "radix": radix.get(),
            "gate": gate.to_uppercase(),
            "radixEconomy": radix_economy(radix.get()),
            "nominalNoiseMarginV": nominal_margin_v,
            "rowCount": rows.len(),
            "rows": rows,
        }),
    )
}

fn dispatch_logic_alu(req: &LiveRequest, backend: &str, family: &str) -> LiveResponse {
    let alu_family = match family.to_lowercase().as_str() {
        "binary" => AluFamily::Binary,
        "balanced_ternary" | "ternary" => AluFamily::TernaryBalanced,
        "unbalanced_ternary" => AluFamily::TernaryUnbalanced,
        "q4" => AluFamily::Q4,
        _ => {
            return LiveResponse::refused(
                req,
                backend,
                format!("unsupported ALU family '{family}'"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    };
    let lib = match cached_timing_library() {
        Ok(l) => l,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                e,
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };
    let cond = Conditions {
        load_ff: 15.0,
        slew_ps: 100.0,
        corner: OperatingCorner::sky130_nominal(),
    };
    let mut composer = match AluComposer::new(
        lib,
        cond,
        Footprint::custom(20.0, 20.0, 2.0),
        "2026-11-24T00:00:00Z",
    ) {
        Ok(c) => c,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                e.to_string(),
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };
    match composer.compose(alu_family) {
        Ok(id) => {
            let reg = composer.registry();
            let pkg = reg.get(&id);
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedArchitecturalModel,
                "ep-logic::AluComposer",
                None,
                serde_json::json!({
                    "icId": id,
                    "radix": alu_family.radix(),
                    "width": alu_family.width(),
                    "radixEconomy": alu_family.radix_economy(),
                    "verified": pkg.is_some(),
                    "pinCount": pkg.map(|p| p.pins.len()).unwrap_or(0),
                }),
            )
        }
        Err(e) => LiveResponse::refused(
            req,
            backend,
            e.to_string(),
            ProvenanceBadge::SimulatedArchitecturalModel,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_chip_step(
    req: &LiveRequest,
    backend: &str,
    program_words: &[u32],
    max_cycles: usize,
    m: u64,
    n: u64,
    k: u64,
    tile_temps_c: &[f64],
) -> LiveResponse {
    let mut cpu = TwinCpu::new(4096, 0);
    if !program_words.is_empty() {
        cpu.load(program_words, 0);
    }
    let mut steps = 0usize;
    let limit = max_cycles.min(1024);
    for _ in 0..limit {
        match cpu.step() {
            Ok(Some(_)) => steps += 1,
            Ok(None) => break,
            Err(e) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("RV32IM step error: {e}"),
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    }

    let soc = match compare_architectures(m.max(1), n.max(1), k.max(1), &CompareOptions::default())
    {
        Ok(c) => c,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("SoC compare error: {e}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };

    let temps = if tile_temps_c.is_empty() {
        vec![65.0]
    } else {
        tile_temps_c.to_vec()
    };
    let dvfs_ev = DvfsController::new(1800.0, 600.0).and_then(|mut d| d.step(&temps));
    let (dvfs_action, freq_before_mhz, freq_after_mhz, t_junction_c) = match dvfs_ev {
        Ok(ev) => (
            format!("{:?}", ev.action),
            ev.freq_before_mhz,
            ev.freq_after_mhz,
            ev.t_junction_c,
        ),
        Err(e) => (format!("Error({e})"), 1800.0, 1800.0, temps[0]),
    };

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-chip::TwinCpu+Soc+Dvfs",
        None,
        serde_json::json!({
            "stepsExecuted": steps,
            "pc": cpu.pc(),
            "cycles": cpu.cycles(),
            "regs": cpu.regs_u32(),
            "soc": {
                "unifiedInt8Cycles": soc.unified_int8.total_cycles,
                "discreteInt8Cycles": soc.discrete_int8.total_cycles,
                "unifiedQ4Cycles": soc.unified_q4.total_cycles,
                "discreteQ4Cycles": soc.discrete_q4.total_cycles,
                "unifiedBandwidthGBps": soc.unified_int8.bandwidth_gbps,
                "discreteBandwidthGBps": soc.discrete_int8.bandwidth_gbps,
                "unifiedHotspotC": soc.unified_int8.hotspot_c,
                "discreteHotspotC": soc.discrete_int8.hotspot_c,
                "cycleReductionPct": soc.delta.cycle_reduction_pct,
                "energyReductionPct": soc.delta.energy_reduction_pct,
                "q4BandwidthGainPct": soc.delta.q4_bandwidth_gain_pct,
            },
            "dvfsAction": dvfs_action,
            "dvfs": {
                "action": dvfs_action,
                "freqBeforeMhz": freq_before_mhz,
                "freqAfterMhz": freq_after_mhz,
                "tJunctionC": t_junction_c,
            },
        }),
    )
}

fn dispatch_chip_gpu(
    req: &LiveRequest,
    backend: &str,
    lanes: usize,
    warp_width: usize,
    seed: u32,
    divergent_mod: usize,
) -> LiveResponse {
    if lanes == 0 || lanes > 2048 {
        return LiveResponse::refused(
            req,
            backend,
            format!("SIMT GPU launch refused: lanes={lanes} must be in 1..=2048"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }
    let mut cfg = GpuConfig::new();
    cfg.warp_width = warp_width;
    let scheduler = match WarpScheduler::new(cfg) {
        Ok(s) => s,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("SIMT GPU config refused: {e}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };
    let inputs: Vec<i64> = (0..lanes)
        .map(|i| {
            ((i as u64)
                .wrapping_mul(2654435761)
                .wrapping_add(u64::from(seed))
                % 256) as i64
        })
        .collect();
    let res = match scheduler.run_kernel(lanes, &inputs, |lane, val| {
        let took_branch =
            divergent_mod > 0 && (lane + (seed as usize)).is_multiple_of(divergent_mod);
        LaneOutcome {
            value: if took_branch { val * 2 + 1 } else { val + 1 },
            took_branch,
        }
    }) {
        Ok(r) => r,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("SIMT GPU execution error: {e}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-chip::WarpScheduler",
        None,
        serde_json::json!({
            "lanes": lanes,
            "warpWidth": warp_width,
            "seed": seed,
            "divergentMod": divergent_mod,
            "cycles": res.cycles,
            "divergenceEvents": res.divergence_events,
            "occupancy": res.occupancy,
            "switchingEvents": res.switching_events,
            "dynamicPowerW": res.dynamic_power_w,
            "warpCount": res.warps.len(),
            "sampleValues": res.results.iter().take(8).map(|r| r.value).collect::<Vec<_>>(),
        }),
    )
}

fn dispatch_chip_tpu(
    req: &LiveRequest,
    backend: &str,
    mode: &str,
    m: usize,
    n: usize,
    k: usize,
    grid_p: usize,
) -> LiveResponse {
    if m == 0 || n == 0 || k == 0 || m > 64 || n > 64 || k > 64 {
        return LiveResponse::refused(
            req,
            backend,
            format!("TPU GEMM dimensions refused: M={m}, N={n}, K={k} must be in 1..=64"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }
    let mut cfg = TpuConfig::educational();
    cfg.grid_p = grid_p;
    let tpu = match SystolicTpu::new(cfg) {
        Ok(t) => t,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("TPU config refused: {e}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };
    match mode.to_lowercase().as_str() {
        "int8" => {
            let a: Vec<f64> = (0..m * k)
                .map(|i| (((i * 7 + 3) % 15) as f64) - 7.0)
                .collect();
            let b: Vec<f64> = (0..k * n)
                .map(|i| (((i * 5 + 1) % 11) as f64) - 5.0)
                .collect();
            let res = match tpu.matmul_int8(&a, m, k, &b, n, &QdqScales::unity()) {
                Ok(r) => r,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("TPU INT8 GEMM error: {e}"),
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    )
                }
            };
            let checksum: i64 = res.c_i32.iter().map(|&v| i64::from(v)).sum();
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedArchitecturalModel,
                "ep-chip::SystolicTpu::int8",
                None,
                serde_json::json!({
                    "mode": "int8",
                    "m": m,
                    "n": n,
                    "k": k,
                    "gridP": grid_p,
                    "cycles": res.cycles,
                    "tiles": res.tiles,
                    "utilization": res.utilization,
                    "macOps": res.mac_ops,
                    "dynamicPowerW": res.dynamic_power_w.0,
                    "checksum": checksum,
                    "sampleOutputs": res.c_i32.iter().take(8).copied().collect::<Vec<_>>(),
                    "tileActivity": res.tiles_telemetry.iter().map(|t| t.mac_activity).collect::<Vec<_>>(),
                }),
            )
        }
        "q4" => {
            let table = match Q4DequantTable::from_multiradix_json(include_str!(
                "../../../data/reference-library/03_multiradix_logic_baselines.json"
            )) {
                Ok(t) => t,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("Q4 dequant table error: {e}"),
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    )
                }
            };
            let a: Vec<u8> = (0..m * k).map(|i| ((i * 3 + 1) % 4) as u8).collect();
            let b: Vec<u8> = (0..k * n).map(|i| ((i * 5 + 2) % 4) as u8).collect();
            let res = match tpu.matmul_q4(&a, m, k, &b, n, &table) {
                Ok(r) => r,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("TPU Q4 GEMM error: {e}"),
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    )
                }
            };
            let checksum: i64 = res.c_i32.iter().map(|&v| i64::from(v)).sum();
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedArchitecturalModel,
                "ep-chip::SystolicTpu::q4",
                None,
                serde_json::json!({
                    "mode": "q4",
                    "m": m,
                    "n": n,
                    "k": k,
                    "gridP": grid_p,
                    "computeCycles": res.compute_cycles,
                    "dequantCycles": res.dequant_cycles,
                    "cycles": res.total_cycles,
                    "tiles": res.tiles,
                    "utilization": res.utilization,
                    "macOps": res.mac_ops,
                    "dynamicPowerW": res.dynamic_power_w.0,
                    "checksum": checksum,
                    "sampleOutputs": res.c_i32.iter().take(8).copied().collect::<Vec<_>>(),
                    "sampleDigits": res.c_digit.iter().take(8).copied().collect::<Vec<_>>(),
                    "sampleVoltagesV": res.c_voltage_v.iter().take(8).copied().collect::<Vec<_>>(),
                    "tileActivity": res.tiles_telemetry.iter().map(|t| t.mac_activity).collect::<Vec<_>>(),
                }),
            )
        }
        other => LiveResponse::refused(
            req,
            backend,
            format!("unsupported TPU mode '{other}' (expected 'int8' or 'q4')"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        ),
    }
}

fn dispatch_quantum_qasm(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    qasm: &str,
    seed: u32,
    readout_fidelity: f64,
    noise_cfg: Option<&QasmNoiseConfig>,
) -> LiveResponse {
    let prog = match parse_qasm(qasm) {
        Ok(p) => p,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("QASM parse error: {e}"),
                ProvenanceBadge::SimulatedNoisyQuantum,
            )
        }
    };
    let has_noise_override = noise_cfg.is_some();
    match run_qasm_with_noise(&prog, controller, seed, readout_fidelity, noise_cfg) {
        Ok(res) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedNoisyQuantum,
            "ep-quantum::run_qasm",
            None,
            serde_json::json!({
                "nQubits": prog.n_qubits,
                "nClassical": prog.n_classical,
                "statementCount": prog.statements.len(),
                "bits": res.classical_bits,
                "measurements": res.measurements,
                "cycles": res.cycles,
                "gateCycles": res.gate_cycles,
                "purity": res.purity,
                "preMeasurementPurity": res.pre_measurement_purity,
                "leakageProbability": res.leakage_probability,
                "noiseApplied": has_noise_override,
                "blochVectors": res.bloch_vectors,
                "pulseFidelities": res.pulse_fidelities,
                "badge": res.badge,
            }),
        ),
        Err(e) => LiveResponse::refused(req, backend, e, ProvenanceBadge::SimulatedNoisyQuantum),
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_quantum_hybrid(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    program: &str,
    n_qubits: usize,
    clock_mhz: f64,
    drive_power_w: f64,
    seed: u32,
    readout_fidelity: Option<f64>,
) -> LiveResponse {
    let (control_program, resolved_qubits) = match program.to_lowercase().as_str() {
        "feedback" => (feedback_control_program(), if n_qubits == 0 { 2 } else { n_qubits }),
        "bell" => (bell_control_program(), if n_qubits == 0 { 2 } else { n_qubits }),
        "ghz" => match ghz_control_program(n_qubits) {
            Ok(p) => (p, n_qubits),
            Err(e) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("Hybrid GHZ program refused: {e:?}"),
                    ProvenanceBadge::SimulatedNoisyQuantum,
                )
            }
        },
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!(
                    "unsupported hybrid control program '{other}' (expected 'feedback', 'bell', or 'ghz')"
                ),
                ProvenanceBadge::SimulatedNoisyQuantum,
            )
        }
    };
    let cfg = HybridConfig {
        control_program,
        clock_mhz,
        seed,
        readout_fidelity,
        drive_power_w,
        n_qubits: resolved_qubits,
    };
    match run_hybrid(&cfg, controller) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedNoisyQuantum,
            "ep-quantum::hybrid::run_hybrid",
            None,
            serde_json::json!({
                "program": program,
                "nQubits": resolved_qubits,
                "seed": seed,
                "classicalBits": report.classical_bits,
                "totalMeasurements": report.total_measurements,
                "schedulesExecuted": report.schedules_executed,
                "controlLatencyCycles": report.control_latency_cycles,
                "retiredInstructions": report.retired_instructions,
                "controlLatencyS": report.control_latency_s,
                "heatLoadW": report.heat_load_w,
                "heatBudgetW": report.heat_budget_w,
                "stageTempK": report.stage_temp_k,
                "peakStageLoadW": report.peak_stage_load_w,
                "blochVectors": report.bloch_vectors,
                "purity": report.purity,
                "events": report.events,
                "badge": report.badge,
            }),
        ),
        Err(e) => LiveResponse::refused(
            req,
            backend,
            format!("Hybrid execution refused: {e:?}"),
            ProvenanceBadge::SimulatedNoisyQuantum,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_quantum_qec(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    code: &str,
    p: f64,
    trials: usize,
    seed: u32,
    distance: usize,
    n_qubits: usize,
    decoder: &str,
    circuit_level_noise: bool,
    readout_error: Option<f64>,
    crosstalk_error: Option<f64>,
    two_qubit_error: Option<f64>,
) -> LiveResponse {
    let use_circuit_level = circuit_level_noise
        || readout_error.is_some()
        || crosstalk_error.is_some()
        || two_qubit_error.is_some();
    let p_2q = two_qubit_error.unwrap_or(if use_circuit_level { p } else { 0.0 });
    let p_ro = readout_error.unwrap_or(if use_circuit_level { p } else { 0.0 });
    let p_xt = crosstalk_error.unwrap_or(0.0);
    if !p.is_finite()
        || !(0.0..=0.5).contains(&p)
        || !p_2q.is_finite()
        || !(0.0..=0.5).contains(&p_2q)
        || !p_ro.is_finite()
        || !(0.0..=0.5).contains(&p_ro)
        || !p_xt.is_finite()
        || !(0.0..=0.5).contains(&p_xt)
        || trials == 0
        || trials > 5000
    {
        return LiveResponse::refused(
            req,
            backend,
            "invalid QEC parameters".into(),
            ProvenanceBadge::SimulatedNoisyQuantum,
        );
    }
    let decoder_kind = match decoder.to_lowercase().as_str() {
        "lookup" => DecoderKind::Lookup,
        "union_find" | "unionfind" | "uf" => DecoderKind::UnionFind,
        _ => DecoderKind::Mwpm,
    };
    match code.to_lowercase().as_str() {
        "bitflip" | "repetition" => {
            let dec = admit_qec_frame(controller, 9);
            if !dec.admitted {
                return LiveResponse::refused(
                    req,
                    backend,
                    dec.reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                );
            }
            let rate = esm_bit_flip_logical_error_rate(trials, p, seed);
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedNoisyQuantum,
                "ep-quantum::qec",
                None,
                serde_json::json!({
                    "code": code,
                    "p": p,
                    "trials": trials,
                    "logicalErrorRate": rate,
                }),
            )
        }
        "surface" => {
            let dec = admit_qec_frame(controller, 9);
            if !dec.admitted {
                return LiveResponse::refused(
                    req,
                    backend,
                    dec.reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                );
            }
            let rate = esm_surface_logical_error_rate(trials, p, seed);
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedNoisyQuantum,
                "ep-quantum::qec",
                None,
                serde_json::json!({
                    "code": code,
                    "p": p,
                    "trials": trials,
                    "logicalErrorRate": rate,
                }),
            )
        }
        "rotated_surface" | "surface_frame" => {
            let frame_qubits = if n_qubits > 0 { n_qubits } else { 500 };
            let dec = admit_qec_frame(controller, frame_qubits);
            if !dec.admitted {
                return LiveResponse::refused(
                    req,
                    backend,
                    dec.reason,
                    ProvenanceBadge::SimulatedNoisyQuantum,
                );
            }
            let surface = match RotatedSurfaceCode::new(distance) {
                Ok(s) => s,
                Err(d) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        d.reason,
                        ProvenanceBadge::SimulatedNoisyQuantum,
                    )
                }
            };
            let cl_noise = CircuitLevelNoise {
                p_data: p,
                p_2q,
                p_readout: p_ro,
                p_crosstalk: p_xt,
            };
            let trial = if use_circuit_level {
                surface.trial_circuit_level(cl_noise, seed, decoder_kind)
            } else {
                surface.trial(p, p, seed, decoder_kind)
            };
            let rate = if use_circuit_level {
                surface.logical_error_rate_circuit_level(
                    trials.min(256),
                    cl_noise,
                    seed,
                    decoder_kind,
                )
            } else {
                surface.logical_error_rate(trials.min(256), p, p, seed, decoder_kind)
            };

            // Bit-packed Pauli-frame sweep at requested frame_qubits (e.g. 500 qubits, zero dense allocation).
            let mut frame = match PauliFrame::new_admitted(frame_qubits, controller) {
                Ok(f) => f,
                Err(d) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        d.reason,
                        ProvenanceBadge::SimulatedNoisyQuantum,
                    )
                }
            };
            let mut rng = Mulberry32::new(seed);
            frame.hadamard_all();
            frame.cnot_chain();
            frame.inject_random_xz(&mut rng, p, p);
            let x_errors = frame.x_popcount();
            let z_errors = frame.z_popcount();
            let working_set_bytes = qec_frame_working_set_bytes(frame_qubits).unwrap_or(0);

            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedNoisyQuantum,
                "ep-quantum::qec::RotatedSurfaceCode",
                None,
                serde_json::json!({
                    "code": code,
                    "distance": surface.d(),
                    "nDataQubits": surface.n_data(),
                    "surfaceFrameQubits": surface.n_frame_qubits(),
                    "frameQubits": frame_qubits,
                    "workingSetBytes": working_set_bytes,
                    "denseAllocated": false,
                    "decoder": decoder,
                    "p": p,
                    "noiseModel": if use_circuit_level { "circuit_level" } else { "code_capacity" },
                    "twoQubitError": p_2q,
                    "readoutError": p_ro,
                    "crosstalkError": p_xt,
                    "trials": trials.min(256),
                    "logicalErrorRate": rate,
                    "zSyndrome": trial.z_syndrome,
                    "xSyndrome": trial.x_syndrome,
                    "zLogicalFlip": trial.z_logical_flip,
                    "xLogicalFlip": trial.x_logical_flip,
                    "trialFailed": trial.failed,
                    "xCorrectionWeight": trial.x_correction_weight,
                    "zCorrectionWeight": trial.z_correction_weight,
                    "frameXErrors": x_errors,
                    "frameZErrors": z_errors,
                }),
            )
        }
        _ => LiveResponse::refused(
            req,
            backend,
            format!("unsupported QEC code '{code}'"),
            ProvenanceBadge::SimulatedNoisyQuantum,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_quantum_mps(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    n_qubits: usize,
    chi_max: usize,
    circuit: &str,
    layers: usize,
    seed: u32,
) -> LiveResponse {
    let dec = admit_mps(controller, n_qubits, chi_max);
    if !dec.admitted {
        return LiveResponse::refused(
            req,
            backend,
            dec.reason,
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    let working_set_bytes = mps_working_set_bytes(n_qubits, chi_max).unwrap_or(0);
    let mut sim = match MpsSim::new_admitted(n_qubits, chi_max, controller) {
        Ok(s) => s,
        Err(d) => {
            return LiveResponse::refused(
                req,
                backend,
                d.reason,
                ProvenanceBadge::SimulatedPhysicsModel,
            )
        }
    };
    let capped_layers = layers.clamp(1, 8);
    match circuit.to_lowercase().as_str() {
        "ghz" => {
            if n_qubits >= 1 {
                sim.apply_one_qubit(0, &ops::H);
                for q in 0..n_qubits.saturating_sub(1) {
                    sim.apply_two_qubit_nn(q, &Gate2::cnot());
                }
            }
        }
        "random" => {
            let mut state = u64::from(seed).wrapping_add(0x9E37_79B9_7F4A_7C15);
            for layer in 0..capped_layers {
                for q in 0..n_qubits {
                    state = state
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    let frac = ((state >> 33) as f64) / ((1u64 << 31) as f64);
                    let angle = frac * std::f64::consts::PI;
                    let axis = if (q + layer).is_multiple_of(2) {
                        Axis::Y
                    } else {
                        Axis::X
                    };
                    sim.apply_one_qubit(q, &rotation(axis, angle));
                }
                let start = layer % 2;
                let mut q = start;
                while q + 1 < n_qubits {
                    sim.apply_two_qubit_nn(q, &Gate2::cnot());
                    q += 2;
                }
            }
        }
        "product" => {
            for q in 0..n_qubits {
                if q.is_multiple_of(2) {
                    sim.apply_one_qubit(q, &ops::X);
                }
            }
        }
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!(
                    "unsupported MPS circuit '{other}' (expected 'ghz', 'random', or 'product')"
                ),
                ProvenanceBadge::SimulatedPhysicsModel,
            )
        }
    }
    let mut rng = Mulberry32::new(seed);
    let sample: Vec<u8> = sim
        .sample_bits(&mut rng)
        .into_iter()
        .take(32)
        .map(u8::from)
        .collect();
    let telem = sim.telemetry();
    let bonds = sim.bond_dims();
    let max_bond = bonds.iter().copied().max().unwrap_or(1);
    let badge = if telem.truncations > 0 {
        ProvenanceBadge::SimulatedNoisyQuantum
    } else {
        ProvenanceBadge::SimulatedPhysicsModel
    };
    LiveResponse::ok(
        req,
        backend,
        badge,
        "ep-quantum::MpsSim",
        None,
        serde_json::json!({
            "nQubits": sim.n_qubits(),
            "chiMax": sim.chi_max(),
            "circuit": circuit,
            "layers": capped_layers,
            "workingSetBytes": working_set_bytes,
            "maxBondDim": max_bond,
            "bondDims": bonds.into_iter().take(64).collect::<Vec<_>>(),
            "truncations": telem.truncations,
            "discardedWeight": telem.discarded_weight,
            "truncationErrorNorm": sim.truncation_error_norm(),
            "sampledBits": sample,
            "mpsProvenance": sim.provenance_badge(),
        }),
    )
}

const COINVENTOR_CODE_VERSION: &str = "ep-kernel-v4.0.0/wp8.5";
const MAX_COINVENTOR_EVAL_BUDGET: usize = 500;
const MAX_COINVENTOR_SPSA_ITERS: usize = 60;
const MAX_COINVENTOR_NM_ITERS: usize = 120;

/// WP-8.5 Silicon Co-Inventor objective: optimize copper trace width (mm) and
/// rail voltage (V) via real `ep_circuit::solve_dc` MNA + sealed copper TCR
/// (02_semiconductor_pdk_silicon.json) and thermal/SOA limits
/// (06_failure_physics_thresholds.json).
struct SiliconTraceObjective {
    budget: usize,
}

impl ObjectiveFn for SiliconTraceObjective {
    fn kind(&self) -> &str {
        "silicon-trace-width-electrothermal-optimization"
    }

    fn dim(&self) -> usize {
        2
    }

    fn bounds(&self) -> Vec<ParamBound> {
        vec![ParamBound::new(0.05, 2.0), ParamBound::new(0.90, 1.90)]
    }

    fn budget(&self) -> usize {
        self.budget
    }

    fn param_names(&self) -> Vec<String> {
        vec!["traceWidthMm".to_string(), "vddV".to_string()]
    }

    fn badge(&self) -> &'static str {
        "SIMULATED_PHYSICS_MODEL"
    }

    fn citation(&self) -> String {
        "02_semiconductor_pdk_silicon.json (Cu rho0=1.68e-8 ohm*m, TCR=0.00393/K, SKY130 1.95 V SOA) + 06_failure_physics_thresholds.json (FR-4 260 C, Cu 1085 C)".to_string()
    }

    fn noise(&self) -> serde_json::Value {
        serde_json::json!({
            "copperRho0OhmM": 1.68e-8,
            "copperTcrPerK": 0.00393,
            "traceLengthMm": 50.0,
            "traceThicknessUm": 35.0,
            "soaCeilingV": 1.95,
            "fr4DelaminationC": 260.0,
            "cuMeltingC": 1085.0
        })
    }

    fn evaluate(&mut self, params: &[f64]) -> Result<f64, String> {
        let width_mm = params[0];
        let vdd_v = params[1];
        if !width_mm.is_finite() || !vdd_v.is_finite() || width_mm <= 0.0 || vdd_v <= 0.0 {
            return Err("silicon objective: non-physical parameters".into());
        }
        let length_m = 0.050;
        let area_m2 = (width_mm * 1e-3) * 35e-6;
        let rho0 = 1.68e-8;
        let tcr = 0.00393;
        let r_cold = rho0 * length_m / area_m2;
        let mut r_trace = r_cold;
        let mut temp_c = 25.0;
        let mut v_load = vdd_v;
        let admission = AdmissionController::default();
        for _ in 0..3 {
            let mut nl = Netlist::new(&["gnd", "vdd", "load"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            nl.add_resistor("vdd", "load", r_trace, "R_trace");
            nl.add_resistor("load", "gnd", 2.0, "R_load");
            let sol = solve_dc(&nl, &SolveOptions::default(), &admission)
                .map_err(|e| format!("silicon MNA solve failed: {e:?}"))?;
            v_load = sol.node_voltages[2];
            let v_drop = (vdd_v - v_load).abs();
            let p_trace = (v_drop * v_drop) / r_trace.max(1e-12);
            let g_th_w_per_k = 0.008 + 0.014 * width_mm;
            temp_c = 25.0 + p_trace / g_th_w_per_k;
            r_trace = r_cold * (1.0 + tcr * (temp_c - 25.0)).max(0.5);
        }
        let ir_drop_frac = (vdd_v - v_load).abs() / vdd_v.max(1e-6);
        let load_deficit = (1.20 - v_load).max(0.0);
        let temp_penalty = ((temp_c - 25.0) / 100.0).powi(2);
        let area_penalty = 0.14 * width_mm;
        let power_penalty = 0.22 * (vdd_v - 1.20).powi(2);
        let soa_penalty = if vdd_v > 1.85 {
            10.0 * (vdd_v - 1.85).powi(2)
        } else {
            0.0
        };
        let cost = 2.8 * ir_drop_frac
            + 6.0 * load_deficit.powi(2)
            + temp_penalty
            + area_penalty
            + power_penalty
            + soa_penalty;
        if !cost.is_finite() {
            return Err("silicon objective: non-finite cost".into());
        }
        Ok(cost)
    }
}

/// WP-8.5 SoC Placement & DVFS Co-Inventor objective: optimize clock frequency,
/// supply voltage, and tile spacing using real `ep_chip::soc::compare_architectures`
/// and `ep_chip::soc::DvfsController`.
struct SocPlacementObjective {
    budget: usize,
}

impl ObjectiveFn for SocPlacementObjective {
    fn kind(&self) -> &str {
        "soc-tile-placement-dvfs-optimization"
    }

    fn dim(&self) -> usize {
        3
    }

    fn bounds(&self) -> Vec<ParamBound> {
        vec![
            ParamBound::new(300.0, 1200.0),
            ParamBound::new(0.65, 1.10),
            ParamBound::new(1.0, 10.0),
        ]
    }

    fn budget(&self) -> usize {
        self.budget
    }

    fn param_names(&self) -> Vec<String> {
        vec![
            "clockMhz".to_string(),
            "vddV".to_string(),
            "tileSpreadMm".to_string(),
        ]
    }

    fn badge(&self) -> &'static str {
        "SIMULATED_ARCHITECTURAL_MODEL"
    }

    fn citation(&self) -> String {
        "05_chip_architecture_benchmarks.json (TPU/SIMT switching power) + 07_soc_interposer_memory_baselines.json (unified LPDDR5/HBM & 125 C DVFS throttle)".to_string()
    }

    fn noise(&self) -> serde_json::Value {
        serde_json::json!({
            "matrixExtent": 32,
            "gridSize": 8,
            "dvfsThrottleC": 125.0,
            "siRunawayC": 200.0,
            "pcieGBps": 32.0,
            "lpddrGBps": 120.0
        })
    }

    fn evaluate(&mut self, params: &[f64]) -> Result<f64, String> {
        let clock_mhz = params[0];
        let vdd_v = params[1];
        let spread_mm = params[2];
        if !clock_mhz.is_finite() || !vdd_v.is_finite() || !spread_mm.is_finite() {
            return Err("soc objective: non-physical parameters".into());
        }
        let min_vdd = 0.62 + 0.00032 * clock_mhz;
        let vf_violation = (min_vdd - vdd_v).max(0.0);

        let opts = CompareOptions {
            grid_size: 8,
            clock_mhz,
            vdd: vdd_v,
            ..CompareOptions::default()
        };
        let cmp = compare_architectures(32, 32, 32, &opts)
            .map_err(|e| format!("soc compare_architectures failed: {e:?}"))?;

        let noc_extra_cycles = (spread_mm * 14.0) + (spread_mm * spread_mm * 1.2);
        let total_cycles = cmp.unified_int8.total_cycles as f64 + noc_extra_cycles;
        let latency_us = total_cycles / clock_mhz.max(1.0);

        let thermal_coupling_c = 42.0 / spread_mm.max(0.5);
        let hotspot_c = cmp.unified_int8.hotspot_c + thermal_coupling_c;

        let mut dvfs = DvfsController::new(clock_mhz.max(600.0), 300.0)
            .map_err(|e| format!("soc DVFS init failed: {e:?}"))?;
        let dvfs_step = dvfs
            .step(&[hotspot_c])
            .map_err(|e| format!("soc DVFS step failed: {e:?}"))?;
        let throttle_penalty = if matches!(
            dvfs_step.action,
            DvfsAction::ThrottleDown | DvfsAction::Runaway
        ) {
            1.5 + (hotspot_c - 125.0).max(0.0) * 0.06
        } else {
            0.0
        };
        let runaway_penalty = if dvfs_step.action == DvfsAction::Runaway {
            20.0
        } else {
            0.0
        };

        let energy_term = cmp.unified_int8.energy_per_op_pj * 0.25;
        let latency_term = latency_us * 0.015;
        let temp_term = ((hotspot_c - 60.0).max(0.0) / 80.0).powi(2);
        let area_term = 0.03 * spread_mm;
        let vf_term = 25.0 * vf_violation.powi(2);

        let cost = energy_term
            + latency_term
            + temp_term
            + area_term
            + vf_term
            + throttle_penalty
            + runaway_penalty;
        if !cost.is_finite() {
            return Err("soc objective: non-finite cost".into());
        }
        Ok(cost)
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_coinventor(
    req: &LiveRequest,
    backend: &str,
    domain: &str,
    seed: u32,
    spsa_iterations: usize,
    nm_iterations: usize,
    eval_budget: usize,
    initial_params: Option<&[f64]>,
) -> LiveResponse {
    if spsa_iterations == 0 || spsa_iterations > MAX_COINVENTOR_SPSA_ITERS {
        return LiveResponse::refused(
            req,
            backend,
            format!(
                "Co-Inventor SPSA iterations {spsa_iterations} outside admitted range 1..={MAX_COINVENTOR_SPSA_ITERS}"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if nm_iterations == 0 || nm_iterations > MAX_COINVENTOR_NM_ITERS {
        return LiveResponse::refused(
            req,
            backend,
            format!(
                "Co-Inventor Nelder-Mead iterations {nm_iterations} outside admitted range 1..={MAX_COINVENTOR_NM_ITERS}"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if !(10..=MAX_COINVENTOR_EVAL_BUDGET).contains(&eval_budget) {
        return LiveResponse::refused(
            req,
            backend,
            format!(
                "Co-Inventor evaluation budget {eval_budget} exceeds admitted interactive cap 10..={MAX_COINVENTOR_EVAL_BUDGET}"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let domain_lc = domain.to_lowercase();
    struct CoInventorDomainSpec {
        objective: Box<dyn ObjectiveFn>,
        default_x0: Vec<f64>,
        objective_label: &'static str,
        objective_units: &'static str,
        param_units: Vec<&'static str>,
        provenance_badge: ProvenanceBadge,
        solver_name: &'static str,
    }

    let CoInventorDomainSpec {
        mut objective,
        default_x0,
        objective_label,
        objective_units,
        param_units,
        provenance_badge,
        solver_name,
    } = match domain_lc.as_str() {
        "quantum" => match DragGateObjective::new_builtin(GateKind::X, eval_budget) {
            Ok(obj) => CoInventorDomainSpec {
                objective: Box::new(obj),
                default_x0: vec![18.0, 7.5, 0.0],
                objective_label: "DRAG X-gate infidelity (1 - F)",
                objective_units: "infidelity",
                param_units: vec!["MHz", "ns", "dimensionless"],
                provenance_badge: ProvenanceBadge::SimulatedPhysicsModel,
                solver_name: "ep-quantum::optimizer::DragGateObjective",
            },
            Err(e) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("quantum Co-Inventor init failed: {e}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                )
            }
        },
        "silicon" => CoInventorDomainSpec {
            objective: Box::new(SiliconTraceObjective {
                budget: eval_budget,
            }),
            default_x0: vec![0.10, 1.80],
            objective_label: "Trace IR-drop + electrothermal + area cost",
            objective_units: "composite cost",
            param_units: vec!["mm", "V"],
            provenance_badge: ProvenanceBadge::SimulatedPhysicsModel,
            solver_name: "ep-kernel::SiliconTraceObjective (ep-circuit MNA + Cu TCR)",
        },
        "soc" => CoInventorDomainSpec {
            objective: Box::new(SocPlacementObjective {
                budget: eval_budget,
            }),
            default_x0: vec![950.0, 1.02, 1.5],
            objective_label: "Energy-delay + NoC + thermal hotspot cost",
            objective_units: "normalized EDP-thermal",
            param_units: vec!["MHz", "V", "mm"],
            provenance_badge: ProvenanceBadge::SimulatedArchitecturalModel,
            solver_name: "ep-kernel::SocPlacementObjective (ep-chip::soc)",
        },
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!(
                    "unsupported Co-Inventor domain '{other}' (expected 'quantum', 'silicon', or 'soc')"
                ),
                ProvenanceBadge::SimulatedPhysicsModel,
            )
        }
    };

    let x0 = match initial_params {
        Some(v) if !v.is_empty() => v.to_vec(),
        _ => default_x0,
    };

    let param_names = objective.param_names();
    let bounds = objective.bounds();
    if x0.len() != objective.dim() {
        return LiveResponse::refused(
            req,
            backend,
            format!(
                "Co-Inventor initialParams length {} does not match domain dimension {}",
                x0.len(),
                objective.dim()
            ),
            provenance_badge,
        );
    }
    for (idx, (&val, b)) in x0.iter().zip(bounds.iter()).enumerate() {
        if !val.is_finite() || val < b.lo || val > b.hi {
            let pname = param_names.get(idx).map(String::as_str).unwrap_or("param");
            return LiveResponse::refused(
                req,
                backend,
                format!(
                    "Co-Inventor initial parameter '{pname}'={val} outside admitted bounds [{}, {}]",
                    b.lo, b.hi
                ),
                provenance_badge,
            );
        }
    }

    let spsa_opts = SpsaOpts {
        iterations: spsa_iterations,
        a: if domain_lc == "soc" { 0.08 } else { 0.12 },
        c: 0.06,
        seed,
    };
    let nm_opts = NmOpts {
        iterations: nm_iterations,
    };

    let run = match run_coinventor(objective.as_mut(), &x0, spsa_opts, nm_opts) {
        Ok(r) => r,
        Err(e) => {
            return LiveResponse::refused(req, backend, e, provenance_badge);
        }
    };

    let noise = objective.noise();
    let citation = objective.citation();
    let bundle = match build_experiment_bundle(
        &BundleMeta {
            kind: objective.kind().to_string(),
            badge: objective.badge(),
            seed,
            code_version: COINVENTOR_CODE_VERSION.to_string(),
        },
        &run,
        &param_names,
        &noise,
        &citation,
    ) {
        Ok(b) => b,
        Err(e) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("failed to seal experiment bundle: {e}"),
                provenance_badge,
            )
        }
    };
    if let Err(e) = validate_experiment_bundle(&bundle) {
        return LiveResponse::refused(
            req,
            backend,
            format!("sealed bundle failed self-validation: {e}"),
            provenance_badge,
        );
    }

    let mut trace: Vec<serde_json::Value> = Vec::new();
    trace.push(serde_json::json!({
        "phase": "baseline",
        "step": 0,
        "objective": run.initial_objective,
        "fidelity": run.initial_fidelity,
    }));
    for (idx, h) in run.spsa.history.iter().enumerate() {
        trace.push(serde_json::json!({
            "phase": "spsa",
            "step": idx + 1,
            "objective": h.1,
            "fidelity": objective.fidelity_of(h.1),
        }));
    }
    let spsa_len = run.spsa.history.len();
    for (idx, val) in run.nm.best_trace.iter().enumerate() {
        trace.push(serde_json::json!({
            "phase": "nelder-mead",
            "step": spsa_len + idx + 1,
            "objective": val.1,
            "fidelity": objective.fidelity_of(val.1),
        }));
    }

    let mut named_params = serde_json::Map::new();
    for (name, val) in param_names.iter().zip(run.nm.x.iter()) {
        named_params.insert(name.clone(), serde_json::json!(*val));
    }

    let bounds_json: Vec<serde_json::Value> = bounds
        .iter()
        .map(|b| serde_json::json!([b.lo, b.hi]))
        .collect();

    LiveResponse::ok(
        req,
        backend,
        provenance_badge,
        solver_name,
        None,
        serde_json::json!({
            "domain": domain_lc,
            "seed": seed,
            "objectiveLabel": objective_label,
            "objectiveUnits": objective_units,
            "paramNames": param_names,
            "paramUnits": param_units,
            "bounds": bounds_json,
            "initialParams": x0,
            "optimizedParams": run.nm.x,
            "optimizedParamsNamed": named_params,
            "initialObjective": run.initial_objective,
            "optimizedObjective": run.optimized_objective,
            "initialFidelity": run.initial_fidelity,
            "optimizedFidelity": run.optimized_fidelity,
            "totalEvaluations": run.total_evaluations,
            "spsaIterations": spsa_iterations,
            "nmIterations": nm_iterations,
            "evalBudget": eval_budget,
            "trace": trace,
            "citation": citation,
            "bundle": bundle,
        }),
    )
}

#[cfg(test)]
mod wp85_tests {
    use super::*;

    fn call(workspace: &str, payload: serde_json::Value) -> serde_json::Value {
        let req = serde_json::json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": "wp85-unit",
            "workspaceId": workspace,
            "payload": payload,
        });
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap()
    }

    #[test]
    fn coinventor_all_three_domains_improve_and_seal_deterministically() {
        for (domain, workspace) in [
            ("quantum", "quantum"),
            ("silicon", "silicon"),
            ("soc", "soc"),
        ] {
            let req = serde_json::json!({
                "kind": "coInventor",
                "domain": domain,
                "seed": 2024,
                "spsaIterations": 12,
                "nmIterations": 25,
                "evalBudget": 200
            });
            let r1 = call(workspace, req.clone());
            let r2 = call(workspace, req);
            assert_eq!(r1["admitted"], true, "domain {domain} refused: {r1}");
            assert_eq!(r2["admitted"], true);
            assert_eq!(
                r1["data"]["bundle"]["sha256"], r2["data"]["bundle"]["sha256"],
                "domain {domain} must produce byte-identical SHA-256 seal"
            );
            let init_obj = r1["data"]["initialObjective"].as_f64().unwrap();
            let opt_obj = r1["data"]["optimizedObjective"].as_f64().unwrap();
            assert!(
                opt_obj <= init_obj + 1e-12,
                "domain {domain} failed to optimize: init={init_obj}, opt={opt_obj}"
            );
            assert!(
                r1["data"]["trace"].as_array().unwrap().len() >= 10,
                "domain {domain} trace too short"
            );
            validate_experiment_bundle(&r1["data"]["bundle"])
                .expect("bundle must satisfy schema & SHA-256 seal");
        }
    }

    #[test]
    fn coinventor_refuses_overbudget_and_invalid_inputs_fail_closed() {
        let over = call(
            "quantum",
            serde_json::json!({
                "kind": "coInventor",
                "domain": "quantum",
                "seed": 2024,
                "spsaIterations": 12,
                "nmIterations": 25,
                "evalBudget": 9999
            }),
        );
        assert_eq!(over["admitted"], false);
        assert!(over["reason"].as_str().unwrap().contains("budget"));

        let bad_domain = call(
            "quantum",
            serde_json::json!({
                "kind": "coInventor",
                "domain": "unknown",
                "seed": 1
            }),
        );
        assert_eq!(bad_domain["admitted"], false);

        let bad_x0 = call(
            "silicon",
            serde_json::json!({
                "kind": "coInventor",
                "domain": "silicon",
                "seed": 1,
                "initialParams": [99.0, 5.0]
            }),
        );
        assert_eq!(bad_x0["admitted"], false);
    }
}

#[cfg(test)]
mod wp84_tests {
    use super::*;

    fn call(payload: serde_json::Value) -> serde_json::Value {
        let req = serde_json::json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": "wp84-unit",
            "workspaceId": "quantum",
            "payload": payload,
        });
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap()
    }

    #[test]
    fn qasm_bell_drag_and_dense_7_qubit_refusal() {
        let bell = call(serde_json::json!({
            "kind": "quantumQasm",
            "qasm": "OPENQASM 2.0;
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q[0] -> c[0];
measure q[1] -> c[1];",
            "seed": 7,
            "readoutFidelity": 1.0
        }));
        assert_eq!(bell["admitted"], true);
        assert_eq!(bell["data"]["nQubits"], 2);
        assert_eq!(bell["data"]["bits"][0], bell["data"]["bits"][1]);
        assert!(bell["data"]["blochVectors"].as_array().unwrap().len() == 2);

        let drag = call(serde_json::json!({
            "kind": "quantumQasm",
            "qasm": "OPENQASM 3.0;
qubit[1] q;
bit[1] c;
pulse { drag q[0], 20.0, 5.0, 0.25, 25.0; }
c[0] = measure q[0];",
            "seed": 11,
            "readoutFidelity": 0.99
        }));
        assert_eq!(drag["admitted"], true);
        assert!(!drag["data"]["pulseFidelities"]
            .as_array()
            .unwrap()
            .is_empty());

        let refused = call(serde_json::json!({
            "kind": "quantumQasm",
            "qasm": "OPENQASM 2.0;
qreg q[7];
creg c[7];
h q[0];",
            "seed": 7,
            "readoutFidelity": 0.99
        }));
        assert_eq!(refused["admitted"], false);
        assert!(refused["reason"].as_str().unwrap().contains("7"));
    }

    #[test]
    fn hybrid_feedback_hits_both_branches_with_cryo_telemetry() {
        let mut saw_zero = false;
        let mut saw_one = false;
        for seed in 0..32u32 {
            let r = call(serde_json::json!({
                "kind": "quantumHybrid",
                "program": "feedback",
                "nQubits": 2,
                "clockMhz": 500.0,
                "drivePowerW": 1e-6,
                "seed": seed,
                "readoutFidelity": 1.0
            }));
            assert_eq!(r["admitted"], true);
            assert!(r["data"]["controlLatencyCycles"].as_u64().unwrap() > 0);
            assert!(r["data"]["stageTempK"].as_f64().unwrap() > 0.0);
            assert!(r["data"]["heatBudgetW"].as_f64().unwrap() > 0.0);
            if let Some(bit) = r["data"]["classicalBits"][0].as_u64() {
                if bit == 0 {
                    saw_zero = true;
                } else if bit == 1 {
                    saw_one = true;
                }
            }
            if saw_zero && saw_one {
                break;
            }
        }
        assert!(
            saw_zero && saw_one,
            "expected both conditional feedback branches"
        );
    }

    #[test]
    fn qec_500_qubit_frame_and_rotated_surface_decoder() {
        let r = call(serde_json::json!({
            "kind": "quantumQec",
            "code": "rotated_surface",
            "p": 0.01,
            "trials": 32,
            "seed": 7,
            "distance": 5,
            "nQubits": 500,
            "decoder": "mwpm"
        }));
        assert_eq!(r["admitted"], true);
        assert_eq!(r["data"]["frameQubits"], 500);
        assert_eq!(r["data"]["denseAllocated"], false);
        assert_eq!(r["data"]["distance"], 5);
        assert!(!r["data"]["zSyndrome"].as_array().unwrap().is_empty());
        assert!(!r["data"]["xSyndrome"].as_array().unwrap().is_empty());
    }

    #[test]
    fn mps_ghz_truncated_random_and_overbudget_refusal() {
        let ghz = call(serde_json::json!({
            "kind": "quantumMps",
            "nQubits": 20,
            "chiMax": 4,
            "circuit": "ghz",
            "layers": 1,
            "seed": 7
        }));
        assert_eq!(ghz["admitted"], true);
        assert_eq!(ghz["data"]["nQubits"], 20);
        assert_eq!(ghz["data"]["truncations"], 0);
        assert_eq!(ghz["data"]["mpsProvenance"], "SIMULATED_PHYSICS_MODEL");

        let trunc = call(serde_json::json!({
            "kind": "quantumMps",
            "nQubits": 10,
            "chiMax": 2,
            "circuit": "random",
            "layers": 4,
            "seed": 19
        }));
        assert_eq!(trunc["admitted"], true);
        assert!(trunc["data"]["truncations"].as_u64().unwrap() > 0);
        assert_eq!(trunc["data"]["mpsProvenance"], "SIMULATED_NOISY_QUANTUM");

        let over = call(serde_json::json!({
            "kind": "quantumMps",
            "nQubits": 600,
            "chiMax": 64,
            "circuit": "ghz",
            "layers": 1,
            "seed": 7
        }));
        assert_eq!(over["admitted"], false);
    }

    #[test]
    fn wp91_circuit_corner_eval_monotone_and_fail_closed() {
        let eval = |corner: &str, temp_c: f64, device: &str, seed: Option<u64>| {
            let req = serde_json::json!({
                "version": "ep-kernel/live/1",
                "requestId": format!("wp91-{corner}-{temp_c}"),
                "workspaceId": "silicon",
                "payload": {
                    "kind": "circuitCornerEval",
                    "device": device,
                    "corner": corner,
                    "tempC": temp_c,
                    "vgsV": 1.8,
                    "vdsV": 1.8,
                    "seed": seed,
                    "resistorTol": "pct_5",
                    "supplyRipple": "pct_5"
                }
            });
            serde_json::from_str::<serde_json::Value>(&dispatch_json(
                &req.to_string(),
                "native-rust",
            ))
            .unwrap()
        };

        let ss = eval("SS", 30.0, "sky130a_nfet", None);
        let tt = eval("TT", 30.0, "sky130a_nfet", None);
        let ff = eval("FF", 30.0, "sky130a_nfet", None);
        assert_eq!(ss["admitted"], true);
        assert_eq!(tt["admitted"], true);
        assert_eq!(ff["admitted"], true);
        let id_ss = ss["data"]["idA"].as_f64().unwrap();
        let id_tt = tt["data"]["idA"].as_f64().unwrap();
        let id_ff = ff["data"]["idA"].as_f64().unwrap();
        assert!(id_ff > id_tt && id_tt > id_ss && id_ss > 0.0);

        let cold = eval("TT", -40.0, "sky130a_nfet", None);
        let hot = eval("TT", 125.0, "sky130a_nfet", None);
        assert!(cold["data"]["idA"].as_f64().unwrap() > hot["data"]["idA"].as_f64().unwrap());

        let s1 = eval("TT", 30.0, "sky130a_nfet", Some(2026));
        let s2 = eval("TT", 30.0, "sky130a_nfet", Some(2026));
        assert_eq!(s1["data"]["idA"], s2["data"]["idA"]);
        assert_eq!(
            s1["data"]["passiveMultiplier"],
            s2["data"]["passiveMultiplier"]
        );

        let bad_t = eval("TT", 150.0, "sky130a_nfet", None);
        assert_eq!(bad_t["admitted"], false);
        assert!(bad_t["reason"]
            .as_str()
            .unwrap()
            .contains("INSUFFICIENT_MODEL_DATA"));

        let asap = eval("TT", 27.0, "asap7_nfet", None);
        assert_eq!(asap["admitted"], false);
        assert!(asap["reason"]
            .as_str()
            .unwrap()
            .contains("INSUFFICIENT_MODEL_DATA"));
    }
}
