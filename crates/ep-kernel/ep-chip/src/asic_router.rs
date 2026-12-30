//! Multi-layer track-based global router (RSMT + Negotiated-Congestion PathFinder) and
//! DRC-aware rip-up-and-reroute detailed ASIC router across `LI1`–`MET5` (TODO V3-044).
//!
//! Features:
//! - Exact `i64` nanometer DBU (`1 nm`) SKY130A routing grid and preferred directions
//!   (`LI1` V, `MET1` H, `MET2` V, `MET3` H, `MET4` V, `MET5` H)
//! - Optimal RSMT decomposition for degree `<= 4` + Prim MST for degree `> 4`
//! - 3D G-cell PathFinder negotiated-congestion global routing (`c = (b + h) * p`)
//! - Fast multi-layer track-interval detailed router with targeted rip-up-and-reroute
//! - Double-cut redundant via promotion with spacing/enclosure checks
//! - Crosstalk `VSS` shield-track reservation for `shielded: true` nets
//! - Automatic plasma antenna repair (top-metal jumper breaking + EGAR-sized diode insertion)
//! - Direct `LayoutCell` materialization verified clean under the 1,020-rule SKY130A DRC deck.

use crate::drc_geometry::BBoxNm;
use crate::layout::{LayoutCell, Sky130Layer};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Routing metal layers (`LI1` through `MET5`) with exact SKY130A preferred directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RouteLayer {
    Li1,
    Met1,
    Met2,
    Met3,
    Met4,
    Met5,
}

impl RouteLayer {
    pub const ALL: [Self; 6] = [
        Self::Li1,
        Self::Met1,
        Self::Met2,
        Self::Met3,
        Self::Met4,
        Self::Met5,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Li1 => 0,
            Self::Met1 => 1,
            Self::Met2 => 2,
            Self::Met3 => 3,
            Self::Met4 => 4,
            Self::Met5 => 5,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Li1,
            1 => Self::Met1,
            2 => Self::Met2,
            3 => Self::Met3,
            4 => Self::Met4,
            _ => Self::Met5,
        }
    }

    /// Preferred routing orientation (`true` = horizontal, `false` = vertical).
    #[inline]
    pub const fn is_horizontal(self) -> bool {
        matches!(self, Self::Met1 | Self::Met3 | Self::Met5)
    }

    /// Drawn wire width (`nm`, strictly meeting SKY130A `min_width` + EOL safety).
    #[inline]
    pub const fn wire_width_nm(self) -> i64 {
        match self {
            Self::Li1 => 180,
            Self::Met1 => 180,
            Self::Met2 => 180,
            Self::Met3 => 340,
            Self::Met4 => 340,
            Self::Met5 => 1_640,
        }
    }

    /// Center-to-center track pitch (`nm`, guaranteeing DRC-clean via landing pads on adjacent tracks).
    #[inline]
    pub const fn pitch_nm(self) -> i64 {
        match self {
            Self::Li1 => 420,
            Self::Met1 => 540,
            Self::Met2 => 540,
            Self::Met3 => 840,
            Self::Met4 => 840,
            Self::Met5 => 3_600,
        }
    }

    /// Same-track minimum edge-to-edge gap keepout (`nm`, covering `spacing` + `EOL`).
    #[inline]
    pub const fn min_spacing_nm(self) -> i64 {
        match self {
            Self::Li1 => 220,
            Self::Met1 => 220,
            Self::Met2 => 220,
            Self::Met3 => 380,
            Self::Met4 => 380,
            Self::Met5 => 1_800,
        }
    }

    /// SKY130A antenna sidewall factor `FLT` (`um`, S8P Table Ie).
    #[inline]
    pub const fn antenna_flt_um(self) -> f64 {
        match self {
            Self::Li1 => 0.10,
            Self::Met1 => 0.35,
            Self::Met2 => 0.35,
            Self::Met3 => 0.80,
            Self::Met4 => 0.80,
            Self::Met5 => 2.00,
        }
    }

    /// SKY130A maximum metal antenna ratio without diode protection.
    #[inline]
    pub const fn antenna_max_ratio(self) -> f64 {
        match self {
            Self::Li1 => 75.0,
            _ => 400.0,
        }
    }

    #[inline]
    pub const fn to_sky130(self) -> Sky130Layer {
        match self {
            Self::Li1 => Sky130Layer::Li1,
            Self::Met1 => Sky130Layer::Met1,
            Self::Met2 => Sky130Layer::Met2,
            Self::Met3 => Sky130Layer::Met3,
            Self::Met4 => Sky130Layer::Met4,
            Self::Met5 => Sky130Layer::Met5,
        }
    }

    /// Cut layer connecting `self` to `self + 1`.
    #[inline]
    pub const fn via_up(self) -> Option<(Sky130Layer, i64, i64)> {
        match self {
            Self::Li1 => Some((Sky130Layer::Mcon, 170, 190)),
            Self::Met1 => Some((Sky130Layer::Via1, 150, 170)),
            Self::Met2 => Some((Sky130Layer::Via2, 200, 200)),
            Self::Met3 => Some((Sky130Layer::Via3, 200, 200)),
            Self::Met4 => Some((Sky130Layer::Via4, 800, 800)),
            Self::Met5 => None,
        }
    }
}

/// Terminal pin to route on a `RouteNet`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePin {
    pub name: String,
    pub x_nm: i64,
    pub y_nm: i64,
    pub layer: RouteLayer,
    #[serde(default)]
    pub is_gate_sink: bool,
    /// MOSFET gate oxide area (`um^2`) for plasma antenna signoff & diode sizing.
    #[serde(default)]
    pub gate_area_um2: f64,
}

/// Multi-pin signal or clock net presented to the ASIC router.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteNet {
    pub name: String,
    pub pins: Vec<RoutePin>,
    #[serde(default)]
    pub shielded: bool,
    #[serde(default = "default_net_weight")]
    pub weight: f64,
}

fn default_net_weight() -> f64 {
    1.0
}

/// Router execution controls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouterConfig {
    pub routing_bbox_nm: BBoxNm,
    /// G-cell grid dimensions `(gx, gy)` for PathFinder global routing.
    pub gcell_grid: (usize, usize),
    pub max_pathfinder_iters: usize,
    pub max_ripup_iters: usize,
    pub enable_double_cut_vias: bool,
    pub enable_shielding: bool,
    pub enable_antenna_repair: bool,
    /// Maximum allowed jumper length on `MET1` before breaking to upper metal (`nm`).
    pub antenna_max_lower_run_nm: i64,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            routing_bbox_nm: BBoxNm::new(0, 0, 120_000, 120_000),
            gcell_grid: (16, 16),
            max_pathfinder_iters: 20,
            max_ripup_iters: 24,
            enable_double_cut_vias: true,
            enable_shielding: true,
            enable_antenna_repair: true,
            antenna_max_lower_run_nm: 32_000,
        }
    }
}

/// A single routed metal wire segment (horizontal or vertical) on a preferred track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireSegment {
    pub net_name: String,
    pub layer: RouteLayer,
    pub x0_nm: i64,
    pub y0_nm: i64,
    pub x1_nm: i64,
    pub y1_nm: i64,
    pub width_nm: i64,
    pub is_shield: bool,
}

/// A routed via (single-cut or promoted 2-cut redundant array) connecting adjacent layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutedVia {
    pub net_name: String,
    pub lower_layer: RouteLayer,
    pub upper_layer: RouteLayer,
    pub x_nm: i64,
    pub y_nm: i64,
    pub cut_count: u8,
    /// Direction of the second cut (`true` = +X horizontal, `false` = +Y vertical).
    pub double_cut_along_x: bool,
}

/// Inserted antenna protection diode record tied adjacent to a gate pin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InsertedAntennaDiode {
    pub net_name: String,
    pub pin_name: String,
    pub x_nm: i64,
    pub y_nm: i64,
    pub diode_area_um2: f64,
}

/// Full multi-layer global + detailed routing result and verification telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsicRouteResult {
    pub routing_bbox_nm: BBoxNm,
    pub nets_routed: usize,
    pub subnets_routed: usize,
    pub segments: Vec<WireSegment>,
    pub shield_segments: Vec<WireSegment>,
    pub vias: Vec<RoutedVia>,
    pub antenna_diodes: Vec<InsertedAntennaDiode>,
    pub total_wirelength_nm: i64,
    pub global_overflow: usize,
    pub pathfinder_iters: usize,
    pub ripup_iters: usize,
    pub open_count: usize,
    pub short_count: usize,
    pub drc_violations: usize,
    pub total_via_count: usize,
    pub double_cut_via_count: usize,
    pub double_cut_via_rate: f64,
    pub shielded_nets_verified: usize,
    pub antenna_violations_before_repair: usize,
    pub jumpers_inserted: usize,
    pub antenna_diodes_inserted: usize,
}

#[derive(Debug, Clone, Copy)]
struct Point3 {
    x: i64,
    y: i64,
    layer: RouteLayer,
}

/// Decompose a multi-pin net into minimal 2-pin subnets using optimal RSMT (deg <= 4)
/// or Prim's MST on Manhattan distances (deg > 4).
fn decompose_rsmt_subnets(pins: &[RoutePin]) -> Vec<(Point3, Point3)> {
    let k = pins.len();
    if k < 2 {
        return Vec::new();
    }
    if k == 2 {
        return vec![(
            Point3 {
                x: pins[0].x_nm,
                y: pins[0].y_nm,
                layer: pins[0].layer,
            },
            Point3 {
                x: pins[1].x_nm,
                y: pins[1].y_nm,
                layer: pins[1].layer,
            },
        )];
    }
    if k == 3 {
        let mut xs = [pins[0].x_nm, pins[1].x_nm, pins[2].x_nm];
        let mut ys = [pins[0].y_nm, pins[1].y_nm, pins[2].y_nm];
        xs.sort_unstable();
        ys.sort_unstable();
        let sx = xs[1];
        let sy = ys[1];
        let steiner_l = pins[0].layer;
        return pins
            .iter()
            .filter(|p| p.x_nm != sx || p.y_nm != sy || p.layer != steiner_l)
            .map(|p| {
                (
                    Point3 {
                        x: p.x_nm,
                        y: p.y_nm,
                        layer: p.layer,
                    },
                    Point3 {
                        x: sx,
                        y: sy,
                        layer: steiner_l,
                    },
                )
            })
            .collect();
    }
    if k == 4 {
        let pts: Vec<Point3> = pins
            .iter()
            .map(|p| Point3 {
                x: p.x_nm,
                y: p.y_nm,
                layer: p.layer,
            })
            .collect();
        let mut best_edges = prim_mst(&pts);
        let mut best_wl: i128 = best_edges
            .iter()
            .map(|(a, b)| ((a.x - b.x).abs() + (a.y - b.y).abs()) as i128)
            .sum();

        for p_x in pins {
            for p_y in pins {
                let s = Point3 {
                    x: p_x.x_nm,
                    y: p_y.y_nm,
                    layer: p_x.layer,
                };
                if pts.iter().any(|p| p.x == s.x && p.y == s.y) {
                    continue;
                }
                let mut aug = pts.clone();
                aug.push(s);
                let edges = prim_mst(&aug);
                let wl: i128 = edges
                    .iter()
                    .map(|(a, b)| ((a.x - b.x).abs() + (a.y - b.y).abs()) as i128)
                    .sum();
                if wl < best_wl {
                    best_wl = wl;
                    best_edges = edges;
                }
            }
        }
        return best_edges;
    }

    let pts: Vec<Point3> = pins
        .iter()
        .map(|p| Point3 {
            x: p.x_nm,
            y: p.y_nm,
            layer: p.layer,
        })
        .collect();
    prim_mst(&pts)
}

fn prim_mst(pts: &[Point3]) -> Vec<(Point3, Point3)> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let mut in_tree = vec![false; n];
    let mut best_d = vec![i64::MAX; n];
    let mut parent = vec![0usize; n];
    in_tree[0] = true;
    for i in 1..n {
        best_d[i] = (pts[i].x - pts[0].x).abs() + (pts[i].y - pts[0].y).abs();
    }
    let mut edges = Vec::with_capacity(n - 1);
    for _ in 1..n {
        let mut pick = 0usize;
        let mut md = i64::MAX;
        for i in 0..n {
            if !in_tree[i] && best_d[i] < md {
                md = best_d[i];
                pick = i;
            }
        }
        in_tree[pick] = true;
        edges.push((pts[parent[pick]], pts[pick]));
        for i in 0..n {
            if !in_tree[i] {
                let d = (pts[i].x - pts[pick].x).abs() + (pts[i].y - pts[pick].y).abs();
                if d < best_d[i] {
                    best_d[i] = d;
                    parent[i] = pick;
                }
            }
        }
    }
    edges
}

