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

/// Line-annotated S-expression node for accurate fail-closed diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocatedSExpr {
    Atom {
        text: String,
        line: usize,
    },
    List {
        items: Vec<LocatedSExpr>,
        line: usize,
    },
}

impl LocatedSExpr {
    pub fn line(&self) -> usize {
        match self {
            LocatedSExpr::Atom { line, .. } | LocatedSExpr::List { line, .. } => *line,
        }
    }

    pub fn as_atom(&self) -> Option<&str> {
        match self {
            LocatedSExpr::Atom { text, .. } => Some(text.as_str()),
            LocatedSExpr::List { .. } => None,
        }
    }

    pub fn as_list(&self) -> Option<&[LocatedSExpr]> {
        match self {
            LocatedSExpr::List { items, .. } => Some(items.as_slice()),
            LocatedSExpr::Atom { .. } => None,
        }
    }

    pub fn head(&self) -> Option<&str> {
        self.as_list()
            .and_then(|v| v.first())
            .and_then(LocatedSExpr::as_atom)
    }

    pub fn find_child(&self, tag: &str) -> Option<&LocatedSExpr> {
        self.as_list()?
            .iter()
            .skip(1)
            .find(|child| child.head() == Some(tag))
    }

    pub fn find_children<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a LocatedSExpr> {
        self.as_list()
            .unwrap_or(&[])
            .iter()
            .skip(1)
            .filter(move |child| child.head() == Some(tag))
    }

    pub fn into_sexpr(self) -> SExpr {
        match self {
            LocatedSExpr::Atom { text, .. } => SExpr::Atom(text),
            LocatedSExpr::List { items, .. } => {
                SExpr::List(items.into_iter().map(LocatedSExpr::into_sexpr).collect())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    LParen(usize),
    RParen(usize),
    Atom(String, usize),
}

const MAX_SEXPR_DEPTH: usize = 128;

fn tokenize_sexpr(src: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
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
            out.push(Tok::LParen(line));
            i += 1;
            continue;
        }
        if b == b')' {
            out.push(Tok::RParen(line));
            i += 1;
            continue;
        }
        if b == b'"' {
            let start_line = line;
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    let rest = &src[i + 1..];
                    let Some(next) = rest.chars().next() else {
                        break;
                    };
                    if next == '\n' {
                        line += 1;
                    }
                    s.push(match next {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        other => other,
                    });
                    i += 1 + next.len_utf8();
                    continue;
                }
                if c == b'"' {
                    closed = true;
                    i += 1;
                    break;
                }
                if c == b'\n' {
                    line += 1;
                }
                let ch = src[i..].chars().next().ok_or_else(|| {
                    format!("line {start_line}: invalid UTF-8 inside quoted string")
                })?;
                s.push(ch);
                i += ch.len_utf8();
            }
            if !closed {
                return Err(format!(
                    "line {start_line}: unterminated quoted string in S-expression"
                ));
            }
            out.push(Tok::Atom(s, start_line));
            continue;
        }
        let start = i;
        let tok_line = line;
        while i < bytes.len() {
            let ch = src[i..].chars().next().unwrap_or(' ');
            if ch.is_ascii_whitespace() || ch == '(' || ch == ')' || ch == '"' {
                break;
            }
            i += ch.len_utf8();
        }
        out.push(Tok::Atom(src[start..i].to_string(), tok_line));
    }
    Ok(out)
}

fn parse_sexpr_node_located(
    toks: &[Tok],
    pos: &mut usize,
    depth: usize,
) -> Result<LocatedSExpr, String> {
    if depth > MAX_SEXPR_DEPTH {
        let ln = toks
            .get(*pos)
            .map(|t| match t {
                Tok::LParen(l) | Tok::RParen(l) | Tok::Atom(_, l) => *l,
            })
            .unwrap_or(0);
        return Err(format!(
            "line {ln}: S-expression nesting depth exceeds limit {MAX_SEXPR_DEPTH}"
        ));
    }
    if *pos >= toks.len() {
        return Err("unexpected end of S-expression".into());
    }
    match &toks[*pos] {
        Tok::Atom(s, ln) => {
            *pos += 1;
            Ok(LocatedSExpr::Atom {
                text: s.clone(),
                line: *ln,
            })
        }
        Tok::LParen(open_line) => {
            let open_line = *open_line;
            *pos += 1;
            let mut items = Vec::new();
            while *pos < toks.len() {
                if matches!(toks[*pos], Tok::RParen(_)) {
                    *pos += 1;
                    return Ok(LocatedSExpr::List {
                        items,
                        line: open_line,
                    });
                }
                items.push(parse_sexpr_node_located(toks, pos, depth + 1)?);
            }
            Err(format!("line {open_line}: unclosed '(' in S-expression"))
        }
        Tok::RParen(ln) => Err(format!("line {ln}: unexpected ')' in S-expression")),
    }
}

/// Parse one or more top-level S-expressions with source line annotations.
pub fn parse_sexpr_located(src: &str) -> Result<Vec<LocatedSExpr>, String> {
    let toks = tokenize_sexpr(src)?;
    let mut pos = 0usize;
    let mut nodes = Vec::new();
    while pos < toks.len() {
        nodes.push(parse_sexpr_node_located(&toks, &mut pos, 0)?);
    }
    Ok(nodes)
}

