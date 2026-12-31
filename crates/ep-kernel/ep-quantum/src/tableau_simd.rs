//! TODO V3-079 — Bit-Packed SIMD Stabilizer Tableau & Shot-Parallel Pauli-Frame QEC Engine.
//!
//! Provides:
//! - Safe `#![forbid(unsafe_code)]`, 32-byte aligned 256-bit and 1024-bit word blocks
//!   (`[u64; 4]` / `[u64; 16]`) with auto-vectorizable bitwise XOR/AND loops and
//!   wasm32-compatible deterministic execution (`BTreeMap`/`BTreeSet` + `SplitMix64`).
//! - Exact Aaronson–Gottesman stabilizer tableau (`StabilizerTableau`) with destabilizers,
//!   stabilizers, exact `i`-phase `rowsum`, Clifford gates, single-qubit measurements,
//!   multi-qubit Pauli-product measurements (`MPP`), and exact symbolic zero-noise
//!   detector determinism verification (fail-closed on non-deterministic detectors).
//! - Shot-parallel bit-packed Pauli-frame simulator (`PauliFrameSim<4>` for `W = 256` and
//!   `PauliFrameSim<16>` for `W = 1024`) with geometric-skip sparse error sampling
//!   (`O(p * W)` expected work), sweep bits, heralded erasure flags, and
//!   `CORRELATED_ERROR` / `ELSE_CORRELATED_ERROR` chain semantics.
//! - Full QEC circuit grammar parser (nested `REPEAT`, `MPP` with `!` and `*`,
//!   `DEPOLARIZE1/2`, `PAULI_CHANNEL_1/2`, `CORRELATED_ERROR`/`ELSE_CORRELATED_ERROR`,
//!   `HERALDED_ERASE`, `DETECTOR(x,y,t)`, `OBSERVABLE_INCLUDE`, `SHIFT_COORDS`,
//!   `QUBIT_COORDS`, `TICK`) and exact reverse-frame circuit-to-DEM compiler.

use crate::dem_blossom::{DemDetectorCoord, DemErrorMechanism, DetectorErrorModel};
use crate::trajectory_sim::SplitMix64;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------------------
// Aligned Safe SIMD Word Arrays (Zero Unsafe, Portable Across Native & WASM32)
// ---------------------------------------------------------------------------

/// 256-bit aligned safe word block (`W = 256` shots or 256 tableau columns).
#[repr(align(32))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Word256(pub [u64; 4]);

impl Word256 {
    pub const ZERO: Self = Self([0u64; 4]);

    #[inline]
    pub fn bitxor_assign(&mut self, rhs: &Self) {
        for i in 0..4 {
            self.0[i] ^= rhs.0[i];
        }
    }

    #[inline]
    pub fn get_bit(&self, idx: usize) -> bool {
        (self.0[idx >> 6] >> (idx & 63)) & 1 != 0
    }

    #[inline]
    pub fn set_bit(&mut self, idx: usize, val: bool) {
        let mask = 1u64 << (idx & 63);
        if val {
            self.0[idx >> 6] |= mask;
        } else {
            self.0[idx >> 6] &= !mask;
        }
    }

    #[inline]
    pub fn flip_bit(&mut self, idx: usize) {
        self.0[idx >> 6] ^= 1u64 << (idx & 63);
    }

    #[inline]
    pub fn count_ones(&self) -> u32 {
        self.0[0].count_ones()
            + self.0[1].count_ones()
            + self.0[2].count_ones()
            + self.0[3].count_ones()
    }
}

/// 32-byte aligned `WORDS * 64`-bit shot vector (`WORDS = 4` => 256, `WORDS = 16` => 1024).
#[repr(align(32))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlignedWords<const WORDS: usize>(pub [u64; WORDS]);

impl<const WORDS: usize> Default for AlignedWords<WORDS> {
    fn default() -> Self {
        Self([0u64; WORDS])
    }
}

impl<const WORDS: usize> AlignedWords<WORDS> {
    #[inline]
    pub fn zero() -> Self {
        Self([0u64; WORDS])
    }

    #[inline]
    pub fn clear(&mut self) {
        self.0.fill(0);
    }

    #[inline]
    pub fn bitxor_assign(&mut self, rhs: &Self) {
        for i in 0..WORDS {
            self.0[i] ^= rhs.0[i];
        }
    }

    #[inline]
    pub fn bitor_assign(&mut self, rhs: &Self) {
        for i in 0..WORDS {
            self.0[i] |= rhs.0[i];
        }
    }

    #[inline]
    pub fn get_bit(&self, idx: usize) -> bool {
        (self.0[idx >> 6] >> (idx & 63)) & 1 != 0
    }

    #[inline]
    pub fn set_bit(&mut self, idx: usize, val: bool) {
        let mask = 1u64 << (idx & 63);
        if val {
            self.0[idx >> 6] |= mask;
        } else {
            self.0[idx >> 6] &= !mask;
        }
    }

    #[inline]
    pub fn flip_bit(&mut self, idx: usize) {
        self.0[idx >> 6] ^= 1u64 << (idx & 63);
    }

    #[inline]
    pub fn count_ones(&self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }
}

/// 1024-bit aligned word block (`W = 1024` shots per batch).
pub type Word1024 = AlignedWords<16>;

