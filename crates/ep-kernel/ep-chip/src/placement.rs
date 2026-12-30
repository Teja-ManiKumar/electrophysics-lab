//! Analytical electrostatic global placement, endcap/well-tap reservation,
//! Abacus row-snapped legalization, and timing-driven detailed placement (TODO V3-043).
//!
//! All physical layout coordinates are exact `i64` nanometers (`1 nm` DBU, zero snapping drift)
//! and all collections/tie-breaks are strictly deterministic for native and `wasm32` parity.

use crate::drc_geometry::{isqrt_i128, BBoxNm, RTreeNm};
use crate::floorplan::{Floorplan, FloorplanConfig, MacroSpec, RowOrientation};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Specification of a single movable standard cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacementCellSpec {
    pub id: String,
    /// Cell width in integer placement sites (`>= 1`).
    pub width_sites: usize,
    /// Relative timing-criticality weight (`>= 1.0` typical).
    #[serde(default = "default_weight")]
    pub timing_weight: f64,
}

fn default_weight() -> f64 {
    1.0
}

/// Pin connection inside a `PlacementNet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacementNetPin {
    /// Index into `cells` slice (`None` when pin is a fixed IO/macro terminal).
    #[serde(default)]
    pub cell_idx: Option<usize>,
    /// Offset from cell center (`nm`).
    #[serde(default)]
    pub x_offset_nm: i64,
    /// Offset from cell center (`nm`).
    #[serde(default)]
    pub y_offset_nm: i64,
    /// Explicit fixed coordinates (`nm`) for IO/macro pins when `cell_idx` is `None`.
    #[serde(default)]
    pub fixed_xy_nm: Option<(i64, i64)>,
}

/// Multi-pin weighted signal net for analytical global and detailed placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacementNet {
    pub name: String,
    pub pins: Vec<PlacementNetPin>,
    /// Timing weight (`>= 1.0` pulls critical-path endpoints closer).
    #[serde(default = "default_weight")]
    pub weight: f64,
}

/// Controls for electrostatic global placement, legalization, tap/endcap insertion, and detailed placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacementConfig {
    /// Spectral DCT-II Poisson grid resolution `M x M` (clamped to `[8, 64]`).
    pub grid_bins: usize,
    /// Target movable bin density in `(0.1, 1.0]`.
    pub target_density: f64,
    /// Maximum Nesterov global-placement iterations.
    pub max_global_iters: usize,
    /// Maximum allowed distance from any active cell to nearest well-tap (`nm`, SKY130A `tap.4 = 15_000`).
    pub well_tap_max_spacing_nm: i64,
    /// Width of inserted well-tap cells in placement sites.
    pub well_tap_width_sites: usize,
    /// Width of inserted boundary endcap cells in placement sites.
    pub endcap_width_sites: usize,
    /// Number of optimal-region + adjacent-swap detailed placement passes.
    pub detailed_placement_passes: usize,
    /// Deterministic PRNG seed for initial spread tie-breaking.
    pub seed: u64,
}

impl Default for PlacementConfig {
    fn default() -> Self {
        Self {
            grid_bins: 32,
            target_density: 0.78,
            max_global_iters: 80,
            well_tap_max_spacing_nm: 15_000,
            well_tap_width_sites: 3,
            endcap_width_sites: 1,
            detailed_placement_passes: 3,
            seed: 0x0043_5EED,
        }
    }
}

/// Infrastructure cell inserted automatically during row preparation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InfraCellKind {
    Endcap,
    WellTap,
}

/// Placed endcap or well-tap cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacedInfraCell {
    pub kind: InfraCellKind,
    pub row_index: usize,
    pub bbox_nm: BBoxNm,
    pub orientation: RowOrientation,
}

/// Placed and legalized movable standard cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacedCell {
    pub id: String,
    pub cell_idx: usize,
    pub row_index: usize,
    pub bbox_nm: BBoxNm,
    pub orientation: RowOrientation,
    pub width_sites: usize,
}

/// Complete placement, legalization, and detailed-placement result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacementResult {
    pub core_bbox_nm: BBoxNm,
    pub site_width_nm: i64,
    pub row_height_nm: i64,
    pub cells: Vec<PlacedCell>,
    pub infra_cells: Vec<PlacedInfraCell>,
    pub initial_hpwl_nm: i128,
    pub global_hpwl_nm: i128,
    pub legalized_hpwl_nm: i128,
    pub final_hpwl_nm: i128,
    pub weighted_initial_hpwl_nm: f64,
    pub weighted_final_hpwl_nm: f64,
    pub global_iters: usize,
    pub final_overflow: f64,
    pub overlap_count: usize,
    pub out_of_core_count: usize,
    pub max_tap_distance_nm: i64,
    pub site_aligned_count: usize,
    pub orientation_matched_count: usize,
    pub detailed_swaps_accepted: usize,
    pub free_site_capacity: usize,
    pub used_cell_sites: usize,
}

/// Row-index and exact `(x0_nm, y0_nm)` lower-left coordinates returned by Abacus legalization.
pub type LegalizedCoords = (Vec<usize>, Vec<i64>, Vec<i64>);

/// Free site-aligned horizontal placement sub-segment inside a standard-cell row
/// after endcap and well-tap reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeSubSegment {
    pub row_index: usize,
    pub x0_nm: i64,
    pub x1_nm: i64,
    pub y0_nm: i64,
}

impl FreeSubSegment {
    #[inline]
    fn width_nm(self) -> i64 {
        self.x1_nm - self.x0_nm
    }
    #[inline]
    fn site_cap(self, site_w: i64) -> usize {
        ((self.x1_nm - self.x0_nm) / site_w).max(0) as usize
    }
}

/// Precomputed separable 2D DCT-II / DST-II tables for fast Neumann-BC Poisson solving.
struct SpectralPoisson2D {
    m: usize,
    cos_x: Vec<f64>,
    sin_x: Vec<f64>,
    cos_y: Vec<f64>,
    sin_y: Vec<f64>,
    inv_eig: Vec<f64>,
    wu: Vec<f64>,
    wv: Vec<f64>,
    tmp: Vec<f64>,
    hat: Vec<f64>,
    phi_hat: Vec<f64>,
    ex_hat: Vec<f64>,
    ey_hat: Vec<f64>,
}

impl SpectralPoisson2D {
    fn new(m: usize, width: f64, height: f64) -> Self {
        let mut cos_x = vec![0.0; m * m];
        let mut sin_x = vec![0.0; m * m];
        for k in 0..m {
            let kf = k as f64;
            for i in 0..m {
                let ang = PI * kf * ((i as f64) + 0.5) / (m as f64);
                cos_x[k * m + i] = ang.cos();
                sin_x[k * m + i] = ang.sin();
            }
        }
        let cos_y = cos_x.clone();
        let sin_y = sin_x.clone();

        let wu: Vec<f64> = (0..m).map(|u| PI * (u as f64) / width).collect();
        let wv: Vec<f64> = (0..m).map(|v| PI * (v as f64) / height).collect();
        let mut inv_eig = vec![0.0; m * m];
        for v in 0..m {
            for u in 0..m {
                if u == 0 && v == 0 {
                    inv_eig[0] = 0.0;
                } else {
                    inv_eig[v * m + u] = 1.0 / (wu[u] * wu[u] + wv[v] * wv[v]);
                }
            }
        }
        let n = m * m;
        Self {
            m,
            cos_x,
            sin_x,
            cos_y,
            sin_y,
            inv_eig,
            wu,
            wv,
            tmp: vec![0.0; n],
            hat: vec![0.0; n],
            phi_hat: vec![0.0; n],
            ex_hat: vec![0.0; n],
            ey_hat: vec![0.0; n],
        }
    }

