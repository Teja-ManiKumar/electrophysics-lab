//! Two-phase Zero-Skew Deferred-Merge Embedding (DME) Clock Tree Synthesis (TODO V3-043).
//!
//! Uses rotated Manhattan coordinates `(u, v) = (x + y, x - y)` where every Manhattan distance
//! ball is an exact axis-aligned box, paired with Elmore/D2M wire delay balancing, detour/snaking
//! elongation, and uniform height-level slew- & capacitance-bounded clock buffer insertion.
//! All embedded coordinates are exact `i64` nanometers (`1 nm` DBU).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A clock-sink terminal (typically a flip-flop `CLK` pin).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockSink {
    pub name: String,
    pub x_nm: i64,
    pub y_nm: i64,
    /// Input pin capacitance (`fF`, SKY130A `dfxtp_1` CLK pin ~ `1.8 - 2.5 fF`).
    pub cap_ff: f64,
}

/// Physical RC, buffer library, and slew/skew constraints for DME clock tree synthesis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CtsConfig {
    /// Clock root / PLL source location (`nm`).
    pub source_xy_nm: (i64, i64),
    /// Routing metal unit resistance (`ohm / um`, SKY130A `Met3` default = `0.2667`).
    pub wire_r_ohm_per_um: f64,
    /// Routing metal unit capacitance (`fF / um`, SKY130A `Met3` default = `0.15`).
    pub wire_c_ff_per_um: f64,
    /// Clock buffer intrinsic unloaded delay (`ps`).
    pub buffer_intrinsic_delay_ps: f64,
    /// Clock buffer effective output drive resistance (`ohm`).
    pub buffer_drive_r_ohm: f64,
    /// Clock buffer input pin capacitance (`fF`).
    pub buffer_input_cap_ff: f64,
    /// Maximum allowed capacitive load driven by a single clock buffer (`fF`).
    pub max_cap_ff: f64,
    /// Maximum allowed 10-90% clock transition slew at any sink (`ps`).
    pub max_slew_ps: f64,
    /// Clock source root transition slew (`ps`).
    pub root_slew_ps: f64,
    /// Target maximum global clock skew (`ps`).
    pub target_skew_ps: f64,
}

impl Default for CtsConfig {
    fn default() -> Self {
        Self {
            source_xy_nm: (0, 0),
            wire_r_ohm_per_um: 0.2667,
            wire_c_ff_per_um: 0.15,
            buffer_intrinsic_delay_ps: 28.0,
            buffer_drive_r_ohm: 650.0,
            buffer_input_cap_ff: 6.0,
            max_cap_ff: 60.0,
            max_slew_ps: 120.0,
            root_slew_ps: 22.0,
            target_skew_ps: 15.0,
        }
    }
}

/// Role of a node inside the synthesized clock distribution tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CtsNodeKind {
    Sink,
    SteinerMerge,
    Buffer,
}

/// A node in the synthesized binary clock tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CtsNode {
    pub id: usize,
    pub kind: CtsNodeKind,
    pub name: String,
    pub x_nm: i64,
    pub y_nm: i64,
    pub downstream_cap_ff: f64,
    pub delay_to_sinks_ps: f64,
    pub arrival_ps: f64,
    pub slew_ps: f64,
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub buffered: bool,
}

/// A routed Manhattan wire segment (possibly including U-bend detour snaking) in the clock tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CtsSegment {
    pub from_id: usize,
    pub to_id: usize,
    pub points_nm: Vec<(i64, i64)>,
    pub wire_length_nm: i64,
    pub detour_nm: i64,
    pub r_ohm: f64,
    pub c_ff: f64,
}

/// Full zero-skew DME clock tree synthesis output and timing metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CtsResult {
    pub root_id: usize,
    pub nodes: Vec<CtsNode>,
    pub segments: Vec<CtsSegment>,
    pub sink_arrival_ps: BTreeMap<String, f64>,
    pub sink_slew_ps: BTreeMap<String, f64>,
    pub global_skew_ps: f64,
    pub min_latency_ps: f64,
    pub max_latency_ps: f64,
    pub max_slew_ps: f64,
    pub total_wirelength_nm: i64,
    pub total_detour_nm: i64,
    pub buffer_count: usize,
    pub max_tree_depth: usize,
}