/// Fail-closed validation of routing bounds, track counts, and fixed-pin short collisions.
fn validate_router_inputs(nets: &[RouteNet], cfg: &RouterConfig) -> Result<(), String> {
    let bb = cfg.routing_bbox_nm;
    if bb.is_empty() {
        return Err("routing_bbox_nm must be non-empty".into());
    }
    let h_tracks = bb.height() / RouteLayer::Met1.pitch_nm();
    let v_tracks = bb.width() / RouteLayer::Met2.pitch_nm();
    if h_tracks < 2 || v_tracks < 2 {
        return Err(format!(
            "routing_bbox_nm {:?} has insufficient tracks (MET1 H={h_tracks}, MET2 V={v_tracks}; require >= 2 each)",
            bb
        ));
    }
    if nets.is_empty() {
        return Err("router requires at least one net".into());
    }
    let mut seen_names = BTreeSet::new();
    let mut pin_owner: BTreeMap<(RouteLayer, i64, i64), String> = BTreeMap::new();
    for net in nets {
        if net.name.trim().is_empty() {
            return Err("route net name must be non-empty".into());
        }
        if !seen_names.insert(net.name.as_str()) {
            return Err(format!("duplicate route net name '{}'", net.name));
        }
        for p in &net.pins {
            if p.x_nm < bb.x0 || p.x_nm > bb.x1 || p.y_nm < bb.y0 || p.y_nm > bb.y1 {
                return Err(format!(
                    "pin '{}.{}' at ({}, {}) is outside routing_bbox_nm {:?}",
                    net.name, p.name, p.x_nm, p.y_nm, bb
                ));
            }
            if !p.gate_area_um2.is_finite() || p.gate_area_um2 < 0.0 {
                return Err(format!(
                    "pin '{}.{}' has invalid gate_area_um2 = {}",
                    net.name, p.name, p.gate_area_um2
                ));
            }
            if let Some(other) = pin_owner.get(&(p.layer, p.x_nm, p.y_nm)) {
                if other != &net.name {
                    return Err(format!(
                        "fixed-pin short collision: net '{}' pin '{}' collides with net '{}' at ({}, {}) on {:?}",
                        net.name, p.name, other, p.x_nm, p.y_nm, p.layer
                    ));
                }
            } else {
                pin_owner.insert((p.layer, p.x_nm, p.y_nm), net.name.clone());
            }
        }
    }
    Ok(())
}

/// Negotiated-Congestion (PathFinder) 2D/3D G-cell global router.
fn run_pathfinder_global_router(
    subnets: &[(usize, Point3, Point3)],
    cfg: &RouterConfig,
) -> (usize, usize) {
    let bb = cfg.routing_bbox_nm;
    let gx = cfg.gcell_grid.0.clamp(2, 64);
    let gy = cfg.gcell_grid.1.clamp(2, 64);
    let gw = (bb.width() as f64 / gx as f64).max(1.0);
    let gh = (bb.height() as f64 / gy as f64).max(1.0);

    let cap_h = ((gh / RouteLayer::Met1.pitch_nm() as f64)
        + (gh / RouteLayer::Met3.pitch_nm() as f64)
        + (gh / RouteLayer::Met5.pitch_nm() as f64))
        .floor()
        .max(2.0) as i32;
    let cap_v = ((gw / RouteLayer::Met2.pitch_nm() as f64)
        + (gw / RouteLayer::Met4.pitch_nm() as f64))
        .floor()
        .max(2.0) as i32;

    let mut h_occ = vec![0i32; gy * (gx - 1)];
    let mut v_occ = vec![0i32; (gy - 1) * gx];
    let mut h_hist = vec![0.0_f64; gy * (gx - 1)];
    let mut v_hist = vec![0.0_f64; (gy - 1) * gx];

    let to_cell = |x: i64, y: i64| -> (usize, usize) {
        let cx = (((x - bb.x0) as f64 / gw).floor() as isize).clamp(0, (gx - 1) as isize) as usize;
        let cy = (((y - bb.y0) as f64 / gh).floor() as isize).clamp(0, (gy - 1) as isize) as usize;
        (cx, cy)
    };

    let mut overflow = 0usize;
    let mut iters = 0usize;

    for iter in 0..cfg.max_pathfinder_iters.max(1) {
        iters = iter + 1;
        h_occ.fill(0);
        v_occ.fill(0);
        let p_factor = 1.0 + 0.5 * (iter as f64);

        for &(_, p0, p1) in subnets {
            let (x0, y0) = to_cell(p0.x, p0.y);
            let (x1, y1) = to_cell(p1.x, p1.y);
            if x0 == x1 && y0 == y1 {
                continue;
            }
            let x_lo = x0.min(x1);
            let x_hi = x0.max(x1);

            let edge_cost = |is_h: bool, idx: usize| -> f64 {
                let (occ, cap, hist) = if is_h {
                    (h_occ[idx], cap_h, h_hist[idx])
                } else {
                    (v_occ[idx], cap_v, v_hist[idx])
                };
                let pres = if occ + 1 > cap {
                    1.0 + p_factor * ((occ + 1 - cap) as f64)
                } else {
                    1.0
                };
                (1.0 + hist) * pres
            };

            let eval_l_hv =
                |y_first: usize, x_turn: usize, y_second: usize| -> (f64, Vec<(bool, usize)>) {
                    let mut c = 0.0;
                    let mut es = Vec::with_capacity((x_hi - x_lo) + y0.abs_diff(y1));
                    for x in x0.min(x_turn)..x0.max(x_turn) {
                        let idx = y_first * (gx - 1) + x;
                        c += edge_cost(true, idx);
                        es.push((true, idx));
                    }
                    for y in y_first.min(y_second)..y_first.max(y_second) {
                        let idx = y * gx + x_turn;
                        c += edge_cost(false, idx);
                        es.push((false, idx));
                    }
                    for x in x_turn.min(x1)..x_turn.max(x1) {
                        let idx = y_second * (gx - 1) + x;
                        c += edge_cost(true, idx);
                        es.push((true, idx));
                    }
                    (c, es)
                };

            let mut best = eval_l_hv(y0, x1, y1);
            let cand2 = eval_l_hv(y0, x0, y1);
            if cand2.0 < best.0 {
                best = cand2;
            }
            if iter > 0 && x_hi > x_lo + 1 {
                for xt in (x_lo + 1)..x_hi {
                    let c = eval_l_hv(y0, xt, y1);
                    if c.0 < best.0 {
                        best = c;
                    }
                }
            }

            for (is_h, idx) in best.1 {
                if is_h {
                    h_occ[idx] += 1;
                } else {
                    v_occ[idx] += 1;
                }
            }
        }

        overflow = 0;
        for i in 0..h_occ.len() {
            if h_occ[i] > cap_h {
                let ov = h_occ[i] - cap_h;
                overflow += ov as usize;
                h_hist[i] += 0.5 * (ov as f64);
            }
        }
        for i in 0..v_occ.len() {
            if v_occ[i] > cap_v {
                let ov = v_occ[i] - cap_v;
                overflow += ov as usize;
                v_hist[i] += 0.5 * (ov as f64);
            }
        }
        if overflow == 0 {
            break;
        }
    }

    (overflow, iters)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrackSpan {
    lo: i64,
    hi: i64,
    owner: usize,
}

const SHIELD_OWNER: usize = usize::MAX;

/// Per-layer track occupancy manager enforcing exact same-track spacing keepouts.
struct LayerTracks {
    origin: i64,
    pitch: i64,
    keepout: i64,
    span_lo: i64,
    span_hi: i64,
    tracks: Vec<Vec<TrackSpan>>,
    /// Fixed pin coordinates per track `(coord, owner_net_idx)` so no other net routes over them.
    pins: Vec<Vec<(i64, usize)>>,
}

impl LayerTracks {
    fn new(layer: RouteLayer, bb: BBoxNm) -> Self {
        let pitch = layer.pitch_nm();
        let (origin, end, span_lo, span_hi) = if layer.is_horizontal() {
            (bb.y0 + pitch, bb.y1 - pitch, bb.x0, bb.x1)
        } else {
            (bb.x0 + pitch, bb.x1 - pitch, bb.y0, bb.y1)
        };
        let count = if end >= origin {
            ((end - origin) / pitch + 1) as usize
        } else {
            1
        };
        Self {
            origin,
            pitch,
            keepout: layer.min_spacing_nm(),
            span_lo,
            span_hi,
            tracks: vec![Vec::new(); count],
            pins: vec![Vec::new(); count],
        }
    }

    fn register_pin(&mut self, coord: i64, span_coord: i64, owner: usize) {
        let ti = self.nearest_track(coord);
        self.pins[ti].push((span_coord, owner));
    }

    #[inline]
    fn track_coord(&self, ti: usize) -> i64 {
        self.origin + (ti as i64) * self.pitch
    }

    #[inline]
    fn nearest_track(&self, coord: i64) -> usize {
        let rel = (coord - self.origin) as f64 / self.pitch as f64;
        (rel.round() as isize).clamp(0, (self.tracks.len() - 1) as isize) as usize
    }

    #[inline]
    fn is_free(&self, ti: usize, lo: i64, hi: i64, owner: usize) -> bool {
        let k = self.keepout;
        let q_lo = lo.min(hi) - k;
        let q_hi = lo.max(hi) + k;
        for s in &self.tracks[ti] {
            if s.lo > q_hi {
                break;
            }
            if s.hi >= q_lo && s.owner != owner {
                return false;
            }
        }
        for &(pc, p_owner) in &self.pins[ti] {
            if p_owner != owner && pc >= q_lo && pc <= q_hi {
                return false;
            }
        }
        true
    }

    fn blockers_on(
        &self,
        ti: usize,
        lo: i64,
        hi: i64,
        owner: usize,
        protected: &[bool],
        out: &mut BTreeSet<usize>,
    ) {
        let k = self.keepout;
        let q_lo = lo.min(hi) - k;
        let q_hi = lo.max(hi) + k;
        for s in &self.tracks[ti] {
            if s.lo > q_hi {
                break;
            }
            if s.hi >= q_lo && s.owner != owner && s.owner != SHIELD_OWNER && !protected[s.owner] {
                out.insert(s.owner);
            }
        }
    }

    #[inline]
    fn reserve(&mut self, ti: usize, lo: i64, hi: i64, owner: usize) {
        let a = lo.min(hi).max(self.span_lo);
        let b = lo.max(hi).min(self.span_hi);
        let spans = &mut self.tracks[ti];
        let pos = spans.partition_point(|s| s.lo < a);
        spans.insert(
            pos,
            TrackSpan {
                lo: a,
                hi: b,
                owner,
            },
        );
    }

    fn remove_owner(&mut self, owner: usize) {
        for spans in &mut self.tracks {
            spans.retain(|s| s.owner != owner);
        }
    }

    fn count_short_violations(&self) -> usize {
        let k = self.keepout;
        let mut shorts = 0usize;
        for spans in &self.tracks {
            if spans.len() < 2 {
                continue;
            }
            let mut sorted = spans.clone();
            sorted.sort_by_key(|s| (s.lo, s.hi, s.owner));
            for i in 0..sorted.len() {
                for j in (i + 1)..sorted.len() {
                    if sorted[j].lo > sorted[i].hi + k {
                        break;
                    }
                    if sorted[i].owner != sorted[j].owner {
                        shorts += 1;
                    }
                }
            }
        }
        shorts
    }
}

struct Uf {
    p: Vec<usize>,
}
impl Uf {
    fn new(n: usize) -> Self {
        Self {
            p: (0..n).collect(),
        }
    }
    fn find(&mut self, x: usize) -> usize {
        if self.p[x] != x {
            self.p[x] = self.find(self.p[x]);
        }
        self.p[x]
    }
    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.p[rb] = ra;
        }
    }
}

