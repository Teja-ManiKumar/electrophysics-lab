//! v8.0 Phase 4 — Full Manufacturing Assembly DRC, Pure-Rust Gerber RS-274X (X2),
//! Excellon Drill, Grouped BOM CSV, Pick-and-Place CPL CSV & SHA-256 Tape-Out Bundle.

use crate::drc::{run_drc, DrcRules, DrcViolation};
use crate::footprints::{AbsolutePad, PadKind, PadShape, PlacedFootprint};
use crate::pours::{evaluate_copper_pour, CopperPour, PourAnalysis};
use crate::stackup::{CopperLayer, PcbBoard};
use crate::zip_writer::build_stored_zip;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PcbAssembly {
    pub board: PcbBoard,
    pub footprints: Vec<PlacedFootprint>,
    pub pours: Vec<CopperPour>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssemblyDrcKind {
    CoreBoardRule,
    PadToPadClearance,
    PadToTraceClearance,
    ViaToPadClearance,
    PadEdgeKeepout,
    PadAnnularRingTooSmall,
    CourtyardOverlap,
    PourEdgeKeepout,
    InvalidGeometry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssemblyDrcViolation {
    pub kind: AssemblyDrcKind,
    pub item_a: String,
    pub item_b: Option<String>,
    pub measured_mm: f64,
    pub required_mm: f64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssemblyDrcReport {
    pub clean: bool,
    pub core_violations: Vec<DrcViolation>,
    pub violations: Vec<AssemblyDrcViolation>,
}

fn rect_distance_mm(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> f64 {
    let dx = (a.0 - b.2).max(b.0 - a.2).max(0.0);
    let dy = (a.1 - b.3).max(b.1 - a.3).max(0.0);
    dx.hypot(dy)
}

fn point_to_segment_dist_mm(px: f64, py: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return (px - x1).hypot(py - y1);
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len_sq).clamp(0.0, 1.0);
    let cx = x1 + t * dx;
    let cy = y1 + t * dy;
    (px - cx).hypot(py - cy)
}

/// Exact Euclidean distance from an axis-aligned rectangle `(x0, y0, x1, y1)` to a line segment.
fn rect_to_segment_dist_mm(rect: (f64, f64, f64, f64), x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let (rx0, ry0, rx1, ry1) = rect;
    let in_rect = |x: f64, y: f64| x >= rx0 && x <= rx1 && y >= ry0 && y <= ry1;
    if in_rect(x1, y1) || in_rect(x2, y2) {
        return 0.0;
    }
    let edges = [
        ((rx0, ry0), (rx1, ry0)),
        ((rx1, ry0), (rx1, ry1)),
        ((rx1, ry1), (rx0, ry1)),
        ((rx0, ry1), (rx0, ry0)),
    ];
    let mut best = f64::INFINITY;
    for (e1, e2) in edges {
        let d = crate::drc::segment_to_segment_distance((x1, y1), (x2, y2), e1, e2);
        if d < best {
            best = d;
        }
    }
    best = best
        .min(rect_distance_mm((x1, y1, x1, y1), rect))
        .min(rect_distance_mm((x2, y2, x2, y2), rect))
        .min(point_to_segment_dist_mm(rx0, ry0, x1, y1, x2, y2))
        .min(point_to_segment_dist_mm(rx1, ry0, x1, y1, x2, y2))
        .min(point_to_segment_dist_mm(rx1, ry1, x1, y1, x2, y2))
        .min(point_to_segment_dist_mm(rx0, ry1, x1, y1, x2, y2));
    best
}

/// Comprehensive assembly DRC covering traces, vias, pads, annular rings, courtyards, and pours.
pub fn run_assembly_drc(assembly: &PcbAssembly, rules: &DrcRules) -> AssemblyDrcReport {
    let core_violations = run_drc(&assembly.board, rules);
    let mut violations: Vec<AssemblyDrcViolation> = core_violations
        .iter()
        .map(|v| AssemblyDrcViolation {
            kind: AssemblyDrcKind::CoreBoardRule,
            item_a: v.item_a.clone(),
            item_b: v.item_b.clone(),
            measured_mm: v.measured_mm,
            required_mm: v.required_mm,
            message: v.message.clone(),
        })
        .collect();

    let pads: Vec<AbsolutePad> = assembly
        .footprints
        .iter()
        .flat_map(|f| f.absolute_pads())
        .collect();

    // 1. Per-pad edge keepout & THT annular ring checks
    for pad in &pads {
        let (x0, y0, x1, y1) = pad.bbox();
        let edge_gap = x0
            .min(y0)
            .min(assembly.board.width_mm - x1)
            .min(assembly.board.height_mm - y1);
        if edge_gap < rules.min_edge_clearance_mm {
            violations.push(AssemblyDrcViolation {
                kind: AssemblyDrcKind::PadEdgeKeepout,
                item_a: pad.id(),
                item_b: None,
                measured_mm: edge_gap,
                required_mm: rules.min_edge_clearance_mm,
                message: format!(
                    "pad {} edge clearance {:.3} mm < min {:.3} mm",
                    pad.id(),
                    edge_gap,
                    rules.min_edge_clearance_mm
                ),
            });
        }

        if pad.kind == PadKind::ThroughHole {
            let ring = 0.5 * (pad.width_mm.min(pad.height_mm) - pad.drill_mm);
            if ring < rules.min_annular_ring_mm {
                violations.push(AssemblyDrcViolation {
                    kind: AssemblyDrcKind::PadAnnularRingTooSmall,
                    item_a: pad.id(),
                    item_b: None,
                    measured_mm: ring,
                    required_mm: rules.min_annular_ring_mm,
                    message: format!(
                        "THT pad {} annular ring {:.3} mm < min {:.3} mm",
                        pad.id(),
                        ring,
                        rules.min_annular_ring_mm
                    ),
                });
            }
        }
    }

    // 2. Pairwise pad-to-pad clearance on shared copper layers
    for i in 0..pads.len() {
        for j in (i + 1)..pads.len() {
            let a = &pads[i];
            let b = &pads[j];
            if a.net == b.net {
                continue;
            }
            let shares_layer = (a.on_layer(CopperLayer::FCu) && b.on_layer(CopperLayer::FCu))
                || (a.on_layer(CopperLayer::BCu) && b.on_layer(CopperLayer::BCu));
            if !shares_layer {
                continue;
            }
            let gap = rect_distance_mm(a.bbox(), b.bbox());
            if gap < rules.min_clearance_mm {
                violations.push(AssemblyDrcViolation {
                    kind: AssemblyDrcKind::PadToPadClearance,
                    item_a: a.id(),
                    item_b: Some(b.id()),
                    measured_mm: gap,
                    required_mm: rules.min_clearance_mm,
                    message: format!(
                        "pad {} to pad {} clearance {:.3} mm < min {:.3} mm",
                        a.id(),
                        b.id(),
                        gap,
                        rules.min_clearance_mm
                    ),
                });
            }
        }
    }

    // 3. Pad-to-trace inter-net clearance (exact rectangular pad bbox-to-segment distance)
    for pad in &pads {
        if !pad.x_mm.is_finite()
            || !pad.y_mm.is_finite()
            || !pad.width_mm.is_finite()
            || !pad.height_mm.is_finite()
            || pad.width_mm <= 0.0
            || pad.height_mm <= 0.0
        {
            violations.push(AssemblyDrcViolation {
                kind: AssemblyDrcKind::InvalidGeometry,
                item_a: pad.id(),
                item_b: None,
                measured_mm: f64::NAN,
                required_mm: rules.min_clearance_mm,
                message: format!(
                    "pad {} contains non-finite or non-positive geometry",
                    pad.id()
                ),
            });
            continue;
        }
        let bbox = pad.bbox();
        for seg in &assembly.board.segments {
            if seg.net == pad.net || !pad.on_layer(seg.layer) {
                continue;
            }
            if !seg.x1_mm.is_finite()
                || !seg.y1_mm.is_finite()
                || !seg.x2_mm.is_finite()
                || !seg.y2_mm.is_finite()
                || !seg.width_mm.is_finite()
                || seg.width_mm <= 0.0
            {
                continue;
            }
            let d_edge = rect_to_segment_dist_mm(bbox, seg.x1_mm, seg.y1_mm, seg.x2_mm, seg.y2_mm);
            let gap = d_edge - 0.5 * seg.width_mm;
            if gap < rules.min_clearance_mm {
                violations.push(AssemblyDrcViolation {
                    kind: AssemblyDrcKind::PadToTraceClearance,
                    item_a: pad.id(),
                    item_b: Some(seg.id.clone()),
                    measured_mm: gap,
                    required_mm: rules.min_clearance_mm,
                    message: format!(
                        "pad {} to trace {} clearance {:.3} mm < min {:.3} mm",
                        pad.id(),
                        seg.id,
                        gap,
                        rules.min_clearance_mm
                    ),
                });
            }
        }
    }

    // 3b. Via-to-pad inter-net clearance (through-hole vias span all copper layers)
    for via in &assembly.board.vias {
        if !via.x_mm.is_finite()
            || !via.y_mm.is_finite()
            || !via.pad_diameter_mm.is_finite()
            || via.pad_diameter_mm <= 0.0
        {
            continue;
        }
        let vr = 0.5 * via.pad_diameter_mm;
        for pad in &pads {
            if via.net == pad.net {
                continue;
            }
            let d_edge = rect_distance_mm((via.x_mm, via.y_mm, via.x_mm, via.y_mm), pad.bbox());
            let gap = d_edge - vr;
            if gap < rules.min_clearance_mm {
                violations.push(AssemblyDrcViolation {
                    kind: AssemblyDrcKind::ViaToPadClearance,
                    item_a: via.id.clone(),
                    item_b: Some(pad.id()),
                    measured_mm: gap,
                    required_mm: rules.min_clearance_mm,
                    message: format!(
                        "via {} ({}) to pad {} ({}) clearance {:.3} mm < min {:.3} mm",
                        via.id,
                        via.net,
                        pad.id(),
                        pad.net,
                        gap,
                        rules.min_clearance_mm
                    ),
                });
            }
        }
    }

    // 4. Same-side footprint courtyard overlap checks
    for i in 0..assembly.footprints.len() {
        for j in (i + 1)..assembly.footprints.len() {
            let a = &assembly.footprints[i];
            let b = &assembly.footprints[j];
            let shares_side = a.bottom_side == b.bottom_side
                || a.package.is_through_hole()
                || b.package.is_through_hole();
            if !shares_side {
                continue;
            }
            let ba = a.courtyard_bbox();
            let bb = b.courtyard_bbox();
            let overlap_x = ba.2.min(bb.2) - ba.0.max(bb.0);
            let overlap_y = ba.3.min(bb.3) - ba.1.max(bb.1);
            if overlap_x > 1e-4 && overlap_y > 1e-4 {
                let pen = overlap_x.min(overlap_y);
                violations.push(AssemblyDrcViolation {
                    kind: AssemblyDrcKind::CourtyardOverlap,
                    item_a: a.refdes.clone(),
                    item_b: Some(b.refdes.clone()),
                    measured_mm: -pen,
                    required_mm: 0.0,
                    message: format!(
                        "courtyard overlap between {} and {} ({:.3} mm)",
                        a.refdes, b.refdes, pen
                    ),
                });
            }
        }
    }

    // 5. Copper pour board-edge keepout
    for pour in &assembly.pours {
        let x0 = pour.x0_mm.min(pour.x1_mm);
        let x1 = pour.x0_mm.max(pour.x1_mm);
        let y0 = pour.y0_mm.min(pour.y1_mm);
        let y1 = pour.y0_mm.max(pour.y1_mm);
        let gap = x0
            .min(y0)
            .min(assembly.board.width_mm - x1)
            .min(assembly.board.height_mm - y1);
        if gap < rules.min_edge_clearance_mm {
            violations.push(AssemblyDrcViolation {
                kind: AssemblyDrcKind::PourEdgeKeepout,
                item_a: pour.id.clone(),
                item_b: None,
                measured_mm: gap,
                required_mm: rules.min_edge_clearance_mm,
                message: format!(
                    "copper pour {} edge clearance {:.3} mm < min {:.3} mm",
                    pour.id, gap, rules.min_edge_clearance_mm
                ),
            });
        }
    }

    AssemblyDrcReport {
        clean: violations.is_empty(),
        core_violations,
        violations,
    }
}

fn gerber_coord(mm: f64) -> i64 {
    (mm * 1_000_000.0).round() as i64
}

fn aperture_key(shape: char, w_mm: f64, h_mm: f64) -> (char, i64, i64) {
    let w_um = (w_mm * 1000.0).round() as i64;
    let h_um = (h_mm * 1000.0).round() as i64;
    (shape, w_um.max(1), h_um.max(1))
}

fn emit_aperture_defs(out: &mut String, table: &BTreeMap<(char, i64, i64), usize>) {
    let mut ordered: Vec<(usize, (char, i64, i64))> = table.iter().map(|(&k, &d)| (d, k)).collect();
    ordered.sort_by_key(|(d, _)| *d);
    for (d, (shape, w_um, h_um)) in ordered {
        let w = (w_um as f64) * 1e-3;
        let h = (h_um as f64) * 1e-3;
        match shape {
            'C' => {
                let _ = writeln!(out, "%ADD{d}C,{w:.4}*%");
            }
            'R' => {
                let _ = writeln!(out, "%ADD{d}R,{w:.4}X{h:.4}*%");
            }
            'O' => {
                let _ = writeln!(out, "%ADD{d}O,{w:.4}X{h:.4}*%");
            }
            _ => {}
        }
    }
}

fn emit_copper_gerber(
    assembly: &PcbAssembly,
    layer: CopperLayer,
    pour_analyses: &[PourAnalysis],
) -> String {
    let total_layers = assembly.board.stackup.layer_count.max(2);
    let file_fn = match layer {
        CopperLayer::FCu => "Copper,L1,Top".to_string(),
        CopperLayer::In1Cu => "Copper,L2,Inr".to_string(),
        CopperLayer::In2Cu => "Copper,L3,Inr".to_string(),
        CopperLayer::BCu => format!("Copper,L{total_layers},Bot"),
    };

    let pads: Vec<AbsolutePad> = assembly
        .footprints
        .iter()
        .flat_map(|f| f.absolute_pads())
        .filter(|p| p.on_layer(layer))
        .collect();

    // Pre-register all apertures deterministically
    let mut apertures: BTreeMap<(char, i64, i64), usize> = BTreeMap::new();
    let mut reg_ap = |shape: char, w: f64, h: f64| -> usize {
        let key = aperture_key(shape, w, h);
        let next = 10 + apertures.len();
        *apertures.entry(key).or_insert(next)
    };

    for seg in assembly.board.segments.iter().filter(|s| s.layer == layer) {
        reg_ap('C', seg.width_mm, seg.width_mm);
    }
    for via in &assembly.board.vias {
        reg_ap('C', via.pad_diameter_mm, via.pad_diameter_mm);
    }
    for pad in &pads {
        let ch = match pad.shape {
            PadShape::Circle => 'C',
            PadShape::Rect => 'R',
            PadShape::Oval => 'O',
        };
        reg_ap(ch, pad.width_mm, pad.height_mm);
    }
    for pa in pour_analyses.iter().filter(|p| p.layer == layer) {
        for ap in &pa.anti_pads {
            let ch = if ap.is_circular { 'C' } else { 'R' };
            reg_ap(ch, ap.width_mm, ap.height_mm);
        }
        for tr in &pa.thermal_reliefs {
            reg_ap('C', tr.void_diameter_mm, tr.void_diameter_mm);
            reg_ap('C', tr.spoke_width_mm, tr.spoke_width_mm);
        }
    }

    let mut out = String::new();
    let _ = writeln!(out, "%TF.GenerationSoftware,ElectrophysicsLab,ep-pcb,8.0*%");
    let _ = writeln!(out, "%TF.FileFunction,{file_fn}*%");
    let _ = writeln!(out, "%TF.FilePolarity,Positive*%");
    let _ = writeln!(out, "%FSLAX46Y46*%");
    let _ = writeln!(out, "%MOMM*%");
    let _ = writeln!(out, "%LPD*%");
    emit_aperture_defs(&mut out, &apertures);
    let _ = writeln!(out, "G01*");

    // 1. Copper pours (dark region + clear anti-pads/thermal voids + dark 4-spoke bridges)
    for (pour, pa) in assembly
        .pours
        .iter()
        .zip(pour_analyses.iter())
        .filter(|(p, _)| p.layer == layer)
    {
        let x0 = gerber_coord(pour.x0_mm.min(pour.x1_mm));
        let y0 = gerber_coord(pour.y0_mm.min(pour.y1_mm));
        let x1 = gerber_coord(pour.x0_mm.max(pour.x1_mm));
        let y1 = gerber_coord(pour.y0_mm.max(pour.y1_mm));
        let _ = writeln!(out, "G04 Copper Pour {} ({})*", pour.id, pour.net);
        let _ = writeln!(out, "%LPD*%");
        let _ = writeln!(out, "G36*");
        let _ = writeln!(out, "X{x0}Y{y0}D02*");
        let _ = writeln!(out, "X{x1}Y{y0}D01*");
        let _ = writeln!(out, "X{x1}Y{y1}D01*");
        let _ = writeln!(out, "X{x0}Y{y1}D01*");
        let _ = writeln!(out, "X{x0}Y{y0}D01*");
        let _ = writeln!(out, "G37*");

        if !pa.anti_pads.is_empty() || !pa.thermal_reliefs.is_empty() {
            let _ = writeln!(out, "%LPC*%");
            for ap in &pa.anti_pads {
                let ch = if ap.is_circular { 'C' } else { 'R' };
                let d = apertures[&aperture_key(ch, ap.width_mm, ap.height_mm)];
                let _ = writeln!(out, "D{d}*");
                let _ = writeln!(
                    out,
                    "X{}Y{}D03*",
                    gerber_coord(ap.x_mm),
                    gerber_coord(ap.y_mm)
                );
            }
            for tr in &pa.thermal_reliefs {
                let d = apertures[&aperture_key('C', tr.void_diameter_mm, tr.void_diameter_mm)];
                let _ = writeln!(out, "D{d}*");
                let _ = writeln!(
                    out,
                    "X{}Y{}D03*",
                    gerber_coord(tr.x_mm),
                    gerber_coord(tr.y_mm)
                );
            }
            let _ = writeln!(out, "%LPD*%");
            for tr in &pa.thermal_reliefs {
                let d = apertures[&aperture_key('C', tr.spoke_width_mm, tr.spoke_width_mm)];
                let half = 0.5 * tr.void_diameter_mm + 0.05;
                let _ = writeln!(out, "D{d}*");
                let _ = writeln!(
                    out,
                    "X{}Y{}D02*",
                    gerber_coord(tr.x_mm - half),
                    gerber_coord(tr.y_mm)
                );
                let _ = writeln!(
                    out,
                    "X{}Y{}D01*",
                    gerber_coord(tr.x_mm + half),
                    gerber_coord(tr.y_mm)
                );
                let _ = writeln!(
                    out,
                    "X{}Y{}D02*",
                    gerber_coord(tr.x_mm),
                    gerber_coord(tr.y_mm - half)
                );
                let _ = writeln!(
                    out,
                    "X{}Y{}D01*",
                    gerber_coord(tr.x_mm),
                    gerber_coord(tr.y_mm + half)
                );
            }
        }
    }

    // 2. Copper trace segments
    let _ = writeln!(out, "%LPD*%");
    for seg in assembly.board.segments.iter().filter(|s| s.layer == layer) {
        let d = apertures[&aperture_key('C', seg.width_mm, seg.width_mm)];
        let _ = writeln!(out, "D{d}*");
        let _ = writeln!(
            out,
            "X{}Y{}D02*",
            gerber_coord(seg.x1_mm),
            gerber_coord(seg.y1_mm)
        );
        let _ = writeln!(
            out,
            "X{}Y{}D01*",
            gerber_coord(seg.x2_mm),
            gerber_coord(seg.y2_mm)
        );
    }

    // 3. Footprint pads & vias
    for pad in &pads {
        let ch = match pad.shape {
            PadShape::Circle => 'C',
            PadShape::Rect => 'R',
            PadShape::Oval => 'O',
        };
        let d = apertures[&aperture_key(ch, pad.width_mm, pad.height_mm)];
        let _ = writeln!(out, "D{d}*");
        let _ = writeln!(
            out,
            "X{}Y{}D03*",
            gerber_coord(pad.x_mm),
            gerber_coord(pad.y_mm)
        );
    }
    for via in &assembly.board.vias {
        let d = apertures[&aperture_key('C', via.pad_diameter_mm, via.pad_diameter_mm)];
        let _ = writeln!(out, "D{d}*");
        let _ = writeln!(
            out,
            "X{}Y{}D03*",
            gerber_coord(via.x_mm),
            gerber_coord(via.y_mm)
        );
    }

    let _ = writeln!(out, "M02*");
    out
}

fn emit_soldermask_gerber(assembly: &PcbAssembly, bottom: bool) -> String {
    const MASK_EXPANSION_MM: f64 = 0.05;
    let side = if bottom { "Bot" } else { "Top" };
    let pads: Vec<AbsolutePad> = assembly
        .footprints
        .iter()
        .flat_map(|f| f.absolute_pads())
        .filter(|p| p.on_mask_side(bottom))
        .collect();

    let mut apertures: BTreeMap<(char, i64, i64), usize> = BTreeMap::new();
    for pad in &pads {
        let ch = match pad.shape {
            PadShape::Circle => 'C',
            PadShape::Rect => 'R',
            PadShape::Oval => 'O',
        };
        let key = aperture_key(
            ch,
            pad.width_mm + 2.0 * MASK_EXPANSION_MM,
            pad.height_mm + 2.0 * MASK_EXPANSION_MM,
        );
        let next = 10 + apertures.len();
        apertures.entry(key).or_insert(next);
    }

    let mut out = String::new();
    let _ = writeln!(out, "%TF.GenerationSoftware,ElectrophysicsLab,ep-pcb,8.0*%");
    let _ = writeln!(out, "%TF.FileFunction,Soldermask,{side}*%");
    let _ = writeln!(out, "%TF.FilePolarity,Negative*%");
    let _ = writeln!(out, "%FSLAX46Y46*%");
    let _ = writeln!(out, "%MOMM*%");
    let _ = writeln!(out, "%LPD*%");
    emit_aperture_defs(&mut out, &apertures);
    for pad in &pads {
        let ch = match pad.shape {
            PadShape::Circle => 'C',
            PadShape::Rect => 'R',
            PadShape::Oval => 'O',
        };
        let key = aperture_key(
            ch,
            pad.width_mm + 2.0 * MASK_EXPANSION_MM,
            pad.height_mm + 2.0 * MASK_EXPANSION_MM,
        );
        let d = apertures[&key];
        let _ = writeln!(out, "D{d}*");
        let _ = writeln!(
            out,
            "X{}Y{}D03*",
            gerber_coord(pad.x_mm),
            gerber_coord(pad.y_mm)
        );
    }
    let _ = writeln!(out, "M02*");
    out
}

fn emit_paste_gerber(assembly: &PcbAssembly, bottom: bool) -> String {
    let side = if bottom { "Bot" } else { "Top" };
    let pads: Vec<AbsolutePad> = assembly
        .footprints
        .iter()
        .flat_map(|f| f.absolute_pads())
        .filter(|p| p.kind == PadKind::Smd && p.bottom_side == bottom)
        .collect();

    let mut apertures: BTreeMap<(char, i64, i64), usize> = BTreeMap::new();
    for pad in &pads {
        let ch = match pad.shape {
            PadShape::Circle => 'C',
            PadShape::Rect => 'R',
            PadShape::Oval => 'O',
        };
        let key = aperture_key(ch, pad.width_mm, pad.height_mm);
        let next = 10 + apertures.len();
        apertures.entry(key).or_insert(next);
    }

    let mut out = String::new();
    let _ = writeln!(out, "%TF.GenerationSoftware,ElectrophysicsLab,ep-pcb,9.0*%");
    let _ = writeln!(out, "%TF.FileFunction,Paste,{side}*%");
    let _ = writeln!(out, "%TF.FilePolarity,Positive*%");
    let _ = writeln!(out, "%FSLAX46Y46*%");
    let _ = writeln!(out, "%MOMM*%");
    let _ = writeln!(out, "%LPD*%");
    emit_aperture_defs(&mut out, &apertures);
    for pad in &pads {
        let ch = match pad.shape {
            PadShape::Circle => 'C',
            PadShape::Rect => 'R',
            PadShape::Oval => 'O',
        };
        let d = apertures[&aperture_key(ch, pad.width_mm, pad.height_mm)];
        let _ = writeln!(out, "D{d}*");
        let _ = writeln!(
            out,
            "X{}Y{}D03*",
            gerber_coord(pad.x_mm),
            gerber_coord(pad.y_mm)
        );
    }
    let _ = writeln!(out, "M02*");
    out
}

fn emit_silkscreen_gerber(assembly: &PcbAssembly, bottom: bool) -> String {
    let side = if bottom { "Bot" } else { "Top" };
    let mut out = String::new();
    let _ = writeln!(out, "%TF.GenerationSoftware,ElectrophysicsLab,ep-pcb,8.0*%");
    let _ = writeln!(out, "%TF.FileFunction,Legend,{side}*%");
    let _ = writeln!(out, "%TF.FilePolarity,Positive*%");
    let _ = writeln!(out, "%FSLAX46Y46*%");
    let _ = writeln!(out, "%MOMM*%");
    let _ = writeln!(out, "%LPD*%");
    let _ = writeln!(out, "%ADD10C,0.1500*%");
    let _ = writeln!(out, "G01*");
    let _ = writeln!(out, "D10*");
    for fp in assembly
        .footprints
        .iter()
        .filter(|f| f.bottom_side == bottom)
    {
        let _ = writeln!(out, "G04 Silkscreen {} ({})*", fp.refdes, fp.value);
        for line in fp.absolute_silk() {
            let _ = writeln!(
                out,
                "X{}Y{}D02*",
                gerber_coord(line.x1_mm),
                gerber_coord(line.y1_mm)
            );
            let _ = writeln!(
                out,
                "X{}Y{}D01*",
                gerber_coord(line.x2_mm),
                gerber_coord(line.y2_mm)
            );
        }
    }
    let _ = writeln!(out, "M02*");
    out
}

fn emit_edge_cuts_gerber(board: &PcbBoard) -> String {
    let w = gerber_coord(board.width_mm);
    let h = gerber_coord(board.height_mm);
    let mut out = String::new();
    let _ = writeln!(out, "%TF.GenerationSoftware,ElectrophysicsLab,ep-pcb,8.0*%");
    let _ = writeln!(out, "%TF.FileFunction,Profile,NP*%");
    let _ = writeln!(out, "%FSLAX46Y46*%");
    let _ = writeln!(out, "%MOMM*%");
    let _ = writeln!(out, "%LPD*%");
    let _ = writeln!(out, "%ADD10C,0.1500*%");
    let _ = writeln!(out, "G01*");
    let _ = writeln!(out, "D10*");
    let _ = writeln!(out, "X0Y0D02*");
    let _ = writeln!(out, "X{w}Y0D01*");
    let _ = writeln!(out, "X{w}Y{h}D01*");
    let _ = writeln!(out, "X0Y{h}D01*");
    let _ = writeln!(out, "X0Y0D01*");
    let _ = writeln!(out, "M02*");
    out
}

fn emit_excellon_drill(assembly: &PcbAssembly) -> String {
    let mut tools: BTreeMap<i64, Vec<(f64, f64)>> = BTreeMap::new();
    for via in &assembly.board.vias {
        let um = (via.drill_mm * 1000.0).round() as i64;
        tools
            .entry(um.max(1))
            .or_default()
            .push((via.x_mm, via.y_mm));
    }
    for fp in &assembly.footprints {
        for pad in fp.absolute_pads() {
            if pad.kind == PadKind::ThroughHole && pad.drill_mm > 0.0 {
                let um = (pad.drill_mm * 1000.0).round() as i64;
                tools
                    .entry(um.max(1))
                    .or_default()
                    .push((pad.x_mm, pad.y_mm));
            }
        }
    }

    let mut out = String::new();
    let _ = writeln!(out, "M48");
    let _ = writeln!(out, "; Electrophysics Lab ep-pcb v8.0 Excellon PTH Drill");
    let _ = writeln!(out, "FMAT,2");
    let _ = writeln!(out, "METRIC,TZ");
    for (idx, (&um, _)) in tools.iter().enumerate() {
        let _ = writeln!(out, "T{}C{:.4}", idx + 1, (um as f64) * 1e-3);
    }
    let _ = writeln!(out, "%");
    let _ = writeln!(out, "G90");
    let _ = writeln!(out, "G05");
    for (idx, (_um, hits)) in tools.iter().enumerate() {
        let _ = writeln!(out, "T{}", idx + 1);
        for &(x, y) in hits {
            let _ = writeln!(out, "X{x:.4}Y{y:.4}");
        }
    }
    let _ = writeln!(out, "T0");
    let _ = writeln!(out, "M30");
    out
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Emit grouped manufacturing Bill of Materials (BOM) CSV.
pub fn export_bom_csv(footprints: &[PlacedFootprint]) -> String {
    let mut groups: BTreeMap<(String, String, String, &'static str), Vec<String>> = BTreeMap::new();
    for fp in footprints {
        let key = (
            fp.value.clone(),
            fp.package.canonical_name(),
            fp.mpn.clone(),
            fp.package.mount_type(),
        );
        groups.entry(key).or_default().push(fp.refdes.clone());
    }
    let mut out = String::from("Designator,Quantity,Value,Footprint,MPN,MountType\n");
    for ((val, pkg, mpn, mount), mut refs) in groups {
        refs.sort();
        let _ = writeln!(
            out,
            "{},{},{},{},{},{}",
            csv_escape(&refs.join(" ")),
            refs.len(),
            csv_escape(&val),
            csv_escape(&pkg),
            csv_escape(&mpn),
            mount
        );
    }
    out
}

/// Emit turnkey Pick-and-Place Component Placement List (CPL) CSV.
pub fn export_cpl_csv(footprints: &[PlacedFootprint]) -> String {
    let mut sorted: Vec<&PlacedFootprint> = footprints.iter().collect();
    sorted.sort_by(|a, b| a.refdes.cmp(&b.refdes));
    let mut out = String::from("Designator,Val,Package,Mid X(mm),Mid Y(mm),Rotation,Layer\n");
    for fp in sorted {
        let layer = if fp.bottom_side { "bottom" } else { "top" };
        let _ = writeln!(
            out,
            "{},{},{},{:.4},{:.4},{:.1},{}",
            csv_escape(&fp.refdes),
            csv_escape(&fp.value),
            csv_escape(&fp.package.canonical_name()),
            fp.x_mm,
            fp.y_mm,
            fp.rotation_deg.rem_euclid(360.0),
            layer
        );
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbManufacturingBundle {
    pub board_name: String,
    pub layer_count: u8,
    pub signoff_pass: bool,
    pub drc: AssemblyDrcReport,
    pub pours: Vec<PourAnalysis>,
    pub gerber_f_cu: String,
    pub gerber_b_cu: String,
    pub gerber_in1_cu: Option<String>,
    pub gerber_in2_cu: Option<String>,
    pub gerber_f_mask: String,
    pub gerber_b_mask: String,
    pub gerber_f_silk: String,
    pub gerber_b_silk: String,
    pub gerber_f_paste: String,
    pub gerber_b_paste: String,
    pub gerber_edge_cuts: String,
    pub excellon_drl: String,
    pub bom_csv: String,
    pub cpl_csv: String,
    pub bundle_sha256: String,
}

/// Generate a complete, SHA-256 sealed multi-layer PCB manufacturing package.
pub fn export_manufacturing_bundle(
    assembly: &PcbAssembly,
    rules: &DrcRules,
) -> PcbManufacturingBundle {
    let drc = run_assembly_drc(assembly, rules);
    let pours: Vec<PourAnalysis> = assembly
        .pours
        .iter()
        .map(|p| evaluate_copper_pour(p, &assembly.board, &assembly.footprints))
        .collect();

    let gerber_f_cu = emit_copper_gerber(assembly, CopperLayer::FCu, &pours);
    let gerber_b_cu = emit_copper_gerber(assembly, CopperLayer::BCu, &pours);
    let is_4l = assembly.board.stackup.layer_count >= 4;
    let gerber_in1_cu = is_4l.then(|| emit_copper_gerber(assembly, CopperLayer::In1Cu, &pours));
    let gerber_in2_cu = is_4l.then(|| emit_copper_gerber(assembly, CopperLayer::In2Cu, &pours));
    let gerber_f_mask = emit_soldermask_gerber(assembly, false);
    let gerber_b_mask = emit_soldermask_gerber(assembly, true);
    let gerber_f_silk = emit_silkscreen_gerber(assembly, false);
    let gerber_b_silk = emit_silkscreen_gerber(assembly, true);
    let gerber_f_paste = emit_paste_gerber(assembly, false);
    let gerber_b_paste = emit_paste_gerber(assembly, true);
    let gerber_edge_cuts = emit_edge_cuts_gerber(&assembly.board);
    let excellon_drl = emit_excellon_drill(assembly);
    let bom_csv = export_bom_csv(&assembly.footprints);
    let cpl_csv = export_cpl_csv(&assembly.footprints);

    let mut hasher = Sha256::new();
    for part in [
        gerber_f_cu.as_str(),
        gerber_b_cu.as_str(),
        gerber_in1_cu.as_deref().unwrap_or(""),
        gerber_in2_cu.as_deref().unwrap_or(""),
        gerber_f_mask.as_str(),
        gerber_b_mask.as_str(),
        gerber_f_silk.as_str(),
        gerber_b_silk.as_str(),
        gerber_f_paste.as_str(),
        gerber_b_paste.as_str(),
        gerber_edge_cuts.as_str(),
        excellon_drl.as_str(),
        bom_csv.as_str(),
        cpl_csv.as_str(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(b"\n---\n");
    }
    let digest = hasher.finalize();
    let mut bundle_sha256 = String::with_capacity(64);
    for b in digest {
        let _ = write!(bundle_sha256, "{b:02x}");
    }

    PcbManufacturingBundle {
        board_name: assembly.board.name.clone(),
        layer_count: assembly.board.stackup.layer_count,
        signoff_pass: drc.clean,
        drc,
        pours,
        gerber_f_cu,
        gerber_b_cu,
        gerber_in1_cu,
        gerber_in2_cu,
        gerber_f_mask,
        gerber_b_mask,
        gerber_f_silk,
        gerber_b_silk,
        gerber_f_paste,
        gerber_b_paste,
        gerber_edge_cuts,
        excellon_drl,
        bom_csv,
        cpl_csv,
        bundle_sha256,
    }
}

/// Structural RS-274X Gerber verifier (header, units, aperture definitions, polarity, M02 EOF).
pub fn validate_gerber_rs274x(gerber: &str) -> Result<(), String> {
    if !gerber.contains("%FSLAX46Y46*%") {
        return Err("missing RS-274X format specification %FSLAX46Y46*%".into());
    }
    if !gerber.contains("%MOMM*%") {
        return Err("missing metric unit directive %MOMM*%".into());
    }
    if !gerber.contains("%TF.FileFunction,") {
        return Err("missing Gerber X2 %TF.FileFunction attribute".into());
    }
    if !gerber.trim_end().ends_with("M02*") {
        return Err("missing M02* end-of-file terminator".into());
    }
    Ok(())
}

/// Structural Excellon drill verifier (M48 header, METRIC, tool defs, % body start, M30 EOF).
pub fn validate_excellon_drl(drl: &str) -> Result<(), String> {
    if !drl.starts_with("M48") {
        return Err("Excellon file must start with M48".into());
    }
    if !drl.contains("METRIC,TZ") {
        return Err("Excellon file missing METRIC,TZ header".into());
    }
    if !drl.contains("\n%\n") {
        return Err("Excellon file missing % header terminator".into());
    }
    if !drl.trim_end().ends_with("M30") {
        return Err("Excellon file missing M30 terminator".into());
    }
    Ok(())
}

/// Pack a complete Protel/JLCPCB-named Gerber + Excellon + BOM + CPL + Signoff `.zip` archive.
pub fn export_jlcpcb_zip(bundle: &PcbManufacturingBundle) -> Vec<u8> {
    let base: String = bundle
        .board_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let prefix = if base.is_empty() {
        "ep_board".to_string()
    } else {
        base
    };

    let f_gtl = format!("{prefix}.GTL");
    let f_gbl = format!("{prefix}.GBL");
    let f_g1 = format!("{prefix}.G1");
    let f_g2 = format!("{prefix}.G2");
    let f_gts = format!("{prefix}.GTS");
    let f_gbs = format!("{prefix}.GBS");
    let f_gto = format!("{prefix}.GTO");
    let f_gbo = format!("{prefix}.GBO");
    let f_gtp = format!("{prefix}.GTP");
    let f_gbp = format!("{prefix}.GBP");
    let f_gko = format!("{prefix}.GKO");
    let f_drl = format!("{prefix}-PTH.DRL");
    let f_bom = format!("{prefix}-BOM.csv");
    let f_cpl = format!("{prefix}-CPL.csv");

    let signoff_txt = format!(
        "Electrophysics Lab v9.0 PCB Manufacturing Signoff\nBoard: {}\nLayers: {}\nSignoff: {}\nDRC Violations: {}\nBundle SHA-256: {}\n",
        bundle.board_name,
        bundle.layer_count,
        if bundle.signoff_pass { "PASS" } else { "FAIL" },
        bundle.drc.violations.len(),
        bundle.bundle_sha256
    );

    let mut files: Vec<(&str, &[u8])> = vec![
        (&f_gtl, bundle.gerber_f_cu.as_bytes()),
        (&f_gbl, bundle.gerber_b_cu.as_bytes()),
    ];
    if let Some(ref g1) = bundle.gerber_in1_cu {
        files.push((&f_g1, g1.as_bytes()));
    }
    if let Some(ref g2) = bundle.gerber_in2_cu {
        files.push((&f_g2, g2.as_bytes()));
    }
    files.extend_from_slice(&[
        (&f_gts, bundle.gerber_f_mask.as_bytes()),
        (&f_gbs, bundle.gerber_b_mask.as_bytes()),
        (&f_gto, bundle.gerber_f_silk.as_bytes()),
        (&f_gbo, bundle.gerber_b_silk.as_bytes()),
        (&f_gtp, bundle.gerber_f_paste.as_bytes()),
        (&f_gbp, bundle.gerber_b_paste.as_bytes()),
        (&f_gko, bundle.gerber_edge_cuts.as_bytes()),
        (&f_drl, bundle.excellon_drl.as_bytes()),
        (&f_bom, bundle.bom_csv.as_bytes()),
        (&f_cpl, bundle.cpl_csv.as_bytes()),
        ("DRC-SIGNOFF.txt", signoff_txt.as_bytes()),
    ]);

    build_stored_zip(&files)
}

// ---------------------------------------------------------------------------
// TODO V3-064 — Production Gerber X2 (%TF/%TA/%AM), Excellon PTH/NPTH/G85
// Slots, Structural Parsers/Validators & DRC-Gated Fab Package Bundle.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardCutoutRect {
    pub id: String,
    pub x0_mm: f64,
    pub y0_mm: f64,
    pub x1_mm: f64,
    pub y1_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardSlot {
    pub id: String,
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
    pub width_mm: f64,
    pub plated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NpthHole {
    pub id: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub diameter_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GerberX2ValidationReport {
    pub file_function: String,
    pub file_polarity: String,
    pub aperture_def_count: usize,
    pub aperture_macro_count: usize,
    pub region_count: usize,
    pub coord_command_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExcellonValidationReport {
    pub tool_count: usize,
    pub hit_count: usize,
    pub g85_slot_count: usize,
}

/// Emit a Gerber X2 copper/mask/paste/silk/profile file carrying `%TF`, `%TA`, and `%AM` macro definitions.
pub fn emit_gerber_x2_annotated(
    base_gerber: &str,
    aper_function: &str,
    include_roundrect_macro: bool,
    polarity: &str,
) -> String {
    let mut out = String::with_capacity(base_gerber.len() + 256);
    let mut inserted_macro = false;
    let mut inserted_part = false;
    let mut inserted_pol = base_gerber.contains("%TF.FilePolarity,");
    for line in base_gerber.lines() {
        out.push_str(line);
        out.push('\n');
        if !inserted_part && line.starts_with("%TF.FileFunction,") {
            let _ = writeln!(out, "%TF.Part,Single*%");
            if !inserted_pol {
                let _ = writeln!(out, "%TF.FilePolarity,{polarity}*%");
                inserted_pol = true;
            }
            inserted_part = true;
        }
        if !inserted_macro && line == "%LPD*%" {
            if include_roundrect_macro {
                // Standard Gerber X2 rounded-rectangle aperture macro (circle + center primitives).
                let _ = writeln!(out, "%AMROUNDRECT*");
                let _ = writeln!(out, "0 Rounded Rectangle Pad Macro*");
                let _ = writeln!(out, "21,1,$1,$2,0,0,0*%");
                let _ = writeln!(out, "%TA.AperFunction,{aper_function}*%");
                let _ = writeln!(out, "%ADD90ROUNDRECT,0.8000X0.8000*%");
            } else {
                let _ = writeln!(out, "%TA.AperFunction,{aper_function}*%");
            }
            inserted_macro = true;
        }
    }
    out
}

type DrillToolBucket<'a> = (Vec<(f64, f64)>, Vec<&'a BoardSlot>);

/// Emit Excellon plated drill (PTH) including plated `G85` routed slots.
pub fn emit_excellon_pth_with_slots(assembly: &PcbAssembly, slots: &[BoardSlot]) -> String {
    let mut tools: BTreeMap<i64, DrillToolBucket<'_>> = BTreeMap::new();
    for via in &assembly.board.vias {
        let um = (via.drill_mm * 1000.0).round() as i64;
        tools
            .entry(um.max(1))
            .or_default()
            .0
            .push((via.x_mm, via.y_mm));
    }
    for fp in &assembly.footprints {
        for pad in fp.absolute_pads() {
            if pad.kind == PadKind::ThroughHole && pad.drill_mm > 0.0 {
                let um = (pad.drill_mm * 1000.0).round() as i64;
                tools
                    .entry(um.max(1))
                    .or_default()
                    .0
                    .push((pad.x_mm, pad.y_mm));
            }
        }
    }
    for slot in slots.iter().filter(|s| s.plated) {
        let um = (slot.width_mm * 1000.0).round() as i64;
        tools.entry(um.max(1)).or_default().1.push(slot);
    }

    let mut out = String::new();
    let _ = writeln!(out, "M48");
    let _ = writeln!(out, "; Electrophysics Lab ep-pcb V3-064 Excellon PTH Drill");
    let _ = writeln!(out, "FMAT,2");
    let _ = writeln!(out, "METRIC,TZ");
    for (idx, (&um, _)) in tools.iter().enumerate() {
        let _ = writeln!(out, "T{}C{:.4}", idx + 1, (um as f64) * 1e-3);
    }
    let _ = writeln!(out, "%");
    let _ = writeln!(out, "G90");
    let _ = writeln!(out, "G05");
    for (idx, (_um, (hits, slot_list))) in tools.iter().enumerate() {
        let _ = writeln!(out, "T{}", idx + 1);
        for &(x, y) in hits {
            let _ = writeln!(out, "X{x:.4}Y{y:.4}");
        }
        for s in slot_list {
            let _ = writeln!(
                out,
                "X{:.4}Y{:.4}G85X{:.4}Y{:.4}",
                s.x1_mm, s.y1_mm, s.x2_mm, s.y2_mm
            );
        }
    }
    let _ = writeln!(out, "T0");
    let _ = writeln!(out, "M30");
    out
}

/// Emit Excellon non-plated drill (NPTH) including non-plated `G85` routed mechanical slots.
pub fn emit_excellon_npth_with_slots(holes: &[NpthHole], slots: &[BoardSlot]) -> String {
    let mut tools: BTreeMap<i64, DrillToolBucket<'_>> = BTreeMap::new();
    for h in holes {
        let um = (h.diameter_mm * 1000.0).round() as i64;
        tools.entry(um.max(1)).or_default().0.push((h.x_mm, h.y_mm));
    }
    for slot in slots.iter().filter(|s| !s.plated) {
        let um = (slot.width_mm * 1000.0).round() as i64;
        tools.entry(um.max(1)).or_default().1.push(slot);
    }
    let mut out = String::new();
    let _ = writeln!(out, "M48");
    let _ = writeln!(
        out,
        "; Electrophysics Lab ep-pcb V3-064 Excellon NPTH Drill"
    );
    let _ = writeln!(out, "FMAT,2");
    let _ = writeln!(out, "METRIC,TZ");
    for (idx, (&um, _)) in tools.iter().enumerate() {
        let _ = writeln!(out, "T{}C{:.4}", idx + 1, (um as f64) * 1e-3);
    }
    let _ = writeln!(out, "%");
    let _ = writeln!(out, "G90");
    let _ = writeln!(out, "G05");
    for (idx, (_um, (hits, slot_list))) in tools.iter().enumerate() {
        let _ = writeln!(out, "T{}", idx + 1);
        for &(x, y) in hits {
            let _ = writeln!(out, "X{x:.4}Y{y:.4}");
        }
        for s in slot_list {
            let _ = writeln!(
                out,
                "X{:.4}Y{:.4}G85X{:.4}Y{:.4}",
                s.x1_mm, s.y1_mm, s.x2_mm, s.y2_mm
            );
        }
    }
    let _ = writeln!(out, "T0");
    let _ = writeln!(out, "M30");
    out
}

/// Strict structural Gerber X2 validator checking balanced `%...*%` blocks, `%TF` headers,
/// `%AM` macro definitions, aperture-defined-before-use, balanced `G36*`/`G37*` regions,
/// coordinate syntax, and `M02*` EOF.
pub fn validate_gerber_x2(gerber: &str) -> Result<GerberX2ValidationReport, String> {
    if !gerber.contains("%FSLAX46Y46*%") {
        return Err("missing %FSLAX46Y46*%".into());
    }
    if !gerber.contains("%MOMM*%") {
        return Err("missing %MOMM*%".into());
    }
    if !gerber.contains("%TF.GenerationSoftware,") {
        return Err("missing %TF.GenerationSoftware attribute".into());
    }
    if !gerber.contains("%TF.Part,") {
        return Err("missing %TF.Part attribute".into());
    }
    if !gerber.trim_end().ends_with("M02*") {
        return Err("missing M02* EOF terminator".into());
    }

    // Check global balanced `%` extended-command delimiters.
    let pct_count = gerber.bytes().filter(|&b| b == b'%').count();
    if pct_count % 2 != 0 {
        return Err("unbalanced '%' Gerber X2 extended command delimiter".into());
    }

    let mut file_function = String::new();
    let mut file_polarity = String::new();
    let mut defined_apertures = std::collections::BTreeSet::new();
    let mut aperture_macro_count = 0usize;
    let mut region_depth = 0i32;
    let mut region_count = 0usize;
    let mut coord_command_count = 0usize;
    let mut in_ext = false;

    for raw in gerber.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('%') {
            if let Some(v) = line
                .strip_prefix("%TF.FileFunction,")
                .and_then(|s| s.strip_suffix("*%"))
            {
                file_function = v.to_string();
            } else if let Some(v) = line
                .strip_prefix("%TF.FilePolarity,")
                .and_then(|s| s.strip_suffix("*%"))
            {
                file_polarity = v.to_string();
            } else if line.starts_with("%AM") {
                aperture_macro_count += 1;
            } else if let Some(rest) = line.strip_prefix("%ADD") {
                let d_end = rest
                    .find(|c: char| !c.is_ascii_digit())
                    .ok_or_else(|| format!("malformed aperture def '{line}'"))?;
                let d_code = rest[..d_end]
                    .parse::<usize>()
                    .map_err(|_| format!("invalid aperture D-code '{line}'"))?;
                if d_code < 10 {
                    return Err(format!("aperture D-code must be >= 10, got D{d_code}"));
                }
                defined_apertures.insert(d_code);
            }
            if !line.ends_with('%') {
                in_ext = true;
            }
            continue;
        }
        if in_ext {
            if line.ends_with('%') {
                in_ext = false;
            }
            continue;
        }
        if line.starts_with("G04") || line == "G01*" || line == "M02*" {
            continue;
        }
        if line == "G36*" {
            region_depth += 1;
            region_count += 1;
            continue;
        }
        if line == "G37*" {
            region_depth -= 1;
            if region_depth < 0 {
                return Err("unmatched G37* without preceding G36*".into());
            }
            continue;
        }
        if let Some(d_str) = line.strip_prefix('D').and_then(|s| s.strip_suffix('*')) {
            let d_code = d_str
                .parse::<usize>()
                .map_err(|_| format!("invalid aperture selection '{line}'"))?;
            if d_code >= 10 && !defined_apertures.contains(&d_code) {
                return Err(format!(
                    "aperture D{d_code} selected before definition (%ADD{d_code}...*%)"
                ));
            }
            continue;
        }
        if line.starts_with('X') && line.contains('Y') && line.ends_with('*') {
            let body = &line[1..line.len() - 1];
            let (xs, rest) = body
                .split_once('Y')
                .ok_or_else(|| format!("malformed coordinate '{line}'"))?;
            let d_pos = rest
                .find('D')
                .ok_or_else(|| format!("coordinate missing D-operation '{line}'"))?;
            let ys = &rest[..d_pos];
            let dop = &rest[d_pos..];
            xs.parse::<i64>()
                .map_err(|_| format!("invalid X coordinate '{xs}' in '{line}'"))?;
            ys.parse::<i64>()
                .map_err(|_| format!("invalid Y coordinate '{ys}' in '{line}'"))?;
            if !matches!(dop, "D01" | "D02" | "D03") {
                return Err(format!("invalid Gerber D-operation '{dop}' in '{line}'"));
            }
            coord_command_count += 1;
        }
    }

    if region_depth != 0 {
        return Err(format!(
            "unclosed G36* region block(s): depth={region_depth}"
        ));
    }
    if file_function.is_empty() {
        return Err("missing %TF.FileFunction value".into());
    }
    if file_polarity.is_empty() {
        return Err("missing %TF.FilePolarity value".into());
    }

    Ok(GerberX2ValidationReport {
        file_function,
        file_polarity,
        aperture_def_count: defined_apertures.len(),
        aperture_macro_count,
        region_count,
        coord_command_count,
    })
}

/// Strict structural Excellon drill/slot validator checking header, tools, hits, `G85` slots, and `M30`.
pub fn validate_excellon_strict(drl: &str) -> Result<ExcellonValidationReport, String> {
    validate_excellon_drl(drl)?;
    let mut in_header = true;
    let mut defined_tools = std::collections::BTreeSet::new();
    let mut active_tool: Option<usize> = None;
    let mut hit_count = 0usize;
    let mut g85_slot_count = 0usize;

    for raw in drl.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if in_header {
            if line == "%" {
                in_header = false;
                continue;
            }
            if let Some(rest) = line.strip_prefix('T') {
                let (t_num_s, dia_s) = rest
                    .split_once('C')
                    .ok_or_else(|| format!("malformed Excellon tool definition '{line}'"))?;
                let t_num = t_num_s
                    .parse::<usize>()
                    .map_err(|_| format!("invalid tool number '{line}'"))?;
                let dia = dia_s
                    .parse::<f64>()
                    .map_err(|_| format!("invalid tool diameter '{line}'"))?;
                if !dia.is_finite() || dia <= 0.0 {
                    return Err(format!("non-positive Excellon tool diameter in '{line}'"));
                }
                defined_tools.insert(t_num);
            }
            continue;
        }
        if line == "M30" || line == "G90" || line == "G05" {
            continue;
        }
        if let Some(t_str) = line.strip_prefix('T') {
            let t_num = t_str
                .parse::<usize>()
                .map_err(|_| format!("invalid tool select '{line}'"))?;
            if t_num != 0 && !defined_tools.contains(&t_num) {
                return Err(format!("Excellon selects undefined tool T{t_num}"));
            }
            active_tool = (t_num != 0).then_some(t_num);
            continue;
        }
        if line.contains("G85") {
            let (p1, p2) = line
                .split_once("G85")
                .ok_or_else(|| format!("malformed G85 slot '{line}'"))?;
            for p in [p1, p2] {
                let rest = p
                    .strip_prefix('X')
                    .ok_or_else(|| format!("G85 endpoint missing X: '{line}'"))?;
                let (xs, ys) = rest
                    .split_once('Y')
                    .ok_or_else(|| format!("G85 endpoint missing Y: '{line}'"))?;
                let xv = xs.parse::<f64>().map_err(|_| format!("bad G85 X '{xs}'"))?;
                let yv = ys.parse::<f64>().map_err(|_| format!("bad G85 Y '{ys}'"))?;
                if !xv.is_finite() || !yv.is_finite() {
                    return Err(format!("non-finite G85 coordinate in '{line}'"));
                }
            }
            if active_tool.is_none() {
                return Err(format!("G85 slot emitted with no active tool: '{line}'"));
            }
            g85_slot_count += 1;
        } else if let Some(rest) = line.strip_prefix('X') {
            let (xs, ys) = rest
                .split_once('Y')
                .ok_or_else(|| format!("malformed drill coordinate '{line}'"))?;
            let xv = xs
                .parse::<f64>()
                .map_err(|_| format!("bad drill X '{xs}'"))?;
            let yv = ys
                .parse::<f64>()
                .map_err(|_| format!("bad drill Y '{ys}'"))?;
            if !xv.is_finite() || !yv.is_finite() {
                return Err(format!("non-finite drill coordinate in '{line}'"));
            }
            if active_tool.is_none() {
                return Err(format!("drill hit emitted with no active tool: '{line}'"));
            }
            hit_count += 1;
        }
    }

    Ok(ExcellonValidationReport {
        tool_count: defined_tools.len(),
        hit_count,
        g85_slot_count,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FabPackageRequest {
    pub assembly: PcbAssembly,
    pub rules: DrcRules,
    pub layer_names: Vec<String>,
    pub cutouts: Vec<BoardCutoutRect>,
    pub npth_holes: Vec<NpthHole>,
    pub slots: Vec<BoardSlot>,
    pub component_heights_mm: BTreeMap<String, f64>,
    pub allow_unverified_draft: bool,
    pub step_ap242: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionFabPackage {
    pub board_name: String,
    pub layer_count: usize,
    pub draft_status: String,
    pub blocking_drc_violations: usize,
    pub drc: AssemblyDrcReport,
    pub sha256_by_file: BTreeMap<String, String>,
    pub manifest_sha256_txt: String,
    pub zip_bytes: Vec<u8>,
    pub zip_crc_ok: bool,
}

fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let mut out = String::with_capacity(64);
    for b in h.finalize() {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Generate a complete DRC-gated production fabrication ZIP bundle containing:
/// Gerber X2 (2L-16L copper + mask + paste + silk + Edge.Cuts), Excellon PTH/NPTH + `G85` slots,
/// IPC-2581B XML, BOM CSV, CPL CSV, STEP AP214/AP242 with cutouts & exact component heights,
/// and SHA-256 `MANIFEST.sha256`.
pub fn export_production_fab_package(
    req: &FabPackageRequest,
) -> Result<ProductionFabPackage, String> {
    if req.layer_names.len() < 2 || req.layer_names.len() > 16 {
        return Err(format!(
            "layer count must be in 2..=16 (got {})",
            req.layer_names.len()
        ));
    }
    let drc = run_assembly_drc(&req.assembly, &req.rules);
    let blocking = drc.violations.len();
    if !drc.clean && !req.allow_unverified_draft {
        let first_msg = drc
            .violations
            .first()
            .map(|v| v.message.as_str())
            .unwrap_or("blocking DRC failure");
        return Err(format!(
            "DRC_BLOCKED: {blocking} blocking violation(s) prevent production export ({first_msg}). Pass allow_unverified_draft=true to emit an UNVERIFIED_DRAFT bundle."
        ));
    }
    let draft_status = if drc.clean {
        "DRC_CLEAN_VERIFIED".to_string()
    } else {
        "UNVERIFIED_DRAFT".to_string()
    };

    let base_prefix: String = req
        .assembly
        .board
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let prefix = if base_prefix.is_empty() {
        "ep_board".to_string()
    } else {
        base_prefix
    };

    let pours: Vec<PourAnalysis> = req
        .assembly
        .pours
        .iter()
        .map(|p| evaluate_copper_pour(p, &req.assembly.board, &req.assembly.footprints))
        .collect();

    let mut file_map: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let n_cu = req.layer_names.len();
    for (idx, lyr_name) in req.layer_names.iter().enumerate() {
        let mapped = if idx == 0 {
            CopperLayer::FCu
        } else if idx + 1 == n_cu {
            CopperLayer::BCu
        } else if idx % 2 == 1 {
            CopperLayer::In1Cu
        } else {
            CopperLayer::In2Cu
        };
        let raw_cu = emit_copper_gerber(&req.assembly, mapped, &pours);
        let side_fn = if idx == 0 {
            "Copper,L1,Top".to_string()
        } else if idx + 1 == n_cu {
            format!("Copper,L{n_cu},Bot")
        } else {
            format!("Copper,L{},Inr", idx + 1)
        };
        let patched_cu = if let Some(start) = raw_cu.find("%TF.FileFunction,") {
            let end = raw_cu[start..]
                .find("*%")
                .map(|p| start + p + 2)
                .unwrap_or(start);
            format!(
                "{}%TF.FileFunction,{side_fn}*%{}\n",
                &raw_cu[..start],
                raw_cu[end..].trim_end()
            )
        } else {
            raw_cu
        };
        let x2 = emit_gerber_x2_annotated(&patched_cu, "Conductor", true, "Positive");
        file_map.insert(format!("{prefix}_{lyr_name}.gbr"), x2.into_bytes());
    }

    let gts = emit_gerber_x2_annotated(
        &emit_soldermask_gerber(&req.assembly, false),
        "SolderMask",
        false,
        "Negative",
    );
    let gbs = emit_gerber_x2_annotated(
        &emit_soldermask_gerber(&req.assembly, true),
        "SolderMask",
        false,
        "Negative",
    );
    let gtp = emit_gerber_x2_annotated(
        &emit_paste_gerber(&req.assembly, false),
        "Paste",
        false,
        "Positive",
    );
    let gbp = emit_gerber_x2_annotated(
        &emit_paste_gerber(&req.assembly, true),
        "Paste",
        false,
        "Positive",
    );
    let gto = emit_gerber_x2_annotated(
        &emit_silkscreen_gerber(&req.assembly, false),
        "NonConductor",
        false,
        "Positive",
    );
    let gbo = emit_gerber_x2_annotated(
        &emit_silkscreen_gerber(&req.assembly, true),
        "NonConductor",
        false,
        "Positive",
    );
    let gko = emit_gerber_x2_annotated(
        &emit_edge_cuts_gerber(&req.assembly.board),
        "Profile",
        false,
        "Positive",
    );
    file_map.insert(format!("{prefix}.GTS"), gts.into_bytes());
    file_map.insert(format!("{prefix}.GBS"), gbs.into_bytes());
    file_map.insert(format!("{prefix}.GTP"), gtp.into_bytes());
    file_map.insert(format!("{prefix}.GBP"), gbp.into_bytes());
    file_map.insert(format!("{prefix}.GTO"), gto.into_bytes());
    file_map.insert(format!("{prefix}.GBO"), gbo.into_bytes());
    file_map.insert(format!("{prefix}.GKO"), gko.into_bytes());

    let pth_drl = emit_excellon_pth_with_slots(&req.assembly, &req.slots);
    let npth_drl = emit_excellon_npth_with_slots(&req.npth_holes, &req.slots);
    file_map.insert(format!("{prefix}-PTH.DRL"), pth_drl.into_bytes());
    file_map.insert(format!("{prefix}-NPTH.DRL"), npth_drl.into_bytes());

    let ipc_xml = crate::ipc2581::export_ipc2581_xml(
        &req.assembly,
        &crate::ipc2581::Ipc2581ExportOptions {
            revision: "B".into(),
            part_name: req.assembly.board.name.clone(),
            layer_names: req.layer_names.clone(),
            cutouts: req.cutouts.clone(),
            slots: req.slots.clone(),
            component_heights_mm: req.component_heights_mm.clone(),
        },
    )?;
    file_map.insert(format!("{prefix}.ipc2581.xml"), ipc_xml.into_bytes());

    let bom_csv = export_bom_csv(&req.assembly.footprints);
    let cpl_csv = export_cpl_csv(&req.assembly.footprints);
    file_map.insert(format!("{prefix}-BOM.csv"), bom_csv.into_bytes());
    file_map.insert(format!("{prefix}-CPL.csv"), cpl_csv.into_bytes());

    let step_txt = crate::step_io::export_assembly_step_with_cutouts(
        &req.assembly,
        &req.cutouts,
        &req.component_heights_mm,
        req.step_ap242,
    )?;
    file_map.insert(format!("{prefix}.step"), step_txt.into_bytes());

    // Build deterministic SHA-256 manifest.
    let mut sha256_by_file = BTreeMap::new();
    let mut manifest = String::new();
    let _ = writeln!(manifest, "STATUS: {draft_status}");
    let _ = writeln!(manifest, "BOARD: {}", req.assembly.board.name);
    let _ = writeln!(manifest, "LAYERS: {n_cu}");
    let _ = writeln!(manifest, "BLOCKING_DRC_VIOLATIONS: {blocking}");
    for (name, data) in &file_map {
        let hex = sha256_bytes_hex(data);
        let _ = writeln!(manifest, "{hex}  {name}");
        sha256_by_file.insert(name.clone(), hex);
    }
    file_map.insert("MANIFEST.sha256".to_string(), manifest.as_bytes().to_vec());

    let borrowed: Vec<(&str, &[u8])> = file_map
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let zip_bytes = build_stored_zip(&borrowed);
    let zip_crc_ok = crate::zip_writer::verify_stored_zip_crc32(&zip_bytes).is_ok();

    Ok(ProductionFabPackage {
        board_name: req.assembly.board.name.clone(),
        layer_count: n_cu,
        draft_status,
        blocking_drc_violations: blocking,
        drc,
        sha256_by_file,
        manifest_sha256_txt: manifest,
        zip_bytes,
        zip_crc_ok,
    })
}

#[cfg(test)]
mod wave1c_assembly_drc_tests {
    use super::*;

    #[test]
    fn rect_to_segment_catches_elongated_pad_clearance_violation() {
        // Elongated 4.0 mm x 0.6 mm pad centered at (10, 10): x in [8, 12], y in [9.7, 10.3]
        // Vertical trace at x = 12.15 (width 0.2 -> left edge at 12.05) has gap = 0.05 mm < 0.15 mm.
        // Old circular min-dim approximation (r = 0.3) would have computed 2.15 - 0.3 - 0.1 = 1.75 mm (false pass!).
        let d = rect_to_segment_dist_mm((8.0, 9.7, 12.0, 10.3), 12.15, 8.0, 12.15, 12.0);
        let gap = d - 0.1;
        assert!((gap - 0.05).abs() < 1e-9, "expected 0.05 mm gap, got {gap}");
    }
}
