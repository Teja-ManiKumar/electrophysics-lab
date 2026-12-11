//! v9.0 Track 4 — Live WASM/Tauri Dispatchers for Digital Logic (STA / Dynamic Timing / Verilog-2005 / VCD)
//! and SKY130A Silicon Tape-Out Studio (DRC / LVS / RCX / Post-Layout SPICE / GDSII v6.0).

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_chip::{
    build_fabrication_bundle, build_sky130_and2_library, build_sky130_buf2_library,
    build_sky130_inv1, build_sky130_inv3_chain_library, build_sky130_nand2, build_sky130_nor2,
    build_sky130_or2_library, read_gdsii, schematic_and2, schematic_buf2, schematic_inv1,
    schematic_inv3_chain, schematic_nand2, schematic_nor2, schematic_or2, LayoutLibrary,
    Sky130Layer,
};
use ep_logic::components::{BlockParams, ComponentKind, FsmTransition};
use ep_logic::{
    analyze_static_timing, check_dynamic_timing, export_vcd, export_verilog, run_logic,
    synthesize_verilog, Block, LogicDiagram, PortRef, Radix, RunOptions, SynthSummary,
    VerilogSynthOptions, Wire,
};

pub fn default_logic_preset() -> String {
    "pipeline_sta".to_string()
}
pub fn default_clock_period_ps() -> u64 {
    120
}
pub fn default_gate_delay_ps() -> u64 {
    25
}
pub fn default_t_hold_ps() -> u64 {
    5
}
pub fn default_max_ticks() -> u64 {
    450
}

pub fn default_silicon_cell() -> String {
    "sky130_inv1".to_string()
}
pub fn default_w_n_nm() -> i32 {
    420
}
pub fn default_w_p_nm() -> i32 {
    840
}
pub fn default_l_nm() -> i32 {
    150
}

fn blk(id: &str, kind: ComponentKind, params: BlockParams) -> Block {
    Block {
        id: id.to_string(),
        kind,
        params,
    }
}