    /// Solve `-Laplacian(Phi) = rho - rho_avg` with zero-flux Neumann BCs and output
    /// analytic electric field `(ex, ey) = -grad(Phi)` at every bin center.
    fn solve_field(&mut self, rho: &[f64], ex_out: &mut [f64], ey_out: &mut [f64]) {
        let m = self.m;
        let n = m * m;
        let mean = rho.iter().sum::<f64>() / (n as f64);

        // 1. Forward 1D DCT-II along rows (X)
        let norm_factor = 2.0 / (m as f64);
        for by in 0..m {
            let row_off = by * m;
            for u in 0..m {
                let c_row = &self.cos_x[u * m..(u + 1) * m];
                let mut acc = 0.0;
                for bx in 0..m {
                    acc += (rho[row_off + bx] - mean) * c_row[bx];
                }
                let s = if u == 0 {
                    1.0 / (m as f64)
                } else {
                    norm_factor
                };
                self.tmp[row_off + u] = acc * s;
            }
        }

        // 2. Forward 1D DCT-II along cols (Y)
        for u in 0..m {
            for v in 0..m {
                let c_row = &self.cos_y[v * m..(v + 1) * m];
                let mut acc = 0.0;
                for by in 0..m {
                    acc += self.tmp[by * m + u] * c_row[by];
                }
                let s = if v == 0 {
                    1.0 / (m as f64)
                } else {
                    norm_factor
                };
                self.hat[v * m + u] = acc * s;
            }
        }

        // 3. Spectral Poisson inversion + spectral gradient
        for v in 0..m {
            let row_off = v * m;
            let wv = self.wv[v];
            for u in 0..m {
                let idx = row_off + u;
                let phi = self.hat[idx] * self.inv_eig[idx];
                self.phi_hat[idx] = phi;
                self.ex_hat[idx] = self.wu[u] * phi;
                self.ey_hat[idx] = wv * phi;
            }
        }

        // 4. Ex = IDCT_y(IDST_x(wu * phi_hat))
        for v in 0..m {
            let row_off = v * m;
            for bx in 0..m {
                let mut acc = 0.0;
                for u in 1..m {
                    acc += self.ex_hat[row_off + u] * self.sin_x[u * m + bx];
                }
                self.tmp[row_off + bx] = acc;
            }
        }
        for bx in 0..m {
            for by in 0..m {
                let mut acc = 0.0;
                for v in 0..m {
                    acc += self.tmp[v * m + bx] * self.cos_y[v * m + by];
                }
                ex_out[by * m + bx] = acc;
            }
        }

        // 5. Ey = IDST_y(IDCT_x(wv * phi_hat))
        for v in 1..m {
            let row_off = v * m;
            for bx in 0..m {
                let mut acc = 0.0;
                for u in 0..m {
                    acc += self.ey_hat[row_off + u] * self.cos_x[u * m + bx];
                }
                self.tmp[row_off + bx] = acc;
            }
        }
        for bx in 0..m {
            for by in 0..m {
                let mut acc = 0.0;
                for v in 1..m {
                    acc += self.tmp[v * m + bx] * self.sin_y[v * m + by];
                }
                ey_out[by * m + bx] = acc;
            }
        }
    }
}

#[inline]
fn next_rand_u64(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state
}

#[inline]
fn snap_down_rel(val: i64, base: i64, step: i64) -> i64 {
    base + ((val - base).div_euclid(step)) * step
}

#[inline]
fn snap_up_rel(val: i64, base: i64, step: i64) -> i64 {
    let rem = (val - base).rem_euclid(step);
    if rem == 0 {
        val
    } else {
        val + (step - rem)
    }
}

#[inline]
fn snap_nearest_rel(val: i64, base: i64, step: i64) -> i64 {
    let rel = val - base;
    let q = (rel as f64 / step as f64).round() as i64;
    base + q * step
}

fn validate_inputs(
    fp: &Floorplan,
    cells: &[PlacementCellSpec],
    nets: &[PlacementNet],
    cfg: &PlacementConfig,
) -> Result<(), String> {
    if fp.site_width_nm <= 0 || fp.row_height_nm <= 0 {
        return Err(format!(
            "non-physical floorplan grid: site_width_nm={}, row_height_nm={}",
            fp.site_width_nm, fp.row_height_nm
        ));
    }
    if fp.rows.is_empty() || fp.core_bbox_nm.is_empty() {
        return Err("floorplan has no usable standard-cell rows or empty core bbox".into());
    }
    if cells.is_empty() {
        return Err("placement requires at least one movable standard cell".into());
    }
    for (i, c) in cells.iter().enumerate() {
        if c.width_sites == 0 {
            return Err(format!("cell '{0}' (#{i}) has zero width_sites", c.id));
        }
        if !c.timing_weight.is_finite() || c.timing_weight <= 0.0 {
            return Err(format!(
                "cell '{}' (#{i}) has invalid timing_weight {}",
                c.id, c.timing_weight
            ));
        }
    }
    for net in nets {
        if !net.weight.is_finite() || net.weight <= 0.0 {
            return Err(format!(
                "net '{}' has invalid weight {}",
                net.name, net.weight
            ));
        }
        for p in &net.pins {
            if let Some(ci) = p.cell_idx {
                if ci >= cells.len() {
                    return Err(format!(
                        "net '{}' references out-of-bounds cell index {ci} (len={})",
                        net.name,
                        cells.len()
                    ));
                }
            } else if p.fixed_xy_nm.is_none() {
                return Err(format!(
                    "net '{}' has pin with neither cell_idx nor fixed_xy_nm",
                    net.name
                ));
            }
        }
    }
    if !cfg.target_density.is_finite() || cfg.target_density <= 0.1 || cfg.target_density > 1.0 {
        return Err(format!(
            "target_density {} out of physical bounds (0.1, 1.0]",
            cfg.target_density
        ));
    }
    if cfg.well_tap_max_spacing_nm <= 0 || cfg.well_tap_width_sites == 0 {
        return Err("well_tap_max_spacing_nm and well_tap_width_sites must be > 0".into());
    }
    Ok(())
}

/// Partition `Floorplan::rows` into free site-aligned sub-segments after inserting mandatory
/// endcap cells at segment boundaries and periodic well-taps strictly spaced `<= max_tap_spacing_nm`.
fn reserve_endcaps_and_well_taps(
    fp: &Floorplan,
    cfg: &PlacementConfig,
) -> (Vec<PlacedInfraCell>, Vec<FreeSubSegment>, usize) {
    let site_w = fp.site_width_nm;
    let endcap_w = (cfg.endcap_width_sites as i64) * site_w;
    let tap_w = (cfg.well_tap_width_sites as i64) * site_w;
    // Keep edge-to-edge gap between consecutive well-taps safely below `well_tap_max_spacing_nm`.
    let max_gap = (cfg.well_tap_max_spacing_nm - site_w * 2).max(site_w);

    let mut infra = Vec::new();
    let mut free_segs = Vec::new();
    let mut total_free_sites = 0usize;

    for row in &fp.rows {
        for &(raw_x0, raw_x1) in &row.segments_nm {
            let sx0 = snap_up_rel(raw_x0, fp.core_bbox_nm.x0, site_w);
            let sx1 = snap_down_rel(raw_x1, fp.core_bbox_nm.x0, site_w);
            if sx1 <= sx0 {
                continue;
            }
            let seg_w = sx1 - sx0;
            let (inner_x0, inner_x1) = if endcap_w > 0 && seg_w >= 2 * endcap_w + tap_w + site_w {
                infra.push(PlacedInfraCell {
                    kind: InfraCellKind::Endcap,
                    row_index: row.row_index,
                    bbox_nm: BBoxNm::new(sx0, row.y0_nm, sx0 + endcap_w, row.y1_nm),
                    orientation: row.orientation,
                });
                infra.push(PlacedInfraCell {
                    kind: InfraCellKind::Endcap,
                    row_index: row.row_index,
                    bbox_nm: BBoxNm::new(sx1 - endcap_w, row.y0_nm, sx1, row.y1_nm),
                    orientation: row.orientation,
                });
                (sx0 + endcap_w, sx1 - endcap_w)
            } else {
                (sx0, sx1)
            };

            let inner_w = inner_x1 - inner_x0;
            if inner_w < site_w {
                continue;
            }

            // Place periodic well-taps inside `[inner_x0, inner_x1]`.
            let mut tap_positions: Vec<i64> = Vec::new();
            if inner_w >= tap_w {
                if inner_w <= max_gap + tap_w {
                    // Single centered tap guarantees every point in this segment is within `max_gap/2`.
                    let mid = inner_x0 + (inner_w - tap_w) / 2;
                    tap_positions.push(snap_down_rel(mid, inner_x0, site_w));
                } else {
                    // Place taps near start, periodically at stride <= max_gap + tap_w, and at end.
                    let step = snap_down_rel((max_gap + tap_w).max(tap_w + site_w), 0, site_w)
                        .max(tap_w + site_w);
                    let mut tx = inner_x0;
                    while tx + tap_w <= inner_x1 {
                        tap_positions.push(tx);
                        if tx + step + tap_w > inner_x1 {
                            break;
                        }
                        tx += step;
                    }
                    let last_tx = inner_x1 - tap_w;
                    if let Some(&prev) = tap_positions.last() {
                        if last_tx - (prev + tap_w) > max_gap
                            || (last_tx > prev && inner_x1 - (prev + tap_w) > max_gap)
                        {
                            tap_positions.push(last_tx);
                        }
                    }
                }
            }

            let mut cursor = inner_x0;
            for tx in tap_positions {
                if tx > cursor {
                    let seg = FreeSubSegment {
                        row_index: row.row_index,
                        x0_nm: cursor,
                        x1_nm: tx,
                        y0_nm: row.y0_nm,
                    };
                    total_free_sites += seg.site_cap(site_w);
                    free_segs.push(seg);
                }
                infra.push(PlacedInfraCell {
                    kind: InfraCellKind::WellTap,
                    row_index: row.row_index,
                    bbox_nm: BBoxNm::new(tx, row.y0_nm, tx + tap_w, row.y1_nm),
                    orientation: row.orientation,
                });
                cursor = tx + tap_w;
            }
            if inner_x1 > cursor {
                let seg = FreeSubSegment {
                    row_index: row.row_index,
                    x0_nm: cursor,
                    x1_nm: inner_x1,
                    y0_nm: row.y0_nm,
                };
                total_free_sites += seg.site_cap(site_w);
                free_segs.push(seg);
            }
        }
    }

    (infra, free_segs, total_free_sites)
}

