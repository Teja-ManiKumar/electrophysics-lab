//! Bidirectional `.kicad_pcb` S-expression exporter/parser + RS-274X Gerber & Excellon drill output.

use crate::drc_rules_engine::{parse_sexpr_located, LocatedSExpr};
use crate::footprints::{
    place_footprint, FootprintPackage, LocalPad, PadKind, PadShape, PlacedFootprint,
};
use crate::manufacturing::PcbAssembly;
use crate::polygon_pour::{compute_copper_pour_polygons, PourBooleanConfig};
use crate::pours::CopperPour;
use crate::stackup::{CopperLayer, PcbBoard, PcbStackup, TraceSegment, Via};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KicadImportDiagnostic {
    pub line: usize,
    pub token: String,
    pub severity: String,
    pub message: String,
}

fn push_diag(
    diags: &mut Vec<KicadImportDiagnostic>,
    line: usize,
    token: impl Into<String>,
    severity: &str,
    message: impl Into<String>,
) {
    diags.push(KicadImportDiagnostic {
        line,
        token: token.into(),
        severity: severity.to_string(),
        message: message.into(),
    });
}

fn parse_finite_f64_tok(node: &LocatedSExpr, idx: usize, ctx: &str) -> Result<f64, String> {
    let items = node
        .as_list()
        .ok_or_else(|| format!("line {}: expected list for {ctx}", node.line()))?;
    let atom = items
        .get(idx)
        .and_then(LocatedSExpr::as_atom)
        .ok_or_else(|| format!("line {}: missing numeric arg #{idx} in {ctx}", node.line()))?;
    let val = atom
        .parse::<f64>()
        .map_err(|_| format!("line {}: invalid float '{atom}' in {ctx}", node.line()))?;
    if !val.is_finite() {
        return Err(format!(
            "line {}: non-finite float '{atom}' in {ctx}",
            node.line()
        ));
    }
    Ok(val)
}

fn parse_xy_node(node: &LocatedSExpr, ctx: &str) -> Result<(f64, f64), String> {
    Ok((
        parse_finite_f64_tok(node, 1, ctx)?,
        parse_finite_f64_tok(node, 2, ctx)?,
    ))
}

fn child_atom(node: &LocatedSExpr, tag: &str) -> Option<String> {
    node.find_child(tag)?
        .as_list()?
        .get(1)?
        .as_atom()
        .map(ToString::to_string)
}

fn is_power_net_name(net: &str) -> bool {
    let up = net.to_ascii_uppercase();
    matches!(
        up.as_str(),
        "VCC"
            | "VDD"
            | "GND"
            | "VSS"
            | "AGND"
            | "DGND"
            | "5V"
            | "3V3"
            | "+5V"
            | "+3V3"
            | "+12V"
            | "12V"
            | "+3.3V"
            | "+3.3VA"
            | "VBUS"
    )
}

fn parse_kicad_root(input: &str) -> Result<LocatedSExpr, String> {
    let docs = parse_sexpr_located(input)?;
    let root = docs
        .into_iter()
        .next()
        .ok_or_else(|| "empty .kicad_pcb document".to_string())?;
    if root.head() != Some("kicad_pcb") {
        return Err(format!(
            "line {}: expected (kicad_pcb ...) root expression, found '{}'",
            root.line(),
            root.head().unwrap_or("<atom>")
        ));
    }
    Ok(root)
}

fn detect_stackup_from_ast(root: &LocatedSExpr) -> PcbStackup {
    let mut has_inner = false;
    let mut board_thickness = 1.6_f64;
    if let Some(gen) = root.find_child("general") {
        if let Some(th) = gen.find_child("thickness") {
            if let Ok(t) = parse_finite_f64_tok(th, 1, "(general (thickness ...))") {
                if t > 0.0 && t <= 20.0 {
                    board_thickness = t;
                }
            }
        }
    }
    if let Some(layers) = root.find_child("layers") {
        if let Some(items) = layers.as_list() {
            for item in items.iter().skip(1) {
                if let Some(toks) = item.as_list() {
                    if let Some(name) = toks.get(1).and_then(LocatedSExpr::as_atom) {
                        if matches!(name, "In1.Cu" | "In2.Cu") {
                            has_inner = true;
                        }
                    }
                } else if item.as_atom() == Some("4") {
                    has_inner = true;
                }
            }
        }
    }
    let mut stackup = if has_inner {
        PcbStackup::fr4_4layer_1oz()
    } else {
        PcbStackup::fr4_2layer_1oz()
    };
    stackup.board_thickness_mm = board_thickness;
    stackup
}