// ---------------------------------------------------------------------------
// QEC Circuit Grammar IR & Parser (Nested REPEAT, MPP, Channels, Erasures)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauliTermKind {
    X,
    Y,
    Z,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PauliTarget {
    pub pauli: PauliTermKind,
    pub qubit: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum QecOp {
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
    SqrtX {
        targets: Vec<usize>,
    },
    SqrtY {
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
    /// Controlled Pauli gate driven by a classical sweep bit (`CX sweep[k] q`, `X sweep[k] q`, `Z sweep[k] q`).
    SweepPauli {
        pauli: PauliTermKind,
        sweep_index: usize,
        qubit: usize,
    },
    ResetZ {
        targets: Vec<usize>,
    },
    MeasureZ {
        targets: Vec<usize>,
    },
    MeasureX {
        targets: Vec<usize>,
    },
    MeasureY {
        targets: Vec<usize>,
    },
    MeasureResetZ {
        targets: Vec<usize>,
    },
    /// Multi-qubit Pauli-product measurement (e.g. `MPP !X0*Y1*Z2 Z3*Z4`).
    Mpp {
        products: Vec<(bool, Vec<PauliTarget>)>,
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
    PauliChannel1 {
        px: f64,
        py: f64,
        pz: f64,
        targets: Vec<usize>,
    },
    /// 15 non-identity two-qubit Pauli probabilities ordered as:
    /// IX, IY, IZ, XI, XX, XY, XZ, YI, YX, YY, YZ, ZI, ZX, ZY, ZZ.
    PauliChannel2 {
        probs: [f64; 15],
        pairs: Vec<(usize, usize)>,
    },
    CorrelatedError {
        prob: f64,
        terms: Vec<PauliTarget>,
    },
    ElseCorrelatedError {
        prob: f64,
        terms: Vec<PauliTarget>,
    },
    HeraldedErase {
        prob: f64,
        targets: Vec<usize>,
    },
    Detector {
        coords: Vec<f64>,
        rec_offsets: Vec<isize>,
    },
    ObservableInclude {
        index: usize,
        rec_offsets: Vec<isize>,
    },
    ShiftCoords {
        shifts: Vec<f64>,
    },
    QubitCoords {
        coords: Vec<f64>,
        qubit: usize,
    },
    Repeat {
        count: usize,
        body: Vec<QecOp>,
    },
    Tick,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QecCircuit {
    pub ops: Vec<QecOp>,
}

fn validate_prob(name: &str, p: f64) -> Result<(), String> {
    if !p.is_finite() || !(0.0..=1.0).contains(&p) {
        return Err(format!(
            "invalid probability {name}={p}: must be finite and in [0.0, 1.0]"
        ));
    }
    Ok(())
}

fn validate_pauli_targets_unique(terms: &[PauliTarget], ctx: &str) -> Result<(), String> {
    if terms.is_empty() {
        return Err(format!("{ctx}: Pauli product must not be empty"));
    }
    let mut seen = BTreeSet::new();
    for t in terms {
        if !seen.insert(t.qubit) {
            return Err(format!(
                "{ctx}: duplicate qubit target {} in Pauli product",
                t.qubit
            ));
        }
    }
    Ok(())
}

fn validate_ops(ops: &[QecOp]) -> Result<(), String> {
    for op in ops {
        match op {
            QecOp::Cx { pairs }
            | QecOp::Cz { pairs }
            | QecOp::Swap { pairs }
            | QecOp::Depolarize2 { pairs, .. }
            | QecOp::PauliChannel2 { pairs, .. } => {
                for &(a, b) in pairs {
                    if a == b {
                        return Err(format!(
                            "two-qubit operation cannot target the same qubit {a} twice"
                        ));
                    }
                }
                if let QecOp::Depolarize2 { prob, .. } = op {
                    validate_prob("DEPOLARIZE2", *prob)?;
                }
                if let QecOp::PauliChannel2 { probs, .. } = op {
                    let mut sum = 0.0;
                    for (idx, &p) in probs.iter().enumerate() {
                        validate_prob(&format!("PAULI_CHANNEL_2[{idx}]"), p)?;
                        sum += p;
                    }
                    if sum > 1.0 + 1e-12 {
                        return Err(format!(
                            "PAULI_CHANNEL_2 probabilities sum to {sum:.12} > 1.0"
                        ));
                    }
                }
            }
            QecOp::XError { prob, .. } => validate_prob("X_ERROR", *prob)?,
            QecOp::YError { prob, .. } => validate_prob("Y_ERROR", *prob)?,
            QecOp::ZError { prob, .. } => validate_prob("Z_ERROR", *prob)?,
            QecOp::Depolarize1 { prob, .. } => validate_prob("DEPOLARIZE1", *prob)?,
            QecOp::PauliChannel1 { px, py, pz, .. } => {
                validate_prob("PAULI_CHANNEL_1.px", *px)?;
                validate_prob("PAULI_CHANNEL_1.py", *py)?;
                validate_prob("PAULI_CHANNEL_1.pz", *pz)?;
                let sum = px + py + pz;
                if sum > 1.0 + 1e-12 {
                    return Err(format!(
                        "PAULI_CHANNEL_1 probabilities sum to {sum:.12} > 1.0"
                    ));
                }
            }
            QecOp::CorrelatedError { prob, terms } => {
                validate_prob("CORRELATED_ERROR", *prob)?;
                validate_pauli_targets_unique(terms, "CORRELATED_ERROR")?;
            }
            QecOp::ElseCorrelatedError { prob, terms } => {
                validate_prob("ELSE_CORRELATED_ERROR", *prob)?;
                validate_pauli_targets_unique(terms, "ELSE_CORRELATED_ERROR")?;
            }
            QecOp::HeraldedErase { prob, .. } => validate_prob("HERALDED_ERASE", *prob)?,
            QecOp::Mpp { products } => {
                if products.is_empty() {
                    return Err("MPP requires at least one Pauli product".into());
                }
                for (_, terms) in products {
                    validate_pauli_targets_unique(terms, "MPP")?;
                }
            }
            QecOp::Detector { rec_offsets, .. } => {
                for &off in rec_offsets {
                    if off >= 0 {
                        return Err(format!("DETECTOR rec offset must be negative, got {off}"));
                    }
                }
            }
            QecOp::ObservableInclude { rec_offsets, .. } => {
                for &off in rec_offsets {
                    if off >= 0 {
                        return Err(format!(
                            "OBSERVABLE_INCLUDE rec offset must be negative, got {off}"
                        ));
                    }
                }
            }
            QecOp::Repeat { count, body } => {
                if *count == 0 {
                    return Err("REPEAT count must be >= 1".into());
                }
                validate_ops(body)?;
            }
            _ => {}
        }
    }
    Ok(())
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
            if !v.is_finite() {
                return Err(format!("non-finite float parameter in '{token}'"));
            }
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

fn parse_pauli_term(tok: &str) -> Result<PauliTarget, String> {
    let mut chars = tok.chars();
    let p_ch = chars
        .next()
        .ok_or_else(|| "empty Pauli term token".to_string())?;
    let pauli = match p_ch.to_ascii_uppercase() {
        'X' => PauliTermKind::X,
        'Y' => PauliTermKind::Y,
        'Z' => PauliTermKind::Z,
        _ => return Err(format!("invalid Pauli letter in '{tok}'")),
    };
    let rest: String = chars.collect();
    let qubit = rest
        .parse::<usize>()
        .map_err(|_| format!("invalid qubit index in Pauli term '{tok}'"))?;
    Ok(PauliTarget { pauli, qubit })
}

fn parse_mpp_products(tokens: &[&str]) -> Result<Vec<(bool, Vec<PauliTarget>)>, String> {
    if tokens.is_empty() {
        return Err("MPP requires at least one Pauli product argument".into());
    }
    let mut products = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        let mut raw = tokens[i];
        let invert = if let Some(stripped) = raw.strip_prefix('!') {
            raw = stripped;
            true
        } else {
            false
        };
        let mut terms = Vec::new();
        for piece in raw.split('*') {
            if piece.is_empty() {
                return Err(format!(
                    "malformed '*' combiner in MPP token '{}'",
                    tokens[i]
                ));
            }
            terms.push(parse_pauli_term(piece)?);
        }
        validate_pauli_targets_unique(&terms, "MPP")?;
        products.push((invert, terms));
        i += 1;
    }
    Ok(products)
}

fn parse_sweep_token(tok: &str) -> Option<usize> {
    tok.strip_prefix("sweep[")
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|inner| inner.parse::<usize>().ok())
}

fn parse_qec_block(
    lines: &[&str],
    idx: &mut usize,
    expect_close: bool,
) -> Result<Vec<QecOp>, String> {
    let mut ops = Vec::new();
    while *idx < lines.len() {
        let raw = lines[*idx];
        *idx += 1;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == "}" {
            if !expect_close {
                return Err("unexpected '}' outside REPEAT block".into());
            }
            return Ok(ops);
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
                .map_err(|_| "invalid REPEAT iteration count".to_string())?;
            if count == 0 {
                return Err("REPEAT count must be >= 1".into());
            }
            if tokens.get(2).copied() != Some("{") {
                return Err("REPEAT must be followed by '{'".into());
            }
            let body = parse_qec_block(lines, idx, true)?;
            ops.push(QecOp::Repeat { count, body });
            continue;
        }

        let (name_raw, params) = parse_paren_args(tokens[0])?;
        let name = name_raw.to_ascii_uppercase();
        let rest = &tokens[1..];
        let op = match name.as_str() {
            "H" => QecOp::H {
                targets: parse_targets(rest)?,
            },
            "S" => QecOp::S {
                targets: parse_targets(rest)?,
            },
            "S_DAG" => QecOp::SDag {
                targets: parse_targets(rest)?,
            },
            "SQRT_X" => QecOp::SqrtX {
                targets: parse_targets(rest)?,
            },
            "SQRT_Y" => QecOp::SqrtY {
                targets: parse_targets(rest)?,
            },
            "X" => QecOp::X {
                targets: parse_targets(rest)?,
            },
            "Y" => QecOp::Y {
                targets: parse_targets(rest)?,
            },
            "Z" => QecOp::Z {
                targets: parse_targets(rest)?,
            },
            "CX" | "CNOT" => {
                if rest.len() == 2 {
                    if let Some(sw) = parse_sweep_token(rest[0]) {
                        let q = rest[1]
                            .parse::<usize>()
                            .map_err(|_| format!("invalid qubit target '{}'", rest[1]))?;
                        ops.push(QecOp::SweepPauli {
                            pauli: PauliTermKind::X,
                            sweep_index: sw,
                            qubit: q,
                        });
                        continue;
                    }
                }
                QecOp::Cx {
                    pairs: parse_pairs(rest)?,
                }
            }
            "CZ" => {
                if rest.len() == 2 {
                    if let Some(sw) = parse_sweep_token(rest[0]) {
                        let q = rest[1]
                            .parse::<usize>()
                            .map_err(|_| format!("invalid qubit target '{}'", rest[1]))?;
                        ops.push(QecOp::SweepPauli {
                            pauli: PauliTermKind::Z,
                            sweep_index: sw,
                            qubit: q,
                        });
                        continue;
                    }
                }
                QecOp::Cz {
                    pairs: parse_pairs(rest)?,
                }
            }
            "SWAP" => QecOp::Swap {
                pairs: parse_pairs(rest)?,
            },
            "R" | "RZ" => QecOp::ResetZ {
                targets: parse_targets(rest)?,
            },
            "M" | "MZ" => QecOp::MeasureZ {
                targets: parse_targets(rest)?,
            },
            "MX" => QecOp::MeasureX {
                targets: parse_targets(rest)?,
            },
            "MY" => QecOp::MeasureY {
                targets: parse_targets(rest)?,
            },
            "MR" | "MRZ" => QecOp::MeasureResetZ {
                targets: parse_targets(rest)?,
            },
            "MPP" => QecOp::Mpp {
                products: parse_mpp_products(rest)?,
            },
            "X_ERROR" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "X_ERROR missing probability".to_string())?;
                QecOp::XError {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "Y_ERROR" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "Y_ERROR missing probability".to_string())?;
                QecOp::YError {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "Z_ERROR" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "Z_ERROR missing probability".to_string())?;
                QecOp::ZError {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "DEPOLARIZE1" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "DEPOLARIZE1 missing probability".to_string())?;
                QecOp::Depolarize1 {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "DEPOLARIZE2" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "DEPOLARIZE2 missing probability".to_string())?;
                QecOp::Depolarize2 {
                    prob,
                    pairs: parse_pairs(rest)?,
                }
            }
            "PAULI_CHANNEL_1" => {
                if params.len() != 3 {
                    return Err(
                        "PAULI_CHANNEL_1 expects exactly 3 probabilities (px, py, pz)".into(),
                    );
                }
                QecOp::PauliChannel1 {
                    px: params[0],
                    py: params[1],
                    pz: params[2],
                    targets: parse_targets(rest)?,
                }
            }
            "PAULI_CHANNEL_2" => {
                if params.len() != 15 {
                    return Err("PAULI_CHANNEL_2 expects exactly 15 probabilities".into());
                }
                let mut probs = [0.0f64; 15];
                probs.copy_from_slice(&params);
                QecOp::PauliChannel2 {
                    probs,
                    pairs: parse_pairs(rest)?,
                }
            }
            "CORRELATED_ERROR" | "E" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "CORRELATED_ERROR missing probability".to_string())?;
                let mut terms = Vec::with_capacity(rest.len());
                for t in rest {
                    terms.push(parse_pauli_term(t)?);
                }
                QecOp::CorrelatedError { prob, terms }
            }
            "ELSE_CORRELATED_ERROR" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "ELSE_CORRELATED_ERROR missing probability".to_string())?;
                let mut terms = Vec::with_capacity(rest.len());
                for t in rest {
                    terms.push(parse_pauli_term(t)?);
                }
                QecOp::ElseCorrelatedError { prob, terms }
            }
            "HERALDED_ERASE" => {
                let prob = *params
                    .first()
                    .ok_or_else(|| "HERALDED_ERASE missing probability".to_string())?;
                QecOp::HeraldedErase {
                    prob,
                    targets: parse_targets(rest)?,
                }
            }
            "DETECTOR" => QecOp::Detector {
                coords: params,
                rec_offsets: parse_rec_offsets(rest)?,
            },
            "OBSERVABLE_INCLUDE" => {
                let index = params
                    .first()
                    .map(|&v| v.round() as usize)
                    .ok_or_else(|| "OBSERVABLE_INCLUDE missing observable index".to_string())?;
                QecOp::ObservableInclude {
                    index,
                    rec_offsets: parse_rec_offsets(rest)?,
                }
            }
            "SHIFT_COORDS" => QecOp::ShiftCoords { shifts: params },
            "QUBIT_COORDS" => {
                if rest.len() != 1 {
                    return Err("QUBIT_COORDS expects exactly one qubit target".into());
                }
                let qubit = rest[0]
                    .parse::<usize>()
                    .map_err(|_| format!("invalid qubit target '{}'", rest[0]))?;
                QecOp::QubitCoords {
                    coords: params,
                    qubit,
                }
            }
            "TICK" => QecOp::Tick,
            other => return Err(format!("unsupported QEC instruction '{other}'")),
        };
        ops.push(op);
    }
    if expect_close {
        return Err("unclosed REPEAT block: missing '}'".into());
    }
    Ok(ops)
}

/// Parse full QEC circuit text (nested `REPEAT`, `MPP`, channels, correlated/erasure noise, coords).
pub fn parse_qec_circuit(src: &str) -> Result<QecCircuit, String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut idx = 0usize;
    let ops = parse_qec_block(&lines, &mut idx, false)?;
    validate_ops(&ops)?;
    Ok(QecCircuit { ops })
}

/// Recursively flatten `REPEAT` blocks into a linear instruction slice while preserving order.
pub fn flatten_qec_ops(ops: &[QecOp]) -> Result<Vec<QecOp>, String> {
    const MAX_FLAT_OPS: usize = 2_000_000;
    let mut out = Vec::new();
    fn go(ops: &[QecOp], out: &mut Vec<QecOp>) -> Result<(), String> {
        for op in ops {
            match op {
                QecOp::Repeat { count, body } => {
                    for _ in 0..*count {
                        go(body, out)?;
                    }
                }
                other => {
                    if out.len() >= MAX_FLAT_OPS {
                        return Err("flattened QEC circuit exceeds safety op limit".into());
                    }
                    out.push(other.clone());
                }
            }
        }
        Ok(())
    }
    go(ops, &mut out)?;
    Ok(out)
}