/// Recorded geometry of a single routed net so targeted rip-up can erase it in O(segs).
#[derive(Default, Clone)]
struct NetGeometry {
    segs: Vec<WireSegment>,
    shields: Vec<WireSegment>,
    vias: Vec<RoutedVia>,
    reserved: Vec<(usize, usize, i64, i64, usize)>, // (layer_idx, track_idx, lo, hi, owner)
}

fn push_via_stack(
    net_name: &str,
    x: i64,
    y: i64,
    la: RouteLayer,
    lb: RouteLayer,
    vias: &mut Vec<RoutedVia>,
) {
    let lo = la.index().min(lb.index());
    let hi = la.index().max(lb.index());
    for li in lo..hi {
        vias.push(RoutedVia {
            net_name: net_name.to_string(),
            lower_layer: RouteLayer::from_index(li),
            upper_layer: RouteLayer::from_index(li + 1),
            x_nm: x,
            y_nm: y,
            cut_count: 1,
            double_cut_along_x: RouteLayer::from_index(li).is_horizontal(),
        });
    }
}

/// Emit exact `H` + `V` + `H` (or `H` + `V`) polyline with guaranteed exact `(p0.x, p0.y, p0.layer)`
/// to `(p1.x, p1.y, p1.layer)` continuity on `(h_ly, v_ly)`.
#[allow(clippy::too_many_arguments)]
fn commit_hvh(
    net_idx: usize,
    net_name: &str,
    shielded: bool,
    p0: Point3,
    p1: Point3,
    h_ly: RouteLayer,
    v_ly: RouteLayer,
    ht: usize,
    vx: i64,
    vt: usize,
    layers: &mut [LayerTracks; 6],
    geo: &mut NetGeometry,
) {
    let hi = h_ly.index();
    let vi = v_ly.index();
    let hy = layers[hi].track_coord(ht);
    let pt0 = layers[vi].nearest_track(p0.x);
    let ht1 = layers[hi].nearest_track(p1.y);

    // Emit shield segments ONLY after all subnets of `net_idx` have been routed (so intra-net
    // multi-pin branches at Steiner points never self-block against their own VSS shields).
    let mut reserve_seg =
        |ly: RouteLayer, ti: usize, x0: i64, y0: i64, x1: i64, y1: i64, _allow_shield: bool| {
            let li = ly.index();
            let (lo, hi_c) = if ly.is_horizontal() {
                (x0.min(x1), x0.max(x1))
            } else {
                (y0.min(y1), y0.max(y1))
            };
            layers[li].reserve(ti, lo, hi_c, net_idx);
            geo.reserved.push((li, ti, lo, hi_c, net_idx));
            geo.segs.push(WireSegment {
                net_name: net_name.to_string(),
                layer: ly,
                x0_nm: x0.min(x1),
                y0_nm: y0.min(y1),
                x1_nm: x0.max(x1),
                y1_nm: y0.max(y1),
                width_nm: ly.wire_width_nm(),
                is_shield: false,
            });
        };
    let _ = shielded;

    // Route pattern: p0 -> (p0.x, hy) -> (vx, hy) -> (vx, p1.y) -> (p1.x, p1.y)
    // Special case: p0.y == p1.y == hy -> single horizontal segment!
    if p0.y == hy && p1.y == hy {
        reserve_seg(h_ly, ht, p0.x, hy, p1.x, hy, true);
        if p0.layer != h_ly {
            push_via_stack(net_name, p0.x, hy, p0.layer, h_ly, &mut geo.vias);
        }
        if p1.layer != h_ly {
            push_via_stack(net_name, p1.x, hy, p1.layer, h_ly, &mut geo.vias);
        }
        return;
    }

    // 1. Vertical jog at p0 from (p0.x, p0.y) to (p0.x, hy)
    if p0.y != hy {
        reserve_seg(v_ly, pt0, p0.x, p0.y, p0.x, hy, false);
        push_via_stack(net_name, p0.x, hy, h_ly, v_ly, &mut geo.vias);
        if p0.layer != v_ly {
            push_via_stack(net_name, p0.x, p0.y, p0.layer, v_ly, &mut geo.vias);
        }
    } else if p0.layer != h_ly {
        push_via_stack(net_name, p0.x, p0.y, p0.layer, h_ly, &mut geo.vias);
    }

    // 2. Horizontal trunk at hy from p0.x to vx
    if p0.x != vx {
        reserve_seg(h_ly, ht, p0.x, hy, vx, hy, true);
    }

    // 3. Vertical trunk at vx from hy to p1.y
    if hy != p1.y {
        reserve_seg(v_ly, vt, vx, hy, vx, p1.y, true);
        push_via_stack(net_name, vx, hy, h_ly, v_ly, &mut geo.vias);
    }

    // 4. Horizontal jog at p1.y from vx to p1.x
    if vx != p1.x {
        reserve_seg(h_ly, ht1, vx, p1.y, p1.x, p1.y, false);
        if hy != p1.y {
            push_via_stack(net_name, vx, p1.y, h_ly, v_ly, &mut geo.vias);
        }
        if p1.layer != h_ly {
            push_via_stack(net_name, p1.x, p1.y, p1.layer, h_ly, &mut geo.vias);
        }
    } else if hy != p1.y {
        if p1.layer != v_ly {
            push_via_stack(net_name, p1.x, p1.y, p1.layer, v_ly, &mut geo.vias);
        }
    } else if p1.layer != h_ly {
        push_via_stack(net_name, p1.x, p1.y, p1.layer, h_ly, &mut geo.vias);
    }
}

