//! Wave 10D (#185) — Lossless KiCad 8 `.kicad_sch` S-Expression Exporter & Parser.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KicadSchSymbol {
    pub lib_id: String,
    pub refdes: String,
    pub value: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub rotation_deg: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KicadSchWire {
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KicadSchLabel {
    pub text: String,
    pub x_mm: f64,
    pub y_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KicadSchematic {
    pub title: String,
    pub symbols: Vec<KicadSchSymbol>,
    pub wires: Vec<KicadSchWire>,
    pub labels: Vec<KicadSchLabel>,
}

fn sch_uuid(seed: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"ep-pcb/kicad-sch-uuid/v1:");
    h.update(seed.as_bytes());
    let d = h.finalize();
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-4{:01x}{:02x}-8{:01x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        d[0], d[1], d[2], d[3], d[4], d[5], d[6] & 0x0f, d[7], d[8] & 0x0f, d[9], d[10], d[11], d[12], d[13], d[14], d[15]
    )
}

/// Export a `KicadSchematic` to canonical KiCad 8 `(kicad_sch ...)` S-expression text.
pub fn export_kicad_sch(sch: &KicadSchematic) -> String {
    let mut out = String::with_capacity(2048);
    let root_uuid = sch_uuid(&format!("root:{}", sch.title));
    let _ = writeln!(
        out,
        "(kicad_sch (version 20231120) (generator \"electrophysics-lab\")"
    );
    let _ = writeln!(out, "  (uuid \"{root_uuid}\")");
    let _ = writeln!(out, "  (paper \"A4\")");
    let _ = writeln!(out, "  (title_block (title \"{}\"))", sch.title);

    for (i, sym) in sch.symbols.iter().enumerate() {
        let u = sch_uuid(&format!("sym:{i}:{}", sym.refdes));
        let _ = writeln!(
            out,
            "  (symbol (lib_id \"{}\") (at {:.4} {:.4} {:.2}) (unit 1) (uuid \"{u}\")",
            sym.lib_id, sym.x_mm, sym.y_mm, sym.rotation_deg
        );
        let _ = writeln!(
            out,
            "    (property \"Reference\" \"{}\" (at {:.4} {:.4} 0))",
            sym.refdes,
            sym.x_mm,
            sym.y_mm - 2.54
        );
        let _ = writeln!(
            out,
            "    (property \"Value\" \"{}\" (at {:.4} {:.4} 0))",
            sym.value,
            sym.x_mm,
            sym.y_mm + 2.54
        );
        let _ = writeln!(out, "  )");
    }

    for (i, w) in sch.wires.iter().enumerate() {
        let u = sch_uuid(&format!("wire:{i}"));
        let _ = writeln!(
            out,
            "  (wire (pts (xy {:.4} {:.4}) (xy {:.4} {:.4})) (uuid \"{u}\"))",
            w.x1_mm, w.y1_mm, w.x2_mm, w.y2_mm
        );
    }

    for (i, lbl) in sch.labels.iter().enumerate() {
        let u = sch_uuid(&format!("lbl:{i}:{}", lbl.text));
        let _ = writeln!(
            out,
            "  (label \"{}\" (at {:.4} {:.4} 0) (uuid \"{u}\"))",
            lbl.text, lbl.x_mm, lbl.y_mm
        );
    }

    let _ = writeln!(out, ")");
    out
}

fn extract_quoted_after(s: &str, key: &str) -> Option<String> {
    let pos = s.find(key)?;
    let rest = &s[pos + key.len()..];
    let q0 = rest.find('"')?;
    let after = &rest[q0 + 1..];
    let q1 = after.find('"')?;
    Some(after[..q1].to_string())
}

fn extract_nums_after(s: &str, key: &str, count: usize) -> Option<Vec<f64>> {
    let pos = s.find(key)?;
    let rest = &s[pos + key.len()..];
    let end = rest.find(')')?;
    let vals: Vec<f64> = rest[..end]
        .split_whitespace()
        .take(count)
        .filter_map(|t| t.parse::<f64>().ok())
        .collect();
    if vals.len() == count {
        Some(vals)
    } else {
        None
    }
}

/// Parse a KiCad 8 `.kicad_sch` S-expression back into `KicadSchematic`.
pub fn parse_kicad_sch(input: &str) -> Result<KicadSchematic, String> {
    if !input.contains("(kicad_sch") {
        return Err("missing (kicad_sch root expression".into());
    }
    let title = extract_quoted_after(input, "(title ").unwrap_or_else(|| "Untitled".into());
    let mut symbols = Vec::new();
    let mut wires = Vec::new();
    let mut labels = Vec::new();

    let mut cur_sym: Option<KicadSchSymbol> = None;

    for raw in input.lines() {
        let line = raw.trim();
        if line.starts_with("(symbol (lib_id ") {
            let lib_id = extract_quoted_after(line, "(lib_id ")
                .ok_or_else(|| "symbol missing lib_id".to_string())?;
            let at = extract_nums_after(line, "(at ", 3)
                .ok_or_else(|| "symbol missing (at x y rot)".to_string())?;
            cur_sym = Some(KicadSchSymbol {
                lib_id,
                refdes: String::new(),
                value: String::new(),
                x_mm: at[0],
                y_mm: at[1],
                rotation_deg: at[2],
            });
        } else if line.starts_with("(property \"Reference\"") {
            if let Some(ref mut sym) = cur_sym {
                if let Some(val) = extract_quoted_after(line, "\"Reference\" ") {
                    sym.refdes = val;
                }
            }
        } else if line.starts_with("(property \"Value\"") {
            if let Some(ref mut sym) = cur_sym {
                if let Some(val) = extract_quoted_after(line, "\"Value\" ") {
                    sym.value = val;
                }
            }
        } else if line == ")" {
            if let Some(sym) = cur_sym.take() {
                symbols.push(sym);
            }
        } else if line.starts_with("(wire ") {
            let first = line.find("(xy ").ok_or("wire missing first xy")?;
            let p1 = extract_nums_after(&line[first..], "(xy ", 2).ok_or("wire bad xy1")?;
            let second_rel = line[first + 4..]
                .find("(xy ")
                .ok_or("wire missing second xy")?;
            let p2 = extract_nums_after(&line[first + 4 + second_rel..], "(xy ", 2)
                .ok_or("wire bad xy2")?;
            wires.push(KicadSchWire {
                x1_mm: p1[0],
                y1_mm: p1[1],
                x2_mm: p2[0],
                y2_mm: p2[1],
            });
        } else if line.starts_with("(label ") {
            let text = extract_quoted_after(line, "(label ").ok_or("label missing text")?;
            let at = extract_nums_after(line, "(at ", 2).ok_or("label missing (at x y)")?;
            labels.push(KicadSchLabel {
                text,
                x_mm: at[0],
                y_mm: at[1],
            });
        }
    }

    Ok(KicadSchematic {
        title,
        symbols,
        wires,
        labels,
    })
}