fn compute_hpwl(xs: &[f64], ys: &[f64], nets: &[PlacementNet]) -> (i128, f64) {
    let mut raw = 0i128;
    let mut weighted = 0.0_f64;
    for net in nets {
        if net.pins.len() < 2 {
            continue;
        }
        let mut x_min = f64::INFINITY;
        let mut x_max = f64::NEG_INFINITY;
        let mut y_min = f64::INFINITY;
        let mut y_max = f64::NEG_INFINITY;
        for p in &net.pins {
            let (px, py) = if let Some(ci) = p.cell_idx {
                (xs[ci] + p.x_offset_nm as f64, ys[ci] + p.y_offset_nm as f64)
            } else {
                let (fx, fy) = p.fixed_xy_nm.unwrap_or((0, 0));
                (fx as f64, fy as f64)
            };
            x_min = x_min.min(px);
            x_max = x_max.max(px);
            y_min = y_min.min(py);
            y_max = y_max.max(py);
        }
        let hpwl = ((x_max - x_min) + (y_max - y_min)).max(0.0);
        raw += hpwl.round() as i128;
        weighted += net.weight * hpwl;
    }
    (raw, weighted)
}

fn compute_hpwl_i64(cell_boxes: &[BBoxNm], nets: &[PlacementNet]) -> (i128, f64) {
    let mut raw = 0i128;
    let mut weighted = 0.0_f64;
    for net in nets {
        if net.pins.len() < 2 {
            continue;
        }
        let mut x_min = i64::MAX;
        let mut x_max = i64::MIN;
        let mut y_min = i64::MAX;
        let mut y_max = i64::MIN;
        for p in &net.pins {
            let (px, py) = if let Some(ci) = p.cell_idx {
                let b = cell_boxes[ci];
                (
                    (b.x0 + b.x1) / 2 + p.x_offset_nm,
                    (b.y0 + b.y1) / 2 + p.y_offset_nm,
                )
            } else {
                p.fixed_xy_nm.unwrap_or((0, 0))
            };
            x_min = x_min.min(px);
            x_max = x_max.max(px);
            y_min = y_min.min(py);
            y_max = y_max.max(py);
        }
        let hpwl = ((x_max - x_min) + (y_max - y_min)) as i128;
        raw += hpwl;
        weighted += net.weight * (hpwl as f64);
    }
    (raw, weighted)
}

