//! TODO V2-5.3 — General Noisy Clifford Circuit-to-DEM Compiler & Clean-Room
//! Sparse Blossom MWPM Decoder (Radix Heap + Event-Driven Sparse Graph Flooder +
//! Alternating Trees + Blossom Contraction/Expansion, scaling to distance d >= 17).
//!
//! Zero unsafe code, zero external runtime dependencies, wasm32-compatible.

use crate::trajectory_sim::SplitMix64;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;

// ---------------------------------------------------------------------------
// General Noisy Clifford Circuit IR & Text Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CliffordOp {
    H {
        targets: Vec<usize>,
    },
    S {
        targets: Vec<usize>,
    },
    SDag {
        targets: Vec<usize>,
    },
    X {
        targets: Vec<usize>,
    },
    Y {
        targets: Vec<usize>,
    },
    Z {
        targets: Vec<usize>,
    },
    Cx {
        pairs: Vec<(usize, usize)>,
    },
    Cz {
        pairs: Vec<(usize, usize)>,
    },
    Swap {
        pairs: Vec<(usize, usize)>,
    },
    ResetZ {
        targets: Vec<usize>,
    },
    MeasureZ {
        targets: Vec<usize>,
    },
    MeasureResetZ {
        targets: Vec<usize>,
    },
    XError {
        prob: f64,
        targets: Vec<usize>,
    },
    YError {
        prob: f64,
        targets: Vec<usize>,
    },
    ZError {
        prob: f64,
        targets: Vec<usize>,
    },
    Depolarize1 {
        prob: f64,
        targets: Vec<usize>,
    },
    Depolarize2 {
        prob: f64,
        pairs: Vec<(usize, usize)>,
    },
    Detector {
        coords: Vec<f64>,
        rec_offsets: Vec<isize>,
    },
    ObservableInclude {
        index: usize,
        rec_offsets: Vec<isize>,
    },
    Tick,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliffordCircuit {
    pub ops: Vec<CliffordOp>,
}

fn split_tokens_respecting_parens(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut start: Option<usize> = None;
    let mut depth = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
            }
            c if c.is_ascii_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(&line[s..i]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(i);
                }
            }
        }
    }
    if let Some(s) = start {
        out.push(&line[s..]);
    }
    out
}

fn parse_paren_args(token: &str) -> Result<(&str, Vec<f64>), String> {
    if let Some(lp) = token.find('(') {
        if !token.ends_with(')') {
            return Err(format!("unclosed '(' in instruction '{token}'"));
        }
        let name = &token[..lp];
        let inner = &token[(lp + 1)..(token.len() - 1)];
        let mut vals = Vec::new();
        for part in inner.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let v = trimmed
                .parse::<f64>()
                .map_err(|_| format!("invalid float parameter '{trimmed}' in '{token}'"))?;
            vals.push(v);
        }
        Ok((name, vals))
    } else {
        Ok((token, Vec::new()))
    }
}

fn parse_targets(tokens: &[&str]) -> Result<Vec<usize>, String> {
    let mut out = Vec::with_capacity(tokens.len());
    for t in tokens {
        let q = t
            .parse::<usize>()
            .map_err(|_| format!("invalid qubit target '{t}'"))?;
        out.push(q);
    }
    Ok(out)
}

fn parse_pairs(tokens: &[&str]) -> Result<Vec<(usize, usize)>, String> {
    let ts = parse_targets(tokens)?;
    if !ts.len().is_multiple_of(2) {
        return Err("two-qubit instruction requires an even number of qubit targets".into());
    }
    let mut pairs = Vec::with_capacity(ts.len() / 2);
    for pair in ts.as_chunks::<2>().0 {
        pairs.push((pair[0], pair[1]));
    }
    Ok(pairs)
}

fn parse_rec_offsets(tokens: &[&str]) -> Result<Vec<isize>, String> {
    let mut out = Vec::with_capacity(tokens.len());
    for t in tokens {
        let inner = t
            .strip_prefix("rec[")
            .and_then(|s| s.strip_suffix(']'))
            .ok_or_else(|| format!("expected measurement record 'rec[-k]', got '{t}'"))?;
        let off = inner
            .parse::<isize>()
            .map_err(|_| format!("invalid rec offset '{t}'"))?;
        if off >= 0 {
            return Err(format!("rec offset must be negative, got '{t}'"));
        }
        out.push(off);
    }
    Ok(out)
}

fn parse_block(lines: &[&str], idx: &mut usize, ops: &mut Vec<CliffordOp>) -> Result<(), String> {
    while *idx < lines.len() {
        let raw = lines[*idx];
        *idx += 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == "}" {
            return Ok(());
        }
        let tokens = split_tokens_respecting_parens(line);
        if tokens.is_empty() {
            continue;
        }
        let head_upper = tokens[0].to_ascii_uppercase();
        if head_upper == "REPEAT" {
            let count = tokens
                .get(1)
                .ok_or_else(|| "REPEAT missing iteration count".to_string())?
                .parse::<usize>()
                .map_err(|_| "invalid REPEAT count".to_string())?;
            if tokens.get(2).copied() != Some("{") {
                return Err("REPEAT must be followed by '{'".into());
            }
            let mut body = Vec::new();
            parse_block(lines, idx, &mut body)?;
            for _ in 0..count {
                ops.extend(body.iter().cloned());
            }
            continue;
        }

        let (name_raw, params) = parse_paren_args(tokens[0])?;
        let name = name_raw.to_ascii_uppercase();
        let rest = &tokens[1..];
        let op = match name.as_str() {
            "H" => CliffordOp::H {
                targets: parse_targets(rest)?,
            },
            "S" => CliffordOp::S {
                targets: parse_targets(rest)?,
            },
            "S_DAG" => CliffordOp::SDag {
                targets: parse_targets(rest)?,
            },
            "X" => CliffordOp::X {
                targets: parse_targets(rest)?,
            },
            "Y" => CliffordOp::Y {
                targets: parse_targets(rest)?,
            },
            "Z" => CliffordOp::Z {
                targets: parse_targets(rest)?,
            },
            "CX" | "CNOT" => CliffordOp::Cx {
                pairs: parse_pairs(rest)?,
            },
            "CZ" => CliffordOp::Cz {
                pairs: parse_pairs(rest)?,
            },
            "SWAP" => CliffordOp::Swap {
                pairs: parse_pairs(rest)?,
            },
            "R" | "RZ" => CliffordOp::ResetZ {
                targets: parse_targets(rest)?,
            },
            "M" | "MZ" => CliffordOp::MeasureZ {
                targets: parse_targets(rest)?,
            },
            "MR" | "MRZ" => CliffordOp::MeasureResetZ {
                targets: parse_targets(rest)?,
            },
            "X_ERROR" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "X_ERROR missing probability".to_string())?;
                CliffordOp::XError {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "Y_ERROR" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "Y_ERROR missing probability".to_string())?;
                CliffordOp::YError {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "Z_ERROR" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "Z_ERROR missing probability".to_string())?;
                CliffordOp::ZError {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "DEPOLARIZE1" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "DEPOLARIZE1 missing probability".to_string())?;
                CliffordOp::Depolarize1 {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "DEPOLARIZE2" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "DEPOLARIZE2 missing probability".to_string())?;
                CliffordOp::Depolarize2 {
                    prob,
                    pairs: parse_pairs(rest)?,
                }
            }
            "DETECTOR" => CliffordOp::Detector {
                coords: params,
                rec_offsets: parse_rec_offsets(rest)?,
            },
            "OBSERVABLE_INCLUDE" => {
                let index = params
                    .first()
                    .map(|&v| v.round() as usize)
                    .ok_or_else(|| "OBSERVABLE_INCLUDE missing observable index".to_string())?;
                CliffordOp::ObservableInclude {
                    index,
                    rec_offsets: parse_rec_offsets(rest)?,
                }
            }
            "TICK" => CliffordOp::Tick,
            other => {
                return Err(format!(
                    "unsupported Clifford circuit instruction '{other}'"
                ))
            }
        };
        ops.push(op);
    }
    Ok(())
}

/// Parse a noisy Clifford QEC circuit text (including `REPEAT` blocks and `rec[-k]` annotations).
pub fn parse_clifford_circuit(src: &str) -> Result<CliffordCircuit, String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut idx = 0usize;
    let mut ops = Vec::new();
    parse_block(&lines, &mut idx, &mut ops)?;
    Ok(CliffordCircuit { ops })
}

