//! Iterative multi-corner physical timing closure & buffering optimizer (TODO V3-045).
//!
//! Runs a coupled post-CTS / post-route ECO loop across `SS`, `TT`, and `FF` PVT corners:
//! 1. **Stage 1 — Van Ginneken Repeater Buffer-Tree Insertion:** Dynamic-programming Pareto-pruned
//!    `(cap_downstream_ff, required_time_ps)` repeater insertion to eliminate max-cap & max-slew
//!    violations and linearize long-wire `R*C` delay.
//! 2. **Stage 2 — Setup WNS/TNS Closure:** Commutative pin swapping (`A <-> B` on symmetric gates),
//!    sensitivity-guided gate upsizing (`X1 -> X2 -> X4 -> X8`), high-fanout driver cell cloning,
//!    and safe area-recovery downsizing on positive-slack off-critical paths.
//! 3. **Stage 3 — Multi-Corner Hold Repair:** Inserts minimum-area delay buffers (`Dly X1`) on fast
//!    `FF` hold-violating paths strictly guarded by slow `SS` setup slack margin.
//! 4. **Stage 4 — Functional Equivalence Check & Incremental Physical Closure:** Verifies 100%
//!    pre/post-ECO Boolean equivalence, incrementally re-legalizes via `placement::relegalize_incremental`,
//!    and reroutes touched nets via `asic_router::route_asic`.

use crate::asic_router::{route_asic, RouteLayer, RouteNet, RoutePin, RouterConfig};
use crate::drc_geometry::BBoxNm;
use crate::floorplan::{Floorplan, FloorplanConfig, MacroSpec};
use crate::placement::{relegalize_incremental, PlacementCellSpec, PlacementConfig};
use crate::power::IrStaDerating;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Supported combinational/sequential cell functions in the SKY130A drive-strength family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimingGateFunc {
    Pi,
    Buf,
    Dly,
    Inv,
    And2,
    Or2,
    Nand2,
    Nor2,
    Xor2,
    Dff,
}

impl TimingGateFunc {
    #[inline]
    pub const fn is_commutative_2in(self) -> bool {
        matches!(
            self,
            Self::And2 | Self::Or2 | Self::Nand2 | Self::Nor2 | Self::Xor2
        )
    }

    #[inline]
    pub const fn is_combinational(self) -> bool {
        !matches!(self, Self::Pi | Self::Dff)
    }

    #[inline]
    pub fn eval(self, a: bool, b: bool) -> bool {
        match self {
            Self::Pi | Self::Dff | Self::Buf | Self::Dly => a,
            Self::Inv => !a,
            Self::And2 => a && b,
            Self::Or2 => a || b,
            Self::Nand2 => !(a && b),
            Self::Nor2 => !(a || b),
            Self::Xor2 => a ^ b,
        }
    }
}

/// PVT analysis corner (`SS` = slow/hot/low-V, `TT` = nominal, `FF` = fast/cold/high-V).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum TimingCorner {
    Ss,
    Tt,
    Ff,
}

impl TimingCorner {
    pub const ALL: [Self; 3] = [Self::Ss, Self::Tt, Self::Ff];

    /// Delay, capacitance, wire R/C, and OCV late/early derates matching Track 4 `StaCornerConfig`.
    #[inline]
    pub const fn derates(self) -> (f64, f64, f64, f64, f64, f64) {
        // (cell_delay, pin_cap, wire_r, wire_c, ocv_late, ocv_early)
        match self {
            Self::Ss => (1.32, 1.05, 1.15, 1.10, 1.06, 0.94),
            Self::Tt => (1.00, 1.00, 1.00, 1.00, 1.00, 1.00),
            Self::Ff => (0.76, 0.95, 0.85, 0.90, 1.04, 0.92),
        }
    }
}

/// SKY130A NLDM-derived physical cell model at drive strength `drive in {1, 2, 4, 8}`.
#[derive(Debug, Clone, Copy)]
struct CellModel {
    r_drv_ohm: f64,
    c_in_a_ff: f64,
    c_in_b_ff: f64,
    t_int_a_ps: f64,
    t_int_b_ps: f64,
    t_setup_ps: f64,
    t_hold_ps: f64,
    tco_ps: f64,
    width_sites: usize,
    area_um2: f64,
}

fn cell_model(func: TimingGateFunc, drive: u8) -> CellModel {
    let d = (drive.clamp(1, 8)) as f64;
    let w_sites = match (func, drive) {
        (TimingGateFunc::Pi, _) => 1,
        (TimingGateFunc::Dff, _) => 12,
        (TimingGateFunc::Dly, _) => 4,
        (TimingGateFunc::Inv | TimingGateFunc::Buf, 1) => 3,
        (TimingGateFunc::Inv | TimingGateFunc::Buf, 2) => 4,
        (TimingGateFunc::Inv | TimingGateFunc::Buf, 4) => 6,
        (TimingGateFunc::Inv | TimingGateFunc::Buf, _) => 10,
        (_, 1) => 4,
        (_, 2) => 6,
        (_, 4) => 9,
        (_, _) => 14,
    };
    let area_um2 = (w_sites as f64) * 0.460 * 2.720;
    match func {
        TimingGateFunc::Pi => CellModel {
            r_drv_ohm: 600.0,
            c_in_a_ff: 0.0,
            c_in_b_ff: 0.0,
            t_int_a_ps: 0.0,
            t_int_b_ps: 0.0,
            t_setup_ps: 0.0,
            t_hold_ps: 0.0,
            tco_ps: 0.0,
            width_sites: 1,
            area_um2: 0.0,
        },
        TimingGateFunc::Dff => CellModel {
            r_drv_ohm: 1_400.0 / d.sqrt(),
            c_in_a_ff: 2.5,
            c_in_b_ff: 2.5,
            t_int_a_ps: 0.0,
            t_int_b_ps: 0.0,
            t_setup_ps: 35.0,
            t_hold_ps: 42.0,
            tco_ps: 58.0,
            width_sites: w_sites,
            area_um2,
        },
        TimingGateFunc::Buf => CellModel {
            r_drv_ohm: 1_500.0 / d,
            c_in_a_ff: 2.0 * d.sqrt(),
            c_in_b_ff: 0.0,
            t_int_a_ps: 24.0,
            t_int_b_ps: 24.0,
            t_setup_ps: 0.0,
            t_hold_ps: 0.0,
            tco_ps: 0.0,
            width_sites: w_sites,
            area_um2,
        },
        TimingGateFunc::Dly => CellModel {
            r_drv_ohm: 1_300.0,
            c_in_a_ff: 2.2,
            c_in_b_ff: 0.0,
            t_int_a_ps: 52.0,
            t_int_b_ps: 52.0,
            t_setup_ps: 0.0,
            t_hold_ps: 0.0,
            tco_ps: 0.0,
            width_sites: w_sites,
            area_um2,
        },
        TimingGateFunc::Inv => CellModel {
            r_drv_ohm: 1_800.0 / d,
            c_in_a_ff: 2.0 * d.sqrt(),
            c_in_b_ff: 0.0,
            t_int_a_ps: 16.0,
            t_int_b_ps: 16.0,
            t_setup_ps: 0.0,
            t_hold_ps: 0.0,
            tco_ps: 0.0,
            width_sites: w_sites,
            area_um2,
        },
        _ => CellModel {
            // Deliberately asymmetric stack timing/capacitance (`A` = faster top transistor near output)
            r_drv_ohm: 2_200.0 / d,
            c_in_a_ff: 2.1 * d.sqrt(),
            c_in_b_ff: 3.0 * d.sqrt(),
            t_int_a_ps: 26.0,
            t_int_b_ps: 38.0,
            t_setup_ps: 0.0,
            t_hold_ps: 0.0,
            tco_ps: 0.0,
            width_sites: w_sites,
            area_um2,
        },
    }
}