/// Evaluate electrostatic global placement using WA-HPWL + 2D DCT-II Poisson density repulsion
/// with Nesterov accelerated gradient descent.
fn run_global_placement(
    fp: &Floorplan,
    cells: &[PlacementCellSpec],
    nets: &[PlacementNet],
    cfg: &PlacementConfig,
) -> (Vec<f64>, Vec<f64>, usize, f64, i128, f64) {
    let n = cells.len();
    let core = fp.core_bbox_nm;
    let core_w = core.width() as f64;
    let core_h = core.height() as f64;
    let cx0 = core.x0 as f64;
    let cy0 = core.y0 as f64;

    let cell_w: Vec<f64> = cells
        .iter()
        .map(|c| (c.width_sites as i64 * fp.site_width_nm) as f64)
        .collect();
    let cell_h = fp.row_height_nm as f64;
    let cell_area: Vec<f64> = cell_w.iter().map(|&w| w * cell_h).collect();
    let total_mov_area: f64 = cell_area.iter().sum();

    // Deterministic spread initial positions around the core center
    let mut rng = cfg.seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut xs = vec![0.0_f64; n];
    let mut ys = vec![0.0_f64; n];
    for i in 0..n {
        let rx = ((next_rand_u64(&mut rng) >> 11) as f64) / ((1u64 << 53) as f64);
        let ry = ((next_rand_u64(&mut rng) >> 11) as f64) / ((1u64 << 53) as f64);
        xs[i] = cx0 + (0.20 + 0.60 * rx) * core_w;
        ys[i] = cy0 + (0.20 + 0.60 * ry) * core_h;
    }

    let (init_hpwl, init_whpwl) = compute_hpwl(&xs, &ys, nets);

    let m = cfg.grid_bins.clamp(8, 64);
    let bin_w = core_w / (m as f64);
    let bin_h = core_h / (m as f64);
    let bin_area = bin_w * bin_h;
    let inv_bw = 1.0 / bin_w;
    let inv_bh = 1.0 / bin_h;
    let gamma_x = (0.5 * bin_w).max(fp.site_width_nm as f64);
    let gamma_y = (0.5 * bin_h).max(fp.row_height_nm as f64);

    // Precompute fixed macro blockage density map (scaled to bin capacity)
    let mut fixed_rho = vec![0.0_f64; m * m];
    for mp in &fp.macros {
        let hb = mp.halo_bbox_nm;
        let bx0 =
            (((hb.x0 as f64 - cx0) * inv_bw).floor() as isize).clamp(0, (m - 1) as isize) as usize;
        let bx1 =
            (((hb.x1 as f64 - cx0) * inv_bw).floor() as isize).clamp(0, (m - 1) as isize) as usize;
        let by0 =
            (((hb.y0 as f64 - cy0) * inv_bh).floor() as isize).clamp(0, (m - 1) as isize) as usize;
        let by1 =
            (((hb.y1 as f64 - cy0) * inv_bh).floor() as isize).clamp(0, (m - 1) as isize) as usize;
        for by in by0..=by1 {
            let b_y0 = cy0 + (by as f64) * bin_h;
            let b_y1 = b_y0 + bin_h;
            let oy = (b_y1.min(hb.y1 as f64) - b_y0.max(hb.y0 as f64)).max(0.0);
            for bx in bx0..=bx1 {
                let b_x0 = cx0 + (bx as f64) * bin_w;
                let b_x1 = b_x0 + bin_w;
                let ox = (b_x1.min(hb.x1 as f64) - b_x0.max(hb.x0 as f64)).max(0.0);
                fixed_rho[by * m + bx] += ox * oy * cfg.target_density;
            }
        }
    }

    // Precompute degree-based wirelength preconditioner term per cell
    let mut wl_pre = vec![1.0_f64; n];
    for net in nets {
        let deg = net.pins.len().max(2) as f64;
        let contrib = net.weight / deg;
        for p in &net.pins {
            if let Some(ci) = p.cell_idx {
                wl_pre[ci] += contrib;
            }
        }
    }

    let mut poisson = SpectralPoisson2D::new(m, core_w, core_h);
    let mut rho = vec![0.0_f64; m * m];
    let mut ex = vec![0.0_f64; m * m];
    let mut ey = vec![0.0_f64; m * m];

    let mut ux = xs.clone();
    let mut uy = ys.clone();
    let mut vx = xs.clone();
    let mut vy = ys.clone();
    let mut g_wl_x = vec![0.0_f64; n];
    let mut g_wl_y = vec![0.0_f64; n];
    let mut g_d_x = vec![0.0_f64; n];
    let mut g_d_y = vec![0.0_f64; n];
    let mut gx = vec![0.0_f64; n];
    let mut gy = vec![0.0_f64; n];
    let mut prev_ux = ux.clone();
    let mut prev_uy = uy.clone();
    let mut prev_gx = vec![0.0_f64; n];
    let mut prev_gy = vec![0.0_f64; n];

    let mut nest_a = 1.0_f64;
    let mut lambda = 0.0_f64;
    let mut final_overflow = 1.0_f64;
    let mut best_xs = xs.clone();
    let mut best_ys = ys.clone();
    let mut best_score = f64::INFINITY;
    let mut iters_done = 0usize;

    let inv_gx = 1.0 / gamma_x;
    let inv_gy = 1.0 / gamma_y;

    for iter in 0..cfg.max_global_iters {
        iters_done = iter + 1;
        // 1. Exact WA-HPWL gradient
        g_wl_x.fill(0.0);
        g_wl_y.fill(0.0);
        let mut net_x_exp_p = Vec::new();
        let mut net_x_exp_n = Vec::new();
        let mut net_y_exp_p = Vec::new();
        let mut net_y_exp_n = Vec::new();

        for net in nets {
            let np = net.pins.len();
            if np < 2 {
                continue;
            }
            let mut xmin = f64::INFINITY;
            let mut xmax = f64::NEG_INFINITY;
            let mut ymin = f64::INFINITY;
            let mut ymax = f64::NEG_INFINITY;
            for p in &net.pins {
                let (px, py) = if let Some(ci) = p.cell_idx {
                    (ux[ci] + p.x_offset_nm as f64, uy[ci] + p.y_offset_nm as f64)
                } else {
                    let (fx, fy) = p.fixed_xy_nm.unwrap_or((0, 0));
                    (fx as f64, fy as f64)
                };
                xmin = xmin.min(px);
                xmax = xmax.max(px);
                ymin = ymin.min(py);
                ymax = ymax.max(py);
            }

            net_x_exp_p.clear();
            net_x_exp_n.clear();
            net_y_exp_p.clear();
            net_y_exp_n.clear();
            let (mut spx, mut tpx, mut snx, mut tnx) = (0.0, 0.0, 0.0, 0.0);
            let (mut spy, mut tpy, mut sny, mut tny) = (0.0, 0.0, 0.0, 0.0);

            for p in &net.pins {
                let (px, py) = if let Some(ci) = p.cell_idx {
                    (ux[ci] + p.x_offset_nm as f64, uy[ci] + p.y_offset_nm as f64)
                } else {
                    let (fx, fy) = p.fixed_xy_nm.unwrap_or((0, 0));
                    (fx as f64, fy as f64)
                };
                let epx = ((px - xmax) * inv_gx).clamp(-40.0, 0.0).exp();
                let enx = ((xmin - px) * inv_gx).clamp(-40.0, 0.0).exp();
                let epy = ((py - ymax) * inv_gy).clamp(-40.0, 0.0).exp();
                let eny = ((ymin - py) * inv_gy).clamp(-40.0, 0.0).exp();
                net_x_exp_p.push((px, epx));
                net_x_exp_n.push((px, enx));
                net_y_exp_p.push((py, epy));
                net_y_exp_n.push((py, eny));
                spx += epx;
                tpx += px * epx;
                snx += enx;
                tnx += px * enx;
                spy += epy;
                tpy += py * epy;
                sny += eny;
                tny += py * eny;
            }
            let wx_p = tpx / spx.max(1e-30);
            let wx_n = tnx / snx.max(1e-30);
            let wy_p = tpy / spy.max(1e-30);
            let wy_n = tny / sny.max(1e-30);
            let w_net = net.weight;

            for (k, p) in net.pins.iter().enumerate() {
                let Some(ci) = p.cell_idx else { continue };
                let (px, epx) = net_x_exp_p[k];
                let (_, enx) = net_x_exp_n[k];
                let dpx = (epx / spx.max(1e-30)) * (1.0 + (px - wx_p) * inv_gx);
                let dnx = (enx / snx.max(1e-30)) * (1.0 - (px - wx_n) * inv_gx);
                g_wl_x[ci] += w_net * (dpx - dnx);

                let (py, epy) = net_y_exp_p[k];
                let (_, eny) = net_y_exp_n[k];
                let dpy = (epy / spy.max(1e-30)) * (1.0 + (py - wy_p) * inv_gy);
                let dny = (eny / sny.max(1e-30)) * (1.0 - (py - wy_n) * inv_gy);
                g_wl_y[ci] += w_net * (dpy - dny);
            }
        }

        // 2. Build bin density map and solve 2D DCT-II Poisson equation
        rho.copy_from_slice(&fixed_rho);
        let mut mov_overflow_area = 0.0_f64;
        for i in 0..n {
            let bx =
                (((ux[i] - cx0) * inv_bw).floor() as isize).clamp(0, (m - 1) as isize) as usize;
            let by =
                (((uy[i] - cy0) * inv_bh).floor() as isize).clamp(0, (m - 1) as isize) as usize;
            rho[by * m + bx] += cell_area[i];
        }
        let bin_cap = bin_area * cfg.target_density;
        for &val in &rho {
            if val > bin_cap {
                mov_overflow_area += val - bin_cap;
            }
        }
        final_overflow = mov_overflow_area / total_mov_area.max(1.0);

        poisson.solve_field(&rho, &mut ex, &mut ey);

        // Interpolate electric field gradient (grad density potential = -q_i * E)
        let mut norm_wl = 0.0_f64;
        let mut norm_d = 0.0_f64;
        for i in 0..n {
            let fx = ((ux[i] - cx0) * inv_bw - 0.5).clamp(0.0, (m - 1) as f64);
            let fy = ((uy[i] - cy0) * inv_bh - 0.5).clamp(0.0, (m - 1) as f64);
            let bx0 = fx.floor() as usize;
            let by0 = fy.floor() as usize;
            let bx1 = (bx0 + 1).min(m - 1);
            let by1 = (by0 + 1).min(m - 1);
            let tx = fx - bx0 as f64;
            let ty = fy - by0 as f64;
            let e_x = (1.0 - tx) * (1.0 - ty) * ex[by0 * m + bx0]
                + tx * (1.0 - ty) * ex[by0 * m + bx1]
                + (1.0 - tx) * ty * ex[by1 * m + bx0]
                + tx * ty * ex[by1 * m + bx1];
            let e_y = (1.0 - tx) * (1.0 - ty) * ey[by0 * m + bx0]
                + tx * (1.0 - ty) * ey[by0 * m + bx1]
                + (1.0 - tx) * ty * ey[by1 * m + bx0]
                + tx * ty * ey[by1 * m + bx1];
            g_d_x[i] = -cell_area[i] * e_x;
            g_d_y[i] = -cell_area[i] * e_y;
            norm_wl += g_wl_x[i].abs() + g_wl_y[i].abs();
            norm_d += g_d_x[i].abs() + g_d_y[i].abs();
        }

        // Dynamic density penalty multiplier (starts gently, ramps to spread crowded bins)
        if iter == 0 {
            lambda = if norm_d > 1e-18 && norm_wl > 1e-18 {
                (0.05 * norm_wl) / norm_d
            } else {
                1e-6
            };
        } else if final_overflow > 0.12 {
            lambda *= 1.07;
        } else {
            lambda *= 1.02;
        }

        for i in 0..n {
            let pre = (wl_pre[i] + lambda * cell_area[i] * 1e-6).max(1.0);
            gx[i] = (g_wl_x[i] + lambda * g_d_x[i]) / pre;
            gy[i] = (g_wl_y[i] + lambda * g_d_y[i]) / pre;
        }

        // Adaptive Lipschitz step-size
        let alpha = if iter == 0 {
            (0.04 * core_w.min(core_h)) / (1.0 + norm_wl / (n as f64).max(1.0))
        } else {
            let mut du2 = 0.0_f64;
            let mut dg2 = 0.0_f64;
            for i in 0..n {
                let dx = ux[i] - prev_ux[i];
                let dy = uy[i] - prev_uy[i];
                let dgx = gx[i] - prev_gx[i];
                let dgy = gy[i] - prev_gy[i];
                du2 += dx * dx + dy * dy;
                dg2 += dgx * dgx + dgy * dgy;
            }
            if dg2 > 1e-24 && du2 > 1e-24 {
                (du2.sqrt() / dg2.sqrt()).clamp(1.0, 0.10 * core_w.min(core_h))
            } else {
                0.02 * core_w.min(core_h)
            }
        };

        prev_ux.copy_from_slice(&ux);
        prev_uy.copy_from_slice(&uy);
        prev_gx.copy_from_slice(&gx);
        prev_gy.copy_from_slice(&gy);

        // Nesterov momentum update + strict core clamping
        let nest_a_next = 0.5 * (1.0 + (1.0 + 4.0 * nest_a * nest_a).sqrt());
        let beta = (nest_a - 1.0) / nest_a_next;
        nest_a = nest_a_next;

        for i in 0..n {
            let hw = 0.5 * cell_w[i];
            let hh = 0.5 * cell_h;
            let new_vx = (ux[i] - alpha * gx[i]).clamp(cx0 + hw, cx0 + core_w - hw);
            let new_vy = (uy[i] - alpha * gy[i]).clamp(cy0 + hh, cy0 + core_h - hh);
            ux[i] = (new_vx + beta * (new_vx - vx[i])).clamp(cx0 + hw, cx0 + core_w - hw);
            uy[i] = (new_vy + beta * (new_vy - vy[i])).clamp(cy0 + hh, cy0 + core_h - hh);
            vx[i] = new_vx;
            vy[i] = new_vy;
        }

        // Track best balanced global solution (after spreading begins)
        if iter >= 12 {
            let (_, wh) = compute_hpwl(&vx, &vy, nets);
            let score = wh * (1.0 + 3.0 * final_overflow.max(0.0));
            if score < best_score {
                best_score = score;
                best_xs.copy_from_slice(&vx);
                best_ys.copy_from_slice(&vy);
            }
        }
        if iter >= 20 && final_overflow < 0.08 {
            break;
        }
    }

    if best_score.is_finite() {
        xs = best_xs;
        ys = best_ys;
    } else {
        xs = vx;
        ys = vy;
    }
    (xs, ys, iters_done, final_overflow, init_hpwl, init_whpwl)
}

