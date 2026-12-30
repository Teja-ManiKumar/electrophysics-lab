//! Hierarchical ASIC floorplanning, standard-cell row synthesis, macro placement with keepout
//! halos, perimeter IO pad-ring assignment, and multi-layer PDN mesh synthesis (TODO V3-042).
//!
//! All coordinates are exact `i64` nanometers (`1 nm` DBU, zero floating-point snapping drift)
//! aligned to SKY130A `unithd` (`460 nm` site width, `2720 nm` row height) or custom PDK grids.

use crate::drc_geometry::BBoxNm;
use crate::layout::{LayoutCell, Sky130Layer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Standard-cell row orientation (alternating `N` / `FS` shares adjacent `VDD`/`VSS` rails).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RowOrientation {
    /// North (unflipped): `VSS` on bottom edge, `VDD` on top edge.
    N,
    /// Flipped South: `VDD` on bottom edge, `VSS` on top edge.
    FS,
}

/// Perimeter side for IO pad assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoSide {
    North,
    South,
    East,
    West,
}

/// Electrical role of a perimeter IO pad / bump.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoPadRole {
    Vdd,
    Vss,
    Signal,
    Clock,
}

/// Power domain rail polarity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerNet {
    Vdd,
    Vss,
}

/// Metal layer in the synthesized PDN stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdnLayer {
    Met1,
    Met4,
    Met5,
}

impl PdnLayer {
    /// Authoritative SKY130A sheet resistance (`ohm/sq`).
    #[must_use]
    pub const fn sky130_sheet_r_ohm_per_sq(self) -> f64 {
        match self {
            Self::Met1 => 0.125,
            Self::Met4 => 0.047,
            Self::Met5 => 0.029,
        }
    }

    /// Authoritative SKY130A metal thickness in nanometers (used for EM `J = |I|/(w*t)`).
    #[must_use]
    pub const fn sky130_thickness_nm(self) -> f64 {
        match self {
            Self::Met1 => 360.0,
            Self::Met4 => 845.0,
            Self::Met5 => 1260.0,
        }
    }

    /// Corresponding GDSII mask layer.
    #[must_use]
    pub const fn to_sky130_layer(self) -> Sky130Layer {
        match self {
            Self::Met1 => Sky130Layer::Met1,
            Self::Met4 => Sky130Layer::Met4,
            Self::Met5 => Sky130Layer::Met5,
        }
    }
}

/// Input specification for a hard macro block (e.g., SRAM bank, PLL, accelerator tile).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroSpec {
    pub name: String,
    pub width_nm: i64,
    pub height_nm: i64,
    /// Placement keepout halo around all 4 sides of the macro (nm).
    pub halo_nm: i64,
    /// Optional explicit lower-left origin inside the core (auto-placed if `None`).
    #[serde(default)]
    pub origin_nm: Option<(i64, i64)>,
}

/// Placed hard macro with its exact body and halo bounding boxes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroPlacement {
    pub name: String,
    pub body_bbox_nm: BBoxNm,
    pub halo_bbox_nm: BBoxNm,
    pub halo_nm: i64,
}

/// Input specification for a perimeter IO pad.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IoPadSpec {
    pub name: String,
    pub side: IoSide,
    pub role: IoPadRole,
}

/// Assigned perimeter IO pad with exact geometric coordinates in `1 nm` DBU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IoPadPlacement {
    pub name: String,
    pub side: IoSide,
    pub role: IoPadRole,
    pub bbox_nm: BBoxNm,
    pub center_nm: (i64, i64),
}

/// A single standard-cell placement row (possibly split into segments around macro halos).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StandardCellRow {
    pub row_index: usize,
    pub orientation: RowOrientation,
    pub y0_nm: i64,
    pub y1_nm: i64,
    pub bottom_rail: PowerNet,
    pub top_rail: PowerNet,
    /// Usable X segments `[x0, x1]` after subtracting macro keepout halos.
    pub segments_nm: Vec<(i64, i64)>,
    pub site_count: usize,
}

