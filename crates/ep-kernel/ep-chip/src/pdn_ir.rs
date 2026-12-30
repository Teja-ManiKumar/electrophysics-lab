//! Sparse resistive-mesh static & dynamic PDN IR-drop and electromigration signoff engine
//! (TODO V3-042).
//!
//! Assembles the exact nodal conductance matrix `G_pdn * v(t) = i_cell(t)` across `Met1`
//! standard-cell rails, `Met4` vertical stripes, `Met5` horizontal straps, and via-pillar
//! stacks using `ep_circuit::sparse::{SparseTripletBuilder, SparseLuFactor}` with exact
//! Dirichlet pad boundary elimination and iterative refinement.
//!
//! Guarantees:
//! - Exact KCL current conservation at voltage-source bumps/pads (`rel_err < 1e-9`).
//! - Exact segment current density `J_seg = |I_seg| / (w_seg * t_metal)` feeding Track 3 Black EM.
//! - Worst-case IR drop `dV_IR = max_k(Vdd - v_vdd,k + v_vss,k)` feeding Track 4 STA derating.

use crate::floorplan::{Floorplan, PdnLayer, PdnMesh, PowerNet};
use crate::power::{InstancePowerTap, IrStaDerating};
use ep_circuit::netlist::{Element, ElementKind, Netlist};
use ep_circuit::sparse::{SparseCscMatrix, SparseLuFactor, SparseTripletBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

const KB_EV_PER_K: f64 = 8.617_333_262e-5;

/// Signoff thresholds and operating conditions for PDN IR-drop & EM analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnSignoffConfig {
    /// Nominal supply voltage `V_dd` (`V`, SKY130A nominal = `1.8 V`).
    pub vdd_v: f64,
    /// Maximum allowed combined static/dynamic IR drop (`V`, e.g. 5% of `1.8 V` = `0.09 V`).
    pub max_allowed_ir_drop_v: f64,
    /// Maximum allowed RMS/DC interconnect current density (`A/cm^2`, SKY130A Al/Cu guideline `2e5 A/cm^2`).
    pub max_allowed_j_a_per_cm2: f64,
    /// Operating junction/interconnect temperature (`K`, default `358.15 K` = `85 °C`).
    pub temp_k: f64,
    /// Black's EM prefactor `A` (`hours * (A/cm^2)^n`).
    pub em_a_hours: f64,
    /// Black's EM current-density exponent `n` (`2.0` for Al/Cu lines).
    pub em_n: f64,
    /// Black's EM activation energy `E_a` (`eV`, `0.70 eV` for Al-Cu / `0.90 eV` for Cu).
    pub em_ea_ev: f64,
    /// Blech critical product `(J*L)_crit` (`A/cm`, `3000 A/cm` for Cu / `1500 A/cm` for Al).
    pub blech_crit_a_per_cm: f64,
    /// Transistor threshold voltage `V_th` (`V`) for alpha-power STA derating (`0.45 V` SKY130A).
    pub sta_vth_v: f64,
    /// Velocity-saturation alpha exponent for alpha-power STA derating (`1.3`).
    pub sta_alpha: f64,
    /// Clock period (`ps`) for dynamic transient IR-drop sweep.
    pub clock_period_ps: f64,
    /// Number of uniform time samples across `[0, clock_period_ps]` for dynamic IR-drop (`>= 2`).
    pub dynamic_time_steps: usize,
}

impl Default for PdnSignoffConfig {
    fn default() -> Self {
        Self {
            vdd_v: 1.8,
            max_allowed_ir_drop_v: 0.09,
            max_allowed_j_a_per_cm2: 2.0e5,
            temp_k: 358.15,
            em_a_hours: 1.0e8,
            em_n: 2.0,
            em_ea_ev: 0.70,
            blech_crit_a_per_cm: 1500.0,
            sta_vth_v: 0.45,
            sta_alpha: 1.3,
            clock_period_ps: 10_000.0,
            dynamic_time_steps: 11,
        }
    }
}

/// A discrete electrical node in one power rail (`VDD` or `VSS`) resistive mesh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnNode {
    pub id: usize,
    pub net: PowerNet,
    pub layer: PdnLayer,
    pub x_nm: i64,
    pub y_nm: i64,
    pub is_pad: bool,
}

/// A resistor branch (metal stripe segment or vertical via pillar) in the PDN mesh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnBranch {
    pub id: usize,
    pub net: PowerNet,
    pub layer: PdnLayer,
    pub is_via: bool,
    pub n0: usize,
    pub n1: usize,
    pub x0_nm: i64,
    pub y0_nm: i64,
    pub x1_nm: i64,
    pub y1_nm: i64,
    pub width_nm: f64,
    pub thickness_nm: f64,
    pub length_nm: f64,
    pub resistance_ohm: f64,
}

/// Internal extracted resistive network for one polarity (`VDD` or `VSS`).
#[derive(Debug, Clone)]
pub struct SingleNetPdnGraph {
    pub net: PowerNet,
    pub nodes: Vec<PdnNode>,
    pub branches: Vec<PdnBranch>,
    pub pad_node_ids: Vec<usize>,
    /// Mapping from cell tap index to the `Met1` node index where it attaches.
    pub tap_node_ids: Vec<usize>,
}

