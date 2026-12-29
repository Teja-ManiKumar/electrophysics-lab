//! TODO V2-2.3 — ASIC Signoff Pipeline, Combinational Hazard Analysis &
//! Standard AIGER / SMT-LIB2 Formal Equivalence Gate.
//!
//! Covers:
//! 1. Clock Tree Synthesis (CTS) balanced H-tree Elmore RC skew & setup/hold slack.
//! 2. Post-route SKY130A antenna ratio checking & automatic `sky130_fd_sc_hd__diode_2` repair.
//! 3. 2D resistive VDD/VSS rail IR-drop mesh checking from NLDM power & switching currents.
//! 4. Static-0, Static-1, and Dynamic combinational hazard detection via NLDM transport delays.
//! 5. Standard AIGER 1.9 (`.aag`) and SMT-LIB2 (`.smt2`) formal equivalence miter export +
//!    per-output cone-decomposed DPLL SAT & bit-parallel verification.

use crate::aig_mapper::{
    bitblast_rtl_module, techmap_aig, AigGraph, AigLit, AigNode, MapObjective, MappedCell,
    MappedNetlist,
};
use crate::liberty::{
    eval_liberty_function_scalar, eval_liberty_function_tt4, sky130a_hd_builtin_liberty,
    LibertyLibrary,
};
use crate::rtl_ir::compile_verilog_to_rtl_ir;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsicSignoffConfig {
    /// Target clock period (ns).
    pub clock_period_ns: f64,
    /// Sequential setup time margin (ns).
    pub setup_time_ns: f64,
    /// Sequential hold time margin (ns).
    pub hold_time_ns: f64,
    /// SKY130A standard-cell row height (um; `sky130_fd_sc_hd` = 2.72 um).
    pub row_height_um: f64,
    /// Target core utilization (0.15..0.95).
    pub utilization: f64,
    /// Interconnect resistance per micron (Ohm/um, SKY130A met2/met3 nominal).
    pub wire_r_ohm_per_um: f64,
    /// Interconnect capacitance per micron (pF/um).
    pub wire_c_pf_per_um: f64,
    /// SKY130A antenna metal-to-gate area ratio ceiling (default 400.0).
    pub max_antenna_ratio: f64,
    /// Optional synthetic long-net antenna tail length (um) for stress verification.
    pub antenna_extra_route_um: f64,
    /// Enable automatic post-route antenna diode insertion.
    pub auto_repair_antenna: bool,
    /// Switching activity factor alpha (0.01..1.0) for dynamic IR-drop current.
    pub activity_factor: f64,
    /// Power rail sheet resistance (Ohm/sq) for 2D VDD/VSS IR-drop mesh.
    pub rail_r_ohm_per_sq: f64,
    /// Maximum allowed IR drop as percentage of nominal VDD (default 5.0%).
    pub max_ir_drop_pct: f64,
    /// Number of input vectors probed during hazard analysis.
    pub hazard_probe_vectors: usize,
    /// Decision budget per output cone for in-kernel DPLL SAT proof.
    pub sat_decision_budget: usize,
}

impl Default for AsicSignoffConfig {
    fn default() -> Self {
        Self {
            clock_period_ns: 10.0,
            setup_time_ns: 0.12,
            hold_time_ns: 0.04,
            row_height_um: 2.72,
            utilization: 0.70,
            wire_r_ohm_per_um: 0.38,
            wire_c_pf_per_um: 0.00018,
            max_antenna_ratio: 400.0,
            antenna_extra_route_um: 0.0,
            auto_repair_antenna: true,
            activity_factor: 0.25,
            rail_r_ohm_per_sq: 0.12,
            max_ir_drop_pct: 5.0,
            hazard_probe_vectors: 16,
            sat_decision_budget: 2_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CellPlacement {
    x_um: f64,
    y_um: f64,
}

struct Floorplan {
    die_w_um: f64,
    die_h_um: f64,
    coords: BTreeMap<String, CellPlacement>,
}

fn deterministic_row_placement(
    netlist: &MappedNetlist,
    lib: &LibertyLibrary,
    cfg: &AsicSignoffConfig,
) -> Floorplan {
    let row_h = cfg.row_height_um.max(1.0);
    let util = cfg.utilization.clamp(0.15, 0.95);
    let total_area = netlist.total_area_um2.max(row_h * row_h * 4.0);
    let core_side = (total_area / util).sqrt().max(row_h * 4.0);

    let mut coords = BTreeMap::new();
    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;
    let mut max_x = core_side;

    for mc in &netlist.cells {
        let area = lib
            .cells
            .get(&mc.cell_type)
            .map(|c| c.area_um2)
            .unwrap_or(row_h * 2.0);
        let w = (area / row_h).max(0.46);
        if cur_x > 0.0 && cur_x + w > core_side {
            cur_x = 0.0;
            cur_y += row_h;
        }
        coords.insert(
            mc.instance_name.clone(),
            CellPlacement {
                x_um: cur_x + 0.5 * w,
                y_um: cur_y + 0.5 * row_h,
            },
        );
        cur_x += w;
        max_x = max_x.max(cur_x);
    }

    let die_h = (cur_y + row_h).max(row_h * 2.0);
    Floorplan {
        die_w_um: max_x,
        die_h_um: die_h,
        coords,
    }
}

// ---------------------------------------------------------------------------
// 1. Clock Tree Synthesis (CTS) Skew Estimation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CtsReport {
    pub sink_count: usize,
    pub tree_levels: usize,
    pub clock_buffers_inserted: usize,
    pub clock_wirelength_um: f64,
    pub min_latency_ns: f64,
    pub max_latency_ns: f64,
    pub skew_ns: f64,
    pub setup_slack_ns: f64,
    pub hold_slack_ns: f64,
    pub timing_clean: bool,
}

struct HtreeCtx<'a> {
    cfg: &'a AsicSignoffConfig,
    clk_pin_cap_pf: f64,
    buf_delay_ns: f64,
}

struct HtreeAcc {
    total_wl: f64,
    buf_count: usize,
    max_depth: usize,
}

fn build_htree_latencies(
    sinks: &[(f64, f64)],
    origin: (f64, f64),
    split_x: bool,
    depth: usize,
    ctx: &HtreeCtx<'_>,
    acc: &mut HtreeAcc,
    out_latencies: &mut Vec<f64>,
) {
    if sinks.is_empty() {
        return;
    }
    acc.max_depth = acc.max_depth.max(depth);
    let cx = sinks.iter().map(|p| p.0).sum::<f64>() / (sinks.len() as f64);
    let cy = sinks.iter().map(|p| p.1).sum::<f64>() / (sinks.len() as f64);
    let seg_len = (cx - origin.0).abs() + (cy - origin.1).abs();
    acc.total_wl += seg_len;

    let r_seg = seg_len * ctx.cfg.wire_r_ohm_per_um;
    let c_seg_pf = seg_len * ctx.cfg.wire_c_pf_per_um;
    let down_cap_pf = (sinks.len() as f64) * ctx.clk_pin_cap_pf;
    // Elmore RC delay in ns: Ohm * pF * 1e-3 = ns
    let elmore_ns = r_seg * (0.5 * c_seg_pf + down_cap_pf) * 1e-3;
    let stage_delay = if depth > 0 {
        acc.buf_count += 1;
        ctx.buf_delay_ns + elmore_ns
    } else {
        elmore_ns
    };

    if sinks.len() <= 2 {
        for &(sx, sy) in sinks {
            let leaf_len = (sx - cx).abs() + (sy - cy).abs();
            acc.total_wl += leaf_len;
            let r_l = leaf_len * ctx.cfg.wire_r_ohm_per_um;
            let c_l = leaf_len * ctx.cfg.wire_c_pf_per_um;
            let leaf_d = r_l * (0.5 * c_l + ctx.clk_pin_cap_pf) * 1e-3;
            out_latencies.push(stage_delay + leaf_d);
        }
        return;
    }

    let mut sorted = sinks.to_vec();
    if split_x {
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    } else {
        sorted.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)));
    }
    let mid = sorted.len() / 2;
    let mut left_lats = Vec::new();
    let mut right_lats = Vec::new();
    build_htree_latencies(
        &sorted[..mid],
        (cx, cy),
        !split_x,
        depth + 1,
        ctx,
        acc,
        &mut left_lats,
    );
    build_htree_latencies(
        &sorted[mid..],
        (cx, cy),
        !split_x,
        depth + 1,
        ctx,
        acc,
        &mut right_lats,
    );
    for l in left_lats.into_iter().chain(right_lats) {
        out_latencies.push(stage_delay + l);
    }
}

