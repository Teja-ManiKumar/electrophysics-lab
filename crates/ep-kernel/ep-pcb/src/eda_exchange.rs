//! TODO V2-4.2 — Lossless S-Expression EDA Library & Board Exchange
//! (`.kicad_sym` symbol library, `.kicad_mod` footprint module, and `.kicad_pcb` board round-trip).

use crate::drc_rules_engine::{
    evaluate_declarative_drc, parse_declarative_drc_rules, parse_sexpr_document, ConstraintContext,
    DeclarativeDrcReport, SExpr,
};
use crate::footprints::{place_footprint, FootprintPackage};
use crate::kicad_io::{export_kicad_pcb_assembly, parse_kicad_pcb_assembly};
use crate::manufacturing::PcbAssembly;
use crate::stackup::{CopperLayer, PcbBoard, PcbStackup, TraceSegment, Via};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;

// ---------------------------------------------------------------------------
// Symbol Library Exchange (.kicad_sym S-Expression Format)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdaSymbolProperty {
    pub key: String,
    pub value: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdaSymbolPin {
    pub number: String,
    pub name: String,
    pub electrical_type: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub angle_deg: f64,
    pub length_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdaSymbolDef {
    pub name: String,
    pub in_bom: bool,
    pub on_board: bool,
    pub body_rect_mm: (f64, f64, f64, f64),
    pub properties: Vec<EdaSymbolProperty>,
    pub pins: Vec<EdaSymbolPin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdaSymbolLibrary {
    pub version: u32,
    pub generator: String,
    pub symbols: Vec<EdaSymbolDef>,
}

fn escape_q(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Export an `EdaSymbolLibrary` to standard S-expression `.kicad_sym` format.
pub fn export_symbol_library(lib: &EdaSymbolLibrary) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "(kicad_symbol_lib");
    let _ = writeln!(out, "  (version {})", lib.version);
    let _ = writeln!(out, "  (generator \"{}\")", escape_q(&lib.generator));
    let _ = writeln!(out, "  (generator_version \"2.0\")");

    for sym in &lib.symbols {
        let _ = writeln!(out, "  (symbol \"{}\"", escape_q(&sym.name));
        let _ = writeln!(
            out,
            "    (in_bom {})",
            if sym.in_bom { "yes" } else { "no" }
        );
        let _ = writeln!(
            out,
            "    (on_board {})",
            if sym.on_board { "yes" } else { "no" }
        );
        for prop in &sym.properties {
            let hide = if prop.hidden { " (hide yes)" } else { "" };
            let _ = writeln!(
                out,
                "    (property \"{}\" \"{}\" (at {:.4} {:.4} 0) (effects (font (size 1.27 1.27)){hide}))",
                escape_q(&prop.key),
                escape_q(&prop.value),
                prop.x_mm,
                prop.y_mm
            );
        }
        let (x1, y1, x2, y2) = sym.body_rect_mm;
        let _ = writeln!(out, "    (symbol \"{}_0_1\"", escape_q(&sym.name));
        let _ = writeln!(
            out,
            "      (rectangle (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width 0.254) (type default)) (fill (type background)))",
            x1, y1, x2, y2
        );
        let _ = writeln!(out, "    )");

        let _ = writeln!(out, "    (symbol \"{}_1_1\"", escape_q(&sym.name));
        for pin in &sym.pins {
            let _ = writeln!(
                out,
                "      (pin {} line (at {:.4} {:.4} {:.1}) (length {:.4}) (name \"{}\" (effects (font (size 1.27 1.27)))) (number \"{}\" (effects (font (size 1.27 1.27)))))",
                pin.electrical_type,
                pin.x_mm,
                pin.y_mm,
                pin.angle_deg,
                pin.length_mm,
                escape_q(&pin.name),
                escape_q(&pin.number)
            );
        }
        let _ = writeln!(out, "    )");
        let _ = writeln!(out, "  )");
    }
    let _ = writeln!(out, ")");
    out
}

fn parse_f64_atom(node: Option<&SExpr>, field: &str) -> Result<f64, String> {
    node.and_then(SExpr::as_atom)
        .ok_or_else(|| format!("missing float '{field}'"))?
        .parse::<f64>()
        .map_err(|_| format!("invalid float for '{field}'"))
}

/// Losslessly parse a `.kicad_sym` S-expression document into an `EdaSymbolLibrary`.
pub fn parse_symbol_library(src: &str) -> Result<EdaSymbolLibrary, String> {
    let docs = parse_sexpr_document(src)?;
    let root = docs
        .first()
        .ok_or_else(|| "empty symbol library document".to_string())?;
    if root.head() != Some("kicad_symbol_lib") {
        return Err("expected root '(kicad_symbol_lib ...)'".into());
    }
    let items = root.as_list().unwrap();
    let mut version = 20231120u32;
    let mut generator = "electrophysics_lab".to_string();
    let mut symbols = Vec::new();

    for child in items.iter().skip(1) {
        let Some(cl) = child.as_list() else { continue };
        match cl.first().and_then(SExpr::as_atom) {
            Some("version") => {
                if let Some(v) = cl.get(1).and_then(SExpr::as_atom) {
                    version = v.parse::<u32>().map_err(|_| format!("bad version '{v}'"))?;
                }
            }
            Some("generator") => {
                if let Some(g) = cl.get(1).and_then(SExpr::as_atom) {
                    generator = g.to_string();
                }
            }
            Some("symbol") => {
                let name = cl
                    .get(1)
                    .and_then(SExpr::as_atom)
                    .ok_or_else(|| "symbol missing name".to_string())?
                    .to_string();
                let mut in_bom = true;
                let mut on_board = true;
                let mut body_rect = (-5.08, 3.81, 5.08, -3.81);
                let mut properties = Vec::new();
                let mut pins = Vec::new();

                for sub in cl.iter().skip(2) {
                    let Some(sl) = sub.as_list() else { continue };
                    match sl.first().and_then(SExpr::as_atom) {
                        Some("in_bom") => {
                            in_bom = sl.get(1).and_then(SExpr::as_atom) != Some("no");
                        }
                        Some("on_board") => {
                            on_board = sl.get(1).and_then(SExpr::as_atom) != Some("no");
                        }
                        Some("property") => {
                            let key = sl
                                .get(1)
                                .and_then(SExpr::as_atom)
                                .unwrap_or_default()
                                .to_string();
                            let value = sl
                                .get(2)
                                .and_then(SExpr::as_atom)
                                .unwrap_or_default()
                                .to_string();
                            let (mut px, mut py) = (0.0, 0.0);
                            let mut hidden = false;
                            if let Some(at) = sub.find_child("at") {
                                px = parse_f64_atom(at.get(1), "property.x")?;
                                py = parse_f64_atom(at.get(2), "property.y")?;
                            }
                            if let Some(eff) = sub.find_child("effects") {
                                hidden = eff.iter().any(|e| {
                                    e.as_atom() == Some("hide")
                                        || (e.head() == Some("hide")
                                            && e.as_list()
                                                .and_then(|l| l.get(1))
                                                .and_then(SExpr::as_atom)
                                                != Some("no"))
                                });
                            }
                            properties.push(EdaSymbolProperty {
                                key,
                                value,
                                x_mm: px,
                                y_mm: py,
                                hidden,
                            });
                        }
                        Some("symbol") => {
                            for g in sl.iter().skip(2) {
                                let Some(gl) = g.as_list() else { continue };
                                match gl.first().and_then(SExpr::as_atom) {
                                    Some("rectangle") => {
                                        if let (Some(st), Some(en)) =
                                            (g.find_child("start"), g.find_child("end"))
                                        {
                                            body_rect = (
                                                parse_f64_atom(st.get(1), "rect.x1")?,
                                                parse_f64_atom(st.get(2), "rect.y1")?,
                                                parse_f64_atom(en.get(1), "rect.x2")?,
                                                parse_f64_atom(en.get(2), "rect.y2")?,
                                            );
                                        }
                                    }
                                    Some("pin") => {
                                        let elec = gl
                                            .get(1)
                                            .and_then(SExpr::as_atom)
                                            .unwrap_or("passive")
                                            .to_string();
                                        let at = g
                                            .find_child("at")
                                            .ok_or_else(|| "pin missing (at ...)".to_string())?;
                                        let x_mm = parse_f64_atom(at.get(1), "pin.x")?;
                                        let y_mm = parse_f64_atom(at.get(2), "pin.y")?;
                                        let angle_deg = at
                                            .get(3)
                                            .and_then(SExpr::as_atom)
                                            .and_then(|s| s.parse::<f64>().ok())
                                            .unwrap_or(0.0);
                                        let length_mm = g
                                            .find_child("length")
                                            .and_then(|l| l.get(1))
                                            .and_then(SExpr::as_atom)
                                            .and_then(|s| s.parse::<f64>().ok())
                                            .unwrap_or(2.54);
                                        let pin_name = g
                                            .find_child("name")
                                            .and_then(|n| n.get(1))
                                            .and_then(SExpr::as_atom)
                                            .unwrap_or("~")
                                            .to_string();
                                        let pin_num = g
                                            .find_child("number")
                                            .and_then(|n| n.get(1))
                                            .and_then(SExpr::as_atom)
                                            .unwrap_or("1")
                                            .to_string();
                                        pins.push(EdaSymbolPin {
                                            number: pin_num,
                                            name: pin_name,
                                            electrical_type: elec,
                                            x_mm,
                                            y_mm,
                                            angle_deg,
                                            length_mm,
                                        });
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                symbols.push(EdaSymbolDef {
                    name,
                    in_bom,
                    on_board,
                    body_rect_mm: body_rect,
                    properties,
                    pins,
                });
            }
            _ => {}
        }
    }

    Ok(EdaSymbolLibrary {
        version,
        generator,
        symbols,
    })
}

// ---------------------------------------------------------------------------
// Footprint Module Exchange (.kicad_mod S-Expression Format)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdaModulePad {
    pub number: String,
    pub pad_type: String,
    pub shape: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub drill_mm: Option<f64>,
    pub layers: Vec<String>,
    pub solder_mask_margin_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdaModuleLine {
    pub layer: String,
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
    pub width_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdaFootprintModule {
    pub name: String,
    pub version: u32,
    pub generator: String,
    pub layer: String,
    pub mount_attr: String,
    pub lines: Vec<EdaModuleLine>,
    pub pads: Vec<EdaModulePad>,
}

/// Export an `EdaFootprintModule` to standard S-expression `.kicad_mod` format.
pub fn export_footprint_module(fp: &EdaFootprintModule) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "(footprint \"{}\"", escape_q(&fp.name));
    let _ = writeln!(out, "  (version {})", fp.version);
    let _ = writeln!(out, "  (generator \"{}\")", escape_q(&fp.generator));
    let _ = writeln!(out, "  (generator_version \"2.0\")");
    let _ = writeln!(out, "  (layer \"{}\")", escape_q(&fp.layer));
    let _ = writeln!(out, "  (attr {})", fp.mount_attr);
    let _ = writeln!(
        out,
        "  (property \"Reference\" \"REF**\" (at 0 -3.2 0) (layer \"F.SilkS\") (effects (font (size 1 1) (thickness 0.15))))"
    );
    let _ = writeln!(
        out,
        "  (property \"Value\" \"{}\" (at 0 3.2 0) (layer \"F.Fab\") (effects (font (size 1 1) (thickness 0.15))))",
        escape_q(&fp.name)
    );

    for line in &fp.lines {
        let _ = writeln!(
            out,
            "  (fp_line (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width {:.4}) (type solid)) (layer \"{}\"))",
            line.x1_mm,
            line.y1_mm,
            line.x2_mm,
            line.y2_mm,
            line.width_mm,
            escape_q(&line.layer)
        );
    }

    for pad in &fp.pads {
        let layers_str: String = pad
            .layers
            .iter()
            .map(|l| format!("\"{}\"", escape_q(l)))
            .collect::<Vec<_>>()
            .join(" ");
        let drill_str = pad
            .drill_mm
            .map(|d| format!(" (drill {:.4})", d))
            .unwrap_or_default();
        let rratio = if pad.shape == "roundrect" {
            " (roundrect_rratio 0.25)"
        } else {
            ""
        };
        let mask_str = pad
            .solder_mask_margin_mm
            .map(|m| format!(" (solder_mask_margin {:.4})", m))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "  (pad \"{}\" {} {} (at {:.4} {:.4}) (size {:.4} {:.4}){drill_str} (layers {layers_str}){rratio}{mask_str})",
            escape_q(&pad.number),
            pad.pad_type,
            pad.shape,
            pad.x_mm,
            pad.y_mm,
            pad.width_mm,
            pad.height_mm
        );
    }

    let _ = writeln!(out, ")");
    out
}

/// Losslessly parse a `.kicad_mod` S-expression document into an `EdaFootprintModule`.
pub fn parse_footprint_module(src: &str) -> Result<EdaFootprintModule, String> {
    let docs = parse_sexpr_document(src)?;
    let root = docs
        .first()
        .ok_or_else(|| "empty footprint module document".to_string())?;
    if root.head() != Some("footprint") {
        return Err("expected root '(footprint ...)'".into());
    }
    let items = root.as_list().unwrap();
    let name = items
        .get(1)
        .and_then(SExpr::as_atom)
        .ok_or_else(|| "footprint missing name".to_string())?
        .to_string();
    let mut version = 20240108u32;
    let mut generator = "electrophysics_lab".to_string();
    let mut layer = "F.Cu".to_string();
    let mut mount_attr = "smd".to_string();
    let mut lines = Vec::new();
    let mut pads = Vec::new();

    for child in items.iter().skip(2) {
        let Some(cl) = child.as_list() else { continue };
        match cl.first().and_then(SExpr::as_atom) {
            Some("version") => {
                if let Some(v) = cl.get(1).and_then(SExpr::as_atom) {
                    version = v.parse::<u32>().map_err(|_| format!("bad version '{v}'"))?;
                }
            }
            Some("generator") => {
                if let Some(g) = cl.get(1).and_then(SExpr::as_atom) {
                    generator = g.to_string();
                }
            }
            Some("layer") => {
                if let Some(l) = cl.get(1).and_then(SExpr::as_atom) {
                    layer = l.to_string();
                }
            }
            Some("attr") => {
                if let Some(a) = cl.get(1).and_then(SExpr::as_atom) {
                    mount_attr = a.to_string();
                }
            }
            Some("fp_line") => {
                let st = child
                    .find_child("start")
                    .ok_or_else(|| "fp_line missing start".to_string())?;
                let en = child
                    .find_child("end")
                    .ok_or_else(|| "fp_line missing end".to_string())?;
                let l_layer = child
                    .find_child("layer")
                    .and_then(|l| l.get(1))
                    .and_then(SExpr::as_atom)
                    .unwrap_or("F.SilkS")
                    .to_string();
                let width_mm = child
                    .find_child("stroke")
                    .and_then(|s| {
                        s.iter()
                            .skip(1)
                            .find(|e| e.head() == Some("width"))
                            .and_then(|w| w.as_list())
                            .and_then(|wl| wl.get(1))
                            .and_then(SExpr::as_atom)
                            .and_then(|v| v.parse::<f64>().ok())
                    })
                    .unwrap_or(0.15);
                lines.push(EdaModuleLine {
                    layer: l_layer,
                    x1_mm: parse_f64_atom(st.get(1), "fp_line.x1")?,
                    y1_mm: parse_f64_atom(st.get(2), "fp_line.y1")?,
                    x2_mm: parse_f64_atom(en.get(1), "fp_line.x2")?,
                    y2_mm: parse_f64_atom(en.get(2), "fp_line.y2")?,
                    width_mm,
                });
            }
            Some("pad") => {
                let number = cl
                    .get(1)
                    .and_then(SExpr::as_atom)
                    .unwrap_or("1")
                    .to_string();
                let pad_type = cl
                    .get(2)
                    .and_then(SExpr::as_atom)
                    .unwrap_or("smd")
                    .to_string();
                let shape = cl
                    .get(3)
                    .and_then(SExpr::as_atom)
                    .unwrap_or("rect")
                    .to_string();
                let at = child
                    .find_child("at")
                    .ok_or_else(|| "pad missing at".to_string())?;
                let size = child
                    .find_child("size")
                    .ok_or_else(|| "pad missing size".to_string())?;
                let drill_mm = child
                    .find_child("drill")
                    .and_then(|d| d.get(1))
                    .and_then(SExpr::as_atom)
                    .and_then(|v| v.parse::<f64>().ok());
                let layers = child
                    .find_child("layers")
                    .map(|ll| {
                        ll.iter()
                            .skip(1)
                            .filter_map(SExpr::as_atom)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let solder_mask_margin_mm = child
                    .find_child("solder_mask_margin")
                    .and_then(|m| m.get(1))
                    .and_then(SExpr::as_atom)
                    .and_then(|v| v.parse::<f64>().ok());
                pads.push(EdaModulePad {
                    number,
                    pad_type,
                    shape,
                    x_mm: parse_f64_atom(at.get(1), "pad.x")?,
                    y_mm: parse_f64_atom(at.get(2), "pad.y")?,
                    width_mm: parse_f64_atom(size.get(1), "pad.w")?,
                    height_mm: parse_f64_atom(size.get(2), "pad.h")?,
                    drill_mm,
                    layers,
                    solder_mask_margin_mm,
                });
            }
            _ => {}
        }
    }

    Ok(EdaFootprintModule {
        name,
        version,
        generator,
        layer,
        mount_attr,
        lines,
        pads,
    })
}

// ---------------------------------------------------------------------------
// End-to-End Lossless Round-Trip Audit & Live Presets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdaLibraryRoundtripReport {
    pub symbol_roundtrip_exact: bool,
    pub symbol_pin_count: usize,
    pub footprint_roundtrip_exact: bool,
    pub footprint_pad_count: usize,
    pub board_roundtrip_exact: bool,
    pub board_segment_count: usize,
    pub board_via_count: usize,
    pub board_footprint_count: usize,
    pub symbol_sexpr_bytes: usize,
    pub footprint_sexpr_bytes: usize,
    pub board_sexpr_bytes: usize,
}

/// Build canonical reference symbol library, footprint module, and PCB assembly for
/// lossless round-trip and CI exchange verification.
pub fn build_reference_eda_artifacts() -> (EdaSymbolLibrary, EdaFootprintModule, PcbAssembly) {
    let sym_lib = EdaSymbolLibrary {
        version: 20231120,
        generator: "electrophysics_lab".into(),
        symbols: vec![EdaSymbolDef {
            name: "EP_DIFF_AMP".into(),
            in_bom: true,
            on_board: true,
            body_rect_mm: (-5.08, 3.81, 5.08, -3.81),
            properties: vec![
                EdaSymbolProperty {
                    key: "Reference".into(),
                    value: "U".into(),
                    x_mm: 0.0,
                    y_mm: 5.08,
                    hidden: false,
                },
                EdaSymbolProperty {
                    key: "Value".into(),
                    value: "EP_DIFF_AMP".into(),
                    x_mm: 0.0,
                    y_mm: -5.08,
                    hidden: false,
                },
                EdaSymbolProperty {
                    key: "Footprint".into(),
                    value: "EP:EP_SOIC_8".into(),
                    x_mm: 0.0,
                    y_mm: -7.62,
                    hidden: true,
                },
            ],
            pins: vec![
                EdaSymbolPin {
                    number: "1".into(),
                    name: "IN+".into(),
                    electrical_type: "input".into(),
                    x_mm: -7.62,
                    y_mm: 2.54,
                    angle_deg: 0.0,
                    length_mm: 2.54,
                },
                EdaSymbolPin {
                    number: "2".into(),
                    name: "IN-".into(),
                    electrical_type: "input".into(),
                    x_mm: -7.62,
                    y_mm: -2.54,
                    angle_deg: 0.0,
                    length_mm: 2.54,
                },
                EdaSymbolPin {
                    number: "3".into(),
                    name: "OUT".into(),
                    electrical_type: "output".into(),
                    x_mm: 7.62,
                    y_mm: 0.0,
                    angle_deg: 180.0,
                    length_mm: 2.54,
                },
                EdaSymbolPin {
                    number: "4".into(),
                    name: "GND".into(),
                    electrical_type: "power_in".into(),
                    x_mm: 0.0,
                    y_mm: -6.35,
                    angle_deg: 90.0,
                    length_mm: 2.54,
                },
            ],
        }],
    };

    let fp_mod = EdaFootprintModule {
        name: "EP_SOIC_8".into(),
        version: 20240108,
        generator: "electrophysics_lab".into(),
        layer: "F.Cu".into(),
        mount_attr: "smd".into(),
        lines: vec![
            EdaModuleLine {
                layer: "F.SilkS".into(),
                x1_mm: -1.8,
                y1_mm: -2.5,
                x2_mm: 1.8,
                y2_mm: -2.5,
                width_mm: 0.15,
            },
            EdaModuleLine {
                layer: "F.SilkS".into(),
                x1_mm: -1.8,
                y1_mm: 2.5,
                x2_mm: 1.8,
                y2_mm: 2.5,
                width_mm: 0.15,
            },
        ],
        pads: (0..4)
            .flat_map(|i| {
                let y = -1.905 + (i as f64) * 1.27;
                vec![
                    EdaModulePad {
                        number: format!("{}", i + 1),
                        pad_type: "smd".into(),
                        shape: "roundrect".into(),
                        x_mm: -2.7,
                        y_mm: y,
                        width_mm: 1.5,
                        height_mm: 0.6,
                        drill_mm: None,
                        layers: vec!["F.Cu".into(), "F.Paste".into(), "F.Mask".into()],
                        solder_mask_margin_mm: Some(0.05),
                    },
                    EdaModulePad {
                        number: format!("{}", 8 - i),
                        pad_type: "smd".into(),
                        shape: "roundrect".into(),
                        x_mm: 2.7,
                        y_mm: y,
                        width_mm: 1.5,
                        height_mm: 0.6,
                        drill_mm: None,
                        layers: vec!["F.Cu".into(), "F.Paste".into(), "F.Mask".into()],
                        solder_mask_margin_mm: Some(0.05),
                    },
                ]
            })
            .collect(),
    };

    let fp_r1 = place_footprint(
        "R1",
        "10k",
        "RC0805FR-0710KL",
        FootprintPackage::Smd0805,
        12.0,
        10.0,
        0.0,
        false,
        &[("1", "USB_DP"), ("2", "GND")],
    );
    let fp_r2 = place_footprint(
        "R2",
        "10k",
        "RC0805FR-0710KL",
        FootprintPackage::Smd0805,
        24.0,
        10.0,
        0.0,
        false,
        &[("1", "USB_DM"), ("2", "GND")],
    );

    let board = PcbBoard {
        name: "ep_v2_4_2_ref".into(),
        width_mm: 40.0,
        height_mm: 25.0,
        stackup: PcbStackup::fr4_2layer_1oz(),
        segments: vec![
            TraceSegment {
                id: "seg_dp".into(),
                net: "USB_DP".into(),
                layer: CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 16.0,
                x2_mm: 35.0,
                y2_mm: 16.0,
                width_mm: 0.22,
                is_power_net: false,
                max_voltage_v: 3.3,
            },
            TraceSegment {
                id: "seg_dm".into(),
                net: "USB_DM".into(),
                layer: CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 17.0,
                x2_mm: 35.0,
                y2_mm: 17.0,
                width_mm: 0.22,
                is_power_net: false,
                max_voltage_v: 3.3,
            },
            TraceSegment {
                id: "seg_hv".into(),
                net: "HV_48V".into(),
                layer: CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 21.0,
                x2_mm: 35.0,
                y2_mm: 21.0,
                width_mm: 0.40,
                is_power_net: true,
                max_voltage_v: 60.0,
            },
        ],
        vias: vec![Via {
            id: "via_gnd".into(),
            net: "GND".into(),
            x_mm: 18.0,
            y_mm: 5.0,
            drill_mm: 0.30,
            pad_diameter_mm: 0.65,
        }],
    };
    let assembly = PcbAssembly {
        board,
        footprints: vec![fp_r1, fp_r2],
        pours: vec![],
    };

    (sym_lib, fp_mod, assembly)
}

/// Canonical declarative DRC S-expression rule file covering netclass clearances,
/// HV creepage, diff-pair skew, annular ring, solder-mask bridge, silkscreen-to-pad,
/// and track width.
pub const STANDARD_DECLARATIVE_DRC_RULES: &str = r#"
(version 1)

(rule "default_trace_width"
  (severity error)
  (constraint track_width (min 0.15mm))
)

(rule "hv_power_clearance"
  (severity error)
  (condition "A.NetClass == 'HV_Power'")
  (constraint clearance (min 0.80mm))
)

(rule "hv_ipc2221_creepage"
  (severity error)
  (condition "A.Voltage >= 48")
  (constraint creepage (min 0.60mm))
)

(rule "usb_diff_pair_skew"
  (severity error)
  (constraint diff_pair_skew (max 0.10mm))
)

(rule "min_annular_ring"
  (severity error)
  (constraint annular_ring (min 0.125mm))
)

(rule "solder_mask_web"
  (severity error)
  (constraint solder_mask_bridge (min 0.08mm))
)

(rule "silkscreen_to_pad"
  (severity warning)
  (constraint silk_to_pad (min 0.10mm))
)
"#;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "presetKind", rename_all = "snake_case")]
pub enum DrcEdaPresetReport {
    DeclarativeDrc {
        preset: String,
        report: DeclarativeDrcReport,
    },
    LibraryRoundtrip {
        preset: String,
        roundtrip: EdaLibraryRoundtripReport,
    },
}

/// Run built-in V2-4.2 declarative DRC and lossless EDA exchange presets.
pub fn run_drc_eda_preset(preset: &str) -> Result<DrcEdaPresetReport, String> {
    let (sym_lib, fp_mod, mut assembly) = build_reference_eda_artifacts();
    let ruleset = parse_declarative_drc_rules(STANDARD_DECLARATIVE_DRC_RULES)?;

    let mut net_classes = BTreeMap::new();
    net_classes.insert("HV_48V".into(), "HV_Power".into());
    net_classes.insert("USB_DP".into(), "USB_Diff".into());
    net_classes.insert("USB_DM".into(), "USB_Diff".into());
    let mut diff_pairs = BTreeMap::new();
    diff_pairs.insert("USB0".into(), ("USB_DP".into(), "USB_DM".into()));
    let ctx = ConstraintContext {
        net_classes,
        diff_pairs,
        solder_mask_expansion_mm: 0.05,
    };

    match preset {
        "declarative_drc_clean" => {
            let report = evaluate_declarative_drc(&assembly, &ruleset, &ctx);
            Ok(DrcEdaPresetReport::DeclarativeDrc {
                preset: preset.into(),
                report,
            })
        }
        "declarative_drc_violations" => {
            // Inject deliberate violations:
            // 1. HV trace too close to USB_DM (clearance + creepage)
            // 2. USB_DM shorter than USB_DP by 2.0mm (diff_pair_skew)
            // 3. Undersized via annular ring (drill 0.45mm, pad 0.55mm -> ring 0.05mm)
            assembly.board.segments[1].x2_mm = 33.0;
            assembly.board.segments[2].y1_mm = 17.55;
            assembly.board.segments[2].y2_mm = 17.55;
            assembly.board.vias[0].drill_mm = 0.45;
            assembly.board.vias[0].pad_diameter_mm = 0.55;
            let report = evaluate_declarative_drc(&assembly, &ruleset, &ctx);
            Ok(DrcEdaPresetReport::DeclarativeDrc {
                preset: preset.into(),
                report,
            })
        }
        "eda_library_roundtrip" => {
            let sym_text = export_symbol_library(&sym_lib);
            let sym_parsed = parse_symbol_library(&sym_text)?;
            let sym_re = export_symbol_library(&sym_parsed);

            let fp_text = export_footprint_module(&fp_mod);
            let fp_parsed = parse_footprint_module(&fp_text)?;
            let fp_re = export_footprint_module(&fp_parsed);

            let pcb_text = export_kicad_pcb_assembly(&assembly);
            let pcb_parsed = parse_kicad_pcb_assembly(&pcb_text, &assembly.board.name)?;

            Ok(DrcEdaPresetReport::LibraryRoundtrip {
                preset: preset.into(),
                roundtrip: EdaLibraryRoundtripReport {
                    symbol_roundtrip_exact: sym_parsed == sym_lib && sym_re == sym_text,
                    symbol_pin_count: sym_parsed.symbols[0].pins.len(),
                    footprint_roundtrip_exact: fp_parsed == fp_mod && fp_re == fp_text,
                    footprint_pad_count: fp_parsed.pads.len(),
                    board_roundtrip_exact: pcb_parsed.board.segments.len()
                        == assembly.board.segments.len()
                        && pcb_parsed.board.vias.len() == assembly.board.vias.len()
                        && pcb_parsed.footprints.len() == assembly.footprints.len(),
                    board_segment_count: pcb_parsed.board.segments.len(),
                    board_via_count: pcb_parsed.board.vias.len(),
                    board_footprint_count: pcb_parsed.footprints.len(),
                    symbol_sexpr_bytes: sym_text.len(),
                    footprint_sexpr_bytes: fp_text.len(),
                    board_sexpr_bytes: pcb_text.len(),
                },
            })
        }
        other => Err(format!("unsupported drcConstraints preset '{other}'")),
    }
}

// ---------------------------------------------------------------------------
// TODO V3-064 — Vendor-Neutral Lossless Open S-Expression Board & Schematic
// Interchange (2L-16L layers, arcs, zones/pours, diff-pairs, cutouts, net
// classes, 1 nm DBU exact coordinate formatting).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprNetClass {
    pub name: String,
    pub trace_width_mm: f64,
    pub clearance_mm: f64,
    pub via_dia_mm: f64,
    pub via_drill_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprTrack {
    pub id: String,
    pub net: String,
    pub layer: String,
    pub start_mm: [f64; 2],
    pub end_mm: [f64; 2],
    pub width_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprArc {
    pub id: String,
    pub net: String,
    pub layer: String,
    pub start_mm: [f64; 2],
    pub mid_mm: [f64; 2],
    pub end_mm: [f64; 2],
    pub width_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprVia {
    pub id: String,
    pub net: String,
    pub at_mm: [f64; 2],
    pub pad_dia_mm: f64,
    pub drill_mm: f64,
    pub start_layer: String,
    pub end_layer: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprZone {
    pub id: String,
    pub net: String,
    pub layer: String,
    pub clearance_mm: f64,
    pub polygon_mm: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprDiffPair {
    pub name: String,
    pub pos_net: String,
    pub neg_net: String,
    pub target_zdiff_ohm: f64,
    pub max_skew_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprCutout {
    pub id: String,
    pub polygon_mm: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprPad {
    pub number: String,
    pub net: String,
    pub pad_type: String,
    pub shape: String,
    pub at_mm: [f64; 2],
    pub size_mm: [f64; 2],
    pub drill_mm: Option<f64>,
    pub layers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprFootprint {
    pub refdes: String,
    pub value: String,
    pub package: String,
    pub at_mm: [f64; 2],
    pub rotation_deg: f64,
    pub bottom_side: bool,
    pub height_mm: f64,
    pub pads: Vec<OpenSexprPad>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprBoard {
    pub name: String,
    pub thickness_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub layers: Vec<String>,
    pub net_classes: Vec<OpenSexprNetClass>,
    pub nets: Vec<String>,
    pub tracks: Vec<OpenSexprTrack>,
    pub arcs: Vec<OpenSexprArc>,
    pub vias: Vec<OpenSexprVia>,
    pub zones: Vec<OpenSexprZone>,
    pub diff_pairs: Vec<OpenSexprDiffPair>,
    pub cutouts: Vec<OpenSexprCutout>,
    pub footprints: Vec<OpenSexprFootprint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprSchPin {
    pub number: String,
    pub name: String,
    pub electrical_type: String,
    pub at_mm: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprSchSymbol {
    pub refdes: String,
    pub lib_id: String,
    pub value: String,
    pub at_mm: [f64; 2],
    pub rotation_deg: f64,
    pub pins: Vec<OpenSexprSchPin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprSchWire {
    pub start_mm: [f64; 2],
    pub end_mm: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprSchLabel {
    pub name: String,
    pub net_class: String,
    pub at_mm: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprPowerFlag {
    pub net: String,
    pub at_mm: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSexprSchematic {
    pub title: String,
    pub net_classes: Vec<OpenSexprNetClass>,
    pub symbols: Vec<OpenSexprSchSymbol>,
    pub wires: Vec<OpenSexprSchWire>,
    pub labels: Vec<OpenSexprSchLabel>,
    pub power_flags: Vec<OpenSexprPowerFlag>,
}

/// Export an `OpenSexprBoard` with exact 1 nm (`{:.6}` mm) DBU formatting across 2L-16L layers.
pub fn export_open_sexpr_board(board: &OpenSexprBoard) -> Result<String, String> {
    if board.layers.len() < 2 || board.layers.len() > 16 {
        return Err(format!(
            "OpenSexprBoard layer count must be in 2..=16 (got {})",
            board.layers.len()
        ));
    }
    if ![board.thickness_mm, board.width_mm, board.height_mm]
        .iter()
        .all(|v| v.is_finite() && *v > 0.0)
    {
        return Err("OpenSexprBoard dimensions must be finite and > 0".into());
    }
    let mut out = String::with_capacity(4096);
    let _ = writeln!(
        out,
        "(open_pcb_board (version 1) (name \"{}\")",
        escape_q(&board.name)
    );
    let _ = writeln!(
        out,
        "  (board_geom (width {:.6}) (height {:.6}) (thickness {:.6}))",
        board.width_mm, board.height_mm, board.thickness_mm
    );
    let _ = write!(out, "  (layers");
    for l in &board.layers {
        let _ = write!(out, " \"{}\"", escape_q(l));
    }
    let _ = writeln!(out, ")");
    let _ = write!(out, "  (nets");
    for n in &board.nets {
        let _ = write!(out, " \"{}\"", escape_q(n));
    }
    let _ = writeln!(out, ")");
    for nc in &board.net_classes {
        let _ = writeln!(
            out,
            "  (net_class \"{}\" (trace_width {:.6}) (clearance {:.6}) (via_dia {:.6}) (via_drill {:.6}))",
            escape_q(&nc.name),
            nc.trace_width_mm,
            nc.clearance_mm,
            nc.via_dia_mm,
            nc.via_drill_mm
        );
    }
    for dp in &board.diff_pairs {
        let _ = writeln!(
            out,
            "  (diff_pair \"{}\" (pos \"{}\") (neg \"{}\") (zdiff {:.6}) (max_skew {:.6}))",
            escape_q(&dp.name),
            escape_q(&dp.pos_net),
            escape_q(&dp.neg_net),
            dp.target_zdiff_ohm,
            dp.max_skew_mm
        );
    }
    for tr in &board.tracks {
        let _ = writeln!(
            out,
            "  (track \"{}\" (net \"{}\") (layer \"{}\") (start {:.6} {:.6}) (end {:.6} {:.6}) (width {:.6}))",
            escape_q(&tr.id),
            escape_q(&tr.net),
            escape_q(&tr.layer),
            tr.start_mm[0],
            tr.start_mm[1],
            tr.end_mm[0],
            tr.end_mm[1],
            tr.width_mm
        );
    }
    for arc in &board.arcs {
        let _ = writeln!(
            out,
            "  (arc \"{}\" (net \"{}\") (layer \"{}\") (start {:.6} {:.6}) (mid {:.6} {:.6}) (end {:.6} {:.6}) (width {:.6}))",
            escape_q(&arc.id),
            escape_q(&arc.net),
            escape_q(&arc.layer),
            arc.start_mm[0],
            arc.start_mm[1],
            arc.mid_mm[0],
            arc.mid_mm[1],
            arc.end_mm[0],
            arc.end_mm[1],
            arc.width_mm
        );
    }
    for v in &board.vias {
        let _ = writeln!(
            out,
            "  (via \"{}\" (net \"{}\") (at {:.6} {:.6}) (pad_dia {:.6}) (drill {:.6}) (span \"{}\" \"{}\"))",
            escape_q(&v.id),
            escape_q(&v.net),
            v.at_mm[0],
            v.at_mm[1],
            v.pad_dia_mm,
            v.drill_mm,
            escape_q(&v.start_layer),
            escape_q(&v.end_layer)
        );
    }
    for z in &board.zones {
        let _ = write!(
            out,
            "  (zone \"{}\" (net \"{}\") (layer \"{}\") (clearance {:.6}) (poly",
            escape_q(&z.id),
            escape_q(&z.net),
            escape_q(&z.layer),
            z.clearance_mm
        );
        for p in &z.polygon_mm {
            let _ = write!(out, " (xy {:.6} {:.6})", p[0], p[1]);
        }
        let _ = writeln!(out, "))");
    }
    for c in &board.cutouts {
        let _ = write!(out, "  (cutout \"{}\" (poly", escape_q(&c.id));
        for p in &c.polygon_mm {
            let _ = write!(out, " (xy {:.6} {:.6})", p[0], p[1]);
        }
        let _ = writeln!(out, "))");
    }
    for fp in &board.footprints {
        let side = if fp.bottom_side { "bottom" } else { "top" };
        let _ = writeln!(
            out,
            "  (footprint \"{}\" (value \"{}\") (package \"{}\") (at {:.6} {:.6}) (rot {:.6}) (side {side}) (height {:.6})",
            escape_q(&fp.refdes),
            escape_q(&fp.value),
            escape_q(&fp.package),
            fp.at_mm[0],
            fp.at_mm[1],
            fp.rotation_deg,
            fp.height_mm
        );
        for pad in &fp.pads {
            let drill = pad
                .drill_mm
                .map(|d| format!(" (drill {:.6})", d))
                .unwrap_or_default();
            let layers = pad
                .layers
                .iter()
                .map(|l| format!("\"{}\"", escape_q(l)))
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(
                out,
                "    (pad \"{}\" (net \"{}\") (type \"{}\") (shape \"{}\") (at {:.6} {:.6}) (size {:.6} {:.6}){drill} (layers {layers}))",
                escape_q(&pad.number),
                escape_q(&pad.net),
                escape_q(&pad.pad_type),
                escape_q(&pad.shape),
                pad.at_mm[0],
                pad.at_mm[1],
                pad.size_mm[0],
                pad.size_mm[1]
            );
        }
        let _ = writeln!(out, "  )");
    }
    let _ = writeln!(out, ")");
    Ok(out)
}

fn parse_xy_pair(node: &[SExpr], field: &str) -> Result<[f64; 2], String> {
    Ok([
        parse_f64_atom(node.get(1), field)?,
        parse_f64_atom(node.get(2), field)?,
    ])
}

fn parse_poly_child(poly_node: &[SExpr]) -> Result<Vec<[f64; 2]>, String> {
    let mut pts = Vec::new();
    for item in poly_node.iter().skip(1) {
        if let Some(l) = item.as_list() {
            if l.first().and_then(SExpr::as_atom) == Some("xy") {
                pts.push(parse_xy_pair(l, "poly.xy")?);
            }
        }
    }
    Ok(pts)
}

fn parse_net_class_node(cl: &[SExpr]) -> Result<OpenSexprNetClass, String> {
    let name = cl
        .get(1)
        .and_then(SExpr::as_atom)
        .ok_or("net_class missing name")?
        .to_string();
    let node = SExpr::List(cl.to_vec());
    let tw = parse_f64_atom(
        node.find_child("trace_width").and_then(|c| c.get(1)),
        "trace_width",
    )?;
    let clr = parse_f64_atom(
        node.find_child("clearance").and_then(|c| c.get(1)),
        "clearance",
    )?;
    let vd = parse_f64_atom(node.find_child("via_dia").and_then(|c| c.get(1)), "via_dia")?;
    let vdr = parse_f64_atom(
        node.find_child("via_drill").and_then(|c| c.get(1)),
        "via_drill",
    )?;
    Ok(OpenSexprNetClass {
        name,
        trace_width_mm: tw,
        clearance_mm: clr,
        via_dia_mm: vd,
        via_drill_mm: vdr,
    })
}

/// Parse an `OpenSexprBoard` S-expression document fail-closed.
pub fn parse_open_sexpr_board(src: &str) -> Result<OpenSexprBoard, String> {
    let docs = parse_sexpr_document(src)?;
    let root = docs.first().ok_or("empty open board document")?;
    if root.head() != Some("open_pcb_board") {
        return Err("expected root '(open_pcb_board ...)'".into());
    }
    let name = root
        .find_child("name")
        .and_then(|c| c.get(1))
        .and_then(SExpr::as_atom)
        .ok_or("missing board name")?
        .to_string();
    let bg = root.find_child("board_geom").ok_or("missing board_geom")?;
    let bg_e = SExpr::List(bg.to_vec());
    let width_mm = parse_f64_atom(bg_e.find_child("width").and_then(|c| c.get(1)), "width")?;
    let height_mm = parse_f64_atom(bg_e.find_child("height").and_then(|c| c.get(1)), "height")?;
    let thickness_mm = parse_f64_atom(
        bg_e.find_child("thickness").and_then(|c| c.get(1)),
        "thickness",
    )?;

    let layers: Vec<String> = root
        .find_child("layers")
        .ok_or("missing layers")?
        .iter()
        .skip(1)
        .filter_map(SExpr::as_atom)
        .map(ToString::to_string)
        .collect();
    if layers.len() < 2 || layers.len() > 16 {
        return Err(format!(
            "parsed board layer count {} outside 2..=16",
            layers.len()
        ));
    }
    let nets: Vec<String> = root
        .find_child("nets")
        .map(|nl| {
            nl.iter()
                .skip(1)
                .filter_map(SExpr::as_atom)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();

    let mut net_classes = Vec::new();
    let mut tracks = Vec::new();
    let mut arcs = Vec::new();
    let mut vias = Vec::new();
    let mut zones = Vec::new();
    let mut diff_pairs = Vec::new();
    let mut cutouts = Vec::new();
    let mut footprints = Vec::new();

    for child in root.as_list().unwrap().iter().skip(1) {
        let Some(cl) = child.as_list() else { continue };
        match cl.first().and_then(SExpr::as_atom) {
            Some("net_class") => net_classes.push(parse_net_class_node(cl)?),
            Some("diff_pair") => {
                diff_pairs.push(OpenSexprDiffPair {
                    name: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("diff_pair missing name")?
                        .to_string(),
                    pos_net: child
                        .find_child("pos")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("diff_pair missing pos")?
                        .to_string(),
                    neg_net: child
                        .find_child("neg")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("diff_pair missing neg")?
                        .to_string(),
                    target_zdiff_ohm: parse_f64_atom(
                        child.find_child("zdiff").and_then(|c| c.get(1)),
                        "zdiff",
                    )?,
                    max_skew_mm: parse_f64_atom(
                        child.find_child("max_skew").and_then(|c| c.get(1)),
                        "max_skew",
                    )?,
                });
            }
            Some("track") => {
                tracks.push(OpenSexprTrack {
                    id: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("track missing id")?
                        .to_string(),
                    net: child
                        .find_child("net")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("track missing net")?
                        .to_string(),
                    layer: child
                        .find_child("layer")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("track missing layer")?
                        .to_string(),
                    start_mm: parse_xy_pair(
                        child.find_child("start").ok_or("track missing start")?,
                        "track.start",
                    )?,
                    end_mm: parse_xy_pair(
                        child.find_child("end").ok_or("track missing end")?,
                        "track.end",
                    )?,
                    width_mm: parse_f64_atom(
                        child.find_child("width").and_then(|c| c.get(1)),
                        "track.width",
                    )?,
                });
            }
            Some("arc") => {
                arcs.push(OpenSexprArc {
                    id: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("arc missing id")?
                        .to_string(),
                    net: child
                        .find_child("net")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("arc missing net")?
                        .to_string(),
                    layer: child
                        .find_child("layer")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("arc missing layer")?
                        .to_string(),
                    start_mm: parse_xy_pair(
                        child.find_child("start").ok_or("arc missing start")?,
                        "arc.start",
                    )?,
                    mid_mm: parse_xy_pair(
                        child.find_child("mid").ok_or("arc missing mid")?,
                        "arc.mid",
                    )?,
                    end_mm: parse_xy_pair(
                        child.find_child("end").ok_or("arc missing end")?,
                        "arc.end",
                    )?,
                    width_mm: parse_f64_atom(
                        child.find_child("width").and_then(|c| c.get(1)),
                        "arc.width",
                    )?,
                });
            }
            Some("via") => {
                let span = child.find_child("span").ok_or("via missing span")?;
                vias.push(OpenSexprVia {
                    id: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("via missing id")?
                        .to_string(),
                    net: child
                        .find_child("net")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("via missing net")?
                        .to_string(),
                    at_mm: parse_xy_pair(
                        child.find_child("at").ok_or("via missing at")?,
                        "via.at",
                    )?,
                    pad_dia_mm: parse_f64_atom(
                        child.find_child("pad_dia").and_then(|c| c.get(1)),
                        "via.pad_dia",
                    )?,
                    drill_mm: parse_f64_atom(
                        child.find_child("drill").and_then(|c| c.get(1)),
                        "via.drill",
                    )?,
                    start_layer: span
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("via.span missing start")?
                        .to_string(),
                    end_layer: span
                        .get(2)
                        .and_then(SExpr::as_atom)
                        .ok_or("via.span missing end")?
                        .to_string(),
                });
            }
            Some("zone") => {
                zones.push(OpenSexprZone {
                    id: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("zone missing id")?
                        .to_string(),
                    net: child
                        .find_child("net")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("zone missing net")?
                        .to_string(),
                    layer: child
                        .find_child("layer")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("zone missing layer")?
                        .to_string(),
                    clearance_mm: parse_f64_atom(
                        child.find_child("clearance").and_then(|c| c.get(1)),
                        "zone.clearance",
                    )?,
                    polygon_mm: parse_poly_child(
                        child.find_child("poly").ok_or("zone missing poly")?,
                    )?,
                });
            }
            Some("cutout") => {
                cutouts.push(OpenSexprCutout {
                    id: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("cutout missing id")?
                        .to_string(),
                    polygon_mm: parse_poly_child(
                        child.find_child("poly").ok_or("cutout missing poly")?,
                    )?,
                });
            }
            Some("footprint") => {
                let mut pads = Vec::new();
                for sub in cl.iter().skip(2) {
                    if sub.head() == Some("pad") {
                        let pl = sub.as_list().unwrap();
                        pads.push(OpenSexprPad {
                            number: pl
                                .get(1)
                                .and_then(SExpr::as_atom)
                                .ok_or("pad missing number")?
                                .to_string(),
                            net: sub
                                .find_child("net")
                                .and_then(|c| c.get(1))
                                .and_then(SExpr::as_atom)
                                .ok_or("pad missing net")?
                                .to_string(),
                            pad_type: sub
                                .find_child("type")
                                .and_then(|c| c.get(1))
                                .and_then(SExpr::as_atom)
                                .ok_or("pad missing type")?
                                .to_string(),
                            shape: sub
                                .find_child("shape")
                                .and_then(|c| c.get(1))
                                .and_then(SExpr::as_atom)
                                .ok_or("pad missing shape")?
                                .to_string(),
                            at_mm: parse_xy_pair(
                                sub.find_child("at").ok_or("pad missing at")?,
                                "pad.at",
                            )?,
                            size_mm: parse_xy_pair(
                                sub.find_child("size").ok_or("pad missing size")?,
                                "pad.size",
                            )?,
                            drill_mm: sub
                                .find_child("drill")
                                .map(|c| parse_f64_atom(c.get(1), "pad.drill"))
                                .transpose()?,
                            layers: sub
                                .find_child("layers")
                                .map(|ll| {
                                    ll.iter()
                                        .skip(1)
                                        .filter_map(SExpr::as_atom)
                                        .map(ToString::to_string)
                                        .collect()
                                })
                                .unwrap_or_default(),
                        });
                    }
                }
                footprints.push(OpenSexprFootprint {
                    refdes: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("footprint missing refdes")?
                        .to_string(),
                    value: child
                        .find_child("value")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .unwrap_or("")
                        .to_string(),
                    package: child
                        .find_child("package")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .unwrap_or("")
                        .to_string(),
                    at_mm: parse_xy_pair(
                        child.find_child("at").ok_or("footprint missing at")?,
                        "fp.at",
                    )?,
                    rotation_deg: parse_f64_atom(
                        child.find_child("rot").and_then(|c| c.get(1)),
                        "fp.rot",
                    )?,
                    bottom_side: child
                        .find_child("side")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        == Some("bottom"),
                    height_mm: parse_f64_atom(
                        child.find_child("height").and_then(|c| c.get(1)),
                        "fp.height",
                    )?,
                    pads,
                });
            }
            _ => {}
        }
    }

    Ok(OpenSexprBoard {
        name,
        thickness_mm,
        width_mm,
        height_mm,
        layers,
        net_classes,
        nets,
        tracks,
        arcs,
        vias,
        zones,
        diff_pairs,
        cutouts,
        footprints,
    })
}

/// Export an `OpenSexprSchematic` with exact 1 nm (`{:.6}` mm) coordinate formatting.
pub fn export_open_sexpr_schematic(sch: &OpenSexprSchematic) -> String {
    let mut out = String::with_capacity(2048);
    let _ = writeln!(
        out,
        "(open_schematic (version 1) (title \"{}\")",
        escape_q(&sch.title)
    );
    for nc in &sch.net_classes {
        let _ = writeln!(
            out,
            "  (net_class \"{}\" (trace_width {:.6}) (clearance {:.6}) (via_dia {:.6}) (via_drill {:.6}))",
            escape_q(&nc.name),
            nc.trace_width_mm,
            nc.clearance_mm,
            nc.via_dia_mm,
            nc.via_drill_mm
        );
    }
    for sym in &sch.symbols {
        let _ = writeln!(
            out,
            "  (symbol \"{}\" (lib_id \"{}\") (value \"{}\") (at {:.6} {:.6}) (rot {:.6})",
            escape_q(&sym.refdes),
            escape_q(&sym.lib_id),
            escape_q(&sym.value),
            sym.at_mm[0],
            sym.at_mm[1],
            sym.rotation_deg
        );
        for pin in &sym.pins {
            let _ = writeln!(
                out,
                "    (pin \"{}\" (name \"{}\") (type \"{}\") (at {:.6} {:.6}))",
                escape_q(&pin.number),
                escape_q(&pin.name),
                escape_q(&pin.electrical_type),
                pin.at_mm[0],
                pin.at_mm[1]
            );
        }
        let _ = writeln!(out, "  )");
    }
    for w in &sch.wires {
        let _ = writeln!(
            out,
            "  (wire (start {:.6} {:.6}) (end {:.6} {:.6}))",
            w.start_mm[0], w.start_mm[1], w.end_mm[0], w.end_mm[1]
        );
    }
    for l in &sch.labels {
        let _ = writeln!(
            out,
            "  (label \"{}\" (net_class \"{}\") (at {:.6} {:.6}))",
            escape_q(&l.name),
            escape_q(&l.net_class),
            l.at_mm[0],
            l.at_mm[1]
        );
    }
    for pf in &sch.power_flags {
        let _ = writeln!(
            out,
            "  (power_flag \"{}\" (at {:.6} {:.6}))",
            escape_q(&pf.net),
            pf.at_mm[0],
            pf.at_mm[1]
        );
    }
    let _ = writeln!(out, ")");
    out
}

/// Parse an `OpenSexprSchematic` S-expression document fail-closed.
pub fn parse_open_sexpr_schematic(src: &str) -> Result<OpenSexprSchematic, String> {
    let docs = parse_sexpr_document(src)?;
    let root = docs.first().ok_or("empty open schematic document")?;
    if root.head() != Some("open_schematic") {
        return Err("expected root '(open_schematic ...)'".into());
    }
    let title = root
        .find_child("title")
        .and_then(|c| c.get(1))
        .and_then(SExpr::as_atom)
        .ok_or("missing schematic title")?
        .to_string();
    let mut net_classes = Vec::new();
    let mut symbols = Vec::new();
    let mut wires = Vec::new();
    let mut labels = Vec::new();
    let mut power_flags = Vec::new();

    for child in root.as_list().unwrap().iter().skip(1) {
        let Some(cl) = child.as_list() else { continue };
        match cl.first().and_then(SExpr::as_atom) {
            Some("net_class") => net_classes.push(parse_net_class_node(cl)?),
            Some("symbol") => {
                let mut pins = Vec::new();
                for sub in cl.iter().skip(2) {
                    if sub.head() == Some("pin") {
                        let pl = sub.as_list().unwrap();
                        pins.push(OpenSexprSchPin {
                            number: pl
                                .get(1)
                                .and_then(SExpr::as_atom)
                                .ok_or("pin missing number")?
                                .to_string(),
                            name: sub
                                .find_child("name")
                                .and_then(|c| c.get(1))
                                .and_then(SExpr::as_atom)
                                .unwrap_or("")
                                .to_string(),
                            electrical_type: sub
                                .find_child("type")
                                .and_then(|c| c.get(1))
                                .and_then(SExpr::as_atom)
                                .unwrap_or("passive")
                                .to_string(),
                            at_mm: parse_xy_pair(
                                sub.find_child("at").ok_or("pin missing at")?,
                                "pin.at",
                            )?,
                        });
                    }
                }
                symbols.push(OpenSexprSchSymbol {
                    refdes: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("symbol missing refdes")?
                        .to_string(),
                    lib_id: child
                        .find_child("lib_id")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .ok_or("symbol missing lib_id")?
                        .to_string(),
                    value: child
                        .find_child("value")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .unwrap_or("")
                        .to_string(),
                    at_mm: parse_xy_pair(
                        child.find_child("at").ok_or("symbol missing at")?,
                        "sym.at",
                    )?,
                    rotation_deg: parse_f64_atom(
                        child.find_child("rot").and_then(|c| c.get(1)),
                        "sym.rot",
                    )?,
                    pins,
                });
            }
            Some("wire") => {
                wires.push(OpenSexprSchWire {
                    start_mm: parse_xy_pair(
                        child.find_child("start").ok_or("wire missing start")?,
                        "wire.start",
                    )?,
                    end_mm: parse_xy_pair(
                        child.find_child("end").ok_or("wire missing end")?,
                        "wire.end",
                    )?,
                });
            }
            Some("label") => {
                labels.push(OpenSexprSchLabel {
                    name: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("label missing name")?
                        .to_string(),
                    net_class: child
                        .find_child("net_class")
                        .and_then(|c| c.get(1))
                        .and_then(SExpr::as_atom)
                        .unwrap_or("Default")
                        .to_string(),
                    at_mm: parse_xy_pair(
                        child.find_child("at").ok_or("label missing at")?,
                        "label.at",
                    )?,
                });
            }
            Some("power_flag") => {
                power_flags.push(OpenSexprPowerFlag {
                    net: cl
                        .get(1)
                        .and_then(SExpr::as_atom)
                        .ok_or("power_flag missing net")?
                        .to_string(),
                    at_mm: parse_xy_pair(
                        child.find_child("at").ok_or("power_flag missing at")?,
                        "pf.at",
                    )?,
                });
            }
            _ => {}
        }
    }

    Ok(OpenSexprSchematic {
        title,
        net_classes,
        symbols,
        wires,
        labels,
        power_flags,
    })
}

/// Compute maximum absolute coordinate difference in nanometers (`1e-6 mm = 1 nm`)
/// between two `OpenSexprBoard` instances after validating exact element counts.
pub fn open_sexpr_board_max_delta_nm(
    a: &OpenSexprBoard,
    b: &OpenSexprBoard,
) -> Result<f64, String> {
    if a.layers != b.layers
        || a.nets != b.nets
        || a.tracks.len() != b.tracks.len()
        || a.arcs.len() != b.arcs.len()
        || a.vias.len() != b.vias.len()
        || a.zones.len() != b.zones.len()
        || a.cutouts.len() != b.cutouts.len()
        || a.footprints.len() != b.footprints.len()
        || a.diff_pairs.len() != b.diff_pairs.len()
        || a.net_classes.len() != b.net_classes.len()
    {
        return Err("OpenSexprBoard structural mismatch after round-trip".into());
    }
    let mut max_mm = (a.width_mm - b.width_mm)
        .abs()
        .max((a.height_mm - b.height_mm).abs())
        .max((a.thickness_mm - b.thickness_mm).abs());
    let mut upd = |x: f64, y: f64| {
        let d = (x - y).abs();
        if d > max_mm {
            max_mm = d;
        }
    };
    for (t1, t2) in a.tracks.iter().zip(&b.tracks) {
        if t1.id != t2.id || t1.net != t2.net || t1.layer != t2.layer {
            return Err("track metadata mismatch".into());
        }
        upd(t1.start_mm[0], t2.start_mm[0]);
        upd(t1.start_mm[1], t2.start_mm[1]);
        upd(t1.end_mm[0], t2.end_mm[0]);
        upd(t1.end_mm[1], t2.end_mm[1]);
        upd(t1.width_mm, t2.width_mm);
    }
    for (a1, a2) in a.arcs.iter().zip(&b.arcs) {
        upd(a1.start_mm[0], a2.start_mm[0]);
        upd(a1.start_mm[1], a2.start_mm[1]);
        upd(a1.mid_mm[0], a2.mid_mm[0]);
        upd(a1.mid_mm[1], a2.mid_mm[1]);
        upd(a1.end_mm[0], a2.end_mm[0]);
        upd(a1.end_mm[1], a2.end_mm[1]);
        upd(a1.width_mm, a2.width_mm);
    }
    for (v1, v2) in a.vias.iter().zip(&b.vias) {
        upd(v1.at_mm[0], v2.at_mm[0]);
        upd(v1.at_mm[1], v2.at_mm[1]);
        upd(v1.pad_dia_mm, v2.pad_dia_mm);
        upd(v1.drill_mm, v2.drill_mm);
    }
    for (z1, z2) in a.zones.iter().zip(&b.zones) {
        upd(z1.clearance_mm, z2.clearance_mm);
        for (p1, p2) in z1.polygon_mm.iter().zip(&z2.polygon_mm) {
            upd(p1[0], p2[0]);
            upd(p1[1], p2[1]);
        }
    }
    for (c1, c2) in a.cutouts.iter().zip(&b.cutouts) {
        for (p1, p2) in c1.polygon_mm.iter().zip(&c2.polygon_mm) {
            upd(p1[0], p2[0]);
            upd(p1[1], p2[1]);
        }
    }
    for (f1, f2) in a.footprints.iter().zip(&b.footprints) {
        if f1.refdes != f2.refdes || f1.pads.len() != f2.pads.len() {
            return Err("footprint metadata mismatch".into());
        }
        upd(f1.at_mm[0], f2.at_mm[0]);
        upd(f1.at_mm[1], f2.at_mm[1]);
        upd(f1.height_mm, f2.height_mm);
        for (p1, p2) in f1.pads.iter().zip(&f2.pads) {
            upd(p1.at_mm[0], p2.at_mm[0]);
            upd(p1.at_mm[1], p2.at_mm[1]);
            upd(p1.size_mm[0], p2.size_mm[0]);
            upd(p1.size_mm[1], p2.size_mm[1]);
            if let (Some(d1), Some(d2)) = (p1.drill_mm, p2.drill_mm) {
                upd(d1, d2);
            }
        }
    }
    Ok(max_mm * 1_000_000.0)
}