/// Per-instance solved IR-drop telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceIrResult {
    pub instance_name: String,
    pub x_nm: i64,
    pub y_nm: i64,
    pub vdd_node_v: f64,
    pub vss_node_v: f64,
    pub vdd_drop_v: f64,
    pub vss_bounce_v: f64,
    pub total_ir_drop_v: f64,
    pub static_current_a: f64,
    pub peak_dynamic_ir_drop_v: f64,
}

/// Peak electromigration segment telemetry feeding Track 3 reliability.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentEmTelemetry {
    pub branch_id: usize,
    pub net: PowerNet,
    pub layer: PdnLayer,
    pub is_via: bool,
    pub x0_nm: i64,
    pub y0_nm: i64,
    pub x1_nm: i64,
    pub y1_nm: i64,
    pub current_a: f64,
    pub j_a_per_m2: f64,
    pub j_a_per_cm2: f64,
    pub length_um: f64,
    /// `None` if Blech-immortal (`J*L < (J*L)_crit`), else finite Black EM MTTF in hours.
    pub black_mttf_hours: Option<f64>,
    pub exceeds_em_limit: bool,
}

/// Single time-step sample in the dynamic IR-drop waveform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicIrSample {
    pub time_ps: f64,
    pub total_cell_current_a: f64,
    pub total_vdd_pad_current_a: f64,
    pub total_vss_pad_current_a: f64,
    pub kcl_rel_err_vdd: f64,
    pub kcl_rel_err_vss: f64,
    pub worst_ir_drop_v: f64,
    pub hotspot_instance: String,
    pub hotspot_xy_nm: (i64, i64),
}

/// Complete PDN static/dynamic IR-drop, KCL conservation, EM, and STA derating signoff report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnIrSignoffReport {
    pub design_name: String,
    pub vdd_nominal_v: f64,
    pub vdd_node_count: usize,
    pub vss_node_count: usize,
    pub total_branches: usize,
    pub total_static_cell_current_a: f64,
    pub total_static_vdd_pad_current_a: f64,
    pub total_static_vss_pad_current_a: f64,
    pub static_kcl_rel_err_vdd: f64,
    pub static_kcl_rel_err_vss: f64,
    pub max_static_ir_drop_v: f64,
    pub max_dynamic_ir_drop_v: f64,
    pub static_hotspot_instance: String,
    pub static_hotspot_xy_nm: (i64, i64),
    pub dynamic_hotspot_instance: String,
    pub dynamic_hotspot_xy_nm: (i64, i64),
    pub peak_em_segment: SegmentEmTelemetry,
    pub em_violation_count: usize,
    pub sta_derating: IrStaDerating,
    pub ir_signoff_pass: bool,
    pub em_signoff_pass: bool,
    pub signoff_pass: bool,
    pub instance_results: Vec<InstanceIrResult>,
    pub dynamic_waveform: Vec<DynamicIrSample>,
}

/// Generate evenly distributed representative `InstancePowerTap`s across all usable standard-cell
/// row segments in `fp`, scaled to a requested total core static current (`total_static_current_a`).
pub fn generate_uniform_cell_taps(
    fp: &Floorplan,
    taps_per_row: usize,
    total_static_current_a: f64,
    dynamic_peak_multiplier: f64,
) -> Result<Vec<InstancePowerTap>, String> {
    if taps_per_row == 0 || !total_static_current_a.is_finite() || total_static_current_a <= 0.0 {
        return Err("taps_per_row and total_static_current_a must be positive".into());
    }
    if !dynamic_peak_multiplier.is_finite() || dynamic_peak_multiplier < 1.0 {
        return Err("dynamic_peak_multiplier must be >= 1.0".into());
    }

    let mut coords: Vec<(usize, i64, i64)> = Vec::new();
    for row in &fp.rows {
        let y_mid = (row.y0_nm + row.y1_nm) / 2;
        for &(sx0, sx1) in &row.segments_nm {
            let span = sx1 - sx0;
            if span <= 0 {
                continue;
            }
            for k in 0..taps_per_row {
                let x = sx0 + (span * ((k as i64) * 2 + 1)) / ((taps_per_row as i64) * 2);
                coords.push((row.row_index, x, y_mid));
            }
        }
    }
    if coords.is_empty() {
        return Err("floorplan has no usable row segments for cell power taps".into());
    }
    let per_tap = total_static_current_a / (coords.len() as f64);
    let leak = per_tap * 0.10;
    let avg_dyn = per_tap * 0.90;
    let peak_dyn = avg_dyn * dynamic_peak_multiplier;

    Ok(coords
        .into_iter()
        .enumerate()
        .map(|(idx, (r, x, y))| InstancePowerTap {
            instance_name: format!("U_r{r}_c{idx}"),
            x_nm: x,
            y_nm: y,
            leakage_current_a: leak,
            avg_switching_current_a: avg_dyn,
            peak_switching_current_a: peak_dyn,
            peak_time_ps: 2500.0,
            pulse_sigma_ps: 600.0,
        })
        .collect())
}

