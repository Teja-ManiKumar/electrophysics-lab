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