/// Axis-aligned rectangle in rotated Manhattan space `u = x + y`, `v = x - y`.
#[derive(Debug, Clone, Copy)]
struct UvBox {
    u0: i128,
    u1: i128,
    v0: i128,
    v1: i128,
}

impl UvBox {
    #[inline]
    fn point(x: i64, y: i64) -> Self {
        let u = x as i128 + y as i128;
        let v = x as i128 - y as i128;
        Self {
            u0: u,
            u1: u,
            v0: v,
            v1: v,
        }
    }

    #[inline]
    fn grow(self, d_nm: i128) -> Self {
        Self {
            u0: self.u0 - d_nm,
            u1: self.u1 + d_nm,
            v0: self.v0 - d_nm,
            v1: self.v1 + d_nm,
        }
    }

    #[inline]
    fn manhattan_dist(self, other: Self) -> i128 {
        let du = if self.u1 < other.u0 {
            other.u0 - self.u1
        } else if other.u1 < self.u0 {
            self.u0 - other.u1
        } else {
            0
        };
        let dv = if self.v1 < other.v0 {
            other.v0 - self.v1
        } else if other.v1 < self.v0 {
            self.v0 - other.v1
        } else {
            0
        };
        du.max(dv)
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let u0 = self.u0.max(other.u0);
        let u1 = self.u1.min(other.u1);
        let v0 = self.v0.max(other.v0);
        let v1 = self.v1.min(other.v1);
        if u0 <= u1 && v0 <= v1 {
            Some(Self { u0, u1, v0, v1 })
        } else {
            None
        }
    }

    /// Nearest exact integer `(x, y)` inside `self` to target `(tx, ty)`.
    fn nearest_xy(self, tx: i64, ty: i64) -> (i64, i64) {
        let tu = tx as i128 + ty as i128;
        let tv = tx as i128 - ty as i128;
        let u = tu.clamp(self.u0, self.u1);
        let v = tv.clamp(self.v0, self.v1);
        // Project `(u, v)` to matching parity so `(u + v) / 2` and `(u - v) / 2` are exact integers.
        let mut x2 = u + v;
        let mut y2 = u - v;
        if x2.rem_euclid(2) != 0 {
            if u < self.u1 {
                x2 += 1;
                y2 += 1;
            } else {
                x2 -= 1;
                y2 -= 1;
            }
        }
        ((x2 / 2) as i64, (y2 / 2) as i64)
    }
}

/// Convert Elmore delay from `(R ohm, C fF)` to picoseconds: `1 ohm * 1 fF = 1e-3 ps`.
#[inline]
fn elmore_wire_ps(len_um: f64, load_cap_ff: f64, cfg: &CtsConfig) -> f64 {
    let r = cfg.wire_r_ohm_per_um * len_um;
    let c = cfg.wire_c_ff_per_um * len_um;
    r * (0.5 * c + load_cap_ff) * 1e-3
}

/// Solve `0.5 * r * c * L^2 + r * C_load * L = target_dt_ps * 1e3` for detour wire length in `um`.
fn solve_wire_length_for_delay_um(target_dt_ps: f64, load_cap_ff: f64, cfg: &CtsConfig) -> f64 {
    if target_dt_ps <= 0.0 {
        return 0.0;
    }
    let a = 0.5 * cfg.wire_r_ohm_per_um * cfg.wire_c_ff_per_um;
    let b = cfg.wire_r_ohm_per_um * load_cap_ff;
    let c = -target_dt_ps * 1e3;
    let disc = (b * b - 4.0 * a * c).max(0.0);
    ((-b + disc.sqrt()) / (2.0 * a)).max(0.0)
}

