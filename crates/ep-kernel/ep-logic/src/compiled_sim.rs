//! TODO V3-037 — Compiled High-Speed 4-State/7-State Event & Cycle HDL Simulator.
//!
//! Provides:
//! - Levelized compiled-code cycle evaluator (`CompiledCycleSim`) operating on bit-sliced
//!   IEEE 4-state packed words (`Logic4Vec { width, val, unk }`) with 7-state bus resolution.
//! - Timing-wheel (`u64` ps) stratified discrete-event simulator (`EventGateSim`) enforcing
//!   strict IEEE event region ordering (`Active -> Inactive -> Nba -> Monitor`) and zero
//!   delta-cycle starvation.
//! - IEEE 1497 Standard Delay Format (`SDF`) parser & back-annotator for `IOPATH` cell
//!   delays, `INTERCONNECT` wire delays, and `$setup`/`$hold`/`$recovery`/`$removal` checks.
//! - Runtime assertion checker, streaming IEEE 1364 VCD writer, and block-compressed FST
//!   binary waveform encoder/decoder.

use crate::aig_mapper::MappedNetlist;
use crate::queue::{EventRegion, StratifiedTimingWheel, DEFAULT_MAX_DELTAS_PER_TICK};
use crate::value::{resolve_strength7_bus, Bit4, Logic4Vec, Strength7};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

// ============================================================================
// 1. IEEE 1497 SDF (Standard Delay Format) Parser & Back-Annotation Database
// ============================================================================

/// Corner selector for IEEE 1497 SDF `min:typ:max` triplets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SdfCorner {
    Min,
    #[default]
    Typ,
    Max,
}

/// One `min:typ:max` triplet from IEEE 1497 SDF (in raw SDF timescale units).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdfTriplet {
    pub min: Option<f64>,
    pub typ: Option<f64>,
    pub max: Option<f64>,
}

impl SdfTriplet {
    #[must_use]
    pub fn select(self, corner: SdfCorner) -> f64 {
        match corner {
            SdfCorner::Min => self.min.or(self.typ).or(self.max).unwrap_or(0.0),
            SdfCorner::Typ => self.typ.or(self.max).or(self.min).unwrap_or(0.0),
            SdfCorner::Max => self.max.or(self.typ).or(self.min).unwrap_or(0.0),
        }
    }
}

/// Rise / fall delay pair in picoseconds (`u64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelayPairPs {
    pub rise_ps: u64,
    pub fall_ps: u64,
}

impl DelayPairPs {
    #[inline]
    #[must_use]
    pub const fn for_transition(self, old_val: Logic4Vec, new_val: Logic4Vec) -> u64 {
        if new_val.unk == 0 && old_val.unk != 0 {
            if new_val.val == 0 {
                return self.fall_ps;
            }
            return self.rise_ps;
        }
        if new_val.val > old_val.val {
            self.rise_ps
        } else if new_val.val < old_val.val {
            self.fall_ps
        } else if self.rise_ps >= self.fall_ps {
            self.rise_ps
        } else {
            self.fall_ps
        }
    }
}

/// Cell `IOPATH` timing arc parsed from IEEE 1497 SDF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdfIoPath {
    pub instance: String,
    pub from_pin: String,
    pub to_pin: String,
    pub rise: SdfTriplet,
    pub fall: SdfTriplet,
    pub incremental: bool,
}

/// Wire `INTERCONNECT` delay from driver pin to load pin parsed from IEEE 1497 SDF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdfInterconnect {
    pub from_pin: String,
    pub to_pin: String,
    pub rise: SdfTriplet,
    pub fall: SdfTriplet,
    pub incremental: bool,
}

/// Kind of IEEE 1497 `TIMINGCHECK`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimingCheckKind {
    Setup,
    Hold,
    Recovery,
    Removal,
    Width,
}

/// One timing check limit back-annotated onto a sequential cell instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdfTimingCheck {
    pub instance: String,
    pub kind: TimingCheckKind,
    pub data_pin: String,
    pub ref_pin: String,
    pub ref_posedge: bool,
    pub limit: SdfTriplet,
}

/// Parsed IEEE 1497 SDF database ready for gate-level back-annotation.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdfDatabase {
    pub sdf_version: Option<String>,
    pub design: Option<String>,
    pub divider: char,
    /// Scale multiplier converting SDF floating-point values into picoseconds (`1ns -> 1000.0`).
    pub timescale_ps: f64,
    pub iopaths: Vec<SdfIoPath>,
    pub interconnects: Vec<SdfInterconnect>,
    pub timing_checks: Vec<SdfTimingCheck>,
}

impl SdfDatabase {
    /// Resolve `IOPATH` rise/fall delay in picoseconds for `(instance, from_pin, to_pin)`.
    #[must_use]
    pub fn iopath_delay_ps(
        &self,
        instance: &str,
        from_pin: &str,
        to_pin: &str,
        corner: SdfCorner,
    ) -> Option<DelayPairPs> {
        let mut found = false;
        let mut rise_acc = 0.0_f64;
        let mut fall_acc = 0.0_f64;
        for p in &self.iopaths {
            if p.instance == instance
                && (p.from_pin == from_pin || p.from_pin == "*")
                && (p.to_pin == to_pin || p.to_pin == "*")
            {
                let r = (p.rise.select(corner) * self.timescale_ps).max(0.0);
                let f = (p.fall.select(corner) * self.timescale_ps).max(0.0);
                if p.incremental && found {
                    rise_acc += r;
                    fall_acc += f;
                } else {
                    rise_acc = r;
                    fall_acc = f;
                }
                found = true;
            }
        }
        if found {
            Some(DelayPairPs {
                rise_ps: rise_acc.round() as u64,
                fall_ps: fall_acc.round() as u64,
            })
        } else {
            None
        }
    }

    /// Resolve `INTERCONNECT` wire delay in picoseconds for `(driver_pin, load_pin)`.
    #[must_use]
    pub fn interconnect_delay_ps(
        &self,
        from_pin: &str,
        to_pin: &str,
        corner: SdfCorner,
    ) -> Option<DelayPairPs> {
        let mut found = false;
        let mut rise_acc = 0.0_f64;
        let mut fall_acc = 0.0_f64;
        for ic in &self.interconnects {
            if ic.from_pin == from_pin && ic.to_pin == to_pin {
                let r = (ic.rise.select(corner) * self.timescale_ps).max(0.0);
                let f = (ic.fall.select(corner) * self.timescale_ps).max(0.0);
                if ic.incremental && found {
                    rise_acc += r;
                    fall_acc += f;
                } else {
                    rise_acc = r;
                    fall_acc = f;
                }
                found = true;
            }
        }
        if found {
            Some(DelayPairPs {
                rise_ps: rise_acc.round() as u64,
                fall_ps: fall_acc.round() as u64,
            })
        } else {
            None
        }
    }