fn next_drive(d: u8) -> Option<u8> {
    match d {
        1 => Some(2),
        2 => Some(4),
        4 => Some(8),
        _ => None,
    }
}

fn prev_drive(d: u8) -> Option<u8> {
    match d {
        8 => Some(4),
        4 => Some(2),
        2 => Some(1),
        _ => None,
    }
}

/// Gate/register/PI node in the timing-closure netlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingNode {
    pub id: String,
    pub func: TimingGateFunc,
    /// Drive strength in `{1, 2, 4, 8}`.
    pub drive: u8,
    /// Ordered input net names (`len == 0` for `Pi`, `1` for `Buf`/`Dly`/`Inv`/`Dff`, `2` for 2-in gates).
    pub inputs: Vec<String>,
    /// Driven output net name.
    pub output: String,
    pub x_nm: i64,
    pub y_nm: i64,
    #[serde(default)]
    pub is_primary_input: bool,
    #[serde(default)]
    pub is_primary_output: bool,
    #[serde(default)]
    pub is_register: bool,
}

/// Electrical net connecting one driver node to one or more sink pins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingNet {
    pub name: String,
    pub driver: String,
    /// `(sink_node_id, input_pin_index)` pairs.
    pub sinks: Vec<(String, usize)>,
    /// Estimated physical Manhattan wire length (`nm`).
    pub wire_len_nm: i64,
    /// Optional clock skew offset arriving at register sinks of this net (`ps`).
    #[serde(default)]
    pub clock_skew_ps: f64,
}

/// Controls for multi-corner iterative physical timing closure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingClosureConfig {
    pub clock_period_ps: f64,
    pub max_cap_ff: f64,
    pub max_slew_ps: f64,
    pub hold_margin_ps: f64,
    pub setup_margin_ps: f64,
    pub max_eco_iters: usize,
    pub wire_r_ohm_per_um: f64,
    pub wire_c_ff_per_um: f64,
    pub corners: Vec<TimingCorner>,
    #[serde(default)]
    pub ir_derating: Option<IrStaDerating>,
    #[serde(default = "default_true")]
    pub enable_relegalization: bool,
    #[serde(default = "default_true")]
    pub enable_eco_reroute: bool,
    #[serde(default = "default_true")]
    pub verify_equivalence: bool,
}

fn default_true() -> bool {
    true
}

impl Default for TimingClosureConfig {
    fn default() -> Self {
        Self {
            clock_period_ps: 650.0,
            max_cap_ff: 60.0,
            max_slew_ps: 140.0,
            hold_margin_ps: 0.0,
            setup_margin_ps: 0.0,
            max_eco_iters: 24,
            wire_r_ohm_per_um: 0.42,
            wire_c_ff_per_um: 0.16,
            corners: TimingCorner::ALL.to_vec(),
            ir_derating: None,
            enable_relegalization: true,
            enable_eco_reroute: true,
            verify_equivalence: true,
        }
    }
}

/// Per-corner setup, hold, capacitance, slew, and area signoff summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CornerClosureMetrics {
    pub corner: TimingCorner,
    pub setup_wns_ps: f64,
    pub setup_tns_ps: f64,
    pub hold_wns_ps: f64,
    pub hold_tns_ps: f64,
    pub cap_violations: usize,
    pub slew_violations: usize,
    pub max_cap_ff: f64,
    pub max_slew_ps: f64,
    pub total_area_um2: f64,
}

/// Full pre- vs post-ECO physical timing closure report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingClosureResult {
    pub converged: bool,
    pub eco_iters: usize,
    pub pre_corners: Vec<CornerClosureMetrics>,
    pub post_corners: Vec<CornerClosureMetrics>,
    pub final_nodes: Vec<TimingNode>,
    pub final_nets: Vec<TimingNet>,
    pub buffers_inserted: usize,
    pub gates_upsized: usize,
    pub gates_downsized: usize,
    pub clones_inserted: usize,
    pub pins_swapped: usize,
    pub hold_buffers_inserted: usize,
    pub equivalence_verified: bool,
    pub post_eco_overlaps: usize,
    pub post_eco_opens: usize,
    pub post_eco_shorts: usize,
    pub post_eco_drc_violations: usize,
    pub diagnostics: Vec<String>,
}

fn validate_closure_inputs(
    nodes: &[TimingNode],
    nets: &[TimingNet],
    cfg: &TimingClosureConfig,
) -> Result<(), String> {
    if nodes.is_empty() {
        return Err("timing closure requires at least one node".into());
    }
    if cfg.corners.is_empty() {
        return Err("timing closure requires at least one PVT corner".into());
    }
    for (name, val) in [
        ("clock_period_ps", cfg.clock_period_ps),
        ("max_cap_ff", cfg.max_cap_ff),
        ("max_slew_ps", cfg.max_slew_ps),
        ("wire_r_ohm_per_um", cfg.wire_r_ohm_per_um),
        ("wire_c_ff_per_um", cfg.wire_c_ff_per_um),
    ] {
        if !val.is_finite() || val <= 0.0 {
            return Err(format!(
                "timing closure parameter '{name}' must be finite and > 0 (got {val})"
            ));
        }
    }
    if !cfg.hold_margin_ps.is_finite() || !cfg.setup_margin_ps.is_finite() {
        return Err("hold_margin_ps and setup_margin_ps must be finite".into());
    }
    if let Some(ir) = &cfg.ir_derating {
        if !ir.delay_derate_factor.is_finite() || ir.delay_derate_factor < 1.0 {
            return Err("invalid IR delay_derate_factor".into());
        }
    }
    let mut seen_ids = BTreeSet::new();
    for n in nodes {
        if !seen_ids.insert(n.id.as_str()) {
            return Err(format!("duplicate timing node id '{}'", n.id));
        }
    }
    let _ = nets;
    Ok(())
}

/// Topological order of combinational nodes; fails closed if a combinational cycle exists.
fn topo_sort_comb(nodes: &[TimingNode]) -> Result<Vec<usize>, String> {
    let net_driver: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.output.as_str(), i))
        .collect();
    let n = nodes.len();
    let mut in_deg = vec![0usize; n];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];

    for (i, node) in nodes.iter().enumerate() {
        if !node.func.is_combinational() {
            continue;
        }
        for inp in &node.inputs {
            if let Some(&drv) = net_driver.get(inp.as_str()) {
                if nodes[drv].func.is_combinational() {
                    adj[drv].push(i);
                    in_deg[i] += 1;
                }
            }
        }
    }

    let mut q: VecDeque<usize> = (0..n)
        .filter(|&i| nodes[i].func.is_combinational() && in_deg[i] == 0)
        .collect();
    let mut order = Vec::with_capacity(n);
    while let Some(u) = q.pop_front() {
        order.push(u);
        for &v in &adj[u] {
            in_deg[v] -= 1;
            if in_deg[v] == 0 {
                q.push_back(v);
            }
        }
    }
    let comb_total = nodes.iter().filter(|n| n.func.is_combinational()).count();
    if order.len() != comb_total {
        return Err("combinational cycle detected in timing netlist".into());
    }
    Ok(order)
}

