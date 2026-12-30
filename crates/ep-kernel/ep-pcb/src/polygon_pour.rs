//! Wave 10D (#185) — 2D Polygon Boolean Copper Pour Engine.
//!
//! Computes exact copper pour islands from a `CopperPour` zone by:
//! 1. Subtracting foreign-net pad, via, and trace clearance keepouts
//! 2. Carving 4-spoke thermal-relief annular voids around same-net pads (when `!solid_connect`)
//! 3. Labeling 4-connected copper islands and pruning dead-copper (unconnected) islands
//! 4. Tracing simplified closed 2D polygon contours (`Vec<Polygon2D>`) ready for
//!    KiCad 8 `(filled_polygon (pts ...))` and Gerber export.

use crate::footprints::PlacedFootprint;
use crate::pours::CopperPour;
use crate::stackup::PcbBoard;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Point2D {
    pub x_mm: f64,
    pub y_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Polygon2D {
    pub vertices: Vec<Point2D>,
    /// Hole-respecting simple copper polygons (merged horizontal grid slabs)
    /// guaranteed to preserve every interior foreign-net antipad and cutout.
    #[serde(default)]
    pub filled_polygons: Vec<Vec<Point2D>>,
    pub area_mm2: f64,
    pub connected_anchors: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PourBooleanConfig {
    /// Grid resolution in mm (default 0.25 mm; clamped to `[0.10, 1.0]`).
    pub grid_mm: f64,
    /// Prune islands not connected to any same-net pad or via.
    pub prune_dead_copper: bool,
    /// Minimum surviving island area in mm^2.
    pub min_island_area_mm2: f64,
}

impl Default for PourBooleanConfig {
    fn default() -> Self {
        Self {
            grid_mm: 0.25,
            prune_dead_copper: true,
            min_island_area_mm2: 0.25,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PourBooleanResult {
    pub pour_id: String,
    pub net: String,
    pub gross_area_mm2: f64,
    pub surviving_area_mm2: f64,
    pub pruned_dead_copper_islands: usize,
    pub pruned_dead_copper_area_mm2: f64,
    pub thermal_relief_count: usize,
    pub foreign_clearance_cutouts: usize,
    pub islands: Vec<Polygon2D>,
}

fn point_to_segment_dist(px: f64, py: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return (px - x1).hypot(py - y1);
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len_sq).clamp(0.0, 1.0);
    (px - (x1 + t * dx)).hypot(py - (y1 + t * dy))
}

fn polygon_signed_area(pts: &[Point2D]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        sum += a.x_mm * b.y_mm - b.x_mm * a.y_mm;
    }
    0.5 * sum
}

/// Trace the outer boundary contour of a connected set of grid cells `(gx, gy)`
/// and simplify collinear vertices.
fn trace_island_outer_contour(
    cells: &[(usize, usize)],
    nx: usize,
    ny: usize,
    x0: f64,
    y0: f64,
    step_x: f64,
    step_y: f64,
) -> Vec<Point2D> {
    let mut mask = vec![false; nx * ny];
    for &(gx, gy) in cells {
        mask[gy * nx + gx] = true;
    }
    let has = |gx: isize, gy: isize| -> bool {
        if gx < 0 || gy < 0 || gx >= nx as isize || gy >= ny as isize {
            return false;
        }
        mask[(gy as usize) * nx + (gx as usize)]
    };

    // Directed boundary edges around filled cells (CCW outer boundary, CW holes).
    let mut next_edges: BTreeMap<(usize, usize), Vec<(usize, usize)>> = BTreeMap::new();
    for &(gx, gy) in cells {
        let ix = gx as isize;
        let iy = gy as isize;
        if !has(ix, iy - 1) {
            next_edges.entry((gx, gy)).or_default().push((gx + 1, gy));
        }
        if !has(ix + 1, iy) {
            next_edges
                .entry((gx + 1, gy))
                .or_default()
                .push((gx + 1, gy + 1));
        }
        if !has(ix, iy + 1) {
            next_edges
                .entry((gx + 1, gy + 1))
                .or_default()
                .push((gx, gy + 1));
        }
        if !has(ix - 1, iy) {
            next_edges.entry((gx, gy + 1)).or_default().push((gx, gy));
        }
    }

    // Extract all closed loops and pick the largest-area CCW outer boundary.
    let mut best_loop: Vec<Point2D> = Vec::new();
    let mut best_area = -1.0_f64;

    while let Some((&start, _)) = next_edges.iter().find(|(_, v)| !v.is_empty()) {
        let mut raw_loop: Vec<(usize, usize)> = vec![start];
        let mut cur = start;
        let mut guard = 0usize;
        while guard < cells.len() * 4 + 16 {
            guard += 1;
            let nxt = if let Some(list) = next_edges.get_mut(&cur) {
                list.pop()
            } else {
                None
            };
            let Some(n) = nxt else { break };
            if n == start {
                break;
            }
            raw_loop.push(n);
            cur = n;
        }
        if raw_loop.len() < 3 {
            continue;
        }

        // Simplify collinear consecutive vertices.
        let mut simp: Vec<(usize, usize)> = Vec::with_capacity(raw_loop.len());
        let m = raw_loop.len();
        for i in 0..m {
            let prev = raw_loop[(i + m - 1) % m];
            let curr = raw_loop[i];
            let next = raw_loop[(i + 1) % m];
            let dx1 = curr.0 as isize - prev.0 as isize;
            let dy1 = curr.1 as isize - prev.1 as isize;
            let dx2 = next.0 as isize - curr.0 as isize;
            let dy2 = next.1 as isize - curr.1 as isize;
            if dx1 * dy2 != dy1 * dx2 {
                simp.push(curr);
            }
        }
        let pts: Vec<Point2D> = simp
            .into_iter()
            .map(|(vx, vy)| Point2D {
                x_mm: x0 + (vx as f64) * step_x,
                y_mm: y0 + (vy as f64) * step_y,
            })
            .collect();
        let area = polygon_signed_area(&pts);
        if area > best_area {
            best_area = area;
            best_loop = pts;
        }
    }

    best_loop
}

/// Compute 2D boolean copper pour polygons with clearances, 4-spoke thermal reliefs,
/// and dead-copper island pruning.
pub fn compute_copper_pour_polygons(
    pour: &CopperPour,
    board: &PcbBoard,
    footprints: &[PlacedFootprint],
    cfg: &PourBooleanConfig,
) -> Result<PourBooleanResult, String> {
    let x0 = pour.x0_mm.min(pour.x1_mm);
    let x1 = pour.x0_mm.max(pour.x1_mm);
    let y0 = pour.y0_mm.min(pour.y1_mm);
    let y1 = pour.y0_mm.max(pour.y1_mm);
    let w = x1 - x0;
    let h = y1 - y0;
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(format!(
            "copper pour '{}' has non-positive dimensions",
            pour.id
        ));
    }
    if !pour.clearance_mm.is_finite()
        || pour.clearance_mm < 0.0
        || !cfg.grid_mm.is_finite()
        || cfg.grid_mm <= 0.0
        || !cfg.min_island_area_mm2.is_finite()
        || cfg.min_island_area_mm2 < 0.0
    {
        return Err(format!(
            "copper pour '{}' has invalid clearance or boolean config",
            pour.id
        ));
    }

    let step = cfg.grid_mm.clamp(0.10, 1.0);
    let nx = ((w / step).ceil() as usize).clamp(1, 240);
    let ny = ((h / step).ceil() as usize).clamp(1, 240);
    let step_x = w / (nx as f64);
    let step_y = h / (ny as f64);
    let cell_area = step_x * step_y;
    let cell_margin = 0.5 * step_x.hypot(step_y) + 0.02;
    let foreign_clearance = pour.clearance_mm.max(0.25) + cell_margin;

    let mut filled = vec![true; nx * ny];
    let mut anchor_mask = vec![false; nx * ny];
    let mut foreign_cutouts = 0usize;
    let mut thermal_relief_count = 0usize;

    // 1. Subtract foreign-net pads and carve 4-spoke thermal reliefs on same-net pads.
    for fp in footprints {
        for pad in fp.absolute_pads() {
            if !pad.on_layer(pour.layer) {
                continue;
            }
            if pad.net == pour.net {
                // Mark same-net pad center as a live electrical anchor.
                let gx = (((pad.x_mm - x0) / step_x).floor() as isize).clamp(0, nx as isize - 1)
                    as usize;
                let gy = (((pad.y_mm - y0) / step_y).floor() as isize).clamp(0, ny as isize - 1)
                    as usize;
                if pour.contains_point(pad.x_mm, pad.y_mm) {
                    anchor_mask[gy * nx + gx] = true;
                }
                if !pour.solid_connect && pour.contains_point(pad.x_mm, pad.y_mm) {
                    thermal_relief_count += 1;
                    let r_inner = 0.5 * pad.width_mm.max(pad.height_mm);
                    let r_outer = r_inner + pour.thermal_gap_mm;
                    let half_spoke = 0.5 * pour.thermal_spoke_width_mm;
                    let min_gx =
                        (((pad.x_mm - r_outer - x0) / step_x).floor() as isize).max(0) as usize;
                    let max_gx = (((pad.x_mm + r_outer - x0) / step_x).ceil() as isize)
                        .min(nx as isize - 1) as usize;
                    let min_gy =
                        (((pad.y_mm - r_outer - y0) / step_y).floor() as isize).max(0) as usize;
                    let max_gy = (((pad.y_mm + r_outer - y0) / step_y).ceil() as isize)
                        .min(ny as isize - 1) as usize;
                    for gy_i in min_gy..=max_gy {
                        let py = y0 + (gy_i as f64 + 0.5) * step_y;
                        for gx_i in min_gx..=max_gx {
                            let px = x0 + (gx_i as f64 + 0.5) * step_x;
                            let dx = (px - pad.x_mm).abs();
                            let dy = (py - pad.y_mm).abs();
                            let r = dx.hypot(dy);
                            if r > r_inner && r <= r_outer {
                                // Keep 4 orthogonal spokes (+X, -X, +Y, -Y).
                                let on_spoke = dx <= half_spoke || dy <= half_spoke;
                                if !on_spoke {
                                    filled[gy_i * nx + gx_i] = false;
                                }
                            }
                        }
                    }
                }
            } else {
                foreign_cutouts += 1;
                let hx = 0.5 * pad.width_mm + foreign_clearance;
                let hy = 0.5 * pad.height_mm + foreign_clearance;
                let min_gx = (((pad.x_mm - hx - x0) / step_x).floor() as isize).max(0) as usize;
                let max_gx =
                    (((pad.x_mm + hx - x0) / step_x).ceil() as isize).min(nx as isize - 1) as usize;
                let min_gy = (((pad.y_mm - hy - y0) / step_y).floor() as isize).max(0) as usize;
                let max_gy =
                    (((pad.y_mm + hy - y0) / step_y).ceil() as isize).min(ny as isize - 1) as usize;
                for gy_i in min_gy..=max_gy {
                    let py = y0 + (gy_i as f64 + 0.5) * step_y;
                    for gx_i in min_gx..=max_gx {
                        let px = x0 + (gx_i as f64 + 0.5) * step_x;
                        if (px - pad.x_mm).abs() <= hx && (py - pad.y_mm).abs() <= hy {
                            filled[gy_i * nx + gx_i] = false;
                        }
                    }
                }
            }
        }
    }

    // 2. Subtract foreign-net vias & mark same-net vias as live anchors.
    for via in &board.vias {
        if via.net == pour.net {
            if pour.contains_point(via.x_mm, via.y_mm) {
                let gx = (((via.x_mm - x0) / step_x).floor() as isize).clamp(0, nx as isize - 1)
                    as usize;
                let gy = (((via.y_mm - y0) / step_y).floor() as isize).clamp(0, ny as isize - 1)
                    as usize;
                anchor_mask[gy * nx + gx] = true;
            }
            continue;
        }
        foreign_cutouts += 1;
        let r = 0.5 * via.pad_diameter_mm.max(via.drill_mm) + foreign_clearance;
        let min_gx = (((via.x_mm - r - x0) / step_x).floor() as isize).max(0) as usize;
        let max_gx = (((via.x_mm + r - x0) / step_x).ceil() as isize).min(nx as isize - 1) as usize;
        let min_gy = (((via.y_mm - r - y0) / step_y).floor() as isize).max(0) as usize;
        let max_gy = (((via.y_mm + r - y0) / step_y).ceil() as isize).min(ny as isize - 1) as usize;
        for gy_i in min_gy..=max_gy {
            let py = y0 + (gy_i as f64 + 0.5) * step_y;
            for gx_i in min_gx..=max_gx {
                let px = x0 + (gx_i as f64 + 0.5) * step_x;
                if (px - via.x_mm).hypot(py - via.y_mm) <= r {
                    filled[gy_i * nx + gx_i] = false;
                }
            }
        }
    }

    // 3. Subtract foreign-net traces on the same layer.
    for seg in &board.segments {
        if seg.layer != pour.layer || seg.net == pour.net {
            continue;
        }
        foreign_cutouts += 1;
        let r = 0.5 * seg.width_mm + foreign_clearance;
        let smin_x = seg.x1_mm.min(seg.x2_mm) - r;
        let smax_x = seg.x1_mm.max(seg.x2_mm) + r;
        let smin_y = seg.y1_mm.min(seg.y2_mm) - r;
        let smax_y = seg.y1_mm.max(seg.y2_mm) + r;
        let min_gx = (((smin_x - x0) / step_x).floor() as isize).max(0) as usize;
        let max_gx = (((smax_x - x0) / step_x).ceil() as isize).min(nx as isize - 1) as usize;
        let min_gy = (((smin_y - y0) / step_y).floor() as isize).max(0) as usize;
        let max_gy = (((smax_y - y0) / step_y).ceil() as isize).min(ny as isize - 1) as usize;
        for gy_i in min_gy..=max_gy {
            let py = y0 + (gy_i as f64 + 0.5) * step_y;
            for gx_i in min_gx..=max_gx {
                let px = x0 + (gx_i as f64 + 0.5) * step_x;
                if point_to_segment_dist(px, py, seg.x1_mm, seg.y1_mm, seg.x2_mm, seg.y2_mm) <= r {
                    filled[gy_i * nx + gx_i] = false;
                }
            }
        }
    }

    // 4. Connected-component island labeling & dead-copper pruning.
    let mut visited = vec![false; nx * ny];
    let mut islands = Vec::new();
    let mut surviving_area_mm2 = 0.0;
    let mut pruned_dead_copper_islands = 0usize;
    let mut pruned_dead_copper_area_mm2 = 0.0;

    let total_anchors = anchor_mask.iter().filter(|&&b| b).count();

    for gy in 0..ny {
        for gx in 0..nx {
            let idx = gy * nx + gx;
            if !filled[idx] || visited[idx] {
                continue;
            }
            let mut q = VecDeque::new();
            let mut cells = Vec::new();
            let mut anchors = 0usize;
            visited[idx] = true;
            q.push_back((gx, gy));
            while let Some((cx, cy)) = q.pop_front() {
                let cidx = cy * nx + cx;
                cells.push((cx, cy));
                if anchor_mask[cidx] {
                    anchors += 1;
                }
                for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                    let nx_i = cx as isize + dx;
                    let ny_i = cy as isize + dy;
                    if nx_i >= 0 && ny_i >= 0 && nx_i < nx as isize && ny_i < ny as isize {
                        let nidx = (ny_i as usize) * nx + (nx_i as usize);
                        if filled[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            q.push_back((nx_i as usize, ny_i as usize));
                        }
                    }
                }
            }

            let area = (cells.len() as f64) * cell_area;
            let is_dead = cfg.prune_dead_copper && total_anchors > 0 && anchors == 0;
            if is_dead || area < cfg.min_island_area_mm2 {
                pruned_dead_copper_islands += 1;
                pruned_dead_copper_area_mm2 += area;
                continue;
            }

            let vertices = trace_island_outer_contour(&cells, nx, ny, x0, y0, step_x, step_y);
            let filled_polygons = build_hole_free_slab_polygons(&cells, x0, y0, step_x, step_y);
            surviving_area_mm2 += area;
            islands.push(Polygon2D {
                vertices,
                filled_polygons,
                area_mm2: area,
                connected_anchors: anchors,
            });
        }
    }

    Ok(PourBooleanResult {
        pour_id: pour.id.clone(),
        net: pour.net.clone(),
        gross_area_mm2: pour.gross_area_mm2(),
        surviving_area_mm2,
        pruned_dead_copper_islands,
        pruned_dead_copper_area_mm2,
        thermal_relief_count,
        foreign_clearance_cutouts: foreign_cutouts,
        islands,
    })
}

/// Decompose a connected grid island into hole-respecting merged horizontal slab
/// rectangles so every interior foreign-net via antipad, pad clearance, and thermal
/// gap is physically void in KiCad `(filled_polygon ...)` exports.
fn build_hole_free_slab_polygons(
    cells: &[(usize, usize)],
    x0: f64,
    y0: f64,
    step_x: f64,
    step_y: f64,
) -> Vec<Vec<Point2D>> {
    let mut rows: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &(gx, gy) in cells {
        rows.entry(gy).or_default().push(gx);
    }

    let mut active: BTreeMap<(usize, usize), (usize, usize)> = BTreeMap::new();
    let mut finished: Vec<(usize, usize, usize, usize)> = Vec::new();

    for (gy, mut xs) in rows {
        xs.sort_unstable();
        xs.dedup();
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < xs.len() {
            let start = xs[i];
            let mut end = start + 1;
            while i + 1 < xs.len() && xs[i + 1] == end {
                i += 1;
                end += 1;
            }
            runs.push((start, end));
            i += 1;
        }

        let mut next_active: BTreeMap<(usize, usize), (usize, usize)> = BTreeMap::new();
        for run in runs {
            if let Some(&(ys, ye)) = active.get(&run) {
                if ye == gy {
                    next_active.insert(run, (ys, gy + 1));
                    continue;
                }
            }
            next_active.insert(run, (gy, gy + 1));
        }

        for (run, (ys, ye)) in active {
            if !matches!(next_active.get(&run), Some(&(nys, _)) if nys == ys) {
                finished.push((run.0, run.1, ys, ye));
            }
        }
        active = next_active;
    }

    for (run, (ys, ye)) in active {
        finished.push((run.0, run.1, ys, ye));
    }

    finished
        .into_iter()
        .map(|(xs, xe, ys, ye)| {
            let ax = x0 + (xs as f64) * step_x;
            let bx = x0 + (xe as f64) * step_x;
            let ay = y0 + (ys as f64) * step_y;
            let by = y0 + (ye as f64) * step_y;
            vec![
                Point2D { x_mm: ax, y_mm: ay },
                Point2D { x_mm: bx, y_mm: ay },
                Point2D { x_mm: bx, y_mm: by },
                Point2D { x_mm: ax, y_mm: by },
            ]
        })
        .collect()
}

/// Geometric copper-pour island clearance verification report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PourClearanceAudit {
    pub pour_id: String,
    pub islands_checked: usize,
    pub slabs_checked: usize,
    pub required_clearance_mm: f64,
    pub min_foreign_clearance_mm: f64,
    pub clean: bool,
    pub violations: Vec<String>,
}

