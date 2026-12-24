//! TODO V2-4.2 — Declarative S-Expression Custom DRC Constraint Engine.
//!
//! Evaluates declarative S-expression rule sets against a `PcbAssembly`:
//! - Netclass-to-netclass and net-to-net copper clearances
//! - IPC-2221 high-voltage creepage clearances
//! - Differential-pair intra-pair length skew limits
//! - Via and through-hole pad annular ring minimums
//! - Solder-mask web bridge minimums between adjacent pads
//! - Silkscreen-to-pad bridge clearance minimums
//! - Per-netclass minimum trace width

use crate::drc::{ipc2221_min_clearance_mm, segment_to_segment_distance};
use crate::manufacturing::PcbAssembly;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// S-Expression Tokenizer & Recursive-Descent Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SExpr {
    Atom(String),
    List(Vec<SExpr>),
}

impl SExpr {
    pub fn as_atom(&self) -> Option<&str> {
        match self {
            SExpr::Atom(s) => Some(s.as_str()),
            SExpr::List(_) => None,
        }
    }

    pub fn as_list(&self) -> Option<&[SExpr]> {
        match self {
            SExpr::List(v) => Some(v.as_slice()),
            SExpr::Atom(_) => None,
        }
    }

    pub fn head(&self) -> Option<&str> {
        self.as_list()
            .and_then(|v| v.first())
            .and_then(SExpr::as_atom)
    }

    pub fn find_child(&self, tag: &str) -> Option<&[SExpr]> {
        let items = self.as_list()?;
        for child in items.iter().skip(1) {
            if child.head() == Some(tag) {
                return child.as_list();
            }
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    LParen,
    RParen,
    Atom(String),
}

fn tokenize_sexpr(src: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'#' || b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            out.push(Tok::LParen);
            i += 1;
            continue;
        }
        if b == b')' {
            out.push(Tok::RParen);
            i += 1;
            continue;
        }
        if b == b'"' {
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    let next = bytes[i + 1] as char;
                    s.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                    i += 2;
                    continue;
                }
                if c == b'"' {
                    closed = true;
                    i += 1;
                    break;
                }
                s.push(c as char);
                i += 1;
            }
            if !closed {
                return Err("unterminated quoted string in S-expression".into());
            }
            out.push(Tok::Atom(s));
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'('
            && bytes[i] != b')'
            && bytes[i] != b'"'
        {
            i += 1;
        }
        out.push(Tok::Atom(src[start..i].to_string()));
    }
    Ok(out)
}

fn parse_sexpr_node(toks: &[Tok], pos: &mut usize) -> Result<SExpr, String> {
    if *pos >= toks.len() {
        return Err("unexpected end of S-expression".into());
    }
    match &toks[*pos] {
        Tok::Atom(s) => {
            *pos += 1;
            Ok(SExpr::Atom(s.clone()))
        }
        Tok::LParen => {
            *pos += 1;
            let mut items = Vec::new();
            while *pos < toks.len() {
                if toks[*pos] == Tok::RParen {
                    *pos += 1;
                    return Ok(SExpr::List(items));
                }
                items.push(parse_sexpr_node(toks, pos)?);
            }
            Err("unclosed '(' in S-expression".into())
        }
        Tok::RParen => Err("unexpected ')' in S-expression".into()),
    }
}

/// Parse one or more top-level S-expressions from text.
pub fn parse_sexpr_document(src: &str) -> Result<Vec<SExpr>, String> {
    let toks = tokenize_sexpr(src)?;
    let mut pos = 0usize;
    let mut nodes = Vec::new();
    while pos < toks.len() {
        nodes.push(parse_sexpr_node(&toks, &mut pos)?);
    }
    Ok(nodes)
}