    /// Collect all timing checks targeting `instance` with limits converted to picoseconds.
    #[must_use]
    pub fn checks_for_instance(
        &self,
        instance: &str,
        corner: SdfCorner,
    ) -> Vec<(TimingCheckKind, String, String, bool, u64)> {
        self.timing_checks
            .iter()
            .filter(|c| c.instance == instance)
            .map(|c| {
                let lim_ps = (c.limit.select(corner) * self.timescale_ps)
                    .max(0.0)
                    .round() as u64;
                (
                    c.kind,
                    c.data_pin.clone(),
                    c.ref_pin.clone(),
                    c.ref_posedge,
                    lim_ps,
                )
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
enum SExpr {
    Atom(String),
    Quoted(String),
    List(Vec<SExpr>),
}

impl SExpr {
    fn as_str(&self) -> Option<&str> {
        match self {
            SExpr::Atom(s) | SExpr::Quoted(s) => Some(s.as_str()),
            SExpr::List(_) => None,
        }
    }

    fn as_list(&self) -> Option<&[SExpr]> {
        match self {
            SExpr::List(v) => Some(v.as_slice()),
            _ => None,
        }
    }
}

fn tokenize_sdf(src: &str) -> Result<Vec<String>, String> {
    let bytes = src.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'(' || b == b')' {
            tokens.push((b as char).to_string());
            i += 1;
            continue;
        }
        if b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if i >= bytes.len() {
                return Err("unterminated quoted string in SDF".into());
            }
            i += 1;
            tokens.push(src[start..i].to_string());
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'('
            && bytes[i] != b')'
        {
            i += 1;
        }
        tokens.push(src[start..i].to_string());
    }
    Ok(tokens)
}

fn parse_sexpr(tokens: &[String], pos: &mut usize) -> Result<SExpr, String> {
    let tok = tokens
        .get(*pos)
        .ok_or_else(|| "unexpected end of SDF input".to_string())?;
    if tok == "(" {
        *pos += 1;
        let mut items = Vec::new();
        while let Some(next) = tokens.get(*pos) {
            if next == ")" {
                *pos += 1;
                return Ok(SExpr::List(items));
            }
            items.push(parse_sexpr(tokens, pos)?);
        }
        Err("unclosed '(' in SDF".into())
    } else if tok == ")" {
        Err("unexpected ')' in SDF".into())
    } else if tok.starts_with('"') && tok.ends_with('"') && tok.len() >= 2 {
        *pos += 1;
        Ok(SExpr::Quoted(tok[1..tok.len() - 1].to_string()))
    } else {
        *pos += 1;
        Ok(SExpr::Atom(tok.clone()))
    }
}

fn parse_sdf_triplet(expr: &SExpr) -> Result<SdfTriplet, String> {
    let raw = match expr {
        SExpr::Atom(s) | SExpr::Quoted(s) => s.clone(),
        SExpr::List(items) => {
            if items.is_empty() {
                return Ok(SdfTriplet {
                    min: Some(0.0),
                    typ: Some(0.0),
                    max: Some(0.0),
                });
            }
            if items.len() == 1 {
                return parse_sdf_triplet(&items[0]);
            }
            // Join atomic tokens inside `(0.1 : 0.2 : 0.3)`
            let mut joined = String::new();
            for item in items {
                if let Some(s) = item.as_str() {
                    joined.push_str(s);
                }
            }
            joined
        }
    };
    let parts: Vec<&str> = raw.split(':').collect();
    let parse_opt = |s: &str| -> Result<Option<f64>, String> {
        let t = s.trim();
        if t.is_empty() {
            Ok(None)
        } else {
            t.parse::<f64>()
                .map(Some)
                .map_err(|_| format!("invalid SDF delay number '{t}'"))
        }
    };
    match parts.len() {
        1 => {
            let v = parse_opt(parts[0])?;
            Ok(SdfTriplet {
                min: v,
                typ: v,
                max: v,
            })
        }
        2 => Ok(SdfTriplet {
            min: parse_opt(parts[0])?,
            typ: parse_opt(parts[1])?,
            max: parse_opt(parts[1])?,
        }),
        3 => Ok(SdfTriplet {
            min: parse_opt(parts[0])?,
            typ: parse_opt(parts[1])?,
            max: parse_opt(parts[2])?,
        }),
        _ => Err(format!("invalid SDF triplet '{raw}'")),
    }
}

fn parse_timescale_ps(items: &[SExpr]) -> Result<f64, String> {
    // Accepts `(TIMESCALE 1ns)`, `(TIMESCALE 1 ps)`, `(TIMESCALE 100ps)`, `(TIMESCALE 1.0 ns)`
    let mut joined = String::new();
    for item in items {
        if let Some(s) = item.as_str() {
            joined.push_str(s.trim());
        }
    }
    let lower = joined.to_ascii_lowercase();
    let (num_str, unit_mult_ps) = if let Some(n) = lower.strip_suffix("fs") {
        (n, 0.001_f64)
    } else if let Some(n) = lower.strip_suffix("ps") {
        (n, 1.0_f64)
    } else if let Some(n) = lower.strip_suffix("ns") {
        (n, 1_000.0_f64)
    } else if let Some(n) = lower.strip_suffix("us") {
        (n, 1_000_000.0_f64)
    } else if let Some(n) = lower.strip_suffix("ms") {
        (n, 1_000_000_000.0_f64)
    } else if let Some(n) = lower.strip_suffix('s') {
        (n, 1_000_000_000_000.0_f64)
    } else {
        return Err(format!("unsupported SDF TIMESCALE '{joined}'"));
    };
    let mag: f64 = num_str
        .trim()
        .parse()
        .map_err(|_| format!("invalid SDF TIMESCALE magnitude '{num_str}'"))?;
    if !mag.is_finite() || mag <= 0.0 {
        return Err(format!("non-positive SDF TIMESCALE '{joined}'"));
    }
    Ok(mag * unit_mult_ps)
}

fn extract_pin_and_edge(expr: &SExpr) -> Result<(String, bool), String> {
    match expr {
        SExpr::Atom(s) | SExpr::Quoted(s) => Ok((s.clone(), true)),
        SExpr::List(items) if items.len() == 2 => {
            let edge = items[0]
                .as_str()
                .ok_or_else(|| "invalid edge specifier in SDF".to_string())?
                .to_ascii_lowercase();
            let pin = items[1]
                .as_str()
                .ok_or_else(|| "invalid pin in SDF edge specifier".to_string())?
                .to_string();
            let posedge = edge != "negedge";
            Ok((pin, posedge))
        }
        _ => Err("malformed SDF pin/edge specification".into()),
    }
}

/// Parse an IEEE 1497 Standard Delay Format (`SDF`) text file into an `SdfDatabase`.
pub fn parse_sdf(source: &str) -> Result<SdfDatabase, String> {
    let tokens = tokenize_sdf(source)?;
    if tokens.is_empty() {
        return Err("empty SDF input".into());
    }
    let mut pos = 0usize;
    let root = parse_sexpr(&tokens, &mut pos)?;
    let items = root
        .as_list()
        .ok_or_else(|| "SDF root must be a parenthesized (DELAYFILE ...) block".to_string())?;
    let head = items
        .first()
        .and_then(SExpr::as_str)
        .ok_or_else(|| "missing DELAYFILE header in SDF".to_string())?;
    if !head.eq_ignore_ascii_case("DELAYFILE") {
        return Err(format!("expected SDF root DELAYFILE, got '{head}'"));
    }

    let mut db = SdfDatabase {
        sdf_version: None,
        design: None,
        divider: '/',
        timescale_ps: 1_000.0, // IEEE 1497 default is 1ns if omitted
        iopaths: Vec::new(),
        interconnects: Vec::new(),
        timing_checks: Vec::new(),
    };

    for entry in items.iter().skip(1) {
        let Some(list) = entry.as_list() else {
            continue;
        };
        let Some(tag) = list.first().and_then(SExpr::as_str) else {
            continue;
        };
        match tag.to_ascii_uppercase().as_str() {
            "SDFVERSION" => {
                if let Some(v) = list.get(1).and_then(SExpr::as_str) {
                    db.sdf_version = Some(v.to_string());
                }
            }
            "DESIGN" => {
                if let Some(v) = list.get(1).and_then(SExpr::as_str) {
                    db.design = Some(v.to_string());
                }
            }
            "DIVIDER" => {
                if let Some(v) = list.get(1).and_then(SExpr::as_str) {
                    if let Some(ch) = v.chars().next() {
                        db.divider = ch;
                    }
                }
            }
            "TIMESCALE" => {
                db.timescale_ps = parse_timescale_ps(&list[1..])?;
            }
            "CELL" => {
                let mut instance = String::new();
                for sub in list.iter().skip(1) {
                    let Some(slist) = sub.as_list() else {
                        continue;
                    };
                    let Some(stag) = slist.first().and_then(SExpr::as_str) else {
                        continue;
                    };
                    match stag.to_ascii_uppercase().as_str() {
                        "INSTANCE" => {
                            if let Some(inst) = slist.get(1).and_then(SExpr::as_str) {
                                instance = inst.to_string();
                            }
                        }
                        "DELAY" => {
                            for dblock in slist.iter().skip(1) {
                                let Some(dlist) = dblock.as_list() else {
                                    continue;
                                };
                                let Some(dtag) = dlist.first().and_then(SExpr::as_str) else {
                                    continue;
                                };
                                let incremental = dtag.eq_ignore_ascii_case("INCREMENT");
                                if !incremental && !dtag.eq_ignore_ascii_case("ABSOLUTE") {
                                    continue;
                                }
                                for spec in dlist.iter().skip(1) {
                                    let Some(sp) = spec.as_list() else {
                                        continue;
                                    };
                                    let Some(sp_tag) = sp.first().and_then(SExpr::as_str) else {
                                        continue;
                                    };
                                    match sp_tag.to_ascii_uppercase().as_str() {
                                        "IOPATH" if sp.len() >= 4 => {
                                            let (from_pin, _) = extract_pin_and_edge(&sp[1])?;
                                            let (to_pin, _) = extract_pin_and_edge(&sp[2])?;
                                            let rise = parse_sdf_triplet(&sp[3])?;
                                            let fall = if sp.len() >= 5 {
                                                parse_sdf_triplet(&sp[4])?
                                            } else {
                                                rise
                                            };
                                            db.iopaths.push(SdfIoPath {
                                                instance: instance.clone(),
                                                from_pin,
                                                to_pin,
                                                rise,
                                                fall,
                                                incremental,
                                            });
                                        }
                                        "INTERCONNECT" if sp.len() >= 4 => {
                                            let from_pin = sp[1]
                                                .as_str()
                                                .ok_or("invalid INTERCONNECT source pin")?
                                                .to_string();
                                            let to_pin = sp[2]
                                                .as_str()
                                                .ok_or("invalid INTERCONNECT dest pin")?
                                                .to_string();
                                            let rise = parse_sdf_triplet(&sp[3])?;
                                            let fall = if sp.len() >= 5 {
                                                parse_sdf_triplet(&sp[4])?
                                            } else {
                                                rise
                                            };
                                            db.interconnects.push(SdfInterconnect {
                                                from_pin,
                                                to_pin,
                                                rise,
                                                fall,
                                                incremental,
                                            });
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        "TIMINGCHECK" => {
                            for chk in slist.iter().skip(1) {
                                let Some(clist) = chk.as_list() else {
                                    continue;
                                };
                                let Some(ctag) = clist.first().and_then(SExpr::as_str) else {
                                    continue;
                                };
                                match ctag.to_ascii_uppercase().as_str() {
                                    "SETUP" | "HOLD" | "RECOVERY" | "REMOVAL"
                                        if clist.len() >= 4 =>
                                    {
                                        let kind = match ctag.to_ascii_uppercase().as_str() {
                                            "SETUP" => TimingCheckKind::Setup,
                                            "HOLD" => TimingCheckKind::Hold,
                                            "RECOVERY" => TimingCheckKind::Recovery,
                                            _ => TimingCheckKind::Removal,
                                        };
                                        let (data_pin, _) = extract_pin_and_edge(&clist[1])?;
                                        let (ref_pin, ref_posedge) =
                                            extract_pin_and_edge(&clist[2])?;
                                        let limit = parse_sdf_triplet(&clist[3])?;
                                        db.timing_checks.push(SdfTimingCheck {
                                            instance: instance.clone(),
                                            kind,
                                            data_pin,
                                            ref_pin,
                                            ref_posedge,
                                            limit,
                                        });
                                    }
                                    "SETUPHOLD" if clist.len() >= 5 => {
                                        let (data_pin, _) = extract_pin_and_edge(&clist[1])?;
                                        let (ref_pin, ref_posedge) =
                                            extract_pin_and_edge(&clist[2])?;
                                        let setup_lim = parse_sdf_triplet(&clist[3])?;
                                        let hold_lim = parse_sdf_triplet(&clist[4])?;
                                        db.timing_checks.push(SdfTimingCheck {
                                            instance: instance.clone(),
                                            kind: TimingCheckKind::Setup,
                                            data_pin: data_pin.clone(),
                                            ref_pin: ref_pin.clone(),
                                            ref_posedge,
                                            limit: setup_lim,
                                        });
                                        db.timing_checks.push(SdfTimingCheck {
                                            instance: instance.clone(),
                                            kind: TimingCheckKind::Hold,
                                            data_pin,
                                            ref_pin,
                                            ref_posedge,
                                            limit: hold_lim,
                                        });
                                    }
                                    "WIDTH" if clist.len() >= 3 => {
                                        let (ref_pin, ref_posedge) =
                                            extract_pin_and_edge(&clist[1])?;
                                        let limit = parse_sdf_triplet(&clist[2])?;
                                        db.timing_checks.push(SdfTimingCheck {
                                            instance: instance.clone(),
                                            kind: TimingCheckKind::Width,
                                            data_pin: ref_pin.clone(),
                                            ref_pin,
                                            ref_posedge,
                                            limit,
                                        });
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    Ok(db)
}

// ============================================================================
// 2. Unified Simulation Netlist Representation (4-State & 7-State)
// ============================================================================

/// Primitive gate operation for `CompiledCycleSim` and `EventGateSim`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SimGateKind {
    Buf,
    Not,
    And,
    Nand,
    Or,
    Nor,
    Xor,
    Xnor,
    /// 2:1 multiplexer: `inputs = [sel, d0, d1]`.
    Mux2,
    /// Tri-state buffer (`bufif1`): `inputs = [data, enable]`, drives at `strong` strength.
    TriBuf {
        strong: bool,
    },
    /// Constant weak pull-up (`Weak1`) or pull-down (`Weak0`) keeper on a shared bus.
    Pull {
        high: bool,
    },
    /// Word-level 4-state adder: `inputs = [a, b]`.
    Add,
    /// Word-level 4-state subtractor: `inputs = [a, b]`.
    Sub,
    /// Constant vector driver.
    Const {
        value: Logic4Vec,
    },
    /// Positive- or negative-edge D flip-flop with optional async/sync reset.
    /// `inputs = [clk, d]` (plus optional `rst` as `inputs[2]`).
    Dff {
        posedge: bool,
        async_reset: bool,
        rst_active_high: bool,
        rst_val: Logic4Vec,
    },
}

/// One gate instance in a `SimNetlist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimGate {
    pub instance_name: String,
    pub kind: SimGateKind,
    /// Ordered input net names (`[a, b]`, `[sel, d0, d1]`, `[clk, d, (rst)]`, etc.).
    pub inputs: Vec<String>,
    /// Optional SDF pin names aligned with `inputs` (defaults to `"A"`, `"B"`, `"C"`, ...).
    #[serde(default)]
    pub input_pins: Vec<String>,
    pub output_net: String,
    /// Optional SDF output pin name (defaults to `"Y"` for comb, `"Q"` for DFF).
    #[serde(default)]
    pub output_pin: String,
    /// Default nominal gate propagation delay in picoseconds when no SDF overrides it.
    #[serde(default)]
    pub nominal_delay_ps: u64,
}

/// Net declaration in a `SimNetlist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimNetDecl {
    pub name: String,
    pub width: u8,
    pub is_input: bool,
    pub is_output: bool,
}

/// Runtime assertion specification evaluated on a signal after each update or clock edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimAssertionSpec {
    pub name: String,
    pub net: String,
    /// If `Some(v)`, asserts `net == v` whenever `trigger_net` (or every tick if `None`) fires.
    pub expected: Option<Logic4Vec>,
    /// If `true`, forbids any `X` or `Z` bit on `net` after `start_time_ps`.
    #[serde(default)]
    pub forbid_unknown: bool,
    #[serde(default)]
    pub start_time_ps: u64,
}

/// Recorded runtime assertion failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssertionFailure {
    pub name: String,
    pub net: String,
    pub time_ps: u64,
    pub observed: Logic4Vec,
    pub detail: String,
}

/// Recorded SDF `$setup` / `$hold` / `$recovery` / `$removal` timing-check violation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingCheckViolation {
    pub instance: String,
    pub kind: TimingCheckKind,
    pub data_pin: String,
    pub ref_pin: String,
    pub time_ps: u64,
    pub required_ps: u64,
    pub observed_ps: u64,
}

/// Recorded 7-state tri-state bus contention event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusContentionWarning {
    pub net: String,
    pub time_ps: u64,
    pub bit_index: u8,
    pub active_drivers: usize,
}

/// Complete gate/RTL simulation netlist consumable by both `CompiledCycleSim` and `EventGateSim`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimNetlist {
    pub module_name: String,
    pub nets: Vec<SimNetDecl>,
    pub gates: Vec<SimGate>,
}

impl SimNetlist {
    /// Convert a technology-mapped SKY130A / GF180MCU `MappedNetlist` (from `TODO V3-035`)
    /// directly into a 4-state `SimNetlist` for compiled cycle or SDF gate-level simulation.
    pub fn from_mapped_netlist(mapped: &MappedNetlist) -> Result<Self, String> {
        let mut net_set: BTreeSet<String> = BTreeSet::new();
        let mut inputs_set: BTreeSet<String> = BTreeSet::new();
        let mut outputs_set: BTreeSet<String> = BTreeSet::new();

        // Collect all nets referenced by cells and output drivers first so scalar vs bus ports
        // (`a[0]` vs `a[1]`) are detected accurately.
        for cell in &mapped.cells {
            net_set.insert(cell.output_net.clone());
            for n in cell.inputs.values() {
                net_set.insert(n.clone());
            }
            for n in cell.extra_outputs.values() {
                net_set.insert(n.clone());
            }
        }
        for (out_bit, driver_net) in &mapped.output_drivers {
            net_set.insert(out_bit.clone());
            net_set.insert(driver_net.clone());
        }

        let mut gates = Vec::new();
        net_set.insert("__CONST0__".into());
        net_set.insert("__CONST1__".into());
        gates.push(SimGate {
            instance_name: "__U_CONST0__".into(),
            kind: SimGateKind::Const {
                value: Logic4Vec::zero(1),
            },
            inputs: Vec::new(),
            input_pins: Vec::new(),
            output_net: "__CONST0__".into(),
            output_pin: "Y".into(),
            nominal_delay_ps: 0,
        });
        gates.push(SimGate {
            instance_name: "__U_CONST1__".into(),
            kind: SimGateKind::Const {
                value: Logic4Vec::ones(1),
            },
            inputs: Vec::new(),
            input_pins: Vec::new(),
            output_net: "__CONST1__".into(),
            output_pin: "Y".into(),
            nominal_delay_ps: 0,
        });

        // Register primary inputs and bridge 1-bit scalar names (`a` -> `a[0]`).
        let mut pi_names: BTreeSet<String> = BTreeSet::new();
        for (name, width_or_bit) in &mapped.primary_inputs {
            pi_names.insert(name.clone());
            let count = (*width_or_bit).max(1);
            for b in 0..count {
                let bit_net = format!("{name}[{b}]");
                net_set.insert(bit_net.clone());
                inputs_set.insert(bit_net);
            }
        }
        for name in &pi_names {
            let b0 = format!("{name}[0]");
            let b1 = format!("{name}[1]");
            if !net_set.contains(&b1) {
                net_set.insert(name.clone());
                inputs_set.insert(name.clone());
                if net_set.contains(&b0) {
                    gates.push(SimGate {
                        instance_name: format!("__INBUF_{name}"),
                        kind: SimGateKind::Buf,
                        inputs: vec![name.clone()],
                        input_pins: vec!["A".into()],
                        output_net: b0,
                        output_pin: "Y".into(),
                        nominal_delay_ps: 0,
                    });
                }
            }
        }

        let mut aux_id = 0usize;
        let mut fresh_net = |prefix: &str, nets: &mut BTreeSet<String>| -> String {
            aux_id += 1;
            let n = format!("__sim_{prefix}_{aux_id}");
            nets.insert(n.clone());
            n
        };

        for cell in &mapped.cells {
            let ct = cell.cell_type.to_ascii_lowercase();
            if cell.is_sequential {
                let clk = cell
                    .inputs
                    .get("CLK")
                    .or_else(|| cell.inputs.get("CK"))
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "sequential cell '{}' missing CLK/CK pin",
                            cell.instance_name
                        )
                    })?;
                let d = cell.inputs.get("D").cloned().ok_or_else(|| {
                    format!("sequential cell '{}' missing D pin", cell.instance_name)
                })?;
                let mut in_nets = vec![clk, d];
                let mut in_pins = vec!["CLK".to_string(), "D".to_string()];
                let (async_reset, rst_active_high, rst_val) =
                    if let Some(rstn) = cell.inputs.get("RESET_B") {
                        in_nets.push(rstn.clone());
                        in_pins.push("RESET_B".into());
                        (true, false, Logic4Vec::zero(1))
                    } else if let Some(rstn) = cell.inputs.get("RN") {
                        in_nets.push(rstn.clone());
                        in_pins.push("RN".into());
                        (true, false, Logic4Vec::zero(1))
                    } else if let Some(rst) = cell.inputs.get("RESET") {
                        in_nets.push(rst.clone());
                        in_pins.push("RESET".into());
                        (true, true, Logic4Vec::zero(1))
                    } else if let Some(setn) = cell.inputs.get("SET_B") {
                        in_nets.push(setn.clone());
                        in_pins.push("SET_B".into());
                        (true, false, Logic4Vec::ones(1))
                    } else if let Some(setn) = cell.inputs.get("SN") {
                        in_nets.push(setn.clone());
                        in_pins.push("SN".into());
                        (true, false, Logic4Vec::ones(1))
                    } else if let Some(set) = cell.inputs.get("SET") {
                        in_nets.push(set.clone());
                        in_pins.push("SET".into());
                        (true, true, Logic4Vec::ones(1))
                    } else {
                        let init_one = ct.contains("dfstp") || ct.contains("dffsnq");
                        (
                            false,
                            true,
                            if init_one {
                                Logic4Vec::ones(1)
                            } else {
                                Logic4Vec::zero(1)
                            },
                        )
                    };
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::Dff {
                        posedge: true,
                        async_reset,
                        rst_active_high,
                        rst_val,
                    },
                    inputs: in_nets,
                    input_pins: in_pins,
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 85,
                });
                continue;
            }

            let ordered_pins: Vec<(String, String)> = cell
                .inputs
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let in_pins: Vec<String> = ordered_pins.iter().map(|(k, _)| k.clone()).collect();
            let in_nets: Vec<String> = ordered_pins.iter().map(|(_, v)| v.clone()).collect();
            let get_pin = |names: &[&str], idx: usize| -> String {
                for &k in names {
                    if let Some(v) = cell.inputs.get(k) {
                        return v.clone();
                    }
                }
                in_nets
                    .get(idx)
                    .cloned()
                    .unwrap_or_else(|| "__CONST0__".into())
            };

            // Decompose compound SKY130A / GF180MCU combinational cells into 4-state primitives
            if ct.contains("a22oi") || ct.contains("aoi22") {
                let a1 = get_pin(&["A1"], 0);
                let a2 = get_pin(&["A2"], 1);
                let b1 = get_pin(&["B1"], 2);
                let b2 = get_pin(&["B2"], 3);
                let t1 = fresh_net("a22_a", &mut net_set);
                let t2 = fresh_net("a22_b", &mut net_set);
                gates.push(SimGate {
                    instance_name: format!("{}_and1", cell.instance_name),
                    kind: SimGateKind::And,
                    inputs: vec![a1, a2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: t1.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: format!("{}_and2", cell.instance_name),
                    kind: SimGateKind::And,
                    inputs: vec![b1, b2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: t2.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::Nor,
                    inputs: vec![t1, t2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 50,
                });
                continue;
            }
            if ct.contains("o22ai") || ct.contains("oai22") {
                let a1 = get_pin(&["A1"], 0);
                let a2 = get_pin(&["A2"], 1);
                let b1 = get_pin(&["B1"], 2);
                let b2 = get_pin(&["B2"], 3);
                let t1 = fresh_net("o22_a", &mut net_set);
                let t2 = fresh_net("o22_b", &mut net_set);
                gates.push(SimGate {
                    instance_name: format!("{}_or1", cell.instance_name),
                    kind: SimGateKind::Or,
                    inputs: vec![a1, a2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: t1.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: format!("{}_or2", cell.instance_name),
                    kind: SimGateKind::Or,
                    inputs: vec![b1, b2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: t2.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::Nand,
                    inputs: vec![t1, t2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 50,
                });
                continue;
            }
            if ct.contains("a21oi") || ct.contains("aoi21") {
                let a1 = get_pin(&["A1"], 0);
                let a2 = get_pin(&["A2"], 1);
                let b1 = get_pin(&["B1", "B"], 2);
                let t1 = fresh_net("a21_a", &mut net_set);
                gates.push(SimGate {
                    instance_name: format!("{}_and", cell.instance_name),
                    kind: SimGateKind::And,
                    inputs: vec![a1, a2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: t1.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::Nor,
                    inputs: vec![t1, b1],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 45,
                });
                continue;
            }
            if ct.contains("a21o") {
                let a1 = get_pin(&["A1"], 0);
                let a2 = get_pin(&["A2"], 1);
                let b1 = get_pin(&["B1", "B"], 2);
                let t1 = fresh_net("a21o_a", &mut net_set);
                gates.push(SimGate {
                    instance_name: format!("{}_and", cell.instance_name),
                    kind: SimGateKind::And,
                    inputs: vec![a1, a2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: t1.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::Or,
                    inputs: vec![t1, b1],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 45,
                });
                continue;
            }
            if ct.contains("o21ai") || ct.contains("oai21") {
                let a1 = get_pin(&["A1"], 0);
                let a2 = get_pin(&["A2"], 1);
                let b1 = get_pin(&["B1", "B"], 2);
                let t1 = fresh_net("o21_o", &mut net_set);
                gates.push(SimGate {
                    instance_name: format!("{}_or", cell.instance_name),
                    kind: SimGateKind::Or,
                    inputs: vec![a1, a2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: t1.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::Nand,
                    inputs: vec![t1, b1],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 45,
                });
                continue;
            }
            if ct.contains("o21a") {
                let a1 = get_pin(&["A1"], 0);
                let a2 = get_pin(&["A2"], 1);
                let b1 = get_pin(&["B1", "B"], 2);
                let t1 = fresh_net("o21a_o", &mut net_set);
                gates.push(SimGate {
                    instance_name: format!("{}_or", cell.instance_name),
                    kind: SimGateKind::Or,
                    inputs: vec![a1, a2],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: t1.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::And,
                    inputs: vec![t1, b1],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 45,
                });
                continue;
            }
            if ct.contains("maj3") {
                let a = get_pin(&["A"], 0);
                let b = get_pin(&["B"], 1);
                let c = get_pin(&["C"], 2);
                let ab = fresh_net("maj_ab", &mut net_set);
                let ac = fresh_net("maj_ac", &mut net_set);
                let bc = fresh_net("maj_bc", &mut net_set);
                gates.push(SimGate {
                    instance_name: format!("{}_ab", cell.instance_name),
                    kind: SimGateKind::And,
                    inputs: vec![a.clone(), b.clone()],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: ab.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: format!("{}_ac", cell.instance_name),
                    kind: SimGateKind::And,
                    inputs: vec![a, c.clone()],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: ac.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: format!("{}_bc", cell.instance_name),
                    kind: SimGateKind::And,
                    inputs: vec![b, c],
                    input_pins: vec!["A".into(), "B".into()],
                    output_net: bc.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::Or,
                    inputs: vec![ab, ac, bc],
                    input_pins: vec!["A".into(), "B".into(), "C".into()],
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 55,
                });
                continue;
            }
            if ct.contains("__ha_") || ct.ends_with("_ha") {
                let a = get_pin(&["A"], 0);
                let b = get_pin(&["B"], 1);
                let (sum_net, cout_net) = if cell.output_pin.eq_ignore_ascii_case("COUT")
                    || cell.output_pin.eq_ignore_ascii_case("CO")
                {
                    (
                        cell.extra_outputs
                            .get("SUM")
                            .or(cell.extra_outputs.get("S"))
                            .cloned(),
                        Some(cell.output_net.clone()),
                    )
                } else {
                    (
                        Some(cell.output_net.clone()),
                        cell.extra_outputs
                            .get("COUT")
                            .or(cell.extra_outputs.get("CO"))
                            .cloned(),
                    )
                };
                if let Some(sn) = sum_net {
                    gates.push(SimGate {
                        instance_name: format!("{}_sum", cell.instance_name),
                        kind: SimGateKind::Xor,
                        inputs: vec![a.clone(), b.clone()],
                        input_pins: vec!["A".into(), "B".into()],
                        output_net: sn,
                        output_pin: "SUM".into(),
                        nominal_delay_ps: 55,
                    });
                }
                if let Some(cn) = cout_net {
                    gates.push(SimGate {
                        instance_name: format!("{}_cout", cell.instance_name),
                        kind: SimGateKind::And,
                        inputs: vec![a, b],
                        input_pins: vec!["A".into(), "B".into()],
                        output_net: cn,
                        output_pin: "COUT".into(),
                        nominal_delay_ps: 50,
                    });
                }
                continue;
            }
            if ct.contains("__fa_") || ct.ends_with("_fa") {
                let a = get_pin(&["A"], 0);
                let b = get_pin(&["B"], 1);
                let cin = get_pin(&["CIN", "CI"], 2);
                let (sum_net, cout_net) = if cell.output_pin.eq_ignore_ascii_case("COUT")
                    || cell.output_pin.eq_ignore_ascii_case("CO")
                {
                    (
                        cell.extra_outputs
                            .get("SUM")
                            .or(cell.extra_outputs.get("S"))
                            .cloned(),
                        Some(cell.output_net.clone()),
                    )
                } else {
                    (
                        Some(cell.output_net.clone()),
                        cell.extra_outputs
                            .get("COUT")
                            .or(cell.extra_outputs.get("CO"))
                            .cloned(),
                    )
                };
                if let Some(sn) = sum_net {
                    gates.push(SimGate {
                        instance_name: format!("{}_sum", cell.instance_name),
                        kind: SimGateKind::Xor,
                        inputs: vec![a.clone(), b.clone(), cin.clone()],
                        input_pins: vec!["A".into(), "B".into(), "CIN".into()],
                        output_net: sn,
                        output_pin: "SUM".into(),
                        nominal_delay_ps: 75,
                    });
                }
                if let Some(cn) = cout_net {
                    let ab = fresh_net("fa_ab", &mut net_set);
                    let ac = fresh_net("fa_ac", &mut net_set);
                    let bc = fresh_net("fa_bc", &mut net_set);
                    gates.push(SimGate {
                        instance_name: format!("{}_ab", cell.instance_name),
                        kind: SimGateKind::And,
                        inputs: vec![a.clone(), b.clone()],
                        input_pins: vec!["A".into(), "B".into()],
                        output_net: ab.clone(),
                        output_pin: "Y".into(),
                        nominal_delay_ps: 0,
                    });
                    gates.push(SimGate {
                        instance_name: format!("{}_ac", cell.instance_name),
                        kind: SimGateKind::And,
                        inputs: vec![a, cin.clone()],
                        input_pins: vec!["A".into(), "B".into()],
                        output_net: ac.clone(),
                        output_pin: "Y".into(),
                        nominal_delay_ps: 0,
                    });
                    gates.push(SimGate {
                        instance_name: format!("{}_bc", cell.instance_name),
                        kind: SimGateKind::And,
                        inputs: vec![b, cin],
                        input_pins: vec!["A".into(), "B".into()],
                        output_net: bc.clone(),
                        output_pin: "Y".into(),
                        nominal_delay_ps: 0,
                    });
                    gates.push(SimGate {
                        instance_name: format!("{}_cout", cell.instance_name),
                        kind: SimGateKind::Or,
                        inputs: vec![ab, ac, bc],
                        input_pins: vec!["A".into(), "B".into(), "C".into()],
                        output_net: cn,
                        output_pin: "COUT".into(),
                        nominal_delay_ps: 70,
                    });
                }
                continue;
            }
            if ct.contains("mux2") {
                let s = get_pin(&["S"], 2);
                let a0 = get_pin(&["A0", "I0"], 0);
                let a1 = get_pin(&["A1", "I1"], 1);
                gates.push(SimGate {
                    instance_name: cell.instance_name.clone(),
                    kind: SimGateKind::Mux2,
                    inputs: vec![s, a0, a1],
                    input_pins: vec!["S".into(), "A0".into(), "A1".into()],
                    output_net: cell.output_net.clone(),
                    output_pin: cell.output_pin.clone(),
                    nominal_delay_ps: 55,
                });
                continue;
            }

            let kind = if ct.contains("inv") {
                SimGateKind::Not
            } else if ct.contains("buf") || ct.contains("clkbuf") {
                SimGateKind::Buf
            } else if ct.contains("xnor") {
                SimGateKind::Xnor
            } else if ct.contains("xor") {
                SimGateKind::Xor
            } else if ct.contains("nand") {
                SimGateKind::Nand
            } else if ct.contains("and") {
                SimGateKind::And
            } else if ct.contains("nor") {
                SimGateKind::Nor
            } else if ct.contains("or") {
                SimGateKind::Or
            } else {
                SimGateKind::Buf
            };

            gates.push(SimGate {
                instance_name: cell.instance_name.clone(),
                kind,
                inputs: in_nets,
                input_pins: in_pins,
                output_net: cell.output_net.clone(),
                output_pin: cell.output_pin.clone(),
                nominal_delay_ps: 40,
            });
        }

        // Bind primary output drivers and bridge 1-bit scalar outputs (`y[0]` -> `y`).
        for (out_bit, driver_net) in &mapped.output_drivers {
            outputs_set.insert(out_bit.clone());
            if out_bit != driver_net {
                gates.push(SimGate {
                    instance_name: format!("__OUTBUF_{out_bit}"),
                    kind: SimGateKind::Buf,
                    inputs: vec![driver_net.clone()],
                    input_pins: vec!["A".into()],
                    output_net: out_bit.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
            }
        }
        let mut po_names: BTreeSet<String> = BTreeSet::new();
        for (name, _) in &mapped.primary_outputs {
            po_names.insert(name.clone());
        }
        for name in &po_names {
            let b0 = format!("{name}[0]");
            let b1 = format!("{name}[1]");
            if !net_set.contains(&b1)
                && net_set.contains(&b0)
                && !mapped.output_drivers.contains_key(name)
            {
                net_set.insert(name.clone());
                outputs_set.insert(name.clone());
                gates.push(SimGate {
                    instance_name: format!("__OUTALIAS_{name}"),
                    kind: SimGateKind::Buf,
                    inputs: vec![b0],
                    input_pins: vec!["A".into()],
                    output_net: name.clone(),
                    output_pin: "Y".into(),
                    nominal_delay_ps: 0,
                });
            }
        }

        let nets: Vec<SimNetDecl> = net_set
            .into_iter()
            .map(|name| SimNetDecl {
                is_input: inputs_set.contains(&name),
                is_output: outputs_set.contains(&name),
                name,
                width: 1,
            })
            .collect();

        Ok(Self {
            module_name: mapped.module_name.clone(),
            nets,
            gates,
        })
    }
}
fn eval_comb_gate(kind: &SimGateKind, args: &[Logic4Vec], out_width: u8) -> Logic4Vec {
    match kind {
        SimGateKind::Const { value } => *value,
        SimGateKind::Buf => {
            let a = args
                .first()
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            Logic4Vec::from_raw(out_width, a.val | a.unk, a.unk)
        }
        SimGateKind::Not => {
            let a = args
                .first()
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            Logic4Vec::from_raw(out_width, a.val, a.unk).bit_not()
        }
        SimGateKind::And => args
            .iter()
            .copied()
            .reduce(Logic4Vec::bit_and)
            .unwrap_or_else(|| Logic4Vec::ones(out_width)),
        SimGateKind::Nand => args
            .iter()
            .copied()
            .reduce(Logic4Vec::bit_and)
            .unwrap_or_else(|| Logic4Vec::ones(out_width))
            .bit_not(),
        SimGateKind::Or => args
            .iter()
            .copied()
            .reduce(Logic4Vec::bit_or)
            .unwrap_or_else(|| Logic4Vec::zero(out_width)),
        SimGateKind::Nor => args
            .iter()
            .copied()
            .reduce(Logic4Vec::bit_or)
            .unwrap_or_else(|| Logic4Vec::zero(out_width))
            .bit_not(),
        SimGateKind::Xor => args
            .iter()
            .copied()
            .reduce(Logic4Vec::bit_xor)
            .unwrap_or_else(|| Logic4Vec::zero(out_width)),
        SimGateKind::Xnor => args
            .iter()
            .copied()
            .reduce(Logic4Vec::bit_xor)
            .unwrap_or_else(|| Logic4Vec::zero(out_width))
            .bit_not(),
        SimGateKind::Mux2 => {
            let sel = args.first().map(|v| v.bit(0)).unwrap_or(Bit4::X);
            let d0 = args
                .get(1)
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            let d1 = args
                .get(2)
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            Logic4Vec::mux2(sel, d0, d1)
        }
        SimGateKind::TriBuf { .. } => {
            let data = args
                .first()
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            let en = args.get(1).map(|v| v.bit(0)).unwrap_or(Bit4::X);
            data.tristate_buf(en)
        }
        SimGateKind::Pull { high } => {
            if *high {
                Logic4Vec::ones(out_width)
            } else {
                Logic4Vec::zero(out_width)
            }
        }
        SimGateKind::Add => {
            let a = args
                .first()
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            let b = args
                .get(1)
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            a.add(b)
        }
        SimGateKind::Sub => {
            let a = args
                .first()
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            let b = args
                .get(1)
                .copied()
                .unwrap_or_else(|| Logic4Vec::all_x(out_width));
            a.sub(b)
        }
        SimGateKind::Dff { .. } => Logic4Vec::all_x(out_width),
    }
}

fn gate_drive_is_strong(kind: &SimGateKind) -> bool {
    match kind {
        SimGateKind::TriBuf { strong } => *strong,
        SimGateKind::Pull { .. } => false,
        _ => true,
    }
}

// ============================================================================
// 3. Streaming VCD Writer & Block-Compressed FST Waveform Codec
// ============================================================================

/// Encode an integer signal index into a compact printable VCD identifier (`!`..`~`).
fn vcd_id_code(mut idx: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push((33u8 + (idx % 94) as u8) as char);
        idx /= 94;
        if idx == 0 {
            break;
        }
        idx -= 1;
    }
    out.into_iter().collect()
}

/// Streaming IEEE 1364 Value Change Dump (`VCD`) writer + structured trace recorder.
#[derive(Debug, Clone)]
pub struct VcdStreamWriter {
    pub scope: String,
    pub signal_names: Vec<String>,
    pub signal_widths: Vec<u8>,
    id_codes: Vec<String>,
    last_values: Vec<Option<Logic4Vec>>,
    current_time_ps: Option<u64>,
    body: String,
    /// Structured transitions `(time_ps, signal_idx, value)` for FST export & parity diffing.
    pub transitions: Vec<(u64, u32, Logic4Vec)>,
}

impl VcdStreamWriter {
    #[must_use]
    pub fn new(scope: impl Into<String>, signals: &[(String, u8)]) -> Self {
        let mut signal_names = Vec::with_capacity(signals.len());
        let mut signal_widths = Vec::with_capacity(signals.len());
        let mut id_codes = Vec::with_capacity(signals.len());
        for (i, (name, w)) in signals.iter().enumerate() {
            signal_names.push(name.clone());
            signal_widths.push((*w).clamp(1, 64));
            id_codes.push(vcd_id_code(i));
        }
        Self {
            scope: scope.into(),
            signal_names,
            signal_widths,
            id_codes,
            last_values: vec![None; signals.len()],
            current_time_ps: None,
            body: String::new(),
            transitions: Vec::new(),
        }
    }

    /// Record a signal change at `time_ps` (deduplicated against last emitted value).
    pub fn record(&mut self, time_ps: u64, sig_idx: usize, value: Logic4Vec) {
        if sig_idx >= self.last_values.len() {
            return;
        }
        if self.last_values[sig_idx] == Some(value) {
            return;
        }
        self.last_values[sig_idx] = Some(value);
        if self.current_time_ps != Some(time_ps) {
            self.body.push('#');
            self.body.push_str(&time_ps.to_string());
            self.body.push('\n');
            self.current_time_ps = Some(time_ps);
        }
        let code = &self.id_codes[sig_idx];
        if self.signal_widths[sig_idx] == 1 {
            self.body.push(value.bit(0).to_char());
            self.body.push_str(code);
            self.body.push('\n');
        } else {
            self.body.push('b');
            self.body.push_str(&value.to_vcd_string());
            self.body.push(' ');
            self.body.push_str(code);
            self.body.push('\n');
        }
        self.transitions.push((time_ps, sig_idx as u32, value));
    }

    /// Finalize into a complete deterministic IEEE 1364 VCD text document.
    #[must_use]
    pub fn finish_vcd(&self) -> String {
        let mut out = String::with_capacity(self.body.len() + self.signal_names.len() * 48 + 256);
        out.push_str("$version ep-logic compiled_sim V3-037 $end\n");
        out.push_str("$timescale 1ps $end\n");
        out.push_str(&format!("$scope module {} $end\n", self.scope));
        for (i, name) in self.signal_names.iter().enumerate() {
            out.push_str(&format!(
                "$var wire {} {} {} $end\n",
                self.signal_widths[i], self.id_codes[i], name
            ));
        }
        out.push_str("$upscope $end\n");
        out.push_str("$enddefinitions $end\n");
        out.push_str(&self.body);
        out
    }

    /// Encode the recorded waveform into a compressed FST binary stream.
    #[must_use]
    pub fn finish_fst(&self) -> Vec<u8> {
        encode_fst(
            &self.scope,
            &self.signal_names,
            &self.signal_widths,
            &self.transitions,
        )
    }
}

/// Decoded FST waveform payload returned by `decode_fst`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FstWaveform {
    pub scope: String,
    pub signal_names: Vec<String>,
    pub signal_widths: Vec<u8>,
    pub transitions: Vec<(u64, u32, Logic4Vec)>,
}

const FST_MAGIC: &[u8; 4] = b"EPFS";
const FST_BL_HEADER: u8 = 0;
const FST_BL_VCDATA: u8 = 1;
const FST_BL_GEOM: u8 = 3;
const FST_BL_HIER: u8 = 4;

fn write_varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if v == 0 {
            break;
        }
    }
}

fn read_varint(data: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        let b = *data.get(*pos).ok_or("truncated varint in FST stream")?;
        *pos += 1;
        result |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err("varint overflow in FST stream".into());
        }
    }
}

/// Pure-Rust LZ77/RLE block compressor (token byte: `0x00..=0x7F` = literal run len+1,
/// `0x80..=0xFF` = backreference match len = `(tag - 0x80) + 3`, followed by u16 offset).
fn compress_block(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() / 2 + 16);
    let mut i = 0usize;
    let mut lit_start = 0usize;

    let flush_literals = |out: &mut Vec<u8>, src: &[u8], mut start: usize, end: usize| {
        while start < end {
            let chunk = (end - start).min(128);
            out.push((chunk - 1) as u8);
            out.extend_from_slice(&src[start..start + chunk]);
            start += chunk;
        }
    };

    while i < input.len() {
        let mut best_len = 0usize;
        let mut best_off = 0usize;
        if i + 3 <= input.len() {
            let win_start = i.saturating_sub(4095);
            let max_len = (input.len() - i).min(130);
            let b0 = input[i];
            let b1 = input[i + 1];
            let b2 = input[i + 2];
            let mut j = i;
            let mut probes = 0usize;
            while j > win_start && probes < 64 {
                j -= 1;
                if input[j] == b0 && input[j + 1] == b1 && input[j + 2] == b2 {
                    probes += 1;
                    let mut len = 3usize;
                    while len < max_len && input[j + len] == input[i + len] {
                        len += 1;
                    }
                    if len > best_len {
                        best_len = len;
                        best_off = i - j;
                        if best_len == max_len {
                            break;
                        }
                    }
                }
            }
        }

        if best_len >= 4 {
            flush_literals(&mut out, input, lit_start, i);
            out.push(0x80 | ((best_len - 3) as u8));
            out.extend_from_slice(&(best_off as u16).to_be_bytes());
            i += best_len;
            lit_start = i;
        } else {
            i += 1;
        }
    }
    flush_literals(&mut out, input, lit_start, input.len());
    out
}

fn decompress_block(input: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected_len);
    let mut pos = 0usize;
    while pos < input.len() {
        let tag = input[pos];
        pos += 1;
        if (tag & 0x80) == 0 {
            let lit_len = usize::from(tag) + 1;
            if pos + lit_len > input.len() {
                return Err("truncated literal run in FST block".into());
            }
            out.extend_from_slice(&input[pos..pos + lit_len]);
            pos += lit_len;
        } else {
            let match_len = usize::from(tag & 0x7F) + 3;
            if pos + 2 > input.len() {
                return Err("truncated backreference in FST block".into());
            }
            let off = usize::from(u16::from_be_bytes([input[pos], input[pos + 1]]));
            pos += 2;
            if off == 0 || off > out.len() {
                return Err("invalid LZ77 offset in FST block".into());
            }
            for _ in 0..match_len {
                let b = out[out.len() - off];
                out.push(b);
            }
        }
    }
    if out.len() != expected_len {
        return Err(format!(
            "FST block length mismatch: decompressed {} != expected {expected_len}",
            out.len()
        ));
    }
    Ok(out)
}

fn push_tlv_block(block_type: u8, payload: &[u8], out: &mut Vec<u8>) {
    out.push(block_type);
    out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    out.extend_from_slice(payload);
}

/// Encode digital waveform transitions into an FST-structured compressed binary blob
/// (`Header` + `Geometry` + `Hierarchy` + LZ77/varint-compressed `ValueChange` TLV blocks).
#[must_use]
pub fn encode_fst(
    scope: &str,
    signal_names: &[String],
    signal_widths: &[u8],
    transitions: &[(u64, u32, Logic4Vec)],
) -> Vec<u8> {
    let mut out = Vec::new();
    let start_t = transitions.first().map(|t| t.0).unwrap_or(0);
    let end_t = transitions.last().map(|t| t.0).unwrap_or(0);

    // 1. Header block
    let mut hdr = Vec::new();
    hdr.extend_from_slice(FST_MAGIC);
    hdr.extend_from_slice(&start_t.to_be_bytes());
    hdr.extend_from_slice(&end_t.to_be_bytes());
    hdr.extend_from_slice(&std::f64::consts::E.to_ne_bytes());
    hdr.push(244u8); // timescale exponent = 10^-12 (1 ps, signed -12)
    write_varint(signal_names.len() as u64, &mut hdr);
    write_varint(transitions.len() as u64, &mut hdr);
    push_tlv_block(FST_BL_HEADER, &hdr, &mut out);

    // 2. Geometry block (signal bit widths)
    let mut geom = Vec::new();
    write_varint(signal_widths.len() as u64, &mut geom);
    for &w in signal_widths {
        write_varint(u64::from(w), &mut geom);
    }
    push_tlv_block(FST_BL_GEOM, &geom, &mut out);

    // 3. Hierarchy block (scope + signal names)
    let mut hier = Vec::new();
    write_varint(scope.len() as u64, &mut hier);
    hier.extend_from_slice(scope.as_bytes());
    write_varint(signal_names.len() as u64, &mut hier);
    for name in signal_names {
        write_varint(name.len() as u64, &mut hier);
        hier.extend_from_slice(name.as_bytes());
    }
    push_tlv_block(FST_BL_HIER, &hier, &mut out);

    // 4. Value-change block (varint delta-encoded timestamps + compact val/unk + LZ77 block compression)
    let mut raw_vc = Vec::new();
    let mut prev_t = 0u64;
    for &(t, sig_idx, val) in transitions {
        let dt = t.saturating_sub(prev_t);
        prev_t = t;
        write_varint(dt, &mut raw_vc);
        write_varint(u64::from(sig_idx), &mut raw_vc);
        write_varint(val.val, &mut raw_vc);
        write_varint(val.unk, &mut raw_vc);
    }
    let comp_vc = compress_block(&raw_vc);
    let mut vc_payload = Vec::with_capacity(comp_vc.len() + 16);
    write_varint(raw_vc.len() as u64, &mut vc_payload);
    vc_payload.extend_from_slice(&comp_vc);
    push_tlv_block(FST_BL_VCDATA, &vc_payload, &mut out);

    out
}

/// Decode a compressed FST binary stream back into exact signals and `(time_ps, signal_idx, Logic4Vec)` events.
pub fn decode_fst(bytes: &[u8]) -> Result<FstWaveform, String> {
    let mut pos = 0usize;
    let mut scope = String::new();
    let mut signal_names = Vec::new();
    let mut signal_widths = Vec::new();
    let mut transitions = Vec::new();
    let mut expected_vc_count = 0usize;
    let mut saw_header = false;

    while pos < bytes.len() {
        if pos + 9 > bytes.len() {
            return Err("truncated FST block header".into());
        }
        let btype = bytes[pos];
        pos += 1;
        let len = u64::from_be_bytes(bytes[pos..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if pos + len > bytes.len() {
            return Err("truncated FST block payload".into());
        }
        let payload = &bytes[pos..pos + len];
        pos += len;

        let mut p = 0usize;
        match btype {
            FST_BL_HEADER => {
                if payload.len() < 29 || &payload[0..4] != FST_MAGIC {
                    return Err("invalid FST header magic".into());
                }
                p = 29; // magic(4) + start(8) + end(8) + endian_e(8) + timescale(1)
                let _num_vars = read_varint(payload, &mut p)?;
                expected_vc_count = read_varint(payload, &mut p)? as usize;
                saw_header = true;
            }
            FST_BL_GEOM => {
                let n = read_varint(payload, &mut p)? as usize;
                signal_widths.reserve(n);
                for _ in 0..n {
                    signal_widths.push(read_varint(payload, &mut p)? as u8);
                }
            }
            FST_BL_HIER => {
                let slen = read_varint(payload, &mut p)? as usize;
                if p + slen > payload.len() {
                    return Err("truncated FST scope name".into());
                }
                scope = String::from_utf8(payload[p..p + slen].to_vec())
                    .map_err(|_| "non-UTF8 scope in FST")?;
                p += slen;
                let n = read_varint(payload, &mut p)? as usize;
                signal_names.reserve(n);
                for _ in 0..n {
                    let nlen = read_varint(payload, &mut p)? as usize;
                    if p + nlen > payload.len() {
                        return Err("truncated FST signal name".into());
                    }
                    let nm = String::from_utf8(payload[p..p + nlen].to_vec())
                        .map_err(|_| "non-UTF8 signal name in FST")?;
                    p += nlen;
                    signal_names.push(nm);
                }
            }
            FST_BL_VCDATA => {
                let raw_len = read_varint(payload, &mut p)? as usize;
                let raw = decompress_block(&payload[p..], raw_len)?;
                let mut rp = 0usize;
                let mut cur_t = 0u64;
                transitions.reserve(expected_vc_count);
                while rp < raw.len() {
                    let dt = read_varint(&raw, &mut rp)?;
                    cur_t = cur_t.saturating_add(dt);
                    let sig_idx = read_varint(&raw, &mut rp)? as u32;
                    let val = read_varint(&raw, &mut rp)?;
                    let unk = read_varint(&raw, &mut rp)?;
                    let width = signal_widths.get(sig_idx as usize).copied().unwrap_or(1);
                    transitions.push((cur_t, sig_idx, Logic4Vec::from_raw(width, val, unk)));
                }
            }
            _ => {}
        }
    }

    if !saw_header {
        return Err("missing FST header block".into());
    }
    Ok(FstWaveform {
        scope,
        signal_names,
        signal_widths,
        transitions,
    })
}

// ============================================================================
// 4. Compiled High-Speed Levelized Cycle Simulator (`CompiledCycleSim`)
// ============================================================================

#[derive(Debug, Clone)]
enum CompiledInstr {
    Comb {
        kind: SimGateKind,
        inputs: Vec<usize>,
        out_net: usize,
        out_width: u8,
    },
    /// Multi-driver shared 7-state bus resolver writing to `out_net`.
    BusResolve {
        drivers: Vec<(SimGateKind, Vec<usize>, bool)>,
        out_net: usize,
        out_width: u8,
    },
}

#[derive(Debug, Clone)]
struct CompiledDff {
    clk_net: usize,
    d_net: usize,
    rst_net: Option<usize>,
    out_net: usize,
    out_width: u8,
    posedge: bool,
    async_reset: bool,
    rst_active_high: bool,
    rst_val: Logic4Vec,
}

/// Levelized compiled-code synchronous cycle simulator operating on flat `Vec<Logic4Vec>`.
#[derive(Debug, Clone)]
pub struct CompiledCycleSim {
    pub module_name: String,
    pub net_names: Vec<String>,
    pub net_widths: Vec<u8>,
    net_index: HashMap<String, usize>,
    state: Vec<Logic4Vec>,
    prev_state: Vec<Logic4Vec>,
    comb_program: Vec<CompiledInstr>,
    dffs: Vec<CompiledDff>,
    pub total_gate_evals: u64,
    pub contentions: Vec<BusContentionWarning>,
    pub assertion_failures: Vec<AssertionFailure>,
    assertions: Vec<(SimAssertionSpec, usize)>,
    pub vcd: VcdStreamWriter,
}

impl CompiledCycleSim {
    /// Compile a `SimNetlist` into a topologically levelized instruction array.
    pub fn compile(netlist: &SimNetlist) -> Result<Self, String> {
        let mut net_names = Vec::new();
        let mut net_widths = Vec::new();
        let mut net_index = HashMap::new();

        for decl in &netlist.nets {
            if !net_index.contains_key(&decl.name) {
                let idx = net_names.len();
                net_index.insert(decl.name.clone(), idx);
                net_names.push(decl.name.clone());
                net_widths.push(decl.width.clamp(1, 64));
            }
        }
        // Auto-register any net referenced by gates
        for g in &netlist.gates {
            for nm in g.inputs.iter().chain(std::iter::once(&g.output_net)) {
                if !net_index.contains_key(nm) {
                    let idx = net_names.len();
                    net_index.insert(nm.clone(), idx);
                    net_names.push(nm.clone());
                    net_widths.push(1);
                }
            }
        }

        // Partition sequential DFFs vs combinational gates, grouping multi-driver nets
        let mut dffs = Vec::new();
        let mut drivers_by_net: BTreeMap<usize, Vec<&SimGate>> = BTreeMap::new();
        for g in &netlist.gates {
            let out_idx = net_index[&g.output_net];
            match &g.kind {
                SimGateKind::Dff {
                    posedge,
                    async_reset,
                    rst_active_high,
                    rst_val,
                } => {
                    if g.inputs.len() < 2 {
                        return Err(format!(
                            "DFF '{}' requires at least [clk, d] inputs",
                            g.instance_name
                        ));
                    }
                    dffs.push(CompiledDff {
                        clk_net: net_index[&g.inputs[0]],
                        d_net: net_index[&g.inputs[1]],
                        rst_net: g.inputs.get(2).map(|n| net_index[n]),
                        out_net: out_idx,
                        out_width: net_widths[out_idx],
                        posedge: *posedge,
                        async_reset: *async_reset,
                        rst_active_high: *rst_active_high,
                        rst_val: *rst_val,
                    });
                }
                _ => {
                    drivers_by_net.entry(out_idx).or_default().push(g);
                }
            }
        }

        // Topological levelization (Kahn's algorithm) over combinational net dependencies
        let comb_nets: Vec<usize> = drivers_by_net.keys().copied().collect();
        let comb_set: BTreeSet<usize> = comb_nets.iter().copied().collect();
        let mut in_deg: HashMap<usize, usize> = comb_nets.iter().map(|&n| (n, 0usize)).collect();
        let mut fanout: HashMap<usize, Vec<usize>> = HashMap::new();

        for (&out_net, gates) in &drivers_by_net {
            let mut deps = BTreeSet::new();
            for g in gates {
                for inp in &g.inputs {
                    let in_idx = net_index[inp];
                    if comb_set.contains(&in_idx) && in_idx != out_net {
                        deps.insert(in_idx);
                    }
                }
            }
            if let Some(d) = in_deg.get_mut(&out_net) {
                *d = deps.len();
            }
            for dep in deps {
                fanout.entry(dep).or_default().push(out_net);
            }
        }

        let mut ready: VecDeque<usize> = in_deg
            .iter()
            .filter_map(|(&n, &d)| if d == 0 { Some(n) } else { None })
            .collect();
        let mut topo_order = Vec::with_capacity(comb_nets.len());
        while let Some(n) = ready.pop_front() {
            topo_order.push(n);
            if let Some(outs) = fanout.get(&n) {
                for &o in outs {
                    if let Some(deg) = in_deg.get_mut(&o) {
                        *deg -= 1;
                        if *deg == 0 {
                            ready.push_back(o);
                        }
                    }
                }
            }
        }
        if topo_order.len() != comb_nets.len() {
            return Err("combinational cycle detected while levelizing CompiledCycleSim".into());
        }

        let mut comb_program = Vec::with_capacity(topo_order.len());
        for out_net in topo_order {
            let gates = &drivers_by_net[&out_net];
            let out_width = net_widths[out_net];
            if gates.len() == 1 {
                let g = gates[0];
                let inputs = g.inputs.iter().map(|n| net_index[n]).collect();
                comb_program.push(CompiledInstr::Comb {
                    kind: g.kind.clone(),
                    inputs,
                    out_net,
                    out_width,
                });
            } else {
                let drivers = gates
                    .iter()
                    .map(|g| {
                        let inputs = g.inputs.iter().map(|n| net_index[n]).collect();
                        (g.kind.clone(), inputs, gate_drive_is_strong(&g.kind))
                    })
                    .collect();
                comb_program.push(CompiledInstr::BusResolve {
                    drivers,
                    out_net,
                    out_width,
                });
            }
        }

        let signals: Vec<(String, u8)> = net_names
            .iter()
            .cloned()
            .zip(net_widths.iter().copied())
            .collect();
        let state: Vec<Logic4Vec> = net_widths.iter().map(|&w| Logic4Vec::all_x(w)).collect();
        let prev_state = state.clone();

        Ok(Self {
            module_name: netlist.module_name.clone(),
            net_names,
            net_widths,
            net_index,
            state,
            prev_state,
            comb_program,
            dffs,
            total_gate_evals: 0,
            contentions: Vec::new(),
            assertion_failures: Vec::new(),
            assertions: Vec::new(),
            vcd: VcdStreamWriter::new(&netlist.module_name, &signals),
        })
    }

    /// Initialize every DFF output net to its reset/preset value (`dff.rst_val`)
    /// for 2-state cycle-0 parity with RTL/gate simulators while keeping `compile()` 4-state `X`.
    pub fn init_dffs_to_reset(&mut self) {
        for dff in &self.dffs {
            self.state[dff.out_net] = dff.rst_val;
            self.prev_state[dff.out_net] = dff.rst_val;
        }
    }
    pub fn add_assertion(&mut self, spec: SimAssertionSpec) -> Result<(), String> {
        let idx = *self
            .net_index
            .get(&spec.net)
            .ok_or_else(|| format!("assertion net '{}' not found", spec.net))?;
        self.assertions.push((spec, idx));
        Ok(())
    }

    #[inline]
    pub fn net_id(&self, name: &str) -> Option<usize> {
        self.net_index.get(name).copied()
    }

    #[inline]
    pub fn set_net_by_id(&mut self, id: usize, value: Logic4Vec) {
        if id < self.state.len() {
            self.state[id] = Logic4Vec::from_raw(self.net_widths[id], value.val, value.unk);
        }
    }

    pub fn set_input(&mut self, name: &str, value: Logic4Vec) -> Result<(), String> {
        let id = self
            .net_id(name)
            .ok_or_else(|| format!("input net '{name}' not found"))?;
        self.set_net_by_id(id, value);
        Ok(())
    }

    #[inline]
    #[must_use]
    pub fn get_net_by_id(&self, id: usize) -> Logic4Vec {
        self.state[id]
    }

    pub fn get_net(&self, name: &str) -> Result<Logic4Vec, String> {
        let id = self
            .net_id(name)
            .ok_or_else(|| format!("net '{name}' not found"))?;
        Ok(self.state[id])
    }

    /// Evaluate the full levelized combinational cone once (`O(N_gates)` flat array pass).
    pub fn eval_comb(&mut self, time_ps: u64) {
        let mut arg_buf = [Logic4Vec::zero(1); 8];
        for instr in &self.comb_program {
            match instr {
                CompiledInstr::Comb {
                    kind,
                    inputs,
                    out_net,
                    out_width,
                } => {
                    let n = inputs.len().min(arg_buf.len());
                    for (k, &in_id) in inputs.iter().take(n).enumerate() {
                        arg_buf[k] = self.state[in_id];
                    }
                    self.state[*out_net] = eval_comb_gate(kind, &arg_buf[..n], *out_width);
                    self.total_gate_evals += 1;
                }
                CompiledInstr::BusResolve {
                    drivers,
                    out_net,
                    out_width,
                } => {
                    let mut drv_vals = Vec::with_capacity(drivers.len());
                    for (kind, inputs, strong) in drivers {
                        let n = inputs.len().min(arg_buf.len());
                        for (k, &in_id) in inputs.iter().take(n).enumerate() {
                            arg_buf[k] = self.state[in_id];
                        }
                        drv_vals.push((eval_comb_gate(kind, &arg_buf[..n], *out_width), *strong));
                        self.total_gate_evals += 1;
                    }
                    let mut resolved = Logic4Vec::all_z(*out_width);
                    let mut strengths = Vec::with_capacity(drv_vals.len());
                    for bit in 0..*out_width {
                        strengths.clear();
                        for &(v, strong) in &drv_vals {
                            strengths.push(Strength7::from_bit4(v.bit(bit), strong));
                        }
                        let res = resolve_strength7_bus(&strengths);
                        if res.contention {
                            self.contentions.push(BusContentionWarning {
                                net: self.net_names[*out_net].clone(),
                                time_ps,
                                bit_index: bit,
                                active_drivers: res.active_drivers,
                            });
                        }
                        resolved = resolved.with_bit(bit, res.bit4);
                    }
                    self.state[*out_net] = resolved;
                }
            }
        }
    }

    /// Execute one deterministic synchronous evaluation tick at `time_ps`:
    /// 1. Settle combinational cone;
    /// 2. Sample all DFFs on clock edge / async reset (NBA capture);
    /// 3. Commit DFF Q updates and re-settle combinational cone;
    /// 4. Check assertions and optionally stream changed signals to VCD.
    pub fn step_at(&mut self, time_ps: u64, record_vcd: bool) {
        self.eval_comb(time_ps);

        let mut next_q: Vec<(usize, Logic4Vec)> = Vec::new();
        for dff in &self.dffs {
            let rst_active = dff.rst_net.is_some_and(|r| {
                let b = self.state[r].bit(0);
                if dff.rst_active_high {
                    b == Bit4::One
                } else {
                    b == Bit4::Zero
                }
            });
            let prev_clk = self.prev_state[dff.clk_net].bit(0);
            let cur_clk = self.state[dff.clk_net].bit(0);
            let clk_edge = if dff.posedge {
                prev_clk == Bit4::Zero && cur_clk == Bit4::One
            } else {
                prev_clk == Bit4::One && cur_clk == Bit4::Zero
            };

            if dff.async_reset && rst_active {
                next_q.push((dff.out_net, dff.rst_val));
                self.total_gate_evals += 1;
            } else if clk_edge {
                let q = if rst_active {
                    dff.rst_val
                } else {
                    Logic4Vec::from_raw(
                        dff.out_width,
                        self.state[dff.d_net].val,
                        self.state[dff.d_net].unk,
                    )
                };
                next_q.push((dff.out_net, q));
                self.total_gate_evals += 1;
            }
        }

        if !next_q.is_empty() {
            for (out_net, q) in next_q {
                self.state[out_net] = q;
            }
            self.eval_comb(time_ps);
        }

        for (spec, idx) in &self.assertions {
            if time_ps < spec.start_time_ps {
                continue;
            }
            let obs = self.state[*idx];
            if spec.forbid_unknown && !obs.is_fully_known() {
                self.assertion_failures.push(AssertionFailure {
                    name: spec.name.clone(),
                    net: spec.net.clone(),
                    time_ps,
                    observed: obs,
                    detail: format!("forbidden X/Z on '{}': {}", spec.net, obs.to_vcd_string()),
                });
            }
            if let Some(exp) = spec.expected {
                if obs != exp {
                    self.assertion_failures.push(AssertionFailure {
                        name: spec.name.clone(),
                        net: spec.net.clone(),
                        time_ps,
                        observed: obs,
                        detail: format!(
                            "assertion '{}' mismatch: got {}, expected {}",
                            spec.name,
                            obs.to_vcd_string(),
                            exp.to_vcd_string()
                        ),
                    });
                }
            }
        }

        if record_vcd {
            for (i, &val) in self.state.iter().enumerate() {
                self.vcd.record(time_ps, i, val);
            }
        }
        self.prev_state.copy_from_slice(&self.state);
    }
}

// ============================================================================
// 5. Timing-Wheel 4-State/7-State Event-Driven Gate Simulator with SDF
// ============================================================================

#[derive(Debug, Clone)]
enum GateWheelPayload {
    DriveInput {
        net_id: usize,
        value: Logic4Vec,
    },
    DriverUpdate {
        net_id: usize,
        driver_slot: usize,
        value: Logic4Vec,
        strong: bool,
    },
    /// Deferred hold-check verification window after a clock edge.
    VerifyHold {
        gate_idx: usize,
        clk_time_ps: u64,
        hold_ps: u64,
        data_pin: String,
        ref_pin: String,
        kind: TimingCheckKind,
    },
    MonitorTick,
}

#[derive(Debug, Clone)]
struct EventGateRuntime {
    spec: SimGate,
    input_ids: Vec<usize>,
    out_id: usize,
    driver_slot: usize,
    out_width: u8,
    strong: bool,
    iopath_delays: Vec<DelayPairPs>,
    interconnect_in_delays: Vec<DelayPairPs>,
    checks: Vec<(TimingCheckKind, String, String, bool, u64)>,
}

/// Summary report returned by `EventGateSim::run_until`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSimSummary {
    pub module_name: String,
    pub end_time_ps: u64,
    pub events_processed: u64,
    pub gate_evals: u64,
    pub sdf_annotated_iopaths: usize,
    pub sdf_annotated_interconnects: usize,
    pub sdf_annotated_checks: usize,
    pub timing_violations: Vec<TimingCheckViolation>,
    pub contentions: Vec<BusContentionWarning>,
    pub assertion_failures: Vec<AssertionFailure>,
    pub final_outputs: BTreeMap<String, String>,
}

/// Stratified timing-wheel (`u64` ps) discrete-event 4-state/7-state gate-level simulator
/// with IEEE 1497 SDF back-annotation, `$setup`/`$hold`/`$recovery`/`$removal` checks,
/// assertions, VCD streaming, and compressed FST export.
pub struct EventGateSim {
    pub module_name: String,
    net_names: Vec<String>,
    net_widths: Vec<u8>,
    net_index: HashMap<String, usize>,
    output_nets: Vec<usize>,
    net_values: Vec<Logic4Vec>,
    /// Last timestamp (`ps`) at which each net changed value (for `$setup`/`$hold`/`$recovery`/`$removal`).
    net_last_change_ps: Vec<Option<u64>>,
    /// Per-net driver table `(value, strong)` supporting multi-driver 7-state tri-state resolution.
    net_drivers: Vec<Vec<(Logic4Vec, bool)>>,
    /// Fanout list: `net_id -> Vec<(gate_idx, input_pos)>`.
    fanout: Vec<Vec<(usize, usize)>>,
    gates: Vec<EventGateRuntime>,
    wheel: StratifiedTimingWheel<GateWheelPayload>,
    pub corrupt_q_on_timing_violation: bool,
    pub events_processed: u64,
    pub gate_evals: u64,
    pub sdf_annotated_iopaths: usize,
    pub sdf_annotated_interconnects: usize,
    pub sdf_annotated_checks: usize,
    pub timing_violations: Vec<TimingCheckViolation>,
    pub contentions: Vec<BusContentionWarning>,
    pub assertion_failures: Vec<AssertionFailure>,
    assertions: Vec<(SimAssertionSpec, usize)>,
    pub vcd: VcdStreamWriter,
}

impl EventGateSim {
    /// Construct a discrete-event simulator from `netlist`, optionally back-annotating an
    /// IEEE 1497 `SdfDatabase` at `corner`.
    pub fn new(
        netlist: &SimNetlist,
        sdf: Option<&SdfDatabase>,
        corner: SdfCorner,
        max_deltas_per_tick: u32,
    ) -> Result<Self, String> {
        let mut net_names = Vec::new();
        let mut net_widths = Vec::new();
        let mut net_index = HashMap::new();
        let mut output_nets = Vec::new();

        for decl in &netlist.nets {
            if !net_index.contains_key(&decl.name) {
                let idx = net_names.len();
                net_index.insert(decl.name.clone(), idx);
                net_names.push(decl.name.clone());
                net_widths.push(decl.width.clamp(1, 64));
                if decl.is_output {
                    output_nets.push(idx);
                }
            }
        }
        for g in &netlist.gates {
            for nm in g.inputs.iter().chain(std::iter::once(&g.output_net)) {
                if !net_index.contains_key(nm) {
                    let idx = net_names.len();
                    net_index.insert(nm.clone(), idx);
                    net_names.push(nm.clone());
                    net_widths.push(1);
                }
            }
        }

        let n_nets = net_names.len();
        let mut net_drivers: Vec<Vec<(Logic4Vec, bool)>> = vec![Vec::new(); n_nets];
        let mut fanout: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n_nets];
        let mut gates = Vec::with_capacity(netlist.gates.len());

        // Map each net to its primary driving `instance/pin` for INTERCONNECT lookups
        let mut net_driver_pin: HashMap<usize, String> = HashMap::new();
        for g in &netlist.gates {
            let out_id = net_index[&g.output_net];
            let out_pin = if g.output_pin.is_empty() {
                if matches!(g.kind, SimGateKind::Dff { .. }) {
                    "Q"
                } else {
                    "Y"
                }
            } else {
                g.output_pin.as_str()
            };
            let div = sdf.map(|s| s.divider).unwrap_or('/');
            net_driver_pin
                .entry(out_id)
                .or_insert_with(|| format!("{}{div}{out_pin}", g.instance_name));
        }

        let mut sdf_annotated_iopaths = 0usize;
        let mut sdf_annotated_interconnects = 0usize;
        let mut sdf_annotated_checks = 0usize;
        let div = sdf.map(|s| s.divider).unwrap_or('/');

        for (gate_idx, g) in netlist.gates.iter().enumerate() {
            let out_id = net_index[&g.output_net];
            let out_width = net_widths[out_id];
            let strong = gate_drive_is_strong(&g.kind);
            let init_val = match &g.kind {
                SimGateKind::Const { value } => *value,
                SimGateKind::Pull { high } => {
                    if *high {
                        Logic4Vec::ones(out_width)
                    } else {
                        Logic4Vec::zero(out_width)
                    }
                }
                SimGateKind::TriBuf { .. } => Logic4Vec::all_z(out_width),
                _ => Logic4Vec::all_x(out_width),
            };
            let driver_slot = net_drivers[out_id].len();
            net_drivers[out_id].push((init_val, strong));

            let input_ids: Vec<usize> = g.inputs.iter().map(|n| net_index[n]).collect();
            for (pos, &in_id) in input_ids.iter().enumerate() {
                fanout[in_id].push((gate_idx, pos));
            }

            let out_pin = if g.output_pin.is_empty() {
                if matches!(g.kind, SimGateKind::Dff { .. }) {
                    "Q".to_string()
                } else {
                    "Y".to_string()
                }
            } else {
                g.output_pin.clone()
            };

            let mut iopath_delays = Vec::with_capacity(input_ids.len().max(1));
            let mut interconnect_in_delays = Vec::with_capacity(input_ids.len());
            for (pos, &in_id) in input_ids.iter().enumerate() {
                let pin_name = g
                    .input_pins
                    .get(pos)
                    .cloned()
                    .unwrap_or_else(|| match &g.kind {
                        SimGateKind::Dff { .. } => match pos {
                            0 => "CLK".into(),
                            1 => "D".into(),
                            _ => "RST".into(),
                        },
                        _ => format!("{}", (b'A' + (pos as u8)) as char),
                    });
                let iopath = sdf
                    .and_then(|db| {
                        db.iopath_delay_ps(&g.instance_name, &pin_name, &out_pin, corner)
                    })
                    .inspect(|_| {
                        sdf_annotated_iopaths += 1;
                    })
                    .unwrap_or(DelayPairPs {
                        rise_ps: g.nominal_delay_ps,
                        fall_ps: g.nominal_delay_ps,
                    });
                iopath_delays.push(iopath);

                let load_pin = format!("{}{div}{pin_name}", g.instance_name);
                let src_pin = net_driver_pin
                    .get(&in_id)
                    .cloned()
                    .unwrap_or_else(|| net_names[in_id].clone());
                let ic = sdf
                    .and_then(|db| db.interconnect_delay_ps(&src_pin, &load_pin, corner))
                    .inspect(|_| {
                        sdf_annotated_interconnects += 1;
                    })
                    .unwrap_or_default();
                interconnect_in_delays.push(ic);
            }

            let checks = sdf
                .map(|db| db.checks_for_instance(&g.instance_name, corner))
                .unwrap_or_default();
            sdf_annotated_checks += checks.len();

            gates.push(EventGateRuntime {
                spec: g.clone(),
                input_ids,
                out_id,
                driver_slot,
                out_width,
                strong,
                iopath_delays,
                interconnect_in_delays,
                checks,
            });
        }

        let signals: Vec<(String, u8)> = net_names
            .iter()
            .cloned()
            .zip(net_widths.iter().copied())
            .collect();
        let net_values: Vec<Logic4Vec> = net_widths.iter().map(|&w| Logic4Vec::all_z(w)).collect();
        let mut sim = Self {
            module_name: netlist.module_name.clone(),
            net_names,
            net_widths,
            net_index,
            output_nets,
            net_values,
            net_last_change_ps: vec![None; n_nets],
            net_drivers,
            fanout,
            gates,
            wheel: StratifiedTimingWheel::new(max_deltas_per_tick),
            corrupt_q_on_timing_violation: true,
            events_processed: 0,
            gate_evals: 0,
            sdf_annotated_iopaths,
            sdf_annotated_interconnects,
            sdf_annotated_checks,
            timing_violations: Vec::new(),
            contentions: Vec::new(),
            assertion_failures: Vec::new(),
            assertions: Vec::new(),
            vcd: VcdStreamWriter::new(&netlist.module_name, &signals),
        };

        // Schedule initial constant/pull drivers at t = 0 ps
        for g_idx in 0..sim.gates.len() {
            let kind = sim.gates[g_idx].spec.kind.clone();
            let out_id = sim.gates[g_idx].out_id;
            let driver_slot = sim.gates[g_idx].driver_slot;
            let out_width = sim.gates[g_idx].out_width;
            let strong = sim.gates[g_idx].strong;
            match kind {
                SimGateKind::Const { value } => {
                    sim.wheel.schedule(
                        0,
                        EventRegion::Active,
                        GateWheelPayload::DriverUpdate {
                            net_id: out_id,
                            driver_slot,
                            value,
                            strong,
                        },
                    )?;
                }
                SimGateKind::Pull { high } => {
                    let value = if high {
                        Logic4Vec::ones(out_width)
                    } else {
                        Logic4Vec::zero(out_width)
                    };
                    sim.wheel.schedule(
                        0,
                        EventRegion::Active,
                        GateWheelPayload::DriverUpdate {
                            net_id: out_id,
                            driver_slot,
                            value,
                            strong: false,
                        },
                    )?;
                }
                _ => {}
            }
        }

        Ok(sim)
    }

    pub fn add_assertion(&mut self, spec: SimAssertionSpec) -> Result<(), String> {
        let idx = *self
            .net_index
            .get(&spec.net)
            .ok_or_else(|| format!("assertion net '{}' not found", spec.net))?;
        self.assertions.push((spec, idx));
        Ok(())
    }

    /// Schedule an external primary-input transition at `time_ps` in the `Active` region.
    pub fn schedule_input(
        &mut self,
        net: &str,
        time_ps: u64,
        value: Logic4Vec,
    ) -> Result<(), String> {
        let net_id = *self
            .net_index
            .get(net)
            .ok_or_else(|| format!("input net '{net}' not found"))?;
        let val = Logic4Vec::from_raw(self.net_widths[net_id], value.val, value.unk);
        self.wheel.schedule(
            time_ps,
            EventRegion::Active,
            GateWheelPayload::DriveInput { net_id, value: val },
        )?;
        Ok(())
    }

    /// Schedule a periodic 50%-duty clock signal on `clk_net`.
    pub fn schedule_clock(
        &mut self,
        clk_net: &str,
        period_ps: u64,
        cycles: usize,
        start_high: bool,
    ) -> Result<(), String> {
        if period_ps < 2 {
            return Err("clock period_ps must be >= 2 ps".into());
        }
        let half = period_ps / 2;
        let mut level = start_high;
        for edge in 0..=(cycles * 2) {
            let t = (edge as u64) * half;
            let v = if level {
                Logic4Vec::ones(1)
            } else {
                Logic4Vec::zero(1)
            };
            self.schedule_input(clk_net, t, v)?;
            level = !level;
        }
        Ok(())
    }

    pub fn get_net(&self, name: &str) -> Result<Logic4Vec, String> {
        let idx = *self
            .net_index
            .get(name)
            .ok_or_else(|| format!("net '{name}' not found"))?;
        Ok(self.net_values[idx])
    }

    fn resolve_net(&mut self, net_id: usize, time_ps: u64) -> Logic4Vec {
        let drivers = &self.net_drivers[net_id];
        let width = self.net_widths[net_id];
        if drivers.is_empty() {
            return self.net_values[net_id];
        }
        if drivers.len() == 1 {
            return drivers[0].0;
        }
        let mut resolved = Logic4Vec::all_z(width);
        let mut strengths = Vec::with_capacity(drivers.len());
        for bit in 0..width {
            strengths.clear();
            for &(v, strong) in drivers {
                strengths.push(Strength7::from_bit4(v.bit(bit), strong));
            }
            let res = resolve_strength7_bus(&strengths);
            if res.contention {
                self.contentions.push(BusContentionWarning {
                    net: self.net_names[net_id].clone(),
                    time_ps,
                    bit_index: bit,
                    active_drivers: res.active_drivers,
                });
            }
            resolved = resolved.with_bit(bit, res.bit4);
        }
        resolved
    }

    fn evaluate_fanout(
        &mut self,
        changed_net: usize,
        prev_net_val: Logic4Vec,
        new_net_val: Logic4Vec,
        time_ps: u64,
    ) -> Result<(), String> {
        let fanout_list = self.fanout[changed_net].clone();
        for (gate_idx, input_pos) in fanout_list {
            let g = self.gates[gate_idx].clone();
            match &g.spec.kind {
                SimGateKind::Dff {
                    posedge,
                    async_reset,
                    rst_active_high,
                    rst_val,
                } => {
                    let clk_id = g.input_ids[0];
                    let d_id = g.input_ids[1];
                    let rst_id = g.input_ids.get(2).copied();

                    let is_rst_pin = rst_id == Some(changed_net);
                    let is_clk_pin = clk_id == changed_net;

                    let rst_active = rst_id.is_some_and(|r| {
                        let b = self.net_values[r].bit(0);
                        if *rst_active_high {
                            b == Bit4::One
                        } else {
                            b == Bit4::Zero
                        }
                    });

                    // Async reset assertion
                    if *async_reset && is_rst_pin && rst_active {
                        self.gate_evals += 1;
                        let delay_ps = g
                            .iopath_delays
                            .get(input_pos)
                            .copied()
                            .unwrap_or_default()
                            .for_transition(self.net_values[g.out_id], *rst_val);
                        self.wheel.schedule(
                            time_ps + delay_ps,
                            EventRegion::Nba,
                            GateWheelPayload::DriverUpdate {
                                net_id: g.out_id,
                                driver_slot: g.driver_slot,
                                value: *rst_val,
                                strong: true,
                            },
                        )?;
                        continue;
                    }

                    // Active clock edge
                    let clk_triggered = is_clk_pin
                        && if *posedge {
                            prev_net_val.bit(0) == Bit4::Zero && new_net_val.bit(0) == Bit4::One
                        } else {
                            prev_net_val.bit(0) == Bit4::One && new_net_val.bit(0) == Bit4::Zero
                        };

                    if clk_triggered {
                        self.gate_evals += 1;
                        let mut violated = false;

                        // Check $setup & $recovery (retrospective against last data/reset transition)
                        // and schedule $hold & $removal verification windows after the clock edge.
                        for (kind, data_pin, ref_pin, ref_pos, limit_ps) in &g.checks {
                            if *ref_pos != *posedge || *limit_ps == 0 {
                                continue;
                            }
                            match kind {
                                TimingCheckKind::Setup => {
                                    if let Some(last_d_t) = self.net_last_change_ps[d_id] {
                                        let obs = time_ps.saturating_sub(last_d_t);
                                        if obs < *limit_ps {
                                            violated = true;
                                            self.timing_violations.push(TimingCheckViolation {
                                                instance: g.spec.instance_name.clone(),
                                                kind: TimingCheckKind::Setup,
                                                data_pin: data_pin.clone(),
                                                ref_pin: ref_pin.clone(),
                                                time_ps,
                                                required_ps: *limit_ps,
                                                observed_ps: obs,
                                            });
                                        }
                                    }
                                }
                                TimingCheckKind::Recovery => {
                                    if let Some(r_id) = rst_id {
                                        if let Some(last_r_t) = self.net_last_change_ps[r_id] {
                                            let obs = time_ps.saturating_sub(last_r_t);
                                            if obs < *limit_ps {
                                                violated = true;
                                                self.timing_violations.push(TimingCheckViolation {
                                                    instance: g.spec.instance_name.clone(),
                                                    kind: TimingCheckKind::Recovery,
                                                    data_pin: data_pin.clone(),
                                                    ref_pin: ref_pin.clone(),
                                                    time_ps,
                                                    required_ps: *limit_ps,
                                                    observed_ps: obs,
                                                });
                                            }
                                        }
                                    }
                                }
                                TimingCheckKind::Hold | TimingCheckKind::Removal => {
                                    self.wheel.schedule(
                                        time_ps + *limit_ps,
                                        EventRegion::Monitor,
                                        GateWheelPayload::VerifyHold {
                                            gate_idx,
                                            clk_time_ps: time_ps,
                                            hold_ps: *limit_ps,
                                            data_pin: data_pin.clone(),
                                            ref_pin: ref_pin.clone(),
                                            kind: *kind,
                                        },
                                    )?;
                                }
                                TimingCheckKind::Width => {}
                            }
                        }

                        let q_val = if violated && self.corrupt_q_on_timing_violation {
                            Logic4Vec::all_x(g.out_width)
                        } else if rst_active {
                            *rst_val
                        } else {
                            Logic4Vec::from_raw(
                                g.out_width,
                                self.net_values[d_id].val,
                                self.net_values[d_id].unk,
                            )
                        };
                        let iopath = g.iopath_delays.first().copied().unwrap_or_default();
                        let delay_ps = iopath.for_transition(self.net_values[g.out_id], q_val);
                        self.wheel.schedule(
                            time_ps + delay_ps,
                            EventRegion::Nba,
                            GateWheelPayload::DriverUpdate {
                                net_id: g.out_id,
                                driver_slot: g.driver_slot,
                                value: q_val,
                                strong: true,
                            },
                        )?;
                    }
                }
                _ => {
                    self.gate_evals += 1;
                    let args: Vec<Logic4Vec> =
                        g.input_ids.iter().map(|&id| self.net_values[id]).collect();
                    let new_out = eval_comb_gate(&g.spec.kind, &args, g.out_width);
                    let cell_d = g
                        .iopath_delays
                        .get(input_pos)
                        .copied()
                        .unwrap_or_default()
                        .for_transition(self.net_values[g.out_id], new_out);
                    let wire_d = g
                        .interconnect_in_delays
                        .get(input_pos)
                        .copied()
                        .unwrap_or_default()
                        .for_transition(prev_net_val, new_net_val);
                    let total_delay_ps = cell_d.saturating_add(wire_d);
                    self.wheel.schedule(
                        time_ps + total_delay_ps,
                        EventRegion::Active,
                        GateWheelPayload::DriverUpdate {
                            net_id: g.out_id,
                            driver_slot: g.driver_slot,
                            value: new_out,
                            strong: g.strong,
                        },
                    )?;
                }
            }
        }
        Ok(())
    }

    fn check_assertions_at(&mut self, time_ps: u64) {
        for (spec, idx) in &self.assertions {
            if time_ps < spec.start_time_ps {
                continue;
            }
            let obs = self.net_values[*idx];
            if spec.forbid_unknown && !obs.is_fully_known() {
                self.assertion_failures.push(AssertionFailure {
                    name: spec.name.clone(),
                    net: spec.net.clone(),
                    time_ps,
                    observed: obs,
                    detail: format!("forbidden X/Z on '{}': {}", spec.net, obs.to_vcd_string()),
                });
            }
            if let Some(exp) = spec.expected {
                if obs != exp {
                    self.assertion_failures.push(AssertionFailure {
                        name: spec.name.clone(),
                        net: spec.net.clone(),
                        time_ps,
                        observed: obs,
                        detail: format!(
                            "assertion '{}' mismatch: got {}, expected {}",
                            spec.name,
                            obs.to_vcd_string(),
                            exp.to_vcd_string()
                        ),
                    });
                }
            }
        }
    }

    /// Run the stratified timing-wheel discrete-event loop up to `max_time_ps`.
    pub fn run_until(&mut self, max_time_ps: u64) -> Result<EventSimSummary, String> {
        let mut last_monitored_tick: Option<u64> = None;
        let mut end_time_ps = 0u64;

        while let Some(ev) = self.wheel.pop_next()? {
            if ev.time_ps > max_time_ps {
                break;
            }
            end_time_ps = ev.time_ps;
            self.events_processed += 1;

            // Schedule one Monitor flush per active timestamp
            if last_monitored_tick != Some(ev.time_ps) && ev.region != EventRegion::Monitor {
                last_monitored_tick = Some(ev.time_ps);
                self.wheel.schedule(
                    ev.time_ps,
                    EventRegion::Monitor,
                    GateWheelPayload::MonitorTick,
                )?;
            }

            match ev.payload {
                GateWheelPayload::DriveInput { net_id, value } => {
                    let prev = self.net_values[net_id];
                    if prev != value {
                        self.net_values[net_id] = value;
                        self.net_last_change_ps[net_id] = Some(ev.time_ps);
                        self.vcd.record(ev.time_ps, net_id, value);
                        self.evaluate_fanout(net_id, prev, value, ev.time_ps)?;
                    }
                }
                GateWheelPayload::DriverUpdate {
                    net_id,
                    driver_slot,
                    value,
                    strong,
                } => {
                    if let Some(slot) = self.net_drivers[net_id].get_mut(driver_slot) {
                        *slot = (value, strong);
                    }
                    let prev = self.net_values[net_id];
                    let resolved = self.resolve_net(net_id, ev.time_ps);
                    if prev != resolved {
                        self.net_values[net_id] = resolved;
                        self.net_last_change_ps[net_id] = Some(ev.time_ps);
                        self.vcd.record(ev.time_ps, net_id, resolved);
                        self.evaluate_fanout(net_id, prev, resolved, ev.time_ps)?;
                    }
                }
                GateWheelPayload::VerifyHold {
                    gate_idx,
                    clk_time_ps,
                    hold_ps,
                    data_pin,
                    ref_pin,
                    kind,
                } => {
                    let g = self.gates[gate_idx].clone();
                    let target_net = match kind {
                        TimingCheckKind::Removal => g.input_ids.get(2).copied(),
                        _ => g.input_ids.get(1).copied(),
                    };
                    if let Some(nid) = target_net {
                        if let Some(last_t) = self.net_last_change_ps[nid] {
                            if last_t > clk_time_ps && (last_t - clk_time_ps) < hold_ps {
                                let obs = last_t - clk_time_ps;
                                self.timing_violations.push(TimingCheckViolation {
                                    instance: g.spec.instance_name.clone(),
                                    kind,
                                    data_pin,
                                    ref_pin,
                                    time_ps: last_t,
                                    required_ps: hold_ps,
                                    observed_ps: obs,
                                });
                                if self.corrupt_q_on_timing_violation {
                                    let clk_to_q = g
                                        .iopath_delays
                                        .first()
                                        .map(|d| d.rise_ps.max(d.fall_ps))
                                        .unwrap_or(0);
                                    let corrupt_t =
                                        ev.time_ps.max(clk_time_ps.saturating_add(clk_to_q));
                                    self.wheel.schedule(
                                        corrupt_t,
                                        EventRegion::Nba,
                                        GateWheelPayload::DriverUpdate {
                                            net_id: g.out_id,
                                            driver_slot: g.driver_slot,
                                            value: Logic4Vec::all_x(g.out_width),
                                            strong: true,
                                        },
                                    )?;
                                }
                            }
                        }
                    }
                }
                GateWheelPayload::MonitorTick => {
                    self.check_assertions_at(ev.time_ps);
                }
            }
        }

        let mut final_outputs = BTreeMap::new();
        for &out_id in &self.output_nets {
            final_outputs.insert(
                self.net_names[out_id].clone(),
                self.net_values[out_id].to_vcd_string(),
            );
        }

        Ok(EventSimSummary {
            module_name: self.module_name.clone(),
            end_time_ps,
            events_processed: self.events_processed,
            gate_evals: self.gate_evals,
            sdf_annotated_iopaths: self.sdf_annotated_iopaths,
            sdf_annotated_interconnects: self.sdf_annotated_interconnects,
            sdf_annotated_checks: self.sdf_annotated_checks,
            timing_violations: self.timing_violations.clone(),
            contentions: self.contentions.clone(),
            assertion_failures: self.assertion_failures.clone(),
            final_outputs,
        })
    }

    /// Convenience constructor using `DEFAULT_MAX_DELTAS_PER_TICK`.
    pub fn with_defaults(
        netlist: &SimNetlist,
        sdf: Option<&SdfDatabase>,
        corner: SdfCorner,
    ) -> Result<Self, String> {
        Self::new(netlist, sdf, corner, DEFAULT_MAX_DELTAS_PER_TICK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdf_parser_reads_iopath_interconnect_and_timingchecks() {
        let sdf = r#"
(DELAYFILE
  (SDFVERSION "3.0")
  (DESIGN "top_dff")
  (DIVIDER /)
  (TIMESCALE 1ns)
  (CELL
    (CELLTYPE "sky130_fd_sc_hd__inv_1")
    (INSTANCE u_inv)
    (DELAY
      (ABSOLUTE
        (IOPATH A Y (0.040:0.050:0.070) (0.035::0.065))
      )
    )
  )
  (CELL
    (CELLTYPE "top_dff")
    (INSTANCE)
    (DELAY
      (ABSOLUTE
        (INTERCONNECT u_inv/Y u_reg/D (0.010:0.015:0.025) (0.010:0.015:0.025))
      )
    )
  )
  (CELL
    (CELLTYPE "sky130_fd_sc_hd__dfrtp_1")
    (INSTANCE u_reg)
    (DELAY
      (ABSOLUTE
        (IOPATH CLK Q (0.120:0.150:0.200) (0.110:0.140:0.190))
      )
    )
    (TIMINGCHECK
      (SETUP D (posedge CLK) (0.040:0.050:0.060))
      (HOLD D (posedge CLK) (0.015:0.020:0.025))
      (RECOVERY RESET_B (posedge CLK) (0.030:0.035:0.045))
      (REMOVAL RESET_B (posedge CLK) (0.010:0.015:0.020))
    )
  )
)
"#;
        let db = parse_sdf(sdf).expect("SDF must parse");
        assert_eq!(db.timescale_ps, 1000.0);
        let inv_max = db
            .iopath_delay_ps("u_inv", "A", "Y", SdfCorner::Max)
            .unwrap();
        assert_eq!(
            inv_max,
            DelayPairPs {
                rise_ps: 70,
                fall_ps: 65
            }
        );
        let inv_typ = db
            .iopath_delay_ps("u_inv", "A", "Y", SdfCorner::Typ)
            .unwrap();
        assert_eq!(
            inv_typ,
            DelayPairPs {
                rise_ps: 50,
                fall_ps: 65
            }
        );
        let ic = db
            .interconnect_delay_ps("u_inv/Y", "u_reg/D", SdfCorner::Max)
            .unwrap();
        assert_eq!(
            ic,
            DelayPairPs {
                rise_ps: 25,
                fall_ps: 25
            }
        );
        assert_eq!(db.checks_for_instance("u_reg", SdfCorner::Max).len(), 4);
    }

    #[test]
    fn fst_roundtrip_is_lossless_and_compresses_smaller_than_vcd() {
        let signals = vec![
            ("clk".to_string(), 1u8),
            ("cnt".to_string(), 8u8),
            ("bus".to_string(), 4u8),
        ];
        let mut w = VcdStreamWriter::new("tb_top", &signals);
        for c in 0..200u64 {
            w.record(c * 500, 0, Logic4Vec::from_u64(1, c & 1));
            w.record(c * 500, 1, Logic4Vec::from_u64(8, c & 0xFF));
            w.record(
                c * 500,
                2,
                if c % 17 == 0 {
                    Logic4Vec::all_z(4)
                } else {
                    Logic4Vec::from_u64(4, c & 0xF)
                },
            );
        }
        let vcd = w.finish_vcd();
        let fst = w.finish_fst();
        assert!(
            fst.len() < vcd.len(),
            "FST ({} B) must be smaller than VCD ({} B)",
            fst.len(),
            vcd.len()
        );
        let decoded = decode_fst(&fst).expect("FST decode must succeed");
        assert_eq!(decoded.scope, "tb_top");
        assert_eq!(decoded.signal_names, w.signal_names);
        assert_eq!(decoded.signal_widths, w.signal_widths);
        assert_eq!(decoded.transitions, w.transitions);
    }
}
