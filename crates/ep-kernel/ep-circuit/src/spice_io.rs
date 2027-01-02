//! v8.0 Phase 1 — Self-Contained Pure-Rust SPICE3 `.cir` Parser & Exporter.
//! Zero third-party dependencies. Supports R, V, I, D, Q (NPN/PNP), M (NMOS/PMOS),
//! E (VCVS/Op-Amp), `.model` cards, and standard SPICE SI suffixes.

use crate::bsim::{BsimModelId, MosfetModel};
use crate::devices::{BjtParams, BjtPolarity, DiodeParams, VcvsParams};
use crate::mosfet::{MosfetParams, MosfetType};
use crate::netlist::{ElementKind, Netlist};
use std::collections::HashMap;
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq)]
pub struct SpiceParseError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for SpiceParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SPICE parse error on line {}: {}",
            self.line, self.message
        )
    }
}

/// Parse a SPICE numeric token with optional SI suffix (f, p, n, u, m, k, meg, g, t).
pub fn parse_spice_value(token: &str) -> Result<f64, String> {
    let raw = token.trim();
    if raw.is_empty() {
        return Err("empty numeric token".to_string());
    }
    if let Ok(v) = raw.parse::<f64>() {
        if v.is_finite() {
            return Ok(v);
        }
        return Err(format!("non-finite numeric value '{raw}'"));
    }
    let lower = raw.to_ascii_lowercase();
    let suffixes: &[(&str, f64)] = &[
        ("meg", 1e6),
        ("mil", 25.4e-6),
        ("t", 1e12),
        ("g", 1e9),
        ("k", 1e3),
        ("m", 1e-3),
        ("u", 1e-6),
        ("n", 1e-9),
        ("p", 1e-12),
        ("f", 1e-15),
    ];
    for &(sfx, mult) in suffixes {
        if let Some(num_part) = lower.strip_suffix(sfx) {
            if let Ok(v) = num_part.parse::<f64>() {
                let scaled = v * mult;
                if scaled.is_finite() {
                    return Ok(scaled);
                }
                return Err(format!("non-finite numeric value '{raw}'"));
            }
        }
    }
    // Strip trailing unit letters like "10kohm", "5v", "1ma"
    let mut split_idx = lower.len();
    for (i, ch) in lower.char_indices() {
        if !(ch.is_ascii_digit() || ch == '.' || ch == '+' || ch == '-' || ch == 'e') {
            split_idx = i;
            break;
        }
    }
    if split_idx > 0 && split_idx < lower.len() {
        let num_str = &lower[..split_idx];
        let unit = &lower[split_idx..];
        if let Ok(v) = num_str.parse::<f64>() {
            if !v.is_finite() {
                return Err(format!("non-finite numeric value '{raw}'"));
            }
            let mult = if unit.starts_with("meg") {
                1e6
            } else if unit.starts_with('k') {
                1e3
            } else if unit.starts_with('m') {
                1e-3
            } else if unit.starts_with('u') {
                1e-6
            } else if unit.starts_with('n') {
                1e-9
            } else if unit.starts_with('p') {
                1e-12
            } else if unit.starts_with('f') {
                1e-15
            } else if unit.starts_with('g') {
                1e9
            } else if unit.starts_with('v') || unit.starts_with('a') || unit.starts_with("ohm") {
                1.0
            } else {
                return Err(format!("unrecognized SPICE unit '{unit}' in '{raw}'"));
            };
            return Ok(v * mult);
        }
    }
    Err(format!("invalid SPICE numeric value '{raw}'"))
}

enum ParsedModel {
    Diode(DiodeParams),
    Bjt(BjtParams),
    Mosfet(MosfetParams),
}

fn parse_kv_params(tokens: &[&str]) -> HashMap<String, f64> {
    let mut map = HashMap::new();
    let joined = tokens.join(" ").replace(['(', ')'], " ");
    for part in joined.split_whitespace() {
        if let Some((k, v)) = part.split_once('=') {
            if let Ok(val) = parse_spice_value(v) {
                map.insert(k.to_ascii_uppercase(), val);
            }
        }
    }
    map
}

/// Join standard SPICE `+` continuation lines onto their preceding logical card.
pub fn join_continuation_lines(source: &str) -> String {
    let mut joined: Vec<String> = Vec::new();
    for raw in source.lines() {
        let trimmed_start = raw.trim_start();
        if let Some(rest) = trimmed_start.strip_prefix('+') {
            if let Some(prev) = joined.last_mut() {
                prev.push(' ');
                prev.push_str(rest.trim());
                continue;
            }
        }
        joined.push(raw.to_string());
    }
    joined.join("\n")
}

