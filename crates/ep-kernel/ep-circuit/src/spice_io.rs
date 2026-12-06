//! v8.0 Phase 1 — Self-Contained Pure-Rust SPICE3 `.cir` Parser & Exporter.
//! Zero third-party dependencies. Supports R, V, I, D, Q (NPN/PNP), M (NMOS/PMOS),
//! E (VCVS/Op-Amp), `.model` cards, and standard SPICE SI suffixes.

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
        write!(f, "SPICE parse error on line {}: {}", self.line, self.message)
    }
}

/// Parse a SPICE numeric token with optional SI suffix (f, p, n, u, m, k, meg, g, t).
pub fn parse_spice_value(token: &str) -> Result<f64, String> {
    let raw = token.trim();
    if raw.is_empty() {
        return Err("empty numeric token".to_string());
    }
    if let Ok(v) = raw.parse::<f64>() {
        return Ok(v);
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
                return Ok(v * mult);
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

/// Parse a SPICE3 `.cir` netlist into an `ep_circuit::Netlist`.
pub fn parse_spice(source: &str) -> Result<Netlist, SpiceParseError> {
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
                    let mut d = DiodeParams::default();
                    if let Some(&v) = kv.get("IS") { d.is_a = v; }
                    if let Some(&v) = kv.get("N") { d.n = v; }
                    if let Some(&v) = kv.get("RS") { d.rs_ohm = v; }
                    if let Some(&v) = kv.get("BV") { d.bv_v = v; }
                    if let Some(&v) = kv.get("IBV") { d.ibv_a = v; }
                    models.insert(name, ParsedModel::Diode(d));
                }
                "NPN" | "PNP" => {
                    let mut b = if kind_tok == "NPN" {
                        BjtParams::npn_2n2222()
                    } else {
                        BjtParams::pnp_2n2907()
                    };
                    b.polarity = if kind_tok == "NPN" { BjtPolarity::Npn } else { BjtPolarity::Pnp };
                    if let Some(&v) = kv.get("IS") { b.is_a = v; }
                    if let Some(&v) = kv.get("BF") { b.bf = v; }
                    if let Some(&v) = kv.get("BR") { b.br = v; }
                    if let Some(&v) = kv.get("VAF") { b.vaf_v = v; }
                    models.insert(name, ParsedModel::Bjt(b));
                }
                "NMOS" | "PMOS" => {
                    let mut m = if kind_tok == "NMOS" {
                        MosfetParams::square_law(MosfetType::N, 0.7, 2.0e-4, 0.02)
                    } else {
                        MosfetParams::square_law(MosfetType::P, 0.7, 1.0e-4, 0.02)
                    };
                    m.mosfet_type = if kind_tok == "NMOS" { MosfetType::N } else { MosfetType::P };
                    if let Some(&v) = kv.get("VTO") { m.vth = v.abs(); }
                    if let Some(&v) = kv.get("KP") { m.kp = v; }
                    if let Some(&v) = kv.get("LAMBDA") { m.lambda = v; }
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
                    return Err(SpiceParseError { line: line_no, message: "R card requires 2 nodes and resistance".into() });
                }
                let a = node_ref(&mut nl, &toks[1]);
                let b = node_ref(&mut nl, &toks[2]);
                let r = parse_spice_value(&toks[3]).map_err(|m| SpiceParseError { line: line_no, message: m })?;
                nl.add_resistor(&a, &b, r, label);
            }
            'V' => {
                if toks.len() < 4 {
                    return Err(SpiceParseError { line: line_no, message: "V card requires 2 nodes and voltage".into() });
                }
                let a = node_ref(&mut nl, &toks[1]);
                let b = node_ref(&mut nl, &toks[2]);
                let val_tok = if toks[3].eq_ignore_ascii_case("dc") && toks.len() >= 5 { &toks[4] } else { &toks[3] };
                let v = parse_spice_value(val_tok).map_err(|m| SpiceParseError { line: line_no, message: m })?;
                nl.add_v_source(&a, &b, v, label);
            }
            'I' => {
                if toks.len() < 4 {
                    return Err(SpiceParseError { line: line_no, message: "I card requires 2 nodes and current".into() });
                }
                let a = node_ref(&mut nl, &toks[1]);
                let b = node_ref(&mut nl, &toks[2]);
                let val_tok = if toks[3].eq_ignore_ascii_case("dc") && toks.len() >= 5 { &toks[4] } else { &toks[3] };
                let i = parse_spice_value(val_tok).map_err(|m| SpiceParseError { line: line_no, message: m })?;
                nl.add_i_source(&a, &b, i, label);
            }
            'D' => {
                if toks.len() < 4 {
                    return Err(SpiceParseError { line: line_no, message: "D card requires anode, cathode, model".into() });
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
                    return Err(SpiceParseError { line: line_no, message: "Q card requires nc nb ne model".into() });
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
                    return Err(SpiceParseError { line: line_no, message: "M card requires nd ng ns nb model".into() });
                }
                let nd = node_ref(&mut nl, &toks[1]);
                let ng = node_ref(&mut nl, &toks[2]);
                let ns = node_ref(&mut nl, &toks[3]);
                let mname = toks[5].to_ascii_uppercase();
                let mut params = match models.get(&mname) {
                    Some(ParsedModel::Mosfet(m)) => m.clone(),
                    _ if mname.contains("PMOS") => MosfetParams::square_law(MosfetType::P, 0.7, 1.0e-4, 0.02),
                    _ => MosfetParams::square_law(MosfetType::N, 0.7, 2.0e-4, 0.02),
                };
                let rest: Vec<&str> = toks[6..].iter().map(String::as_str).collect();
                let kv = parse_kv_params(&rest);
                if let Some(&w) = kv.get("W") { params.w_um = w * 1e6; }
                if let Some(&l) = kv.get("L") { params.l_um = l * 1e6; }
                nl.add_mosfet(label, &ng, &nd, &ns, params);
            }
            'E' => {
                // SPICE E card: Ename out+ out- in+ in- gain [VMIN=...] [VMAX=...] [ROUT=...]
                if toks.len() < 6 {
                    return Err(SpiceParseError { line: line_no, message: "E card requires out+ out- in+ in- gain".into() });
                }
                let op = node_ref(&mut nl, &toks[1]);
                let on = node_ref(&mut nl, &toks[2]);
                let ip = node_ref(&mut nl, &toks[3]);
                let in_ = node_ref(&mut nl, &toks[4]);
                let gain = parse_spice_value(&toks[5]).map_err(|m| SpiceParseError { line: line_no, message: m })?;
                let mut params = VcvsParams::linear(gain);
                let rest: Vec<&str> = toks[6..].iter().map(String::as_str).collect();
                let kv = parse_kv_params(&rest);
                if let Some(&v) = kv.get("RIN") { params.r_in_ohm = v; }
                if let Some(&v) = kv.get("ROUT") { params.r_out_ohm = v; }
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

/// Export an `ep_circuit::Netlist` to a self-contained SPICE3 `.cir` netlist string.
pub fn export_spice(netlist: &Netlist, title: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "* {} (generated natively by Electrophysics Lab ep-circuit)", title);

    let node_str = |idx: usize| -> &str {
        if idx == 0 { "0" } else { &netlist.node_names[idx] }
    };

    let mut models = Vec::<String>::new();
    for (idx, e) in netlist.elements.iter().enumerate() {
        match e.kind {
            ElementKind::Resistor => {
                let lbl = if e.label.starts_with(['R', 'r']) { e.label.clone() } else { format!("R{}", e.label) };
                let _ = writeln!(out, "{} {} {} {:.6e}", lbl, node_str(e.nodes[0]), node_str(e.nodes[1]), e.r);
            }
            ElementKind::VSource => {
                let lbl = if e.label.starts_with(['V', 'v']) { e.label.clone() } else { format!("V{}", e.label) };
                let _ = writeln!(out, "{} {} {} DC {:.6e}", lbl, node_str(e.nodes[0]), node_str(e.nodes[1]), e.v);
            }
            ElementKind::ISource => {
                let lbl = if e.label.starts_with(['I', 'i']) { e.label.clone() } else { format!("I{}", e.label) };
                let _ = writeln!(out, "{} {} {} DC {:.6e}", lbl, node_str(e.nodes[0]), node_str(e.nodes[1]), e.i);
            }
            ElementKind::Diode => {
                let d = e.diode.unwrap_or_default();
                let lbl = if e.label.starts_with(['D', 'd']) { e.label.clone() } else { format!("D{}", e.label) };
                let mname = format!("DMOD_{}", idx);
                let _ = writeln!(out, "{} {} {} {}", lbl, node_str(e.nodes[0]), node_str(e.nodes[1]), mname);
                let bv_part = if d.bv_v.is_finite() { format!(" BV={:.4} IBV={:.4e}", d.bv_v, d.ibv_a) } else { String::new() };
                models.push(format!(".model {} D(IS={:.4e} N={:.4} RS={:.4}{})", mname, d.is_a, d.n, d.rs_ohm, bv_part));
            }
            ElementKind::Bjt => {
                let b = e.bjt.unwrap_or_default();
                let lbl = if e.label.starts_with(['Q', 'q']) { e.label.clone() } else { format!("Q{}", e.label) };
                let mname = format!("QMOD_{}", idx);
                let kind = if b.polarity == BjtPolarity::Npn { "NPN" } else { "PNP" };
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
                let vaf = if b.vaf_v.is_finite() { format!(" VAF={:.4}", b.vaf_v) } else { String::new() };
                models.push(format!(
                    ".model {} {}(IS={:.4e} BF={:.4} BR={:.4}{})",
                    mname, kind, b.is_a, b.bf, b.br, vaf
                ));
            }
            ElementKind::Mosfet => {
                let q = e.mosfet.as_ref().unwrap();
                let lbl = if e.label.starts_with(['M', 'm']) { e.label.clone() } else { format!("M{}", e.label) };
                let mname = format!("MMOD_{}", idx);
                let kind = if q.mosfet_type == MosfetType::N { "NMOS" } else { "PMOS" };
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
                let lbl = if e.label.starts_with(['E', 'e']) { e.label.clone() } else { format!("E{}", e.label) };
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
        }
    }

    for m in models {
        let _ = writeln!(out, "{}", m);
    }
    let _ = writeln!(out, ".op");
    let _ = writeln!(out, ".end");
    out
}