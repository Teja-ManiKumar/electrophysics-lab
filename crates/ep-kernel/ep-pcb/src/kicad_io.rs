//! Bidirectional `.kicad_pcb` S-expression exporter/parser + RS-274X Gerber & Excellon drill output.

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
    let _ = writeln!(out, "(kicad_pcb (version 20240108) (generator \"electrophysics-lab\")");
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
    let _ = writeln!(out, "G04 Electrophysics Lab RS-274X {}*", layer.kicad_name());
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
    let end = line[start..].find(')')?;
    Some(line[start..start + end].trim().trim_matches('"').to_string())
}