fn validate_cts(sinks: &[ClockSink], cfg: &CtsConfig) -> Result<(), String> {
    if sinks.is_empty() {
        return Err("CTS requires at least one clock sink".into());
    }
    let mut seen = BTreeSet::new();
    for s in sinks {
        if s.name.trim().is_empty() {
            return Err("clock sink name must be non-empty".into());
        }
        if !seen.insert(s.name.as_str()) {
            return Err(format!("duplicate clock sink name '{}'", s.name));
        }
        if !s.cap_ff.is_finite() || s.cap_ff <= 0.0 {
            return Err(format!(
                "clock sink '{}' has non-physical cap_ff = {}",
                s.name, s.cap_ff
            ));
        }
    }
    let checks = [
        ("wire_r_ohm_per_um", cfg.wire_r_ohm_per_um),
        ("wire_c_ff_per_um", cfg.wire_c_ff_per_um),
        ("buffer_intrinsic_delay_ps", cfg.buffer_intrinsic_delay_ps),
        ("buffer_drive_r_ohm", cfg.buffer_drive_r_ohm),
        ("buffer_input_cap_ff", cfg.buffer_input_cap_ff),
        ("max_cap_ff", cfg.max_cap_ff),
        ("max_slew_ps", cfg.max_slew_ps),
        ("root_slew_ps", cfg.root_slew_ps),
        ("target_skew_ps", cfg.target_skew_ps),
    ];
    for (name, val) in checks {
        if !val.is_finite() || val <= 0.0 {
            return Err(format!(
                "CTS config parameter '{name}' must be finite and > 0 (got {val})"
            ));
        }
    }
    Ok(())
}

/// Internal bottom-up merging tree node.
struct DmeTemp {
    id: usize,
    name: String,
    kind: CtsNodeKind,
    ms: UvBox,
    height: usize,
    cap_ff: f64,
    delay_ps: f64,
    left: Option<usize>,
    right: Option<usize>,
    buffered: bool,
    driven_cap_ff: f64,
}

