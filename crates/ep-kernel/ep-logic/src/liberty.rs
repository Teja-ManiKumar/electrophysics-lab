//! TODO V2-2.2 — Fail-Closed Liberty (`.lib`) NLDM Parser & 2D LUT Interpolator.
//!
//! Parses standard Synopsys Liberty `.lib` files into strongly typed timing,
//! transition, and internal power tables (`NldmLut2d`) with strict fail-closed
//! validation on syntax, axis monotonicity, LUT dimensions, finite physical
//! bounds, and boolean `function` expressions.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibertyError {
    pub message: String,
}

impl std::fmt::Display for LibertyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Liberty .lib error: {}", self.message)
    }
}

impl std::error::Error for LibertyError {}

fn lerr(msg: impl Into<String>) -> LibertyError {
    LibertyError {
        message: msg.into(),
    }
}

/// 2D Non-Linear Delay Model (NLDM) lookup table indexed by `(input_net_transition, total_output_net_capacitance)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NldmLut2d {
    pub template: String,
    /// Axis 1: input net transition / slew (ns), strictly increasing.
    pub index_1: Vec<f64>,
    /// Axis 2: total output net capacitance / load (pF), strictly increasing.
    pub index_2: Vec<f64>,
    /// Row-major values `[i1][i2]` (ns for delay/transition, pJ for internal power).
    pub values: Vec<Vec<f64>>,
}

impl NldmLut2d {
    pub fn validate(&self, label: &str) -> Result<(), LibertyError> {
        if self.index_1.is_empty() || self.index_2.is_empty() {
            return Err(lerr(format!("LUT '{label}' has empty index axis")));
        }
        for w in self.index_1.windows(2) {
            if !w[0].is_finite() || !w[1].is_finite() || w[1] <= w[0] {
                return Err(lerr(format!(
                    "LUT '{label}' index_1 is not strictly increasing"
                )));
            }
        }
        for w in self.index_2.windows(2) {
            if !w[0].is_finite() || !w[1].is_finite() || w[1] <= w[0] {
                return Err(lerr(format!(
                    "LUT '{label}' index_2 is not strictly increasing"
                )));
            }
        }
        if self.values.len() != self.index_1.len() {
            return Err(lerr(format!(
                "LUT '{label}' row count {} does not match index_1 len {}",
                self.values.len(),
                self.index_1.len()
            )));
        }
        for (r, row) in self.values.iter().enumerate() {
            if row.len() != self.index_2.len() {
                return Err(lerr(format!(
                    "LUT '{label}' row {r} len {} does not match index_2 len {}",
                    row.len(),
                    self.index_2.len()
                )));
            }
            if row.iter().any(|v| !v.is_finite()) {
                return Err(lerr(format!(
                    "LUT '{label}' row {r} contains non-finite value"
                )));
            }
        }
        Ok(())
    }

    /// Bilinear interpolation over `(x1 = slew_ns, x2 = load_pf)` with boundary clamping.
    pub fn eval(&self, x1: f64, x2: f64) -> f64 {
        let (i0, i1, t1) = locate_axis(&self.index_1, x1);
        let (j0, j1, t2) = locate_axis(&self.index_2, x2);
        let q00 = self.values[i0][j0];
        let q01 = self.values[i0][j1];
        let q10 = self.values[i1][j0];
        let q11 = self.values[i1][j1];
        let r0 = q00 + t2 * (q01 - q00);
        let r1 = q10 + t2 * (q11 - q10);
        r0 + t1 * (r1 - r0)
    }

    /// Bilinear interpolation + linear boundary extrapolation over `(x1 = slew_ns, x2 = load_pf)`.
    /// Clamps output at `>= 0.0` so physical delays/slews/capacitances remain non-negative.
    pub fn eval_extrapolated(&self, x1: f64, x2: f64) -> f64 {
        let (i0, i1, t1) = locate_axis_extrap(&self.index_1, x1);
        let (j0, j1, t2) = locate_axis_extrap(&self.index_2, x2);
        let q00 = self.values[i0][j0];
        let q01 = self.values[i0][j1];
        let q10 = self.values[i1][j0];
        let q11 = self.values[i1][j1];
        let r0 = q00 + t2 * (q01 - q00);
        let r1 = q10 + t2 * (q11 - q10);
        (r0 + t1 * (r1 - r0)).max(0.0)
    }

    /// Return a scaled copy of this LUT (used for multi-corner SS/TT/FF timing derating).
    #[must_use]
    pub fn scaled(&self, factor: f64) -> Self {
        let mut out = self.clone();
        for row in &mut out.values {
            for v in row {
                *v *= factor;
            }
        }
        out
    }
}
fn locate_axis_extrap(axis: &[f64], x: f64) -> (usize, usize, f64) {
    let n = axis.len();
    if n <= 1 {
        return (0, 0, 0.0);
    }
    if x <= axis[0] {
        let span = axis[1] - axis[0];
        let t = if span > 1e-18 {
            (x - axis[0]) / span
        } else {
            0.0
        };
        return (0, 1, t);
    }
    if x >= axis[n - 1] {
        let span = axis[n - 1] - axis[n - 2];
        let t = if span > 1e-18 {
            (x - axis[n - 2]) / span
        } else {
            1.0
        };
        return (n - 2, n - 1, t);
    }
    for i in 0..(n - 1) {
        if x <= axis[i + 1] {
            let span = axis[i + 1] - axis[i];
            let t = if span > 1e-18 {
                (x - axis[i]) / span
            } else {
                0.0
            };
            return (i, i + 1, t);
        }
    }
    (n - 2, n - 1, 1.0)
}