// ---------------------------------------------------------------------------
// Detector Error Model (DEM) Representation & Sparse Reverse Pauli-Frame Compiler
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DemErrorMechanism {
    pub prob: f64,
    pub detectors: Vec<usize>,
    pub observables: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DemDetectorCoord {
    pub detector: usize,
    pub coords: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectorErrorModel {
    pub num_detectors: usize,
    pub num_observables: usize,
    pub mechanisms: Vec<DemErrorMechanism>,
    pub detector_coords: Vec<DemDetectorCoord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SensTarget {
    Det(usize),
    Obs(usize),
}

fn xor_sorted(a: &[SensTarget], b: &[SensTarget]) -> Vec<SensTarget> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

fn xor_in_place(dst: &mut Vec<SensTarget>, src: &[SensTarget]) {
    if src.is_empty() {
        return;
    }
    let merged = xor_sorted(dst, src);
    *dst = merged;
}

fn combine_indep_prob(p1: f64, p2: f64) -> f64 {
    (p1 + p2 - 2.0 * p1 * p2).clamp(0.0, 1.0)
}

/// Compile an arbitrary noisy Clifford circuit into a standard `DetectorErrorModel`
/// using a sparse reverse Pauli-frame sensitivity tracker.
pub fn compile_circuit_to_dem(circuit: &CliffordCircuit) -> Result<DetectorErrorModel, String> {
    // Pass 1 (forward): count measurements, detectors, observables, and bind each
    // DETECTOR / OBSERVABLE_INCLUDE rec[-k] to an absolute measurement index.
    let mut meas_count = 0usize;
    let mut num_detectors = 0usize;
    let mut num_observables = 0usize;
    let mut max_qubit = 0usize;
    let mut meas_tags: BTreeMap<usize, Vec<SensTarget>> = BTreeMap::new();
    let mut detector_coords = Vec::new();
    let mut op_meas_start: Vec<usize> = Vec::with_capacity(circuit.ops.len());

    let bump_max = |max_q: &mut usize, q: usize| {
        if q + 1 > *max_q {
            *max_q = q + 1;
        }
    };

    for op in &circuit.ops {
        op_meas_start.push(meas_count);
        match op {
            CliffordOp::H { targets }
            | CliffordOp::S { targets }
            | CliffordOp::SDag { targets }
            | CliffordOp::X { targets }
            | CliffordOp::Y { targets }
            | CliffordOp::Z { targets }
            | CliffordOp::ResetZ { targets }
            | CliffordOp::XError { targets, .. }
            | CliffordOp::YError { targets, .. }
            | CliffordOp::ZError { targets, .. }
            | CliffordOp::Depolarize1 { targets, .. } => {
                for &q in targets {
                    bump_max(&mut max_qubit, q);
                }
            }
            CliffordOp::Cx { pairs }
            | CliffordOp::Cz { pairs }
            | CliffordOp::Swap { pairs }
            | CliffordOp::Depolarize2 { pairs, .. } => {
                for &(a, b) in pairs {
                    bump_max(&mut max_qubit, a);
                    bump_max(&mut max_qubit, b);
                }
            }
            CliffordOp::MeasureZ { targets } | CliffordOp::MeasureResetZ { targets } => {
                for &q in targets {
                    bump_max(&mut max_qubit, q);
                }
                meas_count += targets.len();
            }
            CliffordOp::Detector {
                coords,
                rec_offsets,
            } => {
                let d_id = num_detectors;
                num_detectors += 1;
                if !coords.is_empty() {
                    detector_coords.push(DemDetectorCoord {
                        detector: d_id,
                        coords: coords.clone(),
                    });
                }
                for &off in rec_offsets {
                    let m_idx = (meas_count as isize) + off;
                    if m_idx < 0 || (m_idx as usize) >= meas_count {
                        return Err(format!(
                            "DETECTOR D{d_id} rec[{off}] out of bounds (measurements so far: {meas_count})"
                        ));
                    }
                    meas_tags
                        .entry(m_idx as usize)
                        .or_default()
                        .push(SensTarget::Det(d_id));
                }
            }
            CliffordOp::ObservableInclude { index, rec_offsets } => {
                if index + 1 > num_observables {
                    num_observables = index + 1;
                }
                for &off in rec_offsets {
                    let m_idx = (meas_count as isize) + off;
                    if m_idx < 0 || (m_idx as usize) >= meas_count {
                        return Err(format!(
                            "OBSERVABLE_INCLUDE({index}) rec[{off}] out of bounds"
                        ));
                    }
                    meas_tags
                        .entry(m_idx as usize)
                        .or_default()
                        .push(SensTarget::Obs(*index));
                }
            }
            CliffordOp::Tick => {}
        }
    }

    for tags in meas_tags.values_mut() {
        tags.sort_unstable();
        // Cancel even duplicates in a single measurement record
        let mut deduped = Vec::with_capacity(tags.len());
        for &t in tags.iter() {
            if deduped.last() == Some(&t) {
                deduped.pop();
            } else {
                deduped.push(t);
            }
        }
        *tags = deduped;
    }

    // Pass 2 (backward): sparse reverse Pauli-frame sensitivity tracking
    // z_sens[q] = detectors/observables flipped by an X error at current point on qubit q.
    // x_sens[q] = detectors/observables flipped by a Z error at current point on qubit q.
    let mut x_sens: Vec<Vec<SensTarget>> = vec![Vec::new(); max_qubit];
    let mut z_sens: Vec<Vec<SensTarget>> = vec![Vec::new(); max_qubit];
    let mut merged: BTreeMap<(Vec<usize>, Vec<usize>), f64> = BTreeMap::new();

    let mut record_mech = |prob: f64, fired: &[SensTarget]| {
        if prob <= 0.0 || fired.is_empty() {
            return;
        }
        let mut dets = Vec::new();
        let mut obs = Vec::new();
        for &t in fired {
            match t {
                SensTarget::Det(d) => dets.push(d),
                SensTarget::Obs(o) => obs.push(o),
            }
        }
        if dets.is_empty() && obs.is_empty() {
            return;
        }
        let key = (dets, obs);
        merged
            .entry(key)
            .and_modify(|p| *p = combine_indep_prob(*p, prob))
            .or_insert(prob);
    };

    for (op_idx, op) in circuit.ops.iter().enumerate().rev() {
        match op {
            CliffordOp::H { targets } => {
                for &q in targets.iter().rev() {
                    std::mem::swap(&mut x_sens[q], &mut z_sens[q]);
                }
            }
            CliffordOp::S { targets } | CliffordOp::SDag { targets } => {
                // Backward: X before S becomes Y after S (flips z_sens ^ x_sens); Z stays Z.
                for &q in targets.iter().rev() {
                    let xs = x_sens[q].clone();
                    xor_in_place(&mut z_sens[q], &xs);
                }
            }
            CliffordOp::X { .. } | CliffordOp::Y { .. } | CliffordOp::Z { .. } => {
                // Pauli gates only add signs, leaving unsigned error sensitivity invariant.
            }
            CliffordOp::Cx { pairs } => {
                for &(c, t) in pairs.iter().rev() {
                    let zt = z_sens[t].clone();
                    xor_in_place(&mut z_sens[c], &zt);
                    let xc = x_sens[c].clone();
                    xor_in_place(&mut x_sens[t], &xc);
                }
            }
            CliffordOp::Cz { pairs } => {
                for &(a, b) in pairs.iter().rev() {
                    let xa = x_sens[a].clone();
                    let xb = x_sens[b].clone();
                    xor_in_place(&mut z_sens[a], &xb);
                    xor_in_place(&mut z_sens[b], &xa);
                }
            }
            CliffordOp::Swap { pairs } => {
                for &(a, b) in pairs.iter().rev() {
                    x_sens.swap(a, b);
                    z_sens.swap(a, b);
                }
            }
            CliffordOp::ResetZ { targets } => {
                for &q in targets.iter().rev() {
                    x_sens[q].clear();
                    z_sens[q].clear();
                }
            }
            CliffordOp::MeasureZ { targets } => {
                let m0 = op_meas_start[op_idx];
                for (k, &q) in targets.iter().enumerate().rev() {
                    if let Some(tags) = meas_tags.get(&(m0 + k)) {
                        xor_in_place(&mut z_sens[q], tags);
                    }
                }
            }
            CliffordOp::MeasureResetZ { targets } => {
                // Forward order: M then R -> Backward order: R (clears) then M (injects tags).
                let m0 = op_meas_start[op_idx];
                for (k, &q) in targets.iter().enumerate().rev() {
                    x_sens[q].clear();
                    z_sens[q].clear();
                    if let Some(tags) = meas_tags.get(&(m0 + k)) {
                        xor_in_place(&mut z_sens[q], tags);
                    }
                }
            }
            CliffordOp::XError { prob, targets } => {
                for &q in targets.iter().rev() {
                    record_mech(*prob, &z_sens[q]);
                }
            }
            CliffordOp::ZError { prob, targets } => {
                for &q in targets.iter().rev() {
                    record_mech(*prob, &x_sens[q]);
                }
            }
            CliffordOp::YError { prob, targets } => {
                for &q in targets.iter().rev() {
                    let y = xor_sorted(&x_sens[q], &z_sens[q]);
                    record_mech(*prob, &y);
                }
            }
            CliffordOp::Depolarize1 { prob, targets } => {
                let p_comp = (*prob / 3.0).clamp(0.0, 0.5);
                for &q in targets.iter().rev() {
                    record_mech(p_comp, &z_sens[q]);
                    record_mech(p_comp, &x_sens[q]);
                    let y = xor_sorted(&x_sens[q], &z_sens[q]);
                    record_mech(p_comp, &y);
                }
            }
            CliffordOp::Depolarize2 { prob, pairs } => {
                let p_comp = (*prob / 15.0).clamp(0.0, 0.5);
                for &(a, b) in pairs.iter().rev() {
                    let ya = xor_sorted(&x_sens[a], &z_sens[a]);
                    let yb = xor_sorted(&x_sens[b], &z_sens[b]);
                    let pa: [&[SensTarget]; 4] = [&[], &z_sens[a], &ya, &x_sens[a]];
                    let pb: [&[SensTarget]; 4] = [&[], &z_sens[b], &yb, &x_sens[b]];
                    for (ia, sa) in pa.iter().enumerate() {
                        for (ib, sb) in pb.iter().enumerate() {
                            if ia == 0 && ib == 0 {
                                continue;
                            }
                            let combo = xor_sorted(sa, sb);
                            record_mech(p_comp, &combo);
                        }
                    }
                }
            }
            CliffordOp::Detector { .. }
            | CliffordOp::ObservableInclude { .. }
            | CliffordOp::Tick => {}
        }
    }

    let mechanisms: Vec<DemErrorMechanism> = merged
        .into_iter()
        .map(|((detectors, observables), prob)| DemErrorMechanism {
            prob,
            detectors,
            observables,
        })
        .collect();

    Ok(DetectorErrorModel {
        num_detectors,
        num_observables,
        mechanisms,
        detector_coords,
    })
}

/// Export a `DetectorErrorModel` into standard `.dem` text format.
pub fn export_dem_text(dem: &DetectorErrorModel) -> String {
    let mut out = String::new();
    for m in &dem.mechanisms {
        let _ = write!(out, "error({:.12})", m.prob);
        for &d in &m.detectors {
            let _ = write!(out, " D{d}");
        }
        for &l in &m.observables {
            let _ = write!(out, " L{l}");
        }
        let _ = writeln!(out);
    }
    for dc in &dem.detector_coords {
        let coords_str: Vec<String> = dc.coords.iter().map(|c| format!("{c}")).collect();
        let _ = writeln!(out, "detector({}) D{}", coords_str.join(", "), dc.detector);
    }
    out
}

/// Parse standard `.dem` text back into a `DetectorErrorModel`.
pub fn parse_dem_text(src: &str) -> Result<DetectorErrorModel, String> {
    let mut dem = DetectorErrorModel::default();
    for raw in src.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let tokens = split_tokens_respecting_parens(line);
        let (name, params) = parse_paren_args(tokens[0])?;
        match name {
            "error" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "DEM error missing probability".to_string())?;
                if !prob.is_finite() || !(0.0..=1.0).contains(&prob) {
                    return Err(format!(
                        "DEM error probability must be finite and within [0.0, 1.0], got {prob}"
                    ));
                }
                let mut detectors = Vec::new();
                let mut observables = Vec::new();
                for t in &tokens[1..] {
                    if *t == "^" {
                        continue;
                    }
                    if let Some(ds) = t.strip_prefix('D') {
                        let d = ds
                            .parse::<usize>()
                            .map_err(|_| format!("invalid detector token '{t}'"))?;
                        dem.num_detectors = dem.num_detectors.max(d + 1);
                        detectors.push(d);
                    } else if let Some(ls) = t.strip_prefix('L') {
                        let l = ls
                            .parse::<usize>()
                            .map_err(|_| format!("invalid observable token '{t}'"))?;
                        dem.num_observables = dem.num_observables.max(l + 1);
                        observables.push(l);
                    }
                }
                detectors.sort_unstable();
                observables.sort_unstable();
                dem.mechanisms.push(DemErrorMechanism {
                    prob,
                    detectors,
                    observables,
                });
            }
            "detector" => {
                let d_tok = tokens
                    .get(1)
                    .ok_or_else(|| "DEM detector line missing Dk".to_string())?;
                let d = d_tok
                    .strip_prefix('D')
                    .ok_or_else(|| format!("expected Dk, got '{d_tok}'"))?
                    .parse::<usize>()
                    .map_err(|_| format!("invalid detector id '{d_tok}'"))?;
                dem.num_detectors = dem.num_detectors.max(d + 1);
                dem.detector_coords.push(DemDetectorCoord {
                    detector: d,
                    coords: params,
                });
            }
            other => return Err(format!("unsupported DEM directive '{other}'")),
        }
    }
    Ok(dem)
}

