//! TODO 9.1.2 — Held-Out Hardware Ingestion & Calibration (`ep-kernel/hardware-calibration/1`).
//!
//! Imports SHA-256-sealed physical lab measurements (CSV, oscilloscope, VNA/Touchstone,
//! and wafer-lot PCM records), enforces strict calibration/holdout partition isolation
//! (zero sample-ID leakage), refuses synthetic or uncertified data fail-closed, calibrates
//! device bias & 3-sigma tolerance bounds strictly on the `cal` split, validates on the
//! untouched `holdout` split, and upgrades `PhysicsBuildSuccessReport.validation_tier`
//! from `MODEL_PREDICTED_PRE_HARDWARE` to `HARDWARE_CALIBRATED`.

use ep_core::yield_report::{
    HardwareQualificationStatus, ValidationTier, YieldReport, YIELD_REPORT_FORMAT,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

pub const HARDWARE_CALIBRATION_VERSION: &str = "ep-kernel/hardware-calibration/1";
pub const MAX_RAW_MEASUREMENT_BYTES: usize = 512 * 1024;
pub const MIN_SPLIT_SAMPLES_PER_PARAM: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementOrigin {
    PhysicalBenchMeasurement,
    SyntheticSimulation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareRecordKind {
    CsvTable,
    OscilloscopeWaveform,
    VnaTouchstone,
    WaferLotPcm,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedHardwareDataset {
    pub dataset_id: String,
    pub source_origin: MeasurementOrigin,
    pub record_kind: HardwareRecordKind,
    pub instrument_id: String,
    pub calibration_cert_id: String,
    pub raw_payload_utf8: String,
    pub raw_sha256: String,
    #[serde(default = "default_max_holdout_rmse_pct")]
    pub max_holdout_rmse_pct: f64,
    #[serde(default = "default_max_holdout_bias_pct")]
    pub max_holdout_bias_pct: f64,
}

fn default_max_holdout_rmse_pct() -> f64 {
    5.0
}
fn default_max_holdout_bias_pct() -> f64 {
    3.0
}

impl SealedHardwareDataset {
    /// Construct a SHA-256-sealed dataset directly from verified lab-importer metadata.
    pub fn from_lab_measurement(
        dataset_id: impl Into<String>,
        record_kind: HardwareRecordKind,
        calibration_cert_id: impl Into<String>,
        metadata: &crate::lab_importers::MeasurementMetadata,
        raw_payload_utf8: String,
    ) -> Result<Self, String> {
        metadata.to_sealed_hardware_dataset(
            dataset_id,
            record_kind,
            calibration_cert_id,
            raw_payload_utf8,
        )
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareCalibrationRequest {
    pub design_id: String,
    pub yield_report: YieldReport,
    pub dataset: SealedHardwareDataset,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ParameterCalibrationSummary {
    pub parameter: String,
    pub cal_samples: usize,
    pub holdout_samples: usize,
    /// Additive bias offset fitted strictly on the calibration split: mean(measured - predicted).
    pub calibrated_bias: f64,
    /// Calibrated 1-sigma combined device + measurement spread.
    pub calibrated_sigma: f64,
    /// Recommended calibrated 3-sigma tolerance bound as % of nominal scale.
    pub calibrated_tolerance_3sigma_pct: f64,
    /// Untouched held-out RMSE after applying frozen calibration bias (%).
    pub holdout_rmse_pct: f64,
    /// Untouched held-out mean residual bias after applying frozen calibration bias (%).
    pub holdout_bias_pct: f64,
    /// Maximum |residual| / combined_sigma observed on the untouched held-out split.
    pub holdout_max_z: f64,
    pub passed_holdout_gate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HardwareCalibrationReport {
    pub version: String,
    pub design_id: String,
    pub dataset_id: String,
    pub record_kind: HardwareRecordKind,
    pub instrument_id: String,
    pub calibration_cert_id: String,
    pub raw_measurement_sha256: String,
    pub cal_sample_count: usize,
    pub holdout_sample_count: usize,
    pub leakage_checked: bool,
    pub prior_tier: ValidationTier,
    pub resulting_tier: ValidationTier,
    pub upgrade_granted: bool,
    pub upgrade_reasons: Vec<String>,
    pub parameter_calibrations: Vec<ParameterCalibrationSummary>,
    pub upgraded_yield_report: YieldReport,
    pub calibration_sha256: String,
}

#[derive(Debug, Clone)]
struct MeasurementRow {
    sample_id: String,
    parameter: String,
    predicted: f64,
    measured: f64,
    uncertainty: f64,
    is_holdout: bool,
}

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

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn sanitize_id(raw: &str, field: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(format!("{field} must be 1..=64 ASCII characters"));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(format!(
            "{field} contains forbidden characters (allowed: ASCII alphanumeric, '_', '-', '.')"
        ));
    }
    if trimmed.contains("..") {
        return Err(format!("{field} must not contain '..'"));
    }
    Ok(trimmed.to_string())
}

fn parse_measurement_rows(
    record_kind: HardwareRecordKind,
    raw_utf8: &str,
) -> Result<Vec<MeasurementRow>, String> {
    if raw_utf8.trim().is_empty() {
        return Err("raw measurement payload is empty".into());
    }
    if raw_utf8.len() > MAX_RAW_MEASUREMENT_BYTES {
        return Err(format!(
            "raw measurement payload ({} bytes) exceeds limit ({MAX_RAW_MEASUREMENT_BYTES} bytes)",
            raw_utf8.len()
        ));
    }

    let mut has_osc_meta = false;
    let mut has_vna_meta = false;
    let mut has_wafer_meta = false;
    let mut header_seen = false;
    let mut rows = Vec::new();

    for (line_idx, raw_line) in raw_utf8.lines().enumerate() {
        let line_no = line_idx + 1;
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') || line.starts_with('!') {
            let upper = line.to_ascii_uppercase();
            if upper.contains("OSC") || upper.contains("SCOPE") || upper.contains("OSCILLOSCOPE") {
                has_osc_meta = true;
            }
            if upper.contains("VNA")
                || upper.contains("TOUCHSTONE")
                || upper.contains("GHZ S")
                || upper.contains("MHZ S")
            {
                has_vna_meta = true;
            }
            if upper.contains("WAFER_LOT") || upper.contains("PCM") || upper.contains("LOT_ID") {
                has_wafer_meta = true;
            }
            continue;
        }
        if !header_seen {
            let cols: Vec<String> = line
                .split(',')
                .map(|c| c.trim().to_ascii_lowercase())
                .collect();
            let expected = [
                "sample_id",
                "parameter",
                "predicted",
                "measured",
                "uncertainty",
                "split",
            ];
            if cols.len() != expected.len() || cols.iter().zip(expected.iter()).any(|(a, b)| a != b)
            {
                return Err(format!(
                    "line {line_no}: expected CSV header 'sample_id,parameter,predicted,measured,uncertainty,split'"
                ));
            }
            header_seen = true;
            continue;
        }

        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() != 6 {
            return Err(format!(
                "line {line_no}: expected 6 columns, found {}",
                parts.len()
            ));
        }
        let sample_id = sanitize_id(parts[0], "sample_id")?;
        let parameter = sanitize_id(parts[1], "parameter")?;
        let predicted: f64 = parts[2]
            .parse()
            .map_err(|_| format!("line {line_no}: invalid predicted float '{}'", parts[2]))?;
        let measured: f64 = parts[3]
            .parse()
            .map_err(|_| format!("line {line_no}: invalid measured float '{}'", parts[3]))?;
        let uncertainty: f64 = parts[4]
            .parse()
            .map_err(|_| format!("line {line_no}: invalid uncertainty float '{}'", parts[4]))?;
        if !predicted.is_finite() || !measured.is_finite() || !uncertainty.is_finite() {
            return Err(format!(
                "line {line_no}: non-finite numeric measurement value"
            ));
        }
        if uncertainty <= 0.0 {
            return Err(format!(
                "line {line_no}: measurement uncertainty must be > 0 (got {uncertainty})"
            ));
        }
        let is_holdout = match parts[5].to_ascii_lowercase().as_str() {
            "cal" | "calibration" => false,
            "holdout" | "held_out" | "test" => true,
            other => {
                return Err(format!(
                    "line {line_no}: invalid split '{other}' (expected 'cal' or 'holdout')"
                ));
            }
        };
        rows.push(MeasurementRow {
            sample_id,
            parameter,
            predicted,
            measured,
            uncertainty,
            is_holdout,
        });
    }

    if !header_seen {
        return Err("measurement dataset is missing required CSV header row".into());
    }
    match record_kind {
        HardwareRecordKind::CsvTable => {}
        HardwareRecordKind::OscilloscopeWaveform if !has_osc_meta => {
            return Err(
                "oscilloscope_waveform record requires '# OSC' / '# SCOPE' metadata header".into(),
            );
        }
        HardwareRecordKind::VnaTouchstone if !has_vna_meta => {
            return Err(
                "vna_touchstone record requires '# VNA' or '# GHz S' metadata header".into(),
            );
        }
        HardwareRecordKind::WaferLotPcm if !has_wafer_meta => {
            return Err(
                "wafer_lot_pcm record requires '# WAFER_LOT' / '# PCM' metadata header".into(),
            );
        }
        _ => {}
    }

    if rows.is_empty() {
        return Err("measurement dataset contains zero data rows".into());
    }
    Ok(rows)
}

fn compute_calibration_seal(report: &HardwareCalibrationReport) -> String {
    let canonical = json!({
        "version": report.version,
        "designId": report.design_id,
        "datasetId": report.dataset_id,
        "recordKind": report.record_kind,
        "instrumentId": report.instrument_id,
        "calibrationCertId": report.calibration_cert_id,
        "rawMeasurementSha256": report.raw_measurement_sha256,
        "calSampleCount": report.cal_sample_count,
        "holdoutSampleCount": report.holdout_sample_count,
        "leakageChecked": report.leakage_checked,
        "priorTier": report.prior_tier,
        "resultingTier": report.resulting_tier,
        "upgradeGranted": report.upgrade_granted,
        "upgradeReasons": report.upgrade_reasons,
        "parameterCalibrations": report.parameter_calibrations,
        "upgradedYieldReport": report.upgraded_yield_report,
    });
    sha256_hex(&serde_json::to_vec(&canonical).unwrap_or_default())
}

/// Fail-closed verification of a sealed `HardwareCalibrationReport`.
pub fn verify_hardware_calibration_report(
    report: &HardwareCalibrationReport,
) -> Result<(), String> {
    if report.version != HARDWARE_CALIBRATION_VERSION {
        return Err(format!(
            "unsupported hardware calibration version '{}' (expected '{HARDWARE_CALIBRATION_VERSION}')",
            report.version
        ));
    }
    sanitize_id(&report.design_id, "designId")?;
    sanitize_id(&report.dataset_id, "datasetId")?;
    if !is_valid_sha256_hex(&report.raw_measurement_sha256) {
        return Err("invalid rawMeasurementSha256 digest".into());
    }
    if !report.leakage_checked {
        return Err("refused calibration report without leakage check".into());
    }
    if report.upgrade_granted {
        if report.resulting_tier != ValidationTier::HardwareCalibrated {
            return Err("upgradeGranted=true requires resultingTier=HARDWARE_CALIBRATED".into());
        }
        if report
            .upgraded_yield_report
            .physics_build_success
            .validation_tier
            != ValidationTier::HardwareCalibrated
        {
            return Err("upgradedYieldReport validationTier mismatch".into());
        }
        if report
            .upgraded_yield_report
            .physical_hardware_qualification
            .authenticated_measurement_sha256
            .as_deref()
            != Some(report.raw_measurement_sha256.as_str())
        {
            return Err("upgradedYieldReport authenticatedMeasurementSha256 mismatch".into());
        }
    } else if report
        .upgraded_yield_report
        .physics_build_success
        .validation_tier
        == ValidationTier::HardwareCalibrated
        && report.prior_tier == ValidationTier::ModelPredictedPreHardware
    {
        return Err("forged HARDWARE_CALIBRATED tier when upgradeGranted=false".into());
    }
    let expected = compute_calibration_seal(report);
    if report.calibration_sha256 != expected {
        return Err(format!(
            "hardware calibration SHA-256 mismatch (declared {}, actual {expected})",
            report.calibration_sha256
        ));
    }
    Ok(())
}

/// Ingest a SHA-256-sealed physical lab measurement dataset, fit tolerances strictly
/// on the `cal` split, validate on the untouched `holdout` split, and upgrade
/// `MODEL_PREDICTED_PRE_HARDWARE` -> `HARDWARE_CALIBRATED` only if every gate passes.
pub fn ingest_heldout_hardware_calibration(
    req: &HardwareCalibrationRequest,
) -> Result<HardwareCalibrationReport, String> {
    let design_id = sanitize_id(&req.design_id, "designId")?;
    let ds = &req.dataset;
    let dataset_id = sanitize_id(&ds.dataset_id, "datasetId")?;

    if req.yield_report.format != YIELD_REPORT_FORMAT {
        return Err(format!(
            "unsupported yieldReport format '{}' (expected '{YIELD_REPORT_FORMAT}')",
            req.yield_report.format
        ));
    }
    if ds.source_origin != MeasurementOrigin::PhysicalBenchMeasurement {
        return Err(
            "refused hardware calibration: synthetic_simulation origin can never unlock HARDWARE_CALIBRATED (Law 5)"
                .into(),
        );
    }
    if ds.instrument_id.trim().is_empty() {
        return Err("refused hardware calibration: instrumentId is required".into());
    }
    if ds.calibration_cert_id.trim().is_empty() {
        return Err("refused hardware calibration: calibrationCertId is required".into());
    }
    if !ds.max_holdout_rmse_pct.is_finite()
        || ds.max_holdout_rmse_pct <= 0.0
        || ds.max_holdout_rmse_pct > 25.0
    {
        return Err("maxHoldoutRmsePct must be finite and in (0, 25]".into());
    }
    if !ds.max_holdout_bias_pct.is_finite()
        || ds.max_holdout_bias_pct <= 0.0
        || ds.max_holdout_bias_pct > 25.0
    {
        return Err("maxHoldoutBiasPct must be finite and in (0, 25]".into());
    }

    let declared_sha = ds.raw_sha256.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&declared_sha) {
        return Err("rawSha256 must be a valid 64-character lowercase SHA-256 hex digest".into());
    }
    let actual_sha = sha256_hex(ds.raw_payload_utf8.as_bytes());
    if actual_sha != declared_sha {
        return Err(format!(
            "raw measurement SHA-256 tamper detected (declared {declared_sha}, actual {actual_sha})"
        ));
    }

    let rows = parse_measurement_rows(ds.record_kind, &ds.raw_payload_utf8)?;

    // Strict split-isolation & leakage check across sample_ids
    let mut cal_ids: BTreeSet<String> = BTreeSet::new();
    let mut holdout_ids: BTreeSet<String> = BTreeSet::new();
    let mut by_param: BTreeMap<String, (Vec<&MeasurementRow>, Vec<&MeasurementRow>)> =
        BTreeMap::new();

    for row in &rows {
        if row.is_holdout {
            if !holdout_ids.insert(row.sample_id.clone()) {
                return Err(format!(
                    "duplicate holdout sample_id '{}' (refused fail-closed)",
                    row.sample_id
                ));
            }
            by_param
                .entry(row.parameter.clone())
                .or_default()
                .1
                .push(row);
        } else {
            if !cal_ids.insert(row.sample_id.clone()) {
                return Err(format!(
                    "duplicate calibration sample_id '{}' (refused fail-closed)",
                    row.sample_id
                ));
            }
            by_param
                .entry(row.parameter.clone())
                .or_default()
                .0
                .push(row);
        }
    }

    if let Some(leaked) = cal_ids.intersection(&holdout_ids).next() {
        return Err(format!(
            "calibration/holdout data leakage detected: sample_id '{leaked}' appears in both splits"
        ));
    }

    let mut param_summaries = Vec::with_capacity(by_param.len());
    let mut all_holdout_passed = true;
    let mut upgrade_reasons = Vec::new();

    for (param, (cal_rows, hold_rows)) in &by_param {
        if cal_rows.len() < MIN_SPLIT_SAMPLES_PER_PARAM {
            return Err(format!(
                "parameter '{param}' has only {} calibration samples (minimum {MIN_SPLIT_SAMPLES_PER_PARAM} required)",
                cal_rows.len()
            ));
        }
        if hold_rows.len() < MIN_SPLIT_SAMPLES_PER_PARAM {
            return Err(format!(
                "parameter '{param}' has only {} held-out samples (minimum {MIN_SPLIT_SAMPLES_PER_PARAM} required)",
                hold_rows.len()
            ));
        }

        // 1. Fit additive bias & residual spread strictly on the calibration split
        let cal_n = cal_rows.len() as f64;
        let cal_bias = cal_rows
            .iter()
            .map(|r| r.measured - r.predicted)
            .sum::<f64>()
            / cal_n;
        let cal_var = cal_rows
            .iter()
            .map(|r| {
                let err = (r.measured - (r.predicted + cal_bias)).abs();
                err * err
            })
            .sum::<f64>()
            / (cal_n - 1.0).max(1.0);
        let mean_u = cal_rows.iter().map(|r| r.uncertainty).sum::<f64>() / cal_n;
        let combined_sigma = (cal_var + mean_u * mean_u).sqrt().max(1e-9);
        let mean_scale = cal_rows
            .iter()
            .map(|r| r.measured.abs().max(r.predicted.abs()).max(1e-6))
            .sum::<f64>()
            / cal_n;
        let tol_3sigma_pct = (3.0 * combined_sigma / mean_scale) * 100.0;

        // 2. Freeze cal_bias and evaluate strictly on the untouched holdout split
        let hold_n = hold_rows.len() as f64;
        let mut sq_rel_sum = 0.0;
        let mut rel_bias_sum = 0.0;
        let mut max_z = 0.0f64;

        for r in hold_rows {
            let pred_cal = r.predicted + cal_bias;
            let resid = r.measured - pred_cal;
            let denom = r.measured.abs().max(r.predicted.abs()).max(1e-6);
            let rel_pct = (resid / denom) * 100.0;
            sq_rel_sum += rel_pct * rel_pct;
            rel_bias_sum += rel_pct;
            let z = resid.abs()
                / (combined_sigma * combined_sigma + r.uncertainty * r.uncertainty).sqrt();
            if z > max_z {
                max_z = z;
            }
        }

        let holdout_rmse_pct = (sq_rel_sum / hold_n).sqrt();
        let holdout_bias_pct = rel_bias_sum / hold_n;
        let passed_gate = holdout_rmse_pct <= ds.max_holdout_rmse_pct
            && holdout_bias_pct.abs() <= ds.max_holdout_bias_pct;

        if !passed_gate {
            all_holdout_passed = false;
            upgrade_reasons.push(format!(
                "parameter '{param}' failed held-out validation (RMSE={holdout_rmse_pct:.2}% vs <= {:.2}%, |bias|={:.2}% vs <= {:.2}%)",
                ds.max_holdout_rmse_pct,
                holdout_bias_pct.abs(),
                ds.max_holdout_bias_pct
            ));
        }

        param_summaries.push(ParameterCalibrationSummary {
            parameter: param.clone(),
            cal_samples: cal_rows.len(),
            holdout_samples: hold_rows.len(),
            calibrated_bias: round4(cal_bias),
            calibrated_sigma: round4(combined_sigma),
            calibrated_tolerance_3sigma_pct: round4(tol_3sigma_pct),
            holdout_rmse_pct: round4(holdout_rmse_pct),
            holdout_bias_pct: round4(holdout_bias_pct),
            holdout_max_z: round4(max_z),
            passed_holdout_gate: passed_gate,
        });
    }

    let prior_tier = req.yield_report.physics_build_success.validation_tier;
    let mut upgraded = req.yield_report.clone();
    let resulting_tier = if all_holdout_passed {
        upgrade_reasons.push(format!(
            "All {} parameter(s) passed untouched held-out verification under SHA-256 {} (cert={}); upgraded to HARDWARE_CALIBRATED.",
            param_summaries.len(),
            &actual_sha[..16],
            ds.calibration_cert_id.trim()
        ));
        upgraded.physics_build_success.validation_tier = ValidationTier::HardwareCalibrated;
        upgraded
            .physical_hardware_qualification
            .authenticated_measurement_sha256 = Some(actual_sha.clone());
        upgraded.physical_hardware_qualification.status =
            HardwareQualificationStatus::UnqualifiedNoGo;
        upgraded.physical_hardware_qualification.note = format!(
            "Model tolerances calibrated on held-out physical dataset '{}' (sha256={}) with cert '{}'. Upgraded to HARDWARE_CALIBRATED; full fabrication release remains UNQUALIFIED_NO_GO until independent lot qualification.",
            dataset_id,
            &actual_sha[..16],
            ds.calibration_cert_id.trim()
        );
        ValidationTier::HardwareCalibrated
    } else {
        prior_tier
    };

    let mut report = HardwareCalibrationReport {
        version: HARDWARE_CALIBRATION_VERSION.into(),
        design_id,
        dataset_id,
        record_kind: ds.record_kind,
        instrument_id: ds.instrument_id.trim().to_string(),
        calibration_cert_id: ds.calibration_cert_id.trim().to_string(),
        raw_measurement_sha256: actual_sha,
        cal_sample_count: cal_ids.len(),
        holdout_sample_count: holdout_ids.len(),
        leakage_checked: true,
        prior_tier,
        resulting_tier,
        upgrade_granted: all_holdout_passed,
        upgrade_reasons,
        parameter_calibrations: param_summaries,
        upgraded_yield_report: upgraded,
        calibration_sha256: String::new(),
    };
    report.calibration_sha256 = compute_calibration_seal(&report);
    verify_hardware_calibration_report(&report)?;
    Ok(report)
}

/// Apply a verified `BayesianCalibrationReport` (TODO V3-091) to a `YieldReport`, upgrading
/// `MODEL_PREDICTED_PRE_HARDWARE` -> `HARDWARE_CALIBRATED` fail-closed only when the Bayesian
/// fit report passed identifiability, held-out RMSE/overfit, coverage, MCMC convergence, and
/// physical provenance verification.
pub fn apply_bayesian_calibration_to_yield_report(
    yield_report: &YieldReport,
    dataset: &crate::calibration_fit::CalibrationDataset,
    fit_report: &crate::calibration_fit::BayesianCalibrationReport,
) -> Result<YieldReport, String> {
    if yield_report.format != YIELD_REPORT_FORMAT {
        return Err(format!(
            "unsupported yieldReport format '{}' (expected '{YIELD_REPORT_FORMAT}')",
            yield_report.format
        ));
    }
    crate::calibration_fit::verify_bayesian_calibration_report(fit_report)?;
    if fit_report.dataset_id != dataset.dataset_id
        || fit_report.dataset_sha256 != dataset.dataset_sha256
    {
        return Err("BayesianCalibrationReport does not match provided CalibrationDataset".into());
    }
    let mut updated = yield_report.clone();
    if fit_report.upgrade_granted
        && dataset.source_origin == MeasurementOrigin::PhysicalBenchMeasurement
        && fit_report.resulting_tier == ValidationTier::HardwareCalibrated
    {
        updated.physics_build_success.validation_tier = ValidationTier::HardwareCalibrated;
        updated
            .physical_hardware_qualification
            .authenticated_measurement_sha256 = Some(dataset.dataset_sha256.clone());
        updated.physical_hardware_qualification.status =
            HardwareQualificationStatus::UnqualifiedNoGo;
        updated.physical_hardware_qualification.note = format!(
            "Bayesian nonlinear calibration '{}' (sha256={}, coverage95={:.1}%) passed identifiability & holdout checks; full fabrication release remains UNQUALIFIED_NO_GO until independent lot qualification.",
            dataset.dataset_id,
            &dataset.dataset_sha256[..16],
            fit_report.empirical_95_coverage * 100.0
        );
    } else {
        updated.physics_build_success.validation_tier = ValidationTier::ModelPredictedPreHardware;
    }
    Ok(updated)
}