/// Top-level hierarchical floorplan specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FloorplanConfig {
    pub design_name: String,
    /// Total standard-cell area to pack inside the core (`nm^2`).
    pub std_cell_area_nm2: i128,
    /// Target core utilization in `(0.05, 0.95]`.
    pub target_utilization: f64,
    /// Desired core aspect ratio (`height / width`) in `[0.25, 4.0]`.
    pub aspect_ratio: f64,
    /// Standard-cell site width (SKY130A `unithd` = `460 nm`).
    pub site_width_nm: i64,
    /// Standard-cell row height (SKY130A `unithd` = `2720 nm`).
    pub row_height_nm: i64,
    /// Margin between core boundary and die perimeter (for power rings + IO pad ring).
    pub core_margin_nm: i64,
    /// IO pad width along the perimeter edge (`nm`).
    pub io_pad_width_nm: i64,
    /// IO pad depth inward from die edge (`nm`).
    pub io_pad_depth_nm: i64,
    #[serde(default)]
    pub macros: Vec<MacroSpec>,
    #[serde(default)]
    pub io_pads: Vec<IoPadSpec>,
}

impl FloorplanConfig {
    /// Default SKY130A floorplan parameters (`460 nm` site, `2720 nm` row height).
    pub fn sky130_default(design_name: impl Into<String>, std_cell_area_nm2: i128) -> Self {
        Self {
            design_name: design_name.into(),
            std_cell_area_nm2,
            target_utilization: 0.60,
            aspect_ratio: 1.0,
            site_width_nm: 460,
            row_height_nm: 2720,
            core_margin_nm: 12_000,
            io_pad_width_nm: 4_000,
            io_pad_depth_nm: 4_000,
            macros: Vec::new(),
            io_pads: vec![
                IoPadSpec {
                    name: "VDD_N".into(),
                    side: IoSide::North,
                    role: IoPadRole::Vdd,
                },
                IoPadSpec {
                    name: "VSS_N".into(),
                    side: IoSide::North,
                    role: IoPadRole::Vss,
                },
                IoPadSpec {
                    name: "VDD_S".into(),
                    side: IoSide::South,
                    role: IoPadRole::Vdd,
                },
                IoPadSpec {
                    name: "VSS_S".into(),
                    side: IoSide::South,
                    role: IoPadRole::Vss,
                },
                IoPadSpec {
                    name: "CLK_W".into(),
                    side: IoSide::West,
                    role: IoPadRole::Clock,
                },
                IoPadSpec {
                    name: "OUT_E".into(),
                    side: IoSide::East,
                    role: IoPadRole::Signal,
                },
            ],
        }
    }
}

/// Synthesized hierarchical floorplan containing die/core boxes, rows, macros, and IO ring.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Floorplan {
    pub design_name: String,
    pub die_bbox_nm: BBoxNm,
    pub core_bbox_nm: BBoxNm,
    pub site_width_nm: i64,
    pub row_height_nm: i64,
    pub rows: Vec<StandardCellRow>,
    pub macros: Vec<MacroPlacement>,
    pub io_pads: Vec<IoPadPlacement>,
    pub total_std_cell_sites: usize,
    pub achieved_utilization: f64,
}

fn snap_up(val: i64, step: i64) -> i64 {
    if step <= 0 {
        return val;
    }
    let rem = val.rem_euclid(step);
    if rem == 0 {
        val
    } else {
        val + (step - rem)
    }
}