/// Split an `X` card or `.subckt` token list into positional tokens and trailing
/// `PARAMS:` / `key=val` parameter overrides.
fn split_positional_and_params<'a>(tokens: &[&'a str]) -> (Vec<&'a str>, Vec<(String, String)>) {
    let mut positional: Vec<&'a str> = Vec::new();
    let mut params: Vec<(String, String)> = Vec::new();
    let mut in_params = false;
    for &tok in tokens {
        if tok.eq_ignore_ascii_case("params:") {
            in_params = true;
            continue;
        }
        if in_params || tok.contains('=') {
            in_params = true;
            if let Some((k, v)) = tok.split_once('=') {
                if !k.trim().is_empty() && !v.trim().is_empty() {
                    params.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                }
            }
        } else {
            positional.push(tok);
        }
    }
    (positional, params)
}

/// Expand `.subckt <name> <ports...> [PARAMS: k=v ...] ... .ends` definitions
/// and `X<inst> <nodes...> <name> [PARAMS: k=v ...]` calls with scoped parameter
/// overrides and SPICE `+` continuation-line joining.
pub fn expand_subcircuits(source: &str) -> Result<String, SpiceParseError> {
    let joined = join_continuation_lines(source);
    let source = joined.as_str();

    struct SubcktDef {
        ports: Vec<String>,
        default_params: Vec<(String, String)>,
        body: Vec<String>,
    }

    let mut defs: HashMap<String, SubcktDef> = HashMap::new();
    let mut top_lines: Vec<String> = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_ports: Vec<String> = Vec::new();
    let mut cur_params: Vec<(String, String)> = Vec::new();
    let mut cur_body: Vec<String> = Vec::new();

    for (idx, raw) in source.lines().enumerate() {
        let trimmed = raw.split(';').next().unwrap_or("").trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with(".subckt ") {
            let toks: Vec<&str> = trimmed.split_whitespace().collect();
            if toks.len() < 3 {
                return Err(SpiceParseError {
                    line: idx + 1,
                    message: ".subckt requires a name and at least one port".into(),
                });
            }
            cur_name = Some(toks[1].to_ascii_lowercase());
            let (ports, dparams) = split_positional_and_params(&toks[2..]);
            if ports.is_empty() {
                return Err(SpiceParseError {
                    line: idx + 1,
                    message: ".subckt requires at least one port before PARAMS:".into(),
                });
            }
            cur_ports = ports.into_iter().map(|s| s.to_string()).collect();
            cur_params = dparams;
            cur_body.clear();
        } else if lower.starts_with(".ends") {
            if let Some(name) = cur_name.take() {
                defs.insert(
                    name,
                    SubcktDef {
                        ports: cur_ports.clone(),
                        default_params: cur_params.clone(),
                        body: cur_body.clone(),
                    },
                );
                cur_ports.clear();
                cur_params.clear();
                cur_body.clear();
            }
        } else if cur_name.is_some() {
            cur_body.push(raw.to_string());
        } else {
            top_lines.push(raw.to_string());
        }
    }

    if defs.is_empty() {
        return Ok(source.to_string());
    }

    fn expand_lines(
        lines: &[String],
        defs: &HashMap<String, SubcktDef>,
        prefix: &str,
        depth: usize,
        out: &mut Vec<String>,
    ) -> Result<(), SpiceParseError> {
        if depth > 16 {
            return Err(SpiceParseError {
                line: 0,
                message: "subcircuit nesting depth exceeded limit (16)".into(),
            });
        }
        for (idx, raw) in lines.iter().enumerate() {
            let trimmed = raw.split(';').next().unwrap_or("").trim();
            if trimmed.is_empty() || trimmed.starts_with('*') || trimmed.starts_with('.') {
                out.push(raw.clone());
                continue;
            }
            let toks: Vec<&str> = trimmed.split_whitespace().collect();
            let first = toks[0].as_bytes()[0].to_ascii_uppercase() as char;
            if first == 'X' {
                let (pos_toks, call_params) = split_positional_and_params(&toks);
                if pos_toks.len() < 3 {
                    return Err(SpiceParseError {
                        line: idx + 1,
                        message: format!("malformed X subcircuit call: '{trimmed}'"),
                    });
                }
                let inst = if prefix.is_empty() {
                    pos_toks[0].to_string()
                } else {
                    format!("{prefix}_{}", pos_toks[0])
                };
                let sub_name = pos_toks[pos_toks.len() - 1].to_ascii_lowercase();
                let call_nodes = &pos_toks[1..pos_toks.len() - 1];
                let def = defs.get(&sub_name).ok_or_else(|| SpiceParseError {
                    line: idx + 1,
                    message: format!("unknown subcircuit '{sub_name}'"),
                })?;
                if call_nodes.len() != def.ports.len() {
                    return Err(SpiceParseError {
                        line: idx + 1,
                        message: format!(
                            "subcircuit '{sub_name}' expects {} ports, got {}",
                            def.ports.len(),
                            call_nodes.len()
                        ),
                    });
                }
                let mut port_map: HashMap<String, String> = HashMap::new();
                for (p, n) in def.ports.iter().zip(call_nodes.iter()) {
                    port_map.insert(p.to_ascii_lowercase(), (*n).to_string());
                }
                let map_node = |n: &str| -> String {
                    if n == "0" || n.eq_ignore_ascii_case("gnd") {
                        "0".to_string()
                    } else if let Some(mapped) = port_map.get(&n.to_ascii_lowercase()) {
                        mapped.clone()
                    } else {
                        format!("{inst}__{n}")
                    }
                };

                // Scoped subcircuit parameters: defaults overridden by call-site PARAMS:.
                let mut scoped_param_lines: Vec<String> = Vec::new();
                if !def.default_params.is_empty() || !call_params.is_empty() {
                    let mut merged: Vec<(String, String)> = def.default_params.clone();
                    for (ck, cv) in &call_params {
                        if let Some(slot) = merged.iter_mut().find(|(k, _)| k == ck) {
                            slot.1 = cv.clone();
                        } else {
                            merged.push((ck.clone(), cv.clone()));
                        }
                    }
                    let kv_str = merged
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    scoped_param_lines.push(format!(".param {kv_str}"));
                }

                let mut raw_instantiated: Vec<String> = Vec::with_capacity(def.body.len());
                for bline in &def.body {
                    let bt = bline.split(';').next().unwrap_or("").trim();
                    if bt.is_empty() || bt.starts_with('*') || bt.starts_with('.') {
                        raw_instantiated.push(bline.clone());
                        continue;
                    }
                    let btoks: Vec<&str> = bt.split_whitespace().collect();
                    let kind = btoks[0].as_bytes()[0].to_ascii_uppercase() as char;
                    let node_count = match kind {
                        'R' | 'C' | 'L' | 'V' | 'I' | 'D' => 2,
                        'Q' => 3,
                        'M' | 'E' => 4,
                        'X' => {
                            let (xpos, _) = split_positional_and_params(&btoks);
                            xpos.len().saturating_sub(2)
                        }
                        _ => 0,
                    };
                    if node_count == 0 || btoks.len() < 1 + node_count {
                        raw_instantiated.push(bline.clone());
                        continue;
                    }
                    let mut rebuilt: Vec<String> = Vec::with_capacity(btoks.len());
                    rebuilt.push(format!("{kind}{inst}_{}", &btoks[0][1..]));
                    for n in &btoks[1..1 + node_count] {
                        rebuilt.push(map_node(n));
                    }
                    for rest in &btoks[1 + node_count..] {
                        rebuilt.push((*rest).to_string());
                    }
                    raw_instantiated.push(rebuilt.join(" "));
                }

                let instantiated = if !scoped_param_lines.is_empty() {
                    let mut scoped_src = scoped_param_lines.join("\n");
                    scoped_src.push('\n');
                    scoped_src.push_str(&raw_instantiated.join("\n"));
                    let resolved = crate::industrial::resolve_spice_params(&scoped_src, None)
                        .map_err(|m| SpiceParseError {
                            line: idx + 1,
                            message: m,
                        })?;
                    resolved.lines().map(|s| s.to_string()).collect::<Vec<_>>()
                } else {
                    raw_instantiated
                };

                expand_lines(&instantiated, defs, &inst, depth + 1, out)?;
            } else {
                out.push(raw.clone());
            }
        }
        Ok(())
    }

    let mut expanded = Vec::new();
    expand_lines(&top_lines, &defs, "", 0, &mut expanded)?;
    Ok(expanded.join("\n"))
}