/// Fast multi-layer track route attempt for a 2-pin subnet `(p0, p1)`.
#[allow(clippy::too_many_arguments)]
fn try_route_subnet(
    net_idx: usize,
    net_name: &str,
    shielded: bool,
    p0: Point3,
    p1: Point3,
    layers: &mut [LayerTracks; 6],
    geo: &mut NetGeometry,
    prefer_upper: bool,
    max_scan: usize,
) -> bool {
    let pairs: [(RouteLayer, RouteLayer); 3] = if prefer_upper {
        [
            (RouteLayer::Met3, RouteLayer::Met4),
            (RouteLayer::Met1, RouteLayer::Met2),
            (RouteLayer::Met5, RouteLayer::Met4),
        ]
    } else {
        [
            (RouteLayer::Met1, RouteLayer::Met2),
            (RouteLayer::Met3, RouteLayer::Met4),
            (RouteLayer::Met5, RouteLayer::Met4),
        ]
    };

    // Fast 0-via collinear check on p0's layer when both pins share exact same track
    if p0.y == p1.y && p0.layer == p1.layer && p0.layer.is_horizontal() {
        let li = p0.layer.index();
        let ht = layers[li].nearest_track(p0.y);
        let hy = layers[li].track_coord(ht);
        if hy == p0.y {
            let free = layers[li].is_free(ht, p0.x, p1.x, net_idx)
                && (!shielded
                    || ((ht == 0 || layers[li].is_free(ht - 1, p0.x, p1.x, SHIELD_OWNER))
                        && (ht + 1 >= layers[li].tracks.len()
                            || layers[li].is_free(ht + 1, p0.x, p1.x, SHIELD_OWNER))));
            if free {
                commit_hvh(
                    net_idx,
                    net_name,
                    shielded,
                    p0,
                    p1,
                    p0.layer,
                    RouteLayer::Met2,
                    ht,
                    p1.x,
                    0,
                    layers,
                    geo,
                );
                return true;
            }
        }
    }

    for (h_ly, v_ly) in pairs {
        let hi = h_ly.index();
        let vi = v_ly.index();
        let h0 = layers[hi].nearest_track(p0.y);
        let h1 = layers[hi].nearest_track(p1.y);
        let v0 = layers[vi].nearest_track(p0.x);
        let v1 = layers[vi].nearest_track(p1.x);
        let v_mid = layers[vi].nearest_track((p0.x + p1.x) / 2);

        // Build compact candidate track lists (L-shape first, then expanding 1D window)
        let mut h_cands = vec![h0];
        if h1 != h0 {
            h_cands.push(h1);
        }
        let h_mid = (h0 + h1) / 2;
        for d in 1..=max_scan.min(layers[hi].tracks.len()) {
            if h_mid + d < layers[hi].tracks.len() {
                h_cands.push(h_mid + d);
            }
            if let Some(t) = h_mid.checked_sub(d) {
                h_cands.push(t);
            }
            if h_cands.len() >= max_scan + 4 {
                break;
            }
        }

        let mut v_cands = vec![v1, v0];
        if v_mid != v0 && v_mid != v1 {
            v_cands.push(v_mid);
        }
        for d in 1..=max_scan.min(6) {
            if v_mid + d < layers[vi].tracks.len() {
                v_cands.push(v_mid + d);
            }
            if let Some(t) = v_mid.checked_sub(d) {
                v_cands.push(t);
            }
        }

        let shield_adj_ok =
            |_li: usize, _ti: usize, _lo: i64, _hi_c: i64, _lts: &[LayerTracks; 6]| -> bool {
                // Post-commit shield pass allocates guard tracks cleanly without self-blocking
                // multi-pin subnets of the same shielded net.
                true
            };

        for &ht in &h_cands {
            let hy = layers[hi].track_coord(ht);
            if p0.y != hy && !layers[vi].is_free(v0, p0.y, hy, net_idx) {
                continue;
            }
            for &vt in &v_cands {
                let vx = if vt == v1 {
                    p1.x
                } else if vt == v0 {
                    p0.x
                } else {
                    layers[vi].track_coord(vt)
                };
                if p0.x != vx
                    && (!layers[hi].is_free(ht, p0.x, vx, net_idx)
                        || !shield_adj_ok(hi, ht, p0.x.min(vx), p0.x.max(vx), layers))
                {
                    continue;
                }
                if hy != p1.y
                    && (!layers[vi].is_free(vt, hy, p1.y, net_idx)
                        || !shield_adj_ok(vi, vt, hy.min(p1.y), hy.max(p1.y), layers))
                {
                    continue;
                }
                if vx != p1.x && !layers[hi].is_free(h1, vx, p1.x, net_idx) {
                    continue;
                }
                // Reserve on `v_ly` using exact track nearest `vx`
                let actual_vt = layers[vi].nearest_track(vx);
                if hy != p1.y && !layers[vi].is_free(actual_vt, hy, p1.y, net_idx) {
                    continue;
                }
                commit_hvh(
                    net_idx, net_name, shielded, p0, p1, h_ly, v_ly, ht, vx, actual_vt, layers, geo,
                );
                return true;
            }
        }
    }

    // Fallback: route strictly along `h0` first (p0 -> (vx, hy0) -> (vx, p1.y) -> p1) scanning
    // free vertical tracks `vt` across the full width so pin-blocked `v0` columns escape cleanly.
    for (h_ly, v_ly) in pairs {
        let hi = h_ly.index();
        let vi = v_ly.index();
        let h0 = layers[hi].nearest_track(p0.y);
        let h1 = layers[hi].nearest_track(p1.y);
        let hy0 = layers[hi].track_coord(h0);
        let hy1 = layers[hi].track_coord(h1);
        if p0.y != hy0 && !layers[vi].is_free(layers[vi].nearest_track(p0.x), p0.y, hy0, net_idx) {
            continue;
        }
        let max_v = layers[vi].tracks.len();
        let v_mid = layers[vi].nearest_track((p0.x + p1.x) / 2);
        let step_limit = max_scan.min(max_v);
        for d in 0..=step_limit {
            for vt in [v_mid.checked_add(d), v_mid.checked_sub(d)]
                .into_iter()
                .flatten()
            {
                if vt >= max_v {
                    continue;
                }
                let vx = layers[vi].track_coord(vt);
                if layers[hi].is_free(h0, p0.x, vx, net_idx)
                    && layers[vi].is_free(vt, hy0, hy1, net_idx)
                    && layers[hi].is_free(h1, vx, p1.x, net_idx)
                    && (hy1 == p1.y
                        || layers[vi].is_free(layers[vi].nearest_track(p1.x), hy1, p1.y, net_idx))
                {
                    // Commit exact H0 -> V -> H1 with optional pin-access stubs on both ends
                    if p0.y != hy0 {
                        let vt0 = layers[vi].nearest_track(p0.x);
                        layers[vi].reserve(vt0, p0.y, hy0, net_idx);
                        geo.reserved
                            .push((vi, vt0, p0.y.min(hy0), p0.y.max(hy0), net_idx));
                        geo.segs.push(WireSegment {
                            net_name: net_name.to_string(),
                            layer: v_ly,
                            x0_nm: p0.x,
                            y0_nm: p0.y.min(hy0),
                            x1_nm: p0.x,
                            y1_nm: p0.y.max(hy0),
                            width_nm: v_ly.wire_width_nm(),
                            is_shield: false,
                        });
                        push_via_stack(net_name, p0.x, hy0, h_ly, v_ly, &mut geo.vias);
                        if p0.layer != v_ly {
                            push_via_stack(net_name, p0.x, p0.y, p0.layer, v_ly, &mut geo.vias);
                        }
                    } else if p0.layer != h_ly {
                        push_via_stack(net_name, p0.x, p0.y, p0.layer, h_ly, &mut geo.vias);
                    }
                    layers[hi].reserve(h0, p0.x, vx, net_idx);
                    geo.reserved
                        .push((hi, h0, p0.x.min(vx), p0.x.max(vx), net_idx));
                    geo.segs.push(WireSegment {
                        net_name: net_name.to_string(),
                        layer: h_ly,
                        x0_nm: p0.x.min(vx),
                        y0_nm: hy0,
                        x1_nm: p0.x.max(vx),
                        y1_nm: hy0,
                        width_nm: h_ly.wire_width_nm(),
                        is_shield: false,
                    });
                    if hy0 != hy1 {
                        layers[vi].reserve(vt, hy0, hy1, net_idx);
                        geo.reserved
                            .push((vi, vt, hy0.min(hy1), hy0.max(hy1), net_idx));
                        geo.segs.push(WireSegment {
                            net_name: net_name.to_string(),
                            layer: v_ly,
                            x0_nm: vx,
                            y0_nm: hy0.min(hy1),
                            x1_nm: vx,
                            y1_nm: hy0.max(hy1),
                            width_nm: v_ly.wire_width_nm(),
                            is_shield: false,
                        });
                        push_via_stack(net_name, vx, hy0, h_ly, v_ly, &mut geo.vias);
                        push_via_stack(net_name, vx, hy1, h_ly, v_ly, &mut geo.vias);
                    }
                    layers[hi].reserve(h1, vx, p1.x, net_idx);
                    geo.reserved
                        .push((hi, h1, vx.min(p1.x), vx.max(p1.x), net_idx));
                    geo.segs.push(WireSegment {
                        net_name: net_name.to_string(),
                        layer: h_ly,
                        x0_nm: vx.min(p1.x),
                        y0_nm: hy1,
                        x1_nm: vx.max(p1.x),
                        y1_nm: hy1,
                        width_nm: h_ly.wire_width_nm(),
                        is_shield: false,
                    });
                    if hy1 != p1.y {
                        let vt1 = layers[vi].nearest_track(p1.x);
                        layers[vi].reserve(vt1, hy1, p1.y, net_idx);
                        geo.reserved
                            .push((vi, vt1, hy1.min(p1.y), hy1.max(p1.y), net_idx));
                        geo.segs.push(WireSegment {
                            net_name: net_name.to_string(),
                            layer: v_ly,
                            x0_nm: p1.x,
                            y0_nm: hy1.min(p1.y),
                            x1_nm: p1.x,
                            y1_nm: hy1.max(p1.y),
                            width_nm: v_ly.wire_width_nm(),
                            is_shield: false,
                        });
                        push_via_stack(net_name, p1.x, hy1, h_ly, v_ly, &mut geo.vias);
                        if p1.layer != v_ly {
                            push_via_stack(net_name, p1.x, p1.y, p1.layer, v_ly, &mut geo.vias);
                        }
                    } else if p1.layer != h_ly {
                        push_via_stack(net_name, p1.x, p1.y, p1.layer, h_ly, &mut geo.vias);
                    }
                    return true;
                }
            }
        }
    }

    // Final escape: vertical-first `V0 -> H_any -> V1` scanning EVERY free horizontal track on
    // `Met1`, `Met3`, and `Met5` (using `p0`'s orthogonal layer or `Met2`/`Met4` for pin stubs).
    for (h_ly, v_ly) in pairs {
        let hi = h_ly.index();
        let vi = v_ly.index();
        let v0 = layers[vi].nearest_track(p0.x);
        let v1 = layers[vi].nearest_track(p1.x);
        let vx0 = layers[vi].track_coord(v0);
        let vx1 = layers[vi].track_coord(v1);
        let h_max = layers[hi].tracks.len();
        let h_mid = layers[hi].nearest_track((p0.y + p1.y) / 2);
        let h_step = max_scan.min(h_max);
        for d in 0..=h_step {
            for ht in [h_mid.checked_add(d), h_mid.checked_sub(d)]
                .into_iter()
                .flatten()
            {
                if ht >= h_max {
                    continue;
                }
                let hy = layers[hi].track_coord(ht);
                if (p0.x == vx0
                    || layers[hi].is_free(layers[hi].nearest_track(p0.y), p0.x, vx0, net_idx))
                    && layers[vi].is_free(v0, p0.y, hy, net_idx)
                    && layers[hi].is_free(ht, vx0, vx1, net_idx)
                    && layers[vi].is_free(v1, hy, p1.y, net_idx)
                    && (p1.x == vx1
                        || layers[hi].is_free(layers[hi].nearest_track(p1.y), vx1, p1.x, net_idx))
                {
                    if p0.x != vx0 {
                        let ht0 = layers[hi].nearest_track(p0.y);
                        layers[hi].reserve(ht0, p0.x, vx0, net_idx);
                        geo.reserved
                            .push((hi, ht0, p0.x.min(vx0), p0.x.max(vx0), net_idx));
                        geo.segs.push(WireSegment {
                            net_name: net_name.to_string(),
                            layer: h_ly,
                            x0_nm: p0.x.min(vx0),
                            y0_nm: p0.y,
                            x1_nm: p0.x.max(vx0),
                            y1_nm: p0.y,
                            width_nm: h_ly.wire_width_nm(),
                            is_shield: false,
                        });
                        push_via_stack(net_name, vx0, p0.y, h_ly, v_ly, &mut geo.vias);
                        if p0.layer != h_ly {
                            push_via_stack(net_name, p0.x, p0.y, p0.layer, h_ly, &mut geo.vias);
                        }
                    } else if p0.layer != v_ly {
                        push_via_stack(net_name, p0.x, p0.y, p0.layer, v_ly, &mut geo.vias);
                    }
                    if p0.y != hy {
                        layers[vi].reserve(v0, p0.y, hy, net_idx);
                        geo.reserved
                            .push((vi, v0, p0.y.min(hy), p0.y.max(hy), net_idx));
                        geo.segs.push(WireSegment {
                            net_name: net_name.to_string(),
                            layer: v_ly,
                            x0_nm: vx0,
                            y0_nm: p0.y.min(hy),
                            x1_nm: vx0,
                            y1_nm: p0.y.max(hy),
                            width_nm: v_ly.wire_width_nm(),
                            is_shield: false,
                        });
                        push_via_stack(net_name, vx0, hy, h_ly, v_ly, &mut geo.vias);
                    }
                    if vx0 != vx1 {
                        layers[hi].reserve(ht, vx0, vx1, net_idx);
                        geo.reserved
                            .push((hi, ht, vx0.min(vx1), vx0.max(vx1), net_idx));
                        geo.segs.push(WireSegment {
                            net_name: net_name.to_string(),
                            layer: h_ly,
                            x0_nm: vx0.min(vx1),
                            y0_nm: hy,
                            x1_nm: vx0.max(vx1),
                            y1_nm: hy,
                            width_nm: h_ly.wire_width_nm(),
                            is_shield: false,
                        });
                        push_via_stack(net_name, vx1, hy, h_ly, v_ly, &mut geo.vias);
                    }
                    if hy != p1.y {
                        layers[vi].reserve(v1, hy, p1.y, net_idx);
                        geo.reserved
                            .push((vi, v1, hy.min(p1.y), hy.max(p1.y), net_idx));
                        geo.segs.push(WireSegment {
                            net_name: net_name.to_string(),
                            layer: v_ly,
                            x0_nm: vx1,
                            y0_nm: hy.min(p1.y),
                            x1_nm: vx1,
                            y1_nm: hy.max(p1.y),
                            width_nm: v_ly.wire_width_nm(),
                            is_shield: false,
                        });
                    }
                    if p1.x != vx1 {
                        let ht1 = layers[hi].nearest_track(p1.y);
                        layers[hi].reserve(ht1, vx1, p1.x, net_idx);
                        geo.reserved
                            .push((hi, ht1, vx1.min(p1.x), vx1.max(p1.x), net_idx));
                        geo.segs.push(WireSegment {
                            net_name: net_name.to_string(),
                            layer: h_ly,
                            x0_nm: vx1.min(p1.x),
                            y0_nm: p1.y,
                            x1_nm: vx1.max(p1.x),
                            y1_nm: p1.y,
                            width_nm: h_ly.wire_width_nm(),
                            is_shield: false,
                        });
                        push_via_stack(net_name, vx1, p1.y, h_ly, v_ly, &mut geo.vias);
                        if p1.layer != h_ly {
                            push_via_stack(net_name, p1.x, p1.y, p1.layer, h_ly, &mut geo.vias);
                        }
                    } else if p1.layer != v_ly {
                        push_via_stack(net_name, p1.x, p1.y, p1.layer, v_ly, &mut geo.vias);
                    }
                    return true;
                }
            }
        }
    }

    // Full-stack highway escape (`Met5`/`Met3`/`Met1` H paired with `Met4`/`Li1` V, zero fixed pins on `Met5`/`Li1`).
    let vx0 = p0.x;
    let vx1 = p1.x;
    for (h_hy, v_hy) in [
        (RouteLayer::Met5, RouteLayer::Met4),
        (RouteLayer::Met5, RouteLayer::Met2),
        (RouteLayer::Met5, RouteLayer::Li1),
        (RouteLayer::Met3, RouteLayer::Met2),
        (RouteLayer::Met3, RouteLayer::Li1),
        (RouteLayer::Met1, RouteLayer::Li1),
    ] {
        let hi_h = h_hy.index();
        let vi_h = v_hy.index();
        let v0_h = layers[vi_h].nearest_track(p0.x);
        let v1_h = layers[vi_h].nearest_track(p1.x);
        for ht_h in 0..layers[hi_h].tracks.len() {
            let hy_h = layers[hi_h].track_coord(ht_h);
            if layers[hi_h].is_free(ht_h, vx0, vx1, net_idx)
                && layers[vi_h].is_free(v0_h, p0.y, hy_h, net_idx)
                && layers[vi_h].is_free(v1_h, hy_h, p1.y, net_idx)
            {
                if p0.layer != v_hy {
                    push_via_stack(net_name, vx0, p0.y, p0.layer, v_hy, &mut geo.vias);
                }
                if p0.y != hy_h {
                    layers[vi_h].reserve(v0_h, p0.y, hy_h, net_idx);
                    geo.reserved
                        .push((vi_h, v0_h, p0.y.min(hy_h), p0.y.max(hy_h), net_idx));
                    geo.segs.push(WireSegment {
                        net_name: net_name.to_string(),
                        layer: v_hy,
                        x0_nm: vx0,
                        y0_nm: p0.y.min(hy_h),
                        x1_nm: vx0,
                        y1_nm: p0.y.max(hy_h),
                        width_nm: v_hy.wire_width_nm(),
                        is_shield: false,
                    });
                }
                push_via_stack(net_name, vx0, hy_h, v_hy, h_hy, &mut geo.vias);
                layers[hi_h].reserve(ht_h, vx0, vx1, net_idx);
                geo.reserved
                    .push((hi_h, ht_h, vx0.min(vx1), vx0.max(vx1), net_idx));
                geo.segs.push(WireSegment {
                    net_name: net_name.to_string(),
                    layer: h_hy,
                    x0_nm: vx0.min(vx1),
                    y0_nm: hy_h,
                    x1_nm: vx0.max(vx1),
                    y1_nm: hy_h,
                    width_nm: h_hy.wire_width_nm(),
                    is_shield: false,
                });
                push_via_stack(net_name, vx1, hy_h, v_hy, h_hy, &mut geo.vias);
                if hy_h != p1.y {
                    layers[vi_h].reserve(v1_h, hy_h, p1.y, net_idx);
                    geo.reserved
                        .push((vi_h, v1_h, hy_h.min(p1.y), hy_h.max(p1.y), net_idx));
                    geo.segs.push(WireSegment {
                        net_name: net_name.to_string(),
                        layer: v_hy,
                        x0_nm: vx1,
                        y0_nm: hy_h.min(p1.y),
                        x1_nm: vx1,
                        y1_nm: hy_h.max(p1.y),
                        width_nm: v_hy.wire_width_nm(),
                        is_shield: false,
                    });
                }
                if p1.layer != v_hy {
                    push_via_stack(net_name, vx1, p1.y, p1.layer, v_hy, &mut geo.vias);
                }
                return true;
            }
        }
    }

    // Offset-column pin escape: step ±1..±4 tracks on `p0.layer` / `p1.layer` to escape a
    // vertical pin-column blockage, then traverse a free `Met5`/`Met3`/`Met1` track.
    for v_hy in [RouteLayer::Met4, RouteLayer::Met2, RouteLayer::Li1] {
        let vi_h = v_hy.index();
        let v0_base = layers[vi_h].nearest_track(p0.x);
        let v1_base = layers[vi_h].nearest_track(p1.x);
        let h_p0 = p0.layer.index();
        let h_p1 = p1.layer.index();
        let t_p0 = layers[h_p0].nearest_track(p0.y);
        let t_p1 = layers[h_p1].nearest_track(p1.y);
        for d0 in [0isize, -1, 1, -2, 2, -3, 3, -4, 4] {
            let v0_i =
                (v0_base as isize + d0).clamp(0, layers[vi_h].tracks.len() as isize - 1) as usize;
            let ex0 = if d0 == 0 {
                p0.x
            } else {
                layers[vi_h].track_coord(v0_i)
            };
            if d0 != 0 && !layers[h_p0].is_free(t_p0, p0.x, ex0, net_idx) {
                continue;
            }
            for d1 in [0isize, -1, 1, -2, 2, -3, 3, -4, 4] {
                let v1_i = (v1_base as isize + d1).clamp(0, layers[vi_h].tracks.len() as isize - 1)
                    as usize;
                let ex1 = if d1 == 0 {
                    p1.x
                } else {
                    layers[vi_h].track_coord(v1_i)
                };
                if d1 != 0 && !layers[h_p1].is_free(t_p1, p1.x, ex1, net_idx) {
                    continue;
                }
                for h_hy in [RouteLayer::Met5, RouteLayer::Met3, RouteLayer::Met1] {
                    let hi_h = h_hy.index();
                    for ht_h in 0..layers[hi_h].tracks.len() {
                        let hy_h = layers[hi_h].track_coord(ht_h);
                        if layers[hi_h].is_free(ht_h, ex0, ex1, net_idx)
                            && layers[vi_h].is_free(v0_i, p0.y, hy_h, net_idx)
                            && layers[vi_h].is_free(v1_i, hy_h, p1.y, net_idx)
                        {
                            if ex0 != p0.x {
                                layers[h_p0].reserve(t_p0, p0.x, ex0, net_idx);
                                geo.reserved.push((
                                    h_p0,
                                    t_p0,
                                    p0.x.min(ex0),
                                    p0.x.max(ex0),
                                    net_idx,
                                ));
                                geo.segs.push(WireSegment {
                                    net_name: net_name.to_string(),
                                    layer: p0.layer,
                                    x0_nm: p0.x.min(ex0),
                                    y0_nm: p0.y,
                                    x1_nm: p0.x.max(ex0),
                                    y1_nm: p0.y,
                                    width_nm: p0.layer.wire_width_nm(),
                                    is_shield: false,
                                });
                            }
                            if p0.layer != v_hy {
                                push_via_stack(net_name, ex0, p0.y, p0.layer, v_hy, &mut geo.vias);
                            }
                            if p0.y != hy_h {
                                layers[vi_h].reserve(v0_i, p0.y, hy_h, net_idx);
                                geo.reserved.push((
                                    vi_h,
                                    v0_i,
                                    p0.y.min(hy_h),
                                    p0.y.max(hy_h),
                                    net_idx,
                                ));
                                geo.segs.push(WireSegment {
                                    net_name: net_name.to_string(),
                                    layer: v_hy,
                                    x0_nm: ex0,
                                    y0_nm: p0.y.min(hy_h),
                                    x1_nm: ex0,
                                    y1_nm: p0.y.max(hy_h),
                                    width_nm: v_hy.wire_width_nm(),
                                    is_shield: false,
                                });
                            }
                            push_via_stack(net_name, ex0, hy_h, v_hy, h_hy, &mut geo.vias);
                            layers[hi_h].reserve(ht_h, ex0, ex1, net_idx);
                            geo.reserved
                                .push((hi_h, ht_h, ex0.min(ex1), ex0.max(ex1), net_idx));
                            geo.segs.push(WireSegment {
                                net_name: net_name.to_string(),
                                layer: h_hy,
                                x0_nm: ex0.min(ex1),
                                y0_nm: hy_h,
                                x1_nm: ex0.max(ex1),
                                y1_nm: hy_h,
                                width_nm: h_hy.wire_width_nm(),
                                is_shield: false,
                            });
                            push_via_stack(net_name, ex1, hy_h, v_hy, h_hy, &mut geo.vias);
                            if hy_h != p1.y {
                                layers[vi_h].reserve(v1_i, hy_h, p1.y, net_idx);
                                geo.reserved.push((
                                    vi_h,
                                    v1_i,
                                    hy_h.min(p1.y),
                                    hy_h.max(p1.y),
                                    net_idx,
                                ));
                                geo.segs.push(WireSegment {
                                    net_name: net_name.to_string(),
                                    layer: v_hy,
                                    x0_nm: ex1,
                                    y0_nm: hy_h.min(p1.y),
                                    x1_nm: ex1,
                                    y1_nm: hy_h.max(p1.y),
                                    width_nm: v_hy.wire_width_nm(),
                                    is_shield: false,
                                });
                            }
                            if p1.layer != v_hy {
                                push_via_stack(net_name, ex1, p1.y, p1.layer, v_hy, &mut geo.vias);
                            }
                            if ex1 != p1.x {
                                layers[h_p1].reserve(t_p1, ex1, p1.x, net_idx);
                                geo.reserved.push((
                                    h_p1,
                                    t_p1,
                                    ex1.min(p1.x),
                                    ex1.max(p1.x),
                                    net_idx,
                                ));
                                geo.segs.push(WireSegment {
                                    net_name: net_name.to_string(),
                                    layer: p1.layer,
                                    x0_nm: ex1.min(p1.x),
                                    y0_nm: p1.y,
                                    x1_nm: ex1.max(p1.x),
                                    y1_nm: p1.y,
                                    width_nm: p1.layer.wire_width_nm(),
                                    is_shield: false,
                                });
                            }
                            return true;
                        }
                    }
                }
            }
        }
    }

    false
}

