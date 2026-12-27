#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]
//! Track 5A — Industrial SPICE Analysis Engine:
//! - `.PARAM` / `{expr}` preprocessor with SI suffixes and safe arithmetic
//! - `.NOISE` Adjoint-Network Small-Signal Thermal (Johnson-Nyquist) & Shot Noise PSD + RMS
//! - `.FOUR` / Coherent DFT Harmonic Distortion (H1..H9, THD %, THD dB, SINAD, ENOB)
//! - `.STEP PARAM` Multi-Corner Parametric Sweeps + Automated `.MEAS` Metrics

use crate::analysis::{
    run_spice_ac_bode, run_spice_dc_sweep, run_spice_op, run_spice_tran, AcBodeReport,
    DcSweepReport, TranReport,
};
use crate::devices::{bjt_terminal_currents, diode_current};
use crate::mosfet::mosfet_current;
use crate::netlist::ElementKind;
use crate::solve;
use crate::spice_io::{expand_subcircuits, parse_spice, parse_spice_value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;

/// Exact CODATA 2018 Boltzmann constant (J/K).
const K_B: f64 = 1.380_649e-23;
/// Exact CODATA 2018 elementary charge (C).
const Q_E: f64 = 1.602_176_634e-19;
/// Long-channel MOSFET thermal channel noise factor (gamma = 2/3).
const MOSFET_GAMMA: f64 = 2.0 / 3.0;

// ---------------------------------------------------------------------------
// Complex arithmetic & linear solver (self-contained for adjoint .NOISE MNA)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct C64 {
    re: f64,
    im: f64,
}

impl C64 {
    const ZERO: Self = Self { re: 0.0, im: 0.0 };

