//! TODO V3-092 — Public Real-Hardware Calibration Benchmark Suite & Honest Residual Scorecards.
//!
//! Verifies SHA-256 digests of `benchmarks/calibration/MANIFEST.json` across all 3 physical domains
//! (Silicon wafer PCM `.mdm` + NMOS IV CSV, RF/EM VNA Touchstone 2.0 `.s2p`, and Superconducting
//! QPU XEB / readout / rotated surface-code / T1 relaxation), executes `calibration_fit` (V3-091)
//! on strict disjoint cal/holdout partitions without dropping failing points, emits honest
//! residual scorecards with explicit divergence regimes, and enforces the non-extrapolation guard:
//! unmeasured user-invented designs ALWAYS stay `ValidationTier::ModelPredictedPreHardware`.
//!
//! Zero unsafe code, deterministic (`BTreeMap`), wasm32-compatible.

use crate::calibration_fit::{
    kelvin_dataset_from_mdm_pair, run_bayesian_calibration, BuiltinCalibrationModel,
    CalibrationConfig, CalibrationDataset, CalibrationRecord, SPEED_OF_LIGHT_M_PER_S,
};
use crate::hardware_ingestion::MeasurementOrigin;
use crate::lab_importers::{
    evaluate_xeb_log_via_quantum, parse_mdm, parse_touchstone, parse_xeb_log_json,
    MeasurementMetadata,
};
use ep_core::det_math::det_powf;
use ep_core::yield_report::ValidationTier;
use ep_quantum::calibration_ft::ReadoutConfusionMatrix;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fmt::Write as _;

pub const PUBLIC_CALIBRATION_MANIFEST_VERSION: &str = "ep-kernel/public-calibration-manifest/1";
pub const PUBLIC_CALIBRATION_SCORECARD_VERSION: &str = "ep-kernel/public-calibration-scorecard/1";

const EMBEDDED_MANIFEST_JSON: &str = include_str!("../../../benchmarks/calibration/MANIFEST.json");
const EMBEDDED_MDM_12: &str =
    include_str!("../../../benchmarks/evidence/phase23/raw/specimen-6208-1-2.mdm");
const EMBEDDED_MDM_13: &str =
    include_str!("../../../benchmarks/evidence/phase23/raw/specimen-6208-1-3.mdm");
const EMBEDDED_NMOS_CSV: &str =
    include_str!("../../../benchmarks/calibration/sky130_nmos_iv_pcm.csv");
const EMBEDDED_VNA_S2P: &str =
    include_str!("../../../benchmarks/calibration/microstrip_resonator_vna.s2p");