/// Detect SKY130A / FreePDK45 / ASAP7 BSIM4 model identifiers from a `.MODEL`
/// name, `LEVEL=` parameter, or explicit model reference.
fn detect_bsim4_model(mname_upper: &str, is_pmos: bool, level: Option<f64>) -> Option<BsimModelId> {
    if mname_upper.contains("ASAP7") {
        return Some(
            if is_pmos || mname_upper.contains("PFET") || mname_upper.contains("PMOS") {
                BsimModelId::Asap7PfetRvt
            } else {
                BsimModelId::Asap7NfetRvt
            },
        );
    }
    if mname_upper.contains("FREEPDK45")
        || mname_upper.contains("FP45")
        || mname_upper.contains("PTM45")
    {
        return Some(
            if is_pmos || mname_upper.contains("PFET") || mname_upper.contains("PMOS") {
                BsimModelId::FreePdk45Pfet
            } else {
                BsimModelId::FreePdk45Nfet
            },
        );
    }
    if mname_upper.contains("SG13") || mname_upper.contains("IHP") {
        return Some(
            if is_pmos || mname_upper.contains("PFET") || mname_upper.contains("PMOS") {
                BsimModelId::IhpSg13g2Pfet
            } else {
                BsimModelId::IhpSg13g2Nfet
            },
        );
    }
    if mname_upper.contains("SKY130")
        || mname_upper.contains("NFET_01V8")
        || mname_upper.contains("PFET_01V8")
        || mname_upper.contains("BSIM4")
        || level
            .map(|l| (l - 54.0).abs() < 0.5 || (l - 49.0).abs() < 0.5)
            .unwrap_or(false)
    {
        return Some(
            if is_pmos || mname_upper.contains("PFET") || mname_upper.contains("PMOS") {
                BsimModelId::Sky130aPfet01v8
            } else {
                BsimModelId::Sky130aNfet01v8
            },
        );
    }
    None
}

