//! `ep-hil` — Phase 2C Hardware-in-the-Loop (HIL) Quarantine & Bayesian Calibration Passport.
//!
//! Enforces strict physical honesty (Simulation Evidence != Physical Validation):
//! - Raw oscilloscope CSV / SCPI traces are ingested into QUARANTINE with SHA-256 checksums.
//! - Synthetic traces, missing instrument calibration metadata, missing reviewer signoff,
//!   or train/holdout device-ID overlap are refused fail-closed.
//! - Only authenticated, disjoint physical holdouts passing the posterior 95% Bayesian
//!   discrepancy bound earn `EvidenceTier::Tier4PhysicallyCalibrated`.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const HIL_PASSPORT_FORMAT: &str = "electrophysics-lab/hil-passport/1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EvidenceTier {
    QuarantinedNoGo,
    Tier1Numerical,
    Tier2CrossSolverOracle,
    Tier3DatasheetBound,
    /// Numerical discrepancy passed against declared metadata, but instrument/reviewer
    /// provenance is not cryptographically authenticated (cannot qualify physical hardware).
    MeasurementComparisonPassedProvenanceUnverified,
    /// Reserved for independently attested, cryptographically authenticated physical holdouts.
    Tier4PhysicallyCalibrated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceSample {
    pub time_s: f64,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstrumentProvenance {
    pub instrument_model: String,
    pub serial_number: String,
    pub calibration_cert_id: String,
    pub sample_rate_hz: f64,
    pub sensor_sigma: f64,
    pub device_id: String,
    pub train_device_ids: Vec<String>,
    pub reviewer_id: Option<String>,
    /// Must be explicitly `false`; synthetic/simulated captures are always quarantined.
    pub is_synthetic: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BayesianDiscrepancy {
    pub sample_count: usize,
    pub empirical_mean_bias: f64,
    pub empirical_rmse: f64,
    pub empirical_max_abs_err: f64,
    pub posterior_bias_mean: f64,
    pub posterior_bias_sigma: f64,
    /// Two-sided 95% predictive discrepancy envelope: |mu_post| + 1.96 * sqrt(sigma_post^2 + sigma_obs^2).
    pub predictive_95_bound: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationPassport {
    pub format: String,
    pub tier: EvidenceTier,
    pub upgraded_to_tier4: bool,
    pub target_tolerance: f64,
    pub raw_csv_sha256: String,
    pub discrepancy: Option<BayesianDiscrepancy>,
    pub quarantine_reasons: Vec<String>,
    pub passport_sha256: String,
}

/// Parse a 2-column oscilloscope/Arduino CSV (`time_s,value`) with `#` comments and header support.
pub fn parse_trace_csv(csv_text: &str) -> Result<(Vec<TraceSample>, String), String> {
    let mut samples = Vec::new();
    let mut prev_t: Option<f64> = None;

    for (line_idx, raw) in csv_text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split(',');
        let a = parts.next().unwrap_or("").trim();
        let b = parts.next().unwrap_or("").trim();
        // Skip header row if first token is non-numeric on first data line
        let Ok(t) = a.parse::<f64>() else {
            if samples.is_empty() {
                continue;
            }
            return Err(format!(
                "line {}: non-numeric timestamp '{a}'",
                line_idx + 1
            ));
        };
        let v = b
            .parse::<f64>()
            .map_err(|_| format!("line {}: non-numeric value '{b}'", line_idx + 1))?;
        if !t.is_finite() || !v.is_finite() {
            return Err(format!("line {}: non-finite trace value", line_idx + 1));
        }
        if let Some(pt) = prev_t {
            if t <= pt {
                return Err(format!(
                    "line {}: timestamps must be strictly increasing ({t} <= {pt})",
                    line_idx + 1
                ));
            }
        }
        prev_t = Some(t);
        samples.push(TraceSample {
            time_s: t,
            value: v,
        });
    }

    if samples.len() < 10 {
        return Err(format!(
            "INSUFFICIENT_HOLDOUT_SAMPLES: got {}, require >= 10 samples",
            samples.len()
        ));
    }

    let raw_sha = sha256_hex(csv_text.as_bytes());
    Ok((samples, raw_sha))
}

/// Conjugate Normal-Normal Bayesian updating of model-form bias and predictive discrepancy bound.
pub fn compute_bayesian_discrepancy(
    measured: &[TraceSample],
    simulated: &[f64],
    prior_bias_sigma: f64,
    sensor_sigma: f64,
) -> Result<BayesianDiscrepancy, String> {
    if measured.len() != simulated.len() || measured.len() < 10 {
        return Err("measured and simulated vectors must have equal length >= 10".to_string());
    }
    if !prior_bias_sigma.is_finite()
        || prior_bias_sigma <= 0.0
        || !sensor_sigma.is_finite()
        || sensor_sigma <= 0.0
    {
        return Err("prior_bias_sigma and sensor_sigma must be > 0".to_string());
    }

    let n = measured.len() as f64;
    let mut sum_r = 0.0_f64;
    let mut sum_r2 = 0.0_f64;
    let mut max_abs = 0.0_f64;

    for (m, &s) in measured.iter().zip(simulated.iter()) {
        if !s.is_finite() {
            return Err("non-finite simulated sample".to_string());
        }
        let r = m.value - s;
        sum_r += r;
        sum_r2 += r * r;
        max_abs = max_abs.max(r.abs());
    }

    let mean_r = sum_r / n;
    let rmse = (sum_r2 / n).sqrt();
    let emp_var = if measured.len() > 1 {
        measured
            .iter()
            .zip(simulated.iter())
            .map(|(m, &s)| {
                let d = (m.value - s) - mean_r;
                d * d
            })
            .sum::<f64>()
            / (n - 1.0)
    } else {
        0.0
    };

    // Effective observation variance accounts for both instrument floor and empirical residual spread
    let obs_var = (sensor_sigma * sensor_sigma).max(emp_var);
    let prior_prec = 1.0 / (prior_bias_sigma * prior_bias_sigma);
    let data_prec = n / obs_var;
    let post_var = 1.0 / (prior_prec + data_prec);
    let post_mean = post_var * (data_prec * mean_r);
    let post_sigma = post_var.sqrt();
    let predictive_sigma = (post_var + obs_var).sqrt();
    let predictive_95_bound = post_mean.abs() + 1.96 * predictive_sigma;

    Ok(BayesianDiscrepancy {
        sample_count: measured.len(),
        empirical_mean_bias: mean_r,
        empirical_rmse: rmse,
        empirical_max_abs_err: max_abs,
        posterior_bias_mean: post_mean,
        posterior_bias_sigma: post_sigma,
        predictive_95_bound,
    })
}

/// Evaluate a physical HIL capture through quarantine gates + Bayesian calibration.
pub fn evaluate_hil_calibration(
    csv_text: &str,
    simulated_values: &[f64],
    provenance: &InstrumentProvenance,
    prior_bias_sigma: f64,
    target_tolerance: f64,
) -> CalibrationPassport {
    let mut reasons = Vec::new();
    let raw_csv_sha256 = sha256_hex(csv_text.as_bytes());

    // Gate 1: Reject synthetic or unauthenticated provenance fail-closed
    let model_lc = provenance.instrument_model.to_ascii_lowercase();
    if provenance.is_synthetic
        || model_lc.contains("synthetic")
        || model_lc.contains("simulated")
        || model_lc.contains("mock")
    {
        reasons.push(
            "QUARANTINE_SYNTHETIC_SOURCE: synthetic/simulated captures cannot qualify hardware"
                .to_string(),
        );
    }
    if provenance.instrument_model.trim().is_empty() || provenance.serial_number.trim().is_empty() {
        reasons.push(
            "QUARANTINE_MISSING_INSTRUMENT_ID: instrument model and serial number are required"
                .to_string(),
        );
    }
    if provenance.calibration_cert_id.trim().is_empty() {
        reasons.push(
            "QUARANTINE_UNCALIBRATED_INSTRUMENT: missing instrument calibration certificate ID"
                .to_string(),
        );
    }
    if provenance
        .reviewer_id
        .as_deref()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        reasons.push(
            "QUARANTINE_NO_REVIEWER_SIGNOFF: independent human reviewer ID is required".to_string(),
        );
    }
    if provenance.device_id.trim().is_empty() {
        reasons.push(
            "QUARANTINE_MISSING_DEVICE_ID: physical holdout device ID is required".to_string(),
        );
    }

    // Gate 2: Strict device-level train/holdout separation (Phase 50 rule)
    let train_set: BTreeSet<String> = provenance
        .train_device_ids
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    if train_set.contains(&provenance.device_id.trim().to_ascii_lowercase()) {
        reasons.push(format!(
            "HOLDOUT_DEVICE_OVERLAP: holdout device '{}' also appears in training devices",
            provenance.device_id
        ));
    }

    if !provenance.sample_rate_hz.is_finite() || provenance.sample_rate_hz <= 0.0 {
        reasons.push(
            "QUARANTINE_INVALID_SAMPLE_RATE: sample_rate_hz must be finite and > 0".to_string(),
        );
    }

    // Gate 3: Parse CSV, verify timestamp cadence against sample_rate_hz, & compute Bayesian discrepancy
    let discrepancy = match parse_trace_csv(csv_text) {
        Ok((samples, _)) => {
            if provenance.sample_rate_hz.is_finite() && provenance.sample_rate_hz > 0.0 {
                let expected_dt = 1.0 / provenance.sample_rate_hz;
                for w in samples.windows(2) {
                    let dt = w[1].time_s - w[0].time_s;
                    let rel_err = (dt - expected_dt).abs() / expected_dt;
                    if rel_err > 0.05 {
                        reasons.push(format!(
                            "SAMPLE_RATE_MISMATCH: observed dt={dt:.6e}s differs from 1/sample_rate_hz={expected_dt:.6e}s by {:.1}%",
                            rel_err * 100.0
                        ));
                        break;
                    }
                }
            }
            match compute_bayesian_discrepancy(
                &samples,
                simulated_values,
                prior_bias_sigma,
                provenance.sensor_sigma,
            ) {
                Ok(disc) => Some(disc),
                Err(e) => {
                    reasons.push(format!("BAYESIAN_CALC_REFUSED: {e}"));
                    None
                }
            }
        }
        Err(e) => {
            reasons.push(format!("CSV_QUARANTINE_ERROR: {e}"));
            None
        }
    };

    let mut tier = EvidenceTier::QuarantinedNoGo;
    // Fail-closed physical honesty: self-declared metadata can NEVER upgrade to Tier 4.
    let upgraded = false;

    if reasons.is_empty() {
        if let Some(ref disc) = discrepancy {
            if target_tolerance.is_finite()
                && target_tolerance > 0.0
                && disc.predictive_95_bound <= target_tolerance
                && disc.empirical_max_abs_err <= target_tolerance
            {
                tier = EvidenceTier::MeasurementComparisonPassedProvenanceUnverified;
                reasons.push(
                    "PROVENANCE_UNVERIFIED: numerical comparison passed, but self-declared instrument/reviewer metadata cannot grant Tier4PhysicallyCalibrated without independent cryptographic attestation"
                        .to_string(),
                );
            } else {
                tier = EvidenceTier::Tier3DatasheetBound;
                reasons.push(format!(
                    "MODEL_DISCREPANCY_EXCEEDS_TOLERANCE: 95% bound {:.4}, max_abs_err {:.4} vs target {:.4}",
                    disc.predictive_95_bound, disc.empirical_max_abs_err, target_tolerance
                ));
            }
        }
    }

    let mut passport = CalibrationPassport {
        format: HIL_PASSPORT_FORMAT.to_string(),
        tier,
        upgraded_to_tier4: upgraded,
        target_tolerance,
        raw_csv_sha256,
        discrepancy,
        quarantine_reasons: reasons,
        passport_sha256: String::new(),
    };
    let canonical = serde_json::to_vec(&passport).unwrap_or_default();
    passport.passport_sha256 = sha256_hex(&canonical);
    passport
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}
