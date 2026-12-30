//! v8.0 Phase 4 — Copper Pour Zones, Anti-Pad Clearance Voids & 4-Spoke Thermal Reliefs.

use crate::footprints::{AbsolutePad, PlacedFootprint};
use crate::stackup::{CopperLayer, PcbBoard};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CopperPour {
    pub id: String,
    pub net: String,
    pub layer: CopperLayer,
    pub x0_mm: f64,
    pub y0_mm: f64,
    pub x1_mm: f64,
    pub y1_mm: f64,
    /// Clearance around foreign-net copper features (mm).
    pub clearance_mm: f64,
    /// Width of each of the 4 thermal relief spokes (mm).
    pub thermal_spoke_width_mm: f64,
    /// Annular thermal relief gap around same-net pads (mm).
    pub thermal_gap_mm: f64,
    /// If true, connect same-net pads solidly without thermal relief spokes.
    pub solid_connect: bool,
}

impl CopperPour {
    pub fn ground_plane(
        id: impl Into<String>,
        layer: CopperLayer,
        board_w_mm: f64,
        board_h_mm: f64,
        edge_pullback_mm: f64,
    ) -> Self {
        Self {
            id: id.into(),
            net: "GND".into(),
            layer,
            x0_mm: edge_pullback_mm,
            y0_mm: edge_pullback_mm,
            x1_mm: (board_w_mm - edge_pullback_mm).max(edge_pullback_mm),
            y1_mm: (board_h_mm - edge_pullback_mm).max(edge_pullback_mm),
            clearance_mm: 0.25,
            thermal_spoke_width_mm: 0.30,
            thermal_gap_mm: 0.25,
            solid_connect: false,
        }
    }

    pub fn contains_point(&self, x_mm: f64, y_mm: f64) -> bool {
        let x0 = self.x0_mm.min(self.x1_mm);
        let x1 = self.x0_mm.max(self.x1_mm);
        let y0 = self.y0_mm.min(self.y1_mm);
        let y1 = self.y0_mm.max(self.y1_mm);
        x_mm >= x0 && x_mm <= x1 && y_mm >= y0 && y_mm <= y1
    }

