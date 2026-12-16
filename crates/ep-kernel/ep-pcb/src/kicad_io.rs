//! Bidirectional `.kicad_pcb` S-expression exporter/parser + RS-274X Gerber & Excellon drill output.

use crate::footprints::{place_footprint, FootprintPackage, PadKind, PadShape, PlacedFootprint};
use crate::manufacturing::PcbAssembly;
use crate::polygon_pour::{compute_copper_pour_polygons, PourBooleanConfig};
use crate::pours::CopperPour;
use crate::stackup::{CopperLayer, PcbBoard, PcbStackup, TraceSegment, Via};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;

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

/// Parse a `.kicad_pcb` S-expression (produced by KiCad or `export_kicad_pcb`) back into `PcbBoard`.
pub fn parse_kicad_pcb(input: &str, name: &str, stackup: PcbStackup) -> Result<PcbBoard, String> {
    if !input.contains("(kicad_pcb") {
        return Err("missing (kicad_pcb root expression".to_string());
    }

    let mut net_names: BTreeMap<usize, String> = BTreeMap::new();
    let mut segments = Vec::new();
    let mut vias = Vec::new();
    let mut width_mm: f64 = 100.0;
    let mut height_mm: f64 = 80.0;

    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.starts_with("(net ") {
            if let Some((id, n_name)) = parse_net_line(line) {
                net_names.insert(id, n_name);
            }
        } else if line.starts_with("(general ") {
            if let Some((w, h)) = extract_pair(line, "(board_size ") {
                width_mm = w;
                height_mm = h;
            }
        } else if line.starts_with("(gr_rect ") && line.contains("Edge.Cuts") {
            if let (Some((x0, y0)), Some((x1, y1))) =
                (extract_pair(line, "(start "), extract_pair(line, "(end "))
            {
                let w = (x1 - x0).abs();
                let h = (y1 - y0).abs();
                if w > 0.0 && h > 0.0 {
                    width_mm = w;
                    height_mm = h;
                }
            }
        } else if line.starts_with("(segment ") {
            let (x1, y1) = extract_pair(line, "(start ").ok_or("segment missing start")?;
            let (x2, y2) = extract_pair(line, "(end ").ok_or("segment missing end")?;
            let w = extract_single_f64(line, "(width ").ok_or("segment missing width")?;
            let layer_s = extract_quoted(line, "(layer ").ok_or("segment missing layer")?;
            let layer = CopperLayer::from_kicad_name(&layer_s)
                .ok_or_else(|| format!("unsupported copper layer {layer_s}"))?;
            let net_id = extract_single_usize(line, "(net ").unwrap_or(0);
            let net = net_names.get(&net_id).cloned().unwrap_or_default();
            let id = extract_quoted(line, "(tstamp ")
                .or_else(|| extract_quoted(line, "(uuid "))
                .unwrap_or_else(|| format!("seg_{}", segments.len() + 1));
            let is_power_net = matches!(
                net.to_ascii_uppercase().as_str(),
                "VCC" | "VDD" | "GND" | "VSS" | "5V" | "3V3" | "+5V" | "+3V3"
            );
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
        } else if line.starts_with("(via ") {
            let (x, y) = extract_pair(line, "(at ").ok_or("via missing at")?;
            let size = extract_single_f64(line, "(size ").ok_or("via missing size")?;
            let drill = extract_single_f64(line, "(drill ").ok_or("via missing drill")?;
            let net_id = extract_single_usize(line, "(net ").unwrap_or(0);
            let net = net_names.get(&net_id).cloned().unwrap_or_default();
            let id = extract_quoted(line, "(tstamp ")
                .or_else(|| extract_quoted(line, "(uuid "))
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
    }

    Ok(PcbBoard {
        name: name.to_string(),
        width_mm,
        height_mm,
        stackup,
        segments,
        vias,
    })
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

fn parse_net_line(line: &str) -> Option<(usize, String)> {
    let rest = line.strip_prefix("(net ")?.trim_end_matches(')');
    let mut parts = rest.splitn(2, ' ');
    let id = parts.next()?.parse::<usize>().ok()?;
    let name = parts.next()?.trim().trim_matches('"').to_string();
    Some((id, name))
}

fn extract_pair(line: &str, key: &str) -> Option<(f64, f64)> {
    let start = line.find(key)? + key.len();
    let end = line[start..].find(')')?;
    let mut nums = line[start..start + end].split_whitespace();
    let a = nums.next()?.parse::<f64>().ok()?;
    let b = nums.next()?.parse::<f64>().ok()?;
    Some((a, b))
}

fn extract_single_f64(line: &str, key: &str) -> Option<f64> {
    let start = line.find(key)? + key.len();
    let end = line[start..].find(')')?;
    line[start..start + end].trim().parse::<f64>().ok()
}

fn extract_single_usize(line: &str, key: &str) -> Option<usize> {
    let start = line.find(key)? + key.len();
    let end = line[start..].find(')')?;
    line[start..start + end].trim().parse::<usize>().ok()
}

fn extract_quoted(line: &str, key: &str) -> Option<String> {
    let start = line.find(key)? + key.len();
    let rest = line[start..].trim_start();
    if let Some(after_quote) = rest.strip_prefix('"') {
        let end = after_quote.find('"')?;
        return Some(after_quote[..end].to_string());
    }
    let end = rest
        .find(|c: char| c == ')' || c.is_whitespace())
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    Some(rest[..end].to_string())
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
/// Parse a KiCad 7/8 `.kicad_pcb` S-expression (with footprints, pads, zones, segments & vias)
/// back into a canonical `PcbAssembly`.
pub fn parse_kicad_pcb_assembly(input: &str, name: &str) -> Result<PcbAssembly, String> {
    if !input.contains("(kicad_pcb") {
        return Err("missing (kicad_pcb root expression".to_string());
    }
    let is_4layer = input.contains("\"In1.Cu\"")
        || input.contains("\"In2.Cu\"")
        || input.contains("(layers 4)");
    let stackup = if is_4layer {
        PcbStackup::fr4_4layer_1oz()
    } else {
        PcbStackup::fr4_2layer_1oz()
    };
    let board = parse_kicad_pcb(input, name, stackup)?;

    let mut footprints: Vec<PlacedFootprint> = Vec::new();
    let mut pours: Vec<CopperPour> = Vec::new();

    struct FpAcc {
        pkg_str: String,
        bottom: bool,
        x: f64,
        y: f64,
        rot: f64,
        refdes: String,
        value: String,
        mpn: String,
        pin_nets: Vec<(String, String)>,
    }

    let mut cur_fp: Option<FpAcc> = None;
    let mut fp_depth: i32 = 0;

    let paren_delta = |s: &str| -> i32 {
        let mut d = 0i32;
        let mut in_str = false;
        let mut esc = false;
        for ch in s.chars() {
            if esc {
                esc = false;
                continue;
            }
            match ch {
                '\\' if in_str => esc = true,
                '"' => in_str = !in_str,
                '(' if !in_str => d += 1,
                ')' if !in_str => d -= 1,
                _ => {}
            }
        }
        d
    };

    for raw_line in input.lines() {
        let line = raw_line.trim();
        if cur_fp.is_none() && line.starts_with("(footprint ") {
            let pkg_str = extract_quoted(line, "(footprint ").unwrap_or_else(|| "R_0805".into());
            let bottom = extract_quoted(line, "(layer ")
                .map(|l| l == "B.Cu")
                .unwrap_or(false);
            fp_depth = paren_delta(line);
            cur_fp = Some(FpAcc {
                pkg_str,
                bottom,
                x: 0.0,
                y: 0.0,
                rot: 0.0,
                refdes: format!("U{}", footprints.len() + 1),
                value: String::new(),
                mpn: String::new(),
                pin_nets: Vec::new(),
            });
        } else if let Some(ref mut fp) = cur_fp {
            let depth_before = fp_depth;
            fp_depth += paren_delta(line);
            if fp_depth <= 0 {
                let done = cur_fp.take().unwrap();
                let pkg = parse_footprint_package(&done.pkg_str);
                let pairs: Vec<(&str, &str)> = done
                    .pin_nets
                    .iter()
                    .map(|(p, n)| (p.as_str(), n.as_str()))
                    .collect();
                footprints.push(place_footprint(
                    done.refdes,
                    done.value,
                    done.mpn,
                    pkg,
                    done.x,
                    done.y,
                    done.rot,
                    done.bottom,
                    &pairs,
                ));
                fp_depth = 0;
            } else if depth_before == 1 && line.starts_with("(at ") {
                let inner = line.trim_start_matches("(at ").trim_end_matches(')');
                let nums: Vec<f64> = inner
                    .split_whitespace()
                    .filter_map(|s| s.parse::<f64>().ok())
                    .collect();
                if nums.len() >= 2 {
                    fp.x = nums[0];
                    fp.y = nums[1];
                }
                if nums.len() >= 3 {
                    fp.rot = nums[2];
                }
            } else if line.starts_with("(layer ") && depth_before == 1 {
                if let Some(l) = extract_quoted(line, "(layer ") {
                    fp.bottom = l == "B.Cu";
                }
            } else if line.starts_with("(property \"Reference\"") {
                if let Some(v) = extract_second_quoted(line) {
                    fp.refdes = v;
                }
            } else if line.starts_with("(property \"Value\"") {
                if let Some(v) = extract_second_quoted(line) {
                    fp.value = v;
                }
            } else if line.starts_with("(property \"MPN\"") {
                if let Some(v) = extract_second_quoted(line) {
                    fp.mpn = v;
                }
            } else if line.starts_with("(fp_text reference ") {
                if let Some(v) = extract_quoted(line, "(fp_text reference ") {
                    fp.refdes = v;
                }
            } else if line.starts_with("(fp_text value ") {
                if let Some(v) = extract_quoted(line, "(fp_text value ") {
                    fp.value = v;
                }
            } else if line.starts_with("(pad ") {
                let pin = line
                    .strip_prefix("(pad \"")
                    .and_then(|r| r.split('"').next())
                    .unwrap_or("1")
                    .to_string();
                if let Some(net_pos) = line.find("(net ") {
                    let net_slice = &line[net_pos + 5..];
                    if let Some(q1) = net_slice.find('"') {
                        if let Some(q2) = net_slice[q1 + 1..].find('"') {
                            let net_name = net_slice[q1 + 1..q1 + 1 + q2].to_string();
                            if !net_name.is_empty() {
                                fp.pin_nets.push((pin, net_name));
                            }
                        }
                    }
                }
            }
        } else if line.starts_with("(zone ") {
            let net = extract_quoted(line, "(net_name ").unwrap_or_else(|| "GND".into());
            let layer_s = extract_quoted(line, "(layer ").unwrap_or_else(|| "B.Cu".into());
            let layer = CopperLayer::from_kicad_name(&layer_s).unwrap_or(CopperLayer::BCu);
            let id = extract_quoted(line, "(tstamp ")
                .or_else(|| extract_quoted(line, "(uuid "))
                .unwrap_or_else(|| format!("pour_{}", pours.len() + 1));
            let clearance = extract_single_f64(line, "(clearance ").unwrap_or(0.25);
            let mut xs = Vec::new();
            let mut ys = Vec::new();
            let mut rest = line;
            while let Some(pos) = rest.find("(xy ") {
                if let Some((x, y)) = extract_pair(&rest[pos..], "(xy ") {
                    xs.push(x);
                    ys.push(y);
                }
                rest = &rest[pos + 4..];
            }
            if !xs.is_empty() {
                let x0 = xs.iter().copied().fold(f64::INFINITY, f64::min);
                let x1 = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let y0 = ys.iter().copied().fold(f64::INFINITY, f64::min);
                let y1 = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                pours.push(CopperPour {
                    id,
                    net,
                    layer,
                    x0_mm: x0,
                    y0_mm: y0,
                    x1_mm: x1,
                    y1_mm: y1,
                    clearance_mm: clearance,
                    thermal_spoke_width_mm: 0.30,
                    thermal_gap_mm: 0.25,
                    solid_connect: false,
                });
            }
        }
    }

    Ok(PcbAssembly {
        board,
        footprints,
        pours,
    })
}

fn extract_second_quoted(line: &str) -> Option<String> {
    let mut parts = line.split('"');
    let _ = parts.next()?;
    let _ = parts.next()?;
    let _ = parts.next()?;
    Some(parts.next()?.to_string())
}
