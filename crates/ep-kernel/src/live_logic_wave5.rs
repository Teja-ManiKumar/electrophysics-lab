//! Wave 5A live/WASM dispatch arms for 7-state logic algebra, unrestricted
//! user-defined alphabets/operators, and canonical ROBDD/ROMDD symbolic
//! equivalence verification.

use super::{LiveRequest, LiveResponse};
use ep_core::ProvenanceBadge;
use ep_logic::algebra7::{simulate_7state_network, Gate7Spec, Logic7};
use ep_logic::custom_algebra::{
    analyze_operator_laws, builtin_algebra_preset, compile_custom_operator, eval_custom_dag,
    CustomAlphabet, CustomDagGate, CustomOperatorSpec,
};
use ep_logic::equivalence::{check_symbolic_equivalence, SymbolicCircuit};
use std::collections::BTreeMap;

pub fn dispatch_logic_7state(
    req: &LiveRequest,
    backend: &str,
    inputs: &BTreeMap<String, Logic7>,
    gates: &[Gate7Spec],
) -> LiveResponse {
    match simulate_7state_network(inputs, gates) {
        Ok(result) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedArchitecturalModel,
            "ep-logic::algebra7",
            None,
            serde_json::to_value(&result).unwrap_or_default(),
        ),
        Err(reason) => LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedArchitecturalModel,
        ),
    }
}