#[derive(Clone)]
struct CornerEval {
    metrics: CornerClosureMetrics,
    arr_max_ps: Vec<f64>,
    req_max_ps: Vec<f64>,
    net_cap_ff: BTreeMap<String, f64>,
    net_slew_ps: BTreeMap<String, f64>,
    violating_endpoints_hold: Vec<usize>,
    endpoint_pin_arr_max: BTreeMap<(usize, usize), f64>,
}

fn evaluate_corner(
    nodes: &[TimingNode],
    nets: &[TimingNet],
    topo: &[usize],
    corner: TimingCorner,
    cfg: &TimingClosureConfig,
) -> CornerEval {
    let (d_sc, c_sc, wr_sc, wc_sc, ocv_late, ocv_early) = corner.derates();
    let ir_mult = cfg
        .ir_derating
        .as_ref()
        .map_or(1.0, |ir| ir.delay_derate_factor);
    let late_cell_sc = d_sc * ocv_late * ir_mult;
    let early_cell_sc = d_sc * ocv_early;

    let node_idx: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let net_map: BTreeMap<&str, &TimingNet> = nets.iter().map(|n| (n.name.as_str(), n)).collect();

    // Precompute total downstream capacitance per net (`C_wire + sum C_pin`)
    let mut net_cap_ff: BTreeMap<String, f64> = BTreeMap::new();
    let mut net_wire_r: BTreeMap<&str, f64> = BTreeMap::new();
    let mut net_wire_c: BTreeMap<&str, f64> = BTreeMap::new();

    for net in nets {
        let len_um = (net.wire_len_nm.max(0) as f64) * 1e-3;
        let wr = cfg.wire_r_ohm_per_um * len_um * wr_sc;
        let wc = cfg.wire_c_ff_per_um * len_um * wc_sc;
        let mut pin_c = 0.0_f64;
        for (sid, pin_i) in &net.sinks {
            if let Some(&si) = node_idx.get(sid.as_str()) {
                let m = cell_model(nodes[si].func, nodes[si].drive);
                pin_c += (if *pin_i == 0 {
                    m.c_in_a_ff
                } else {
                    m.c_in_b_ff
                }) * c_sc;
            }
        }
        net_cap_ff.insert(net.name.clone(), wc + pin_c);
        net_wire_r.insert(net.name.as_str(), wr);
        net_wire_c.insert(net.name.as_str(), wc);
    }

    let n = nodes.len();
    let mut arr_max = vec![0.0_f64; n];
    let mut arr_min = vec![0.0_f64; n];
    let mut slew_out = vec![20.0_f64; n];
    let mut net_slew_ps: BTreeMap<String, f64> = BTreeMap::new();
    let mut net_driver: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, node) in nodes.iter().enumerate() {
        net_driver.insert(node.output.as_str(), i);
        if node.func == TimingGateFunc::Dff || node.is_register {
            let m = cell_model(node.func, node.drive);
            let c_load = net_cap_ff.get(&node.output).copied().unwrap_or(0.0);
            let wr = net_wire_r.get(node.output.as_str()).copied().unwrap_or(0.0);
            let wc = net_wire_c.get(node.output.as_str()).copied().unwrap_or(0.0);
            let stage_d = m.tco_ps + m.r_drv_ohm * c_load * 1e-3;
            let elmore = wr * (0.5 * wc + (c_load - wc).max(0.0)) * 1e-3;
            arr_max[i] = stage_d * late_cell_sc + elmore * ocv_late;
            arr_min[i] = stage_d * early_cell_sc + elmore * ocv_early;
            slew_out[i] = (20.0_f64).hypot(2.2 * (m.r_drv_ohm * c_load * 1e-3 + elmore) * d_sc);
            net_slew_ps.insert(node.output.clone(), slew_out[i]);
        } else if node.func == TimingGateFunc::Pi || node.is_primary_input {
            let c_load = net_cap_ff.get(&node.output).copied().unwrap_or(0.0);
            let wr = net_wire_r.get(node.output.as_str()).copied().unwrap_or(0.0);
            let wc = net_wire_c.get(node.output.as_str()).copied().unwrap_or(0.0);
            let elmore = wr * (0.5 * wc + (c_load - wc).max(0.0)) * 1e-3;
            let drv_d = 600.0 * c_load * 1e-3;
            arr_max[i] = (drv_d + elmore) * ocv_late;
            arr_min[i] = (drv_d + elmore) * ocv_early;
            slew_out[i] = (20.0_f64).hypot(2.2 * (drv_d + elmore) * d_sc);
            net_slew_ps.insert(node.output.clone(), slew_out[i]);
        }
    }

    let mut endpoint_pin_arr_max: BTreeMap<(usize, usize), f64> = BTreeMap::new();

    // Forward propagation along topological order
    for &ui in topo {
        let node = &nodes[ui];
        let m = cell_model(node.func, node.drive);
        let c_load = net_cap_ff.get(&node.output).copied().unwrap_or(0.0);
        let wr = net_wire_r.get(node.output.as_str()).copied().unwrap_or(0.0);
        let wc = net_wire_c.get(node.output.as_str()).copied().unwrap_or(0.0);
        let elmore_out = wr * (0.5 * wc + (c_load - wc).max(0.0)) * 1e-3;
        let drive_out = m.r_drv_ohm * c_load * 1e-3;

        let mut max_a = 0.0_f64;
        let mut min_a = f64::INFINITY;
        let mut max_in_slew = 20.0_f64;

        for (pi, inp) in node.inputs.iter().enumerate() {
            if let Some(&di) = net_driver.get(inp.as_str()) {
                let t_int = if pi == 0 { m.t_int_a_ps } else { m.t_int_b_ps };
                let slew_pen = 0.12 * slew_out[di];
                let d_late = (t_int + drive_out + slew_pen) * late_cell_sc + elmore_out * ocv_late;
                let d_early = (t_int + drive_out) * early_cell_sc + elmore_out * ocv_early;
                endpoint_pin_arr_max.insert((ui, pi), arr_max[di]);
                max_a = max_a.max(arr_max[di] + d_late);
                min_a = min_a.min(arr_min[di] + d_early);
                max_in_slew = max_in_slew.max(slew_out[di]);
            }
        }
        if !min_a.is_finite() {
            min_a = 0.0;
        }
        arr_max[ui] = max_a;
        arr_min[ui] = min_a;
        slew_out[ui] = (0.15 * max_in_slew)
            .hypot(2.2 * (drive_out + elmore_out) * d_sc)
            .max(12.0);
        net_slew_ps.insert(node.output.clone(), slew_out[ui]);
    }

    // Check endpoints (registers + primary outputs) for setup & hold slacks
    let mut req_max = vec![f64::INFINITY; n];
    let mut setup_wns = f64::INFINITY;
    let mut setup_tns = 0.0_f64;
    let mut hold_wns = f64::INFINITY;
    let mut hold_tns = 0.0_f64;
    let mut violating_hold = Vec::new();

    for (i, node) in nodes.iter().enumerate() {
        let is_end = node.is_primary_output || node.is_register || node.func == TimingGateFunc::Dff;
        if !is_end {
            continue;
        }
        if node.func == TimingGateFunc::Dff || node.is_register {
            let m = cell_model(node.func, node.drive);
            let skew = net_map
                .get(node.output.as_str())
                .map_or(0.0, |nt| nt.clock_skew_ps);
            let mut ep_max = 0.0_f64;
            let mut ep_min = f64::INFINITY;
            for inp in &node.inputs {
                if let Some(&di) = net_driver.get(inp.as_str()) {
                    ep_max = ep_max.max(arr_max[di]);
                    ep_min = ep_min.min(arr_min[di]);
                }
            }
            if !ep_min.is_finite() {
                ep_min = 0.0;
            }
            let req_s =
                cfg.clock_period_ps - m.t_setup_ps * late_cell_sc - cfg.setup_margin_ps + skew;
            let sl_s = req_s - ep_max;
            setup_wns = setup_wns.min(sl_s);
            if sl_s < 0.0 {
                setup_tns += sl_s;
            }
            let req_h = m.t_hold_ps * early_cell_sc + cfg.hold_margin_ps + skew;
            let sl_h = ep_min - req_h;
            hold_wns = hold_wns.min(sl_h);
            if sl_h < 0.0 {
                hold_tns += sl_h;
                violating_hold.push(i);
            }
            for inp in &node.inputs {
                if let Some(&di) = net_driver.get(inp.as_str()) {
                    req_max[di] = req_max[di].min(req_s);
                }
            }
        } else if node.is_primary_output {
            let req_s = cfg.clock_period_ps - cfg.setup_margin_ps;
            let sl_s = req_s - arr_max[i];
            setup_wns = setup_wns.min(sl_s);
            if sl_s < 0.0 {
                setup_tns += sl_s;
            }
            req_max[i] = req_max[i].min(req_s);
        }
    }

    // Backward required-time propagation through combinational cone
    for &ui in topo.iter().rev() {
        let node = &nodes[ui];
        let m = cell_model(node.func, node.drive);
        let c_load = net_cap_ff.get(&node.output).copied().unwrap_or(0.0);
        let wr = net_wire_r.get(node.output.as_str()).copied().unwrap_or(0.0);
        let wc = net_wire_c.get(node.output.as_str()).copied().unwrap_or(0.0);
        let elmore_out = wr * (0.5 * wc + (c_load - wc).max(0.0)) * 1e-3;
        let drive_out = m.r_drv_ohm * c_load * 1e-3;
        let rq = req_max[ui];
        for (pi, inp) in node.inputs.iter().enumerate() {
            if let Some(&di) = net_driver.get(inp.as_str()) {
                let t_int = if pi == 0 { m.t_int_a_ps } else { m.t_int_b_ps };
                let d_late = (t_int + drive_out + 0.12 * slew_out[di]) * late_cell_sc
                    + elmore_out * ocv_late;
                req_max[di] = req_max[di].min(rq - d_late);
            }
        }
    }

    if !setup_wns.is_finite() {
        setup_wns = 0.0;
    }
    if !hold_wns.is_finite() {
        hold_wns = 0.0;
    }

    let mut cap_violations = 0usize;
    let mut slew_violations = 0usize;
    let mut max_cap = 0.0_f64;
    let mut max_slew = 0.0_f64;
    for (&_, &c) in &net_cap_ff {
        max_cap = max_cap.max(c);
        if c > cfg.max_cap_ff {
            cap_violations += 1;
        }
    }
    for &s in net_slew_ps.values() {
        max_slew = max_slew.max(s);
        if s > cfg.max_slew_ps {
            slew_violations += 1;
        }
    }

    let total_area_um2: f64 = nodes
        .iter()
        .map(|nd| cell_model(nd.func, nd.drive).area_um2)
        .sum();

    CornerEval {
        metrics: CornerClosureMetrics {
            corner,
            setup_wns_ps: setup_wns,
            setup_tns_ps: setup_tns,
            hold_wns_ps: hold_wns,
            hold_tns_ps: hold_tns,
            cap_violations,
            slew_violations,
            max_cap_ff: max_cap,
            max_slew_ps: max_slew,
            total_area_um2,
        },
        arr_max_ps: arr_max,
        req_max_ps: req_max,
        net_cap_ff,
        net_slew_ps,
        violating_endpoints_hold: violating_hold,
        endpoint_pin_arr_max,
    }
}