fn max_qubit_in_ops(ops: &[QecOp]) -> usize {
    let mut max_q = 0usize;
    let bump = |m: &mut usize, q: usize| {
        if q + 1 > *m {
            *m = q + 1;
        }
    };
    for op in ops {
        match op {
            QecOp::H { targets }
            | QecOp::S { targets }
            | QecOp::SDag { targets }
            | QecOp::X { targets }
            | QecOp::Y { targets }
            | QecOp::Z { targets }
            | QecOp::SqrtX { targets }
            | QecOp::SqrtY { targets }
            | QecOp::ResetZ { targets }
            | QecOp::MeasureZ { targets }
            | QecOp::MeasureX { targets }
            | QecOp::MeasureY { targets }
            | QecOp::MeasureResetZ { targets }
            | QecOp::XError { targets, .. }
            | QecOp::YError { targets, .. }
            | QecOp::ZError { targets, .. }
            | QecOp::Depolarize1 { targets, .. }
            | QecOp::PauliChannel1 { targets, .. }
            | QecOp::HeraldedErase { targets, .. } => {
                for &q in targets {
                    bump(&mut max_q, q);
                }
            }
            QecOp::Cx { pairs }
            | QecOp::Cz { pairs }
            | QecOp::Swap { pairs }
            | QecOp::Depolarize2 { pairs, .. }
            | QecOp::PauliChannel2 { pairs, .. } => {
                for &(a, b) in pairs {
                    bump(&mut max_q, a);
                    bump(&mut max_q, b);
                }
            }
            QecOp::SweepPauli { qubit, .. } | QecOp::QubitCoords { qubit, .. } => {
                bump(&mut max_q, *qubit);
            }
            QecOp::Mpp { products } => {
                for (_, terms) in products {
                    for t in terms {
                        bump(&mut max_q, t.qubit);
                    }
                }
            }
            QecOp::CorrelatedError { terms, .. } | QecOp::ElseCorrelatedError { terms, .. } => {
                for t in terms {
                    bump(&mut max_q, t.qubit);
                }
            }
            QecOp::Repeat { body, .. } => {
                max_q = max_q.max(max_qubit_in_ops(body));
            }
            QecOp::Detector { .. }
            | QecOp::ObservableInclude { .. }
            | QecOp::ShiftCoords { .. }
            | QecOp::Tick => {}
        }
    }
    max_q
}

// ---------------------------------------------------------------------------
// Exact Bit-Packed Aaronson–Gottesman Stabilizer Tableau (256-Bit Aligned)
// ---------------------------------------------------------------------------

#[inline]
fn ag_phase_g(x1: bool, z1: bool, x2: bool, z2: bool) -> i32 {
    match (x1, z1) {
        (false, false) => 0,
        (true, true) => i32::from(z2) - i32::from(x2),
        (true, false) => i32::from(z2) * (2 * i32::from(x2) - 1),
        (false, true) => i32::from(x2) * (1 - 2 * i32::from(z2)),
    }
}

#[derive(Debug, Clone)]
struct TableauRow {
    x: Vec<Word256>,
    z: Vec<Word256>,
    r: bool,
    /// Symbolic sign tracking: `r == sym_const ^ XOR_{v in sym_vars} b_v`.
    sym_const: bool,
    sym_vars: BTreeSet<usize>,
}

impl TableauRow {
    fn zero(chunks: usize) -> Self {
        Self {
            x: vec![Word256::ZERO; chunks],
            z: vec![Word256::ZERO; chunks],
            r: false,
            sym_const: false,
            sym_vars: BTreeSet::new(),
        }
    }

    #[inline]
    fn get_x(&self, q: usize) -> bool {
        self.x[q >> 8].get_bit(q & 255)
    }

    #[inline]
    fn get_z(&self, q: usize) -> bool {
        self.z[q >> 8].get_bit(q & 255)
    }

    #[inline]
    fn set_x(&mut self, q: usize, v: bool) {
        self.x[q >> 8].set_bit(q & 255, v);
    }

    #[inline]
    fn set_z(&mut self, q: usize, v: bool) {
        self.z[q >> 8].set_bit(q & 255, v);
    }

    #[inline]
    fn clear_xz(&mut self) {
        self.x.fill(Word256::ZERO);
        self.z.fill(Word256::ZERO);
    }
}

fn xor_sym_set(dst: &mut BTreeSet<usize>, src: &BTreeSet<usize>) {
    for &v in src {
        if !dst.remove(&v) {
            dst.insert(v);
        }
    }
}

/// Exact bit-packed Aaronson–Gottesman Stabilizer Tableau stored in 256-bit aligned chunks.
#[derive(Debug, Clone)]
pub struct StabilizerTableau {
    n: usize,
    chunks: usize,
    /// Rows `0..n` are destabilizers; rows `n..2n` are stabilizers; row `2n` is scratch.
    rows: Vec<TableauRow>,
    next_rand_var: usize,
}

impl StabilizerTableau {
    /// Initialize `|0>^{\otimes n}` tableau (`destab_i = X_i`, `stab_i = Z_i`).
    pub fn new(n_qubits: usize) -> Result<Self, String> {
        if n_qubits == 0 {
            return Err("stabilizer tableau requires at least 1 qubit".into());
        }
        let chunks = n_qubits.div_ceil(256);
        let mut rows: Vec<TableauRow> = (0..(2 * n_qubits + 1))
            .map(|_| TableauRow::zero(chunks))
            .collect();
        for i in 0..n_qubits {
            rows[i].set_x(i, true);
            rows[n_qubits + i].set_z(i, true);
        }
        Ok(Self {
            n: n_qubits,
            chunks,
            rows,
            next_rand_var: 0,
        })
    }

    pub fn num_qubits(&self) -> usize {
        self.n
    }

    fn check_q(&self, q: usize) -> Result<(), String> {
        if q >= self.n {
            return Err(format!(
                "qubit {q} out of range for {}-qubit tableau",
                self.n
            ));
        }
        Ok(())
    }

    /// Exact Aaronson–Gottesman `rowsum(h, i)`: multiplies row `h` on the left by row `i`
    /// with full `i`-phase exponent accumulation and symbolic random-variable tracking.
    fn rowsum(&mut self, h: usize, i: usize) {
        let mut sum: i32 = 2 * i32::from(self.rows[h].r) + 2 * i32::from(self.rows[i].r);
        let mut sym_sum: i32 =
            2 * i32::from(self.rows[h].sym_const) + 2 * i32::from(self.rows[i].sym_const);
        for c in 0..self.chunks {
            let xi = self.rows[i].x[c];
            let zi = self.rows[i].z[c];
            let xh = self.rows[h].x[c];
            let zh = self.rows[h].z[c];
            let active_mask = [
                xi.0[0] | zi.0[0],
                xi.0[1] | zi.0[1],
                xi.0[2] | zi.0[2],
                xi.0[3] | zi.0[3],
            ];
            for (w, &mask_init) in active_mask.iter().enumerate() {
                let mut m = mask_init;
                while m != 0 {
                    let b = m.trailing_zeros() as usize;
                    m &= m - 1;
                    let g = ag_phase_g(
                        (xi.0[w] >> b) & 1 != 0,
                        (zi.0[w] >> b) & 1 != 0,
                        (xh.0[w] >> b) & 1 != 0,
                        (zh.0[w] >> b) & 1 != 0,
                    );
                    sum += g;
                    sym_sum += g;
                }
            }
        }
        let rem = sum.rem_euclid(4);
        debug_assert!(
            rem == 0 || rem == 2,
            "Pauli rowsum phase must be real (+/-1)"
        );
        self.rows[h].r = rem == 2;
        self.rows[h].sym_const = sym_sum.rem_euclid(4) == 2;
        let src_vars = self.rows[i].sym_vars.clone();
        xor_sym_set(&mut self.rows[h].sym_vars, &src_vars);
        for c in 0..self.chunks {
            let xi = self.rows[i].x[c];
            let zi = self.rows[i].z[c];
            self.rows[h].x[c].bitxor_assign(&xi);
            self.rows[h].z[c].bitxor_assign(&zi);
        }
    }

    pub fn h(&mut self, a: usize) -> Result<(), String> {
        self.check_q(a)?;
        for row in self.rows.iter_mut().take(2 * self.n) {
            let x = row.get_x(a);
            let z = row.get_z(a);
            if x && z {
                row.r = !row.r;
                row.sym_const = !row.sym_const;
            }
            row.set_x(a, z);
            row.set_z(a, x);
        }
        Ok(())
    }

    pub fn s(&mut self, a: usize) -> Result<(), String> {
        self.check_q(a)?;
        for row in self.rows.iter_mut().take(2 * self.n) {
            let x = row.get_x(a);
            let z = row.get_z(a);
            if x && z {
                row.r = !row.r;
                row.sym_const = !row.sym_const;
            }
            row.set_z(a, z ^ x);
        }
        Ok(())
    }

    pub fn s_dag(&mut self, a: usize) -> Result<(), String> {
        self.check_q(a)?;
        for row in self.rows.iter_mut().take(2 * self.n) {
            let x = row.get_x(a);
            let z = row.get_z(a);
            if x && !z {
                row.r = !row.r;
                row.sym_const = !row.sym_const;
            }
            row.set_z(a, z ^ x);
        }
        Ok(())
    }

    pub fn x(&mut self, a: usize) -> Result<(), String> {
        self.check_q(a)?;
        for row in self.rows.iter_mut().take(2 * self.n) {
            if row.get_z(a) {
                row.r = !row.r;
                row.sym_const = !row.sym_const;
            }
        }
        Ok(())
    }

    pub fn z(&mut self, a: usize) -> Result<(), String> {
        self.check_q(a)?;
        for row in self.rows.iter_mut().take(2 * self.n) {
            if row.get_x(a) {
                row.r = !row.r;
                row.sym_const = !row.sym_const;
            }
        }
        Ok(())
    }

    pub fn y(&mut self, a: usize) -> Result<(), String> {
        self.check_q(a)?;
        for row in self.rows.iter_mut().take(2 * self.n) {
            if row.get_x(a) ^ row.get_z(a) {
                row.r = !row.r;
                row.sym_const = !row.sym_const;
            }
        }
        Ok(())
    }

    pub fn cx(&mut self, c: usize, t: usize) -> Result<(), String> {
        self.check_q(c)?;
        self.check_q(t)?;
        if c == t {
            return Err("CX control and target must differ".into());
        }
        for row in self.rows.iter_mut().take(2 * self.n) {
            let xc = row.get_x(c);
            let zc = row.get_z(c);
            let xt = row.get_x(t);
            let zt = row.get_z(t);
            if xc && zt && !(xt ^ zc) {
                row.r = !row.r;
                row.sym_const = !row.sym_const;
            }
            row.set_x(t, xt ^ xc);
            row.set_z(c, zc ^ zt);
        }
        Ok(())
    }

    pub fn cz(&mut self, a: usize, b: usize) -> Result<(), String> {
        if a == b {
            return Err("CZ targets must differ".into());
        }
        self.h(b)?;
        self.cx(a, b)?;
        self.h(b)
    }

    pub fn swap(&mut self, a: usize, b: usize) -> Result<(), String> {
        self.check_q(a)?;
        self.check_q(b)?;
        if a == b {
            return Ok(());
        }
        for row in self.rows.iter_mut().take(2 * self.n) {
            let xa = row.get_x(a);
            let xb = row.get_x(b);
            let za = row.get_z(a);
            let zb = row.get_z(b);
            row.set_x(a, xb);
            row.set_x(b, xa);
            row.set_z(a, zb);
            row.set_z(b, za);
        }
        Ok(())
    }

    pub fn sqrt_x(&mut self, a: usize) -> Result<(), String> {
        self.h(a)?;
        self.s(a)?;
        self.h(a)
    }

    pub fn sqrt_y(&mut self, a: usize) -> Result<(), String> {
        self.z(a)?;
        self.h(a)
    }

