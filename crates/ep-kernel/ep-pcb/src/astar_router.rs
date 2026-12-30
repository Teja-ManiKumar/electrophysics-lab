//! Wave 10D (#185) — Multi-Layer A* Rip-Up-and-Reroute PCB Trace Router.
//!
//! Routes unrouted ratsnest connections across 2-layer (`F.Cu`/`B.Cu`) or 4-layer
//! (`F.Cu`/`In1.Cu`/`In2.Cu`/`B.Cu`) boards using octilinear (45°/90°) A* search
//! with automatic via transitions and PathFinder-style congestion rip-up-and-reroute.

use crate::manufacturing::PcbAssembly;
use crate::router::compute_ratsnest;
use crate::stackup::{CopperLayer, TraceSegment, Via};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AStarRouterConfig {
    pub grid_mm: f64,
    pub trace_width_mm: f64,
    pub clearance_mm: f64,
    pub via_diameter_mm: f64,
    pub via_drill_mm: f64,
    pub via_cost: f64,
    pub max_ripup_iterations: usize,
}

impl Default for AStarRouterConfig {
    fn default() -> Self {
        Self {
            grid_mm: 0.5,
            trace_width_mm: 0.25,
            clearance_mm: 0.20,
            via_diameter_mm: 0.60,
            via_drill_mm: 0.30,
            via_cost: 6.0,
            max_ripup_iterations: 6,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AStarRouteReport {
    pub total_airwires: usize,
    pub routed_airwires: usize,
    pub unrouted_airwires: usize,
    pub ripup_iterations_used: usize,
    pub segments_added: usize,
    pub vias_added: usize,
    pub total_length_mm: f64,
    pub segments: Vec<TraceSegment>,
    pub vias: Vec<Via>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct HeapNode {
    f_cost: f64,
    g_cost: f64,
    layer: usize,
    gx: usize,
    gy: usize,
}

impl Eq for HeapNode {}

impl Ord for HeapNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f_cost
            .total_cmp(&self.f_cost)
            .then_with(|| other.g_cost.total_cmp(&self.g_cost))
    }
}

impl PartialOrd for HeapNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Route all unrouted ratsnest airwires in `assembly` using multi-layer octilinear A*
/// with PathFinder-style rip-up-and-reroute congestion negotiation.
pub fn route_assembly_astar_ripup(
    assembly: &PcbAssembly,
    cfg: &AStarRouterConfig,
) -> Result<AStarRouteReport, String> {
    let w = assembly.board.width_mm;
    let h = assembly.board.height_mm;
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err("invalid board dimensions for A* router".into());
    }
    if !cfg.grid_mm.is_finite()
        || cfg.grid_mm <= 0.0
        || !cfg.trace_width_mm.is_finite()
        || cfg.trace_width_mm <= 0.0
        || !cfg.clearance_mm.is_finite()
        || cfg.clearance_mm < 0.0
        || !cfg.via_diameter_mm.is_finite()
        || cfg.via_diameter_mm <= 0.0
        || !cfg.via_drill_mm.is_finite()
        || cfg.via_drill_mm <= 0.0
        || cfg.via_drill_mm >= cfg.via_diameter_mm
        || !cfg.via_cost.is_finite()
        || cfg.via_cost < 0.0
    {
        return Err("invalid A* router configuration parameters".into());
    }

    let airwires = compute_ratsnest(assembly);
    if airwires.is_empty() {
        return Ok(AStarRouteReport {
            total_airwires: 0,
            routed_airwires: 0,
            unrouted_airwires: 0,
            ripup_iterations_used: 0,
            segments_added: 0,
            vias_added: 0,
            total_length_mm: 0.0,
            segments: Vec::new(),
            vias: Vec::new(),
        });
    }

    let step = cfg.grid_mm.clamp(0.20, 2.0);
    let nx = ((w / step).ceil() as usize).clamp(4, 200);
    let ny = ((h / step).ceil() as usize).clamp(4, 200);
    let layers: Vec<CopperLayer> = if assembly.board.stackup.layer_count >= 4 {
        vec![CopperLayer::FCu, CopperLayer::In2Cu, CopperLayer::BCu]
    } else {
        vec![CopperLayer::FCu, CopperLayer::BCu]
    };
    let nl = layers.len();
    let total_cells = nl * nx * ny;
    let idx_of = |l: usize, x: usize, y: usize| -> usize { (l * ny + y) * nx + x };

    // Map each pad's clearance box to its net name so foreign-net pads are hard obstacles.
    let mut pad_owner: Vec<Option<String>> = vec![None; total_cells];
    let pad_inflate = 0.5 * cfg.trace_width_mm + cfg.clearance_mm;
    for fp in &assembly.footprints {
        for pad in fp.absolute_pads() {
            let hx = 0.5 * pad.width_mm + pad_inflate;
            let hy = 0.5 * pad.height_mm + pad_inflate;
            let gx0 = (((pad.x_mm - hx) / step).floor() as isize).max(0) as usize;
            let gx1 = (((pad.x_mm + hx) / step).ceil() as isize).min(nx as isize - 1) as usize;
            let gy0 = (((pad.y_mm - hy) / step).floor() as isize).max(0) as usize;
            let gy1 = (((pad.y_mm + hy) / step).ceil() as isize).min(ny as isize - 1) as usize;
            for (li, &cl) in layers.iter().enumerate() {
                if !pad.on_layer(cl) {
                    continue;
                }
                for gy in gy0..=gy1 {
                    for gx in gx0..=gx1 {
                        pad_owner[idx_of(li, gx, gy)] = Some(pad.net.clone());
                    }
                }
            }
        }
    }

    let mut history_cost = vec![0.0_f64; total_cells];
    let mut routed_paths: Vec<Option<Vec<(usize, usize, usize)>>> = vec![None; airwires.len()];
    let mut iterations_used = 0usize;

    let dirs: [(isize, isize, f64); 8] = [
        (1, 0, 1.0),
        (-1, 0, 1.0),
        (0, 1, 1.0),
        (0, -1, 1.0),
        (1, 1, std::f64::consts::SQRT_2),
        (1, -1, std::f64::consts::SQRT_2),
        (-1, 1, std::f64::consts::SQRT_2),
        (-1, -1, std::f64::consts::SQRT_2),
    ];

    for iter in 0..cfg.max_ripup_iterations.max(1) {
        iterations_used = iter + 1;
        let mut cell_usage: Vec<BTreeMap<String, usize>> = vec![BTreeMap::new(); total_cells];
        for (ai, path_opt) in routed_paths.iter().enumerate() {
            if let Some(path) = path_opt {
                for &(l, x, y) in path {
                    *cell_usage[idx_of(l, x, y)]
                        .entry(airwires[ai].net.clone())
                        .or_insert(0) += 1;
                }
            }
        }

        let mut any_conflict = false;

        for (ai, aw) in airwires.iter().enumerate() {
            // Rip up current net's path before rerouting.
            if let Some(old_path) = routed_paths[ai].take() {
                for &(l, x, y) in &old_path {
                    let entry = cell_usage[idx_of(l, x, y)]
                        .entry(aw.net.clone())
                        .or_insert(0);
                    *entry = entry.saturating_sub(1);
                    if *entry == 0 {
                        cell_usage[idx_of(l, x, y)].remove(&aw.net);
                    }
                }
            }

            let sx = ((aw.x1_mm / step).round() as isize).clamp(0, nx as isize - 1) as usize;
            let sy = ((aw.y1_mm / step).round() as isize).clamp(0, ny as isize - 1) as usize;
            let tx = ((aw.x2_mm / step).round() as isize).clamp(0, nx as isize - 1) as usize;
            let ty = ((aw.y2_mm / step).round() as isize).clamp(0, ny as isize - 1) as usize;

            let mut dist = vec![f64::INFINITY; total_cells];
            let mut parent: Vec<Option<usize>> = vec![None; total_cells];
            let mut heap = BinaryHeap::new();

            let start_idx = idx_of(0, sx, sy);
            dist[start_idx] = 0.0;
            let h0 = (tx as f64 - sx as f64).hypot(ty as f64 - sy as f64);
            heap.push(HeapNode {
                f_cost: h0,
                g_cost: 0.0,
                layer: 0,
                gx: sx,
                gy: sy,
            });

            let mut found_goal: Option<usize> = None;

            while let Some(cur) = heap.pop() {
                let cidx = idx_of(cur.layer, cur.gx, cur.gy);
                if cur.g_cost > dist[cidx] + 1e-9 {
                    continue;
                }
                if cur.gx == tx && cur.gy == ty && cur.layer == 0 {
                    found_goal = Some(cidx);
                    break;
                }

                // Planar 8-direction moves.
                for &(dx, dy, base_step) in &dirs {
                    let ngx_i = cur.gx as isize + dx;
                    let ngy_i = cur.gy as isize + dy;
                    if ngx_i < 0 || ngy_i < 0 || ngx_i >= nx as isize || ngy_i >= ny as isize {
                        continue;
                    }
                    let ngx = ngx_i as usize;
                    let ngy = ngy_i as usize;
                    let nidx = idx_of(cur.layer, ngx, ngy);

                    // Hard block on foreign-net pads (except exact start/target endpoints).
                    if !(ngx == tx && ngy == ty) && !(ngx == sx && ngy == sy) {
                        if let Some(ref owner) = pad_owner[nidx] {
                            if owner != &aw.net {
                                continue;
                            }
                        }
                    }

                    // Prevent same-layer diagonal X-crossing over foreign-net pads or traces.
                    if dx != 0 && dy != 0 {
                        let c1 = idx_of(cur.layer, ngx, cur.gy);
                        let c2 = idx_of(cur.layer, cur.gx, ngy);
                        let foreign_c1 = cell_usage[c1].keys().any(|n| n != &aw.net)
                            || pad_owner[c1].as_ref().is_some_and(|o| o != &aw.net);
                        let foreign_c2 = cell_usage[c2].keys().any(|n| n != &aw.net)
                            || pad_owner[c2].as_ref().is_some_and(|o| o != &aw.net);
                        if foreign_c1 || foreign_c2 {
                            continue;
                        }
                    }

                    // Directional preference: even layers favor X, odd layers favor Y.
                    let pref_pen = if (cur.layer % 2 == 0 && dy != 0 && dx == 0)
                        || (cur.layer % 2 == 1 && dx != 0 && dy == 0)
                    {
                        0.15
                    } else {
                        0.0
                    };

                    // PathFinder congestion penalty for sharing a cell with another net.
                    let foreign_occ: usize = cell_usage[nidx]
                        .iter()
                        .filter(|(net, _)| *net != &aw.net)
                        .map(|(_, &c)| c)
                        .sum();
                    let cong_pen = if foreign_occ > 0 {
                        if iter + 1 == cfg.max_ripup_iterations {
                            // Final iteration: strict no-overlap.
                            continue;
                        }
                        12.0 * (foreign_occ as f64) + history_cost[nidx]
                    } else {
                        history_cost[nidx] * 0.25
                    };

                    let ng = cur.g_cost + base_step + pref_pen + cong_pen;
                    if ng < dist[nidx] {
                        dist[nidx] = ng;
                        parent[nidx] = Some(cidx);
                        let heur = (tx as f64 - ngx as f64).hypot(ty as f64 - ngy as f64);
                        heap.push(HeapNode {
                            f_cost: ng + heur,
                            g_cost: ng,
                            layer: cur.layer,
                            gx: ngx,
                            gy: ngy,
                        });
                    }
                }

                // Via layer transition.
                for nl_idx in 0..nl {
                    if nl_idx == cur.layer {
                        continue;
                    }
                    let nidx = idx_of(nl_idx, cur.gx, cur.gy);
                    if let Some(ref owner) = pad_owner[nidx] {
                        if owner != &aw.net && !(cur.gx == tx && cur.gy == ty) {
                            continue;
                        }
                    }
                    let ng = cur.g_cost + cfg.via_cost + history_cost[nidx] * 0.25;
                    if ng < dist[nidx] {
                        dist[nidx] = ng;
                        parent[nidx] = Some(cidx);
                        let heur = (tx as f64 - cur.gx as f64).hypot(ty as f64 - cur.gy as f64);
                        heap.push(HeapNode {
                            f_cost: ng + heur,
                            g_cost: ng,
                            layer: nl_idx,
                            gx: cur.gx,
                            gy: cur.gy,
                        });
                    }
                }
            }

            if let Some(goal_idx) = found_goal {
                let mut rev = Vec::new();
                let mut cur = Some(goal_idx);
                while let Some(ci) = cur {
                    let l = ci / (nx * ny);
                    let rem = ci % (nx * ny);
                    let y = rem / nx;
                    let x = rem % nx;
                    rev.push((l, x, y));
                    cur = parent[ci];
                }
                rev.reverse();
                for &(l, x, y) in &rev {
                    let u = &mut cell_usage[idx_of(l, x, y)];
                    *u.entry(aw.net.clone()).or_insert(0) += 1;
                    if u.len() > 1 {
                        any_conflict = true;
                        history_cost[idx_of(l, x, y)] += 4.0;
                    }
                }
                routed_paths[ai] = Some(rev);
            } else {
                any_conflict = true;
            }
        }

        if !any_conflict {
            break;
        }
    }

    // Convert grid paths to collinear simplified TraceSegments + Vias.
    let mut segments = Vec::new();
    let mut vias = Vec::new();
    let mut routed_airwires = 0usize;
    let mut total_length_mm = 0.0;

    for (ai, path_opt) in routed_paths.iter().enumerate() {
        let Some(path) = path_opt else { continue };
        if path.is_empty() {
            continue;
        }
        routed_airwires += 1;
        let aw = &airwires[ai];
        let is_power = matches!(
            aw.net.to_ascii_uppercase().as_str(),
            "VCC" | "VDD" | "GND" | "VSS" | "5V" | "3V3" | "+5V" | "+3V3"
        );

        // Exact start-pad anchor when pad center sits slightly off the routing grid.
        let p0 = path[0];
        let p0x = (p0.1 as f64) * step;
        let p0y = (p0.2 as f64) * step;
        if (aw.x1_mm - p0x).hypot(aw.y1_mm - p0y) > 1e-4 {
            total_length_mm += (p0x - aw.x1_mm).hypot(p0y - aw.y1_mm);
            segments.push(TraceSegment {
                id: format!("astar_seg_{}", segments.len() + 1),
                net: aw.net.clone(),
                layer: layers[p0.0],
                x1_mm: aw.x1_mm,
                y1_mm: aw.y1_mm,
                x2_mm: p0x,
                y2_mm: p0y,
                width_mm: cfg.trace_width_mm,
                is_power_net: is_power,
                max_voltage_v: 5.0,
            });
        }

        let mut seg_start = path[0];
        let mut prev_dir: Option<(isize, isize)> = None;

        for w_pair in path.windows(2) {
            let (l0, x0, y0) = w_pair[0];
            let (l1, x1, y1) = w_pair[1];
            if l0 != l1 {
                // Flush current planar run and insert via.
                if seg_start.1 != x0 || seg_start.2 != y0 {
                    let sx = (seg_start.1 as f64) * step;
                    let sy = (seg_start.2 as f64) * step;
                    let ex = (x0 as f64) * step;
                    let ey = (y0 as f64) * step;
                    total_length_mm += (ex - sx).hypot(ey - sy);
                    segments.push(TraceSegment {
                        id: format!("astar_seg_{}", segments.len() + 1),
                        net: aw.net.clone(),
                        layer: layers[l0],
                        x1_mm: sx,
                        y1_mm: sy,
                        x2_mm: ex,
                        y2_mm: ey,
                        width_mm: cfg.trace_width_mm,
                        is_power_net: is_power,
                        max_voltage_v: 5.0,
                    });
                }
                vias.push(Via {
                    id: format!("astar_via_{}", vias.len() + 1),
                    net: aw.net.clone(),
                    x_mm: (x1 as f64) * step,
                    y_mm: (y1 as f64) * step,
                    drill_mm: cfg.via_drill_mm,
                    pad_diameter_mm: cfg.via_diameter_mm,
                });
                seg_start = (l1, x1, y1);
                prev_dir = None;
                continue;
            }

            let dir = (x1 as isize - x0 as isize, y1 as isize - y0 as isize);
            if let Some(pd) = prev_dir {
                if pd != dir {
                    let sx = (seg_start.1 as f64) * step;
                    let sy = (seg_start.2 as f64) * step;
                    let ex = (x0 as f64) * step;
                    let ey = (y0 as f64) * step;
                    total_length_mm += (ex - sx).hypot(ey - sy);
                    segments.push(TraceSegment {
                        id: format!("astar_seg_{}", segments.len() + 1),
                        net: aw.net.clone(),
                        layer: layers[l0],
                        x1_mm: sx,
                        y1_mm: sy,
                        x2_mm: ex,
                        y2_mm: ey,
                        width_mm: cfg.trace_width_mm,
                        is_power_net: is_power,
                        max_voltage_v: 5.0,
                    });
                    seg_start = (l0, x0, y0);
                }
            }
            prev_dir = Some(dir);
        }

        // Flush final run.
        let last = *path.last().unwrap();
        if seg_start.1 != last.1 || seg_start.2 != last.2 {
            let sx = (seg_start.1 as f64) * step;
            let sy = (seg_start.2 as f64) * step;
            let ex = (last.1 as f64) * step;
            let ey = (last.2 as f64) * step;
            total_length_mm += (ex - sx).hypot(ey - sy);
            segments.push(TraceSegment {
                id: format!("astar_seg_{}", segments.len() + 1),
                net: aw.net.clone(),
                layer: layers[last.0],
                x1_mm: sx,
                y1_mm: sy,
                x2_mm: ex,
                y2_mm: ey,
                width_mm: cfg.trace_width_mm,
                is_power_net: is_power,
                max_voltage_v: 5.0,
            });
        }

        // Exact end-pad anchor when target pad sits slightly off the routing grid.
        let lx = (last.1 as f64) * step;
        let ly = (last.2 as f64) * step;
        if (aw.x2_mm - lx).hypot(aw.y2_mm - ly) > 1e-4 {
            total_length_mm += (aw.x2_mm - lx).hypot(aw.y2_mm - ly);
            segments.push(TraceSegment {
                id: format!("astar_seg_{}", segments.len() + 1),
                net: aw.net.clone(),
                layer: layers[last.0],
                x1_mm: lx,
                y1_mm: ly,
                x2_mm: aw.x2_mm,
                y2_mm: aw.y2_mm,
                width_mm: cfg.trace_width_mm,
                is_power_net: is_power,
                max_voltage_v: 5.0,
            });
        }
    }

    let total_airwires = airwires.len();
    Ok(AStarRouteReport {
        total_airwires,
        routed_airwires,
        unrouted_airwires: total_airwires.saturating_sub(routed_airwires),
        ripup_iterations_used: iterations_used,
        segments_added: segments.len(),
        vias_added: vias.len(),
        total_length_mm,
        segments,
        vias,
    })
}

/// Multi-layer single-net connection request for the V3-059 PathFinder autorouter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiLayerRouteNetRequest {
    pub net: String,
    pub start_layer: CopperLayer,
    pub end_layer: CopperLayer,
    pub start_mm: (f64, f64),
    pub end_mm: (f64, f64),
    pub width_mm: f64,
    pub clearance_mm: f64,
    pub max_voltage_v: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiNetPathfinderConfig {
    pub grid_mm: f64,
    pub via_diameter_mm: f64,
    pub via_drill_mm: f64,
    pub via_cost: f64,
    pub max_iterations: usize,
    pub edge_clearance_mm: f64,
}

impl Default for MultiNetPathfinderConfig {
    fn default() -> Self {
        Self {
            grid_mm: 0.80,
            via_diameter_mm: 0.60,
            via_drill_mm: 0.30,
            via_cost: 4.5,
            max_iterations: 16,
            edge_clearance_mm: 0.40,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiNetPathfinderReport {
    pub total_nets: usize,
    pub routed_nets: usize,
    pub iterations_used: usize,
    pub final_overflow: usize,
    pub segments_added: usize,
    pub vias_added: usize,
    pub total_length_mm: f64,
    pub drc_violations_after: usize,
}

/// Route multiple nets simultaneously across all copper layers (`2L` or `4L`) using PathFinder
/// negotiated-congestion rip-up-and-reroute, preserving existing copper and verifying exact `i64`
/// nm clearance + DRC before committing. Atomically rolls back and returns `Err(PnsFailureRegion)`
/// if any net is unroutable or violates clearance.
pub fn route_multinet_pathfinder(
    board: &mut crate::stackup::PcbBoard,
    nets: &[MultiLayerRouteNetRequest],
    cfg: &MultiNetPathfinderConfig,
) -> Result<MultiNetPathfinderReport, crate::pns_router::PnsFailureRegion> {
    use crate::pns_router::{audit_board_clearances_nm, mm_to_nm, BBoxNm, PnsFailureRegion};
    let make_err = |net: &str, bbox: BBoxNm, reason: String| PnsFailureRegion {
        bbox_nm: bbox,
        blocking_net: net.into(),
        reason,
    };
    let zero_box = BBoxNm::from_points(0, 0, 0, 0);
    if !board.width_mm.is_finite()
        || !board.height_mm.is_finite()
        || board.width_mm <= 0.0
        || board.height_mm <= 0.0
        || !cfg.grid_mm.is_finite()
        || cfg.grid_mm <= 0.0
        || !cfg.via_diameter_mm.is_finite()
        || cfg.via_diameter_mm <= 0.0
        || !cfg.via_drill_mm.is_finite()
        || cfg.via_drill_mm <= 0.0
        || cfg.via_drill_mm >= cfg.via_diameter_mm
    {
        return Err(make_err(
            "__BOARD__",
            zero_box,
            "invalid board or PathFinder router config".into(),
        ));
    }
    if nets.is_empty() {
        return Ok(MultiNetPathfinderReport {
            total_nets: 0,
            routed_nets: 0,
            iterations_used: 0,
            final_overflow: 0,
            segments_added: 0,
            vias_added: 0,
            total_length_mm: 0.0,
            drc_violations_after: 0,
        });
    }

    let step = cfg.grid_mm.clamp(0.40, 2.0);
    let nx = ((board.width_mm / step).ceil() as usize).clamp(4, 160);
    let ny = ((board.height_mm / step).ceil() as usize).clamp(4, 160);
    let layers: Vec<CopperLayer> = if board.stackup.layer_count >= 4 {
        vec![
            CopperLayer::FCu,
            CopperLayer::In1Cu,
            CopperLayer::In2Cu,
            CopperLayer::BCu,
        ]
    } else {
        vec![CopperLayer::FCu, CopperLayer::BCu]
    };
    let nl = layers.len();
    let idx_of = |l: usize, x: usize, y: usize| -> usize { (l * ny + y) * nx + x };
    let layer_idx_of = |cl: CopperLayer| -> Option<usize> { layers.iter().position(|&l| l == cl) };
    let total_cells = nl * nx * ny;

    // Validate nets and snapshot fixed obstacles on the board (existing traces & vias).
    let mut max_clr = 0.15_f64;
    let mut max_w = 0.15_f64;
    for r in nets {
        if !r.start_mm.0.is_finite()
            || !r.start_mm.1.is_finite()
            || !r.end_mm.0.is_finite()
            || !r.end_mm.1.is_finite()
            || r.start_mm.0 < cfg.edge_clearance_mm
            || r.start_mm.1 < cfg.edge_clearance_mm
            || r.end_mm.0 < cfg.edge_clearance_mm
            || r.end_mm.1 < cfg.edge_clearance_mm
            || r.start_mm.0 > board.width_mm - cfg.edge_clearance_mm
            || r.start_mm.1 > board.height_mm - cfg.edge_clearance_mm
            || r.end_mm.0 > board.width_mm - cfg.edge_clearance_mm
            || r.end_mm.1 > board.height_mm - cfg.edge_clearance_mm
            || !r.width_mm.is_finite()
            || r.width_mm <= 0.0
            || !r.clearance_mm.is_finite()
            || r.clearance_mm < 0.0
            || layer_idx_of(r.start_layer).is_none()
            || layer_idx_of(r.end_layer).is_none()
        {
            return Err(make_err(
                &r.net,
                BBoxNm::from_points(
                    mm_to_nm(r.start_mm.0).unwrap_or(0),
                    mm_to_nm(r.start_mm.1).unwrap_or(0),
                    mm_to_nm(r.end_mm.0).unwrap_or(0),
                    mm_to_nm(r.end_mm.1).unwrap_or(0),
                ),
                format!(
                    "net '{}' has invalid/out-of-bounds pin or unsupported layer",
                    r.net
                ),
            ));
        }
        max_clr = max_clr.max(r.clearance_mm);
        max_w = max_w.max(r.width_mm);
    }

    let mut fixed_owner: Vec<Option<String>> = vec![None; total_cells];
    let pad_inflate = 0.5 * (max_w + cfg.via_diameter_mm).max(max_w) + max_clr + 0.05;
    for seg in &board.segments {
        let Some(li) = layer_idx_of(seg.layer) else {
            continue;
        };
        let r = 0.5 * seg.width_mm + pad_inflate;
        let gx0 = (((seg.x1_mm.min(seg.x2_mm) - r) / step).floor() as isize).max(0) as usize;
        let gx1 =
            (((seg.x1_mm.max(seg.x2_mm) + r) / step).ceil() as isize).min(nx as isize - 1) as usize;
        let gy0 = (((seg.y1_mm.min(seg.y2_mm) - r) / step).floor() as isize).max(0) as usize;
        let gy1 =
            (((seg.y1_mm.max(seg.y2_mm) + r) / step).ceil() as isize).min(ny as isize - 1) as usize;
        for gy in gy0..=gy1 {
            let py = (gy as f64) * step;
            for gx in gx0..=gx1 {
                let px = (gx as f64) * step;
                let dx = seg.x2_mm - seg.x1_mm;
                let dy = seg.y2_mm - seg.y1_mm;
                let len2 = dx * dx + dy * dy;
                let dist = if len2 <= 1e-12 {
                    (px - seg.x1_mm).hypot(py - seg.y1_mm)
                } else {
                    let t =
                        (((px - seg.x1_mm) * dx + (py - seg.y1_mm) * dy) / len2).clamp(0.0, 1.0);
                    (px - (seg.x1_mm + t * dx)).hypot(py - (seg.y1_mm + t * dy))
                };
                if dist <= r {
                    fixed_owner[idx_of(li, gx, gy)] = Some(seg.net.clone());
                }
            }
        }
    }
    for via in &board.vias {
        let r = 0.5 * via.pad_diameter_mm + pad_inflate;
        let gx0 = (((via.x_mm - r) / step).floor() as isize).max(0) as usize;
        let gx1 = (((via.x_mm + r) / step).ceil() as isize).min(nx as isize - 1) as usize;
        let gy0 = (((via.y_mm - r) / step).floor() as isize).max(0) as usize;
        let gy1 = (((via.y_mm + r) / step).ceil() as isize).min(ny as isize - 1) as usize;
        for li in 0..nl {
            for gy in gy0..=gy1 {
                let py = (gy as f64) * step;
                for gx in gx0..=gx1 {
                    let px = (gx as f64) * step;
                    if (px - via.x_mm).hypot(py - via.y_mm) <= r {
                        fixed_owner[idx_of(li, gx, gy)] = Some(via.net.clone());
                    }
                }
            }
        }
    }

    let edge_cells = ((cfg.edge_clearance_mm + 0.5 * max_w) / step).ceil() as usize;
    let mut history_cost = vec![0.0_f64; total_cells];
    let mut routed_paths: Vec<Option<Vec<(usize, usize, usize)>>> = vec![None; nets.len()];
    let mut present_mult = 2.0_f64;
    let mut iterations_used = 0usize;
    let mut final_overflow = 0usize;
    let dirs_ortho: [(isize, isize); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

    for iter in 0..cfg.max_iterations.max(1) {
        iterations_used = iter + 1;
        let mut cell_usage: Vec<BTreeMap<String, usize>> = vec![BTreeMap::new(); total_cells];
        for (ni, path_opt) in routed_paths.iter().enumerate() {
            if let Some(path) = path_opt {
                for &(l, x, y) in path {
                    *cell_usage[idx_of(l, x, y)]
                        .entry(nets[ni].net.clone())
                        .or_insert(0) += 1;
                }
            }
        }
        let strict_final = iter + 1 == cfg.max_iterations.max(1);

        for (ni, req) in nets.iter().enumerate() {
            if let Some(old) = routed_paths[ni].take() {
                for &(l, x, y) in &old {
                    if let Some(cnt) = cell_usage[idx_of(l, x, y)].get_mut(&req.net) {
                        *cnt = cnt.saturating_sub(1);
                        if *cnt == 0 {
                            cell_usage[idx_of(l, x, y)].remove(&req.net);
                        }
                    }
                }
            }
            let sl = layer_idx_of(req.start_layer).unwrap_or(0);
            let el = layer_idx_of(req.end_layer).unwrap_or(0);
            let sx = ((req.start_mm.0 / step).round() as isize).clamp(
                edge_cells as isize,
                (nx - 1).saturating_sub(edge_cells) as isize,
            ) as usize;
            let sy = ((req.start_mm.1 / step).round() as isize).clamp(
                edge_cells as isize,
                (ny - 1).saturating_sub(edge_cells) as isize,
            ) as usize;
            let tx = ((req.end_mm.0 / step).round() as isize).clamp(
                edge_cells as isize,
                (nx - 1).saturating_sub(edge_cells) as isize,
            ) as usize;
            let ty = ((req.end_mm.1 / step).round() as isize).clamp(
                edge_cells as isize,
                (ny - 1).saturating_sub(edge_cells) as isize,
            ) as usize;

            let mut dist = vec![f64::INFINITY; total_cells];
            let mut parent: Vec<Option<usize>> = vec![None; total_cells];
            let mut heap = BinaryHeap::new();
            let sidx = idx_of(sl, sx, sy);
            dist[sidx] = 0.0;
            let h0 = ((tx as f64 - sx as f64).abs() + (ty as f64 - sy as f64).abs())
                + if sl != el { cfg.via_cost } else { 0.0 };
            heap.push(HeapNode {
                f_cost: h0,
                g_cost: 0.0,
                layer: sl,
                gx: sx,
                gy: sy,
            });
            let mut found = None;

            while let Some(cur) = heap.pop() {
                let cidx = idx_of(cur.layer, cur.gx, cur.gy);
                if cur.g_cost > dist[cidx] + 1e-9 {
                    continue;
                }
                if cur.layer == el && cur.gx == tx && cur.gy == ty {
                    found = Some(cidx);
                    break;
                }
                for &(dx, dy) in &dirs_ortho {
                    let ngx_i = cur.gx as isize + dx;
                    let ngy_i = cur.gy as isize + dy;
                    if ngx_i < edge_cells as isize
                        || ngy_i < edge_cells as isize
                        || ngx_i >= nx.saturating_sub(edge_cells) as isize
                        || ngy_i >= ny.saturating_sub(edge_cells) as isize
                    {
                        continue;
                    }
                    let ngx = ngx_i as usize;
                    let ngy = ngy_i as usize;
                    let nidx = idx_of(cur.layer, ngx, ngy);
                    if let Some(ref owner) = fixed_owner[nidx] {
                        if owner != &req.net {
                            continue;
                        }
                    }
                    let foreign_occ: usize = cell_usage[nidx]
                        .iter()
                        .filter(|(k, _)| *k != &req.net)
                        .map(|(_, &v)| v)
                        .sum();
                    if strict_final && foreign_occ > 0 {
                        continue;
                    }
                    let pref_pen =
                        if (cur.layer % 2 == 0 && dy != 0) || (cur.layer % 2 == 1 && dx != 0) {
                            0.35
                        } else {
                            0.0
                        };
                    let cong = (1.0 + history_cost[nidx]) * present_mult * (foreign_occ as f64);
                    let ng = cur.g_cost + 1.0 + pref_pen + cong + 0.1 * history_cost[nidx];
                    if ng < dist[nidx] {
                        dist[nidx] = ng;
                        parent[nidx] = Some(cidx);
                        let heur = (tx as f64 - ngx as f64).abs()
                            + (ty as f64 - ngy as f64).abs()
                            + if cur.layer != el { cfg.via_cost } else { 0.0 };
                        heap.push(HeapNode {
                            f_cost: ng + heur,
                            g_cost: ng,
                            layer: cur.layer,
                            gx: ngx,
                            gy: ngy,
                        });
                    }
                }
                // Via transition to any other layer (must be clear of foreign nets on all spanned layers).
                for nl_idx in 0..nl {
                    if nl_idx == cur.layer {
                        continue;
                    }
                    let nidx = idx_of(nl_idx, cur.gx, cur.gy);
                    let mut blocked = false;
                    let mut foreign_via = 0usize;
                    for &lchk in &[cur.layer, nl_idx] {
                        let cchk = idx_of(lchk, cur.gx, cur.gy);
                        if let Some(ref owner) = fixed_owner[cchk] {
                            if owner != &req.net {
                                blocked = true;
                                break;
                            }
                        }
                        foreign_via += cell_usage[cchk]
                            .iter()
                            .filter(|(k, _)| *k != &req.net)
                            .map(|(_, &v)| v)
                            .sum::<usize>();
                    }
                    if blocked || (strict_final && foreign_via > 0) {
                        continue;
                    }
                    let cong = (1.0 + history_cost[nidx]) * present_mult * (foreign_via as f64);
                    let ng = cur.g_cost + cfg.via_cost + cong;
                    if ng < dist[nidx] {
                        dist[nidx] = ng;
                        parent[nidx] = Some(cidx);
                        let heur = (tx as f64 - cur.gx as f64).abs()
                            + (ty as f64 - cur.gy as f64).abs()
                            + if nl_idx != el { cfg.via_cost } else { 0.0 };
                        heap.push(HeapNode {
                            f_cost: ng + heur,
                            g_cost: ng,
                            layer: nl_idx,
                            gx: cur.gx,
                            gy: cur.gy,
                        });
                    }
                }
            }

            if let Some(goal_idx) = found {
                let mut rev = Vec::new();
                let mut c = Some(goal_idx);
                while let Some(ci) = c {
                    let l = ci / (nx * ny);
                    let rem = ci % (nx * ny);
                    let y = rem / nx;
                    let x = rem % nx;
                    rev.push((l, x, y));
                    c = parent[ci];
                }
                rev.reverse();
                for &(l, x, y) in &rev {
                    *cell_usage[idx_of(l, x, y)]
                        .entry(req.net.clone())
                        .or_insert(0) += 1;
                }
                routed_paths[ni] = Some(rev);
            }
        }

        // Compute global PathFinder overflow and update history penalties.
        let mut overflow = 0usize;
        let mut unrouted = 0usize;
        for (i, u) in cell_usage.iter().enumerate() {
            if u.len() > 1 {
                overflow += u.len() - 1;
                history_cost[i] += 1.5;
            }
        }
        for p in &routed_paths {
            if p.is_none() {
                unrouted += 1;
            }
        }
        final_overflow = overflow;
        if overflow == 0 && unrouted == 0 {
            break;
        }
        present_mult = (present_mult * 1.6).min(120.0);
    }

    // Fail closed if any net is unrouted or global overflow remains.
    for (ni, p_opt) in routed_paths.iter().enumerate() {
        if p_opt.is_none() {
            let r = &nets[ni];
            return Err(make_err(
                &r.net,
                BBoxNm::from_points(
                    mm_to_nm(r.start_mm.0).unwrap_or(0),
                    mm_to_nm(r.start_mm.1).unwrap_or(0),
                    mm_to_nm(r.end_mm.0).unwrap_or(0),
                    mm_to_nm(r.end_mm.1).unwrap_or(0),
                ),
                format!(
                    "PathFinder autorouter failed closed: net '{}' is unroutable",
                    r.net
                ),
            ));
        }
    }
    if final_overflow > 0 {
        return Err(make_err(
            &nets[0].net,
            BBoxNm::from_points(
                0,
                0,
                mm_to_nm(board.width_mm).unwrap_or(0),
                mm_to_nm(board.height_mm).unwrap_or(0),
            ),
            format!("PathFinder autorouter did not converge (final_overflow={final_overflow})"),
        ));
    }

    let mut trial = board.clone();
    let mut segs_added = 0usize;
    let mut vias_added = 0usize;
    let mut total_len = 0.0_f64;

    for (ni, p_opt) in routed_paths.iter().enumerate() {
        let Some(path) = p_opt else { continue };
        let req = &nets[ni];
        let is_power = matches!(
            req.net.to_ascii_uppercase().as_str(),
            "VCC" | "VDD" | "GND" | "VSS" | "5V" | "3V3" | "+5V" | "+3V3"
        );
        let p0 = path[0];
        let p0x = (p0.1 as f64) * step;
        let p0y = (p0.2 as f64) * step;
        if (req.start_mm.0 - p0x).hypot(req.start_mm.1 - p0y) > 1e-4 {
            total_len += (p0x - req.start_mm.0).hypot(p0y - req.start_mm.1);
            trial.segments.push(TraceSegment {
                id: format!("pf_{}_{}", req.net, trial.segments.len()),
                net: req.net.clone(),
                layer: layers[p0.0],
                x1_mm: req.start_mm.0,
                y1_mm: req.start_mm.1,
                x2_mm: p0x,
                y2_mm: p0y,
                width_mm: req.width_mm,
                is_power_net: is_power,
                max_voltage_v: req.max_voltage_v,
            });
            segs_added += 1;
        }
        let mut run_start = path[0];
        let mut prev_dir: Option<(isize, isize)> = None;
        for pair in path.windows(2) {
            let (l0, x0, y0) = pair[0];
            let (l1, x1, y1) = pair[1];
            if l0 != l1 {
                if run_start.1 != x0 || run_start.2 != y0 {
                    let sx = (run_start.1 as f64) * step;
                    let sy = (run_start.2 as f64) * step;
                    let ex = (x0 as f64) * step;
                    let ey = (y0 as f64) * step;
                    total_len += (ex - sx).hypot(ey - sy);
                    trial.segments.push(TraceSegment {
                        id: format!("pf_{}_{}", req.net, trial.segments.len()),
                        net: req.net.clone(),
                        layer: layers[l0],
                        x1_mm: sx,
                        y1_mm: sy,
                        x2_mm: ex,
                        y2_mm: ey,
                        width_mm: req.width_mm,
                        is_power_net: is_power,
                        max_voltage_v: req.max_voltage_v,
                    });
                    segs_added += 1;
                }
                trial.vias.push(Via {
                    id: format!("pf_via_{}_{}", req.net, trial.vias.len()),
                    net: req.net.clone(),
                    x_mm: (x1 as f64) * step,
                    y_mm: (y1 as f64) * step,
                    drill_mm: cfg.via_drill_mm,
                    pad_diameter_mm: cfg.via_diameter_mm,
                });
                vias_added += 1;
                run_start = (l1, x1, y1);
                prev_dir = None;
                continue;
            }
            let dir = (x1 as isize - x0 as isize, y1 as isize - y0 as isize);
            if let Some(pd) = prev_dir {
                if pd != dir {
                    let sx = (run_start.1 as f64) * step;
                    let sy = (run_start.2 as f64) * step;
                    let ex = (x0 as f64) * step;
                    let ey = (y0 as f64) * step;
                    total_len += (ex - sx).hypot(ey - sy);
                    trial.segments.push(TraceSegment {
                        id: format!("pf_{}_{}", req.net, trial.segments.len()),
                        net: req.net.clone(),
                        layer: layers[l0],
                        x1_mm: sx,
                        y1_mm: sy,
                        x2_mm: ex,
                        y2_mm: ey,
                        width_mm: req.width_mm,
                        is_power_net: is_power,
                        max_voltage_v: req.max_voltage_v,
                    });
                    segs_added += 1;
                    run_start = (l0, x0, y0);
                }
            }
            prev_dir = Some(dir);
        }
        let last = *path.last().unwrap();
        if run_start.1 != last.1 || run_start.2 != last.2 {
            let sx = (run_start.1 as f64) * step;
            let sy = (run_start.2 as f64) * step;
            let ex = (last.1 as f64) * step;
            let ey = (last.2 as f64) * step;
            total_len += (ex - sx).hypot(ey - sy);
            trial.segments.push(TraceSegment {
                id: format!("pf_{}_{}", req.net, trial.segments.len()),
                net: req.net.clone(),
                layer: layers[last.0],
                x1_mm: sx,
                y1_mm: sy,
                x2_mm: ex,
                y2_mm: ey,
                width_mm: req.width_mm,
                is_power_net: is_power,
                max_voltage_v: req.max_voltage_v,
            });
            segs_added += 1;
        }
        let lx = (last.1 as f64) * step;
        let ly = (last.2 as f64) * step;
        if (req.end_mm.0 - lx).hypot(req.end_mm.1 - ly) > 1e-4 {
            total_len += (req.end_mm.0 - lx).hypot(req.end_mm.1 - ly);
            trial.segments.push(TraceSegment {
                id: format!("pf_{}_{}", req.net, trial.segments.len()),
                net: req.net.clone(),
                layer: layers[last.0],
                x1_mm: lx,
                y1_mm: ly,
                x2_mm: req.end_mm.0,
                y2_mm: req.end_mm.1,
                width_mm: req.width_mm,
                is_power_net: is_power,
                max_voltage_v: req.max_voltage_v,
            });
            segs_added += 1;
        }
    }

    let min_clr = nets.iter().map(|n| n.clearance_mm).fold(0.15_f64, f64::min);
    let exact_viols = audit_board_clearances_nm(&trial, min_clr, cfg.edge_clearance_mm)
        .map_err(|reason| make_err("__AUDIT__", zero_box, reason))?;
    if !exact_viols.is_empty() {
        return Err(exact_viols[0].clone());
    }
    let rules = crate::drc::DrcRules {
        min_trace_width_mm: 0.15,
        min_clearance_mm: min_clr,
        min_edge_clearance_mm: cfg.edge_clearance_mm.min(0.30),
        min_via_drill_mm: cfg.via_drill_mm.min(0.20),
        min_annular_ring_mm: 0.125,
    };
    let drc_viols = crate::drc::run_drc(&trial, &rules);
    if !drc_viols.is_empty() {
        return Err(make_err(
            &drc_viols[0].item_a,
            zero_box,
            format!(
                "PathFinder post-route DRC failed ({} violation(s)): {}",
                drc_viols.len(),
                drc_viols[0].message
            ),
        ));
    }

    *board = trial;
    Ok(MultiNetPathfinderReport {
        total_nets: nets.len(),
        routed_nets: nets.len(),
        iterations_used,
        final_overflow: 0,
        segments_added: segs_added,
        vias_added,
        total_length_mm: total_len,
        drc_violations_after: 0,
    })
}