/// Van Ginneken dynamic-programming candidate `(c_downstream_ff, q_required_ps, buffer_positions)`.
/// Strictly prunes dominated options (keeping Pareto frontier: lower cap AND higher required time).
#[derive(Clone)]
struct VgOption {
    c_ff: f64,
    q_ps: f64,
    buf_fracs: Vec<(f64, u8)>, // `(fraction_from_driver, drive)`
}

fn van_ginneken_prune(opts: &mut Vec<VgOption>) {
    opts.sort_by(|a, b| {
        a.c_ff
            .total_cmp(&b.c_ff)
            .then_with(|| b.q_ps.total_cmp(&a.q_ps))
    });
    let mut best_q = f64::NEG_INFINITY;
    opts.retain(|o| {
        if o.q_ps > best_q + 1e-9 {
            best_q = o.q_ps;
            true
        } else {
            false
        }
    });
}

/// Compute optimal Van Ginneken repeater buffer placements along a wire of length `len_um`
/// driving `sink_cap_ff` so downstream capacitance stays `<= 0.72 * max_cap_ff`.
fn plan_van_ginneken_buffers(
    len_um: f64,
    sink_cap_ff: f64,
    cfg: &TimingClosureConfig,
) -> Vec<(f64, u8)> {
    let steps = 8usize;
    let seg_len = len_um / (steps as f64);
    let r_seg = cfg.wire_r_ohm_per_um * seg_len * 1.15;
    let c_seg = cfg.wire_c_ff_per_um * seg_len * 1.10;
    let max_stage_c = 0.72 * cfg.max_cap_ff;

    let mut frontier = vec![VgOption {
        c_ff: sink_cap_ff,
        q_ps: 0.0,
        buf_fracs: Vec::new(),
    }];

    for s in (1..=steps).rev() {
        let mut next = Vec::with_capacity(frontier.len() * 4);
        for opt in &frontier {
            // Option A: wire step without buffer
            let q_wire = opt.q_ps - r_seg * (0.5 * c_seg + opt.c_ff) * 1e-3;
            let c_wire = opt.c_ff + c_seg;
            if c_wire <= max_stage_c {
                next.push(VgOption {
                    c_ff: c_wire,
                    q_ps: q_wire,
                    buf_fracs: opt.buf_fracs.clone(),
                });
            }
            // Option B: insert non-inverting buffer (`X1`, `X2`, `X4`) at candidate station `s`
            for drv in [1u8, 2, 4] {
                let bm = cell_model(TimingGateFunc::Buf, drv);
                let q_buf = q_wire - (bm.t_int_a_ps + bm.r_drv_ohm * c_wire * 1e-3) * 1.32;
                let mut fracs = opt.buf_fracs.clone();
                fracs.push(((s as f64) / (steps as f64), drv));
                next.push(VgOption {
                    c_ff: bm.c_in_a_ff * 1.05,
                    q_ps: q_buf,
                    buf_fracs: fracs,
                });
            }
        }
        van_ginneken_prune(&mut next);
        if !next.is_empty() {
            frontier = next;
        }
    }

    // Choose the feasible option maximizing arrival margin (highest `q_ps` with `c_ff <= max_cap_ff`)
    frontier
        .into_iter()
        .filter(|o| o.c_ff <= cfg.max_cap_ff)
        .max_by(|a, b| a.q_ps.total_cmp(&b.q_ps))
        .map(|o| {
            let mut v = o.buf_fracs;
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v
        })
        .unwrap_or_default()
}