/// Extract the discrete resistive network for a single power rail (`VDD` or `VSS`).
pub fn extract_single_net_pdn_graph(
    mesh: &PdnMesh,
    taps: &[InstancePowerTap],
    net: PowerNet,
) -> Result<SingleNetPdnGraph, String> {
    let mut node_map: BTreeMap<(PdnLayer, i64, i64), usize> = BTreeMap::new();
    let mut nodes: Vec<PdnNode> = Vec::new();

    let mut get_or_insert = |layer: PdnLayer, x_nm: i64, y_nm: i64, is_pad: bool| -> usize {
        if let Some(&id) = node_map.get(&(layer, x_nm, y_nm)) {
            if is_pad {
                nodes[id].is_pad = true;
            }
            id
        } else {
            let id = nodes.len();
            nodes.push(PdnNode {
                id,
                net,
                layer,
                x_nm,
                y_nm,
                is_pad,
            });
            node_map.insert((layer, x_nm, y_nm), id);
            id
        }
    };

    // Collect stripes of this polarity
    let net_stripes: Vec<&crate::floorplan::PdnStripe> =
        mesh.stripes.iter().filter(|s| s.net == net).collect();
    if net_stripes.is_empty() {
        return Err(format!("PDN mesh contains no stripes for {:?}", net));
    }

    // Track node coordinates that lie on each stripe (by stripe index in `net_stripes`)
    let mut stripe_points: Vec<Vec<(i64, i64)>> = vec![Vec::new(); net_stripes.len()];
    for (si, s) in net_stripes.iter().enumerate() {
        if s.is_horizontal {
            let cy = (s.bbox_nm.y0 + s.bbox_nm.y1) / 2;
            stripe_points[si].push((s.bbox_nm.x0, cy));
            stripe_points[si].push((s.bbox_nm.x1, cy));
            get_or_insert(s.layer, s.bbox_nm.x0, cy, false);
            get_or_insert(s.layer, s.bbox_nm.x1, cy, false);
        } else {
            let cx = (s.bbox_nm.x0 + s.bbox_nm.x1) / 2;
            stripe_points[si].push((cx, s.bbox_nm.y0));
            stripe_points[si].push((cx, s.bbox_nm.y1));
            get_or_insert(s.layer, cx, s.bbox_nm.y0, false);
            get_or_insert(s.layer, cx, s.bbox_nm.y1, false);
        }
    }

    // Helper to snap a `(layer, x, y)` onto the closest matching stripe of `layer`
    let attach_to_stripe = |layer: PdnLayer,
                            x: i64,
                            y: i64,
                            stripe_points: &mut [Vec<(i64, i64)>]|
     -> Result<(i64, i64), String> {
        let mut best: Option<(i64, usize, i64, i64)> = None;
        for (si, s) in net_stripes.iter().enumerate() {
            if s.layer != layer {
                continue;
            }
            let (px, py, dist) = if s.is_horizontal {
                let cy = (s.bbox_nm.y0 + s.bbox_nm.y1) / 2;
                let cx = x.clamp(s.bbox_nm.x0, s.bbox_nm.x1);
                (cx, cy, (y - cy).abs() + (x - cx).abs())
            } else {
                let cx = (s.bbox_nm.x0 + s.bbox_nm.x1) / 2;
                let cy = y.clamp(s.bbox_nm.y0, s.bbox_nm.y1);
                (cx, cy, (x - cx).abs() + (y - cy).abs())
            };
            if best.is_none_or(|(bd, _, _, _)| dist < bd) {
                best = Some((dist, si, px, py));
            }
        }
        let (_, si, px, py) = best
            .ok_or_else(|| format!("no PDN stripe on {:?} for {:?} at ({x}, {y})", layer, net))?;
        stripe_points[si].push((px, py));
        Ok((px, py))
    };

    // 1. Register via pillars on both lower and upper stripes
    let mut via_pairs: Vec<(usize, usize, PdnLayer, i64, i64, f64, usize)> = Vec::new();
    for vp in mesh.via_pillars.iter().filter(|v| v.net == net) {
        let (lx, ly) = attach_to_stripe(vp.lower_layer, vp.x_nm, vp.y_nm, &mut stripe_points)?;
        let (ux, uy) = attach_to_stripe(vp.upper_layer, vp.x_nm, vp.y_nm, &mut stripe_points)?;
        let n_lo = get_or_insert(vp.lower_layer, lx, ly, false);
        let n_hi = get_or_insert(vp.upper_layer, ux, uy, false);
        via_pairs.push((
            n_lo,
            n_hi,
            vp.upper_layer,
            ux,
            uy,
            vp.resistance_ohm,
            vp.cuts,
        ));
    }

    // 2. Register voltage-source power pads
    let mut pad_node_ids = Vec::new();
    for pad in mesh.power_pads.iter().filter(|p| p.net == net) {
        let (px, py) = attach_to_stripe(pad.layer, pad.x_nm, pad.y_nm, &mut stripe_points)?;
        let nid = get_or_insert(pad.layer, px, py, true);
        if !pad_node_ids.contains(&nid) {
            pad_node_ids.push(nid);
        }
    }
    if pad_node_ids.is_empty() {
        return Err(format!("no voltage-source pads found for {:?}", net));
    }

    // 3. Register cell power taps onto nearest Met1 rail of this net
    let mut tap_node_ids = Vec::with_capacity(taps.len());
    for tap in taps {
        let (px, py) = attach_to_stripe(PdnLayer::Met1, tap.x_nm, tap.y_nm, &mut stripe_points)?;
        let nid = get_or_insert(PdnLayer::Met1, px, py, false);
        tap_node_ids.push(nid);
    }

    // 4. Emit metal resistor segments along every stripe
    let mut branches: Vec<PdnBranch> = Vec::new();
    for (si, s) in net_stripes.iter().enumerate() {
        let pts = &mut stripe_points[si];
        if s.is_horizontal {
            pts.sort_by_key(|&(x, y)| (x, y));
        } else {
            pts.sort_by_key(|&(x, y)| (y, x));
        }
        pts.dedup();
        let r_sheet = s.layer.sky130_sheet_r_ohm_per_sq();
        let thickness = s.layer.sky130_thickness_nm();
        let width = s.width_nm as f64;

        for w in pts.windows(2) {
            let (x0, y0) = w[0];
            let (x1, y1) = w[1];
            let len_nm = ((x1 - x0).abs() + (y1 - y0).abs()) as f64;
            if len_nm <= 0.0 {
                continue;
            }
            let n0 = node_map[&(s.layer, x0, y0)];
            let n1 = node_map[&(s.layer, x1, y1)];
            if n0 == n1 {
                continue;
            }
            let r_ohm = (r_sheet * (len_nm / width)).max(1e-9);
            branches.push(PdnBranch {
                id: branches.len(),
                net,
                layer: s.layer,
                is_via: false,
                n0,
                n1,
                x0_nm: x0,
                y0_nm: y0,
                x1_nm: x1,
                y1_nm: y1,
                width_nm: width,
                thickness_nm: thickness,
                length_nm: len_nm,
                resistance_ohm: r_ohm,
            });
        }
    }

    // 5. Emit vertical via-pillar resistor branches with physical SKY130A cut cross-sections
    for (n_lo, n_hi, upper_layer, ux, uy, r_ohm, cuts) in via_pairs {
        if n_lo == n_hi {
            continue;
        }
        let cut_side_nm = match upper_layer {
            PdnLayer::Met5 => 800.0, // SKY130A Via4 exact 800x800 nm cut
            _ => 200.0,              // SKY130A Via1/Via2/Via3 pillar cut
        };
        let eff_side_nm = cut_side_nm * (cuts.max(1) as f64).sqrt();
        let eff_w_nm = eff_side_nm;
        let eff_t_nm = eff_side_nm;
        branches.push(PdnBranch {
            id: branches.len(),
            net,
            layer: upper_layer,
            is_via: true,
            n0: n_lo,
            n1: n_hi,
            x0_nm: ux,
            y0_nm: uy,
            x1_nm: ux,
            y1_nm: uy,
            width_nm: eff_w_nm,
            thickness_nm: eff_t_nm,
            length_nm: 1_000.0,
            resistance_ohm: r_ohm.max(1e-9),
        });
    }

    // Fail-closed connectivity check: verify every tap node is electrically reachable from a pad
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for b in &branches {
        adj[b.n0].push(b.n1);
        adj[b.n1].push(b.n0);
    }
    let mut visited = vec![false; nodes.len()];
    let mut queue = VecDeque::new();
    for &pid in &pad_node_ids {
        visited[pid] = true;
        queue.push_back(pid);
    }
    while let Some(u) = queue.pop_front() {
        for &v in &adj[u] {
            if !visited[v] {
                visited[v] = true;
                queue.push_back(v);
            }
        }
    }
    for (idx, &tid) in tap_node_ids.iter().enumerate() {
        if !visited[tid] {
            return Err(format!(
                "floating power island: instance '{}' ({:?} node #{tid} at ({}, {})) is disconnected from all power pads",
                taps[idx].instance_name, net, nodes[tid].x_nm, nodes[tid].y_nm
            ));
        }
    }

    Ok(SingleNetPdnGraph {
        net,
        nodes,
        branches,
        pad_node_ids,
        tap_node_ids,
    })
}

