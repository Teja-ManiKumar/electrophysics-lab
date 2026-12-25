//! TODO V3-004 — Arbitrary user-authored input structs and fail-closed handlers
//! for all 11 V2 `LivePayload` endpoints (eliminating preset-only lock-in while
//! preserving 100% backward compatibility with existing starter presets).

use ep_chip::{
    frame_rsp_packet, parse_rsp_packet, BusFabricSpec, CpuIsa, DecoupledTpu, DecoupledTpuConfig,
    GdbRspStub, PmpUnit, PrivilegeMode, SimtInst, SimtPipeline, SimtPipelineConfig,
};
use ep_circuit::{
    compile_acausal_dae, AcausalIntegratorKind, AcausalSimOptions, AcausalSystemSpec,
};
use ep_core::admission::AdmissionController;
use ep_pcb::{
    evaluate_declarative_drc, generate_teardrops, parse_declarative_drc_rules,
    route_push_and_shove, ConstraintContext, DrcRules, PcbAssembly, PcbBoard, PnsRouteRequest,
    PnsRouterConfig,
};
use ep_quantum::qasm::{parse_qasm, Gate1Kind, Gate2Kind, QhalStatement};
use ep_quantum::{
    benchmark_dem_with_sparse_blossom, compile_circuit_to_dem, evaluate_ft_build_success,
    mitigate_readout_distribution, parse_clifford_circuit, parse_dem_text, run_calibration_suite,
    simulate_noisy_trajectories, simulate_xeb_experiment, transpile_circuit, DagCircuit, DagGateOp,
    HardwareModalityKind, HardwareModalityProfile, HardwareTarget, HierarchicalFtProgram,
    ReadoutConfusionMatrix, SparseBlossomDecoder, TrajectorySimConfig, TranspileConfig,
};
use serde::Deserialize;
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// 2. AccelPipeline — Arbitrary TPU GEMM or SIMT GPU Program
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomTpuAccelInput {
    pub config: DecoupledTpuConfig,
    pub m: usize,
    pub k: usize,
    pub n: usize,
    pub matrix_a: Vec<i8>,
    pub matrix_b: Vec<i8>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomSimtGpuInput {
    pub config: SimtPipelineConfig,
    pub program: Vec<SimtInst>,
    #[serde(default)]
    pub initial_global_mem: Vec<i32>,
    #[serde(default = "default_simt_max_cycles")]
    pub max_cycles: u64,
}

fn default_simt_max_cycles() -> u64 {
    2_000
}

pub fn handle_custom_tpu(input: &CustomTpuAccelInput) -> Result<Value, String> {
    if input.m == 0 || input.k == 0 || input.n == 0 {
        return Err("custom TPU GEMM dimensions (m, k, n) must all be >= 1".into());
    }
    let expected_a = input
        .m
        .checked_mul(input.k)
        .ok_or_else(|| "TPU matrixA dimension overflow".to_string())?;
    let expected_b = input
        .k
        .checked_mul(input.n)
        .ok_or_else(|| "TPU matrixB dimension overflow".to_string())?;
    if input.matrix_a.len() != expected_a {
        return Err(format!(
            "TPU matrixA length {} != m*k ({expected_a})",
            input.matrix_a.len()
        ));
    }
    if input.matrix_b.len() != expected_b {
        return Err(format!(
            "TPU matrixB length {} != k*n ({expected_b})",
            input.matrix_b.len()
        ));
    }
    let tpu = DecoupledTpu::new(input.config.clone())?;
    let rep = tpu.run_gemm(&input.matrix_a, &input.matrix_b, input.m, input.k, input.n)?;
    let checksum: i64 = rep.output_c.iter().map(|&v| i64::from(v)).sum();
    Ok(json!({
        "mode": "custom_tpu",
        "dataflow": rep.dataflow,
        "totalCycles": rep.total_cycles,
        "overlapCycles": rep.overlap_cycles,
        "dmaContentionCycles": rep.dma_contention_cycles,
        "sramBankConflicts": rep.sram_stats.bank_conflicts,
        "accBankConflicts": rep.acc_stats.bank_conflicts,
        "macsExecuted": rep.macs_executed,
        "arrayUtilization": rep.array_utilization,
        "checksumI64": checksum,
        "outputC": rep.output_c,
    }))
}

pub fn handle_custom_simt_gpu(input: &CustomSimtGpuInput) -> Result<Value, String> {
    if input.max_cycles == 0 {
        return Err("SIMT GPU maxCycles must be >= 1".into());
    }
    let gpu = SimtPipeline::new(input.config.clone())?;
    let rep = gpu.run_program(&input.program, &input.initial_global_mem, input.max_cycles)?;
    serde_json::to_value(rep).map_err(|e| format!("SIMT report serialize error: {e}"))
}

// ---------------------------------------------------------------------------
// 3. BusFabricDebug — Arbitrary BusFabricSpec or Custom RV32 GDB RSP Session
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomGdbSessionInput {
    pub program_words: Vec<u32>,
    #[serde(default = "default_gdb_mem_bytes")]
    pub memory_bytes: usize,
    #[serde(default)]
    pub base_addr: u32,
    #[serde(default)]
    pub start_pc: u32,
    pub commands: Vec<String>,
}

fn default_gdb_mem_bytes() -> usize {
    4096
}

pub fn handle_custom_fabric(spec: &BusFabricSpec) -> Result<Value, String> {
    let art = ep_chip::generate_fabric_rtl(spec)?;
    serde_json::to_value(art).map_err(|e| format!("bus fabric artifact serialize error: {e}"))
}

pub fn handle_custom_gdb_session(input: &CustomGdbSessionInput) -> Result<Value, String> {
    if input.program_words.is_empty() {
        return Err("custom GDB session requires at least one RV32 machine word".into());
    }
    if input.commands.is_empty() {
        return Err("custom GDB session requires at least one RSP command".into());
    }
    if input.memory_bytes < input.program_words.len().saturating_mul(4) {
        return Err("custom GDB session memoryBytes is smaller than programWords image".into());
    }
    let mut stub = GdbRspStub::new(
        &input.program_words,
        input.memory_bytes,
        input.base_addr,
        input.start_pc,
        CpuIsa::Rv32im,
        PrivilegeMode::Machine,
        PmpUnit::new(),
    )?;
    let mut replies = Vec::with_capacity(input.commands.len());
    for cmd in &input.commands {
        let framed = frame_rsp_packet(cmd);
        let reply_framed = stub.handle_framed_packet(&framed);
        let payload = parse_rsp_packet(&reply_framed)?;
        replies.push(payload.to_string());
    }
    Ok(json!({
        "mode": "custom_gdb_rsp",
        "packetsProcessed": replies.len(),
        "finalPc": stub.cpu().pc(),
        "replies": replies,
    }))
}

// ---------------------------------------------------------------------------
// 4. PnsRoute — Arbitrary Board + Route Request
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomPnsRouteInput {
    pub board: PcbBoard,
    pub request: PnsRouteRequest,
    #[serde(default)]
    pub config: Option<PnsRouterConfig>,
    #[serde(default)]
    pub rules: Option<DrcRules>,
    #[serde(default = "default_teardrop_ratio")]
    pub teardrop_fillet_ratio: f64,
}

fn default_teardrop_ratio() -> f64 {
    1.0
}

pub fn handle_custom_pns_route(input: &CustomPnsRouteInput) -> Result<Value, String> {
    if !input.board.width_mm.is_finite()
        || !input.board.height_mm.is_finite()
        || input.board.width_mm <= 0.0
        || input.board.height_mm <= 0.0
    {
        return Err("custom PNS board width_mm and height_mm must be finite and > 0".into());
    }
    if !input.teardrop_fillet_ratio.is_finite() || input.teardrop_fillet_ratio < 0.0 {
        return Err("teardropFilletRatio must be finite and >= 0".into());
    }
    let mut board = input.board.clone();
    let cfg = input.config.clone().unwrap_or_default();
    let rules = input.rules.clone().unwrap_or_default();
    let route = route_push_and_shove(&mut board, &input.request, &cfg, &rules)?;
    let teardrops = generate_teardrops(&board, input.teardrop_fillet_ratio);
    Ok(json!({
        "mode": "custom_pns_route",
        "route": route,
        "teardropCount": teardrops.len(),
        "resultingSegments": board.segments.len(),
    }))
}

// ---------------------------------------------------------------------------
// 5. DrcConstraints — Arbitrary Board Assembly + Declarative S-Expr Rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomDrcConstraintsInput {
    pub assembly: PcbAssembly,
    pub rules_text: String,
    #[serde(default)]
    pub context: Option<ConstraintContext>,
}