/// Build a legal, DRC-grid-snapped hierarchical floorplan (fail-closed on invalid utilization,
/// macro overlap, or insufficient core/perimeter capacity).
pub fn synthesize_floorplan(cfg: &FloorplanConfig) -> Result<Floorplan, String> {
    if cfg.design_name.trim().is_empty() {
        return Err("floorplan design_name must be non-empty".into());
    }
    if !cfg.target_utilization.is_finite()
        || cfg.target_utilization <= 0.05
        || cfg.target_utilization > 0.95
    {
        return Err(format!(
            "target_utilization {} out of physical bounds (0.05, 0.95]",
            cfg.target_utilization
        ));
    }
    if !cfg.aspect_ratio.is_finite() || cfg.aspect_ratio < 0.25 || cfg.aspect_ratio > 4.0 {
        return Err(format!(
            "aspect_ratio {} out of physical bounds [0.25, 4.0]",
            cfg.aspect_ratio
        ));
    }
    if cfg.site_width_nm <= 0 || cfg.row_height_nm <= 0 || cfg.core_margin_nm <= 0 {
        return Err("site_width_nm, row_height_nm, and core_margin_nm must be > 0".into());
    }
    if cfg.std_cell_area_nm2 <= 0 && cfg.macros.is_empty() {
        return Err("floorplan requires positive std_cell_area_nm2 or at least one macro".into());
    }

    // Account for macro + halo footprint when sizing core area
    let mut macro_halo_area = 0i128;
    let mut min_macro_w = 0i64;
    let mut min_macro_h = 0i64;
    for m in &cfg.macros {
        if m.width_nm <= 0 || m.height_nm <= 0 || m.halo_nm < 0 {
            return Err(format!(
                "macro '{}' has non-physical dimensions ({}x{}, halo={})",
                m.name, m.width_nm, m.height_nm, m.halo_nm
            ));
        }
        let hw = m.width_nm + 2 * m.halo_nm;
        let hh = m.height_nm + 2 * m.halo_nm;
        macro_halo_area += (hw as i128) * (hh as i128);
        min_macro_w = min_macro_w.max(hw);
        min_macro_h = min_macro_h.max(hh);
    }

    let std_req_area = ((cfg.std_cell_area_nm2 as f64) / cfg.target_utilization).ceil() as i128;
    let total_core_area = (std_req_area + macro_halo_area)
        .max((cfg.site_width_nm as i128) * 16 * (cfg.row_height_nm as i128) * 4);

    let raw_w = ((total_core_area as f64) / cfg.aspect_ratio).sqrt().ceil() as i64;
    let raw_h = ((raw_w as f64) * cfg.aspect_ratio).ceil() as i64;

    let mut core_w = snap_up(
        raw_w.max(min_macro_w + 8 * cfg.site_width_nm),
        cfg.site_width_nm,
    );
    let mut core_h = snap_up(
        raw_h.max(min_macro_h + 2 * cfg.row_height_nm),
        cfg.row_height_nm,
    );

    // Ensure enough perimeter length for IO pads on each side
    for side in [IoSide::North, IoSide::South, IoSide::East, IoSide::West] {
        let count = cfg.io_pads.iter().filter(|p| p.side == side).count() as i64;
        if count > 0 {
            let needed = count * (cfg.io_pad_width_nm + 2_000) + 4_000;
            match side {
                IoSide::North | IoSide::South => {
                    if core_w + 2 * cfg.core_margin_nm < needed {
                        core_w = snap_up(
                            (needed - 2 * cfg.core_margin_nm).max(cfg.site_width_nm * 8),
                            cfg.site_width_nm,
                        );
                    }
                }
                IoSide::East | IoSide::West => {
                    if core_h + 2 * cfg.core_margin_nm < needed {
                        core_h = snap_up(
                            (needed - 2 * cfg.core_margin_nm).max(cfg.row_height_nm * 4),
                            cfg.row_height_nm,
                        );
                    }
                }
            }
        }
    }

    let core_bbox = BBoxNm::new(
        cfg.core_margin_nm,
        cfg.core_margin_nm,
        cfg.core_margin_nm + core_w,
        cfg.core_margin_nm + core_h,
    );
    let die_bbox = BBoxNm::new(
        0,
        0,
        core_bbox.x1 + cfg.core_margin_nm,
        core_bbox.y1 + cfg.core_margin_nm,
    );

    // Place macros with keepout halos and fail-closed overlap checks
    let mut placed_macros: Vec<MacroPlacement> = Vec::with_capacity(cfg.macros.len());
    let mut seen_macro_names = BTreeSet::new();
    let mut cursor_x = core_bbox.x0;
    let mut cursor_y = core_bbox.y1;

    for m in &cfg.macros {
        if !seen_macro_names.insert(m.name.as_str()) {
            return Err(format!("duplicate macro name '{}'", m.name));
        }
        let (x0, y0) = if let Some((ox, oy)) = m.origin_nm {
            (
                core_bbox.x0 + snap_up(ox, cfg.site_width_nm),
                core_bbox.y0 + snap_up(oy, cfg.row_height_nm),
            )
        } else {
            let bx0 = snap_up(cursor_x + m.halo_nm, cfg.site_width_nm);
            let by1 = cursor_y - m.halo_nm;
            let by0 = by1 - m.height_nm;
            cursor_x = bx0 + m.width_nm + m.halo_nm;
            if cursor_x > core_bbox.x1 {
                cursor_x = core_bbox.x0;
                cursor_y = by0 - m.halo_nm;
            }
            (bx0, by0)
        };
        let body = BBoxNm::new(x0, y0, x0 + m.width_nm, y0 + m.height_nm);
        let halo = body.grow(m.halo_nm);
        if body.x0 < core_bbox.x0
            || body.x1 > core_bbox.x1
            || body.y0 < core_bbox.y0
            || body.y1 > core_bbox.y1
        {
            return Err(format!(
                "macro '{}' ({:?}) extends outside core bbox {:?}",
                m.name, body, core_bbox
            ));
        }
        for prev in &placed_macros {
            if halo.intersects_strict(prev.body_bbox_nm)
                || body.intersects_strict(prev.halo_bbox_nm)
            {
                return Err(format!(
                    "macro '{}' overlaps keepout halo of macro '{}'",
                    m.name, prev.name
                ));
            }
        }
        placed_macros.push(MacroPlacement {
            name: m.name.clone(),
            body_bbox_nm: body,
            halo_bbox_nm: halo,
            halo_nm: m.halo_nm,
        });
    }

    // Synthesize alternating-orientation standard-cell rows and cut out macro keepout halos
    let num_rows = (core_h / cfg.row_height_nm) as usize;
    let mut rows = Vec::with_capacity(num_rows);
    let mut total_sites = 0usize;

    for r_idx in 0..num_rows {
        let y0 = core_bbox.y0 + (r_idx as i64) * cfg.row_height_nm;
        let y1 = y0 + cfg.row_height_nm;
        let (orientation, bottom_rail, top_rail) = if r_idx % 2 == 0 {
            (RowOrientation::N, PowerNet::Vss, PowerNet::Vdd)
        } else {
            (RowOrientation::FS, PowerNet::Vdd, PowerNet::Vss)
        };

        let mut segs = vec![(core_bbox.x0, core_bbox.x1)];
        for mp in &placed_macros {
            if mp.halo_bbox_nm.y0 < y1 && mp.halo_bbox_nm.y1 > y0 {
                let mut next_segs = Vec::new();
                for (sx0, sx1) in segs {
                    if mp.halo_bbox_nm.x1 <= sx0 || mp.halo_bbox_nm.x0 >= sx1 {
                        next_segs.push((sx0, sx1));
                    } else {
                        if mp.halo_bbox_nm.x0 > sx0 {
                            let cut_hi = sx0
                                + ((mp.halo_bbox_nm.x0 - sx0) / cfg.site_width_nm)
                                    * cfg.site_width_nm;
                            if cut_hi > sx0 {
                                next_segs.push((sx0, cut_hi));
                            }
                        }
                        if mp.halo_bbox_nm.x1 < sx1 {
                            let cut_lo = snap_up(mp.halo_bbox_nm.x1, cfg.site_width_nm);
                            if sx1 > cut_lo {
                                next_segs.push((cut_lo, sx1));
                            }
                        }
                    }
                }
                segs = next_segs;
            }
        }

        let row_sites: usize = segs
            .iter()
            .map(|&(a, b)| ((b - a) / cfg.site_width_nm).max(0) as usize)
            .sum();
        total_sites += row_sites;

        rows.push(StandardCellRow {
            row_index: r_idx,
            orientation,
            y0_nm: y0,
            y1_nm: y1,
            bottom_rail,
            top_rail,
            segments_nm: segs,
            site_count: row_sites,
        });
    }

    let usable_site_area =
        (total_sites as i128) * (cfg.site_width_nm as i128) * (cfg.row_height_nm as i128);
    if usable_site_area < cfg.std_cell_area_nm2 {
        return Err(format!(
            "insufficient usable standard-cell row area ({usable_site_area} nm^2 < required {} nm^2)",
            cfg.std_cell_area_nm2
        ));
    }

    // Assign perimeter IO pad ring evenly along each side
    let mut io_pads = Vec::with_capacity(cfg.io_pads.len());
    let mut seen_io = BTreeSet::new();
    for side in [IoSide::North, IoSide::South, IoSide::East, IoSide::West] {
        let side_pads: Vec<&IoPadSpec> = cfg.io_pads.iter().filter(|p| p.side == side).collect();
        let n = side_pads.len();
        if n == 0 {
            continue;
        }
        let span = match side {
            IoSide::North | IoSide::South => die_bbox.width(),
            IoSide::East | IoSide::West => die_bbox.height(),
        };
        let step = span / ((n as i64) + 1);
        for (idx, p) in side_pads.into_iter().enumerate() {
            if !seen_io.insert(p.name.as_str()) {
                return Err(format!("duplicate IO pad name '{}'", p.name));
            }
            let pos = step * ((idx as i64) + 1);
            let half_w = cfg.io_pad_width_nm / 2;
            let bbox = match side {
                IoSide::North => BBoxNm::new(
                    pos - half_w,
                    die_bbox.y1 - cfg.io_pad_depth_nm,
                    pos + half_w,
                    die_bbox.y1,
                ),
                IoSide::South => BBoxNm::new(pos - half_w, 0, pos + half_w, cfg.io_pad_depth_nm),
                IoSide::East => BBoxNm::new(
                    die_bbox.x1 - cfg.io_pad_depth_nm,
                    pos - half_w,
                    die_bbox.x1,
                    pos + half_w,
                ),
                IoSide::West => BBoxNm::new(0, pos - half_w, cfg.io_pad_depth_nm, pos + half_w),
            };
            let center = ((bbox.x0 + bbox.x1) / 2, (bbox.y0 + bbox.y1) / 2);
            io_pads.push(IoPadPlacement {
                name: p.name.clone(),
                side,
                role: p.role,
                bbox_nm: bbox,
                center_nm: center,
            });
        }
    }

    let achieved_utilization = if usable_site_area > 0 {
        (cfg.std_cell_area_nm2 as f64) / (usable_site_area as f64)
    } else {
        0.0
    };

    Ok(Floorplan {
        design_name: cfg.design_name.clone(),
        die_bbox_nm: die_bbox,
        core_bbox_nm: core_bbox,
        site_width_nm: cfg.site_width_nm,
        row_height_nm: cfg.row_height_nm,
        rows,
        macros: placed_macros,
        io_pads,
        total_std_cell_sites: total_sites,
        achieved_utilization,
    })
}