pub fn parse_spice(source: &str) -> Result<Netlist, SpiceParseError> {
    let joined = join_continuation_lines(source);
    let expanded_raw = expand_subcircuits(&joined)?;
    let expanded =
        if expanded_raw.contains('{') || expanded_raw.to_ascii_lowercase().contains(".param") {
            crate::industrial::resolve_spice_params(&expanded_raw, None).map_err(|m| {
                SpiceParseError {
                    line: 0,
                    message: m,
                }
            })?
        } else {
            expanded_raw
        };
    let source = expanded.as_str();
    let mut models: HashMap<String, ParsedModel> = HashMap::new();
    let mut cards: Vec<(usize, Vec<String>)> = Vec::new();

    for (idx, raw_line) in source.lines().enumerate() {
        let line_no = idx + 1;
        let stripped = raw_line.split(';').next().unwrap_or("").trim();
        if stripped.is_empty() || stripped.starts_with('*') {
            continue;
        }
        let toks: Vec<String> = stripped.split_whitespace().map(|s| s.to_string()).collect();
        if toks.is_empty() {
            continue;
        }
        let head = toks[0].to_ascii_lowercase();
        if head == ".end" {
            break;
        }
        if head == ".model" {
            if toks.len() < 3 {
                return Err(SpiceParseError {
                    line: line_no,
                    message: ".model requires <name> <type>".to_string(),
                });
            }
            let name = toks[1].to_ascii_uppercase();
            let kind_tok = toks[2].split('(').next().unwrap_or("").to_ascii_uppercase();
            let rest: Vec<&str> = toks[2..].iter().map(String::as_str).collect();
            let kv = parse_kv_params(&rest);
            match kind_tok.as_str() {
                "D" => {
                    let mut d = if name.contains("1N4148") {
                        DiodeParams::signal_1n4148()
                    } else if name.contains("LED") {
                        DiodeParams::red_led()
                    } else {
                        DiodeParams::default()
                    };
                    if let Some(&v) = kv.get("IS") {
                        d.is_a = v;
                    }
                    if let Some(&v) = kv.get("N") {
                        d.n = v;
                    }
                    if let Some(&v) = kv.get("RS") {
                        d.rs_ohm = v;
                    }
                    if let Some(&v) = kv.get("BV") {
                        d.bv_v = v;
                    }
                    if let Some(&v) = kv.get("IBV") {
                        d.ibv_a = v;
                    }
                    models.insert(name, ParsedModel::Diode(d));
                }
                "NPN" | "PNP" => {
                    let mut b = if kind_tok == "NPN" {
                        BjtParams::npn_2n2222()
                    } else {
                        BjtParams::pnp_2n2907()
                    };
                    b.polarity = if kind_tok == "NPN" {
                        BjtPolarity::Npn
                    } else {
                        BjtPolarity::Pnp
                    };
                    if let Some(&v) = kv.get("IS") {
                        b.is_a = v;
                    }
                    if let Some(&v) = kv.get("BF") {
                        b.bf = v;
                    }
                    if let Some(&v) = kv.get("BR") {
                        b.br = v;
                    }
                    if let Some(&v) = kv.get("VAF") {
                        b.vaf_v = v;
                    }
                    models.insert(name, ParsedModel::Bjt(b));
                }
                "NMOS" | "PMOS" => {
                    let is_pmos = kind_tok == "PMOS";
                    let mut m = if is_pmos {
                        MosfetParams::square_law(MosfetType::P, 0.7, 1.0e-4, 0.02)
                    } else {
                        MosfetParams::square_law(MosfetType::N, 0.7, 2.0e-4, 0.02)
                    };
                    m.mosfet_type = if is_pmos {
                        MosfetType::P
                    } else {
                        MosfetType::N
                    };
                    if let Some(bsim_id) =
                        detect_bsim4_model(&name, is_pmos, kv.get("LEVEL").copied())
                    {
                        m.model = MosfetModel::Bsim(bsim_id);
                    }
                    if let Some(&v) = kv.get("VTO") {
                        m.vth = v.abs();
                    }
                    if let Some(&v) = kv.get("KP") {
                        m.kp = v;
                    }
                    if let Some(&v) = kv.get("LAMBDA") {
                        m.lambda = v;
                    }
                    models.insert(name, ParsedModel::Mosfet(m));
                }
                _ => {}
            }
            continue;
        }
        if head.starts_with('.') {
            continue; // .op, .dc, .title, .options
        }
        cards.push((line_no, toks));
    }

    let mut nl = Netlist::new(&["gnd"]);
    for (line_no, toks) in cards {
        let label = &toks[0];
        let kind_ch = label.chars().next().unwrap_or(' ').to_ascii_uppercase();
        let node_ref = |nl: &mut Netlist, raw: &str| -> String {
            let idx = nl.ensure_node(raw);
            nl.node_names[idx].clone()
        };

        match kind_ch {
            'R' => {
                if toks.len() < 4 {
                    return Err(SpiceParseError {
                        line: line_no,
                        message: "R card requires 2 nodes and resistance".into(),
                    });
                }
                let a = node_ref(&mut nl, &toks[1]);
                let b = node_ref(&mut nl, &toks[2]);
                let r = parse_spice_value(&toks[3]).map_err(|m| SpiceParseError {
                    line: line_no,
                    message: m,
                })?;
                if !r.is_finite() || r <= 0.0 {
                    return Err(SpiceParseError {
                        line: line_no,
                        message: format!(
                            "resistor '{label}' requires positive finite resistance, got {r}"
                        ),
                    });
                }
                nl.add_resistor(&a, &b, r, label);
            }
            'V' => {
                if toks.len() < 4 {
                    return Err(SpiceParseError {
                        line: line_no,
                        message: "V card requires 2 nodes and voltage".into(),
                    });
                }
                let a = node_ref(&mut nl, &toks[1]);
                let b = node_ref(&mut nl, &toks[2]);
                let val_tok = if toks[3].eq_ignore_ascii_case("dc") && toks.len() >= 5 {
                    &toks[4]
                } else {
                    &toks[3]
                };
                let v = parse_spice_value(val_tok).map_err(|m| SpiceParseError {
                    line: line_no,
                    message: m,
                })?;
                nl.add_v_source(&a, &b, v, label);
            }
            'I' => {
                if toks.len() < 4 {
                    return Err(SpiceParseError {
                        line: line_no,
                        message: "I card requires 2 nodes and current".into(),
                    });
                }
                let a = node_ref(&mut nl, &toks[1]);
                let b = node_ref(&mut nl, &toks[2]);
                let val_tok = if toks[3].eq_ignore_ascii_case("dc") && toks.len() >= 5 {
                    &toks[4]
                } else {
                    &toks[3]
                };
                let i = parse_spice_value(val_tok).map_err(|m| SpiceParseError {
                    line: line_no,
                    message: m,
                })?;
                nl.add_i_source(&a, &b, i, label);
            }
            'D' => {
                if toks.len() < 4 {
                    return Err(SpiceParseError {
                        line: line_no,
                        message: "D card requires anode, cathode, model".into(),
                    });
                }
                let a = node_ref(&mut nl, &toks[1]);
                let c = node_ref(&mut nl, &toks[2]);
                let mname = toks[3].to_ascii_uppercase();
                let params = match models.get(&mname) {
                    Some(ParsedModel::Diode(d)) => *d,
                    _ if mname.contains("1N4148") => DiodeParams::signal_1n4148(),
                    _ if mname.contains("LED") => DiodeParams::red_led(),
                    _ => DiodeParams::default(),
                };
                nl.add_diode(&a, &c, params, label);
            }
            'Q' => {
                // SPICE Q card order: Qname nc nb ne model
                if toks.len() < 5 {
                    return Err(SpiceParseError {
                        line: line_no,
                        message: "Q card requires nc nb ne model".into(),
                    });
                }
                let nc = node_ref(&mut nl, &toks[1]);
                let nb = node_ref(&mut nl, &toks[2]);
                let ne = node_ref(&mut nl, &toks[3]);
                let mname = toks[4].to_ascii_uppercase();
                let params = match models.get(&mname) {
                    Some(ParsedModel::Bjt(b)) => *b,
                    _ if mname.contains("PNP") || mname.contains("2907") => BjtParams::pnp_2n2907(),
                    _ => BjtParams::npn_2n2222(),
                };
                nl.add_bjt(label, &nb, &nc, &ne, params);
            }
            'M' => {
                // SPICE M card order: Mname nd ng ns nb model [W=...] [L=...]
                if toks.len() < 6 {
                    return Err(SpiceParseError {
                        line: line_no,
                        message: "M card requires nd ng ns nb model".into(),
                    });
                }
                let nd = node_ref(&mut nl, &toks[1]);
                let ng = node_ref(&mut nl, &toks[2]);
                let ns = node_ref(&mut nl, &toks[3]);
                let mname = toks[5].to_ascii_uppercase();
                let mut params = match models.get(&mname) {
                    Some(ParsedModel::Mosfet(m)) => m.clone(),
                    _ => {
                        let is_pmos = mname.contains("PMOS") || mname.contains("PFET");
                        let mut m = if is_pmos {
                            MosfetParams::square_law(MosfetType::P, 0.7, 1.0e-4, 0.02)
                        } else {
                            MosfetParams::square_law(MosfetType::N, 0.7, 2.0e-4, 0.02)
                        };
                        if let Some(bsim_id) = detect_bsim4_model(&mname, is_pmos, None) {
                            m.model = MosfetModel::Bsim(bsim_id);
                        }
                        m
                    }
                };
                let rest: Vec<&str> = toks[6..].iter().map(String::as_str).collect();
                let kv = parse_kv_params(&rest);
                if let Some(&w) = kv.get("W") {
                    if !w.is_finite() || w <= 0.0 {
                        return Err(SpiceParseError {
                            line: line_no,
                            message: format!(
                                "MOSFET '{label}' requires positive finite W, got {w}"
                            ),
                        });
                    }
                    params.w_um = w * 1e6;
                }
                if let Some(&l) = kv.get("L") {
                    if !l.is_finite() || l <= 0.0 {
                        return Err(SpiceParseError {
                            line: line_no,
                            message: format!(
                                "MOSFET '{label}' requires positive finite L, got {l}"
                            ),
                        });
                    }
                    params.l_um = l * 1e6;
                }
                nl.add_mosfet(label, &ng, &nd, &ns, params);
            }
            'E' => {
                // SPICE E card: Ename out+ out- in+ in- gain [VMIN=...] [VMAX=...] [ROUT=...]
                if toks.len() < 6 {
                    return Err(SpiceParseError {
                        line: line_no,
                        message: "E card requires out+ out- in+ in- gain".into(),
                    });
                }
                let op = node_ref(&mut nl, &toks[1]);
                let on = node_ref(&mut nl, &toks[2]);
                let ip = node_ref(&mut nl, &toks[3]);
                let in_ = node_ref(&mut nl, &toks[4]);
                let gain = parse_spice_value(&toks[5]).map_err(|m| SpiceParseError {
                    line: line_no,
                    message: m,
                })?;
                let mut params = VcvsParams::linear(gain);
                let rest: Vec<&str> = toks[6..].iter().map(String::as_str).collect();
                let kv = parse_kv_params(&rest);
                if let Some(&v) = kv.get("RIN") {
                    params.r_in_ohm = v;
                }
                if let Some(&v) = kv.get("ROUT") {
                    params.r_out_ohm = v;
                }
                if let (Some(&lo), Some(&hi)) = (kv.get("VMIN"), kv.get("VMAX")) {
                    params.v_rail_min = Some(lo);
                    params.v_rail_max = Some(hi);
                }
                nl.add_vcvs(label, &op, &on, &ip, &in_, params);
            }
            _ => {
                return Err(SpiceParseError {
                    line: line_no,
                    message: format!("unsupported SPICE element card '{label}'"),
                });
            }
        }
    }

    Ok(nl)
}