    pub fn gross_area_mm2(&self) -> f64 {
        (self.x1_mm - self.x0_mm).abs() * (self.y1_mm - self.y0_mm).abs()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThermalReliefSpec {
    pub target_id: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub void_diameter_mm: f64,
    pub spoke_width_mm: f64,
    pub spoke_count: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AntiPadVoid {
    pub target_id: String,
    pub net: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub is_circular: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PourAnalysis {
    pub id: String,
    pub net: String,
    pub layer: CopperLayer,
    pub gross_area_mm2: f64,
    pub net_copper_area_mm2: f64,
    pub thermal_reliefs: Vec<ThermalReliefSpec>,
    pub anti_pads: Vec<AntiPadVoid>,
    pub solid_connections: usize,
    /// Parallel-plate capacitance to nearest reference plane (pF) using stackup `er` and `h`.
    pub plane_capacitance_pf: f64,
}

/// Evaluate copper pour voids, 4-spoke thermal reliefs, net copper area, and plane capacitance.
pub fn evaluate_copper_pour(
    pour: &CopperPour,
    board: &PcbBoard,
    footprints: &[PlacedFootprint],
) -> PourAnalysis {
    let mut thermal_reliefs = Vec::new();
    let mut anti_pads = Vec::new();
    let mut solid_connections = 0usize;
    let mut void_area_mm2 = 0.0;

    let all_pads: Vec<AbsolutePad> = footprints.iter().flat_map(|f| f.absolute_pads()).collect();

    for pad in &all_pads {
        if !pad.on_layer(pour.layer) || !pour.contains_point(pad.x_mm, pad.y_mm) {
            continue;
        }
        if pad.net == pour.net {
            if pour.solid_connect {
                solid_connections += 1;
            } else {
                let d_base = pad.width_mm.max(pad.height_mm);
                let void_d = d_base + 2.0 * pour.thermal_gap_mm;
                let ring_area = std::f64::consts::FRAC_PI_4 * (void_d * void_d - d_base * d_base);
                let spoke_area = 4.0 * pour.thermal_spoke_width_mm * pour.thermal_gap_mm;
                void_area_mm2 += (ring_area - spoke_area).max(0.0);
                thermal_reliefs.push(ThermalReliefSpec {
                    target_id: pad.id(),
                    x_mm: pad.x_mm,
                    y_mm: pad.y_mm,
                    void_diameter_mm: void_d,
                    spoke_width_mm: pour.thermal_spoke_width_mm,
                    spoke_count: 4,
                });
            }
        } else {
            let vw = pad.width_mm + 2.0 * pour.clearance_mm;
            let vh = pad.height_mm + 2.0 * pour.clearance_mm;
            void_area_mm2 += vw * vh;
            anti_pads.push(AntiPadVoid {
                target_id: pad.id(),
                net: pad.net.clone(),
                x_mm: pad.x_mm,
                y_mm: pad.y_mm,
                width_mm: vw,
                height_mm: vh,
                is_circular: matches!(pad.shape, crate::footprints::PadShape::Circle),
            });
        }
    }

    for via in &board.vias {
        if !pour.contains_point(via.x_mm, via.y_mm) {
            continue;
        }
        if via.net == pour.net {
            // Vias connect directly (solid) to same-net planes by default for low inductance.
            solid_connections += 1;
        } else {
            let vd = via.pad_diameter_mm + 2.0 * pour.clearance_mm;
            void_area_mm2 += std::f64::consts::FRAC_PI_4 * vd * vd;
            anti_pads.push(AntiPadVoid {
                target_id: via.id.clone(),
                net: via.net.clone(),
                x_mm: via.x_mm,
                y_mm: via.y_mm,
                width_mm: vd,
                height_mm: vd,
                is_circular: true,
            });
        }
    }

    let gross = pour.gross_area_mm2();
    let net_area = (gross - void_area_mm2).max(0.0);

    // Parallel-plate capacitance C = eps0 * er * A / d (in pF)
    const EPS0_PF_PER_MM: f64 = 8.854_187_817e-3;
    let d_mm = board.stackup.outer_dielectric_h_mm.max(0.05);
    let plane_capacitance_pf = EPS0_PF_PER_MM * board.stackup.er * net_area / d_mm;

    PourAnalysis {
        id: pour.id.clone(),
        net: pour.net.clone(),
        layer: pour.layer,
        gross_area_mm2: gross,
        net_copper_area_mm2: net_area,
        thermal_reliefs,
        anti_pads,
        solid_connections,
        plane_capacitance_pf,
    }
}

/// Perforated 2D finite-volume copper plane mesh extracted from a `CopperPour` with antipad
/// voids carved around foreign-net via fields (`V3-062`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerforatedPlaneMesh {
    pub pour_id: String,
    pub nx: usize,
    pub ny: usize,
    pub dx_mm: f64,
    pub dy_mm: f64,
    pub copper_thickness_um: f64,
    pub r_sheet_ohm_per_sq: f64,
    /// Active copper cells (`true` = copper present, `false` = antipad cutout void).
    pub active_mask: Vec<bool>,
    pub void_cell_count: usize,
}

/// Extract a perforated finite-volume plane mesh from `pour`, carving circular antipad voids
/// for every circular cutout `(cx_mm, cy_mm, radius_mm)` and computing copper `R_sheet(T)`.
pub fn extract_perforated_plane_mesh(
    pour: &CopperPour,
    nx: usize,
    ny: usize,
    copper_thickness_um: f64,
    temp_c: f64,
    antipad_voids_mm: &[(f64, f64, f64)],
) -> Result<PerforatedPlaneMesh, String> {
    if nx < 2 || ny < 2 {
        return Err("perforated plane mesh requires nx >= 2 and ny >= 2".into());
    }
    if !copper_thickness_um.is_finite() || copper_thickness_um <= 0.0 || !temp_c.is_finite() {
        return Err("copper_thickness_um must be > 0 and temp_c must be finite".into());
    }
    let w = (pour.x1_mm - pour.x0_mm).abs();
    let h = (pour.y1_mm - pour.y0_mm).abs();
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(format!("pour '{}' has non-positive dimensions", pour.id));
    }
    let x0 = pour.x0_mm.min(pour.x1_mm);
    let y0 = pour.y0_mm.min(pour.y1_mm);
    let dx_mm = w / (nx as f64);
    let dy_mm = h / (ny as f64);
    let rho = crate::parasitics::copper_resistivity(temp_c);
    let r_sheet = rho / (copper_thickness_um * 1e-6);

    let mut active_mask = vec![true; nx * ny];
    let mut void_cell_count = 0usize;
    for gy in 0..ny {
        let cy = y0 + (gy as f64 + 0.5) * dy_mm;
        for gx in 0..nx {
            let cx = x0 + (gx as f64 + 0.5) * dx_mm;
            let in_void = antipad_voids_mm
                .iter()
                .any(|&(vx, vy, vr)| (cx - vx).hypot(cy - vy) <= vr);
            if in_void {
                active_mask[gy * nx + gx] = false;
                void_cell_count += 1;
            }
        }
    }

    Ok(PerforatedPlaneMesh {
        pour_id: pour.id.clone(),
        nx,
        ny,
        dx_mm,
        dy_mm,
        copper_thickness_um,
        r_sheet_ohm_per_sq: r_sheet,
        active_mask,
        void_cell_count,
    })
}
