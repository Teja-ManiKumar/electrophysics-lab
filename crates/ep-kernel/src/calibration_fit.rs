//! TODO V3-091 — Bayesian & Constrained Nonlinear Parameter Identification Engine.
//!
//! Enforces strict calibration/holdout partition isolation (`DATA_LEAKAGE_OVERLAP` fail-closed),
//! constrained Levenberg–Marquardt MAP estimation with box bounds, exact Laplace posterior
//! covariance, deterministic seeded preconditioned Metropolis–Hastings & Hamiltonian Monte Carlo
//! (HMC) posterior sampling, 95% held-out predictive intervals, Fisher Information Matrix Jacobi
//! eigendecomposition identifiability diagnostics, overfitting guards, and
//! `ValidationTier::HardwareCalibrated` promotion gating.
//!
//! Zero unsafe code, deterministic (`BTreeMap`/`BTreeSet` + `SplitMix64`), wasm32-compatible.

use crate::hardware_ingestion::MeasurementOrigin;
use crate::lab_importers::MdmDataset;
use ep_core::det_math::{det_exp, det_ln};
use ep_core::yield_report::ValidationTier;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

pub const BAYESIAN_CALIBRATION_VERSION: &str = "ep-kernel/bayesian-calibration/1";
pub const DATA_LEAKAGE_OVERLAP_CODE: &str = "DATA_LEAKAGE_OVERLAP";
pub const SPEED_OF_LIGHT_M_PER_S: f64 = 299_792_458.0;
pub const MAX_REPORTED_COND: f64 = 1.0e30;

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// ---------------------------------------------------------------------------
// Deterministic Seeded PRNG (SplitMix64 + Box–Muller)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
    cached_normal: Option<f64>,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed,
            cached_normal: None,
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `(0, 1)` strictly away from 0 to keep `ln(u)` finite.
    pub fn next_f64_open01(&mut self) -> f64 {
        let bits = self.next_u64() >> 11;
        ((bits as f64) + 0.5) / ((1u64 << 53) as f64)
    }

    /// Uniform in `[0, 1)`.
    pub fn next_f64_01(&mut self) -> f64 {
        let bits = self.next_u64() >> 11;
        (bits as f64) / ((1u64 << 53) as f64)
    }

    /// Standard normal `N(0, 1)` via Box–Muller using deterministic `det_ln`.
    pub fn next_standard_normal(&mut self) -> f64 {
        if let Some(spare) = self.cached_normal.take() {
            return spare;
        }
        let u1 = self.next_f64_open01();
        let u2 = self.next_f64_01();
        let r = (-2.0 * det_ln(u1)).sqrt();
        let angle = 2.0 * std::f64::consts::PI * u2;
        self.cached_normal = Some(r * angle.sin());
        r * angle.cos()
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust Exact Symmetric Linear Algebra (Cholesky + Jacobi Eigen)
// ---------------------------------------------------------------------------

/// Lower-triangular Cholesky factorization `A = L L^T` for symmetric positive definite `A`.
pub fn cholesky_spd(a: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = a.len();
    if n == 0 || a.iter().any(|row| row.len() != n) {
        return Err("cholesky_spd: matrix must be non-empty square".into());
    }
    let mut l = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let mut sum = a[i][j];
            if !sum.is_finite() {
                return Err("cholesky_spd: non-finite matrix entry".into());
            }
            for k in 0..j {
                sum -= l[i][k] * l[j][k];
            }
            if i == j {
                if sum <= 0.0 {
                    return Err(format!(
                        "cholesky_spd: matrix is not positive definite at pivot {i} (diag={sum:.3e})"
                    ));
                }
                l[i][j] = sum.sqrt();
            } else {
                l[i][j] = sum / l[j][j];
            }
        }
    }
    Ok(l)
}

/// Solve `L L^T x = b` given lower-triangular Cholesky factor `L`.
pub fn cholesky_solve(l: &[Vec<f64>], b: &[f64]) -> Vec<f64> {
    let n = l.len();
    let mut y = vec![0.0; n];
    for i in 0..n {
        let mut s = b[i];
        for k in 0..i {
            s -= l[i][k] * y[k];
        }
        y[i] = s / l[i][i];
    }
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let mut s = y[i];
        for k in (i + 1)..n {
            s -= l[k][i] * x[k];
        }
        x[i] = s / l[i][i];
    }
    x
}

/// Invert a symmetric positive definite matrix via exact Cholesky solves.
pub fn invert_spd(a: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = a.len();
    let l = cholesky_spd(a)?;
    let mut inv = vec![vec![0.0; n]; n];
    for j in 0..n {
        let mut e = vec![0.0; n];
        e[j] = 1.0;
        let col = cholesky_solve(&l, &e);
        for i in 0..n {
            inv[i][j] = col[i];
        }
    }
    // Enforce exact floating-point symmetry.
    for i in 0..n {
        for j in (i + 1)..n {
            let avg = 0.5 * (inv[i][j] + inv[j][i]);
            inv[i][j] = avg;
            inv[j][i] = avg;
        }
    }
    Ok(inv)
}

