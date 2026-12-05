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
    if v <= 15.0 {
        0.10
    } else if v <= 30.0 {
        0.10
    } else if v <= 50.0 {
        0.60
    } else if v <= 100.0 {
        0.60
    } else if v <= 150.0 {
        0.60
    } else if v <= 170.0 {
        1.25
    } else if v <= 250.0 {
        1.25
    } else if v <= 300.0 {
        1.25
    } else if v <= 500.0 {
        2.50
    } else {
        2.50 + 0.005 * (v - 500.0)
    }
}

pub fn run_drc(board: &PcbBoard, rules: &DrcRules) -> Vec<DrcViolation> {
    let mut violations = Vec::new();

    // 1. Per-segment checks (width + board edge keepout)
    for seg in &board.segments {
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
            if a.layer != b.layer || a.net == b.net {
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

    // 3. Via drill & annular ring checks
    for v in &board.vias {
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
    if o1.abs() < 1e-12 && on_segment(a1, a2, b1) { return true; }
    if o2.abs() < 1e-12 && on_segment(a1, a2, b2) { return true; }
    if o3.abs() < 1e-12 && on_segment(b1, b2, a1) { return true; }
    if o4.abs() < 1e-12 && on_segment(b1, b2, a2) { return true; }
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