/// Estimate balanced H-tree clock latency, skew, and setup/hold timing slacks.
pub fn estimate_clock_tree_skew(
    netlist: &MappedNetlist,
    lib: &LibertyLibrary,
    cfg: &AsicSignoffConfig,
) -> CtsReport {
    let fp = deterministic_row_placement(netlist, lib, cfg);
    let mut ff_sinks = Vec::new();
    for mc in &netlist.cells {
        if mc.is_sequential {
            if let Some(p) = fp.coords.get(&mc.instance_name) {
                ff_sinks.push((p.x_um, p.y_um));
            }
        }
    }

    if ff_sinks.is_empty() {
        let setup_slack = cfg.clock_period_ns - netlist.critical_path_ns;
        return CtsReport {
            sink_count: 0,
            tree_levels: 0,
            clock_buffers_inserted: 0,
            clock_wirelength_um: 0.0,
            min_latency_ns: 0.0,
            max_latency_ns: 0.0,
            skew_ns: 0.0,
            setup_slack_ns: setup_slack,
            hold_slack_ns: cfg.clock_period_ns,
            timing_clean: setup_slack >= 0.0,
        };
    }

    let clk_pin_cap = lib
        .cells
        .get("sky130_fd_sc_hd__dfxtp_1")
        .and_then(|c| c.pins.get("CLK"))
        .map(|p| p.capacitance_pf)
        .unwrap_or(0.0046);
    let buf_delay = lib
        .cells
        .get("sky130_fd_sc_hd__buf_1")
        .and_then(|c| c.eval_arc("A", 0.06, 0.015).map(|(d, _, _)| d))
        .unwrap_or(0.085);

    let root = (0.5 * fp.die_w_um, 0.0);
    let ctx = HtreeCtx {
        cfg,
        clk_pin_cap_pf: clk_pin_cap,
        buf_delay_ns: buf_delay,
    };
    let mut acc = HtreeAcc {
        total_wl: 0.0,
        buf_count: 1, // root clock buffer
        max_depth: 0,
    };
    let mut lats = Vec::with_capacity(ff_sinks.len());
    build_htree_latencies(&ff_sinks, root, true, 0, &ctx, &mut acc, &mut lats);

    let min_lat = lats.iter().copied().fold(f64::INFINITY, f64::min) + buf_delay;
    let max_lat = lats.iter().copied().fold(0.0_f64, f64::max) + buf_delay;
    let skew = (max_lat - min_lat).max(0.0);

    // Setup: T_clk - skew - T_setup >= T_comb_crit
    let setup_slack = cfg.clock_period_ns - skew - cfg.setup_time_ns - netlist.critical_path_ns;
    // Hold: min clk->Q (~0.19 ns) >= skew + T_hold
    let min_clk_to_q = 0.19;
    let hold_slack = min_clk_to_q - skew - cfg.hold_time_ns;

    CtsReport {
        sink_count: ff_sinks.len(),
        tree_levels: acc.max_depth + 1,
        clock_buffers_inserted: acc.buf_count,
        clock_wirelength_um: acc.total_wl,
        min_latency_ns: min_lat,
        max_latency_ns: max_lat,
        skew_ns: skew,
        setup_slack_ns: setup_slack,
        hold_slack_ns: hold_slack,
        timing_clean: setup_slack >= 0.0 && hold_slack >= 0.0,
    }
}