fn collect_board_bounds_from_ast(
    root: &LocatedSExpr,
    diags: &mut Vec<KicadImportDiagnostic>,
) -> (f64, f64) {
    if let Some(gen) = root.find_child("general") {
        if let Some(bs) = gen.find_child("board_size") {
            if let Ok((w, h)) = parse_xy_node(bs, "(board_size ...)") {
                if w > 0.0 && h > 0.0 {
                    return (w, h);
                }
            }
        }
    }

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut extend = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    };

    for child in root.as_list().unwrap_or(&[]).iter().skip(1) {
        let head = match child.head() {
            Some(h) => h,
            None => continue,
        };
        if !matches!(
            head,
            "gr_rect" | "gr_line" | "gr_arc" | "gr_circle" | "gr_poly"
        ) {
            continue;
        }
        if child_atom(child, "layer").as_deref() != Some("Edge.Cuts") {
            continue;
        }
        match head {
            "gr_rect" | "gr_line" => {
                if let (Some(st), Some(en)) = (child.find_child("start"), child.find_child("end")) {
                    if let (Ok((x0, y0)), Ok((x1, y1))) =
                        (parse_xy_node(st, head), parse_xy_node(en, head))
                    {
                        extend(x0, y0);
                        extend(x1, y1);
                    }
                }
            }
            "gr_arc" => {
                if let Some(st) = child.find_child("start") {
                    if let Ok((x, y)) = parse_xy_node(st, "gr_arc.start") {
                        extend(x, y);
                    }
                }
                if let Some(mid) = child.find_child("mid") {
                    if let Ok((x, y)) = parse_xy_node(mid, "gr_arc.mid") {
                        extend(x, y);
                    }
                }
                if let Some(en) = child.find_child("end") {
                    if let Ok((x, y)) = parse_xy_node(en, "gr_arc.end") {
                        extend(x, y);
                    }
                }
            }
            "gr_circle" => {
                if let (Some(c), Some(en)) = (child.find_child("center"), child.find_child("end")) {
                    if let (Ok((cx, cy)), Ok((ex, ey))) = (
                        parse_xy_node(c, "gr_circle.center"),
                        parse_xy_node(en, "gr_circle.end"),
                    ) {
                        let r = (ex - cx).hypot(ey - cy);
                        extend(cx - r, cy - r);
                        extend(cx + r, cy + r);
                    }
                }
            }
            "gr_poly" => {
                if let Some(pts) = child.find_child("pts") {
                    for pt in pts.find_children("xy") {
                        if let Ok((x, y)) = parse_xy_node(pt, "gr_poly.xy") {
                            extend(x, y);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if min_x.is_finite() && max_x > min_x && max_y > min_y {
        return (max_x - min_x, max_y - min_y);
    }

    push_diag(
        diags,
        root.line(),
        "Edge.Cuts",
        "warning",
        "no valid Edge.Cuts outline or (board_size ...) found; defaulting to 100.0 x 80.0 mm",
    );
    (100.0, 80.0)
}

fn parse_board_from_root(
    root: &LocatedSExpr,
    name: &str,
    stackup: PcbStackup,
    diags: &mut Vec<KicadImportDiagnostic>,
) -> Result<(PcbBoard, BTreeMap<usize, String>), String> {
    let mut net_names: BTreeMap<usize, String> = BTreeMap::new();
    let mut segments = Vec::new();
    let mut vias = Vec::new();
    let (width_mm, height_mm) = collect_board_bounds_from_ast(root, diags);

    // Pass 1: collect all net definitions so segments/vias/zones can appear in any order.
    for child in root.find_children("net") {
        if let Some(items) = child.as_list() {
            if let (Some(id_s), Some(n_s)) = (
                items.get(1).and_then(LocatedSExpr::as_atom),
                items.get(2).and_then(LocatedSExpr::as_atom),
            ) {
                if let Ok(id) = id_s.parse::<usize>() {
                    net_names.insert(id, n_s.to_string());
                }
            }
        }
    }

    // Pass 2: parse copper segments, arcs, and vias.
    for child in root.as_list().unwrap_or(&[]).iter().skip(1) {
        match child.head() {
            Some("segment") => {
                let ln = child.line();
                let st = child
                    .find_child("start")
                    .ok_or_else(|| format!("line {ln}: segment missing (start x y)"))?;
                let en = child
                    .find_child("end")
                    .ok_or_else(|| format!("line {ln}: segment missing (end x y)"))?;
                let wd = child
                    .find_child("width")
                    .ok_or_else(|| format!("line {ln}: segment missing (width w)"))?;
                let (x1, y1) = parse_xy_node(st, "segment.start")?;
                let (x2, y2) = parse_xy_node(en, "segment.end")?;
                let w = parse_finite_f64_tok(wd, 1, "segment.width")?;
                if w <= 0.0 {
                    return Err(format!("line {ln}: segment width must be > 0, got {w}"));
                }
                let layer_s = child_atom(child, "layer")
                    .ok_or_else(|| format!("line {ln}: segment missing (layer ...)"))?;
                let layer = CopperLayer::from_kicad_name(&layer_s).ok_or_else(|| {
                    format!("line {ln}: unsupported copper layer '{layer_s}' in (segment ...)")
                })?;
                let net = if let Some(net_node) = child.find_child("net") {
                    let arg = net_node
                        .as_list()
                        .and_then(|v| v.get(1))
                        .and_then(LocatedSExpr::as_atom)
                        .unwrap_or("0");
                    if let Ok(net_id) = arg.parse::<usize>() {
                        net_names.get(&net_id).cloned().unwrap_or_default()
                    } else {
                        arg.to_string()
                    }
                } else {
                    String::new()
                };
                let id = child_atom(child, "tstamp")
                    .or_else(|| child_atom(child, "uuid"))
                    .unwrap_or_else(|| format!("seg_{}", segments.len() + 1));
                let is_power_net = is_power_net_name(&net);
                segments.push(TraceSegment {
                    id,
                    net,
                    layer,
                    x1_mm: x1,
                    y1_mm: y1,
                    x2_mm: x2,
                    y2_mm: y2,
                    width_mm: w,
                    is_power_net,
                    max_voltage_v: 5.0,
                });
            }
            Some("arc") => {
                push_diag(
                    diags,
                    child.line(),
                    "arc",
                    "warning",
                    "copper trace (arc ...) primitive is not yet converted to curved segments; skipped",
                );
            }
            Some("via") => {
                let ln = child.line();
                let at = child
                    .find_child("at")
                    .ok_or_else(|| format!("line {ln}: via missing (at x y)"))?;
                let sz = child
                    .find_child("size")
                    .ok_or_else(|| format!("line {ln}: via missing (size d)"))?;
                let dr = child
                    .find_child("drill")
                    .ok_or_else(|| format!("line {ln}: via missing (drill d)"))?;
                let (x, y) = parse_xy_node(at, "via.at")?;
                let size = parse_finite_f64_tok(sz, 1, "via.size")?;
                let drill = parse_finite_f64_tok(dr, 1, "via.drill")?;
                if size <= 0.0 || drill <= 0.0 {
                    return Err(format!(
                        "line {ln}: via size ({size}) and drill ({drill}) must be > 0"
                    ));
                }
                let net_id = child_atom(child, "net")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let net = net_names.get(&net_id).cloned().unwrap_or_default();
                let id = child_atom(child, "tstamp")
                    .or_else(|| child_atom(child, "uuid"))
                    .unwrap_or_else(|| format!("via_{}", vias.len() + 1));
                vias.push(Via {
                    id,
                    net,
                    x_mm: x,
                    y_mm: y,
                    drill_mm: drill,
                    pad_diameter_mm: size,
                });
            }
            Some("embedded_fonts") => {
                push_diag(
                    diags,
                    child.line(),
                    "embedded_fonts",
                    "info",
                    "ignored embedded font metadata",
                );
            }
            Some("group") => {
                push_diag(
                    diags,
                    child.line(),
                    "group",
                    "info",
                    "ignored layout grouping metadata",
                );
            }
            _ => {}
        }
    }

    Ok((
        PcbBoard {
            name: name.to_string(),
            width_mm,
            height_mm,
            stackup,
            segments,
            vias,
        },
        net_names,
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FabricationBundle {
    pub kicad_pcb: String,
    pub gerber_f_cu: String,
    pub gerber_b_cu: String,
    pub gerber_edge_cuts: String,
    pub excellon_drl: String,
    pub bundle_sha256: String,
}

/// Export a `PcbBoard` to canonical KiCad 7/8 S-expression `.kicad_pcb` format.
pub fn export_kicad_pcb(board: &PcbBoard) -> String {
    let mut nets: BTreeMap<String, usize> = BTreeMap::new();
    nets.insert(String::new(), 0);
    for seg in &board.segments {
        let next_id = nets.len();
        nets.entry(seg.net.clone()).or_insert(next_id);
    }
    for v in &board.vias {
        let next_id = nets.len();
        nets.entry(v.net.clone()).or_insert(next_id);
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "(kicad_pcb (version 20240108) (generator \"electrophysics-lab\")"
    );
    let _ = writeln!(
        out,
        "  (general (thickness {:.3}) (board_size {:.3} {:.3}))",
        board.stackup.board_thickness_mm, board.width_mm, board.height_mm
    );
    let _ = writeln!(out, "  (layers");
    let _ = writeln!(out, "    (0 \"F.Cu\" signal)");
    let _ = writeln!(out, "    (31 \"B.Cu\" signal)");
    let _ = writeln!(out, "    (44 \"Edge.Cuts\" user)");
    let _ = writeln!(out, "  )");

    for (name, id) in &nets {
        let _ = writeln!(out, "  (net {id} \"{name}\")");
    }

    // Board outline on Edge.Cuts
    let (w, h) = (board.width_mm, board.height_mm);
    let _ = writeln!(
        out,
        "  (gr_rect (start 0.000 0.000) (end {w:.3} {h:.3}) (layer \"Edge.Cuts\") (width 0.150))"
    );

    for seg in &board.segments {
        let net_id = nets[&seg.net];
        let _ = writeln!(
            out,
            "  (segment (start {:.4} {:.4}) (end {:.4} {:.4}) (width {:.4}) (layer \"{}\") (net {}) (tstamp \"{}\"))",
            seg.x1_mm,
            seg.y1_mm,
            seg.x2_mm,
            seg.y2_mm,
            seg.width_mm,
            seg.layer.kicad_name(),
            net_id,
            seg.id
        );
    }

    for v in &board.vias {
        let net_id = nets[&v.net];
        let _ = writeln!(
            out,
            "  (via (at {:.4} {:.4}) (size {:.4}) (drill {:.4}) (layers \"F.Cu\" \"B.Cu\") (net {}) (tstamp \"{}\"))",
            v.x_mm, v.y_mm, v.pad_diameter_mm, v.drill_mm, net_id, v.id
        );
    }

    out.push_str(")\n");
    out
}

/// Parse a `.kicad_pcb` S-expression (KiCad 5/6/7/8/9 or `export_kicad_pcb`) into `PcbBoard`.
pub fn parse_kicad_pcb(input: &str, name: &str, stackup: PcbStackup) -> Result<PcbBoard, String> {
    let root = parse_kicad_root(input)?;
    let mut diags = Vec::new();
    let (board, _nets) = parse_board_from_root(&root, name, stackup, &mut diags)?;
    Ok(board)
}

fn mm_to_gerber_coord(mm: f64) -> i64 {
    (mm * 1_000_000.0).round() as i64
}

fn export_copper_gerber(board: &PcbBoard, layer: CopperLayer) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "G04 Electrophysics Lab RS-274X {}*",
        layer.kicad_name()
    );
    let _ = writeln!(out, "%MOMM*%");
    let _ = writeln!(out, "%FSLAX46Y46*%");
    let _ = writeln!(out, "%LPD*%");

    // Assign deterministic D-code apertures starting at D10
    let mut apertures: BTreeMap<i64, usize> = BTreeMap::new();
    let mut next_d = 10usize;
    for seg in board.segments.iter().filter(|s| s.layer == layer) {
        let key = (seg.width_mm * 1000.0).round() as i64;
        if let std::collections::btree_map::Entry::Vacant(e) = apertures.entry(key) {
            let _ = writeln!(out, "%ADD{}C,{:.4}*%", next_d, seg.width_mm);
            e.insert(next_d);
            next_d += 1;
        }
    }
    for v in &board.vias {
        let key = (v.pad_diameter_mm * 1000.0).round() as i64;
        if let std::collections::btree_map::Entry::Vacant(e) = apertures.entry(key) {
            let _ = writeln!(out, "%ADD{}C,{:.4}*%", next_d, v.pad_diameter_mm);
            e.insert(next_d);
            next_d += 1;
        }
    }

    for seg in board.segments.iter().filter(|s| s.layer == layer) {
        let key = (seg.width_mm * 1000.0).round() as i64;
        let d = apertures[&key];
        let _ = writeln!(out, "D{d}*");
        let _ = writeln!(
            out,
            "X{}Y{}D02*",
            mm_to_gerber_coord(seg.x1_mm),
            mm_to_gerber_coord(seg.y1_mm)
        );
        let _ = writeln!(
            out,
            "X{}Y{}D01*",
            mm_to_gerber_coord(seg.x2_mm),
            mm_to_gerber_coord(seg.y2_mm)
        );
    }

    for v in &board.vias {
        let key = (v.pad_diameter_mm * 1000.0).round() as i64;
        let d = apertures[&key];
        let _ = writeln!(out, "D{d}*");
        let _ = writeln!(
            out,
            "X{}Y{}D03*",
            mm_to_gerber_coord(v.x_mm),
            mm_to_gerber_coord(v.y_mm)
        );
    }

    let _ = writeln!(out, "M02*");
    out
}

fn export_edge_cuts_gerber(board: &PcbBoard) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "G04 Electrophysics Lab RS-274X Edge.Cuts*");
    let _ = writeln!(out, "%MOMM*%");
    let _ = writeln!(out, "%FSLAX46Y46*%");
    let _ = writeln!(out, "%ADD10C,0.1500*%");
    let _ = writeln!(out, "D10*");
    let w = mm_to_gerber_coord(board.width_mm);
    let h = mm_to_gerber_coord(board.height_mm);
    let _ = writeln!(out, "X0Y0D02*");
    let _ = writeln!(out, "X{w}Y0D01*");
    let _ = writeln!(out, "X{w}Y{h}D01*");
    let _ = writeln!(out, "X0Y{h}D01*");
    let _ = writeln!(out, "X0Y0D01*");
    let _ = writeln!(out, "M02*");
    out
}

fn export_excellon_drill(board: &PcbBoard) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "M48");
    let _ = writeln!(out, "METRIC,TZ");
    let mut tools: BTreeMap<i64, usize> = BTreeMap::new();
    let mut next_t = 1usize;
    for v in &board.vias {
        let key = (v.drill_mm * 1000.0).round() as i64;
        if let std::collections::btree_map::Entry::Vacant(e) = tools.entry(key) {
            let _ = writeln!(out, "T{next_t:02}C{:.4}", v.drill_mm);
            e.insert(next_t);
            next_t += 1;
        }
    }
    let _ = writeln!(out, "%");
    for (key, t_num) in &tools {
        let _ = writeln!(out, "T{t_num:02}");
        for v in &board.vias {
            if (v.drill_mm * 1000.0).round() as i64 == *key {
                let _ = writeln!(out, "X{:.4}Y{:.4}", v.x_mm, v.y_mm);
            }
        }
    }
    let _ = writeln!(out, "M30");
    out
}

/// Generate a complete, SHA-256-sealed KiCad + Gerber RS-274X + Excellon fabrication bundle.
pub fn export_fabrication_bundle(board: &PcbBoard) -> FabricationBundle {
    let kicad_pcb = export_kicad_pcb(board);
    let gerber_f_cu = export_copper_gerber(board, CopperLayer::FCu);
    let gerber_b_cu = export_copper_gerber(board, CopperLayer::BCu);
    let gerber_edge_cuts = export_edge_cuts_gerber(board);
    let excellon_drl = export_excellon_drill(board);

    let mut hasher = Sha256::new();
    hasher.update(kicad_pcb.as_bytes());
    hasher.update(gerber_f_cu.as_bytes());
    hasher.update(gerber_b_cu.as_bytes());
    hasher.update(gerber_edge_cuts.as_bytes());
    hasher.update(excellon_drl.as_bytes());
    let digest = hasher.finalize();
    let mut bundle_sha256 = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut bundle_sha256, "{b:02x}");
    }

    FabricationBundle {
        kicad_pcb,
        gerber_f_cu,
        gerber_b_cu,
        gerber_edge_cuts,
        excellon_drl,
        bundle_sha256,
    }
}