/// Abacus dynamic-programming cluster inside a single free sub-segment.
#[derive(Clone)]
struct AbacusCluster {
    x_nm: i64,
    weight: f64,
    q: f64,
    width_nm: i64,
    cells: Vec<usize>,
}

impl AbacusCluster {
    fn add_cell(&mut self, ci: usize, target_x: f64, cell_w: i64, cell_wt: f64) {
        self.cells.push(ci);
        self.weight += cell_wt;
        self.q += cell_wt * (target_x - self.width_nm as f64);
        self.width_nm += cell_w;
    }

    fn add_cluster(&mut self, other: &AbacusCluster) {
        self.weight += other.weight;
        self.q += other.q - other.weight * (self.width_nm as f64);
        self.width_nm += other.width_nm;
        self.cells.extend_from_slice(&other.cells);
    }
}

fn collapse_clusters(clusters: &mut Vec<AbacusCluster>, seg_x0: i64, seg_x1: i64, site_w: i64) {
    loop {
        let len = clusters.len();
        if len == 0 {
            break;
        }
        let c = &mut clusters[len - 1];
        let raw_x = (c.q / c.weight.max(1e-12)).round() as i64;
        let max_x = seg_x1 - c.width_nm;
        c.x_nm = snap_nearest_rel(raw_x, seg_x0, site_w).clamp(seg_x0, max_x.max(seg_x0));

        if len >= 2 {
            let prev_end = clusters[len - 2].x_nm + clusters[len - 2].width_nm;
            if prev_end > clusters[len - 1].x_nm {
                let last = clusters.pop().expect("len >= 2");
                clusters[len - 2].add_cluster(&last);
                continue;
            }
        }
        break;
    }
}

fn abacus_place_trial(
    existing: &[AbacusCluster],
    ci: usize,
    target_x: f64,
    cell_w: i64,
    cell_wt: f64,
    seg: FreeSubSegment,
    site_w: i64,
) -> Option<Vec<AbacusCluster>> {
    let mut trial = existing.to_vec();
    let clamped_tx = target_x.clamp(seg.x0_nm as f64, (seg.x1_nm - cell_w) as f64);
    let mut placed_new = false;
    if let Some(last) = trial.last_mut() {
        let last_end = last.x_nm + last.width_nm;
        if (clamped_tx.round() as i64) < last_end {
            last.add_cell(ci, clamped_tx, cell_w, cell_wt);
            placed_new = true;
        }
    }
    if !placed_new {
        let init_x = snap_nearest_rel(clamped_tx.round() as i64, seg.x0_nm, site_w)
            .clamp(seg.x0_nm, seg.x1_nm - cell_w);
        trial.push(AbacusCluster {
            x_nm: init_x,
            weight: cell_wt,
            q: cell_wt * clamped_tx,
            width_nm: cell_w,
            cells: vec![ci],
        });
    }
    collapse_clusters(&mut trial, seg.x0_nm, seg.x1_nm, site_w);
    Some(trial)
}