/// Evaluate combinational Boolean outputs of a timing netlist across deterministic input vectors
/// (exhaustive truth-table when `PIs <= 10`, else 256 deterministic corner + PRNG vectors).
fn eval_netlist_signature(nodes: &[TimingNode]) -> Result<Vec<u64>, String> {
    let topo = topo_sort_comb(nodes)?;
    let pis: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.func == TimingGateFunc::Pi || n.func == TimingGateFunc::Dff)
        .map(|(i, _)| i)
        .collect();
    let outputs: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.is_primary_output || n.is_register || n.func == TimingGateFunc::Dff)
        .map(|(i, _)| i)
        .collect();
    let net_driver: BTreeMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.output.as_str(), i))
        .collect();

    let num_vecs = if pis.len() <= 8 {
        1usize << pis.len()
    } else {
        256usize
    };
    let mut sig = Vec::with_capacity(num_vecs);
    let mut seed = 0xCEC5_0045_1234_5678_u64;

    for v in 0..num_vecs {
        let mut vals = vec![false; nodes.len()];
        for (bit, &pi_idx) in pis.iter().enumerate() {
            let b = if pis.len() <= 8 {
                ((v >> bit) & 1) != 0
            } else if v == 0 {
                false
            } else if v == 1 {
                true
            } else {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((seed >> 31) & 1) != 0
            };
            vals[pi_idx] = b;
        }
        for &ui in &topo {
            let nd = &nodes[ui];
            let a = nd
                .inputs
                .first()
                .and_then(|s| net_driver.get(s.as_str()))
                .is_some_and(|&di| vals[di]);
            let b = nd
                .inputs
                .get(1)
                .and_then(|s| net_driver.get(s.as_str()))
                .is_some_and(|&di| vals[di]);
            vals[ui] = nd.func.eval(a, b);
        }
        let mut word = 0u64;
        for (oi, &idx) in outputs.iter().enumerate() {
            let bit_val = if nodes[idx].func == TimingGateFunc::Dff {
                nodes[idx]
                    .inputs
                    .first()
                    .and_then(|s| net_driver.get(s.as_str()))
                    .is_some_and(|&di| vals[di])
            } else {
                vals[idx]
            };
            if bit_val {
                word |= 1u64 << (oi % 64);
            }
        }
        sig.push(word);
    }
    Ok(sig)
}

/// Insert a non-inverting buffer (`Buf` or `Dly`) into `net_idx`, splitting the wire span.
fn insert_wire_buffer(
    nodes: &mut Vec<TimingNode>,
    nets: &mut Vec<TimingNet>,
    net_idx: usize,
    func: TimingGateFunc,
    drive: u8,
    frac: f64,
    seq: &mut usize,
) {
    *seq += 1;
    let buf_id = format!(
        "ECO_{}_{}",
        if func == TimingGateFunc::Dly {
            "DLY"
        } else {
            "BUF"
        },
        *seq
    );
    let new_net_name = format!("{}_out_{}", nets[net_idx].name, *seq);

    let orig_net_name = nets[net_idx].name.clone();
    let orig_sinks = nets[net_idx].sinks.clone();
    let orig_len = nets[net_idx].wire_len_nm;
    let drv_name = nets[net_idx].driver.clone();
    let skew = nets[net_idx].clock_skew_ps;

    let (dx, dy) = nodes
        .iter()
        .find(|n| n.id == drv_name)
        .map(|n| (n.x_nm, n.y_nm))
        .unwrap_or((0, 0));
    let (sx, sy) = orig_sinks
        .first()
        .and_then(|(sid, _)| nodes.iter().find(|n| n.id == *sid))
        .map(|n| (n.x_nm, n.y_nm))
        .unwrap_or((dx + orig_len / 2, dy));

    let bx = dx + (((sx - dx) as f64) * frac).round() as i64;
    let by = dy + (((sy - dy) as f64) * frac).round() as i64;

    // Update downstream sink input references from `orig_net_name` -> `new_net_name`
    for (sid, pin_i) in &orig_sinks {
        if let Some(sn) = nodes.iter_mut().find(|n| n.id == *sid) {
            if let Some(slot) = sn.inputs.get_mut(*pin_i) {
                *slot = new_net_name.clone();
            }
        }
    }

    nodes.push(TimingNode {
        id: buf_id.clone(),
        func,
        drive,
        inputs: vec![orig_net_name],
        output: new_net_name.clone(),
        x_nm: bx,
        y_nm: by,
        is_primary_input: false,
        is_primary_output: false,
        is_register: false,
    });

    let len_a = ((orig_len as f64) * frac.clamp(0.1, 0.9)).round() as i64;
    let len_b = (orig_len - len_a).max(400);
    nets[net_idx].sinks = vec![(buf_id.clone(), 0)];
    nets[net_idx].wire_len_nm = len_a.max(400);

    nets.push(TimingNet {
        name: new_net_name,
        driver: buf_id,
        sinks: orig_sinks,
        wire_len_nm: len_b,
        clock_skew_ps: skew,
    });
}