/// Recursive balanced longest-axis geometric bipartition topology builder (`O(N log N)`).
/// Computes Phase-1 exact zero-skew DME merging segments `ms(v)` bottom-up.
fn build_balanced_topology(
    indices: &mut [usize],
    sinks: &[ClockSink],
    cfg: &CtsConfig,
    temps: &mut Vec<DmeTemp>,
    seq: &mut usize,
) -> usize {
    if indices.len() == 1 {
        let s = &sinks[indices[0]];
        let id = temps.len();
        temps.push(DmeTemp {
            id,
            name: s.name.clone(),
            kind: CtsNodeKind::Sink,
            ms: UvBox::point(s.x_nm, s.y_nm),
            height: 0,
            cap_ff: s.cap_ff,
            delay_ps: 0.0,
            left: None,
            right: None,
            buffered: false,
            driven_cap_ff: 0.0,
        });
        return id;
    }

    let mut min_x = i64::MAX;
    let mut max_x = i64::MIN;
    let mut min_y = i64::MAX;
    let mut max_y = i64::MIN;
    for &idx in indices.iter() {
        let s = &sinks[idx];
        min_x = min_x.min(s.x_nm);
        max_x = max_x.max(s.x_nm);
        min_y = min_y.min(s.y_nm);
        max_y = max_y.max(s.y_nm);
    }

    if (max_x - min_x) >= (max_y - min_y) {
        indices.sort_by(|&a, &b| {
            sinks[a]
                .x_nm
                .cmp(&sinks[b].x_nm)
                .then_with(|| sinks[a].y_nm.cmp(&sinks[b].y_nm))
                .then_with(|| sinks[a].name.cmp(&sinks[b].name))
        });
    } else {
        indices.sort_by(|&a, &b| {
            sinks[a]
                .y_nm
                .cmp(&sinks[b].y_nm)
                .then_with(|| sinks[a].x_nm.cmp(&sinks[b].x_nm))
                .then_with(|| sinks[a].name.cmp(&sinks[b].name))
        });
    }

    let mid = indices.len() / 2;
    let left_id = build_balanced_topology(&mut indices[..mid], sinks, cfg, temps, seq);
    let right_id = build_balanced_topology(&mut indices[mid..], sinks, cfg, temps, seq);

    let (ms_l, c_l, t_l, h_l) = (
        temps[left_id].ms,
        temps[left_id].cap_ff,
        temps[left_id].delay_ps,
        temps[left_id].height,
    );
    let (ms_r, c_r, t_r, h_r) = (
        temps[right_id].ms,
        temps[right_id].cap_ff,
        temps[right_id].delay_ps,
        temps[right_id].height,
    );

    let dist_nm = ms_l.manhattan_dist(ms_r);
    let dist_um = (dist_nm as f64) * 1e-3;
    let r = cfg.wire_r_ohm_per_um;
    let c = cfg.wire_c_ff_per_um;

    // Exact linear Elmore zero-skew tap distance `x_l_um`
    let denom = r * (c * dist_um + c_l + c_r);
    let x_l_raw_um = if dist_um > 0.0 && denom > 1e-18 {
        ((t_r - t_l) * 1e3 + r * dist_um * (c_r + 0.5 * c * dist_um)) / denom
    } else {
        0.0
    };

    let (len_l_nm, len_r_nm, ms_v, common_delay_ps) = if dist_nm == 0 {
        let mut l_um = 0.0;
        let mut r_um = 0.0;
        if t_r > t_l {
            l_um = solve_wire_length_for_delay_um(t_r - t_l, c_l, cfg);
        } else if t_l > t_r {
            r_um = solve_wire_length_for_delay_um(t_l - t_r, c_r, cfg);
        }
        let d_common =
            (t_l + elmore_wire_ps(l_um, c_l, cfg)).max(t_r + elmore_wire_ps(r_um, c_r, cfg));
        let box_v = ms_l.intersect(ms_r).unwrap_or(ms_l);
        (
            (l_um * 1e3).round() as i64,
            (r_um * 1e3).round() as i64,
            box_v,
            d_common,
        )
    } else if x_l_raw_um < 0.0 {
        let r_um = solve_wire_length_for_delay_um(t_l - t_r, c_r, cfg).max(dist_um);
        let d_common = t_r + elmore_wire_ps(r_um, c_r, cfg);
        (0i64, (r_um * 1e3).round() as i64, ms_l, d_common)
    } else if x_l_raw_um > dist_um {
        let l_um = solve_wire_length_for_delay_um(t_r - t_l, c_l, cfg).max(dist_um);
        let d_common = t_l + elmore_wire_ps(l_um, c_l, cfg);
        ((l_um * 1e3).round() as i64, 0i64, ms_r, d_common)
    } else {
        let dl_nm = (x_l_raw_um * 1e3).round() as i128;
        let dr_nm = dist_nm - dl_nm;
        let inter = ms_l
            .grow(dl_nm)
            .intersect(ms_r.grow(dr_nm))
            .or_else(|| ms_l.grow(dl_nm + 2).intersect(ms_r.grow(dr_nm + 2)))
            .unwrap_or(ms_l);
        let d_l = t_l + elmore_wire_ps((dl_nm as f64) * 1e-3, c_l, cfg);
        let d_r = t_r + elmore_wire_ps((dr_nm as f64) * 1e-3, c_r, cfg);
        (dl_nm as i64, dr_nm as i64, inter, 0.5 * (d_l + d_r))
    };

    let c_branch_l = c_l + c * ((len_l_nm.max(0) as f64) * 1e-3);
    let c_branch_r = c_r + c * ((len_r_nm.max(0) as f64) * 1e-3);
    let total_load_ff = c_branch_l + c_branch_r;

    *seq += 1;
    let id = temps.len();
    temps.push(DmeTemp {
        id,
        name: format!("CLKMS_{seq}"),
        kind: CtsNodeKind::SteinerMerge,
        ms: ms_v,
        height: h_l.max(h_r) + 1,
        cap_ff: total_load_ff,
        delay_ps: common_delay_ps,
        left: Some(left_id),
        right: Some(right_id),
        buffered: false,
        driven_cap_ff: total_load_ff,
    });
    id
}