fn rect_bounds(poly: &[Point2D]) -> Option<(f64, f64, f64, f64)> {
    if poly.len() < 3 {
        return None;
    }
    let mut x0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y0 = f64::INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for p in poly {
        x0 = x0.min(p.x_mm);
        x1 = x1.max(p.x_mm);
        y0 = y0.min(p.y_mm);
        y1 = y1.max(p.y_mm);
    }
    Some((x0, y0, x1, y1))
}

fn rect_to_point_dist(rect: (f64, f64, f64, f64), px: f64, py: f64) -> f64 {
    let (x0, y0, x1, y1) = rect;
    let dx = (x0 - px).max(0.0).max(px - x1);
    let dy = (y0 - py).max(0.0).max(py - y1);
    dx.hypot(dy)
}

fn rect_to_rect_dist(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> f64 {
    let (ax0, ay0, ax1, ay1) = a;
    let (bx0, by0, bx1, by1) = b;
    let dx = (ax0 - bx1).max(0.0).max(bx0 - ax1);
    let dy = (ay0 - by1).max(0.0).max(by0 - ay1);
    dx.hypot(dy)
}

fn seg_intersects_rect(rect: (f64, f64, f64, f64), seg: (f64, f64, f64, f64)) -> bool {
    let (x0, y0, x1, y1) = rect;
    let (sx1, sy1, sx2, sy2) = seg;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    let dx = sx2 - sx1;
    let dy = sy2 - sy1;
    for (p, q) in [
        (-dx, sx1 - x0),
        (dx, x1 - sx1),
        (-dy, sy1 - y0),
        (dy, y1 - sy1),
    ] {
        if p.abs() <= 1e-12 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return false;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return false;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    t0 <= t1
}

fn rect_to_segment_dist(rect: (f64, f64, f64, f64), seg: (f64, f64, f64, f64)) -> f64 {
    if seg_intersects_rect(rect, seg) {
        return 0.0;
    }
    let (x0, y0, x1, y1) = rect;
    let (sx1, sy1, sx2, sy2) = seg;
    let mut d = rect_to_point_dist(rect, sx1, sy1).min(rect_to_point_dist(rect, sx2, sy2));
    for (cx, cy) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
        d = d.min(point_to_segment_dist(cx, cy, sx1, sy1, sx2, sy2));
    }
    d
}

/// Independently audit every surviving copper-pour slab polygon against all foreign-net pads,
/// vias, and same-layer trace segments to certify copper-pour island clearance signoff.
pub fn audit_pour_island_clearances(
    pour: &CopperPour,
    result: &PourBooleanResult,
    board: &PcbBoard,
    footprints: &[PlacedFootprint],
) -> PourClearanceAudit {
    let required = pour.clearance_mm.max(0.25);
    let mut min_gap = f64::INFINITY;
    let mut slabs_checked = 0usize;
    let mut violations = Vec::new();

    for (island_idx, island) in result.islands.iter().enumerate() {
        for slab in &island.filled_polygons {
            let Some(rect) = rect_bounds(slab) else {
                continue;
            };
            slabs_checked += 1;

            for fp in footprints {
                for pad in fp.absolute_pads() {
                    if !pad.on_layer(pour.layer) || pad.net == pour.net {
                        continue;
                    }
                    let pad_rect = (
                        pad.x_mm - 0.5 * pad.width_mm,
                        pad.y_mm - 0.5 * pad.height_mm,
                        pad.x_mm + 0.5 * pad.width_mm,
                        pad.y_mm + 0.5 * pad.height_mm,
                    );
                    let gap = rect_to_rect_dist(rect, pad_rect);
                    min_gap = min_gap.min(gap);
                    if gap + 1e-6 < required {
                        violations.push(format!(
                            "island {island_idx} clearance to foreign pad {}.{} ({}) is {:.3} mm < {:.3} mm",
                            pad.refdes, pad.pin, pad.net, gap, required
                        ));
                    }
                }
            }

            for via in &board.vias {
                if via.net == pour.net {
                    continue;
                }
                let r_via = 0.5 * via.pad_diameter_mm.max(via.drill_mm);
                let gap = (rect_to_point_dist(rect, via.x_mm, via.y_mm) - r_via).max(0.0);
                min_gap = min_gap.min(gap);
                if gap + 1e-6 < required {
                    violations.push(format!(
                        "island {island_idx} clearance to foreign via {} ({}) is {:.3} mm < {:.3} mm",
                        via.id, via.net, gap, required
                    ));
                }
            }

            for seg in &board.segments {
                if seg.layer != pour.layer || seg.net == pour.net {
                    continue;
                }
                let seg_coords = (seg.x1_mm, seg.y1_mm, seg.x2_mm, seg.y2_mm);
                let gap = (rect_to_segment_dist(rect, seg_coords) - 0.5 * seg.width_mm).max(0.0);
                min_gap = min_gap.min(gap);
                if gap + 1e-6 < required {
                    violations.push(format!(
                        "island {island_idx} clearance to foreign trace {} ({}) is {:.3} mm < {:.3} mm",
                        seg.id, seg.net, gap, required
                    ));
                }
            }
        }
    }

    PourClearanceAudit {
        pour_id: pour.id.clone(),
        islands_checked: result.islands.len(),
        slabs_checked,
        required_clearance_mm: required,
        min_foreign_clearance_mm: if min_gap.is_finite() {
            min_gap
        } else {
            required
        },
        clean: violations.is_empty(),
        violations,
    }
}

/// Exact `i64` nanometer bounding box for a copper pour slab polygon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PourSlabBBoxNm {
    pub min_x: i64,
    pub min_y: i64,
    pub max_x: i64,
    pub max_y: i64,
}