/// Parse a SPICE3 netlist that may contain inline `.veriloga ... .endva` blocks or
/// `.hdl "<module>"` bindings and instantiate Verilog-A devices via `N<name> p1 p2 ... <module> [param=val ...]`.
pub fn parse_spice_with_veriloga(
    source: &str,
    external_modules: &HashMap<String, crate::va_compiler::CompiledVaModule>,
) -> Result<Netlist, SpiceParseError> {
    let mut va_modules = external_modules.clone();
    let mut cleaned_spice = Vec::new();
    let mut va_cards: Vec<(usize, Vec<String>)> = Vec::new();

    let lines: Vec<&str> = source.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with(".veriloga") {
            let start_line = i + 1;
            i += 1;
            let mut va_buf = String::new();
            let mut closed = false;
            while i < lines.len() {
                if lines[i].trim().eq_ignore_ascii_case(".endva") {
                    closed = true;
                    i += 1;
                    break;
                }
                va_buf.push_str(lines[i]);
                va_buf.push('\n');
                i += 1;
            }
            if !closed {
                return Err(SpiceParseError {
                    line: start_line,
                    message: "unterminated .veriloga block (missing .endva)".into(),
                });
            }
            let compiled =
                crate::va_compiler::compile_veriloga(&va_buf).map_err(|e| SpiceParseError {
                    line: start_line + e.line.saturating_sub(1),
                    message: e.to_string(),
                })?;
            va_modules.insert(compiled.name.to_ascii_uppercase(), compiled);
            continue;
        }
        if lower.starts_with(".hdl") {
            // Optional external .hdl "<path>" directive (resolved if provided in external_modules or on native fs)
            let rest = trimmed[4..].trim().trim_matches('"').trim_matches('\'');
            if !rest.is_empty() && !va_modules.contains_key(&rest.to_ascii_uppercase()) {
                #[cfg(not(target_arch = "wasm32"))]
                if let Ok(file_src) = std::fs::read_to_string(rest) {
                    let compiled =
                        crate::va_compiler::compile_veriloga(&file_src).map_err(|e| {
                            SpiceParseError {
                                line: i + 1,
                                message: e.to_string(),
                            }
                        })?;
                    va_modules.insert(compiled.name.to_ascii_uppercase(), compiled);
                }
            }
            i += 1;
            continue;
        }
        if trimmed.starts_with(['N', 'n']) && !trimmed.starts_with('*') {
            let toks: Vec<String> = trimmed.split_whitespace().map(String::from).collect();
            if toks.len() >= 4 {
                va_cards.push((i + 1, toks));
                i += 1;
                continue;
            }
        }
        cleaned_spice.push(raw);
        i += 1;
    }

    let mut nl = parse_spice(&cleaned_spice.join("\n"))?;
    for (line_no, toks) in va_cards {
        let label = &toks[0];
        let mut param_start = toks.len();
        for (idx, tok) in toks.iter().enumerate().skip(1) {
            if tok.contains('=') {
                param_start = idx;
                break;
            }
        }
        if param_start < 4 {
            return Err(SpiceParseError {
                line: line_no,
                message: format!(
                    "Verilog-A card '{label}' requires at least 2 ports and a module name"
                ),
            });
        }
        let mod_name = toks[param_start - 1].to_ascii_uppercase();
        let module = va_modules
            .get(&mod_name)
            .cloned()
            .ok_or_else(|| SpiceParseError {
                line: line_no,
                message: format!(
                    "unknown Verilog-A module '{}' in card '{label}'",
                    toks[param_start - 1]
                ),
            })?;
        let port_names: Vec<&str> = toks[1..(param_start - 1)]
            .iter()
            .map(String::as_str)
            .collect();
        if port_names.len() != module.ports.len() {
            return Err(SpiceParseError {
                line: line_no,
                message: format!(
                    "Verilog-A card '{label}' has {} ports but module '{}' declares {}",
                    port_names.len(),
                    module.name,
                    module.ports.len()
                ),
            });
        }
        let mut params = std::collections::BTreeMap::new();
        for kv in &toks[param_start..] {
            if let Some((k, v_str)) = kv.split_once('=') {
                let val = parse_spice_value(v_str).map_err(|m| SpiceParseError {
                    line: line_no,
                    message: m,
                })?;
                // Match case-insensitively against declared module parameter names
                let canonical_k = module
                    .params
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(k))
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| k.to_string());
                params.insert(canonical_k, val);
            }
        }
        module
            .validate_params(&params)
            .map_err(|e| SpiceParseError {
                line: line_no,
                message: e.to_string(),
            })?;
        nl.add_va_device(
            label,
            &port_names,
            module,
            params,
            crate::va_compiler::VA_DEFAULT_TEMP_K,
        );
    }
    Ok(nl)
}