    fn measure_z_symbolic(
        &mut self,
        a: usize,
        rng: &mut SplitMix64,
    ) -> Result<(bool, bool, bool, BTreeSet<usize>), String> {
        self.check_q(a)?;
        let n = self.n;
        let maybe_p = (n..(2 * n)).find(|&row_idx| self.rows[row_idx].get_x(a));
        if let Some(p) = maybe_p {
            // Random projective measurement: skip p itself and its anticommuting paired
            // destabilizer (p - n), which is overwritten with the old row p right after.
            for i in 0..(2 * n) {
                if i != p && i != p - n && self.rows[i].get_x(a) {
                    self.rowsum(i, p);
                }
            }
            self.rows[p - n] = self.rows[p].clone();
            let bit = (rng.next_u64() & 1) == 1;
            let var_id = self.next_rand_var;
            self.next_rand_var += 1;
            self.rows[p].clear_xz();
            self.rows[p].set_z(a, true);
            self.rows[p].r = bit;
            self.rows[p].sym_const = false;
            self.rows[p].sym_vars.clear();
            self.rows[p].sym_vars.insert(var_id);
            let mut vars = BTreeSet::new();
            vars.insert(var_id);
            Ok((bit, true, false, vars))
        } else {
            // Deterministic projective measurement
            let scratch = 2 * n;
            self.rows[scratch].clear_xz();
            self.rows[scratch].r = false;
            self.rows[scratch].sym_const = false;
            self.rows[scratch].sym_vars.clear();
            for i in 0..n {
                if self.rows[i].get_x(a) {
                    self.rowsum(scratch, i + n);
                }
            }
            Ok((
                self.rows[scratch].r,
                false,
                self.rows[scratch].sym_const,
                self.rows[scratch].sym_vars.clone(),
            ))
        }
    }

    pub fn measure_z(&mut self, a: usize, rng: &mut SplitMix64) -> Result<(bool, bool), String> {
        let (b, rnd, _, _) = self.measure_z_symbolic(a, rng)?;
        Ok((b, rnd))
    }

    pub fn measure_x(&mut self, a: usize, rng: &mut SplitMix64) -> Result<(bool, bool), String> {
        self.h(a)?;
        let res = self.measure_z(a, rng)?;
        self.h(a)?;
        Ok(res)
    }

    pub fn measure_y(&mut self, a: usize, rng: &mut SplitMix64) -> Result<(bool, bool), String> {
        self.s_dag(a)?;
        self.h(a)?;
        let res = self.measure_z(a, rng)?;
        self.h(a)?;
        self.s(a)?;
        Ok(res)
    }

    fn reset_z_symbolic(
        &mut self,
        a: usize,
        rng: &mut SplitMix64,
    ) -> Result<(bool, bool, bool, BTreeSet<usize>), String> {
        let (bit, rnd, sc, sv) = self.measure_z_symbolic(a, rng)?;
        for row in self.rows.iter_mut().take(2 * self.n) {
            if row.get_z(a) {
                if bit {
                    row.r = !row.r;
                }
                row.sym_const ^= sc;
                xor_sym_set(&mut row.sym_vars, &sv);
            }
        }
        Ok((bit, rnd, sc, sv))
    }

    pub fn reset_z(&mut self, a: usize, rng: &mut SplitMix64) -> Result<(), String> {
        let _ = self.reset_z_symbolic(a, rng)?;
        Ok(())
    }

    pub fn measure_reset_z(
        &mut self,
        a: usize,
        rng: &mut SplitMix64,
    ) -> Result<(bool, bool), String> {
        let (b, rnd, _, _) = self.reset_z_symbolic(a, rng)?;
        Ok((b, rnd))
    }

    fn mpp_symbolic(
        &mut self,
        terms: &[PauliTarget],
        invert: bool,
        rng: &mut SplitMix64,
    ) -> Result<(bool, bool, bool, BTreeSet<usize>), String> {
        validate_pauli_targets_unique(terms, "MPP")?;
        for t in terms {
            self.check_q(t.qubit)?;
        }
        // Rotate each Pauli factor onto Z, fold onto terms[0].qubit via CNOT ladder, measure Z, uncompute.
        for t in terms {
            match t.pauli {
                PauliTermKind::X => self.h(t.qubit)?,
                PauliTermKind::Y => {
                    self.s_dag(t.qubit)?;
                    self.h(t.qubit)?;
                }
                PauliTermKind::Z => {}
            }
        }
        let q0 = terms[0].qubit;
        for t in &terms[1..] {
            self.cx(t.qubit, q0)?;
        }
        let (bit, rnd, sc, sv) = self.measure_z_symbolic(q0, rng)?;
        for t in terms[1..].iter().rev() {
            self.cx(t.qubit, q0)?;
        }
        for t in terms.iter().rev() {
            match t.pauli {
                PauliTermKind::X => self.h(t.qubit)?,
                PauliTermKind::Y => {
                    self.h(t.qubit)?;
                    self.s(t.qubit)?;
                }
                PauliTermKind::Z => {}
            }
        }
        Ok((bit ^ invert, rnd, sc ^ invert, sv))
    }

    /// Exact multi-qubit Pauli-product measurement (`MPP`).
    pub fn measure_pauli_product(
        &mut self,
        terms: &[PauliTarget],
        invert: bool,
        rng: &mut SplitMix64,
    ) -> Result<(bool, bool), String> {
        let (b, rnd, _, _) = self.mpp_symbolic(terms, invert, rng)?;
        Ok((b, rnd))
    }

    /// Exact analytical expectation value `<P> in {-1, 0, +1}` without collapsing the state.
    pub fn expectation_pauli_product(&mut self, terms: &[PauliTarget]) -> Result<i8, String> {
        validate_pauli_targets_unique(terms, "expectation")?;
        for t in terms {
            self.check_q(t.qubit)?;
        }
        for t in terms {
            match t.pauli {
                PauliTermKind::X => self.h(t.qubit)?,
                PauliTermKind::Y => {
                    self.s_dag(t.qubit)?;
                    self.h(t.qubit)?;
                }
                PauliTermKind::Z => {}
            }
        }
        let q0 = terms[0].qubit;
        for t in &terms[1..] {
            self.cx(t.qubit, q0)?;
        }
        let n = self.n;
        let anticommutes = (n..(2 * n)).any(|row_idx| self.rows[row_idx].get_x(q0));
        let exp = if anticommutes {
            0i8
        } else {
            let scratch = 2 * n;
            self.rows[scratch].clear_xz();
            self.rows[scratch].r = false;
            self.rows[scratch].sym_const = false;
            self.rows[scratch].sym_vars.clear();
            for i in 0..n {
                if self.rows[i].get_x(q0) {
                    self.rowsum(scratch, i + n);
                }
            }
            if self.rows[scratch].r {
                -1
            } else {
                1
            }
        };
        for t in terms[1..].iter().rev() {
            self.cx(t.qubit, q0)?;
        }
        for t in terms.iter().rev() {
            match t.pauli {
                PauliTermKind::X => self.h(t.qubit)?,
                PauliTermKind::Y => {
                    self.h(t.qubit)?;
                    self.s(t.qubit)?;
                }
                PauliTermKind::Z => {}
            }
        }
        Ok(exp)
    }
}

/// Summary returned by [`verify_noiseless_detectors`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoiselessVerificationReport {
    pub num_qubits: usize,
    pub num_measurements: usize,
    pub num_detectors: usize,
    pub num_observables: usize,
    pub all_detectors_zero: bool,
    pub observable_outcomes: Vec<bool>,
}

/// Execute `circuit` under zero noise using the exact bit-packed Aaronson–Gottesman tableau.
/// Refuses **fail-closed** if any `DETECTOR` evaluates to `1` or depends on a random measurement outcome.
pub fn verify_noiseless_detectors(
    circuit: &QecCircuit,
    seed: u64,
) -> Result<NoiselessVerificationReport, String> {
    validate_ops(&circuit.ops)?;
    let ops = flatten_qec_ops(&circuit.ops)?;
    let n_qubits = max_qubit_in_ops(&ops).max(1);
    let mut tab = StabilizerTableau::new(n_qubits)?;
    let mut rng = SplitMix64::new(seed);
    let mut meas_records: Vec<(bool, bool, BTreeSet<usize>)> = Vec::new();
    let mut det_count = 0usize;
    let mut obs_map: BTreeMap<usize, bool> = BTreeMap::new();

    for (op_idx, op) in ops.iter().enumerate() {
        match op {
            QecOp::H { targets } => {
                for &q in targets {
                    tab.h(q)?;
                }
            }
            QecOp::S { targets } => {
                for &q in targets {
                    tab.s(q)?;
                }
            }
            QecOp::SDag { targets } => {
                for &q in targets {
                    tab.s_dag(q)?;
                }
            }
            QecOp::X { targets } => {
                for &q in targets {
                    tab.x(q)?;
                }
            }
            QecOp::Y { targets } => {
                for &q in targets {
                    tab.y(q)?;
                }
            }
            QecOp::Z { targets } => {
                for &q in targets {
                    tab.z(q)?;
                }
            }
            QecOp::SqrtX { targets } => {
                for &q in targets {
                    tab.sqrt_x(q)?;
                }
            }
            QecOp::SqrtY { targets } => {
                for &q in targets {
                    tab.sqrt_y(q)?;
                }
            }
            QecOp::Cx { pairs } => {
                for &(c, t) in pairs {
                    tab.cx(c, t)?;
                }
            }
            QecOp::Cz { pairs } => {
                for &(a, b) in pairs {
                    tab.cz(a, b)?;
                }
            }
            QecOp::Swap { pairs } => {
                for &(a, b) in pairs {
                    tab.swap(a, b)?;
                }
            }
            QecOp::ResetZ { targets } => {
                for &q in targets {
                    tab.reset_z(q, &mut rng)?;
                }
            }
            QecOp::MeasureZ { targets } => {
                for &q in targets {
                    let (b, _, sc, sv) = tab.measure_z_symbolic(q, &mut rng)?;
                    meas_records.push((b, sc, sv));
                }
            }
            QecOp::MeasureX { targets } => {
                for &q in targets {
                    let (b, _, sc, sv) = tab.mpp_symbolic(
                        &[PauliTarget {
                            pauli: PauliTermKind::X,
                            qubit: q,
                        }],
                        false,
                        &mut rng,
                    )?;
                    meas_records.push((b, sc, sv));
                }
            }
            QecOp::MeasureY { targets } => {
                for &q in targets {
                    let (b, _, sc, sv) = tab.mpp_symbolic(
                        &[PauliTarget {
                            pauli: PauliTermKind::Y,
                            qubit: q,
                        }],
                        false,
                        &mut rng,
                    )?;
                    meas_records.push((b, sc, sv));
                }
            }
            QecOp::MeasureResetZ { targets } => {
                for &q in targets {
                    let (b, _, sc, sv) = tab.reset_z_symbolic(q, &mut rng)?;
                    meas_records.push((b, sc, sv));
                }
            }
            QecOp::Mpp { products } => {
                for (inv, terms) in products {
                    let (b, _, sc, sv) = tab.mpp_symbolic(terms, *inv, &mut rng)?;
                    meas_records.push((b, sc, sv));
                }
            }
            QecOp::HeraldedErase { targets, .. } => {
                // Under zero noise, heralded erasure flag records are deterministically 0.
                for _ in targets {
                    meas_records.push((false, false, BTreeSet::new()));
                }
            }
            QecOp::Detector { rec_offsets, .. } => {
                let d_id = det_count;
                det_count += 1;
                let mut val = false;
                let mut sc = false;
                let mut sv = BTreeSet::new();
                for &off in rec_offsets {
                    let m_idx = (meas_records.len() as isize) + off;
                    if m_idx < 0 || (m_idx as usize) >= meas_records.len() {
                        return Err(format!(
                            "DETECTOR D{d_id} at op {op_idx}: rec[{off}] out of bounds ({} measurements)",
                            meas_records.len()
                        ));
                    }
                    let (mb, msc, ref msv) = meas_records[m_idx as usize];
                    val ^= mb;
                    sc ^= msc;
                    xor_sym_set(&mut sv, msv);
                }
                if !sv.is_empty() {
                    return Err(format!(
                        "non-deterministic DETECTOR D{d_id} at op {op_idx}: depends on random measurement outcome(s) {sv:?}"
                    ));
                }
                if val || sc {
                    return Err(format!(
                        "DETECTOR D{d_id} at op {op_idx} evaluated to deterministic 1 under zero noise (expected 0)"
                    ));
                }
            }
            QecOp::ObservableInclude { index, rec_offsets } => {
                let entry = obs_map.entry(*index).or_insert(false);
                for &off in rec_offsets {
                    let m_idx = (meas_records.len() as isize) + off;
                    if m_idx < 0 || (m_idx as usize) >= meas_records.len() {
                        return Err(format!(
                            "OBSERVABLE_INCLUDE({index}) at op {op_idx}: rec[{off}] out of bounds"
                        ));
                    }
                    *entry ^= meas_records[m_idx as usize].0;
                }
            }
            QecOp::XError { .. }
            | QecOp::YError { .. }
            | QecOp::ZError { .. }
            | QecOp::Depolarize1 { .. }
            | QecOp::Depolarize2 { .. }
            | QecOp::PauliChannel1 { .. }
            | QecOp::PauliChannel2 { .. }
            | QecOp::CorrelatedError { .. }
            | QecOp::ElseCorrelatedError { .. }
            | QecOp::SweepPauli { .. }
            | QecOp::ShiftCoords { .. }
            | QecOp::QubitCoords { .. }
            | QecOp::Repeat { .. }
            | QecOp::Tick => {}
        }
    }

    let n_obs = obs_map.keys().next_back().map_or(0, |k| k + 1);
    let mut observable_outcomes = vec![false; n_obs];
    for (k, v) in obs_map {
        observable_outcomes[k] = v;
    }

    Ok(NoiselessVerificationReport {
        num_qubits: n_qubits,
        num_measurements: meas_records.len(),
        num_detectors: det_count,
        num_observables: n_obs,
        all_detectors_zero: true,
        observable_outcomes,
    })
}