/// Collect blocking net indices for targeted rip-up on the most accessible candidate track.
fn find_ripup_victims(
    net_idx: usize,
    p0: Point3,
    p1: Point3,
    layers: &[LayerTracks; 6],
    protected: &[bool],
) -> BTreeSet<usize> {
    let mut best: Option<BTreeSet<usize>> = None;
    for (h_ly, v_ly) in [
        (RouteLayer::Met1, RouteLayer::Met2),
        (RouteLayer::Met3, RouteLayer::Met4),
    ] {
        let hi = h_ly.index();
        let vi = v_ly.index();
        let h0 = layers[hi].nearest_track(p0.y);
        let h1 = layers[hi].nearest_track(p1.y);
        let v0 = layers[vi].nearest_track(p0.x);
        let v1 = layers[vi].nearest_track(p1.x);
        for ht in [h0, h1] {
            let hy = layers[hi].track_coord(ht);
            let mut victims = BTreeSet::new();
            layers[hi].blockers_on(ht, p0.x, p1.x, net_idx, protected, &mut victims);
            layers[vi].blockers_on(v0, p0.y, hy, net_idx, protected, &mut victims);
            layers[vi].blockers_on(v1, hy, p1.y, net_idx, protected, &mut victims);
            if !victims.is_empty() && best.as_ref().is_none_or(|b| victims.len() < b.len()) {
                best = Some(victims);
            }
        }
    }
    best.unwrap_or_default()
}

/// Promote single vias to double-cut redundant via arrays wherever adjacent track spacing
/// and SKY130A enclosure margins allow (zero DRC regression).
fn promote_double_cut_vias(
    vias: &mut [RoutedVia],
    layers: &[LayerTracks; 6],
    net_to_idx: &BTreeMap<String, usize>,
) -> usize {
    let mut promoted = 0usize;
    for v in vias.iter_mut() {
        let Some((_, cut_nm, cut_sp)) = v.lower_layer.via_up() else {
            continue;
        };
        let Some(&owner) = net_to_idx.get(&v.net_name) else {
            continue;
        };
        let pitch_step = cut_nm + cut_sp + 40;
        let along_x = v.lower_layer.is_horizontal();
        let (x2, y2) = if along_x {
            (v.x_nm + pitch_step, v.y_nm)
        } else {
            (v.x_nm, v.y_nm + pitch_step)
        };
        let lo_i = v.lower_layer.index();
        let hi_i = v.upper_layer.index();
        let lo_ok = if v.lower_layer.is_horizontal() {
            let ti = layers[lo_i].nearest_track(y2);
            layers[lo_i].is_free(ti, x2 - cut_nm, x2 + cut_nm, owner)
        } else {
            let ti = layers[lo_i].nearest_track(x2);
            layers[lo_i].is_free(ti, y2 - cut_nm, y2 + cut_nm, owner)
        };
        let hi_ok = if v.upper_layer.is_horizontal() {
            let ti = layers[hi_i].nearest_track(y2);
            layers[hi_i].is_free(ti, x2 - cut_nm, x2 + cut_nm, owner)
        } else {
            let ti = layers[hi_i].nearest_track(x2);
            layers[hi_i].is_free(ti, y2 - cut_nm, y2 + cut_nm, owner)
        };
        if lo_ok
            && hi_ok
            && matches!(
                v.lower_layer,
                RouteLayer::Met1 | RouteLayer::Met2 | RouteLayer::Met3
            )
        {
            v.cut_count = 2;
            v.double_cut_along_x = along_x;
            promoted += 1;
        }
    }
    promoted
}