// ---------------------------------------------------------------------------
// Declarative DRC Rule AST & Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintMetric {
    Clearance,
    Creepage,
    DiffPairSkew,
    AnnularRing,
    SolderMaskBridge,
    SilkToPad,
    TrackWidth,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclarativeDrcRule {
    pub name: String,
    pub severity: RuleSeverity,
    pub metric: ConstraintMetric,
    pub min_mm: Option<f64>,
    pub max_mm: Option<f64>,
    pub condition: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclarativeRuleSet {
    pub version: u32,
    pub rules: Vec<DeclarativeDrcRule>,
}

fn parse_mm_value(raw: &str) -> Result<f64, String> {
    let trimmed = raw.trim();
    if let Some(v) = trimmed.strip_suffix("mm") {
        v.trim()
            .parse::<f64>()
            .map_err(|_| format!("invalid mm numeric literal '{raw}'"))
    } else if let Some(v) = trimmed.strip_suffix("mil") {
        v.trim()
            .parse::<f64>()
            .map(|mils| mils * 0.0254)
            .map_err(|_| format!("invalid mil numeric literal '{raw}'"))
    } else if let Some(v) = trimmed.strip_suffix("um") {
        v.trim()
            .parse::<f64>()
            .map(|um| um * 1e-3)
            .map_err(|_| format!("invalid um numeric literal '{raw}'"))
    } else {
        trimmed
            .parse::<f64>()
            .map_err(|_| format!("invalid numeric constraint value '{raw}'"))
    }
}

/// Parse a declarative S-expression DRC rules file into a `DeclarativeRuleSet`.
pub fn parse_declarative_drc_rules(src: &str) -> Result<DeclarativeRuleSet, String> {
    let docs = parse_sexpr_document(src)?;
    if docs.is_empty() {
        return Err("empty DRC rules document".into());
    }
    let mut version = 1u32;
    let mut rules = Vec::new();

    for node in &docs {
        let Some(items) = node.as_list() else {
            return Err("top-level DRC entry must be an S-expression list".into());
        };
        let Some(head) = items.first().and_then(SExpr::as_atom) else {
            return Err("empty S-expression list in DRC rules".into());
        };
        match head {
            "version" => {
                let v_str = items
                    .get(1)
                    .and_then(SExpr::as_atom)
                    .ok_or_else(|| "missing version number".to_string())?;
                version = v_str
                    .parse::<u32>()
                    .map_err(|_| format!("invalid DRC version '{v_str}'"))?;
            }
            "rule" => {
                let name = items
                    .get(1)
                    .and_then(SExpr::as_atom)
                    .ok_or_else(|| "rule missing name".to_string())?
                    .to_string();
                let mut severity = RuleSeverity::Error;
                let mut condition: Option<String> = None;
                let mut metric: Option<ConstraintMetric> = None;
                let mut min_mm: Option<f64> = None;
                let mut max_mm: Option<f64> = None;

                for child in items.iter().skip(2) {
                    let Some(cl) = child.as_list() else {
                        continue;
                    };
                    match cl.first().and_then(SExpr::as_atom) {
                        Some("severity") => {
                            if let Some(s) = cl.get(1).and_then(SExpr::as_atom) {
                                severity = match s {
                                    "error" => RuleSeverity::Error,
                                    "warning" => RuleSeverity::Warning,
                                    other => {
                                        return Err(format!(
                                            "unsupported severity '{other}' in rule '{name}'"
                                        ))
                                    }
                                };
                            }
                        }
                        Some("condition") => {
                            condition = cl.get(1).and_then(SExpr::as_atom).map(ToString::to_string);
                        }
                        Some("constraint") => {
                            let kind = cl.get(1).and_then(SExpr::as_atom).ok_or_else(|| {
                                format!("constraint missing kind in rule '{name}'")
                            })?;
                            metric = Some(match kind {
                                "clearance" => ConstraintMetric::Clearance,
                                "creepage" => ConstraintMetric::Creepage,
                                "diff_pair_skew" => ConstraintMetric::DiffPairSkew,
                                "annular_ring" => ConstraintMetric::AnnularRing,
                                "solder_mask_bridge" => ConstraintMetric::SolderMaskBridge,
                                "silk_to_pad" => ConstraintMetric::SilkToPad,
                                "track_width" => ConstraintMetric::TrackWidth,
                                other => {
                                    return Err(format!(
                                        "unknown DRC constraint '{other}' in rule '{name}'"
                                    ))
                                }
                            });
                            for sub in cl.iter().skip(2) {
                                if let Some(sl) = sub.as_list() {
                                    match sl.first().and_then(SExpr::as_atom) {
                                        Some("min") => {
                                            if let Some(raw) = sl.get(1).and_then(SExpr::as_atom) {
                                                min_mm = Some(parse_mm_value(raw)?);
                                            }
                                        }
                                        Some("max") => {
                                            if let Some(raw) = sl.get(1).and_then(SExpr::as_atom) {
                                                max_mm = Some(parse_mm_value(raw)?);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }

                let metric = metric
                    .ok_or_else(|| format!("rule '{name}' is missing a (constraint ...) clause"))?;
                if min_mm.is_none() && max_mm.is_none() {
                    return Err(format!(
                        "rule '{name}' constraint must specify (min ...) or (max ...)"
                    ));
                }
                rules.push(DeclarativeDrcRule {
                    name,
                    severity,
                    metric,
                    min_mm,
                    max_mm,
                    condition,
                });
            }
            other => {
                return Err(format!("unsupported top-level DRC directive '{other}'"));
            }
        }
    }

    Ok(DeclarativeRuleSet { version, rules })
}

// ---------------------------------------------------------------------------
// Constraint Evaluation Context & Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstraintContext {
    /// Net name -> Netclass name (defaults to "Default" if absent).
    pub net_classes: BTreeMap<String, String>,
    /// Differential pair logical name -> (positive net, negative net).
    pub diff_pairs: BTreeMap<String, (String, String)>,
    /// Nominal solder mask expansion around each pad edge (mm, default 0.05 mm).
    pub solder_mask_expansion_mm: f64,
}

impl ConstraintContext {
    pub fn netclass_of<'a>(&'a self, net: &str) -> &'a str {
        self.net_classes
            .get(net)
            .map(String::as_str)
            .unwrap_or("Default")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclarativeDrcViolation {
    pub rule_name: String,
    pub severity: RuleSeverity,
    pub metric: ConstraintMetric,
    pub item_a: String,
    pub item_b: Option<String>,
    pub measured_mm: f64,
    pub limit_mm: f64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclarativeDrcReport {
    pub rules_evaluated: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub clean: bool,
    pub violations: Vec<DeclarativeDrcViolation>,
}

fn eval_single_predicate(
    pred: &str,
    net_a: &str,
    class_a: &str,
    voltage_a: f64,
    net_b: Option<&str>,
    class_b: Option<&str>,
    voltage_b: Option<f64>,
) -> bool {
    let p = pred.trim();
    if p.is_empty() {
        return true;
    }
    fn clean_quote(s: &str) -> &str {
        s.trim().trim_matches('\'').trim_matches('"')
    }

    if let Some((lhs, rhs)) = p.split_once("==") {
        let val = clean_quote(rhs);
        match lhs.trim() {
            "A.NetClass" => return class_a == val,
            "A.Net" => return net_a == val,
            "B.NetClass" => return class_b == Some(val),
            "B.Net" => return net_b == Some(val),
            _ => return false,
        }
    }
    if let Some((lhs, rhs)) = p.split_once(">=") {
        let Ok(thresh) = rhs.trim().parse::<f64>() else {
            return false;
        };
        match lhs.trim() {
            "A.Voltage" => return voltage_a >= thresh,
            "B.Voltage" => return voltage_b.is_some_and(|v| v >= thresh),
            _ => return false,
        }
    }
    true
}

fn eval_condition(
    cond: Option<&str>,
    net_a: &str,
    class_a: &str,
    voltage_a: f64,
    net_b: Option<&str>,
    class_b: Option<&str>,
    voltage_b: Option<f64>,
) -> bool {
    let Some(expr) = cond else {
        return true;
    };
    let eval_dir =
        |na: &str, ca: &str, va: f64, nb: Option<&str>, cb: Option<&str>, vb: Option<f64>| {
            expr.split("||").any(|or_part| {
                or_part
                    .split("&&")
                    .all(|and_part| eval_single_predicate(and_part, na, ca, va, nb, cb, vb))
            })
        };
    if eval_dir(net_a, class_a, voltage_a, net_b, class_b, voltage_b) {
        return true;
    }
    // Symmetric pair match for binary rules (A <-> B)
    if let (Some(nb), Some(cb)) = (net_b, class_b) {
        let vb = voltage_b.unwrap_or(0.0);
        return eval_dir(nb, cb, vb, Some(net_a), Some(class_a), Some(voltage_a));
    }
    false
}

fn rect_distance(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> f64 {
    let dx = (a.0 - b.2).max(b.0 - a.2).max(0.0);
    let dy = (a.1 - b.3).max(b.1 - a.3).max(0.0);
    dx.hypot(dy)
}

fn rect_to_segment_distance(rect: (f64, f64, f64, f64), x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    // Check if either endpoint is inside rect
    let inside = |x: f64, y: f64| x >= rect.0 && x <= rect.2 && y >= rect.1 && y <= rect.3;
    if inside(x1, y1) || inside(x2, y2) {
        return 0.0;
    }
    let edges = [
        ((rect.0, rect.1), (rect.2, rect.1)),
        ((rect.2, rect.1), (rect.2, rect.3)),
        ((rect.2, rect.3), (rect.0, rect.3)),
        ((rect.0, rect.3), (rect.0, rect.1)),
    ];
    let mut best = f64::INFINITY;
    for (e1, e2) in edges {
        let d = segment_to_segment_distance((x1, y1), (x2, y2), e1, e2);
        if d < best {
            best = d;
        }
    }
    best
}

/// Evaluate all declarative S-expression DRC rules against a `PcbAssembly`.
pub fn evaluate_declarative_drc(
    assembly: &PcbAssembly,
    ruleset: &DeclarativeRuleSet,
    ctx: &ConstraintContext,
) -> DeclarativeDrcReport {
    let mut violations = Vec::new();
    let mask_exp = if ctx.solder_mask_expansion_mm > 0.0 {
        ctx.solder_mask_expansion_mm
    } else {
        0.05
    };

    // Precompute total trace length per net for diff_pair_skew rules
    let mut net_lengths: BTreeMap<String, f64> = BTreeMap::new();
    for seg in &assembly.board.segments {
        *net_lengths.entry(seg.net.clone()).or_insert(0.0) += seg.length_mm();
    }

    // Collect all absolute pads and silkscreen lines once
    let mut all_pads = Vec::new();
    let mut all_silk = Vec::new();
    for fp in &assembly.footprints {
        all_pads.extend(fp.absolute_pads());
        for s in fp.absolute_silk() {
            all_silk.push((fp.refdes.clone(), s));
        }
    }

    for rule in &ruleset.rules {
        match rule.metric {
            ConstraintMetric::TrackWidth => {
                let Some(min_w) = rule.min_mm else { continue };
                for seg in &assembly.board.segments {
                    let cls = ctx.netclass_of(&seg.net);
                    if !eval_condition(
                        rule.condition.as_deref(),
                        &seg.net,
                        cls,
                        seg.max_voltage_v,
                        None,
                        None,
                        None,
                    ) {
                        continue;
                    }
                    if seg.width_mm < min_w - 1e-6 {
                        violations.push(DeclarativeDrcViolation {
                            rule_name: rule.name.clone(),
                            severity: rule.severity,
                            metric: rule.metric,
                            item_a: seg.id.clone(),
                            item_b: None,
                            measured_mm: seg.width_mm,
                            limit_mm: min_w,
                            message: format!(
                                "trace '{}' (net {}, class {}) width {:.3}mm < min {:.3}mm",
                                seg.id, seg.net, cls, seg.width_mm, min_w
                            ),
                        });
                    }
                }
            }
            ConstraintMetric::Clearance | ConstraintMetric::Creepage => {
                let rule_min = rule.min_mm.unwrap_or(0.0);
                let segs = &assembly.board.segments;
                for i in 0..segs.len() {
                    for j in (i + 1)..segs.len() {
                        let a = &segs[i];
                        let b = &segs[j];
                        if a.net == b.net || a.layer != b.layer {
                            continue;
                        }
                        let ca = ctx.netclass_of(&a.net);
                        let cb = ctx.netclass_of(&b.net);
                        if !eval_condition(
                            rule.condition.as_deref(),
                            &a.net,
                            ca,
                            a.max_voltage_v,
                            Some(&b.net),
                            Some(cb),
                            Some(b.max_voltage_v),
                        ) {
                            continue;
                        }
                        let req = if rule.metric == ConstraintMetric::Creepage {
                            let peak_v = a.max_voltage_v.max(b.max_voltage_v);
                            rule_min.max(ipc2221_min_clearance_mm(peak_v))
                        } else {
                            rule_min
                        };
                        let c2c = segment_to_segment_distance(
                            (a.x1_mm, a.y1_mm),
                            (a.x2_mm, a.y2_mm),
                            (b.x1_mm, b.y1_mm),
                            (b.x2_mm, b.y2_mm),
                        );
                        let gap = (c2c - 0.5 * (a.width_mm + b.width_mm)).max(0.0);
                        if gap < req - 1e-6 {
                            violations.push(DeclarativeDrcViolation {
                                rule_name: rule.name.clone(),
                                severity: rule.severity,
                                metric: rule.metric,
                                item_a: a.id.clone(),
                                item_b: Some(b.id.clone()),
                                measured_mm: gap,
                                limit_mm: req,
                                message: format!(
                                    "{:?} gap {:.3}mm between '{}' ({}) and '{}' ({}) < required {:.3}mm",
                                    rule.metric, gap, a.id, a.net, b.id, b.net, req
                                ),
                            });
                        }
                    }
                }
            }
            ConstraintMetric::DiffPairSkew => {
                let Some(max_skew) = rule.max_mm else {
                    continue;
                };
                for (pair_name, (net_p, net_n)) in &ctx.diff_pairs {
                    let lp = net_lengths.get(net_p).copied().unwrap_or(0.0);
                    let ln = net_lengths.get(net_n).copied().unwrap_or(0.0);
                    let skew = (lp - ln).abs();
                    if skew > max_skew + 1e-6 {
                        violations.push(DeclarativeDrcViolation {
                            rule_name: rule.name.clone(),
                            severity: rule.severity,
                            metric: rule.metric,
                            item_a: net_p.clone(),
                            item_b: Some(net_n.clone()),
                            measured_mm: skew,
                            limit_mm: max_skew,
                            message: format!(
                                "diff pair '{pair_name}' ({net_p}/{net_n}) skew {skew:.3}mm > max {max_skew:.3}mm"
                            ),
                        });
                    }
                }
            }
            ConstraintMetric::AnnularRing => {
                let Some(min_ring) = rule.min_mm else {
                    continue;
                };
                for via in &assembly.board.vias {
                    let ring = 0.5 * (via.pad_diameter_mm - via.drill_mm);
                    if ring < min_ring - 1e-6 {
                        violations.push(DeclarativeDrcViolation {
                            rule_name: rule.name.clone(),
                            severity: rule.severity,
                            metric: rule.metric,
                            item_a: via.id.clone(),
                            item_b: None,
                            measured_mm: ring,
                            limit_mm: min_ring,
                            message: format!(
                                "via '{}' annular ring {:.3}mm < min {:.3}mm",
                                via.id, ring, min_ring
                            ),
                        });
                    }
                }
                for pad in &all_pads {
                    if pad.drill_mm > 0.0 {
                        let min_dim = pad.width_mm.min(pad.height_mm);
                        let ring = 0.5 * (min_dim - pad.drill_mm);
                        if ring < min_ring - 1e-6 {
                            violations.push(DeclarativeDrcViolation {
                                rule_name: rule.name.clone(),
                                severity: rule.severity,
                                metric: rule.metric,
                                item_a: pad.id(),
                                item_b: None,
                                measured_mm: ring,
                                limit_mm: min_ring,
                                message: format!(
                                    "THT pad '{}' annular ring {:.3}mm < min {:.3}mm",
                                    pad.id(),
                                    ring,
                                    min_ring
                                ),
                            });
                        }
                    }
                }
            }
            ConstraintMetric::SolderMaskBridge => {
                let Some(min_web) = rule.min_mm else { continue };
                for i in 0..all_pads.len() {
                    for j in (i + 1)..all_pads.len() {
                        let pa = &all_pads[i];
                        let pb = &all_pads[j];
                        if pa.net == pb.net && !pa.net.is_empty() {
                            continue;
                        }
                        let same_side = (pa.on_mask_side(false) && pb.on_mask_side(false))
                            || (pa.on_mask_side(true) && pb.on_mask_side(true));
                        if !same_side {
                            continue;
                        }
                        let pad_gap = rect_distance(pa.bbox(), pb.bbox());
                        let mask_web = (pad_gap - 2.0 * mask_exp).max(0.0);
                        if mask_web < min_web - 1e-6 {
                            violations.push(DeclarativeDrcViolation {
                                rule_name: rule.name.clone(),
                                severity: rule.severity,
                                metric: rule.metric,
                                item_a: pa.id(),
                                item_b: Some(pb.id()),
                                measured_mm: mask_web,
                                limit_mm: min_web,
                                message: format!(
                                    "solder mask web {:.3}mm between '{}' and '{}' < min {:.3}mm",
                                    mask_web,
                                    pa.id(),
                                    pb.id(),
                                    min_web
                                ),
                            });
                        }
                    }
                }
            }
            ConstraintMetric::SilkToPad => {
                let Some(min_silk) = rule.min_mm else {
                    continue;
                };
                for (fp_ref, silk) in &all_silk {
                    for pad in &all_pads {
                        if !pad.on_mask_side(false) {
                            continue;
                        }
                        let d = rect_to_segment_distance(
                            pad.bbox(),
                            silk.x1_mm,
                            silk.y1_mm,
                            silk.x2_mm,
                            silk.y2_mm,
                        );
                        let clear = (d - 0.5 * 0.15_f64).max(0.0);
                        if clear < min_silk - 1e-6 {
                            violations.push(DeclarativeDrcViolation {
                                rule_name: rule.name.clone(),
                                severity: rule.severity,
                                metric: rule.metric,
                                item_a: format!("{fp_ref}:silk"),
                                item_b: Some(pad.id()),
                                measured_mm: clear,
                                limit_mm: min_silk,
                                message: format!(
                                    "silkscreen on '{}' clears pad '{}' by {:.3}mm < min {:.3}mm",
                                    fp_ref,
                                    pad.id(),
                                    clear,
                                    min_silk
                                ),
                            });
                        }
                    }
                }
            }
        }
    }

    let error_count = violations
        .iter()
        .filter(|v| v.severity == RuleSeverity::Error)
        .count();
    let warning_count = violations
        .iter()
        .filter(|v| v.severity == RuleSeverity::Warning)
        .count();
    DeclarativeDrcReport {
        rules_evaluated: ruleset.rules.len(),
        error_count,
        warning_count,
        clean: error_count == 0,
        violations,
    }
}