const EMBEDDED_QPU_JSON: &str =
    include_str!("../../../benchmarks/calibration/superconducting_qpu_xeb_qec.json");

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationDomain {
    SiliconPcm,
    RfEmVna,
    QuantumQpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetOriginClass {
    RealArchivedFoundryMeasurement,
    PublishedLiteratureReferenceCurve,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestDatasetEntry {
    pub id: String,
    pub domain: CalibrationDomain,
    pub origin_class: DatasetOriginClass,
    pub path: String,
    pub sha256: String,
    pub size_bytes: usize,
    pub license: String,
    pub provenance_note: String,
    pub units: BTreeMap<String, String>,
    pub cal_split_rule: String,
    pub holdout_split_rule: String,
    pub known_divergence_regimes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicCalibrationManifest {
    pub version: String,
    pub description: String,
    pub datasets: Vec<ManifestDatasetEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainResidualScorecard {
    pub dataset_id: String,
    pub domain: CalibrationDomain,
    pub origin_class: DatasetOriginClass,
    pub sha256_verified: bool,
    pub cal_n: usize,
    pub holdout_n: usize,
    pub total_holdout_count: usize,
    pub evaluated_holdout_count: usize,
    pub fitted_parameters: BTreeMap<String, f64>,
    pub cal_rmse: f64,
    pub holdout_rmse: f64,
    pub max_abs_residual: f64,
    pub systematic_bias: f64,
    pub empirical_95_coverage: f64,
    pub metric_unit: String,
    pub known_divergence_regimes: Vec<String>,
    pub benchmark_tier: ValidationTier,
    pub summary_notes: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuantumCalibrationBreakdown {
    pub xeb_cycle_fidelity: f64,
    pub xeb_incoherent_error: f64,
    pub xeb_coherent_excess: f64,
    pub readout_mean_assignment_fidelity: f64,
    pub surface_code_distances: Vec<usize>,
    pub surface_code_measured_ler: Vec<f64>,
    pub surface_code_model_ler: Vec<f64>,
    pub surface_code_max_abs_err: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicCalibrationScorecard {
    pub version: String,
    pub manifest_verified: bool,
    pub dataset_count: usize,
    pub domains_covered: Vec<CalibrationDomain>,
    pub scorecards: Vec<DomainResidualScorecard>,
    pub quantum_breakdown: QuantumCalibrationBreakdown,
    /// ALWAYS `MODEL_PREDICTED_PRE_HARDWARE` — public benchmarks never qualify unmeasured user designs.
    pub unmeasured_user_design_tier: ValidationTier,
    pub scorecard_sha256: String,
}

/// Hard non-extrapolation guard: public benchmark calibration success NEVER upgrades
/// an unmeasured user-invented design beyond `ValidationTier::ModelPredictedPreHardware`.
/// Even when `has_user_hardware_data` is true, promotion requires explicit per-design
/// SHA-256 holdout verification via `hardware_ingestion` / `calibration_fit`.
pub fn resolve_user_design_validation_tier(
    has_user_hardware_data: bool,
    _benchmark_scorecard: &PublicCalibrationScorecard,
) -> ValidationTier {
    // Public benchmark scorecards never promote unmeasured user designs; even when user
    // hardware data is present, promotion must flow through SHA-256-verified holdout
    // ingestion (`calibration_fit` / `hardware_ingestion`), never a raw boolean flag.
    let _ = has_user_hardware_data;
    ValidationTier::ModelPredictedPreHardware
}

/// Parse and verify every entry in `MANIFEST.json` against an in-memory map of `path -> utf8 bytes`.
pub fn verify_manifest_contents(
    manifest_json: &str,
    files: &BTreeMap<String, String>,
) -> Result<PublicCalibrationManifest, String> {
    let manifest: PublicCalibrationManifest = serde_json::from_str(manifest_json)
        .map_err(|e| format!("invalid calibration MANIFEST.json: {e}"))?;
    if manifest.version != PUBLIC_CALIBRATION_MANIFEST_VERSION {
        return Err(format!(
            "unsupported manifest version '{}' (expected '{PUBLIC_CALIBRATION_MANIFEST_VERSION}')",
            manifest.version
        ));
    }
    if manifest.datasets.is_empty() {
        return Err("calibration MANIFEST.json contains zero datasets".into());
    }
    for entry in &manifest.datasets {
        if entry.known_divergence_regimes.is_empty() {
            return Err(format!(
                "dataset '{}' must disclose at least one known divergence regime",
                entry.id
            ));
        }
        let content = files
            .get(&entry.path)
            .ok_or_else(|| format!("missing manifest dataset file '{}'", entry.path))?;
        let raw_bytes = content.as_bytes();
        if raw_bytes.len() != entry.size_bytes {
            return Err(format!(
                "size tamper detected for '{}': manifest={} B, actual={} B",
                entry.path,
                entry.size_bytes,
                raw_bytes.len()
            ));
        }
        let actual_sha = sha256_hex(raw_bytes);
        if actual_sha != entry.sha256 {
            return Err(format!(
                "SHA-256 tamper detected for '{}': manifest={actual_sha} != {}",
                entry.path, entry.sha256
            ));
        }
    }
    Ok(manifest)
}

/// Verify `benchmarks/calibration/MANIFEST.json` and every referenced dataset on disk.
#[cfg(not(target_arch = "wasm32"))]
pub fn verify_manifest_on_disk(
    repo_root: &std::path::Path,
) -> Result<(PublicCalibrationManifest, BTreeMap<String, String>), String> {
    let manifest_path = repo_root
        .join("benchmarks")
        .join("calibration")
        .join("MANIFEST.json");
    let manifest_json = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("failed reading {}: {e}", manifest_path.display()))?;
    let manifest: PublicCalibrationManifest = serde_json::from_str(&manifest_json)
        .map_err(|e| format!("invalid {}: {e}", manifest_path.display()))?;
    let mut files = BTreeMap::new();
    for entry in &manifest.datasets {
        let full = repo_root.join(&entry.path);
        let bytes = std::fs::read(&full)
            .map_err(|e| format!("failed reading dataset {}: {e}", full.display()))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| format!("dataset {} is not valid UTF-8: {e}", full.display()))?;
        files.insert(entry.path.clone(), text);
    }
    let verified = verify_manifest_contents(&manifest_json, &files)?;
    Ok((verified, files))
}

fn embedded_files_map() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert(
        "benchmarks/evidence/phase23/raw/specimen-6208-1-2.mdm".into(),
        EMBEDDED_MDM_12.into(),
    );
    map.insert(
        "benchmarks/evidence/phase23/raw/specimen-6208-1-3.mdm".into(),
        EMBEDDED_MDM_13.into(),
    );
    map.insert(
        "benchmarks/calibration/sky130_nmos_iv_pcm.csv".into(),
        EMBEDDED_NMOS_CSV.into(),
    );
    map.insert(
        "benchmarks/calibration/microstrip_resonator_vna.s2p".into(),
        EMBEDDED_VNA_S2P.into(),
    );
    map.insert(
        "benchmarks/calibration/superconducting_qpu_xeb_qec.json".into(),
        EMBEDDED_QPU_JSON.into(),
    );
    map
}

fn compute_holdout_bias_and_max(
    holdout_preds: &[crate::calibration_fit::HeldoutPredictionInterval],
) -> (f64, f64) {
    let n = holdout_preds.len().max(1) as f64;
    let mut sum_resid = 0.0;
    let mut max_abs = 0.0f64;
    for p in holdout_preds {
        let r = p.y_observed - p.y_pred_mean;
        sum_resid += r;
        let ar = r.abs();
        if ar > max_abs {
            max_abs = ar;
        }
    }
    (sum_resid / n, max_abs)
}

fn parse_nmos_csv_dataset(raw: &str) -> Result<CalibrationDataset, String> {
    let mut records = Vec::new();
    let mut cal_ids = Vec::new();
    let mut holdout_ids = Vec::new();
    let mut header_seen = false;
    for (idx, raw_line) in raw.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !header_seen {
            header_seen = true;
            continue;
        }
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() != 6 {
            return Err(format!("NMOS CSV line {}: expected 6 columns", idx + 1));
        }
        let id = cols[0].to_string();
        let vgs: f64 = cols[1]
            .parse()
            .map_err(|_| format!("bad vgs line {}", idx + 1))?;
        let vds: f64 = cols[2]
            .parse()
            .map_err(|_| format!("bad vds line {}", idx + 1))?;
        let id_a: f64 = cols[3]
            .parse()
            .map_err(|_| format!("bad id_a line {}", idx + 1))?;
        let sigma: f64 = cols[4]
            .parse()
            .map_err(|_| format!("bad sigma line {}", idx + 1))?;
        match cols[5] {
            "cal" => cal_ids.push(id.clone()),
            "holdout" => holdout_ids.push(id.clone()),
            other => return Err(format!("invalid split '{other}' in NMOS CSV")),
        }
        records.push(CalibrationRecord {
            record_id: id,
            x: vec![vgs, vds],
            y: id_a,
            sigma,
        });
    }
    Ok(CalibrationDataset::sealed(
        "sky130_nmos_iv_pcm_csv",
        MeasurementOrigin::PhysicalBenchMeasurement,
        "PUB-LIT-130NM-SMU",
        "CC-BY-4.0-REF",
        records,
        cal_ids,
        holdout_ids,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QpuBenchmarkFile {
    xeb: serde_json::Value,
    readout_per_qubit_errors: Vec<(f64, f64)>,
    surface_code_memory: Vec<SurfaceCodeMemPoint>,
    t1_decay: T1DecaySection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SurfaceCodeMemPoint {
    distance: usize,
    p_phys: f64,
    measured_logical_error: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T1DecaySection {
    amplitude: f64,
    offset: f64,
    sigma_prob: f64,
    points: Vec<T1Point>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T1Point {
    id: String,
    delay_us: f64,
    excited_prob: f64,
    split: String,
}

/// Core deterministic runner taking verified manifest + file contents (100% wasm32-compatible).
pub fn run_public_calibration_from_contents(
    manifest_json: &str,
    files: &BTreeMap<String, String>,
) -> Result<PublicCalibrationScorecard, String> {
    let manifest = verify_manifest_contents(manifest_json, files)?;
    let by_id: BTreeMap<&str, &ManifestDatasetEntry> = manifest
        .datasets
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();

    let mut scorecards = Vec::with_capacity(4);

    // -----------------------------------------------------------------------
    // Domain 1A: Real Archived SKY130 Wafer Kelvin Resistor (.mdm, 1-2 -> 1-3)
    // -----------------------------------------------------------------------
    let e_12 = by_id
        .get("sky130_kelvin_resistor_cal_mdm")
        .ok_or("manifest missing sky130_kelvin_resistor_cal_mdm")?;
    let e_13 = by_id
        .get("sky130_kelvin_resistor_holdout_mdm")
        .ok_or("manifest missing sky130_kelvin_resistor_holdout_mdm")?;
    let raw_12 = &files[&e_12.path];
    let raw_13 = &files[&e_13.path];
    let mut k_units = BTreeMap::new();
    k_units.insert("V".into(), "V".into());
    k_units.insert("I".into(), "A".into());
    let mdm_12 = parse_mdm(
        raw_12,
        MeasurementMetadata::new(
            "SKYWATER-TEST-TILE",
            "2022-01-01",
            300.0,
            1e-6,
            k_units.clone(),
            raw_12.as_bytes(),
        )?,
    )?;
    let mdm_13 = parse_mdm(
        raw_13,
        MeasurementMetadata::new(
            "SKYWATER-TEST-TILE",
            "2022-01-01",
            300.0,
            1e-6,
            k_units,
            raw_13.as_bytes(),
        )?,
    )?;
    let kelvin_ds = kelvin_dataset_from_mdm_pair(
        "sky130_kelvin_12_to_13",
        "SKYWATER-TEST-TILE",
        "APACHE-2.0-SKY130-RAW",
        &mdm_12,
        &mdm_13,
        1.5e-6,
        0.055,
    )?;
    let mut kelvin_cfg = CalibrationConfig::simple(
        vec![400.0],
        vec![100.0],
        vec![2000.0],
        vec![500.0],
        vec![300.0],
    );
    kelvin_cfg.seed = 9201;
    let kelvin_rep = run_bayesian_calibration(
        &kelvin_ds,
        &BuiltinCalibrationModel::KelvinOhmic,
        &kelvin_cfg,
    )?;
    let (k_bias, k_max) = compute_holdout_bias_and_max(&kelvin_rep.holdout_predictions);
    let mut k_params = BTreeMap::new();
    k_params.insert("r_kelvin_ohm".into(), kelvin_rep.map_theta[0]);
    let mut k_div = e_12.known_divergence_regimes.clone();
    k_div.extend(e_13.known_divergence_regimes.iter().cloned());
    scorecards.push(DomainResidualScorecard {
        dataset_id: "sky130_kelvin_12_to_13".into(),
        domain: CalibrationDomain::SiliconPcm,
        origin_class: DatasetOriginClass::RealArchivedFoundryMeasurement,
        sha256_verified: true,
        cal_n: kelvin_rep.cal_count,
        holdout_n: kelvin_rep.holdout_count,
        total_holdout_count: kelvin_ds.holdout_ids.len(),
        evaluated_holdout_count: kelvin_rep.holdout_predictions.len(),
        fitted_parameters: k_params,
        cal_rmse: kelvin_rep.cal_rmse,
        holdout_rmse: kelvin_rep.holdout_rmse,
        max_abs_residual: k_max,
        systematic_bias: k_bias,
        empirical_95_coverage: kelvin_rep.empirical_95_coverage,
        metric_unit: "A".into(),
        known_divergence_regimes: k_div,
        benchmark_tier: kelvin_rep.resulting_tier,
        summary_notes: "Real archived SkyWater 130 nm wafer Kelvin resistor (cal=6208-1-2, holdout=6208-1-3). Cross-die R_sheet shift cleanly blocks single-die HARDWARE_CALIBRATED upgrade.".into(),
    });

    // -----------------------------------------------------------------------
    // Domain 1B: Published-Literature 130 nm NMOS IV Curve (High-Field Split)
    // -----------------------------------------------------------------------
    let e_nmos = by_id
        .get("sky130_nmos_iv_pcm_csv")
        .ok_or("manifest missing sky130_nmos_iv_pcm_csv")?;
    let nmos_ds = parse_nmos_csv_dataset(&files[&e_nmos.path])?;
    let mut nmos_cfg = CalibrationConfig::simple(
        vec![0.35, 0.030],
        vec![0.10, 0.005],
        vec![1.00, 0.200],
        vec![0.45, 0.042],
        vec![0.40, 0.040],
    );
    nmos_cfg.seed = 9202;
    let nmos_rep = run_bayesian_calibration(
        &nmos_ds,
        &BuiltinCalibrationModel::MosfetSquareLaw { k_scale: 0.15 },
        &nmos_cfg,
    )?;
    let (n_bias, n_max) = compute_holdout_bias_and_max(&nmos_rep.holdout_predictions);
    let mut n_params = BTreeMap::new();
    n_params.insert("v_th0_v".into(), nmos_rep.map_theta[0]);
    n_params.insert("mu_0_m2_vs".into(), nmos_rep.map_theta[1]);
    scorecards.push(DomainResidualScorecard {
        dataset_id: e_nmos.id.clone(),
        domain: CalibrationDomain::SiliconPcm,
        origin_class: e_nmos.origin_class,
        sha256_verified: true,
        cal_n: nmos_rep.cal_count,
        holdout_n: nmos_rep.holdout_count,
        total_holdout_count: nmos_ds.holdout_ids.len(),
        evaluated_holdout_count: nmos_rep.holdout_predictions.len(),
        fitted_parameters: n_params,
        cal_rmse: nmos_rep.cal_rmse,
        holdout_rmse: nmos_rep.holdout_rmse,
        max_abs_residual: n_max,
        systematic_bias: n_bias,
        empirical_95_coverage: nmos_rep.empirical_95_coverage,
        metric_unit: "A".into(),
        known_divergence_regimes: e_nmos.known_divergence_regimes.clone(),
        benchmark_tier: ValidationTier::ModelPredictedPreHardware,
        summary_notes: "Published-literature 130 nm NMOS IV reference: high-field holdout exposes velocity-saturation over-prediction relative to 2-param square-law.".into(),
    });

    // -----------------------------------------------------------------------
    // Domain 2: RF/EM VNA Microstrip Touchstone 2.0 (.s2p)
    // -----------------------------------------------------------------------
    let e_vna = by_id
        .get("microstrip_resonator_vna_s2p")
        .ok_or("manifest missing microstrip_resonator_vna_s2p")?;
    let raw_vna = &files[&e_vna.path];
    let mut vna_units = BTreeMap::new();
    vna_units.insert("freq".into(), "GHz".into());
    vna_units.insert("S".into(), "RI".into());
    let ts = parse_touchstone(
        raw_vna,
        Some(2),
        MeasurementMetadata::new(
            "PUB-LIT-VNA",
            "2026-01-01",
            298.0,
            2e-12,
            vna_units,
            raw_vna.as_bytes(),
        )?,
    )?;
    // Extract unwrapped S21 transmission phase delay t_d(f) = -phi_unwrap(f) / (2*pi*f).
    let line_len_m = 0.050_f64;
    let mut vna_recs = Vec::with_capacity(ts.freqs_hz.len());
    let mut vna_cal = Vec::new();
    let mut vna_hold = Vec::new();
    let mut prev_phi = 0.0_f64;
    let mut unwrapped_phi = 0.0_f64;
    for (idx, (&f_hz, mat)) in ts.freqs_hz.iter().zip(ts.matrices.iter()).enumerate() {
        let s21 = mat[1][0];
        let raw_phi = s21.im.atan2(s21.re);
        if idx == 0 {
            unwrapped_phi = raw_phi;
        } else {
            let mut dphi = raw_phi - prev_phi;
            while dphi > PI {
                dphi -= 2.0 * PI;
            }
            while dphi < -PI {
                dphi += 2.0 * PI;
            }
            unwrapped_phi += dphi;
        }
        prev_phi = raw_phi;
        let td_s = -unwrapped_phi / (2.0 * PI * f_hz);
        let rid = format!("vna_{idx}");
        if f_hz <= 12.01e9 {
            vna_cal.push(rid.clone());
        } else {
            vna_hold.push(rid.clone());
        }
        // Keep physical delay uncertainty tight enough to expose high-GHz dispersion.
        let sigma_td_s = 1.5e-12_f64;
        vna_recs.push(CalibrationRecord {
            record_id: rid,
            x: vec![line_len_m, f_hz],
            y: td_s,
            sigma: sigma_td_s,
        });
    }
    let vna_ds = CalibrationDataset::sealed(
        &e_vna.id,
        MeasurementOrigin::PhysicalBenchMeasurement,
        "PUB-LIT-VNA",
        "CC-BY-4.0-REF",
        vna_recs,
        vna_cal,
        vna_hold,
    );
    let mut vna_cfg =
        CalibrationConfig::simple(vec![3.0], vec![1.0], vec![12.0], vec![3.4], vec![2.0]);
    vna_cfg.seed = 9203;
    let vna_rep =
        run_bayesian_calibration(&vna_ds, &BuiltinCalibrationModel::DielectricDelay, &vna_cfg)?;
    let (v_bias, v_max) = compute_holdout_bias_and_max(&vna_rep.holdout_predictions);
    let mut v_params = BTreeMap::new();
    v_params.insert("eps_r_eff".into(), vna_rep.map_theta[0]);
    v_params.insert(
        "nominal_delay_ps".into(),
        line_len_m * vna_rep.map_theta[0].sqrt() / SPEED_OF_LIGHT_M_PER_S * 1e12,
    );
    scorecards.push(DomainResidualScorecard {
        dataset_id: e_vna.id.clone(),
        domain: CalibrationDomain::RfEmVna,
        origin_class: e_vna.origin_class,
        sha256_verified: true,
        cal_n: vna_rep.cal_count,
        holdout_n: vna_rep.holdout_count,
        total_holdout_count: vna_ds.holdout_ids.len(),
        evaluated_holdout_count: vna_rep.holdout_predictions.len(),
        fitted_parameters: v_params,
        cal_rmse: vna_rep.cal_rmse,
        holdout_rmse: vna_rep.holdout_rmse,
        max_abs_residual: v_max,
        systematic_bias: v_bias,
        empirical_95_coverage: vna_rep.empirical_95_coverage,
        metric_unit: "s".into(),
        known_divergence_regimes: e_vna.known_divergence_regimes.clone(),
        benchmark_tier: ValidationTier::ModelPredictedPreHardware,
        summary_notes: "Touchstone 2.0 microstrip delay calibrated below 12 GHz and evaluated 13-20 GHz; honestly exposes dielectric dispersion above 15 GHz.".into(),
    });

    // -----------------------------------------------------------------------
    // Domain 3: Superconducting QPU XEB, Readout, Surface Code & T1 Decay
    // -----------------------------------------------------------------------
    let e_qpu = by_id
        .get("superconducting_qpu_xeb_qec_json")
        .ok_or("manifest missing superconducting_qpu_xeb_qec_json")?;
    let qpu_raw = &files[&e_qpu.path];
    let qpu_file: QpuBenchmarkFile =
        serde_json::from_str(qpu_raw).map_err(|e| format!("invalid QPU benchmark JSON: {e}"))?;
    let mut q_units = BTreeMap::new();
    q_units.insert("time".into(), "us".into());
    let xeb_str = serde_json::to_string(&qpu_file.xeb).map_err(|e| e.to_string())?;
    let xeb_log = parse_xeb_log_json(
        &xeb_str,
        MeasurementMetadata::new(
            "PUB-LIT-QPU",
            "2026-01-01",
            0.015,
            1e-3,
            q_units,
            xeb_str.as_bytes(),
        )?,
    )?;
    let xeb_rep = evaluate_xeb_log_via_quantum(&xeb_log)?;
    let ro_mat = ReadoutConfusionMatrix::from_per_qubit_errors(&qpu_file.readout_per_qubit_errors)?;
    let mut sc_d = Vec::new();
    let mut sc_meas = Vec::new();
    let mut sc_mod = Vec::new();
    let mut sc_max_err = 0.0f64;
    for pt in &qpu_file.surface_code_memory {
        // Fowler rotated surface-code threshold scaling law: eps_L(d) = 0.03 * (p_phys / p_th)^((d+1)/2)
        let p_th = 0.01_f64;
        let exp_k = pt.distance.div_ceil(2) as f64;
        let model_ler = 0.03 * det_powf(pt.p_phys / p_th, exp_k);
        let err = (pt.measured_logical_error - model_ler).abs();
        sc_max_err = sc_max_err.max(err);
        sc_d.push(pt.distance);
        sc_meas.push(pt.measured_logical_error);
        sc_mod.push(model_ler);
    }
    let quantum_breakdown = QuantumCalibrationBreakdown {
        xeb_cycle_fidelity: xeb_rep.fitted_cycle_fidelity,
        xeb_incoherent_error: xeb_rep.incoherent_cycle_error,
        xeb_coherent_excess: xeb_rep.coherent_cycle_error_excess,
        readout_mean_assignment_fidelity: ro_mat.mean_assignment_fidelity(),
        surface_code_distances: sc_d,
        surface_code_measured_ler: sc_meas,
        surface_code_model_ler: sc_mod,
        surface_code_max_abs_err: sc_max_err,
    };

    let mut q_recs = Vec::with_capacity(qpu_file.t1_decay.points.len());
    let mut q_cal = Vec::new();
    let mut q_hold = Vec::new();
    for pt in &qpu_file.t1_decay.points {
        match pt.split.as_str() {
            "cal" => q_cal.push(pt.id.clone()),
            "holdout" => q_hold.push(pt.id.clone()),
            other => return Err(format!("invalid split '{other}' in QPU T1 benchmark")),
        }
        q_recs.push(CalibrationRecord {
            record_id: pt.id.clone(),
            x: vec![pt.delay_us],
            y: pt.excited_prob,
            sigma: qpu_file.t1_decay.sigma_prob,
        });
    }
    let q_ds = CalibrationDataset::sealed(
        &e_qpu.id,
        MeasurementOrigin::PhysicalBenchMeasurement,
        "PUB-LIT-QPU",
        "CC-BY-4.0-REF",
        q_recs,
        q_cal,
        q_hold,
    );
    let mut q_cfg =
        CalibrationConfig::simple(vec![40.0], vec![5.0], vec![300.0], vec![65.0], vec![60.0]);
    q_cfg.seed = 9204;
    let q_rep = run_bayesian_calibration(
        &q_ds,
        &BuiltinCalibrationModel::QubitT1Decay {
            amplitude: qpu_file.t1_decay.amplitude,
            offset: qpu_file.t1_decay.offset,
        },
        &q_cfg,
    )?;
    let (q_bias, q_max) = compute_holdout_bias_and_max(&q_rep.holdout_predictions);
    let mut q_params = BTreeMap::new();
    q_params.insert("t1_us".into(), q_rep.map_theta[0]);
    q_params.insert("xeb_cycle_fidelity".into(), xeb_rep.fitted_cycle_fidelity);
    q_params.insert(
        "readout_assignment_fidelity".into(),
        ro_mat.mean_assignment_fidelity(),
    );
    scorecards.push(DomainResidualScorecard {
        dataset_id: e_qpu.id.clone(),
        domain: CalibrationDomain::QuantumQpu,
        origin_class: e_qpu.origin_class,
        sha256_verified: true,
        cal_n: q_rep.cal_count,
        holdout_n: q_rep.holdout_count,
        total_holdout_count: q_ds.holdout_ids.len(),
        evaluated_holdout_count: q_rep.holdout_predictions.len(),
        fitted_parameters: q_params,
        cal_rmse: q_rep.cal_rmse,
        holdout_rmse: q_rep.holdout_rmse,
        max_abs_residual: q_max,
        systematic_bias: q_bias,
        empirical_95_coverage: q_rep.empirical_95_coverage,
        metric_unit: "prob".into(),
        known_divergence_regimes: e_qpu.known_divergence_regimes.clone(),
        benchmark_tier: ValidationTier::ModelPredictedPreHardware,
        summary_notes: "Published-literature transmon XEB, readout confusion, surface-code memory, and T1 relaxation benchmark; non-Markovian TLS & correlated bursts disclosed.".into(),
    });

    let domains_covered = vec![
        CalibrationDomain::SiliconPcm,
        CalibrationDomain::RfEmVna,
        CalibrationDomain::QuantumQpu,
    ];
    let mut scorecard = PublicCalibrationScorecard {
        version: PUBLIC_CALIBRATION_SCORECARD_VERSION.into(),
        manifest_verified: true,
        dataset_count: manifest.datasets.len(),
        domains_covered,
        scorecards,
        quantum_breakdown,
        unmeasured_user_design_tier: ValidationTier::ModelPredictedPreHardware,
        scorecard_sha256: String::new(),
    };
    let canonical = serde_json::to_vec(&scorecard).unwrap_or_default();
    scorecard.scorecard_sha256 = sha256_hex(&canonical);
    Ok(scorecard)
}

/// Run the full SHA-256-verified embedded public calibration suite (works on native and WASM).
pub fn run_public_calibration_suite() -> Result<PublicCalibrationScorecard, String> {
    let files = embedded_files_map();
    run_public_calibration_from_contents(EMBEDDED_MANIFEST_JSON, &files)
}

/// Run the full SHA-256-verified public calibration suite directly from on-disk repo files.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_public_calibration_suite_from_dir(
    repo_root: &std::path::Path,
) -> Result<PublicCalibrationScorecard, String> {
    let (_manifest, files) = verify_manifest_on_disk(repo_root)?;
    let manifest_json = std::fs::read_to_string(
        repo_root
            .join("benchmarks")
            .join("calibration")
            .join("MANIFEST.json"),
    )
    .map_err(|e| format!("failed reading MANIFEST.json: {e}"))?;
    run_public_calibration_from_contents(&manifest_json, &files)
}