fn wire(from: (&str, &str), to: (&str, &str)) -> Wire {
    Wire {
        from: PortRef {
            block: from.0.into(),
            port: from.1.into(),
        },
        to: PortRef {
            block: to.0.into(),
            port: to.1.into(),
        },
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_logic_timing_hdl(
    req: &LiveRequest,
    backend: &str,
    preset: &str,
    verilog_source: Option<&str>,
    clock_period_ps: u64,
    gate_delay_ps: u64,
    t_hold_ps: u64,
    max_ticks: u64,
) -> LiveResponse {
    if !(20..=2000).contains(&clock_period_ps) {
        return LiveResponse::refused(
            req,
            backend,
            format!("clockPeriodPs={clock_period_ps} outside [20, 2000] ps"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }
    if !(1..=500).contains(&gate_delay_ps) {
        return LiveResponse::refused(
            req,
            backend,
            format!("gateDelayPs={gate_delay_ps} outside [1, 500] ps"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }
    let ticks = max_ticks.clamp(100, 4000);

    let mut synth_summary: Option<SynthSummary> = None;
    let custom_rtl = verilog_source.map(str::trim).filter(|s| !s.is_empty());

    let (module_name, diag): (String, LogicDiagram) = if let Some(rtl_src) = custom_rtl {
        match synthesize_verilog(
            rtl_src,
            VerilogSynthOptions {
                clock_period_ps,
                gate_delay_ps,
                t_setup_ps: 10,
                t_hold_ps,
                tco_ps: 10,
                ..Default::default()
            },
        ) {
            Ok(rtl) => {
                synth_summary = Some(rtl.summary);
                (rtl.module_name, rtl.diagram)
            }
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    err.to_string(),
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    } else {
        let (m, d): (&str, LogicDiagram) = match preset {
            "pipeline_sta" => (
                "ep_sync_pipeline",
                LogicDiagram {
                    radix: Radix::BINARY,
                    blocks: vec![
                        blk(
                            "CLK",
                            ComponentKind::Clock,
                            BlockParams {
                                period: clock_period_ps,
                                duty: 0.5,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "ONE",
                            ComponentKind::Const,
                            BlockParams {
                                value: 1,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "RST",
                            ComponentKind::Const,
                            BlockParams {
                                value: 0,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "FF1",
                            ComponentKind::Tff,
                            BlockParams {
                                tco: 15,
                                init: 0,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "N1",
                            ComponentKind::Not,
                            BlockParams {
                                delay: gate_delay_ps,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "N2",
                            ComponentKind::Not,
                            BlockParams {
                                delay: gate_delay_ps,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "FF2",
                            ComponentKind::DffRst,
                            BlockParams {
                                tco: 10,
                                t_setup: 10,
                                t_hold: t_hold_ps,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "PCLK",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("clk".into()),
                                ..Default::default()
                            },
                        ),
                        blk(
                            "PFF1",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("ff1_q".into()),
                                ..Default::default()
                            },
                        ),
                        blk(
                            "PD",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("ff2_d".into()),
                                ..Default::default()
                            },
                        ),
                        blk(
                            "POUT",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("pipe_out".into()),
                                ..Default::default()
                            },
                        ),
                    ],
                    wires: vec![
                        wire(("CLK", "out"), ("PCLK", "in")),
                        wire(("CLK", "out"), ("FF1", "clk")),
                        wire(("ONE", "out"), ("FF1", "t")),
                        wire(("RST", "out"), ("FF1", "rst")),
                        wire(("FF1", "q"), ("PFF1", "in")),
                        wire(("FF1", "q"), ("N1", "a")),
                        wire(("N1", "y"), ("N2", "a")),
                        wire(("N2", "y"), ("PD", "in")),
                        wire(("N2", "y"), ("FF2", "d")),
                        wire(("CLK", "out"), ("FF2", "clk")),
                        wire(("RST", "out"), ("FF2", "rst")),
                        wire(("ONE", "out"), ("FF2", "en")),
                        wire(("FF2", "q"), ("POUT", "in")),
                    ],
                },
            ),
            "tff_divider" => (
                "ep_tff_div2",
                LogicDiagram {
                    radix: Radix::BINARY,
                    blocks: vec![
                        blk(
                            "CLK",
                            ComponentKind::Clock,
                            BlockParams {
                                period: clock_period_ps,
                                duty: 0.5,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "ONE",
                            ComponentKind::Const,
                            BlockParams {
                                value: 1,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "RST",
                            ComponentKind::Const,
                            BlockParams {
                                value: 0,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "T1",
                            ComponentKind::Tff,
                            BlockParams {
                                tco: 8,
                                init: 0,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "PCLK",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("clk".into()),
                                ..Default::default()
                            },
                        ),
                        blk(
                            "PQ",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("q_div2".into()),
                                ..Default::default()
                            },
                        ),
                    ],
                    wires: vec![
                        wire(("CLK", "out"), ("PCLK", "in")),
                        wire(("CLK", "out"), ("T1", "clk")),
                        wire(("ONE", "out"), ("T1", "t")),
                        wire(("RST", "out"), ("T1", "rst")),
                        wire(("T1", "q"), ("PQ", "in")),
                    ],
                },
            ),
            "q4_mod4_counter" => (
                "ep_q4_mod4_counter",
                LogicDiagram {
                    radix: Radix::Q4,
                    blocks: vec![
                        blk(
                            "CLK",
                            ComponentKind::Clock,
                            BlockParams {
                                period: clock_period_ps,
                                duty: 0.5,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "EN",
                            ComponentKind::Const,
                            BlockParams {
                                value: 3,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "RST",
                            ComponentKind::Const,
                            BlockParams {
                                value: 0,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "CNT",
                            ComponentKind::Counter,
                            BlockParams {
                                tco: 10,
                                init: 0,
                                modulus: 4,
                                ..Default::default()
                            },
                        ),
                        blk(
                            "PCLK",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("clk".into()),
                                ..Default::default()
                            },
                        ),
                        blk(
                            "PQ",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("count_q4".into()),
                                ..Default::default()
                            },
                        ),
                        blk(
                            "PTC",
                            ComponentKind::Probe,
                            BlockParams {
                                name: Some("tc".into()),
                                ..Default::default()
                            },
                        ),
                    ],
                    wires: vec![
                        wire(("CLK", "out"), ("PCLK", "in")),
                        wire(("CLK", "out"), ("CNT", "clk")),
                        wire(("EN", "out"), ("CNT", "en")),
                        wire(("RST", "out"), ("CNT", "rst")),
                        wire(("CNT", "q"), ("PQ", "in")),
                        wire(("CNT", "tc"), ("PTC", "in")),
                    ],
                },
            ),
            "q4_moore_fsm" => {
                let table = vec![
                    FsmTransition {
                        state: 0,
                        input: 1,
                        next_state: 1,
                        output: 0,
                    },
                    FsmTransition {
                        state: 1,
                        input: 1,
                        next_state: 2,
                        output: 3,
                    },
                    FsmTransition {
                        state: 2,
                        input: 1,
                        next_state: 0,
                        output: 0,
                    },
                ];
                (
                    "ep_q4_moore_fsm",
                    LogicDiagram {
                        radix: Radix::Q4,
                        blocks: vec![
                            blk(
                                "CLK",
                                ComponentKind::Clock,
                                BlockParams {
                                    period: clock_period_ps,
                                    duty: 0.5,
                                    ..Default::default()
                                },
                            ),
                            blk(
                                "IN1",
                                ComponentKind::Const,
                                BlockParams {
                                    value: 1,
                                    ..Default::default()
                                },
                            ),
                            blk(
                                "RST",
                                ComponentKind::Const,
                                BlockParams {
                                    value: 0,
                                    ..Default::default()
                                },
                            ),
                            blk(
                                "FSM1",
                                ComponentKind::Fsm,
                                BlockParams {
                                    tco: 10,
                                    init: 0,
                                    fsm_table: table,
                                    ..Default::default()
                                },
                            ),
                            blk(
                                "PCLK",
                                ComponentKind::Probe,
                                BlockParams {
                                    name: Some("clk".into()),
                                    ..Default::default()
                                },
                            ),
                            blk(
                                "PST",
                                ComponentKind::Probe,
                                BlockParams {
                                    name: Some("state".into()),
                                    ..Default::default()
                                },
                            ),
                            blk(
                                "POUT",
                                ComponentKind::Probe,
                                BlockParams {
                                    name: Some("fsm_out".into()),
                                    ..Default::default()
                                },
                            ),
                        ],
                        wires: vec![
                            wire(("CLK", "out"), ("PCLK", "in")),
                            wire(("CLK", "out"), ("FSM1", "clk")),
                            wire(("RST", "out"), ("FSM1", "rst")),
                            wire(("IN1", "out"), ("FSM1", "in")),
                            wire(("FSM1", "state"), ("PST", "in")),
                            wire(("FSM1", "out"), ("POUT", "in")),
                        ],
                    },
                )
            }
            other => {
                return LiveResponse::refused(
                req,
                backend,
                format!("unsupported logicTimingHdl preset '{other}' (expected pipeline_sta|tff_divider|q4_mod4_counter|q4_moore_fsm|custom_verilog)"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
            }
        };
        (m.to_string(), d)
    };

    let run = match run_logic(
        &diag,
        RunOptions {
            max_events: 50_000,
            max_ticks: ticks,
        },
    ) {
        Ok(r) => r,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    };

    let sta = analyze_static_timing(&diag, Some(clock_period_ps));
    let dynamic_timing = check_dynamic_timing(&diag, &run);
    let verilog = match export_verilog(&diag, &module_name) {
        Ok(v) => v,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    };
    let vcd = export_vcd(&diag, &run, &module_name);

    let probes: Vec<serde_json::Value> = run
        .probes
        .iter()
        .map(|(id, rec)| {
            serde_json::json!({
                "id": id,
                "label": rec.label,
                "times": rec.times,
                "values": rec.values,
            })
        })
        .collect();

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-logic/v9-sta-hdl-vcd",
        None,
        serde_json::json!({
            "preset": preset,
            "moduleName": module_name,
            "radix": diag.radix.get(),
            "stats": run.stats,
            "probes": probes,
            "sta": sta,
            "dynamicTiming": dynamic_timing,
            "verilog": verilog,
            "vcd": vcd,
            "synthSummary": synth_summary,
        }),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_silicon_tapeout(
    req: &LiveRequest,
    backend: &str,
    cell_kind: &str,
    w_n_nm: i32,
    w_p_nm: i32,
    l_nm: i32,
    inject_drc_defect: bool,
    inject_lvs_mismatch: bool,
) -> LiveResponse {
    if !(240..=4000).contains(&w_n_nm)
        || !(420..=6000).contains(&w_p_nm)
        || !(150..=1000).contains(&l_nm)
    {
        return LiveResponse::refused(
            req,
            backend,
            format!("SKY130A geometry out of range (wN={w_n_nm}nm, wP={w_p_nm}nm, L={l_nm}nm)"),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let (lib, top_cell, golden) = match cell_kind {
        "sky130_inv1" => {
            let mut lib = LayoutLibrary::new("EP_SKY130A_LIB");
            let mut cell = build_sky130_inv1(w_n_nm, w_p_nm, l_nm);
            if inject_drc_defect {
                cell.add_rect(Sky130Layer::Poly, 10, 10, 90, 300); // 80 nm < 150 nm min width
            }
            lib.add_cell(cell);
            let sch_wn = if inject_lvs_mismatch {
                w_n_nm + 180
            } else {
                w_n_nm
            };
            (lib, "sky130_inv1", schematic_inv1(sch_wn, w_p_nm, l_nm))
        }
        "sky130_nand2" => {
            let mut lib = LayoutLibrary::new("EP_SKY130A_LIB");
            let mut cell = build_sky130_nand2(w_n_nm, w_p_nm, l_nm);
            if inject_drc_defect {
                cell.add_rect(Sky130Layer::Poly, 10, 10, 90, 300);
            }
            lib.add_cell(cell);
            let sch = if inject_lvs_mismatch {
                schematic_nor2(w_n_nm, w_p_nm, l_nm)
            } else {
                schematic_nand2(w_n_nm, w_p_nm, l_nm)
            };
            (lib, "sky130_nand2", sch)
        }
        "sky130_nor2" => {
            let mut lib = LayoutLibrary::new("EP_SKY130A_LIB");
            let mut cell = build_sky130_nor2(w_n_nm, w_p_nm, l_nm);
            if inject_drc_defect {
                cell.add_rect(Sky130Layer::Poly, 10, 10, 90, 300);
            }
            lib.add_cell(cell);
            let sch = if inject_lvs_mismatch {
                schematic_nand2(w_n_nm, w_p_nm, l_nm)
            } else {
                schematic_nor2(w_n_nm, w_p_nm, l_nm)
            };
            (lib, "sky130_nor2", sch)
        }
        "sky130_buf2" => {
            let mut lib = build_sky130_buf2_library();
            if inject_drc_defect {
                if let Some(top) = lib.cells.iter_mut().find(|c| c.name == "sky130_buf2") {
                    top.add_rect(Sky130Layer::Poly, 10, 10, 90, 300);
                }
            }
            let sch_wn = if inject_lvs_mismatch { 600 } else { 420 };
            (lib, "sky130_buf2", schematic_buf2(sch_wn, 840, 150))
        }
        "sky130_and2" => {
            let mut lib = build_sky130_and2_library(w_n_nm, w_p_nm, l_nm);
            if inject_drc_defect {
                if let Some(top) = lib.cells.iter_mut().find(|c| c.name == "sky130_and2") {
                    top.add_rect(Sky130Layer::Poly, 10, 10, 90, 300);
                }
            }
            let sch = if inject_lvs_mismatch {
                schematic_or2(w_n_nm, w_p_nm, l_nm)
            } else {
                schematic_and2(w_n_nm, w_p_nm, l_nm)
            };
            (lib, "sky130_and2", sch)
        }
        "sky130_or2" => {
            let mut lib = build_sky130_or2_library(w_n_nm, w_p_nm, l_nm);
            if inject_drc_defect {
                if let Some(top) = lib.cells.iter_mut().find(|c| c.name == "sky130_or2") {
                    top.add_rect(Sky130Layer::Poly, 10, 10, 90, 300);
                }
            }
            let sch = if inject_lvs_mismatch {
                schematic_and2(w_n_nm, w_p_nm, l_nm)
            } else {
                schematic_or2(w_n_nm, w_p_nm, l_nm)
            };
            (lib, "sky130_or2", sch)
        }
        "sky130_inv3_chain" => {
            let mut lib = build_sky130_inv3_chain_library(w_n_nm, w_p_nm, l_nm);
            if inject_drc_defect {
                if let Some(top) = lib.cells.iter_mut().find(|c| c.name == "sky130_inv3_chain") {
                    top.add_rect(Sky130Layer::Poly, 10, 10, 90, 300);
                }
            }
            let sch_wn = if inject_lvs_mismatch {
                w_n_nm + 180
            } else {
                w_n_nm
            };
            (
                lib,
                "sky130_inv3_chain",
                schematic_inv3_chain(sch_wn, w_p_nm, l_nm),
            )
        }
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!("unsupported siliconTapeout cell '{other}' (expected sky130_inv1|sky130_nand2|sky130_nor2|sky130_buf2|sky130_and2|sky130_or2|sky130_inv3_chain)"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let flat = match lib.flatten(top_cell) {
        Ok(f) => f,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                err,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let bundle = match build_fabrication_bundle(&lib, top_cell, &golden) {
        Ok(b) => b,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                err,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;

    let rects: Vec<serde_json::Value> = flat
        .rects
        .iter()
        .map(|lr| {
            min_x = min_x.min(lr.rect.x0);
            min_y = min_y.min(lr.rect.y0);
            max_x = max_x.max(lr.rect.x1);
            max_y = max_y.max(lr.rect.y1);
            let (gl, dt) = lr.layer.gds_pair();
            serde_json::json!({
                "layer": format!("{:?}", lr.layer),
                "gdsLayer": gl,
                "gdsDatatype": dt,
                "x0": lr.rect.x0,
                "y0": lr.rect.y0,
                "x1": lr.rect.x1,
                "y1": lr.rect.y1,
            })
        })
        .collect();

    let labels: Vec<serde_json::Value> = flat
        .labels
        .iter()
        .map(|lb| {
            serde_json::json!({
                "layer": format!("{:?}", lb.layer),
                "xNm": lb.x_nm,
                "yNm": lb.y_nm,
                "text": lb.text,
            })
        })
        .collect();

    if min_x == i32::MAX {
        min_x = 0;
        min_y = 0;
        max_x = 1000;
        max_y = 1000;
    }

    type LayerStatAcc = (i16, i16, usize, i64, Option<i32>, Option<i32>);
    let mut layer_acc: std::collections::BTreeMap<String, LayerStatAcc> =
        std::collections::BTreeMap::new();
    for lr in &flat.rects {
        let name = format!("{:?}", lr.layer);
        let (gl, dt) = lr.layer.gds_pair();
        let entry = layer_acc.entry(name).or_insert((
            gl,
            dt,
            0,
            0,
            lr.layer.min_width_nm(),
            lr.layer.min_spacing_nm(),
        ));
        entry.2 += 1;
        entry.3 += lr.rect.area_nm2();
    }
    let layer_stats: Vec<serde_json::Value> = layer_acc
        .into_iter()
        .map(|(layer, (gl, dt, count, area_nm2, min_w, min_sp))| {
            serde_json::json!({
                "layer": layer,
                "gdsLayer": gl,
                "gdsDatatype": dt,
                "rectCount": count,
                "totalAreaUm2": (area_nm2 as f64) / 1_000_000.0,
                "minWidthNm": min_w,
                "minSpacingNm": min_sp,
            })
        })
        .collect();

    let cell_hierarchy: Vec<serde_json::Value> = lib
        .cells
        .iter()
        .map(|c| {
            let children: Vec<String> = c.refs.iter().map(|r| r.cell_name.clone()).collect();
            serde_json::json!({
                "name": c.name,
                "rectCount": c.rects.len(),
                "instanceCount": c.refs.len(),
                "children": children,
            })
        })
        .collect();

    let gds_round_trip_verified = read_gdsii(&bundle.gdsii_bytes)
        .map(|parsed| parsed.cells.len() == lib.cells.len())
        .unwrap_or(false);

    let mut drc_overlays: Vec<serde_json::Value> = Vec::new();
    for v in &bundle.drc.violations {
        if let Some(pos) = v.detail.find('#') {
            let digits: String = v.detail[pos + 1..]
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect();
            if let Ok(idx) = digits.parse::<usize>() {
                if let Some(lr) = flat.rects.get(idx) {
                    drc_overlays.push(serde_json::json!({
                        "rule": v.rule,
                        "layer": format!("{:?}", v.layer),
                        "x0": lr.rect.x0,
                        "y0": lr.rect.y0,
                        "x1": lr.rect.x1,
                        "y1": lr.rect.y1,
                        "detail": v.detail,
                    }));
                }
            }
        }
    }

    let gds_b64 = encode_base64(&bundle.gdsii_bytes);

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-chip/sky130a-gdsii-v10-multicell",
        None,
        serde_json::json!({
            "topCell": bundle.top_cell,
            "signoffPass": bundle.signoff_pass,
            "drc": bundle.drc,
            "lvs": bundle.lvs,
            "rcx": bundle.rcx,
            "spiceNetlist": bundle.spice_netlist,
            "spiceSha256": bundle.spice_sha256,
            "gdsiiSha256": bundle.gdsii_sha256,
            "gdsiiByteLen": bundle.gdsii_bytes.len(),
            "gdsiiBase64": gds_b64,
            "gdsRoundTripVerified": gds_round_trip_verified,
            "cellHierarchy": cell_hierarchy,
            "layerStats": layer_stats,
            "drcOverlays": drc_overlays,
            "bboxNm": {
                "minX": min_x,
                "minY": min_y,
                "maxX": max_x,
                "maxY": max_y,
            },
            "rects": rects,
            "labels": labels,
        }),
    )
}

pub fn default_rtl_clock_period_ps() -> u64 {
    500
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_rtl_to_gds(
    req: &LiveRequest,
    backend: &str,
    verilog_source: &str,
    clock_period_ps: u64,
    target_rows: usize,
    w_n_nm: i32,
    w_p_nm: i32,
    l_nm: i32,
    inject_drc_defect: bool,
) -> LiveResponse {
    match crate::rtl_to_gds::compile_rtl_to_gds(
        verilog_source,
        clock_period_ps,
        target_rows,
        w_n_nm,
        w_p_nm,
        l_nm,
        inject_drc_defect,
    ) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-kernel/sky130a-rtl-to-gds-v11",
            None,
            serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
        ),
        Err(err) => {
            LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}