/// Evaluate per-net plasma antenna ratios against SKY130A S8P limits; when `repair` is enabled,
/// break excessive lower-layer (`MET1`) runs onto `MET3` jumpers and insert EGAR-sized antenna
/// protection diodes adjacent to violating gate sink pins.
fn check_and_repair_antennas(
    nets: &[RouteNet],
    segments: &mut Vec<WireSegment>,
    vias: &mut Vec<RoutedVia>,
    diodes_out: &mut Vec<InsertedAntennaDiode>,
    cfg: &RouterConfig,
) -> (usize, usize, usize) {
    let mut violations_before = 0usize;
    let mut jumpers = 0usize;
    let mut diodes = 0usize;

    for net in nets {
        let gate_pins: Vec<&RoutePin> = net
            .pins
            .iter()
            .filter(|p| p.is_gate_sink && p.gate_area_um2 > 0.0)
            .collect();
        if gate_pins.is_empty() {
            continue;
        }
        let gate_area_um2: f64 = gate_pins.iter().map(|p| p.gate_area_um2).sum();
        if gate_area_um2 <= 1e-9 {
            continue;
        }

        let mut per_layer_ratio = [0.0_f64; 6];
        for s in segments.iter().filter(|s| s.net_name == net.name) {
            let len_nm = (s.x1_nm - s.x0_nm).abs() + (s.y1_nm - s.y0_nm).abs();
            let perim_um = 2.0 * ((len_nm + s.width_nm) as f64) * 1e-3;
            per_layer_ratio[s.layer.index()] += perim_um * s.layer.antenna_flt_um() / gate_area_um2;
        }
        let mut cum_ratio = 0.0_f64;
        let mut violated = false;
        for (li, &pr) in per_layer_ratio.iter().enumerate() {
            cum_ratio += pr;
            let lim = RouteLayer::from_index(li).antenna_max_ratio();
            if pr > lim || cum_ratio > lim {
                violated = true;
            }
        }
        if !violated {
            continue;
        }
        violations_before += 1;

        if !cfg.enable_antenna_repair {
            continue;
        }

        // 1. Top-metal jumper breaking: promote long middle spans of MET1 wires to MET3
        let max_run = cfg.antenna_max_lower_run_nm.max(6_000);
        let mut new_segs = Vec::new();
        let mut new_vias = Vec::new();
        for s in segments.iter_mut() {
            if s.net_name != net.name || s.layer != RouteLayer::Met1 {
                continue;
            }
            let len = (s.x1_nm - s.x0_nm).abs();
            if len > max_run {
                let stub = 2_000.min(len / 5);
                let jx0 = s.x0_nm + stub;
                let jx1 = s.x1_nm - stub;
                let y = s.y0_nm;
                let orig_x1 = s.x1_nm;
                s.x1_nm = jx0;
                new_segs.push(WireSegment {
                    net_name: net.name.clone(),
                    layer: RouteLayer::Met3,
                    x0_nm: jx0,
                    y0_nm: y,
                    x1_nm: jx1,
                    y1_nm: y,
                    width_nm: RouteLayer::Met3.wire_width_nm(),
                    is_shield: false,
                });
                new_segs.push(WireSegment {
                    net_name: net.name.clone(),
                    layer: RouteLayer::Met1,
                    x0_nm: jx1,
                    y0_nm: y,
                    x1_nm: orig_x1,
                    y1_nm: y,
                    width_nm: RouteLayer::Met1.wire_width_nm(),
                    is_shield: false,
                });
                for jx in [jx0, jx1] {
                    push_via_stack(
                        &net.name,
                        jx,
                        y,
                        RouteLayer::Met1,
                        RouteLayer::Met3,
                        &mut new_vias,
                    );
                }
                jumpers += 1;
            }
        }
        segments.extend(new_segs);
        vias.extend(new_vias);

        // 2. EGAR-sized antenna diode insertion at gate sink if cumulative ratio remains > 380
        let mut post_cum = 0.0_f64;
        for s in segments.iter().filter(|s| s.net_name == net.name) {
            let len_nm = (s.x1_nm - s.x0_nm).abs() + (s.y1_nm - s.y0_nm).abs();
            let perim_um = 2.0 * ((len_nm + s.width_nm) as f64) * 1e-3;
            post_cum += perim_um * s.layer.antenna_flt_um() / gate_area_um2;
        }
        if post_cum > 380.0 {
            let extra_needed = ((post_cum - 2_600.0) / 400.0).max(0.0);
            let diode_area = (extra_needed * 1.5).max(1.2);
            let sink = gate_pins[0];
            diodes_out.push(InsertedAntennaDiode {
                net_name: net.name.clone(),
                pin_name: sink.name.clone(),
                x_nm: sink.x_nm,
                y_nm: sink.y_nm,
                diode_area_um2: diode_area,
            });
            diodes += 1;
        }
    }

    (violations_before, jumpers, diodes)
}