struct FactorizedNetSolver {
    pad_voltage_v: f64,
    num_nodes: usize,
    /// `node_to_free[nid] = Some(idx)` if free unknown, `None` if Dirichlet pad or unreached node.
    node_to_free: Vec<Option<usize>>,
    free_to_node: Vec<usize>,
    g_csc: SparseCscMatrix,
    lu: SparseLuFactor,
    dirichlet_rhs: Vec<f64>,
    /// Precomputed `(free_row, conductance)` entries for exact pad current extraction.
    pad_links: Vec<(usize, f64)>,
}

impl FactorizedNetSolver {
    fn build(graph: &SingleNetPdnGraph, pad_voltage_v: f64) -> Result<Self, String> {
        // BFS from pads so only pad-connected free nodes enter the conductance matrix
        let n_all = graph.nodes.len();
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n_all];
        for b in &graph.branches {
            adj[b.n0].push(b.n1);
            adj[b.n1].push(b.n0);
        }
        let mut reachable = vec![false; n_all];
        let mut queue = VecDeque::new();
        for &pid in &graph.pad_node_ids {
            reachable[pid] = true;
            queue.push_back(pid);
        }
        while let Some(u) = queue.pop_front() {
            for &v in &adj[u] {
                if !reachable[v] {
                    reachable[v] = true;
                    queue.push_back(v);
                }
            }
        }