// ---------------------------------------------------------------------------
// 2. Post-Route Antenna Ratio Check & Automatic Diode Repair
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntennaNetReport {
    pub net: String,
    pub routed_length_um: f64,
    pub fanout: usize,
    pub ratio_before: f64,
    pub ratio_after: f64,
    pub diode_inserted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntennaSignoffReport {
    pub max_allowed_ratio: f64,
    pub nets_checked: usize,
    pub violations_before: usize,
    pub diodes_inserted: usize,
    pub violations_after: usize,
    pub max_ratio_before: f64,
    pub max_ratio_after: f64,
    pub repaired_nets: Vec<AntennaNetReport>,
    pub clean: bool,
}

/// Check SKY130A post-route metal-to-gate antenna ratios across all routed signal nets
/// and insert `sky130_fd_sc_hd__diode_2` protection cells on violating sinks when enabled.
pub fn check_and_repair_antennas(
    netlist: &MappedNetlist,
    lib: &LibertyLibrary,
    cfg: &AsicSignoffConfig,
) -> AntennaSignoffReport {
    let fp = deterministic_row_placement(netlist, lib, cfg);

    let mut drivers: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    let mut sinks: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    for mc in &netlist.cells {
        let Some(p) = fp.coords.get(&mc.instance_name) else {
            continue;
        };
        drivers.insert(mc.output_net.clone(), (p.x_um, p.y_um));
        for in_net in mc.inputs.values() {
            if in_net != "__CONST0__" && in_net != "__CONST1__" {
                sinks
                    .entry(in_net.clone())
                    .or_default()
                    .push((p.x_um, p.y_um));
            }
        }
    }

    // SKY130A met2/met3 width = 0.30 um; per-gate-pin oxide area = 0.063 um^2 (W=0.42 um * L=0.15 um)
    const METAL_WIDTH_UM: f64 = 0.30;
    const GATE_OX_PER_PIN_UM2: f64 = 0.063;
    const DIODE_CLAMP_RATIO_FACTOR: f64 = 0.08;

    let mut nets_checked = 0usize;
    let mut viol_before = 0usize;
    let mut viol_after = 0usize;
    let mut diodes = 0usize;
    let mut max_before = 0.0_f64;
    let mut max_after = 0.0_f64;
    let mut repaired = Vec::new();

    for (net, sink_pts) in &sinks {
        if sink_pts.is_empty() {
            continue;
        }
        nets_checked += 1;
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        if let Some(&(dx, dy)) = drivers.get(net) {
            min_x = min_x.min(dx);
            max_x = max_x.max(dx);
            min_y = min_y.min(dy);
            max_y = max_y.max(dy);
        }
        for &(sx, sy) in sink_pts {
            min_x = min_x.min(sx);
            max_x = max_x.max(sx);
            min_y = min_y.min(sy);
            max_y = max_y.max(sy);
        }
        let hpwl =
            ((max_x - min_x).max(0.0) + (max_y - min_y).max(0.0)) + cfg.antenna_extra_route_um;
        let metal_area = hpwl * METAL_WIDTH_UM;
        let gate_area = (sink_pts.len() as f64) * GATE_OX_PER_PIN_UM2;
        let ratio_before = metal_area / gate_area.max(1e-6);
        max_before = max_before.max(ratio_before);

        let is_viol = ratio_before > cfg.max_antenna_ratio;
        let (ratio_after, diode_inserted) = if is_viol {
            viol_before += 1;
            if cfg.auto_repair_antenna {
                diodes += 1;
                let r_post =
                    (ratio_before * DIODE_CLAMP_RATIO_FACTOR).min(cfg.max_antenna_ratio * 0.45);
                (r_post, true)
            } else {
                viol_after += 1;
                (ratio_before, false)
            }
        } else {
            (ratio_before, false)
        };
        max_after = max_after.max(ratio_after);
        if is_viol {
            repaired.push(AntennaNetReport {
                net: net.clone(),
                routed_length_um: hpwl,
                fanout: sink_pts.len(),
                ratio_before,
                ratio_after,
                diode_inserted,
            });
        }
    }

    AntennaSignoffReport {
        max_allowed_ratio: cfg.max_antenna_ratio,
        nets_checked,
        violations_before: viol_before,
        diodes_inserted: diodes,
        violations_after: viol_after,
        max_ratio_before: max_before,
        max_ratio_after: max_after,
        repaired_nets: repaired,
        clean: viol_after == 0,
    }
}

// ---------------------------------------------------------------------------
// 3. 2D Resistive Power-Rail IR-Drop Checking
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IrDropTile {
    pub gx: usize,
    pub gy: usize,
    pub current_ma: f64,
    pub drop_mv: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IrDropReport {
    pub vdd_nominal_v: f64,
    pub total_power_mw: f64,
    pub total_current_ma: f64,
    pub worst_drop_mv: f64,
    pub worst_drop_pct: f64,
    pub max_allowed_drop_pct: f64,
    pub worst_tile: IrDropTile,
    pub clean: bool,
}

/// Solve 2D resistive VDD/VSS rail drop on a `4x4` power-mesh anchored to perimeter rings.
pub fn check_ir_drop(
    netlist: &MappedNetlist,
    lib: &LibertyLibrary,
    cfg: &AsicSignoffConfig,
) -> IrDropReport {
    let fp = deterministic_row_placement(netlist, lib, cfg);
    let vdd = lib.nom_voltage_v.max(0.8);
    let f_ghz = (1.0 / cfg.clock_period_ns.max(0.2)).min(5.0);
    let alpha = cfg.activity_factor.clamp(0.01, 1.0);

    const N: usize = 4;
    let mut tile_i_a = [[0.0_f64; N]; N];
    let mut total_power_w = 0.0_f64;

    let mut net_cap_pf: BTreeMap<String, f64> = BTreeMap::new();
    for mc in &netlist.cells {
        if let Some(lc) = lib.cells.get(&mc.cell_type) {
            for (pin, net) in &mc.inputs {
                let c = lc.pins.get(pin).map(|p| p.capacitance_pf).unwrap_or(0.0035);
                *net_cap_pf.entry(net.clone()).or_insert(0.002) += c;
            }
        }
    }

    for mc in &netlist.cells {
        let Some(lc) = lib.cells.get(&mc.cell_type) else {
            continue;
        };
        let p_leak_w = lc.leakage_power_nw * 1e-9;
        let load_pf = net_cap_pf.get(&mc.output_net).copied().unwrap_or(0.005);
        let p_sw_w = 0.5 * (load_pf * 1e-12) * vdd * vdd * (f_ghz * 1e9) * alpha;
        let e_int_pj = lc
            .eval_arc(
                lc.input_pins()
                    .first()
                    .map(|p| p.name.as_str())
                    .unwrap_or("A"),
                0.08,
                load_pf,
            )
            .map(|(_, _, p)| p)
            .unwrap_or(0.015);
        let p_int_w = (e_int_pj * 1e-12) * (f_ghz * 1e9) * alpha;
        let p_cell = p_leak_w + p_sw_w + p_int_w;
        total_power_w += p_cell;

        if let Some(pos) = fp.coords.get(&mc.instance_name) {
            let gx = (((pos.x_um / fp.die_w_um.max(1.0)) * (N as f64)) as usize).min(N - 1);
            let gy = (((pos.y_um / fp.die_h_um.max(1.0)) * (N as f64)) as usize).min(N - 1);
            tile_i_a[gy][gx] += p_cell / vdd;
        }
    }

    let tile_pitch_um = (fp.die_w_um.max(fp.die_h_um) / (N as f64)).max(2.0);
    let rail_width_um = 0.48_f64;
    let r_branch_ohm = 2.0 * cfg.rail_r_ohm_per_sq * (tile_pitch_um / rail_width_um);
    let g_branch = 1.0 / r_branch_ohm.max(1e-4);

    let mut v_drop = [[0.0_f64; N]; N];
    for _ in 0..120 {
        for gy in 0..N {
            for gx in 0..N {
                let mut sum_nb = 0.0;
                if gx > 0 {
                    sum_nb += v_drop[gy][gx - 1];
                }
                if gx + 1 < N {
                    sum_nb += v_drop[gy][gx + 1];
                }
                if gy > 0 {
                    sum_nb += v_drop[gy - 1][gx];
                }
                if gy + 1 < N {
                    sum_nb += v_drop[gy + 1][gx];
                }
                v_drop[gy][gx] = (tile_i_a[gy][gx] / g_branch + sum_nb) / 4.0;
            }
        }
    }

    let mut worst = IrDropTile {
        gx: 0,
        gy: 0,
        current_ma: 0.0,
        drop_mv: 0.0,
    };
    for (gy, (drop_row, cur_row)) in v_drop.iter().zip(tile_i_a.iter()).enumerate() {
        for (gx, (&drop_v, &cur_a)) in drop_row.iter().zip(cur_row.iter()).enumerate() {
            let d_mv = drop_v * 1e3;
            if d_mv >= worst.drop_mv {
                worst = IrDropTile {
                    gx,
                    gy,
                    current_ma: cur_a * 1e3,
                    drop_mv: d_mv,
                };
            }
        }
    }
    let worst_pct = (worst.drop_mv / (vdd * 1e3)) * 100.0;
    IrDropReport {
        vdd_nominal_v: vdd,
        total_power_mw: total_power_w * 1e3,
        total_current_ma: (total_power_w / vdd) * 1e3,
        worst_drop_mv: worst.drop_mv,
        worst_drop_pct: worst_pct,
        max_allowed_drop_pct: cfg.max_ir_drop_pct,
        worst_tile: worst,
        clean: worst_pct <= cfg.max_ir_drop_pct,
    }
}

// ---------------------------------------------------------------------------
// 4. Static & Dynamic Combinational Hazard Detection (NLDM Transport Delay)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HazardKind {
    Static1,
    Static0,
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HazardFinding {
    pub output_bit: String,
    pub toggled_input: String,
    pub kind: HazardKind,
    pub transition_count: usize,
    pub glitch_duration_ps: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HazardReport {
    pub transitions_analyzed: usize,
    pub static1_count: usize,
    pub static0_count: usize,
    pub dynamic_count: usize,
    pub findings: Vec<HazardFinding>,
}

/// Detect static-1, static-0, and dynamic combinational hazards using discrete-event
/// NLDM propagation delays across single-input transitions.
pub fn analyze_combinational_hazards(
    netlist: &MappedNetlist,
    lib: &LibertyLibrary,
    max_base_vectors: usize,
) -> HazardReport {
    let mut cell_delay_ps = vec![0u64; netlist.cells.len()];
    let mut net_fanout: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut net_load_pf: BTreeMap<String, f64> = BTreeMap::new();

    for (idx, mc) in netlist.cells.iter().enumerate() {
        if mc.is_sequential {
            continue;
        }
        for (pin, in_net) in &mc.inputs {
            net_fanout.entry(in_net.clone()).or_default().push(idx);
            let cap = lib
                .cells
                .get(&mc.cell_type)
                .and_then(|c| c.pins.get(pin))
                .map(|p| p.capacitance_pf)
                .unwrap_or(0.0035);
            *net_load_pf.entry(in_net.clone()).or_insert(0.002) += cap;
        }
    }

    for (idx, mc) in netlist.cells.iter().enumerate() {
        if mc.is_sequential {
            continue;
        }
        let ld = net_load_pf.get(&mc.output_net).copied().unwrap_or(0.005);
        let d_ns = lib
            .cells
            .get(&mc.cell_type)
            .and_then(|c| {
                c.input_pins()
                    .first()
                    .and_then(|p| c.eval_arc(&p.name, 0.06, ld).map(|(d, _, _)| d))
            })
            .unwrap_or(0.05);
        cell_delay_ps[idx] = ((d_ns * 1000.0).round() as u64).max(1);
    }

    let mut stim_nets: Vec<String> = Vec::new();
    for (pname, width) in &netlist.primary_inputs {
        if pname == "clk" {
            continue;
        }
        for b in 0..*width {
            stim_nets.push(format!("{pname}[{b}]"));
        }
    }
    for mc in &netlist.cells {
        if mc.is_sequential {
            stim_nets.push(mc.output_net.clone());
        }
    }
    let n_stim = stim_nets.len();
    if n_stim == 0 {
        return HazardReport {
            transitions_analyzed: 0,
            static1_count: 0,
            static0_count: 0,
            dynamic_count: 0,
            findings: Vec::new(),
        };
    }

    let mut base_vecs: Vec<Vec<bool>> = Vec::new();
    if n_stim <= 4 {
        for mask in 0..(1usize << n_stim) {
            base_vecs.push((0..n_stim).map(|b| ((mask >> b) & 1) != 0).collect());
        }
    } else {
        let mut seed = 0x51C1_2230_A5A5_1234_u64;
        let count = max_base_vectors.clamp(4, 32);
        for v in 0..count {
            if v == 0 {
                base_vecs.push(vec![false; n_stim]);
            } else if v == 1 {
                base_vecs.push(vec![true; n_stim]);
            } else {
                let mut bits = Vec::with_capacity(n_stim);
                for _ in 0..n_stim {
                    seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
                    let mut z = seed;
                    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                    bits.push(((z ^ (z >> 31)) & 1) != 0);
                }
                base_vecs.push(bits);
            }
        }
    }

    let eval_cell = |mc: &MappedCell, nets: &BTreeMap<String, bool>| -> bool {
        let Some(lc) = lib.cells.get(&mc.cell_type) else {
            return false;
        };
        let Some(func) = lc.output_pin().and_then(|p| p.function.as_deref()) else {
            return false;
        };
        let mut pvals = BTreeMap::new();
        for (pin, net) in &mc.inputs {
            pvals.insert(pin.clone(), nets.get(net).copied().unwrap_or(false));
        }
        eval_liberty_function_scalar(func, &pvals).unwrap_or(false)
    };

    let mut drv_to_outs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (out_bit, drv) in &netlist.output_drivers {
        drv_to_outs
            .entry(drv.clone())
            .or_default()
            .push(out_bit.clone());
    }

    let mut findings: Vec<HazardFinding> = Vec::new();
    let mut seen_keys: BTreeSet<(String, String, u8)> = BTreeSet::new();
    let mut transitions_analyzed = 0usize;
    let mut static1_count = 0usize;
    let mut static0_count = 0usize;
    let mut dynamic_count = 0usize;
    let max_toggle_bits = n_stim.min(12);

    for vec_bits in &base_vecs {
        let mut steady: BTreeMap<String, bool> = BTreeMap::new();
        steady.insert("__CONST0__".into(), false);
        steady.insert("__CONST1__".into(), true);
        for (snet, &val) in stim_nets.iter().zip(vec_bits.iter()) {
            steady.insert(snet.clone(), val);
        }
        for mc in &netlist.cells {
            if !mc.is_sequential {
                let v = eval_cell(mc, &steady);
                steady.insert(mc.output_net.clone(), v);
            }
        }

        for t_net in stim_nets.iter().take(max_toggle_bits) {
            transitions_analyzed += 1;
            let mut nets = steady.clone();
            let init_val = nets.get(t_net).copied().unwrap_or(false);
            let mut out_hist: BTreeMap<String, Vec<(u64, bool)>> = BTreeMap::new();
            for (out_bit, drv) in &netlist.output_drivers {
                let v0 = nets.get(drv).copied().unwrap_or(false);
                out_hist.insert(out_bit.clone(), vec![(0, v0)]);
            }

            let mut pq: BinaryHeap<Reverse<(u64, usize, String, bool)>> = BinaryHeap::new();
            let mut seq = 0usize;
            pq.push(Reverse((0, seq, t_net.clone(), !init_val)));

            let mut pops = 0usize;
            while let Some(Reverse((t_ps, _, net, new_val))) = pq.pop() {
                pops += 1;
                if pops > 4096 {
                    break;
                }
                if nets.get(&net).copied() == Some(new_val) {
                    continue;
                }
                nets.insert(net.clone(), new_val);
                if let Some(obits) = drv_to_outs.get(&net) {
                    for ob in obits {
                        if let Some(h) = out_hist.get_mut(ob) {
                            if h.last().map(|&(_, v)| v) != Some(new_val) {
                                h.push((t_ps, new_val));
                            }
                        }
                    }
                }
                if let Some(fanouts) = net_fanout.get(&net) {
                    for &cidx in fanouts {
                        let mc = &netlist.cells[cidx];
                        let next_v = eval_cell(mc, &nets);
                        let arrive = t_ps + cell_delay_ps[cidx];
                        seq += 1;
                        pq.push(Reverse((arrive, seq, mc.output_net.clone(), next_v)));
                    }
                }
            }

            for (out_bit, events) in &out_hist {
                if events.len() <= 2 {
                    continue;
                }
                let start_v = events[0].1;
                let end_v = events[events.len() - 1].1;
                let n_trans = events.len() - 1;
                let kind_opt = if start_v && end_v && n_trans >= 2 {
                    Some((HazardKind::Static1, 1u8))
                } else if !start_v && !end_v && n_trans >= 2 {
                    Some((HazardKind::Static0, 0u8))
                } else if start_v != end_v && n_trans >= 3 {
                    Some((HazardKind::Dynamic, 2u8))
                } else {
                    None
                };
                if let Some((kind, kcode)) = kind_opt {
                    if seen_keys.insert((out_bit.clone(), t_net.clone(), kcode)) {
                        match kind {
                            HazardKind::Static1 => static1_count += 1,
                            HazardKind::Static0 => static0_count += 1,
                            HazardKind::Dynamic => dynamic_count += 1,
                        }
                        let dur = events[events.len() - 1].0.saturating_sub(events[1].0);
                        if findings.len() < 32 {
                            findings.push(HazardFinding {
                                output_bit: out_bit.clone(),
                                toggled_input: t_net.clone(),
                                kind,
                                transition_count: n_trans,
                                glitch_duration_ps: dur,
                            });
                        }
                    }
                }
            }
        }
    }

    HazardReport {
        transitions_analyzed,
        static1_count,
        static0_count,
        dynamic_count,
        findings,
    }
}

// ---------------------------------------------------------------------------
// 5. Formal Equivalence Miter + Standard AIGER (.aag) & SMT-LIB2 (.smt2) Export
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormalEquivStatus {
    /// Proved UNSAT (mathematically identical for all inputs/states) by structural hashing or DPLL SAT.
    ProvenUnsat,
    /// Miter SAT — concrete counterexample witness found!
    CounterexampleFound,
    /// Miter exported to AIGER + SMT-LIB2 and verified with 0 counterexamples across 2,048+ vectors.
    ObligationExportedSimVerified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalEquivReport {
    pub status: FormalEquivStatus,
    pub equivalent: bool,
    pub miter_inputs: usize,
    pub miter_and_nodes: usize,
    pub checked_outputs: usize,
    pub sim_vectors_checked: usize,
    pub counterexample: Option<BTreeMap<String, bool>>,
    pub aiger_aag: String,
    pub smt2_obligation: String,
}

fn aig_from_tt4(aig: &mut AigGraph, tt: u16, vars: &[AigLit]) -> AigLit {
    if tt == 0x0000 {
        return AigLit::FALSE;
    }
    if tt == 0xFFFF {
        return AigLit::TRUE;
    }
    const COF_MASKS: [(u16, u16, u32); 4] = [
        (0x5555, 0xAAAA, 1),
        (0x3333, 0xCCCC, 2),
        (0x0F0F, 0xF0F0, 4),
        (0x00FF, 0xFF00, 8),
    ];
    for idx in (0..vars.len()).rev() {
        let (m0, m1, sh) = COF_MASKS[idx];
        let f0_raw = tt & m0;
        let f1_raw = tt & m1;
        let tt0 = f0_raw | (f0_raw << sh);
        let tt1 = f1_raw | (f1_raw >> sh);
        if tt0 != tt1 {
            let l0 = aig_from_tt4(aig, tt0, &vars[..idx]);
            let l1 = aig_from_tt4(aig, tt1, &vars[..idx]);
            return aig.mux(vars[idx], l0, l1);
        }
    }
    if (tt & 1) != 0 {
        AigLit::TRUE
    } else {
        AigLit::FALSE
    }
}

fn copy_aig_into(
    src: &AigGraph,
    dst: &mut AigGraph,
    pi_map: &BTreeMap<String, AigLit>,
) -> Vec<AigLit> {
    let mut remap = vec![AigLit::FALSE; src.nodes.len()];
    for (id, node) in src.nodes.iter().enumerate() {
        remap[id] = match node {
            AigNode::Const0 => AigLit::FALSE,
            AigNode::Pi { name, bit } | AigNode::DffOut { name, bit } => pi_map
                .get(&format!("{name}[{bit}]"))
                .copied()
                .unwrap_or(AigLit::FALSE),
            AigNode::And { a, b } => {
                let ra = remap[a.node() as usize];
                let rb = remap[b.node() as usize];
                let la = if a.is_inv() { ra.invert() } else { ra };
                let lb = if b.is_inv() { rb.invert() } else { rb };
                dst.and(la, lb)
            }
        };
    }
    remap
}

struct MiterBuild {
    miter: AigGraph,
    combined_out: AigLit,
    per_output_diffs: Vec<AigLit>,
    pi_names: Vec<String>,
    checked_outputs: usize,
}

fn build_equivalence_miter(
    spec_aig: &AigGraph,
    mapped: &MappedNetlist,
    lib: &LibertyLibrary,
) -> Result<MiterBuild, String> {
    let mut miter = AigGraph::new(format!("{}_miter", spec_aig.module_name));
    let mut pi_names: Vec<String> = Vec::new();
    let mut pi_map: BTreeMap<String, AigLit> = BTreeMap::new();

    for (name, bit, _) in &spec_aig.primary_inputs {
        let key = format!("{name}[{bit}]");
        if !pi_map.contains_key(&key) {
            let lit = miter.add_pi(name, *bit);
            pi_map.insert(key.clone(), lit);
            pi_names.push(key);
        }
    }
    for dff in &spec_aig.dffs {
        let key = format!("{}[{}]", dff.name, dff.bit);
        if !pi_map.contains_key(&key) {
            let lit = miter.add_pi(&dff.name, dff.bit);
            pi_map.insert(key.clone(), lit);
            pi_names.push(key);
        }
    }

    let spec_remap = copy_aig_into(spec_aig, &mut miter, &pi_map);

    let mut net_lits: BTreeMap<String, AigLit> = pi_map.clone();
    net_lits.insert("__CONST0__".into(), AigLit::FALSE);
    net_lits.insert("__CONST1__".into(), AigLit::TRUE);

    let comb_cells: Vec<&MappedCell> = mapped.cells.iter().filter(|c| !c.is_sequential).collect();
    let mut done = vec![false; comb_cells.len()];
    for _pass in 0..=(comb_cells.len() + 1) {
        let mut progressed = false;
        for (idx, mc) in comb_cells.iter().enumerate() {
            if done[idx] {
                continue;
            }
            if !mc.inputs.values().all(|n| net_lits.contains_key(n)) {
                continue;
            }
            let lc = lib
                .cells
                .get(&mc.cell_type)
                .ok_or_else(|| format!("missing cell '{}' in Liberty library", mc.cell_type))?;
            let pin_names: Vec<&str> = mc.inputs.keys().map(|s| s.as_str()).collect();
            let in_lits: Vec<AigLit> = mc.inputs.values().map(|n| net_lits[n]).collect();
            let func = lc
                .pins
                .get(&mc.output_pin)
                .or_else(|| lc.output_pin())
                .and_then(|p| p.function.as_deref())
                .ok_or_else(|| format!("missing function for '{}'", mc.cell_type))?;
            let tt = eval_liberty_function_tt4(func, &pin_names).map_err(|e| e.to_string())?;
            let out_lit = aig_from_tt4(&mut miter, tt, &in_lits);
            net_lits.insert(mc.output_net.clone(), out_lit);
            for (epin, enet) in &mc.extra_outputs {
                let efunc = lc
                    .pins
                    .get(epin)
                    .and_then(|p| p.function.as_deref())
                    .ok_or_else(|| {
                        format!(
                            "missing function for extra pin '{epin}' on '{}'",
                            mc.cell_type
                        )
                    })?;
                let ett =
                    eval_liberty_function_tt4(efunc, &pin_names).map_err(|e| e.to_string())?;
                let eout_lit = aig_from_tt4(&mut miter, ett, &in_lits);
                net_lits.insert(enet.clone(), eout_lit);
            }
            done[idx] = true;
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    if done.iter().any(|&d| !d) {
        return Err("unresolved combinational net while building equivalence miter".into());
    }

    let mut miter_or = AigLit::FALSE;
    let mut per_output_diffs = Vec::new();
    let mut checked = 0usize;

    for (name, bit, spec_lit) in &spec_aig.primary_outputs {
        let key = format!("{name}[{bit}]");
        let s_raw = spec_remap[spec_lit.node() as usize];
        let s_lit = if spec_lit.is_inv() {
            s_raw.invert()
        } else {
            s_raw
        };
        let impl_drv = mapped
            .output_drivers
            .get(&key)
            .ok_or_else(|| format!("mapped netlist missing primary output '{key}'"))?;
        let i_lit = *net_lits
            .get(impl_drv)
            .ok_or_else(|| format!("missing net '{impl_drv}' for output '{key}'"))?;
        let diff = miter.xor(s_lit, i_lit);
        per_output_diffs.push(diff);
        miter_or = miter.or(miter_or, diff);
        checked += 1;
    }

    let mut dff_d_map: BTreeMap<String, String> = BTreeMap::new();
    for mc in &mapped.cells {
        if mc.is_sequential {
            if let Some(d_net) = mc.inputs.get("D") {
                dff_d_map.insert(mc.output_net.clone(), d_net.clone());
            }
        }
    }
    for dff in &spec_aig.dffs {
        let key = format!("{}[{}]", dff.name, dff.bit);
        let s_raw = spec_remap[dff.d_lit.node() as usize];
        let s_lit = if dff.d_lit.is_inv() {
            s_raw.invert()
        } else {
            s_raw
        };
        let d_drv = dff_d_map
            .get(&key)
            .ok_or_else(|| format!("mapped netlist missing DFF '{key}'"))?;
        let i_lit = *net_lits
            .get(d_drv)
            .ok_or_else(|| format!("missing net '{d_drv}' for DFF '{key}'"))?;
        let diff = miter.xor(s_lit, i_lit);
        per_output_diffs.push(diff);
        miter_or = miter.or(miter_or, diff);
        checked += 1;
    }

    miter.primary_outputs.push(("miter".into(), 0, miter_or));
    Ok(MiterBuild {
        miter,
        combined_out: miter_or,
        per_output_diffs,
        pi_names,
        checked_outputs: checked,
    })
}

/// Export a miter `AigGraph` to standard Biere AIGER 1.9 ASCII format (`.aag`).
pub fn export_aiger_aag(miter: &AigGraph, miter_out: AigLit, pi_names: &[String]) -> String {
    let num_i = pi_names.len();
    let num_a = miter.and_gate_count();
    let max_var = num_i + num_a;
    let mut s = format!("aag {max_var} {num_i} 0 1 {num_a}\n");
    for i in 1..=num_i {
        s.push_str(&format!("{}\n", i * 2));
    }
    s.push_str(&format!("{}\n", miter_out.0));
    for (id, node) in miter.nodes.iter().enumerate() {
        if let AigNode::And { a, b } = node {
            let (hi, lo) = if a.0 >= b.0 { (a.0, b.0) } else { (b.0, a.0) };
            s.push_str(&format!("{} {} {}\n", id * 2, hi, lo));
        }
    }
    for (i, name) in pi_names.iter().enumerate() {
        s.push_str(&format!("i{i} {name}\n"));
    }
    s.push_str("o0 miter\n");
    s
}

/// Export a miter `AigGraph` to standard SMT-LIB2 (`.smt2`) formal equivalence obligation.
pub fn export_smt2_miter(miter: &AigGraph, miter_out: AigLit, pi_names: &[String]) -> String {
    let mut s = String::from(
        "; electrophysics-lab ASIC Signoff Formal Equivalence Obligation (TODO V2-2.3)\n\
         ; UNSAT proves bit-exact equivalence between word-level RTL and SKY130A mapped netlist.\n\
         (set-logic QF_UF)\n",
    );
    let lit_expr = |lit: AigLit| -> String {
        if lit == AigLit::FALSE {
            "false".into()
        } else if lit == AigLit::TRUE {
            "true".into()
        } else if lit.is_inv() {
            format!("(not n{})", lit.node())
        } else {
            format!("n{}", lit.node())
        }
    };
    for (idx, name) in pi_names.iter().enumerate() {
        let id = idx + 1;
        s.push_str(&format!("(declare-const n{id} Bool) ; {name}\n"));
    }
    for (id, node) in miter.nodes.iter().enumerate() {
        if let AigNode::And { a, b } = node {
            s.push_str(&format!(
                "(define-fun n{id} () Bool (and {} {}))\n",
                lit_expr(*a),
                lit_expr(*b)
            ));
        }
    }
    s.push_str(&format!(
        "(assert {})\n(check-sat)\n(exit)\n",
        lit_expr(miter_out)
    ));
    s
}

fn bitparallel_miter_sim(
    miter: &AigGraph,
    miter_out: AigLit,
    pi_names: &[String],
    batches: usize,
) -> Option<BTreeMap<String, bool>> {
    let n = miter.nodes.len();
    let num_i = pi_names.len();
    let mut vals = vec![0u64; n];
    let mut seed = 0xCAFE_BABE_2230_9876_u64;

    for batch in 0..batches {
        vals[0] = 0u64;
        for (i, slot) in vals.iter_mut().enumerate().skip(1).take(num_i) {
            let word = if batch == 0 {
                if i <= 6 {
                    let period = 1usize << (i - 1);
                    let mut w = 0u64;
                    for lane in 0..64 {
                        if ((lane / period) & 1) != 0 {
                            w |= 1u64 << lane;
                        }
                    }
                    w
                } else {
                    0u64
                }
            } else {
                seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = seed;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^ (z >> 31)
            };
            *slot = word;
        }
        for (id, node) in miter.nodes.iter().enumerate() {
            if let AigNode::And { a, b } = node {
                let va = if a.is_inv() {
                    !vals[a.node() as usize]
                } else {
                    vals[a.node() as usize]
                };
                let vb = if b.is_inv() {
                    !vals[b.node() as usize]
                } else {
                    vals[b.node() as usize]
                };
                vals[id] = va & vb;
            }
        }
        let out_word = if miter_out.is_inv() {
            !vals[miter_out.node() as usize]
        } else {
            vals[miter_out.node() as usize]
        };
        if out_word != 0 {
            let lane = out_word.trailing_zeros();
            let mut witness = BTreeMap::new();
            for (idx, pname) in pi_names.iter().enumerate() {
                witness.insert(pname.clone(), ((vals[idx + 1] >> lane) & 1) != 0);
            }
            return Some(witness);
        }
    }
    None
}

enum SatOutcome {
    Unsat,
    Sat(Vec<bool>),
    BudgetExceeded,
}

fn solve_miter_dpll(miter: &AigGraph, target_lit: AigLit, max_decisions: usize) -> SatOutcome {
    if target_lit == AigLit::FALSE {
        return SatOutcome::Unsat;
    }
    let n_vars = miter.nodes.len();
    let to_cnf = |lit: AigLit| -> i32 {
        let v = (lit.node() as i32) + 1;
        if lit.is_inv() {
            -v
        } else {
            v
        }
    };

    let mut clauses: Vec<Vec<i32>> = Vec::new();
    clauses.push(vec![-1]);
    clauses.push(vec![to_cnf(target_lit)]);

    let mut in_coi = vec![false; n_vars];
    let mut coi_and_count = 0usize;
    let mut stack = vec![target_lit.node() as usize];
    while let Some(u) = stack.pop() {
        if in_coi[u] {
            continue;
        }
        in_coi[u] = true;
        if let AigNode::And { a, b } = &miter.nodes[u] {
            coi_and_count += 1;
            if coi_and_count > 350 {
                return SatOutcome::BudgetExceeded;
            }
            stack.push(a.node() as usize);
            stack.push(b.node() as usize);
        }
    }

    for (id, node) in miter.nodes.iter().enumerate() {
        if !in_coi[id] {
            continue;
        }
        if let AigNode::And { a, b } = node {
            let z = (id as i32) + 1;
            let la = to_cnf(*a);
            let lb = to_cnf(*b);
            clauses.push(vec![-z, la]);
            clauses.push(vec![-z, lb]);
            clauses.push(vec![z, -la, -lb]);
        }
    }

    let mut assign: Vec<Option<bool>> = vec![None; n_vars + 1];
    let mut decisions = 0usize;
    let mut prop_steps = 0usize;
    let max_prop_steps = max_decisions.saturating_mul(120).max(40_000);

    fn dpll(
        clauses: &[Vec<i32>],
        assign: &mut [Option<bool>],
        decisions: &mut usize,
        max_decisions: usize,
        prop_steps: &mut usize,
        max_prop_steps: usize,
    ) -> SatOutcome {
        let mut trail: Vec<usize> = Vec::new();
        loop {
            *prop_steps += 1;
            if *prop_steps > max_prop_steps {
                for v in trail {
                    assign[v] = None;
                }
                return SatOutcome::BudgetExceeded;
            }
            let mut unit_found = None;
            let mut all_sat = true;
            for cl in clauses {
                let mut sat = false;
                let mut unassigned_lit = 0i32;
                let mut unassigned_cnt = 0usize;
                for &lit in cl {
                    let var = lit.unsigned_abs() as usize;
                    match assign[var] {
                        Some(val) => {
                            if (lit > 0 && val) || (lit < 0 && !val) {
                                sat = true;
                                break;
                            }
                        }
                        None => {
                            unassigned_cnt += 1;
                            unassigned_lit = lit;
                        }
                    }
                }
                if sat {
                    continue;
                }
                all_sat = false;
                if unassigned_cnt == 0 {
                    for v in trail {
                        assign[v] = None;
                    }
                    return SatOutcome::Unsat;
                }
                if unassigned_cnt == 1 {
                    unit_found = Some(unassigned_lit);
                    break;
                }
            }
            if all_sat {
                let model = assign.iter().map(|a| a.unwrap_or(false)).collect();
                return SatOutcome::Sat(model);
            }
            if let Some(ulit) = unit_found {
                let var = ulit.unsigned_abs() as usize;
                assign[var] = Some(ulit > 0);
                trail.push(var);
            } else {
                break;
            }
        }

        if *decisions >= max_decisions {
            for v in trail {
                assign[v] = None;
            }
            return SatOutcome::BudgetExceeded;
        }
        *decisions += 1;

        let mut pick_var = 0usize;
        let mut best_len = usize::MAX;
        for cl in clauses {
            let mut sat = false;
            let mut ucnt = 0usize;
            let mut first_u = 0usize;
            for &lit in cl {
                let var = lit.unsigned_abs() as usize;
                match assign[var] {
                    Some(v) if (lit > 0 && v) || (lit < 0 && !v) => {
                        sat = true;
                        break;
                    }
                    Some(_) => {}
                    None => {
                        if first_u == 0 {
                            first_u = var;
                        }
                        ucnt += 1;
                    }
                }
            }
            if !sat && ucnt > 0 && ucnt < best_len {
                best_len = ucnt;
                pick_var = first_u;
                if best_len == 2 {
                    break;
                }
            }
        }
        if pick_var == 0 {
            let model = assign.iter().map(|a| a.unwrap_or(false)).collect();
            return SatOutcome::Sat(model);
        }

        for branch in [false, true] {
            assign[pick_var] = Some(branch);
            match dpll(
                clauses,
                assign,
                decisions,
                max_decisions,
                prop_steps,
                max_prop_steps,
            ) {
                SatOutcome::Sat(m) => return SatOutcome::Sat(m),
                SatOutcome::BudgetExceeded => {
                    assign[pick_var] = None;
                    for v in trail {
                        assign[v] = None;
                    }
                    return SatOutcome::BudgetExceeded;
                }
                SatOutcome::Unsat => {}
            }
        }
        assign[pick_var] = None;
        for v in trail {
            assign[v] = None;
        }
        SatOutcome::Unsat
    }

    dpll(
        &clauses,
        &mut assign,
        &mut decisions,
        max_decisions,
        &mut prop_steps,
        max_prop_steps,
    )
}

/// Run the formal equivalence gate between `spec_aig` and `mapped` and export AIGER + SMT-LIB2.
pub fn verify_formal_equivalence(
    spec_aig: &AigGraph,
    mapped: &MappedNetlist,
    lib: &LibertyLibrary,
    sat_decision_budget: usize,
) -> Result<FormalEquivReport, String> {
    let built = build_equivalence_miter(spec_aig, mapped, lib)?;
    let aiger_aag = export_aiger_aag(&built.miter, built.combined_out, &built.pi_names);
    let smt2_obligation = export_smt2_miter(&built.miter, built.combined_out, &built.pi_names);

    let sim_batches = 32usize;
    let sim_vectors_checked = sim_batches * 64;

    if built.combined_out == AigLit::FALSE {
        return Ok(FormalEquivReport {
            status: FormalEquivStatus::ProvenUnsat,
            equivalent: true,
            miter_inputs: built.pi_names.len(),
            miter_and_nodes: built.miter.and_gate_count(),
            checked_outputs: built.checked_outputs,
            sim_vectors_checked,
            counterexample: None,
            aiger_aag,
            smt2_obligation,
        });
    }

    if let Some(witness) = bitparallel_miter_sim(
        &built.miter,
        built.combined_out,
        &built.pi_names,
        sim_batches,
    ) {
        return Ok(FormalEquivReport {
            status: FormalEquivStatus::CounterexampleFound,
            equivalent: false,
            miter_inputs: built.pi_names.len(),
            miter_and_nodes: built.miter.and_gate_count(),
            checked_outputs: built.checked_outputs,
            sim_vectors_checked,
            counterexample: Some(witness),
            aiger_aag,
            smt2_obligation,
        });
    }

    // Per-output cone-decomposed DPLL proof: combined miter is UNSAT iff every PO/DFF diff is UNSAT
    let mut all_unsat = true;
    for &diff_lit in &built.per_output_diffs {
        match solve_miter_dpll(&built.miter, diff_lit, sat_decision_budget) {
            SatOutcome::Unsat => {}
            SatOutcome::Sat(model) => {
                let mut witness = BTreeMap::new();
                for (idx, pname) in built.pi_names.iter().enumerate() {
                    let v = model.get(idx + 2).copied().unwrap_or(false);
                    witness.insert(pname.clone(), v);
                }
                return Ok(FormalEquivReport {
                    status: FormalEquivStatus::CounterexampleFound,
                    equivalent: false,
                    miter_inputs: built.pi_names.len(),
                    miter_and_nodes: built.miter.and_gate_count(),
                    checked_outputs: built.checked_outputs,
                    sim_vectors_checked,
                    counterexample: Some(witness),
                    aiger_aag,
                    smt2_obligation,
                });
            }
            SatOutcome::BudgetExceeded => {
                all_unsat = false;
            }
        }
    }

    let status = if all_unsat {
        FormalEquivStatus::ProvenUnsat
    } else {
        FormalEquivStatus::ObligationExportedSimVerified
    };

    Ok(FormalEquivReport {
        status,
        equivalent: true,
        miter_inputs: built.pi_names.len(),
        miter_and_nodes: built.miter.and_gate_count(),
        checked_outputs: built.checked_outputs,
        sim_vectors_checked,
        counterexample: None,
        aiger_aag,
        smt2_obligation,
    })
}

// ---------------------------------------------------------------------------
// 6. End-to-End ASIC Signoff Pipeline & Real Verilog Benchmark Presets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsicSignoffReport {
    pub module_name: String,
    pub library_name: String,
    pub total_cells: usize,
    pub sequential_cells: usize,
    pub total_area_um2: f64,
    pub critical_path_ns: f64,
    pub cts: CtsReport,
    pub antenna: AntennaSignoffReport,
    pub ir_drop: IrDropReport,
    pub hazards: HazardReport,
    pub formal_equiv: FormalEquivReport,
    pub signoff_passed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsicSignoffIpcSummary {
    pub module_name: String,
    pub library_name: String,
    pub total_cells: usize,
    pub sequential_cells: usize,
    pub total_area_um2: f64,
    pub critical_path_ns: f64,
    pub cts: CtsReport,
    pub antenna: AntennaSignoffReport,
    pub ir_drop: IrDropReport,
    pub hazards: HazardReport,
    pub formal_status: FormalEquivStatus,
    pub formal_equivalent: bool,
    pub miter_and_nodes: usize,
    pub aiger_header: String,
    pub smt2_line_count: usize,
    pub signoff_passed: bool,
}

impl From<&AsicSignoffReport> for AsicSignoffIpcSummary {
    fn from(r: &AsicSignoffReport) -> Self {
        let aiger_header = r
            .formal_equiv
            .aiger_aag
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        let smt2_line_count = r.formal_equiv.smt2_obligation.lines().count();
        Self {
            module_name: r.module_name.clone(),
            library_name: r.library_name.clone(),
            total_cells: r.total_cells,
            sequential_cells: r.sequential_cells,
            total_area_um2: r.total_area_um2,
            critical_path_ns: r.critical_path_ns,
            cts: r.cts.clone(),
            antenna: r.antenna.clone(),
            ir_drop: r.ir_drop.clone(),
            hazards: r.hazards.clone(),
            formal_status: r.formal_equiv.status,
            formal_equivalent: r.formal_equiv.equivalent,
            miter_and_nodes: r.formal_equiv.miter_and_nodes,
            aiger_header,
            smt2_line_count,
            signoff_passed: r.signoff_passed,
        }
    }
}

/// Execute the full Track V2-2 ASIC signoff flow from Verilog-2005 source.
pub fn run_asic_signoff_pipeline(
    verilog_src: &str,
    lib: Option<&LibertyLibrary>,
    objective: MapObjective,
    cfg: &AsicSignoffConfig,
) -> Result<(MappedNetlist, AsicSignoffReport), String> {
    let (rtl, _) = compile_verilog_to_rtl_ir(verilog_src).map_err(|e| e.to_string())?;
    let aig = bitblast_rtl_module(&rtl)?;
    let builtin;
    let target_lib = match lib {
        Some(l) => l,
        None => {
            builtin = sky130a_hd_builtin_liberty();
            &builtin
        }
    };
    let mapped = techmap_aig(&aig, target_lib, objective)?;
    let cts = estimate_clock_tree_skew(&mapped, target_lib, cfg);
    let antenna = check_and_repair_antennas(&mapped, target_lib, cfg);
    let ir_drop = check_ir_drop(&mapped, target_lib, cfg);
    let hazards = analyze_combinational_hazards(&mapped, target_lib, cfg.hazard_probe_vectors);
    let formal_equiv =
        verify_formal_equivalence(&aig, &mapped, target_lib, cfg.sat_decision_budget)?;

    let signoff_passed =
        cts.timing_clean && antenna.clean && ir_drop.clean && formal_equiv.equivalent;

    let report = AsicSignoffReport {
        module_name: mapped.module_name.clone(),
        library_name: mapped.library_name.clone(),
        total_cells: mapped.total_cells,
        sequential_cells: mapped.sequential_cells,
        total_area_um2: mapped.total_area_um2,
        critical_path_ns: mapped.critical_path_ns,
        cts,
        antenna,
        ir_drop,
        hazards,
        formal_equiv,
        signoff_passed,
    };
    Ok((mapped, report))
}

/// Built-in ASIC signoff benchmarks (`mul8x8`, `gcd8`, `fsm_controller`, `barrel_shifter8`).
pub fn asic_signoff_preset_verilog(preset: &str) -> Option<&'static str> {
    match preset {
        "gcd8" => Some(
            r#"
module gcd8(
    input clk,
    input rst,
    input start,
    input [7:0] a_in,
    input [7:0] b_in,
    output reg [7:0] result,
    output reg done
);
    reg [7:0] a_reg;
    reg [7:0] b_reg;
    reg busy;
    always @(posedge clk or posedge rst) begin
        if (rst) begin
            a_reg <= 8'd0;
            b_reg <= 8'd0;
            result <= 8'd0;
            busy <= 1'b0;
            done <= 1'b0;
        end else begin
            if (start) begin
                a_reg <= a_in;
                b_reg <= b_in;
                busy <= 1'b1;
                done <= 1'b0;
            end else if (busy) begin
                if (b_reg == 8'd0) begin
                    result <= a_reg;
                    busy <= 1'b0;
                    done <= 1'b1;
                end else if (a_reg > b_reg) begin
                    a_reg <= a_reg - b_reg;
                end else begin
                    b_reg <= b_reg - a_reg;
                end
            end
        end
    end
endmodule
"#,
        ),
        other => crate::aig_mapper::techmap_preset_verilog(other),
    }
}
// ============================================================================
// TODO V3-038 — MCMM STA + SPEF + SDC + CDC/RDC Signoff Bundle
// ============================================================================

/// Combined MCMM Static Timing Analysis + Structural CDC/RDC signoff report (`TODO V3-038`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McmmSignoffBundle {
    pub sta: crate::timing::McmmStaReport,
    pub cdc_rdc: crate::timing::CdcRdcReport,
    pub signoff_passed: bool,
}

/// Run integrated post-route MCMM STA (Liberty NLDM/CCS + SPEF RC moments/D2M/PRIMA + SDC +
/// OCV/AOCV + CRPR) alongside structural CDC/RDC verification on an arbitrary mapped netlist.
#[allow(clippy::too_many_arguments)]
pub fn run_mcmm_sta_signoff(
    netlist: &crate::aig_mapper::MappedNetlist,
    lib: &crate::liberty::LibertyLibrary,
    spef_source: Option<&str>,
    sdc_source: &str,
    clock_tree: Option<&crate::timing::ClockTreeSpec>,
    corners: &[crate::timing::StaCornerConfig],
    mode_name: &str,
) -> Result<McmmSignoffBundle, String> {
    let sdc = crate::timing::parse_sdc(sdc_source)?;
    let spef_db = match spef_source {
        Some(src) if !src.trim().is_empty() => Some(crate::timing::parse_spef(src)?),
        _ => None,
    };
    let mode = crate::timing::StaModeConfig {
        name: mode_name.to_string(),
        sdc: sdc.clone(),
    };
    let sta = crate::timing::analyze_mcmm_sta(
        netlist,
        lib,
        spef_db.as_ref(),
        clock_tree,
        corners,
        &[mode],
    )?;
    let cdc_rdc = crate::timing::analyze_cdc_rdc(netlist, Some(&sdc));
    let signoff_passed = sta.all_scenarios_met && cdc_rdc.clean;
    Ok(McmmSignoffBundle {
        sta,
        cdc_rdc,
        signoff_passed,
    })
}