// ============================================================================
// Multi-Layer PDN Mesh Synthesis (`Met1` Rails -> `Met4` Vertical -> `Met5` Horizontal)
// ============================================================================

/// Configuration for multi-layer PDN ring, stripe, and via-pillar synthesis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnConfig {
    /// Width of `Met1` standard-cell horizontal power/ground rails (`nm`).
    pub met1_rail_width_nm: i64,
    /// Width of `Met4` vertical power stripes (`nm`).
    pub met4_stripe_width_nm: i64,
    /// Center-to-center pitch between adjacent same-net `Met4` vertical stripes (`nm`).
    pub met4_stripe_pitch_nm: i64,
    /// Width of `Met5` horizontal power straps & perimeter core ring (`nm`).
    pub met5_strap_width_nm: i64,
    /// Center-to-center pitch between adjacent same-net `Met5` horizontal straps (`nm`).
    pub met5_strap_pitch_nm: i64,
    /// Equivalent lumped resistance (`ohm`) of a `Met1 <-> Met4` via pillar (`Via1+Via2+Via3` stack).
    pub via_pillar_m1_m4_ohm: f64,
    /// Equivalent lumped resistance (`ohm`) of a `Met4 <-> Met5` via pillar (`Via4` array).
    pub via_pillar_m4_m5_ohm: f64,
    /// Number of parallel via cuts per pillar (`>= 1`).
    pub via_cuts_per_pillar: usize,
    /// Optional defect-injection hook: omit `Met1 <-> Met4` via pillars whose `(x_nm, y_nm)` falls
    /// strictly inside this bounding box (used to test starved-stripe hotspot detection).
    #[serde(default)]
    pub omit_via_pillars_in_bbox: Option<BBoxNm>,
}