        let mut node_to_free = vec![None; n_all];
        let mut free_to_node = Vec::new();
        for (nid, node) in graph.nodes.iter().enumerate() {
            if reachable[nid] && !node.is_pad {
                node_to_free[nid] = Some(free_to_node.len());
                free_to_node.push(nid);
            }
        }

        let m = free_to_node.len();
        let mut builder = SparseTripletBuilder::with_capacity(m, graph.branches.len() * 4 + m);
        let mut dirichlet_rhs = vec![0.0_f64; m];
        let mut pad_links = Vec::new();

        for b in &graph.branches {
            if !reachable[b.n0] || !reachable[b.n1] {
                continue;
            }
            let g = 1.0 / b.resistance_ohm;
            match (node_to_free[b.n0], node_to_free[b.n1]) {
                (Some(u), Some(v)) => {
                    builder.add(u, u, g);
                    builder.add(v, v, g);
                    builder.add(u, v, -g);
                    builder.add(v, u, -g);
                }
                (Some(u), None) => {
                    builder.add(u, u, g);
                    dirichlet_rhs[u] += g * pad_voltage_v;
                    pad_links.push((u, g));
                }
                (None, Some(v)) => {
                    builder.add(v, v, g);
                    dirichlet_rhs[v] += g * pad_voltage_v;
                    pad_links.push((v, g));
                }
                (None, None) => {}
            }
        }

        let g_csc = builder.to_csc();
        let lu = SparseLuFactor::factorize(&g_csc);

        Ok(Self {
            pad_voltage_v,
            num_nodes: n_all,
            node_to_free,
            free_to_node,
            g_csc,
            lu,
            dirichlet_rhs,
            pad_links,
        })
    }

    /// Solve nodal voltages for a given per-tap current vector (`> 0` = current flowing from `VDD`
    /// to `VSS` through each instance). Returns `(all_node_voltages, total_pad_current_a)`.
    fn solve_currents(
        &self,
        graph: &SingleNetPdnGraph,
        tap_currents_a: &[f64],
    ) -> Result<(Vec<f64>, f64), String> {
        let m = self.free_to_node.len();
        let mut rhs = self.dirichlet_rhs.clone();
        let sign = match graph.net {
            // VDD: current exits the VDD mesh into the cell -> -I on RHS
            PowerNet::Vdd => -1.0,
            // VSS: current enters the VSS mesh from the cell -> +I on RHS
            PowerNet::Vss => 1.0,
        };
        for (&tid, &i_a) in graph.tap_node_ids.iter().zip(tap_currents_a.iter()) {
            if let Some(row) = self.node_to_free[tid] {
                rhs[row] += sign * i_a;
            }
        }

        let v_free = if m == 0 {
            Vec::new()
        } else {
            self.lu
                .solve_refined(&self.g_csc, &rhs, 3)
                .map_err(|e| format!("PDN sparse solve failed on {:?}: {e}", graph.net))?
        };

        let mut v_all = vec![self.pad_voltage_v; self.num_nodes];
        for (row, &nid) in self.free_to_node.iter().enumerate() {
            v_all[nid] = v_free[row];
        }

        // Exact current entering/exiting voltage-source pads (positive magnitude)
        let mut pad_current_a = 0.0_f64;
        for &(row, g) in &self.pad_links {
            match graph.net {
                PowerNet::Vdd => pad_current_a += g * (self.pad_voltage_v - v_free[row]),
                PowerNet::Vss => pad_current_a += g * (v_free[row] - self.pad_voltage_v),
            }
        }
        // Any tap landed directly on a pad node draws straight from the pad
        for (&tid, &i_a) in graph.tap_node_ids.iter().zip(tap_currents_a.iter()) {
            if self.node_to_free[tid].is_none() {
                pad_current_a += i_a;
            }
        }

        Ok((v_all, pad_current_a))
    }
}

fn compute_black_em_mttf_hours(
    j_a_per_cm2: f64,
    length_um: f64,
    cfg: &PdnSignoffConfig,
) -> Option<f64> {
    if !j_a_per_cm2.is_finite() || j_a_per_cm2 <= 0.0 || !length_um.is_finite() || length_um <= 0.0
    {
        return None;
    }
    let jl = j_a_per_cm2 * (length_um * 1e-4);
    if jl < cfg.blech_crit_a_per_cm {
        return None;
    }
    let arrhenius = (cfg.em_ea_ev / (KB_EV_PER_K * cfg.temp_k)).min(80.0).exp();
    Some(cfg.em_a_hours * j_a_per_cm2.powf(-cfg.em_n) * arrhenius)
}