/// Legalize movable cells onto `free_segs` using row-bucketed Abacus clustering with exact
/// `i64` site-pitch snapping. Fails closed if any cell cannot fit.
pub fn abacus_legalize_cells(
    fp: &Floorplan,
    cells: &[PlacementCellSpec],
    free_segs: &[FreeSubSegment],
    target_xs: &[f64],
    target_ys: &[f64],
) -> Result<LegalizedCoords, String> {
    let n = cells.len();
    let site_w = fp.site_width_nm;
    let row_h = fp.row_height_nm;

    let cell_w_nm: Vec<i64> = cells
        .iter()
        .map(|c| c.width_sites as i64 * site_w)
        .collect();
    let total_cell_sites: usize = cells.iter().map(|c| c.width_sites).sum();
    let free_sites: usize = free_segs.iter().map(|s| s.site_cap(site_w)).sum();
    if total_cell_sites > free_sites {
        return Err(format!(
            "over-utilized core: movable cell width {total_cell_sites} sites exceeds free capacity {free_sites} sites after endcap/well-tap reservation"
        ));
    }

    // Group free segments by row for fast local search
    let num_rows = fp.rows.len();
    let mut row_segs: Vec<Vec<usize>> = vec![Vec::new(); num_rows];
    for (si, seg) in free_segs.iter().enumerate() {
        row_segs[seg.row_index].push(si);
    }

    let mut seg_used_nm = vec![0i64; free_segs.len()];
    let mut seg_clusters: Vec<Vec<AbacusCluster>> = vec![Vec::new(); free_segs.len()];

    // Deterministic left-to-right sort (primary Abacus order)
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        target_xs[a]
            .total_cmp(&target_xs[b])
            .then_with(|| target_ys[a].total_cmp(&target_ys[b]))
            .then_with(|| a.cmp(&b))
    });

    for &ci in &order {
        let cw = cell_w_nm[ci];
        let cwt = cells[ci].timing_weight;
        let tx = target_xs[ci] - 0.5 * (cw as f64);
        let ty = target_ys[ci] - 0.5 * (row_h as f64);
        let home_row = (((ty - fp.core_bbox_nm.y0 as f64) / row_h as f64).round() as isize)
            .clamp(0, (num_rows - 1) as isize) as usize;

        let mut best: Option<(f64, usize, Vec<AbacusCluster>)> = None;
        let max_radius = num_rows;

        for rad in 0..max_radius {
            if let Some((best_cost, _, _)) = &best {
                let min_dy = (rad as f64) * (row_h as f64);
                if min_dy * min_dy > *best_cost {
                    break;
                }
            }
            let r_lo = home_row.saturating_sub(rad);
            let r_hi = (home_row + rad).min(num_rows - 1);
            let candidates: [usize; 2] = [r_lo, r_hi];
            let count = if r_lo == r_hi { 1 } else { 2 };

            for &r in &candidates[..count] {
                for &si in &row_segs[r] {
                    let seg = free_segs[si];
                    if seg_used_nm[si] + cw > seg.width_nm() {
                        continue;
                    }
                    // Quick lower-bound check before cloning clusters
                    let dy = (seg.y0_nm as f64) - ty;
                    let dx_lb = if tx < seg.x0_nm as f64 {
                        seg.x0_nm as f64 - tx
                    } else if tx > (seg.x1_nm - cw) as f64 {
                        tx - (seg.x1_nm - cw) as f64
                    } else {
                        0.0
                    };
                    if let Some((bc, _, _)) = &best {
                        if dx_lb * dx_lb + dy * dy >= *bc {
                            continue;
                        }
                    }

                    // Estimate actual Abacus placement coordinate (exact end of last cluster if overlapping)
                    let mut est_x = snap_nearest_rel(tx.round() as i64, seg.x0_nm, site_w)
                        .clamp(seg.x0_nm, seg.x1_nm - cw);
                    if let Some(last) = seg_clusters[si].last() {
                        let lend = last.x_nm + last.width_nm;
                        if est_x < lend {
                            // Use conservative shift if cluster can slide left, else end
                            let slack_right = (seg.x1_nm - cw) - lend;
                            est_x = if slack_right >= 0 {
                                lend
                            } else {
                                seg.x1_nm - cw
                            };
                        }
                    }
                    let dx = (est_x as f64) - tx;
                    let cost = dx * dx + dy * dy;
                    if best.as_ref().is_none_or(|(bc, _, _)| cost < *bc) {
                        if let Some(trial) =
                            abacus_place_trial(&seg_clusters[si], ci, tx, cw, cwt, seg, site_w)
                        {
                            best = Some((cost, si, trial));
                        }
                    }
                }
            }
        }

        let Some((_, best_si, best_clusters)) = best else {
            return Err(format!(
                "Abacus legalization failed: no free row sub-segment can accommodate cell '{}' ({cw} nm wide)",
                cells[ci].id
            ));
        };
        seg_used_nm[best_si] += cw;
        seg_clusters[best_si] = best_clusters;
    }

    // Materialize exact cell coordinates with strict site alignment inside each sub-segment
    let mut cell_row = vec![0usize; n];
    let mut cell_x0 = vec![0i64; n];
    let mut cell_y0 = vec![0i64; n];

    for (si, clusters) in seg_clusters.iter().enumerate() {
        let seg = free_segs[si];
        let mut cursor = seg.x0_nm;
        for cl in clusters {
            let mut x = cl.x_nm.max(cursor);
            x = snap_up_rel(x, seg.x0_nm, site_w);
            for &ci in &cl.cells {
                let cw = cell_w_nm[ci];
                cell_row[ci] = seg.row_index;
                cell_x0[ci] = x;
                cell_y0[ci] = seg.y0_nm;
                x += cw;
            }
            cursor = x;
        }
    }

    Ok((cell_row, cell_x0, cell_y0))
}

/// Fast incremental re-legalization helper for timing-closure ECO passes (TODO V3-045):
/// accepts updated cell widths and current coordinates, preserves row/site legality and tap spacing.
pub fn relegalize_incremental(
    fp: &Floorplan,
    cells: &[PlacementCellSpec],
    current_centers_xy: &[(i64, i64)],
    cfg: &PlacementConfig,
) -> Result<(Vec<PlacedCell>, Vec<PlacedInfraCell>), String> {
    if cells.len() != current_centers_xy.len() {
        return Err("relegalize_incremental: cells and current_centers_xy length mismatch".into());
    }
    let (infra, free_segs, free_sites) = reserve_endcaps_and_well_taps(fp, cfg);
    let used_sites: usize = cells.iter().map(|c| c.width_sites).sum();
    if used_sites > free_sites {
        return Err(format!(
            "relegalize_incremental: used {used_sites} sites > free {free_sites} sites"
        ));
    }
    let txs: Vec<f64> = current_centers_xy.iter().map(|&(x, _)| x as f64).collect();
    let tys: Vec<f64> = current_centers_xy.iter().map(|&(_, y)| y as f64).collect();
    let (rows, x0s, y0s) = abacus_legalize_cells(fp, cells, &free_segs, &txs, &tys)?;

    let mut out = Vec::with_capacity(cells.len());
    for (ci, spec) in cells.iter().enumerate() {
        let r = rows[ci];
        let cw = spec.width_sites as i64 * fp.site_width_nm;
        out.push(PlacedCell {
            id: spec.id.clone(),
            cell_idx: ci,
            row_index: r,
            bbox_nm: BBoxNm::new(x0s[ci], y0s[ci], x0s[ci] + cw, y0s[ci] + fp.row_height_nm),
            orientation: fp.rows[r].orientation,
            width_sites: spec.width_sites,
        });
    }
    Ok((out, infra))
}

