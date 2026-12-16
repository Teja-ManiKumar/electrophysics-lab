//! v9.0 Track 1 — PCB Net Classes, Euclidean MST Ratsnest Solver, 45° Octilinear Router &
//! Ground-Plane Via Stitching (`#![forbid(unsafe_code)]`).

use crate::manufacturing::PcbAssembly;
use crate::pours::CopperPour;
use crate::stackup::{CopperLayer, TraceSegment, Via};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetClass {
    pub name: String,
    pub trace_width_mm: f64,
    pub clearance_mm: f64,
    pub via_diameter_mm: f64,
    pub via_drill_mm: f64,
    pub diff_pair_gap_mm: Option<f64>,
}

impl NetClass {
    pub fn default_signal() -> Self {
        Self {
            name: "Default".into(),
            trace_width_mm: 0.20,
            clearance_mm: 0.15,
            via_diameter_mm: 0.60,
            via_drill_mm: 0.30,
            diff_pair_gap_mm: None,
        }
    }

    pub fn power_rail() -> Self {
        Self {
            name: "Power".into(),
            trace_width_mm: 0.50,
            clearance_mm: 0.25,
            via_diameter_mm: 0.80,
            via_drill_mm: 0.40,
            diff_pair_gap_mm: None,
        }
    }

    pub fn usb_diff_pair() -> Self {
        Self {
            name: "USB_90R_DiffPair".into(),
            trace_width_mm: 0.22,
            clearance_mm: 0.20,
            via_diameter_mm: 0.55,
            via_drill_mm: 0.25,
            diff_pair_gap_mm: Some(0.18),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RatsnestAirwire {
    pub net: String,
    pub from_id: String,
    pub to_id: String,
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
    pub length_mm: f64,
}

#[derive(Debug, Clone)]
struct NetNode {
    id: String,
    x_mm: f64,
    y_mm: f64,
    /// `None` for through-hole pads and vias (span all copper layers); `Some(layer)` for SMD pads & segments.
    layer: Option<CopperLayer>,
}

fn find_root(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

fn union_sets(parent: &mut [usize], a: usize, b: usize) {
    let ra = find_root(parent, a);
    let rb = find_root(parent, b);
    if ra != rb {
        parent[rb] = ra;
    }
}

/// Compute unrouted Euclidean Minimum Spanning Tree (MST) airwires across all nets in `assembly`.
pub fn compute_ratsnest(assembly: &PcbAssembly) -> Vec<RatsnestAirwire> {
    let mut nodes_by_net: BTreeMap<String, Vec<NetNode>> = BTreeMap::new();

    for fp in &assembly.footprints {
        for pad in fp.absolute_pads() {
            if pad.net.is_empty() || pad.net.starts_with("UNCONNECTED_") {
                continue;
            }
            let pad_layer = if pad.on_layer(CopperLayer::FCu) && pad.on_layer(CopperLayer::BCu) {
                None
            } else if pad.on_layer(CopperLayer::BCu) {
                Some(CopperLayer::BCu)
            } else {
                Some(CopperLayer::FCu)
            };
            nodes_by_net
                .entry(pad.net.clone())
                .or_default()
                .push(NetNode {
                    id: pad.id(),
                    x_mm: pad.x_mm,
                    y_mm: pad.y_mm,
                    layer: pad_layer,
                });
        }
    }
    for via in &assembly.board.vias {
        if via.net.is_empty() {
            continue;
        }
        nodes_by_net
            .entry(via.net.clone())
            .or_default()
            .push(NetNode {
                id: via.id.clone(),
                x_mm: via.x_mm,
                y_mm: via.y_mm,
                layer: None,
            });
    }
    for seg in &assembly.board.segments {
        if seg.net.is_empty() {
            continue;
        }
        let list = nodes_by_net.entry(seg.net.clone()).or_default();
        list.push(NetNode {
            id: format!("{}:a", seg.id),
            x_mm: seg.x1_mm,
            y_mm: seg.y1_mm,
            layer: Some(seg.layer),
        });
        list.push(NetNode {
            id: format!("{}:b", seg.id),
            x_mm: seg.x2_mm,
            y_mm: seg.y2_mm,
            layer: Some(seg.layer),
        });
    }

    let mut airwires = Vec::new();
    const SNAP_TOL_MM: f64 = 0.05;

    for (net, nodes) in nodes_by_net {
        let n = nodes.len();
        if n < 2 {
            continue;
        }
        let mut parent: Vec<usize> = (0..n).collect();

        // Coincident terminals on the same layer (or via/through-hole) belong to the same island
        for i in 0..n {
            for j in (i + 1)..n {
                let layer_connected = nodes[i].layer.is_none()
                    || nodes[j].layer.is_none()
                    || nodes[i].layer == nodes[j].layer;
                if layer_connected
                    && (nodes[i].x_mm - nodes[j].x_mm).hypot(nodes[i].y_mm - nodes[j].y_mm)
                        <= SNAP_TOL_MM
                {
                    union_sets(&mut parent, i, j);
                }
            }
        }

        // Segments connect their two endpoints on the segment's layer (or through-hole/via)
        for seg in assembly.board.segments.iter().filter(|s| s.net == net) {
            let mut idx_a = None;
            let mut idx_b = None;
            for (i, nd) in nodes.iter().enumerate() {
                let on_layer = nd.layer.is_none() || nd.layer == Some(seg.layer);
                if idx_a.is_none()
                    && on_layer
                    && (nd.x_mm - seg.x1_mm).hypot(nd.y_mm - seg.y1_mm) <= SNAP_TOL_MM
                {
                    idx_a = Some(i);
                }
                if idx_b.is_none()
                    && on_layer
                    && (nd.x_mm - seg.x2_mm).hypot(nd.y_mm - seg.y2_mm) <= SNAP_TOL_MM
                {
                    idx_b = Some(i);
                }
            }
            if let (Some(a), Some(b)) = (idx_a, idx_b) {
                union_sets(&mut parent, a, b);
            }
        }

        // Solid copper pours connect same-net nodes on the pour's layer (or through-hole/via)
        for pour in assembly.pours.iter().filter(|p| p.net == net) {
            let inside: Vec<usize> = nodes
                .iter()
                .enumerate()
                .filter(|(_, nd)| {
                    (nd.layer.is_none() || nd.layer == Some(pour.layer))
                        && pour.contains_point(nd.x_mm, nd.y_mm)
                })
                .map(|(i, _)| i)
                .collect();
            for w in inside.windows(2) {
                union_sets(&mut parent, w[0], w[1]);
            }
        }

        // Kruskal MST across remaining disconnected islands
        let mut edges: Vec<(f64, usize, usize)> = Vec::new();
        for i in 0..n {
            for j in (i + 1)..n {
                if find_root(&mut parent, i) != find_root(&mut parent, j) {
                    let d = (nodes[i].x_mm - nodes[j].x_mm).hypot(nodes[i].y_mm - nodes[j].y_mm);
                    edges.push((d, i, j));
                }
            }
        }
        edges.sort_by(|a, b| a.0.total_cmp(&b.0));

        for (dist, u, v) in edges {
            if find_root(&mut parent, u) != find_root(&mut parent, v) {
                union_sets(&mut parent, u, v);
                airwires.push(RatsnestAirwire {
                    net: net.clone(),
                    from_id: nodes[u].id.clone(),
                    to_id: nodes[v].id.clone(),
                    x1_mm: nodes[u].x_mm,
                    y1_mm: nodes[u].y_mm,
                    x2_mm: nodes[v].x_mm,
                    y2_mm: nodes[v].y_mm,
                    length_mm: dist,
                });
            }
        }
    }

    airwires
}

/// Industry-standard 45° octilinear router (eliminates sharp 90° corners).
#[allow(clippy::too_many_arguments)]
pub fn route_octilinear_45(
    id_prefix: &str,
    net: &str,
    layer: CopperLayer,
    width_mm: f64,
    is_power_net: bool,
    max_voltage_v: f64,
    x1_mm: f64,
    y1_mm: f64,
    x2_mm: f64,
    y2_mm: f64,
    horiz_first: bool,
) -> Vec<TraceSegment> {
    let dx = x2_mm - x1_mm;
    let dy = y2_mm - y1_mm;
    let adx = dx.abs();
    let ady = dy.abs();

    if adx < 1e-4 && ady < 1e-4 {
        return Vec::new();
    }

    // Pure horizontal, pure vertical, or pure 45° diagonal needs a single segment
    if adx < 1e-4 || ady < 1e-4 || (adx - ady).abs() < 1e-4 {
        return vec![TraceSegment {
            id: format!("{id_prefix}_1"),
            net: net.into(),
            layer,
            x1_mm,
            y1_mm,
            x2_mm,
            y2_mm,
            width_mm,
            is_power_net,
            max_voltage_v,
        }];
    }

    let diag = adx.min(ady);
    let sx = dx.signum();
    let sy = dy.signum();

    let (mx, my) = if horiz_first {
        // Orthogonal leg first, then 45° diagonal into target
        if adx > ady {
            (x1_mm + sx * (adx - diag), y1_mm)
        } else {
            (x1_mm, y1_mm + sy * (ady - diag))
        }
    } else {
        // 45° diagonal out of start first, then orthogonal leg into target
        (x1_mm + sx * diag, y1_mm + sy * diag)
    };

    vec![
        TraceSegment {
            id: format!("{id_prefix}_1"),
            net: net.into(),
            layer,
            x1_mm,
            y1_mm,
            x2_mm: mx,
            y2_mm: my,
            width_mm,
            is_power_net,
            max_voltage_v,
        },
        TraceSegment {
            id: format!("{id_prefix}_2"),
            net: net.into(),
            layer,
            x1_mm: mx,
            y1_mm: my,
            x2_mm,
            y2_mm,
            width_mm,
            is_power_net,
            max_voltage_v,
        },
    ]
}

/// Generate a ground-stitching via grid inside `pour` while keeping clearance from existing vias.
pub fn stitch_ground_vias(
    pour: &CopperPour,
    existing_vias: &[Via],
    spacing_mm: f64,
    drill_mm: f64,
    pad_diameter_mm: f64,
) -> Vec<Via> {
    let step = spacing_mm.max(1.0);
    let inset = (0.5 * pad_diameter_mm + 0.35).max(0.5);
    let x0 = pour.x0_mm.min(pour.x1_mm) + inset;
    let x1 = pour.x0_mm.max(pour.x1_mm) - inset;
    let y0 = pour.y0_mm.min(pour.y1_mm) + inset;
    let y1 = pour.y0_mm.max(pour.y1_mm) - inset;

    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut idx = 1usize;
    let mut y = y0;
    while y <= y1 + 1e-6 {
        let mut x = x0;
        while x <= x1 + 1e-6 {
            let min_clear = pad_diameter_mm + 0.40;
            let too_close = existing_vias
                .iter()
                .chain(out.iter())
                .any(|v| (v.x_mm - x).hypot(v.y_mm - y) < min_clear);
            if !too_close {
                out.push(Via {
                    id: format!("V_STITCH_{}_{}", pour.id, idx),
                    net: pour.net.clone(),
                    x_mm: x,
                    y_mm: y,
                    drill_mm,
                    pad_diameter_mm,
                });
                idx += 1;
            }
            x += step;
        }
        y += step;
    }
    out
}