/// Run full static & dynamic resistive-mesh PDN IR-drop, KCL conservation, EM, and STA derating signoff.
pub fn run_pdn_ir_signoff(
    mesh: &PdnMesh,
    taps: &[InstancePowerTap],
    cfg: &PdnSignoffConfig,
) -> Result<PdnIrSignoffReport, String> {
    if !cfg.vdd_v.is_finite() || cfg.vdd_v <= 0.0 {
        return Err(format!("non-physical vdd_v = {}", cfg.vdd_v));
    }
    if !cfg.max_allowed_ir_drop_v.is_finite() || cfg.max_allowed_ir_drop_v <= 0.0 {
        return Err("max_allowed_ir_drop_v must be positive".into());
    }
    if !cfg.max_allowed_j_a_per_cm2.is_finite() || cfg.max_allowed_j_a_per_cm2 <= 0.0 {
        return Err("max_allowed_j_a_per_cm2 must be positive".into());
    }
    if cfg.dynamic_time_steps < 2 || !cfg.clock_period_ps.is_finite() || cfg.clock_period_ps <= 0.0
    {
        return Err("dynamic_time_steps must be >= 2 and clock_period_ps > 0".into());
    }
    if taps.is_empty() {
        return Err("run_pdn_ir_signoff requires at least one InstancePowerTap".into());
    }
    for t in taps {
        t.validate().map_err(|e| e.to_string())?;
    }

    let vdd_graph = extract_single_net_pdn_graph(mesh, taps, PowerNet::Vdd)?;
    let vss_graph = extract_single_net_pdn_graph(mesh, taps, PowerNet::Vss)?;

    let vdd_solver = FactorizedNetSolver::build(&vdd_graph, cfg.vdd_v)?;
    let vss_solver = FactorizedNetSolver::build(&vss_graph, 0.0)?;

    // 1. Static IR-drop solve
    let static_currents: Vec<f64> = taps
        .iter()
        .map(InstancePowerTap::static_current_a)
        .collect();
    let total_static_cell_i: f64 = static_currents.iter().sum();

    let (vdd_static_v, vdd_static_pad_i) =
        vdd_solver.solve_currents(&vdd_graph, &static_currents)?;
    let (vss_static_v, vss_static_pad_i) =
        vss_solver.solve_currents(&vss_graph, &static_currents)?;

    let denom_static = total_static_cell_i.abs().max(1e-18);
    let static_kcl_err_vdd = (vdd_static_pad_i - total_static_cell_i).abs() / denom_static;
    let static_kcl_err_vss = (vss_static_pad_i - total_static_cell_i).abs() / denom_static;

    let mut instance_results: Vec<InstanceIrResult> = Vec::with_capacity(taps.len());
    let mut max_static_ir = 0.0_f64;
    let mut static_hotspot_inst = taps[0].instance_name.clone();
    let mut static_hotspot_xy = (taps[0].x_nm, taps[0].y_nm);

    for (idx, tap) in taps.iter().enumerate() {
        let vv = vdd_static_v[vdd_graph.tap_node_ids[idx]];
        let vg = vss_static_v[vss_graph.tap_node_ids[idx]];
        let dv_vdd = (cfg.vdd_v - vv).max(0.0);
        let dv_vss = vg.max(0.0);
        let tot_ir = cfg.vdd_v - vv + vg;
        if tot_ir > max_static_ir {
            max_static_ir = tot_ir;
            static_hotspot_inst = tap.instance_name.clone();
            static_hotspot_xy = (tap.x_nm, tap.y_nm);
        }
        instance_results.push(InstanceIrResult {
            instance_name: tap.instance_name.clone(),
            x_nm: tap.x_nm,
            y_nm: tap.y_nm,
            vdd_node_v: vv,
            vss_node_v: vg,
            vdd_drop_v: dv_vdd,
            vss_bounce_v: dv_vss,
            total_ir_drop_v: tot_ir,
            static_current_a: static_currents[idx],
            peak_dynamic_ir_drop_v: tot_ir,
        });
    }

    // 2. Dynamic transient IR-drop sweep reusing the factorized LU matrices
    let mut dynamic_waveform = Vec::with_capacity(cfg.dynamic_time_steps);
    let mut max_dynamic_ir = max_static_ir;
    let mut dynamic_hotspot_inst = static_hotspot_inst.clone();
    let mut dynamic_hotspot_xy = static_hotspot_xy;

    let dt = cfg.clock_period_ps / ((cfg.dynamic_time_steps - 1) as f64);
    for step in 0..cfg.dynamic_time_steps {
        let t_ps = (step as f64) * dt;
        let dyn_i: Vec<f64> = taps
            .iter()
            .map(|tap| tap.dynamic_current_at_ps(t_ps))
            .collect();
        let tot_i: f64 = dyn_i.iter().sum();
        let (vdd_v_t, pad_i_vdd) = vdd_solver.solve_currents(&vdd_graph, &dyn_i)?;
        let (vss_v_t, pad_i_vss) = vss_solver.solve_currents(&vss_graph, &dyn_i)?;
        let denom = tot_i.abs().max(1e-18);
        let kcl_vdd = (pad_i_vdd - tot_i).abs() / denom;
        let kcl_vss = (pad_i_vss - tot_i).abs() / denom;

        let mut step_max_ir = 0.0_f64;
        let mut step_hot_inst = taps[0].instance_name.clone();
        let mut step_hot_xy = (taps[0].x_nm, taps[0].y_nm);

        for (idx, tap) in taps.iter().enumerate() {
            let dv = cfg.vdd_v - vdd_v_t[vdd_graph.tap_node_ids[idx]]
                + vss_v_t[vss_graph.tap_node_ids[idx]];
            if dv > instance_results[idx].peak_dynamic_ir_drop_v {
                instance_results[idx].peak_dynamic_ir_drop_v = dv;
            }
            if dv > step_max_ir {
                step_max_ir = dv;
                step_hot_inst = tap.instance_name.clone();
                step_hot_xy = (tap.x_nm, tap.y_nm);
            }
        }
        if step_max_ir > max_dynamic_ir {
            max_dynamic_ir = step_max_ir;
            dynamic_hotspot_inst = step_hot_inst.clone();
            dynamic_hotspot_xy = step_hot_xy;
        }
        dynamic_waveform.push(DynamicIrSample {
            time_ps: t_ps,
            total_cell_current_a: tot_i,
            total_vdd_pad_current_a: pad_i_vdd,
            total_vss_pad_current_a: pad_i_vss,
            kcl_rel_err_vdd: kcl_vdd,
            kcl_rel_err_vss: kcl_vss,
            worst_ir_drop_v: step_max_ir,
            hotspot_instance: step_hot_inst,
            hotspot_xy_nm: step_hot_xy,
        });
    }

    // 3. Per-segment current density `J_seg = |I_seg| / (w_seg * t_metal)` & Black EM MTTF
    let mut peak_em: Option<SegmentEmTelemetry> = None;
    let mut em_violation_count = 0usize;

    for (graph, v_vec) in [(&vdd_graph, &vdd_static_v), (&vss_graph, &vss_static_v)] {
        for b in &graph.branches {
            let i_seg = (v_vec[b.n0] - v_vec[b.n1]) / b.resistance_ohm;
            let area_m2 = (b.width_nm * 1e-9) * (b.thickness_nm * 1e-9);
            let j_a_per_m2 = i_seg.abs() / area_m2.max(1e-30);
            let j_a_per_cm2 = j_a_per_m2 * 1e-4;
            let length_um = b.length_nm * 1e-3;
            let exceeds = j_a_per_cm2 > cfg.max_allowed_j_a_per_cm2;
            if exceeds {
                em_violation_count += 1;
            }
            let mttf = compute_black_em_mttf_hours(j_a_per_cm2, length_um, cfg);
            let seg_tel = SegmentEmTelemetry {
                branch_id: b.id,
                net: b.net,
                layer: b.layer,
                is_via: b.is_via,
                x0_nm: b.x0_nm,
                y0_nm: b.y0_nm,
                x1_nm: b.x1_nm,
                y1_nm: b.y1_nm,
                current_a: i_seg,
                j_a_per_m2,
                j_a_per_cm2,
                length_um,
                black_mttf_hours: mttf,
                exceeds_em_limit: exceeds,
            };
            if peak_em
                .as_ref()
                .is_none_or(|p| seg_tel.j_a_per_cm2 > p.j_a_per_cm2)
            {
                peak_em = Some(seg_tel);
            }
        }
    }

    let peak_em_segment = peak_em.ok_or_else(|| "PDN mesh has zero branches".to_string())?;

    // 4. Track 4 STA alpha-power derating from worst-case IR drop
    let worst_ir = max_static_ir.max(max_dynamic_ir);
    let sta_derating =
        IrStaDerating::from_ir_drop(cfg.vdd_v, worst_ir, cfg.sta_vth_v, cfg.sta_alpha)
            .map_err(|e| e.to_string())?;

    let ir_signoff_pass = worst_ir <= cfg.max_allowed_ir_drop_v
        && static_kcl_err_vdd < 1e-9
        && static_kcl_err_vss < 1e-9;
    let em_signoff_pass = em_violation_count == 0;

    Ok(PdnIrSignoffReport {
        design_name: mesh.design_name.clone(),
        vdd_nominal_v: cfg.vdd_v,
        vdd_node_count: vdd_graph.nodes.len(),
        vss_node_count: vss_graph.nodes.len(),
        total_branches: vdd_graph.branches.len() + vss_graph.branches.len(),
        total_static_cell_current_a: total_static_cell_i,
        total_static_vdd_pad_current_a: vdd_static_pad_i,
        total_static_vss_pad_current_a: vss_static_pad_i,
        static_kcl_rel_err_vdd: static_kcl_err_vdd,
        static_kcl_rel_err_vss: static_kcl_err_vss,
        max_static_ir_drop_v: max_static_ir,
        max_dynamic_ir_drop_v: max_dynamic_ir,
        static_hotspot_instance: static_hotspot_inst,
        static_hotspot_xy_nm: static_hotspot_xy,
        dynamic_hotspot_instance: dynamic_hotspot_inst,
        dynamic_hotspot_xy_nm: dynamic_hotspot_xy,
        peak_em_segment,
        em_violation_count,
        sta_derating,
        ir_signoff_pass,
        em_signoff_pass,
        signoff_pass: ir_signoff_pass && em_signoff_pass,
        instance_results,
        dynamic_waveform,
    })
}