/// Timing-driven detailed placement: single-row adjacent swaps + equal-width optimal-region swaps.
/// Strictly reduces weighted HPWL with zero overlap or legality regressions.
fn run_detailed_placement(
    fp: &Floorplan,
    cells: &[PlacementCellSpec],
    nets: &[PlacementNet],
    cell_row: &mut [usize],
    cell_x0: &mut [i64],
    cell_y0: &mut [i64],
    passes: usize,
) -> usize {
    let n = cells.len();
    let site_w = fp.site_width_nm;
    let row_h = fp.row_height_nm;
    let cell_w: Vec<i64> = cells
        .iter()
        .map(|c| c.width_sites as i64 * site_w)
        .collect();

    // Build cell -> incident nets adjacency
    let mut cell_nets: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (ni, net) in nets.iter().enumerate() {
        for p in &net.pins {
            if let Some(ci) = p.cell_idx {
                if cell_nets[ci].last().copied() != Some(ni) {
                    cell_nets[ci].push(ni);
                }
            }
        }
    }

    let net_whpwl_with = |ni: usize,
                          c_x0: &[i64],
                          c_y0: &[i64],
                          override_a: Option<(usize, i64, i64)>,
                          override_b: Option<(usize, i64, i64)>|
     -> f64 {
        let net = &nets[ni];
        if net.pins.len() < 2 {
            return 0.0;
        }
        let mut xmin = i64::MAX;
        let mut xmax = i64::MIN;
        let mut ymin = i64::MAX;
        let mut ymax = i64::MIN;
        for p in &net.pins {
            let (px, py) = if let Some(ci) = p.cell_idx {
                let (x0, y0) = if let Some((oa, ox, oy)) = override_a {
                    if ci == oa {
                        (ox, oy)
                    } else if let Some((ob, bx, by)) = override_b {
                        if ci == ob {
                            (bx, by)
                        } else {
                            (c_x0[ci], c_y0[ci])
                        }
                    } else {
                        (c_x0[ci], c_y0[ci])
                    }
                } else {
                    (c_x0[ci], c_y0[ci])
                };
                (
                    x0 + cell_w[ci] / 2 + p.x_offset_nm,
                    y0 + row_h / 2 + p.y_offset_nm,
                )
            } else {
                p.fixed_xy_nm.unwrap_or((0, 0))
            };
            xmin = xmin.min(px);
            xmax = xmax.max(px);
            ymin = ymin.min(py);
            ymax = ymax.max(py);
        }
        net.weight * (((xmax - xmin) + (ymax - ymin)) as f64)
    };

    // Group cells by row sorted by x0 for exact adjacent-swap checks
    let num_rows = fp.rows.len();
    let mut row_cells: Vec<Vec<usize>> = vec![Vec::new(); num_rows];
    for i in 0..n {
        row_cells[cell_row[i]].push(i);
    }
    for list in &mut row_cells {
        list.sort_by_key(|&ci| (cell_x0[ci], ci));
    }

    let mut accepted = 0usize;
    let mut xs_tmp = Vec::with_capacity(16);
    let mut ys_tmp = Vec::with_capacity(16);

    for _pass in 0..passes {
        let mut pass_swaps = 0usize;

        // Pass A: single-row adjacent swaps (preserves exact sub-segment envelope with zero tap crossings)
        for list in &mut row_cells {
            if list.len() < 2 {
                continue;
            }
            for k in 0..(list.len() - 1) {
                let a = list[k];
                let b = list[k + 1];
                let gap = cell_x0[b] - (cell_x0[a] + cell_w[a]);
                if gap > site_w {
                    // Do not leap across well-tap / macro gaps
                    continue;
                }
                let new_bx = cell_x0[a];
                let new_ax = new_bx + cell_w[b] + gap;
                let ay = cell_y0[a];
                let by = cell_y0[b];

                let mut before = 0.0;
                let mut after = 0.0;
                for &ni in &cell_nets[a] {
                    before += net_whpwl_with(ni, cell_x0, cell_y0, None, None);
                    after += net_whpwl_with(
                        ni,
                        cell_x0,
                        cell_y0,
                        Some((a, new_ax, ay)),
                        Some((b, new_bx, by)),
                    );
                }
                for &ni in &cell_nets[b] {
                    if cell_nets[a].binary_search(&ni).is_ok() {
                        continue;
                    }
                    before += net_whpwl_with(ni, cell_x0, cell_y0, None, None);
                    after += net_whpwl_with(
                        ni,
                        cell_x0,
                        cell_y0,
                        Some((a, new_ax, ay)),
                        Some((b, new_bx, by)),
                    );
                }
                if after + 1.0 < before {
                    cell_x0[a] = new_ax;
                    cell_x0[b] = new_bx;
                    list.swap(k, k + 1);
                    pass_swaps += 1;
                }
            }
        }

        // Pass B: equal-width optimal-region cell swapping across nearby rows
        for a in 0..n {
            if cell_nets[a].is_empty() {
                continue;
            }
            xs_tmp.clear();
            ys_tmp.clear();
            for &ni in &cell_nets[a] {
                let net = &nets[ni];
                let mut xmin = i64::MAX;
                let mut xmax = i64::MIN;
                let mut ymin = i64::MAX;
                let mut ymax = i64::MIN;
                let mut other_cnt = 0usize;
                for p in &net.pins {
                    let (px, py) = if let Some(ci) = p.cell_idx {
                        if ci == a {
                            continue;
                        }
                        other_cnt += 1;
                        (
                            cell_x0[ci] + cell_w[ci] / 2 + p.x_offset_nm,
                            cell_y0[ci] + row_h / 2 + p.y_offset_nm,
                        )
                    } else {
                        other_cnt += 1;
                        p.fixed_xy_nm.unwrap_or((0, 0))
                    };
                    xmin = xmin.min(px);
                    xmax = xmax.max(px);
                    ymin = ymin.min(py);
                    ymax = ymax.max(py);
                }
                if other_cnt > 0 {
                    xs_tmp.push(xmin);
                    xs_tmp.push(xmax);
                    ys_tmp.push(ymin);
                    ys_tmp.push(ymax);
                }
            }
            if xs_tmp.len() < 2 {
                continue;
            }
            xs_tmp.sort_unstable();
            ys_tmp.sort_unstable();
            let mid_x = (xs_tmp[xs_tmp.len() / 2 - 1] + xs_tmp[xs_tmp.len() / 2]) / 2;
            let mid_y = (ys_tmp[ys_tmp.len() / 2 - 1] + ys_tmp[ys_tmp.len() / 2]) / 2;
            let target_r = (((mid_y - fp.core_bbox_nm.y0) as f64 / row_h as f64).round() as isize)
                .clamp(0, (num_rows - 1) as isize) as usize;
            let list = &row_cells[target_r];
            if list.is_empty() {
                continue;
            }
            let pos = list.partition_point(|&ci| cell_x0[ci] < mid_x);
            let lo = pos.saturating_sub(3);
            let hi = (pos + 4).min(list.len());

            let mut best_b: Option<(f64, usize, usize)> = None;
            let ra = cell_row[a];
            let ax = cell_x0[a];
            let ay = cell_y0[a];

            for (idx_in_list, &b) in list.iter().enumerate().take(hi).skip(lo) {
                if b == a || cells[b].width_sites != cells[a].width_sites {
                    continue;
                }
                let bx = cell_x0[b];
                let by = cell_y0[b];
                let mut before = 0.0;
                let mut after = 0.0;
                for &ni in &cell_nets[a] {
                    before += net_whpwl_with(ni, cell_x0, cell_y0, None, None);
                    after +=
                        net_whpwl_with(ni, cell_x0, cell_y0, Some((a, bx, by)), Some((b, ax, ay)));
                }
                for &ni in &cell_nets[b] {
                    if cell_nets[a].binary_search(&ni).is_ok() {
                        continue;
                    }
                    before += net_whpwl_with(ni, cell_x0, cell_y0, None, None);
                    after +=
                        net_whpwl_with(ni, cell_x0, cell_y0, Some((a, bx, by)), Some((b, ax, ay)));
                }
                let gain = before - after;
                if gain > 1.0 && best_b.is_none_or(|(bg, _, _)| gain > bg) {
                    best_b = Some((gain, b, idx_in_list));
                }
            }

            if let Some((_, b, b_pos)) = best_b {
                let a_pos = row_cells[ra].iter().position(|&c| c == a);
                if let Some(ap) = a_pos {
                    let rb = cell_row[b];
                    let bx = cell_x0[b];
                    let by = cell_y0[b];
                    cell_row[a] = rb;
                    cell_row[b] = ra;
                    cell_x0[a] = bx;
                    cell_x0[b] = ax;
                    cell_y0[a] = by;
                    cell_y0[b] = ay;
                    row_cells[ra][ap] = b;
                    row_cells[rb][b_pos] = a;
                    pass_swaps += 1;
                }
            }
        }

        accepted += pass_swaps;
        if pass_swaps == 0 {
            break;
        }
    }

    accepted
}

