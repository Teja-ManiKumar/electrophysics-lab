//! Wave 8A (#180 / audit Sec. 6) — Full Hierarchical Multi-Sheet Schematic Compiler,
//! Custom Symbol & Footprint Authoring, Arbitrary Polygon Board & N-Layer Stackup,
//! Differential-Pair / Length-Matched Meander Router & Multi-Board System Assembly.

use crate::sipi::coupled_microstrip_z_diff;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const C0_MM_PER_PS: f64 = 0.299_792_458; // speed of light in vacuum (mm/ps)
const MAX_SHEETS: usize = 32;
const MAX_HIER_DEPTH: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolPinDef {
    pub number: String,
    pub name: String,
    pub direction: String, // "input" | "output" | "bidir" | "power" | "passive"
    pub x_mm: f64,
    pub y_mm: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomSymbolDef {
    pub id: String,
    pub name: String,
    pub pins: Vec<SymbolPinDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomPadDef {
    pub number: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub w_mm: f64,
    pub h_mm: f64,
    #[serde(default)]
    pub drill_mm: f64,
    #[serde(default = "default_fcu")]
    pub layer: String,
}

fn default_fcu() -> String {
    "F.Cu".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomFootprintDef {
    pub id: String,
    pub name: String,
    pub courtyard_w_mm: f64,
    pub courtyard_h_mm: f64,
    pub pads: Vec<CustomPadDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetComponentInstance {
    pub refdes: String,
    pub symbol_id: String,
    pub footprint_id: Option<String>,
    pub value: String,
    pub pin_nets: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsheetInstance {
    pub instance_name: String,
    pub sheet_id: String,
    pub port_map: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalSheet {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub ports: Vec<String>,
    #[serde(default)]
    pub components: Vec<SheetComponentInstance>,
    #[serde(default)]
    pub subsheets: Vec<SubsheetInstance>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackupLayerDef {
    pub name: String,
    pub kind: String, // "copper" | "dielectric" | "soldermask"
    pub thickness_um: f64,
    #[serde(default = "default_er")]
    pub er: f64,
    #[serde(default = "default_tand")]
    pub tan_delta: f64,
}

fn default_er() -> f64 {
    4.2
}
fn default_tand() -> f64 {
    0.018
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardOutlinePolygon {
    pub vertices_mm: Vec<[f64; 2]>,
    #[serde(default)]
    pub cutout_circles: Vec<[f64; 3]>, // [cx, cy, radius_mm]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffPairRouteRequest {
    pub id: String,
    pub net_p: String,
    pub net_n: String,
    pub layer_name: String,
    pub start_mm: [f64; 2],
    pub end_mm: [f64; 2],
    pub trace_width_mm: f64,
    pub gap_mm: f64,
    pub target_length_mm: f64,
    #[serde(default = "default_max_skew")]
    pub max_skew_mm: f64,
}

fn default_max_skew() -> f64 {
    0.15
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemBoardPlacement {
    pub board_id: String,
    pub offset_mm: [f64; 3],
    pub size_mm: [f64; 3],
    #[serde(default)]
    pub power_w: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInterconnect {
    pub id: String,
    pub from_board: String,
    pub to_board: String,
    pub length_mm: f64,
    pub awg: u8,
    pub current_a: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemAssemblySpec {
    pub enclosure_inner_mm: [f64; 3],
    pub boards: Vec<SystemBoardPlacement>,
    #[serde(default)]
    pub interconnects: Vec<SystemInterconnect>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalPcbSystemRequest {
    pub root_sheet_id: String,
    pub sheets: Vec<HierarchicalSheet>,
    #[serde(default)]
    pub symbols: Vec<CustomSymbolDef>,
    #[serde(default)]
    pub footprints: Vec<CustomFootprintDef>,
    pub outline: BoardOutlinePolygon,
    pub stackup: Vec<StackupLayerDef>,
    #[serde(default)]
    pub diff_pair_routes: Vec<DiffPairRouteRequest>,
    #[serde(default)]
    pub system_assembly: Option<SystemAssemblySpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlattenedComponent {
    pub full_refdes: String,
    pub sheet_path: String,
    pub symbol_id: String,
    pub footprint_id: Option<String>,
    pub value: String,
    pub pin_nets: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffPairRouteResult {
    pub id: String,
    pub net_p: String,
    pub net_n: String,
    pub layer_name: String,
    pub routed_length_p_mm: f64,
    pub routed_length_n_mm: f64,
    pub skew_mm: f64,
    pub skew_ps: f64,
    pub meander_bumps: usize,
    pub z0_single_ohm: f64,
    pub z_diff_ohm: f64,
    pub delay_ps: f64,
    pub length_matched: bool,
    pub poly_p_mm: Vec<[f64; 2]>,
    pub poly_n_mm: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemAssemblyReport {
    pub board_count: usize,
    pub total_power_w: f64,
    pub max_harness_drop_v: f64,
    pub total_harness_loss_w: f64,
    pub clean: bool,
    pub violations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalPcbSystemReport {
    pub flattened_components: Vec<FlattenedComponent>,
    pub flattened_nets: Vec<String>,
    pub erc_issues: Vec<String>,
    pub footprint_kicad_mods: BTreeMap<String, String>,
    pub footprint_issues: Vec<String>,
    pub board_area_mm2: f64,
    pub board_outline_valid: bool,
    pub copper_layer_count: usize,
    pub total_stackup_thickness_mm: f64,
    pub diff_pair_results: Vec<DiffPairRouteResult>,
    pub system_assembly: Option<SystemAssemblyReport>,
    pub signoff_passed: bool,
}

fn is_global_power_net(name: &str) -> bool {
    matches!(
        name.to_ascii_uppercase().as_str(),
        "GND" | "AGND" | "DGND" | "VSS" | "VCC" | "VDD" | "3V3" | "5V" | "12V" | "1V8"
    )
}

#[allow(clippy::too_many_arguments)]
fn flatten_sheet_rec(
    sheet_id: &str,
    prefix: &str,
    port_bindings: &BTreeMap<String, String>,
    sheet_map: &BTreeMap<String, &HierarchicalSheet>,
    symbol_map: &BTreeMap<String, &CustomSymbolDef>,
    visiting: &mut BTreeSet<String>,
    depth: usize,
    out_comps: &mut Vec<FlattenedComponent>,
    all_nets: &mut BTreeSet<String>,
    erc_issues: &mut Vec<String>,
) -> Result<(), String> {
    if depth > MAX_HIER_DEPTH {
        return Err(format!(
            "schematic hierarchy exceeds max depth {MAX_HIER_DEPTH}"
        ));
    }
    if !visiting.insert(sheet_id.to_string()) {
        return Err(format!(
            "cyclic hierarchical sheet reference detected at '{sheet_id}'"
        ));
    }
    let sheet = sheet_map
        .get(sheet_id)
        .copied()
        .ok_or_else(|| format!("unknown hierarchical sheet '{sheet_id}'"))?;

    let resolve_net = |local: &str| -> String {
        if let Some(bound) = port_bindings.get(local) {
            return bound.clone();
        }
        if is_global_power_net(local) || prefix.is_empty() {
            local.to_string()
        } else {
            format!("{prefix}/{local}")
        }
    };

    for comp in &sheet.components {
        let full_refdes = if prefix.is_empty() {
            comp.refdes.clone()
        } else {
            format!("{prefix}/{}", comp.refdes)
        };
        let mut resolved_pins = BTreeMap::new();
        for (pin, net) in &comp.pin_nets {
            let rn = resolve_net(net);
            all_nets.insert(rn.clone());
            resolved_pins.insert(pin.clone(), rn);
        }
        if let Some(sym) = symbol_map.get(&comp.symbol_id) {
            for sp in &sym.pins {
                if !resolved_pins.contains_key(&sp.number) && !resolved_pins.contains_key(&sp.name)
                {
                    erc_issues.push(format!(
                        "{full_refdes}: symbol '{}' pin {} ({}) is unconnected",
                        sym.name, sp.number, sp.name
                    ));
                }
            }
        }
        out_comps.push(FlattenedComponent {
            full_refdes,
            sheet_path: if prefix.is_empty() {
                sheet.id.clone()
            } else {
                format!("{prefix}:{}", sheet.id)
            },
            symbol_id: comp.symbol_id.clone(),
            footprint_id: comp.footprint_id.clone(),
            value: comp.value.clone(),
            pin_nets: resolved_pins,
        });
    }

    for sub in &sheet.subsheets {
        let child_prefix = if prefix.is_empty() {
            sub.instance_name.clone()
        } else {
            format!("{prefix}/{}", sub.instance_name)
        };
        let mut child_bindings = BTreeMap::new();
        for (port_name, parent_net) in &sub.port_map {
            child_bindings.insert(port_name.clone(), resolve_net(parent_net));
        }
        flatten_sheet_rec(
            &sub.sheet_id,
            &child_prefix,
            &child_bindings,
            sheet_map,
            symbol_map,
            visiting,
            depth + 1,
            out_comps,
            all_nets,
            erc_issues,
        )?;
    }

    visiting.remove(sheet_id);
    Ok(())
}

fn validate_footprints(
    footprints: &[CustomFootprintDef],
) -> (BTreeMap<String, String>, Vec<String>) {
    let mut mods = BTreeMap::new();
    let mut issues = Vec::new();
    for fp in footprints {
        if fp.pads.is_empty() {
            issues.push(format!("footprint '{}' has zero pads", fp.id));
            continue;
        }
        let mut seen = BTreeSet::new();
        let mut sexp = format!("(footprint \"{}\"\n  (layer \"F.Cu\")\n", fp.name);
        for p in &fp.pads {
            if !seen.insert(p.number.clone()) {
                issues.push(format!(
                    "footprint '{}' has duplicate pad '{}'",
                    fp.id, p.number
                ));
            }
            if p.w_mm <= 0.0 || p.h_mm <= 0.0 {
                issues.push(format!(
                    "footprint '{}' pad '{}' has non-positive dimensions",
                    fp.id, p.number
                ));
            }
            if p.drill_mm > 0.0 && (p.w_mm.min(p.h_mm) - p.drill_mm) < 0.25 - 1e-9 {
                issues.push(format!(
                    "footprint '{}' pad '{}' annular ring < 0.125 mm (pad {:.2}, drill {:.2})",
                    fp.id,
                    p.number,
                    p.w_mm.min(p.h_mm),
                    p.drill_mm
                ));
            }
            let kind = if p.drill_mm > 0.0 { "thru_hole" } else { "smd" };
            let drill_str = if p.drill_mm > 0.0 {
                format!(" (drill {:.3})", p.drill_mm)
            } else {
                String::new()
            };
            sexp.push_str(&format!(
                "  (pad \"{}\" {} rect (at {:.3} {:.3}) (size {:.3} {:.3}){} (layers \"{}\"))\n",
                p.number, kind, p.x_mm, p.y_mm, p.w_mm, p.h_mm, drill_str, p.layer
            ));
        }
        sexp.push_str(")\n");
        mods.insert(fp.id.clone(), sexp);
    }
    (mods, issues)
}

fn polygon_area_and_check(outline: &BoardOutlinePolygon) -> Result<(f64, bool), String> {
    let pts = &outline.vertices_mm;
    if pts.len() < 3 {
        return Err("board outline polygon requires at least 3 vertices".to_string());
    }
    for p in pts {
        if !p[0].is_finite() || !p[1].is_finite() {
            return Err("board outline contains non-finite coordinate".to_string());
        }
    }
    let mut shoelace = 0.0;
    for i in 0..pts.len() {
        let j = (i + 1) % pts.len();
        shoelace += pts[i][0] * pts[j][1] - pts[j][0] * pts[i][1];
    }
    let mut area = 0.5 * shoelace.abs();
    for c in &outline.cutout_circles {
        if !c[0].is_finite() || !c[1].is_finite() || !c[2].is_finite() || c[2] <= 0.0 {
            return Err("invalid board cutout circle".to_string());
        }
        area -= std::f64::consts::PI * c[2] * c[2];
    }
    Ok((area.max(0.0), area > 1.0))
}

fn polyline_length(pts: &[[f64; 2]]) -> f64 {
    pts.windows(2)
        .map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt())
        .sum()
}

/// Compute exact constant-gap parallel offset of an open polyline via local segment normals
/// and exact miter intersections so differential pair spacing never pinches on meander ramps.
fn miter_offset_polyline(pts: &[[f64; 2]], offset: f64) -> Vec<[f64; 2]> {
    let mut clean: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in pts {
        if clean
            .last()
            .is_none_or(|&q| (p[0] - q[0]).hypot(p[1] - q[1]) > 1e-9)
        {
            clean.push(p);
        }
    }
    if clean.len() < 2 {
        return clean;
    }
    let mut segs: Vec<([f64; 2], [f64; 2], [f64; 2])> = Vec::with_capacity(clean.len() - 1);
    for w in clean.windows(2) {
        let dx = w[1][0] - w[0][0];
        let dy = w[1][1] - w[0][1];
        let len = dx.hypot(dy);
        let dir = [dx / len, dy / len];
        let nrm = [-dir[1], dir[0]];
        let a = [w[0][0] + offset * nrm[0], w[0][1] + offset * nrm[1]];
        let b = [w[1][0] + offset * nrm[0], w[1][1] + offset * nrm[1]];
        segs.push((a, b, dir));
    }
    let mut out = Vec::with_capacity(segs.len() + 1);
    out.push(segs[0].0);
    for w in segs.windows(2) {
        let (p1, b1, d1) = w[0];
        let (p2, _, d2) = w[1];
        let cross = d1[0] * d2[1] - d1[1] * d2[0];
        if cross.abs() < 1e-12 {
            out.push(b1);
        } else {
            let rx = p2[0] - p1[0];
            let ry = p2[1] - p1[1];
            let t = (rx * d2[1] - ry * d2[0]) / cross;
            out.push([p1[0] + t * d1[0], p1[1] + t * d1[1]]);
        }
    }
    out.push(segs[segs.len() - 1].1);
    out
}

/// Route a length-matched differential pair with exact constant-gap mitered trombone meanders.
pub fn route_diff_pair_meander(
    req: &DiffPairRouteRequest,
    h_diel_mm: f64,
    er: f64,
) -> Result<DiffPairRouteResult, String> {
    if ![
        req.trace_width_mm,
        req.gap_mm,
        req.target_length_mm,
        req.max_skew_mm,
        h_diel_mm,
        er,
    ]
    .iter()
    .all(|&v| v.is_finite() && v > 0.0)
        || !req.start_mm.iter().all(|v| v.is_finite())
        || !req.end_mm.iter().all(|v| v.is_finite())
        || er < 1.0
    {
        return Err(format!(
            "diff pair '{}' requires finite positive geometry, targetLengthMm, maxSkewMm, and er >= 1.0",
            req.id
        ));
    }
    let dx = req.end_mm[0] - req.start_mm[0];
    let dy = req.end_mm[1] - req.start_mm[1];
    let straight = (dx * dx + dy * dy).sqrt();
    if straight < 1e-6 {
        return Err(format!(
            "diff pair '{}' start and end points coincide",
            req.id
        ));
    }
    let ux = dx / straight;
    let uy = dy / straight;
    // Unit normal vector for P (+half_pitch) and N (-half_pitch)
    let nx = -uy;
    let ny = ux;
    let half_pitch = 0.5 * (req.trace_width_mm + req.gap_mm);

    let extra_needed = (req.target_length_mm - straight).max(0.0);
    let mut bumps = 0usize;
    let mut centerline = Vec::new();
    centerline.push(req.start_mm);

    if extra_needed > 0.05 {
        // Synthesize symmetric trombone meander bumps orthogonal to the pair axis
        let max_bumps =
            ((straight / (4.0 * (req.trace_width_mm + req.gap_mm))).floor() as usize).clamp(1, 16);
        bumps = max_bumps.min(((extra_needed / 4.0).ceil() as usize).max(1));
        let margin = straight * 0.12;
        let span = straight - 2.0 * margin;
        let step = span / bumps as f64;
        let leg_run = step * 0.25;
        let extra_per_leg = extra_needed / (2.0 * bumps as f64);
        let amp = (extra_per_leg * extra_per_leg + 2.0 * leg_run * extra_per_leg).sqrt();
        for b in 0..bumps {
            let s0 = margin + b as f64 * step;
            let s1 = s0 + step * 0.25;
            let s2 = s0 + step * 0.75;
            let s3 = s0 + step;
            let sign = if b % 2 == 0 { 1.0 } else { -1.0 };
            let pt = |s: f64, off: f64| {
                [
                    req.start_mm[0] + ux * s + nx * off,
                    req.start_mm[1] + uy * s + ny * off,
                ]
            };
            centerline.push(pt(s0, 0.0));
            centerline.push(pt(s1, sign * amp));
            centerline.push(pt(s2, sign * amp));
            centerline.push(pt(s3, 0.0));
        }
    }
    centerline.push(req.end_mm);

    let poly_p = miter_offset_polyline(&centerline, half_pitch);
    let poly_n = miter_offset_polyline(&centerline, -half_pitch);

    let len_p = polyline_length(&poly_p);
    let len_n = polyline_length(&poly_n);
    let skew_mm = (len_p - len_n).abs();

    let (eps_eff, z0, _coupling_k, z_diff) = coupled_microstrip_z_diff(
        req.trace_width_mm * 1e-3,
        req.gap_mm * 1e-3,
        h_diel_mm * 1e-3,
        er,
    );
    let v_prop = C0_MM_PER_PS / eps_eff.max(1.0).sqrt();
    let delay_ps = 0.5 * (len_p + len_n) / v_prop;
    let skew_ps = skew_mm / v_prop;
    let length_matched = (len_p - req.target_length_mm).abs() <= req.max_skew_mm.max(0.25)
        && skew_mm <= req.max_skew_mm;

    Ok(DiffPairRouteResult {
        id: req.id.clone(),
        net_p: req.net_p.clone(),
        net_n: req.net_n.clone(),
        layer_name: req.layer_name.clone(),
        routed_length_p_mm: len_p,
        routed_length_n_mm: len_n,
        skew_mm,
        skew_ps,
        meander_bumps: bumps,
        z0_single_ohm: z0,
        z_diff_ohm: z_diff,
        delay_ps,
        length_matched,
        poly_p_mm: poly_p,
        poly_n_mm: poly_n,
    })
}

fn awg_ohm_per_m(awg: u8) -> f64 {
    // Copper resistivity 1.724e-8 Ohm*m, AWG diameter d(mm) = 0.127 * 92^((36-awg)/39)
    let d_m = 0.127e-3 * 92.0_f64.powf((36.0 - awg as f64) / 39.0);
    let area = std::f64::consts::PI * 0.25 * d_m * d_m;
    1.724e-8 / area.max(1e-12)
}

fn analyze_system_assembly(sys: &SystemAssemblySpec) -> Result<SystemAssemblyReport, String> {
    let enc = sys.enclosure_inner_mm;
    if enc.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return Err("enclosureInnerMm must have 3 finite positive dimensions".to_string());
    }
    let mut violations = Vec::new();
    let mut ids = BTreeSet::new();
    let mut total_power_w = 0.0;

    for b in &sys.boards {
        if !ids.insert(b.board_id.clone()) {
            violations.push(format!("duplicate board '{}'", b.board_id));
        }
        total_power_w += b.power_w.max(0.0);
        for (axis, &enc_dim) in enc.iter().enumerate() {
            if b.offset_mm[axis] < 0.0 || b.offset_mm[axis] + b.size_mm[axis] > enc_dim + 1e-9 {
                violations.push(format!(
                    "board '{}' exceeds enclosure axis {axis} ({:.1} mm)",
                    b.board_id, enc_dim
                ));
            }
        }
    }

    for i in 0..sys.boards.len() {
        let a = &sys.boards[i];
        for b in sys.boards.iter().skip(i + 1) {
            let overlaps = (0..3).all(|k| {
                a.offset_mm[k] < b.offset_mm[k] + b.size_mm[k] - 1e-9
                    && b.offset_mm[k] < a.offset_mm[k] + a.size_mm[k] - 1e-9
            });
            if overlaps {
                violations.push(format!(
                    "3D collision between boards '{}' and '{}'",
                    a.board_id, b.board_id
                ));
            }
        }
    }

    let mut max_drop_v = 0.0_f64;
    let mut total_loss_w = 0.0_f64;
    for c in &sys.interconnects {
        if !ids.contains(&c.from_board) || !ids.contains(&c.to_board) {
            violations.push(format!(
                "interconnect '{}' references unknown board ({} -> {})",
                c.id, c.from_board, c.to_board
            ));
            continue;
        }
        // Round-trip 2-conductor harness drop
        let r_loop = 2.0 * awg_ohm_per_m(c.awg) * (c.length_mm * 1e-3);
        let drop_v = c.current_a.abs() * r_loop;
        let loss_w = c.current_a * c.current_a * r_loop;
        max_drop_v = max_drop_v.max(drop_v);
        total_loss_w += loss_w;
    }

    Ok(SystemAssemblyReport {
        board_count: sys.boards.len(),
        total_power_w,
        max_harness_drop_v: max_drop_v,
        total_harness_loss_w: total_loss_w,
        clean: violations.is_empty(),
        violations,
    })
}

/// Compile and sign off a full hierarchical multi-sheet PCB & multi-board system hardware project.
pub fn run_hierarchical_pcb_system(
    req: &HierarchicalPcbSystemRequest,
) -> Result<HierarchicalPcbSystemReport, String> {
    if req.sheets.is_empty() || req.sheets.len() > MAX_SHEETS {
        return Err(format!(
            "sheets count must be in 1..={MAX_SHEETS} (got {})",
            req.sheets.len()
        ));
    }
    let mut sheet_map = BTreeMap::new();
    for s in &req.sheets {
        if sheet_map.insert(s.id.clone(), s).is_some() {
            return Err(format!("duplicate sheet id '{}'", s.id));
        }
    }
    let mut symbol_map = BTreeMap::new();
    for sym in &req.symbols {
        symbol_map.insert(sym.id.clone(), sym);
    }

    let mut flattened_components = Vec::new();
    let mut all_nets = BTreeSet::new();
    let mut erc_issues = Vec::new();
    let mut visiting = BTreeSet::new();
    flatten_sheet_rec(
        &req.root_sheet_id,
        "",
        &BTreeMap::new(),
        &sheet_map,
        &symbol_map,
        &mut visiting,
        0,
        &mut flattened_components,
        &mut all_nets,
        &mut erc_issues,
    )?;

    let mut seen_refdes = BTreeSet::new();
    for c in &flattened_components {
        if !seen_refdes.insert(c.full_refdes.clone()) {
            erc_issues.push(format!("duplicate flattened refdes '{}'", c.full_refdes));
        }
    }
    if !all_nets
        .iter()
        .any(|n| n.eq_ignore_ascii_case("GND") || n.eq_ignore_ascii_case("VSS"))
    {
        erc_issues.push("flattened schematic has no GND/VSS reference net".to_string());
    }

    let (footprint_kicad_mods, footprint_issues) = validate_footprints(&req.footprints);
    let (board_area_mm2, board_outline_valid) = polygon_area_and_check(&req.outline)?;

    let copper_layers: Vec<&StackupLayerDef> = req
        .stackup
        .iter()
        .filter(|l| l.kind.eq_ignore_ascii_case("copper"))
        .collect();
    if copper_layers.len() < 2 || copper_layers.len() > 16 || !copper_layers.len().is_multiple_of(2)
    {
        return Err(format!(
            "N-layer stackup must have an even copper layer count in 2..=16 (got {})",
            copper_layers.len()
        ));
    }
    let total_stackup_thickness_mm: f64 = req.stackup.iter().map(|l| l.thickness_um * 1e-3).sum();
    let first_diel = req
        .stackup
        .iter()
        .find(|l| l.kind.eq_ignore_ascii_case("dielectric"))
        .ok_or_else(|| "stackup must contain at least one dielectric layer".to_string())?;
    let h_diel_mm = (first_diel.thickness_um * 1e-3).max(0.05);
    let mut diff_pair_results = Vec::with_capacity(req.diff_pair_routes.len());
    for dp in &req.diff_pair_routes {
        if !copper_layers.iter().any(|l| l.name == dp.layer_name) {
            return Err(format!(
                "diff pair '{}' references unknown copper layer '{}'",
                dp.id, dp.layer_name
            ));
        }
        diff_pair_results.push(route_diff_pair_meander(dp, h_diel_mm, first_diel.er)?);
    }

    let system_assembly = match &req.system_assembly {
        Some(sys) => Some(analyze_system_assembly(sys)?),
        None => None,
    };

    let signoff_passed = erc_issues.is_empty()
        && footprint_issues.is_empty()
        && board_outline_valid
        && diff_pair_results.iter().all(|r| r.length_matched)
        && system_assembly.as_ref().is_none_or(|s| s.clean);

    Ok(HierarchicalPcbSystemReport {
        flattened_components,
        flattened_nets: all_nets.into_iter().collect(),
        erc_issues,
        footprint_kicad_mods,
        footprint_issues,
        board_area_mm2,
        board_outline_valid,
        copper_layer_count: copper_layers.len(),
        total_stackup_thickness_mm,
        diff_pair_results,
        system_assembly,
        signoff_passed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_sheet_6layer_diff_pair_and_system_assembly_signoff() {
        let req = HierarchicalPcbSystemRequest {
            root_sheet_id: "top".into(),
            sheets: vec![
                HierarchicalSheet {
                    id: "top".into(),
                    title: "Top System".into(),
                    ports: vec![],
                    components: vec![SheetComponentInstance {
                        refdes: "J1".into(),
                        symbol_id: "usb_conn".into(),
                        footprint_id: Some("fp_usbc".into()),
                        value: "USB-C".into(),
                        pin_nets: BTreeMap::from([
                            ("1".into(), "GND".into()),
                            ("2".into(), "USB_DP".into()),
                            ("3".into(), "USB_DM".into()),
                        ]),
                    }],
                    subsheets: vec![SubsheetInstance {
                        instance_name: "U_PWR".into(),
                        sheet_id: "pwr_block".into(),
                        port_map: BTreeMap::from([("VOUT".into(), "3V3".into())]),
                    }],
                },
                HierarchicalSheet {
                    id: "pwr_block".into(),
                    title: "3.3V LDO".into(),
                    ports: vec!["VOUT".into()],
                    components: vec![SheetComponentInstance {
                        refdes: "R1".into(),
                        symbol_id: "res2".into(),
                        footprint_id: None,
                        value: "10k".into(),
                        pin_nets: BTreeMap::from([
                            ("1".into(), "VOUT".into()),
                            ("2".into(), "GND".into()),
                        ]),
                    }],
                    subsheets: vec![],
                },
            ],
            symbols: vec![CustomSymbolDef {
                id: "res2".into(),
                name: "Resistor".into(),
                pins: vec![
                    SymbolPinDef {
                        number: "1".into(),
                        name: "A".into(),
                        direction: "passive".into(),
                        x_mm: 0.0,
                        y_mm: 0.0,
                    },
                    SymbolPinDef {
                        number: "2".into(),
                        name: "B".into(),
                        direction: "passive".into(),
                        x_mm: 5.0,
                        y_mm: 0.0,
                    },
                ],
            }],
            footprints: vec![CustomFootprintDef {
                id: "fp_usbc".into(),
                name: "USB_C_CUSTOM".into(),
                courtyard_w_mm: 9.0,
                courtyard_h_mm: 7.5,
                pads: vec![
                    CustomPadDef {
                        number: "1".into(),
                        x_mm: -1.0,
                        y_mm: 0.0,
                        w_mm: 0.4,
                        h_mm: 1.2,
                        drill_mm: 0.0,
                        layer: "F.Cu".into(),
                    },
                    CustomPadDef {
                        number: "2".into(),
                        x_mm: 0.0,
                        y_mm: 0.0,
                        w_mm: 0.4,
                        h_mm: 1.2,
                        drill_mm: 0.0,
                        layer: "F.Cu".into(),
                    },
                    CustomPadDef {
                        number: "3".into(),
                        x_mm: 1.0,
                        y_mm: 0.0,
                        w_mm: 0.4,
                        h_mm: 1.2,
                        drill_mm: 0.0,
                        layer: "F.Cu".into(),
                    },
                ],
            }],
            outline: BoardOutlinePolygon {
                // L-shaped arbitrary polygon
                vertices_mm: vec![
                    [0.0, 0.0],
                    [60.0, 0.0],
                    [60.0, 20.0],
                    [30.0, 20.0],
                    [30.0, 40.0],
                    [0.0, 40.0],
                ],
                cutout_circles: vec![[5.0, 5.0, 1.6]],
            },
            stackup: vec![
                StackupLayerDef {
                    name: "F.Cu".into(),
                    kind: "copper".into(),
                    thickness_um: 35.0,
                    er: 1.0,
                    tan_delta: 0.0,
                },
                StackupLayerDef {
                    name: "Prepreg1".into(),
                    kind: "dielectric".into(),
                    thickness_um: 110.0,
                    er: 4.1,
                    tan_delta: 0.015,
                },
                StackupLayerDef {
                    name: "In1.Cu".into(),
                    kind: "copper".into(),
                    thickness_um: 17.5,
                    er: 1.0,
                    tan_delta: 0.0,
                },
                StackupLayerDef {
                    name: "Core1".into(),
                    kind: "dielectric".into(),
                    thickness_um: 500.0,
                    er: 4.3,
                    tan_delta: 0.018,
                },
                StackupLayerDef {
                    name: "In2.Cu".into(),
                    kind: "copper".into(),
                    thickness_um: 17.5,
                    er: 1.0,
                    tan_delta: 0.0,
                },
                StackupLayerDef {
                    name: "Prepreg2".into(),
                    kind: "dielectric".into(),
                    thickness_um: 200.0,
                    er: 4.1,
                    tan_delta: 0.015,
                },
                StackupLayerDef {
                    name: "In3.Cu".into(),
                    kind: "copper".into(),
                    thickness_um: 17.5,
                    er: 1.0,
                    tan_delta: 0.0,
                },
                StackupLayerDef {
                    name: "Core2".into(),
                    kind: "dielectric".into(),
                    thickness_um: 500.0,
                    er: 4.3,
                    tan_delta: 0.018,
                },
                StackupLayerDef {
                    name: "In4.Cu".into(),
                    kind: "copper".into(),
                    thickness_um: 17.5,
                    er: 1.0,
                    tan_delta: 0.0,
                },
                StackupLayerDef {
                    name: "Prepreg3".into(),
                    kind: "dielectric".into(),
                    thickness_um: 110.0,
                    er: 4.1,
                    tan_delta: 0.015,
                },
                StackupLayerDef {
                    name: "B.Cu".into(),
                    kind: "copper".into(),
                    thickness_um: 35.0,
                    er: 1.0,
                    tan_delta: 0.0,
                },
            ],
            diff_pair_routes: vec![DiffPairRouteRequest {
                id: "USB_HS".into(),
                net_p: "USB_DP".into(),
                net_n: "USB_DM".into(),
                layer_name: "F.Cu".into(),
                start_mm: [5.0, 10.0],
                end_mm: [45.0, 10.0],
                trace_width_mm: 0.16,
                gap_mm: 0.16,
                target_length_mm: 48.0,
                max_skew_mm: 0.15,
            }],
            system_assembly: Some(SystemAssemblySpec {
                enclosure_inner_mm: [120.0, 80.0, 30.0],
                boards: vec![
                    SystemBoardPlacement {
                        board_id: "main_pcb".into(),
                        offset_mm: [5.0, 5.0, 2.0],
                        size_mm: [60.0, 40.0, 1.6],
                        power_w: 4.5,
                    },
                    SystemBoardPlacement {
                        board_id: "io_mezzanine".into(),
                        offset_mm: [70.0, 5.0, 2.0],
                        size_mm: [40.0, 40.0, 1.6],
                        power_w: 1.5,
                    },
                ],
                interconnects: vec![SystemInterconnect {
                    id: "PWR_HARNESS".into(),
                    from_board: "main_pcb".into(),
                    to_board: "io_mezzanine".into(),
                    length_mm: 80.0,
                    awg: 22,
                    current_a: 1.5,
                }],
            }),
        };

        let rep = run_hierarchical_pcb_system(&req).expect("hierarchical PCB system must succeed");
        assert!(
            rep.signoff_passed,
            "ERC={:?}, FP={:?}, SYS={:?}",
            rep.erc_issues, rep.footprint_issues, rep.system_assembly
        );
        assert_eq!(rep.copper_layer_count, 6);
        assert!(rep
            .flattened_components
            .iter()
            .any(|c| c.full_refdes == "U_PWR/R1"));
        assert!(rep.diff_pair_results[0].meander_bumps >= 1);
        assert!(rep.diff_pair_results[0].length_matched);
        assert!(rep.footprint_kicad_mods["fp_usbc"].contains("(footprint \"USB_C_CUSTOM\""));
    }
}
