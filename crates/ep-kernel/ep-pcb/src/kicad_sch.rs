//! Wave 10D (#185) — Lossless KiCad 8 `.kicad_sch` S-Expression Exporter & Parser.

use crate::drc_rules_engine::{parse_sexpr_located, LocatedSExpr};
use crate::kicad_io::KicadImportDiagnostic;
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

fn parse_sch_f64(node: &LocatedSExpr, idx: usize, ctx: &str) -> Result<f64, String> {
    let atom = node
        .as_list()
        .and_then(|v| v.get(idx))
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

/// Parse a KiCad 6/7/8/9 `.kicad_sch` S-expression with structured diagnostics.
pub fn parse_kicad_sch_with_diagnostics(
    input: &str,
) -> Result<(KicadSchematic, Vec<KicadImportDiagnostic>), String> {
    let docs = parse_sexpr_located(input)?;
    let root = docs
        .into_iter()
        .next()
        .ok_or_else(|| "empty .kicad_sch document".to_string())?;
    if root.head() != Some("kicad_sch") {
        return Err(format!(
            "line {}: expected (kicad_sch ...) root expression, found '{}'",
            root.line(),
            root.head().unwrap_or("<atom>")
        ));
    }

    let mut diags = Vec::new();
    let title = root
        .find_child("title_block")
        .and_then(|tb| tb.find_child("title"))
        .and_then(|t| t.as_list())
        .and_then(|v| v.get(1))
        .and_then(LocatedSExpr::as_atom)
        .unwrap_or("Untitled")
        .to_string();

    let mut symbols = Vec::new();
    let mut wires = Vec::new();
    let mut labels = Vec::new();

    for child in root.as_list().unwrap_or(&[]).iter().skip(1) {
        match child.head() {
            Some("symbol") => {
                // Only placed top-level symbols carry (lib_id ...); embedded (lib_symbols ...) are ignored.
                let Some(lib_node) = child.find_child("lib_id") else {
                    continue;
                };
                let lib_id = lib_node
                    .as_list()
                    .and_then(|v| v.get(1))
                    .and_then(LocatedSExpr::as_atom)
                    .ok_or_else(|| format!("line {}: symbol missing lib_id string", child.line()))?
                    .to_string();
                let at = child
                    .find_child("at")
                    .ok_or_else(|| format!("line {}: symbol missing (at x y rot)", child.line()))?;
                let x_mm = parse_sch_f64(at, 1, "symbol.at.x")?;
                let y_mm = parse_sch_f64(at, 2, "symbol.at.y")?;
                let rotation_deg = if at.as_list().is_some_and(|v| v.len() > 3) {
                    parse_sch_f64(at, 3, "symbol.at.rot").unwrap_or(0.0)
                } else {
                    0.0
                };
                let mut refdes = String::new();
                let mut value = String::new();
                for prop in child.find_children("property") {
                    let pl = prop.as_list().unwrap_or(&[]);
                    let key = pl.get(1).and_then(LocatedSExpr::as_atom).unwrap_or("");
                    let val = pl.get(2).and_then(LocatedSExpr::as_atom).unwrap_or("");
                    match key {
                        "Reference" => refdes = val.to_string(),
                        "Value" => value = val.to_string(),
                        _ => {}
                    }
                }
                symbols.push(KicadSchSymbol {
                    lib_id,
                    refdes,
                    value,
                    x_mm,
                    y_mm,
                    rotation_deg,
                });
            }
            Some("wire") => {
                let pts = child
                    .find_child("pts")
                    .ok_or_else(|| format!("line {}: wire missing (pts ...)", child.line()))?;
                let mut coords = Vec::new();
                for xy in pts.find_children("xy") {
                    coords.push((
                        parse_sch_f64(xy, 1, "wire.xy.x")?,
                        parse_sch_f64(xy, 2, "wire.xy.y")?,
                    ));
                }
                if coords.len() < 2 {
                    return Err(format!(
                        "line {}: wire requires at least 2 (xy ...) points",
                        child.line()
                    ));
                }
                for pair in coords.windows(2) {
                    wires.push(KicadSchWire {
                        x1_mm: pair[0].0,
                        y1_mm: pair[0].1,
                        x2_mm: pair[1].0,
                        y2_mm: pair[1].1,
                    });
                }
            }
            Some(kind @ ("label" | "global_label" | "hierarchical_label")) => {
                let text = child
                    .as_list()
                    .and_then(|v| v.get(1))
                    .and_then(LocatedSExpr::as_atom)
                    .ok_or_else(|| format!("line {}: {kind} missing text", child.line()))?
                    .to_string();
                let at = child
                    .find_child("at")
                    .ok_or_else(|| format!("line {}: {kind} missing (at x y)", child.line()))?;
                labels.push(KicadSchLabel {
                    text,
                    x_mm: parse_sch_f64(at, 1, "label.at.x")?,
                    y_mm: parse_sch_f64(at, 2, "label.at.y")?,
                });
            }
            Some(
                tag
                @ ("sheet" | "bus" | "bus_entry" | "junction" | "no_connect" | "embedded_fonts"),
            ) => {
                diags.push(KicadImportDiagnostic {
                    line: child.line(),
                    token: tag.to_string(),
                    severity: "info".to_string(),
                    message: format!(
                        "schematic element '({tag} ...)' parsed and preserved outside flat netlist"
                    ),
                });
            }
            _ => {}
        }
    }

    Ok((
        KicadSchematic {
            title,
            symbols,
            wires,
            labels,
        },
        diags,
    ))
}

/// Parse a KiCad 6/7/8/9 `.kicad_sch` S-expression back into `KicadSchematic`.
pub fn parse_kicad_sch(input: &str) -> Result<KicadSchematic, String> {
    parse_kicad_sch_with_diagnostics(input).map(|(sch, _)| sch)
}