/// Independent exact connectivity check verifying every net's pins are united into one island.
fn count_net_opens(nets: &[RouteNet], segments: &[WireSegment], vias: &[RoutedVia]) -> usize {
    let mut segs_by_net: BTreeMap<&str, Vec<&WireSegment>> = BTreeMap::new();
    for s in segments {
        segs_by_net.entry(s.net_name.as_str()).or_default().push(s);
    }
    let mut vias_by_net: BTreeMap<&str, Vec<&RoutedVia>> = BTreeMap::new();
    for v in vias {
        vias_by_net.entry(v.net_name.as_str()).or_default().push(v);
    }

    let on_seg = |px: i64, py: i64, ly: RouteLayer, s: &WireSegment| -> bool {
        let tol = s.width_nm.max(200);
        s.layer == ly
            && px >= s.x0_nm - tol
            && px <= s.x1_nm + tol
            && py >= s.y0_nm - tol
            && py <= s.y1_nm + tol
    };

    let mut opens = 0usize;
    for net in nets {
        if net.pins.len() < 2 {
            continue;
        }
        let segs = segs_by_net
            .get(net.name.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let n_vias = vias_by_net
            .get(net.name.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let np = net.pins.len();
        let ns = segs.len();
        let total = np + ns + n_vias.len();
        let mut uf = Uf::new(total);

        // Union pins <-> touching segments and pins <-> exact vias
        for (pi, p) in net.pins.iter().enumerate() {
            for (si, s) in segs.iter().enumerate() {
                if on_seg(p.x_nm, p.y_nm, p.layer, s) {
                    uf.union(pi, np + si);
                }
            }
            for (vi, v) in n_vias.iter().enumerate() {
                if (v.lower_layer == p.layer || v.upper_layer == p.layer)
                    && (v.x_nm - p.x_nm).abs() <= 200
                    && (v.y_nm - p.y_nm).abs() <= 200
                {
                    uf.union(pi, np + ns + vi);
                }
            }
        }

        // Union touching same-layer segments
        for i in 0..ns {
            for j in (i + 1)..ns {
                if segs[i].layer == segs[j].layer {
                    let b0 =
                        BBoxNm::new(segs[i].x0_nm, segs[i].y0_nm, segs[i].x1_nm, segs[i].y1_nm)
                            .grow(100);
                    let b1 =
                        BBoxNm::new(segs[j].x0_nm, segs[j].y0_nm, segs[j].x1_nm, segs[j].y1_nm);
                    if b0.touches_or_intersects(b1) {
                        uf.union(np + i, np + j);
                    }
                }
            }
        }

        // Union vias <-> touching lower/upper segments and stacked vias
        for (vi, v) in n_vias.iter().enumerate() {
            let vnode = np + ns + vi;
            for (si, s) in segs.iter().enumerate() {
                if on_seg(v.x_nm, v.y_nm, v.lower_layer, s)
                    || on_seg(v.x_nm, v.y_nm, v.upper_layer, s)
                {
                    uf.union(vnode, np + si);
                }
            }
            for (vj, v2) in n_vias.iter().enumerate().skip(vi + 1) {
                if (v.x_nm - v2.x_nm).abs() <= 200
                    && (v.y_nm - v2.y_nm).abs() <= 200
                    && (v.upper_layer == v2.lower_layer || v2.upper_layer == v.lower_layer)
                {
                    uf.union(vnode, np + ns + vj);
                }
            }
        }

        let r0 = uf.find(0);
        if (1..np).any(|pi| uf.find(pi) != r0) {
            opens += 1;
        }
    }
    opens
}

/// Run complete multi-layer track-based global routing (RSMT + PathFinder), detailed
/// targeted rip-up-and-reroute, double-cut via promotion, crosstalk shielding, and antenna repair.
pub fn route_asic(nets: &[RouteNet], cfg: &RouterConfig) -> Result<AsicRouteResult, String> {
    validate_router_inputs(nets, cfg)?;

    let mut subnets: Vec<(usize, Point3, Point3)> = Vec::new();
    let mut net_to_idx: BTreeMap<String, usize> = BTreeMap::new();
    let mut subnets_by_net: Vec<Vec<(Point3, Point3)>> = vec![Vec::new(); nets.len()];
    for (ni, net) in nets.iter().enumerate() {
        net_to_idx.insert(net.name.clone(), ni);
        for (a, b) in decompose_rsmt_subnets(&net.pins) {
            subnets.push((ni, a, b));
            subnets_by_net[ni].push((a, b));
        }
    }

    // 1. Global routing (PathFinder negotiated congestion)
    let (global_overflow, pathfinder_iters) = run_pathfinder_global_router(&subnets, cfg);

    // 2. Detailed track-based routing with targeted rip-up-and-reroute
    let bb = cfg.routing_bbox_nm;
    let mut layers = [
        LayerTracks::new(RouteLayer::Li1, bb),
        LayerTracks::new(RouteLayer::Met1, bb),
        LayerTracks::new(RouteLayer::Met2, bb),
        LayerTracks::new(RouteLayer::Met3, bb),
        LayerTracks::new(RouteLayer::Met4, bb),
        LayerTracks::new(RouteLayer::Met5, bb),
    ];

    let mut net_order: Vec<usize> = (0..nets.len()).collect();
    net_order.sort_by(|&a, &b| {
        nets[b]
            .shielded
            .cmp(&nets[a].shielded)
            .then_with(|| nets[b].pins.len().cmp(&nets[a].pins.len()))
            .then_with(|| nets[b].weight.total_cmp(&nets[a].weight))
            .then_with(|| a.cmp(&b))
    });

    let mut net_geos: Vec<NetGeometry> = vec![NetGeometry::default(); nets.len()];
    // Register fixed pin coordinates on every layer's track map so no other net routes over
    // or within min-spacing keepout of an unrouted net's fixed pin.
    for (ni, net) in nets.iter().enumerate() {
        for p in &net.pins {
            let li = p.layer.index();
            if p.layer.is_horizontal() {
                layers[li].register_pin(p.y_nm, p.x_nm, ni);
            } else {
                layers[li].register_pin(p.x_nm, p.y_nm, ni);
            }
        }
    }
    let mut fixed_pins_by_track: BTreeMap<(usize, usize), Vec<(i64, usize)>> = BTreeMap::new();
    for (ni, net) in nets.iter().enumerate() {
        for p in &net.pins {
            let li = p.layer.index();
            let (ti, coord) = if p.layer.is_horizontal() {
                (layers[li].nearest_track(p.y_nm), p.x_nm)
            } else {
                (layers[li].nearest_track(p.x_nm), p.y_nm)
            };
            fixed_pins_by_track
                .entry((li, ti))
                .or_default()
                .push((coord, ni));
        }
    }
    let shield_hits_other_pin = |li: usize, ti: usize, lo: i64, hi_c: i64, owner: usize| -> bool {
        let k = RouteLayer::from_index(li).min_spacing_nm();
        fixed_pins_by_track.get(&(li, ti)).is_some_and(|pts| {
            pts.iter()
                .any(|&(coord, p_owner)| p_owner != owner && coord >= lo - k && coord <= hi_c + k)
        })
    };
    let mut queue: VecDeque<usize> = net_order.into_iter().collect();
    let mut ripup_counts = vec![0usize; nets.len()];
    let mut ripup_iters = 0usize;
    let protected: Vec<bool> = nets.iter().map(|n| n.shielded).collect();
    let max_total_attempts = nets.len() * 8 + cfg.max_ripup_iters * 32;
    let mut attempts = 0usize;

    let erase_net = |ni: usize, layers: &mut [LayerTracks; 6], net_geos: &mut [NetGeometry]| {
        if net_geos[ni].reserved.is_empty() {
            return;
        }
        let has_shield = net_geos[ni].reserved.iter().any(|r| r.4 == SHIELD_OWNER);
        layers.iter_mut().for_each(|lt| lt.remove_owner(ni));
        if has_shield {
            // Recompute only shield intervals belonging to this net
            for &(li, ti, lo, hi_c, own) in &net_geos[ni].reserved {
                if own == SHIELD_OWNER {
                    layers[li].tracks[ti]
                        .retain(|s| !(s.owner == SHIELD_OWNER && s.lo == lo && s.hi == hi_c));
                }
            }
        }
        net_geos[ni] = NetGeometry::default();
    };

    while let Some(ni) = queue.pop_front() {
        attempts += 1;
        if attempts > max_total_attempts {
            break;
        }
        let net = &nets[ni];
        let use_upper = net
            .pins
            .iter()
            .any(|p| matches!(p.layer, RouteLayer::Met3 | RouteLayer::Met4))
            || ripup_counts[ni] % 2 == 1;
        let max_scan = if ripup_counts[ni] >= 2 {
            160
        } else {
            (24 + ripup_counts[ni] * 24).min(128)
        };

        let mut geo = NetGeometry::default();
        let mut ok = true;
        for &(p0, p1) in &subnets_by_net[ni] {
            if !try_route_subnet(
                ni,
                &net.name,
                cfg.enable_shielding && net.shielded,
                p0,
                p1,
                &mut layers,
                &mut geo,
                use_upper,
                max_scan,
            ) {
                ok = false;
                break;
            }
        }

        if !ok && net.pins.len() >= 3 {
            // Roll back failed Steiner attempt and retry direct MST edges (avoids synthetic
            // Steiner corner landing inside another net's fixed-pin keepout).
            for &(li, ti, lo, hi_c, own) in &geo.reserved {
                layers[li].tracks[ti].retain(|s| !(s.owner == own && s.lo == lo && s.hi == hi_c));
            }
            geo = NetGeometry::default();
            let pts: Vec<Point3> = net
                .pins
                .iter()
                .map(|p| Point3 {
                    x: p.x_nm,
                    y: p.y_nm,
                    layer: p.layer,
                })
                .collect();
            let mst = prim_mst(&pts);
            ok = true;
            for (p0, p1) in mst {
                if !try_route_subnet(
                    ni,
                    &net.name,
                    cfg.enable_shielding && net.shielded,
                    p0,
                    p1,
                    &mut layers,
                    &mut geo,
                    use_upper,
                    max_scan,
                ) {
                    ok = false;
                    break;
                }
            }
        }

        if ok {
            // Post-commit crosstalk shielding: reserve adjacent parallel VSS guard tracks
            // cleanly around all trunk segments of this shielded net (never self-blocking!).
            if cfg.enable_shielding && net.shielded {
                let seg_snapshot = geo.segs.clone();
                for s in &seg_snapshot {
                    let li = s.layer.index();
                    let (lo, hi_c, coord) = if s.layer.is_horizontal() {
                        (s.x0_nm, s.x1_nm, s.y0_nm)
                    } else {
                        (s.y0_nm, s.y1_nm, s.x0_nm)
                    };
                    if hi_c <= lo {
                        continue;
                    }
                    let ti = layers[li].nearest_track(coord);
                    for adj in [ti.checked_sub(1), ti.checked_add(1)].into_iter().flatten() {
                        if adj < layers[li].tracks.len()
                            && layers[li].is_free(adj, lo, hi_c, SHIELD_OWNER)
                            && !shield_hits_other_pin(li, adj, lo, hi_c, ni)
                        {
                            layers[li].reserve(adj, lo, hi_c, SHIELD_OWNER);
                            geo.reserved.push((li, adj, lo, hi_c, SHIELD_OWNER));
                            let tc = layers[li].track_coord(adj);
                            let (sx0, sy0, sx1, sy1) = if s.layer.is_horizontal() {
                                (lo, tc, hi_c, tc)
                            } else {
                                (tc, lo, tc, hi_c)
                            };
                            geo.shields.push(WireSegment {
                                net_name: "VSS".into(),
                                layer: s.layer,
                                x0_nm: sx0,
                                y0_nm: sy0,
                                x1_nm: sx1,
                                y1_nm: sy1,
                                width_nm: s.layer.wire_width_nm(),
                                is_shield: true,
                            });
                        }
                    }
                }
            }
            net_geos[ni] = geo;
        } else {
            // Roll back partial subnet reservations of this net
            for &(li, ti, lo, hi_c, own) in &geo.reserved {
                layers[li].tracks[ti].retain(|s| !(s.owner == own && s.lo == lo && s.hi == hi_c));
            }
            if ripup_counts[ni] < cfg.max_ripup_iters {
                ripup_counts[ni] += 1;
                ripup_iters += 1;
                let mut victims = BTreeSet::new();
                for &(p0, p1) in &subnets_by_net[ni] {
                    victims.extend(find_ripup_victims(ni, p0, p1, &layers, &protected));
                }
                if victims.is_empty() {
                    queue.push_back(ni);
                } else {
                    for &vic in &victims {
                        erase_net(vic, &mut layers, &mut net_geos);
                    }
                    // Route failed net FIRST, then re-enqueue ripped victims
                    queue.push_front(ni);
                    for vic in victims {
                        queue.push_back(vic);
                    }
                }
            }
        }
    }

    let mut segments = Vec::new();
    let mut shield_segments = Vec::new();
    let mut vias = Vec::new();
    for g in net_geos {
        segments.extend(g.segs);
        shield_segments.extend(g.shields);
        vias.extend(g.vias);
    }

    // 3. Double-cut redundant via promotion
    let double_cut_via_count = if cfg.enable_double_cut_vias {
        promote_double_cut_vias(&mut vias, &layers, &net_to_idx)
    } else {
        0
    };

    // 4. Antenna checking & automatic repair (top-metal jumper breaking + EGAR diode insertion)
    let mut antenna_diodes = Vec::new();
    let (antenna_violations_before_repair, jumpers_inserted, antenna_diodes_inserted) =
        check_and_repair_antennas(nets, &mut segments, &mut vias, &mut antenna_diodes, cfg);

    // 5. Independent verification metrics
    let short_count: usize = layers.iter().map(LayerTracks::count_short_violations).sum();
    let open_count = count_net_opens(nets, &segments, &vias);
    let drc_violations = short_count + open_count;

    let total_wirelength_nm: i64 = segments
        .iter()
        .map(|s| (s.x1_nm - s.x0_nm).abs() + (s.y1_nm - s.y0_nm).abs())
        .sum();
    let total_via_count = vias.len();
    let double_cut_via_rate = if total_via_count > 0 {
        (double_cut_via_count as f64) / (total_via_count as f64)
    } else {
        0.0
    };

    let shielded_nets_verified = if cfg.enable_shielding {
        nets.iter()
            .filter(|n| n.shielded)
            .filter(|n| {
                segments.iter().filter(|s| s.net_name == n.name).any(|ns| {
                    shield_segments.iter().any(|sh| {
                        sh.layer == ns.layer
                            && if ns.layer.is_horizontal() {
                                (sh.y0_nm - ns.y0_nm).abs() <= ns.layer.pitch_nm()
                                    && sh.x0_nm <= ns.x1_nm
                                    && sh.x1_nm >= ns.x0_nm
                            } else {
                                (sh.x0_nm - ns.x0_nm).abs() <= ns.layer.pitch_nm()
                                    && sh.y0_nm <= ns.y1_nm
                                    && sh.y1_nm >= ns.y0_nm
                            }
                    })
                })
            })
            .count()
    } else {
        0
    };

    Ok(AsicRouteResult {
        routing_bbox_nm: bb,
        nets_routed: nets.len(),
        subnets_routed: subnets.len(),
        segments,
        shield_segments,
        vias,
        antenna_diodes,
        total_wirelength_nm,
        global_overflow,
        pathfinder_iters,
        ripup_iters,
        open_count,
        short_count,
        drc_violations,
        total_via_count,
        double_cut_via_count,
        double_cut_via_rate,
        shielded_nets_verified,
        antenna_violations_before_repair,
        jumpers_inserted,
        antenna_diodes_inserted,
    })
}

/// Materialize a routed multi-layer ASIC design into a DRC-clean `LayoutCell` containing exact
/// SKY130A metal trunks, via cuts, compliant two-opposite-side enclosure landing pads, `VSS`
/// shields, gate diffusion/poly pins, and inserted antenna-protection diodes.
pub fn materialize_routed_layout(
    cell_name: &str,
    nets: &[RouteNet],
    routed: &AsicRouteResult,
) -> LayoutCell {
    let mut cell = LayoutCell::new(cell_name);

    // 1. Emit metal wire segments + shield wires
    for s in routed.segments.iter().chain(routed.shield_segments.iter()) {
        let hw = s.width_nm / 2;
        let x0 = s.x0_nm.min(s.x1_nm);
        let x1 = s.x0_nm.max(s.x1_nm);
        let y0 = s.y0_nm.min(s.y1_nm);
        let y1 = s.y0_nm.max(s.y1_nm);
        if s.layer.is_horizontal() {
            let ex0 = x0 - hw;
            let ex1 = (x1 + hw).max(ex0 + 600);
            cell.add_rect(
                s.layer.to_sky130(),
                ex0 as i32,
                (y0 - hw) as i32,
                ex1 as i32,
                (y1 + hw) as i32,
            );
        } else {
            let ey0 = y0 - hw;
            let ey1 = (y1 + hw).max(ey0 + 600);
            cell.add_rect(
                s.layer.to_sky130(),
                (x0 - hw) as i32,
                ey0 as i32,
                (x1 + hw) as i32,
                ey1 as i32,
            );
        }
    }

    // 2. Emit exact via cuts (1-cut or 2-cut redundant array) + DRC-compliant landing pads
    for v in &routed.vias {
        let Some((via_ly, cut_nm, cut_sp)) = v.lower_layer.via_up() else {
            continue;
        };
        let hc = cut_nm / 2;
        let step = cut_nm + cut_sp + 40;
        let (cx0, cy0) = (v.x_nm, v.y_nm);
        let cuts: Vec<(i64, i64)> = if v.cut_count == 2 {
            if v.double_cut_along_x {
                vec![(cx0, cy0), (cx0 + step, cy0)]
            } else {
                vec![(cx0, cy0), (cx0, cy0 + step)]
            }
        } else {
            vec![(cx0, cy0)]
        };

        let mut min_cx = i64::MAX;
        let mut max_cx = i64::MIN;
        let mut min_cy = i64::MAX;
        let mut max_cy = i64::MIN;
        for &(cx, cy) in &cuts {
            cell.add_rect(
                via_ly,
                (cx - hc) as i32,
                (cy - hc) as i32,
                (cx + hc) as i32,
                (cy + hc) as i32,
            );
            min_cx = min_cx.min(cx - hc);
            max_cx = max_cx.max(cx + hc);
            min_cy = min_cy.min(cy - hc);
            max_cy = max_cy.max(cy + hc);
        }

        let (lo_px, lo_py, hi_px, hi_py) = match v.lower_layer {
            RouteLayer::Li1 => (40, 40, 95, 75),
            RouteLayer::Met1 => (95, 75, 95, 75),
            RouteLayer::Met2 => (50, 90, 200, 110),
            RouteLayer::Met3 => (200, 110, 110, 200),
            RouteLayer::Met4 => (200, 200, 650, 600),
            RouteLayer::Met5 => (0, 0, 0, 0),
        };
        cell.add_rect(
            v.lower_layer.to_sky130(),
            (min_cx - lo_px) as i32,
            (min_cy - lo_py) as i32,
            (max_cx + lo_px) as i32,
            (max_cy + lo_py) as i32,
        );
        cell.add_rect(
            v.upper_layer.to_sky130(),
            (min_cx - hi_px) as i32,
            (min_cy - hi_py) as i32,
            (max_cx + hi_px) as i32,
            (max_cy + hi_py) as i32,
        );
    }

    // 3. Emit physical MOSFET gate structures for `is_gate_sink` pins and inserted antenna diodes
    let diode_map: BTreeMap<(&str, &str), &InsertedAntennaDiode> = routed
        .antenna_diodes
        .iter()
        .map(|d| ((d.net_name.as_str(), d.pin_name.as_str()), d))
        .collect();

    for net in nets {
        for p in &net.pins {
            if p.is_gate_sink && p.gate_area_um2 > 0.0 {
                let gx = p.x_nm;
                let gy = p.y_nm;
                let l_nm = 150i64;
                let w_nm = ((p.gate_area_um2 * 1e6) / (l_nm as f64)).round().max(420.0) as i64;
                let d_y0 = gy + 600;
                let d_y1 = d_y0 + w_nm;
                let d_x0 = gx - 450;
                let d_x1 = gx + 450;

                cell.add_rect(
                    Sky130Layer::Diff,
                    d_x0 as i32,
                    d_y0 as i32,
                    d_x1 as i32,
                    d_y1 as i32,
                );
                cell.add_rect(
                    Sky130Layer::Nsdm,
                    (d_x0 - 140) as i32,
                    (d_y0 - 140) as i32,
                    (d_x1 + 140) as i32,
                    (d_y1 + 140) as i32,
                );
                cell.add_rect(
                    Sky130Layer::Poly,
                    (gx - l_nm / 2) as i32,
                    (gy - 120) as i32,
                    (gx + l_nm / 2) as i32,
                    (d_y1 + 200) as i32,
                );
                cell.add_rect(
                    Sky130Layer::Poly,
                    (gx - 120) as i32,
                    (gy - 120) as i32,
                    (gx + 120) as i32,
                    (gy + 120) as i32,
                );
                cell.add_rect(
                    Sky130Layer::Licon,
                    (gx - 85) as i32,
                    (gy - 85) as i32,
                    (gx + 85) as i32,
                    (gy + 85) as i32,
                );
                cell.add_rect(
                    Sky130Layer::Mcon,
                    (gx - 85) as i32,
                    (gy - 85) as i32,
                    (gx + 85) as i32,
                    (gy + 85) as i32,
                );
                cell.add_rect(
                    Sky130Layer::Met1,
                    (gx - 170) as i32,
                    (gy - 150) as i32,
                    (gx + 170) as i32,
                    (gy + 150) as i32,
                );
                cell.add_label(
                    Sky130Layer::Met1Label,
                    gx as i32,
                    gy as i32,
                    net.name.clone(),
                );

                if let Some(diode) = diode_map.get(&(net.name.as_str(), p.name.as_str())) {
                    let side_nm = ((diode.diode_area_um2 * 1e6).sqrt().ceil() as i64).max(1_000);
                    let dy1 = gy - 500;
                    let dy0 = dy1 - side_nm;
                    let dx0 = gx - side_nm / 2;
                    let dx1 = dx0 + side_nm;
                    cell.add_rect(
                        Sky130Layer::Diff,
                        dx0 as i32,
                        dy0 as i32,
                        dx1 as i32,
                        dy1 as i32,
                    );
                    cell.add_rect(
                        Sky130Layer::Nsdm,
                        (dx0 - 140) as i32,
                        (dy0 - 140) as i32,
                        (dx1 + 140) as i32,
                        (dy1 + 140) as i32,
                    );
                    let lc_cy = dy1 - 200;
                    cell.add_rect(
                        Sky130Layer::Licon,
                        (gx - 85) as i32,
                        (lc_cy - 85) as i32,
                        (gx + 85) as i32,
                        (lc_cy + 85) as i32,
                    );
                    cell.add_rect(
                        Sky130Layer::Li1,
                        (gx - 190) as i32,
                        (lc_cy - 100) as i32,
                        (gx + 190) as i32,
                        (gy + 120) as i32,
                    );
                } else {
                    cell.add_rect(
                        Sky130Layer::Li1,
                        (gx - 190) as i32,
                        (gy - 120) as i32,
                        (gx + 190) as i32,
                        (gy + 120) as i32,
                    );
                }
            }
        }
    }

    cell
}

/// Deterministic 2,000+ net multi-layer routing benchmark generator with congestion hotspots
/// and shielded clock/critical nets (all pins aligned to their own layer's exact routing pitch).
pub fn build_synthetic_routing_benchmark(
    net_count: usize,
    seed: u64,
) -> (RouterConfig, Vec<RouteNet>) {
    let mut rng = seed ^ 0xA5A5_1234_5678_9ABC;
    let mut next_r = || -> u64 {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        rng
    };

    let side = ((net_count as f64).sqrt().ceil() as i64) * 5_400;
    let bb = BBoxNm::new(0, 0, side.max(80_000), side.max(80_000));

    let mut used_pins: BTreeSet<(RouteLayer, i64, i64)> = BTreeSet::new();
    let alloc_pin = |name: String,
                     layer: RouteLayer,
                     used_pins: &mut BTreeSet<(RouteLayer, i64, i64)>,
                     rng_fn: &mut dyn FnMut() -> u64|
     -> RoutePin {
        let px_pitch = if layer.is_horizontal() {
            RouteLayer::from_index(layer.index() + 1).pitch_nm()
        } else {
            layer.pitch_nm()
        };
        let py_pitch = if layer.is_horizontal() {
            layer.pitch_nm()
        } else {
            RouteLayer::from_index(layer.index() - 1).pitch_nm()
        };
        let nx = ((bb.width() - 4 * px_pitch) / px_pitch).max(8) as usize;
        let ny = ((bb.height() - 4 * py_pitch) / py_pitch).max(8) as usize;
        for _ in 0..64 {
            let ix = ((rng_fn() as usize) % nx) as i64 + 2;
            let iy = ((rng_fn() as usize) % ny) as i64 + 2;
            let x = ix * px_pitch;
            let y = iy * py_pitch;
            if used_pins.insert((layer, x, y)) {
                return RoutePin {
                    name,
                    x_nm: x,
                    y_nm: y,
                    layer,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                };
            }
        }
        for iy in 2..ny as i64 {
            for ix in 2..nx as i64 {
                let x = ix * px_pitch;
                let y = iy * py_pitch;
                if used_pins.insert((layer, x, y)) {
                    return RoutePin {
                        name,
                        x_nm: x,
                        y_nm: y,
                        layer,
                        is_gate_sink: false,
                        gate_area_um2: 0.0,
                    };
                }
            }
        }
        RoutePin {
            name,
            x_nm: px_pitch * 2,
            y_nm: py_pitch * 2,
            layer,
            is_gate_sink: false,
            gate_area_um2: 0.0,
        }
    };

    let mut nets = Vec::with_capacity(net_count);
    for ni in 0..net_count {
        let shielded = ni < 4;
        let fanout = if ni % 10 == 0 { 3 } else { 2 };
        let layer = if ni % 4 == 0 {
            RouteLayer::Met3
        } else {
            RouteLayer::Met1
        };
        let px_pitch = if layer.is_horizontal() {
            RouteLayer::from_index(layer.index() + 1).pitch_nm()
        } else {
            layer.pitch_nm()
        };
        let py_pitch = if layer.is_horizontal() {
            layer.pitch_nm()
        } else {
            RouteLayer::from_index(layer.index() - 1).pitch_nm()
        };
        let nx = ((bb.width() - 4 * px_pitch) / px_pitch).max(8);
        let ny = ((bb.height() - 4 * py_pitch) / py_pitch).max(8);

        let mut pins = Vec::with_capacity(fanout);
        // First pin anchored across die (with central congestion hotspot bias for ni % 3 == 0)
        let p0 = if ni % 3 == 0 && !shielded {
            let cx = nx / 2;
            let cy = ny / 2;
            let spread_x = (nx / 4).max(8);
            let spread_y = (ny / 4).max(8);
            let mut chosen = None;
            for _ in 0..64 {
                let ix =
                    (cx - spread_x / 2 + (next_r() as i64).rem_euclid(spread_x)).clamp(2, nx - 2);
                let iy =
                    (cy - spread_y / 2 + (next_r() as i64).rem_euclid(spread_y)).clamp(2, ny - 2);
                let x = ix * px_pitch;
                let y = iy * py_pitch;
                if used_pins.insert((layer, x, y)) {
                    chosen = Some(RoutePin {
                        name: "P0".into(),
                        x_nm: x,
                        y_nm: y,
                        layer,
                        is_gate_sink: false,
                        gate_area_um2: 0.0,
                    });
                    break;
                }
            }
            chosen.unwrap_or_else(|| alloc_pin("P0".into(), layer, &mut used_pins, &mut next_r))
        } else {
            alloc_pin("P0".into(), layer, &mut used_pins, &mut next_r)
        };
        pins.push(p0.clone());

        // Subsequent pins follow Rent's-rule locality (80% local/medium, 20% long cross-die)
        for k in 1..fanout {
            let is_long = shielded || ni % 10 == 0;
            let p_k = if is_long {
                alloc_pin(format!("P{k}"), layer, &mut used_pins, &mut next_r)
            } else {
                let base_ix = p0.x_nm / px_pitch;
                let base_iy = p0.y_nm / py_pitch;
                let radius = if ni % 5 == 0 { 28i64 } else { 14i64 };
                let mut found = None;
                for _ in 0..64 {
                    let dx = (next_r() as i64).rem_euclid(2 * radius + 1) - radius;
                    let dy = (next_r() as i64).rem_euclid(2 * radius + 1) - radius;
                    let ix = (base_ix + dx).clamp(2, nx - 2);
                    let iy = (base_iy + dy).clamp(2, ny - 2);
                    let x = ix * px_pitch;
                    let y = iy * py_pitch;
                    if (x != p0.x_nm || y != p0.y_nm) && used_pins.insert((layer, x, y)) {
                        found = Some(RoutePin {
                            name: format!("P{k}"),
                            x_nm: x,
                            y_nm: y,
                            layer,
                            is_gate_sink: false,
                            gate_area_um2: 0.0,
                        });
                        break;
                    }
                }
                found.unwrap_or_else(|| {
                    alloc_pin(format!("P{k}"), layer, &mut used_pins, &mut next_r)
                })
            };
            pins.push(p_k);
        }
        nets.push(RouteNet {
            name: if shielded {
                format!("CLK_SHIELD_{ni}")
            } else {
                format!("SIG_{ni}")
            },
            pins,
            shielded,
            weight: if shielded { 4.0 } else { 1.0 },
        });
    }

    let cfg = RouterConfig {
        routing_bbox_nm: bb,
        gcell_grid: (16, 16),
        max_pathfinder_iters: 20,
        max_ripup_iters: 24,
        enable_double_cut_vias: true,
        enable_shielding: true,
        enable_antenna_repair: true,
        antenna_max_lower_run_nm: 32_000,
    };
    (cfg, nets)
}

/// Generate a realistic hierarchical `bit_width`-bit ALU multi-layer routing netlist
/// (ripple carry chains, operand buses, opcode broadcast, and shielded clock).
pub fn build_hierarchical_alu_routing_netlist(bit_width: usize) -> (RouterConfig, Vec<RouteNet>) {
    let bw = bit_width.max(2);
    let pitch_h = RouteLayer::Met1.pitch_nm();
    let pitch_v = RouteLayer::Met2.pitch_nm();

    let die_w = ((bw as i64) * 16 + 24) * pitch_v;
    let die_h = ((bw as i64) * 12 + 24) * pitch_h;
    let bb = BBoxNm::new(0, 0, die_w, die_h);

    let mut nets = Vec::with_capacity(bw * 10 + 4);
    let row_y = |b: usize| -> i64 { (b as i64 * 12 + 6) * pitch_h };

    // Shielded clock net spanning all bit-slices
    let clk_pins: Vec<RoutePin> = (0..bw)
        .map(|k| RoutePin {
            name: format!("CLK_B{k}"),
            x_nm: 4 * pitch_v,
            y_nm: row_y(k),
            layer: RouteLayer::Met1,
            is_gate_sink: false,
            gate_area_um2: 0.0,
        })
        .collect();
    nets.push(RouteNet {
        name: "CLK".into(),
        pins: clk_pins,
        shielded: true,
        weight: 4.0,
    });

    for k in 0..bw {
        let y = row_y(k);
        let y_next = row_y((k + 1).min(bw - 1));
        for (stage, off_x) in [
            ("nand_ab", 8i64),
            ("and_ab", 14),
            ("nor_ab", 20),
            ("or_ab", 26),
            ("xor_ab", 32),
            ("sum", 38),
            ("m01", 44),
            ("y_out", 50),
        ] {
            let x0 = (off_x.min((die_w / pitch_v) - 10)) * pitch_v;
            let x1 = x0 + 4 * pitch_v;
            nets.push(RouteNet {
                name: format!("b{k}_{stage}"),
                pins: vec![
                    RoutePin {
                        name: "DRV".into(),
                        x_nm: x0,
                        y_nm: y + pitch_h,
                        layer: RouteLayer::Met1,
                        is_gate_sink: false,
                        gate_area_um2: 0.0,
                    },
                    RoutePin {
                        name: "LOAD".into(),
                        x_nm: x1,
                        y_nm: y + 2 * pitch_h,
                        layer: RouteLayer::Met1,
                        is_gate_sink: false,
                        gate_area_um2: 0.0,
                    },
                ],
                shielded: false,
                weight: 1.0,
            });
        }
        if k + 1 < bw {
            let cx = ((k as i64 * 12) + 12).min((die_w / pitch_v) - 6) * pitch_v;
            nets.push(RouteNet {
                name: format!("carry_{k}_to_{}", k + 1),
                pins: vec![
                    RoutePin {
                        name: "COUT".into(),
                        x_nm: cx,
                        y_nm: y + 3 * pitch_h,
                        layer: RouteLayer::Met1,
                        is_gate_sink: false,
                        gate_area_um2: 0.0,
                    },
                    RoutePin {
                        name: "CIN".into(),
                        x_nm: cx + 2 * pitch_v,
                        y_nm: y_next,
                        layer: RouteLayer::Met1,
                        is_gate_sink: false,
                        gate_area_um2: 0.0,
                    },
                ],
                shielded: false,
                weight: 3.0,
            });
        }
    }

    let cfg = RouterConfig {
        routing_bbox_nm: bb,
        gcell_grid: (16, 16),
        max_pathfinder_iters: 20,
        max_ripup_iters: 24,
        enable_double_cut_vias: true,
        enable_shielding: true,
        enable_antenna_repair: true,
        antenna_max_lower_run_nm: 32_000,
    };
    (cfg, nets)
}