fn locate_axis(axis: &[f64], x: f64) -> (usize, usize, f64) {
    let n = axis.len();
    if n == 1 || x <= axis[0] {
        return (0, 0, 0.0);
    }
    if x >= axis[n - 1] {
        return (n - 1, n - 1, 0.0);
    }
    for i in 0..(n - 1) {
        if x <= axis[i + 1] {
            let span = axis[i + 1] - axis[i];
            let t = if span > 1e-18 {
                (x - axis[i]) / span
            } else {
                0.0
            };
            return (i, i + 1, t);
        }
    }
    (n - 1, n - 1, 0.0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LutTemplate {
    pub name: String,
    pub index_1: Vec<f64>,
    pub index_2: Vec<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibPinDir {
    Input,
    Output,
    Inout,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibTimingArc {
    pub related_pin: String,
    pub timing_sense: Option<String>,
    pub timing_type: Option<String>,
    pub cell_rise: Option<NldmLut2d>,
    pub cell_fall: Option<NldmLut2d>,
    pub rise_transition: Option<NldmLut2d>,
    pub fall_transition: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rise_constraint: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fall_constraint: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_capacitance1_rise: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_capacitance1_fall: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_capacitance2_rise: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_capacitance2_fall: Option<NldmLut2d>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibInternalPower {
    pub related_pin: Option<String>,
    pub rise_power: Option<NldmLut2d>,
    pub fall_power: Option<NldmLut2d>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibPin {
    pub name: String,
    pub direction: LibPinDir,
    pub capacitance_pf: f64,
    pub function: Option<String>,
    pub clock: bool,
    pub timings: Vec<LibTimingArc>,
    pub internal_powers: Vec<LibInternalPower>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_capacitance1_rise: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_capacitance1_fall: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_capacitance2_rise: Option<NldmLut2d>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_capacitance2_fall: Option<NldmLut2d>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibFfSpec {
    pub clocked_on: String,
    pub next_state: String,
    pub clear: Option<String>,
    pub preset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibCell {
    pub name: String,
    pub area_um2: f64,
    pub leakage_power_nw: f64,
    pub pins: BTreeMap<String, LibPin>,
    pub ff: Option<LibFfSpec>,
}

impl LibCell {
    pub fn is_sequential(&self) -> bool {
        self.ff.is_some()
    }

    pub fn input_pins(&self) -> Vec<&LibPin> {
        self.pins
            .values()
            .filter(|p| p.direction == LibPinDir::Input)
            .collect()
    }

    pub fn output_pin(&self) -> Option<&LibPin> {
        self.pins
            .values()
            .find(|p| p.direction == LibPinDir::Output)
    }

    pub fn output_pins(&self) -> Vec<&LibPin> {
        self.pins
            .values()
            .filter(|p| p.direction == LibPinDir::Output)
            .collect()
    }

    /// Evaluate worst-case `(delay_ns, out_slew_ns, internal_power_pj)` for a specific output pin.
    pub fn eval_arc_for_output(
        &self,
        out_pin_name: &str,
        related_pin: &str,
        in_slew_ns: f64,
        load_pf: f64,
    ) -> Option<(f64, f64, f64)> {
        let out = self
            .pins
            .get(out_pin_name)
            .filter(|p| p.direction == LibPinDir::Output)
            .or_else(|| self.output_pin())?;
        let arc = out
            .timings
            .iter()
            .find(|t| t.related_pin == related_pin)
            .or_else(|| out.timings.first())?;
        let dr = arc
            .cell_rise
            .as_ref()
            .map(|l| l.eval(in_slew_ns, load_pf))
            .unwrap_or(0.0);
        let df = arc
            .cell_fall
            .as_ref()
            .map(|l| l.eval(in_slew_ns, load_pf))
            .unwrap_or(0.0);
        let tr = arc
            .rise_transition
            .as_ref()
            .map(|l| l.eval(in_slew_ns, load_pf))
            .unwrap_or(in_slew_ns);
        let tf = arc
            .fall_transition
            .as_ref()
            .map(|l| l.eval(in_slew_ns, load_pf))
            .unwrap_or(in_slew_ns);
        let pwr = out
            .internal_powers
            .iter()
            .find(|p| p.related_pin.as_deref() == Some(related_pin))
            .or_else(|| out.internal_powers.first())
            .map(|ip| {
                let pr = ip
                    .rise_power
                    .as_ref()
                    .map(|l| l.eval(in_slew_ns, load_pf))
                    .unwrap_or(0.0);
                let pf = ip
                    .fall_power
                    .as_ref()
                    .map(|l| l.eval(in_slew_ns, load_pf))
                    .unwrap_or(0.0);
                0.5 * (pr + pf)
            })
            .unwrap_or(0.0);
        Some((dr.max(df), tr.max(tf), pwr))
    }

    /// Evaluate worst-case `(delay_ns, out_slew_ns, internal_power_pj)` across a timing arc.
    pub fn eval_arc(
        &self,
        related_pin: &str,
        in_slew_ns: f64,
        load_pf: f64,
    ) -> Option<(f64, f64, f64)> {
        let out = self.output_pin()?;
        let arc = out
            .timings
            .iter()
            .find(|t| t.related_pin == related_pin)
            .or_else(|| out.timings.first())?;
        let dr = arc
            .cell_rise
            .as_ref()
            .map(|l| l.eval(in_slew_ns, load_pf))
            .unwrap_or(0.0);
        let df = arc
            .cell_fall
            .as_ref()
            .map(|l| l.eval(in_slew_ns, load_pf))
            .unwrap_or(0.0);
        let tr = arc
            .rise_transition
            .as_ref()
            .map(|l| l.eval(in_slew_ns, load_pf))
            .unwrap_or(in_slew_ns);
        let tf = arc
            .fall_transition
            .as_ref()
            .map(|l| l.eval(in_slew_ns, load_pf))
            .unwrap_or(in_slew_ns);
        let pwr = out
            .internal_powers
            .iter()
            .find(|p| p.related_pin.as_deref() == Some(related_pin))
            .or_else(|| out.internal_powers.first())
            .map(|ip| {
                let pr = ip
                    .rise_power
                    .as_ref()
                    .map(|l| l.eval(in_slew_ns, load_pf))
                    .unwrap_or(0.0);
                let pf = ip
                    .fall_power
                    .as_ref()
                    .map(|l| l.eval(in_slew_ns, load_pf))
                    .unwrap_or(0.0);
                0.5 * (pr + pf)
            })
            .unwrap_or(0.0);
        Some((dr.max(df), tr.max(tf), pwr))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibertyLibrary {
    pub name: String,
    pub time_unit: String,
    pub capacitive_load_unit_pf: f64,
    pub nom_voltage_v: f64,
    pub nom_temperature_c: f64,
    pub templates: BTreeMap<String, LutTemplate>,
    pub cells: BTreeMap<String, LibCell>,
}

// ---------------------------------------------------------------------------
// Liberty Boolean Function Expression Compiler -> 4-Input Truth Table (`u16`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum BoolTok {
    Ident(String),
    Not,
    PostNot,
    And,
    Or,
    Xor,
    LParen,
    RParen,
    Const0,
    Const1,
}

fn lex_bool_expr(expr: &str) -> Result<Vec<BoolTok>, LibertyError> {
    let bytes = expr.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '!' => {
                out.push(BoolTok::Not);
                i += 1;
            }
            '\'' => {
                out.push(BoolTok::PostNot);
                i += 1;
            }
            '&' | '*' => {
                out.push(BoolTok::And);
                i += 1;
            }
            '|' | '+' => {
                out.push(BoolTok::Or);
                i += 1;
            }
            '^' => {
                out.push(BoolTok::Xor);
                i += 1;
            }
            '(' => {
                out.push(BoolTok::LParen);
                i += 1;
            }
            ')' => {
                out.push(BoolTok::RParen);
                i += 1;
            }
            '0' => {
                out.push(BoolTok::Const0);
                i += 1;
            }
            '1' => {
                out.push(BoolTok::Const1);
                i += 1;
            }
            _ if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < bytes.len()
                    && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
                {
                    i += 1;
                }
                out.push(BoolTok::Ident(expr[start..i].to_string()));
            }
            other => {
                return Err(lerr(format!(
                    "unexpected character '{other}' in Liberty function '{expr}'"
                )));
            }
        }
    }
    Ok(out)
}

/// Evaluate a Liberty boolean `function` over up to 4 ordered pin names (`pin_order[0..k]`),
/// returning the 16-bit truth table where bit `m` corresponds to input assignment `m`.
/// Var 0 = `0xAAAA`, Var 1 = `0xCCCC`, Var 2 = `0xF0F0`, Var 3 = `0xFF00`.
pub fn eval_liberty_function_tt4(expr: &str, pin_order: &[&str]) -> Result<u16, LibertyError> {
    if pin_order.len() > 4 {
        return Err(lerr(format!(
            "eval_liberty_function_tt4 supports at most 4 inputs, got {}",
            pin_order.len()
        )));
    }
    let toks = lex_bool_expr(expr)?;
    let mut pos = 0usize;
    let tt = parse_bool_or(&toks, &mut pos, pin_order)?;
    if pos != toks.len() {
        return Err(lerr(format!(
            "trailing tokens in Liberty function '{expr}'"
        )));
    }
    Ok(tt)
}

fn parse_bool_or(toks: &[BoolTok], pos: &mut usize, pins: &[&str]) -> Result<u16, LibertyError> {
    let mut lhs = parse_bool_xor(toks, pos, pins)?;
    while matches!(toks.get(*pos), Some(BoolTok::Or)) {
        *pos += 1;
        let rhs = parse_bool_xor(toks, pos, pins)?;
        lhs |= rhs;
    }
    Ok(lhs)
}

fn parse_bool_xor(toks: &[BoolTok], pos: &mut usize, pins: &[&str]) -> Result<u16, LibertyError> {
    let mut lhs = parse_bool_and(toks, pos, pins)?;
    while matches!(toks.get(*pos), Some(BoolTok::Xor)) {
        *pos += 1;
        let rhs = parse_bool_and(toks, pos, pins)?;
        lhs ^= rhs;
    }
    Ok(lhs)
}

fn parse_bool_and(toks: &[BoolTok], pos: &mut usize, pins: &[&str]) -> Result<u16, LibertyError> {
    let mut lhs = parse_bool_unary(toks, pos, pins)?;
    loop {
        if matches!(toks.get(*pos), Some(BoolTok::And)) {
            *pos += 1;
            let rhs = parse_bool_unary(toks, pos, pins)?;
            lhs &= rhs;
        } else if matches!(
            toks.get(*pos),
            Some(
                BoolTok::Ident(_)
                    | BoolTok::LParen
                    | BoolTok::Not
                    | BoolTok::Const0
                    | BoolTok::Const1
            )
        ) {
            // Liberty allows whitespace-implicit AND (e.g. "A B")
            let rhs = parse_bool_unary(toks, pos, pins)?;
            lhs &= rhs;
        } else {
            break;
        }
    }
    Ok(lhs)
}

fn parse_bool_unary(toks: &[BoolTok], pos: &mut usize, pins: &[&str]) -> Result<u16, LibertyError> {
    if matches!(toks.get(*pos), Some(BoolTok::Not)) {
        *pos += 1;
        return Ok(!parse_bool_unary(toks, pos, pins)?);
    }
    let mut val = match toks.get(*pos) {
        Some(BoolTok::Const0) => {
            *pos += 1;
            0x0000
        }
        Some(BoolTok::Const1) => {
            *pos += 1;
            0xFFFF
        }
        Some(BoolTok::Ident(name)) => {
            *pos += 1;
            let idx = pins
                .iter()
                .position(|&p| p == name)
                .ok_or_else(|| lerr(format!("unknown pin '{name}' in Liberty function")))?;
            const VAR_TT: [u16; 4] = [0xAAAA, 0xCCCC, 0xF0F0, 0xFF00];
            VAR_TT[idx]
        }
        Some(BoolTok::LParen) => {
            *pos += 1;
            let inner = parse_bool_or(toks, pos, pins)?;
            if !matches!(toks.get(*pos), Some(BoolTok::RParen)) {
                return Err(lerr("unclosed '(' in Liberty function"));
            }
            *pos += 1;
            inner
        }
        other => {
            return Err(lerr(format!(
                "unexpected token {other:?} in Liberty function"
            )));
        }
    };
    while matches!(toks.get(*pos), Some(BoolTok::PostNot)) {
        *pos += 1;
        val = !val;
    }
    Ok(val)
}

/// Evaluate a Liberty boolean `function` over up to 6 ordered pin names (`pin_order[0..k]`),
/// returning the 64-bit truth table where bit `m` corresponds to input assignment `m`.
pub fn eval_liberty_function_tt6(expr: &str, pin_order: &[&str]) -> Result<u64, LibertyError> {
    if pin_order.len() > 6 {
        return Err(lerr(format!(
            "eval_liberty_function_tt6 supports at most 6 inputs, got {}",
            pin_order.len()
        )));
    }
    let toks = lex_bool_expr(expr)?;
    let mut pos = 0usize;
    let tt = parse_bool_or6(&toks, &mut pos, pin_order)?;
    if pos != toks.len() {
        return Err(lerr(format!(
            "trailing tokens in Liberty function '{expr}'"
        )));
    }
    Ok(tt)
}

fn parse_bool_or6(toks: &[BoolTok], pos: &mut usize, pins: &[&str]) -> Result<u64, LibertyError> {
    let mut lhs = parse_bool_xor6(toks, pos, pins)?;
    while matches!(toks.get(*pos), Some(BoolTok::Or)) {
        *pos += 1;
        let rhs = parse_bool_xor6(toks, pos, pins)?;
        lhs |= rhs;
    }
    Ok(lhs)
}

fn parse_bool_xor6(toks: &[BoolTok], pos: &mut usize, pins: &[&str]) -> Result<u64, LibertyError> {
    let mut lhs = parse_bool_and6(toks, pos, pins)?;
    while matches!(toks.get(*pos), Some(BoolTok::Xor)) {
        *pos += 1;
        let rhs = parse_bool_and6(toks, pos, pins)?;
        lhs ^= rhs;
    }
    Ok(lhs)
}

fn parse_bool_and6(toks: &[BoolTok], pos: &mut usize, pins: &[&str]) -> Result<u64, LibertyError> {
    let mut lhs = parse_bool_unary6(toks, pos, pins)?;
    loop {
        if matches!(toks.get(*pos), Some(BoolTok::And)) {
            *pos += 1;
            let rhs = parse_bool_unary6(toks, pos, pins)?;
            lhs &= rhs;
        } else if matches!(
            toks.get(*pos),
            Some(
                BoolTok::Ident(_)
                    | BoolTok::LParen
                    | BoolTok::Not
                    | BoolTok::Const0
                    | BoolTok::Const1
            )
        ) {
            let rhs = parse_bool_unary6(toks, pos, pins)?;
            lhs &= rhs;
        } else {
            break;
        }
    }
    Ok(lhs)
}

fn parse_bool_unary6(
    toks: &[BoolTok],
    pos: &mut usize,
    pins: &[&str],
) -> Result<u64, LibertyError> {
    if matches!(toks.get(*pos), Some(BoolTok::Not)) {
        *pos += 1;
        return Ok(!parse_bool_unary6(toks, pos, pins)?);
    }
    let mut val = match toks.get(*pos) {
        Some(BoolTok::Const0) => {
            *pos += 1;
            0u64
        }
        Some(BoolTok::Const1) => {
            *pos += 1;
            u64::MAX
        }
        Some(BoolTok::Ident(name)) => {
            *pos += 1;
            let idx = pins
                .iter()
                .position(|&p| p == name)
                .ok_or_else(|| lerr(format!("unknown pin '{name}' in Liberty function")))?;
            const VAR_TT6: [u64; 6] = [
                0xAAAA_AAAA_AAAA_AAAA,
                0xCCCC_CCCC_CCCC_CCCC,
                0xF0F0_F0F0_F0F0_F0F0,
                0xFF00_FF00_FF00_FF00,
                0xFFFF_0000_FFFF_0000,
                0xFFFF_FFFF_0000_0000,
            ];
            VAR_TT6[idx]
        }
        Some(BoolTok::LParen) => {
            *pos += 1;
            let inner = parse_bool_or6(toks, pos, pins)?;
            if !matches!(toks.get(*pos), Some(BoolTok::RParen)) {
                return Err(lerr("unclosed '(' in Liberty function"));
            }
            *pos += 1;
            inner
        }
        other => {
            return Err(lerr(format!(
                "unexpected token {other:?} in Liberty function"
            )));
        }
    };
    while matches!(toks.get(*pos), Some(BoolTok::PostNot)) {
        *pos += 1;
        val = !val;
    }
    Ok(val)
}

/// Summary of functionally complete Boolean basis cells verified inside a parsed `LibertyLibrary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibertyCompletenessReport {
    pub library_name: String,
    pub inverter_cells: Vec<String>,
    pub nand2_cells: Vec<String>,
    pub nor2_cells: Vec<String>,
    pub and2_cells: Vec<String>,
    pub or2_cells: Vec<String>,
    pub multi_output_cells: Vec<String>,
}

/// Fail-closed check verifying that a Liberty `.lib` contains a functionally complete
/// standard-cell basis (an inverter `!A` plus at least one 2-input NAND/NOR/AND/OR cell).
pub fn validate_liberty_functional_completeness(
    lib: &LibertyLibrary,
) -> Result<LibertyCompletenessReport, LibertyError> {
    let mut inverter_cells = Vec::new();
    let mut nand2_cells = Vec::new();
    let mut nor2_cells = Vec::new();
    let mut and2_cells = Vec::new();
    let mut or2_cells = Vec::new();
    let mut multi_output_cells = Vec::new();

    for cell in lib.cells.values() {
        if cell.is_sequential() {
            continue;
        }
        let outs = cell.output_pins();
        if outs.len() >= 2 {
            multi_output_cells.push(cell.name.clone());
        }
        let in_pins: Vec<&str> = cell
            .input_pins()
            .into_iter()
            .map(|p| p.name.as_str())
            .collect();
        if in_pins.is_empty() || in_pins.len() > 2 {
            continue;
        }
        for out_pin in outs {
            let Some(func) = out_pin.function.as_deref() else {
                continue;
            };
            let Ok(tt) = eval_liberty_function_tt6(func, &in_pins) else {
                continue;
            };
            if in_pins.len() == 1 && tt == 0x5555_5555_5555_5555 {
                inverter_cells.push(cell.name.clone());
            } else if in_pins.len() == 2 {
                match tt {
                    0x7777_7777_7777_7777 => nand2_cells.push(cell.name.clone()),
                    0x1111_1111_1111_1111 => nor2_cells.push(cell.name.clone()),
                    0x8888_8888_8888_8888 => and2_cells.push(cell.name.clone()),
                    0xEEEE_EEEE_EEEE_EEEE => or2_cells.push(cell.name.clone()),
                    _ => {}
                }
            }
        }
    }

    if inverter_cells.is_empty() {
        return Err(lerr(format!(
            "LIB_INCOMPLETE_BASIS: Liberty library '{}' is missing a 1-input inverter cell (!A)",
            lib.name
        )));
    }
    let has_nonlinear = !nand2_cells.is_empty()
        || !nor2_cells.is_empty()
        || !and2_cells.is_empty()
        || !or2_cells.is_empty();
    if !has_nonlinear {
        return Err(lerr(format!(
            "LIB_INCOMPLETE_BASIS: Liberty library '{}' is missing a functionally complete 2-input basis (NAND2/NOR2/AND2/OR2)",
            lib.name
        )));
    }

    Ok(LibertyCompletenessReport {
        library_name: lib.name.clone(),
        inverter_cells,
        nand2_cells,
        nor2_cells,
        and2_cells,
        or2_cells,
        multi_output_cells,
    })
}

/// Evaluate a Liberty boolean `function` for concrete pin boolean assignments.
pub fn eval_liberty_function_scalar(
    expr: &str,
    pin_values: &BTreeMap<String, bool>,
) -> Result<bool, LibertyError> {
    let names: Vec<&str> = pin_values.keys().map(|s| s.as_str()).collect();
    if names.len() <= 4 {
        let tt = eval_liberty_function_tt4(expr, &names)?;
        let mut idx = 0usize;
        for (i, n) in names.iter().enumerate() {
            if *pin_values.get(*n).unwrap_or(&false) {
                idx |= 1 << i;
            }
        }
        return Ok(((tt >> idx) & 1) != 0);
    }
    Err(lerr("scalar function evaluation supports up to 4 inputs"))
}

// ---------------------------------------------------------------------------
// Recursive-Descent Liberty `.lib` Lexer & AST Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum LTok {
    Ident(String),
    Str(String),
    LParen,
    RParen,
    LBrace,
    RBrace,
    Colon,
    Semi,
    Comma,
}

fn tokenize_liberty(src: &str) -> Result<Vec<LTok>, LibertyError> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut out = Vec::new();
    while i < n {
        let c = bytes[i] as char;
        if c.is_ascii_whitespace() || c == '\\' {
            i += 1;
            continue;
        }
        // Block comment /* ... */
        if c == '/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < n {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(lerr("unterminated block comment in Liberty file"));
            }
            continue;
        }
        // Line comment //
        if c == '/' && i + 1 < n && bytes[i + 1] == b'/' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == '"' {
            i += 1;
            let start = i;
            while i < n && bytes[i] != b'"' {
                i += 1;
            }
            if i >= n {
                return Err(lerr("unterminated string literal in Liberty file"));
            }
            out.push(LTok::Str(src[start..i].to_string()));
            i += 1;
            continue;
        }
        match c {
            '(' => {
                out.push(LTok::LParen);
                i += 1;
            }
            ')' => {
                out.push(LTok::RParen);
                i += 1;
            }
            '{' => {
                out.push(LTok::LBrace);
                i += 1;
            }
            '}' => {
                out.push(LTok::RBrace);
                i += 1;
            }
            ':' => {
                out.push(LTok::Colon);
                i += 1;
            }
            ';' => {
                out.push(LTok::Semi);
                i += 1;
            }
            ',' => {
                out.push(LTok::Comma);
                i += 1;
            }
            _ => {
                let start = i;
                while i < n {
                    let ch = bytes[i] as char;
                    if ch.is_ascii_whitespace()
                        || matches!(ch, '(' | ')' | '{' | '}' | ':' | ';' | ',' | '"' | '\\')
                    {
                        break;
                    }
                    i += 1;
                }
                out.push(LTok::Ident(src[start..i].to_string()));
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
enum LibItem {
    SimpleAttr {
        key: String,
        val: String,
    },
    ComplexAttr {
        key: String,
        args: Vec<String>,
    },
    Group {
        kind: String,
        args: Vec<String>,
        items: Vec<LibItem>,
    },
}

struct LParser {
    toks: Vec<LTok>,
    pos: usize,
}

impl LParser {
    fn peek(&self) -> Option<&LTok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Result<LTok, LibertyError> {
        self.toks
            .get(self.pos)
            .cloned()
            .inspect(|_| {
                self.pos += 1;
            })
            .ok_or_else(|| lerr("unexpected end of Liberty file"))
    }

    fn parse_item(&mut self) -> Result<LibItem, LibertyError> {
        let key = match self.next()? {
            LTok::Ident(s) => s,
            other => {
                return Err(lerr(format!(
                    "expected attribute/group name, got {other:?}"
                )))
            }
        };
        match self.peek() {
            Some(LTok::Colon) => {
                self.pos += 1;
                let val = match self.next()? {
                    LTok::Ident(s) | LTok::Str(s) => s,
                    other => return Err(lerr(format!("expected value after ':', got {other:?}"))),
                };
                if matches!(self.peek(), Some(LTok::Semi)) {
                    self.pos += 1;
                }
                Ok(LibItem::SimpleAttr { key, val })
            }
            Some(LTok::LParen) => {
                self.pos += 1;
                let mut args = Vec::new();
                while !matches!(self.peek(), Some(LTok::RParen)) {
                    match self.next()? {
                        LTok::Ident(s) | LTok::Str(s) => args.push(s),
                        other => {
                            return Err(lerr(format!(
                                "expected argument inside '{key}(...)', got {other:?}"
                            )));
                        }
                    }
                    if matches!(self.peek(), Some(LTok::Comma)) {
                        self.pos += 1;
                    }
                }
                self.pos += 1; // consume ')'
                if matches!(self.peek(), Some(LTok::LBrace)) {
                    self.pos += 1;
                    let mut items = Vec::new();
                    while !matches!(self.peek(), Some(LTok::RBrace)) {
                        if self.peek().is_none() {
                            return Err(lerr(format!("unclosed '{{' in group '{key}'")));
                        }
                        items.push(self.parse_item()?);
                    }
                    self.pos += 1; // consume '}'
                    if matches!(self.peek(), Some(LTok::Semi)) {
                        self.pos += 1;
                    }
                    Ok(LibItem::Group {
                        kind: key,
                        args,
                        items,
                    })
                } else {
                    if matches!(self.peek(), Some(LTok::Semi)) {
                        self.pos += 1;
                    }
                    Ok(LibItem::ComplexAttr { key, args })
                }
            }
            other => Err(lerr(format!(
                "expected ':' or '(' after '{key}', got {other:?}"
            ))),
        }
    }
}

fn parse_csv_f64(s: &str, label: &str) -> Result<Vec<f64>, LibertyError> {
    let mut vals = Vec::new();
    for part in s.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let v: f64 = trimmed
            .parse()
            .map_err(|_| lerr(format!("invalid float '{trimmed}' in {label}")))?;
        if !v.is_finite() {
            return Err(lerr(format!("non-finite float in {label}")));
        }
        vals.push(v);
    }
    if vals.is_empty() {
        return Err(lerr(format!("empty float list in {label}")));
    }
    Ok(vals)
}

fn parse_lut_group(
    kind: &str,
    args: &[String],
    items: &[LibItem],
    templates: &BTreeMap<String, LutTemplate>,
) -> Result<NldmLut2d, LibertyError> {
    let template = args.first().cloned().unwrap_or_default();
    let mut index_1 = templates
        .get(&template)
        .map(|t| t.index_1.clone())
        .unwrap_or_default();
    let mut index_2 = templates
        .get(&template)
        .map(|t| t.index_2.clone())
        .unwrap_or_default();
    let mut values: Vec<Vec<f64>> = Vec::new();

    for it in items {
        if let LibItem::ComplexAttr { key, args } = it {
            match key.as_str() {
                "index_1" => {
                    let s = args.first().ok_or_else(|| lerr("missing index_1 arg"))?;
                    index_1 = parse_csv_f64(s, "index_1")?;
                }
                "index_2" => {
                    let s = args.first().ok_or_else(|| lerr("missing index_2 arg"))?;
                    index_2 = parse_csv_f64(s, "index_2")?;
                }
                "values" => {
                    values.clear();
                    for row_str in args {
                        values.push(parse_csv_f64(row_str, "values")?);
                    }
                }
                _ => {}
            }
        }
    }
    let lut = NldmLut2d {
        template,
        index_1,
        index_2,
        values,
    };
    lut.validate(kind)?;
    Ok(lut)
}

/// Parse a Synopsys Liberty `.lib` text into a validated `LibertyLibrary` (fail-closed).
pub fn parse_liberty(src: &str) -> Result<LibertyLibrary, LibertyError> {
    let toks = tokenize_liberty(src)?;
    if toks.is_empty() {
        return Err(lerr("empty Liberty file"));
    }
    let mut parser = LParser { toks, pos: 0 };
    let root = parser.parse_item()?;
    if parser.pos != parser.toks.len() {
        return Err(lerr("unexpected trailing content after library(...) block"));
    }
    let LibItem::Group { kind, args, items } = root else {
        return Err(lerr("top-level item must be 'library (name) { ... }'"));
    };
    if kind != "library" {
        return Err(lerr(format!(
            "expected top-level 'library', found '{kind}'"
        )));
    }
    let lib_name = args
        .first()
        .cloned()
        .ok_or_else(|| lerr("library() requires a name"))?;

    let mut time_unit = "1ns".to_string();
    let mut capacitive_load_unit_pf = 1.0_f64;
    let mut nom_voltage_v = 1.8_f64;
    let mut nom_temperature_c = 25.0_f64;
    let mut templates: BTreeMap<String, LutTemplate> = BTreeMap::new();
    let mut cells: BTreeMap<String, LibCell> = BTreeMap::new();

    for it in &items {
        match it {
            LibItem::SimpleAttr { key, val } => match key.as_str() {
                "time_unit" => time_unit = val.clone(),
                "nom_voltage" => {
                    nom_voltage_v = val
                        .parse()
                        .map_err(|_| lerr(format!("invalid nom_voltage '{val}'")))?;
                }
                "nom_temperature" => {
                    nom_temperature_c = val
                        .parse()
                        .map_err(|_| lerr(format!("invalid nom_temperature '{val}'")))?;
                }
                _ => {}
            },
            LibItem::ComplexAttr { key, args } if key == "capacitive_load_unit" => {
                if args.len() >= 2 {
                    let scale: f64 = args[0]
                        .parse()
                        .map_err(|_| lerr("invalid capacitive_load_unit scale"))?;
                    capacitive_load_unit_pf = match args[1].as_str() {
                        "pf" | "pF" => scale,
                        "ff" | "fF" => scale * 1e-3,
                        "nf" | "nF" => scale * 1e3,
                        other => {
                            return Err(lerr(format!(
                                "unsupported capacitive_load_unit '{other}'"
                            )));
                        }
                    };
                }
            }
            LibItem::Group { kind, args, items }
                if kind == "lu_table_template" || kind == "power_lut_template" =>
            {
                let tname = args
                    .first()
                    .cloned()
                    .ok_or_else(|| lerr(format!("{kind} requires a name")))?;
                let mut i1 = Vec::new();
                let mut i2 = Vec::new();
                for sub in items {
                    if let LibItem::ComplexAttr { key, args } = sub {
                        if key == "index_1" {
                            i1 = parse_csv_f64(
                                args.first()
                                    .ok_or_else(|| lerr("missing template index_1"))?,
                                "template index_1",
                            )?;
                        } else if key == "index_2" {
                            i2 = parse_csv_f64(
                                args.first()
                                    .ok_or_else(|| lerr("missing template index_2"))?,
                                "template index_2",
                            )?;
                        }
                    }
                }
                templates.insert(
                    tname.clone(),
                    LutTemplate {
                        name: tname,
                        index_1: i1,
                        index_2: i2,
                    },
                );
            }
            LibItem::Group { kind, args, items } if kind == "cell" => {
                let cname = args
                    .first()
                    .cloned()
                    .ok_or_else(|| lerr("cell() requires a name"))?;
                if cells.contains_key(&cname) {
                    return Err(lerr(format!("duplicate cell definition '{cname}'")));
                }
                let mut area = -1.0_f64;
                let mut leakage = 0.0_f64;
                let mut pins: BTreeMap<String, LibPin> = BTreeMap::new();
                let mut ff: Option<LibFfSpec> = None;

                for sub in items {
                    match sub {
                        LibItem::SimpleAttr { key, val } => match key.as_str() {
                            "area" => {
                                area = val.parse().map_err(|_| {
                                    lerr(format!("invalid area '{val}' in cell '{cname}'"))
                                })?;
                            }
                            "cell_leakage_power" => {
                                leakage = val.parse().map_err(|_| {
                                    lerr(format!("invalid leakage '{val}' in cell '{cname}'"))
                                })?;
                            }
                            _ => {}
                        },
                        LibItem::Group {
                            kind: gk,
                            args: gargs,
                            items: gitems,
                        } if gk == "ff" => {
                            let mut clocked_on = String::new();
                            let mut next_state = String::new();
                            let mut clear = None;
                            let mut preset = None;
                            for f_it in gitems {
                                if let LibItem::SimpleAttr { key, val } = f_it {
                                    match key.as_str() {
                                        "clocked_on" => clocked_on = val.clone(),
                                        "next_state" => next_state = val.clone(),
                                        "clear" => clear = Some(val.clone()),
                                        "preset" => preset = Some(val.clone()),
                                        _ => {}
                                    }
                                }
                            }
                            let _ = gargs;
                            if clocked_on.is_empty() || next_state.is_empty() {
                                return Err(lerr(format!(
                                    "cell '{cname}' ff() missing clocked_on or next_state"
                                )));
                            }
                            ff = Some(LibFfSpec {
                                clocked_on,
                                next_state,
                                clear,
                                preset,
                            });
                        }
                        LibItem::Group {
                            kind: gk,
                            args: gargs,
                            items: gitems,
                        } if gk == "pin" => {
                            let pname = gargs.first().cloned().ok_or_else(|| {
                                lerr(format!("pin() requires a name in cell '{cname}'"))
                            })?;
                            let mut dir = LibPinDir::Input;
                            let mut cap = 0.0_f64;
                            let mut function = None;
                            let mut clock = false;
                            let mut timings = Vec::new();
                            let mut internal_powers = Vec::new();
                            let mut pin_rc1_rise = None;
                            let mut pin_rc1_fall = None;
                            let mut pin_rc2_rise = None;
                            let mut pin_rc2_fall = None;

                            for p_it in gitems {
                                match p_it {
                                    LibItem::SimpleAttr { key, val } => match key.as_str() {
                                        "direction" => {
                                            dir = match val.as_str() {
                                                "input" => LibPinDir::Input,
                                                "output" => LibPinDir::Output,
                                                "inout" => LibPinDir::Inout,
                                                other => {
                                                    return Err(lerr(format!(
                                                        "invalid pin direction '{other}' in '{cname}.{pname}'"
                                                    )));
                                                }
                                            };
                                        }
                                        "capacitance" => {
                                            cap = val.parse().map_err(|_| {
                                                lerr(format!(
                                                    "invalid capacitance '{val}' in '{cname}.{pname}'"
                                                ))
                                            })?;
                                            if !cap.is_finite() || cap < 0.0 {
                                                return Err(lerr(format!(
                                                    "negative capacitance in '{cname}.{pname}'"
                                                )));
                                            }
                                        }
                                        "function" => function = Some(val.clone()),
                                        "clock" => clock = val == "true",
                                        _ => {}
                                    },
                                    LibItem::Group {
                                        kind: tk,
                                        items: titems,
                                        ..
                                    } if tk == "timing" => {
                                        let mut related_pin = String::new();
                                        let mut timing_sense = None;
                                        let mut timing_type = None;
                                        let mut cell_rise = None;
                                        let mut cell_fall = None;
                                        let mut rise_transition = None;
                                        let mut fall_transition = None;
                                        let mut rise_constraint = None;
                                        let mut fall_constraint = None;
                                        let mut receiver_capacitance1_rise = None;
                                        let mut receiver_capacitance1_fall = None;
                                        let mut receiver_capacitance2_rise = None;
                                        let mut receiver_capacitance2_fall = None;

                                        for t_it in titems {
                                            match t_it {
                                                LibItem::SimpleAttr { key, val } => {
                                                    match key.as_str() {
                                                        "related_pin" => related_pin = val.clone(),
                                                        "timing_sense" => {
                                                            timing_sense = Some(val.clone())
                                                        }
                                                        "timing_type" => {
                                                            timing_type = Some(val.clone())
                                                        }
                                                        _ => {}
                                                    }
                                                }
                                                LibItem::Group {
                                                    kind: lk,
                                                    args: largs,
                                                    items: litems,
                                                } => match lk.as_str() {
                                                    "cell_rise" => {
                                                        cell_rise = Some(parse_lut_group(
                                                            lk, largs, litems, &templates,
                                                        )?);
                                                    }
                                                    "cell_fall" => {
                                                        cell_fall = Some(parse_lut_group(
                                                            lk, largs, litems, &templates,
                                                        )?);
                                                    }
                                                    "rise_transition" => {
                                                        rise_transition = Some(parse_lut_group(
                                                            lk, largs, litems, &templates,
                                                        )?);
                                                    }
                                                    "fall_transition" => {
                                                        fall_transition = Some(parse_lut_group(
                                                            lk, largs, litems, &templates,
                                                        )?);
                                                    }
                                                    "rise_constraint" => {
                                                        rise_constraint = Some(parse_lut_group(
                                                            lk, largs, litems, &templates,
                                                        )?);
                                                    }
                                                    "fall_constraint" => {
                                                        fall_constraint = Some(parse_lut_group(
                                                            lk, largs, litems, &templates,
                                                        )?);
                                                    }
                                                    "receiver_capacitance1_rise" => {
                                                        receiver_capacitance1_rise =
                                                            Some(parse_lut_group(
                                                                lk, largs, litems, &templates,
                                                            )?);
                                                    }
                                                    "receiver_capacitance1_fall" => {
                                                        receiver_capacitance1_fall =
                                                            Some(parse_lut_group(
                                                                lk, largs, litems, &templates,
                                                            )?);
                                                    }
                                                    "receiver_capacitance2_rise" => {
                                                        receiver_capacitance2_rise =
                                                            Some(parse_lut_group(
                                                                lk, largs, litems, &templates,
                                                            )?);
                                                    }
                                                    "receiver_capacitance2_fall" => {
                                                        receiver_capacitance2_fall =
                                                            Some(parse_lut_group(
                                                                lk, largs, litems, &templates,
                                                            )?);
                                                    }
                                                    _ => {}
                                                },
                                                _ => {}
                                            }
                                        }
                                        if related_pin.is_empty() {
                                            return Err(lerr(format!(
                                                "timing() in '{cname}.{pname}' missing related_pin"
                                            )));
                                        }
                                        timings.push(LibTimingArc {
                                            related_pin,
                                            timing_sense,
                                            timing_type,
                                            cell_rise,
                                            cell_fall,
                                            rise_transition,
                                            fall_transition,
                                            rise_constraint,
                                            fall_constraint,
                                            receiver_capacitance1_rise,
                                            receiver_capacitance1_fall,
                                            receiver_capacitance2_rise,
                                            receiver_capacitance2_fall,
                                        });
                                    }
                                    LibItem::Group {
                                        kind: pk,
                                        items: pitems,
                                        ..
                                    } if pk == "internal_power" => {
                                        let mut related_pin = None;
                                        let mut rise_power = None;
                                        let mut fall_power = None;
                                        for ip_it in pitems {
                                            match ip_it {
                                                LibItem::SimpleAttr { key, val }
                                                    if key == "related_pin" =>
                                                {
                                                    related_pin = Some(val.clone());
                                                }
                                                LibItem::Group {
                                                    kind: lk,
                                                    args: largs,
                                                    items: litems,
                                                } if lk == "rise_power" => {
                                                    rise_power = Some(parse_lut_group(
                                                        lk, largs, litems, &templates,
                                                    )?);
                                                }
                                                LibItem::Group {
                                                    kind: lk,
                                                    args: largs,
                                                    items: litems,
                                                } if lk == "fall_power" => {
                                                    fall_power = Some(parse_lut_group(
                                                        lk, largs, litems, &templates,
                                                    )?);
                                                }
                                                _ => {}
                                            }
                                        }
                                        internal_powers.push(LibInternalPower {
                                            related_pin,
                                            rise_power,
                                            fall_power,
                                        });
                                    }
                                    LibItem::Group {
                                        kind: rk,
                                        args: rargs,
                                        items: ritems,
                                    } if rk == "receiver_capacitance1_rise" => {
                                        pin_rc1_rise =
                                            Some(parse_lut_group(rk, rargs, ritems, &templates)?);
                                    }
                                    LibItem::Group {
                                        kind: rk,
                                        args: rargs,
                                        items: ritems,
                                    } if rk == "receiver_capacitance1_fall" => {
                                        pin_rc1_fall =
                                            Some(parse_lut_group(rk, rargs, ritems, &templates)?);
                                    }
                                    LibItem::Group {
                                        kind: rk,
                                        args: rargs,
                                        items: ritems,
                                    } if rk == "receiver_capacitance2_rise" => {
                                        pin_rc2_rise =
                                            Some(parse_lut_group(rk, rargs, ritems, &templates)?);
                                    }
                                    LibItem::Group {
                                        kind: rk,
                                        args: rargs,
                                        items: ritems,
                                    } if rk == "receiver_capacitance2_fall" => {
                                        pin_rc2_fall =
                                            Some(parse_lut_group(rk, rargs, ritems, &templates)?);
                                    }
                                    _ => {}
                                }
                            }
                            pins.insert(
                                pname.clone(),
                                LibPin {
                                    name: pname,
                                    direction: dir,
                                    capacitance_pf: cap,
                                    function,
                                    clock,
                                    timings,
                                    internal_powers,
                                    receiver_capacitance1_rise: pin_rc1_rise,
                                    receiver_capacitance1_fall: pin_rc1_fall,
                                    receiver_capacitance2_rise: pin_rc2_rise,
                                    receiver_capacitance2_fall: pin_rc2_fall,
                                },
                            );
                        }
                        _ => {}
                    }
                }
                if !area.is_finite() || area <= 0.0 {
                    return Err(lerr(format!(
                        "cell '{cname}' must specify finite positive area"
                    )));
                }
                if !leakage.is_finite() || leakage < 0.0 {
                    return Err(lerr(format!("cell '{cname}' has invalid leakage power")));
                }
                if ff.is_none() {
                    let out = pins
                        .values()
                        .find(|p| p.direction == LibPinDir::Output)
                        .ok_or_else(|| {
                            lerr(format!("combinational cell '{cname}' has no output pin"))
                        })?;
                    let func = out.function.as_deref().ok_or_else(|| {
                        lerr(format!(
                            "combinational cell '{cname}' output '{}' missing function",
                            out.name
                        ))
                    })?;
                    let in_names: Vec<&str> = pins
                        .values()
                        .filter(|p| p.direction == LibPinDir::Input)
                        .map(|p| p.name.as_str())
                        .collect();
                    if in_names.len() <= 4 {
                        eval_liberty_function_tt4(func, &in_names)?;
                    }
                }
                cells.insert(
                    cname.clone(),
                    LibCell {
                        name: cname,
                        area_um2: area,
                        leakage_power_nw: leakage,
                        pins,
                        ff,
                    },
                );
            }
            _ => {}
        }
    }

    if cells.is_empty() {
        return Err(lerr("Liberty library contains zero cells"));
    }
    Ok(LibertyLibrary {
        name: lib_name,
        time_unit,
        capacitive_load_unit_pf,
        nom_voltage_v,
        nom_temperature_c,
        templates,
        cells,
    })
}

/// Generate a complete, spec-valid SKY130A HD standard-cell Liberty `.lib` covering
/// 19 combinational cells (INV, BUF, NAND2/3, NOR2/3, AND2/3, OR2/3, XOR2, XNOR2,
/// MUX2, A21OI, O21AI, A21O, O21A, A22OI, O22AI) and 3 sequential DFF cells
/// (`dfxtp_1`, `dfrtp_1`, `dfstp_1`) with 3x3 NLDM delay, transition, and internal power LUTs.
#[allow(clippy::type_complexity)]
pub fn sky130a_hd_builtin_liberty_source() -> String {
    let mut s = String::from(
        r#"library (sky130_fd_sc_hd__tt_025C_1v80) {
  time_unit : "1ns";
  capacitive_load_unit (1, pf);
  nom_voltage : 1.8;
  nom_temperature : 25.0;

  lu_table_template (delay_3x3) {
    variable_1 : input_net_transition;
    variable_2 : total_output_net_capacitance;
    index_1 ("0.02, 0.15, 0.60");
    index_2 ("0.002, 0.020, 0.100");
  }
  power_lut_template (power_3x3) {
    variable_1 : input_transition_time;
    variable_2 : total_output_net_capacitance;
    index_1 ("0.02, 0.15, 0.60");
    index_2 ("0.002, 0.020, 0.100");
  }
"#,
    );

    // (name, area_um2, leakage_nw, out_pin, func, inputs, d0_ns, k_slew, k_load_ns_per_pf, p0_pj)
    let comb_cells: &[(
        &str,
        f64,
        f64,
        &str,
        &str,
        &[(&str, f64)],
        f64,
        f64,
        f64,
        f64,
    )] = &[
        (
            "sky130_fd_sc_hd__inv_1",
            3.7536,
            0.012,
            "Y",
            "!A",
            &[("A", 0.0032)],
            0.024,
            0.18,
            1.45,
            0.006,
        ),
        (
            "sky130_fd_sc_hd__buf_1",
            5.0048,
            0.020,
            "X",
            "A",
            &[("A", 0.0030)],
            0.052,
            0.19,
            1.40,
            0.011,
        ),
        (
            "sky130_fd_sc_hd__nand2_1",
            5.0048,
            0.018,
            "Y",
            "!(A & B)",
            &[("A", 0.0034), ("B", 0.0034)],
            0.034,
            0.20,
            1.65,
            0.009,
        ),
        (
            "sky130_fd_sc_hd__nor2_1",
            5.0048,
            0.019,
            "Y",
            "!(A | B)",
            &[("A", 0.0035), ("B", 0.0035)],
            0.038,
            0.21,
            1.85,
            0.010,
        ),
        (
            "sky130_fd_sc_hd__and2_1",
            6.2560,
            0.028,
            "X",
            "(A & B)",
            &[("A", 0.0034), ("B", 0.0034)],
            0.062,
            0.21,
            1.50,
            0.015,
        ),
        (
            "sky130_fd_sc_hd__or2_1",
            6.2560,
            0.029,
            "X",
            "(A | B)",
            &[("A", 0.0035), ("B", 0.0035)],
            0.066,
            0.22,
            1.55,
            0.016,
        ),
        (
            "sky130_fd_sc_hd__xor2_1",
            10.0096,
            0.044,
            "X",
            "(A ^ B)",
            &[("A", 0.0042), ("B", 0.0042)],
            0.088,
            0.24,
            1.65,
            0.026,
        ),
        (
            "sky130_fd_sc_hd__xnor2_1",
            10.0096,
            0.044,
            "Y",
            "!(A ^ B)",
            &[("A", 0.0042), ("B", 0.0042)],
            0.086,
            0.24,
            1.65,
            0.026,
        ),
        (
            "sky130_fd_sc_hd__nand3_1",
            6.2560,
            0.024,
            "Y",
            "!(A & B & C)",
            &[("A", 0.0036), ("B", 0.0036), ("C", 0.0036)],
            0.048,
            0.22,
            1.90,
            0.012,
        ),
        (
            "sky130_fd_sc_hd__nor3_1",
            6.2560,
            0.025,
            "Y",
            "!(A | B | C)",
            &[("A", 0.0037), ("B", 0.0037), ("C", 0.0037)],
            0.056,
            0.23,
            2.15,
            0.013,
        ),
        (
            "sky130_fd_sc_hd__and3_1",
            7.5072,
            0.034,
            "X",
            "(A & B & C)",
            &[("A", 0.0036), ("B", 0.0036), ("C", 0.0036)],
            0.078,
            0.22,
            1.55,
            0.018,
        ),
        (
            "sky130_fd_sc_hd__or3_1",
            7.5072,
            0.035,
            "X",
            "(A | B | C)",
            &[("A", 0.0037), ("B", 0.0037), ("C", 0.0037)],
            0.084,
            0.23,
            1.60,
            0.019,
        ),
        (
            "sky130_fd_sc_hd__a21oi_1",
            6.2560,
            0.026,
            "Y",
            "!((A1 & A2) | B1)",
            &[("A1", 0.0035), ("A2", 0.0035), ("B1", 0.0035)],
            0.052,
            0.22,
            1.95,
            0.014,
        ),
        (
            "sky130_fd_sc_hd__o21ai_1",
            6.2560,
            0.026,
            "Y",
            "!((A1 | A2) & B1)",
            &[("A1", 0.0035), ("A2", 0.0035), ("B1", 0.0035)],
            0.050,
            0.22,
            1.90,
            0.014,
        ),
        (
            "sky130_fd_sc_hd__a21o_1",
            7.5072,
            0.035,
            "X",
            "((A1 & A2) | B1)",
            &[("A1", 0.0035), ("A2", 0.0035), ("B1", 0.0035)],
            0.080,
            0.23,
            1.60,
            0.020,
        ),
        (
            "sky130_fd_sc_hd__o21a_1",
            7.5072,
            0.035,
            "X",
            "((A1 | A2) & B1)",
            &[("A1", 0.0035), ("A2", 0.0035), ("B1", 0.0035)],
            0.078,
            0.23,
            1.60,
            0.020,
        ),
        (
            "sky130_fd_sc_hd__mux2_1",
            11.2608,
            0.048,
            "X",
            "((A0 & !S) | (A1 & S))",
            &[("A0", 0.0038), ("A1", 0.0038), ("S", 0.0044)],
            0.095,
            0.24,
            1.65,
            0.028,
        ),
        (
            "sky130_fd_sc_hd__a22oi_1",
            7.5072,
            0.032,
            "Y",
            "!((A1 & A2) | (B1 & B2))",
            &[
                ("A1", 0.0035),
                ("A2", 0.0035),
                ("B1", 0.0035),
                ("B2", 0.0035),
            ],
            0.064,
            0.23,
            2.05,
            0.018,
        ),
        (
            "sky130_fd_sc_hd__o22ai_1",
            7.5072,
            0.032,
            "Y",
            "!((A1 | A2) & (B1 | B2))",
            &[
                ("A1", 0.0035),
                ("A2", 0.0035),
                ("B1", 0.0035),
                ("B2", 0.0035),
            ],
            0.062,
            0.23,
            2.00,
            0.018,
        ),
    ];

    let slews = [0.02_f64, 0.15, 0.60];
    let loads = [0.002_f64, 0.020, 0.100];
    let fmt_table = |f: &dyn Fn(f64, f64) -> f64| -> String {
        slews
            .iter()
            .map(|&sl| {
                let row: Vec<String> = loads
                    .iter()
                    .map(|&ld| format!("{:.5}", f(sl, ld)))
                    .collect();
                format!("\"{}\"", row.join(", "))
            })
            .collect::<Vec<_>>()
            .join(", ")
    };

    for &(cname, area, leak, out_pin, func, inputs, d0, ks, kl, p0) in comb_cells {
        s.push_str(&format!(
            "  cell ({cname}) {{\n    area : {area:.4};\n    cell_leakage_power : {leak:.4};\n"
        ));
        for &(pin, cap) in inputs {
            s.push_str(&format!(
                "    pin ({pin}) {{ direction : input; capacitance : {cap:.4}; }}\n"
            ));
        }
        s.push_str(&format!(
            "    pin ({out_pin}) {{\n      direction : output;\n      function : \"{func}\";\n"
        ));
        let rise_vals = fmt_table(&|sl, ld| d0 + ks * sl + kl * ld);
        let fall_vals = fmt_table(&|sl, ld| 0.94 * d0 + 0.96 * ks * sl + 0.92 * kl * ld);
        let tr_vals = fmt_table(&|sl, ld| 0.015 + 0.35 * sl + 2.4 * ld);
        let tf_vals = fmt_table(&|sl, ld| 0.014 + 0.32 * sl + 2.1 * ld);
        let pwr_vals = fmt_table(&|sl, ld| p0 + 0.012 * sl + 0.45 * ld);
        for &(pin, _) in inputs {
            s.push_str(&format!(
                "      timing () {{\n        related_pin : \"{pin}\";\n        cell_rise (delay_3x3) {{ values ({rise_vals}); }}\n        cell_fall (delay_3x3) {{ values ({fall_vals}); }}\n        rise_transition (delay_3x3) {{ values ({tr_vals}); }}\n        fall_transition (delay_3x3) {{ values ({tf_vals}); }}\n      }}\n"
            ));
            s.push_str(&format!(
                "      internal_power () {{\n        related_pin : \"{pin}\";\n        rise_power (power_3x3) {{ values ({pwr_vals}); }}\n        fall_power (power_3x3) {{ values ({pwr_vals}); }}\n      }}\n"
            ));
        }
        s.push_str("    }\n  }\n");
    }

    // Sequential DFF cells: dfxtp_1, dfrtp_1 (async active-low reset), dfstp_1 (async active-low set)
    let seq_cells: &[(&str, f64, f64, Option<&str>, Option<&str>)] = &[
        ("sky130_fd_sc_hd__dfxtp_1", 20.0192, 0.095, None, None),
        (
            "sky130_fd_sc_hd__dfrtp_1",
            25.0240,
            0.118,
            Some("RESET_B"),
            None,
        ),
        (
            "sky130_fd_sc_hd__dfstp_1",
            25.0240,
            0.118,
            None,
            Some("SET_B"),
        ),
    ];
    let cq_rise = fmt_table(&|sl, ld| 0.195 + 0.25 * sl + 1.55 * ld);
    let cq_fall = fmt_table(&|sl, ld| 0.188 + 0.24 * sl + 1.48 * ld);
    let cq_tr = fmt_table(&|sl, ld| 0.020 + 0.30 * sl + 2.2 * ld);
    let cq_pwr = fmt_table(&|sl, ld| 0.042 + 0.015 * sl + 0.50 * ld);

    for &(cname, area, leak, clr_pin, set_pin) in seq_cells {
        s.push_str(&format!(
            "  cell ({cname}) {{\n    area : {area:.4};\n    cell_leakage_power : {leak:.4};\n    ff (IQ, IQ_N) {{\n      clocked_on : \"CLK\";\n      next_state : \"D\";\n"
        ));
        if let Some(cp) = clr_pin {
            s.push_str(&format!("      clear : \"!{cp}\";\n"));
        }
        if let Some(sp) = set_pin {
            s.push_str(&format!("      preset : \"!{sp}\";\n"));
        }
        s.push_str("    }\n    pin (CLK) { direction : input; clock : true; capacitance : 0.0046; }\n    pin (D) { direction : input; capacitance : 0.0034; }\n");
        if let Some(cp) = clr_pin {
            s.push_str(&format!(
                "    pin ({cp}) {{ direction : input; capacitance : 0.0038; }}\n"
            ));
        }
        if let Some(sp) = set_pin {
            s.push_str(&format!(
                "    pin ({sp}) {{ direction : input; capacitance : 0.0038; }}\n"
            ));
        }
        s.push_str(&format!(
            "    pin (Q) {{\n      direction : output;\n      function : \"IQ\";\n      timing () {{\n        related_pin : \"CLK\";\n        timing_type : rising_edge;\n        cell_rise (delay_3x3) {{ values ({cq_rise}); }}\n        cell_fall (delay_3x3) {{ values ({cq_fall}); }}\n        rise_transition (delay_3x3) {{ values ({cq_tr}); }}\n        fall_transition (delay_3x3) {{ values ({cq_tr}); }}\n      }}\n      internal_power () {{\n        related_pin : \"CLK\";\n        rise_power (power_3x3) {{ values ({cq_pwr}); }}\n        fall_power (power_3x3) {{ values ({cq_pwr}); }}\n      }}\n    }}\n  }}\n"
        ));
    }

    // Drive-strength `_2` and `_4` variants for fanout/slew-aware gate sizing (TODO V3-035)
    let sized_bases = [
        "sky130_fd_sc_hd__inv_1",
        "sky130_fd_sc_hd__buf_1",
        "sky130_fd_sc_hd__nand2_1",
        "sky130_fd_sc_hd__nor2_1",
        "sky130_fd_sc_hd__and2_1",
        "sky130_fd_sc_hd__or2_1",
        "sky130_fd_sc_hd__xor2_1",
        "sky130_fd_sc_hd__mux2_1",
        "sky130_fd_sc_hd__a21oi_1",
        "sky130_fd_sc_hd__o21ai_1",
    ];
    for &(cname, area, leak, out_pin, func, inputs, d0, ks, kl, p0) in comb_cells {
        if !sized_bases.contains(&cname) {
            continue;
        }
        let stem = cname.trim_end_matches("_1");
        for &(drv, area_m, cap_m, d0_m, kl_m, p_m) in &[
            ("2", 1.38_f64, 1.80_f64, 0.96_f64, 0.56_f64, 1.45_f64),
            ("4", 2.05_f64, 3.20_f64, 0.93_f64, 0.30_f64, 2.25_f64),
        ] {
            let sname = format!("{stem}_{drv}");
            s.push_str(&format!(
                "  cell ({sname}) {{\n    area : {:.4};\n    cell_leakage_power : {:.4};\n",
                area * area_m,
                leak * area_m
            ));
            for &(pin, cap) in inputs {
                s.push_str(&format!(
                    "    pin ({pin}) {{ direction : input; capacitance : {:.4}; }}\n",
                    cap * cap_m
                ));
            }
            s.push_str(&format!(
                "    pin ({out_pin}) {{\n      direction : output;\n      function : \"{func}\";\n"
            ));
            let rise_vals = fmt_table(&|sl, ld| d0 * d0_m + ks * sl + (kl * kl_m) * ld);
            let fall_vals =
                fmt_table(&|sl, ld| 0.94 * d0 * d0_m + 0.96 * ks * sl + (0.92 * kl * kl_m) * ld);
            let tr_vals = fmt_table(&|sl, ld| 0.013 + 0.33 * sl + (2.4 * kl_m) * ld);
            let tf_vals = fmt_table(&|sl, ld| 0.012 + 0.30 * sl + (2.1 * kl_m) * ld);
            let pwr_vals = fmt_table(&|sl, ld| p0 * p_m + 0.014 * sl + 0.52 * ld);
            for &(pin, _) in inputs {
                s.push_str(&format!(
                    "      timing () {{\n        related_pin : \"{pin}\";\n        cell_rise (delay_3x3) {{ values ({rise_vals}); }}\n        cell_fall (delay_3x3) {{ values ({fall_vals}); }}\n        rise_transition (delay_3x3) {{ values ({tr_vals}); }}\n        fall_transition (delay_3x3) {{ values ({tf_vals}); }}\n      }}\n"
                ));
                s.push_str(&format!(
                    "      internal_power () {{\n        related_pin : \"{pin}\";\n        rise_power (power_3x3) {{ values ({pwr_vals}); }}\n        fall_power (power_3x3) {{ values ({pwr_vals}); }}\n      }}\n"
                ));
            }
            s.push_str("    }\n  }\n");
        }
    }

    // 3-input majority gate for MIG technology mapping
    {
        let maj_r = fmt_table(&|sl, ld| 0.092 + 0.23 * sl + 1.60 * ld);
        let maj_f = fmt_table(&|sl, ld| 0.088 + 0.22 * sl + 1.52 * ld);
        let maj_t = fmt_table(&|sl, ld| 0.016 + 0.34 * sl + 2.3 * ld);
        let maj_p = fmt_table(&|sl, ld| 0.025 + 0.012 * sl + 0.48 * ld);
        s.push_str("  cell (sky130_fd_sc_hd__maj3_1) {\n    area : 10.0096;\n    cell_leakage_power : 0.0420;\n    pin (A) { direction : input; capacitance : 0.0040; }\n    pin (B) { direction : input; capacitance : 0.0040; }\n    pin (C) { direction : input; capacitance : 0.0040; }\n    pin (X) {\n      direction : output;\n      function : \"((A & B) | (A & C) | (B & C))\";\n");
        for pin in ["A", "B", "C"] {
            s.push_str(&format!(
                "      timing () {{\n        related_pin : \"{pin}\";\n        cell_rise (delay_3x3) {{ values ({maj_r}); }}\n        cell_fall (delay_3x3) {{ values ({maj_f}); }}\n        rise_transition (delay_3x3) {{ values ({maj_t}); }}\n        fall_transition (delay_3x3) {{ values ({maj_t}); }}\n      }}\n      internal_power () {{\n        related_pin : \"{pin}\";\n        rise_power (power_3x3) {{ values ({maj_p}); }}\n        fall_power (power_3x3) {{ values ({maj_p}); }}\n      }}\n"
            ));
        }
        s.push_str("    }\n  }\n");
    }

    // Multi-output arithmetic standard cells: Half Adder (`ha_1`) and Full Adder (`fa_1`)
    let ha_r = fmt_table(&|sl, ld| 0.115 + 0.24 * sl + 1.65 * ld);
    let ha_f = fmt_table(&|sl, ld| 0.108 + 0.23 * sl + 1.55 * ld);
    let ha_t = fmt_table(&|sl, ld| 0.018 + 0.34 * sl + 2.3 * ld);
    let ha_p = fmt_table(&|sl, ld| 0.032 + 0.014 * sl + 0.50 * ld);
    s.push_str("  cell (sky130_fd_sc_hd__ha_1) {\n    area : 13.7632;\n    cell_leakage_power : 0.0560;\n    pin (A) { direction : input; capacitance : 0.0044; }\n    pin (B) { direction : input; capacitance : 0.0044; }\n");
    for (opin, func) in [("SUM", "(A ^ B)"), ("COUT", "(A & B)")] {
        s.push_str(&format!(
            "    pin ({opin}) {{\n      direction : output;\n      function : \"{func}\";\n"
        ));
        for pin in ["A", "B"] {
            s.push_str(&format!(
                "      timing () {{\n        related_pin : \"{pin}\";\n        cell_rise (delay_3x3) {{ values ({ha_r}); }}\n        cell_fall (delay_3x3) {{ values ({ha_f}); }}\n        rise_transition (delay_3x3) {{ values ({ha_t}); }}\n        fall_transition (delay_3x3) {{ values ({ha_t}); }}\n      }}\n      internal_power () {{\n        related_pin : \"{pin}\";\n        rise_power (power_3x3) {{ values ({ha_p}); }}\n        fall_power (power_3x3) {{ values ({ha_p}); }}\n      }}\n"
            ));
        }
        s.push_str("    }\n");
    }
    s.push_str("  }\n");

    let fa_r = fmt_table(&|sl, ld| 0.155 + 0.25 * sl + 1.70 * ld);
    let fa_f = fmt_table(&|sl, ld| 0.148 + 0.24 * sl + 1.60 * ld);
    s.push_str("  cell (sky130_fd_sc_hd__fa_1) {\n    area : 22.5216;\n    cell_leakage_power : 0.0940;\n    pin (A) { direction : input; capacitance : 0.0046; }\n    pin (B) { direction : input; capacitance : 0.0046; }\n    pin (CIN) { direction : input; capacitance : 0.0046; }\n");
    for (opin, func) in [
        ("SUM", "(A ^ B ^ CIN)"),
        ("COUT", "((A & B) | (A & CIN) | (B & CIN))"),
    ] {
        s.push_str(&format!(
            "    pin ({opin}) {{\n      direction : output;\n      function : \"{func}\";\n"
        ));
        for pin in ["A", "B", "CIN"] {
            s.push_str(&format!(
                "      timing () {{\n        related_pin : \"{pin}\";\n        cell_rise (delay_3x3) {{ values ({fa_r}); }}\n        cell_fall (delay_3x3) {{ values ({fa_f}); }}\n        rise_transition (delay_3x3) {{ values ({ha_t}); }}\n        fall_transition (delay_3x3) {{ values ({ha_t}); }}\n      }}\n      internal_power () {{\n        related_pin : \"{pin}\";\n        rise_power (power_3x3) {{ values ({ha_p}); }}\n        fall_power (power_3x3) {{ values ({ha_p}); }}\n      }}\n"
            ));
        }
        s.push_str("    }\n");
    }
    s.push_str("  }\n");

    s.push_str("}\n");
    s
}

/// Parse and return the built-in SKY130A HD standard-cell Liberty library.
pub fn sky130a_hd_builtin_liberty() -> LibertyLibrary {
    parse_liberty(&sky130a_hd_builtin_liberty_source())
        .expect("built-in SKY130A HD Liberty library must parse cleanly")
}

/// Built-in GF180MCU 7T 5V (`gf180mcu_fd_sc_mcu7t5v0`) standard-cell Liberty source with
/// `_1`/`_2`/`_4` drive strengths, AOI/OAI/MUX2, multi-output `addh_1`/`addf_1`, and DFF cells.
pub fn gf180mcu_fd_sc_mcu7t5v0_builtin_liberty_source() -> String {
    sky130a_hd_builtin_liberty_source()
        .replace(
            "library (sky130_fd_sc_hd__tt_025C_1v80)",
            "library (gf180mcu_fd_sc_mcu7t5v0__tt_025C_5v00)",
        )
        .replace("nom_voltage : 1.8;", "nom_voltage : 5.0;")
        .replace("sky130_fd_sc_hd__a21oi_", "gf180mcu_fd_sc_mcu7t5v0__aoi21_")
        .replace("sky130_fd_sc_hd__o21ai_", "gf180mcu_fd_sc_mcu7t5v0__oai21_")
        .replace("sky130_fd_sc_hd__a22oi_", "gf180mcu_fd_sc_mcu7t5v0__aoi22_")
        .replace("sky130_fd_sc_hd__o22ai_", "gf180mcu_fd_sc_mcu7t5v0__oai22_")
        .replace("sky130_fd_sc_hd__ha_", "gf180mcu_fd_sc_mcu7t5v0__addh_")
        .replace("sky130_fd_sc_hd__fa_", "gf180mcu_fd_sc_mcu7t5v0__addf_")
        .replace("sky130_fd_sc_hd__dfxtp_", "gf180mcu_fd_sc_mcu7t5v0__dffq_")
        .replace(
            "sky130_fd_sc_hd__dfrtp_",
            "gf180mcu_fd_sc_mcu7t5v0__dffrnq_",
        )
        .replace(
            "sky130_fd_sc_hd__dfstp_",
            "gf180mcu_fd_sc_mcu7t5v0__dffsnq_",
        )
        .replace("sky130_fd_sc_hd__", "gf180mcu_fd_sc_mcu7t5v0__")
}

/// Parse and return the built-in GF180MCU 7T 5V standard-cell Liberty library.
pub fn gf180mcu_fd_sc_mcu7t5v0_builtin_liberty() -> LibertyLibrary {
    parse_liberty(&gf180mcu_fd_sc_mcu7t5v0_builtin_liberty_source())
        .expect("built-in GF180MCU 7T 5V Liberty library must parse cleanly")
}
// ============================================================================
// TODO V3-038 — CCS Receiver Capacitance (C1/C2) & Pi-Model Effective Capacitance
// ============================================================================

/// Driving-point O'Brien-Savarino pi-model `(C_near, R_wire, C_far)` in `(pF, kOhm, pF)`.
/// Note: `1 kOhm * 1 pF = 1 ns`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiLoadModel {
    pub c_near_pf: f64,
    pub r_wire_kohm: f64,
    pub c_far_pf: f64,
}

impl PiLoadModel {
    #[inline]
    #[must_use]
    pub fn c_total_pf(self) -> f64 {
        (self.c_near_pf + self.c_far_pf).max(0.0)
    }

    #[inline]
    #[must_use]
    pub fn lumped(c_total_pf: f64) -> Self {
        Self {
            c_near_pf: c_total_pf.max(0.0),
            r_wire_kohm: 0.0,
            c_far_pf: 0.0,
        }
    }
}

/// CCS two-stage receiver capacitance `(C1, C2)` evaluated at a given input slew & downstream load.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CcsReceiverCap {
    /// Early-half waveform receiver capacitance (0% -> 50% threshold) in pF.
    pub c1_pf: f64,
    /// Late-half waveform receiver capacitance (50% -> 100% tail) in pF.
    pub c2_pf: f64,
}

/// Result of Dartu-Menezes-Pileggi iterative pi-model + CCS effective-capacitance delay solve.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CeffDelayResult {
    pub c_eff_pf: f64,
    pub c_total_pf: f64,
    pub delay_ns: f64,
    pub out_slew_ns: f64,
    pub shielding_ratio: f64,
    pub iterations: usize,
}

impl LibPin {
    /// Evaluate CCS two-stage receiver capacitance `(C1, C2)` in pF for a rising or falling input
    /// transition (`slew_ns`) and downstream load (`load_pf`). Falls back to NLDM `capacitance_pf`
    /// when CCS tables are absent.
    #[must_use]
    pub fn eval_ccs_receiver_cap(
        &self,
        is_rise: bool,
        slew_ns: f64,
        load_pf: f64,
    ) -> CcsReceiverCap {
        let (t1, t2) = if is_rise {
            (
                &self.receiver_capacitance1_rise,
                &self.receiver_capacitance2_rise,
            )
        } else {
            (
                &self.receiver_capacitance1_fall,
                &self.receiver_capacitance2_fall,
            )
        };
        let c1 = t1
            .as_ref()
            .map(|lut| lut.eval_extrapolated(slew_ns, load_pf))
            .unwrap_or(self.capacitance_pf);
        let c2 = t2
            .as_ref()
            .map(|lut| lut.eval_extrapolated(slew_ns, load_pf))
            .unwrap_or(self.capacitance_pf);
        CcsReceiverCap {
            c1_pf: c1.max(0.0),
            c2_pf: c2.max(0.0),
        }
    }
}

impl LibCell {
    /// Evaluate a single rise or fall timing arc `(delay_ns, out_slew_ns)` with bilinear
    /// extrapolation on NLDM tables.
    #[must_use]
    pub fn eval_arc_directional(
        &self,
        out_pin_name: &str,
        related_pin: &str,
        is_rise: bool,
        in_slew_ns: f64,
        load_pf: f64,
    ) -> Option<(f64, f64)> {
        let out_pin = self.pins.get(out_pin_name)?;
        let arc = out_pin
            .timings
            .iter()
            .find(|t| t.related_pin == related_pin)
            .or_else(|| out_pin.timings.first())?;
        let d_lut = if is_rise {
            arc.cell_rise.as_ref().or(arc.cell_fall.as_ref())
        } else {
            arc.cell_fall.as_ref().or(arc.cell_rise.as_ref())
        };
        let s_lut = if is_rise {
            arc.rise_transition
                .as_ref()
                .or(arc.fall_transition.as_ref())
        } else {
            arc.fall_transition
                .as_ref()
                .or(arc.rise_transition.as_ref())
        };
        let delay_ns = d_lut
            .map(|l| l.eval_extrapolated(in_slew_ns, load_pf))
            .unwrap_or(0.0);
        let out_slew_ns = s_lut
            .map(|l| l.eval_extrapolated(in_slew_ns, load_pf))
            .unwrap_or(in_slew_ns);
        Some((delay_ns, out_slew_ns))
    }

    /// Evaluate CCS/NLDM effective capacitance `C_eff` over an O'Brien-Savarino pi-model load
    /// using the Dartu-Menezes-Pileggi charge-matching fixed-point iteration, incorporating
    /// CCS two-stage receiver capacitance `(C1, C2)` when present.
    #[must_use]
    pub fn eval_arc_ceff_pi(
        &self,
        out_pin_name: &str,
        related_pin: &str,
        is_rise: bool,
        in_slew_ns: f64,
        pi: PiLoadModel,
        ccs_receiver: Option<CcsReceiverCap>,
    ) -> CeffDelayResult {
        let c_near = pi.c_near_pf.max(0.0);
        let c_far_base = pi.c_far_pf.max(0.0);
        let c_far = match ccs_receiver {
            Some(rc) => {
                let c_far_ccs = 0.65 * rc.c1_pf + 0.35 * rc.c2_pf;
                if c_far_base > 0.0 {
                    c_far_base.max(c_far_ccs)
                } else {
                    c_far_ccs
                }
            }
            None => c_far_base,
        };
        let c_total = (c_near + c_far).max(1e-6);

        if pi.r_wire_kohm <= 1e-12 || c_far <= 1e-12 {
            let (delay_ns, out_slew_ns) = self
                .eval_arc_directional(out_pin_name, related_pin, is_rise, in_slew_ns, c_total)
                .unwrap_or((0.0, in_slew_ns));
            return CeffDelayResult {
                c_eff_pf: c_total,
                c_total_pf: c_total,
                delay_ns,
                out_slew_ns,
                shielding_ratio: 1.0,
                iterations: 1,
            };
        }

        let tau_ns = pi.r_wire_kohm * c_far;
        let mut c_eff = c_total;
        let mut delay_ns = 0.0;
        let mut out_slew_ns = in_slew_ns;
        let mut iters = 0usize;

        for iter in 1..=16 {
            iters = iter;
            let (d, s) = self
                .eval_arc_directional(out_pin_name, related_pin, is_rise, in_slew_ns, c_eff)
                .unwrap_or((0.05, in_slew_ns.max(0.02)));
            delay_ns = d;
            out_slew_ns = s;

            let t_win = (delay_ns + 0.5 * out_slew_ns).max(1e-4);
            let x = t_win / tau_ns.max(1e-9);
            let shield_factor = if x < 1e-4 {
                0.5 * x
            } else {
                (1.0 - (1.0 - (-x).exp()) / x).clamp(0.0, 1.0)
            };
            let next_c_eff = (c_near + c_far * shield_factor).clamp(c_near.max(1e-6), c_total);
            let rel_err = (next_c_eff - c_eff).abs() / c_eff.max(1e-9);
            c_eff = 0.5 * c_eff + 0.5 * next_c_eff;
            if rel_err < 1e-4 {
                break;
            }
        }

        let (final_delay, final_slew) = self
            .eval_arc_directional(out_pin_name, related_pin, is_rise, in_slew_ns, c_eff)
            .unwrap_or((delay_ns, out_slew_ns));

        CeffDelayResult {
            c_eff_pf: c_eff,
            c_total_pf: c_total,
            delay_ns: final_delay,
            out_slew_ns: final_slew,
            shielding_ratio: (c_eff / c_total).clamp(0.0, 1.0),
            iterations: iters,
        }
    }

    /// Look up setup / hold / recovery / removal constraint time in ns from a sequential cell's
    /// pin timing arcs (or fall back to the provided default when the library lacks constraint LUTs).
    #[must_use]
    pub fn eval_constraint_ns(
        &self,
        pin_name: &str,
        timing_type_prefix: &str,
        data_slew_ns: f64,
        clk_slew_ns: f64,
        default_ns: f64,
    ) -> f64 {
        let Some(pin) = self.pins.get(pin_name) else {
            return default_ns;
        };
        for arc in &pin.timings {
            if let Some(ref tt) = arc.timing_type {
                if tt.starts_with(timing_type_prefix) {
                    let r = arc
                        .rise_constraint
                        .as_ref()
                        .map(|l| l.eval_extrapolated(data_slew_ns, clk_slew_ns));
                    let f = arc
                        .fall_constraint
                        .as_ref()
                        .map(|l| l.eval_extrapolated(data_slew_ns, clk_slew_ns));
                    match (r, f) {
                        (Some(a), Some(b)) => return a.max(b),
                        (Some(a), None) | (None, Some(a)) => return a,
                        (None, None) => {}
                    }
                }
            }
        }
        default_ns
    }
}

impl LibertyLibrary {
    /// Produce a corner-derated view of this library (`SS`, `TT`, `FF`) by scaling delay, slew,
    /// and constraint LUTs by `delay_scale` and input capacitances by `cap_scale`.
    #[must_use]
    pub fn with_corner_derate(&self, corner_name: &str, delay_scale: f64, cap_scale: f64) -> Self {
        let mut out = self.clone();
        out.name = format!("{}_{}", self.name, corner_name);
        for cell in out.cells.values_mut() {
            for pin in cell.pins.values_mut() {
                pin.capacitance_pf *= cap_scale;
                pin.receiver_capacitance1_rise = pin
                    .receiver_capacitance1_rise
                    .as_ref()
                    .map(|l| l.scaled(cap_scale));
                pin.receiver_capacitance1_fall = pin
                    .receiver_capacitance1_fall
                    .as_ref()
                    .map(|l| l.scaled(cap_scale));
                pin.receiver_capacitance2_rise = pin
                    .receiver_capacitance2_rise
                    .as_ref()
                    .map(|l| l.scaled(cap_scale));
                pin.receiver_capacitance2_fall = pin
                    .receiver_capacitance2_fall
                    .as_ref()
                    .map(|l| l.scaled(cap_scale));
                for arc in &mut pin.timings {
                    arc.cell_rise = arc.cell_rise.as_ref().map(|l| l.scaled(delay_scale));
                    arc.cell_fall = arc.cell_fall.as_ref().map(|l| l.scaled(delay_scale));
                    arc.rise_transition =
                        arc.rise_transition.as_ref().map(|l| l.scaled(delay_scale));
                    arc.fall_transition =
                        arc.fall_transition.as_ref().map(|l| l.scaled(delay_scale));
                    arc.rise_constraint =
                        arc.rise_constraint.as_ref().map(|l| l.scaled(delay_scale));
                    arc.fall_constraint =
                        arc.fall_constraint.as_ref().map(|l| l.scaled(delay_scale));
                }
            }
        }
        out
    }
}