// ---------------------------------------------------------------------------
// Shot-Parallel Bit-Packed Pauli-Frame Simulator (W = 256 & W = 1024)
// ---------------------------------------------------------------------------

/// 15 non-identity two-qubit Pauli pairs matching `PAULI_CHANNEL_2` order.
const TWO_Q_PAULIS: [(u8, u8); 15] = [
    (0, 1), // IX
    (0, 3), // IY
    (0, 2), // IZ
    (1, 0), // XI
    (1, 1), // XX
    (1, 3), // XY
    (1, 2), // XZ
    (3, 0), // YI
    (3, 1), // YX
    (3, 3), // YY
    (3, 2), // YZ
    (2, 0), // ZI
    (2, 1), // ZX
    (2, 3), // ZY
    (2, 2), // ZZ
];

#[inline]
fn next_open01(rng: &mut SplitMix64) -> f64 {
    // Strictly in (0, 1] using top 53 bits.
    let v = (rng.next_u64() >> 11) + 1;
    (v as f64) * (1.0 / ((1u64 << 53) as f64))
}

/// Geometric-skip sparse sampler: visits each index in `0..limit` independently with probability `p`
/// in `O(p * limit)` expected work.
#[inline]
fn sample_geometric_skip(
    rng: &mut SplitMix64,
    p: f64,
    limit: usize,
    mut on_hit: impl FnMut(usize, &mut SplitMix64),
) {
    if p <= 0.0 || limit == 0 {
        return;
    }
    if p >= 1.0 {
        for i in 0..limit {
            on_hit(i, rng);
        }
        return;
    }
    if p >= 0.45 {
        for i in 0..limit {
            if rng.next_f64() < p {
                on_hit(i, rng);
            }
        }
        return;
    }
    let inv_log = 1.0 / (1.0 - p).ln();
    let mut idx = 0usize;
    loop {
        let u = next_open01(rng);
        let skip = (u.ln() * inv_log).floor() as usize;
        idx = idx.saturating_add(skip);
        if idx >= limit {
            break;
        }
        on_hit(idx, rng);
        idx += 1;
    }
}

/// Output batch from [`PauliFrameSim::run_batch`].
#[derive(Debug, Clone)]
pub struct PauliFrameBatch<const WORDS: usize> {
    pub detectors: Vec<AlignedWords<WORDS>>,
    pub observables: Vec<AlignedWords<WORDS>>,
    pub erasure_flags: Vec<AlignedWords<WORDS>>,
}

/// Shot-parallel bit-packed Pauli-frame simulator propagating `WORDS * 64` shots per batch.
pub struct PauliFrameSim<const WORDS: usize> {
    n_qubits: usize,
    x: Vec<AlignedWords<WORDS>>,
    z: Vec<AlignedWords<WORDS>>,
    erased: Vec<AlignedWords<WORDS>>,
    sweep_bits: Vec<AlignedWords<WORDS>>,
    chain_triggered: AlignedWords<WORDS>,
    meas: Vec<AlignedWords<WORDS>>,
    detectors: Vec<AlignedWords<WORDS>>,
    observables: Vec<AlignedWords<WORDS>>,
    erasure_flags: Vec<AlignedWords<WORDS>>,
}

/// `W = 256` shot-parallel Pauli-frame simulator.
pub type PauliFrameSim256 = PauliFrameSim<4>;
/// `W = 1024` shot-parallel Pauli-frame simulator.
pub type PauliFrameSim1024 = PauliFrameSim<16>;

impl<const WORDS: usize> PauliFrameSim<WORDS> {
    pub const SHOTS_PER_BATCH: usize = WORDS * 64;

    pub fn new(n_qubits: usize, max_sweep_bits: usize) -> Self {
        let n = n_qubits.max(1);
        Self {
            n_qubits: n,
            x: vec![AlignedWords::zero(); n],
            z: vec![AlignedWords::zero(); n],
            erased: vec![AlignedWords::zero(); n],
            sweep_bits: vec![AlignedWords::zero(); max_sweep_bits],
            chain_triggered: AlignedWords::zero(),
            meas: Vec::new(),
            detectors: Vec::new(),
            observables: Vec::new(),
            erasure_flags: Vec::new(),
        }
    }

    pub fn set_sweep_bit(&mut self, index: usize, value: AlignedWords<WORDS>) {
        if index >= self.sweep_bits.len() {
            self.sweep_bits.resize(index + 1, AlignedWords::zero());
        }
        self.sweep_bits[index] = value;
    }

    #[inline]
    fn apply_pauli_code_shot(&mut self, q: usize, code: u8, shot: usize) {
        if code & 1 != 0 {
            self.x[q].flip_bit(shot);
        }
        if code & 2 != 0 {
            self.z[q].flip_bit(shot);
        }
    }

    fn clear_for_batch(&mut self) {
        for q in 0..self.n_qubits {
            self.x[q].clear();
            self.z[q].clear();
            self.erased[q].clear();
        }
        self.chain_triggered.clear();
        self.meas.clear();
        self.detectors.clear();
        self.observables.clear();
        self.erasure_flags.clear();
    }