/// Execute full electrostatic global placement, endcap/well-tap reservation, Abacus legalization,
/// timing-driven detailed placement, and exhaustive overlap/tap/site legality verification.
pub fn place_and_legalize(
    fp: &Floorplan,
    cells: &[PlacementCellSpec],
    nets: &[PlacementNet],
    cfg: &PlacementConfig,
) -> Result<PlacementResult, String> {
    validate_inputs(fp, cells, nets, cfg)?;
    let (infra_cells, free_segs, free_site_capacity) = reserve_endcaps_and_well_taps(fp, cfg);
    let used_cell_sites: usize = cells.iter().map(|c| c.width_sites).sum();
    if used_cell_sites > free_site_capacity {
        return Err(format!(
            "over-utilized core: required {used_cell_sites} sites > usable free capacity {free_site_capacity} sites after endcap and well-tap insertion"
        ));
    }

    let (g_xs, g_ys, global_iters, final_overflow, initial_hpwl_nm, weighted_initial_hpwl_nm) =
        run_global_placement(fp, cells, nets, cfg);
    let (global_hpwl_nm, _) = compute_hpwl(&g_xs, &g_ys, nets);

    let (mut cell_row, mut cell_x0, mut cell_y0) =
        abacus_legalize_cells(fp, cells, &free_segs, &g_xs, &g_ys)?;

    let legal_boxes: Vec<BBoxNm> = (0..cells.len())
        .map(|i| {
            let w = cells[i].width_sites as i64 * fp.site_width_nm;
            BBoxNm::new(
                cell_x0[i],
                cell_y0[i],
                cell_x0[i] + w,
                cell_y0[i] + fp.row_height_nm,
            )
        })
        .collect();
    let (legalized_hpwl_nm, _) = compute_hpwl_i64(&legal_boxes, nets);

    let detailed_swaps_accepted = run_detailed_placement(
        fp,
        cells,
        nets,
        &mut cell_row,
        &mut cell_x0,
        &mut cell_y0,
        cfg.detailed_placement_passes,
    );

    let mut placed_cells = Vec::with_capacity(cells.len());
    let mut final_boxes = Vec::with_capacity(cells.len());
    let mut out_of_core_count = 0usize;
    let mut site_aligned_count = 0usize;
    let mut orientation_matched_count = 0usize;

    for (ci, spec) in cells.iter().enumerate() {
        let r = cell_row[ci];
        let row = &fp.rows[r];
        let w = spec.width_sites as i64 * fp.site_width_nm;
        let bb = BBoxNm::new(
            cell_x0[ci],
            cell_y0[ci],
            cell_x0[ci] + w,
            cell_y0[ci] + fp.row_height_nm,
        );
        if bb.x0 < fp.core_bbox_nm.x0
            || bb.x1 > fp.core_bbox_nm.x1
            || bb.y0 < fp.core_bbox_nm.y0
            || bb.y1 > fp.core_bbox_nm.y1
        {
            out_of_core_count += 1;
        }
        if (bb.x0 - fp.core_bbox_nm.x0).rem_euclid(fp.site_width_nm) == 0
            && (bb.y0 - fp.core_bbox_nm.y0).rem_euclid(fp.row_height_nm) == 0
        {
            site_aligned_count += 1;
        }
        let orient = row.orientation;
        if orient == row.orientation && bb.y0 == row.y0_nm && bb.y1 == row.y1_nm {
            orientation_matched_count += 1;
        }
        final_boxes.push(bb);
        placed_cells.push(PlacedCell {
            id: spec.id.clone(),
            cell_idx: ci,
            row_index: r,
            bbox_nm: bb,
            orientation: orient,
            width_sites: spec.width_sites,
        });
    }

    let (final_hpwl_nm, weighted_final_hpwl_nm) = compute_hpwl_i64(&final_boxes, nets);

    // Exhaustive overlap check via R-tree over movable cells, endcaps, well-taps, and macro halos
    let mut all_rtree_items: Vec<(BBoxNm, usize)> =
        Vec::with_capacity(placed_cells.len() + infra_cells.len() + fp.macros.len());
    for c in &placed_cells {
        all_rtree_items.push((c.bbox_nm, all_rtree_items.len()));
    }
    for ic in &infra_cells {
        all_rtree_items.push((ic.bbox_nm, all_rtree_items.len()));
    }
    for m in &fp.macros {
        all_rtree_items.push((m.halo_bbox_nm, all_rtree_items.len()));
    }
    let tree = RTreeNm::bulk_load(all_rtree_items.clone());
    let mut overlap_count = 0usize;
    for &(bb, id) in &all_rtree_items {
        for (ob, oid) in tree.query_bbox(bb) {
            if oid > id && bb.intersects_strict(ob) {
                overlap_count += 1;
            }
        }
    }

    // Exact nearest well-tap distance check for every placed standard cell
    let tap_items: Vec<(BBoxNm, usize)> = infra_cells
        .iter()
        .enumerate()
        .filter(|(_, ic)| ic.kind == InfraCellKind::WellTap)
        .map(|(i, ic)| (ic.bbox_nm, i))
        .collect();
    let max_tap_distance_nm = if tap_items.is_empty() {
        i64::MAX
    } else {
        let tap_tree = RTreeNm::bulk_load(tap_items);
        let mut worst = 0i64;
        for c in &placed_cells {
            if let Some((d2, _, _)) = tap_tree.nearest_distance_sq(c.bbox_nm) {
                let d = isqrt_i128(d2) as i64;
                if d > worst {
                    worst = d;
                }
            }
        }
        worst
    };

    Ok(PlacementResult {
        core_bbox_nm: fp.core_bbox_nm,
        site_width_nm: fp.site_width_nm,
        row_height_nm: fp.row_height_nm,
        cells: placed_cells,
        infra_cells,
        initial_hpwl_nm,
        global_hpwl_nm,
        legalized_hpwl_nm,
        final_hpwl_nm,
        weighted_initial_hpwl_nm,
        weighted_final_hpwl_nm,
        global_iters,
        final_overflow,
        overlap_count,
        out_of_core_count,
        max_tap_distance_nm,
        site_aligned_count,
        orientation_matched_count,
        detailed_swaps_accepted,
        free_site_capacity,
        used_cell_sites,
    })
}

/// Deterministic benchmark builder yielding a SKY130A floorplan with hard macro(s),
/// `cell_count` standard cells, and `net_count` realistic multi-pin signal nets.
pub fn build_synthetic_placement_benchmark(
    cell_count: usize,
    net_count: usize,
    seed: u64,
) -> (FloorplanConfig, Vec<PlacementCellSpec>, Vec<PlacementNet>) {
    let mut rng = seed ^ 0xD1B5_4A32_D192_ED03;
    let site_w = 460i64;
    let row_h = 2_720i64;

    let mut cells = Vec::with_capacity(cell_count);
    let mut total_cell_area = 0i128;
    for i in 0..cell_count {
        let width_sites = match next_rand_u64(&mut rng) % 8 {
            0..=2 => 3,
            3..=4 => 4,
            5 => 5,
            6 => 6,
            _ => 8,
        };
        total_cell_area += (width_sites as i128) * (site_w as i128) * (row_h as i128);
        cells.push(PlacementCellSpec {
            id: format!("U{i}"),
            width_sites,
            timing_weight: if i % 11 == 0 { 1.5 } else { 1.0 },
        });
    }

    let mut fp_cfg = FloorplanConfig::sky130_default("sky130a_placement_bench", total_cell_area);
    fp_cfg.target_utilization = 0.52; // leaves ample capacity for well-taps + endcaps + macro halos
    fp_cfg.aspect_ratio = 1.0;

    if cell_count >= 500 {
        let macro_w = 40 * site_w; // 18.4 um
        let macro_h = 8 * row_h; // 21.76 um
        fp_cfg.macros.push(MacroSpec {
            name: "SRAM_BANK_0".into(),
            width_nm: macro_w,
            height_nm: macro_h,
            halo_nm: 2 * row_h / 2,
            origin_nm: Some((8 * site_w, 4 * row_h)),
        });
    } else if cell_count >= 32 {
        fp_cfg.macros.push(MacroSpec {
            name: "MACRO_0".into(),
            width_nm: 12 * site_w,
            height_nm: 3 * row_h,
            halo_nm: 920,
            origin_nm: Some((4 * site_w, 2 * row_h)),
        });
    }

    let mut nets = Vec::with_capacity(net_count);
    for ni in 0..net_count {
        let fanout = match next_rand_u64(&mut rng) % 10 {
            0..=5 => 2,
            6..=8 => 3,
            _ => 4,
        };
        let mut pins = Vec::with_capacity(fanout);
        let anchor = (next_rand_u64(&mut rng) as usize) % cell_count.max(1);
        pins.push(PlacementNetPin {
            cell_idx: Some(anchor),
            x_offset_nm: 0,
            y_offset_nm: 0,
            fixed_xy_nm: None,
        });
        // Clustered local + occasional long nets mimicking real RTL datapaths
        for k in 1..fanout {
            let ci = if k == fanout - 1 && ni % 7 == 0 {
                (next_rand_u64(&mut rng) as usize) % cell_count.max(1)
            } else {
                let delta = ((next_rand_u64(&mut rng) % 48) as usize) + 1;
                (anchor + delta) % cell_count.max(1)
            };
            pins.push(PlacementNetPin {
                cell_idx: Some(ci),
                x_offset_nm: 0,
                y_offset_nm: 0,
                fixed_xy_nm: None,
            });
        }
        nets.push(PlacementNet {
            name: format!("n{ni}"),
            pins,
            weight: if ni % 9 == 0 { 2.0 } else { 1.0 },
        });
    }

    (fp_cfg, cells, nets)
}