impl Default for PdnConfig {
    fn default() -> Self {
        Self {
            met1_rail_width_nm: 480,
            met4_stripe_width_nm: 1_600,
            met4_stripe_pitch_nm: 18_000,
            met5_strap_width_nm: 2_400,
            met5_strap_pitch_nm: 18_000,
            // SKY130A: Via1 (4.5) + Via2 (3.41) + Via3 (3.41) = 11.32 ohm single-cut -> /4 cuts = 2.83 ohm
            via_pillar_m1_m4_ohm: 11.32,
            // SKY130A: Via4 = 0.38 ohm single-cut
            via_pillar_m4_m5_ohm: 0.38,
            via_cuts_per_pillar: 4,
            omit_via_pillars_in_bbox: None,
        }
    }
}

/// A single synthesized metal power/ground stripe or rail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnStripe {
    pub id: usize,
    pub net: PowerNet,
    pub layer: PdnLayer,
    pub bbox_nm: BBoxNm,
    pub width_nm: i64,
    pub is_horizontal: bool,
}

/// A vertical via-pillar stack connecting two PDN metal layers of the same `PowerNet`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnViaPillar {
    pub id: usize,
    pub net: PowerNet,
    pub lower_layer: PdnLayer,
    pub upper_layer: PdnLayer,
    pub x_nm: i64,
    pub y_nm: i64,
    pub resistance_ohm: f64,
    pub cuts: usize,
}

/// Voltage-source bump/pad tap anchored onto the top PDN metal layer (`Met5` or `Met4`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnPowerPad {
    pub name: String,
    pub net: PowerNet,
    pub layer: PdnLayer,
    pub x_nm: i64,
    pub y_nm: i64,
}

