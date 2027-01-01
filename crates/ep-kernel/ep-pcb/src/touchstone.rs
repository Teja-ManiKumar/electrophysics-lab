//! Phase B3 — Fail-closed IEEE Touchstone (`.s1p`/`.s2p`) parser and VNA-vs.-Simulated
//! S-parameter passivity, reciprocity, and residual comparison engine.

use crate::sipi::SParamPoint;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchstoneFormatKind {
    Ri,
    Ma,
    Db,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplexS {
    pub re: f64,
    pub im: f64,
}

impl ComplexS {
    fn from_pair(a: f64, b: f64, fmt: TouchstoneFormatKind) -> Self {
        match fmt {
            TouchstoneFormatKind::Ri => Self { re: a, im: b },
            TouchstoneFormatKind::Ma => {
                let rad = b.to_radians();
                Self {
                    re: a * rad.cos(),
                    im: a * rad.sin(),
                }
            }
            TouchstoneFormatKind::Db => {
                let mag = 10.0_f64.powf(a / 20.0);
                let rad = b.to_radians();
                Self {
                    re: mag * rad.cos(),
                    im: mag * rad.sin(),
                }
            }
        }
    }

    pub fn mag(&self) -> f64 {
        self.re.hypot(self.im)
    }

    pub fn db(&self) -> f64 {
        20.0 * self.mag().max(1e-12).log10()
    }

    pub fn phase_deg(&self) -> f64 {
        self.im.atan2(self.re).to_degrees()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchstoneSample {
    pub freq_hz: f64,
    pub s11: ComplexS,
    pub s21: Option<ComplexS>,
    pub s12: Option<ComplexS>,
    pub s22: Option<ComplexS>,
    /// Largest singular value of the 1x1 or 2x2 scattering matrix.
    pub max_singular_value: f64,
    /// `|S11|^2 + |S21|^2` (must be <= 1 for passive lossless/lossy 2-port).
    pub port1_power_sum: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchstoneSnpReport {
    pub ports: usize,
    pub freq_unit: String,
    pub param_kind: String,
    pub format: TouchstoneFormatKind,
    pub z0_ohm: f64,
    pub raw_sha256: String,
    pub point_count: usize,
    pub f_min_ghz: f64,
    pub f_max_ghz: f64,
    pub max_singular_value: f64,
    pub passive_pass: bool,
    pub min_s21_db: Option<f64>,
    pub max_s21_db: Option<f64>,
    pub min_s11_db: f64,
    pub max_s11_db: f64,
    pub max_reciprocity_err: Option<f64>,
    pub samples: Vec<TouchstoneSample>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchstoneResidualPoint {
    pub freq_ghz: f64,
    pub meas_s21_db: f64,
    pub sim_s21_db: f64,
    pub err_s21_db: f64,
    pub meas_s11_db: f64,
    pub sim_s11_db: f64,
    pub err_s11_db: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchstoneComparisonReport {
    pub parsed: TouchstoneSnpReport,
    pub overlap_points: usize,
    pub s21_rmse_db: Option<f64>,
    pub s11_rmse_db: Option<f64>,
    pub max_abs_s21_err_db: Option<f64>,
    pub max_abs_s11_err_db: Option<f64>,
    pub validation_tier: String,
    pub residuals: Vec<TouchstoneResidualPoint>,
    pub notes: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// Exact spectral norm `sigma_max` of a 2x2 complex matrix via eigenvalues of `S^H S`.
fn max_singular_value_2x2(s11: &ComplexS, s12: &ComplexS, s21: &ComplexS, s22: &ComplexS) -> f64 {
    let a = s11.re * s11.re + s11.im * s11.im + s21.re * s21.re + s21.im * s21.im;
    let d = s12.re * s12.re + s12.im * s12.im + s22.re * s22.re + s22.im * s22.im;
    // b = conj(s11)*s12 + conj(s21)*s22
    let br = (s11.re * s12.re + s11.im * s12.im) + (s21.re * s22.re + s21.im * s22.im);
    let bi = (s11.re * s12.im - s11.im * s12.re) + (s21.re * s22.im - s21.im * s22.re);
    let b2 = br * br + bi * bi;
    let trace = a + d;
    let diff = a - d;
    let disc = (diff * diff + 4.0 * b2).max(0.0).sqrt();
    (0.5 * (trace + disc)).max(0.0).sqrt()
}

/// Parse IEEE Touchstone 1.0/1.1 `.s1p` or `.s2p` text fail-closed.
pub fn parse_touchstone_snp(
    raw: &str,
    declared_ports: usize,
) -> Result<TouchstoneSnpReport, String> {
    if declared_ports != 1 && declared_ports != 2 {
        return Err(format!(
            "unsupported Touchstone port count {declared_ports} (expected 1 or 2)"
        ));
    }
    let mut freq_scale = 1.0e9_f64;
    let mut freq_unit = "GHz".to_string();
    let mut param_kind = "S".to_string();
    let mut format = TouchstoneFormatKind::Ma;
    let mut z0_ohm = 50.0_f64;
    let mut saw_option = false;
    let mut tokens: Vec<(usize, f64)> = Vec::new();

    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let clean = raw_line.split('!').next().unwrap_or("").trim();
        if clean.is_empty() {
            continue;
        }
        if let Some(opts) = clean.strip_prefix('#') {
            saw_option = true;
            let parts: Vec<&str> = opts.split_whitespace().collect();
            let mut i = 0usize;
            while i < parts.len() {
                let u = parts[i].to_ascii_uppercase();
                match u.as_str() {
                    "HZ" => {
                        freq_scale = 1.0;
                        freq_unit = "Hz".into();
                    }
                    "KHZ" => {
                        freq_scale = 1.0e3;
                        freq_unit = "kHz".into();
                    }
                    "MHZ" => {
                        freq_scale = 1.0e6;
                        freq_unit = "MHz".into();
                    }
                    "GHZ" => {
                        freq_scale = 1.0e9;
                        freq_unit = "GHz".into();
                    }
                    "S" => param_kind = "S".into(),
                    "Y" | "Z" => {
                        return Err(format!(
                            "line {line_no}: Touchstone parameter '{u}' not supported for passivity residual comparison (expected S)"
                        ));
                    }
                    "RI" => format = TouchstoneFormatKind::Ri,
                    "MA" => format = TouchstoneFormatKind::Ma,
                    "DB" => format = TouchstoneFormatKind::Db,
                    "R" => {
                        let tok = parts.get(i + 1).ok_or_else(|| {
                            format!("line {line_no}: missing reference impedance after 'R'")
                        })?;
                        let z = tok.parse::<f64>().map_err(|_| {
                            format!("line {line_no}: invalid reference impedance '{tok}'")
                        })?;
                        if !z.is_finite() || z <= 0.0 {
                            return Err(format!(
                                "line {line_no}: reference impedance Z0 must be finite and > 0 (got {z})"
                            ));
                        }
                        z0_ohm = z;
                        i += 1;
                    }
                    other => {
                        return Err(format!(
                            "line {line_no}: unsupported Touchstone option token '{other}'"
                        ));
                    }
                }
                i += 1;
            }
            continue;
        }
        for tok in clean.split_whitespace() {
            let v = tok.parse::<f64>().map_err(|_| {
                format!("line {line_no}: invalid numeric token '{tok}' in Touchstone data")
            })?;
            if !v.is_finite() {
                return Err(format!(
                    "line {line_no}: non-finite numeric value '{tok}' in Touchstone data"
                ));
            }
            tokens.push((line_no, v));
        }
    }

    if !saw_option {
        return Err("line 1: missing Touchstone option line '# <unit> S <RI|MA|DB> R <Z0>'".into());
    }
    let vals_per_row = 1 + 2 * declared_ports * declared_ports;
    if tokens.is_empty() {
        return Err("Touchstone document contains zero data rows".into());
    }
    if !tokens.len().is_multiple_of(vals_per_row) {
        let last_ln = tokens.last().map(|t| t.0).unwrap_or(1);
        return Err(format!(
            "line {last_ln}: truncated Touchstone data (got {} values, expected multiple of {vals_per_row} for {declared_ports}-port)",
            tokens.len()
        ));
    }

    let mut samples = Vec::with_capacity(tokens.len() / vals_per_row);
    let mut prev_f = -1.0_f64;
    let mut max_sv = 0.0_f64;
    let mut min_s21_db = f64::INFINITY;
    let mut max_s21_db = f64::NEG_INFINITY;
    let mut min_s11_db = f64::INFINITY;
    let mut max_s11_db = f64::NEG_INFINITY;
    let mut max_recip = 0.0_f64;

    for chunk in tokens.chunks_exact(vals_per_row) {
        let ln = chunk[0].0;
        let f_hz = chunk[0].1 * freq_scale;
        if f_hz < 0.0 || f_hz <= prev_f {
            return Err(format!(
                "line {ln}: frequency must be non-negative and strictly increasing (got {f_hz} Hz after {prev_f} Hz)"
            ));
        }
        prev_f = f_hz;

        let s11 = ComplexS::from_pair(chunk[1].1, chunk[2].1, format);
        min_s11_db = min_s11_db.min(s11.db());
        max_s11_db = max_s11_db.max(s11.db());

        let (s21, s12, s22, sv, psum) = if declared_ports == 2 {
            let s21 = ComplexS::from_pair(chunk[3].1, chunk[4].1, format);
            let s12 = ComplexS::from_pair(chunk[5].1, chunk[6].1, format);
            let s22 = ComplexS::from_pair(chunk[7].1, chunk[8].1, format);
            let sv = max_singular_value_2x2(&s11, &s12, &s21, &s22);
            let psum = s11.mag().powi(2) + s21.mag().powi(2);
            min_s21_db = min_s21_db.min(s21.db());
            max_s21_db = max_s21_db.max(s21.db());
            max_recip = max_recip.max((s21.re - s12.re).hypot(s21.im - s12.im));
            (Some(s21), Some(s12), Some(s22), sv, psum)
        } else {
            let m = s11.mag();
            (None, None, None, m, m * m)
        };
        max_sv = max_sv.max(sv);
        samples.push(TouchstoneSample {
            freq_hz: f_hz,
            s11,
            s21,
            s12,
            s22,
            max_singular_value: sv,
            port1_power_sum: psum,
        });
    }

    let f_min_ghz = samples.first().map(|s| s.freq_hz * 1e-9).unwrap_or(0.0);
    let f_max_ghz = samples.last().map(|s| s.freq_hz * 1e-9).unwrap_or(0.0);

    Ok(TouchstoneSnpReport {
        ports: declared_ports,
        freq_unit,
        param_kind,
        format,
        z0_ohm,
        raw_sha256: sha256_hex(raw.as_bytes()),
        point_count: samples.len(),
        f_min_ghz,
        f_max_ghz,
        max_singular_value: max_sv,
        passive_pass: max_sv <= 1.0 + 1e-6,
        min_s21_db: (declared_ports == 2).then_some(min_s21_db),
        max_s21_db: (declared_ports == 2).then_some(max_s21_db),
        min_s11_db,
        max_s11_db,
        max_reciprocity_err: (declared_ports == 2).then_some(max_recip),
        samples,
    })
}

fn interp_db(points: &[SParamPoint], freq_mhz: f64, pick_s21: bool) -> Option<f64> {
    if points.len() < 2 {
        return None;
    }
    if freq_mhz < points.first()?.freq_mhz || freq_mhz > points.last()?.freq_mhz {
        return None;
    }
    for win in points.windows(2) {
        let a = &win[0];
        let b = &win[1];
        if freq_mhz >= a.freq_mhz && freq_mhz <= b.freq_mhz {
            let span = (b.freq_mhz - a.freq_mhz).max(1e-12);
            let t = (freq_mhz - a.freq_mhz) / span;
            let va = if pick_s21 { a.s21_db } else { a.s11_db };
            let vb = if pick_s21 { b.s21_db } else { b.s11_db };
            return Some(va + t * (vb - va));
        }
    }
    None
}

/// Overlay a measured `.s1p`/`.s2p` Touchstone sweep against simulated `ep-pcb` `SParamPoint`s.
pub fn compare_touchstone_to_simulated(
    raw_touchstone: &str,
    declared_ports: usize,
    sim_points: &[SParamPoint],
) -> Result<TouchstoneComparisonReport, String> {
    let parsed = parse_touchstone_snp(raw_touchstone, declared_ports)?;
    let mut residuals = Vec::new();
    let mut sum_s21_sq = 0.0_f64;
    let mut sum_s11_sq = 0.0_f64;
    let mut max_s21 = 0.0_f64;
    let mut max_s11 = 0.0_f64;

    if declared_ports == 2 && sim_points.len() >= 2 {
        for s in &parsed.samples {
            let Some(ref s21) = s.s21 else { continue };
            let freq_mhz = s.freq_hz * 1e-6;
            let (Some(sim_s21), Some(sim_s11)) = (
                interp_db(sim_points, freq_mhz, true),
                interp_db(sim_points, freq_mhz, false),
            ) else {
                continue;
            };
            let meas_s21 = s21.db();
            let meas_s11 = s.s11.db();
            let e21 = meas_s21 - sim_s21;
            let e11 = meas_s11 - sim_s11;
            sum_s21_sq += e21 * e21;
            sum_s11_sq += e11 * e11;
            max_s21 = max_s21.max(e21.abs());
            max_s11 = max_s11.max(e11.abs());
            residuals.push(TouchstoneResidualPoint {
                freq_ghz: s.freq_hz * 1e-9,
                meas_s21_db: meas_s21,
                sim_s21_db: sim_s21,
                err_s21_db: e21,
                meas_s11_db: meas_s11,
                sim_s11_db: sim_s11,
                err_s11_db: e11,
            });
        }
    }

    let n = residuals.len();
    let (s21_rmse, s11_rmse, max21, max11) = if n > 0 {
        (
            Some((sum_s21_sq / n as f64).sqrt()),
            Some((sum_s11_sq / n as f64).sqrt()),
            Some(max_s21),
            Some(max_s11),
        )
    } else {
        (None, None, None, None)
    };
    let notes = if !parsed.passive_pass {
        format!(
            "NON-PASSIVE input detected (max singular value {:.4} > 1.0); check port impedance / S-vs-Z header",
            parsed.max_singular_value
        )
    } else if n == 0 {
        "Parsed & passivity-verified; zero frequency overlap with simulated PCB sweep — supply matching physical stackup & frequency range for correlation.".into()
    } else {
        format!(
            "Measured vs simulated overlay across {n} overlapping frequency points; unmodeled launch/connector parasitics keep tier MODEL_PREDICTED_PRE_HARDWARE."
        )
    };

    Ok(TouchstoneComparisonReport {
        parsed,
        overlap_points: n,
        s21_rmse_db: s21_rmse,
        s11_rmse_db: s11_rmse,
        max_abs_s21_err_db: max21,
        max_abs_s11_err_db: max11,
        validation_tier: "MODEL_PREDICTED_PRE_HARDWARE".into(),
        residuals,
        notes,
    })
}