pub fn handle_custom_drc_constraints(input: &CustomDrcConstraintsInput) -> Result<Value, String> {
    if input.rules_text.trim().is_empty() {
        return Err("custom DRC rulesText must be non-empty".into());
    }
    let ruleset = parse_declarative_drc_rules(&input.rules_text)?;
    let ctx = input.context.clone().unwrap_or_default();
    let report = evaluate_declarative_drc(&input.assembly, &ruleset, &ctx);
    Ok(json!({
        "mode": "custom_declarative_drc",
        "parsedRuleCount": ruleset.rules.len(),
        "report": report,
    }))
}

// ---------------------------------------------------------------------------
// 6 & 7. QuantumTranspile & QuantumTrajectory — Arbitrary OpenQASM or Gate List
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomDagGateInput {
    pub op: DagGateOp,
    pub qubits: Vec<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomDagCircuitInput {
    pub num_qubits: usize,
    pub gates: Vec<CustomDagGateInput>,
}

pub fn build_dag_from_qasm_or_gates(
    qasm_source: Option<&str>,
    custom_gates: Option<&CustomDagCircuitInput>,
) -> Result<DagCircuit, String> {
    if let Some(src) = qasm_source {
        if src.trim().is_empty() {
            return Err("qasmSource must be non-empty".into());
        }
        let prog =
            parse_qasm(src).map_err(|e| format!("OpenQASM line {}: {}", e.line, e.message))?;
        if prog.n_qubits == 0 {
            return Err("OpenQASM program must declare at least 1 qubit".into());
        }
        let mut dag = DagCircuit::new(prog.n_qubits);
        for stmt in &prog.statements {
            match stmt {
                QhalStatement::Gate1 { gate, theta, q, .. } => {
                    let op = match gate {
                        Gate1Kind::H => DagGateOp::H,
                        Gate1Kind::X => DagGateOp::X,
                        Gate1Kind::Y => DagGateOp::Y,
                        Gate1Kind::Z => DagGateOp::Z,
                        Gate1Kind::S => DagGateOp::S,
                        Gate1Kind::T => DagGateOp::T,
                        Gate1Kind::Rx => DagGateOp::Rx { theta: *theta },
                        Gate1Kind::Ry => DagGateOp::Ry { theta: *theta },
                        Gate1Kind::Rz => DagGateOp::Rz { theta: *theta },
                    };
                    dag.add_op(op, vec![*q])?;
                }
                QhalStatement::Gate2 {
                    kind,
                    control,
                    target,
                    ..
                } => {
                    let op = match kind {
                        Gate2Kind::Cx => DagGateOp::Cx,
                        Gate2Kind::Cz => DagGateOp::Cz,
                    };
                    dag.add_op(op, vec![*control, *target])?;
                }
                QhalStatement::Measure { q, .. } => {
                    dag.add_op(DagGateOp::Measure, vec![*q])?;
                }
                QhalStatement::Barrier { qubits, .. } => {
                    let qs = if qubits.is_empty() {
                        (0..prog.n_qubits).collect()
                    } else {
                        qubits.clone()
                    };
                    dag.add_op(DagGateOp::Barrier, qs)?;
                }
                QhalStatement::DragPulse { line, .. } => {
                    return Err(format!(
                        "OpenQASM line {line}: DragPulse requires pulse-level solver, not gate-level DAG"
                    ));
                }
            }
        }
        return Ok(dag);
    }

    if let Some(custom) = custom_gates {
        if custom.num_qubits == 0 {
            return Err("customGates.numQubits must be >= 1".into());
        }
        let mut dag = DagCircuit::new(custom.num_qubits);
        for g in &custom.gates {
            dag.add_op(g.op.clone(), g.qubits.clone())?;
        }
        return Ok(dag);
    }

    Err("neither qasmSource nor customGates was supplied".into())
}

pub fn handle_custom_quantum_transpile(
    qasm_source: Option<&str>,
    custom_gates: Option<&CustomDagCircuitInput>,
    target: Option<&HardwareTarget>,
    config: Option<&TranspileConfig>,
) -> Result<Value, String> {
    let dag = build_dag_from_qasm_or_gates(qasm_source, custom_gates)?;
    let hw = match target {
        Some(t) => t.clone(),
        None => HardwareTarget::heavy_hex_7q(),
    };
    if dag.num_qubits > hw.num_qubits {
        return Err(format!(
            "circuit requires {} qubits but hardware target '{}' only has {} qubits",
            dag.num_qubits, hw.name, hw.num_qubits
        ));
    }
    let cfg = config.cloned().unwrap_or_default();
    let (_, _, report) = transpile_circuit(&dag, &hw, &cfg)?;
    Ok(json!({
        "mode": "custom_quantum_transpile",
        "targetName": hw.name,
        "report": report,
    }))
}

pub fn handle_custom_quantum_trajectory(
    controller: &AdmissionController,
    qasm_source: Option<&str>,
    custom_gates: Option<&CustomDagCircuitInput>,
    sim_config: Option<&TrajectorySimConfig>,
) -> Result<Value, String> {
    let dag = build_dag_from_qasm_or_gates(qasm_source, custom_gates)?;
    let cfg = sim_config.cloned().unwrap_or_default();
    let report = simulate_noisy_trajectories(controller, &dag, &cfg)?;
    Ok(json!({
        "mode": "custom_quantum_trajectory",
        "executionProfile": controller.profile().as_str(),
        "report": report,
    }))
}

// ---------------------------------------------------------------------------
// 8. QecDemDecode — Arbitrary Clifford Circuit or .dem + Events or Shots
// ---------------------------------------------------------------------------

pub fn handle_custom_qec_dem(
    circuit_text: Option<&str>,
    dem_text: Option<&str>,
    detector_events: Option<&[usize]>,
    shots: Option<usize>,
    seed: Option<u64>,
    distance: Option<usize>,
    rounds: Option<usize>,
) -> Result<Value, String> {
    let (dem, source_kind) = if let Some(circ_src) = circuit_text {
        if circ_src.trim().is_empty() {
            return Err("circuitText must be non-empty".into());
        }
        let circ = parse_clifford_circuit(circ_src)?;
        let compiled = compile_circuit_to_dem(&circ)?;
        (compiled, "clifford_circuit_compiled")
    } else if let Some(dem_src) = dem_text {
        if dem_src.trim().is_empty() {
            return Err("demText must be non-empty".into());
        }
        let parsed = parse_dem_text(dem_src)?;
        (parsed, "dem_text_parsed")
    } else {
        return Err("custom QEC decode requires circuitText or demText".into());
    };

    if let Some(events) = detector_events {
        let decoder = SparseBlossomDecoder::from_dem(&dem);
        let res = decoder.decode(events)?;
        return Ok(json!({
            "mode": "custom_qec_single_shot",
            "sourceKind": source_kind,
            "numDetectors": dem.num_detectors,
            "numObservables": dem.num_observables,
            "numMechanisms": dem.mechanisms.len(),
            "decodeResult": res,
        }));
    }

    let n_shots = shots.unwrap_or(100);
    if n_shots == 0 {
        return Err("custom QEC benchmark shots must be >= 1".into());
    }
    let d = distance.unwrap_or(3).max(1);
    let r = rounds.unwrap_or(1).max(1);
    let s = seed.unwrap_or(42);
    let report = benchmark_dem_with_sparse_blossom("custom_user_dem", d, r, &dem, n_shots, s)?;
    Ok(json!({
        "mode": "custom_qec_benchmark",
        "sourceKind": source_kind,
        "report": report,
    }))
}

// ---------------------------------------------------------------------------
// 9. QuantumCalibrationFt — Arbitrary XEB, Readout Mitigation, or FT Program
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomXebInput {
    pub num_qubits: usize,
    pub depths: Vec<usize>,
    pub p_incoh: f64,
    pub p_coh: f64,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomReadoutMitigationInput {
    pub per_qubit_errors: Vec<(f64, f64)>,
    pub measured_probs: Vec<f64>,
    #[serde(default)]
    pub reference_ideal_probs: Option<Vec<f64>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomFtProgramInput {
    pub modality: HardwareModalityKind,
    pub program: HierarchicalFtProgram,
    #[serde(default = "default_ft_trials")]
    pub trials: usize,
    #[serde(default = "default_mxc_cap_mw")]
    pub mxc_heat_cap_mw: f64,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

fn default_seed() -> u64 {
    5401
}

fn default_ft_trials() -> usize {
    128
}

fn default_mxc_cap_mw() -> f64 {
    1.5
}

pub fn handle_custom_xeb(input: &CustomXebInput) -> Result<Value, String> {
    if input.num_qubits == 0 || input.num_qubits > 8 {
        return Err(format!(
            "custom XEB numQubits must be in 1..=8, got {}",
            input.num_qubits
        ));
    }
    if input.depths.is_empty() {
        return Err("custom XEB requires at least one circuit depth".into());
    }
    let rep = simulate_xeb_experiment(
        input.num_qubits,
        &input.depths,
        input.p_incoh,
        input.p_coh,
        input.seed,
    )?;
    Ok(json!({
        "mode": "custom_xeb",
        "xeb": rep,
    }))
}

pub fn handle_custom_readout_mitigation(
    input: &CustomReadoutMitigationInput,
) -> Result<Value, String> {
    let conf = ReadoutConfusionMatrix::from_per_qubit_errors(&input.per_qubit_errors)?;
    let rep = mitigate_readout_distribution(
        &conf,
        &input.measured_probs,
        input.reference_ideal_probs.as_deref(),
    )?;
    Ok(json!({
        "mode": "custom_readout_mitigation",
        "readout": rep,
    }))
}

pub fn handle_custom_ft_program(input: &CustomFtProgramInput) -> Result<Value, String> {
    let profile = HardwareModalityProfile::from_kind(input.modality)?;
    let cal = run_calibration_suite(&profile)?;
    let rep = evaluate_ft_build_success(
        &input.program,
        &profile,
        &cal.extracted_noise,
        input.trials,
        input.mxc_heat_cap_mw,
        input.seed,
    )?;
    Ok(json!({
        "mode": "custom_ft_build_success",
        "modality": input.modality,
        "report": rep,
    }))
}

// ---------------------------------------------------------------------------
// 10. AcausalDaeCompile — Arbitrary AcausalSystemSpec + SimOptions
// ---------------------------------------------------------------------------

pub fn handle_custom_acausal_dae(
    spec: &AcausalSystemSpec,
    options: Option<&AcausalSimOptions>,
) -> Result<Value, String> {
    let compiled = compile_acausal_dae(spec)?;
    let opts = options.cloned().unwrap_or_default();
    let rep = compiled.simulate(&opts)?;
    serde_json::to_value(rep).map_err(|e| format!("acausal DAE report serialize error: {e}"))
}

// ---------------------------------------------------------------------------
// 11. FmiCoSim — Arbitrary FMI 2.0 XML Validation or Custom Acausal Slave Step
// ---------------------------------------------------------------------------

pub fn handle_custom_fmi_xml(xml: &str) -> Result<Value, String> {
    if xml.trim().is_empty() {
        return Err("modelDescriptionXml must be non-empty".into());
    }
    let md = crate::fmi_cosim::parse_fmi2_model_description_xml(xml)?;
    Ok(json!({
        "mode": "custom_fmi2_xml_import",
        "fmiVersion": md.fmi_version,
        "modelName": md.model_name,
        "guid": md.guid,
        "variableCount": md.variables.len(),
        "outputCount": md.output_indices.len(),
        "modelDescription": md,
    }))
}

pub fn handle_custom_fmi_acausal_step(
    spec: &AcausalSystemSpec,
    t_end_s: f64,
    step_size_s: f64,
    integrator: AcausalIntegratorKind,
    probe_variables: &[String],
) -> Result<Value, String> {
    if !t_end_s.is_finite() || !step_size_s.is_finite() || t_end_s <= 0.0 || step_size_s <= 0.0 {
        return Err("FMI custom stepping requires finite tEndS > 0 and stepSizeS > 0".into());
    }
    let n_steps = (t_end_s / step_size_s).ceil() as usize;
    if n_steps == 0 || n_steps > 20_000 {
        return Err(format!(
            "FMI custom stepping count {n_steps} out of safe range 1..=20000"
        ));
    }
    let mut slave = crate::fmi_cosim::Fmi2AcausalSlave::fmi2_instantiate(spec, &[], integrator)?;
    slave.fmi2_setup_experiment(0.0, Some(t_end_s))?;
    slave.fmi2_enter_initialization_mode()?;
    slave.fmi2_exit_initialization_mode()?;
    for k in 0..n_steps {
        let t = (k as f64) * step_size_s;
        let h = step_size_s.min(t_end_s - t);
        if h > 0.0 {
            slave.fmi2_do_step(t, h)?;
        }
    }
    let mut final_values = serde_json::Map::new();
    let vars_to_read: Vec<String> = if probe_variables.is_empty() {
        spec.variables.clone()
    } else {
        probe_variables.to_vec()
    };
    for var_name in &vars_to_read {
        let vr = slave.value_reference_of(var_name)?;
        let val = slave.fmi2_get_real(&[vr])?[0];
        final_values.insert(var_name.clone(), json!(val));
    }
    let max_res = slave.max_residual_seen();
    slave.fmi2_terminate()?;
    Ok(json!({
        "mode": "custom_fmi2_acausal_cosim",
        "modelName": spec.name,
        "stepsExecuted": n_steps,
        "tEndS": t_end_s,
        "maxDaeResidual": max_res,
        "finalValues": final_values,
    }))
}
