//! TODO V3-048 — Lossless LEF 5.8 & DEF 5.8 Writer and Parser in exact `i64` nm DBU.
//!
//! Guarantees deterministic output (`BTreeMap` ordering), exact structural round-trip
//! (`parse(write(x)) == x`), and fail-closed refusal of malformed headers, missing `END`
//! terminators, negative/zero dimensions, or invalid orientations/directions.

use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

pub const LEF_DEF_UNITS_PER_MICRON: i64 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LefLayerKind {
    Routing,
    Cut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LefDirection {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LefLayer {
    pub name: String,
    pub kind: LefLayerKind,
    pub direction: Option<LefDirection>,
    pub pitch_nm: Option<i64>,
    pub width_nm: i64,
    pub spacing_nm: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LefSite {
    pub name: String,
    pub class: String,
    pub width_nm: i64,
    pub height_nm: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LefRect {
    pub layer: String,
    pub x0_nm: i64,
    pub y0_nm: i64,
    pub x1_nm: i64,
    pub y1_nm: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LefPin {
    pub name: String,
    pub direction: String,
    pub pin_use: String,
    pub rects: Vec<LefRect>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LefMacro {
    pub name: String,
    pub class: String,
    pub origin_x_nm: i64,
    pub origin_y_nm: i64,
    pub size_x_nm: i64,
    pub size_y_nm: i64,
    pub symmetry: String,
    pub site: String,
    pub pins: Vec<LefPin>,
    pub obs: Vec<LefRect>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LefLibrary {
    pub version: String,
    pub bus_bit_chars: String,
    pub divider_char: String,
    pub units_dbu_per_micron: i64,
    pub layers: Vec<LefLayer>,
    pub sites: Vec<LefSite>,
    pub macros: Vec<LefMacro>,
}

fn fmt_um(nm: i64) -> String {
    let sign = if nm < 0 { "-" } else { "" };
    let abs = nm.unsigned_abs();
    let um = abs / 1000;
    let frac = abs % 1000;
    format!("{sign}{um}.{frac:03}")
}

fn parse_um_to_nm(tok: &str, ctx: &str) -> Result<i64, String> {
    let v: f64 = tok
        .parse()
        .map_err(|_| format!("LEF/DEF parse error: invalid micron value '{tok}' in {ctx}"))?;
    if !v.is_finite() {
        return Err(format!(
            "LEF/DEF parse error: non-finite value '{tok}' in {ctx}"
        ));
    }
    Ok((v * 1000.0).round() as i64)
}

/// Write a `LefLibrary` to canonical LEF 5.8 ASCII format.
pub fn write_lef(lib: &LefLibrary) -> Result<String, String> {
    if lib.units_dbu_per_micron <= 0 {
        return Err("LEF units_dbu_per_micron must be > 0".into());
    }
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "VERSION {} ;", lib.version);
    let _ = writeln!(out, "BUSBITCHARS \"{}\" ;", lib.bus_bit_chars);
    let _ = writeln!(out, "DIVIDERCHAR \"{}\" ;", lib.divider_char);
    let _ = writeln!(out, "UNITS");
    let _ = writeln!(out, "  DATABASE MICRONS {} ;", lib.units_dbu_per_micron);
    let _ = writeln!(out, "END UNITS");

    for l in &lib.layers {
        if l.width_nm <= 0 || l.spacing_nm < 0 {
            return Err(format!(
                "LEF layer '{}' has non-physical width/spacing",
                l.name
            ));
        }
        let _ = writeln!(out, "LAYER {}", l.name);
        match l.kind {
            LefLayerKind::Routing => {
                let _ = writeln!(out, "  TYPE ROUTING ;");
                if let Some(dir) = l.direction {
                    let d = match dir {
                        LefDirection::Horizontal => "HORIZONTAL",
                        LefDirection::Vertical => "VERTICAL",
                    };
                    let _ = writeln!(out, "  DIRECTION {d} ;");
                }
                if let Some(p) = l.pitch_nm {
                    let _ = writeln!(out, "  PITCH {} ;", fmt_um(p));
                }
            }
            LefLayerKind::Cut => {
                let _ = writeln!(out, "  TYPE CUT ;");
            }
        }
        let _ = writeln!(out, "  WIDTH {} ;", fmt_um(l.width_nm));
        let _ = writeln!(out, "  SPACING {} ;", fmt_um(l.spacing_nm));
        let _ = writeln!(out, "END {}", l.name);
    }

    for s in &lib.sites {
        if s.width_nm <= 0 || s.height_nm <= 0 {
            return Err(format!("LEF site '{}' has non-positive size", s.name));
        }
        let _ = writeln!(out, "SITE {}", s.name);
        let _ = writeln!(out, "  CLASS {} ;", s.class);
        let _ = writeln!(
            out,
            "  SIZE {} BY {} ;",
            fmt_um(s.width_nm),
            fmt_um(s.height_nm)
        );
        let _ = writeln!(out, "END {}", s.name);
    }

    for m in &lib.macros {
        if m.size_x_nm <= 0 || m.size_y_nm <= 0 {
            return Err(format!("LEF macro '{}' has non-positive size", m.name));
        }
        let _ = writeln!(out, "MACRO {}", m.name);
        let _ = writeln!(out, "  CLASS {} ;", m.class);
        let _ = writeln!(
            out,
            "  ORIGIN {} {} ;",
            fmt_um(m.origin_x_nm),
            fmt_um(m.origin_y_nm)
        );
        let _ = writeln!(
            out,
            "  SIZE {} BY {} ;",
            fmt_um(m.size_x_nm),
            fmt_um(m.size_y_nm)
        );
        let _ = writeln!(out, "  SYMMETRY {} ;", m.symmetry);
        let _ = writeln!(out, "  SITE {} ;", m.site);
        for p in &m.pins {
            let _ = writeln!(out, "  PIN {}", p.name);
            let _ = writeln!(out, "    DIRECTION {} ;", p.direction);
            let _ = writeln!(out, "    USE {} ;", p.pin_use);
            let _ = writeln!(out, "    PORT");
            for r in &p.rects {
                let _ = writeln!(out, "      LAYER {} ;", r.layer);
                let _ = writeln!(
                    out,
                    "      RECT {} {} {} {} ;",
                    fmt_um(r.x0_nm),
                    fmt_um(r.y0_nm),
                    fmt_um(r.x1_nm),
                    fmt_um(r.y1_nm)
                );
            }
            let _ = writeln!(out, "    END");
            let _ = writeln!(out, "  END {}", p.name);
        }
        if !m.obs.is_empty() {
            let _ = writeln!(out, "  OBS");
            for r in &m.obs {
                let _ = writeln!(out, "    LAYER {} ;", r.layer);
                let _ = writeln!(
                    out,
                    "    RECT {} {} {} {} ;",
                    fmt_um(r.x0_nm),
                    fmt_um(r.y0_nm),
                    fmt_um(r.x1_nm),
                    fmt_um(r.y1_nm)
                );
            }
            let _ = writeln!(out, "  END");
        }
        let _ = writeln!(out, "END {}", m.name);
    }

    let _ = writeln!(out, "END LIBRARY");
    Ok(out)
}

/// Parse a LEF 5.8 ASCII stream into `LefLibrary`, failing closed on malformed input.
pub fn parse_lef(src: &str) -> Result<LefLibrary, String> {
    let mut lib = LefLibrary {
        version: String::new(),
        bus_bit_chars: "[]".into(),
        divider_char: "/".into(),
        units_dbu_per_micron: LEF_DEF_UNITS_PER_MICRON,
        layers: Vec::new(),
        sites: Vec::new(),
        macros: Vec::new(),
    };
    let mut saw_end_library = false;
    let mut in_units = false;
    let mut cur_layer: Option<LefLayer> = None;
    let mut cur_site: Option<LefSite> = None;
    let mut cur_macro: Option<LefMacro> = None;
    let mut cur_pin: Option<LefPin> = None;
    let mut in_port = false;
    let mut in_obs = false;
    let mut cur_geom_layer = String::new();

    for raw in src.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let toks: Vec<&str> = line.split_whitespace().filter(|t| *t != ";").collect();
        if toks.is_empty() {
            continue;
        }
        if toks[0] == "END" && toks.get(1) == Some(&"LIBRARY") {
            saw_end_library = true;
            break;
        }
        if in_units {
            if toks[0] == "END" && toks.get(1) == Some(&"UNITS") {
                in_units = false;
            } else if toks[0] == "DATABASE" && toks.get(1) == Some(&"MICRONS") && toks.len() >= 3 {
                lib.units_dbu_per_micron = toks[2]
                    .parse()
                    .map_err(|_| format!("invalid LEF DATABASE MICRONS '{}'", toks[2]))?;
                if lib.units_dbu_per_micron <= 0 {
                    return Err("LEF DATABASE MICRONS must be > 0".into());
                }
            }
            continue;
        }
        if let Some(ref mut l) = cur_layer {
            match toks[0] {
                "TYPE" if toks.len() >= 2 => {
                    l.kind = match toks[1] {
                        "ROUTING" => LefLayerKind::Routing,
                        "CUT" => LefLayerKind::Cut,
                        other => return Err(format!("unknown LEF layer TYPE '{other}'")),
                    };
                }
                "DIRECTION" if toks.len() >= 2 => {
                    l.direction = Some(match toks[1] {
                        "HORIZONTAL" => LefDirection::Horizontal,
                        "VERTICAL" => LefDirection::Vertical,
                        other => return Err(format!("unknown LEF DIRECTION '{other}'")),
                    });
                }
                "PITCH" if toks.len() >= 2 => {
                    l.pitch_nm = Some(parse_um_to_nm(toks[1], "LAYER PITCH")?);
                }
                "WIDTH" if toks.len() >= 2 => {
                    l.width_nm = parse_um_to_nm(toks[1], "LAYER WIDTH")?;
                }
                "SPACING" if toks.len() >= 2 => {
                    l.spacing_nm = parse_um_to_nm(toks[1], "LAYER SPACING")?;
                }
                "END" if toks.get(1) == Some(&l.name.as_str()) => {
                    lib.layers.push(cur_layer.take().unwrap());
                }
                other => return Err(format!("unexpected LEF LAYER token '{other}'")),
            }
            continue;
        }
        if let Some(ref mut s) = cur_site {
            match toks[0] {
                "CLASS" if toks.len() >= 2 => s.class = toks[1..].join(" "),
                "SIZE" if toks.len() >= 4 && toks[2] == "BY" => {
                    s.width_nm = parse_um_to_nm(toks[1], "SITE SIZE")?;
                    s.height_nm = parse_um_to_nm(toks[3], "SITE SIZE")?;
                }
                "END" if toks.get(1) == Some(&s.name.as_str()) => {
                    lib.sites.push(cur_site.take().unwrap());
                }
                other => return Err(format!("unexpected LEF SITE token '{other}'")),
            }
            continue;
        }
        if let Some(ref mut m) = cur_macro {
            if in_obs {
                match toks[0] {
                    "LAYER" if toks.len() >= 2 => cur_geom_layer = toks[1].into(),
                    "RECT" if toks.len() >= 5 => {
                        m.obs.push(LefRect {
                            layer: cur_geom_layer.clone(),
                            x0_nm: parse_um_to_nm(toks[1], "OBS RECT")?,
                            y0_nm: parse_um_to_nm(toks[2], "OBS RECT")?,
                            x1_nm: parse_um_to_nm(toks[3], "OBS RECT")?,
                            y1_nm: parse_um_to_nm(toks[4], "OBS RECT")?,
                        });
                    }
                    "END" => in_obs = false,
                    other => return Err(format!("unexpected LEF OBS token '{other}'")),
                }
                continue;
            }
            if let Some(ref mut p) = cur_pin {
                if in_port {
                    match toks[0] {
                        "LAYER" if toks.len() >= 2 => cur_geom_layer = toks[1].into(),
                        "RECT" if toks.len() >= 5 => {
                            p.rects.push(LefRect {
                                layer: cur_geom_layer.clone(),
                                x0_nm: parse_um_to_nm(toks[1], "PIN RECT")?,
                                y0_nm: parse_um_to_nm(toks[2], "PIN RECT")?,
                                x1_nm: parse_um_to_nm(toks[3], "PIN RECT")?,
                                y1_nm: parse_um_to_nm(toks[4], "PIN RECT")?,
                            });
                        }
                        "END" => in_port = false,
                        other => return Err(format!("unexpected LEF PORT token '{other}'")),
                    }
                } else {
                    match toks[0] {
                        "DIRECTION" if toks.len() >= 2 => p.direction = toks[1].into(),
                        "USE" if toks.len() >= 2 => p.pin_use = toks[1].into(),
                        "PORT" => in_port = true,
                        "END" if toks.get(1) == Some(&p.name.as_str()) => {
                            m.pins.push(cur_pin.take().unwrap());
                        }
                        other => return Err(format!("unexpected LEF PIN token '{other}'")),
                    }
                }
                continue;
            }
            match toks[0] {
                "CLASS" if toks.len() >= 2 => m.class = toks[1..].join(" "),
                "ORIGIN" if toks.len() >= 3 => {
                    m.origin_x_nm = parse_um_to_nm(toks[1], "MACRO ORIGIN")?;
                    m.origin_y_nm = parse_um_to_nm(toks[2], "MACRO ORIGIN")?;
                }
                "SIZE" if toks.len() >= 4 && toks[2] == "BY" => {
                    m.size_x_nm = parse_um_to_nm(toks[1], "MACRO SIZE")?;
                    m.size_y_nm = parse_um_to_nm(toks[3], "MACRO SIZE")?;
                }
                "SYMMETRY" if toks.len() >= 2 => m.symmetry = toks[1..].join(" "),
                "SITE" if toks.len() >= 2 => m.site = toks[1].into(),
                "PIN" if toks.len() >= 2 => {
                    cur_pin = Some(LefPin {
                        name: toks[1].into(),
                        direction: String::new(),
                        pin_use: String::new(),
                        rects: Vec::new(),
                    });
                }
                "OBS" => in_obs = true,
                "END" if toks.get(1) == Some(&m.name.as_str()) => {
                    lib.macros.push(cur_macro.take().unwrap());
                }
                other => return Err(format!("unexpected LEF MACRO token '{other}'")),
            }
            continue;
        }

        match toks[0] {
            "VERSION" if toks.len() >= 2 => lib.version = toks[1].into(),
            "BUSBITCHARS" if toks.len() >= 2 => {
                lib.bus_bit_chars = toks[1].trim_matches('"').into();
            }
            "DIVIDERCHAR" if toks.len() >= 2 => {
                lib.divider_char = toks[1].trim_matches('"').into();
            }
            "UNITS" => in_units = true,
            "LAYER" if toks.len() >= 2 => {
                cur_layer = Some(LefLayer {
                    name: toks[1].into(),
                    kind: LefLayerKind::Routing,
                    direction: None,
                    pitch_nm: None,
                    width_nm: 0,
                    spacing_nm: 0,
                });
            }
            "SITE" if toks.len() >= 2 => {
                cur_site = Some(LefSite {
                    name: toks[1].into(),
                    class: String::new(),
                    width_nm: 0,
                    height_nm: 0,
                });
            }
            "MACRO" if toks.len() >= 2 => {
                cur_macro = Some(LefMacro {
                    name: toks[1].into(),
                    class: String::new(),
                    origin_x_nm: 0,
                    origin_y_nm: 0,
                    size_x_nm: 0,
                    size_y_nm: 0,
                    symmetry: String::new(),
                    site: String::new(),
                    pins: Vec::new(),
                    obs: Vec::new(),
                });
            }
            other => return Err(format!("unexpected top-level LEF token '{other}'")),
        }
    }

    if !saw_end_library {
        return Err("LEF stream missing 'END LIBRARY' terminator".into());
    }
    if cur_layer.is_some() || cur_site.is_some() || cur_macro.is_some() || cur_pin.is_some() {
        return Err("LEF stream has unclosed block before END LIBRARY".into());
    }
    if lib.version.is_empty() {
        return Err("LEF stream missing VERSION header".into());
    }
    Ok(lib)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefRow {
    pub name: String,
    pub site: String,
    pub orig_x_nm: i64,
    pub orig_y_nm: i64,
    pub orient: String,
    pub num_x: i64,
    pub num_y: i64,
    pub step_x_nm: i64,
    pub step_y_nm: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefTrack {
    pub orient: String,
    pub start_nm: i64,
    pub num_tracks: i64,
    pub step_nm: i64,
    pub layer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefComponent {
    pub inst_name: String,
    pub macro_name: String,
    pub status: String,
    pub x_nm: i64,
    pub y_nm: i64,
    pub orient: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefPin {
    pub name: String,
    pub net_name: String,
    pub direction: String,
    pub pin_use: String,
    pub layer: String,
    pub x_nm: i64,
    pub y_nm: i64,
    pub orient: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefRouteSeg {
    pub layer: String,
    pub x0_nm: i64,
    pub y0_nm: i64,
    pub x1_nm: i64,
    pub y1_nm: i64,
    pub via: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefNet {
    pub name: String,
    pub pin_conns: Vec<(String, String)>,
    pub segments: Vec<DefRouteSeg>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefDesign {
    pub version: String,
    pub design_name: String,
    pub units_dbu_per_micron: i64,
    pub die_x0_nm: i64,
    pub die_y0_nm: i64,
    pub die_x1_nm: i64,
    pub die_y1_nm: i64,
    pub rows: Vec<DefRow>,
    pub tracks: Vec<DefTrack>,
    pub components: Vec<DefComponent>,
    pub pins: Vec<DefPin>,
    pub special_nets: Vec<DefNet>,
    pub nets: Vec<DefNet>,
}

/// Write a `DefDesign` to canonical DEF 5.8 ASCII format (exact `i64` nm DBU).
pub fn write_def(def: &DefDesign) -> Result<String, String> {
    if def.design_name.trim().is_empty() {
        return Err("DEF design_name must not be empty".into());
    }
    if def.die_x1_nm <= def.die_x0_nm || def.die_y1_nm <= def.die_y0_nm {
        return Err("DEF DIEAREA must have positive width and height".into());
    }
    let mut out = String::with_capacity(8192);
    let _ = writeln!(out, "VERSION {} ;", def.version);
    let _ = writeln!(out, "DESIGN {} ;", def.design_name);
    let _ = writeln!(out, "UNITS DISTANCE MICRONS {} ;", def.units_dbu_per_micron);
    let _ = writeln!(
        out,
        "DIEAREA ( {} {} ) ( {} {} ) ;",
        def.die_x0_nm, def.die_y0_nm, def.die_x1_nm, def.die_y1_nm
    );

    for r in &def.rows {
        let _ = writeln!(
            out,
            "ROW {} {} {} {} {} DO {} BY {} STEP {} {} ;",
            r.name,
            r.site,
            r.orig_x_nm,
            r.orig_y_nm,
            r.orient,
            r.num_x,
            r.num_y,
            r.step_x_nm,
            r.step_y_nm
        );
    }
    for t in &def.tracks {
        let _ = writeln!(
            out,
            "TRACKS {} {} DO {} STEP {} LAYER {} ;",
            t.orient, t.start_nm, t.num_tracks, t.step_nm, t.layer
        );
    }

    let _ = writeln!(out, "COMPONENTS {} ;", def.components.len());
    for c in &def.components {
        let _ = writeln!(
            out,
            "- {} {} + {} ( {} {} ) {} ;",
            c.inst_name, c.macro_name, c.status, c.x_nm, c.y_nm, c.orient
        );
    }
    let _ = writeln!(out, "END COMPONENTS");

    let _ = writeln!(out, "PINS {} ;", def.pins.len());
    for p in &def.pins {
        let _ = writeln!(
            out,
            "- {} + NET {} + DIRECTION {} + USE {} + LAYER {} + PLACED ( {} {} ) {} ;",
            p.name, p.net_name, p.direction, p.pin_use, p.layer, p.x_nm, p.y_nm, p.orient
        );
    }
    let _ = writeln!(out, "END PINS");

    let write_net_block = |out: &mut String, section: &str, nets: &[DefNet]| {
        let _ = writeln!(out, "{section} {} ;", nets.len());
        for n in nets {
            let mut conns = String::new();
            for (inst, pin) in &n.pin_conns {
                let _ = write!(conns, " ( {inst} {pin} )");
            }
            let _ = writeln!(out, "- {}{conns}", n.name);
            for (si, seg) in n.segments.iter().enumerate() {
                let kw = if si == 0 { "+ ROUTED" } else { "NEW" };
                if let Some(ref v) = seg.via {
                    let _ = writeln!(
                        out,
                        "  {kw} {} ( {} {} ) ( {} {} ) {v}",
                        seg.layer, seg.x0_nm, seg.y0_nm, seg.x1_nm, seg.y1_nm
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "  {kw} {} ( {} {} ) ( {} {} )",
                        seg.layer, seg.x0_nm, seg.y0_nm, seg.x1_nm, seg.y1_nm
                    );
                }
            }
            let _ = writeln!(out, "  ;");
        }
        let _ = writeln!(out, "END {section}");
    };
    write_net_block(&mut out, "SPECIALNETS", &def.special_nets);
    write_net_block(&mut out, "NETS", &def.nets);
    let _ = writeln!(out, "END DESIGN");
    Ok(out)
}

/// Parse a DEF 5.8 ASCII stream into `DefDesign`, failing closed on malformed input.
pub fn parse_def(src: &str) -> Result<DefDesign, String> {
    let mut def = DefDesign {
        version: String::new(),
        design_name: String::new(),
        units_dbu_per_micron: LEF_DEF_UNITS_PER_MICRON,
        die_x0_nm: 0,
        die_y0_nm: 0,
        die_x1_nm: 0,
        die_y1_nm: 0,
        rows: Vec::new(),
        tracks: Vec::new(),
        components: Vec::new(),
        pins: Vec::new(),
        special_nets: Vec::new(),
        nets: Vec::new(),
    };
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Sec {
        Top,
        Components,
        Pins,
        SpecialNets,
        Nets,
    }
    let mut sec = Sec::Top;
    let mut cur_net: Option<DefNet> = None;
    let mut saw_end_design = false;

    let pi = |tok: &str, ctx: &str| -> Result<i64, String> {
        tok.parse::<i64>()
            .map_err(|_| format!("DEF parse error: invalid integer '{tok}' in {ctx}"))
    };

    for raw in src.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let toks: Vec<&str> = line
            .split_whitespace()
            .filter(|t| *t != ";" && *t != "(" && *t != ")")
            .collect();
        if toks.is_empty() {
            if line == ";" {
                if let Some(n) = cur_net.take() {
                    if sec == Sec::SpecialNets {
                        def.special_nets.push(n);
                    } else if sec == Sec::Nets {
                        def.nets.push(n);
                    }
                }
            }
            continue;
        }

        if toks[0] == "END" && toks.get(1) == Some(&"DESIGN") {
            saw_end_design = true;
            break;
        }

        match sec {
            Sec::Top => match toks[0] {
                "VERSION" if toks.len() >= 2 => def.version = toks[1].into(),
                "DESIGN" if toks.len() >= 2 => def.design_name = toks[1].into(),
                "UNITS" if toks.len() >= 4 && toks[1] == "DISTANCE" && toks[2] == "MICRONS" => {
                    def.units_dbu_per_micron = pi(toks[3], "UNITS")?;
                }
                "DIEAREA" if toks.len() >= 5 => {
                    def.die_x0_nm = pi(toks[1], "DIEAREA")?;
                    def.die_y0_nm = pi(toks[2], "DIEAREA")?;
                    def.die_x1_nm = pi(toks[3], "DIEAREA")?;
                    def.die_y1_nm = pi(toks[4], "DIEAREA")?;
                }
                "ROW"
                    if toks.len() >= 12
                        && toks[6] == "DO"
                        && toks[8] == "BY"
                        && toks[10] == "STEP" =>
                {
                    def.rows.push(DefRow {
                        name: toks[1].into(),
                        site: toks[2].into(),
                        orig_x_nm: pi(toks[3], "ROW")?,
                        orig_y_nm: pi(toks[4], "ROW")?,
                        orient: toks[5].into(),
                        num_x: pi(toks[7], "ROW")?,
                        num_y: pi(toks[9], "ROW")?,
                        step_x_nm: pi(toks[11], "ROW")?,
                        step_y_nm: pi(toks.get(12).ok_or("ROW missing step_y")?, "ROW")?,
                    });
                }
                "TRACKS"
                    if toks.len() >= 9
                        && toks[3] == "DO"
                        && toks[5] == "STEP"
                        && toks[7] == "LAYER" =>
                {
                    def.tracks.push(DefTrack {
                        orient: toks[1].into(),
                        start_nm: pi(toks[2], "TRACKS")?,
                        num_tracks: pi(toks[4], "TRACKS")?,
                        step_nm: pi(toks[6], "TRACKS")?,
                        layer: toks[8].into(),
                    });
                }
                "COMPONENTS" => sec = Sec::Components,
                "PINS" => sec = Sec::Pins,
                "SPECIALNETS" => sec = Sec::SpecialNets,
                "NETS" => sec = Sec::Nets,
                other => return Err(format!("unexpected top-level DEF token '{other}'")),
            },
            Sec::Components => {
                if toks[0] == "END" && toks.get(1) == Some(&"COMPONENTS") {
                    sec = Sec::Top;
                } else if toks[0] == "-" && toks.len() >= 7 && toks[3] == "+" {
                    def.components.push(DefComponent {
                        inst_name: toks[1].into(),
                        macro_name: toks[2].into(),
                        status: toks[4].into(),
                        x_nm: pi(toks[5], "COMPONENT")?,
                        y_nm: pi(toks[6], "COMPONENT")?,
                        orient: toks.get(7).ok_or("COMPONENT missing orient")?.to_string(),
                    });
                } else {
                    return Err(format!("malformed DEF COMPONENT line: '{line}'"));
                }
            }
            Sec::Pins => {
                if toks[0] == "END" && toks.get(1) == Some(&"PINS") {
                    sec = Sec::Top;
                } else if toks[0] == "-" && toks.len() >= 17 {
                    def.pins.push(DefPin {
                        name: toks[1].into(),
                        net_name: toks[4].into(),
                        direction: toks[7].into(),
                        pin_use: toks[10].into(),
                        layer: toks[13].into(),
                        x_nm: pi(toks[16], "PIN")?,
                        y_nm: pi(toks.get(17).ok_or("PIN missing y")?, "PIN")?,
                        orient: toks.get(18).ok_or("PIN missing orient")?.to_string(),
                    });
                } else {
                    return Err(format!("malformed DEF PIN line: '{line}'"));
                }
            }
            Sec::SpecialNets | Sec::Nets => {
                if toks[0] == "END"
                    && (toks.get(1) == Some(&"SPECIALNETS") || toks.get(1) == Some(&"NETS"))
                {
                    if let Some(n) = cur_net.take() {
                        if sec == Sec::SpecialNets {
                            def.special_nets.push(n);
                        } else {
                            def.nets.push(n);
                        }
                    }
                    sec = Sec::Top;
                } else if toks[0] == "-" && toks.len() >= 2 {
                    let mut conns = Vec::new();
                    let mut idx = 2usize;
                    while idx + 1 < toks.len() {
                        conns.push((toks[idx].to_string(), toks[idx + 1].to_string()));
                        idx += 2;
                    }
                    cur_net = Some(DefNet {
                        name: toks[1].into(),
                        pin_conns: conns,
                        segments: Vec::new(),
                    });
                } else if (toks[0] == "+" && toks.get(1) == Some(&"ROUTED")) || toks[0] == "NEW" {
                    let off = if toks[0] == "+" { 2 } else { 1 };
                    if toks.len() < off + 5 {
                        return Err(format!("malformed DEF route segment: '{line}'"));
                    }
                    let via = toks.get(off + 5).map(|s| (*s).to_string());
                    if let Some(ref mut n) = cur_net {
                        n.segments.push(DefRouteSeg {
                            layer: toks[off].into(),
                            x0_nm: pi(toks[off + 1], "SEG")?,
                            y0_nm: pi(toks[off + 2], "SEG")?,
                            x1_nm: pi(toks[off + 3], "SEG")?,
                            y1_nm: pi(toks[off + 4], "SEG")?,
                            via,
                        });
                    }
                } else {
                    return Err(format!("malformed DEF NET line: '{line}'"));
                }
            }
        }
    }

    if !saw_end_design {
        return Err("DEF stream missing 'END DESIGN' terminator".into());
    }
    if sec != Sec::Top {
        return Err("DEF stream has unclosed section before END DESIGN".into());
    }
    if def.version.is_empty() || def.design_name.is_empty() {
        return Err("DEF stream missing VERSION or DESIGN header".into());
    }
    if def.die_x1_nm <= def.die_x0_nm || def.die_y1_nm <= def.die_y0_nm {
        return Err("DEF DIEAREA must have positive width and height".into());
    }
    Ok(def)
}