/// Export an `ep_circuit::Netlist` to a self-contained SPICE3 `.cir` netlist string.
pub fn export_spice(netlist: &Netlist, title: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "* {} (generated natively by Electrophysics Lab ep-circuit)",
        title
    );

    let node_str = |idx: usize| -> &str {
        if idx == 0 {
            "0"
        } else {
            &netlist.node_names[idx]
        }
    };

    let mut models = Vec::<String>::new();
    for (idx, e) in netlist.elements.iter().enumerate() {
        match e.kind {
            ElementKind::Resistor => {
                let lbl = if e.label.starts_with(['R', 'r']) {
                    e.label.clone()
                } else {
                    format!("R{}", e.label)
                };
                let _ = writeln!(
                    out,
                    "{} {} {} {:.6e}",
                    lbl,
                    node_str(e.nodes[0]),
                    node_str(e.nodes[1]),
                    e.r
                );
            }
            ElementKind::VSource => {
                let lbl = if e.label.starts_with(['V', 'v']) {
                    e.label.clone()
                } else {
                    format!("V{}", e.label)
                };
                let _ = writeln!(
                    out,
                    "{} {} {} DC {:.6e}",
                    lbl,
                    node_str(e.nodes[0]),
                    node_str(e.nodes[1]),
                    e.v
                );
            }
            ElementKind::ISource => {
                let lbl = if e.label.starts_with(['I', 'i']) {
                    e.label.clone()
                } else {
                    format!("I{}", e.label)
                };
                let _ = writeln!(
                    out,
                    "{} {} {} DC {:.6e}",
                    lbl,
                    node_str(e.nodes[0]),
                    node_str(e.nodes[1]),
                    e.i
                );
            }
            ElementKind::Diode => {
                let d = e.diode.unwrap_or_default();
                let lbl = if e.label.starts_with(['D', 'd']) {
                    e.label.clone()
                } else {
                    format!("D{}", e.label)
                };
                let mname = format!("DMOD_{}", idx);
                let _ = writeln!(
                    out,
                    "{} {} {} {}",
                    lbl,
                    node_str(e.nodes[0]),
                    node_str(e.nodes[1]),
                    mname
                );
                let bv_part = if d.bv_v.is_finite() {
                    format!(" BV={:.4} IBV={:.4e}", d.bv_v, d.ibv_a)
                } else {
                    String::new()
                };
                models.push(format!(
                    ".model {} D(IS={:.4e} N={:.4} RS={:.4}{})",
                    mname, d.is_a, d.n, d.rs_ohm, bv_part
                ));
            }
            ElementKind::Bjt => {
                let b = e.bjt.unwrap_or_default();
                let lbl = if e.label.starts_with(['Q', 'q']) {
                    e.label.clone()
                } else {
                    format!("Q{}", e.label)
                };
                let mname = format!("QMOD_{}", idx);
                let kind = if b.polarity == BjtPolarity::Npn {
                    "NPN"
                } else {
                    "PNP"
                };
                // Netlist stores [b, c, e]; SPICE Q card expects nc nb ne
                let _ = writeln!(
                    out,
                    "{} {} {} {} {}",
                    lbl,
                    node_str(e.nodes[1]),
                    node_str(e.nodes[0]),
                    node_str(e.nodes[2]),
                    mname
                );
                let vaf = if b.vaf_v.is_finite() {
                    format!(" VAF={:.4}", b.vaf_v)
                } else {
                    String::new()
                };
                models.push(format!(
                    ".model {} {}(IS={:.4e} BF={:.4} BR={:.4}{})",
                    mname, kind, b.is_a, b.bf, b.br, vaf
                ));
            }
            ElementKind::Mosfet => {
                let q = e.mosfet.as_ref().unwrap();
                let lbl = if e.label.starts_with(['M', 'm']) {
                    e.label.clone()
                } else {
                    format!("M{}", e.label)
                };
                let mname = format!("MMOD_{}", idx);
                let kind = if q.mosfet_type == MosfetType::N {
                    "NMOS"
                } else {
                    "PMOS"
                };
                // Netlist stores [g, d, s]; SPICE M card expects nd ng ns nb
                let _ = writeln!(
                    out,
                    "{} {} {} {} {} {} W={:.4e} L={:.4e}",
                    lbl,
                    node_str(e.nodes[1]),
                    node_str(e.nodes[0]),
                    node_str(e.nodes[2]),
                    node_str(e.nodes[2]),
                    mname,
                    q.w_um * 1e-6,
                    q.l_um * 1e-6
                );
                models.push(format!(
                    ".model {} {}(VTO={:.4} KP={:.4e} LAMBDA={:.4})",
                    mname, kind, q.vth, q.kp, q.lambda
                ));
            }
            ElementKind::Vcvs => {
                let amp = e.vcvs.unwrap_or_default();
                let lbl = if e.label.starts_with(['E', 'e']) {
                    e.label.clone()
                } else {
                    format!("E{}", e.label)
                };
                let mut rails = String::new();
                if let (Some(lo), Some(hi)) = (amp.v_rail_min, amp.v_rail_max) {
                    let _ = write!(rails, " VMIN={:.4} VMAX={:.4}", lo, hi);
                }
                let _ = writeln!(
                    out,
                    "{} {} {} {} {} {:.6e} RIN={:.4e} ROUT={:.4e}{}",
                    lbl,
                    node_str(e.nodes[0]),
                    node_str(e.nodes[1]),
                    node_str(e.nodes[2]),
                    node_str(e.node4),
                    amp.gain,
                    amp.r_in_ohm,
                    amp.r_out_ohm,
                    rails
                );
            }
            ElementKind::Macromodel => {
                if let Some(mm) = &e.macromodel {
                    let lbl = if e.label.starts_with(['X', 'x']) {
                        e.label.clone()
                    } else {
                        format!("X{}", e.label)
                    };
                    let port_list: Vec<&str> =
                        mm.port_nodes.iter().map(|&idx| node_str(idx)).collect();
                    let _ = writeln!(
                        out,
                        "{lbl} {} 0 {}_MACROMODEL",
                        port_list.join(" "),
                        e.label
                    );
                }
            }
            ElementKind::VerilogA => {
                if let Some(va) = &e.va_device {
                    let lbl = if e.label.starts_with(['N', 'n']) {
                        e.label.clone()
                    } else {
                        format!("N{}", e.label)
                    };
                    let port_list: Vec<&str> = va
                        .port_nodes
                        .iter()
                        .take(va.module.ports.len())
                        .map(|&idx| node_str(idx))
                        .collect();
                    let kv_str: String = va
                        .params
                        .iter()
                        .map(|(k, v)| format!(" {k}={v:.6e}"))
                        .collect();
                    let _ = writeln!(
                        out,
                        "{lbl} {} {}{}",
                        port_list.join(" "),
                        va.module.name,
                        kv_str
                    );
                }
            }
        }
    }

    for m in models {
        let _ = writeln!(out, "{}", m);
    }
    let _ = writeln!(out, ".op");
    let _ = writeln!(out, ".end");
    out
}