    /// Execute a flattened QEC circuit across `WORDS * 64` parallel shots in one pass.
    pub fn run_flat_batch(&mut self, ops: &[QecOp], rng: &mut SplitMix64) -> Result<(), String> {
        self.clear_for_batch();
        let shots = Self::SHOTS_PER_BATCH;

        for op in ops {
            match op {
                QecOp::H { targets } => {
                    for &q in targets {
                        std::mem::swap(&mut self.x[q], &mut self.z[q]);
                    }
                }
                QecOp::S { targets } | QecOp::SDag { targets } => {
                    for &q in targets {
                        for w in 0..WORDS {
                            self.z[q].0[w] ^= self.x[q].0[w];
                        }
                    }
                }
                QecOp::SqrtX { targets } => {
                    for &q in targets {
                        for w in 0..WORDS {
                            self.x[q].0[w] ^= self.z[q].0[w];
                        }
                    }
                }
                QecOp::SqrtY { targets } => {
                    for &q in targets {
                        std::mem::swap(&mut self.x[q], &mut self.z[q]);
                    }
                }
                QecOp::X { .. } | QecOp::Y { .. } | QecOp::Z { .. } | QecOp::Tick => {}
                QecOp::Cx { pairs } => {
                    for &(c, t) in pairs {
                        for w in 0..WORDS {
                            let xc = self.x[c].0[w];
                            let zt = self.z[t].0[w];
                            self.x[t].0[w] ^= xc;
                            self.z[c].0[w] ^= zt;
                        }
                    }
                }
                QecOp::Cz { pairs } => {
                    for &(a, b) in pairs {
                        for w in 0..WORDS {
                            let xa = self.x[a].0[w];
                            let xb = self.x[b].0[w];
                            self.z[a].0[w] ^= xb;
                            self.z[b].0[w] ^= xa;
                        }
                    }
                }
                QecOp::Swap { pairs } => {
                    for &(a, b) in pairs {
                        self.x.swap(a, b);
                        self.z.swap(a, b);
                    }
                }
                QecOp::SweepPauli {
                    pauli,
                    sweep_index,
                    qubit,
                } => {
                    if let Some(mask) = self.sweep_bits.get(*sweep_index) {
                        match pauli {
                            PauliTermKind::X => self.x[*qubit].bitxor_assign(mask),
                            PauliTermKind::Z => self.z[*qubit].bitxor_assign(mask),
                            PauliTermKind::Y => {
                                self.x[*qubit].bitxor_assign(mask);
                                self.z[*qubit].bitxor_assign(mask);
                            }
                        }
                    }
                }
                QecOp::ResetZ { targets } => {
                    for &q in targets {
                        self.x[q].clear();
                        self.z[q].clear();
                        self.erased[q].clear();
                    }
                }
                QecOp::MeasureZ { targets } => {
                    for &q in targets {
                        self.meas.push(self.x[q]);
                    }
                }
                QecOp::MeasureX { targets } => {
                    for &q in targets {
                        self.meas.push(self.z[q]);
                    }
                }
                QecOp::MeasureY { targets } => {
                    for &q in targets {
                        let mut m = self.x[q];
                        m.bitxor_assign(&self.z[q]);
                        self.meas.push(m);
                    }
                }
                QecOp::MeasureResetZ { targets } => {
                    for &q in targets {
                        self.meas.push(self.x[q]);
                        self.x[q].clear();
                        self.z[q].clear();
                        self.erased[q].clear();
                    }
                }
                QecOp::Mpp { products } => {
                    for (_, terms) in products {
                        let mut acc = AlignedWords::zero();
                        for t in terms {
                            match t.pauli {
                                PauliTermKind::X => acc.bitxor_assign(&self.z[t.qubit]),
                                PauliTermKind::Z => acc.bitxor_assign(&self.x[t.qubit]),
                                PauliTermKind::Y => {
                                    acc.bitxor_assign(&self.x[t.qubit]);
                                    acc.bitxor_assign(&self.z[t.qubit]);
                                }
                            }
                        }
                        self.meas.push(acc);
                    }
                }
                QecOp::XError { prob, targets } => {
                    for &q in targets {
                        sample_geometric_skip(rng, *prob, shots, |s, _| self.x[q].flip_bit(s));
                    }
                }
                QecOp::YError { prob, targets } => {
                    for &q in targets {
                        sample_geometric_skip(rng, *prob, shots, |s, _| {
                            self.x[q].flip_bit(s);
                            self.z[q].flip_bit(s);
                        });
                    }
                }
                QecOp::ZError { prob, targets } => {
                    for &q in targets {
                        sample_geometric_skip(rng, *prob, shots, |s, _| self.z[q].flip_bit(s));
                    }
                }
                QecOp::Depolarize1 { prob, targets } => {
                    for &q in targets {
                        sample_geometric_skip(rng, *prob, shots, |s, r| {
                            let code = 1u8 + (r.next_u64() % 3) as u8;
                            self.apply_pauli_code_shot(q, code, s);
                        });
                    }
                }
                QecOp::Depolarize2 { prob, pairs } => {
                    for &(a, b) in pairs {
                        sample_geometric_skip(rng, *prob, shots, |s, r| {
                            let idx = (r.next_u64() % 15) as usize;
                            let (ca, cb) = TWO_Q_PAULIS[idx];
                            self.apply_pauli_code_shot(a, ca, s);
                            self.apply_pauli_code_shot(b, cb, s);
                        });
                    }
                }
                QecOp::PauliChannel1 {
                    px,
                    py,
                    pz,
                    targets,
                } => {
                    let p_tot = (px + py + pz).clamp(0.0, 1.0);
                    if p_tot > 0.0 {
                        let tx = px / p_tot;
                        let txy = (px + py) / p_tot;
                        for &q in targets {
                            sample_geometric_skip(rng, p_tot, shots, |s, r| {
                                let u = r.next_f64();
                                if u < tx {
                                    self.x[q].flip_bit(s);
                                } else if u < txy {
                                    self.x[q].flip_bit(s);
                                    self.z[q].flip_bit(s);
                                } else {
                                    self.z[q].flip_bit(s);
                                }
                            });
                        }
                    }
                }
                QecOp::PauliChannel2 { probs, pairs } => {
                    let p_tot: f64 = probs.iter().sum::<f64>().clamp(0.0, 1.0);
                    if p_tot > 0.0 {
                        let mut cdf = [0.0f64; 15];
                        let mut acc = 0.0;
                        for i in 0..15 {
                            acc += probs[i] / p_tot;
                            cdf[i] = acc;
                        }
                        cdf[14] = 1.0;
                        for &(a, b) in pairs {
                            sample_geometric_skip(rng, p_tot, shots, |s, r| {
                                let u = r.next_f64();
                                let mut pick = 14usize;
                                for (i, &c) in cdf.iter().enumerate() {
                                    if u < c {
                                        pick = i;
                                        break;
                                    }
                                }
                                let (ca, cb) = TWO_Q_PAULIS[pick];
                                self.apply_pauli_code_shot(a, ca, s);
                                self.apply_pauli_code_shot(b, cb, s);
                            });
                        }
                    }
                }
                QecOp::CorrelatedError { prob, terms } => {
                    self.chain_triggered.clear();
                    sample_geometric_skip(rng, *prob, shots, |s, _| {
                        self.chain_triggered.set_bit(s, true);
                        for t in terms {
                            let code = match t.pauli {
                                PauliTermKind::X => 1,
                                PauliTermKind::Z => 2,
                                PauliTermKind::Y => 3,
                            };
                            self.apply_pauli_code_shot(t.qubit, code, s);
                        }
                    });
                }
                QecOp::ElseCorrelatedError { prob, terms } => {
                    sample_geometric_skip(rng, *prob, shots, |s, _| {
                        if !self.chain_triggered.get_bit(s) {
                            self.chain_triggered.set_bit(s, true);
                            for t in terms {
                                let code = match t.pauli {
                                    PauliTermKind::X => 1,
                                    PauliTermKind::Z => 2,
                                    PauliTermKind::Y => 3,
                                };
                                self.apply_pauli_code_shot(t.qubit, code, s);
                            }
                        }
                    });
                }
                QecOp::HeraldedErase { prob, targets } => {
                    for &q in targets {
                        let mut flag = AlignedWords::zero();
                        sample_geometric_skip(rng, *prob, shots, |s, r| {
                            flag.set_bit(s, true);
                            self.erased[q].set_bit(s, true);
                            let code = (r.next_u64() & 3) as u8;
                            self.apply_pauli_code_shot(q, code, s);
                        });
                        self.meas.push(flag);
                        self.erasure_flags.push(flag);
                    }
                }
                QecOp::Detector { rec_offsets, .. } => {
                    let mut acc = AlignedWords::zero();
                    for &off in rec_offsets {
                        let m_idx = (self.meas.len() as isize) + off;
                        if m_idx < 0 || (m_idx as usize) >= self.meas.len() {
                            return Err(format!(
                                "DETECTOR rec[{off}] out of bounds ({} measurements)",
                                self.meas.len()
                            ));
                        }
                        acc.bitxor_assign(&self.meas[m_idx as usize]);
                    }
                    self.detectors.push(acc);
                }
                QecOp::ObservableInclude { index, rec_offsets } => {
                    if *index >= self.observables.len() {
                        self.observables.resize(*index + 1, AlignedWords::zero());
                    }
                    for &off in rec_offsets {
                        let m_idx = (self.meas.len() as isize) + off;
                        if m_idx < 0 || (m_idx as usize) >= self.meas.len() {
                            return Err(format!(
                                "OBSERVABLE_INCLUDE({index}) rec[{off}] out of bounds"
                            ));
                        }
                        let m = self.meas[m_idx as usize];
                        self.observables[*index].bitxor_assign(&m);
                    }
                }
                QecOp::ShiftCoords { .. } | QecOp::QubitCoords { .. } | QecOp::Repeat { .. } => {}
            }
        }
        Ok(())
    }

    pub fn detectors(&self) -> &[AlignedWords<WORDS>] {
        &self.detectors
    }

    pub fn observables(&self) -> &[AlignedWords<WORDS>] {
        &self.observables
    }

    pub fn erasure_flags(&self) -> &[AlignedWords<WORDS>] {
        &self.erasure_flags
    }

    pub fn take_batch(&mut self) -> PauliFrameBatch<WORDS> {
        PauliFrameBatch {
            detectors: std::mem::take(&mut self.detectors),
            observables: std::mem::take(&mut self.observables),
            erasure_flags: std::mem::take(&mut self.erasure_flags),
        }
    }
}

/// Fast-path sampling report over `num_shots` (multiple of `1024`) using `PauliFrameSim1024`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameSamplingStats {
    pub num_shots: usize,
    pub num_detectors: usize,
    pub num_observables: usize,
    pub detector_round_samples: usize,
    pub detector_hit_counts: Vec<usize>,
    pub observable_hit_counts: Vec<usize>,
    pub erasure_events_total: usize,
}

/// Sample `circuit` across `num_shots` shots using bit-packed `W = 1024` Pauli frames.
pub fn sample_qec_pauli_frame_1024(
    circuit: &QecCircuit,
    num_shots: usize,
    seed: u64,
) -> Result<FrameSamplingStats, String> {
    if num_shots == 0 {
        return Err("num_shots must be >= 1".into());
    }
    validate_ops(&circuit.ops)?;
    let ops = flatten_qec_ops(&circuit.ops)?;
    let n_qubits = max_qubit_in_ops(&ops).max(1);
    let mut sim = PauliFrameSim1024::new(n_qubits, 0);
    let mut rng = SplitMix64::new(seed);

    let batch_size = PauliFrameSim1024::SHOTS_PER_BATCH;
    let batches = num_shots.div_ceil(batch_size);
    let mut det_hits: Vec<usize> = Vec::new();
    let mut obs_hits: Vec<usize> = Vec::new();
    let mut erasures = 0usize;

    for b in 0..batches {
        sim.run_flat_batch(&ops, &mut rng)?;
        let valid = if b + 1 == batches {
            let rem = num_shots % batch_size;
            if rem == 0 {
                batch_size
            } else {
                rem
            }
        } else {
            batch_size
        };

        if det_hits.is_empty() {
            det_hits.resize(sim.detectors().len(), 0);
        }
        if obs_hits.is_empty() {
            obs_hits.resize(sim.observables().len(), 0);
        }

        if valid == batch_size {
            for (dst, src) in det_hits.iter_mut().zip(sim.detectors().iter()) {
                *dst += src.count_ones();
            }
            for (dst, src) in obs_hits.iter_mut().zip(sim.observables().iter()) {
                *dst += src.count_ones();
            }
            for src in sim.erasure_flags() {
                erasures += src.count_ones();
            }
        } else {
            for (dst, src) in det_hits.iter_mut().zip(sim.detectors().iter()) {
                *dst += (0..valid).filter(|&s| src.get_bit(s)).count();
            }
            for (dst, src) in obs_hits.iter_mut().zip(sim.observables().iter()) {
                *dst += (0..valid).filter(|&s| src.get_bit(s)).count();
            }
            for src in sim.erasure_flags() {
                erasures += (0..valid).filter(|&s| src.get_bit(s)).count();
            }
        }
    }

    let num_detectors = det_hits.len();
    let num_observables = obs_hits.len();
    Ok(FrameSamplingStats {
        num_shots,
        num_detectors,
        num_observables,
        detector_round_samples: num_shots * num_detectors,
        detector_hit_counts: det_hits,
        observable_hit_counts: obs_hits,
        erasure_events_total: erasures,
    })
}

/// Exact marginal detector firing probability computed from a `DetectorErrorModel`:
/// For each detector `d`, independent mechanisms with probabilities `{p_k}` produce
/// `P(D_d = 1) = 0.5 * (1 - prod_k (1 - 2 * p_k))`.
pub fn dem_marginal_detector_probs(dem: &DetectorErrorModel) -> Vec<f64> {
    let mut prod = vec![1.0f64; dem.num_detectors];
    for m in &dem.mechanisms {
        let factor = 1.0 - 2.0 * m.prob;
        for &d in &m.detectors {
            if d < prod.len() {
                prod[d] *= factor;
            }
        }
    }
    prod.into_iter().map(|v| 0.5 * (1.0 - v)).collect()
}

// ---------------------------------------------------------------------------
// Exact Reverse-Frame QEC Circuit-to-DEM Compiler
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SensRef {
    Det(usize),
    Obs(usize),
}