/// Complete synthesized multi-layer PDN mesh ready for sparse IR-drop & EM signoff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnMesh {
    pub design_name: String,
    pub die_bbox_nm: BBoxNm,
    pub core_bbox_nm: BBoxNm,
    pub stripes: Vec<PdnStripe>,
    pub via_pillars: Vec<PdnViaPillar>,
    pub power_pads: Vec<PdnPowerPad>,
}

impl PdnMesh {
    /// Emit all synthesized PDN metal stripes into a `LayoutCell` for DRC/GDSII/3D visualization.
    pub fn to_layout_cell(&self) -> LayoutCell {
        let mut cell = LayoutCell::new(format!("{}_pdn", self.design_name));
        for s in &self.stripes {
            cell.add_rect(
                s.layer.to_sky130_layer(),
                s.bbox_nm.x0 as i32,
                s.bbox_nm.y0 as i32,
                s.bbox_nm.x1 as i32,
                s.bbox_nm.y1 as i32,
            );
        }
        cell
    }
}

/// Synthesize a complete multi-layer PDN (`Met1` std-cell rails, `Met4` vertical core ring &
/// stripes, `Met5` horizontal core ring & straps, via-pillar stacks, and IO pad taps).
pub fn synthesize_pdn_mesh(fp: &Floorplan, cfg: &PdnConfig) -> Result<PdnMesh, String> {
    if cfg.met1_rail_width_nm <= 0
        || cfg.met4_stripe_width_nm <= 0
        || cfg.met4_stripe_pitch_nm <= cfg.met4_stripe_width_nm * 2
        || cfg.met5_strap_width_nm <= 0
        || cfg.met5_strap_pitch_nm <= cfg.met5_strap_width_nm * 2
    {
        return Err("non-physical PDN stripe widths or pitches".into());
    }
    if cfg.via_cuts_per_pillar == 0
        || !cfg.via_pillar_m1_m4_ohm.is_finite()
        || cfg.via_pillar_m1_m4_ohm <= 0.0
        || !cfg.via_pillar_m4_m5_ohm.is_finite()
        || cfg.via_pillar_m4_m5_ohm <= 0.0
    {
        return Err("non-physical PDN via pillar resistance or cut count".into());
    }

    let core = fp.core_bbox_nm;
    let mut stripes: Vec<PdnStripe> = Vec::new();
    let mut next_sid = 0usize;

    let mut add_stripe =
        |net: PowerNet, layer: PdnLayer, bbox: BBoxNm, width_nm: i64, is_h: bool| {
            let id = next_sid;
            next_sid += 1;
            stripes.push(PdnStripe {
                id,
                net,
                layer,
                bbox_nm: bbox,
                width_nm,
                is_horizontal: is_h,
            });
        };

    // 1. Met1 horizontal standard-cell rails along every row boundary (alternating VSS, VDD, VSS, ...)
    let num_boundaries = fp.rows.len() + 1;
    let half_m1 = cfg.met1_rail_width_nm / 2;
    let mut m1_rails: Vec<(PowerNet, i64)> = Vec::with_capacity(num_boundaries);
    for b_idx in 0..num_boundaries {
        let y = core.y0 + (b_idx as i64) * fp.row_height_nm;
        let net = if b_idx % 2 == 0 {
            PowerNet::Vss
        } else {
            PowerNet::Vdd
        };
        add_stripe(
            net,
            PdnLayer::Met1,
            BBoxNm::new(core.x0, y - half_m1, core.x1, y + half_m1),
            cfg.met1_rail_width_nm,
            true,
        );
        m1_rails.push((net, y));
    }

    // 2. Met4 vertical stripes (pairs of VDD + VSS spaced by half pitch across the core, plus edge rings)
    let half_m4 = cfg.met4_stripe_width_nm / 2;
    let vss_offset_x = cfg.met4_stripe_width_nm + 1_200;
    let mut m4_xs: Vec<(PowerNet, i64)> = Vec::new();

    let mut x = core.x0 + cfg.met4_stripe_width_nm;
    while x <= core.x1 - cfg.met4_stripe_width_nm {
        m4_xs.push((PowerNet::Vdd, x));
        let x_vss = (x + vss_offset_x).min(core.x1 - half_m4);
        if x_vss > x + cfg.met4_stripe_width_nm / 2 {
            m4_xs.push((PowerNet::Vss, x_vss));
        }
        x += cfg.met4_stripe_pitch_nm;
    }
    // Guarantee at least right-edge VDD & VSS stripes exist on compact cores
    let right_vdd = core.x1 - cfg.met4_stripe_width_nm - vss_offset_x;
    let right_vss = core.x1 - cfg.met4_stripe_width_nm;
    if !m4_xs
        .iter()
        .any(|&(n, cx)| n == PowerNet::Vdd && (cx - right_vdd).abs() < cfg.met4_stripe_pitch_nm / 2)
    {
        m4_xs.push((PowerNet::Vdd, right_vdd.max(core.x0 + half_m4)));
    }
    if !m4_xs
        .iter()
        .any(|&(n, cx)| n == PowerNet::Vss && (cx - right_vss).abs() < cfg.met4_stripe_pitch_nm / 2)
    {
        m4_xs.push((PowerNet::Vss, right_vss));
    }
    m4_xs.sort_by_key(|&(n, cx)| (cx, n));
    m4_xs.dedup();

    for &(net, cx) in &m4_xs {
        add_stripe(
            net,
            PdnLayer::Met4,
            BBoxNm::new(cx - half_m4, core.y0, cx + half_m4, core.y1),
            cfg.met4_stripe_width_nm,
            false,
        );
    }

    // 3. Met5 horizontal straps (pairs of VDD + VSS across the core, including top & bottom ring)
    let half_m5 = cfg.met5_strap_width_nm / 2;
    let vss_offset_y = cfg.met5_strap_width_nm + 1_600;
    let mut m5_ys: Vec<(PowerNet, i64)> = Vec::new();

    let mut y = core.y0 + cfg.met5_strap_width_nm;
    while y <= core.y1 - cfg.met5_strap_width_nm {
        m5_ys.push((PowerNet::Vdd, y));
        let y_vss = (y + vss_offset_y).min(core.y1 - half_m5);
        if y_vss > y + cfg.met5_strap_width_nm / 2 {
            m5_ys.push((PowerNet::Vss, y_vss));
        }
        y += cfg.met5_strap_pitch_nm;
    }
    let top_vdd = core.y1 - cfg.met5_strap_width_nm - vss_offset_y;
    let top_vss = core.y1 - cfg.met5_strap_width_nm;
    if !m5_ys
        .iter()
        .any(|&(n, cy)| n == PowerNet::Vdd && (cy - top_vdd).abs() < cfg.met5_strap_pitch_nm / 2)
    {
        m5_ys.push((PowerNet::Vdd, top_vdd.max(core.y0 + half_m5)));
    }
    if !m5_ys
        .iter()
        .any(|&(n, cy)| n == PowerNet::Vss && (cy - top_vss).abs() < cfg.met5_strap_pitch_nm / 2)
    {
        m5_ys.push((PowerNet::Vss, top_vss));
    }
    m5_ys.sort_by_key(|&(n, cy)| (cy, n));
    m5_ys.dedup();

    for &(net, cy) in &m5_ys {
        add_stripe(
            net,
            PdnLayer::Met5,
            BBoxNm::new(core.x0, cy - half_m5, core.x1, cy + half_m5),
            cfg.met5_strap_width_nm,
            true,
        );
    }

    // 4. Via-pillar stacks: Met1 <-> Met4 at every same-net crossing, and Met4 <-> Met5 at every crossing
    let mut via_pillars = Vec::new();
    let mut next_vid = 0usize;
    let r_m1_m4 = cfg.via_pillar_m1_m4_ohm / (cfg.via_cuts_per_pillar as f64);
    let r_m4_m5 = cfg.via_pillar_m4_m5_ohm / (cfg.via_cuts_per_pillar as f64);

    for &(net_m1, ym1) in &m1_rails {
        for &(net_m4, xm4) in &m4_xs {
            if net_m1 != net_m4 {
                continue;
            }
            if let Some(omit) = cfg.omit_via_pillars_in_bbox {
                let pt = BBoxNm::new(xm4, ym1, xm4, ym1);
                if omit.touches_or_intersects(pt) {
                    continue;
                }
            }
            via_pillars.push(PdnViaPillar {
                id: next_vid,
                net: net_m1,
                lower_layer: PdnLayer::Met1,
                upper_layer: PdnLayer::Met4,
                x_nm: xm4,
                y_nm: ym1,
                resistance_ohm: r_m1_m4,
                cuts: cfg.via_cuts_per_pillar,
            });
            next_vid += 1;
        }
    }

    for &(net_m4, xm4) in &m4_xs {
        for &(net_m5, ym5) in &m5_ys {
            if net_m4 != net_m5 {
                continue;
            }
            via_pillars.push(PdnViaPillar {
                id: next_vid,
                net: net_m4,
                lower_layer: PdnLayer::Met4,
                upper_layer: PdnLayer::Met5,
                x_nm: xm4,
                y_nm: ym5,
                resistance_ohm: r_m4_m5,
                cuts: cfg.via_cuts_per_pillar,
            });
            next_vid += 1;
        }
    }

    // 5. Anchor IO VDD/VSS pads onto the nearest Met5/Met4 grid intersection
    let mut power_pads = Vec::new();
    for pad in &fp.io_pads {
        let net = match pad.role {
            IoPadRole::Vdd => PowerNet::Vdd,
            IoPadRole::Vss => PowerNet::Vss,
            _ => continue,
        };
        let (px, py) = pad.center_nm;
        // Snap pad tap onto nearest Met5 strap (or Met4 stripe) intersection of the same net
        let best_y = m5_ys
            .iter()
            .filter(|&&(n, _)| n == net)
            .min_by_key(|&&(_, cy)| (cy - py).abs())
            .map(|&(_, cy)| cy)
            .ok_or_else(|| format!("no Met5 strap available for pad '{}'", pad.name))?;
        let best_x = m4_xs
            .iter()
            .filter(|&&(n, _)| n == net)
            .min_by_key(|&&(_, cx)| (cx - px).abs())
            .map(|&(_, cx)| cx)
            .ok_or_else(|| format!("no Met4 stripe available for pad '{}'", pad.name))?;
        power_pads.push(PdnPowerPad {
            name: pad.name.clone(),
            net,
            layer: PdnLayer::Met5,
            x_nm: best_x,
            y_nm: best_y,
        });
    }

    if !power_pads.iter().any(|p| p.net == PowerNet::Vdd)
        || !power_pads.iter().any(|p| p.net == PowerNet::Vss)
    {
        return Err("floorplan must supply at least one VDD and one VSS IO power pad".into());
    }

    Ok(PdnMesh {
        design_name: fp.design_name.clone(),
        die_bbox_nm: fp.die_bbox_nm,
        core_bbox_nm: fp.core_bbox_nm,
        stripes,
        via_pillars,
        power_pads,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floorplan_macro_halo_cutouts_io_ring_and_pdn_synthesis() {
        let mut cfg = FloorplanConfig::sky130_default("rv32_tile", 450_000_000);
        cfg.macros.push(MacroSpec {
            name: "SRAM_0".into(),
            width_nm: 8_000,
            height_nm: 8_160,
            halo_nm: 1_360,
            origin_nm: Some((4_600, 5_440)),
        });
        let fp = synthesize_floorplan(&cfg).expect("floorplan should synthesize cleanly");
        assert!(fp.rows.len() >= 8);
        assert_eq!(fp.macros.len(), 1);
        assert_eq!(fp.io_pads.len(), 6);
        assert!(fp.achieved_utilization > 0.0 && fp.achieved_utilization <= 0.95);

        // Verify rows intersecting macro halo were split into left/right segments
        let split_rows = fp.rows.iter().filter(|r| r.segments_nm.len() == 2).count();
        assert!(
            split_rows >= 3,
            "expected macro halo to carve >=3 std-cell rows"
        );

        // Synthesize multi-layer PDN
        let pdn = synthesize_pdn_mesh(&fp, &PdnConfig::default()).expect("PDN mesh synthesis");
        assert!(pdn.stripes.iter().any(|s| s.layer == PdnLayer::Met1));
        assert!(pdn.stripes.iter().any(|s| s.layer == PdnLayer::Met4));
        assert!(pdn.stripes.iter().any(|s| s.layer == PdnLayer::Met5));
        assert!(!pdn.via_pillars.is_empty());
        assert_eq!(pdn.power_pads.len(), 4);
    }

    #[test]
    fn floorplan_fails_closed_on_overlapping_macros_and_bad_utilization() {
        let mut bad_u = FloorplanConfig::sky130_default("bad_u", 100_000_000);
        bad_u.target_utilization = 1.2;
        assert!(synthesize_floorplan(&bad_u).is_err());

        let mut ov = FloorplanConfig::sky130_default("macro_overlap", 400_000_000);
        ov.macros.push(MacroSpec {
            name: "M1".into(),
            width_nm: 6_000,
            height_nm: 5_440,
            halo_nm: 1_000,
            origin_nm: Some((2_300, 2_720)),
        });
        ov.macros.push(MacroSpec {
            name: "M2".into(),
            width_nm: 6_000,
            height_nm: 5_440,
            halo_nm: 1_000,
            origin_nm: Some((5_060, 2_720)),
        });
        assert!(synthesize_floorplan(&ov).is_err());
    }
}