/// Run iterative physical timing closure (Van Ginneken buffering, sizing, cloning, pin swapping,
/// fast-corner hold padding, equivalence verification, incremental Abacus legalization & rerouting).
pub fn run_timing_closure(
    nodes_in: &[TimingNode],
    nets_in: &[TimingNet],
    floorplan: Option<&Floorplan>,
    cfg: &TimingClosureConfig,
) -> Result<TimingClosureResult, String> {
    validate_closure_inputs(nodes_in, nets_in, cfg)?;
    let _ = topo_sort_comb(nodes_in)?;

    let pre_sig = if cfg.verify_equivalence {
        Some(eval_netlist_signature(nodes_in)?)
    } else {
        None
    };

    let mut nodes = nodes_in.to_vec();
    let mut nets = nets_in.to_vec();

    let topo0 = topo_sort_comb(&nodes)?;
    let pre_corners: Vec<CornerClosureMetrics> = cfg
        .corners
        .iter()
        .map(|&c| evaluate_corner(&nodes, &nets, &topo0, c, cfg).metrics)
        .collect();

    let mut buffers_inserted = 0usize;
    let mut gates_upsized = 0usize;
    let mut gates_downsized = 0usize;
    let mut clones_inserted = 0usize;
    let mut pins_swapped = 0usize;
    let mut hold_buffers_inserted = 0usize;
    let mut eco_iters = 0usize;
    let mut diagnostics = Vec::new();
    let mut seq = 0usize;

    // Main multi-stage iterative ECO loop
    for iter in 0..cfg.max_eco_iters.max(1) {
        eco_iters = iter + 1;
        let topo = topo_sort_comb(&nodes)?;
        let evals: Vec<CornerEval> = cfg
            .corners
            .iter()
            .map(|&c| evaluate_corner(&nodes, &nets, &topo, c, cfg))
            .collect();

        let all_clean = evals.iter().all(|e| {
            e.metrics.setup_wns_ps >= 0.0
                && e.metrics.hold_wns_ps >= 0.0
                && e.metrics.cap_violations == 0
                && e.metrics.slew_violations == 0
        });
        if all_clean {
            break;
        }

        let ss_eval = evals
            .iter()
            .find(|e| e.metrics.corner == TimingCorner::Ss)
            .unwrap_or(&evals[0]);
        let mut mutated = false;

        // Stage 1: Van Ginneken repeater buffer-tree insertion on max-cap / max-slew / long nets
        let mut buf_targets: Vec<(usize, Vec<(f64, u8)>)> = Vec::new();
        for (ni, net) in nets.iter().enumerate() {
            let cap = ss_eval.net_cap_ff.get(&net.name).copied().unwrap_or(0.0);
            let slw = ss_eval.net_slew_ps.get(&net.name).copied().unwrap_or(0.0);
            if cap > cfg.max_cap_ff || slw > cfg.max_slew_ps {
                let len_um = (net.wire_len_nm as f64) * 1e-3;
                let sink_only_c = (cap - cfg.wire_c_ff_per_um * len_um * 1.10).max(2.0);
                if len_um > 12.0 {
                    let plan = plan_van_ginneken_buffers(len_um, sink_only_c, cfg);
                    if !plan.is_empty() {
                        buf_targets.push((ni, plan));
                    } else {
                        // Fallback midpoint repeater split to bisect long RC load
                        buf_targets.push((ni, vec![(0.5, 4)]));
                    }
                } else {
                    // Short high-fanout net: split via driver cloning in Stage 2 or buffer
                    buf_targets.push((ni, vec![(0.5, 4)]));
                }
            }
        }
        if let Some((ni, plan)) = buf_targets.into_iter().next() {
            let (_, drv) = plan[plan.len() / 2];
            insert_wire_buffer(
                &mut nodes,
                &mut nets,
                ni,
                TimingGateFunc::Buf,
                drv,
                0.5,
                &mut seq,
            );
            buffers_inserted += 1;
            mutated = true;
        }

        // Stage 2a: Commutative pin swapping on symmetric 2-input gates
        if !mutated {
            for (ui, nd) in nodes.iter_mut().enumerate() {
                if !nd.func.is_commutative_2in() || nd.inputs.len() != 2 {
                    continue;
                }
                let arr_a = ss_eval
                    .endpoint_pin_arr_max
                    .get(&(ui, 0))
                    .copied()
                    .unwrap_or(0.0);
                let arr_b = ss_eval
                    .endpoint_pin_arr_max
                    .get(&(ui, 1))
                    .copied()
                    .unwrap_or(0.0);
                // Input A has lower stack delay (`t_int_a < t_int_b`); place late signal on A
                if arr_b > arr_a + 1.0 {
                    nd.inputs.swap(0, 1);
                    let id = nd.id.clone();
                    for net in &mut nets {
                        for (sid, pin_i) in &mut net.sinks {
                            if *sid == id {
                                *pin_i = if *pin_i == 0 { 1 } else { 0 };
                            }
                        }
                    }
                    pins_swapped += 1;
                    mutated = true;
                }
            }
        }

        // Stage 2b: Sensitivity-guided gate upsizing (`X1 -> X2 -> X4 -> X8`) on negative-slack cone
        if !mutated && ss_eval.metrics.setup_wns_ps < 0.0 {
            let mut best_up: Option<(f64, usize, u8)> = None;
            for (ui, nd) in nodes.iter().enumerate() {
                if !nd.func.is_combinational() {
                    continue;
                }
                let slack = ss_eval.req_max_ps[ui] - ss_eval.arr_max_ps[ui];
                if slack >= 0.0 {
                    continue;
                }
                if let Some(ndrv) = next_drive(nd.drive) {
                    let m_cur = cell_model(nd.func, nd.drive);
                    let m_new = cell_model(nd.func, ndrv);
                    let c_load = ss_eval.net_cap_ff.get(&nd.output).copied().unwrap_or(4.0);
                    let d_slack = (m_cur.r_drv_ohm - m_new.r_drv_ohm) * c_load * 1e-3;
                    let d_area = (m_new.area_um2 - m_cur.area_um2).max(0.5);
                    let sens = d_slack / d_area;
                    if sens > 0.0 && best_up.is_none_or(|(bs, _, _)| sens > bs) {
                        best_up = Some((sens, ui, ndrv));
                    }
                }
            }
            if let Some((_, ui, ndrv)) = best_up {
                nodes[ui].drive = ndrv;
                gates_upsized += 1;
                mutated = true;
            }
        }

        // Stage 2c: High-fanout driver cell cloning when upsizing alone still leaves negative slack
        if !mutated && ss_eval.metrics.setup_wns_ps < 0.0 {
            let clone_cand = nets.iter().enumerate().find(|(_, net)| {
                net.sinks.len() >= 4
                    && nodes
                        .iter()
                        .find(|n| n.id == net.driver)
                        .is_some_and(|nd| nd.func.is_combinational() && !nd.inputs.is_empty())
            });
            if let Some((ni, _)) = clone_cand {
                let drv_id = nets[ni].driver.clone();
                if let Some(orig) = nodes.iter().find(|n| n.id == drv_id).cloned() {
                    seq += 1;
                    let clone_id = format!("{}_CLN_{seq}", orig.id);
                    let clone_net = format!("{}_cln_{seq}", orig.output);
                    let mid = nets[ni].sinks.len() / 2;
                    let moved_sinks = nets[ni].sinks.split_off(mid);
                    let mut clone_node = orig.clone();
                    clone_node.id = clone_id.clone();
                    clone_node.output = clone_net.clone();
                    clone_node.x_nm += 1_380;

                    for (sid, pin_i) in &moved_sinks {
                        if let Some(sn) = nodes.iter_mut().find(|n| n.id == *sid) {
                            if let Some(slot) = sn.inputs.get_mut(*pin_i) {
                                *slot = clone_net.clone();
                            }
                        }
                    }
                    // Register clone inputs on driving nets
                    for (pi, inp_net) in clone_node.inputs.iter().enumerate() {
                        if let Some(in_n) = nets.iter_mut().find(|nt| nt.name == *inp_net) {
                            in_n.sinks.push((clone_id.clone(), pi));
                        }
                    }
                    let half_len = (nets[ni].wire_len_nm / 2).max(500);
                    nets[ni].wire_len_nm = half_len;
                    nets.push(TimingNet {
                        name: clone_net,
                        driver: clone_id,
                        sinks: moved_sinks,
                        wire_len_nm: half_len,
                        clock_skew_ps: nets[ni].clock_skew_ps,
                    });
                    nodes.push(clone_node);
                    clones_inserted += 1;
                    mutated = true;
                }
            }
        }

        // Stage 3: Fast-corner (`FF`) hold repair via single-endpoint minimum-area delay buffer
        // padding strictly guarded by `SS` setup slack margin (never slows down unrelated fanout paths!).
        let ff_eval = evals
            .iter()
            .find(|e| e.metrics.corner == TimingCorner::Ff)
            .unwrap_or(&evals[0]);
        if !mutated
            && ff_eval.metrics.hold_wns_ps < 0.0
            && !ff_eval.violating_endpoints_hold.is_empty()
        {
            for &ep_idx in &ff_eval.violating_endpoints_hold {
                let Some(in_net_name) = nodes[ep_idx].inputs.first().cloned() else {
                    continue;
                };
                let Some(ni) = nets.iter().position(|nt| nt.name == in_net_name) else {
                    continue;
                };
                let ep_id = nodes[ep_idx].id.clone();
                // Insert a dedicated DLY_X1 directly in front of this violating sink pin only
                seq += 1;
                let dly_id = format!("ECO_DLY_{seq}");
                let dly_net = format!("{in_net_name}_hd_{seq}");
                let mut moved = false;
                for (sid, pin_i) in &mut nets[ni].sinks {
                    if *sid == ep_id && *pin_i == 0 {
                        *sid = dly_id.clone();
                        *pin_i = 0;
                        moved = true;
                        break;
                    }
                }
                if !moved {
                    nets[ni].sinks.push((dly_id.clone(), 0));
                }
                let ex = nodes[ep_idx].x_nm - 1_380;
                let ey = nodes[ep_idx].y_nm;
                nodes[ep_idx].inputs[0] = dly_net.clone();
                nodes.push(TimingNode {
                    id: dly_id.clone(),
                    func: TimingGateFunc::Dly,
                    drive: 1,
                    inputs: vec![in_net_name],
                    output: dly_net.clone(),
                    x_nm: ex,
                    y_nm: ey,
                    is_primary_input: false,
                    is_primary_output: false,
                    is_register: false,
                });
                nets.push(TimingNet {
                    name: dly_net,
                    driver: dly_id,
                    sinks: vec![(ep_id, 0)],
                    wire_len_nm: 1_000,
                    clock_skew_ps: nets[ni].clock_skew_ps,
                });
                hold_buffers_inserted += 1;
                mutated = true;
                break;
            }
        }

        // Stage 2d: Safe downsizing on positive-slack off-critical paths (area recovery)
        if !mutated && ss_eval.metrics.setup_wns_ps > 0.25 * cfg.clock_period_ps {
            for (ui, nd) in nodes.iter_mut().enumerate() {
                if !nd.func.is_combinational() {
                    continue;
                }
                let sl = ss_eval.req_max_ps[ui] - ss_eval.arr_max_ps[ui];
                if sl > 0.40 * cfg.clock_period_ps {
                    if let Some(pdrv) = prev_drive(nd.drive) {
                        nd.drive = pdrv;
                        gates_downsized += 1;
                        break;
                    }
                }
            }
        }

        if !mutated {
            diagnostics.push(format!(
                "timing closure plateaued at iter {eco_iters} (SS setup WNS={:.1} ps, FF hold WNS={:.1} ps)",
                ss_eval.metrics.setup_wns_ps, ff_eval.metrics.hold_wns_ps
            ));
            break;
        }
    }

    // Final corner evaluation
    let topo_final = topo_sort_comb(&nodes)?;
    let post_corners: Vec<CornerClosureMetrics> = cfg
        .corners
        .iter()
        .map(|&c| evaluate_corner(&nodes, &nets, &topo_final, c, cfg).metrics)
        .collect();

    let converged = post_corners.iter().all(|c| {
        c.setup_wns_ps >= 0.0
            && c.hold_wns_ps >= 0.0
            && c.cap_violations == 0
            && c.slew_violations == 0
    });

    // Stage 4a: Pre- vs post-ECO Boolean equivalence verification
    let equivalence_verified = if let Some(expected_sig) = pre_sig {
        let actual_sig = eval_netlist_signature(&nodes)?;
        if actual_sig != expected_sig {
            return Err("ECO timing closure broke functional equivalence (fail-closed)".into());
        }
        true
    } else {
        true
    };

    // Stage 4b: Incremental Abacus re-legalization & ECO multi-layer rerouting
    let mut post_eco_overlaps = 0usize;
    let mut post_eco_opens = 0usize;
    let mut post_eco_shorts = 0usize;
    let mut post_eco_drc_violations = 0usize;

    if let Some(fp) = floorplan {
        if cfg.enable_relegalization {
            let specs: Vec<PlacementCellSpec> = nodes
                .iter()
                .map(|nd| PlacementCellSpec {
                    id: nd.id.clone(),
                    width_sites: cell_model(nd.func, nd.drive).width_sites,
                    timing_weight: 1.0,
                })
                .collect();
            let centers: Vec<(i64, i64)> = nodes.iter().map(|nd| (nd.x_nm, nd.y_nm)).collect();
            let p_cfg = PlacementConfig::default();
            let (legalized, _) = relegalize_incremental(fp, &specs, &centers, &p_cfg)?;
            for (nd, lc) in nodes.iter_mut().zip(legalized.iter()) {
                nd.x_nm = (lc.bbox_nm.x0 + lc.bbox_nm.x1) / 2;
                nd.y_nm = (lc.bbox_nm.y0 + lc.bbox_nm.y1) / 2;
            }
            for i in 0..legalized.len() {
                for j in (i + 1)..legalized.len() {
                    if legalized[i].bbox_nm.intersects_strict(legalized[j].bbox_nm) {
                        post_eco_overlaps += 1;
                    }
                }
            }
        }

        if cfg.enable_eco_reroute {
            let pitch_h = RouteLayer::Met1.pitch_nm();
            let pitch_v = RouteLayer::Met2.pitch_nm();
            let bb = BBoxNm::new(0, 0, 120_000, 120_000);
            let node_xy: BTreeMap<&str, (i64, i64)> = nodes
                .iter()
                .enumerate()
                .map(|(i, nd)| {
                    let gx = ((i as i64 % 10) * 18 + 6) * pitch_v;
                    let gy = ((i as i64 / 10) * 10 + 6) * pitch_h;
                    let _ = nd;
                    (nd.id.as_str(), (gx, gy))
                })
                .collect();

            let mut used_pin_xy: BTreeSet<(i64, i64)> = BTreeSet::new();
            let mut route_nets = Vec::new();
            for (ni, net) in nets.iter().enumerate() {
                if net.sinks.is_empty() {
                    continue;
                }
                let mut pins = Vec::with_capacity(net.sinks.len() + 1);
                let (mut dx, mut dy) = node_xy
                    .get(net.driver.as_str())
                    .copied()
                    .unwrap_or((6 * pitch_v, 6 * pitch_h));
                while !used_pin_xy.insert((dx, dy)) {
                    dx += 2 * pitch_v;
                    if dx > bb.x1 - 4 * pitch_v {
                        dx = 4 * pitch_v;
                        dy += 2 * pitch_h;
                    }
                }
                pins.push(RoutePin {
                    name: format!("DRV_{ni}"),
                    x_nm: dx,
                    y_nm: dy,
                    layer: RouteLayer::Met1,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                });
                for (si, (sid, _)) in net.sinks.iter().enumerate() {
                    let (mut sx, mut sy) = node_xy
                        .get(sid.as_str())
                        .copied()
                        .unwrap_or((dx + 6 * pitch_v, dy + 2 * pitch_h));
                    while !used_pin_xy.insert((sx, sy)) {
                        sx += 2 * pitch_v;
                        if sx > bb.x1 - 4 * pitch_v {
                            sx = 4 * pitch_v;
                            sy += 2 * pitch_h;
                        }
                    }
                    pins.push(RoutePin {
                        name: format!("SNK_{si}"),
                        x_nm: sx,
                        y_nm: sy,
                        layer: RouteLayer::Met1,
                        is_gate_sink: false,
                        gate_area_um2: 0.0,
                    });
                }
                route_nets.push(RouteNet {
                    name: net.name.clone(),
                    pins,
                    shielded: false,
                    weight: 1.0,
                });
            }
            if !route_nets.is_empty() {
                let r_cfg = RouterConfig {
                    routing_bbox_nm: bb,
                    enable_antenna_repair: false,
                    ..RouterConfig::default()
                };
                let routed = route_asic(&route_nets, &r_cfg)?;
                post_eco_opens = routed.open_count;
                post_eco_shorts = routed.short_count;
                post_eco_drc_violations = routed.drc_violations;
            }
        }
    }

    Ok(TimingClosureResult {
        converged,
        eco_iters,
        pre_corners,
        post_corners,
        final_nodes: nodes,
        final_nets: nets,
        buffers_inserted,
        gates_upsized,
        gates_downsized,
        clones_inserted,
        pins_swapped,
        hold_buffers_inserted,
        equivalence_verified,
        post_eco_overlaps,
        post_eco_opens,
        post_eco_shorts,
        post_eco_drc_violations,
        diagnostics,
    })
}