fn xor_sens(dst: &mut Vec<SensRef>, src: &[SensRef]) {
    if src.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(dst.len() + src.len());
    let (mut i, mut j) = (0usize, 0usize);
    while i < dst.len() && j < src.len() {
        match dst[i].cmp(&src[j]) {
            std::cmp::Ordering::Less => {
                out.push(dst[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(src[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&dst[i..]);
    out.extend_from_slice(&src[j..]);
    *dst = out;
}

fn xor_sens_new(a: &[SensRef], b: &[SensRef]) -> Vec<SensRef> {
    let mut out = a.to_vec();
    xor_sens(&mut out, b);
    out
}

#[inline]
fn combine_indep_mech_prob(p1: f64, p2: f64) -> f64 {
    (p1 * (1.0 - p2) + p2 * (1.0 - p1)).clamp(0.0, 1.0)
}

/// Compile a full `QecCircuit` (including nested `REPEAT`, `MPP`, `SHIFT_COORDS`,
/// `PAULI_CHANNEL_1/2`, `CORRELATED_ERROR` / `ELSE_CORRELATED_ERROR`, and `HERALDED_ERASE`)
/// into an exact `DetectorErrorModel` via reverse-frame sensitivity propagation.
pub fn compile_qec_circuit_to_dem(circuit: &QecCircuit) -> Result<DetectorErrorModel, String> {
    validate_ops(&circuit.ops)?;
    let ops = flatten_qec_ops(&circuit.ops)?;
    let max_qubit = max_qubit_in_ops(&ops).max(1);

    // Forward pass: resolve measurement indices, SHIFT_COORDS, detectors, observables.
    let mut meas_count = 0usize;
    let mut num_detectors = 0usize;
    let mut num_observables = 0usize;
    let mut coord_shift: Vec<f64> = Vec::new();
    let mut detector_coords = Vec::new();
    let mut meas_tags: BTreeMap<usize, Vec<SensRef>> = BTreeMap::new();
    let mut op_meas_start: Vec<usize> = Vec::with_capacity(ops.len());

    // Track exact survival probability for CORRELATED_ERROR / ELSE_CORRELATED_ERROR chains.
    let mut chain_marginal_probs: Vec<f64> = vec![0.0; ops.len()];
    let mut surv = 1.0f64;
    let mut in_chain = false;

    for (idx, op) in ops.iter().enumerate() {
        op_meas_start.push(meas_count);
        match op {
            QecOp::CorrelatedError { prob, .. } => {
                chain_marginal_probs[idx] = *prob;
                surv = (1.0 - *prob).max(0.0);
                in_chain = true;
            }
            QecOp::ElseCorrelatedError { prob, .. } => {
                if !in_chain {
                    return Err(format!(
                        "ELSE_CORRELATED_ERROR at op {idx} has no preceding CORRELATED_ERROR"
                    ));
                }
                chain_marginal_probs[idx] = surv * *prob;
                surv *= (1.0 - *prob).max(0.0);
            }
            _ => {
                in_chain = false;
                surv = 1.0;
            }
        }

        match op {
            QecOp::MeasureZ { targets }
            | QecOp::MeasureX { targets }
            | QecOp::MeasureY { targets }
            | QecOp::MeasureResetZ { targets }
            | QecOp::HeraldedErase { targets, .. } => {
                meas_count += targets.len();
            }
            QecOp::Mpp { products } => {
                meas_count += products.len();
            }
            QecOp::ShiftCoords { shifts } => {
                if coord_shift.len() < shifts.len() {
                    coord_shift.resize(shifts.len(), 0.0);
                }
                for (dst, &ds) in coord_shift.iter_mut().zip(shifts.iter()) {
                    *dst += ds;
                }
            }
            QecOp::Detector {
                coords,
                rec_offsets,
            } => {
                let d_id = num_detectors;
                num_detectors += 1;
                if !coords.is_empty() || !coord_shift.is_empty() {
                    let dim = coords.len().max(coord_shift.len());
                    let mut shifted = Vec::with_capacity(dim);
                    for i in 0..dim {
                        shifted.push(
                            coords.get(i).copied().unwrap_or(0.0)
                                + coord_shift.get(i).copied().unwrap_or(0.0),
                        );
                    }
                    detector_coords.push(DemDetectorCoord {
                        detector: d_id,
                        coords: shifted,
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
                        .push(SensRef::Det(d_id));
                }
            }
            QecOp::ObservableInclude { index, rec_offsets } => {
                num_observables = num_observables.max(*index + 1);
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
                        .push(SensRef::Obs(*index));
                }
            }
            _ => {}
        }
    }

    for tags in meas_tags.values_mut() {
        tags.sort_unstable();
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

    // Reverse pass: propagate sensitivity back through Cliffords and emit DEM mechanisms.
    let mut x_sens: Vec<Vec<SensRef>> = vec![Vec::new(); max_qubit];
    let mut z_sens: Vec<Vec<SensRef>> = vec![Vec::new(); max_qubit];
    let mut merged: BTreeMap<(Vec<usize>, Vec<usize>), f64> = BTreeMap::new();

    let mut record = |prob: f64, fired: &[SensRef]| {
        if prob <= 0.0 || fired.is_empty() {
            return;
        }
        let mut dets = Vec::new();
        let mut obs = Vec::new();
        for &t in fired {
            match t {
                SensRef::Det(d) => dets.push(d),
                SensRef::Obs(o) => obs.push(o),
            }
        }
        if dets.is_empty() && obs.is_empty() {
            return;
        }
        merged
            .entry((dets, obs))
            .and_modify(|p| *p = combine_indep_mech_prob(*p, prob))
            .or_insert(prob);
    };

    for (op_idx, op) in ops.iter().enumerate().rev() {
        match op {
            QecOp::H { targets } | QecOp::SqrtY { targets } => {
                for &q in targets.iter().rev() {
                    std::mem::swap(&mut x_sens[q], &mut z_sens[q]);
                }
            }
            QecOp::S { targets } | QecOp::SDag { targets } => {
                for &q in targets.iter().rev() {
                    let xs = x_sens[q].clone();
                    xor_sens(&mut z_sens[q], &xs);
                }
            }
            QecOp::SqrtX { targets } => {
                for &q in targets.iter().rev() {
                    let zs = z_sens[q].clone();
                    xor_sens(&mut x_sens[q], &zs);
                }
            }
            QecOp::Cx { pairs } => {
                for &(c, t) in pairs.iter().rev() {
                    let zt = z_sens[t].clone();
                    xor_sens(&mut z_sens[c], &zt);
                    let xc = x_sens[c].clone();
                    xor_sens(&mut x_sens[t], &xc);
                }
            }
            QecOp::Cz { pairs } => {
                for &(a, b) in pairs.iter().rev() {
                    let xa = x_sens[a].clone();
                    let xb = x_sens[b].clone();
                    xor_sens(&mut z_sens[a], &xb);
                    xor_sens(&mut z_sens[b], &xa);
                }
            }
            QecOp::Swap { pairs } => {
                for &(a, b) in pairs.iter().rev() {
                    x_sens.swap(a, b);
                    z_sens.swap(a, b);
                }
            }
            QecOp::ResetZ { targets } => {
                for &q in targets.iter().rev() {
                    x_sens[q].clear();
                    z_sens[q].clear();
                }
            }
            QecOp::MeasureZ { targets } => {
                let m0 = op_meas_start[op_idx];
                for (k, &q) in targets.iter().enumerate().rev() {
                    if let Some(tags) = meas_tags.get(&(m0 + k)) {
                        xor_sens(&mut z_sens[q], tags);
                    }
                }
            }
            QecOp::MeasureX { targets } => {
                let m0 = op_meas_start[op_idx];
                for (k, &q) in targets.iter().enumerate().rev() {
                    if let Some(tags) = meas_tags.get(&(m0 + k)) {
                        xor_sens(&mut x_sens[q], tags);
                    }
                }
            }
            QecOp::MeasureY { targets } => {
                let m0 = op_meas_start[op_idx];
                for (k, &q) in targets.iter().enumerate().rev() {
                    if let Some(tags) = meas_tags.get(&(m0 + k)) {
                        xor_sens(&mut x_sens[q], tags);
                        xor_sens(&mut z_sens[q], tags);
                    }
                }
            }
            QecOp::MeasureResetZ { targets } => {
                let m0 = op_meas_start[op_idx];
                for (k, &q) in targets.iter().enumerate().rev() {
                    x_sens[q].clear();
                    z_sens[q].clear();
                    if let Some(tags) = meas_tags.get(&(m0 + k)) {
                        xor_sens(&mut z_sens[q], tags);
                    }
                }
            }
            QecOp::Mpp { products } => {
                let m0 = op_meas_start[op_idx];
                for (k, (_, terms)) in products.iter().enumerate().rev() {
                    if let Some(tags) = meas_tags.get(&(m0 + k)) {
                        for t in terms {
                            match t.pauli {
                                PauliTermKind::X => xor_sens(&mut x_sens[t.qubit], tags),
                                PauliTermKind::Z => xor_sens(&mut z_sens[t.qubit], tags),
                                PauliTermKind::Y => {
                                    xor_sens(&mut x_sens[t.qubit], tags);
                                    xor_sens(&mut z_sens[t.qubit], tags);
                                }
                            }
                        }
                    }
                }
            }
            QecOp::XError { prob, targets } => {
                for &q in targets.iter().rev() {
                    record(*prob, &z_sens[q]);
                }
            }
            QecOp::ZError { prob, targets } => {
                for &q in targets.iter().rev() {
                    record(*prob, &x_sens[q]);
                }
            }
            QecOp::YError { prob, targets } => {
                for &q in targets.iter().rev() {
                    let y = xor_sens_new(&x_sens[q], &z_sens[q]);
                    record(*prob, &y);
                }
            }
            QecOp::Depolarize1 { prob, targets } => {
                let pc = *prob / 3.0;
                for &q in targets.iter().rev() {
                    record(pc, &z_sens[q]);
                    let y = xor_sens_new(&x_sens[q], &z_sens[q]);
                    record(pc, &y);
                    record(pc, &x_sens[q]);
                }
            }
            QecOp::Depolarize2 { prob, pairs } => {
                let pc = *prob / 15.0;
                for &(a, b) in pairs.iter().rev() {
                    let ya = xor_sens_new(&x_sens[a], &z_sens[a]);
                    let yb = xor_sens_new(&x_sens[b], &z_sens[b]);
                    let pa: [&[SensRef]; 4] = [&[], &z_sens[a], &x_sens[a], &ya];
                    let pb: [&[SensRef]; 4] = [&[], &z_sens[b], &x_sens[b], &yb];
                    for &(ca, cb) in &TWO_Q_PAULIS {
                        let combo = xor_sens_new(pa[ca as usize], pb[cb as usize]);
                        record(pc, &combo);
                    }
                }
            }
            QecOp::PauliChannel1 {
                px,
                py,
                pz,
                targets,
            } => {
                for &q in targets.iter().rev() {
                    record(*px, &z_sens[q]);
                    let y = xor_sens_new(&x_sens[q], &z_sens[q]);
                    record(*py, &y);
                    record(*pz, &x_sens[q]);
                }
            }
            QecOp::PauliChannel2 { probs, pairs } => {
                for &(a, b) in pairs.iter().rev() {
                    let ya = xor_sens_new(&x_sens[a], &z_sens[a]);
                    let yb = xor_sens_new(&x_sens[b], &z_sens[b]);
                    let pa: [&[SensRef]; 4] = [&[], &z_sens[a], &x_sens[a], &ya];
                    let pb: [&[SensRef]; 4] = [&[], &z_sens[b], &x_sens[b], &yb];
                    for (idx, &(ca, cb)) in TWO_Q_PAULIS.iter().enumerate() {
                        let combo = xor_sens_new(pa[ca as usize], pb[cb as usize]);
                        record(probs[idx], &combo);
                    }
                }
            }
            QecOp::CorrelatedError { terms, .. } | QecOp::ElseCorrelatedError { terms, .. } => {
                let p_marg = chain_marginal_probs[op_idx];
                let mut combo = Vec::new();
                for t in terms {
                    match t.pauli {
                        PauliTermKind::X => xor_sens(&mut combo, &z_sens[t.qubit]),
                        PauliTermKind::Z => xor_sens(&mut combo, &x_sens[t.qubit]),
                        PauliTermKind::Y => {
                            xor_sens(&mut combo, &z_sens[t.qubit]);
                            xor_sens(&mut combo, &x_sens[t.qubit]);
                        }
                    }
                }
                record(p_marg, &combo);
            }
            QecOp::HeraldedErase { prob, targets } => {
                let m0 = op_meas_start[op_idx];
                let pq = *prob * 0.25;
                for (k, &q) in targets.iter().enumerate().rev() {
                    let flag_tags: &[SensRef] = meas_tags.get(&(m0 + k)).map_or(&[], Vec::as_slice);
                    // Erasure applies {I, X, Y, Z} each with prob p/4 AND sets the flag bit.
                    record(pq, flag_tags);
                    let fx = xor_sens_new(flag_tags, &z_sens[q]);
                    record(pq, &fx);
                    let fy = xor_sens_new(&fx, &x_sens[q]);
                    record(pq, &fy);
                    let fz = xor_sens_new(flag_tags, &x_sens[q]);
                    record(pq, &fz);
                }
            }
            QecOp::X { .. }
            | QecOp::Y { .. }
            | QecOp::Z { .. }
            | QecOp::SweepPauli { .. }
            | QecOp::Detector { .. }
            | QecOp::ObservableInclude { .. }
            | QecOp::ShiftCoords { .. }
            | QecOp::QubitCoords { .. }
            | QecOp::Repeat { .. }
            | QecOp::Tick => {}
        }
    }

    let mechanisms = merged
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

/// Build a full Z+X stabilizer rotated surface-code memory circuit (`d` odd, `>= 3`)
/// using the full V3-079 QEC grammar (nested `REPEAT`, `SHIFT_COORDS`, `DEPOLARIZE1`,
/// `DEPOLARIZE2`, and both Z and X check detectors = `d^2 - 1` detectors/round).
pub fn build_rotated_surface_qec_circuit(
    distance: usize,
    rounds: usize,
    p_data: f64,
    p_meas: f64,
) -> Result<QecCircuit, String> {
    if distance < 3 || distance.is_multiple_of(2) || rounds == 0 {
        return Err(
            "rotated surface QEC circuit requires odd distance >= 3 and rounds >= 1".into(),
        );
    }
    validate_prob("p_data", p_data)?;
    validate_prob("p_meas", p_meas)?;

    let n_data = distance * distance;
    let q_data = |r: usize, c: usize| -> usize { r * distance + c };

    type StabSpec = ([Option<usize>; 4], Vec<usize>, (f64, f64));
    let mut z_stabs: Vec<StabSpec> = Vec::new();
    let mut x_stabs: Vec<StabSpec> = Vec::new();

    for r in 0..(distance - 1) {
        for c in 0..(distance - 1) {
            let coord = ((c as f64) + 0.5, (r as f64) + 0.5);
            if (r + c).is_multiple_of(2) {
                let slots = [
                    Some(q_data(r, c)),
                    Some(q_data(r, c + 1)),
                    Some(q_data(r + 1, c)),
                    Some(q_data(r + 1, c + 1)),
                ];
                let supp = vec![
                    q_data(r, c),
                    q_data(r, c + 1),
                    q_data(r + 1, c),
                    q_data(r + 1, c + 1),
                ];
                z_stabs.push((slots, supp, coord));
            } else {
                let slots = [
                    Some(q_data(r, c)),
                    Some(q_data(r + 1, c)),
                    Some(q_data(r, c + 1)),
                    Some(q_data(r + 1, c + 1)),
                ];
                let supp = vec![
                    q_data(r, c),
                    q_data(r + 1, c),
                    q_data(r, c + 1),
                    q_data(r + 1, c + 1),
                ];
                x_stabs.push((slots, supp, coord));
            }
        }
    }
    for c in (1..(distance - 1)).step_by(2) {
        z_stabs.push((
            [None, None, Some(q_data(0, c)), Some(q_data(0, c + 1))],
            vec![q_data(0, c), q_data(0, c + 1)],
            ((c as f64) + 0.5, -0.5),
        ));
    }
    for c in (0..(distance - 1)).step_by(2) {
        z_stabs.push((
            [
                Some(q_data(distance - 1, c)),
                Some(q_data(distance - 1, c + 1)),
                None,
                None,
            ],
            vec![q_data(distance - 1, c), q_data(distance - 1, c + 1)],
            ((c as f64) + 0.5, (distance as f64) - 0.5),
        ));
    }
    for r in (0..(distance - 1)).step_by(2) {
        x_stabs.push((
            [None, Some(q_data(r, 0)), None, Some(q_data(r + 1, 0))],
            vec![q_data(r, 0), q_data(r + 1, 0)],
            (-0.5, (r as f64) + 0.5),
        ));
    }
    for r in (1..(distance - 1)).step_by(2) {
        x_stabs.push((
            [
                Some(q_data(r, distance - 1)),
                None,
                Some(q_data(r + 1, distance - 1)),
                None,
            ],
            vec![q_data(r, distance - 1), q_data(r + 1, distance - 1)],
            ((distance as f64) - 0.5, (r as f64) + 0.5),
        ));
    }

    let n_z = z_stabs.len();
    let n_x = x_stabs.len();
    let n_anc = n_z + n_x;
    let data_qubits: Vec<usize> = (0..n_data).collect();
    let x_anc: Vec<usize> = ((n_data + n_z)..(n_data + n_anc)).collect();
    let all_anc: Vec<usize> = (n_data..(n_data + n_anc)).collect();

    let mut ops = Vec::new();
    ops.push(QecOp::ResetZ {
        targets: (0..(n_data + n_anc)).collect(),
    });

    // Helper building one syndrome extraction round (4 disjoint CX layers with valid N/Z orientation).
    let build_round = |is_first: bool| -> Vec<QecOp> {
        let mut r_ops = Vec::new();
        if p_data > 0.0 {
            r_ops.push(QecOp::Depolarize1 {
                prob: p_data,
                targets: data_qubits.clone(),
            });
        }
        r_ops.push(QecOp::H {
            targets: x_anc.clone(),
        });
        for slot in 0..4 {
            let mut pairs = Vec::new();
            for (s_idx, (slots, _, _)) in z_stabs.iter().enumerate() {
                if let Some(dq) = slots[slot] {
                    pairs.push((dq, n_data + s_idx));
                }
            }
            for (s_idx, (slots, _, _)) in x_stabs.iter().enumerate() {
                if let Some(dq) = slots[slot] {
                    pairs.push((n_data + n_z + s_idx, dq));
                }
            }
            if !pairs.is_empty() {
                r_ops.push(QecOp::Cx { pairs });
            }
        }
        r_ops.push(QecOp::H {
            targets: x_anc.clone(),
        });
        if p_meas > 0.0 {
            r_ops.push(QecOp::XError {
                prob: p_meas,
                targets: all_anc.clone(),
            });
        }
        r_ops.push(QecOp::MeasureResetZ {
            targets: all_anc.clone(),
        });
        r_ops.push(QecOp::ShiftCoords {
            shifts: vec![0.0, 0.0, 1.0],
        });
        for (s_idx, (_, _, (x, y))) in z_stabs.iter().enumerate() {
            let cur = -((n_anc - s_idx) as isize);
            let recs = if is_first {
                vec![cur]
            } else {
                vec![cur, cur - (n_anc as isize)]
            };
            r_ops.push(QecOp::Detector {
                coords: vec![*x, *y, 0.0],
                rec_offsets: recs,
            });
        }
        for (s_idx, (_, _, (x, y))) in x_stabs.iter().enumerate() {
            let cur = -((n_x - s_idx) as isize);
            if !is_first {
                r_ops.push(QecOp::Detector {
                    coords: vec![*x, *y, 0.0],
                    rec_offsets: vec![cur, cur - (n_anc as isize)],
                });
            }
        }
        r_ops
    };

    ops.extend(build_round(true));
    if rounds > 1 {
        ops.push(QecOp::Repeat {
            count: rounds - 1,
            body: build_round(false),
        });
    }
    ops.push(QecOp::MeasureZ {
        targets: data_qubits,
    });
    for (s_idx, (_, supp, (x, y))) in z_stabs.iter().enumerate() {
        let mut recs: Vec<isize> = supp.iter().map(|&dq| -((n_data - dq) as isize)).collect();
        recs.push(-((n_data + n_anc - s_idx) as isize));
        ops.push(QecOp::Detector {
            coords: vec![*x, *y, 1.0],
            rec_offsets: recs,
        });
    }
    let obs_recs: Vec<isize> = (0..distance)
        .map(|r| -((n_data - q_data(r, 0)) as isize))
        .collect();
    ops.push(QecOp::ObservableInclude {
        index: 0,
        rec_offsets: obs_recs,
    });

    Ok(QecCircuit { ops })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_tableau_bell_and_ghz_exact_correlations() {
        let mut tab = StabilizerTableau::new(3).unwrap();
        tab.h(0).unwrap();
        tab.cx(0, 1).unwrap();
        tab.cx(1, 2).unwrap();
        assert_eq!(
            tab.expectation_pauli_product(&[
                PauliTarget {
                    pauli: PauliTermKind::Z,
                    qubit: 0
                },
                PauliTarget {
                    pauli: PauliTermKind::Z,
                    qubit: 1
                },
            ])
            .unwrap(),
            1
        );
        assert_eq!(
            tab.expectation_pauli_product(&[
                PauliTarget {
                    pauli: PauliTermKind::X,
                    qubit: 0
                },
                PauliTarget {
                    pauli: PauliTermKind::X,
                    qubit: 1
                },
                PauliTarget {
                    pauli: PauliTermKind::X,
                    qubit: 2
                },
            ])
            .unwrap(),
            1
        );
        assert_eq!(
            tab.expectation_pauli_product(&[PauliTarget {
                pauli: PauliTermKind::Z,
                qubit: 0
            }])
            .unwrap(),
            0
        );
    }

    #[test]
    fn unit_geometric_skip_matches_binomial_mean() {
        let mut rng = SplitMix64::new(0x1234_5678);
        let p = 0.015;
        let trials = 50_000usize;
        let mut hits = 0usize;
        sample_geometric_skip(&mut rng, p, trials, |_, _| hits += 1);
        let expected = p * (trials as f64);
        let sigma = (expected * (1.0 - p)).sqrt();
        assert!(
            ((hits as f64) - expected).abs() < 4.0 * sigma,
            "hits={hits}, expected={expected:.1}"
        );
    }

    #[test]
    fn unit_surface_d5_zero_noise_detectors_pass() {
        let circ = build_rotated_surface_qec_circuit(5, 3, 0.002, 0.002).unwrap();
        let rep = verify_noiseless_detectors(&circ, 99).unwrap();
        assert!(rep.all_detectors_zero);
        assert_eq!(rep.num_detectors, 12 + 24 * 2 + 12);
    }
}