/// Export a single-net (`VDD` or `VSS`) PDN resistive mesh as an exact `ep_circuit::Netlist`
/// for independent SPICE MNA cross-verification (`< 1%` nodal voltage agreement oracle).
/// Returns `(netlist, pdn_node_id -> spice_node_index_1based)`.
pub fn build_spice_netlist_for_pdn_net(
    graph: &SingleNetPdnGraph,
    tap_currents_a: &[f64],
    pad_voltage_v: f64,
) -> (Netlist, BTreeMap<usize, usize>) {
    let mut netlist = Netlist::new(&["gnd"]);
    let mut node_to_spice: BTreeMap<usize, usize> = BTreeMap::new();
    for n in &graph.nodes {
        let sp = netlist.ensure_node(&format!("n_{}", n.id));
        node_to_spice.insert(n.id, sp);
    }

    let make_elem =
        |kind: ElementKind, label: String, a: usize, b: usize, r: f64, v: f64, i: f64| Element {
            kind,
            label,
            nodes: [a, b, 0],
            r,
            v,
            i,
            node4: 0,
            mosfet: None,
            diode: None,
            bjt: None,
            vcvs: None,
            va_device: None,
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 0.0,
        };

    // 1. All metal & via resistor branches
    for b in &graph.branches {
        let s0 = node_to_spice[&b.n0];
        let s1 = node_to_spice[&b.n1];
        netlist.elements.push(make_elem(
            ElementKind::Resistor,
            format!("R_pdn_{}", b.id),
            s0,
            s1,
            b.resistance_ohm,
            0.0,
            0.0,
        ));
    }
    // 2. Voltage sources at every pad node
    for (k, &pid) in graph.pad_node_ids.iter().enumerate() {
        let sp = node_to_spice[&pid];
        netlist.elements.push(make_elem(
            ElementKind::VSource,
            format!("V_pad_{k}"),
            sp,
            0,
            0.0,
            pad_voltage_v,
            0.0,
        ));
    }
    // 3. Independent current sources at every cell tap
    for (k, (&tid, &i_a)) in graph
        .tap_node_ids
        .iter()
        .zip(tap_currents_a.iter())
        .enumerate()
    {
        let st = node_to_spice[&tid];
        match graph.net {
            // ep_circuit ISource stamps out[nodes[0]] -= i, out[nodes[1]] += i
            // -> current leaves nodes[1] and enters nodes[0].
            // VDD: current leaves VDD node `st` -> nodes = [0, st]
            PowerNet::Vdd => {
                netlist.elements.push(make_elem(
                    ElementKind::ISource,
                    format!("I_cell_{k}"),
                    0,
                    st,
                    0.0,
                    0.0,
                    i_a,
                ));
            }
            // VSS: current enters VSS node `st` -> nodes = [st, 0]
            PowerNet::Vss => {
                netlist.elements.push(make_elem(
                    ElementKind::ISource,
                    format!("I_cell_{k}"),
                    st,
                    0,
                    0.0,
                    0.0,
                    i_a,
                ));
            }
        }
    }

    (netlist, node_to_spice)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::floorplan::{synthesize_floorplan, synthesize_pdn_mesh, FloorplanConfig, PdnConfig};

    #[test]
    fn pdn_ir_drop_kcl_conservation_and_starved_stripe_detection() {
        let fp_cfg = FloorplanConfig::sky130_default("pdn_unit_core", 240_000_000);
        let fp = synthesize_floorplan(&fp_cfg).unwrap();
        let taps = generate_uniform_cell_taps(&fp, 4, 0.020, 2.0).unwrap();

        let clean_mesh = synthesize_pdn_mesh(&fp, &PdnConfig::default()).unwrap();
        let clean_rep =
            run_pdn_ir_signoff(&clean_mesh, &taps, &PdnSignoffConfig::default()).unwrap();

        assert!(clean_rep.static_kcl_rel_err_vdd < 1e-11);
        assert!(clean_rep.static_kcl_rel_err_vss < 1e-11);
        assert!(clean_rep.max_dynamic_ir_drop_v > clean_rep.max_static_ir_drop_v);
        assert!(clean_rep.sta_derating.delay_derate_factor > 1.0);

        // Starve Met4 stripe width by 8x -> IR drop and peak current density MUST jump sharply
        let starved_cfg = PdnConfig {
            met4_stripe_width_nm: 200,
            ..PdnConfig::default()
        };
        let starved_mesh = synthesize_pdn_mesh(&fp, &starved_cfg).unwrap();
        let starved_rep =
            run_pdn_ir_signoff(&starved_mesh, &taps, &PdnSignoffConfig::default()).unwrap();
        assert!(starved_rep.max_static_ir_drop_v > clean_rep.max_static_ir_drop_v * 1.3);
        assert!(starved_rep.peak_em_segment.j_a_per_cm2 > clean_rep.peak_em_segment.j_a_per_cm2);
    }
}