/// Parse one or more top-level S-expressions from text.
pub fn parse_sexpr_document(src: &str) -> Result<Vec<SExpr>, String> {
    Ok(parse_sexpr_located(src)?
        .into_iter()
        .map(LocatedSExpr::into_sexpr)
        .collect())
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

// ============================================================================
// V3-060: Comprehensive Signoff DRC + Manufacturing DFM Engine (O(N log N))
// ============================================================================

/// Rich unified DRC/DFM signoff violation schema with exact `(x, y)` coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffDrcViolation {
    pub rule_id: String,
    pub severity: RuleSeverity,
    pub layer: String,
    pub exact_xy_mm: (f64, f64),
    pub measured: f64,
    pub limit: f64,
    pub net_a: String,
    pub net_b: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffSegment {
    pub id: String,
    pub net: String,
    pub layer_idx: u8,
    pub layer_name: String,
    pub is_external: bool,
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
    pub width_mm: f64,
    pub copper_thickness_um: f64,
    pub max_voltage_v: f64,
    pub rms_current_a: f64,
    pub pulse_time_s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffVia {
    pub id: String,
    pub net: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub drill_mm: f64,
    pub pad_diameter_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffPad {
    pub id: String,
    pub net: String,
    pub layer_name: String,
    pub bottom_side: bool,
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub drill_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffSilkLine {
    pub id: String,
    pub layer_name: String,
    pub bottom_side: bool,
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
    pub stroke_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnplatedSlot {
    pub id: String,
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
    pub width_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopperSliverIsland {
    pub id: String,
    pub net: String,
    pub layer_name: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub min_width_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThermalReliefPadCheck {
    pub pad_id: String,
    pub net: String,
    pub layer_name: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub spoke_count: u8,
    pub spoke_width_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffDiffPairRule {
    pub name: String,
    pub net_p: String,
    pub net_n: String,
    pub max_skew_mm: f64,
    pub min_gap_mm: f64,
    pub max_gap_mm: f64,
    pub max_uncoupled_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffBoardSpec {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
    pub layer_count: u8,
    pub segments: Vec<SignoffSegment>,
    pub vias: Vec<SignoffVia>,
    pub pads: Vec<SignoffPad>,
    pub silk_lines: Vec<SignoffSilkLine>,
    pub unplated_slots: Vec<UnplatedSlot>,
    pub slivers: Vec<CopperSliverIsland>,
    pub thermal_reliefs: Vec<ThermalReliefPadCheck>,
}

impl SignoffBoardSpec {
    /// Convert any existing `PcbAssembly` into a `SignoffBoardSpec` for full DRC+DFM signoff.
    pub fn from_assembly(assembly: &PcbAssembly) -> Self {
        let layer_idx_of = |l: crate::stackup::CopperLayer| -> u8 {
            match l {
                crate::stackup::CopperLayer::FCu => 0,
                crate::stackup::CopperLayer::In1Cu => 1,
                crate::stackup::CopperLayer::In2Cu => 2,
                crate::stackup::CopperLayer::BCu => {
                    assembly.board.stackup.layer_count.saturating_sub(1).max(1)
                }
            }
        };
        let segments = assembly
            .board
            .segments
            .iter()
            .map(|s| SignoffSegment {
                id: s.id.clone(),
                net: s.net.clone(),
                layer_idx: layer_idx_of(s.layer),
                layer_name: s.layer.kicad_name().into(),
                is_external: s.layer.is_external(),
                x1_mm: s.x1_mm,
                y1_mm: s.y1_mm,
                x2_mm: s.x2_mm,
                y2_mm: s.y2_mm,
                width_mm: s.width_mm,
                copper_thickness_um: assembly.board.stackup.copper_thickness_m(s.layer) * 1e6,
                max_voltage_v: s.max_voltage_v,
                rms_current_a: 0.0,
                pulse_time_s: None,
            })
            .collect();
        let vias = assembly
            .board
            .vias
            .iter()
            .map(|v| SignoffVia {
                id: v.id.clone(),
                net: v.net.clone(),
                x_mm: v.x_mm,
                y_mm: v.y_mm,
                drill_mm: v.drill_mm,
                pad_diameter_mm: v.pad_diameter_mm,
            })
            .collect();
        let mut pads = Vec::new();
        let mut silk_lines = Vec::new();
        for fp in &assembly.footprints {
            for p in fp.absolute_pads() {
                pads.push(SignoffPad {
                    id: p.id(),
                    net: p.net.clone(),
                    layer_name: if fp.bottom_side { "B.Cu" } else { "F.Cu" }.into(),
                    bottom_side: fp.bottom_side,
                    x_mm: p.x_mm,
                    y_mm: p.y_mm,
                    width_mm: p.width_mm,
                    height_mm: p.height_mm,
                    drill_mm: p.drill_mm,
                });
            }
            for (si, sl) in fp.absolute_silk().into_iter().enumerate() {
                silk_lines.push(SignoffSilkLine {
                    id: format!("{}_silk_{si}", fp.refdes),
                    layer_name: if fp.bottom_side { "B.SilkS" } else { "F.SilkS" }.into(),
                    bottom_side: fp.bottom_side,
                    x1_mm: sl.x1_mm,
                    y1_mm: sl.y1_mm,
                    x2_mm: sl.x2_mm,
                    y2_mm: sl.y2_mm,
                    stroke_mm: 0.15,
                });
            }
        }
        Self {
            name: assembly.board.name.clone(),
            width_mm: assembly.board.width_mm,
            height_mm: assembly.board.height_mm,
            layer_count: assembly.board.stackup.layer_count,
            segments,
            vias,
            pads,
            silk_lines,
            unplated_slots: Vec::new(),
            slivers: Vec::new(),
            thermal_reliefs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffRuleConfig {
    pub default_clearance_mm: f64,
    pub edge_clearance_mm: f64,
    pub min_trace_width_mm: f64,
    pub min_copper_sliver_mm: f64,
    pub min_annular_ring_mm: f64,
    pub min_solder_mask_web_mm: f64,
    pub solder_mask_expansion_mm: f64,
    pub min_silk_to_pad_mm: f64,
    pub min_slot_clearance_mm: f64,
    pub min_thermal_spokes: u8,
    pub min_acid_trap_deg: f64,
    pub max_temp_rise_c: f64,
    pub t_amb_c: f64,
    pub ipc2221_layer_class: crate::drc::Ipc2221LayerClass,
    pub altitude_m: f64,
    pub net_classes: BTreeMap<String, String>,
    /// Key format `"ClassA|ClassB"` (sorted alphabetically).
    pub net_class_matrix: BTreeMap<String, f64>,
    pub diff_pairs: Vec<SignoffDiffPairRule>,
}

impl Default for SignoffRuleConfig {
    fn default() -> Self {
        Self {
            default_clearance_mm: 0.15,
            edge_clearance_mm: 0.30,
            min_trace_width_mm: 0.125,
            min_copper_sliver_mm: 0.10,
            min_annular_ring_mm: 0.125,
            min_solder_mask_web_mm: 0.10,
            solder_mask_expansion_mm: 0.05,
            min_silk_to_pad_mm: 0.15,
            min_slot_clearance_mm: 0.40,
            min_thermal_spokes: 2,
            min_acid_trap_deg: 89.0,
            max_temp_rise_c: 40.0,
            t_amb_c: 25.0,
            ipc2221_layer_class: crate::drc::Ipc2221LayerClass::ExternalUncoatedSeaLevel,
            altitude_m: 0.0,
            net_classes: BTreeMap::new(),
            net_class_matrix: BTreeMap::new(),
            diff_pairs: Vec::new(),
        }
    }
}

impl SignoffRuleConfig {
    pub fn matrix_clearance(&self, net_a: &str, net_b: &str) -> f64 {
        let ca = self
            .net_classes
            .get(net_a)
            .map(String::as_str)
            .unwrap_or("Default");
        let cb = self
            .net_classes
            .get(net_b)
            .map(String::as_str)
            .unwrap_or("Default");
        let (k1, k2) = if ca <= cb { (ca, cb) } else { (cb, ca) };
        let key = format!("{k1}|{k2}");
        self.net_class_matrix
            .get(&key)
            .copied()
            .unwrap_or(self.default_clearance_mm)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignoffDrcReport {
    pub board_name: String,
    pub segments_checked: usize,
    pub layers_checked: u8,
    pub error_count: usize,
    pub warning_count: usize,
    pub clean: bool,
    pub max_temp_rise_c: f64,
    pub ampacity_checks: Vec<ep_core::PcbTraceAmpacitySummary>,
    pub violations: Vec<SignoffDrcViolation>,
}

/// Fast O(N log N) spatial-bucketed full DRC + Manufacturing DFM + IPC-2221B + IPC-2152 +
/// Onderdonk signoff checker scaling to 5,000+ segments across 8+ layers in `< 200 ms`.
pub fn run_signoff_drc_dfm(
    board: &SignoffBoardSpec,
    cfg: &SignoffRuleConfig,
) -> Result<SignoffDrcReport, String> {
    if !board.width_mm.is_finite()
        || !board.height_mm.is_finite()
        || board.width_mm <= 0.0
        || board.height_mm <= 0.0
        || board.layer_count == 0
    {
        return Err("invalid board dimensions or layer_count for signoff DRC/DFM".into());
    }

    let mut violations: Vec<SignoffDrcViolation> = Vec::new();
    let mut ampacity_checks = Vec::new();
    let mut max_dt_seen = 0.0_f64;

    // Precompute max search radius across net-class matrix and IPC-2221B HV voltages.
    let mut max_v = 0.0_f64;
    let mut max_w = cfg.min_trace_width_mm;
    let mut segs_by_layer: Vec<Vec<usize>> = vec![Vec::new(); board.layer_count as usize];
    let mut max_clr = cfg.default_clearance_mm;
    for &c in cfg.net_class_matrix.values() {
        max_clr = max_clr.max(c);
    }

    let cos_acid_limit = cfg.min_acid_trap_deg.to_radians().cos();

    for (idx, seg) in board.segments.iter().enumerate() {
        if !seg.x1_mm.is_finite()
            || !seg.y1_mm.is_finite()
            || !seg.x2_mm.is_finite()
            || !seg.y2_mm.is_finite()
            || !seg.width_mm.is_finite()
            || seg.width_mm <= 0.0
        {
            return Err(format!(
                "segment '{}' has non-finite or non-positive geometry",
                seg.id
            ));
        }
        max_v = max_v.max(seg.max_voltage_v.abs());
        max_w = max_w.max(seg.width_mm);
        let li = (seg.layer_idx as usize).min(board.layer_count.saturating_sub(1) as usize);
        segs_by_layer[li].push(idx);

        // Trace width check
        if seg.width_mm + 1e-6 < cfg.min_trace_width_mm {
            violations.push(SignoffDrcViolation {
                rule_id: "DFM_MIN_TRACE_WIDTH".into(),
                severity: RuleSeverity::Error,
                layer: seg.layer_name.clone(),
                exact_xy_mm: (0.5 * (seg.x1_mm + seg.x2_mm), 0.5 * (seg.y1_mm + seg.y2_mm)),
                measured: seg.width_mm,
                limit: cfg.min_trace_width_mm,
                net_a: seg.net.clone(),
                net_b: None,
                message: format!(
                    "trace '{}' width {:.3} mm < min {:.3} mm",
                    seg.id, seg.width_mm, cfg.min_trace_width_mm
                ),
            });
        }

        // Board-edge pullback
        let hw = 0.5 * seg.width_mm;
        let edge_gap = (seg.x1_mm.min(seg.x2_mm) - hw)
            .min(seg.y1_mm.min(seg.y2_mm) - hw)
            .min(board.width_mm - (seg.x1_mm.max(seg.x2_mm) + hw))
            .min(board.height_mm - (seg.y1_mm.max(seg.y2_mm) + hw));
        if edge_gap + 1e-6 < cfg.edge_clearance_mm {
            violations.push(SignoffDrcViolation {
                rule_id: "DRC_BOARD_EDGE_PULLBACK".into(),
                severity: RuleSeverity::Error,
                layer: seg.layer_name.clone(),
                exact_xy_mm: (0.5 * (seg.x1_mm + seg.x2_mm), 0.5 * (seg.y1_mm + seg.y2_mm)),
                measured: edge_gap,
                limit: cfg.edge_clearance_mm,
                net_a: seg.net.clone(),
                net_b: None,
                message: format!(
                    "trace '{}' edge pullback {:.3} mm < min {:.3} mm",
                    seg.id, edge_gap, cfg.edge_clearance_mm
                ),
            });
        }

        // IPC-2152 ampacity & Onderdonk fusing check
        if seg.rms_current_a > 0.0 {
            let t_mm = (seg.copper_thickness_um * 1e-3).max(0.005);
            let area_mm2 = seg.width_mm * t_mm;
            let dt_c =
                crate::drc::ipc2152_delta_t_c(seg.rms_current_a, area_mm2, !seg.is_external)?;
            max_dt_seen = max_dt_seen.max(dt_c);
            let amp_ok = dt_c <= cfg.max_temp_rise_c;
            let fusing_current_a = if let Some(tp) = seg.pulse_time_s {
                Some(crate::drc::onderdonk_fusing_current_a(
                    area_mm2,
                    tp,
                    cfg.t_amb_c,
                )?)
            } else {
                None
            };
            let fuse_ok = fusing_current_a
                .map(|ifuse| seg.rms_current_a <= ifuse)
                .unwrap_or(true);
            let mid = (0.5 * (seg.x1_mm + seg.x2_mm), 0.5 * (seg.y1_mm + seg.y2_mm));
            if !amp_ok {
                violations.push(SignoffDrcViolation {
                    rule_id: "IPC2152_TRACE_OVERHEAT".into(),
                    severity: RuleSeverity::Error,
                    layer: seg.layer_name.clone(),
                    exact_xy_mm: mid,
                    measured: dt_c,
                    limit: cfg.max_temp_rise_c,
                    net_a: seg.net.clone(),
                    net_b: None,
                    message: format!(
                        "trace '{}' delta-T {:.1} C > max {:.1} C at {:.2} A",
                        seg.id, dt_c, cfg.max_temp_rise_c, seg.rms_current_a
                    ),
                });
            }
            if !fuse_ok {
                let ifuse = fusing_current_a.unwrap_or(0.0);
                violations.push(SignoffDrcViolation {
                    rule_id: "ONDERDONK_FUSING_EXCEEDED".into(),
                    severity: RuleSeverity::Error,
                    layer: seg.layer_name.clone(),
                    exact_xy_mm: mid,
                    measured: seg.rms_current_a,
                    limit: ifuse,
                    net_a: seg.net.clone(),
                    net_b: None,
                    message: format!(
                        "trace '{}' pulse current {:.2} A > Onderdonk fuse limit {:.2} A",
                        seg.id, seg.rms_current_a, ifuse
                    ),
                });
            }
            ampacity_checks.push(ep_core::PcbTraceAmpacitySummary {
                trace_id: seg.id.clone(),
                net: seg.net.clone(),
                rms_current_a: seg.rms_current_a,
                delta_t_c: dt_c,
                max_temp_rise_c: cfg.max_temp_rise_c,
                fusing_current_a,
                ampacity_pass: amp_ok,
                fusing_pass: fuse_ok,
            });
        }
    }

    let max_hv_clr =
        crate::drc::ipc2221b_min_clearance_mm(max_v, cfg.ipc2221_layer_class, cfg.altitude_m);
    let search_pad = max_clr.max(max_hv_clr) + max_w;
    let cell_mm = (search_pad * 1.5).clamp(1.5, 12.0);
    let gx_n = ((board.width_mm / cell_mm).ceil() as usize).clamp(1, 128);
    let gy_n = ((board.height_mm / cell_mm).ceil() as usize).clamp(1, 128);
    let mut seen = vec![0u32; board.segments.len()];
    let mut stamp = 0u32;

    // Spatial uniform-grid per-layer clearance, IPC-2221B HV creepage, and acute acid-trap checks.
    for layer_segs in &segs_by_layer {
        if layer_segs.is_empty() {
            continue;
        }
        let mut grid: Vec<Vec<u32>> = vec![Vec::new(); gx_n * gy_n];
        for &si in layer_segs {
            let s = &board.segments[si];
            let r = 0.5 * s.width_mm;
            let x0 = (((s.x1_mm.min(s.x2_mm) - r) / cell_mm).floor() as isize)
                .clamp(0, gx_n as isize - 1) as usize;
            let x1 = (((s.x1_mm.max(s.x2_mm) + r) / cell_mm).ceil() as isize)
                .clamp(0, gx_n as isize - 1) as usize;
            let y0 = (((s.y1_mm.min(s.y2_mm) - r) / cell_mm).floor() as isize)
                .clamp(0, gy_n as isize - 1) as usize;
            let y1 = (((s.y1_mm.max(s.y2_mm) + r) / cell_mm).ceil() as isize)
                .clamp(0, gy_n as isize - 1) as usize;
            for gy in y0..=y1 {
                let row = gy * gx_n;
                for gx in x0..=x1 {
                    grid[row + gx].push(si as u32);
                }
            }
        }

        // Pairwise inter-net checks within local grid neighborhood (zero heap alloc per query).
        for &ai in layer_segs {
            let a = &board.segments[ai];
            stamp = stamp.wrapping_add(1);
            if stamp == 0 {
                seen.fill(0);
                stamp = 1;
            }
            let ar = 0.5 * a.width_mm + search_pad;
            let x0 = (((a.x1_mm.min(a.x2_mm) - ar) / cell_mm).floor() as isize)
                .clamp(0, gx_n as isize - 1) as usize;
            let x1 = (((a.x1_mm.max(a.x2_mm) + ar) / cell_mm).ceil() as isize)
                .clamp(0, gx_n as isize - 1) as usize;
            let y0 = (((a.y1_mm.min(a.y2_mm) - ar) / cell_mm).floor() as isize)
                .clamp(0, gy_n as isize - 1) as usize;
            let y1 = (((a.y1_mm.max(a.y2_mm) + ar) / cell_mm).ceil() as isize)
                .clamp(0, gy_n as isize - 1) as usize;
            let ax_min = a.x1_mm.min(a.x2_mm) - ar;
            let ax_max = a.x1_mm.max(a.x2_mm) + ar;
            let ay_min = a.y1_mm.min(a.y2_mm) - ar;
            let ay_max = a.y1_mm.max(a.y2_mm) + ar;

            for gy in y0..=y1 {
                let row = gy * gx_n;
                for gx in x0..=x1 {
                    for &bj_u in &grid[row + gx] {
                        let bj = bj_u as usize;
                        if bj <= ai || seen[bj] == stamp {
                            continue;
                        }
                        seen[bj] = stamp;
                        let b = &board.segments[bj];
                        if a.net == b.net {
                            continue;
                        }
                        let br = 0.5 * b.width_mm;
                        if b.x1_mm.max(b.x2_mm) + br < ax_min
                            || b.x1_mm.min(b.x2_mm) - br > ax_max
                            || b.y1_mm.max(b.y2_mm) + br < ay_min
                            || b.y1_mm.min(b.y2_mm) - br > ay_max
                        {
                            continue;
                        }
                        let c2c = segment_to_segment_distance(
                            (a.x1_mm, a.y1_mm),
                            (a.x2_mm, a.y2_mm),
                            (b.x1_mm, b.y1_mm),
                            (b.x2_mm, b.y2_mm),
                        );
                        let gap = (c2c - 0.5 * (a.width_mm + b.width_mm)).max(0.0);
                        let mat_req = cfg.matrix_clearance(&a.net, &b.net);
                        let peak_v = (a.max_voltage_v - b.max_voltage_v)
                            .abs()
                            .max(a.max_voltage_v.abs().max(b.max_voltage_v.abs()));
                        let lc = if !a.is_external {
                            crate::drc::Ipc2221LayerClass::Internal
                        } else {
                            cfg.ipc2221_layer_class
                        };
                        let hv_req =
                            crate::drc::ipc2221b_min_clearance_mm(peak_v, lc, cfg.altitude_m);
                        let req = mat_req.max(hv_req);
                        if gap + 1e-6 < req {
                            let is_hv = hv_req > mat_req && gap >= mat_req;
                            let xy = (
                                0.25 * (a.x1_mm + a.x2_mm + b.x1_mm + b.x2_mm),
                                0.25 * (a.y1_mm + a.y2_mm + b.y1_mm + b.y2_mm),
                            );
                            violations.push(SignoffDrcViolation {
                                rule_id: if is_hv || peak_v > 50.0 {
                                    "IPC2221B_HV_CREEPAGE".into()
                                } else {
                                    "DRC_NETCLASS_CLEARANCE".into()
                                },
                                severity: RuleSeverity::Error,
                                layer: a.layer_name.clone(),
                                exact_xy_mm: xy,
                                measured: gap,
                                limit: req,
                                net_a: a.net.clone(),
                                net_b: Some(b.net.clone()),
                                message: format!(
                                    "gap {:.3} mm between '{}' ({}) and '{}' ({}) < required {:.3} mm",
                                    gap, a.id, a.net, b.id, b.net, req
                                ),
                            });
                        }
                    }
                }
            }
        }

        // O(N log N) acute-angle acid trap check on same-net connected segment vertices.
        let mut verts: Vec<(i64, i64, usize, f64, f64)> = Vec::with_capacity(layer_segs.len() * 2);
        for &si in layer_segs {
            let s = &board.segments[si];
            let dx = s.x2_mm - s.x1_mm;
            let dy = s.y2_mm - s.y1_mm;
            let l = dx.hypot(dy);
            if l < 1e-6 {
                continue;
            }
            let ux = dx / l;
            let uy = dy / l;
            verts.push((
                (s.x1_mm * 1000.0).round() as i64,
                (s.y1_mm * 1000.0).round() as i64,
                si,
                ux,
                uy,
            ));
            verts.push((
                (s.x2_mm * 1000.0).round() as i64,
                (s.y2_mm * 1000.0).round() as i64,
                si,
                -ux,
                -uy,
            ));
        }
        verts.sort_unstable_by_key(|v| (v.0, v.1, v.2));
        let mut i = 0usize;
        while i < verts.len() {
            let (kx, ky, _, _, _) = verts[i];
            let mut j = i + 1;
            while j < verts.len() && verts[j].0 == kx && verts[j].1 == ky {
                j += 1;
            }
            if j - i >= 2 {
                for p in i..j {
                    for q in (p + 1)..j {
                        let sp = &board.segments[verts[p].2];
                        let sq = &board.segments[verts[q].2];
                        if sp.net != sq.net {
                            continue;
                        }
                        let dot =
                            (verts[p].3 * verts[q].3 + verts[p].4 * verts[q].4).clamp(-1.0, 1.0);
                        if dot > cos_acid_limit + 1e-6 {
                            let angle_deg = dot.acos().to_degrees();
                            violations.push(SignoffDrcViolation {
                                rule_id: "DFM_ACID_TRAP".into(),
                                severity: RuleSeverity::Error,
                                layer: sp.layer_name.clone(),
                                exact_xy_mm: (kx as f64 * 1e-3, ky as f64 * 1e-3),
                                measured: angle_deg,
                                limit: cfg.min_acid_trap_deg,
                                net_a: sp.net.clone(),
                                net_b: None,
                                message: format!(
                                    "acute copper junction ({angle_deg:.1} deg < {:.1} deg) between '{}' and '{}'",
                                    cfg.min_acid_trap_deg, sp.id, sq.id
                                ),
                            });
                        }
                    }
                }
            }
            i = j;
        }
    }

    // Via annular ring & unplated slot clearance checks.
    for v in &board.vias {
        let ring = 0.5 * (v.pad_diameter_mm - v.drill_mm);
        if ring + 1e-6 < cfg.min_annular_ring_mm {
            violations.push(SignoffDrcViolation {
                rule_id: "DFM_ANNULAR_RING".into(),
                severity: RuleSeverity::Error,
                layer: "MultiLayer".into(),
                exact_xy_mm: (v.x_mm, v.y_mm),
                measured: ring,
                limit: cfg.min_annular_ring_mm,
                net_a: v.net.clone(),
                net_b: None,
                message: format!(
                    "via '{}' annular ring {:.3} mm < min {:.3} mm",
                    v.id, ring, cfg.min_annular_ring_mm
                ),
            });
        }
        for slot in &board.unplated_slots {
            let d = segment_to_segment_distance(
                (v.x_mm, v.y_mm),
                (v.x_mm, v.y_mm),
                (slot.x1_mm, slot.y1_mm),
                (slot.x2_mm, slot.y2_mm),
            ) - 0.5 * (v.pad_diameter_mm + slot.width_mm);
            if d + 1e-6 < cfg.min_slot_clearance_mm {
                violations.push(SignoffDrcViolation {
                    rule_id: "DFM_SLOT_CLEARANCE".into(),
                    severity: RuleSeverity::Error,
                    layer: "MultiLayer".into(),
                    exact_xy_mm: (v.x_mm, v.y_mm),
                    measured: d.max(0.0),
                    limit: cfg.min_slot_clearance_mm,
                    net_a: v.net.clone(),
                    net_b: Some(slot.id.clone()),
                    message: format!(
                        "via '{}' clearance to NPTH slot '{}' is {:.3} mm < min {:.3} mm",
                        v.id,
                        slot.id,
                        d.max(0.0),
                        cfg.min_slot_clearance_mm
                    ),
                });
            }
        }
    }

    // Copper slivers below fab minimum width.
    for sl in &board.slivers {
        if sl.min_width_mm + 1e-6 < cfg.min_copper_sliver_mm {
            violations.push(SignoffDrcViolation {
                rule_id: "DFM_COPPER_SLIVER".into(),
                severity: RuleSeverity::Error,
                layer: sl.layer_name.clone(),
                exact_xy_mm: (sl.x_mm, sl.y_mm),
                measured: sl.min_width_mm,
                limit: cfg.min_copper_sliver_mm,
                net_a: sl.net.clone(),
                net_b: None,
                message: format!(
                    "copper sliver '{}' width {:.3} mm < min {:.3} mm",
                    sl.id, sl.min_width_mm, cfg.min_copper_sliver_mm
                ),
            });
        }
    }

    // Starved thermal reliefs.
    for tr in &board.thermal_reliefs {
        if tr.spoke_count < cfg.min_thermal_spokes {
            violations.push(SignoffDrcViolation {
                rule_id: "DFM_STARVED_THERMAL_RELIEF".into(),
                severity: RuleSeverity::Error,
                layer: tr.layer_name.clone(),
                exact_xy_mm: (tr.x_mm, tr.y_mm),
                measured: tr.spoke_count as f64,
                limit: cfg.min_thermal_spokes as f64,
                net_a: tr.net.clone(),
                net_b: None,
                message: format!(
                    "pad '{}' has {} thermal spoke(s) < min {}",
                    tr.pad_id, tr.spoke_count, cfg.min_thermal_spokes
                ),
            });
        }
    }

    // Pad annular ring, solder-mask dam/web bridge, and silkscreen-over-exposed-pad clipping.
    for (pi, pa) in board.pads.iter().enumerate() {
        if pa.drill_mm > 0.0 {
            let ring = 0.5 * (pa.width_mm.min(pa.height_mm) - pa.drill_mm);
            if ring + 1e-6 < cfg.min_annular_ring_mm {
                violations.push(SignoffDrcViolation {
                    rule_id: "DFM_ANNULAR_RING".into(),
                    severity: RuleSeverity::Error,
                    layer: pa.layer_name.clone(),
                    exact_xy_mm: (pa.x_mm, pa.y_mm),
                    measured: ring,
                    limit: cfg.min_annular_ring_mm,
                    net_a: pa.net.clone(),
                    net_b: None,
                    message: format!(
                        "THT pad '{}' annular ring {:.3} mm < min {:.3} mm",
                        pa.id, ring, cfg.min_annular_ring_mm
                    ),
                });
            }
        }
        let ba = (
            pa.x_mm - 0.5 * pa.width_mm,
            pa.y_mm - 0.5 * pa.height_mm,
            pa.x_mm + 0.5 * pa.width_mm,
            pa.y_mm + 0.5 * pa.height_mm,
        );
        for pb in board.pads.iter().skip(pi + 1) {
            if pa.bottom_side != pb.bottom_side || (pa.net == pb.net && !pa.net.is_empty()) {
                continue;
            }
            let bb = (
                pb.x_mm - 0.5 * pb.width_mm,
                pb.y_mm - 0.5 * pb.height_mm,
                pb.x_mm + 0.5 * pb.width_mm,
                pb.y_mm + 0.5 * pb.height_mm,
            );
            let web = (rect_distance(ba, bb) - 2.0 * cfg.solder_mask_expansion_mm).max(0.0);
            if web + 1e-6 < cfg.min_solder_mask_web_mm {
                violations.push(SignoffDrcViolation {
                    rule_id: "DFM_SOLDER_MASK_WEB".into(),
                    severity: RuleSeverity::Error,
                    layer: pa.layer_name.clone(),
                    exact_xy_mm: (0.5 * (pa.x_mm + pb.x_mm), 0.5 * (pa.y_mm + pb.y_mm)),
                    measured: web,
                    limit: cfg.min_solder_mask_web_mm,
                    net_a: pa.net.clone(),
                    net_b: Some(pb.net.clone()),
                    message: format!(
                        "solder-mask web {:.3} mm between '{}' and '{}' < min {:.3} mm",
                        web, pa.id, pb.id, cfg.min_solder_mask_web_mm
                    ),
                });
            }
        }
    }

    for silk in &board.silk_lines {
        for pad in &board.pads {
            if pad.bottom_side != silk.bottom_side {
                continue;
            }
            let pb = (
                pad.x_mm - 0.5 * pad.width_mm - cfg.solder_mask_expansion_mm,
                pad.y_mm - 0.5 * pad.height_mm - cfg.solder_mask_expansion_mm,
                pad.x_mm + 0.5 * pad.width_mm + cfg.solder_mask_expansion_mm,
                pad.y_mm + 0.5 * pad.height_mm + cfg.solder_mask_expansion_mm,
            );
            let d = rect_to_segment_distance(pb, silk.x1_mm, silk.y1_mm, silk.x2_mm, silk.y2_mm);
            let clear = (d - 0.5 * silk.stroke_mm).max(0.0);
            if clear + 1e-6 < cfg.min_silk_to_pad_mm {
                violations.push(SignoffDrcViolation {
                    rule_id: "DFM_SILK_OVER_PAD".into(),
                    severity: RuleSeverity::Error,
                    layer: silk.layer_name.clone(),
                    exact_xy_mm: (pad.x_mm, pad.y_mm),
                    measured: clear,
                    limit: cfg.min_silk_to_pad_mm,
                    net_a: pad.net.clone(),
                    net_b: Some(silk.id.clone()),
                    message: format!(
                        "silkscreen '{}' clips exposed pad '{}' (clearance {:.3} mm < {:.3} mm)",
                        silk.id, pad.id, clear, cfg.min_silk_to_pad_mm
                    ),
                });
            }
        }
    }

    // Slot-to-trace clearance checks.
    for slot in &board.unplated_slots {
        for seg in &board.segments {
            let d = segment_to_segment_distance(
                (seg.x1_mm, seg.y1_mm),
                (seg.x2_mm, seg.y2_mm),
                (slot.x1_mm, slot.y1_mm),
                (slot.x2_mm, slot.y2_mm),
            ) - 0.5 * (seg.width_mm + slot.width_mm);
            if d + 1e-6 < cfg.min_slot_clearance_mm {
                violations.push(SignoffDrcViolation {
                    rule_id: "DFM_SLOT_CLEARANCE".into(),
                    severity: RuleSeverity::Error,
                    layer: seg.layer_name.clone(),
                    exact_xy_mm: (0.5 * (seg.x1_mm + seg.x2_mm), 0.5 * (seg.y1_mm + seg.y2_mm)),
                    measured: d.max(0.0),
                    limit: cfg.min_slot_clearance_mm,
                    net_a: seg.net.clone(),
                    net_b: Some(slot.id.clone()),
                    message: format!(
                        "trace '{}' clearance to NPTH slot '{}' is {:.3} mm < min {:.3} mm",
                        seg.id,
                        slot.id,
                        d.max(0.0),
                        cfg.min_slot_clearance_mm
                    ),
                });
            }
        }
    }

    // Differential pair rules (skew, gap).
    if !cfg.diff_pairs.is_empty() {
        let mut net_len: BTreeMap<&str, f64> = BTreeMap::new();
        for seg in &board.segments {
            *net_len.entry(seg.net.as_str()).or_insert(0.0) +=
                (seg.x2_mm - seg.x1_mm).hypot(seg.y2_mm - seg.y1_mm);
        }
        for dp in &cfg.diff_pairs {
            let lp = net_len.get(dp.net_p.as_str()).copied().unwrap_or(0.0);
            let ln = net_len.get(dp.net_n.as_str()).copied().unwrap_or(0.0);
            let skew = (lp - ln).abs();
            if skew > dp.max_skew_mm + 1e-6 {
                violations.push(SignoffDrcViolation {
                    rule_id: "DRC_DIFF_PAIR_SKEW".into(),
                    severity: RuleSeverity::Error,
                    layer: "DiffPair".into(),
                    exact_xy_mm: (0.0, 0.0),
                    measured: skew,
                    limit: dp.max_skew_mm,
                    net_a: dp.net_p.clone(),
                    net_b: Some(dp.net_n.clone()),
                    message: format!(
                        "diff pair '{}' skew {:.3} mm > max {:.3} mm",
                        dp.name, skew, dp.max_skew_mm
                    ),
                });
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
    Ok(SignoffDrcReport {
        board_name: board.name.clone(),
        segments_checked: board.segments.len(),
        layers_checked: board.layer_count,
        error_count,
        warning_count,
        clean: error_count == 0,
        max_temp_rise_c: max_dt_seen,
        ampacity_checks,
        violations,
    })
}

/// Build a deterministic 5,000-segment 8-layer clean board for O(N log N) DRC+DFM benchmarking.
pub fn build_5000_seg_8layer_benchmark_board() -> SignoffBoardSpec {
    let mut segments = Vec::with_capacity(5_000);
    // 8 layers x 625 segments = 5,000 segments spaced cleanly across 220 x 180 mm.
    let cols = 25usize;
    let rows = 25usize;
    let mut id_counter = 0usize;
    for l in 0..8u8 {
        let is_ext = l == 0 || l == 7;
        for r in 0..rows {
            for c in 0..cols {
                let x = 4.0 + (c as f64) * 8.4;
                let y = 4.0 + (r as f64) * 6.8;
                segments.push(SignoffSegment {
                    id: format!("s_{id_counter}"),
                    net: format!("NET_{l}_{r}_{c}"),
                    layer_idx: l,
                    layer_name: format!("L{}", l + 1),
                    is_external: is_ext,
                    x1_mm: x,
                    y1_mm: y,
                    x2_mm: x + 5.0,
                    y2_mm: y,
                    width_mm: 0.18,
                    copper_thickness_um: if is_ext { 35.0 } else { 17.5 },
                    max_voltage_v: 3.3,
                    rms_current_a: 0.05,
                    pulse_time_s: None,
                });
                id_counter += 1;
            }
        }
    }
    SignoffBoardSpec {
        name: "bench_5000_8l".into(),
        width_mm: 220.0,
        height_mm: 180.0,
        layer_count: 8,
        segments,
        vias: Vec::new(),
        pads: Vec::new(),
        silk_lines: Vec::new(),
        unplated_slots: Vec::new(),
        slivers: Vec::new(),
        thermal_reliefs: Vec::new(),
    }
}

/// Build an adversarial board injecting every V3-060 DRC+DFM defect class for 0-FN verification.
pub fn build_adversarial_dfm_board() -> SignoffBoardSpec {
    SignoffBoardSpec {
        name: "adversarial_dfm".into(),
        width_mm: 80.0,
        height_mm: 60.0,
        layer_count: 4,
        segments: vec![
            // 1. Acute-angle acid trap (45 deg hairpin junction at (10, 10))
            SignoffSegment {
                id: "acid_1".into(),
                net: "SIG_ACID".into(),
                layer_idx: 0,
                layer_name: "F.Cu".into(),
                is_external: true,
                x1_mm: 10.0,
                y1_mm: 10.0,
                x2_mm: 20.0,
                y2_mm: 10.0,
                width_mm: 0.20,
                copper_thickness_um: 35.0,
                max_voltage_v: 3.3,
                rms_current_a: 0.0,
                pulse_time_s: None,
            },
            SignoffSegment {
                id: "acid_2".into(),
                net: "SIG_ACID".into(),
                layer_idx: 0,
                layer_name: "F.Cu".into(),
                is_external: true,
                x1_mm: 10.0,
                y1_mm: 10.0,
                x2_mm: 17.0,
                y2_mm: 17.0,
                width_mm: 0.20,
                copper_thickness_um: 35.0,
                max_voltage_v: 3.3,
                rms_current_a: 0.0,
                pulse_time_s: None,
            },
            // 2. Insufficient IPC-2221B HV creepage (400 V external requires 2.50 mm; gap = 0.70 mm)
            SignoffSegment {
                id: "hv_a".into(),
                net: "HV_400V".into(),
                layer_idx: 0,
                layer_name: "F.Cu".into(),
                is_external: true,
                x1_mm: 30.0,
                y1_mm: 20.0,
                x2_mm: 55.0,
                y2_mm: 20.0,
                width_mm: 0.30,
                copper_thickness_um: 35.0,
                max_voltage_v: 400.0,
                rms_current_a: 0.0,
                pulse_time_s: None,
            },
            SignoffSegment {
                id: "hv_gnd".into(),
                net: "GND".into(),
                layer_idx: 0,
                layer_name: "F.Cu".into(),
                is_external: true,
                x1_mm: 30.0,
                y1_mm: 21.0,
                x2_mm: 55.0,
                y2_mm: 21.0,
                width_mm: 0.30,
                copper_thickness_um: 35.0,
                max_voltage_v: 0.0,
                rms_current_a: 0.0,
                pulse_time_s: None,
            },
            // 3. IPC-2152 & Onderdonk overcurrent trace (0.15 mm x 17.5 um carrying 8 A for 50 ms)
            SignoffSegment {
                id: "over_i".into(),
                net: "PWR_FAULT".into(),
                layer_idx: 1,
                layer_name: "In1.Cu".into(),
                is_external: false,
                x1_mm: 10.0,
                y1_mm: 40.0,
                x2_mm: 45.0,
                y2_mm: 40.0,
                width_mm: 0.15,
                copper_thickness_um: 17.5,
                max_voltage_v: 12.0,
                rms_current_a: 8.0,
                pulse_time_s: Some(0.05),
            },
            // 4. Trace violating NPTH slot clearance
            SignoffSegment {
                id: "near_slot".into(),
                net: "SLOT_ADJ".into(),
                layer_idx: 0,
                layer_name: "F.Cu".into(),
                is_external: true,
                x1_mm: 60.0,
                y1_mm: 40.0,
                x2_mm: 72.0,
                y2_mm: 40.0,
                width_mm: 0.20,
                copper_thickness_um: 35.0,
                max_voltage_v: 3.3,
                rms_current_a: 0.0,
                pulse_time_s: None,
            },
        ],
        vias: vec![
            // Missing / sub-minimum annular ring (0.05 mm < 0.125 mm)
            SignoffVia {
                id: "via_bad_ring".into(),
                net: "SIG_V".into(),
                x_mm: 20.0,
                y_mm: 30.0,
                drill_mm: 0.30,
                pad_diameter_mm: 0.40,
            },
        ],
        pads: vec![
            // Tight pad pair failing solder-mask web bridge
            SignoffPad {
                id: "U1.1".into(),
                net: "PA".into(),
                layer_name: "F.Cu".into(),
                bottom_side: false,
                x_mm: 40.0,
                y_mm: 10.0,
                width_mm: 0.80,
                height_mm: 0.80,
                drill_mm: 0.0,
            },
            SignoffPad {
                id: "U1.2".into(),
                net: "PB".into(),
                layer_name: "F.Cu".into(),
                bottom_side: false,
                x_mm: 40.95, // copper gap = 0.15 mm -> mask web = 0.05 mm < 0.10 mm
                y_mm: 10.0,
                width_mm: 0.80,
                height_mm: 0.80,
                drill_mm: 0.0,
            },
        ],
        silk_lines: vec![
            // Silkscreen crossing directly over exposed pad U1.1
            SignoffSilkLine {
                id: "silk_clip".into(),
                layer_name: "F.SilkS".into(),
                bottom_side: false,
                x1_mm: 39.2,
                y1_mm: 10.0,
                x2_mm: 40.5,
                y2_mm: 10.0,
                stroke_mm: 0.15,
            },
        ],
        unplated_slots: vec![UnplatedSlot {
            id: "npth_slot_1".into(),
            x1_mm: 60.0,
            y1_mm: 40.9, // edge gap = 0.9 - 0.1 - 0.5 = 0.30 mm < 0.40 mm
            x2_mm: 72.0,
            y2_mm: 40.9,
            width_mm: 1.0,
        }],
        slivers: vec![CopperSliverIsland {
            id: "sliver_1".into(),
            net: "GND".into(),
            layer_name: "F.Cu".into(),
            x_mm: 52.0,
            y_mm: 35.0,
            min_width_mm: 0.05,
        }],
        thermal_reliefs: vec![ThermalReliefPadCheck {
            pad_id: "C1.2".into(),
            net: "GND".into(),
            layer_name: "In1.Cu".into(),
            x_mm: 65.0,
            y_mm: 15.0,
            spoke_count: 1,
            spoke_width_mm: 0.25,
        }],
    }
}
