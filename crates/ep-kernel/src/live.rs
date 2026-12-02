//! WP-8.1 shared live kernel dispatcher for native Tauri IPC and `ep-kernel-wasm`.
//!
//! Both transports serialize the exact same `LiveRequest` / `LiveResponse` wire
//! contract and enforce `ep-core` admission before allocating solver state.

use ep_chip::gpu::{GpuConfig, LaneOutcome, WarpScheduler};
use ep_chip::soc::{compare_architectures, CompareOptions, DvfsController};
use ep_chip::tpu::{Q4DequantTable, QdqScales, SystolicTpu, TpuConfig};
use ep_chip::twin::TwinCpu;
use ep_circuit::{solve_dc, ElementKind, MosfetParams, MosfetType, Netlist, SolveOptions};
use ep_core::admission::{AdmissionController, AdmissionRequest};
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
use ep_quantum::qasm::{parse_qasm, run_qasm};
use ep_quantum::qec::{
    admit_qec_frame, esm_bit_flip_logical_error_rate, esm_surface_logical_error_rate,
    qec_frame_working_set_bytes, DecoderKind, PauliFrame, RotatedSurfaceCode,
};
use ep_thermal::cryo::{verified_cryostat, DilutionCryostat};
use ep_thermal::pde::{BoundaryMode, Scheme, ThermalGrid2D};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

pub const KERNEL_PROTOCOL_VERSION: &str = "ep-kernel/live/1";
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024; // 1 MiB frame/response bound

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

    let controller = AdmissionController::new();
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
                    serde_json::json!({ "admitted": true, "reason": dec.reason }),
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
        } => dispatch_quantum_qasm(req, backend, &controller, qasm, *seed, *readout_fidelity),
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
    }
}

/// JSON entry point shared by native Tauri IPC and WASM.
pub fn dispatch_json(request_json: &str, backend: &str) -> String {
    let parsed: Result<LiveRequest, _> = serde_json::from_str(request_json);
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
    if out.len() > MAX_RESPONSE_BYTES {
        return serde_json::json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": resp.request_id,
            "workspaceId": resp.workspace_id,
            "backend": backend,
            "admitted": false,
            "reason": format!("response size {} bytes exceeds {} byte bound", out.len(), MAX_RESPONSE_BYTES),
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
) -> LiveResponse {
    if !dt_s.is_finite()
        || dt_s <= 0.0
        || !power_w.is_finite()
        || power_w < 0.0
        || !drive_power_w.is_finite()
        || drive_power_w < 0.0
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
        4e-4,
        5e-4,
        2329.0 * 700.0,
        148.0,
        300.0,
        40.0,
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
    match run_qasm(&prog, controller, seed, readout_fidelity) {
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
                "purity": res.purity,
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
) -> LiveResponse {
    if !p.is_finite() || !(0.0..=0.5).contains(&p) || trials == 0 || trials > 5000 {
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
            let trial = surface.trial(p, p, seed, decoder_kind);
            let rate = surface.logical_error_rate(trials.min(256), p, p, seed, decoder_kind);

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
}