/// Extract exact `i64` nanometer clearance bounding boxes for all surviving copper-pour slabs
/// so `SpatialIndexNm` can index copper pours alongside tracks, pads, and vias without drift.
pub fn extract_pour_clearance_bboxes_nm(
    pour: &CopperPour,
    result: &PourBooleanResult,
) -> Result<Vec<(String, crate::stackup::CopperLayer, PourSlabBBoxNm)>, String> {
    const MM_TO_NM: f64 = 1_000_000.0;
    let to_nm = |v: f64| -> Result<i64, String> {
        if !v.is_finite() {
            return Err(format!(
                "copper pour '{}' contains non-finite coordinate",
                pour.id
            ));
        }
        let scaled = (v * MM_TO_NM).round();
        if scaled.abs() > 1e15 {
            return Err(format!(
                "copper pour '{}' coordinate {v} mm exceeds i64 nm range",
                pour.id
            ));
        }
        Ok(scaled as i64)
    };
    let mut out = Vec::new();
    for (island_idx, island) in result.islands.iter().enumerate() {
        for (slab_idx, slab) in island.filled_polygons.iter().enumerate() {
            let Some((x0, y0, x1, y1)) = rect_bounds(slab) else {
                continue;
            };
            out.push((
                format!("{}_i{}_s{}", pour.id, island_idx, slab_idx),
                pour.layer,
                PourSlabBBoxNm {
                    min_x: to_nm(x0)?,
                    min_y: to_nm(y0)?,
                    max_x: to_nm(x1)?,
                    max_y: to_nm(y1)?,
                },
            ));
        }
    }
    Ok(out)
}