    fn from_re(re: f64) -> Self {
        Self { re, im: 0.0 }
    }
    fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
    fn div(self, o: Self) -> Self {
        let d = o.re * o.re + o.im * o.im;
        if d <= 1e-300 {
            Self::ZERO
        } else {
            Self::new(
                (self.re * o.re + self.im * o.im) / d,
                (self.im * o.re - self.re * o.im) / d,
            )
        }
    }
    fn norm_sq(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
}

fn solve_complex_linear(mut a: Vec<Vec<C64>>, mut b: Vec<C64>) -> Result<Vec<C64>, String> {
    let n = b.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    for col in 0..n {
        let mut pivot = col;
        let mut max_norm = a[col][col].norm_sq();
        for row in (col + 1)..n {
            let n2 = a[row][col].norm_sq();
            if n2 > max_norm {
                max_norm = n2;
                pivot = row;
            }
        }
        if max_norm <= 1e-30 {
            return Err("singular complex MNA matrix during noise analysis".into());
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let diag = a[col][col];
        for row in (col + 1)..n {
            let factor = a[row][col].div(diag);
            if factor.norm_sq() == 0.0 {
                continue;
            }
            for k in col..n {
                let v = a[col][k].mul(factor);
                a[row][k] = a[row][k].sub(v);
            }
            let bv = b[col].mul(factor);
            b[row] = b[row].sub(bv);
        }
    }
    let mut x = vec![C64::ZERO; n];
    for row in (0..n).rev() {
        let mut sum = b[row];
        for k in (row + 1)..n {
            sum = sum.sub(a[row][k].mul(x[k]));
        }
        x[row] = sum.div(a[row][row]);
    }
    Ok(x)
}

// ---------------------------------------------------------------------------
// .PARAM & {expr} Preprocessor
// ---------------------------------------------------------------------------

struct ExprParser<'a> {
    src: &'a [u8],
    pos: usize,
    params: &'a HashMap<String, f64>,
}

impl<'a> ExprParser<'a> {
    fn new(s: &'a str, params: &'a HashMap<String, f64>) -> Self {
        Self {
            src: s.as_bytes(),
            pos: 0,
            params,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.src.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Result<f64, String> {
        let mut acc = self.parse_term()?;
        while let Some(ch) = self.peek() {
            if ch == b'+' {
                self.pos += 1;
                acc += self.parse_term()?;
            } else if ch == b'-' {
                self.pos += 1;
                acc -= self.parse_term()?;
            } else {
                break;
            }
        }
        Ok(acc)
    }

    fn parse_term(&mut self) -> Result<f64, String> {
        let mut acc = self.parse_unary()?;
        while let Some(ch) = self.peek() {
            if ch == b'*' {
                self.pos += 1;
                acc *= self.parse_unary()?;
            } else if ch == b'/' {
                self.pos += 1;
                let rhs = self.parse_unary()?;
                if rhs.abs() <= 1e-300 {
                    return Err("division by zero in .PARAM expression".into());
                }
                acc /= rhs;
            } else {
                break;
            }
        }
        Ok(acc)
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Ok(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        self.skip_ws();
        if self.pos >= self.src.len() {
            return Err("unexpected end of .PARAM expression".into());
        }
        if self.src[self.pos] == b'(' {
            self.pos += 1;
            let val = self.parse_expr()?;
            if self.peek() != Some(b')') {
                return Err("unclosed '(' in .PARAM expression".into());
            }
            self.pos += 1;
            return Ok(val);
        }
        let start = self.pos;
        if self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'.' {
            while self.pos < self.src.len() {
                let c = self.src[self.pos];
                let is_exp_sign = (c == b'+' || c == b'-')
                    && self.pos > start
                    && (self.src[self.pos - 1] == b'e' || self.src[self.pos - 1] == b'E');
                if c.is_ascii_alphanumeric() || c == b'.' || is_exp_sign {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            let tok = std::str::from_utf8(&self.src[start..self.pos])
                .map_err(|_| "invalid UTF-8 in .PARAM number".to_string())?;
            return parse_spice_value(tok);
        }
        if self.src[self.pos].is_ascii_alphabetic() || self.src[self.pos] == b'_' {
            while self.pos < self.src.len()
                && (self.src[self.pos].is_ascii_alphanumeric() || self.src[self.pos] == b'_')
            {
                self.pos += 1;
            }
            let ident = std::str::from_utf8(&self.src[start..self.pos])
                .map_err(|_| "invalid UTF-8 in .PARAM identifier".to_string())?;
            let key = ident.to_ascii_lowercase();
            if key == "pi" {
                return Ok(PI);
            }
            return self
                .params
                .get(&key)
                .copied()
                .ok_or_else(|| format!("undefined parameter '{ident}' in .PARAM expression"));
        }
        Err(format!(
            "unexpected character '{}' in .PARAM expression",
            self.src[self.pos] as char
        ))
    }
}

fn eval_param_expr(expr: &str, params: &HashMap<String, f64>) -> Result<f64, String> {
    let clean = expr
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim();
    if let Ok(v) = parse_spice_value(clean) {
        return Ok(v);
    }
    let mut p = ExprParser::new(clean, params);
    let val = p.parse_expr()?;
    p.skip_ws();
    if p.pos != p.src.len() {
        return Err(format!("trailing syntax in expression '{expr}'"));
    }
    if !val.is_finite() {
        return Err(format!("non-finite result evaluating '{expr}'"));
    }
    Ok(val)
}

fn parse_param_assignments(rest: &str) -> Vec<(String, String)> {
    // Normalize `name = value` into `name=value` outside `{...}` braces.
    let mut norm = String::with_capacity(rest.len());
    let chars: Vec<char> = rest.chars().collect();
    let mut depth = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '{' {
            depth += 1;
            norm.push(c);
        } else if c == '}' {
            depth = depth.saturating_sub(1);
            norm.push(c);
        } else if depth == 0 && c == '=' {
            while norm.ends_with(' ') || norm.ends_with('\t') {
                norm.pop();
            }
            norm.push('=');
            while i + 1 < chars.len() && (chars[i + 1] == ' ' || chars[i + 1] == '\t') {
                i += 1;
            }
        } else {
            norm.push(c);
        }
        i += 1;
    }

    let mut pairs = Vec::new();
    let mut cur = String::new();
    depth = 0;
    for c in norm.chars() {
        if c == '{' {
            depth += 1;
            cur.push(c);
        } else if c == '}' {
            depth = depth.saturating_sub(1);
            cur.push(c);
        } else if depth == 0 && (c.is_whitespace() || c == ',') {
            if !cur.is_empty() {
                if let Some((k, v)) = cur.split_once('=') {
                    if !k.trim().is_empty() && !v.trim().is_empty() {
                        pairs.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                    }
                }
                cur.clear();
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        if let Some((k, v)) = cur.split_once('=') {
            if !k.trim().is_empty() && !v.trim().is_empty() {
                pairs.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
    }
    pairs
}

fn format_spice_scalar(v: f64) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    let abs = v.abs();
    if (1e-4..1e7).contains(&abs) {
        let s = format!("{v:.9}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        format!("{v:.9e}")
    }
}

fn substitute_braces(line: &str, params: &HashMap<String, f64>) -> Result<String, String> {
    if !line.contains('{') {
        return Ok(line.to_string());
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after
            .find('}')
            .ok_or_else(|| format!("unclosed '{{' brace in line: {line}"))?;
        let expr = &after[..close];
        let val = eval_param_expr(expr, params)?;
        out.push_str(&format_spice_scalar(val));
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Resolve `.PARAM` declarations and `{expr}` substitutions across a SPICE deck,
/// applying optional parameter overrides (e.g. from `.STEP PARAM`) and stripping
/// Track 5A meta-directives (`.param`, `.step`, `.noise`, `.four`, `.meas`) so
/// the resulting deck is directly consumable by `parse_spice` and all core solvers.
pub fn resolve_spice_params(
    spice_source: &str,
    overrides: Option<&[(&str, f64)]>,
) -> Result<String, String> {
    let mut raw_defs: Vec<(String, String)> = Vec::new();
    let mut kept_lines: Vec<String> = Vec::new();

    for raw in spice_source.lines() {
        let trimmed = raw.split(';').next().unwrap_or("").trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with(".param ") || lower.starts_with(".param\t") {
            let rest = trimmed[6..].trim();
            raw_defs.extend(parse_param_assignments(rest));
            continue;
        }
        if lower.starts_with(".step ")
            || lower.starts_with(".noise ")
            || lower.starts_with(".four ")
            || lower.starts_with(".meas ")
            || lower.starts_with(".temp ")
        {
            continue;
        }
        kept_lines.push(raw.to_string());
    }

    let mut params: HashMap<String, f64> = HashMap::new();
    let mut override_keys: HashMap<String, f64> = HashMap::new();
    if let Some(ov) = overrides {
        for (k, v) in ov {
            if !v.is_finite() {
                return Err(format!("non-finite override for parameter '{k}'"));
            }
            let lk = k.trim().to_ascii_lowercase();
            params.insert(lk.clone(), *v);
            override_keys.insert(lk, *v);
        }
    }

    // Resolve dependent .PARAM definitions across up to 4 passes.
    for _pass in 0..4 {
        let mut unresolved = 0usize;
        for (k, expr) in &raw_defs {
            if override_keys.contains_key(k) {
                continue;
            }
            match eval_param_expr(expr, &params) {
                Ok(v) => {
                    params.insert(k.clone(), v);
                }
                Err(_) => {
                    unresolved += 1;
                }
            }
        }
        if unresolved == 0 {
            break;
        }
    }
    for (k, expr) in &raw_defs {
        if !override_keys.contains_key(k) && !params.contains_key(k) {
            let v = eval_param_expr(expr, &params)?;
            params.insert(k.clone(), v);
        }
    }

    if params.is_empty() && !kept_lines.iter().any(|l| l.contains('{')) {
        return Ok(kept_lines.join("\n"));
    }

    let mut resolved = Vec::with_capacity(kept_lines.len());
    for line in kept_lines {
        let t = line.trim();
        if t.is_empty() || t.starts_with('*') {
            resolved.push(line);
        } else {
            resolved.push(substitute_braces(&line, &params)?);
        }
    }
    Ok(resolved.join("\n"))
}

/// Extract `.STEP PARAM <name> LIST v1 v2 ...` or `.STEP PARAM <name> <start> <stop> <incr>`.
pub fn extract_step_directive(spice_source: &str) -> Result<Option<(String, Vec<f64>)>, String> {
    for raw in spice_source.lines() {
        let trimmed = raw.split(';').next().unwrap_or("").trim();
        let toks: Vec<&str> = trimmed.split_whitespace().collect();
        if toks.len() >= 5
            && toks[0].eq_ignore_ascii_case(".step")
            && toks[1].eq_ignore_ascii_case("param")
        {
            let name = toks[2].to_string();
            if toks[3].eq_ignore_ascii_case("list") {
                let mut vals = Vec::new();
                for tok in &toks[4..] {
                    vals.push(parse_spice_value(tok)?);
                }
                if vals.is_empty() {
                    return Err(".STEP PARAM LIST requires at least 1 value".into());
                }
                return Ok(Some((name, vals)));
            } else if toks.len() >= 6 {
                let start = parse_spice_value(toks[3])?;
                let stop = parse_spice_value(toks[4])?;
                let incr = parse_spice_value(toks[5])?;
                if !(incr > 0.0 && stop >= start) {
                    return Err(".STEP PARAM range requires incr > 0 and stop >= start".into());
                }
                let mut vals = Vec::new();
                let mut cur = start;
                while cur <= stop + incr * 1e-6 && vals.len() < 25 {
                    vals.push(cur);
                    cur += incr;
                }
                return Ok(Some((name, vals)));
            }
        }
    }
    Ok(None)
}

fn extract_four_or_sin_freq(spice_source: &str) -> Option<f64> {
    for raw in spice_source.lines() {
        let t = raw.split(';').next().unwrap_or("").trim();
        let toks: Vec<&str> = t.split_whitespace().collect();
        if toks.len() >= 2 && toks[0].eq_ignore_ascii_case(".four") {
            if let Ok(f) = parse_spice_value(toks[1]) {
                if f > 0.0 {
                    return Some(f);
                }
            }
        }
    }
    // Fallback: inspect `SIN(vo va freq ...)` source frequency.
    for raw in spice_source.lines() {
        let up = raw.to_ascii_uppercase();
        if let Some(pos) = up.find("SIN(") {
            let inside = &raw[pos + 4..];
            if let Some(end) = inside.find(')') {
                let args: Vec<&str> = inside[..end]
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .filter(|s| !s.is_empty())
                    .collect();
                if args.len() >= 3 {
                    if let Ok(f) = parse_spice_value(args[2]) {
                        if f > 0.0 {
                            return Some(f);
                        }
                    }
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// .NOISE — Adjoint-Network Small-Signal Thermal & Shot Noise Analysis
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoisePoint {
    pub freq_hz: f64,
    pub out_noise_v_rt_hz: f64,
    pub in_noise_v_rt_hz: Option<f64>,
    pub gain_mag: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoiseContributor {
    pub label: String,
    pub mechanism: String,
    pub rms_v: f64,
    pub share_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoiseReport {
    pub output_node: String,
    pub temp_c: f64,
    pub f_start_hz: f64,
    pub f_stop_hz: f64,
    pub integrated_rms_v: f64,
    pub dc_spot_v_rt_hz: f64,
    pub peak_spot_v_rt_hz: f64,
    pub points: Vec<NoisePoint>,
    pub contributors: Vec<NoiseContributor>,
}

#[derive(Debug, Clone)]
enum NoiseAcCard {
    R(usize, usize, f64),
    C(usize, usize, f64),
    L(usize, usize, f64),
    V(usize, usize),
    E(usize, usize, usize, usize, f64, f64),
    LinearStamp(Vec<(usize, usize, f64)>),
}

#[derive(Debug, Clone)]
struct NoiseSource {
    label: String,
    mechanism: String,
    n1: usize,
    n2: usize,
    psd_a2_per_hz: f64,
}

fn prepare_dc_source_for_noise(expanded: &str) -> String {
    let mut out = Vec::new();
    for raw in expanded.lines() {
        let t = raw.split(';').next().unwrap_or("").trim();
        if t.is_empty() || t.starts_with('*') || t.starts_with('.') {
            out.push(raw.to_string());
            continue;
        }
        let toks: Vec<&str> = t.split_whitespace().collect();
        let kind = toks[0].as_bytes()[0].to_ascii_uppercase() as char;
        match kind {
            'C' if toks.len() >= 4 => {
                out.push(format!("R_dcopen_{} {} {} 10g", toks[0], toks[1], toks[2]));
            }
            'L' if toks.len() >= 4 => {
                out.push(format!("R_dcshort_{} {} {} 1m", toks[0], toks[1], toks[2]));
            }
            'V' if toks.len() >= 3 => {
                let mut dc_v = 0.0;
                for i in 3..toks.len() {
                    if toks[i].eq_ignore_ascii_case("DC") {
                        if let Some(v) = toks.get(i + 1).and_then(|s| parse_spice_value(s).ok()) {
                            dc_v = v;
                        }
                        break;
                    } else if i == 3 {
                        if let Ok(v) = parse_spice_value(toks[3]) {
                            dc_v = v;
                        }
                    }
                }
                out.push(format!("{} {} {} DC {}", toks[0], toks[1], toks[2], dc_v));
            }
            _ => out.push(raw.to_string()),
        }
    }
    out.join("\n")
}

/// Run DC-linearized adjoint-network small-signal `.NOISE` analysis across `[f_start_hz, f_stop_hz]`.
pub fn run_spice_noise(
    spice_source: &str,
    input_source: &str,
    output_node: &str,
    f_start_hz: f64,
    f_stop_hz: f64,
    points: usize,
    temp_c: f64,
) -> Result<NoiseReport, String> {
    if !(f_start_hz > 0.0
        && f_stop_hz > f_start_hz
        && f_start_hz.is_finite()
        && f_stop_hz.is_finite())
    {
        return Err("NOISE requires finite 0 < fStartHz < fStopHz".into());
    }
    if !temp_c.is_finite() || temp_c <= -273.0 || temp_c > 500.0 {
        return Err("NOISE tempC must be finite and within (-273, 500] C".into());
    }
    let temp_k = temp_c + 273.15;
    let n_pts = points.clamp(9, 201);

    let resolved = resolve_spice_params(spice_source, None)?;
    let expanded = expand_subcircuits(&resolved).map_err(|e| e.to_string())?;
    let dc_src = prepare_dc_source_for_noise(&expanded);
    let dc_nl = parse_spice(&dc_src).map_err(|e| e.to_string())?;
    let dc_sol = solve(&dc_nl).ok();

    let mut node_map: HashMap<String, usize> = HashMap::new();
    let mut node_names: Vec<String> = vec!["0".to_string()];
    node_map.insert("0".to_string(), 0);
    let mut intern = |name: &str| -> usize {
        let key = if name.eq_ignore_ascii_case("gnd") {
            "0".to_string()
        } else {
            name.to_ascii_lowercase()
        };
        if let Some(&id) = node_map.get(&key) {
            id
        } else {
            let id = node_names.len();
            node_names.push(key.clone());
            node_map.insert(key, id);
            id
        }
    };

    for name in &dc_nl.node_names {
        intern(name);
    }

    let mut cards: Vec<NoiseAcCard> = Vec::new();
    let mut noise_sources: Vec<NoiseSource> = Vec::new();
    let mut n_vsrc = 0usize;
    let mut ac_input_idx: Option<(usize, f64)> = None;

    for raw in expanded.lines() {
        let stripped = raw.split(';').next().unwrap_or("").trim();
        if stripped.is_empty() || stripped.starts_with('*') || stripped.starts_with('.') {
            continue;
        }
        let toks: Vec<&str> = stripped.split_whitespace().collect();
        if toks.len() < 4 {
            continue;
        }
        let kind = toks[0].as_bytes()[0].to_ascii_uppercase() as char;
        match kind {
            'R' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let r = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                let r_eff = r.max(1e-9);
                cards.push(NoiseAcCard::R(n1, n2, r_eff));
                noise_sources.push(NoiseSource {
                    label: toks[0].to_string(),
                    mechanism: "Johnson-Nyquist Thermal (4kT/R)".to_string(),
                    n1,
                    n2,
                    psd_a2_per_hz: 4.0 * K_B * temp_k / r_eff,
                });
            }
            'C' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let c = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                cards.push(NoiseAcCard::C(n1, n2, c.max(0.0)));
            }
            'L' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let l = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                cards.push(NoiseAcCard::L(n1, n2, l.max(1e-15)));
            }
            'V' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let mut ac_mag = 0.0;
                for i in 3..toks.len() {
                    if toks[i].eq_ignore_ascii_case("AC") {
                        ac_mag = toks
                            .get(i + 1)
                            .and_then(|s| parse_spice_value(s).ok())
                            .unwrap_or(1.0);
                        break;
                    }
                }
                if toks[0].eq_ignore_ascii_case(input_source)
                    || (ac_input_idx.is_none() && ac_mag > 0.0)
                {
                    ac_input_idx = Some((n_vsrc, if ac_mag > 0.0 { ac_mag } else { 1.0 }));
                }
                cards.push(NoiseAcCard::V(n1, n2));
                n_vsrc += 1;
            }
            'E' if toks.len() >= 6 => {
                let op = intern(toks[1]);
                let om = intern(toks[2]);
                let ip = intern(toks[3]);
                let im = intern(toks[4]);
                let gain = parse_spice_value(toks[5]).unwrap_or(1e5);
                cards.push(NoiseAcCard::E(op, om, ip, im, gain, 75.0));
            }
            _ => {}
        }
    }

    // Linearize nonlinear semiconductor devices & register shot / channel thermal noise sources.
    if let Some(sol) = &dc_sol {
        let eps = 1e-5;
        let v_at = |idx: usize| sol.node_voltages.get(idx).copied().unwrap_or(0.0);
        for el in &dc_nl.elements {
            match el.kind {
                ElementKind::Macromodel => {
                    if let Some(mm) = &el.macromodel {
                        let y_dc = mm.dc_admittance();
                        let mapped: Vec<usize> = mm
                            .port_nodes
                            .iter()
                            .map(|&ni| intern(&dc_nl.node_names[ni]))
                            .collect();
                        let mut g_stamp = Vec::new();
                        for (ri, &rn) in mapped.iter().enumerate() {
                            for (ci, &cn) in mapped.iter().enumerate() {
                                let g = y_dc[ri][ci];
                                if g.is_finite() && g.abs() > 1e-18 {
                                    g_stamp.push((rn, cn, g));
                                }
                            }
                        }
                        if !g_stamp.is_empty() {
                            cards.push(NoiseAcCard::LinearStamp(g_stamp));
                        }
                    }
                }
                ElementKind::VerilogA => {
                    if let Some(va) = &el.va_device {
                        let v_ports: Vec<f64> = va.port_nodes.iter().map(|&ni| v_at(ni)).collect();
                        if let Ok(st) = va.module.eval_stamp(
                            &v_ports,
                            &va.params,
                            va.temp_k,
                            crate::va_compiler::VaAnalysisKind::Noise,
                            &[],
                            0.0,
                        ) {
                            let mapped: Vec<usize> = va
                                .port_nodes
                                .iter()
                                .map(|&ni| intern(&dc_nl.node_names[ni]))
                                .collect();
                            let mut g_stamp = Vec::new();
                            for (ri, &rn) in mapped.iter().enumerate() {
                                for (ci, &cn) in mapped.iter().enumerate() {
                                    let g = st.g_jacobian[ri][ci];
                                    if g.is_finite() && g.abs() > 1e-18 {
                                        g_stamp.push((rn, cn, g));
                                    }
                                }
                            }
                            if !g_stamp.is_empty() {
                                cards.push(NoiseAcCard::LinearStamp(g_stamp));
                            }
                            for ns in &st.noise_sources {
                                if ns.white_psd_a2_per_hz > 0.0 {
                                    let n1 = mapped.get(ns.node_a).copied().unwrap_or(0);
                                    let n2 =
                                        ns.node_b.and_then(|b| mapped.get(b).copied()).unwrap_or(0);
                                    noise_sources.push(NoiseSource {
                                        label: format!("{}.{}", el.label, ns.name),
                                        mechanism: "Verilog-A white_noise".to_string(),
                                        n1,
                                        n2,
                                        psd_a2_per_hz: ns.white_psd_a2_per_hz,
                                    });
                                }
                            }
                        }
                    }
                }
                ElementKind::Diode => {
                    if let Some(p) = &el.diode {
                        let a = intern(&dc_nl.node_names[el.nodes[0]]);
                        let k = intern(&dc_nl.node_names[el.nodes[1]]);
                        let vak = v_at(el.nodes[0]) - v_at(el.nodes[1]);
                        let id = diode_current(p, vak).abs();
                        let gd = (diode_current(p, vak + eps) - diode_current(p, vak - eps))
                            / (2.0 * eps);
                        if gd.is_finite() && gd.abs() > 1e-15 {
                            cards.push(NoiseAcCard::LinearStamp(vec![
                                (a, a, gd),
                                (a, k, -gd),
                                (k, a, -gd),
                                (k, k, gd),
                            ]));
                        }
                        if id > 1e-15 {
                            noise_sources.push(NoiseSource {
                                label: el.label.clone(),
                                mechanism: "Diode Shot Noise (2q|Id|)".to_string(),
                                n1: a,
                                n2: k,
                                psd_a2_per_hz: 2.0 * Q_E * id,
                            });
                        }
                    }
                }
                ElementKind::Bjt => {
                    if let Some(p) = &el.bjt {
                        let b_n = intern(&dc_nl.node_names[el.nodes[0]]);
                        let c_n = intern(&dc_nl.node_names[el.nodes[1]]);
                        let e_n = intern(&dc_nl.node_names[el.nodes[2]]);
                        let vb = v_at(el.nodes[0]);
                        let vc = v_at(el.nodes[1]);
                        let ve = v_at(el.nodes[2]);
                        let (ib, ic, _ie) = bjt_terminal_currents(p, vb, vc, ve);
                        let (ib_pb, ic_pb, ie_pb) = bjt_terminal_currents(p, vb + eps, vc, ve);
                        let (ib_mb, ic_mb, ie_mb) = bjt_terminal_currents(p, vb - eps, vc, ve);
                        let (ib_pc, ic_pc, ie_pc) = bjt_terminal_currents(p, vb, vc + eps, ve);
                        let (ib_mc, ic_mc, ie_mc) = bjt_terminal_currents(p, vb, vc - eps, ve);
                        let (ib_pe, ic_pe, ie_pe) = bjt_terminal_currents(p, vb, vc, ve + eps);
                        let (ib_me, ic_me, ie_me) = bjt_terminal_currents(p, vb, vc, ve - eps);
                        let d = 2.0 * eps;
                        let rows = [b_n, c_n, e_n];
                        let cols = [b_n, c_n, e_n];
                        let jac = [
                            [
                                (ib_pb - ib_mb) / d,
                                (ib_pc - ib_mc) / d,
                                (ib_pe - ib_me) / d,
                            ],
                            [
                                (ic_pb - ic_mb) / d,
                                (ic_pc - ic_mc) / d,
                                (ic_pe - ic_me) / d,
                            ],
                            [
                                (ie_pb - ie_mb) / d,
                                (ie_pc - ie_mc) / d,
                                (ie_pe - ie_me) / d,
                            ],
                        ];
                        let mut stamps = Vec::new();
                        for r in 0..3 {
                            for c in 0..3 {
                                let g = jac[r][c];
                                if g.is_finite() && g.abs() > 1e-15 {
                                    stamps.push((rows[r], cols[c], g));
                                }
                            }
                        }
                        if !stamps.is_empty() {
                            cards.push(NoiseAcCard::LinearStamp(stamps));
                        }
                        if ic.abs() > 1e-15 {
                            noise_sources.push(NoiseSource {
                                label: format!("{}.Ic", el.label),
                                mechanism: "BJT Collector Shot (2q|Ic|)".to_string(),
                                n1: c_n,
                                n2: e_n,
                                psd_a2_per_hz: 2.0 * Q_E * ic.abs(),
                            });
                        }
                        if ib.abs() > 1e-15 {
                            noise_sources.push(NoiseSource {
                                label: format!("{}.Ib", el.label),
                                mechanism: "BJT Base Shot (2q|Ib|)".to_string(),
                                n1: b_n,
                                n2: e_n,
                                psd_a2_per_hz: 2.0 * Q_E * ib.abs(),
                            });
                        }
                    }
                }
                ElementKind::Mosfet => {
                    if let Some(p) = &el.mosfet {
                        let g_n = intern(&dc_nl.node_names[el.nodes[0]]);
                        let d_n = intern(&dc_nl.node_names[el.nodes[1]]);
                        let s_n = intern(&dc_nl.node_names[el.nodes[2]]);
                        let vg = v_at(el.nodes[0]);
                        let vd = v_at(el.nodes[1]);
                        let vs = v_at(el.nodes[2]);
                        let d = 2.0 * eps;
                        let gm = (mosfet_current(p, vg + eps, vd, vs)
                            - mosfet_current(p, vg - eps, vd, vs))
                            / d;
                        let gds = (mosfet_current(p, vg, vd + eps, vs)
                            - mosfet_current(p, vg, vd - eps, vs))
                            / d;
                        let gs = (mosfet_current(p, vg, vd, vs + eps)
                            - mosfet_current(p, vg, vd, vs - eps))
                            / d;
                        let mut stamps = Vec::new();
                        for (c_n, val) in [(g_n, gm), (d_n, gds), (s_n, gs)] {
                            if val.is_finite() && val.abs() > 1e-15 {
                                stamps.push((d_n, c_n, val));
                                stamps.push((s_n, c_n, -val));
                            }
                        }
                        if !stamps.is_empty() {
                            cards.push(NoiseAcCard::LinearStamp(stamps));
                        }
                        let g_chan = gm.abs().max(gds.abs());
                        if g_chan > 1e-15 {
                            noise_sources.push(NoiseSource {
                                label: el.label.clone(),
                                mechanism: "MOSFET Channel Thermal (4kT*gamma*gm)".to_string(),
                                n1: d_n,
                                n2: s_n,
                                psd_a2_per_hz: 4.0 * K_B * temp_k * MOSFET_GAMMA * g_chan,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let out_key = output_node.to_ascii_lowercase();
    let out_idx = *node_map
        .get(&out_key)
        .ok_or_else(|| format!("output node '{output_node}' not found in SPICE netlist"))?;
    if out_idx == 0 {
        return Err("output node cannot be ground (0)".into());
    }
    if noise_sources.is_empty() {
        return Err("no noisy devices (R, D, Q, M) found in SPICE netlist".into());
    }

    let n_non_gnd = node_names.len() - 1;
    let dim = n_non_gnd + n_vsrc;
    let log0 = f_start_hz.log10();
    let log1 = f_stop_hz.log10();

    let mut points_out = Vec::with_capacity(n_pts);
    let mut contrib_var = vec![0.0f64; noise_sources.len()];
    let mut prev_f = 0.0f64;
    let mut prev_sv_total = 0.0f64;
    let mut prev_sv_each = vec![0.0f64; noise_sources.len()];
    let mut total_var = 0.0f64;
    let mut peak_spot = 0.0f64;

    for i in 0..n_pts {
        let frac = i as f64 / ((n_pts - 1) as f64);
        let freq_hz = 10f64.powf(log0 + (log1 - log0) * frac);
        let omega = 2.0 * PI * freq_hz;

        let mut mat = vec![vec![C64::ZERO; dim]; dim];
        for r in 0..n_non_gnd {
            mat[r][r] = C64::from_re(1e-12);
        }

        let mut v_idx = 0usize;
        for card in &cards {
            match *card {
                NoiseAcCard::R(n1, n2, r) => {
                    let g = C64::from_re(1.0 / r);
                    if n1 > 0 {
                        mat[n1 - 1][n1 - 1] = mat[n1 - 1][n1 - 1].add(g);
                    }
                    if n2 > 0 {
                        mat[n2 - 1][n2 - 1] = mat[n2 - 1][n2 - 1].add(g);
                    }
                    if n1 > 0 && n2 > 0 {
                        mat[n1 - 1][n2 - 1] = mat[n1 - 1][n2 - 1].sub(g);
                        mat[n2 - 1][n1 - 1] = mat[n2 - 1][n1 - 1].sub(g);
                    }
                }
                NoiseAcCard::C(n1, n2, c) => {
                    let y = C64::new(0.0, omega * c);
                    if n1 > 0 {
                        mat[n1 - 1][n1 - 1] = mat[n1 - 1][n1 - 1].add(y);
                    }
                    if n2 > 0 {
                        mat[n2 - 1][n2 - 1] = mat[n2 - 1][n2 - 1].add(y);
                    }
                    if n1 > 0 && n2 > 0 {
                        mat[n1 - 1][n2 - 1] = mat[n1 - 1][n2 - 1].sub(y);
                        mat[n2 - 1][n1 - 1] = mat[n2 - 1][n1 - 1].sub(y);
                    }
                }
                NoiseAcCard::L(n1, n2, l) => {
                    let y = C64::new(0.0, -1.0 / (omega * l).max(1e-18));
                    if n1 > 0 {
                        mat[n1 - 1][n1 - 1] = mat[n1 - 1][n1 - 1].add(y);
                    }
                    if n2 > 0 {
                        mat[n2 - 1][n2 - 1] = mat[n2 - 1][n2 - 1].add(y);
                    }
                    if n1 > 0 && n2 > 0 {
                        mat[n1 - 1][n2 - 1] = mat[n1 - 1][n2 - 1].sub(y);
                        mat[n2 - 1][n1 - 1] = mat[n2 - 1][n1 - 1].sub(y);
                    }
                }
                NoiseAcCard::V(n1, n2) => {
                    let row = n_non_gnd + v_idx;
                    if n1 > 0 {
                        mat[n1 - 1][row] = mat[n1 - 1][row].add(C64::from_re(1.0));
                        mat[row][n1 - 1] = mat[row][n1 - 1].add(C64::from_re(1.0));
                    }
                    if n2 > 0 {
                        mat[n2 - 1][row] = mat[n2 - 1][row].sub(C64::from_re(1.0));
                        mat[row][n2 - 1] = mat[row][n2 - 1].sub(C64::from_re(1.0));
                    }
                    v_idx += 1;
                }
                NoiseAcCard::E(op, om, ip, im, gain, rout) => {
                    let gout = C64::from_re(1.0 / rout.max(1e-3));
                    let gm = C64::from_re(gain / rout.max(1e-3));
                    if op > 0 {
                        mat[op - 1][op - 1] = mat[op - 1][op - 1].add(gout);
                        if ip > 0 {
                            mat[op - 1][ip - 1] = mat[op - 1][ip - 1].sub(gm);
                        }
                        if im > 0 {
                            mat[op - 1][im - 1] = mat[op - 1][im - 1].add(gm);
                        }
                    }
                    if om > 0 {
                        mat[om - 1][om - 1] = mat[om - 1][om - 1].add(gout);
                        if ip > 0 {
                            mat[om - 1][ip - 1] = mat[om - 1][ip - 1].add(gm);
                        }
                        if im > 0 {
                            mat[om - 1][im - 1] = mat[om - 1][im - 1].sub(gm);
                        }
                    }
                    if op > 0 && om > 0 {
                        mat[op - 1][om - 1] = mat[op - 1][om - 1].sub(gout);
                        mat[om - 1][op - 1] = mat[om - 1][op - 1].sub(gout);
                    }
                }
                NoiseAcCard::LinearStamp(ref entries) => {
                    for &(r, c, g) in entries {
                        if r > 0 && c > 0 {
                            mat[r - 1][c - 1] = mat[r - 1][c - 1].add(C64::from_re(g));
                        }
                    }
                }
            }
        }

        // Adjoint solve: A^T z = e_out
        let mut mat_t = vec![vec![C64::ZERO; dim]; dim];
        for r in 0..dim {
            for c in 0..dim {
                mat_t[r][c] = mat[c][r];
            }
        }
        let mut e_out = vec![C64::ZERO; dim];
        e_out[out_idx - 1] = C64::from_re(1.0);
        let z = solve_complex_linear(mat_t, e_out)?;
        let z_at = |node: usize| if node == 0 { C64::ZERO } else { z[node - 1] };

        let mut sv_total = 0.0f64;
        let mut sv_each = vec![0.0f64; noise_sources.len()];
        for (k, ns) in noise_sources.iter().enumerate() {
            let dz = z_at(ns.n1).sub(z_at(ns.n2));
            let sv = dz.norm_sq() * ns.psd_a2_per_hz;
            sv_each[k] = sv;
            sv_total += sv;
        }
        let out_spot = sv_total.sqrt();
        if out_spot > peak_spot {
            peak_spot = out_spot;
        }

        // Optional input-referred noise via forward AC transfer gain |H(jw)|.
        let (in_spot, gain_mag) = if let Some((src_k, ac_mag)) = ac_input_idx {
            let mut rhs = vec![C64::ZERO; dim];
            rhs[n_non_gnd + src_k] = C64::from_re(ac_mag);
            if let Ok(x) = solve_complex_linear(mat, rhs) {
                let g = x[out_idx - 1].abs() / ac_mag.max(1e-12);
                if g > 1e-12 {
                    (Some(out_spot / g), Some(g))
                } else {
                    (None, Some(g))
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        if i > 0 {
            let df = freq_hz - prev_f;
            total_var += 0.5 * (prev_sv_total + sv_total) * df;
            for k in 0..noise_sources.len() {
                contrib_var[k] += 0.5 * (prev_sv_each[k] + sv_each[k]) * df;
            }
        }
        prev_f = freq_hz;
        prev_sv_total = sv_total;
        prev_sv_each = sv_each;

        points_out.push(NoisePoint {
            freq_hz,
            out_noise_v_rt_hz: out_spot,
            in_noise_v_rt_hz: in_spot,
            gain_mag,
        });
    }

    let integrated_rms_v = total_var.max(0.0).sqrt();
    let mut contributors: Vec<NoiseContributor> = noise_sources
        .iter()
        .enumerate()
        .map(|(k, ns)| {
            let v2 = contrib_var[k].max(0.0);
            let share_pct = if total_var > 1e-30 {
                (v2 / total_var) * 100.0
            } else {
                0.0
            };
            NoiseContributor {
                label: ns.label.clone(),
                mechanism: ns.mechanism.clone(),
                rms_v: v2.sqrt(),
                share_pct,
            }
        })
        .collect();
    contributors.sort_by(|a, b| {
        b.share_pct
            .partial_cmp(&a.share_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    contributors.truncate(8);

    let dc_spot_v_rt_hz = points_out
        .first()
        .map(|p| p.out_noise_v_rt_hz)
        .unwrap_or(0.0);

    Ok(NoiseReport {
        output_node: output_node.to_string(),
        temp_c,
        f_start_hz,
        f_stop_hz,
        integrated_rms_v,
        dc_spot_v_rt_hz,
        peak_spot_v_rt_hz: peak_spot,
        points: points_out,
        contributors,
    })
}

// ---------------------------------------------------------------------------
// .FOUR / Coherent DFT Harmonic & THD Analysis
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarmonicBin {
    pub order: usize,
    pub freq_hz: f64,
    pub mag_v: f64,
    pub mag_dbc: f64,
    pub phase_deg: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FourierReport {
    pub probe_node: String,
    pub fundamental_hz: f64,
    pub cycles_analyzed: usize,
    pub dc_offset_v: f64,
    pub fundamental_v: f64,
    pub thd_pct: f64,
    pub thd_db: f64,
    pub sinad_db: f64,
    pub enob: f64,
    pub harmonics: Vec<HarmonicBin>,
}

/// Run nonlinear `.TRAN` followed by coherent settled-cycle DFT harmonic & THD extraction.
pub fn run_spice_fourier(
    spice_source: &str,
    probe_node: &str,
    t_stop_s: f64,
    dt_s: f64,
    fundamental_hz: Option<f64>,
) -> Result<FourierReport, String> {
    let resolved = resolve_spice_params(spice_source, None)?;
    let tran = run_spice_tran(&resolved, probe_node, t_stop_s, dt_s)?;
    if tran.points.len() < 8 {
        return Err("FOURIER analysis requires at least 8 transient samples".into());
    }

    let f0 = match fundamental_hz {
        Some(f) if f.is_finite() && f > 0.0 => f,
        Some(_) => return Err("fundamentalHz must be finite and > 0".into()),
        None => extract_four_or_sin_freq(&resolved)
            .or_else(|| extract_four_or_sin_freq(spice_source))
            .unwrap_or_else(|| (1.0 / tran.t_stop_s).max(1.0)),
    };

    let period = 1.0 / f0;
    let total_cycles = (tran.t_stop_s / period).floor() as usize;
    let (win_start, win_end, cycles) = if total_cycles >= 2 {
        // Drop the first startup cycle for steady-state harmonic fidelity.
        let use_cycles = total_cycles - 1;
        let t1 = tran.t_stop_s;
        let t0 = (t1 - (use_cycles as f64) * period).max(0.0);
        (t0, t1, use_cycles)
    } else if total_cycles == 1 {
        (0.0, period.min(tran.t_stop_s), 1)
    } else {
        (0.0, tran.t_stop_s, 1)
    };

    let mut seg: Vec<(f64, f64)> = tran
        .points
        .iter()
        .filter(|p| p.t_s >= win_start - 1e-12 && p.t_s <= win_end + 1e-12)
        .map(|p| (p.t_s - win_start, p.probe_v))
        .collect();
    if seg.len() < 4 {
        seg = tran.points.iter().map(|p| (p.t_s, p.probe_v)).collect();
    }
    let dur = (seg.last().unwrap().0 - seg.first().unwrap().0).max(1e-12);

    // Exact trapezoidal integration over the window avoids non-power-of-2 spectral leakage.
    let mut dc_int = 0.0f64;
    for i in 1..seg.len() {
        let dt = seg[i].0 - seg[i - 1].0;
        dc_int += 0.5 * (seg[i - 1].1 + seg[i].1) * dt;
    }
    let dc_offset_v = dc_int / dur;

    let mut ac_pow_int = 0.0f64;
    for i in 1..seg.len() {
        let dt = seg[i].0 - seg[i - 1].0;
        let v0 = seg[i - 1].1 - dc_offset_v;
        let v1 = seg[i].1 - dc_offset_v;
        ac_pow_int += 0.5 * (v0 * v0 + v1 * v1) * dt;
    }
    let ac_power = (ac_pow_int / dur).max(0.0);

    let max_order = 9usize;
    let mut raw_bins: Vec<(usize, f64, f64, f64)> = Vec::with_capacity(max_order);
    for order in 1..=max_order {
        let fh = f0 * (order as f64);
        let w = 2.0 * PI * fh;
        let mut re_int = 0.0f64;
        let mut im_int = 0.0f64;
        for i in 1..seg.len() {
            let (t0, v0) = seg[i - 1];
            let (t1, v1) = seg[i];
            let dt = t1 - t0;
            let a0 = (v0 - dc_offset_v) * (w * t0).cos();
            let a1 = (v1 - dc_offset_v) * (w * t1).cos();
            let b0 = -(v0 - dc_offset_v) * (w * t0).sin();
            let b1 = -(v1 - dc_offset_v) * (w * t1).sin();
            re_int += 0.5 * (a0 + a1) * dt;
            im_int += 0.5 * (b0 + b1) * dt;
        }
        let re = (2.0 / dur) * re_int;
        let im = (2.0 / dur) * im_int;
        let mag = re.hypot(im);
        let phase_deg = im.atan2(re) * 180.0 / PI;
        raw_bins.push((order, fh, mag, phase_deg));
    }

    let fundamental_v = raw_bins[0].2;
    let fund_ref = fundamental_v.max(1e-12);

    let mut harm_sq_sum = 0.0f64;
    let harmonics: Vec<HarmonicBin> = raw_bins
        .into_iter()
        .map(|(order, freq_hz, mag_v, phase_deg)| {
            if order >= 2 {
                harm_sq_sum += mag_v * mag_v;
            }
            let mag_dbc = 20.0 * (mag_v.max(1e-12) / fund_ref).log10();
            HarmonicBin {
                order,
                freq_hz,
                mag_v,
                mag_dbc,
                phase_deg,
            }
        })
        .collect();

    let thd_ratio = harm_sq_sum.sqrt() / fund_ref;
    let thd_pct = thd_ratio * 100.0;
    let thd_db = 20.0 * thd_ratio.max(1e-9).log10();

    let fund_power = 0.5 * fundamental_v * fundamental_v;
    let nd_power = (ac_power - fund_power).max(1e-18);
    let sinad_db = 10.0 * (fund_power.max(1e-18) / nd_power).log10();
    let enob = ((sinad_db - 1.76) / 6.02).max(0.0);

    Ok(FourierReport {
        probe_node: probe_node.to_string(),
        fundamental_hz: f0,
        cycles_analyzed: cycles,
        dc_offset_v,
        fundamental_v,
        thd_pct,
        thd_db,
        sinad_db,
        enob,
        harmonics,
    })
}

// ---------------------------------------------------------------------------
// Automated .MEAS Metrics & .STEP PARAM Multi-Corner Parametric Sweep
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BodeMeas {
    pub dc_gain_db: f64,
    pub peak_gain_db: f64,
    pub f3db_hz: Option<f64>,
    pub unity_gain_hz: Option<f64>,
    pub phase_margin_deg: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranMeas {
    pub v_min: f64,
    pub v_max: f64,
    pub v_pp: f64,
    pub v_avg: f64,
    pub v_rms: f64,
    pub rise_time_10_90_s: Option<f64>,
    pub overshoot_pct: Option<f64>,
}

pub fn compute_bode_meas(bode: &AcBodeReport) -> BodeMeas {
    let peak_gain_db = bode
        .points
        .iter()
        .map(|p| p.mag_db)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut unity_gain_hz = None;
    let mut phase_margin_deg = None;
    for i in 1..bode.points.len() {
        let p0 = &bode.points[i - 1];
        let p1 = &bode.points[i];
        if p0.mag_db >= 0.0 && p1.mag_db < 0.0 {
            let frac = (0.0 - p0.mag_db) / (p1.mag_db - p0.mag_db);
            let f_u =
                10f64.powf(p0.freq_hz.log10() + frac * (p1.freq_hz.log10() - p0.freq_hz.log10()));
            let ph = p0.phase_deg + frac * (p1.phase_deg - p0.phase_deg);
            unity_gain_hz = Some(f_u);
            phase_margin_deg = Some(180.0 + ph);
            break;
        }
    }
    BodeMeas {
        dc_gain_db: bode.dc_gain_db,
        peak_gain_db: if peak_gain_db.is_finite() {
            peak_gain_db
        } else {
            bode.dc_gain_db
        },
        f3db_hz: bode.f3db_hz,
        unity_gain_hz,
        phase_margin_deg,
    }
}

pub fn compute_tran_meas(tran: &TranReport) -> TranMeas {
    let n = tran.points.len();
    if n < 2 {
        return TranMeas {
            v_min: tran.v_min,
            v_max: tran.v_max,
            v_pp: tran.v_pp,
            v_avg: 0.0,
            v_rms: 0.0,
            rise_time_10_90_s: None,
            overshoot_pct: None,
        };
    }
    let mut sum_v = 0.0;
    let mut sum_v2 = 0.0;
    let mut total_t = 0.0;
    for i in 1..n {
        let dt = tran.points[i].t_s - tran.points[i - 1].t_s;
        let v0 = tran.points[i - 1].probe_v;
        let v1 = tran.points[i].probe_v;
        sum_v += 0.5 * (v0 + v1) * dt;
        sum_v2 += 0.5 * (v0 * v0 + v1 * v1) * dt;
        total_t += dt;
    }
    let dur = total_t.max(1e-12);
    let v_avg = sum_v / dur;
    let v_rms = (sum_v2 / dur).max(0.0).sqrt();

    let v_lo = tran.v_min + 0.1 * tran.v_pp;
    let v_hi = tran.v_min + 0.9 * tran.v_pp;
    let mut t10: Option<f64> = None;
    let mut t90: Option<f64> = None;
    if tran.v_pp > 1e-4 {
        for i in 1..n {
            let p0 = &tran.points[i - 1];
            let p1 = &tran.points[i];
            if t10.is_none() && p0.probe_v <= v_lo && p1.probe_v >= v_lo && p1.probe_v > p0.probe_v
            {
                let frac = (v_lo - p0.probe_v) / (p1.probe_v - p0.probe_v);
                t10 = Some(p0.t_s + frac * (p1.t_s - p0.t_s));
            }
            if t10.is_some()
                && t90.is_none()
                && p0.probe_v <= v_hi
                && p1.probe_v >= v_hi
                && p1.probe_v > p0.probe_v
            {
                let frac = (v_hi - p0.probe_v) / (p1.probe_v - p0.probe_v);
                t90 = Some(p0.t_s + frac * (p1.t_s - p0.t_s));
                break;
            }
        }
    }
    let rise_time_10_90_s = match (t10, t90) {
        (Some(a), Some(b)) if b > a => Some(b - a),
        _ => None,
    };

    let tail_start = (n * 4) / 5;
    let tail_slice = &tran.points[tail_start..];
    let v_final =
        tail_slice.iter().map(|p| p.probe_v).sum::<f64>() / (tail_slice.len().max(1) as f64);
    let v_start = tran.points[0].probe_v;
    let step_span = (v_final - v_start).abs();
    let overshoot_pct = if step_span > 1e-3 && tran.v_max > v_final {
        Some(((tran.v_max - v_final) / step_span) * 100.0)
    } else {
        None
    };

    TranMeas {
        v_min: tran.v_min,
        v_max: tran.v_max,
        v_pp: tran.v_pp,
        v_avg,
        v_rms,
        rise_time_10_90_s,
        overshoot_pct,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepCornerRun {
    pub param_value: f64,
    pub meas: BTreeMap<String, f64>,
    pub op_voltages: Option<BTreeMap<String, f64>>,
    pub dc_sweep: Option<DcSweepReport>,
    pub ac_bode: Option<AcBodeReport>,
    pub tran: Option<TranReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepSweepReport {
    pub param_name: String,
    pub analysis_mode: String,
    pub probe_node: String,
    pub runs: Vec<StepCornerRun>,
}

/// Run a `.STEP PARAM` multi-corner parametric sweep across up to 25 values.
pub fn run_spice_step(
    spice_source: &str,
    analysis_mode: &str,
    step_param: Option<&str>,
    step_values: &[f64],
    sweep_source: &str,
    probe_node: &str,
    start_v: f64,
    stop_v: f64,
    points: usize,
    f_start_hz: f64,
    f_stop_hz: f64,
    t_stop_s: f64,
    dt_s: f64,
) -> Result<StepSweepReport, String> {
    let (param_name, values) = if let (Some(p), false) = (step_param, step_values.is_empty()) {
        (p.trim().to_string(), step_values.to_vec())
    } else if let Some((p, v)) = extract_step_directive(spice_source)? {
        (p, v)
    } else {
        return Err(
            "STEP requires a `.step param <name> list ...` directive or explicit stepParam + stepValues"
                .into(),
        );
    };

    if param_name.is_empty() {
        return Err("stepParam cannot be empty".into());
    }
    if values.is_empty() || values.len() > 25 {
        return Err(format!(
            "STEP supports 1..=25 parameter values (got {})",
            values.len()
        ));
    }

    let mut runs = Vec::with_capacity(values.len());
    for &val in &values {
        let resolved = resolve_spice_params(spice_source, Some(&[(param_name.as_str(), val)]))?;
        let mut meas = BTreeMap::new();
        match analysis_mode {
            "op" => {
                let voltages = run_spice_op(&resolved)?;
                if let Some((_, &v)) = voltages
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(probe_node))
                {
                    meas.insert("probeV".into(), v);
                }
                runs.push(StepCornerRun {
                    param_value: val,
                    meas,
                    op_voltages: Some(voltages),
                    dc_sweep: None,
                    ac_bode: None,
                    tran: None,
                });
            }
            "dcSweep" => {
                let nl = parse_spice(&resolved).map_err(|e| e.to_string())?;
                let sweep =
                    run_spice_dc_sweep(&nl, sweep_source, probe_node, start_v, stop_v, points)?;
                let mut y_min = f64::INFINITY;
                let mut y_max = f64::NEG_INFINITY;
                let mut max_slope = 0.0f64;
                for (idx, pt) in sweep.points.iter().enumerate() {
                    y_min = y_min.min(pt.probe_v);
                    y_max = y_max.max(pt.probe_v);
                    if idx > 0 {
                        let prev = &sweep.points[idx - 1];
                        let dv = (pt.sweep_v - prev.sweep_v).abs();
                        if dv > 1e-12 {
                            max_slope = max_slope.max(((pt.probe_v - prev.probe_v) / dv).abs());
                        }
                    }
                }
                meas.insert("probeMinV".into(), y_min);
                meas.insert("probeMaxV".into(), y_max);
                meas.insert("maxGainSlope".into(), max_slope);
                runs.push(StepCornerRun {
                    param_value: val,
                    meas,
                    op_voltages: None,
                    dc_sweep: Some(sweep),
                    ac_bode: None,
                    tran: None,
                });
            }
            "acBode" => {
                let bode = run_spice_ac_bode(
                    &resolved,
                    sweep_source,
                    probe_node,
                    f_start_hz,
                    f_stop_hz,
                    points,
                )?;
                let bm = compute_bode_meas(&bode);
                meas.insert("dcGainDb".into(), bm.dc_gain_db);
                meas.insert("peakGainDb".into(), bm.peak_gain_db);
                if let Some(fc) = bm.f3db_hz {
                    meas.insert("f3dbHz".into(), fc);
                }
                if let Some(fu) = bm.unity_gain_hz {
                    meas.insert("unityGainHz".into(), fu);
                }
                if let Some(pm) = bm.phase_margin_deg {
                    meas.insert("phaseMarginDeg".into(), pm);
                }
                runs.push(StepCornerRun {
                    param_value: val,
                    meas,
                    op_voltages: None,
                    dc_sweep: None,
                    ac_bode: Some(bode),
                    tran: None,
                });
            }
            "tran" => {
                let tran = run_spice_tran(&resolved, probe_node, t_stop_s, dt_s)?;
                let tm = compute_tran_meas(&tran);
                meas.insert("vMin".into(), tm.v_min);
                meas.insert("vMax".into(), tm.v_max);
                meas.insert("vPp".into(), tm.v_pp);
                meas.insert("vRms".into(), tm.v_rms);
                if let Some(tr) = tm.rise_time_10_90_s {
                    meas.insert("riseTime10_90S".into(), tr);
                }
                if let Some(os) = tm.overshoot_pct {
                    meas.insert("overshootPct".into(), os);
                }
                runs.push(StepCornerRun {
                    param_value: val,
                    meas,
                    op_voltages: None,
                    dc_sweep: None,
                    ac_bode: None,
                    tran: Some(tran),
                });
            }
            other => {
                return Err(format!(
                    "unsupported stepAnalysis '{other}' (expected op|dcSweep|acBode|tran)"
                ));
            }
        }
    }

    Ok(StepSweepReport {
        param_name,
        analysis_mode: analysis_mode.to_string(),
        probe_node: probe_node.to_string(),
        runs,
    })
}

#[cfg(test)]
mod track5a_industrial_tests {
    use super::*;

    #[test]
    fn rc_thermal_noise_matches_equipartition_kt_over_c_oracle() {
        // Analytical equipartition theorem: V_n,rms = sqrt(k_B * T / C)
        // For C = 100 pF, T = 300 K (26.85 C): sqrt(1.380649e-23 * 300 / 100e-12) = 6.4358 uV_rms.
        // Spot noise at DC: sqrt(4 * k_B * T * R) for R = 10 kOhm = 12.8716 nV/rtHz.
        let deck = r#"
* RC Thermal Noise Benchmark (R=10k, C=100pF -> fc = 159.15 kHz)
V1 in 0 AC 1
R1 in out 10k
C1 out 0 100p
.end
"#;
        let rep = run_spice_noise(deck, "V1", "out", 100.0, 20e6, 161, 26.85)
            .expect("noise solve must succeed");
        let expected_dc = (4.0 * K_B * 300.0 * 10_000.0).sqrt();
        let expected_rms = (K_B * 300.0 / 100e-12).sqrt();

        let dc_err = (rep.dc_spot_v_rt_hz - expected_dc).abs() / expected_dc;
        let rms_err = (rep.integrated_rms_v - expected_rms).abs() / expected_rms;
        assert!(
            dc_err < 0.005,
            "DC spot noise mismatch: got {:.3e}, expected {:.3e}",
            rep.dc_spot_v_rt_hz,
            expected_dc
        );
        assert!(
            rms_err < 0.02,
            "Integrated kT/C RMS noise mismatch: got {:.3e}, expected {:.3e}",
            rep.integrated_rms_v,
            expected_rms
        );
        assert_eq!(rep.contributors[0].label, "R1");
        assert!(rep.contributors[0].share_pct > 99.9);
    }

    #[test]
    fn fourier_distinguishes_linear_divider_from_nonlinear_rectifier_thd() {
        let linear_deck = r#"
* Pure Linear 1:1 Divider
V1 in 0 SIN(0 5 1k)
R1 in out 1k
R2 out 0 1k
.end
"#;
        let lin = run_spice_fourier(linear_deck, "out", 3e-3, 1e-5, Some(1000.0))
            .expect("linear FFT must succeed");
        assert!((lin.fundamental_v - 2.5).abs() < 0.05);
        assert!(
            lin.thd_pct < 0.5,
            "linear divider THD too high: {:.3}%",
            lin.thd_pct
        );

        let rect_deck = r#"
* Nonlinear Half-Wave Diode Rectifier
V1 in 0 SIN(0 10 1k)
D1 in out 1N4148
R1 out 0 1k
.end
"#;
        let rect = run_spice_fourier(rect_deck, "out", 3e-3, 1e-5, Some(1000.0))
            .expect("rectifier FFT must succeed");
        assert!(
            rect.thd_pct > 25.0,
            "half-wave rectifier must show strong harmonic distortion, got {:.2}%",
            rect.thd_pct
        );
        assert!(rect.dc_offset_v > 2.0);
        assert_eq!(rect.harmonics.len(), 9);
    }

    #[test]
    fn step_param_sweeps_rc_cutoff_and_extracts_meas_monotonically() {
        let deck = r#"
* Parametric RC Low-Pass Filter Family
.param Rval=1k
.param Cval={159.155n}
.step param Rval list 500 1k 2k 5k
V1 in 0 AC 1
R1 in out {Rval}
C1 out 0 {Cval}
.end
"#;
        let step = run_spice_step(
            deck,
            "acBode",
            None,
            &[],
            "V1",
            "out",
            0.0,
            5.0,
            61,
            10.0,
            100_000.0,
            3e-3,
            1.5e-5,
        )
        .expect(".STEP PARAM AC sweep must succeed");

        assert_eq!(step.param_name, "Rval");
        assert_eq!(step.runs.len(), 4);
        let fcs: Vec<f64> = step
            .runs
            .iter()
            .map(|r| *r.meas.get("f3dbHz").expect("f3dbHz meas must exist"))
            .collect();
        // Expected: ~2000 Hz, ~1000 Hz, ~500 Hz, ~200 Hz
        assert!((fcs[0] - 2000.0).abs() < 120.0, "got {}", fcs[0]);
        assert!((fcs[1] - 1000.0).abs() < 60.0, "got {}", fcs[1]);
        assert!((fcs[2] - 500.0).abs() < 35.0, "got {}", fcs[2]);
        assert!((fcs[3] - 200.0).abs() < 20.0, "got {}", fcs[3]);
        assert!(fcs[0] > fcs[1] && fcs[1] > fcs[2] && fcs[2] > fcs[3]);
    }
}