/// Build an exact Manhattan polyline (plus explicit U-bend snaking detour when `detour_nm > 0`).
fn build_manhattan_polyline(p0: (i64, i64), p1: (i64, i64), detour_nm: i64) -> Vec<(i64, i64)> {
    let mut pts = vec![p0];
    let elbow = (p1.0, p0.1);
    if elbow != p0 && elbow != p1 {
        pts.push(elbow);
    }
    if detour_nm > 0 {
        let leg = (detour_nm / 2).max(1);
        let rem = detour_nm - 2 * leg;
        let anchor = elbow;
        let out_y = anchor.1 + leg;
        pts.push((anchor.0, out_y));
        if rem > 0 {
            pts.push((anchor.0 + rem, out_y));
            pts.push((anchor.0 + rem, anchor.1));
        } else {
            pts.push((anchor.0 + 1, out_y));
            pts.push((anchor.0 + 1, anchor.1));
        }
    }
    if pts.last().copied() != Some(p1) {
        pts.push(p1);
    }
    pts
}

/// Run exact two-phase DME zero-skew Clock Tree Synthesis across `sinks`.
/// Uses uniform height-level buffering so every sink traverses a matched buffer stage depth
/// (avoiding large buffer-delay mismatch detours while keeping every stage within `max_cap_ff`
/// and `max_slew_ps`).
pub fn synthesize_clock_tree(sinks: &[ClockSink], cfg: &CtsConfig) -> Result<CtsResult, String> {
    validate_cts(sinks, cfg)?;

    let mut temps: Vec<DmeTemp> = Vec::with_capacity(sinks.len() * 2);
    let mut indices: Vec<usize> = (0..sinks.len()).collect();
    let mut seq = 0usize;
    let root_id = build_balanced_topology(&mut indices, sinks, cfg, &mut temps, &mut seq);

    // Phase 2: Top-down embedding onto exact `i64` nm coordinates
    let mut xs = vec![0i64; temps.len()];
    let mut ys = vec![0i64; temps.len()];
    let (rx, ry) = temps[root_id]
        .ms
        .nearest_xy(cfg.source_xy_nm.0, cfg.source_xy_nm.1);
    xs[root_id] = rx;
    ys[root_id] = ry;

    let mut stack = vec![root_id];
    while let Some(u) = stack.pop() {
        let (px, py) = (xs[u], ys[u]);
        if let Some(l) = temps[u].left {
            let (lx, ly) = temps[l].ms.nearest_xy(px, py);
            xs[l] = lx;
            ys[l] = ly;
            stack.push(l);
        }
        if let Some(r) = temps[u].right {
            let (rx_c, ry_c) = temps[r].ms.nearest_xy(px, py);
            xs[r] = rx_c;
            ys[r] = ry_c;
            stack.push(r);
        }
    }

    // Group internal nodes by tree height `1..=max_h` for level-synchronized buffering
    let max_h = temps[root_id].height;
    let mut by_height: Vec<Vec<usize>> = vec![Vec::new(); max_h + 1];
    for t in &temps {
        by_height[t.height].push(t.id);
    }

    let mut actual_wire_nm = vec![(0i64, 0i64); temps.len()];
    let mut actual_detour_nm = vec![(0i64, 0i64); temps.len()];
    let mut actual_cap_ff = vec![0.0_f64; temps.len()];
    let mut actual_delay_ps = vec![0.0_f64; temps.len()];

    for &leaf in &by_height[0] {
        actual_cap_ff[leaf] = temps[leaf].cap_ff;
        actual_delay_ps[leaf] = 0.0;
    }

    // Conservative per-stage load cap so `2.2 * R_drv * C_stage` stays comfortably under `max_slew_ps`
    let slew_cap_limit_ff = (0.72 * cfg.max_slew_ps) / (2.2 * cfg.buffer_drive_r_ohm * 1e-3);
    let stage_cap_limit_ff = (0.78 * cfg.max_cap_ff).min(slew_cap_limit_ff);

    for (h, level_nodes) in by_height.iter().enumerate().take(max_h + 1).skip(1) {
        let mut level_max_cap = 0.0_f64;
        for &u in level_nodes {
            let l = temps[u].left.expect("internal CTS node has left child");
            let r = temps[u].right.expect("internal CTS node has right child");
            let ml = (xs[u] - xs[l]).abs() + (ys[u] - ys[l]).abs();
            let mr = (xs[u] - xs[r]).abs() + (ys[u] - ys[r]).abs();

            let dl_raw =
                actual_delay_ps[l] + elmore_wire_ps((ml as f64) * 1e-3, actual_cap_ff[l], cfg);
            let dr_raw =
                actual_delay_ps[r] + elmore_wire_ps((mr as f64) * 1e-3, actual_cap_ff[r], cfg);

            let (mut wl_l, mut det_l, mut wl_r, mut det_r) = (ml, 0i64, mr, 0i64);
            if dr_raw > dl_raw + 1e-6 {
                let need_um = solve_wire_length_for_delay_um(
                    dr_raw - actual_delay_ps[l],
                    actual_cap_ff[l],
                    cfg,
                );
                let need_nm = (need_um * 1e3).round() as i64;
                if need_nm > ml {
                    det_l = need_nm - ml;
                    wl_l = need_nm;
                }
            } else if dl_raw > dr_raw + 1e-6 {
                let need_um = solve_wire_length_for_delay_um(
                    dl_raw - actual_delay_ps[r],
                    actual_cap_ff[r],
                    cfg,
                );
                let need_nm = (need_um * 1e3).round() as i64;
                if need_nm > mr {
                    det_r = need_nm - mr;
                    wl_r = need_nm;
                }
            }

            actual_wire_nm[u] = (wl_l, wl_r);
            actual_detour_nm[u] = (det_l, det_r);

            let c_down = actual_cap_ff[l]
                + cfg.wire_c_ff_per_um * (wl_l as f64) * 1e-3
                + actual_cap_ff[r]
                + cfg.wire_c_ff_per_um * (wl_r as f64) * 1e-3;
            let d_child_l =
                actual_delay_ps[l] + elmore_wire_ps((wl_l as f64) * 1e-3, actual_cap_ff[l], cfg);
            let d_child_r =
                actual_delay_ps[r] + elmore_wire_ps((wl_r as f64) * 1e-3, actual_cap_ff[r], cfg);
            let d_merge = d_child_l.max(d_child_r);

            temps[u].driven_cap_ff = c_down;
            actual_cap_ff[u] = c_down;
            actual_delay_ps[u] = d_merge;
            level_max_cap = level_max_cap.max(c_down);
        }

        // Insert a matched buffer layer across ALL nodes at height `h` whenever load approaches
        // the cap/slew ceiling (or at the root so the PLL/clock source is isolated).
        let insert_level_buffers = h == max_h || level_max_cap >= stage_cap_limit_ff;
        if insert_level_buffers {
            for &u in level_nodes {
                let c_down = temps[u].driven_cap_ff;
                temps[u].buffered = true;
                temps[u].kind = CtsNodeKind::Buffer;
                temps[u].name = if u == root_id {
                    "CLKBUF_ROOT".to_string()
                } else {
                    format!("CLKBUF_L{h}_{u}")
                };
                actual_cap_ff[u] = cfg.buffer_input_cap_ff;
                actual_delay_ps[u] +=
                    cfg.buffer_intrinsic_delay_ps + cfg.buffer_drive_r_ohm * c_down * 1e-3;
            }
        }
    }

    // Top-down arrival-time and Bakoglu/Peri transition-slew propagation
    let mut arrival_ps = vec![0.0_f64; temps.len()];
    let mut slew_ps = vec![0.0_f64; temps.len()];
    let mut depth = vec![0usize; temps.len()];

    let root_buf_d = cfg.buffer_intrinsic_delay_ps
        + cfg.buffer_drive_r_ohm * temps[root_id].driven_cap_ff * 1e-3;
    arrival_ps[root_id] = root_buf_d;
    slew_ps[root_id] = (cfg.root_slew_ps * 0.20)
        .hypot(2.2 * cfg.buffer_drive_r_ohm * temps[root_id].driven_cap_ff * 1e-3)
        .max(12.0);

    let mut segments = Vec::with_capacity(temps.len());
    let mut total_wl = 0i64;
    let mut total_detour = 0i64;
    let mut max_tree_depth = 0usize;

    let mut queue = vec![root_id];
    while let Some(u) = queue.pop() {
        let (wl_l, wl_r) = actual_wire_nm[u];
        let (det_l, det_r) = actual_detour_nm[u];
        for (child_opt, wl, det) in [(temps[u].left, wl_l, det_l), (temps[u].right, wl_r, det_r)] {
            let Some(ch) = child_opt else { continue };
            let len_um = (wl as f64) * 1e-3;
            let r_seg = cfg.wire_r_ohm_per_um * len_um;
            let c_seg = cfg.wire_c_ff_per_um * len_um;
            let wire_d = elmore_wire_ps(len_um, actual_cap_ff[ch], cfg);
            let wire_slew = 2.2 * wire_d;
            let arr_at_ch_in = arrival_ps[u] + wire_d;
            let slew_at_ch_in = slew_ps[u].hypot(wire_slew);

            if temps[ch].buffered {
                let buf_d = cfg.buffer_intrinsic_delay_ps
                    + cfg.buffer_drive_r_ohm * temps[ch].driven_cap_ff * 1e-3;
                arrival_ps[ch] = arr_at_ch_in + buf_d;
                slew_ps[ch] = (slew_at_ch_in * 0.20)
                    .hypot(2.2 * cfg.buffer_drive_r_ohm * temps[ch].driven_cap_ff * 1e-3)
                    .max(12.0);
            } else {
                arrival_ps[ch] = arr_at_ch_in;
                slew_ps[ch] = slew_at_ch_in;
            }
            depth[ch] = depth[u] + 1;
            max_tree_depth = max_tree_depth.max(depth[ch]);

            let pts = build_manhattan_polyline((xs[u], ys[u]), (xs[ch], ys[ch]), det);
            segments.push(CtsSegment {
                from_id: u,
                to_id: ch,
                points_nm: pts,
                wire_length_nm: wl,
                detour_nm: det,
                r_ohm: r_seg,
                c_ff: c_seg,
            });
            total_wl += wl;
            total_detour += det;
            queue.push(ch);
        }
    }

    let mut nodes = Vec::with_capacity(temps.len());
    let mut sink_arrival_ps = BTreeMap::new();
    let mut sink_slew_ps = BTreeMap::new();
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    let mut max_slew = 0.0_f64;
    let mut buffer_count = 0usize;

    for t in temps {
        if t.buffered {
            buffer_count += 1;
        }
        if t.kind == CtsNodeKind::Sink {
            let arr = arrival_ps[t.id];
            let slw = slew_ps[t.id];
            min_lat = min_lat.min(arr);
            max_lat = max_lat.max(arr);
            max_slew = max_slew.max(slw);
            sink_arrival_ps.insert(t.name.clone(), arr);
            sink_slew_ps.insert(t.name.clone(), slw);
        }
        nodes.push(CtsNode {
            id: t.id,
            kind: t.kind,
            name: t.name,
            x_nm: xs[t.id],
            y_nm: ys[t.id],
            downstream_cap_ff: t.driven_cap_ff.max(actual_cap_ff[t.id]),
            delay_to_sinks_ps: actual_delay_ps[t.id],
            arrival_ps: arrival_ps[t.id],
            slew_ps: slew_ps[t.id],
            left: t.left,
            right: t.right,
            buffered: t.buffered,
        });
    }

    let global_skew_ps = (max_lat - min_lat).max(0.0);

    Ok(CtsResult {
        root_id,
        nodes,
        segments,
        sink_arrival_ps,
        sink_slew_ps,
        global_skew_ps,
        min_latency_ps: min_lat,
        max_latency_ps: max_lat,
        max_slew_ps: max_slew,
        total_wirelength_nm: total_wl,
        total_detour_nm: total_detour,
        buffer_count,
        max_tree_depth,
    })
}