/// Exact symmetric Jacobi eigendecomposition returning eigenvalues sorted descending
/// and corresponding orthonormal eigenvector columns `V` (`A = V diag(lambda) V^T`).
pub fn symmetric_eigen_jacobi(a: &[Vec<f64>]) -> Result<(Vec<f64>, Vec<Vec<f64>>), String> {
    let n = a.len();
    if n == 0 || a.iter().any(|row| row.len() != n) {
        return Err("symmetric_eigen_jacobi: matrix must be non-empty square".into());
    }
    let mut d = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..n {
            let v = 0.5 * (a[i][j] + a[j][i]);
            if !v.is_finite() {
                return Err("symmetric_eigen_jacobi: non-finite entry".into());
            }
            d[i][j] = v;
        }
    }
    let mut v = vec![vec![0.0; n]; n];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }

    let max_sweeps = 100 * n * n + 64;
    for _ in 0..max_sweeps {
        let mut max_off = 0.0f64;
        let mut p = 0usize;
        let mut q = 1usize;
        for (i, row) in d.iter().enumerate() {
            for (j, &val) in row.iter().enumerate().skip(i + 1) {
                let av = val.abs();
                if av > max_off {
                    max_off = av;
                    p = i;
                    q = j;
                }
            }
        }
        let scale = (0..n).fold(1.0f64, |acc, i| acc.max(d[i][i].abs()));
        if n == 1 || max_off <= 1e-14 * scale {
            break;
        }
        let app = d[p][p];
        let aqq = d[q][q];
        let apq = d[p][q];
        let tau = (aqq - app) / (2.0 * apq);
        let t = if tau >= 0.0 {
            1.0 / (tau + (1.0 + tau * tau).sqrt())
        } else {
            -1.0 / (-tau + (1.0 + tau * tau).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;

        d[p][p] = app - t * apq;
        d[q][q] = aqq + t * apq;
        d[p][q] = 0.0;
        d[q][p] = 0.0;

        for r in 0..n {
            if r != p && r != q {
                let drp = d[r][p];
                let drq = d[r][q];
                let nrp = c * drp - s * drq;
                let nrq = s * drp + c * drq;
                d[r][p] = nrp;
                d[p][r] = nrp;
                d[r][q] = nrq;
                d[q][r] = nrq;
            }
        }
        for row in &mut v {
            let vrp = row[p];
            let vrq = row[q];
            row[p] = c * vrp - s * vrq;
            row[q] = s * vrp + c * vrq;
        }
    }

    let mut pairs: Vec<(f64, usize)> = (0..n).map(|i| (d[i][i], i)).collect();
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let eigenvalues = pairs.iter().map(|p| p.0).collect();
    let mut vecs = vec![vec![0.0; n]; n];
    for (new_col, &(_, old_col)) in pairs.iter().enumerate() {
        for r in 0..n {
            vecs[r][new_col] = v[r][old_col];
        }
    }
    Ok((eigenvalues, vecs))
}

fn mat_vec(a: &[Vec<f64>], x: &[f64]) -> Vec<f64> {
    a.iter()
        .map(|row| row.iter().zip(x.iter()).map(|(m, v)| m * v).sum())
        .collect()
}

fn quad_form(a: &[Vec<f64>], x: &[f64]) -> f64 {
    let ax = mat_vec(a, x);
    x.iter().zip(ax.iter()).map(|(xi, axi)| xi * axi).sum()
}

fn quantile_sorted(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = q.clamp(0.0, 1.0) * ((sorted.len() - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    let frac = pos - (lo as f64);
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

// ---------------------------------------------------------------------------
// Data Model & Strict Calibration / Holdout Partition Guard
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibrationRecord {
    pub record_id: String,
    pub x: Vec<f64>,
    pub y: f64,
    pub sigma: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibrationDataset {
    pub dataset_id: String,
    pub source_origin: MeasurementOrigin,
    pub instrument_id: String,
    pub calibration_cert_id: String,
    pub records: Vec<CalibrationRecord>,
    pub cal_ids: Vec<String>,
    pub holdout_ids: Vec<String>,
    pub dataset_sha256: String,
}

/// Deterministic SHA-256 over dataset identity, ordered records, and split lists.
/// Uses canonical `{:.12e}` float formatting (with `-0.0` normalized to `0.0`) so digests are
/// invariant across native, `wasm32`, and JSON parsers that lack exact-roundtrip float parsing,
/// while still rejecting any meaningful data or split tampering fail-closed.
pub fn compute_calibration_dataset_sha256(
    dataset_id: &str,
    records: &[CalibrationRecord],
    cal_ids: &[String],
    holdout_ids: &[String],
) -> String {
    let mut rec_sorted: Vec<&CalibrationRecord> = records.iter().collect();
    rec_sorted.sort_by(|a, b| a.record_id.cmp(&b.record_id));
    let mut cal_sorted = cal_ids.to_vec();
    cal_sorted.sort();
    let mut hold_sorted = holdout_ids.to_vec();
    hold_sorted.sort();

    let fmt_f64 = |v: f64| -> String {
        let nv = if v == 0.0 { 0.0 } else { v };
        format!("{nv:.12e}")
    };
    let mut hasher = Sha256::new();
    hasher.update(format!("id:{}:", dataset_id.len()).as_bytes());
    hasher.update(dataset_id.as_bytes());
    hasher.update(format!("|nrec:{}", rec_sorted.len()).as_bytes());
    for rec in rec_sorted {
        hasher.update(format!("|r:{}:", rec.record_id.len()).as_bytes());
        hasher.update(rec.record_id.as_bytes());
        hasher.update(format!(",x:{}", rec.x.len()).as_bytes());
        for &xv in &rec.x {
            hasher.update(format!(",{}", fmt_f64(xv)).as_bytes());
        }
        hasher.update(format!(",y:{},s:{}", fmt_f64(rec.y), fmt_f64(rec.sigma)).as_bytes());
    }
    hasher.update(format!("|cal:{}", cal_sorted.len()).as_bytes());
    for id in &cal_sorted {
        hasher.update(format!("|{}:{id}", id.len()).as_bytes());
    }
    hasher.update(format!("|hold:{}", hold_sorted.len()).as_bytes());
    for id in &hold_sorted {
        hasher.update(format!("|{}:{id}", id.len()).as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

impl CalibrationDataset {
    pub fn sealed(
        dataset_id: impl Into<String>,
        source_origin: MeasurementOrigin,
        instrument_id: impl Into<String>,
        calibration_cert_id: impl Into<String>,
        records: Vec<CalibrationRecord>,
        cal_ids: Vec<String>,
        holdout_ids: Vec<String>,
    ) -> Self {
        let dataset_id = dataset_id.into();
        let sha = compute_calibration_dataset_sha256(&dataset_id, &records, &cal_ids, &holdout_ids);
        Self {
            dataset_id,
            source_origin,
            instrument_id: instrument_id.into(),
            calibration_cert_id: calibration_cert_id.into(),
            records,
            cal_ids,
            holdout_ids,
            dataset_sha256: sha,
        }
    }

    /// Strict fail-closed partition and provenance guard.
    /// Guarantees `cal` and `holdout` are disjoint, non-empty, valid, and SHA-256 verified.
    pub fn validate_and_split(
        &self,
    ) -> Result<(Vec<CalibrationRecord>, Vec<CalibrationRecord>), String> {
        if self.dataset_id.trim().is_empty() {
            return Err("dataset_id must be non-empty".into());
        }
        if self.records.is_empty() {
            return Err("calibration dataset contains zero records".into());
        }
        if self.cal_ids.is_empty() {
            return Err("calibration split cal_ids must be non-empty".into());
        }
        if self.holdout_ids.is_empty() {
            return Err("holdout split holdout_ids must be non-empty".into());
        }
        let declared = self.dataset_sha256.trim().to_ascii_lowercase();
        if !is_valid_sha256_hex(&declared) {
            return Err("invalid dataset_sha256 (expected 64 lowercase hex characters)".into());
        }
        let actual = compute_calibration_dataset_sha256(
            &self.dataset_id,
            &self.records,
            &self.cal_ids,
            &self.holdout_ids,
        );
        if declared != actual {
            return Err(format!(
                "dataset SHA-256 provenance mismatch (declared {declared}, actual {actual})"
            ));
        }

        let mut by_id: BTreeMap<&str, &CalibrationRecord> = BTreeMap::new();
        for rec in &self.records {
            if rec.record_id.trim().is_empty() {
                return Err("record_id must be non-empty".into());
            }
            if !rec.y.is_finite() || !rec.sigma.is_finite() || rec.sigma <= 0.0 {
                return Err(format!(
                    "record '{}' has invalid y ({}) or sigma ({}); require finite y and sigma > 0",
                    rec.record_id, rec.y, rec.sigma
                ));
            }
            if rec.x.is_empty() || rec.x.iter().any(|v| !v.is_finite()) {
                return Err(format!(
                    "record '{}' has empty or non-finite input vector x",
                    rec.record_id
                ));
            }
            if by_id.insert(rec.record_id.as_str(), rec).is_some() {
                return Err(format!(
                    "duplicate record_id '{}' in dataset",
                    rec.record_id
                ));
            }
        }

        let mut cal_set: BTreeSet<&str> = BTreeSet::new();
        let mut cal_records = Vec::with_capacity(self.cal_ids.len());
        for id in &self.cal_ids {
            if !cal_set.insert(id.as_str()) {
                return Err(format!("duplicate record_id '{id}' inside cal_ids"));
            }
            let rec = by_id
                .get(id.as_str())
                .ok_or_else(|| format!("cal_id '{id}' not found in dataset records"))?;
            cal_records.push((*rec).clone());
        }

        let mut holdout_set: BTreeSet<&str> = BTreeSet::new();
        let mut holdout_records = Vec::with_capacity(self.holdout_ids.len());
        for id in &self.holdout_ids {
            if cal_set.contains(id.as_str()) {
                return Err(format!(
                    "{DATA_LEAKAGE_OVERLAP_CODE}: record_id '{id}' appears in both cal_ids and holdout_ids"
                ));
            }
            if !holdout_set.insert(id.as_str()) {
                return Err(format!("duplicate record_id '{id}' inside holdout_ids"));
            }
            let rec = by_id
                .get(id.as_str())
                .ok_or_else(|| format!("holdout_id '{id}' not found in dataset records"))?;
            holdout_records.push((*rec).clone());
        }

        Ok((cal_records, holdout_records))
    }
}

/// Build a strictly separated calibration/holdout dataset from a pair of real `.mdm` Kelvin
/// resistor specimen files (`cal_mdm` strictly for calibration, `holdout_mdm` strictly for holdout).
pub fn kelvin_dataset_from_mdm_pair(
    dataset_id: &str,
    instrument_id: &str,
    calibration_cert_id: &str,
    cal_mdm: &MdmDataset,
    holdout_mdm: &MdmDataset,
    sigma_floor_a: f64,
    sigma_rel_frac: f64,
) -> Result<CalibrationDataset, String> {
    if !sigma_floor_a.is_finite() || sigma_floor_a <= 0.0 {
        return Err("sigma_floor_a must be finite and > 0".into());
    }
    if !sigma_rel_frac.is_finite() || sigma_rel_frac < 0.0 {
        return Err("sigma_rel_frac must be finite and >= 0".into());
    }
    let extract = |ds: &MdmDataset, prefix: &str| -> Result<Vec<CalibrationRecord>, String> {
        let blk = ds
            .blocks
            .first()
            .ok_or_else(|| format!("MDM dataset '{prefix}' has no BEGIN_DB blocks"))?;
        let v_col = blk
            .columns
            .iter()
            .position(|c| c.starts_with('V'))
            .ok_or_else(|| format!("MDM dataset '{prefix}' missing voltage column"))?;
        let i_col = blk
            .columns
            .iter()
            .position(|c| c.starts_with('I'))
            .ok_or_else(|| format!("MDM dataset '{prefix}' missing current column"))?;
        let mut out = Vec::with_capacity(blk.rows.len());
        for (idx, row) in blk.rows.iter().enumerate() {
            let v = row[v_col];
            let i = row[i_col];
            if v.abs() < 1e-9 {
                continue;
            }
            let sigma = (sigma_floor_a * sigma_floor_a
                + (sigma_rel_frac * i.abs()) * (sigma_rel_frac * i.abs()))
            .sqrt();
            out.push(CalibrationRecord {
                record_id: format!("{prefix}_{idx}"),
                x: vec![v],
                y: i,
                sigma,
            });
        }
        Ok(out)
    };
    let cal_recs = extract(cal_mdm, "cal")?;
    let hold_recs = extract(holdout_mdm, "hold")?;
    let cal_ids: Vec<String> = cal_recs.iter().map(|r| r.record_id.clone()).collect();
    let holdout_ids: Vec<String> = hold_recs.iter().map(|r| r.record_id.clone()).collect();
    let mut records = cal_recs;
    records.extend(hold_recs);
    Ok(CalibrationDataset::sealed(
        dataset_id,
        MeasurementOrigin::PhysicalBenchMeasurement,
        instrument_id,
        calibration_cert_id,
        records,
        cal_ids,
        holdout_ids,
    ))
}

// ---------------------------------------------------------------------------
// Physics Model Trait & Serializable Built-In Models
// ---------------------------------------------------------------------------

pub trait CalibrationModel {
    fn param_count(&self) -> usize;
    fn param_names(&self) -> Vec<String>;
    fn eval(&self, x: &[f64], theta: &[f64]) -> f64;
    fn jacobian(&self, x: &[f64], theta: &[f64]) -> Vec<f64> {
        let p = self.param_count();
        let mut j = vec![0.0; p];
        let mut tp = theta.to_vec();
        let mut tm = theta.to_vec();
        for k in 0..p {
            let h = 1e-6 * theta[k].abs().max(1.0);
            tp[k] = theta[k] + h;
            tm[k] = theta[k] - h;
            j[k] = (self.eval(x, &tp) - self.eval(x, &tm)) / (2.0 * h);
            tp[k] = theta[k];
            tm[k] = theta[k];
        }
        j
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "modelKind", rename_all = "snake_case")]
pub enum BuiltinCalibrationModel {
    /// `x = [Vgs, Vds]`, `theta = [Vth0, mu0]`. `k_scale = Cox * W / L`.
    MosfetSquareLaw { k_scale: f64 },
    /// `x = [P_w, T_amb]` (steady) or `[P_w, T_amb, t_s, tau_s]` (transient), `theta = [R_th]`.
    ThermalSelfHeating,
    /// `x = [t_us]`, `theta = [T1_us]`. `P1(t) = offset + amplitude * exp(-t / T1_us)`.
    QubitT1Decay { amplitude: f64, offset: f64 },
    /// `x = [length_m]`, `theta = [eps_r]`. `t_d = length_m * sqrt(eps_r) / c0`.
    DielectricDelay,
    /// `x = [V]`, `theta = [R_kelvin_ohm]`. `I = V / R_kelvin_ohm`.
    KelvinOhmic,
    /// `x = [x0]`, `theta = [theta0, theta1]`. Intentionally rank-1 collinear: `(theta0 + theta1) * x0`.
    CollinearTwoParam,
    /// `x = [x0]`, `theta = [c0, c1, ..., c_degree]`.
    Polynomial { degree: usize },
    /// `x = [x0]`, `theta = [gain, offset]`.
    LinearGainOffset,
}

impl CalibrationModel for BuiltinCalibrationModel {
    fn param_count(&self) -> usize {
        match self {
            Self::MosfetSquareLaw { .. } => 2,
            Self::ThermalSelfHeating => 1,
            Self::QubitT1Decay { .. } => 1,
            Self::DielectricDelay => 1,
            Self::KelvinOhmic => 1,
            Self::CollinearTwoParam => 2,
            Self::Polynomial { degree } => degree + 1,
            Self::LinearGainOffset => 2,
        }
    }

    fn param_names(&self) -> Vec<String> {
        match self {
            Self::MosfetSquareLaw { .. } => vec!["v_th0_v".into(), "mu_0_m2_vs".into()],
            Self::ThermalSelfHeating => vec!["r_th_k_per_w".into()],
            Self::QubitT1Decay { .. } => vec!["t1_us".into()],
            Self::DielectricDelay => vec!["eps_r".into()],
            Self::KelvinOhmic => vec!["r_kelvin_ohm".into()],
            Self::CollinearTwoParam => vec!["theta_a".into(), "theta_b".into()],
            Self::Polynomial { degree } => (0..=*degree).map(|k| format!("c_{k}")).collect(),
            Self::LinearGainOffset => vec!["gain".into(), "offset".into()],
        }
    }

    fn eval(&self, x: &[f64], theta: &[f64]) -> f64 {
        match self {
            Self::MosfetSquareLaw { k_scale } => {
                let vgs = x[0];
                let vds = x.get(1).copied().unwrap_or(1.8);
                let vth0 = theta[0];
                let mu0 = theta[1];
                let vov = vgs - vth0;
                if vov <= 0.0 || vds <= 0.0 {
                    return 0.0;
                }
                if vov > vds {
                    mu0 * k_scale * (vov * vds - 0.5 * vds * vds)
                } else {
                    0.5 * mu0 * k_scale * vov * vov
                }
            }
            Self::ThermalSelfHeating => {
                let p_w = x[0];
                let t_amb = x.get(1).copied().unwrap_or(25.0);
                let r_th = theta[0];
                if x.len() >= 4 {
                    let t_s = x[2];
                    let tau_s = x[3].max(1e-12);
                    t_amb + r_th * p_w * (1.0 - det_exp(-t_s / tau_s))
                } else {
                    t_amb + r_th * p_w
                }
            }
            Self::QubitT1Decay { amplitude, offset } => {
                let t_us = x[0];
                let t1 = theta[0].max(1e-9);
                offset + amplitude * det_exp(-t_us / t1)
            }
            Self::DielectricDelay => {
                let len_m = x[0];
                let eps_r = theta[0].max(1e-6);
                len_m * eps_r.sqrt() / SPEED_OF_LIGHT_M_PER_S
            }
            Self::KelvinOhmic => {
                let v = x[0];
                let r = theta[0].max(1e-9);
                v / r
            }
            Self::CollinearTwoParam => (theta[0] + theta[1]) * x[0],
            Self::Polynomial { degree } => {
                let mut acc = 0.0;
                let mut pow = 1.0;
                for &coef in theta.iter().take(*degree + 1) {
                    acc += coef * pow;
                    pow *= x[0];
                }
                acc
            }
            Self::LinearGainOffset => theta[0] * x[0] + theta[1],
        }
    }

    fn jacobian(&self, x: &[f64], theta: &[f64]) -> Vec<f64> {
        match self {
            Self::MosfetSquareLaw { k_scale } => {
                let vgs = x[0];
                let vds = x.get(1).copied().unwrap_or(1.8);
                let vth0 = theta[0];
                let mu0 = theta[1];
                let vov = vgs - vth0;
                if vov <= 0.0 || vds <= 0.0 {
                    vec![0.0, 0.0]
                } else if vov > vds {
                    vec![
                        -mu0 * k_scale * vds,
                        k_scale * (vov * vds - 0.5 * vds * vds),
                    ]
                } else {
                    vec![-mu0 * k_scale * vov, 0.5 * k_scale * vov * vov]
                }
            }
            Self::ThermalSelfHeating => {
                let p_w = x[0];
                if x.len() >= 4 {
                    let t_s = x[2];
                    let tau_s = x[3].max(1e-12);
                    vec![p_w * (1.0 - det_exp(-t_s / tau_s))]
                } else {
                    vec![p_w]
                }
            }
            Self::QubitT1Decay { amplitude, .. } => {
                let t_us = x[0];
                let t1 = theta[0].max(1e-9);
                vec![amplitude * det_exp(-t_us / t1) * (t_us / (t1 * t1))]
            }
            Self::DielectricDelay => {
                let len_m = x[0];
                let eps_r = theta[0].max(1e-6);
                vec![len_m / (2.0 * eps_r.sqrt() * SPEED_OF_LIGHT_M_PER_S)]
            }
            Self::KelvinOhmic => {
                let v = x[0];
                let r = theta[0].max(1e-9);
                vec![-v / (r * r)]
            }
            Self::CollinearTwoParam => vec![x[0], x[0]],
            Self::Polynomial { degree } => {
                let mut j = Vec::with_capacity(degree + 1);
                let mut pow = 1.0;
                for _ in 0..=*degree {
                    j.push(pow);
                    pow *= x[0];
                }
                j
            }
            Self::LinearGainOffset => vec![x[0], 1.0],
        }
    }
}

// ---------------------------------------------------------------------------
// Configuration, Diagnostics & Report Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McmcSamplerKind {
    MetropolisHastings,
    Hmc,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibrationConfig {
    pub initial_theta: Vec<f64>,
    pub lower_bounds: Vec<f64>,
    pub upper_bounds: Vec<f64>,
    pub prior_mean: Vec<f64>,
    pub prior_std: Vec<f64>,
    #[serde(default)]
    pub prior_cov: Option<Vec<Vec<f64>>>,
    #[serde(default = "default_sampler")]
    pub sampler: McmcSamplerKind,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default = "default_max_lm_iters")]
    pub max_lm_iters: usize,
    #[serde(default = "default_n_chains")]
    pub n_chains: usize,
    #[serde(default = "default_burn_in")]
    pub burn_in: usize,
    #[serde(default = "default_n_samples")]
    pub n_samples_per_chain: usize,
    #[serde(default = "default_hmc_eps")]
    pub hmc_step_size: f64,
    #[serde(default = "default_hmc_steps")]
    pub hmc_leapfrog_steps: usize,
    #[serde(default = "default_max_cond")]
    pub max_condition_number: f64,
    #[serde(default = "default_min_fisher_eig")]
    pub min_fisher_eigenvalue: f64,
    #[serde(default = "default_max_overfit_ratio")]
    pub max_overfit_ratio: f64,
    #[serde(default)]
    pub max_holdout_rmse: Option<f64>,
    #[serde(default = "default_cov_min")]
    pub coverage_95_min: f64,
    #[serde(default = "default_cov_max")]
    pub coverage_95_max: f64,
    #[serde(default = "default_min_ess")]
    pub min_ess: f64,
    #[serde(default = "default_max_rhat")]
    pub max_r_hat: f64,
}

fn default_sampler() -> McmcSamplerKind {
    McmcSamplerKind::MetropolisHastings
}
fn default_seed() -> u64 {
    2_026_091
}
fn default_max_lm_iters() -> usize {
    120
}
fn default_n_chains() -> usize {
    2
}
fn default_burn_in() -> usize {
    400
}
fn default_n_samples() -> usize {
    800
}
fn default_hmc_eps() -> f64 {
    0.20
}
fn default_hmc_steps() -> usize {
    6
}
fn default_max_cond() -> f64 {
    1.0e6
}
fn default_min_fisher_eig() -> f64 {
    1.0e-12
}
fn default_max_overfit_ratio() -> f64 {
    2.5
}
fn default_cov_min() -> f64 {
    0.88
}
fn default_cov_max() -> f64 {
    0.99
}
fn default_min_ess() -> f64 {
    30.0
}
fn default_max_rhat() -> f64 {
    1.25
}

impl CalibrationConfig {
    pub fn simple(
        initial_theta: Vec<f64>,
        lower_bounds: Vec<f64>,
        upper_bounds: Vec<f64>,
        prior_mean: Vec<f64>,
        prior_std: Vec<f64>,
    ) -> Self {
        Self {
            initial_theta,
            lower_bounds,
            upper_bounds,
            prior_mean,
            prior_std,
            prior_cov: None,
            sampler: default_sampler(),
            seed: default_seed(),
            max_lm_iters: default_max_lm_iters(),
            n_chains: default_n_chains(),
            burn_in: default_burn_in(),
            n_samples_per_chain: default_n_samples(),
            hmc_step_size: default_hmc_eps(),
            hmc_leapfrog_steps: default_hmc_steps(),
            max_condition_number: default_max_cond(),
            min_fisher_eigenvalue: default_min_fisher_eig(),
            max_overfit_ratio: default_max_overfit_ratio(),
            max_holdout_rmse: None,
            coverage_95_min: default_cov_min(),
            coverage_95_max: default_cov_max(),
            min_ess: default_min_ess(),
            max_r_hat: default_max_rhat(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentifiabilityStatus {
    Identifiable,
    UnidentifiableCollinear,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum CalibrationRefusalReason {
    UnidentifiableCollinear {
        condition_number: f64,
        min_eigenvalue: f64,
    },
    HoldoutRmseExceeded {
        holdout_rmse: f64,
        max_allowed: f64,
    },
    OverfittingRatioExceeded {
        ratio: f64,
        max_allowed: f64,
    },
    CoverageOutOfBounds {
        coverage_95: f64,
        min_allowed: f64,
        max_allowed: f64,
    },
    UnverifiedProvenance {
        detail: String,
    },
    SyntheticOriginNotAllowed,
    PoorMcmcConvergence {
        r_hat_max: f64,
        ess_min: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParameterPosteriorSummary {
    pub name: String,
    pub map_estimate: f64,
    pub laplace_std: f64,
    pub mcmc_mean: f64,
    pub mcmc_std: f64,
    pub ci95_low: f64,
    pub ci95_high: f64,
    pub r_hat: f64,
    pub ess: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldoutPredictionInterval {
    pub record_id: String,
    pub y_observed: f64,
    pub y_pred_mean: f64,
    pub y_pred_std: f64,
    pub lo_95: f64,
    pub hi_95: f64,
    pub covered: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BayesianCalibrationReport {
    pub version: String,
    pub dataset_id: String,
    pub dataset_sha256: String,
    pub cal_count: usize,
    pub holdout_count: usize,
    pub leakage_checked: bool,
    pub lm_iterations: usize,
    pub lm_converged: bool,
    pub map_theta: Vec<f64>,
    pub map_objective: f64,
    pub laplace_covariance: Vec<Vec<f64>>,
    pub fisher_eigenvalues: Vec<f64>,
    pub fisher_condition_number: f64,
    pub normalized_fisher_condition_number: f64,
    pub identifiability_status: IdentifiabilityStatus,
    pub sampler: McmcSamplerKind,
    pub mcmc_acceptance_rate: f64,
    pub mcmc_burn_in: usize,
    pub mcmc_samples_total: usize,
    pub r_hat_max: f64,
    pub ess_min: f64,
    pub parameter_summaries: Vec<ParameterPosteriorSummary>,
    pub cal_rmse: f64,
    pub holdout_rmse: f64,
    pub cal_chi2_reduced: f64,
    pub holdout_chi2_reduced: f64,
    pub overfit_ratio: f64,
    pub empirical_95_coverage: f64,
    pub holdout_predictions: Vec<HeldoutPredictionInterval>,
    pub resulting_tier: ValidationTier,
    pub upgrade_granted: bool,
    pub refusal_reasons: Vec<CalibrationRefusalReason>,
    pub report_sha256: String,
}

// ---------------------------------------------------------------------------
// Core Mathematical Routines (Strictly Isolated to Calibration Split)
// ---------------------------------------------------------------------------

fn clamp_box(theta: &mut [f64], lo: &[f64], hi: &[f64]) {
    for k in 0..theta.len() {
        theta[k] = theta[k].clamp(lo[k], hi[k]);
    }
}

fn in_box(theta: &[f64], lo: &[f64], hi: &[f64]) -> bool {
    theta
        .iter()
        .enumerate()
        .all(|(k, &v)| v.is_finite() && v >= lo[k] && v <= hi[k])
}

/// Negative log-posterior `J(theta)` computed strictly on `cal_records`.
fn neg_log_posterior(
    model: &dyn CalibrationModel,
    cal_records: &[CalibrationRecord],
    theta: &[f64],
    prior_mean: &[f64],
    prior_prec: &[Vec<f64>],
) -> f64 {
    let mut data_term = 0.0;
    for rec in cal_records {
        let pred = model.eval(&rec.x, theta);
        if !pred.is_finite() {
            return f64::INFINITY;
        }
        let z = (rec.y - pred) / rec.sigma;
        data_term += z * z;
    }
    let diff: Vec<f64> = theta
        .iter()
        .zip(prior_mean.iter())
        .map(|(a, b)| a - b)
        .collect();
    0.5 * (data_term + quad_form(prior_prec, &diff))
}

/// Compute Fisher Information Matrix `F = J^T W J` and weighted gradient term `J^T W r`
/// strictly on `cal_records`.
fn fisher_and_grad(
    model: &dyn CalibrationModel,
    cal_records: &[CalibrationRecord],
    theta: &[f64],
) -> (Vec<Vec<f64>>, Vec<f64>) {
    let p = model.param_count();
    let mut fisher = vec![vec![0.0; p]; p];
    let mut jtwr = vec![0.0; p];
    for rec in cal_records {
        let pred = model.eval(&rec.x, theta);
        let r = rec.y - pred;
        let w = 1.0 / (rec.sigma * rec.sigma);
        let j = model.jacobian(&rec.x, theta);
        for a in 0..p {
            let wja = w * j[a];
            jtwr[a] += wja * r;
            for b in a..p {
                fisher[a][b] += wja * j[b];
            }
        }
    }
    for a in 0..p {
        for b in (a + 1)..p {
            fisher[b][a] = fisher[a][b];
        }
    }
    (fisher, jtwr)
}

fn solve_lm_map(
    model: &dyn CalibrationModel,
    cal_records: &[CalibrationRecord],
    cfg: &CalibrationConfig,
    prior_prec: &[Vec<f64>],
) -> Result<(Vec<f64>, f64, usize, bool), String> {
    let p = model.param_count();
    let mut theta = cfg.initial_theta.clone();
    clamp_box(&mut theta, &cfg.lower_bounds, &cfg.upper_bounds);
    let mut cur_obj = neg_log_posterior(model, cal_records, &theta, &cfg.prior_mean, prior_prec);
    if !cur_obj.is_finite() {
        return Err("initial objective is non-finite".into());
    }

    let mut lambda = 1e-3f64;
    let mut converged = false;
    let mut iters = 0usize;

    for iter in 0..cfg.max_lm_iters {
        iters = iter + 1;
        let (fisher, jtwr) = fisher_and_grad(model, cal_records, &theta);
        let diff: Vec<f64> = theta
            .iter()
            .zip(cfg.prior_mean.iter())
            .map(|(a, b)| a - b)
            .collect();
        let prior_grad = mat_vec(prior_prec, &diff);
        let mut h = vec![vec![0.0; p]; p];
        let mut rhs = vec![0.0; p];
        for a in 0..p {
            rhs[a] = jtwr[a] - prior_grad[a];
            for b in 0..p {
                h[a][b] = fisher[a][b] + prior_prec[a][b];
            }
        }

        let mut accepted = false;
        let mut last_step_norm = 0.0f64;
        for _ in 0..24 {
            let mut damped = h.clone();
            for (k, row) in damped.iter_mut().enumerate() {
                let diag_scale = h[k][k].abs().max(1.0);
                row[k] += lambda * diag_scale;
            }
            let Ok(chol) = cholesky_spd(&damped) else {
                lambda = (lambda * 10.0).min(1e12);
                continue;
            };
            let delta = cholesky_solve(&chol, &rhs);
            let mut cand: Vec<f64> = theta.iter().zip(delta.iter()).map(|(t, d)| t + d).collect();
            clamp_box(&mut cand, &cfg.lower_bounds, &cfg.upper_bounds);
            let step_norm = cand
                .iter()
                .zip(theta.iter())
                .map(|(a, b)| (a - b) * (a - b))
                .sum::<f64>()
                .sqrt();
            last_step_norm = step_norm;
            let cand_obj =
                neg_log_posterior(model, cal_records, &cand, &cfg.prior_mean, prior_prec);
            if cand_obj.is_finite() && cand_obj < cur_obj {
                let rel_improv = cur_obj - cand_obj;
                theta = cand;
                cur_obj = cand_obj;
                lambda = (lambda / 3.0).max(1e-12);
                accepted = true;
                let theta_norm = theta.iter().map(|v| v * v).sum::<f64>().sqrt();
                if step_norm <= 1e-10 * (1.0 + theta_norm)
                    || rel_improv <= 1e-12 * (1.0 + cur_obj.abs())
                {
                    converged = true;
                }
                break;
            }
            lambda = (lambda * 5.0).min(1e12);
        }

        if converged {
            break;
        }
        if !accepted {
            let theta_norm = theta.iter().map(|v| v * v).sum::<f64>().sqrt();
            if last_step_norm <= 1e-9 * (1.0 + theta_norm) || lambda >= 1e11 {
                converged = true;
            }
            break;
        }
    }

    Ok((theta, cur_obj, iters, converged))
}

fn split_rhat_and_ess(chains: &[Vec<Vec<f64>>], param_idx: usize) -> (f64, f64) {
    // Split each chain into two halves for split-chain Gelman-Rubin diagnostics.
    let mut splits: Vec<Vec<f64>> = Vec::with_capacity(chains.len() * 2);
    for ch in chains {
        let half = ch.len() / 2;
        if half >= 4 {
            splits.push(ch[..half].iter().map(|s| s[param_idx]).collect());
            splits.push(ch[half..half * 2].iter().map(|s| s[param_idx]).collect());
        }
    }
    let m = splits.len();
    if m < 2 {
        return (1.0, (chains.iter().map(Vec::len).sum::<usize>()) as f64);
    }
    let n = splits[0].len() as f64;
    let means: Vec<f64> = splits.iter().map(|s| s.iter().sum::<f64>() / n).collect();
    let grand = means.iter().sum::<f64>() / (m as f64);
    let b = n * means.iter().map(|mu| (mu - grand).powi(2)).sum::<f64>() / ((m - 1) as f64);
    let w = splits
        .iter()
        .zip(means.iter())
        .map(|(s, mu)| s.iter().map(|x| (x - mu).powi(2)).sum::<f64>() / (n - 1.0))
        .sum::<f64>()
        / (m as f64);
    let r_hat = if w <= 1e-30 {
        1.0
    } else {
        let var_plus = ((n - 1.0) / n) * w + b / n;
        (var_plus / w).max(1.0).sqrt()
    };

    // Pooled Geyer initial-positive-sequence ESS estimate.
    let mut total_ess = 0.0;
    for (s, mu) in splits.iter().zip(means.iter()) {
        let len = s.len();
        let var = s.iter().map(|x| (x - mu).powi(2)).sum::<f64>() / (len as f64);
        if var <= 1e-30 {
            total_ess += len as f64;
            continue;
        }
        let max_lag = (len / 2).min(60);
        let mut rho_sum = 0.0;
        let mut lag = 1usize;
        while lag + 1 < max_lag {
            let mut c1 = 0.0;
            let mut c2 = 0.0;
            for i in 0..(len - lag) {
                c1 += (s[i] - mu) * (s[i + lag] - mu);
            }
            for i in 0..(len - lag - 1) {
                c2 += (s[i] - mu) * (s[i + lag + 1] - mu);
            }
            let r1 = c1 / ((len as f64) * var);
            let r2 = c2 / ((len as f64) * var);
            if r1 + r2 <= 0.0 {
                break;
            }
            rho_sum += r1 + r2;
            lag += 2;
        }
        let tau = (1.0 + 2.0 * rho_sum).max(1.0);
        total_ess += (len as f64) / tau;
    }
    (r_hat, total_ess)
}

type McmcChains = Vec<Vec<Vec<f64>>>;

fn run_mcmc_chains(
    model: &dyn CalibrationModel,
    cal_records: &[CalibrationRecord],
    cfg: &CalibrationConfig,
    map_theta: &[f64],
    prior_prec: &[Vec<f64>],
    h_map: &[Vec<f64>],
    laplace_cov: &[Vec<f64>],
) -> Result<(McmcChains, f64), String> {
    let p = model.param_count();
    let l_cov = cholesky_spd(laplace_cov)?;
    let l_h = cholesky_spd(h_map)?;
    let n_chains = cfg.n_chains.max(2);
    let mut all_chains = Vec::with_capacity(n_chains);
    let mut total_proposed = 0usize;
    let mut total_accepted = 0usize;

    for chain_idx in 0..n_chains {
        let mut rng = SplitMix64::new(
            cfg.seed ^ (0x9e37_79b9_7f4a_7c15u64.wrapping_mul(chain_idx as u64 + 1)),
        );
        // Start slightly dispersed around MAP within box bounds.
        let mut z0 = vec![0.0; p];
        for z in &mut z0 {
            *z = rng.next_standard_normal();
        }
        let offset = mat_vec(&l_cov, &z0);
        let mut cur: Vec<f64> = map_theta
            .iter()
            .zip(offset.iter())
            .map(|(m, o)| m + 0.35 * o)
            .collect();
        clamp_box(&mut cur, &cfg.lower_bounds, &cfg.upper_bounds);
        let mut cur_nlp = neg_log_posterior(model, cal_records, &cur, &cfg.prior_mean, prior_prec);
        if !cur_nlp.is_finite() {
            cur = map_theta.to_vec();
            cur_nlp = neg_log_posterior(model, cal_records, &cur, &cfg.prior_mean, prior_prec);
        }

        let mut scale = 2.38 / (p as f64).sqrt();
        let mut eps = cfg.hmc_step_size.max(1e-4);
        let adapt_end = cfg.burn_in / 2;
        let mut win_acc = 0usize;
        let mut win_tot = 0usize;
        let mut samples = Vec::with_capacity(cfg.n_samples_per_chain);

        let total_steps = cfg.burn_in + cfg.n_samples_per_chain;
        for step in 0..total_steps {
            let accepted = match cfg.sampler {
                McmcSamplerKind::MetropolisHastings => {
                    let mut z = vec![0.0; p];
                    for zi in &mut z {
                        *zi = rng.next_standard_normal();
                    }
                    let delta = mat_vec(&l_cov, &z);
                    let prop: Vec<f64> = cur
                        .iter()
                        .zip(delta.iter())
                        .map(|(c, d)| c + scale * d)
                        .collect();
                    if in_box(&prop, &cfg.lower_bounds, &cfg.upper_bounds) {
                        let prop_nlp = neg_log_posterior(
                            model,
                            cal_records,
                            &prop,
                            &cfg.prior_mean,
                            prior_prec,
                        );
                        if prop_nlp.is_finite() {
                            let log_alpha = cur_nlp - prop_nlp;
                            let u = rng.next_f64_open01();
                            if log_alpha >= 0.0 || det_ln(u) < log_alpha {
                                cur = prop;
                                cur_nlp = prop_nlp;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                McmcSamplerKind::Hmc => {
                    let mut zp = vec![0.0; p];
                    for z in &mut zp {
                        *z = rng.next_standard_normal();
                    }
                    let mut mom = mat_vec(&l_h, &zp);
                    let kin_cur = 0.5 * quad_form(laplace_cov, &mom);
                    let h_cur = cur_nlp + kin_cur;

                    let mut q = cur.clone();
                    let grad_fn = |qt: &[f64]| -> Vec<f64> {
                        let (_, jtwr) = fisher_and_grad(model, cal_records, qt);
                        let diff: Vec<f64> = qt
                            .iter()
                            .zip(cfg.prior_mean.iter())
                            .map(|(a, b)| a - b)
                            .collect();
                        let pg = mat_vec(prior_prec, &diff);
                        (0..p).map(|k| -jtwr[k] + pg[k]).collect()
                    };

                    let mut g = grad_fn(&q);
                    let mut valid = true;
                    // Half momentum kick
                    for k in 0..p {
                        mom[k] -= 0.5 * eps * g[k];
                    }
                    let n_lf = cfg.hmc_leapfrog_steps.max(1);
                    for lf in 0..n_lf {
                        let vel = mat_vec(laplace_cov, &mom);
                        for k in 0..p {
                            q[k] += eps * vel[k];
                        }
                        if !in_box(&q, &cfg.lower_bounds, &cfg.upper_bounds) {
                            valid = false;
                            break;
                        }
                        g = grad_fn(&q);
                        if g.iter().any(|v| !v.is_finite()) {
                            valid = false;
                            break;
                        }
                        if lf + 1 < n_lf {
                            for k in 0..p {
                                mom[k] -= eps * g[k];
                            }
                        }
                    }
                    if valid {
                        for k in 0..p {
                            mom[k] -= 0.5 * eps * g[k];
                        }
                        let q_nlp =
                            neg_log_posterior(model, cal_records, &q, &cfg.prior_mean, prior_prec);
                        let kin_prop = 0.5 * quad_form(laplace_cov, &mom);
                        let h_prop = q_nlp + kin_prop;
                        if h_prop.is_finite() {
                            let log_alpha = h_cur - h_prop;
                            let u = rng.next_f64_open01();
                            if log_alpha >= 0.0 || det_ln(u) < log_alpha {
                                cur = q;
                                cur_nlp = q_nlp;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
            };

            if step < adapt_end {
                win_tot += 1;
                if accepted {
                    win_acc += 1;
                }
                if win_tot >= 40 {
                    let rate = (win_acc as f64) / (win_tot as f64);
                    match cfg.sampler {
                        McmcSamplerKind::MetropolisHastings => {
                            if rate > 0.45 {
                                scale = (scale * 1.15).min(5.0);
                            } else if rate < 0.25 {
                                scale = (scale * 0.85).max(0.05);
                            }
                        }
                        McmcSamplerKind::Hmc => {
                            if rate > 0.82 {
                                eps = (eps * 1.15).min(1.5);
                            } else if rate < 0.55 {
                                eps = (eps * 0.85).max(0.01);
                            }
                        }
                    }
                    win_acc = 0;
                    win_tot = 0;
                }
            }

            if step >= cfg.burn_in {
                total_proposed += 1;
                if accepted {
                    total_accepted += 1;
                }
                samples.push(cur.clone());
            }
        }
        all_chains.push(samples);
    }

    let acc_rate = if total_proposed == 0 {
        0.0
    } else {
        (total_accepted as f64) / (total_proposed as f64)
    };
    Ok((all_chains, acc_rate))
}

fn compute_report_sha256(report: &BayesianCalibrationReport) -> String {
    let val = serde_json::json!({
        "version": report.version,
        "datasetId": report.dataset_id,
        "datasetSha256": report.dataset_sha256,
        "calCount": report.cal_count,
        "holdoutCount": report.holdout_count,
        "leakageChecked": report.leakage_checked,
        "mapTheta": report.map_theta,
        "fisherConditionNumber": report.fisher_condition_number,
        "normalizedFisherConditionNumber": report.normalized_fisher_condition_number,
        "identifiabilityStatus": report.identifiability_status,
        "calRmse": report.cal_rmse,
        "holdoutRmse": report.holdout_rmse,
        "overfitRatio": report.overfit_ratio,
        "empirical95Coverage": report.empirical_95_coverage,
        "resultingTier": report.resulting_tier,
        "upgradeGranted": report.upgrade_granted,
        "refusalReasons": report.refusal_reasons,
    });
    sha256_hex(&serde_json::to_vec(&val).unwrap_or_default())
}

/// Fit physical model parameters strictly on the calibration split, draw Laplace + MCMC posterior
/// samples, evaluate 95% predictive intervals strictly on the held-out split, and gate
/// `ValidationTier::HardwareCalibrated` fail-closed.
pub fn run_bayesian_calibration(
    dataset: &CalibrationDataset,
    model: &dyn CalibrationModel,
    cfg: &CalibrationConfig,
) -> Result<BayesianCalibrationReport, String> {
    let p = model.param_count();
    if p == 0 {
        return Err("model must have at least 1 parameter".into());
    }
    if cfg.initial_theta.len() != p
        || cfg.lower_bounds.len() != p
        || cfg.upper_bounds.len() != p
        || cfg.prior_mean.len() != p
        || cfg.prior_std.len() != p
    {
        return Err(format!(
            "CalibrationConfig vector length mismatch (model expects {p} parameters)"
        ));
    }
    for k in 0..p {
        if !cfg.lower_bounds[k].is_finite()
            || !cfg.upper_bounds[k].is_finite()
            || cfg.lower_bounds[k] >= cfg.upper_bounds[k]
        {
            return Err(format!("invalid box bounds for parameter {k}"));
        }
        if !cfg.prior_std[k].is_finite() || cfg.prior_std[k] <= 0.0 {
            return Err(format!("prior_std[{k}] must be finite and > 0"));
        }
    }
    if cfg.n_samples_per_chain < 16 {
        return Err("n_samples_per_chain must be >= 16".into());
    }
    if cfg.coverage_95_min <= 0.0
        || cfg.coverage_95_max > 1.0
        || cfg.coverage_95_min >= cfg.coverage_95_max
    {
        return Err("coverage_95 bounds must satisfy 0 < min < max <= 1".into());
    }

    // 1. Strict partition & SHA-256 verification.
    //    `holdout_records` is NOT passed into any optimization, Fisher, Laplace, or MCMC call.
    let (cal_records, holdout_records) = dataset.validate_and_split()?;

    // 2. Build exact prior precision matrix Sigma_0^{-1}.
    let prior_cov = if let Some(ref cov) = cfg.prior_cov {
        if cov.len() != p || cov.iter().any(|r| r.len() != p) {
            return Err("prior_cov must be p x p".into());
        }
        cov.clone()
    } else {
        let mut cov = vec![vec![0.0; p]; p];
        for (k, row) in cov.iter_mut().enumerate() {
            row[k] = cfg.prior_std[k] * cfg.prior_std[k];
        }
        cov
    };
    let prior_prec = invert_spd(&prior_cov)?;

    // 3. Constrained Levenberg–Marquardt MAP fit strictly on `cal_records`.
    let (map_theta, map_objective, lm_iterations, lm_converged) =
        solve_lm_map(model, &cal_records, cfg, &prior_prec)?;

    // 4. Fisher Information Matrix F = J^T W J, Jacobi eigendecomposition & Laplace covariance.
    let (fisher, _) = fisher_and_grad(model, &cal_records, &map_theta);
    let (fisher_eigenvalues, _) = symmetric_eigen_jacobi(&fisher)?;
    let raw_max_eig = fisher_eigenvalues.first().copied().unwrap_or(0.0).max(0.0);
    let raw_min_eig = fisher_eigenvalues.last().copied().unwrap_or(0.0);
    let fisher_condition_number = if raw_min_eig <= 0.0 || !raw_min_eig.is_finite() {
        MAX_REPORTED_COND
    } else {
        (raw_max_eig / raw_min_eig).min(MAX_REPORTED_COND)
    };

    // Diagonal-normalized Fisher correlation matrix removes arbitrary unit scaling while still
    // detecting zero-sensitivity or collinear parameter directions.
    let mut has_zero_diag = false;
    let mut fisher_norm = vec![vec![0.0; p]; p];
    for a in 0..p {
        if fisher[a][a] <= cfg.min_fisher_eigenvalue {
            has_zero_diag = true;
        }
        for b in 0..p {
            let denom = (fisher[a][a].max(0.0) * fisher[b][b].max(0.0)).sqrt();
            fisher_norm[a][b] = if denom > 0.0 {
                fisher[a][b] / denom
            } else {
                0.0
            };
        }
    }
    let (norm_eigs, _) = symmetric_eigen_jacobi(&fisher_norm)?;
    let norm_max = norm_eigs.first().copied().unwrap_or(0.0).max(0.0);
    let norm_min = norm_eigs.last().copied().unwrap_or(0.0);
    let normalized_fisher_condition_number =
        if has_zero_diag || norm_min <= 0.0 || !norm_min.is_finite() {
            MAX_REPORTED_COND
        } else {
            (norm_max / norm_min).min(MAX_REPORTED_COND)
        };

    let identifiability_status = if has_zero_diag
        || raw_min_eig < cfg.min_fisher_eigenvalue
        || !normalized_fisher_condition_number.is_finite()
        || normalized_fisher_condition_number >= MAX_REPORTED_COND
        || normalized_fisher_condition_number > cfg.max_condition_number
    {
        IdentifiabilityStatus::UnidentifiableCollinear
    } else {
        IdentifiabilityStatus::Identifiable
    };

    let mut h_map = vec![vec![0.0; p]; p];
    for a in 0..p {
        for b in 0..p {
            h_map[a][b] = fisher[a][b] + prior_prec[a][b];
        }
    }
    let laplace_covariance = invert_spd(&h_map)?;

    // 5. Seeded MCMC posterior draws strictly from `cal_records`.
    let (chains, mcmc_acceptance_rate) = run_mcmc_chains(
        model,
        &cal_records,
        cfg,
        &map_theta,
        &prior_prec,
        &h_map,
        &laplace_covariance,
    )?;
    let flat_draws: Vec<&Vec<f64>> = chains.iter().flat_map(|c| c.iter()).collect();
    let total_draws = flat_draws.len();

    let names = model.param_names();
    let mut parameter_summaries = Vec::with_capacity(p);
    let mut r_hat_max = 1.0f64;
    let mut ess_min = f64::INFINITY;
    for k in 0..p {
        let mut vals: Vec<f64> = flat_draws.iter().map(|d| d[k]).collect();
        let mean = vals.iter().sum::<f64>() / (total_draws as f64);
        let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>()
            / ((total_draws as f64) - 1.0).max(1.0);
        vals.sort_by(|a, b| a.total_cmp(b));
        let (r_hat, ess) = split_rhat_and_ess(&chains, k);
        r_hat_max = r_hat_max.max(r_hat);
        ess_min = ess_min.min(ess);
        parameter_summaries.push(ParameterPosteriorSummary {
            name: names[k].clone(),
            map_estimate: map_theta[k],
            laplace_std: laplace_covariance[k][k].max(0.0).sqrt(),
            mcmc_mean: mean,
            mcmc_std: var.sqrt(),
            ci95_low: quantile_sorted(&vals, 0.025),
            ci95_high: quantile_sorted(&vals, 0.975),
            r_hat,
            ess,
        });
    }

    // 6. Calibration split fit residuals.
    let cal_sq_err: f64 = cal_records
        .iter()
        .map(|r| (r.y - model.eval(&r.x, &map_theta)).powi(2))
        .sum();
    let cal_chi2_sum: f64 = cal_records
        .iter()
        .map(|r| ((r.y - model.eval(&r.x, &map_theta)) / r.sigma).powi(2))
        .sum();
    let cal_rmse = (cal_sq_err / (cal_records.len() as f64)).sqrt();
    let cal_chi2_reduced = (cal_chi2_sum / (cal_records.len() as f64)).sqrt();

    // 7. Held-out posterior predictive intervals (frozen posterior + observation noise sigma_j).
    let mut pred_rng = SplitMix64::new(cfg.seed ^ 0x51a7_be31_4d92_c001);
    let mut holdout_predictions = Vec::with_capacity(holdout_records.len());
    let mut hold_sq_err = 0.0;
    let mut hold_chi2_sum = 0.0;
    let mut covered_count = 0usize;

    for rec in &holdout_records {
        let map_pred = model.eval(&rec.x, &map_theta);
        let err = rec.y - map_pred;
        hold_sq_err += err * err;
        hold_chi2_sum += (err / rec.sigma).powi(2);

        let mut ppd = Vec::with_capacity(total_draws);
        for draw in &flat_draws {
            let mu = model.eval(&rec.x, draw);
            ppd.push(mu + rec.sigma * pred_rng.next_standard_normal());
        }
        let mean = ppd.iter().sum::<f64>() / (total_draws as f64);
        let var = ppd.iter().map(|v| (v - mean).powi(2)).sum::<f64>()
            / ((total_draws as f64) - 1.0).max(1.0);
        ppd.sort_by(|a, b| a.total_cmp(b));
        let lo_95 = quantile_sorted(&ppd, 0.025);
        let hi_95 = quantile_sorted(&ppd, 0.975);
        let covered = rec.y >= lo_95 && rec.y <= hi_95;
        if covered {
            covered_count += 1;
        }
        holdout_predictions.push(HeldoutPredictionInterval {
            record_id: rec.record_id.clone(),
            y_observed: rec.y,
            y_pred_mean: mean,
            y_pred_std: var.sqrt(),
            lo_95,
            hi_95,
            covered,
        });
    }

    let holdout_rmse = (hold_sq_err / (holdout_records.len() as f64)).sqrt();
    let holdout_chi2_reduced = (hold_chi2_sum / (holdout_records.len() as f64)).sqrt();
    let overfit_ratio = if cal_rmse <= 1e-18 {
        if holdout_rmse <= 1e-18 {
            1.0
        } else {
            MAX_REPORTED_COND
        }
    } else {
        (holdout_rmse / cal_rmse).min(MAX_REPORTED_COND)
    };
    let empirical_95_coverage = (covered_count as f64) / (holdout_records.len() as f64);

    // 8. Fail-closed `ValidationTier::HardwareCalibrated` promotion gate.
    let mut refusal_reasons = Vec::new();
    if dataset.source_origin != MeasurementOrigin::PhysicalBenchMeasurement {
        refusal_reasons.push(CalibrationRefusalReason::SyntheticOriginNotAllowed);
    }
    if dataset.instrument_id.trim().is_empty() || dataset.calibration_cert_id.trim().is_empty() {
        refusal_reasons.push(CalibrationRefusalReason::UnverifiedProvenance {
            detail: "instrument_id and calibration_cert_id must be non-empty".into(),
        });
    }
    if identifiability_status == IdentifiabilityStatus::UnidentifiableCollinear {
        refusal_reasons.push(CalibrationRefusalReason::UnidentifiableCollinear {
            condition_number: normalized_fisher_condition_number,
            min_eigenvalue: raw_min_eig,
        });
    }
    if let Some(max_rmse) = cfg.max_holdout_rmse {
        if holdout_rmse > max_rmse {
            refusal_reasons.push(CalibrationRefusalReason::HoldoutRmseExceeded {
                holdout_rmse,
                max_allowed: max_rmse,
            });
        }
    }
    if !overfit_ratio.is_finite() || overfit_ratio > cfg.max_overfit_ratio {
        refusal_reasons.push(CalibrationRefusalReason::OverfittingRatioExceeded {
            ratio: overfit_ratio,
            max_allowed: cfg.max_overfit_ratio,
        });
    }
    if empirical_95_coverage < cfg.coverage_95_min || empirical_95_coverage > cfg.coverage_95_max {
        refusal_reasons.push(CalibrationRefusalReason::CoverageOutOfBounds {
            coverage_95: empirical_95_coverage,
            min_allowed: cfg.coverage_95_min,
            max_allowed: cfg.coverage_95_max,
        });
    }
    if r_hat_max > cfg.max_r_hat || ess_min < cfg.min_ess {
        refusal_reasons.push(CalibrationRefusalReason::PoorMcmcConvergence { r_hat_max, ess_min });
    }

    let upgrade_granted = refusal_reasons.is_empty();
    let resulting_tier = if upgrade_granted {
        ValidationTier::HardwareCalibrated
    } else {
        ValidationTier::ModelPredictedPreHardware
    };

    let mut report = BayesianCalibrationReport {
        version: BAYESIAN_CALIBRATION_VERSION.into(),
        dataset_id: dataset.dataset_id.clone(),
        dataset_sha256: dataset.dataset_sha256.clone(),
        cal_count: cal_records.len(),
        holdout_count: holdout_records.len(),
        leakage_checked: true,
        lm_iterations,
        lm_converged,
        map_theta,
        map_objective,
        laplace_covariance,
        fisher_eigenvalues,
        fisher_condition_number,
        normalized_fisher_condition_number,
        identifiability_status,
        sampler: cfg.sampler,
        mcmc_acceptance_rate,
        mcmc_burn_in: cfg.burn_in,
        mcmc_samples_total: total_draws,
        r_hat_max,
        ess_min,
        parameter_summaries,
        cal_rmse,
        holdout_rmse,
        cal_chi2_reduced,
        holdout_chi2_reduced,
        overfit_ratio,
        empirical_95_coverage,
        holdout_predictions,
        resulting_tier,
        upgrade_granted,
        refusal_reasons,
        report_sha256: String::new(),
    };
    report.report_sha256 = compute_report_sha256(&report);
    Ok(report)
}

/// Fail-closed verification of a `BayesianCalibrationReport`.
pub fn verify_bayesian_calibration_report(
    report: &BayesianCalibrationReport,
) -> Result<(), String> {
    if report.version != BAYESIAN_CALIBRATION_VERSION {
        return Err(format!("unsupported version '{}'", report.version));
    }
    if !report.leakage_checked {
        return Err("report lacks partition leakage verification".into());
    }
    if !is_valid_sha256_hex(&report.dataset_sha256) {
        return Err("invalid dataset_sha256".into());
    }
    if report.upgrade_granted && report.resulting_tier != ValidationTier::HardwareCalibrated {
        return Err("upgrade_granted=true requires HARDWARE_CALIBRATED".into());
    }
    if !report.upgrade_granted && report.resulting_tier == ValidationTier::HardwareCalibrated {
        return Err("refused report must not claim HARDWARE_CALIBRATED".into());
    }
    let expected = compute_report_sha256(report);
    if report.report_sha256 != expected {
        return Err(format!(
            "report SHA-256 mismatch (declared {}, actual {expected})",
            report.report_sha256
        ));
    }
    Ok(())
}

/// Live IPC / JSON request wrapper for `LivePayload::BayesianCalibrateFit`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BayesianCalibrateRequest {
    pub dataset: CalibrationDataset,
    pub model: BuiltinCalibrationModel,
    pub config: CalibrationConfig,
}
