//! Geometric PCB Design Rule Checker (clearance, trace width, annular ring, edge keepout, IPC-2221 HV).

use crate::stackup::PcbBoard;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrcRules {
    pub min_trace_width_mm: f64,
    pub min_clearance_mm: f64,
    pub min_edge_clearance_mm: f64,
    pub min_via_drill_mm: f64,
    pub min_annular_ring_mm: f64,
}

impl Default for DrcRules {
    fn default() -> Self {
        Self {
            min_trace_width_mm: 0.15,
            min_clearance_mm: 0.15,
            min_edge_clearance_mm: 0.30,
            min_via_drill_mm: 0.20,
            min_annular_ring_mm: 0.125,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrcViolationKind {
    TraceWidthTooNarrow,
    TraceClearance,
    HighVoltageCreepage,
    BoardEdgeKeepout,
    ViaDrillTooSmall,
    ViaAnnularRingTooSmall,
    ViaToViaClearance,
    ViaToTraceClearance,
    InvalidGeometry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrcViolation {
    pub kind: DrcViolationKind,
    pub item_a: String,
    pub item_b: Option<String>,
    pub measured_mm: f64,
    pub required_mm: f64,
    pub message: String,
}

/// IPC-2221B Table 6-1 external uncoated conductor spacing (mm) by peak working voltage.
pub fn ipc2221_min_clearance_mm(peak_voltage_v: f64) -> f64 {
    let v = peak_voltage_v.abs();
    if v <= 30.0 {
        0.10
    } else if v <= 150.0 {
        0.60
    } else if v <= 300.0 {
        1.25
    } else if v <= 500.0 {
        2.50
    } else {
        2.50 + 0.005 * (v - 500.0)
    }
}

/// IPC-2221B Table 6-1 conductor layer & environmental coating classification (V3-060).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ipc2221LayerClass {
    /// B1 — Internal layers.
    Internal,
    /// B2 — External uncoated conductors, sea level up to 3,050 m.
    ExternalUncoatedSeaLevel,
    /// B3 — External uncoated conductors, above 3,050 m.
    ExternalUncoatedHighAltitude,
    /// B4 — External conductors with permanent polymer coating (soldermask).
    ExternalPolymerCoated,
    /// A6 — External conductors with conformal coating.
    ExternalConformalCoated,
}

/// Full IPC-2221B Table 6-1 high-voltage creepage/clearance (mm) with altitude/Paschen derating.
pub fn ipc2221b_min_clearance_mm(
    peak_voltage_v: f64,
    layer_class: Ipc2221LayerClass,
    altitude_m: f64,
) -> f64 {
    let v = peak_voltage_v.abs();
    let alt = altitude_m.max(0.0);
    let eff_class =
        if matches!(layer_class, Ipc2221LayerClass::ExternalUncoatedSeaLevel) && alt > 3050.0 {
            Ipc2221LayerClass::ExternalUncoatedHighAltitude
        } else {
            layer_class
        };

    let base_mm = match eff_class {
        Ipc2221LayerClass::Internal => {
            if v <= 30.0 {
                0.05
            } else if v <= 100.0 {
                0.10
            } else if v <= 300.0 {
                0.20
            } else if v <= 500.0 {
                0.25
            } else {
                0.25 + 0.0025 * (v - 500.0)
            }
        }
        Ipc2221LayerClass::ExternalUncoatedSeaLevel => {
            if v <= 30.0 {
                0.10
            } else if v <= 150.0 {
                0.60
            } else if v <= 300.0 {
                1.25
            } else if v <= 500.0 {
                2.50
            } else {
                2.50 + 0.005 * (v - 500.0)
            }
        }
        Ipc2221LayerClass::ExternalUncoatedHighAltitude => {
            if v <= 30.0 {
                0.10
            } else if v <= 50.0 {
                0.60
            } else if v <= 100.0 {
                1.50
            } else if v <= 150.0 {
                3.20
            } else if v <= 500.0 {
                12.50
            } else {
                12.50 + 0.025 * (v - 500.0)
            }
        }
        Ipc2221LayerClass::ExternalPolymerCoated => {
            if v <= 30.0 {
                0.05
            } else if v <= 100.0 {
                0.13
            } else if v <= 300.0 {
                0.40
            } else if v <= 500.0 {
                0.80
            } else {
                0.80 + 0.003_05 * (v - 500.0)
            }
        }
        Ipc2221LayerClass::ExternalConformalCoated => {
            if v <= 100.0 {
                0.13
            } else if v <= 300.0 {
                0.40
            } else if v <= 500.0 {
                0.80
            } else {
                0.80 + 0.003_05 * (v - 500.0)
            }
        }
    };

    // Apply Paschen / reduced-pressure altitude derating above 2,000 m for uncoated external air gaps.
    let alt_factor = match eff_class {
        Ipc2221LayerClass::ExternalUncoatedSeaLevel if alt > 2000.0 => {
            1.0 / (1.0 - 0.000_12 * (alt - 2000.0)).max(0.50)
        }
        Ipc2221LayerClass::ExternalUncoatedHighAltitude if alt > 3050.0 => {
            1.0 + 0.000_05 * (alt - 3050.0)
        }
        _ => 1.0,
    };
    base_mm * alt_factor
}

/// IPC-2152 (2009) universal baseline exponents for still-air FR-4 copper traces.
/// Replaces the legacy 1956 NBS / IPC-2221 curve (`b = 0.44, c = 0.725`, which
/// over-predicted 1 oz external temperature rise by ~41.6% NRMSE).
pub const IPC2152_EXT_K: f64 = 0.048;
pub const IPC2152_INT_K: f64 = 0.024;
pub const IPC2152_DT_EXP: f64 = 0.48;
pub const IPC2152_AREA_EXP: f64 = 0.74;

/// IPC-2152 (2009) steady-state temperature rise `delta_T` (°C) for copper cross-section `area_mm2`.
/// External layers carry 2x the current of internal layers for equal temperature rise.
pub fn ipc2152_delta_t_c(current_a: f64, area_mm2: f64, is_internal: bool) -> Result<f64, String> {
    ipc2152_delta_t_c_with_modifiers(current_a, area_mm2, is_internal, 1.0)
}

/// IPC-2152 (2009) steady-state temperature rise `delta_T` (°C) with an explicit thermal
/// plane/board-thickness modifier `current_scale` (> 0; 1.0 = isolated still-air 1.6 mm FR-4).
pub fn ipc2152_delta_t_c_with_modifiers(
    current_a: f64,
    area_mm2: f64,
    is_internal: bool,
    current_scale: f64,
) -> Result<f64, String> {
    if !current_a.is_finite()
        || current_a < 0.0
        || !area_mm2.is_finite()
        || area_mm2 <= 0.0
        || !current_scale.is_finite()
        || current_scale <= 0.0
    {
        return Err(
            "IPC-2152 requires finite current_a >= 0, area_mm2 > 0, and current_scale > 0".into(),
        );
    }
    if current_a == 0.0 {
        return Ok(0.0);
    }
    let area_mils2 = area_mm2 / (0.0254 * 0.0254);
    let k = if is_internal {
        IPC2152_INT_K
    } else {
        IPC2152_EXT_K
    } * current_scale;
    Ok(ep_core::det_powf(
        current_a / (k * ep_core::det_powf(area_mils2, IPC2152_AREA_EXP)),
        1.0 / IPC2152_DT_EXP,
    ))
}

/// IPC-2152 (2009) maximum DC/RMS current capacity (A) for allowable rise `delta_t_c` (°C).
pub fn ipc2152_max_current_a(
    delta_t_c: f64,
    area_mm2: f64,
    is_internal: bool,
) -> Result<f64, String> {
    if !delta_t_c.is_finite() || delta_t_c <= 0.0 || !area_mm2.is_finite() || area_mm2 <= 0.0 {
        return Err("IPC-2152 requires finite delta_t_c > 0 and area_mm2 > 0".into());
    }
    let area_mils2 = area_mm2 / (0.0254 * 0.0254);
    let k = if is_internal {
        IPC2152_INT_K
    } else {
        IPC2152_EXT_K
    };
    Ok(k * ep_core::det_powf(delta_t_c, IPC2152_DT_EXP)
        * ep_core::det_powf(area_mils2, IPC2152_AREA_EXP))
}

/// Onderdonk copper fusing current `I_fuse` (A) for pulse duration `t_pulse_s` (s),
/// cross-sectional area `area_mm2`, and ambient temperature `t_amb_c` (°C; `T_melt = 1085 °C`).
pub fn onderdonk_fusing_current_a(
    area_mm2: f64,
    t_pulse_s: f64,
    t_amb_c: f64,
) -> Result<f64, String> {
    if !area_mm2.is_finite()
        || area_mm2 <= 0.0
        || !t_pulse_s.is_finite()
        || t_pulse_s <= 0.0
        || !t_amb_c.is_finite()
        || t_amb_c >= 1085.0
        || t_amb_c <= -234.0
    {
        return Err(
            "Onderdonk equation requires area_mm2 > 0, t_pulse_s > 0, and -234 < t_amb_c < 1085 C"
                .into(),
        );
    }
    // 1 circular mil = (pi / 4) * (0.0254 mm)^2 = 5.067074790974977e-4 mm^2
    const MM2_PER_CMIL: f64 = std::f64::consts::FRAC_PI_4 * 0.0254 * 0.0254;
    let area_cmil = area_mm2 / MM2_PER_CMIL;
    let ratio = (1085.0 - t_amb_c) / (234.0 + t_amb_c) + 1.0;
    Ok(area_cmil * (ratio.log10() / (33.0 * t_pulse_s)).sqrt())
}

pub fn run_drc(board: &PcbBoard, rules: &DrcRules) -> Vec<DrcViolation> {
    let mut violations = Vec::new();

    if !board.width_mm.is_finite()
        || !board.height_mm.is_finite()
        || board.width_mm <= 0.0
        || board.height_mm <= 0.0
    {
        violations.push(DrcViolation {
            kind: DrcViolationKind::InvalidGeometry,
            item_a: board.name.clone(),
            item_b: None,
            measured_mm: f64::NAN,
            required_mm: 0.0,
            message: format!(
                "board {} has non-finite or non-positive dimensions ({} x {} mm)",
                board.name, board.width_mm, board.height_mm
            ),
        });
        return violations;
    }

    let valid_seg = |s: &crate::stackup::TraceSegment| -> bool {
        s.x1_mm.is_finite()
            && s.y1_mm.is_finite()
            && s.x2_mm.is_finite()
            && s.y2_mm.is_finite()
            && s.width_mm.is_finite()
            && s.width_mm > 0.0
            && s.max_voltage_v.is_finite()
    };

    let valid_via = |v: &crate::stackup::Via| -> bool {
        v.x_mm.is_finite()
            && v.y_mm.is_finite()
            && v.drill_mm.is_finite()
            && v.drill_mm > 0.0
            && v.pad_diameter_mm.is_finite()
            && v.pad_diameter_mm > 0.0
    };

    // 1. Per-segment checks (geometry + width + board edge keepout)
    for seg in &board.segments {
        if !valid_seg(seg) {
            violations.push(DrcViolation {
                kind: DrcViolationKind::InvalidGeometry,
                item_a: seg.id.clone(),
                item_b: None,
                measured_mm: f64::NAN,
                required_mm: rules.min_trace_width_mm,
                message: format!(
                    "trace {} contains non-finite or non-positive geometry",
                    seg.id
                ),
            });
            continue;
        }
        if seg.width_mm < rules.min_trace_width_mm {
            violations.push(DrcViolation {
                kind: DrcViolationKind::TraceWidthTooNarrow,
                item_a: seg.id.clone(),
                item_b: None,
                measured_mm: seg.width_mm,
                required_mm: rules.min_trace_width_mm,
                message: format!(
                    "trace {} width {:.3} mm < min {:.3} mm",
                    seg.id, seg.width_mm, rules.min_trace_width_mm
                ),
            });
        }

        let half_w = 0.5 * seg.width_mm;
        let min_x = seg.x1_mm.min(seg.x2_mm) - half_w;
        let min_y = seg.y1_mm.min(seg.y2_mm) - half_w;
        let max_x_gap = board.width_mm - (seg.x1_mm.max(seg.x2_mm) + half_w);
        let max_y_gap = board.height_mm - (seg.y1_mm.max(seg.y2_mm) + half_w);
        let edge_gap = min_x.min(min_y).min(max_x_gap).min(max_y_gap);
        if edge_gap < rules.min_edge_clearance_mm {
            violations.push(DrcViolation {
                kind: DrcViolationKind::BoardEdgeKeepout,
                item_a: seg.id.clone(),
                item_b: None,
                measured_mm: edge_gap,
                required_mm: rules.min_edge_clearance_mm,
                message: format!(
                    "trace {} edge clearance {:.3} mm < min {:.3} mm",
                    seg.id, edge_gap, rules.min_edge_clearance_mm
                ),
            });
        }
    }

    // 2. Pairwise same-layer inter-net clearance & IPC-2221 HV creepage
    for i in 0..board.segments.len() {
        for j in (i + 1)..board.segments.len() {
            let a = &board.segments[i];
            let b = &board.segments[j];
            if a.layer != b.layer || a.net == b.net || !valid_seg(a) || !valid_seg(b) {
                continue;
            }
            let center_dist = segment_to_segment_distance(
                (a.x1_mm, a.y1_mm),
                (a.x2_mm, a.y2_mm),
                (b.x1_mm, b.y1_mm),
                (b.x2_mm, b.y2_mm),
            );
            let edge_gap = center_dist - 0.5 * (a.width_mm + b.width_mm);
            let peak_delta_v = (a.max_voltage_v - b.max_voltage_v)
                .abs()
                .max(a.max_voltage_v.abs().max(b.max_voltage_v.abs()));
            let hv_req = ipc2221_min_clearance_mm(peak_delta_v);
            let req = rules.min_clearance_mm.max(hv_req);

            if edge_gap < req {
                let is_hv = hv_req > rules.min_clearance_mm && edge_gap >= rules.min_clearance_mm;
                let kind = if is_hv || peak_delta_v > 50.0 {
                    DrcViolationKind::HighVoltageCreepage
                } else {
                    DrcViolationKind::TraceClearance
                };
                violations.push(DrcViolation {
                    kind,
                    item_a: a.id.clone(),
                    item_b: Some(b.id.clone()),
                    measured_mm: edge_gap,
                    required_mm: req,
                    message: format!(
                        "clearance between {} ({}) and {} ({}) is {:.3} mm < required {:.3} mm",
                        a.id, a.net, b.id, b.net, edge_gap, req
                    ),
                });
            }
        }
    }

    // 3. Via geometry, drill, annular ring & board-edge keepout checks
    for v in &board.vias {
        if !valid_via(v) {
            violations.push(DrcViolation {
                kind: DrcViolationKind::InvalidGeometry,
                item_a: v.id.clone(),
                item_b: None,
                measured_mm: f64::NAN,
                required_mm: rules.min_via_drill_mm,
                message: format!("via {} contains non-finite or non-positive geometry", v.id),
            });
            continue;
        }
        if v.drill_mm < rules.min_via_drill_mm {
            violations.push(DrcViolation {
                kind: DrcViolationKind::ViaDrillTooSmall,
                item_a: v.id.clone(),
                item_b: None,
                measured_mm: v.drill_mm,
                required_mm: rules.min_via_drill_mm,
                message: format!(
                    "via {} drill {:.3} mm < min {:.3} mm",
                    v.id, v.drill_mm, rules.min_via_drill_mm
                ),
            });
        }
        let ring = 0.5 * (v.pad_diameter_mm - v.drill_mm);
        if ring < rules.min_annular_ring_mm {
            violations.push(DrcViolation {
                kind: DrcViolationKind::ViaAnnularRingTooSmall,
                item_a: v.id.clone(),
                item_b: None,
                measured_mm: ring,
                required_mm: rules.min_annular_ring_mm,
                message: format!(
                    "via {} annular ring {:.3} mm < min {:.3} mm",
                    v.id, ring, rules.min_annular_ring_mm
                ),
            });
        }
        let r = 0.5 * v.pad_diameter_mm;
        let edge_gap = (v.x_mm - r)
            .min(v.y_mm - r)
            .min(board.width_mm - (v.x_mm + r))
            .min(board.height_mm - (v.y_mm + r));
        if edge_gap < rules.min_edge_clearance_mm {
            violations.push(DrcViolation {
                kind: DrcViolationKind::BoardEdgeKeepout,
                item_a: v.id.clone(),
                item_b: None,
                measured_mm: edge_gap,
                required_mm: rules.min_edge_clearance_mm,
                message: format!(
                    "via {} edge clearance {:.3} mm < min {:.3} mm",
                    v.id, edge_gap, rules.min_edge_clearance_mm
                ),
            });
        }
    }

    // 4. Pairwise via-to-via inter-net clearance
    for i in 0..board.vias.len() {
        for j in (i + 1)..board.vias.len() {
            let a = &board.vias[i];
            let b = &board.vias[j];
            if a.net == b.net || !valid_via(a) || !valid_via(b) {
                continue;
            }
            let center_dist = (a.x_mm - b.x_mm).hypot(a.y_mm - b.y_mm);
            let gap = center_dist - 0.5 * (a.pad_diameter_mm + b.pad_diameter_mm);
            if gap < rules.min_clearance_mm {
                violations.push(DrcViolation {
                    kind: DrcViolationKind::ViaToViaClearance,
                    item_a: a.id.clone(),
                    item_b: Some(b.id.clone()),
                    measured_mm: gap,
                    required_mm: rules.min_clearance_mm,
                    message: format!(
                        "via {} ({}) to via {} ({}) clearance {:.3} mm < min {:.3} mm",
                        a.id, a.net, b.id, b.net, gap, rules.min_clearance_mm
                    ),
                });
            }
        }
    }

    // 5. Via-to-trace inter-net clearance (through-hole vias span all copper layers)
    for v in &board.vias {
        if !valid_via(v) {
            continue;
        }
        let vr = 0.5 * v.pad_diameter_mm;
        for seg in &board.segments {
            if v.net == seg.net || !valid_seg(seg) {
                continue;
            }
            let center_dist = point_to_segment_distance(
                (v.x_mm, v.y_mm),
                (seg.x1_mm, seg.y1_mm),
                (seg.x2_mm, seg.y2_mm),
            );
            let gap = center_dist - vr - 0.5 * seg.width_mm;
            let hv_req = ipc2221_min_clearance_mm(seg.max_voltage_v);
            let req = rules.min_clearance_mm.max(hv_req);
            if gap < req {
                violations.push(DrcViolation {
                    kind: DrcViolationKind::ViaToTraceClearance,
                    item_a: v.id.clone(),
                    item_b: Some(seg.id.clone()),
                    measured_mm: gap,
                    required_mm: req,
                    message: format!(
                        "via {} ({}) to trace {} ({}) clearance {:.3} mm < required {:.3} mm",
                        v.id, v.net, seg.id, seg.net, gap, req
                    ),
                });
            }
        }
    }

    violations
}

fn point_to_segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-18 {
        let ex: f64 = p.0 - a.0;
        let ey: f64 = p.1 - a.1;
        return (ex * ex + ey * ey).sqrt();
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x: f64 = a.0 + t * dx;
    let proj_y: f64 = a.1 + t * dy;
    let ex: f64 = p.0 - proj_x;
    let ey: f64 = p.1 - proj_y;
    (ex * ex + ey * ey).sqrt()
}

fn orient(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> f64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

fn on_segment(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> bool {
    p.0 >= a.0.min(b.0) - 1e-12
        && p.0 <= a.0.max(b.0) + 1e-12
        && p.1 >= a.1.min(b.1) - 1e-12
        && p.1 <= a.1.max(b.1) + 1e-12
}

fn segments_intersect(a1: (f64, f64), a2: (f64, f64), b1: (f64, f64), b2: (f64, f64)) -> bool {
    let o1 = orient(a1, a2, b1);
    let o2 = orient(a1, a2, b2);
    let o3 = orient(b1, b2, a1);
    let o4 = orient(b1, b2, a2);
    if (o1 > 0.0 && o2 < 0.0 || o1 < 0.0 && o2 > 0.0)
        && (o3 > 0.0 && o4 < 0.0 || o3 < 0.0 && o4 > 0.0)
    {
        return true;
    }
    if o1.abs() < 1e-12 && on_segment(a1, a2, b1) {
        return true;
    }
    if o2.abs() < 1e-12 && on_segment(a1, a2, b2) {
        return true;
    }
    if o3.abs() < 1e-12 && on_segment(b1, b2, a1) {
        return true;
    }
    if o4.abs() < 1e-12 && on_segment(b1, b2, a2) {
        return true;
    }
    false
}

pub fn segment_to_segment_distance(
    a1: (f64, f64),
    a2: (f64, f64),
    b1: (f64, f64),
    b2: (f64, f64),
) -> f64 {
    if segments_intersect(a1, a2, b1, b2) {
        return 0.0;
    }
    point_to_segment_distance(a1, b1, b2)
        .min(point_to_segment_distance(a2, b1, b2))
        .min(point_to_segment_distance(b1, a1, a2))
        .min(point_to_segment_distance(b2, a1, a2))
}

#[cfg(test)]
mod wave1c_drc_hardening_tests {
    use super::*;
    use crate::stackup::{CopperLayer, PcbBoard, PcbStackup, TraceSegment, Via};

    fn base_board() -> PcbBoard {
        PcbBoard {
            name: "wave1c_test".into(),
            width_mm: 50.0,
            height_mm: 50.0,
            stackup: PcbStackup::fr4_2layer_1oz(),
            segments: vec![],
            vias: vec![],
        }
    }

    #[test]
    fn catches_via_to_via_and_via_to_edge_violations() {
        let mut b = base_board();
        b.vias.push(Via {
            id: "V1".into(),
            net: "VCC".into(),
            x_mm: 10.0,
            y_mm: 10.0,
            drill_mm: 0.3,
            pad_diameter_mm: 0.6,
        });
        b.vias.push(Via {
            id: "V2".into(),
            net: "GND".into(),
            x_mm: 10.65, // edge-to-edge gap = 0.05 mm < 0.15 mm
            y_mm: 10.0,
            drill_mm: 0.3,
            pad_diameter_mm: 0.6,
        });
        b.vias.push(Via {
            id: "V3".into(),
            net: "SIG".into(),
            x_mm: 0.4, // edge gap = 0.1 mm < 0.30 mm
            y_mm: 20.0,
            drill_mm: 0.3,
            pad_diameter_mm: 0.6,
        });
        let vs = run_drc(&b, &DrcRules::default());
        assert!(vs
            .iter()
            .any(|v| v.kind == DrcViolationKind::ViaToViaClearance));
        assert!(vs
            .iter()
            .any(|v| v.kind == DrcViolationKind::BoardEdgeKeepout));
    }

    #[test]
    fn catches_via_to_trace_and_nan_geometry() {
        let mut b = base_board();
        b.vias.push(Via {
            id: "V1".into(),
            net: "VCC".into(),
            x_mm: 15.0,
            y_mm: 15.0,
            drill_mm: 0.3,
            pad_diameter_mm: 0.6,
        });
        b.segments.push(TraceSegment {
            id: "T1".into(),
            net: "GND".into(),
            layer: CopperLayer::FCu,
            x1_mm: 10.0,
            y1_mm: 15.4, // center dist = 0.4, gap = 0.4 - 0.3 - 0.1 = 0.0 < 0.15
            x2_mm: 20.0,
            y2_mm: 15.4,
            width_mm: 0.2,
            is_power_net: false,
            max_voltage_v: 3.3,
        });
        b.segments.push(TraceSegment {
            id: "T_NAN".into(),
            net: "BAD".into(),
            layer: CopperLayer::FCu,
            x1_mm: f64::NAN,
            y1_mm: 5.0,
            x2_mm: 10.0,
            y2_mm: 5.0,
            width_mm: 0.2,
            is_power_net: false,
            max_voltage_v: 3.3,
        });
        let vs = run_drc(&b, &DrcRules::default());
        assert!(vs
            .iter()
            .any(|v| v.kind == DrcViolationKind::ViaToTraceClearance));
        assert!(vs
            .iter()
            .any(|v| v.kind == DrcViolationKind::InvalidGeometry));
    }
}