// ---------------------------------------------------------------------------
// QEC Memory Circuit Builders (Repetition & Rotated Surface Code d >= 3..21)
// ---------------------------------------------------------------------------

/// Build a distance-`d`, `rounds`-round bit-flip repetition-code memory circuit.
pub fn build_repetition_memory_circuit(
    distance: usize,
    rounds: usize,
    p_data: f64,
    p_meas: f64,
) -> Result<CliffordCircuit, String> {
    if distance < 3 || distance.is_multiple_of(2) || rounds == 0 {
        return Err("repetition memory circuit requires odd distance >= 3 and rounds >= 1".into());
    }
    let n_data = distance;
    let n_anc = distance - 1;
    let mut ops = Vec::new();
    let data_qubits: Vec<usize> = (0..n_data).collect();
    let anc_qubits: Vec<usize> = (n_data..(n_data + n_anc)).collect();

    ops.push(CliffordOp::ResetZ {
        targets: (0..(n_data + n_anc)).collect(),
    });

    for r in 0..rounds {
        ops.push(CliffordOp::XError {
            prob: p_data,
            targets: data_qubits.clone(),
        });
        let mut pairs1 = Vec::with_capacity(n_anc);
        let mut pairs2 = Vec::with_capacity(n_anc);
        for a in 0..n_anc {
            pairs1.push((a, n_data + a));
            pairs2.push((a + 1, n_data + a));
        }
        ops.push(CliffordOp::Cx { pairs: pairs1 });
        ops.push(CliffordOp::Cx { pairs: pairs2 });
        ops.push(CliffordOp::XError {
            prob: p_meas,
            targets: anc_qubits.clone(),
        });
        ops.push(CliffordOp::MeasureResetZ {
            targets: anc_qubits.clone(),
        });
        for a in 0..n_anc {
            let cur = -((n_anc - a) as isize);
            let recs = if r == 0 {
                vec![cur]
            } else {
                vec![cur, cur - (n_anc as isize)]
            };
            ops.push(CliffordOp::Detector {
                coords: vec![a as f64, r as f64],
                rec_offsets: recs,
            });
        }
    }

    // Final data readout + boundary detectors + logical Z observable on data qubit 0
    ops.push(CliffordOp::MeasureZ {
        targets: data_qubits,
    });
    for a in 0..n_anc {
        let d_left = -((n_data - a) as isize);
        let d_right = -((n_data - (a + 1)) as isize);
        let prev_anc = -((n_data + n_anc - a) as isize);
        ops.push(CliffordOp::Detector {
            coords: vec![a as f64, rounds as f64],
            rec_offsets: vec![d_left, d_right, prev_anc],
        });
    }
    ops.push(CliffordOp::ObservableInclude {
        index: 0,
        rec_offsets: vec![-(n_data as isize)],
    });

    Ok(CliffordCircuit { ops })
}