pub fn dispatch_logic_custom_algebra(
    req: &LiveRequest,
    backend: &str,
    preset: Option<&str>,
    alphabet: Option<&CustomAlphabet>,
    operators: &[CustomOperatorSpec],
    gates: &[CustomDagGate],
    inputs: &BTreeMap<String, u8>,
) -> LiveResponse {
    let (eff_alphabet, eff_ops) = if let Some(preset_id) = preset {
        match builtin_algebra_preset(preset_id) {
            Ok((a, mut ops)) => {
                ops.extend_from_slice(operators);
                (a, ops)
            }
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    } else if let Some(a) = alphabet {
        (a.clone(), operators.to_vec())
    } else {
        return LiveResponse::refused(
            req,
            backend,
            "logicCustomAlgebra requires either 'preset' or 'alphabet'".to_string(),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    };

    if let Err(reason) = eff_alphabet.validate() {
        return LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }

    let mut compiled = Vec::with_capacity(eff_ops.len());
    let mut laws = Vec::with_capacity(eff_ops.len());
    for spec in &eff_ops {
        match compile_custom_operator(&eff_alphabet, spec) {
            Ok(c) => match analyze_operator_laws(&eff_alphabet, &c) {
                Ok(law) => {
                    compiled.push(c);
                    laws.push(law);
                }
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            },
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    }

    let evaluated = if gates.is_empty() {
        None
    } else {
        match eval_custom_dag(&eff_alphabet, &compiled, gates, inputs) {
            Ok(vals) => {
                let symbols: BTreeMap<String, String> = vals
                    .iter()
                    .map(|(k, &d)| (k.clone(), eff_alphabet.symbols[usize::from(d)].clone()))
                    .collect();
                Some(serde_json::json!({
                    "digits": vals,
                    "symbols": symbols,
                }))
            }
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    };

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-logic::custom_algebra",
        None,
        serde_json::json!({
            "alphabet": {
                "name": eff_alphabet.name,
                "radix": eff_alphabet.radix(),
                "symbols": eff_alphabet.symbols,
                "voltagesV": eff_alphabet.resolved_voltages_v(),
            },
            "compiledOperators": compiled,
            "laws": laws,
            "evaluated": evaluated,
        }),
    )
}

pub fn dispatch_logic_equivalence(
    req: &LiveRequest,
    backend: &str,
    radix: usize,
    lhs: &SymbolicCircuit,
    rhs: &SymbolicCircuit,
    alphabet: Option<&CustomAlphabet>,
    custom_operators: &[CustomOperatorSpec],
) -> LiveResponse {
    match check_symbolic_equivalence(radix, lhs, rhs, alphabet, custom_operators) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedArchitecturalModel,
            "ep-logic::equivalence",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedArchitecturalModel,
        ),
    }
}
/// V3-036 live/WASM dispatch for multi-radix MVL synthesis, ROMDD equivalence,
/// physical cell mapping (`MultiThresholdCmos`/`PassTransistor`/`CurrentMode`),
/// PVT noise-margin signoff (`MULTI_RADIX_MARGIN_COLLAPSE`), and optional BSIM MNA check.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_multiradix_synth(
    req: &LiveRequest,
    backend: &str,
    preset: Option<&str>,
    request: Option<&ep_logic::NRadixSynthRequest>,
    style: Option<ep_logic::MultiRadixCellStyle>,
    strategy: ep_logic::MvlMinimizeStrategy,
    corners: Option<&[ep_logic::MultiRadixPvtCorner]>,
    verify_mna: bool,
) -> LiveResponse {
    let eff_style = style.unwrap_or(ep_logic::MultiRadixCellStyle::MultiThresholdCmos);
    let default_corners = ep_logic::MultiRadixPvtCorner::sky130_standard_corners();
    let eff_corners = corners.unwrap_or(&default_corners);

    if let Some(synth_req) = request {
        let gate = match ep_logic::synthesize_mvl_qm_cover(synth_req, strategy) {
            Ok(g) => g,
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        };
        let mapped =
            match ep_logic::map_mvl_gate_to_cells(synth_req, &gate, eff_style, eff_corners, None) {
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
        let mna = if verify_mna {
            let r = match ep_logic::Radix::new(synth_req.radix as u32) {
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
            match ep_logic::verify_mvl_mna_voltage_margins(r, 1.8, 0.08, 40) {
                Ok(rep) => Some(rep),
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
            None
        };
        return LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "mvl-qm-romdd-cellmapper",
            None,
            serde_json::json!({
                "mode": "customGate",
                "gate": gate,
                "physicalMap": mapped,
                "mnaVerification": mna,
            }),
        );
    }

    let preset_key = preset
        .unwrap_or("ternary_fa_unbalanced")
        .trim()
        .to_ascii_lowercase();
    match preset_key.as_str() {
        "ternary_fa_unbalanced" | "ternary_fa_balanced" => {
            let enc = if preset_key == "ternary_fa_balanced" {
                ep_logic::TernaryEncoding::Balanced
            } else {
                ep_logic::TernaryEncoding::Unbalanced
            };
            let fa = match ep_logic::synthesize_ternary_full_adder(enc, eff_style, eff_corners) {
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
            let mna = if verify_mna {
                match ep_logic::verify_mvl_mna_voltage_margins(ep_logic::Radix::TERNARY, 1.8, 0.08, 40) {
                    Ok(rep) => Some(rep),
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
                None
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "mvl-qm-romdd-cellmapper",
                None,
                serde_json::json!({
                    "mode": preset_key,
                    "ternaryFullAdder": fa,
                    "mnaVerification": mna,
                }),
            )
        }
        "ternary_4trit_alu" | "q4_4quat_alu" => {
            let (radix, radix_obj) = if preset_key == "q4_4quat_alu" {
                (4usize, ep_logic::Radix::Q4)
            } else {
                (3usize, ep_logic::Radix::TERNARY)
            };
            let alu = match ep_logic::synthesize_multidigit_radix_alu(
                &preset_key,
                radix,
                4,
                eff_style,
                eff_corners,
            ) {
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
            let mna = if verify_mna {
                match ep_logic::verify_mvl_mna_voltage_margins(radix_obj, 1.8, 0.08, 40) {
                    Ok(rep) => Some(rep),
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
                None
            };
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "mvl-qm-romdd-cellmapper",
                None,
                serde_json::json!({
                    "mode": preset_key,
                    "multiDigitAlu": alu,
                    "mnaVerification": mna,
                }),
            )
        }
        other => LiveResponse::refused(
            req,
            backend,
            format!(
                "unsupported multiRadixSynth preset '{other}' (expected ternary_fa_unbalanced|ternary_fa_balanced|ternary_4trit_alu|q4_4quat_alu)"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}
/// Input vector event submitted over IPC for `LivePayload::CompiledSim`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompiledSimVector {
    pub net: String,
    pub time_ps: u64,
    /// 4-state MSB-first string (e.g. `"0"`, `"1"`, `"01xz"`).
    pub value: String,
}

fn builtin_sdf_pipeline_preset() -> (ep_logic::SimNetlist, String, Vec<CompiledSimVector>) {
    let netlist = ep_logic::SimNetlist {
        module_name: "sdf_pipe_demo".into(),
        nets: vec![
            ep_logic::SimNetDecl {
                name: "clk".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            ep_logic::SimNetDecl {
                name: "rst_n".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            ep_logic::SimNetDecl {
                name: "d_in".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            ep_logic::SimNetDecl {
                name: "n_inv".into(),
                width: 1,
                is_input: false,
                is_output: false,
            },
            ep_logic::SimNetDecl {
                name: "q_out".into(),
                width: 1,
                is_input: false,
                is_output: true,
            },
        ],
        gates: vec![
            ep_logic::SimGate {
                instance_name: "u_inv".into(),
                kind: ep_logic::SimGateKind::Not,
                inputs: vec!["d_in".into()],
                input_pins: vec!["A".into()],
                output_net: "n_inv".into(),
                output_pin: "Y".into(),
                nominal_delay_ps: 40,
            },
            ep_logic::SimGate {
                instance_name: "u_reg".into(),
                kind: ep_logic::SimGateKind::Dff {
                    posedge: true,
                    async_reset: true,
                    rst_active_high: false,
                    rst_val: ep_logic::Logic4Vec::zero(1),
                },
                inputs: vec!["clk".into(), "n_inv".into(), "rst_n".into()],
                input_pins: vec!["CLK".into(), "D".into(), "RESET_B".into()],
                output_net: "q_out".into(),
                output_pin: "Q".into(),
                nominal_delay_ps: 100,
            },
        ],
    };
    let sdf = r#"
(DELAYFILE
  (SDFVERSION "3.0")
  (DESIGN "sdf_pipe_demo")
  (DIVIDER /)
  (TIMESCALE 1ns)
  (CELL
    (CELLTYPE "sky130_fd_sc_hd__inv_1")
    (INSTANCE u_inv)
    (DELAY (ABSOLUTE (IOPATH A Y (0.045:0.055:0.075) (0.040:0.050:0.070))))
  )
  (CELL
    (CELLTYPE "sdf_pipe_demo")
    (INSTANCE)
    (DELAY (ABSOLUTE (INTERCONNECT u_inv/Y u_reg/D (0.010:0.015:0.025) (0.010:0.015:0.025))))
  )
  (CELL
    (CELLTYPE "sky130_fd_sc_hd__dfrtp_1")
    (INSTANCE u_reg)
    (DELAY (ABSOLUTE (IOPATH CLK Q (0.110:0.140:0.180) (0.105:0.135:0.175))))
    (TIMINGCHECK
      (SETUP D (posedge CLK) (0.040:0.050:0.060))
      (HOLD D (posedge CLK) (0.015:0.020:0.025))
      (RECOVERY RESET_B (posedge CLK) (0.030:0.035:0.045))
      (REMOVAL RESET_B (posedge CLK) (0.010:0.015:0.020))
    )
  )
)
"#
    .to_string();
    let vectors = vec![
        CompiledSimVector {
            net: "clk".into(),
            time_ps: 0,
            value: "0".into(),
        },
        CompiledSimVector {
            net: "rst_n".into(),
            time_ps: 0,
            value: "0".into(),
        },
        CompiledSimVector {
            net: "d_in".into(),
            time_ps: 0,
            value: "0".into(),
        },
        CompiledSimVector {
            net: "rst_n".into(),
            time_ps: 300,
            value: "1".into(),
        },
        CompiledSimVector {
            net: "clk".into(),
            time_ps: 1000,
            value: "1".into(),
        },
        CompiledSimVector {
            net: "clk".into(),
            time_ps: 1500,
            value: "0".into(),
        },
        CompiledSimVector {
            net: "d_in".into(),
            time_ps: 1600,
            value: "1".into(),
        },
        CompiledSimVector {
            net: "clk".into(),
            time_ps: 2000,
            value: "1".into(),
        },
    ];
    (netlist, sdf, vectors)
}

/// V3-037 live/WASM dispatch for compiled 4-state/7-state cycle & SDF discrete-event simulation.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_compiled_sim(
    req: &LiveRequest,
    backend: &str,
    preset: Option<&str>,
    mode: Option<&str>,
    netlist: Option<&ep_logic::SimNetlist>,
    sdf_source: Option<&str>,
    sdf_corner: ep_logic::SdfCorner,
    vectors: &[CompiledSimVector],
    assertions: &[ep_logic::SimAssertionSpec],
    max_time_ps: Option<u64>,
) -> LiveResponse {
    let (eff_netlist, eff_sdf_src, eff_vectors) = if let Some(nl) = netlist {
        (nl.clone(), sdf_source.map(str::to_string), vectors.to_vec())
    } else {
        match preset
            .unwrap_or("sdf_pipeline")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "sdf_pipeline" => {
                let (nl, sdf, st) = builtin_sdf_pipeline_preset();
                (
                    nl,
                    sdf_source.map(str::to_string).or(Some(sdf)),
                    if vectors.is_empty() {
                        st
                    } else {
                        vectors.to_vec()
                    },
                )
            }
            other => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("unsupported compiledSim preset '{other}' (expected sdf_pipeline or custom netlist)"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }
    };

    let eff_mode = mode.unwrap_or("event").trim().to_ascii_lowercase();
    if eff_mode == "cycle" {
        let mut sim = match ep_logic::CompiledCycleSim::compile(&eff_netlist) {
            Ok(s) => s,
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        };
        for a in assertions {
            if let Err(reason) = sim.add_assertion(a.clone()) {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }
        let mut by_time: BTreeMap<u64, Vec<&CompiledSimVector>> = BTreeMap::new();
        for ev in &eff_vectors {
            by_time.entry(ev.time_ps).or_default().push(ev);
        }
        let limit = max_time_ps.unwrap_or(u64::MAX);
        let mut end_t = 0u64;
        for (t, evs) in by_time {
            if t > limit {
                break;
            }
            for ev in evs {
                let v = match ep_logic::Logic4Vec::from_vcd_string(&ev.value) {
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
                if let Err(reason) = sim.set_input(&ev.net, v) {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            }
            sim.step_at(t, true);
            end_t = t;
        }
        let vcd = sim.vcd.finish_vcd();
        let fst = sim.vcd.finish_fst();
        let ratio = if fst.is_empty() {
            1.0
        } else {
            (vcd.len() as f64) / (fst.len() as f64)
        };
        return LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "compiled-4state-cycle-sim",
            None,
            serde_json::json!({
                "mode": "cycle",
                "endTimePs": end_t,
                "totalGateEvals": sim.total_gate_evals,
                "contentions": sim.contentions,
                "assertionFailures": sim.assertion_failures,
                "vcd": vcd,
                "fstByteLen": fst.len(),
                "fstCompressionRatio": ratio,
            }),
        );
    }

    let sdf_db = match eff_sdf_src {
        Some(ref s) => match ep_logic::parse_sdf(s) {
            Ok(db) => Some(db),
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("SDF parse error: {reason}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        },
        None => None,
    };

    let mut sim =
        match ep_logic::EventGateSim::with_defaults(&eff_netlist, sdf_db.as_ref(), sdf_corner) {
            Ok(s) => s,
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        };
    for a in assertions {
        if let Err(reason) = sim.add_assertion(a.clone()) {
            return LiveResponse::refused(
                req,
                backend,
                reason,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    }
    for ev in &eff_vectors {
        let v = match ep_logic::Logic4Vec::from_vcd_string(&ev.value) {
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
        if let Err(reason) = sim.schedule_input(&ev.net, ev.time_ps, v) {
            return LiveResponse::refused(
                req,
                backend,
                reason,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    }
    let summary = match sim.run_until(max_time_ps.unwrap_or(100_000)) {
        Ok(s) => s,
        Err(reason) => {
            return LiveResponse::refused(
                req,
                backend,
                reason,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };
    let vcd = sim.vcd.finish_vcd();
    let fst = sim.vcd.finish_fst();
    let ratio = if fst.is_empty() {
        1.0
    } else {
        (vcd.len() as f64) / (fst.len() as f64)
    };
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "stratified-timing-wheel-sdf-sim",
        None,
        serde_json::json!({
            "mode": "event",
            "summary": summary,
            "vcd": vcd,
            "fstByteLen": fst.len(),
            "fstCompressionRatio": ratio,
        }),
    )
}
fn default_mcmm_sta_starter() -> (
    ep_logic::MappedNetlist,
    String,
    String,
    ep_logic::ClockTreeSpec,
) {
    let verilog = r#"
module sta_pipe_demo(
    input wire clk,
    input wire rst_n,
    input wire d_in,
    output reg q_out
);
    reg stage1;
    wire mid;
    assign mid = ~(stage1 & d_in);
    always @(posedge clk or negedge rst_n) begin
        if (!rst_n) begin
            stage1 <= 1'b0;
            q_out <= 1'b0;
        end else begin
            stage1 <= d_in;
            q_out <= ~mid;
        end
    end
endmodule
"#;
    let lib = ep_logic::sky130a_hd_builtin_liberty();
    let mapped = ep_logic::techmap_verilog(verilog, Some(&lib), ep_logic::MapObjective::MinDelay)
        .expect("starter sta_pipe_demo must techmap");
    let sdc = r#"
create_clock -name clk -period 4.0 [get_ports clk]
set_input_delay -clock clk -max 0.35 [get_ports d_in]
set_input_delay -clock clk -min 0.08 [get_ports d_in]
set_output_delay -clock clk -max 0.30 [get_ports q_out]
set_output_delay -clock clk -min 0.05 [get_ports q_out]
set_clock_uncertainty -setup 0.06 [get_clocks clk]
set_clock_uncertainty -hold 0.02 [get_clocks clk]
"#
    .to_string();
    let mut tree = ep_logic::ClockTreeSpec::default();
    for cell in &mapped.cells {
        if cell.is_sequential {
            tree.sink_paths.insert(
                cell.instance_name.clone(),
                vec![
                    ep_logic::ClockTreeStage {
                        id: "clk_root".into(),
                        nominal_delay_ns: 0.12,
                    },
                    ep_logic::ClockTreeStage {
                        id: "clk_trunk".into(),
                        nominal_delay_ns: 0.15,
                    },
                    ep_logic::ClockTreeStage {
                        id: format!("leaf_{}", cell.instance_name),
                        nominal_delay_ns: 0.06,
                    },
                ],
            );
        }
    }
    (mapped, String::new(), sdc, tree)
}

/// V3-038 live/WASM dispatch for Multi-Corner Multi-Mode Static Timing Analysis (NLDM/CCS +
/// IEEE 1481 SPEF + SDC + OCV/AOCV + CRPR) and structural CDC/RDC signoff.
///
/// Accepts arbitrary user Verilog or pre-mapped `MappedNetlist`, custom Liberty `.lib`,
/// custom `.spef`, custom `.sdc`, custom clock tree, and arbitrary PVT/OCV corners.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_mcmm_sta(
    req: &LiveRequest,
    backend: &str,
    verilog: Option<&str>,
    netlist: Option<&ep_logic::MappedNetlist>,
    liberty_source: Option<&str>,
    spef_source: Option<&str>,
    sdc_source: Option<&str>,
    clock_tree: Option<&ep_logic::ClockTreeSpec>,
    corners: Option<&[ep_logic::StaCornerConfig]>,
    mode_name: Option<&str>,
) -> LiveResponse {
    let lib = match liberty_source {
        Some(src) if !src.trim().is_empty() => match ep_logic::parse_liberty(src) {
            Ok(l) => l,
            Err(e) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("Liberty parse error: {e}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        },
        _ => ep_logic::sky130a_hd_builtin_liberty(),
    };

    let (eff_netlist, default_spef, default_sdc, default_tree) = if let Some(nl) = netlist {
        (nl.clone(), String::new(), String::new(), None)
    } else if let Some(vsrc) = verilog {
        match ep_logic::techmap_verilog(vsrc, Some(&lib), ep_logic::MapObjective::MinDelay) {
            Ok(mapped) => (mapped, String::new(), String::new(), None),
            Err(e) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("Verilog synthesis/techmap failed: {e}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }
    } else {
        let (nl, sp, sd, tr) = default_mcmm_sta_starter();
        (nl, sp, sd, Some(tr))
    };

    let eff_sdc = match sdc_source {
        Some(s) if !s.trim().is_empty() => s.to_string(),
        _ if !default_sdc.is_empty() => default_sdc,
        _ => "create_clock -name clk -period 5.0 [get_ports clk]\n".to_string(),
    };
    let eff_spef = spef_source
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!default_spef.is_empty()).then_some(default_spef.as_str()));
    let eff_tree = clock_tree.or(default_tree.as_ref());
    let default_corners = ep_logic::StaCornerConfig::standard_ss_tt_ff();
    let eff_corners = corners
        .filter(|c| !c.is_empty())
        .unwrap_or(&default_corners);
    let eff_mode = mode_name.unwrap_or("func");

    match ep_logic::run_mcmm_sta_signoff(
        &eff_netlist,
        &lib,
        eff_spef,
        &eff_sdc,
        eff_tree,
        eff_corners,
        eff_mode,
    ) {
        Ok(bundle) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "mcmm-sta-ccs-spef-sdc-crpr-cdc",
            None,
            serde_json::json!(bundle),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}
/// V3-039 live/WASM dispatch for Native CDCL SAT, AIG Miter CEC, Sequential BMC/k-Induction,
/// BTOR2, and SMT-LIB2 (`QF_BV`) formal verification.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_formal_verify(
    req: &LiveRequest,
    backend: &str,
    mode: &str,
    spec_verilog: Option<&str>,
    impl_verilog: Option<&str>,
    btor2_source: Option<&str>,
    smt2_source: Option<&str>,
    max_k: Option<usize>,
    max_conflicts: Option<u64>,
    record_drat: Option<bool>,
) -> LiveResponse {
    let cfg = ep_logic::CdclConfig {
        max_conflicts: max_conflicts.unwrap_or(100_000),
        record_drat: record_drat.unwrap_or(false),
        ..ep_logic::CdclConfig::default()
    };

    match mode {
        "cec" => {
            let (Some(sv), Some(iv)) = (spec_verilog, impl_verilog) else {
                return LiveResponse::refused(
                    req,
                    backend,
                    "formalVerify mode='cec' requires both specVerilog and implVerilog".to_string(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            };
            let spec_ir = match ep_logic::compile_verilog_to_rtl_ir(sv) {
                Ok(m) => m,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("specVerilog parse error: {e}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let impl_ir = match ep_logic::compile_verilog_to_rtl_ir(iv) {
                Ok(m) => m,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("implVerilog parse error: {e}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let spec_aig = match ep_logic::bitblast_rtl_module(&spec_ir.0) {
                Ok(a) => a,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("specVerilog AIG lowering error: {e}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let impl_aig = match ep_logic::bitblast_rtl_module(&impl_ir.0) {
                Ok(a) => a,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("implVerilog AIG lowering error: {e}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            match ep_logic::cdcl_cec_aigs(&spec_aig, &impl_aig, cfg) {
                Ok(rep) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "cdcl-sat-cec-miter",
                    None,
                    serde_json::json!(rep),
                ),
                Err(e) => {
                    LiveResponse::refused(req, backend, e, ProvenanceBadge::SimulatedPhysicsModel)
                }
            }
        }
        "bmc" | "k_induction" => {
            let Some(bsrc) = btor2_source else {
                return LiveResponse::refused(
                    req,
                    backend,
                    "formalVerify mode='bmc'/'k_induction' requires btor2Source".to_string(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            };
            let ts = match ep_logic::parse_btor2(bsrc) {
                Ok(t) => t,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("BTOR2 parse error: {e}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let k = max_k.unwrap_or(10).min(64);
            let res = if mode == "bmc" {
                ep_logic::run_bmc(&ts, k, cfg)
            } else {
                ep_logic::run_k_induction(&ts, k, true, cfg)
            };
            match res {
                Ok(rep) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    if mode == "bmc" {
                        "cdcl-bmc-btor2"
                    } else {
                        "cdcl-kinduction-btor2"
                    },
                    None,
                    serde_json::json!(rep),
                ),
                Err(e) => {
                    LiveResponse::refused(req, backend, e, ProvenanceBadge::SimulatedPhysicsModel)
                }
            }
        }
        "smt2" => {
            let Some(ssrc) = smt2_source else {
                return LiveResponse::refused(
                    req,
                    backend,
                    "formalVerify mode='smt2' requires smt2Source".to_string(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            };
            match ep_logic::solve_smt2_qfbv(ssrc, cfg) {
                Ok(rep) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "cdcl-smt2-qfbv",
                    None,
                    serde_json::json!(rep),
                ),
                Err(e) => {
                    LiveResponse::refused(req, backend, e, ProvenanceBadge::SimulatedPhysicsModel)
                }
            }
        }
        other => LiveResponse::refused(
            req,
            backend,
            format!(
                "unsupported formalVerify mode '{other}' (expected cec, bmc, k_induction, or smt2)"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}
