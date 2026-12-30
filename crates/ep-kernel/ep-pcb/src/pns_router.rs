//! TODO V2-4.1 — Walkaround / Push-and-Shove (PnS) PCB Router, Teardrop & Via-Stitching
//! Generators, and Coupled Differential-Pair Intra-Pair Phase Tuning.

use crate::drc::{run_drc, segment_to_segment_distance, DrcRules};
use crate::stackup::{CopperLayer, PcbBoard, PcbStackup, TraceSegment, Via};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PnsMode {
    Walkaround,
    PushAndShove,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PnsRouterConfig {
    pub mode: PnsMode,
    pub trace_width_mm: f64,
    pub clearance_mm: f64,
    pub edge_clearance_mm: f64,
    pub max_shove_mm: f64,
    pub chamfer_ratio: f64,
}

impl Default for PnsRouterConfig {
    fn default() -> Self {
        Self {
            mode: PnsMode::PushAndShove,
            trace_width_mm: 0.20,
            clearance_mm: 0.18,
            edge_clearance_mm: 0.35,
            max_shove_mm: 4.0,
            chamfer_ratio: 0.35,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PnsRouteRequest {
    pub net: String,
    pub layer: CopperLayer,
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
    pub max_voltage_v: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PnsRouteReport {
    pub net: String,
    pub mode_used: PnsMode,
    pub segments_added: usize,
    pub shoved_segments: usize,
    pub walkaround_detours: usize,
    pub total_length_mm: f64,
    pub drc_violations_after: usize,
    pub clean: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeardropShape {
    pub net: String,
    pub layer: CopperLayer,
    pub via_id: String,
    pub trace_id: String,
    pub apex_x_mm: f64,
    pub apex_y_mm: f64,
    pub fillet_length_mm: f64,
    pub base_width_mm: f64,
    pub neck_width_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViaStitchReport {
    pub net: String,
    pub vias_requested: usize,
    pub vias_placed: usize,
    pub vias_skipped_clearance: usize,
    pub pitch_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffPairPhaseRequest {
    pub net_p: String,
    pub net_n: String,
    pub layer: CopperLayer,
    pub start_p: (f64, f64),
    pub end_p: (f64, f64),
    pub start_n: (f64, f64),
    pub end_n: (f64, f64),
    pub trace_width_mm: f64,
    pub pair_gap_mm: f64,
    pub max_skew_mm: f64,
    pub meander_amplitude_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffPairPhaseReport {
    pub net_p: String,
    pub net_n: String,
    pub length_p_before_mm: f64,
    pub length_n_before_mm: f64,
    pub skew_before_mm: f64,
    pub length_p_after_mm: f64,
    pub length_n_after_mm: f64,
    pub skew_after_mm: f64,
    pub skew_after_ps: f64,
    pub tuned_leg: String,
    pub meander_bumps: usize,
    pub drc_violations_after: usize,
    pub phase_matched: bool,
}

fn point_to_segment_dist(px: f64, py: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-12 {
        return ((px - x1).powi(2) + (py - y1).powi(2)).sqrt();
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len2).clamp(0.0, 1.0);
    let cx = x1 + t * dx;
    let cy = y1 + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn seg_is_clear_on_board(
    board: &PcbBoard,
    seg: &TraceSegment,
    clearance_mm: f64,
    edge_clearance_mm: f64,
    ignore_seg_ids: &[String],
) -> bool {
    let half_w = 0.5 * seg.width_mm;
    let margin = edge_clearance_mm + half_w;
    if seg.x1_mm < margin
        || seg.x2_mm < margin
        || seg.y1_mm < margin
        || seg.y2_mm < margin
        || seg.x1_mm > board.width_mm - margin
        || seg.x2_mm > board.width_mm - margin
        || seg.y1_mm > board.height_mm - margin
        || seg.y2_mm > board.height_mm - margin
    {
        return false;
    }

    for other in &board.segments {
        if other.net == seg.net || other.layer != seg.layer {
            continue;
        }
        if ignore_seg_ids.iter().any(|id| id == &other.id) {
            continue;
        }
        let dist = segment_to_segment_distance(
            (seg.x1_mm, seg.y1_mm),
            (seg.x2_mm, seg.y2_mm),
            (other.x1_mm, other.y1_mm),
            (other.x2_mm, other.y2_mm),
        );
        let req = 0.5 * (seg.width_mm + other.width_mm) + clearance_mm;
        if dist < req - 1e-6 {
            return false;
        }
    }

    for via in &board.vias {
        if via.net == seg.net {
            continue;
        }
        let dist = point_to_segment_dist(
            via.x_mm, via.y_mm, seg.x1_mm, seg.y1_mm, seg.x2_mm, seg.y2_mm,
        );
        let req = 0.5 * (seg.width_mm + via.pad_diameter_mm) + clearance_mm;
        if dist < req - 1e-6 {
            return false;
        }
    }
    true
}

fn polyline_to_segments(
    pts: &[(f64, f64)],
    req: &PnsRouteRequest,
    width_mm: f64,
    id_prefix: &str,
) -> Vec<TraceSegment> {
    let mut out = Vec::new();
    for (idx, win) in pts.windows(2).enumerate() {
        let (x1, y1) = win[0];
        let (x2, y2) = win[1];
        if ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt() < 1e-5 {
            continue;
        }
        out.push(TraceSegment {
            id: format!("{id_prefix}_{idx}"),
            net: req.net.clone(),
            layer: req.layer,
            x1_mm: x1,
            y1_mm: y1,
            x2_mm: x2,
            y2_mm: y2,
            width_mm,
            is_power_net: false,
            max_voltage_v: req.max_voltage_v,
        });
    }
    out
}

/// Route a trace with obstacle walkaround around blocking vias or foreign-net traces.
pub fn route_walkaround(
    board: &mut PcbBoard,
    req: &PnsRouteRequest,
    cfg: &PnsRouterConfig,
    drc_rules: &DrcRules,
) -> Result<PnsRouteReport, String> {
    let id_prefix = format!("pns_wa_{}_{}", req.net, board.segments.len());
    let direct = TraceSegment {
        id: format!("{id_prefix}_0"),
        net: req.net.clone(),
        layer: req.layer,
        x1_mm: req.x1_mm,
        y1_mm: req.y1_mm,
        x2_mm: req.x2_mm,
        y2_mm: req.y2_mm,
        width_mm: cfg.trace_width_mm,
        is_power_net: false,
        max_voltage_v: req.max_voltage_v,
    };

    if seg_is_clear_on_board(board, &direct, cfg.clearance_mm, cfg.edge_clearance_mm, &[]) {
        let len = direct.length_mm();
        board.segments.push(direct);
        let viols = run_drc(board, drc_rules).len();
        return Ok(PnsRouteReport {
            net: req.net.clone(),
            mode_used: PnsMode::Walkaround,
            segments_added: 1,
            shoved_segments: 0,
            walkaround_detours: 0,
            total_length_mm: len,
            drc_violations_after: viols,
            clean: viols == 0,
        });
    }

    let dx = req.x2_mm - req.x1_mm;
    let dy = req.y2_mm - req.y1_mm;
    let total_d = (dx * dx + dy * dy).sqrt().max(1e-6);
    let ux = dx / total_d;
    let uy = dy / total_d;
    let nx = -uy;
    let ny = ux;

    // Candidate detour offsets along +/- normal direction
    let mut best: Option<(f64, Vec<TraceSegment>)> = None;
    for step in 1..=24 {
        let offset = (step as f64) * 0.35;
        for sign in [1.0_f64, -1.0_f64] {
            let off = sign * offset;
            let lead = (total_d * cfg.chamfer_ratio).clamp(0.4, total_d * 0.42);
            let p0 = (req.x1_mm, req.y1_mm);
            let p1 = (
                req.x1_mm + ux * lead + nx * off,
                req.y1_mm + uy * lead + ny * off,
            );
            let p2 = (
                req.x2_mm - ux * lead + nx * off,
                req.y2_mm - uy * lead + ny * off,
            );
            let p3 = (req.x2_mm, req.y2_mm);
            let segs = polyline_to_segments(&[p0, p1, p2, p3], req, cfg.trace_width_mm, &id_prefix);
            if segs.iter().all(|s| {
                seg_is_clear_on_board(board, s, cfg.clearance_mm, cfg.edge_clearance_mm, &[])
            }) {
                let len: f64 = segs.iter().map(TraceSegment::length_mm).sum();
                if best.as_ref().is_none_or(|(bl, _)| len < *bl) {
                    best = Some((len, segs));
                }
            }
        }
        if best.is_some() {
            break;
        }
    }

    let Some((len, segs)) = best else {
        return Err(format!(
            "walkaround router could not find a clearance-clean path for net '{}'",
            req.net
        ));
    };
    let count = segs.len();
    board.segments.extend(segs);
    let viols = run_drc(board, drc_rules).len();
    Ok(PnsRouteReport {
        net: req.net.clone(),
        mode_used: PnsMode::Walkaround,
        segments_added: count,
        shoved_segments: 0,
        walkaround_detours: 1,
        total_length_mm: len,
        drc_violations_after: viols,
        clean: viols == 0,
    })
}

/// Route a trace with clearance-preserving push-and-shove negotiation against movable
/// foreign-net traces, automatically falling back to walkaround when obstacles are fixed.
pub fn route_push_and_shove(
    board: &mut PcbBoard,
    req: &PnsRouteRequest,
    cfg: &PnsRouterConfig,
    drc_rules: &DrcRules,
) -> Result<PnsRouteReport, String> {
    if cfg.mode == PnsMode::Walkaround {
        return route_walkaround(board, req, cfg, drc_rules);
    }

    let id_prefix = format!("pns_ps_{}_{}", req.net, board.segments.len());
    let direct = TraceSegment {
        id: format!("{id_prefix}_0"),
        net: req.net.clone(),
        layer: req.layer,
        x1_mm: req.x1_mm,
        y1_mm: req.y1_mm,
        x2_mm: req.x2_mm,
        y2_mm: req.y2_mm,
        width_mm: cfg.trace_width_mm,
        is_power_net: false,
        max_voltage_v: req.max_voltage_v,
    };

    if seg_is_clear_on_board(board, &direct, cfg.clearance_mm, cfg.edge_clearance_mm, &[]) {
        let len = direct.length_mm();
        board.segments.push(direct);
        let viols = run_drc(board, drc_rules).len();
        return Ok(PnsRouteReport {
            net: req.net.clone(),
            mode_used: PnsMode::PushAndShove,
            segments_added: 1,
            shoved_segments: 0,
            walkaround_detours: 0,
            total_length_mm: len,
            drc_violations_after: viols,
            clean: viols == 0,
        });
    }

    // Check if any fixed foreign via blocks the direct path; if so, walkaround is mandatory
    for via in &board.vias {
        if via.net == req.net {
            continue;
        }
        let d = point_to_segment_dist(
            via.x_mm,
            via.y_mm,
            direct.x1_mm,
            direct.y1_mm,
            direct.x2_mm,
            direct.y2_mm,
        );
        let req_c = 0.5 * (direct.width_mm + via.pad_diameter_mm) + cfg.clearance_mm;
        if d < req_c - 1e-6 {
            return route_walkaround(board, req, cfg, drc_rules);
        }
    }

    // Collect colliding victim segments on the same layer
    let mut victim_indices: Vec<usize> = Vec::new();
    for (idx, seg) in board.segments.iter().enumerate() {
        if seg.net == req.net || seg.layer != req.layer {
            continue;
        }
        let d = segment_to_segment_distance(
            (direct.x1_mm, direct.y1_mm),
            (direct.x2_mm, direct.y2_mm),
            (seg.x1_mm, seg.y1_mm),
            (seg.x2_mm, seg.y2_mm),
        );
        let req_c = 0.5 * (direct.width_mm + seg.width_mm) + cfg.clearance_mm;
        if d < req_c - 1e-6 {
            victim_indices.push(idx);
        }
    }

    if victim_indices.is_empty() {
        return route_walkaround(board, req, cfg, drc_rules);
    }

    // Attempt to shove each victim perpendicular to the aggressor
    let dx = direct.x2_mm - direct.x1_mm;
    let dy = direct.y2_mm - direct.y1_mm;
    let len = (dx * dx + dy * dy).sqrt().max(1e-6);
    let nx = -dy / len;
    let ny = dx / len;

    let mut trial_board = board.clone();
    let mut shoved_count = 0usize;
    let mut all_shoved = true;

    for &vidx in &victim_indices {
        let orig = trial_board.segments[vidx].clone();
        let req_c = 0.5 * (direct.width_mm + orig.width_mm) + cfg.clearance_mm + 0.05;
        let mid_x = 0.5 * (orig.x1_mm + orig.x2_mm);
        let mid_y = 0.5 * (orig.y1_mm + orig.y2_mm);
        let side = ((mid_x - direct.x1_mm) * nx + (mid_y - direct.y1_mm) * ny).signum();
        let preferred_sign = if side == 0.0 { 1.0 } else { side };

        let mut moved = None;
        'search: for step in 1..=20 {
            let delta = (step as f64) * (req_c * 0.45);
            if delta > cfg.max_shove_mm {
                break;
            }
            for sgn in [preferred_sign, -preferred_sign] {
                let mut cand = orig.clone();
                cand.x1_mm += nx * sgn * delta;
                cand.y1_mm += ny * sgn * delta;
                cand.x2_mm += nx * sgn * delta;
                cand.y2_mm += ny * sgn * delta;
                let dist_to_agg = segment_to_segment_distance(
                    (direct.x1_mm, direct.y1_mm),
                    (direct.x2_mm, direct.y2_mm),
                    (cand.x1_mm, cand.y1_mm),
                    (cand.x2_mm, cand.y2_mm),
                );
                if dist_to_agg >= req_c
                    && seg_is_clear_on_board(
                        &trial_board,
                        &cand,
                        cfg.clearance_mm,
                        cfg.edge_clearance_mm,
                        std::slice::from_ref(&orig.id),
                    )
                {
                    moved = Some(cand);
                    break 'search;
                }
            }
        }
        if let Some(new_seg) = moved {
            trial_board.segments[vidx] = new_seg;
            shoved_count += 1;
        } else {
            all_shoved = false;
            break;
        }
    }

    if all_shoved
        && seg_is_clear_on_board(
            &trial_board,
            &direct,
            cfg.clearance_mm,
            cfg.edge_clearance_mm,
            &[],
        )
    {
        let add_len = direct.length_mm();
        trial_board.segments.push(direct);
        let viols = run_drc(&trial_board, drc_rules).len();
        *board = trial_board;
        return Ok(PnsRouteReport {
            net: req.net.clone(),
            mode_used: PnsMode::PushAndShove,
            segments_added: 1,
            shoved_segments: shoved_count,
            walkaround_detours: 0,
            total_length_mm: add_len,
            drc_violations_after: viols,
            clean: viols == 0,
        });
    }

    // Fallback to walkaround when shove would violate keepout/clearances
    route_walkaround(board, req, cfg, drc_rules)
}

/// Generate tapered copper teardrop fillets at every trace-to-via junction.
pub fn generate_teardrops(board: &PcbBoard, fillet_ratio: f64) -> Vec<TeardropShape> {
    let ratio = fillet_ratio.clamp(0.4, 2.0);
    let mut out = Vec::new();
    for via in &board.vias {
        for seg in &board.segments {
            if seg.net != via.net {
                continue;
            }
            let d1 = ((seg.x1_mm - via.x_mm).powi(2) + (seg.y1_mm - via.y_mm).powi(2)).sqrt();
            let d2 = ((seg.x2_mm - via.x_mm).powi(2) + (seg.y2_mm - via.y_mm).powi(2)).sqrt();
            let (connected, far_x, far_y) = if d1 <= 0.05 {
                (true, seg.x2_mm, seg.y2_mm)
            } else if d2 <= 0.05 {
                (true, seg.x1_mm, seg.y1_mm)
            } else {
                (false, 0.0, 0.0)
            };
            if !connected {
                continue;
            }
            let seg_len = seg.length_mm().max(1e-6);
            let ux = (far_x - via.x_mm) / seg_len;
            let uy = (far_y - via.y_mm) / seg_len;
            let fillet_len = (via.pad_diameter_mm * ratio).min(seg_len * 0.5);
            out.push(TeardropShape {
                net: via.net.clone(),
                layer: seg.layer,
                via_id: via.id.clone(),
                trace_id: seg.id.clone(),
                apex_x_mm: via.x_mm + ux * fillet_len,
                apex_y_mm: via.y_mm + uy * fillet_len,
                fillet_length_mm: fillet_len,
                base_width_mm: via.pad_diameter_mm * 0.85,
                neck_width_mm: seg.width_mm,
            });
        }
    }
    out
}

/// Generate a clearance-verified ground via-stitching fence along a corridor `(x1, y1)..(x2, y2)`.
#[allow(clippy::too_many_arguments)]
pub fn generate_via_stitching_fence(
    board: &mut PcbBoard,
    net: &str,
    x1_mm: f64,
    y1_mm: f64,
    x2_mm: f64,
    y2_mm: f64,
    offset_mm: f64,
    pitch_mm: f64,
    via_drill_mm: f64,
    via_pad_mm: f64,
    clearance_mm: f64,
    edge_clearance_mm: f64,
) -> Result<ViaStitchReport, String> {
    if pitch_mm <= 0.1 || via_pad_mm <= via_drill_mm {
        return Err("invalid via stitching pitch or pad/drill geometry".into());
    }
    let dx = x2_mm - x1_mm;
    let dy = y2_mm - y1_mm;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        return Err("via stitching corridor length must be > 0".into());
    }
    let ux = dx / len;
    let uy = dy / len;
    let nx = -uy;
    let ny = ux;

    let steps = (len / pitch_mm).floor() as usize + 1;
    let mut requested = 0usize;
    let mut placed = 0usize;
    let mut skipped = 0usize;
    let margin = edge_clearance_mm + 0.5 * via_pad_mm;

    for i in 0..steps {
        let s = (i as f64) * pitch_mm;
        for side in [1.0_f64, -1.0_f64] {
            requested += 1;
            let vx = x1_mm + ux * s + nx * side * offset_mm;
            let vy = y1_mm + uy * s + ny * side * offset_mm;
            if vx < margin
                || vy < margin
                || vx > board.width_mm - margin
                || vy > board.height_mm - margin
            {
                skipped += 1;
                continue;
            }
            let mut ok = true;
            for seg in &board.segments {
                if seg.net == net {
                    continue;
                }
                let d = point_to_segment_dist(vx, vy, seg.x1_mm, seg.y1_mm, seg.x2_mm, seg.y2_mm);
                if d < 0.5 * (seg.width_mm + via_pad_mm) + clearance_mm - 1e-6 {
                    ok = false;
                    break;
                }
            }
            if ok {
                for ov in &board.vias {
                    let d = ((vx - ov.x_mm).powi(2) + (vy - ov.y_mm).powi(2)).sqrt();
                    if d < 0.5 * (ov.pad_diameter_mm + via_pad_mm) + clearance_mm - 1e-6 {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                board.vias.push(Via {
                    id: format!("stitch_{net}_{}", board.vias.len()),
                    net: net.into(),
                    x_mm: vx,
                    y_mm: vy,
                    drill_mm: via_drill_mm,
                    pad_diameter_mm: via_pad_mm,
                });
                placed += 1;
            } else {
                skipped += 1;
            }
        }
    }

    Ok(ViaStitchReport {
        net: net.into(),
        vias_requested: requested,
        vias_placed: placed,
        vias_skipped_clearance: skipped,
        pitch_mm,
    })
}

/// Route a coupled differential pair and inject a serpentine phase-tuning meander into the
/// shorter leg so intra-pair skew is within `req.max_skew_mm`.
pub fn route_and_tune_diff_pair(
    board: &mut PcbBoard,
    req: &DiffPairPhaseRequest,
    drc_rules: &DrcRules,
) -> Result<DiffPairPhaseReport, String> {
    if req.trace_width_mm <= 0.0 || req.pair_gap_mm <= 0.0 || req.max_skew_mm <= 0.0 {
        return Err("diff pair trace_width_mm, pair_gap_mm, and max_skew_mm must be > 0".into());
    }

    let len_p0 =
        ((req.end_p.0 - req.start_p.0).powi(2) + (req.end_p.1 - req.start_p.1).powi(2)).sqrt();
    let len_n0 =
        ((req.end_n.0 - req.start_n.0).powi(2) + (req.end_n.1 - req.start_n.1).powi(2)).sqrt();
    let skew_before = (len_p0 - len_n0).abs();

    let push_straight = |board: &mut PcbBoard, net: &str, a: (f64, f64), b: (f64, f64)| {
        board.segments.push(TraceSegment {
            id: format!("dp_{net}_{}", board.segments.len()),
            net: net.into(),
            layer: req.layer,
            x1_mm: a.0,
            y1_mm: a.1,
            x2_mm: b.0,
            y2_mm: b.1,
            width_mm: req.trace_width_mm,
            is_power_net: false,
            max_voltage_v: 3.3,
        });
    };

    let mut meander_bumps = 0usize;
    let tuned_leg: String;
    let (len_p_after, len_n_after) = if skew_before <= req.max_skew_mm {
        push_straight(board, &req.net_p, req.start_p, req.end_p);
        push_straight(board, &req.net_n, req.start_n, req.end_n);
        tuned_leg = "none".into();
        (len_p0, len_n0)
    } else {
        // Tune the shorter leg with outward rectangular serpentine bumps (each bump adds 2 * amp)
        let tune_n = len_n0 < len_p0;
        let (
            short_net,
            long_net,
            s_start,
            s_end,
            l_start,
            l_end,
            long_len,
            short_len,
            outward_sign,
        ) = if tune_n {
            (
                &req.net_n,
                &req.net_p,
                req.start_n,
                req.end_n,
                req.start_p,
                req.end_p,
                len_p0,
                len_n0,
                -1.0_f64,
            )
        } else {
            (
                &req.net_p,
                &req.net_n,
                req.start_p,
                req.end_p,
                req.start_n,
                req.end_n,
                len_n0,
                len_p0,
                1.0_f64,
            )
        };
        tuned_leg = short_net.clone();
        push_straight(board, long_net, l_start, l_end);

        let dx = s_end.0 - s_start.0;
        let dy = s_end.1 - s_start.1;
        let d = short_len.max(1e-6);
        let ux = dx / d;
        let uy = dy / d;
        // Normal pointing away from the partner leg
        let mut nx = -uy * outward_sign;
        let mut ny = ux * outward_sign;
        let mid_s = (0.5 * (s_start.0 + s_end.0), 0.5 * (s_start.1 + s_end.1));
        let mid_l = (0.5 * (l_start.0 + l_end.0), 0.5 * (l_start.1 + l_end.1));
        if (mid_l.0 - mid_s.0) * nx + (mid_l.1 - mid_s.1) * ny > 0.0 {
            nx = -nx;
            ny = -ny;
        }

        let need_extra = long_len - short_len;
        let max_amp = req.meander_amplitude_mm.max(0.30);
        let n_bumps = ((need_extra / (2.0 * max_amp)).ceil() as usize).max(1);
        let amp = need_extra / (2.0 * (n_bumps as f64));
        meander_bumps = n_bumps;

        let span_start = d * 0.20;
        let span_len = d * 0.60;
        let pitch = span_len / (n_bumps as f64);
        let bump_w = (pitch * 0.45).max(req.trace_width_mm * 2.0 + drc_rules.min_clearance_mm);

        let mut pts = vec![s_start];
        for b in 0..n_bumps {
            let s0 = span_start + (b as f64) * pitch;
            let s1 = (s0 + bump_w).min(span_start + span_len);
            let p_a = (s_start.0 + ux * s0, s_start.1 + uy * s0);
            let p_b = (p_a.0 + nx * amp, p_a.1 + ny * amp);
            let p_c = (
                s_start.0 + ux * s1 + nx * amp,
                s_start.1 + uy * s1 + ny * amp,
            );
            let p_d = (s_start.0 + ux * s1, s_start.1 + uy * s1);
            pts.push(p_a);
            pts.push(p_b);
            pts.push(p_c);
            pts.push(p_d);
        }
        pts.push(s_end);

        let mut tuned_len = 0.0;
        for win in pts.windows(2) {
            let seg = TraceSegment {
                id: format!("dp_tune_{short_net}_{}", board.segments.len()),
                net: short_net.clone(),
                layer: req.layer,
                x1_mm: win[0].0,
                y1_mm: win[0].1,
                x2_mm: win[1].0,
                y2_mm: win[1].1,
                width_mm: req.trace_width_mm,
                is_power_net: false,
                max_voltage_v: 3.3,
            };
            tuned_len += seg.length_mm();
            board.segments.push(seg);
        }

        if tune_n {
            (long_len, tuned_len)
        } else {
            (tuned_len, long_len)
        }
    };

    let skew_after_mm = (len_p_after - len_n_after).abs();
    // Microstrip effective permittivity approximation -> propagation delay ps/mm
    let er_eff = 0.5 * (board.stackup.er + 1.0) + 0.5 * (board.stackup.er - 1.0) * 0.8;
    let v_mm_per_ps = 0.299_792_458 / er_eff.sqrt();
    let skew_after_ps = skew_after_mm / v_mm_per_ps;
    let viols = run_drc(board, drc_rules).len();

    Ok(DiffPairPhaseReport {
        net_p: req.net_p.clone(),
        net_n: req.net_n.clone(),
        length_p_before_mm: len_p0,
        length_n_before_mm: len_n0,
        skew_before_mm: skew_before,
        length_p_after_mm: len_p_after,
        length_n_after_mm: len_n_after,
        skew_after_mm,
        skew_after_ps,
        tuned_leg,
        meander_bumps,
        drc_violations_after: viols,
        phase_matched: skew_after_mm <= req.max_skew_mm && viols == 0,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "presetKind", rename_all = "snake_case")]
pub enum PnsPresetReport {
    PushAndShove {
        route: PnsRouteReport,
        teardrops_generated: usize,
        stitch: ViaStitchReport,
    },
    Walkaround {
        route: PnsRouteReport,
    },
    DiffPairPhase {
        phase: DiffPairPhaseReport,
        stitch: ViaStitchReport,
    },
}

/// Run built-in V2-4.1 PnS router & diff-pair phase-tuning benchmark presets.
pub fn run_pns_router_preset(preset: &str) -> Result<PnsPresetReport, String> {
    let rules = DrcRules::default();
    match preset {
        "push_and_shove_demo" => {
            let mut board = PcbBoard {
                name: "pns_shove_board".into(),
                width_mm: 40.0,
                height_mm: 30.0,
                stackup: PcbStackup::fr4_4layer_1oz(),
                segments: vec![TraceSegment {
                    id: "vic_0".into(),
                    net: "SPI_CLK".into(),
                    layer: CopperLayer::FCu,
                    x1_mm: 6.0,
                    y1_mm: 15.0,
                    x2_mm: 30.0,
                    y2_mm: 15.0,
                    width_mm: 0.20,
                    is_power_net: false,
                    max_voltage_v: 3.3,
                }],
                vias: vec![Via {
                    id: "v_agg_start".into(),
                    net: "SPI_MOSI".into(),
                    x_mm: 6.0,
                    y_mm: 14.9,
                    drill_mm: 0.30,
                    pad_diameter_mm: 0.60,
                }],
            };
            let req = PnsRouteRequest {
                net: "SPI_MOSI".into(),
                layer: CopperLayer::FCu,
                x1_mm: 6.0,
                y1_mm: 14.9,
                x2_mm: 30.0,
                y2_mm: 14.9,
                max_voltage_v: 3.3,
            };
            let route =
                route_push_and_shove(&mut board, &req, &PnsRouterConfig::default(), &rules)?;
            let teardrops = generate_teardrops(&board, 1.0);
            let stitch = generate_via_stitching_fence(
                &mut board, "GND", 8.0, 14.9, 28.0, 14.9, 2.5, 4.0, 0.30, 0.60, 0.18, 0.35,
            )?;
            Ok(PnsPresetReport::PushAndShove {
                route,
                teardrops_generated: teardrops.len(),
                stitch,
            })
        }
        "walkaround_via_demo" => {
            let mut board = PcbBoard {
                name: "pns_wa_board".into(),
                width_mm: 40.0,
                height_mm: 30.0,
                stackup: PcbStackup::fr4_4layer_1oz(),
                segments: vec![],
                vias: vec![Via {
                    id: "fixed_gnd_via".into(),
                    net: "GND".into(),
                    x_mm: 18.0,
                    y_mm: 15.0,
                    drill_mm: 0.30,
                    pad_diameter_mm: 0.70,
                }],
            };
            let req = PnsRouteRequest {
                net: "UART_TX".into(),
                layer: CopperLayer::FCu,
                x1_mm: 6.0,
                y1_mm: 15.0,
                x2_mm: 30.0,
                y2_mm: 15.0,
                max_voltage_v: 3.3,
            };
            let route =
                route_push_and_shove(&mut board, &req, &PnsRouterConfig::default(), &rules)?;
            Ok(PnsPresetReport::Walkaround { route })
        }
        "diff_pair_phase_tune" => {
            let mut board = PcbBoard {
                name: "dp_phase_board".into(),
                width_mm: 50.0,
                height_mm: 30.0,
                stackup: PcbStackup::fr4_4layer_1oz(),
                segments: vec![],
                vias: vec![],
            };
            let req = DiffPairPhaseRequest {
                net_p: "USB_DP".into(),
                net_n: "USB_DM".into(),
                layer: CopperLayer::FCu,
                start_p: (5.0, 15.20),
                end_p: (42.0, 15.20),
                start_n: (7.5, 14.80),
                end_n: (42.0, 14.80),
                trace_width_mm: 0.20,
                pair_gap_mm: 0.20,
                max_skew_mm: 0.05,
                meander_amplitude_mm: 0.90,
            };
            let phase = route_and_tune_diff_pair(&mut board, &req, &rules)?;
            let stitch = generate_via_stitching_fence(
                &mut board, "GND", 8.0, 15.0, 40.0, 15.0, 3.0, 5.0, 0.30, 0.60, 0.18, 0.35,
            )?;
            Ok(PnsPresetReport::DiffPairPhase { phase, stitch })
        }
        other => Err(format!("unsupported pnsRoute preset '{other}'")),
    }
}

// ============================================================================
// V3-059: Exact i64 nm R-Tree Spatial Index, Multi-Neighbor Push-and-Shove,
//         Coupled Diff-Pair Bend Skew Compensation, Meander Length Matching,
//         <= lambda/10 Via-Stitching Fences & 4-Layer MCU+DDR/SPI Signoff.
// ============================================================================

/// Database unit conversion factor: 1 mm = 1,000,000 nm (`i64` exact DBU).
pub const NM_PER_MM: f64 = 1_000_000.0;

/// Convert millimeters to exact `i64` nanometers, failing closed on non-finite or huge values.
pub fn mm_to_nm(v_mm: f64) -> Result<i64, String> {
    if !v_mm.is_finite() {
        return Err(format!("non-finite PCB coordinate/dimension: {v_mm}"));
    }
    let scaled = (v_mm * NM_PER_MM).round();
    if scaled.abs() > 1.0e15 {
        return Err(format!(
            "PCB coordinate {v_mm} mm exceeds safe i64 nm range"
        ));
    }
    Ok(scaled as i64)
}

/// Convert exact `i64` nanometers back to millimeters.
#[inline]
pub fn nm_to_mm(v_nm: i64) -> f64 {
    (v_nm as f64) / NM_PER_MM
}

/// Axis-aligned bounding box in exact `i64` nanometer DBU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BBoxNm {
    pub min_x: i64,
    pub min_y: i64,
    pub max_x: i64,
    pub max_y: i64,
}

impl BBoxNm {
    pub fn from_points(x1: i64, y1: i64, x2: i64, y2: i64) -> Self {
        Self {
            min_x: x1.min(x2),
            min_y: y1.min(y2),
            max_x: x1.max(x2),
            max_y: y1.max(y2),
        }
    }

    pub fn expand(self, margin_nm: i64) -> Self {
        let m = margin_nm.max(0);
        Self {
            min_x: self.min_x.saturating_sub(m),
            min_y: self.min_y.saturating_sub(m),
            max_x: self.max_x.saturating_add(m),
            max_y: self.max_y.saturating_add(m),
        }
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }

    #[inline]
    pub fn intersects(self, other: Self) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    #[inline]
    pub fn contains_box(self, inner: Self) -> bool {
        self.min_x <= inner.min_x
            && self.max_x >= inner.max_x
            && self.min_y <= inner.min_y
            && self.max_y >= inner.max_y
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialItemKind {
    Segment,
    Via,
    Pad,
    Arc,
    Keepout,
    PourIsland,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum SpatialGeomNm {
    Segment {
        x1_nm: i64,
        y1_nm: i64,
        x2_nm: i64,
        y2_nm: i64,
        width_nm: i64,
    },
    Circle {
        cx_nm: i64,
        cy_nm: i64,
        radius_nm: i64,
    },
    Rect {
        bbox_nm: BBoxNm,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpatialItemNm {
    pub id: String,
    pub net: String,
    pub layer: Option<CopperLayer>,
    pub locked: bool,
    pub kind: SpatialItemKind,
    pub bbox_nm: BBoxNm,
    pub geom: SpatialGeomNm,
}

#[derive(Debug, Clone)]
enum RTreeNodeNm {
    Leaf {
        bbox: BBoxNm,
        indices: Vec<usize>,
    },
    Internal {
        bbox: BBoxNm,
        children: Vec<RTreeNodeNm>,
    },
}

impl RTreeNodeNm {
    fn bbox(&self) -> BBoxNm {
        match self {
            RTreeNodeNm::Leaf { bbox, .. } | RTreeNodeNm::Internal { bbox, .. } => *bbox,
        }
    }
}

/// Deterministic Sort-Tile-Recursive (STR) `i64` nanometer R-tree indexing pads, tracks, vias,
/// arcs, keepouts, and copper pours with zero floating-point clearance drift.
#[derive(Debug, Clone, Default)]
pub struct SpatialIndexNm {
    items: Vec<SpatialItemNm>,
    root: Option<RTreeNodeNm>,
}

const RTREE_NODE_CAP: usize = 12;

fn build_str_node(items: &[SpatialItemNm], mut idxs: Vec<usize>) -> RTreeNodeNm {
    if idxs.len() <= RTREE_NODE_CAP {
        let mut bbox = items[idxs[0]].bbox_nm;
        for &i in &idxs[1..] {
            bbox = bbox.union(items[i].bbox_nm);
        }
        return RTreeNodeNm::Leaf {
            bbox,
            indices: idxs,
        };
    }

    let n = idxs.len();
    let num_leaves = n.div_ceil(RTREE_NODE_CAP);
    let slice_count = (num_leaves as f64).sqrt().ceil() as usize;
    let slice_size = (n.div_ceil(slice_count.max(1))).max(RTREE_NODE_CAP);

    idxs.sort_by_key(|&i| {
        let b = items[i].bbox_nm;
        (
            b.min_x.saturating_add(b.max_x),
            b.min_y.saturating_add(b.max_y),
            i,
        )
    });

    let mut children = Vec::with_capacity(slice_count);
    for chunk in idxs.chunks(slice_size) {
        let mut sub = chunk.to_vec();
        sub.sort_by_key(|&i| {
            let b = items[i].bbox_nm;
            (
                b.min_y.saturating_add(b.max_y),
                b.min_x.saturating_add(b.max_x),
                i,
            )
        });
        for leaf_chunk in sub.chunks(RTREE_NODE_CAP) {
            let mut lbox = items[leaf_chunk[0]].bbox_nm;
            for &i in &leaf_chunk[1..] {
                lbox = lbox.union(items[i].bbox_nm);
            }
            children.push(RTreeNodeNm::Leaf {
                bbox: lbox,
                indices: leaf_chunk.to_vec(),
            });
        }
    }

    let mut level = children;
    while level.len() > RTREE_NODE_CAP {
        level.sort_by_key(|c| {
            let b = c.bbox();
            (
                b.min_x.saturating_add(b.max_x),
                b.min_y.saturating_add(b.max_y),
            )
        });
        let mut next = Vec::with_capacity(level.len().div_ceil(RTREE_NODE_CAP));
        let mut iter = level.into_iter();
        loop {
            let group: Vec<RTreeNodeNm> = iter.by_ref().take(RTREE_NODE_CAP).collect();
            if group.is_empty() {
                break;
            }
            let mut gbox = group[0].bbox();
            for c in &group[1..] {
                gbox = gbox.union(c.bbox());
            }
            next.push(RTreeNodeNm::Internal {
                bbox: gbox,
                children: group,
            });
        }
        level = next;
    }

    let mut rbox = level[0].bbox();
    for c in &level[1..] {
        rbox = rbox.union(c.bbox());
    }
    RTreeNodeNm::Internal {
        bbox: rbox,
        children: level,
    }
}

impl SpatialIndexNm {
    pub fn build(items: Vec<SpatialItemNm>) -> Self {
        let root = if items.is_empty() {
            None
        } else {
            let idxs: Vec<usize> = (0..items.len()).collect();
            Some(build_str_node(&items, idxs))
        };
        Self { items, root }
    }

    pub fn from_board(
        board: &PcbBoard,
        locked_segment_ids: &std::collections::BTreeSet<String>,
        keepouts: &[KeepoutZoneNm],
        pour_slabs: &[(String, CopperLayer, crate::polygon_pour::PourSlabBBoxNm)],
    ) -> Result<Self, String> {
        let mut items = Vec::with_capacity(
            board.segments.len() + board.vias.len() + keepouts.len() + pour_slabs.len(),
        );
        for seg in &board.segments {
            let x1 = mm_to_nm(seg.x1_mm)?;
            let y1 = mm_to_nm(seg.y1_mm)?;
            let x2 = mm_to_nm(seg.x2_mm)?;
            let y2 = mm_to_nm(seg.y2_mm)?;
            let w = mm_to_nm(seg.width_mm)?;
            if w <= 0 {
                return Err(format!(
                    "segment '{}' has non-positive width {} mm",
                    seg.id, seg.width_mm
                ));
            }
            let hw = w / 2 + (w & 1);
            items.push(SpatialItemNm {
                id: seg.id.clone(),
                net: seg.net.clone(),
                layer: Some(seg.layer),
                locked: locked_segment_ids.contains(&seg.id),
                kind: SpatialItemKind::Segment,
                bbox_nm: BBoxNm::from_points(x1, y1, x2, y2).expand(hw),
                geom: SpatialGeomNm::Segment {
                    x1_nm: x1,
                    y1_nm: y1,
                    x2_nm: x2,
                    y2_nm: y2,
                    width_nm: w,
                },
            });
        }
        for via in &board.vias {
            let cx = mm_to_nm(via.x_mm)?;
            let cy = mm_to_nm(via.y_mm)?;
            let pd = mm_to_nm(via.pad_diameter_mm)?;
            if pd <= 0 {
                return Err(format!(
                    "via '{}' has non-positive pad diameter {} mm",
                    via.id, via.pad_diameter_mm
                ));
            }
            let r = pd / 2 + (pd & 1);
            items.push(SpatialItemNm {
                id: via.id.clone(),
                net: via.net.clone(),
                layer: None,
                locked: true,
                kind: SpatialItemKind::Via,
                bbox_nm: BBoxNm::from_points(cx, cy, cx, cy).expand(r),
                geom: SpatialGeomNm::Circle {
                    cx_nm: cx,
                    cy_nm: cy,
                    radius_nm: r,
                },
            });
        }
        for ko in keepouts {
            items.push(SpatialItemNm {
                id: ko.id.clone(),
                net: "__KEEPOUT__".into(),
                layer: ko.layer,
                locked: true,
                kind: SpatialItemKind::Keepout,
                bbox_nm: ko.bbox_nm,
                geom: SpatialGeomNm::Rect {
                    bbox_nm: ko.bbox_nm,
                },
            });
        }
        for (pid, layer, b) in pour_slabs {
            let bbox_nm = BBoxNm {
                min_x: b.min_x,
                min_y: b.min_y,
                max_x: b.max_x,
                max_y: b.max_y,
            };
            items.push(SpatialItemNm {
                id: pid.clone(),
                net: "__POUR__".into(),
                layer: Some(*layer),
                locked: false,
                kind: SpatialItemKind::PourIsland,
                bbox_nm,
                geom: SpatialGeomNm::Rect { bbox_nm },
            });
        }
        Ok(Self::build(items))
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn items(&self) -> &[SpatialItemNm] {
        &self.items
    }

    /// Deterministic query returning all items whose bounding box intersects `query_box`.
    pub fn query_bbox(&self, query_box: BBoxNm) -> Vec<&SpatialItemNm> {
        let mut out = Vec::new();
        if let Some(ref root) = self.root {
            let mut stack = vec![root];
            while let Some(node) = stack.pop() {
                if !node.bbox().intersects(query_box) {
                    continue;
                }
                match node {
                    RTreeNodeNm::Leaf { indices, .. } => {
                        for &i in indices {
                            if self.items[i].bbox_nm.intersects(query_box) {
                                out.push(&self.items[i]);
                            }
                        }
                    }
                    RTreeNodeNm::Internal { children, .. } => {
                        for c in children {
                            if c.bbox().intersects(query_box) {
                                stack.push(c);
                            }
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
}

/// Exact overflow-free 256-bit product comparison: compares `a * b` vs `c * d` for `u128`.
fn mul_u128_wide(a: u128, b: u128) -> (u128, u128) {
    let a_lo = a & u64::MAX as u128;
    let a_hi = a >> 64;
    let b_lo = b & u64::MAX as u128;
    let b_hi = b >> 64;

    let p0 = a_lo * b_lo;
    let p1 = a_lo * b_hi;
    let p2 = a_hi * b_lo;
    let p3 = a_hi * b_hi;

    let mid = (p0 >> 64) + (p1 & u64::MAX as u128) + (p2 & u64::MAX as u128);
    let lo = (p0 & u64::MAX as u128) | ((mid & u64::MAX as u128) << 64);
    let hi = p3 + (p1 >> 64) + (p2 >> 64) + (mid >> 64);
    (hi, lo)
}

#[inline]
fn orient_i128(ax: i64, ay: i64, bx: i64, by: i64, cx: i64, cy: i64) -> i128 {
    let abx = (bx as i128) - (ax as i128);
    let aby = (by as i128) - (ay as i128);
    let acx = (cx as i128) - (ax as i128);
    let acy = (cy as i128) - (ay as i128);
    abx * acy - aby * acx
}

#[inline]
fn on_segment_i64(ax: i64, ay: i64, bx: i64, by: i64, px: i64, py: i64) -> bool {
    px >= ax.min(bx) && px <= ax.max(bx) && py >= ay.min(by) && py <= ay.max(by)
}

/// Exact integer segment-segment intersection test in `1 nm` DBU (zero rounding error).
pub fn segments_intersect_nm(
    a1: (i64, i64),
    a2: (i64, i64),
    b1: (i64, i64),
    b2: (i64, i64),
) -> bool {
    let o1 = orient_i128(a1.0, a1.1, a2.0, a2.1, b1.0, b1.1);
    let o2 = orient_i128(a1.0, a1.1, a2.0, a2.1, b2.0, b2.1);
    let o3 = orient_i128(b1.0, b1.1, b2.0, b2.1, a1.0, a1.1);
    let o4 = orient_i128(b1.0, b1.1, b2.0, b2.1, a2.0, a2.1);

    if ((o1 > 0 && o2 < 0) || (o1 < 0 && o2 > 0)) && ((o3 > 0 && o4 < 0) || (o3 < 0 && o4 > 0)) {
        return true;
    }
    if o1 == 0 && on_segment_i64(a1.0, a1.1, a2.0, a2.1, b1.0, b1.1) {
        return true;
    }
    if o2 == 0 && on_segment_i64(a1.0, a1.1, a2.0, a2.1, b2.0, b2.1) {
        return true;
    }
    if o3 == 0 && on_segment_i64(b1.0, b1.1, b2.0, b2.1, a1.0, a1.1) {
        return true;
    }
    if o4 == 0 && on_segment_i64(b1.0, b1.1, b2.0, b2.1, a2.0, a2.1) {
        return true;
    }
    false
}

/// Exact integer check: is Euclidean distance from point `p` to segment `(a, b)` strictly `< req_nm`?
pub fn point_to_segment_closer_than_nm(
    p: (i64, i64),
    a: (i64, i64),
    b: (i64, i64),
    req_nm: i64,
) -> bool {
    if req_nm <= 0 {
        return false;
    }
    let dx = (b.0 as i128) - (a.0 as i128);
    let dy = (b.1 as i128) - (a.1 as i128);
    let len_sq = (dx * dx + dy * dy) as u128;
    let req_u = req_nm as u128;
    let req_sq = req_u * req_u;

    if len_sq == 0 {
        let ex = (p.0 as i128) - (a.0 as i128);
        let ey = (p.1 as i128) - (a.1 as i128);
        return ((ex * ex + ey * ey) as u128) < req_sq;
    }

    let pax = (p.0 as i128) - (a.0 as i128);
    let pay = (p.1 as i128) - (a.1 as i128);
    let dot = pax * dx + pay * dy;
    if dot <= 0 {
        return ((pax * pax + pay * pay) as u128) < req_sq;
    }
    if (dot as u128) >= len_sq {
        let pbx = (p.0 as i128) - (b.0 as i128);
        let pby = (p.1 as i128) - (b.1 as i128);
        return ((pbx * pbx + pby * pby) as u128) < req_sq;
    }

    // Perpendicular distance: |pax * dy - pay * dx|^2 < req_sq * len_sq (exact 256-bit comparison).
    let cross = (pax * dy - pay * dx).unsigned_abs();
    mul_u128_wide(cross, cross) < mul_u128_wide(req_sq, len_sq)
}

/// Exact integer check: is segment-to-segment center distance strictly `< req_nm`?
pub fn segment_to_segment_closer_than_nm(
    a1: (i64, i64),
    a2: (i64, i64),
    b1: (i64, i64),
    b2: (i64, i64),
    req_nm: i64,
) -> bool {
    if req_nm <= 0 {
        return false;
    }
    if segments_intersect_nm(a1, a2, b1, b2) {
        return true;
    }
    point_to_segment_closer_than_nm(a1, b1, b2, req_nm)
        || point_to_segment_closer_than_nm(a2, b1, b2, req_nm)
        || point_to_segment_closer_than_nm(b1, a1, a2, req_nm)
        || point_to_segment_closer_than_nm(b2, a1, a2, req_nm)
}

/// Exact integer check: does segment `(a1, a2)` come closer than `req_nm` to axis-aligned rect `r`?
pub fn segment_to_rect_closer_than_nm(
    a1: (i64, i64),
    a2: (i64, i64),
    r: BBoxNm,
    req_nm: i64,
) -> bool {
    let expanded = r.expand(req_nm.saturating_sub(1));
    let seg_box = BBoxNm::from_points(a1.0, a1.1, a2.0, a2.1);
    if !seg_box.intersects(expanded) {
        return false;
    }
    if r.contains_box(BBoxNm::from_points(a1.0, a1.1, a1.0, a1.1))
        || r.contains_box(BBoxNm::from_points(a2.0, a2.1, a2.0, a2.1))
    {
        return true;
    }
    let edges = [
        ((r.min_x, r.min_y), (r.max_x, r.min_y)),
        ((r.max_x, r.min_y), (r.max_x, r.max_y)),
        ((r.max_x, r.max_y), (r.min_x, r.max_y)),
        ((r.min_x, r.max_y), (r.min_x, r.min_y)),
    ];
    edges
        .iter()
        .any(|&(e1, e2)| segment_to_segment_closer_than_nm(a1, a2, e1, e2, req_nm))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepoutZoneNm {
    pub id: String,
    pub layer: Option<CopperLayer>,
    pub bbox_nm: BBoxNm,
}

/// Explicit fail-closed failure region returned when PnS, meander tuning, or autorouting
/// cannot satisfy clearance/corridor constraints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PnsFailureRegion {
    pub bbox_nm: BBoxNm,
    pub blocking_net: String,
    pub reason: String,
}

impl std::fmt::Display for PnsFailureRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} (blocking_net='{}', region_nm=[{},{}..{},{}])",
            self.reason,
            self.blocking_net,
            self.bbox_nm.min_x,
            self.bbox_nm.min_y,
            self.bbox_nm.max_x,
            self.bbox_nm.max_y
        )
    }
}

/// Audit exact `i64` nm inter-net clearances across all segments and vias on `board` via R-tree.
pub fn audit_board_clearances_nm(
    board: &PcbBoard,
    min_clearance_mm: f64,
    edge_clearance_mm: f64,
) -> Result<Vec<PnsFailureRegion>, String> {
    let bw = mm_to_nm(board.width_mm)?;
    let bh = mm_to_nm(board.height_mm)?;
    let clr_nm = mm_to_nm(min_clearance_mm)?;
    let edge_nm = mm_to_nm(edge_clearance_mm)?;
    if bw <= 0 || bh <= 0 || clr_nm < 0 || edge_nm < 0 {
        return Err("invalid board/clearance dimensions for exact nm audit".into());
    }
    let idx = SpatialIndexNm::from_board(board, &std::collections::BTreeSet::new(), &[], &[])?;
    let mut violations = Vec::new();
    for item in idx.items() {
        match item.geom {
            SpatialGeomNm::Segment {
                x1_nm,
                y1_nm,
                x2_nm,
                y2_nm,
                width_nm,
            } => {
                let half_w = width_nm / 2 + (width_nm & 1);
                let margin = edge_nm + half_w;
                if x1_nm < margin
                    || x2_nm < margin
                    || y1_nm < margin
                    || y2_nm < margin
                    || x1_nm > bw - margin
                    || x2_nm > bw - margin
                    || y1_nm > bh - margin
                    || y2_nm > bh - margin
                {
                    violations.push(PnsFailureRegion {
                        bbox_nm: item.bbox_nm,
                        blocking_net: item.net.clone(),
                        reason: format!("segment '{}' violates board edge clearance", item.id),
                    });
                }
                let qbox = item.bbox_nm.expand(clr_nm + 1);
                for other in idx.query_bbox(qbox) {
                    if other.net == item.net || other.id <= item.id {
                        continue;
                    }
                    if let (Some(la), Some(lb)) = (item.layer, other.layer) {
                        if la != lb {
                            continue;
                        }
                    }
                    match other.geom {
                        SpatialGeomNm::Segment {
                            x1_nm: ox1,
                            y1_nm: oy1,
                            x2_nm: ox2,
                            y2_nm: oy2,
                            width_nm: ow,
                        } => {
                            let req = (width_nm + ow) / 2 + ((width_nm + ow) & 1) + clr_nm;
                            if segment_to_segment_closer_than_nm(
                                (x1_nm, y1_nm),
                                (x2_nm, y2_nm),
                                (ox1, oy1),
                                (ox2, oy2),
                                req,
                            ) {
                                violations.push(PnsFailureRegion {
                                    bbox_nm: item.bbox_nm.union(other.bbox_nm),
                                    blocking_net: other.net.clone(),
                                    reason: format!(
                                        "exact nm clearance violation: '{}' vs '{}'",
                                        item.id, other.id
                                    ),
                                });
                            }
                        }
                        SpatialGeomNm::Circle {
                            cx_nm,
                            cy_nm,
                            radius_nm,
                        } => {
                            let req = half_w + radius_nm + clr_nm;
                            if point_to_segment_closer_than_nm(
                                (cx_nm, cy_nm),
                                (x1_nm, y1_nm),
                                (x2_nm, y2_nm),
                                req,
                            ) {
                                violations.push(PnsFailureRegion {
                                    bbox_nm: item.bbox_nm.union(other.bbox_nm),
                                    blocking_net: other.net.clone(),
                                    reason: format!(
                                        "exact nm segment-via violation: '{}' vs '{}'",
                                        item.id, other.id
                                    ),
                                });
                            }
                        }
                        SpatialGeomNm::Rect { .. } => {}
                    }
                }
            }
            SpatialGeomNm::Circle {
                cx_nm,
                cy_nm,
                radius_nm,
            } => {
                let qbox = item.bbox_nm.expand(clr_nm + 1);
                for other in idx.query_bbox(qbox) {
                    if other.net == item.net {
                        continue;
                    }
                    match other.geom {
                        SpatialGeomNm::Circle {
                            cx_nm: ox,
                            cy_nm: oy,
                            radius_nm: or,
                        } if other.id > item.id => {
                            let req = (radius_nm + or + clr_nm) as u128;
                            let dx = (cx_nm as i128) - (ox as i128);
                            let dy = (cy_nm as i128) - (oy as i128);
                            if ((dx * dx + dy * dy) as u128) < req * req {
                                violations.push(PnsFailureRegion {
                                    bbox_nm: item.bbox_nm.union(other.bbox_nm),
                                    blocking_net: other.net.clone(),
                                    reason: format!(
                                        "exact nm via-via violation: '{}' vs '{}'",
                                        item.id, other.id
                                    ),
                                });
                            }
                        }
                        SpatialGeomNm::Segment {
                            x1_nm,
                            y1_nm,
                            x2_nm,
                            y2_nm,
                            width_nm,
                        } => {
                            let half_w = width_nm / 2 + (width_nm & 1);
                            let req = radius_nm + half_w + clr_nm;
                            if point_to_segment_closer_than_nm(
                                (cx_nm, cy_nm),
                                (x1_nm, y1_nm),
                                (x2_nm, y2_nm),
                                req,
                            ) {
                                violations.push(PnsFailureRegion {
                                    bbox_nm: item.bbox_nm.union(other.bbox_nm),
                                    blocking_net: other.net.clone(),
                                    reason: format!(
                                        "exact nm via-segment violation: '{}' vs '{}'",
                                        item.id, other.id
                                    ),
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            SpatialGeomNm::Rect { .. } => {}
        }
    }
    Ok(violations)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PnsExtendedRequest {
    pub route: PnsRouteRequest,
    #[serde(default)]
    pub locked_segment_ids: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub keepouts: Vec<KeepoutZoneNm>,
}

/// Interactive multi-neighbor displacement-spring Push-and-Shove + locked-segment walkaround
/// backed by `SpatialIndexNm`. Atomically rolls back and returns `Err(PnsFailureRegion)` if
/// clearance, keepout, locked wall, or board boundary constraints cannot be satisfied.
pub fn route_push_and_shove_cascade(
    board: &mut PcbBoard,
    req: &PnsExtendedRequest,
    cfg: &PnsRouterConfig,
    drc_rules: &DrcRules,
) -> Result<PnsRouteReport, PnsFailureRegion> {
    let bw = mm_to_nm(board.width_mm).map_err(|reason| PnsFailureRegion {
        bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
        blocking_net: req.route.net.clone(),
        reason,
    })?;
    let bh = mm_to_nm(board.height_mm).map_err(|reason| PnsFailureRegion {
        bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
        blocking_net: req.route.net.clone(),
        reason,
    })?;
    let clr_nm = mm_to_nm(cfg.clearance_mm).map_err(|reason| PnsFailureRegion {
        bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
        blocking_net: req.route.net.clone(),
        reason,
    })?;
    let edge_nm = mm_to_nm(cfg.edge_clearance_mm).map_err(|reason| PnsFailureRegion {
        bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
        blocking_net: req.route.net.clone(),
        reason,
    })?;
    let width_nm = mm_to_nm(cfg.trace_width_mm).map_err(|reason| PnsFailureRegion {
        bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
        blocking_net: req.route.net.clone(),
        reason,
    })?;
    let max_shove_nm = mm_to_nm(cfg.max_shove_mm).map_err(|reason| PnsFailureRegion {
        bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
        blocking_net: req.route.net.clone(),
        reason,
    })?;
    let (x1_nm, y1_nm, x2_nm, y2_nm) = (
        mm_to_nm(req.route.x1_mm).map_err(|reason| PnsFailureRegion {
            bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
            blocking_net: req.route.net.clone(),
            reason,
        })?,
        mm_to_nm(req.route.y1_mm).map_err(|reason| PnsFailureRegion {
            bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
            blocking_net: req.route.net.clone(),
            reason,
        })?,
        mm_to_nm(req.route.x2_mm).map_err(|reason| PnsFailureRegion {
            bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
            blocking_net: req.route.net.clone(),
            reason,
        })?,
        mm_to_nm(req.route.y2_mm).map_err(|reason| PnsFailureRegion {
            bbox_nm: BBoxNm::from_points(0, 0, 0, 0),
            blocking_net: req.route.net.clone(),
            reason,
        })?,
    );
    if bw <= 0 || bh <= 0 || width_nm <= 0 || clr_nm < 0 || edge_nm < 0 || max_shove_nm < 0 {
        return Err(PnsFailureRegion {
            bbox_nm: BBoxNm::from_points(x1_nm, y1_nm, x2_nm, y2_nm),
            blocking_net: req.route.net.clone(),
            reason: "invalid board, trace width, clearance, or max_shove parameters".into(),
        });
    }

    let direct_box = BBoxNm::from_points(x1_nm, y1_nm, x2_nm, y2_nm).expand(width_nm / 2 + 1);
    let idx = SpatialIndexNm::from_board(board, &req.locked_segment_ids, &req.keepouts, &[])
        .map_err(|reason| PnsFailureRegion {
            bbox_nm: direct_box,
            blocking_net: req.route.net.clone(),
            reason,
        })?;

    let is_seg_clear_against = |tb: &PcbBoard,
                                cand: &TraceSegment,
                                ignore_id: Option<&str>|
     -> Result<bool, String> {
        let sx1 = mm_to_nm(cand.x1_mm)?;
        let sy1 = mm_to_nm(cand.y1_mm)?;
        let sx2 = mm_to_nm(cand.x2_mm)?;
        let sy2 = mm_to_nm(cand.y2_mm)?;
        let sw = mm_to_nm(cand.width_mm)?;
        let shw = sw / 2 + (sw & 1);
        let m = edge_nm + shw;
        if sx1 < m
            || sx2 < m
            || sy1 < m
            || sy2 < m
            || sx1 > bw - m
            || sx2 > bw - m
            || sy1 > bh - m
            || sy2 > bh - m
        {
            return Ok(false);
        }
        for ko in &req.keepouts {
            if ko.layer.is_some() && ko.layer != Some(cand.layer) {
                continue;
            }
            if segment_to_rect_closer_than_nm((sx1, sy1), (sx2, sy2), ko.bbox_nm, shw + clr_nm) {
                return Ok(false);
            }
        }
        for other in &tb.segments {
            if other.net == cand.net || other.layer != cand.layer {
                continue;
            }
            if ignore_id.is_some_and(|ig| ig == other.id) {
                continue;
            }
            let ox1 = mm_to_nm(other.x1_mm)?;
            let oy1 = mm_to_nm(other.y1_mm)?;
            let ox2 = mm_to_nm(other.x2_mm)?;
            let oy2 = mm_to_nm(other.y2_mm)?;
            let ow = mm_to_nm(other.width_mm)?;
            let req_c = (sw + ow) / 2 + ((sw + ow) & 1) + clr_nm;
            if segment_to_segment_closer_than_nm(
                (sx1, sy1),
                (sx2, sy2),
                (ox1, oy1),
                (ox2, oy2),
                req_c,
            ) {
                return Ok(false);
            }
        }
        for via in &tb.vias {
            if via.net == cand.net {
                continue;
            }
            let vx = mm_to_nm(via.x_mm)?;
            let vy = mm_to_nm(via.y_mm)?;
            let pd = mm_to_nm(via.pad_diameter_mm)?;
            let vr = pd / 2 + (pd & 1);
            if point_to_segment_closer_than_nm((vx, vy), (sx1, sy1), (sx2, sy2), shw + vr + clr_nm)
            {
                return Ok(false);
            }
        }
        Ok(true)
    };

    let id_prefix = format!("pns_cas_{}_{}", req.route.net, board.segments.len());
    let direct = TraceSegment {
        id: format!("{id_prefix}_0"),
        net: req.route.net.clone(),
        layer: req.route.layer,
        x1_mm: req.route.x1_mm,
        y1_mm: req.route.y1_mm,
        x2_mm: req.route.x2_mm,
        y2_mm: req.route.y2_mm,
        width_mm: cfg.trace_width_mm,
        is_power_net: false,
        max_voltage_v: req.route.max_voltage_v,
    };

    if is_seg_clear_against(board, &direct, None).unwrap_or(false) {
        let len = direct.length_mm();
        board.segments.push(direct);
        let viols = run_drc(board, drc_rules).len();
        return Ok(PnsRouteReport {
            net: req.route.net.clone(),
            mode_used: cfg.mode,
            segments_added: 1,
            shoved_segments: 0,
            walkaround_detours: 0,
            total_length_mm: len,
            drc_violations_after: viols,
            clean: viols == 0,
        });
    }

    // Determine primary blocker from exact R-tree query for diagnostics / locked check.
    let qhits = idx.query_bbox(direct_box.expand(clr_nm + width_nm + 1));
    let mut locked_blocker: Option<(BBoxNm, String)> = None;
    for h in &qhits {
        if h.net == req.route.net {
            continue;
        }
        if let Some(la) = h.layer {
            if la != req.route.layer {
                continue;
            }
        }
        let hits_direct = match h.geom {
            SpatialGeomNm::Segment {
                x1_nm: ox1,
                y1_nm: oy1,
                x2_nm: ox2,
                y2_nm: oy2,
                width_nm: ow,
            } => {
                let req_c = (width_nm + ow) / 2 + ((width_nm + ow) & 1) + clr_nm;
                segment_to_segment_closer_than_nm(
                    (x1_nm, y1_nm),
                    (x2_nm, y2_nm),
                    (ox1, oy1),
                    (ox2, oy2),
                    req_c,
                )
            }
            SpatialGeomNm::Circle {
                cx_nm,
                cy_nm,
                radius_nm,
            } => {
                let req_c = width_nm / 2 + (width_nm & 1) + radius_nm + clr_nm;
                point_to_segment_closer_than_nm(
                    (cx_nm, cy_nm),
                    (x1_nm, y1_nm),
                    (x2_nm, y2_nm),
                    req_c,
                )
            }
            SpatialGeomNm::Rect { bbox_nm } => segment_to_rect_closer_than_nm(
                (x1_nm, y1_nm),
                (x2_nm, y2_nm),
                bbox_nm,
                width_nm / 2 + (width_nm & 1) + clr_nm,
            ),
        };
        if hits_direct && (h.locked || h.kind != SpatialItemKind::Segment) {
            locked_blocker = Some((h.bbox_nm, h.net.clone()));
            break;
        }
    }

    // Attempt multi-neighbor displacement-spring push-and-shove when allowed and no locked blocker hits direct path.
    if cfg.mode == PnsMode::PushAndShove && locked_blocker.is_none() {
        let dx = req.route.x2_mm - req.route.x1_mm;
        let dy = req.route.y2_mm - req.route.y1_mm;
        let len = dx.hypot(dy).max(1e-6);
        let nx = -dy / len;
        let ny = dx / len;

        for shove_sign in [1.0_f64, -1.0_f64] {
            let mut trial = board.clone();
            let mut shoved_set = std::collections::BTreeSet::new();
            let mut settled: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
            let mut cum_disp_nm: std::collections::BTreeMap<usize, i64> =
                std::collections::BTreeMap::new();
            let seg_proj = |s: &TraceSegment| -> f64 {
                shove_sign * (0.5 * (s.x1_mm + s.x2_mm) * nx + 0.5 * (s.y1_mm + s.y2_mm) * ny)
            };
            // Pending segment indices (None = original aggressor `direct`).
            let mut pending: Vec<Option<usize>> = vec![None];
            let mut ok = true;
            let mut guard = 0usize;

            while !pending.is_empty() {
                guard += 1;
                if guard > 256 {
                    ok = false;
                    break;
                }
                // Always pop the earliest segment along the monotonic shove direction `shove_sign * n`.
                let mut best_pos = 0usize;
                let mut best_proj = f64::INFINITY;
                for (pi, entry) in pending.iter().enumerate() {
                    let s = entry.map_or(&direct, |si| &trial.segments[si]);
                    let pr = seg_proj(s);
                    if pr < best_proj {
                        best_proj = pr;
                        best_pos = pi;
                    }
                }
                let entry = pending.swap_remove(best_pos);
                let agg = if let Some(si) = entry {
                    if !settled.insert(si) {
                        continue;
                    }
                    trial.segments[si].clone()
                } else {
                    direct.clone()
                };
                let ax1 = mm_to_nm(agg.x1_mm).unwrap_or(0);
                let ay1 = mm_to_nm(agg.y1_mm).unwrap_or(0);
                let ax2 = mm_to_nm(agg.x2_mm).unwrap_or(0);
                let ay2 = mm_to_nm(agg.y2_mm).unwrap_or(0);
                let aw = mm_to_nm(agg.width_mm).unwrap_or(width_nm);
                let ahw = aw / 2 + (aw & 1);

                // Check keepouts / foreign vias against moved/new segment
                for ko in &req.keepouts {
                    if ko.layer.is_some() && ko.layer != Some(agg.layer) {
                        continue;
                    }
                    if segment_to_rect_closer_than_nm(
                        (ax1, ay1),
                        (ax2, ay2),
                        ko.bbox_nm,
                        ahw + clr_nm,
                    ) {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    break;
                }
                for via in &trial.vias {
                    if via.net == agg.net {
                        continue;
                    }
                    let vx = mm_to_nm(via.x_mm).unwrap_or(0);
                    let vy = mm_to_nm(via.y_mm).unwrap_or(0);
                    let pd = mm_to_nm(via.pad_diameter_mm).unwrap_or(0);
                    let vr = pd / 2 + (pd & 1);
                    if point_to_segment_closer_than_nm(
                        (vx, vy),
                        (ax1, ay1),
                        (ax2, ay2),
                        ahw + vr + clr_nm,
                    ) {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    break;
                }

                // Collect unsettled foreign segments on the same layer colliding with `agg`
                let mut colliding = Vec::new();
                for (si, other) in trial.segments.iter().enumerate() {
                    if other.net == agg.net || other.layer != agg.layer || settled.contains(&si) {
                        continue;
                    }
                    let ox1 = mm_to_nm(other.x1_mm).unwrap_or(0);
                    let oy1 = mm_to_nm(other.y1_mm).unwrap_or(0);
                    let ox2 = mm_to_nm(other.x2_mm).unwrap_or(0);
                    let oy2 = mm_to_nm(other.y2_mm).unwrap_or(0);
                    let ow = mm_to_nm(other.width_mm).unwrap_or(0);
                    let req_c = (aw + ow) / 2 + ((aw + ow) & 1) + clr_nm;
                    if segment_to_segment_closer_than_nm(
                        (ax1, ay1),
                        (ax2, ay2),
                        (ox1, oy1),
                        (ox2, oy2),
                        req_c,
                    ) {
                        colliding.push((si, req_c));
                    }
                }

                for (si, req_c) in colliding {
                    if req.locked_segment_ids.contains(&trial.segments[si].id) {
                        ok = false;
                        break;
                    }
                    let orig = trial.segments[si].clone();
                    let min_step_mm = 0.05_f64;
                    let mut pushed = None;
                    let base_disp = *cum_disp_nm.get(&si).unwrap_or(&0);

                    for k in 1..=120 {
                        let d_mm = (k as f64) * min_step_mm;
                        let d_nm = mm_to_nm(d_mm).unwrap_or(i64::MAX);
                        if base_disp.saturating_add(d_nm) > max_shove_nm {
                            break;
                        }
                        let nx1 = orig.x1_mm + nx * shove_sign * d_mm;
                        let ny1 = orig.y1_mm + ny * shove_sign * d_mm;
                        let nx2 = orig.x2_mm + nx * shove_sign * d_mm;
                        let ny2 = orig.y2_mm + ny * shove_sign * d_mm;
                        let (tx1, ty1, tx2, ty2) = (
                            mm_to_nm(nx1).unwrap_or(0),
                            mm_to_nm(ny1).unwrap_or(0),
                            mm_to_nm(nx2).unwrap_or(0),
                            mm_to_nm(ny2).unwrap_or(0),
                        );
                        let ow = mm_to_nm(orig.width_mm).unwrap_or(0);
                        let ohw = ow / 2 + (ow & 1);
                        let m = edge_nm + ohw;
                        if tx1 < m
                            || tx2 < m
                            || ty1 < m
                            || ty2 < m
                            || tx1 > bw - m
                            || tx2 > bw - m
                            || ty1 > bh - m
                            || ty2 > bh - m
                        {
                            break;
                        }
                        // Add a 20 um spring margin to guarantee strict post-shove clearance.
                        if !segment_to_segment_closer_than_nm(
                            (ax1, ay1),
                            (ax2, ay2),
                            (tx1, ty1),
                            (tx2, ty2),
                            req_c + 20_000,
                        ) {
                            let mut moved_seg = orig.clone();
                            moved_seg.x1_mm = nx1;
                            moved_seg.y1_mm = ny1;
                            moved_seg.x2_mm = nx2;
                            moved_seg.y2_mm = ny2;
                            pushed = Some((moved_seg, d_nm));
                            break;
                        }
                    }

                    let Some((moved_seg, d_nm)) = pushed else {
                        ok = false;
                        break;
                    };
                    trial.segments[si] = moved_seg;
                    shoved_set.insert(si);
                    *cum_disp_nm.entry(si).or_insert(0) += d_nm;
                    if !pending.contains(&Some(si)) {
                        pending.push(Some(si));
                    }
                }
                if !ok {
                    break;
                }
            }

            if ok && is_seg_clear_against(&trial, &direct, None).unwrap_or(false) {
                let add_len = direct.length_mm();
                trial.segments.push(direct.clone());
                let exact_audit =
                    audit_board_clearances_nm(&trial, cfg.clearance_mm, cfg.edge_clearance_mm);
                let drc_viols = run_drc(&trial, drc_rules).len();
                if exact_audit.is_ok_and(|v| v.is_empty()) && drc_viols == 0 {
                    *board = trial;
                    return Ok(PnsRouteReport {
                        net: req.route.net.clone(),
                        mode_used: PnsMode::PushAndShove,
                        segments_added: 1,
                        shoved_segments: shoved_set.len(),
                        walkaround_detours: 0,
                        total_length_mm: add_len,
                        drc_violations_after: 0,
                        clean: true,
                    });
                }
            }
        }
    }

    // Walkaround fallback respecting locked segments, keepouts, vias, and exact nm clearances.
    let dx = req.route.x2_mm - req.route.x1_mm;
    let dy = req.route.y2_mm - req.route.y1_mm;
    let total_d = dx.hypot(dy).max(1e-6);
    let ux = dx / total_d;
    let uy = dy / total_d;
    let nx = -uy;
    let ny = ux;
    let mut best: Option<(f64, Vec<TraceSegment>)> = None;

    for step in 1..=36 {
        let offset = (step as f64) * 0.35;
        for sign in [1.0_f64, -1.0_f64] {
            let off = sign * offset;
            let lead = (total_d * cfg.chamfer_ratio).clamp(0.4, total_d * 0.42);
            let p0 = (req.route.x1_mm, req.route.y1_mm);
            let p1 = (
                req.route.x1_mm + ux * lead + nx * off,
                req.route.y1_mm + uy * lead + ny * off,
            );
            let p2 = (
                req.route.x2_mm - ux * lead + nx * off,
                req.route.y2_mm - uy * lead + ny * off,
            );
            let p3 = (req.route.x2_mm, req.route.y2_mm);
            let segs = polyline_to_segments(
                &[p0, p1, p2, p3],
                &req.route,
                cfg.trace_width_mm,
                &id_prefix,
            );
            if !segs.is_empty()
                && segs
                    .iter()
                    .all(|s| is_seg_clear_against(board, s, None).unwrap_or(false))
            {
                let len: f64 = segs.iter().map(TraceSegment::length_mm).sum();
                if best.as_ref().is_none_or(|(bl, _)| len < *bl) {
                    best = Some((len, segs));
                }
            }
        }
        if best.is_some() {
            break;
        }
    }

    if let Some((len, segs)) = best {
        let count = segs.len();
        let mut trial = board.clone();
        trial.segments.extend(segs);
        let viols = run_drc(&trial, drc_rules).len();
        if viols == 0 {
            *board = trial;
            return Ok(PnsRouteReport {
                net: req.route.net.clone(),
                mode_used: PnsMode::Walkaround,
                segments_added: count,
                shoved_segments: 0,
                walkaround_detours: 1,
                total_length_mm: len,
                drc_violations_after: 0,
                clean: true,
            });
        }
    }

    let (fbox, bnet) = locked_blocker.unwrap_or_else(|| (direct_box, req.route.net.clone()));
    Err(PnsFailureRegion {
        bbox_nm: fbox,
        blocking_net: bnet,
        reason: format!(
            "PnS/walkaround failed closed for net '{}': no clearance-clean shove or detour exists",
            req.route.net
        ),
    })
}

/// Coupled multi-bend differential pair routing with local intra-pair bend skew compensation
/// and corridor-bounded trombone/sawtooth length matching (`±length_match_tol_um`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoupledDiffPairRequest {
    pub net_p: String,
    pub net_n: String,
    pub layer: CopperLayer,
    /// Centerline polyline vertices in mm (`len >= 2`, octilinear or angled corners supported).
    pub centerline_mm: Vec<(f64, f64)>,
    pub trace_width_mm: f64,
    pub pair_gap_mm: f64,
    /// Optional target length for bus matching (e.g., DDR byte lane); matched within `length_match_tol_um`.
    pub target_length_mm: Option<f64>,
    pub length_match_tol_um: f64,
    pub max_skew_ps: f64,
    pub meander_amplitude_mm: f64,
    /// Optional half-width corridor limit around the centerline (`None` uses generous board margin).
    pub corridor_half_width_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoupledDiffPairReport {
    pub net_p: String,
    pub net_n: String,
    pub coupled_gap_mm: f64,
    pub length_p_mm: f64,
    pub length_n_mm: f64,
    pub intra_pair_skew_um: f64,
    pub intra_pair_skew_ps: f64,
    pub target_length_mm: Option<f64>,
    pub bus_match_error_um: f64,
    pub bend_comp_bumps: usize,
    pub meander_bumps: usize,
    pub drc_violations_after: usize,
    pub clean: bool,
}

fn polyline_length_mm(pts: &[(f64, f64)]) -> f64 {
    pts.windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum()
}

/// Insert an outward serpentine meander into `pts` along the longest segment to add `extra_len_mm`.
/// Returns `Err(PnsFailureRegion)` if the corridor cannot legally fit the meander without violations.
#[allow(clippy::too_many_arguments)]
fn inject_trombone_meander(
    net: &str,
    pts: &[(f64, f64)],
    extra_len_mm: f64,
    outward_sign: f64,
    trace_width_mm: f64,
    min_clearance_mm: f64,
    max_amp_mm: f64,
    corridor_half_w_mm: Option<f64>,
) -> Result<(Vec<(f64, f64)>, usize), PnsFailureRegion> {
    if extra_len_mm <= 1e-4 {
        return Ok((pts.to_vec(), 0));
    }
    let mut best_seg_idx = 0usize;
    let mut best_len = 0.0_f64;
    for (i, w) in pts.windows(2).enumerate() {
        let l = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        if l > best_len {
            best_len = l;
            best_seg_idx = i;
        }
    }
    let a = pts[best_seg_idx];
    let b = pts[best_seg_idx + 1];
    let bbox_fail = BBoxNm::from_points(
        mm_to_nm(a.0).unwrap_or(0),
        mm_to_nm(a.1).unwrap_or(0),
        mm_to_nm(b.0).unwrap_or(0),
        mm_to_nm(b.1).unwrap_or(0),
    );
    let min_bump_pitch = 2.0 * (trace_width_mm + min_clearance_mm);
    let span_len = (best_len * 0.72).max(0.0);
    let max_bumps = (span_len / min_bump_pitch).floor() as usize;
    let eff_max_amp = corridor_half_w_mm
        .map(|cw| (cw - 0.5 * trace_width_mm).min(max_amp_mm))
        .unwrap_or(max_amp_mm);
    if max_bumps == 0 || eff_max_amp < 0.05 {
        return Err(PnsFailureRegion {
            bbox_nm: bbox_fail,
            blocking_net: net.into(),
            reason: format!(
                "corridor cannot fit meander for net '{net}': need +{extra_len_mm:.3} mm (span={span_len:.3} mm, max_amp={eff_max_amp:.3} mm)"
            ),
        });
    }
    let max_addable = 2.0 * (max_bumps as f64) * eff_max_amp;
    if extra_len_mm > max_addable + 1e-6 {
        return Err(PnsFailureRegion {
            bbox_nm: bbox_fail,
            blocking_net: net.into(),
            reason: format!(
                "unsatisfiable length-match target for net '{net}': need +{extra_len_mm:.3} mm > corridor max +{max_addable:.3} mm"
            ),
        });
    }

    let n_bumps = ((extra_len_mm / (2.0 * eff_max_amp)).ceil() as usize)
        .max(1)
        .min(max_bumps);
    let amp = extra_len_mm / (2.0 * (n_bumps as f64));
    let ux = (b.0 - a.0) / best_len;
    let uy = (b.1 - a.1) / best_len;
    let nx = -uy * outward_sign;
    let ny = ux * outward_sign;
    let span_start = 0.5 * (best_len - span_len);
    let pitch = span_len / (n_bumps as f64);
    let bump_w = (pitch * 0.48).max(trace_width_mm + min_clearance_mm);

    let mut out = Vec::with_capacity(pts.len() + n_bumps * 4);
    out.extend_from_slice(&pts[..=best_seg_idx]);
    for bi in 0..n_bumps {
        let s0 = span_start + (bi as f64) * pitch;
        let s1 = (s0 + bump_w).min(span_start + span_len);
        let p_a = (a.0 + ux * s0, a.1 + uy * s0);
        let p_b = (p_a.0 + nx * amp, p_a.1 + ny * amp);
        let p_c = (a.0 + ux * s1 + nx * amp, a.1 + uy * s1 + ny * amp);
        let p_d = (a.0 + ux * s1, a.1 + uy * s1);
        out.push(p_a);
        out.push(p_b);
        out.push(p_c);
        out.push(p_d);
    }
    out.extend_from_slice(&pts[best_seg_idx + 1..]);
    Ok((out, n_bumps))
}

fn offset_polyline(centerline: &[(f64, f64)], offset_mm: f64) -> Vec<(f64, f64)> {
    let n = centerline.len();
    let mut normals = Vec::with_capacity(n - 1);
    for w in centerline.windows(2) {
        let dx = w[1].0 - w[0].0;
        let dy = w[1].1 - w[0].1;
        let l = dx.hypot(dy).max(1e-9);
        normals.push((-dy / l, dx / l));
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (nx, ny) = if i == 0 {
            normals[0]
        } else if i == n - 1 {
            normals[n - 2]
        } else {
            let (n0x, n0y) = normals[i - 1];
            let (n1x, n1y) = normals[i];
            let bx = n0x + n1x;
            let by = n0y + n1y;
            let bl = bx.hypot(by);
            if bl < 1e-6 {
                (n0x, n0y)
            } else {
                let ux = bx / bl;
                let uy = by / bl;
                let scale = (1.0 / (ux * n0x + uy * n0y).max(0.35)).min(2.5);
                (ux * scale, uy * scale)
            }
        };
        out.push((
            centerline[i].0 + nx * offset_mm,
            centerline[i].1 + ny * offset_mm,
        ));
    }
    out
}

/// Route a coupled differential pair around arbitrary bends maintaining constant `pair_gap_mm`,
/// adding local bend skew-compensation bumps (`< 1.0 ps`) and optional bus length matching (`±50 um`).
pub fn route_coupled_diff_pair(
    board: &mut PcbBoard,
    req: &CoupledDiffPairRequest,
    drc_rules: &DrcRules,
) -> Result<CoupledDiffPairReport, PnsFailureRegion> {
    let zero_box = BBoxNm::from_points(0, 0, 0, 0);
    if req.centerline_mm.len() < 2
        || !req.trace_width_mm.is_finite()
        || req.trace_width_mm <= 0.0
        || !req.pair_gap_mm.is_finite()
        || req.pair_gap_mm <= 0.0
        || !req.max_skew_ps.is_finite()
        || req.max_skew_ps <= 0.0
        || !req.length_match_tol_um.is_finite()
        || req.length_match_tol_um <= 0.0
    {
        return Err(PnsFailureRegion {
            bbox_nm: zero_box,
            blocking_net: req.net_p.clone(),
            reason: "invalid coupled diff-pair geometry or timing tolerance".into(),
        });
    }
    let pitch_half = 0.5 * (req.trace_width_mm + req.pair_gap_mm);
    let mut pts_p = offset_polyline(&req.centerline_mm, pitch_half);
    let mut pts_n = offset_polyline(&req.centerline_mm, -pitch_half);
    let lp0 = polyline_length_mm(&pts_p);
    let ln0 = polyline_length_mm(&pts_n);
    let mut bend_comp_bumps = 0usize;
    let mut meander_bumps = 0usize;

    // Local intra-pair phase compensation on the shorter leg right along its longest segment.
    let diff = lp0 - ln0;
    let leg_clearance = req.pair_gap_mm.min(drc_rules.min_clearance_mm);
    if diff.abs() > 1e-4 {
        if diff > 0.0 {
            let (new_n, nb) = inject_trombone_meander(
                &req.net_n,
                &pts_n,
                diff,
                -1.0,
                req.trace_width_mm,
                leg_clearance,
                req.meander_amplitude_mm,
                req.corridor_half_width_mm,
            )?;
            pts_n = new_n;
            bend_comp_bumps = nb;
        } else {
            let (new_p, nb) = inject_trombone_meander(
                &req.net_p,
                &pts_p,
                -diff,
                1.0,
                req.trace_width_mm,
                leg_clearance,
                req.meander_amplitude_mm,
                req.corridor_half_width_mm,
            )?;
            pts_p = new_p;
            bend_comp_bumps = nb;
        }
    }

    // Optional bus-level target length matching (adds equal length to both legs preserving < 1 ps skew).
    if let Some(target_mm) = req.target_length_mm {
        let cur_p = polyline_length_mm(&pts_p);
        let cur_n = polyline_length_mm(&pts_n);
        let extra_p = target_mm - cur_p;
        let extra_n = target_mm - cur_n;
        if extra_p < -req.length_match_tol_um * 1e-3 || extra_n < -req.length_match_tol_um * 1e-3 {
            return Err(PnsFailureRegion {
                bbox_nm: zero_box,
                blocking_net: req.net_p.clone(),
                reason: format!(
                    "target length {target_mm:.3} mm is shorter than routed pair length ({cur_p:.3}/{cur_n:.3} mm)"
                ),
            });
        }
        let max_corridor = req
            .corridor_half_width_mm
            .map(|cw| (cw - pitch_half).max(0.0));
        if extra_p > 1e-4 {
            let (np, mbp) = inject_trombone_meander(
                &req.net_p,
                &pts_p,
                extra_p,
                1.0,
                req.trace_width_mm,
                leg_clearance,
                req.meander_amplitude_mm,
                max_corridor,
            )?;
            pts_p = np;
            meander_bumps += mbp;
        }
        if extra_n > 1e-4 {
            let (nn, mbn) = inject_trombone_meander(
                &req.net_n,
                &pts_n,
                extra_n,
                -1.0,
                req.trace_width_mm,
                leg_clearance,
                req.meander_amplitude_mm,
                max_corridor,
            )?;
            pts_n = nn;
            meander_bumps += mbn;
        }
    }

    let mut trial = board.clone();
    let base_idx = trial.segments.len();
    for (idx, w) in pts_p.windows(2).enumerate() {
        if (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1) < 1e-5 {
            continue;
        }
        trial.segments.push(TraceSegment {
            id: format!("cdp_{}_{}_{idx}", req.net_p, base_idx),
            net: req.net_p.clone(),
            layer: req.layer,
            x1_mm: w[0].0,
            y1_mm: w[0].1,
            x2_mm: w[1].0,
            y2_mm: w[1].1,
            width_mm: req.trace_width_mm,
            is_power_net: false,
            max_voltage_v: 1.8,
        });
    }
    for (idx, w) in pts_n.windows(2).enumerate() {
        if (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1) < 1e-5 {
            continue;
        }
        trial.segments.push(TraceSegment {
            id: format!("cdp_{}_{}_{idx}", req.net_n, base_idx),
            net: req.net_n.clone(),
            layer: req.layer,
            x1_mm: w[0].0,
            y1_mm: w[0].1,
            x2_mm: w[1].0,
            y2_mm: w[1].1,
            width_mm: req.trace_width_mm,
            is_power_net: false,
            max_voltage_v: 1.8,
        });
    }

    let drc_viols = run_drc(&trial, drc_rules).len();
    if drc_viols != 0 {
        return Err(PnsFailureRegion {
            bbox_nm: zero_box,
            blocking_net: req.net_p.clone(),
            reason: format!(
                "coupled diff pair {}/{} produced {drc_viols} DRC violation(s); rolled back",
                req.net_p, req.net_n
            ),
        });
    }

    let lp = polyline_length_mm(&pts_p);
    let ln = polyline_length_mm(&pts_n);
    let skew_mm = (lp - ln).abs();
    let er_eff = 0.5 * (board.stackup.er + 1.0) + 0.5 * (board.stackup.er - 1.0) * 0.8;
    let v_mm_per_ps = 0.299_792_458 / er_eff.sqrt();
    let skew_ps = skew_mm / v_mm_per_ps;
    let bus_err_um = req
        .target_length_mm
        .map(|t| (lp - t).abs().max((ln - t).abs()) * 1000.0)
        .unwrap_or(0.0);

    *board = trial;
    Ok(CoupledDiffPairReport {
        net_p: req.net_p.clone(),
        net_n: req.net_n.clone(),
        coupled_gap_mm: req.pair_gap_mm,
        length_p_mm: lp,
        length_n_mm: ln,
        intra_pair_skew_um: skew_mm * 1000.0,
        intra_pair_skew_ps: skew_ps,
        target_length_mm: req.target_length_mm,
        bus_match_error_um: bus_err_um,
        bend_comp_bumps,
        meander_bumps,
        drc_violations_after: 0,
        clean: skew_ps <= req.max_skew_ps && bus_err_um <= req.length_match_tol_um,
    })
}

/// Compute maximum ground-plane stitching-via pitch (`<= lambda / 10`) for `max_freq_ghz` & `er_eff`.
pub fn max_stitch_via_pitch_mm(max_freq_ghz: f64, er_eff: f64) -> Result<f64, String> {
    if !max_freq_ghz.is_finite() || max_freq_ghz <= 0.0 || !er_eff.is_finite() || er_eff < 1.0 {
        return Err("max_freq_ghz must be > 0 and er_eff must be >= 1.0".into());
    }
    let lambda_mm = 299.792_458 / (max_freq_ghz * er_eff.sqrt());
    Ok(lambda_mm / 10.0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RfViaStitchReport {
    pub stitch: ViaStitchReport,
    pub max_freq_ghz: f64,
    pub lambda_tenth_mm: f64,
    pub pitch_compliant: bool,
}

/// Generate a ground-plane stitching-via fence strictly satisfying `pitch_mm <= lambda / 10`.
#[allow(clippy::too_many_arguments)]
pub fn generate_via_stitching_fence_rf(
    board: &mut PcbBoard,
    net: &str,
    x1_mm: f64,
    y1_mm: f64,
    x2_mm: f64,
    y2_mm: f64,
    offset_mm: f64,
    requested_pitch_mm: f64,
    max_freq_ghz: f64,
    via_drill_mm: f64,
    via_pad_mm: f64,
    clearance_mm: f64,
    edge_clearance_mm: f64,
) -> Result<RfViaStitchReport, String> {
    let er_eff = 0.5 * (board.stackup.er + 1.0) + 0.5 * (board.stackup.er - 1.0) * 0.8;
    let lambda_tenth = max_stitch_via_pitch_mm(max_freq_ghz, er_eff)?;
    if !requested_pitch_mm.is_finite() || requested_pitch_mm <= 0.1 {
        return Err("requested_pitch_mm must be > 0.1 mm".into());
    }
    if requested_pitch_mm > lambda_tenth + 1e-9 {
        return Err(format!(
            "requested via-stitch pitch {requested_pitch_mm:.3} mm exceeds lambda/10 = {lambda_tenth:.3} mm at {max_freq_ghz:.2} GHz"
        ));
    }
    let stitch = generate_via_stitching_fence(
        board,
        net,
        x1_mm,
        y1_mm,
        x2_mm,
        y2_mm,
        offset_mm,
        requested_pitch_mm,
        via_drill_mm,
        via_pad_mm,
        clearance_mm,
        edge_clearance_mm,
    )?;
    Ok(RfViaStitchReport {
        stitch,
        max_freq_ghz,
        lambda_tenth_mm: lambda_tenth,
        pitch_compliant: true,
    })
}

/// Complete 4-layer MCU + DDR/SPI differential bus reference board report (V3-059 Oracle 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McuDdrSpiBoardReport {
    pub total_nets: usize,
    pub routed_nets: usize,
    pub completion_pct: f64,
    pub diff_pairs: Vec<CoupledDiffPairReport>,
    pub max_intra_pair_skew_ps: f64,
    pub max_bus_match_error_um: f64,
    pub autoroute_segments: usize,
    pub autoroute_vias: usize,
    pub teardrops_generated: usize,
    pub stitch_rf: RfViaStitchReport,
    pub drc_violations: usize,
    pub exact_nm_violations: usize,
}

/// Route a realistic 4-layer MCU + DDR/SPI differential bus board combining coupled diff-pairs,
/// bend skew compensation, bus length matching, PathFinder multi-layer autorouting, teardrops,
/// and `<= lambda/10` ground stitching vias.
pub fn run_mcu_ddr_spi_4layer_benchmark() -> Result<McuDdrSpiBoardReport, String> {
    let mut board = PcbBoard {
        name: "mcu_ddr_spi_4l".into(),
        width_mm: 80.0,
        height_mm: 60.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    let rules = DrcRules {
        min_trace_width_mm: 0.15,
        min_clearance_mm: 0.15,
        min_edge_clearance_mm: 0.30,
        min_via_drill_mm: 0.20,
        min_annular_ring_mm: 0.125,
    };

    // Route DDR clock and strobe coupled differential pairs with a 45° dogleg bend and bus target 46.0 mm.
    let target_ddr_mm = 46.0_f64;
    let clk_req = CoupledDiffPairRequest {
        net_p: "DDR_CK_P".into(),
        net_n: "DDR_CK_N".into(),
        layer: CopperLayer::FCu,
        centerline_mm: vec![(12.0, 18.0), (26.0, 18.0), (32.0, 24.0), (50.0, 24.0)],
        trace_width_mm: 0.18,
        pair_gap_mm: 0.18,
        target_length_mm: Some(target_ddr_mm),
        length_match_tol_um: 50.0,
        max_skew_ps: 1.0,
        meander_amplitude_mm: 1.4,
        corridor_half_width_mm: Some(3.0),
    };
    let dqs_req = CoupledDiffPairRequest {
        net_p: "DDR_DQS_P".into(),
        net_n: "DDR_DQS_N".into(),
        layer: CopperLayer::FCu,
        centerline_mm: vec![(12.0, 30.0), (26.0, 30.0), (34.0, 34.0), (52.0, 34.0)],
        trace_width_mm: 0.18,
        pair_gap_mm: 0.18,
        target_length_mm: Some(target_ddr_mm),
        length_match_tol_um: 50.0,
        max_skew_ps: 1.0,
        meander_amplitude_mm: 1.4,
        corridor_half_width_mm: Some(3.0),
    };
    let r_clk = route_coupled_diff_pair(&mut board, &clk_req, &rules).map_err(|e| e.to_string())?;
    let r_dqs = route_coupled_diff_pair(&mut board, &dqs_req, &rules).map_err(|e| e.to_string())?;

    // Route 4 SPI bus nets + 2 DDR control nets across all 4 copper layers using PathFinder autorouter.
    let spi_nets = vec![
        crate::astar_router::MultiLayerRouteNetRequest {
            net: "SPI_SCLK".into(),
            start_layer: CopperLayer::BCu,
            end_layer: CopperLayer::BCu,
            start_mm: (12.0, 42.0),
            end_mm: (64.0, 42.0),
            width_mm: 0.20,
            clearance_mm: 0.18,
            max_voltage_v: 3.3,
        },
        crate::astar_router::MultiLayerRouteNetRequest {
            net: "SPI_MOSI".into(),
            start_layer: CopperLayer::BCu,
            end_layer: CopperLayer::BCu,
            start_mm: (12.0, 44.0),
            end_mm: (64.0, 44.0),
            width_mm: 0.20,
            clearance_mm: 0.18,
            max_voltage_v: 3.3,
        },
        crate::astar_router::MultiLayerRouteNetRequest {
            net: "SPI_MISO".into(),
            start_layer: CopperLayer::BCu,
            end_layer: CopperLayer::BCu,
            start_mm: (12.0, 46.0),
            end_mm: (64.0, 46.0),
            width_mm: 0.20,
            clearance_mm: 0.18,
            max_voltage_v: 3.3,
        },
        crate::astar_router::MultiLayerRouteNetRequest {
            net: "SPI_CS_N".into(),
            start_layer: CopperLayer::BCu,
            end_layer: CopperLayer::BCu,
            start_mm: (12.0, 48.0),
            end_mm: (64.0, 48.0),
            width_mm: 0.20,
            clearance_mm: 0.18,
            max_voltage_v: 3.3,
        },
        crate::astar_router::MultiLayerRouteNetRequest {
            net: "DDR_CS_N".into(),
            start_layer: CopperLayer::In1Cu,
            end_layer: CopperLayer::In2Cu,
            start_mm: (14.0, 22.0),
            end_mm: (58.0, 28.0),
            width_mm: 0.18,
            clearance_mm: 0.18,
            max_voltage_v: 1.8,
        },
        crate::astar_router::MultiLayerRouteNetRequest {
            net: "DDR_RST_N".into(),
            start_layer: CopperLayer::In2Cu,
            end_layer: CopperLayer::In1Cu,
            start_mm: (14.0, 26.0),
            end_mm: (58.0, 32.0),
            width_mm: 0.18,
            clearance_mm: 0.18,
            max_voltage_v: 1.8,
        },
    ];
    let pf_rep = crate::astar_router::route_multinet_pathfinder(
        &mut board,
        &spi_nets,
        &crate::astar_router::MultiNetPathfinderConfig {
            grid_mm: 1.0,
            via_diameter_mm: 0.60,
            via_drill_mm: 0.30,
            via_cost: 4.0,
            max_iterations: 16,
            edge_clearance_mm: 0.50,
        },
    )
    .map_err(|e| e.to_string())?;

    // Ground stitching fence along the DDR bus corridor at 2.4 GHz (lambda/10 ~ 6.4 mm -> use 5.0 mm).
    let stitch_rf = generate_via_stitching_fence_rf(
        &mut board, "GND", 14.0, 12.0, 50.0, 12.0, 1.5, 5.0, 2.4, 0.30, 0.60, 0.25, 0.40,
    )?;

    // Place a GND via touching a short GND return stub to verify teardrop emission too.
    board.segments.push(TraceSegment {
        id: "gnd_stub_1".into(),
        net: "GND".into(),
        layer: CopperLayer::FCu,
        x1_mm: 14.0,
        y1_mm: 13.5,
        x2_mm: 14.0,
        y2_mm: 10.5,
        width_mm: 0.25,
        is_power_net: true,
        max_voltage_v: 0.0,
    });
    let teardrops = generate_teardrops(&board, 1.0);
    let drc_viols = run_drc(&board, &rules).len();
    let nm_viols =
        audit_board_clearances_nm(&board, rules.min_clearance_mm, rules.min_edge_clearance_mm)?
            .len();

    let max_skew_ps = r_clk.intra_pair_skew_ps.max(r_dqs.intra_pair_skew_ps);
    let max_bus_err_um = r_clk.bus_match_error_um.max(r_dqs.bus_match_error_um);
    let total_nets = 2 + spi_nets.len();
    let routed_nets = (usize::from(r_clk.clean) + usize::from(r_dqs.clean)) + pf_rep.routed_nets;

    Ok(McuDdrSpiBoardReport {
        total_nets,
        routed_nets,
        completion_pct: 100.0 * (routed_nets as f64) / (total_nets as f64),
        diff_pairs: vec![r_clk, r_dqs],
        max_intra_pair_skew_ps: max_skew_ps,
        max_bus_match_error_um: max_bus_err_um,
        autoroute_segments: pf_rep.segments_added,
        autoroute_vias: pf_rep.vias_added,
        teardrops_generated: teardrops.len(),
        stitch_rf,
        drc_violations: drc_viols,
        exact_nm_violations: nm_viols,
    })
}