fn parse_footprint_package(name: &str) -> FootprintPackage {
    let lower = name.to_ascii_lowercase();
    if lower.contains("0603") {
        FootprintPackage::Smd0603
    } else if lower.contains("0805") {
        FootprintPackage::Smd0805
    } else if lower.contains("1206") {
        FootprintPackage::Smd1206
    } else if lower.contains("sot-223") || lower.contains("sot223") {
        FootprintPackage::Sot223
    } else if lower.contains("sot-23") || lower.contains("sot23") {
        FootprintPackage::Sot23
    } else if lower.contains("soic-8") || lower.contains("soic8") {
        FootprintPackage::Soic8
    } else if lower.contains("dip-16") || lower.contains("dip16") {
        FootprintPackage::Dip16
    } else if lower.contains("dip-8") || lower.contains("dip8") {
        FootprintPackage::Dip8
    } else if lower.contains("axial") {
        FootprintPackage::AxialTht
    } else if lower.contains("tqfp-32") || lower.contains("tqfp32") {
        FootprintPackage::Tqfp32
    } else if lower.contains("usb_c") || lower.contains("usbcreceptacle") {
        FootprintPackage::UsbCReceptacle
    } else if lower.contains("to-220") || lower.contains("to220") {
        FootprintPackage::To220
    } else if lower.contains("qfn-24") || lower.contains("qfn24") {
        FootprintPackage::Qfn24
    } else if lower.contains("mountinghole") {
        FootprintPackage::MountingHoleM3
    } else if let Some(idx) = lower.find("1x") {
        let digits: String = lower[idx + 2..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let n = digits.parse::<usize>().unwrap_or(4).clamp(1, 20);
        FootprintPackage::PinHeader1xN(n)
    } else {
        FootprintPackage::Smd0805
    }
}

/// Export a complete `PcbAssembly` (2L/4L stackup, footprints, pads, pours, traces, vias)
/// to canonical KiCad 7/8 `.kicad_pcb` S-expression format.
fn deterministic_kicad_uuid(seed: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ep-pcb/kicad-uuid/v1:");
    hasher.update(seed.as_bytes());
    let d = hasher.finalize();
    let b6 = (d[6] & 0x0f) | 0x40;
    let b8 = (d[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        d[0], d[1], d[2], d[3], d[4], d[5], b6, d[7], b8, d[9], d[10], d[11], d[12], d[13], d[14], d[15]
    )
}

pub fn export_kicad_pcb_assembly(assembly: &PcbAssembly) -> String {
    let board = &assembly.board;
    let mut nets: BTreeMap<String, usize> = BTreeMap::new();
    nets.insert(String::new(), 0);
    for seg in &board.segments {
        let next_id = nets.len();
        nets.entry(seg.net.clone()).or_insert(next_id);
    }
    for v in &board.vias {
        let next_id = nets.len();
        nets.entry(v.net.clone()).or_insert(next_id);
    }
    for fp in &assembly.footprints {
        for net in fp.pin_nets.values() {
            let next_id = nets.len();
            nets.entry(net.clone()).or_insert(next_id);
        }
    }
    for pour in &assembly.pours {
        let next_id = nets.len();
        nets.entry(pour.net.clone()).or_insert(next_id);
    }

    let mut out = String::new();
    let _ = writeln!(out, "(kicad_pcb (version 20221018) (generator pcbnew)");
    let _ = writeln!(
        out,
        "  (general (thickness {:.3}))",
        board.stackup.board_thickness_mm
    );
    let _ = writeln!(out, "  (paper \"A4\")");
    let _ = writeln!(out, "  (layers");
    let _ = writeln!(out, "    (0 \"F.Cu\" signal)");
    if board.stackup.layer_count >= 4 {
        let _ = writeln!(out, "    (1 \"In1.Cu\" power)");
        let _ = writeln!(out, "    (2 \"In2.Cu\" signal)");
    }
    let _ = writeln!(out, "    (31 \"B.Cu\" signal)");
    let _ = writeln!(out, "    (34 \"B.Paste\" user)");
    let _ = writeln!(out, "    (35 \"F.Paste\" user)");
    let _ = writeln!(out, "    (36 \"B.SilkS\" user \"B.Silkscreen\")");
    let _ = writeln!(out, "    (37 \"F.SilkS\" user \"F.Silkscreen\")");
    let _ = writeln!(out, "    (38 \"B.Mask\" user)");
    let _ = writeln!(out, "    (39 \"F.Mask\" user)");
    let _ = writeln!(out, "    (44 \"Edge.Cuts\" user)");
    let _ = writeln!(out, "    (46 \"B.CrtYd\" user \"B.Courtyard\")");
    let _ = writeln!(out, "    (47 \"F.CrtYd\" user \"F.Courtyard\")");
    let _ = writeln!(out, "    (48 \"B.Fab\" user)");
    let _ = writeln!(out, "    (49 \"F.Fab\" user)");
    let _ = writeln!(out, "  )");
    let _ = writeln!(out, "  (setup");
    let _ = writeln!(out, "    (pad_to_mask_clearance 0)");
    let _ = writeln!(out, "  )");

    let mut nets_by_id: Vec<(usize, &str)> = nets.iter().map(|(n, &id)| (id, n.as_str())).collect();
    nets_by_id.sort_by_key(|(id, _)| *id);
    for (id, name) in nets_by_id {
        let _ = writeln!(out, "  (net {id} \"{name}\")");
    }

    let (w, h) = (board.width_mm, board.height_mm);
    let outline_uuid = deterministic_kicad_uuid(&format!("edge:{}:{w:.3}:{h:.3}", board.name));
    let _ = writeln!(
        out,
        "  (gr_rect (start 0.000 0.000) (end {w:.3} {h:.3}) (stroke (width 0.150) (type solid)) (fill none) (layer \"Edge.Cuts\") (tstamp \"{outline_uuid}\"))"
    );

    for (fp_idx, fp) in assembly.footprints.iter().enumerate() {
        let layer = if fp.bottom_side { "B.Cu" } else { "F.Cu" };
        let silk_layer = if fp.bottom_side { "B.SilkS" } else { "F.SilkS" };
        let fab_layer = if fp.bottom_side { "B.Fab" } else { "F.Fab" };
        let pkg = fp.package.canonical_name();
        let fp_uuid = deterministic_kicad_uuid(&format!("fp:{fp_idx}:{}", fp.refdes));
        let ref_uuid = deterministic_kicad_uuid(&format!("fp_ref:{fp_idx}:{}", fp.refdes));
        let val_uuid = deterministic_kicad_uuid(&format!("fp_val:{fp_idx}:{}", fp.refdes));
        let _ = writeln!(out, "  (footprint \"ep:{pkg}\" (layer \"{layer}\")");
        let _ = writeln!(out, "    (tstamp \"{fp_uuid}\")");
        let _ = writeln!(
            out,
            "    (at {:.4} {:.4} {:.2})",
            fp.x_mm, fp.y_mm, fp.rotation_deg
        );
        let _ = writeln!(
            out,
            "    (fp_text reference \"{}\" (at 0 -2.0) (layer \"{silk_layer}\") hide (effects (font (size 1 1) (thickness 0.15))) (tstamp \"{ref_uuid}\"))",
            fp.refdes
        );
        let _ = writeln!(
            out,
            "    (fp_text value \"{}\" (at 0 2.0) (layer \"{fab_layer}\") hide (effects (font (size 1 1) (thickness 0.15))) (tstamp \"{val_uuid}\"))",
            fp.value
        );
        if !fp.mpn.is_empty() {
            let _ = writeln!(out, "    (property \"MPN\" \"{}\")", fp.mpn);
        }
        for (pad_idx, pad) in fp.local_pads.iter().enumerate() {
            let kind_s = match pad.kind {
                PadKind::Smd => "smd",
                PadKind::ThroughHole => "thru_hole",
            };
            let shape_s = match pad.shape {
                PadShape::Rect => "rect",
                PadShape::Circle => "circle",
                PadShape::Oval => "oval",
            };
            let net_name = fp.pin_nets.get(&pad.pin).map(String::as_str).unwrap_or("");
            let net_id = nets.get(net_name).copied().unwrap_or(0);
            let drill_clause = if pad.kind == PadKind::ThroughHole && pad.drill_mm > 0.0 {
                format!(" (drill {:.4})", pad.drill_mm)
            } else {
                String::new()
            };
            let layers_clause = if pad.kind == PadKind::ThroughHole {
                "(layers \"*.Cu\" \"*.Mask\")"
            } else if fp.bottom_side {
                "(layers \"B.Cu\" \"B.Paste\" \"B.Mask\")"
            } else {
                "(layers \"F.Cu\" \"F.Paste\" \"F.Mask\")"
            };
            let pad_uuid = deterministic_kicad_uuid(&format!("pad:{fp_idx}:{pad_idx}:{}", pad.pin));
            let _ = writeln!(
                out,
                "    (pad \"{}\" {} {} (at {:.4} {:.4}) (size {:.4} {:.4}){} {} (net {} \"{}\") (tstamp \"{}\"))",
                pad.pin, kind_s, shape_s, pad.x_mm, pad.y_mm, pad.width_mm, pad.height_mm,
                drill_clause, layers_clause, net_id, net_name, pad_uuid
            );
        }
        let _ = writeln!(out, "  )");
    }

    for (seg_idx, seg) in board.segments.iter().enumerate() {
        let net_id = nets.get(&seg.net).copied().unwrap_or(0);
        let seg_uuid = deterministic_kicad_uuid(&format!("seg:{seg_idx}:{}", seg.id));
        let _ = writeln!(
            out,
            "  (segment (start {:.4} {:.4}) (end {:.4} {:.4}) (width {:.4}) (layer \"{}\") (net {}) (tstamp \"{}\"))",
            seg.x1_mm, seg.y1_mm, seg.x2_mm, seg.y2_mm, seg.width_mm, seg.layer.kicad_name(), net_id, seg_uuid
        );
    }

    for (via_idx, v) in board.vias.iter().enumerate() {
        let net_id = nets.get(&v.net).copied().unwrap_or(0);
        let via_uuid = deterministic_kicad_uuid(&format!("via:{via_idx}:{}", v.id));
        let _ = writeln!(
            out,
            "  (via (at {:.4} {:.4}) (size {:.4}) (drill {:.4}) (layers \"F.Cu\" \"B.Cu\") (net {}) (tstamp \"{}\"))",
            v.x_mm, v.y_mm, v.pad_diameter_mm, v.drill_mm, net_id, via_uuid
        );
    }

    for (pour_idx, pour) in assembly.pours.iter().enumerate() {
        let net_id = nets.get(&pour.net).copied().unwrap_or(0);
        let zone_uuid = deterministic_kicad_uuid(&format!("zone:{pour_idx}:{}", pour.id));
        let mut filled_clause = String::new();
        if let Ok(bool_res) = compute_copper_pour_polygons(
            pour,
            board,
            &assembly.footprints,
            &PourBooleanConfig::default(),
        ) {
            for island in &bool_res.islands {
                let polys: Vec<&[crate::polygon_pour::Point2D]> =
                    if !island.filled_polygons.is_empty() {
                        island.filled_polygons.iter().map(Vec::as_slice).collect()
                    } else if island.vertices.len() >= 3 {
                        vec![island.vertices.as_slice()]
                    } else {
                        Vec::new()
                    };
                for poly in polys {
                    if poly.len() >= 3 {
                        let pts_str: String = poly
                            .iter()
                            .map(|v| format!("(xy {:.4} {:.4})", v.x_mm, v.y_mm))
                            .collect::<Vec<_>>()
                            .join(" ");
                        let _ = write!(
                            filled_clause,
                            " (filled_polygon (layer \"{}\") (pts {pts_str}))",
                            pour.layer.kicad_name()
                        );
                    }
                }
            }
        }
        let _ = writeln!(
            out,
            "  (zone (net {}) (net_name \"{}\") (layer \"{}\") (tstamp \"{}\") (hatch edge 0.5) (connect_pads (clearance {:.3})) (min_thickness 0.25) (fill yes (thermal_gap {:.3}) (thermal_bridge_width {:.3})) (polygon (pts (xy {:.3} {:.3}) (xy {:.3} {:.3}) (xy {:.3} {:.3}) (xy {:.3} {:.3}))){filled_clause})",
            net_id, pour.net, pour.layer.kicad_name(), zone_uuid, pour.clearance_mm,
            pour.thermal_gap_mm, pour.thermal_spoke_width_mm,
            pour.x0_mm, pour.y0_mm, pour.x1_mm, pour.y0_mm, pour.x1_mm, pour.y1_mm, pour.x0_mm, pour.y1_mm
        );
    }

    out.push_str(")\n");
    out
}
/// Parse a KiCad 5/6/7/8/9 `.kicad_pcb` S-expression with structured import diagnostics.
pub fn parse_kicad_pcb_assembly_with_diagnostics(
    input: &str,
    name: &str,
) -> Result<(PcbAssembly, Vec<KicadImportDiagnostic>), String> {
    let root = parse_kicad_root(input)?;
    let mut diags = Vec::new();
    let stackup = detect_stackup_from_ast(&root);
    let (board, net_names) = parse_board_from_root(&root, name, stackup, &mut diags)?;

    let mut footprints: Vec<PlacedFootprint> = Vec::new();
    let mut pours: Vec<CopperPour> = Vec::new();

    for child in root.as_list().unwrap_or(&[]).iter().skip(1) {
        match child.head() {
            Some("footprint" | "module") => {
                let items = child.as_list().unwrap_or(&[]);
                let pkg_str = items
                    .get(1)
                    .and_then(LocatedSExpr::as_atom)
                    .unwrap_or("R_0805")
                    .to_string();
                let bottom = child_atom(child, "layer").as_deref() == Some("B.Cu");
                let (mut x, mut y, mut rot) = (0.0, 0.0, 0.0);
                if let Some(at) = child.find_child("at") {
                    x = parse_finite_f64_tok(at, 1, "footprint.at.x")?;
                    y = parse_finite_f64_tok(at, 2, "footprint.at.y")?;
                    if at.as_list().is_some_and(|v| v.len() > 3) {
                        rot = parse_finite_f64_tok(at, 3, "footprint.at.rot").unwrap_or(0.0);
                    }
                }
                let mut refdes = format!("U{}", footprints.len() + 1);
                let mut value = String::new();
                let mut mpn = String::new();
                let mut pin_nets: Vec<(String, String)> = Vec::new();
                let mut parsed_pads: Vec<LocalPad> = Vec::new();

                for sub in items.iter().skip(2) {
                    match sub.head() {
                        Some("property") => {
                            let sl = sub.as_list().unwrap_or(&[]);
                            let key = sl.get(1).and_then(LocatedSExpr::as_atom).unwrap_or("");
                            let val = sl.get(2).and_then(LocatedSExpr::as_atom).unwrap_or("");
                            match key {
                                "Reference" => refdes = val.to_string(),
                                "Value" => value = val.to_string(),
                                "MPN" => mpn = val.to_string(),
                                _ => {}
                            }
                        }
                        Some("fp_text") => {
                            let sl = sub.as_list().unwrap_or(&[]);
                            let kind = sl.get(1).and_then(LocatedSExpr::as_atom).unwrap_or("");
                            let val = sl.get(2).and_then(LocatedSExpr::as_atom).unwrap_or("");
                            match kind {
                                "reference" => refdes = val.to_string(),
                                "value" => value = val.to_string(),
                                _ => {}
                            }
                        }
                        Some("pad") => {
                            let pl = sub.as_list().unwrap_or(&[]);
                            let pin = pl
                                .get(1)
                                .and_then(LocatedSExpr::as_atom)
                                .unwrap_or("1")
                                .to_string();
                            let kind_tok =
                                pl.get(2).and_then(LocatedSExpr::as_atom).unwrap_or("smd");
                            let shape_tok =
                                pl.get(3).and_then(LocatedSExpr::as_atom).unwrap_or("rect");
                            let kind = match kind_tok {
                                "thru_hole" | "np_thru_hole" => PadKind::ThroughHole,
                                _ => PadKind::Smd,
                            };
                            let shape = match shape_tok {
                                "circle" => PadShape::Circle,
                                "oval" => PadShape::Oval,
                                "rect" => PadShape::Rect,
                                other => {
                                    push_diag(
                                        &mut diags,
                                        sub.line(),
                                        other,
                                        "info",
                                        format!("pad shape '{other}' on {refdes}.{pin} approximated as rect"),
                                    );
                                    PadShape::Rect
                                }
                            };
                            let (mut px, mut py, mut prot) = (0.0, 0.0, 0.0);
                            if let Some(pat) = sub.find_child("at") {
                                px = parse_finite_f64_tok(pat, 1, "pad.at.x").unwrap_or(0.0);
                                py = parse_finite_f64_tok(pat, 2, "pad.at.y").unwrap_or(0.0);
                                if pat.as_list().is_some_and(|v| v.len() > 3) {
                                    prot =
                                        parse_finite_f64_tok(pat, 3, "pad.at.rot").unwrap_or(0.0);
                                }
                            }
                            let (mut pw, mut ph) = (0.6, 0.6);
                            if let Some(psz) = sub.find_child("size") {
                                pw = parse_finite_f64_tok(psz, 1, "pad.size.w").unwrap_or(0.6);
                                ph = parse_finite_f64_tok(psz, 2, "pad.size.h").unwrap_or(pw);
                            }
                            // Rotate pad footprint rectangle into footprint-local axis alignment for rotated 90/270 deg pads.
                            let rel_rot = ((prot - rot).rem_euclid(180.0) - 90.0).abs();
                            let (eff_w, eff_h) = if rel_rot < 45.0 { (ph, pw) } else { (pw, ph) };
                            let drill_mm = if let Some(dr) = sub.find_child("drill") {
                                dr.as_list()
                                    .and_then(|v| {
                                        v.iter().skip(1).find_map(|tok| {
                                            tok.as_atom().and_then(|s| s.parse::<f64>().ok())
                                        })
                                    })
                                    .filter(|d| d.is_finite() && *d >= 0.0)
                                    .unwrap_or(0.0)
                            } else {
                                0.0
                            };
                            if kind_tok != "np_thru_hole" {
                                parsed_pads.push(LocalPad {
                                    pin: pin.clone(),
                                    kind,
                                    shape,
                                    x_mm: px,
                                    y_mm: py,
                                    width_mm: eff_w.max(0.05),
                                    height_mm: eff_h.max(0.05),
                                    drill_mm,
                                });
                            }
                            if let Some(net_node) = sub.find_child("net") {
                                let nl = net_node.as_list().unwrap_or(&[]);
                                let net_name = if let Some(name_tok) =
                                    nl.get(2).and_then(LocatedSExpr::as_atom)
                                {
                                    name_tok.to_string()
                                } else if let Some(id_tok) = nl
                                    .get(1)
                                    .and_then(LocatedSExpr::as_atom)
                                    .and_then(|s| s.parse::<usize>().ok())
                                {
                                    net_names.get(&id_tok).cloned().unwrap_or_default()
                                } else {
                                    String::new()
                                };
                                if !net_name.is_empty() {
                                    pin_nets.push((pin, net_name));
                                }
                            }
                        }
                        _ => {}
                    }
                }

                let pkg = parse_footprint_package(&pkg_str);
                let pairs: Vec<(&str, &str)> = pin_nets
                    .iter()
                    .map(|(p, n)| (p.as_str(), n.as_str()))
                    .collect();
                let mut placed =
                    place_footprint(refdes, value, mpn, pkg, x, y, rot, bottom, &pairs);
                // Preserve real third-party pad positions/dimensions/drills for non-ep footprints.
                if !pkg_str.starts_with("ep:") && !parsed_pads.is_empty() {
                    let mut min_x = f64::INFINITY;
                    let mut max_x = f64::NEG_INFINITY;
                    let mut min_y = f64::INFINITY;
                    let mut max_y = f64::NEG_INFINITY;
                    for p in &parsed_pads {
                        min_x = min_x.min(p.x_mm - 0.5 * p.width_mm);
                        max_x = max_x.max(p.x_mm + 0.5 * p.width_mm);
                        min_y = min_y.min(p.y_mm - 0.5 * p.height_mm);
                        max_y = max_y.max(p.y_mm + 0.5 * p.height_mm);
                    }
                    if min_x.is_finite() && max_x > min_x && max_y > min_y {
                        placed.courtyard_w_mm = (max_x - min_x + 0.5).max(1.0);
                        placed.courtyard_h_mm = (max_y - min_y + 0.5).max(1.0);
                    }
                    placed.local_pads = parsed_pads;
                }
                footprints.push(placed);
            }
            Some("zone") => {
                if child.find_child("keepout").is_some() {
                    push_diag(
                        &mut diags,
                        child.line(),
                        "keepout",
                        "info",
                        "skipped keepout zone (non-copper)",
                    );
                    continue;
                }
                let net_name = child_atom(child, "net_name").unwrap_or_else(|| {
                    let nid = child_atom(child, "net")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    net_names.get(&nid).cloned().unwrap_or_else(|| "GND".into())
                });
                let mut zone_layers: Vec<String> = Vec::new();
                if let Some(l) = child_atom(child, "layer") {
                    zone_layers.push(l);
                }
                if let Some(ls) = child.find_child("layers") {
                    for tok in ls.as_list().unwrap_or(&[]).iter().skip(1) {
                        if let Some(s) = tok.as_atom() {
                            zone_layers.push(s.to_string());
                        }
                    }
                }
                if zone_layers.is_empty() {
                    zone_layers.push("B.Cu".to_string());
                }
                let base_id = child_atom(child, "tstamp")
                    .or_else(|| child_atom(child, "uuid"))
                    .unwrap_or_else(|| format!("pour_{}", pours.len() + 1));
                let clearance = child
                    .find_child("connect_pads")
                    .and_then(|cp| cp.find_child("clearance"))
                    .and_then(|cl| parse_finite_f64_tok(cl, 1, "zone.clearance").ok())
                    .filter(|c| *c >= 0.0)
                    .unwrap_or(0.25);
                let (thermal_gap, thermal_spoke) = if let Some(fill) = child.find_child("fill") {
                    (
                        fill.find_child("thermal_gap")
                            .and_then(|g| parse_finite_f64_tok(g, 1, "zone.thermal_gap").ok())
                            .filter(|v| *v >= 0.0)
                            .unwrap_or(0.25),
                        fill.find_child("thermal_bridge_width")
                            .and_then(|w| {
                                parse_finite_f64_tok(w, 1, "zone.thermal_bridge_width").ok()
                            })
                            .filter(|v| *v > 0.0)
                            .unwrap_or(0.30),
                    )
                } else {
                    (0.25, 0.30)
                };

                let mut x0 = f64::INFINITY;
                let mut x1 = f64::NEG_INFINITY;
                let mut y0 = f64::INFINITY;
                let mut y1 = f64::NEG_INFINITY;
                if let Some(poly) = child.find_child("polygon") {
                    if let Some(pts) = poly.find_child("pts") {
                        for pt in pts.find_children("xy") {
                            if let Ok((px, py)) = parse_xy_node(pt, "zone.polygon.xy") {
                                x0 = x0.min(px);
                                x1 = x1.max(px);
                                y0 = y0.min(py);
                                y1 = y1.max(py);
                            }
                        }
                    }
                }
                if !x0.is_finite() || !y0.is_finite() {
                    push_diag(
                        &mut diags,
                        child.line(),
                        "zone",
                        "warning",
                        "zone missing (polygon (pts ...)); skipped",
                    );
                    continue;
                }
                for (li, layer_s) in zone_layers.iter().enumerate() {
                    let Some(layer) = CopperLayer::from_kicad_name(layer_s) else {
                        push_diag(
                            &mut diags,
                            child.line(),
                            layer_s,
                            "warning",
                            format!("zone layer '{layer_s}' is outside supported 4-layer stackup; skipped"),
                        );
                        continue;
                    };
                    let id = if zone_layers.len() > 1 {
                        format!("{base_id}_{li}")
                    } else {
                        base_id.clone()
                    };
                    pours.push(CopperPour {
                        id,
                        net: net_name.clone(),
                        layer,
                        x0_mm: x0,
                        y0_mm: y0,
                        x1_mm: x1,
                        y1_mm: y1,
                        clearance_mm: clearance,
                        thermal_spoke_width_mm: thermal_spoke,
                        thermal_gap_mm: thermal_gap,
                        solid_connect: false,
                    });
                }
            }
            _ => {}
        }
    }

    Ok((
        PcbAssembly {
            board,
            footprints,
            pours,
        },
        diags,
    ))
}

/// Parse a KiCad 5/6/7/8/9 `.kicad_pcb` S-expression (with footprints, pads, zones, segments & vias)
/// back into a canonical `PcbAssembly`.
pub fn parse_kicad_pcb_assembly(input: &str, name: &str) -> Result<PcbAssembly, String> {
    parse_kicad_pcb_assembly_with_diagnostics(input, name).map(|(asm, _)| asm)
}