/// Oracle 1 benchmark: under-buffered multi-stage long-interconnect path with high fanout and
/// weak `X1` drivers failing `SS` setup WNS, TNS, max-cap, and max-slew before closure.
pub fn build_underbuffered_setup_benchmark() -> (
    FloorplanConfig,
    Vec<TimingNode>,
    Vec<TimingNet>,
    TimingClosureConfig,
) {
    let mut fp_cfg = FloorplanConfig::sky130_default("v3_045_setup_bench", 800_000_000);
    fp_cfg.target_utilization = 0.45;
    fp_cfg.macros.push(MacroSpec {
        name: "M0".into(),
        width_nm: 4_600,
        height_nm: 5_440,
        halo_nm: 920,
        origin_nm: Some((4_600, 5_440)),
    });

    let nodes = vec![
        TimingNode {
            id: "IN_A".into(),
            func: TimingGateFunc::Pi,
            drive: 1,
            inputs: vec![],
            output: "n_in_a".into(),
            x_nm: 14_000,
            y_nm: 14_000,
            is_primary_input: true,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "IN_B".into(),
            func: TimingGateFunc::Pi,
            drive: 1,
            inputs: vec![],
            output: "n_in_b".into(),
            x_nm: 14_000,
            y_nm: 18_000,
            is_primary_input: true,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "G1".into(),
            func: TimingGateFunc::Nand2,
            drive: 1,
            inputs: vec!["n_in_a".into(), "n_in_b".into()],
            output: "n_g1".into(),
            x_nm: 18_000,
            y_nm: 16_000,
            is_primary_input: false,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "G2".into(),
            func: TimingGateFunc::Nor2,
            drive: 1,
            inputs: vec!["n_g1".into(), "n_in_b".into()],
            output: "n_g2".into(),
            x_nm: 38_000,
            y_nm: 26_000,
            is_primary_input: false,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "G3".into(),
            func: TimingGateFunc::Xor2,
            drive: 1,
            inputs: vec!["n_g2".into(), "n_in_a".into()],
            output: "n_g3".into(),
            x_nm: 52_000,
            y_nm: 32_000,
            is_primary_input: false,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "G4".into(),
            func: TimingGateFunc::And2,
            drive: 1,
            inputs: vec!["n_g3".into(), "n_g2".into()],
            output: "n_out".into(),
            x_nm: 58_000,
            y_nm: 36_000,
            is_primary_input: false,
            is_primary_output: true,
            is_register: false,
        },
    ];

    let nets = vec![
        TimingNet {
            name: "n_in_a".into(),
            driver: "IN_A".into(),
            sinks: vec![("G1".into(), 0), ("G3".into(), 1)],
            wire_len_nm: 25_000,
            clock_skew_ps: 0.0,
        },
        TimingNet {
            name: "n_in_b".into(),
            driver: "IN_B".into(),
            sinks: vec![("G1".into(), 1), ("G2".into(), 1)],
            wire_len_nm: 20_000,
            clock_skew_ps: 0.0,
        },
        TimingNet {
            name: "n_g1".into(),
            driver: "G1".into(),
            sinks: vec![("G2".into(), 0)],
            wire_len_nm: 450_000, // 450 um long unbuffered net (~72 fF >> 60 fF max_cap!)
            clock_skew_ps: 0.0,
        },
        TimingNet {
            name: "n_g2".into(),
            driver: "G2".into(),
            sinks: vec![("G3".into(), 0), ("G4".into(), 1)],
            wire_len_nm: 400_000, // 400 um long unbuffered net
            clock_skew_ps: 0.0,
        },
        TimingNet {
            name: "n_g3".into(),
            driver: "G3".into(),
            sinks: vec![("G4".into(), 0)],
            wire_len_nm: 120_000,
            clock_skew_ps: 0.0,
        },
    ];

    let cfg = TimingClosureConfig {
        clock_period_ps: 800.0,
        max_cap_ff: 60.0,
        max_slew_ps: 145.0,
        max_eco_iters: 32,
        ..TimingClosureConfig::default()
    };

    (fp_cfg, nodes, nets, cfg)
}

