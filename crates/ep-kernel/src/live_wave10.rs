//! Wave 10A (#182) — Live IPC / WASM Dispatch for Sparse 2D/3D Electromagnetic Field Solver
//! (`emFieldSolve`: quasi-TEM transmission line RLGC/S-params & 3D planar transmon Maxwell capacitance).

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_em::{
    extract_transmission_line_2d, extract_transmon_3d_capacitance, TransmissionLineRequest,
    Transmon3DEmRequest,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmFieldSolveRequest {
    /// "tline_2d" | "transmon_3d"
    pub mode: String,
    #[serde(default)]
    pub tline: Option<TransmissionLineRequest>,
    #[serde(default)]
    pub transmon: Option<Transmon3DEmRequest>,
}

pub fn dispatch_em_field_solve(
    req: &LiveRequest,
    backend: &str,
    em_req: &EmFieldSolveRequest,
) -> LiveResponse {
    match em_req.mode.as_str() {
        "tline_2d" => match &em_req.tline {
            Some(t_req) => match extract_transmission_line_2d(t_req) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-em/fvm-laplace-2d-tline-v10",
                    None,
                    serde_json::to_value(&report).unwrap_or_default(),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            },
            None => LiveResponse::refused(
                req,
                backend,
                "emFieldSolve mode 'tline_2d' requires 'tline' payload".into(),
                ProvenanceBadge::SimulatedPhysicsModel,
            ),
        },
        "transmon_3d" => match &em_req.transmon {
            Some(tm_req) => match extract_transmon_3d_capacitance(tm_req) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-em/fvm-laplace-3d-transmon-v10",
                    None,
                    serde_json::to_value(&report).unwrap_or_default(),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            },
            None => LiveResponse::refused(
                req,
                backend,
                "emFieldSolve mode 'transmon_3d' requires 'transmon' payload".into(),
                ProvenanceBadge::SimulatedPhysicsModel,
            ),
        },
        other => LiveResponse::refused(
            req,
            backend,
            format!(
                "unsupported emFieldSolve mode '{other}' (expected 'tline_2d' or 'transmon_3d')"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}

// ---------------------------------------------------------------------------
// Wave 10B (#183) — Industrial SPICE Convergence Stack, Adaptive TR-BDF2 LTE
// & 1,000+ Node Batch Sparse-LU Dispatch (`spiceBatchSolve`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpiceBatchSolveRequest {
    /// "dc_homotopy" | "tran_adaptive"
    pub mode: String,
    pub spice_source: String,
    #[serde(default)]
    pub probe_nodes: Vec<String>,
    #[serde(default)]
    pub tolerance: Option<f64>,
    #[serde(default)]
    pub gmin: Option<f64>,
    #[serde(default)]
    pub t_stop_s: Option<f64>,
    #[serde(default)]
    pub h_max_s: Option<f64>,
    #[serde(default)]
    pub h_init_s: Option<f64>,
    #[serde(default)]
    pub h_min_s: Option<f64>,
    #[serde(default)]
    pub reltol: Option<f64>,
    #[serde(default)]
    pub max_accepted_steps: Option<usize>,
}

pub fn dispatch_spice_batch_solve(
    req: &LiveRequest,
    backend: &str,
    s_req: &SpiceBatchSolveRequest,
) -> LiveResponse {
    if s_req.spice_source.trim().is_empty() {
        return LiveResponse::refused(
            req,
            backend,
            "spiceBatchSolve requires non-empty spiceSource".into(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    match s_req.mode.as_str() {
        "dc_homotopy" => {
            let nl = match ep_circuit::parse_spice(&s_req.spice_source) {
                Ok(n) => n,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("SPICE parse error: {e}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    )
                }
            };
            let topo = ep_circuit::validate_dc_topology(&nl);
            if !topo.valid {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!(
                        "DC topology invalid: floating={:?}, vsourceLoops={:?}",
                        topo.floating_nodes, topo.vsource_loops
                    ),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
            let opts = ep_circuit::SolveOptions {
                tolerance: s_req.tolerance.unwrap_or(1e-9).clamp(1e-12, 1e-4),
                gmin: s_req.gmin.unwrap_or(1e-12).clamp(1e-15, 1e-6),
                ..ep_circuit::SolveOptions::default()
            };
            let (sol, info) = match ep_circuit::solve_dc_batch(&nl, &opts) {
                Ok(pair) => pair,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("{e}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    )
                }
            };
            if !sol.converged {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!(
                        "DC homotopy failed to converge (residual={:.3e})",
                        sol.residual_norm
                    ),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
            let kcl = ep_circuit::kcl_max_residual(&nl, &sol);
            let mut node_voltages = std::collections::BTreeMap::new();
            if s_req.probe_nodes.is_empty() {
                for (idx, name) in nl.node_names.iter().enumerate().take(256) {
                    if idx == 0 {
                        continue;
                    }
                    node_voltages.insert(name.clone(), sol.node_voltages[idx]);
                }
            } else {
                for p in &s_req.probe_nodes {
                    if let Some(idx) = nl
                        .node_names
                        .iter()
                        .position(|n| n.eq_ignore_ascii_case(p))
                    {
                        node_voltages.insert(p.clone(), sol.node_voltages[idx]);
                    } else {
                        return LiveResponse::refused(
                            req,
                            backend,
                            format!("probe node '{p}' not found in circuit"),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            }

            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-circuit/sparse-lu-homotopy-v10b",
                None,
                serde_json::json!({
                    "mode": "dc_homotopy",
                    "converged": sol.converged,
                    "nodeCount": nl.n_nodes(),
                    "elementCount": nl.elements.len(),
                    "residualNorm": sol.residual_norm,
                    "kclMaxResidualA": kcl,
                    "homotopy": info,
                    "nodeVoltages": node_voltages,
                }),
            )
        }
        "tran_adaptive" => {
            let t_stop_s = match s_req.t_stop_s {
                Some(v) if v.is_finite() && v > 0.0 => v,
                _ => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        "tran_adaptive requires finite tStopS > 0".into(),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    )
                }
            };
            if s_req.probe_nodes.is_empty() {
                return LiveResponse::refused(
                    req,
                    backend,
                    "tran_adaptive requires at least one probe node".into(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
            let h_max_s = s_req
                .h_max_s
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(t_stop_s / 100.0);
            let mut cfg = ep_circuit::AdaptiveTranOptions::standard(t_stop_s, h_max_s);
            if let Some(v) = s_req.h_init_s.filter(|v| v.is_finite() && *v > 0.0) {
                cfg.h_init_s = v;
            }
            if let Some(v) = s_req.h_min_s.filter(|v| v.is_finite() && *v > 0.0) {
                cfg.h_min_s = v;
            }
            if let Some(v) = s_req.reltol.filter(|v| v.is_finite() && *v > 0.0) {
                cfg.reltol = v.clamp(1e-6, 1e-1);
            }
            if let Some(m) = s_req.max_accepted_steps {
                cfg.max_accepted_steps = m.clamp(10, 50_000);
            }
            let probe_refs: Vec<&str> = s_req.probe_nodes.iter().map(String::as_str).collect();
            match ep_circuit::run_spice_tran_adaptive(&s_req.spice_source, &probe_refs, &cfg) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit/tr-bdf2-lte-adaptive-v10b",
                    None,
                    serde_json::to_value(&report).unwrap_or_default(),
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
            format!(
                "unsupported spiceBatchSolve mode '{other}' (expected 'dc_homotopy' or 'tran_adaptive')"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}

// ---------------------------------------------------------------------------
// Wave 10C (#184) — Frontier 2 Hierarchical Multi-Bit ALU Silicon Compiler
// Dispatch (`hierarchicalAluCompile`: multi-row placement, well taps, Met1-Met4
// global+detailed routing, hierarchical GDSII, DRC, golden LVS, RCX & SPEF)
// ---------------------------------------------------------------------------

pub fn dispatch_hierarchical_alu_compile(
    req: &LiveRequest,
    backend: &str,
    alu_req: &ep_chip::HierarchicalAluRequest,
) -> LiveResponse {
    match ep_chip::compile_hierarchical_alu(alu_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-chip/sky130a-hierarchical-alu-pnr-v10c",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

// ---------------------------------------------------------------------------
// Wave 10D (#185) — PCB 2D Polygon Boolean Copper Pours, A* Rip-Up-and-Reroute,
// Lossless KiCad 8 .kicad_sch Round-Trip & Sandboxed ISO-10303-21 STEP Reader
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbBooleanPourRequest {
    pub assembly: ep_pcb::PcbAssembly,
    #[serde(default)]
    pub pour_id: Option<String>,
    #[serde(default)]
    pub config: ep_pcb::PourBooleanConfig,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbBooleanPourResponse {
    pub pours: Vec<ep_pcb::PourBooleanResult>,
    pub total_surviving_area_mm2: f64,
    pub total_pruned_islands: usize,
}

pub fn dispatch_pcb_boolean_pour(
    req: &LiveRequest,
    backend: &str,
    pour_req: &PcbBooleanPourRequest,
) -> LiveResponse {
    if pour_req.assembly.pours.is_empty() {
        return LiveResponse::refused(
            req,
            backend,
            "assembly contains no copper pours to evaluate".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    let mut results = Vec::new();
    for p in &pour_req.assembly.pours {
        if let Some(ref target) = pour_req.pour_id {
            if &p.id != target {
                continue;
            }
        }
        match ep_pcb::compute_copper_pour_polygons(
            p,
            &pour_req.assembly.board,
            &pour_req.assembly.footprints,
            &pour_req.config,
        ) {
            Ok(r) => results.push(r),
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                )
            }
        }
    }
    if results.is_empty() {
        return LiveResponse::refused(
            req,
            backend,
            "requested pourId was not found in assembly".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    let total_surviving_area_mm2 = results.iter().map(|r| r.surviving_area_mm2).sum();
    let total_pruned_islands = results.iter().map(|r| r.pruned_dead_copper_islands).sum();
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-pcb/2d-polygon-boolean-pour-v10d",
        None,
        serde_json::to_value(PcbBooleanPourResponse {
            pours: results,
            total_surviving_area_mm2,
            total_pruned_islands,
        })
        .unwrap_or_default(),
    )
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbAstarRouteRequest {
    pub assembly: ep_pcb::PcbAssembly,
    #[serde(default)]
    pub config: ep_pcb::AStarRouterConfig,
    #[serde(default = "default_true_w10d")]
    pub merge_into_assembly: bool,
}

fn default_true_w10d() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbAstarRouteResponse {
    pub report: ep_pcb::AStarRouteReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routed_assembly: Option<ep_pcb::PcbAssembly>,
}

pub fn dispatch_pcb_astar_route(
    req: &LiveRequest,
    backend: &str,
    route_req: &PcbAstarRouteRequest,
) -> LiveResponse {
    match ep_pcb::route_assembly_astar_ripup(&route_req.assembly, &route_req.config) {
        Ok(report) => {
            let routed_assembly = if route_req.merge_into_assembly {
                let mut asm = route_req.assembly.clone();
                asm.board.segments.extend(report.segments.clone());
                asm.board.vias.extend(report.vias.clone());
                Some(asm)
            } else {
                None
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-pcb/astar-ripup-router-v10d",
                None,
                serde_json::to_value(PcbAstarRouteResponse {
                    report,
                    routed_assembly,
                })
                .unwrap_or_default(),
            )
        }
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbStepRoundtripRequest {
    #[serde(default)]
    pub assembly: Option<ep_pcb::PcbAssembly>,
    #[serde(default)]
    pub step_text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbStepRoundtripResponse {
    pub step_text: String,
    pub parsed: ep_pcb::StepReadReport,
}

pub fn dispatch_pcb_step_roundtrip(
    req: &LiveRequest,
    backend: &str,
    step_req: &PcbStepRoundtripRequest,
) -> LiveResponse {
    let step_text = if let Some(ref raw) = step_req.step_text {
        raw.clone()
    } else if let Some(ref asm) = step_req.assembly {
        ep_pcb::export_assembly_step(asm)
    } else {
        return LiveResponse::refused(
            req,
            backend,
            "pcbStepRoundtrip requires either assembly or stepText".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    };
    match ep_pcb::parse_step_sandboxed(&step_text) {
        Ok(parsed) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-pcb/iso10303-21-step-sandbox-v10d",
            None,
            serde_json::to_value(PcbStepRoundtripResponse { step_text, parsed })
                .unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbKicadSchRoundtripRequest {
    #[serde(default)]
    pub schematic: Option<ep_pcb::KicadSchematic>,
    #[serde(default)]
    pub kicad_sch_text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbKicadSchRoundtripResponse {
    pub kicad_sch_text: String,
    pub parsed: ep_pcb::KicadSchematic,
    pub lossless_verified: bool,
    pub diagnostics: Vec<ep_pcb::KicadImportDiagnostic>,
}

pub fn dispatch_pcb_kicad_sch_roundtrip(
    req: &LiveRequest,
    backend: &str,
    sch_req: &PcbKicadSchRoundtripRequest,
) -> LiveResponse {
    let (kicad_sch_text, orig) = if let Some(ref sch) = sch_req.schematic {
        (ep_pcb::export_kicad_sch(sch), Some(sch.clone()))
    } else if let Some(ref raw) = sch_req.kicad_sch_text {
        (raw.clone(), None)
    } else {
        return LiveResponse::refused(
            req,
            backend,
            "pcbKicadSchRoundtrip requires schematic or kicadSchText".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    };
    match ep_pcb::parse_kicad_sch_with_diagnostics(&kicad_sch_text) {
        Ok((parsed, diagnostics)) => {
            let lossless_verified = orig.as_ref().map(|o| o == &parsed).unwrap_or(true);
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-pcb/kicad8-sch-roundtrip-v10d",
                None,
                serde_json::to_value(PcbKicadSchRoundtripResponse {
                    kicad_sch_text,
                    parsed,
                    lossless_verified,
                    diagnostics,
                })
                .unwrap_or_default(),
            )
        }
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

// ---------------------------------------------------------------------------
// Wave 10E (#186) — Native ELF32 + DWARF Source-Level Debugger &
// Cycle-Accurate Peripheral / DMA Co-Simulation (ep-avr & ep-chip)
// ---------------------------------------------------------------------------

fn decode_base64_strict(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return Err("invalid base64 payload length".into());
    }
    let val_of = |b: u8| -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 character 0x{b:02X}")),
        }
    };
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
        let a = val_of(chunk[0])?;
        let b = val_of(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val_of(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val_of(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfDebugInspectRequest {
    pub elf_base64: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfDebugInspectResponse {
    pub arch: ep_core::ElfArch,
    pub entry_point: u32,
    pub dwarf_version: Option<u16>,
    pub segment_count: usize,
    pub total_load_bytes: usize,
    pub symbol_count: usize,
    pub line_entry_count: usize,
    pub symbols: Vec<ep_core::ElfSymbol>,
    pub line_table: Vec<ep_core::DwarfLineEntry>,
    pub sha256: String,
}

pub fn dispatch_elf_debug_inspect(
    req: &LiveRequest,
    backend: &str,
    inspect_req: &ElfDebugInspectRequest,
) -> LiveResponse {
    let bytes = match decode_base64_strict(&inspect_req.elf_base64) {
        Ok(b) => b,
        Err(reason) => {
            return LiveResponse::refused(
                req,
                backend,
                reason,
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };
    match ep_core::parse_elf32(&bytes) {
        Ok(img) => {
            let total_load_bytes = img.segments.iter().map(|s| s.data.len()).sum();
            let resp = ElfDebugInspectResponse {
                arch: img.arch,
                entry_point: img.entry_point,
                dwarf_version: img.dwarf_version,
                segment_count: img.segments.len(),
                total_load_bytes,
                symbol_count: img.symbols.len(),
                line_entry_count: img.line_table.len(),
                symbols: img.symbols,
                line_table: img.line_table,
                sha256: img.sha256,
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedArchitecturalModel,
                "ep-core/elf32-dwarf-inspector-v10e",
                None,
                serde_json::to_value(resp).unwrap_or_default(),
            )
        }
        Err(reason) => LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedArchitecturalModel,
        ),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfLineBreakpointSpec {
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfWatchpointSpec {
    pub id: String,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub addr: Option<u32>,
    #[serde(default = "default_wp_len_w10e")]
    pub len: u32,
}

fn default_wp_len_w10e() -> u32 {
    1
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfI2cSlaveSpec {
    pub addr_7bit: u8,
    pub rx_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfDebugRunRequest {
    pub elf_base64: String,
    #[serde(default = "default_mode_w10e")]
    pub mode: String, // "continue" | "step_line" | "step_instruction"
    #[serde(default = "default_steps_w10e")]
    pub max_cycles: u64,
    #[serde(default = "default_fcpu_w10e")]
    pub f_cpu_hz: u64,
    #[serde(default)]
    pub breakpoint_lines: Vec<ElfLineBreakpointSpec>,
    #[serde(default)]
    pub breakpoint_symbols: Vec<String>,
    #[serde(default)]
    pub watchpoints: Vec<ElfWatchpointSpec>,
    #[serde(default)]
    pub i2c_slaves: Vec<ElfI2cSlaveSpec>,
}

fn default_mode_w10e() -> String {
    "continue".to_string()
}
fn default_steps_w10e() -> u64 {
    200_000
}
fn default_fcpu_w10e() -> u64 {
    16_000_000
}

pub fn dispatch_elf_debug_run(
    req: &LiveRequest,
    backend: &str,
    run_req: &ElfDebugRunRequest,
) -> LiveResponse {
    if run_req.max_cycles == 0 || run_req.max_cycles > 5_000_000 {
        return LiveResponse::refused(
            req,
            backend,
            "elfDebugRun maxCycles must be in 1..=5_000_000".to_string(),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }
    let bytes = match decode_base64_strict(&run_req.elf_base64) {
        Ok(b) => b,
        Err(reason) => {
            return LiveResponse::refused(
                req,
                backend,
                reason,
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };
    let parsed = match ep_core::parse_elf32(&bytes) {
        Ok(p) => p,
        Err(reason) => {
            return LiveResponse::refused(
                req,
                backend,
                reason,
                ProvenanceBadge::SimulatedArchitecturalModel,
            )
        }
    };

    match parsed.arch {
        ep_core::ElfArch::Avr => {
            let mut dbg = match ep_avr::AvrDebugger::from_elf(&bytes, run_req.f_cpu_hz) {
                Ok(d) => d,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    )
                }
            };
            for s in &run_req.i2c_slaves {
                dbg.mcu.register_twi_slave(s.addr_7bit, &s.rx_bytes);
            }
            for bp in &run_req.breakpoint_lines {
                if let Err(reason) = dbg.add_breakpoint_line(&bp.file, bp.line) {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            }
            for sym in &run_req.breakpoint_symbols {
                if let Err(reason) = dbg.add_breakpoint_symbol(sym) {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            }
            for wp in &run_req.watchpoints {
                if let Some(ref sym) = wp.symbol {
                    if let Err(reason) = dbg.add_watchpoint_symbol(wp.id.clone(), sym) {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedArchitecturalModel,
                        );
                    }
                } else if let Some(addr) = wp.addr {
                    dbg.add_watchpoint_addr(
                        wp.id.clone(),
                        (addr & 0xFFFF) as u16,
                        wp.len.min(64) as u16,
                    );
                }
            }
            let report = match run_req.mode.as_str() {
                "step_instruction" => dbg.step_instruction(),
                "step_line" => dbg.step_source_line(run_req.max_cycles),
                "continue" => dbg.continue_until_event(run_req.max_cycles),
                other => Err(format!("unsupported elfDebugRun mode '{other}'")),
            };
            match report {
                Ok(rep) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                    "ep-avr/elf32-dwarf-debugger-v10e",
                    None,
                    serde_json::json!({ "arch": "avr", "report": rep }),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                ),
            }
        }
        ep_core::ElfArch::Riscv32 => {
            let mut dbg = match ep_chip::Rv32ElfDebugger::from_elf(&bytes, 64 * 1024) {
                Ok(d) => d,
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    )
                }
            };
            for s in &run_req.i2c_slaves {
                dbg.register_i2c_slave(s.addr_7bit, &s.rx_bytes);
            }
            for bp in &run_req.breakpoint_lines {
                if let Err(reason) = dbg.add_breakpoint_line(&bp.file, bp.line) {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            }
            for sym in &run_req.breakpoint_symbols {
                if let Err(reason) = dbg.add_breakpoint_symbol(sym) {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            }
            for wp in &run_req.watchpoints {
                if let Some(ref sym) = wp.symbol {
                    if let Err(reason) = dbg.add_watchpoint_symbol(wp.id.clone(), sym) {
                        return LiveResponse::refused(
                            req,
                            backend,
                            reason,
                            ProvenanceBadge::SimulatedArchitecturalModel,
                        );
                    }
                } else if let Some(addr) = wp.addr {
                    dbg.add_watchpoint_addr(wp.id.clone(), addr, wp.len.min(64));
                }
            }
            let report = match run_req.mode.as_str() {
                "step_instruction" => dbg.step_instruction(),
                "step_line" => dbg.step_source_line(run_req.max_cycles),
                "continue" => dbg.continue_until_event(run_req.max_cycles),
                other => Err(format!("unsupported elfDebugRun mode '{other}'")),
            };
            match report {
                Ok(rep) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                    "ep-chip/rv32-elf32-dwarf-dma-debugger-v10e",
                    None,
                    serde_json::json!({ "arch": "riscv32", "report": rep }),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                ),
            }
        }
    }
}