/// Build a distance-`d` (any odd `d >= 3`, including `d = 17`), `rounds`-round rotated
/// surface-code Z-memory Clifford circuit whose Z-stabilizer DEM is strictly graphlike.
pub fn build_surface_memory_circuit(
    distance: usize,
    rounds: usize,
    p_data: f64,
    p_meas: f64,
) -> Result<CliffordCircuit, String> {
    if distance < 3 || distance.is_multiple_of(2) || rounds == 0 {
        return Err("surface memory circuit requires odd distance >= 3 and rounds >= 1".into());
    }
    let n_data = distance * distance;
    let q_data = |r: usize, c: usize| -> usize { r * distance + c };

    // Build all (d^2 - 1) / 2 Z-stabilizer supports + coordinates
    let mut z_stabs: Vec<(Vec<usize>, (f64, f64))> = Vec::new();
    // Bulk weight-4 plaquettes where (r + c) is even
    for r in 0..(distance - 1) {
        for c in 0..(distance - 1) {
            if (r + c).is_multiple_of(2) {
                z_stabs.push((
                    vec![
                        q_data(r, c),
                        q_data(r, c + 1),
                        q_data(r + 1, c),
                        q_data(r + 1, c + 1),
                    ],
                    ((c as f64) + 0.5, (r as f64) + 0.5),
                ));
            }
        }
    }
    // Top boundary weight-2 plaquettes for odd c
    for c in (1..(distance - 1)).step_by(2) {
        z_stabs.push((
            vec![q_data(0, c), q_data(0, c + 1)],
            ((c as f64) + 0.5, -0.5),
        ));
    }
    // Bottom boundary weight-2 plaquettes for even c
    for c in (0..(distance - 1)).step_by(2) {
        z_stabs.push((
            vec![q_data(distance - 1, c), q_data(distance - 1, c + 1)],
            ((c as f64) + 0.5, (distance as f64) - 0.5),
        ));
    }

    let n_anc = z_stabs.len();
    let data_qubits: Vec<usize> = (0..n_data).collect();
    let anc_qubits: Vec<usize> = (n_data..(n_data + n_anc)).collect();

    let mut ops = Vec::new();
    ops.push(CliffordOp::ResetZ {
        targets: (0..(n_data + n_anc)).collect(),
    });

    for round in 0..rounds {
        ops.push(CliffordOp::XError {
            prob: p_data,
            targets: data_qubits.clone(),
        });
        for slot in 0..4 {
            let mut pairs = Vec::new();
            for (s_idx, (supp, _)) in z_stabs.iter().enumerate() {
                if let Some(&dq) = supp.get(slot) {
                    pairs.push((dq, n_data + s_idx));
                }
            }
            if !pairs.is_empty() {
                ops.push(CliffordOp::Cx { pairs });
            }
        }
        ops.push(CliffordOp::XError {
            prob: p_meas,
            targets: anc_qubits.clone(),
        });
        ops.push(CliffordOp::MeasureResetZ {
            targets: anc_qubits.clone(),
        });
        for (s_idx, (_, (x, y))) in z_stabs.iter().enumerate() {
            let cur = -((n_anc - s_idx) as isize);
            let recs = if round == 0 {
                vec![cur]
            } else {
                vec![cur, cur - (n_anc as isize)]
            };
            ops.push(CliffordOp::Detector {
                coords: vec![*x, *y, round as f64],
                rec_offsets: recs,
            });
        }
    }

    // Final data measurement + final Z-stabilizer detectors + left-column logical Z observable
    ops.push(CliffordOp::MeasureZ {
        targets: data_qubits,
    });
    for (s_idx, (supp, (x, y))) in z_stabs.iter().enumerate() {
        let mut recs: Vec<isize> = supp.iter().map(|&dq| -((n_data - dq) as isize)).collect();
        recs.push(-((n_data + n_anc - s_idx) as isize));
        ops.push(CliffordOp::Detector {
            coords: vec![*x, *y, rounds as f64],
            rec_offsets: recs,
        });
    }
    let logical_z_recs: Vec<isize> = (0..distance)
        .map(|r| -((n_data - q_data(r, 0)) as isize))
        .collect();
    ops.push(CliffordOp::ObservableInclude {
        index: 0,
        rec_offsets: logical_z_recs,
    });

    Ok(CliffordCircuit { ops })
}

// ---------------------------------------------------------------------------
// Monotone Radix Heap (O(1) Amortized Push/Pop for Integer Flooder Keys)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct RadixHeap<T> {
    buckets: Vec<Vec<(u64, T)>>,
    last_popped: u64,
    len: usize,
}

impl<T> Default for RadixHeap<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> RadixHeap<T> {
    pub fn new() -> Self {
        Self {
            buckets: (0..65).map(|_| Vec::new()).collect(),
            last_popped: 0,
            len: 0,
        }
    }