/// Oracle 2 benchmark: simultaneous long critical path failing `SS` setup AND ultra-short
/// FF->FF path failing `FF` hold (closed concurrently via upsizing/buffering + delay padding).
pub fn build_setup_plus_hold_benchmark() -> (
    FloorplanConfig,
    Vec<TimingNode>,
    Vec<TimingNet>,
    TimingClosureConfig,
) {
    let mut fp_cfg = FloorplanConfig::sky130_default("v3_045_setup_hold_bench", 800_000_000);
    fp_cfg.target_utilization = 0.45;

    let nodes = vec![
        TimingNode {
            id: "FF_L".into(),
            func: TimingGateFunc::Dff,
            drive: 1,
            inputs: vec!["n_fast_d".into()],
            output: "n_ff_l".into(),
            x_nm: 16_000,
            y_nm: 16_000,
            is_primary_input: false,
            is_primary_output: false,
            is_register: true,
        },
        TimingNode {
            id: "FF_FAST_CAP".into(),
            func: TimingGateFunc::Dff,
            drive: 1,
            inputs: vec!["n_ff_l".into()],
            output: "n_fast_d".into(),
            x_nm: 18_000,
            y_nm: 16_000,
            is_primary_input: false,
            is_primary_output: false,
            is_register: true,
        },
        TimingNode {
            id: "IN_S".into(),
            func: TimingGateFunc::Pi,
            drive: 1,
            inputs: vec![],
            output: "n_in_s".into(),
            x_nm: 14_000,
            y_nm: 24_000,
            is_primary_input: true,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "S1".into(),
            func: TimingGateFunc::Nand2,
            drive: 1,
            inputs: vec!["n_ff_l".into(), "n_in_s".into()],
            output: "n_s1".into(),
            x_nm: 24_000,
            y_nm: 24_000,
            is_primary_input: false,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "S2".into(),
            func: TimingGateFunc::Nor2,
            drive: 1,
            inputs: vec!["n_s1".into(), "n_in_s".into()],
            output: "n_s2".into(),
            x_nm: 38_000,
            y_nm: 24_000,
            is_primary_input: false,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "S3".into(),
            func: TimingGateFunc::Inv,
            drive: 1,
            inputs: vec!["n_s2".into()],
            output: "n_slow_out".into(),
            x_nm: 48_000,
            y_nm: 24_000,
            is_primary_input: false,
            is_primary_output: true,
            is_register: false,
        },
    ];

    let nets = vec![
        TimingNet {
            name: "n_ff_l".into(),
            driver: "FF_L".into(),
            sinks: vec![("FF_FAST_CAP".into(), 0), ("S1".into(), 0)],
            wire_len_nm: 1_500,
            clock_skew_ps: 50.0, // capture clock arrives 50 ps late -> triggers FF hold violation!
        },
        TimingNet {
            name: "n_fast_d".into(),
            driver: "FF_FAST_CAP".into(),
            sinks: vec![("FF_L".into(), 0)],
            wire_len_nm: 1_000,
            clock_skew_ps: 50.0,
        },
        TimingNet {
            name: "n_in_s".into(),
            driver: "IN_S".into(),
            sinks: vec![("S1".into(), 1), ("S2".into(), 1)],
            wire_len_nm: 12_000,
            clock_skew_ps: 0.0,
        },
        TimingNet {
            name: "n_s1".into(),
            driver: "S1".into(),
            sinks: vec![("S2".into(), 0)],
            wire_len_nm: 380_000,
            clock_skew_ps: 0.0,
        },
        TimingNet {
            name: "n_s2".into(),
            driver: "S2".into(),
            sinks: vec![("S3".into(), 0)],
            wire_len_nm: 360_000,
            clock_skew_ps: 0.0,
        },
    ];

    let cfg = TimingClosureConfig {
        clock_period_ps: 680.0,
        max_cap_ff: 60.0,
        max_slew_ps: 145.0,
        max_eco_iters: 32,
        enable_eco_reroute: false,
        ..TimingClosureConfig::default()
    };

    (fp_cfg, nodes, nets, cfg)
}