    #[inline]
    fn bucket_idx(last: u64, key: u64) -> usize {
        let x = last ^ key;
        if x == 0 {
            0
        } else {
            (64 - x.leading_zeros()) as usize
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn push(&mut self, key: u64, val: T) {
        debug_assert!(key >= self.last_popped, "RadixHeap requires monotone keys");
        let b = Self::bucket_idx(self.last_popped, key);
        self.buckets[b].push((key, val));
        self.len += 1;
    }

    fn pull(&mut self) {
        if !self.buckets[0].is_empty() {
            return;
        }
        let Some(first_non_empty) = self.buckets.iter().position(|b| !b.is_empty()) else {
            return;
        };
        let min_key = self.buckets[first_non_empty]
            .iter()
            .map(|(k, _)| *k)
            .min()
            .unwrap();
        self.last_popped = min_key;
        let items = std::mem::take(&mut self.buckets[first_non_empty]);
        for (k, v) in items {
            let b = Self::bucket_idx(self.last_popped, k);
            self.buckets[b].push((k, v));
        }
    }

    pub fn peek_min_key(&mut self) -> Option<u64> {
        if self.len == 0 {
            return None;
        }
        self.pull();
        self.buckets[0].last().map(|(k, _)| *k)
    }

    pub fn pop(&mut self) -> Option<(u64, T)> {
        if self.len == 0 {
            return None;
        }
        self.pull();
        let item = self.buckets[0].pop()?;
        self.len -= 1;
        Some(item)
    }
}

// ---------------------------------------------------------------------------
// Matching Graph & Clean-Room Sparse Blossom MWPM Decoder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchingEdge {
    pub to: usize,
    /// Strictly positive EVEN integer weight (`2 * quantized_log_likelihood_ratio`).
    pub weight: i64,
    pub obs_mask: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchingGraph {
    pub num_nodes: usize,
    pub adj: Vec<Vec<MatchingEdge>>,
    /// Optional boundary edge `(even_weight, obs_mask)` per detector node.
    pub boundary: Vec<Option<(i64, u64)>>,
}

impl MatchingGraph {
    pub fn new(num_nodes: usize) -> Self {
        Self {
            num_nodes,
            adj: vec![Vec::new(); num_nodes],
            boundary: vec![None; num_nodes],
        }
    }

    /// Add an undirected weighted edge `(u, v)` with positive integer weight (automatically
    /// doubled to an even integer for exact integer Sparse Blossom duals).
    pub fn add_edge(&mut self, u: usize, v: usize, unit_weight: i64, obs_mask: u64) {
        if u == v || u >= self.num_nodes || v >= self.num_nodes {
            return;
        }
        let w = (unit_weight.max(1)) * 2;
        if let Some(existing) = self.adj[u].iter_mut().find(|e| e.to == v) {
            if w < existing.weight {
                existing.weight = w;
                existing.obs_mask = obs_mask;
            }
        } else {
            self.adj[u].push(MatchingEdge {
                to: v,
                weight: w,
                obs_mask,
            });
        }
        if let Some(existing) = self.adj[v].iter_mut().find(|e| e.to == u) {
            if w < existing.weight {
                existing.weight = w;
                existing.obs_mask = obs_mask;
            }
        } else {
            self.adj[v].push(MatchingEdge {
                to: u,
                weight: w,
                obs_mask,
            });
        }
    }

    pub fn add_boundary_edge(&mut self, u: usize, unit_weight: i64, obs_mask: u64) {
        if u >= self.num_nodes {
            return;
        }
        let w = (unit_weight.max(1)) * 2;
        if self.boundary[u].is_none_or(|(ew, _)| w < ew) {
            self.boundary[u] = Some((w, obs_mask));
        }
    }

    /// Compile a `DetectorErrorModel` into an integer-quantized `MatchingGraph`
    /// using log-likelihood weights `round(scale * ln((1 - p) / p))`.
    pub fn from_dem(dem: &DetectorErrorModel, weight_scale: f64) -> Self {
        let mut g = Self::new(dem.num_detectors);
        let scale = weight_scale.max(1.0);
        for m in &dem.mechanisms {
            let p = m.prob.clamp(1e-12, 0.499_999);
            let w_unit = (((1.0 - p) / p).ln() * scale).round().max(1.0) as i64;
            let mut obs_mask = 0u64;
            for &o in &m.observables {
                if o < 64 {
                    obs_mask |= 1u64 << o;
                }
            }
            match m.detectors.len() {
                1 => g.add_boundary_edge(m.detectors[0], w_unit, obs_mask),
                2 => g.add_edge(m.detectors[0], m.detectors[1], w_unit, obs_mask),
                k if k >= 3 => {
                    // Graphlike decomposition fallback for hyperedges: pairwise edges with split weight
                    let split_w = (w_unit / ((k - 1) as i64)).max(1);
                    for pair in m.detectors.windows(2) {
                        g.add_edge(pair[0], pair[1], split_w, obs_mask);
                    }
                }
                _ => {}
            }
        }
        g
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlossomDecodeResult {
    /// Matched pairs `(defect_node_a, Some(defect_node_b))` or `(defect_node_a, None)` for boundary.
    pub matched_pairs: Vec<(usize, Option<usize>)>,
    /// Total matched weight in original unit-weight coordinates (`internal_even_weight / 2`).
    pub total_weight: i64,
    /// Predicted XOR bitmask of flipped logical observables.
    pub observable_mask: u64,
    /// Telemetry: sparse graph vertices settled by the RadixHeap flooder.
    pub flooded_vertices: usize,
    /// Telemetry: number of odd-cycle blossom contractions performed.
    pub blossoms_formed: usize,
    /// Telemetry: number of zero-dual blossom expansions performed.
    pub blossoms_expanded: usize,
}

// --- Internal Sparse Blossom Data Structures ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DefectEdge {
    u: usize,
    v: usize,
    weight: i64,
    obs_mask: u64,
}

impl DefectEdge {
    fn reversed(self) -> Self {
        Self {
            u: self.v,
            v: self.u,
            weight: self.weight,
            obs_mask: self.obs_mask,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreeLabel {
    Free,
    Plus,
    Minus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchState {
    Unmatched,
    Boundary {
        portal_defect: usize,
        weight: i64,
        obs_mask: u64,
    },
    Partner {
        partner_top: usize,
        /// Directed `(defect_in_self, defect_in_partner)`.
        edge: DefectEdge,
    },
}

#[derive(Debug, Clone)]
struct Region {
    active: bool,
    dual: i64,
    parent_blossom: Option<usize>,
    children: Vec<usize>,
    /// For a blossom: `cycle_edges[t]` connects a defect in `children[t]` to `children[(t+1)%len]`.
    cycle_edges: Vec<DefectEdge>,
    label: TreeLabel,
    tree_root: usize,
    tree_parent: Option<usize>,
    /// Directed `(defect_in_parent, defect_in_self)`.
    tree_parent_edge: Option<DefectEdge>,
    match_state: MatchState,
}

struct DefectFrontier {
    heap: RadixHeap<(usize, u64)>,
    dist: BTreeMap<usize, (i64, u64)>,
    settled: BTreeMap<usize, (i64, u64)>,
    best_bnd: Option<(i64, u64)>,
}

impl DefectFrontier {
    fn new(start_node: usize) -> Self {
        let mut heap = RadixHeap::new();
        heap.push(0, (start_node, 0));
        let mut dist = BTreeMap::new();
        dist.insert(start_node, (0, 0));
        Self {
            heap,
            dist,
            settled: BTreeMap::new(),
            best_bnd: None,
        }
    }

    fn peek_next_dist(&mut self) -> Option<i64> {
        while let Some(&(d, (node, _))) = {
            self.heap.pull();
            self.heap.buckets[0].last()
        } {
            if self.settled.contains_key(&node) {
                let _ = self.heap.pop();
                continue;
            }
            return Some(d as i64);
        }
        None
    }
}

/// Clean-room Rust Sparse Blossom MWPM Decoder.
#[derive(Debug, Clone)]
pub struct SparseBlossomDecoder {
    graph: MatchingGraph,
}

impl SparseBlossomDecoder {
    pub fn new(graph: MatchingGraph) -> Self {
        Self { graph }
    }

    pub fn from_dem(dem: &DetectorErrorModel) -> Self {
        Self::new(MatchingGraph::from_dem(dem, 100.0))
    }

    pub fn graph(&self) -> &MatchingGraph {
        &self.graph
    }

    /// Decode a set of active detection event node indices into an exact MWPM pairing
    /// and logical observable prediction.
    pub fn decode(&self, detection_events: &[usize]) -> Result<BlossomDecodeResult, String> {
        let mut defects: Vec<usize> = detection_events.to_vec();
        defects.sort_unstable();
        defects.dedup();
        let m = defects.len();
        if m == 0 {
            return Ok(BlossomDecodeResult {
                matched_pairs: Vec::new(),
                total_weight: 0,
                observable_mask: 0,
                flooded_vertices: 0,
                blossoms_formed: 0,
                blossoms_expanded: 0,
            });
        }
        for &d in &defects {
            if d >= self.graph.num_nodes {
                return Err(format!(
                    "detection event {d} out of range for graph with {} nodes",
                    self.graph.num_nodes
                ));
            }
        }

        // Per-defect lazy RadixHeap frontiers + sparse reverse index `node -> Vec<(defect_i, dist, obs)>`
        let mut frontiers: Vec<DefectFrontier> = defects
            .iter()
            .map(|&node| DefectFrontier::new(node))
            .collect();
        let mut node_visitors: BTreeMap<usize, Vec<(usize, i64, u64)>> = BTreeMap::new();
        let mut discovered_edges: BTreeMap<(usize, usize), DefectEdge> = BTreeMap::new();

        // Region table: indices 0..m are original defects; m.. are dynamically created blossoms.
        let mut regions: Vec<Region> = (0..m)
            .map(|i| Region {
                active: true,
                dual: 0,
                parent_blossom: None,
                children: Vec::new(),
                cycle_edges: Vec::new(),
                label: TreeLabel::Plus,
                tree_root: i,
                tree_parent: None,
                tree_parent_edge: None,
                match_state: MatchState::Unmatched,
            })
            .collect();

        let mut flooded_vertices = 0usize;
        let mut blossoms_formed = 0usize;
        let mut blossoms_expanded = 0usize;

        let top_of = |regions: &[Region], mut id: usize| -> usize {
            while let Some(p) = regions[id].parent_blossom {
                id = p;
            }
            id
        };

        let relax_edge = |discovered: &mut BTreeMap<(usize, usize), DefectEdge>,
                          a: usize,
                          b: usize,
                          w: i64,
                          obs: u64| {
            if a == b {
                return;
            }
            let (u, v) = if a < b { (a, b) } else { (b, a) };
            discovered
                .entry((u, v))
                .and_modify(|e| {
                    if w < e.weight {
                        e.weight = w;
                        e.obs_mask = obs;
                    }
                })
                .or_insert(DefectEdge {
                    u,
                    v,
                    weight: w,
                    obs_mask: obs,
                });
        };

        // Helper: settle all RadixHeap vertices for defect `i` with `dist <= max_d`
        let settle_up_to = |i: usize,
                            max_d: i64,
                            frontiers: &mut [DefectFrontier],
                            node_visitors: &mut BTreeMap<usize, Vec<(usize, i64, u64)>>,
                            discovered: &mut BTreeMap<(usize, usize), DefectEdge>,
                            flooded: &mut usize| {
            while let Some(nd) = frontiers[i].peek_next_dist() {
                if nd > max_d {
                    break;
                }
                let Some((d_u64, (node, obs_i))) = frontiers[i].heap.pop() else {
                    break;
                };
                let d_i = d_u64 as i64;
                if frontiers[i].settled.contains_key(&node) {
                    continue;
                }
                frontiers[i].settled.insert(node, (d_i, obs_i));
                *flooded += 1;

                if let Some((bw, bobs)) = self.graph.boundary[node] {
                    let cand_w = d_i + bw;
                    let cand_obs = obs_i ^ bobs;
                    if frontiers[i].best_bnd.is_none_or(|(ew, _)| cand_w < ew) {
                        frontiers[i].best_bnd = Some((cand_w, cand_obs));
                    }
                }

                // Direct meeting at `node`
                if let Some(vis) = node_visitors.get(&node) {
                    for &(j, d_j, obs_j) in vis {
                        relax_edge(discovered, i, j, d_i + d_j, obs_i ^ obs_j);
                    }
                }
                node_visitors.entry(node).or_default().push((i, d_i, obs_i));

                // Edge crossings to neighbors already settled by other defects + push next frontier
                for edge in &self.graph.adj[node] {
                    let next_d = d_i + edge.weight;
                    let next_obs = obs_i ^ edge.obs_mask;
                    if let Some(vis) = node_visitors.get(&edge.to) {
                        for &(j, d_j, obs_j) in vis {
                            if j != i {
                                relax_edge(
                                    discovered,
                                    i,
                                    j,
                                    d_i + edge.weight + d_j,
                                    obs_i ^ edge.obs_mask ^ obs_j,
                                );
                            }
                        }
                    }
                    if !frontiers[i].settled.contains_key(&edge.to)
                        && frontiers[i]
                            .dist
                            .get(&edge.to)
                            .is_none_or(|&(old_d, _)| next_d < old_d)
                    {
                        frontiers[i].dist.insert(edge.to, (next_d, next_obs));
                        frontiers[i].heap.push(next_d as u64, (edge.to, next_obs));
                    }
                }
            }
        };

        // Helper: clear alternating tree labels for every active top-level region belonging to `root`
        let clear_tree = |regions: &mut [Region], root: usize| {
            for r in regions.iter_mut() {
                if r.active && r.parent_blossom.is_none() && r.tree_root == root {
                    r.label = TreeLabel::Free;
                    r.tree_parent = None;
                    r.tree_parent_edge = None;
                }
            }
        };

        // Helper: augment alternating path starting from `start_plus` up to its tree root
        let augment_to_root = |regions: &mut [Region], start_plus: usize, incoming: MatchState| {
            let mut cur = start_plus;
            let mut next_match = incoming;
            loop {
                let old_match = regions[cur].match_state;
                regions[cur].match_state = next_match;
                match old_match {
                    MatchState::Unmatched => break,
                    MatchState::Partner {
                        partner_top: minus_node,
                        ..
                    } => {
                        let parent_plus = regions[minus_node]
                            .tree_parent
                            .expect("Minus node must have a Plus tree parent");
                        let edge_p_to_m = regions[minus_node]
                            .tree_parent_edge
                            .expect("Minus node must have tree_parent_edge");
                        regions[minus_node].match_state = MatchState::Partner {
                            partner_top: parent_plus,
                            edge: edge_p_to_m.reversed(),
                        };
                        cur = parent_plus;
                        next_match = MatchState::Partner {
                            partner_top: minus_node,
                            edge: edge_p_to_m,
                        };
                    }
                    MatchState::Boundary { .. } => break,
                }
            }
        };

        // Helper: find direct child of `blossom_id` that contains original defect `d`
        let child_containing = |regions: &[Region], blossom_id: usize, defect: usize| -> usize {
            let mut cur = defect;
            while let Some(p) = regions[cur].parent_blossom {
                if p == blossom_id {
                    return cur;
                }
                cur = p;
            }
            unreachable!("defect {defect} is not inside blossom {blossom_id}")
        };

        // Main Sparse Blossom Primal-Dual Loop
        let mut iter_guard = 0usize;
        let max_iters = (m + 1) * 64 + 1024;
        loop {
            iter_guard += 1;
            if iter_guard > max_iters {
                return Err("Sparse Blossom exceeded iteration guard".into());
            }

            // Ensure every unmatched top-level region is a Plus root
            let mut any_unmatched = false;
            for (rid, reg) in regions.iter_mut().enumerate() {
                if reg.active
                    && reg.parent_blossom.is_none()
                    && reg.match_state == MatchState::Unmatched
                {
                    any_unmatched = true;
                    if reg.label != TreeLabel::Plus {
                        reg.label = TreeLabel::Plus;
                        reg.tree_root = rid;
                        reg.tree_parent = None;
                        reg.tree_parent_edge = None;
                    }
                }
            }
            if !any_unmatched {
                break;
            }

            // 1. Advance RadixHeap frontiers for all Plus defects up to their current duals
            for i in 0..m {
                let top = top_of(&regions, i);
                if regions[top].label == TreeLabel::Plus {
                    let y_i = regions[i].dual;
                    if y_i >= 0 {
                        settle_up_to(
                            i,
                            y_i,
                            &mut frontiers,
                            &mut node_visitors,
                            &mut discovered_edges,
                            &mut flooded_vertices,
                        );
                    }
                }
            }

            // 2. Process any immediately tight primal actions (boundary, edge, or zero-dual Minus blossom)
            let mut acted = false;

            // 2a. Tight boundary edge on a Plus defect
            for (i, fr) in frontiers.iter().enumerate() {
                let top = top_of(&regions, i);
                if regions[top].label != TreeLabel::Plus {
                    continue;
                }
                if let Some((bw, bobs)) = fr.best_bnd {
                    if regions[i].dual >= bw {
                        let root = regions[top].tree_root;
                        augment_to_root(
                            &mut regions,
                            top,
                            MatchState::Boundary {
                                portal_defect: i,
                                weight: bw,
                                obs_mask: bobs,
                            },
                        );
                        clear_tree(&mut regions, root);
                        acted = true;
                        break;
                    }
                }
            }
            if acted {
                continue;
            }

            // 2b. Tight zero-dual Minus blossom -> Expand!
            let expand_cand = (m..regions.len()).find(|&b| {
                regions[b].active
                    && regions[b].parent_blossom.is_none()
                    && regions[b].label == TreeLabel::Minus
                    && regions[b].dual <= 0
            });
            if let Some(b_id) = expand_cand {
                blossoms_expanded += 1;
                let root = regions[b_id].tree_root;
                let parent_plus = regions[b_id]
                    .tree_parent
                    .expect("Minus blossom must have tree parent");
                let parent_edge = regions[b_id]
                    .tree_parent_edge
                    .expect("Minus blossom must have tree_parent_edge");
                let MatchState::Partner {
                    partner_top: child_plus,
                    edge: match_edge_b_to_child,
                } = regions[b_id].match_state
                else {
                    return Err("Minus blossom must be matched to a partner region".into());
                };
                let children = regions[b_id].children.clone();
                let cyc_edges = regions[b_id].cycle_edges.clone();
                let l = children.len();

                let c_ent = child_containing(&regions, b_id, parent_edge.v);
                let c_ext = child_containing(&regions, b_id, match_edge_b_to_child.u);
                let idx_ent = children.iter().position(|&c| c == c_ent).unwrap();
                let idx_ext = children.iter().position(|&c| c == c_ext).unwrap();

                // Deactivate blossom and detach direct children
                regions[b_id].active = false;
                for &c in &children {
                    regions[c].parent_blossom = None;
                    regions[c].label = TreeLabel::Free;
                    regions[c].tree_parent = None;
                    regions[c].tree_parent_edge = None;
                }

                // Walk even-length arc from idx_ent to idx_ext
                let d_fwd = (idx_ext + l - idx_ent) % l;
                let forward = d_fwd.is_multiple_of(2);
                let d_even = if forward {
                    d_fwd
                } else {
                    (idx_ent + l - idx_ext) % l
                };

                let step_idx = |pos: usize, fwd: bool| -> usize {
                    if fwd {
                        (pos + 1) % l
                    } else {
                        (pos + l - 1) % l
                    }
                };
                let edge_between = |pos: usize, fwd: bool| -> DefectEdge {
                    if fwd {
                        cyc_edges[pos]
                    } else {
                        let prev = (pos + l - 1) % l;
                        cyc_edges[prev].reversed()
                    }
                };

                // Set entry child as Minus connected to parent_plus
                let mut cur_idx = idx_ent;
                regions[children[cur_idx]].label = TreeLabel::Minus;
                regions[children[cur_idx]].tree_root = root;
                regions[children[cur_idx]].tree_parent = Some(parent_plus);
                regions[children[cur_idx]].tree_parent_edge = Some(parent_edge);

                let mut k = 0usize;
                while k < d_even {
                    let c_minus = children[cur_idx];
                    let e_m_to_p = edge_between(cur_idx, forward);
                    let next_idx = step_idx(cur_idx, forward);
                    let c_plus = children[next_idx];

                    let e_p_to_m2 = edge_between(next_idx, forward);
                    let next2_idx = step_idx(next_idx, forward);
                    let c_minus2 = children[next2_idx];

                    // Match c_minus <-> c_plus along cycle edge
                    regions[c_minus].match_state = MatchState::Partner {
                        partner_top: c_plus,
                        edge: e_m_to_p,
                    };
                    regions[c_plus].match_state = MatchState::Partner {
                        partner_top: c_minus,
                        edge: e_m_to_p.reversed(),
                    };
                    regions[c_plus].label = TreeLabel::Plus;
                    regions[c_plus].tree_root = root;
                    regions[c_plus].tree_parent = Some(c_minus);
                    regions[c_plus].tree_parent_edge = Some(e_m_to_p);

                    regions[c_minus2].label = TreeLabel::Minus;
                    regions[c_minus2].tree_root = root;
                    regions[c_minus2].tree_parent = Some(c_plus);
                    regions[c_minus2].tree_parent_edge = Some(e_p_to_m2);

                    cur_idx = next2_idx;
                    k += 2;
                }

                // Exit child is Minus matched to child_plus
                regions[c_ext].match_state = MatchState::Partner {
                    partner_top: child_plus,
                    edge: match_edge_b_to_child,
                };
                regions[child_plus].match_state = MatchState::Partner {
                    partner_top: c_ext,
                    edge: match_edge_b_to_child.reversed(),
                };
                regions[child_plus].tree_parent = Some(c_ext);
                regions[child_plus].tree_parent_edge = Some(match_edge_b_to_child);

                // Pair off-arc children as Frozen matched pairs
                let opp_fwd = !forward;
                let mut p_idx = step_idx(idx_ent, opp_fwd);
                while p_idx != idx_ext {
                    let c_a = children[p_idx];
                    let e_ab = edge_between(p_idx, opp_fwd);
                    let q_idx = step_idx(p_idx, opp_fwd);
                    let c_b = children[q_idx];
                    regions[c_a].match_state = MatchState::Partner {
                        partner_top: c_b,
                        edge: e_ab,
                    };
                    regions[c_b].match_state = MatchState::Partner {
                        partner_top: c_a,
                        edge: e_ab.reversed(),
                    };
                    p_idx = step_idx(q_idx, opp_fwd);
                }

                // Update any tree children that previously pointed to b_id
                let all_len = regions.len();
                for r_id in 0..all_len {
                    if regions[r_id].active
                        && regions[r_id].parent_blossom.is_none()
                        && regions[r_id].tree_parent == Some(b_id)
                    {
                        if let Some(pe) = regions[r_id].tree_parent_edge {
                            let new_p = top_of(&regions, pe.u);
                            regions[r_id].tree_parent = Some(new_p);
                        }
                    }
                }
                continue;
            }

            // 2c. Tight discovered edge involving at least one Plus top-level region
            let tight_edge = discovered_edges.values().copied().find(|e| {
                let ru = top_of(&regions, e.u);
                let rv = top_of(&regions, e.v);
                if ru == rv {
                    return false;
                }
                let slack = e.weight - regions[e.u].dual - regions[e.v].dual;
                if slack > 0 {
                    return false;
                }
                let lu = regions[ru].label;
                let lv = regions[rv].label;
                (lu == TreeLabel::Plus && lv != TreeLabel::Minus)
                    || (lv == TreeLabel::Plus && lu != TreeLabel::Minus)
            });

            if let Some(raw_e) = tight_edge {
                let ru0 = top_of(&regions, raw_e.u);
                let rv0 = top_of(&regions, raw_e.v);
                let (e, ru, rv) = if regions[ru0].label == TreeLabel::Plus {
                    (raw_e, ru0, rv0)
                } else {
                    (raw_e.reversed(), rv0, ru0)
                };

                match regions[rv].label {
                    TreeLabel::Free => match regions[rv].match_state {
                        MatchState::Boundary { .. } => {
                            // Augment into boundary-matched region (detaches rv from boundary!)
                            let root_u = regions[ru].tree_root;
                            augment_to_root(
                                &mut regions,
                                ru,
                                MatchState::Partner {
                                    partner_top: rv,
                                    edge: e,
                                },
                            );
                            regions[rv].match_state = MatchState::Partner {
                                partner_top: ru,
                                edge: e.reversed(),
                            };
                            clear_tree(&mut regions, root_u);
                        }
                        MatchState::Partner {
                            partner_top: rw,
                            edge: match_v_to_w,
                        } => {
                            // Grow alternating tree: rv becomes Minus, rw becomes Plus
                            let root_u = regions[ru].tree_root;
                            regions[rv].label = TreeLabel::Minus;
                            regions[rv].tree_root = root_u;
                            regions[rv].tree_parent = Some(ru);
                            regions[rv].tree_parent_edge = Some(e);

                            regions[rw].label = TreeLabel::Plus;
                            regions[rw].tree_root = root_u;
                            regions[rw].tree_parent = Some(rv);
                            regions[rw].tree_parent_edge = Some(match_v_to_w);
                        }
                        MatchState::Unmatched => {
                            let root_u = regions[ru].tree_root;
                            augment_to_root(
                                &mut regions,
                                ru,
                                MatchState::Partner {
                                    partner_top: rv,
                                    edge: e,
                                },
                            );
                            regions[rv].match_state = MatchState::Partner {
                                partner_top: ru,
                                edge: e.reversed(),
                            };
                            clear_tree(&mut regions, root_u);
                        }
                    },
                    TreeLabel::Plus => {
                        let root_u = regions[ru].tree_root;
                        let root_v = regions[rv].tree_root;
                        if root_u != root_v {
                            // Augment between two distinct alternating trees!
                            augment_to_root(
                                &mut regions,
                                ru,
                                MatchState::Partner {
                                    partner_top: rv,
                                    edge: e,
                                },
                            );
                            augment_to_root(
                                &mut regions,
                                rv,
                                MatchState::Partner {
                                    partner_top: ru,
                                    edge: e.reversed(),
                                },
                            );
                            clear_tree(&mut regions, root_u);
                            clear_tree(&mut regions, root_v);
                        } else {
                            // Same alternating tree -> Contract odd-cycle Blossom!
                            blossoms_formed += 1;
                            let mut anc_u = Vec::new();
                            let mut cur = ru;
                            loop {
                                anc_u.push(cur);
                                if let Some(p) = regions[cur].tree_parent {
                                    cur = p;
                                } else {
                                    break;
                                }
                            }
                            let mut anc_v = Vec::new();
                            let mut cur_v = rv;
                            let lca = loop {
                                if anc_u.contains(&cur_v) {
                                    break cur_v;
                                }
                                anc_v.push(cur_v);
                                cur_v = regions[cur_v]
                                    .tree_parent
                                    .expect("same-tree nodes must share LCA");
                            };
                            let lca_pos_u = anc_u.iter().position(|&x| x == lca).unwrap();
                            // Build cycle: lca -> ... -> ru -> rv -> ... -> lca
                            let mut cyc = Vec::new();
                            let mut cyc_edges = Vec::new();
                            for pos in (0..=lca_pos_u).rev() {
                                cyc.push(anc_u[pos]);
                                if pos > 0 {
                                    let child = anc_u[pos - 1];
                                    cyc_edges.push(
                                        regions[child]
                                            .tree_parent_edge
                                            .expect("tree child must have parent edge"),
                                    );
                                }
                            }
                            cyc_edges.push(e);
                            for &node_v in &anc_v {
                                cyc.push(node_v);
                                cyc_edges.push(
                                    regions[node_v]
                                        .tree_parent_edge
                                        .expect("tree child must have parent edge")
                                        .reversed(),
                                );
                            }
                            debug_assert!(cyc.len() >= 3 && !cyc.len().is_multiple_of(2));

                            let new_b = regions.len();
                            let lca_parent = regions[lca].tree_parent;
                            let lca_parent_edge = regions[lca].tree_parent_edge;
                            let lca_match = regions[lca].match_state;

                            for &c in &cyc {
                                regions[c].parent_blossom = Some(new_b);
                                regions[c].label = TreeLabel::Free;
                                regions[c].tree_parent = None;
                                regions[c].tree_parent_edge = None;
                            }

                            regions.push(Region {
                                active: true,
                                dual: 0,
                                parent_blossom: None,
                                children: cyc.clone(),
                                cycle_edges: cyc_edges,
                                label: TreeLabel::Plus,
                                tree_root: root_u,
                                tree_parent: lca_parent,
                                tree_parent_edge: lca_parent_edge,
                                match_state: lca_match,
                            });

                            // Re-point external partner of LCA (if any) to new_b
                            if let MatchState::Partner { partner_top, .. } = lca_match {
                                if let MatchState::Partner {
                                    partner_top: ref mut pt,
                                    ..
                                } = regions[partner_top].match_state
                                {
                                    *pt = new_b;
                                }
                            }
                            // Re-point any tree nodes whose tree_parent or tree_root was in cyc
                            for (rid, reg) in regions.iter_mut().enumerate() {
                                if rid == new_b || !reg.active {
                                    continue;
                                }
                                if reg.parent_blossom.is_none() {
                                    if let Some(tp) = reg.tree_parent {
                                        if cyc.contains(&tp) {
                                            reg.tree_parent = Some(new_b);
                                        }
                                    }
                                    if lca == root_u && reg.tree_root == root_u {
                                        reg.tree_root = new_b;
                                    }
                                }
                            }
                            if lca == root_u {
                                regions[new_b].tree_root = new_b;
                            }
                        }
                    }
                    TreeLabel::Minus => {}
                }
                continue;
            }

            // 3. No tight action available -> compute exact dual step delta
            let mut delta = i64::MAX;

            // 3a. Next RadixHeap flooder settlement for any Plus defect
            for (i, fr) in frontiers.iter_mut().enumerate() {
                let top = top_of(&regions, i);
                if regions[top].label == TreeLabel::Plus {
                    if let Some(next_d) = fr.peek_next_dist() {
                        let gap = next_d - regions[i].dual;
                        if gap > 0 && gap < delta {
                            delta = gap;
                        }
                    }
                    if let Some((bw, _)) = fr.best_bnd {
                        let gap = bw - regions[i].dual;
                        if gap > 0 && gap < delta {
                            delta = gap;
                        }
                    }
                }
            }

            // 3b. Discovered edges involving at least one Plus region
            for e in discovered_edges.values() {
                let ru = top_of(&regions, e.u);
                let rv = top_of(&regions, e.v);
                if ru == rv {
                    continue;
                }
                let slack = e.weight - regions[e.u].dual - regions[e.v].dual;
                let lu = regions[ru].label;
                let lv = regions[rv].label;
                if lu == TreeLabel::Plus && lv == TreeLabel::Plus {
                    let d = slack / 2;
                    if d > 0 && d < delta {
                        delta = d;
                    }
                } else if ((lu == TreeLabel::Plus && lv == TreeLabel::Free)
                    || (lv == TreeLabel::Plus && lu == TreeLabel::Free))
                    && slack > 0
                    && slack < delta
                {
                    delta = slack;
                }
            }

            // 3c. Shrinking Minus blossoms approaching dual == 0
            for reg in regions.iter().skip(m) {
                if reg.active && reg.parent_blossom.is_none() && reg.label == TreeLabel::Minus {
                    let d = reg.dual / 2;
                    if d > 0 && d < delta {
                        delta = d;
                    }
                }
            }

            if delta == i64::MAX || delta <= 0 {
                return Err(
                    "Sparse Blossom encountered unmatchable odd defect component with no boundary"
                        .into(),
                );
            }

            // 4. Apply dual update delta
            for i in 0..m {
                let top = top_of(&regions, i);
                match regions[top].label {
                    TreeLabel::Plus => regions[i].dual += delta,
                    TreeLabel::Minus => regions[i].dual -= delta,
                    TreeLabel::Free => {}
                }
            }
            for reg in regions.iter_mut().skip(m) {
                if reg.active && reg.parent_blossom.is_none() {
                    match reg.label {
                        TreeLabel::Plus => reg.dual += 2 * delta,
                        TreeLabel::Minus => reg.dual -= 2 * delta,
                        TreeLabel::Free => {}
                    }
                }
            }
        }

        // 5. Post-Expansion: recursively unpack every remaining active blossom from outermost in
        while let Some(b_id) = (m..regions.len())
            .rev()
            .find(|&b| regions[b].active && regions[b].parent_blossom.is_none())
        {
            let ext_match = regions[b_id].match_state;
            let portal_defect = match ext_match {
                MatchState::Boundary { portal_defect, .. } => portal_defect,
                MatchState::Partner { edge, .. } => edge.u,
                MatchState::Unmatched => {
                    return Err("internal error: unmatched blossom after termination".into())
                }
            };
            let children = regions[b_id].children.clone();
            let cyc_edges = regions[b_id].cycle_edges.clone();
            let l = children.len();
            let c_ext = child_containing(&regions, b_id, portal_defect);
            let idx_ext = children.iter().position(|&c| c == c_ext).unwrap();

            regions[b_id].active = false;
            for &c in &children {
                regions[c].parent_blossom = None;
            }

            regions[c_ext].match_state = ext_match;
            if let MatchState::Partner { partner_top, .. } = ext_match {
                if let MatchState::Partner {
                    partner_top: ref mut pt,
                    ..
                } = regions[partner_top].match_state
                {
                    *pt = c_ext;
                }
            }

            // Match the remaining even number of cycle children in adjacent pairs
            let mut offset = 1usize;
            while offset < l {
                let ia = (idx_ext + offset) % l;
                let ib = (idx_ext + offset + 1) % l;
                let ca = children[ia];
                let cb = children[ib];
                let e_ab = cyc_edges[ia];
                regions[ca].match_state = MatchState::Partner {
                    partner_top: cb,
                    edge: e_ab,
                };
                regions[cb].match_state = MatchState::Partner {
                    partner_top: ca,
                    edge: e_ab.reversed(),
                };
                offset += 2;
            }
        }

        // 6. Extract final defect pairings, exact total weight, and XOR observable mask
        let mut matched_pairs = Vec::new();
        let mut total_even_weight = 0i64;
        let mut obs_mask = 0u64;
        let mut visited = vec![false; m];

        for i in 0..m {
            if visited[i] {
                continue;
            }
            match regions[i].match_state {
                MatchState::Boundary {
                    weight,
                    obs_mask: bobs,
                    ..
                } => {
                    visited[i] = true;
                    total_even_weight += weight;
                    obs_mask ^= bobs;
                    matched_pairs.push((defects[i], None));
                }
                MatchState::Partner {
                    partner_top: j,
                    edge,
                } => {
                    visited[i] = true;
                    visited[j] = true;
                    total_even_weight += edge.weight;
                    obs_mask ^= edge.obs_mask;
                    matched_pairs
                        .push((defects[i].min(defects[j]), Some(defects[i].max(defects[j]))));
                }
                MatchState::Unmatched => {
                    return Err("internal error: defect left unmatched after post-expansion".into());
                }
            }
        }

        Ok(BlossomDecodeResult {
            matched_pairs,
            total_weight: total_even_weight / 2,
            observable_mask: obs_mask,
            flooded_vertices,
            blossoms_formed,
            blossoms_expanded,
        })
    }
}

// ---------------------------------------------------------------------------
// DEM Monte Carlo Sampler & Built-In Presets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlossomBenchmarkReport {
    pub code_name: String,
    pub distance: usize,
    pub rounds: usize,
    pub num_detectors: usize,
    pub num_mechanisms: usize,
    pub shots: usize,
    pub logical_errors: usize,
    pub logical_error_rate: f64,
    pub mean_defects_per_shot: f64,
    pub mean_flooded_vertices_per_shot: f64,
    pub total_blossoms_formed: usize,
    pub dem_text_bytes: usize,
}

/// Sample `shots` error realizations from `dem` and decode every shot with `SparseBlossomDecoder`.
pub fn benchmark_dem_with_sparse_blossom(
    code_name: &str,
    distance: usize,
    rounds: usize,
    dem: &DetectorErrorModel,
    shots: usize,
    seed: u64,
) -> Result<BlossomBenchmarkReport, String> {
    if shots == 0 {
        return Err("shots must be >= 1".into());
    }
    let decoder = SparseBlossomDecoder::from_dem(dem);
    let mut rng = SplitMix64::new(seed);
    let mut det_flags = vec![false; dem.num_detectors];
    let mut active_dets = Vec::new();
    let mut logical_errors = 0usize;
    let mut total_defects = 0usize;
    let mut total_flooded = 0usize;
    let mut total_blossoms = 0usize;

    for _ in 0..shots {
        det_flags.fill(false);
        active_dets.clear();
        let mut true_obs = 0u64;
        for mech in &dem.mechanisms {
            if rng.next_f64() < mech.prob {
                for &d in &mech.detectors {
                    det_flags[d] = !det_flags[d];
                }
                for &o in &mech.observables {
                    if o < 64 {
                        true_obs ^= 1u64 << o;
                    }
                }
            }
        }
        for (d, &fired) in det_flags.iter().enumerate() {
            if fired {
                active_dets.push(d);
            }
        }
        total_defects += active_dets.len();
        let res = decoder.decode(&active_dets)?;
        total_flooded += res.flooded_vertices;
        total_blossoms += res.blossoms_formed;
        if res.observable_mask != true_obs {
            logical_errors += 1;
        }
    }

    let dem_text = export_dem_text(dem);
    Ok(BlossomBenchmarkReport {
        code_name: code_name.into(),
        distance,
        rounds,
        num_detectors: dem.num_detectors,
        num_mechanisms: dem.mechanisms.len(),
        shots,
        logical_errors,
        logical_error_rate: (logical_errors as f64) / (shots as f64),
        mean_defects_per_shot: (total_defects as f64) / (shots as f64),
        mean_flooded_vertices_per_shot: (total_flooded as f64) / (shots as f64),
        total_blossoms_formed: total_blossoms,
        dem_text_bytes: dem_text.len(),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "presetKind", rename_all = "snake_case")]
pub enum QecDemPresetReport {
    Benchmark {
        preset: String,
        report: BlossomBenchmarkReport,
    },
}

/// Execute built-in V2-5.3 circuit-to-DEM & Sparse Blossom MWPM presets (up to distance 17).
pub fn run_qec_dem_preset(preset: &str) -> Result<QecDemPresetReport, String> {
    match preset {
        "repetition_dem_d5" => {
            let circ = build_repetition_memory_circuit(5, 5, 0.015, 0.015)?;
            let dem = compile_circuit_to_dem(&circ)?;
            let report = benchmark_dem_with_sparse_blossom("repetition_d5", 5, 5, &dem, 400, 101)?;
            Ok(QecDemPresetReport::Benchmark {
                preset: preset.into(),
                report,
            })
        }
        "surface_dem_d5_blossom" => {
            let circ = build_surface_memory_circuit(5, 5, 0.006, 0.006)?;
            let dem = compile_circuit_to_dem(&circ)?;
            let report =
                benchmark_dem_with_sparse_blossom("rotated_surface_d5", 5, 5, &dem, 300, 202)?;
            Ok(QecDemPresetReport::Benchmark {
                preset: preset.into(),
                report,
            })
        }
        "surface_dem_d17_blossom" => {
            let circ = build_surface_memory_circuit(17, 17, 0.002, 0.002)?;
            let dem = compile_circuit_to_dem(&circ)?;
            let report =
                benchmark_dem_with_sparse_blossom("rotated_surface_d17", 17, 17, &dem, 12, 303)?;
            Ok(QecDemPresetReport::Benchmark {
                preset: preset.into(),
                report,
            })
        }
        other => Err(format!("unsupported qecDemDecode preset '{other}'")),
    }
}

/// V3-080 bridge: decode a `DetectorErrorModel` via the decoupled `GraphFlooder` /
/// `AlternatingTreeMatcher` Sparse Blossom engine (with negative-weight and erasure support).
pub fn decode_dem_with_production_blossom(
    dem: &DetectorErrorModel,
    detection_events: &[usize],
) -> Result<crate::qec_decoders::DecodedMatchingResult, String> {
    let g = crate::qec_decoders::WeightedMatchingGraph::from_dem(dem, 100.0)?;
    crate::qec_decoders::decode_sparse_blossom_weighted(&g, detection_events)
}
