//! TODO 9.1.2 — Held-Out Hardware Ingestion & Calibration verification.
//! Tests all 4 record types (CSV, Oscilloscope, VNA/Touchstone, Wafer-Lot PCM),
//! synthetic/tamper/leakage/holdout-mismatch fail-closed gates, and end-to-end
//! Section 9 loop (`yieldReport` -> `benchProtocol` -> `hardwareCalibrate`).

use ep_core::yield_report::{
    aggregate_yield_report_for_lab, HardwareQualificationStatus, LabScope, TestedEnvelope,
    TrialDomainRecord, ValidationTier, YieldReport,
};
use ep_kernel::hardware_ingestion::{
    ingest_heldout_hardware_calibration, verify_hardware_calibration_report,
    HardwareCalibrationReport, HardwareCalibrationRequest, HardwareRecordKind, MeasurementOrigin,
    SealedHardwareDataset, HARDWARE_CALIBRATION_VERSION,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn baseline_yield_report() -> YieldReport {
    let records: Vec<TrialDomainRecord> = (0..60)
        .map(|i| TrialDomainRecord {
            trial_index: i,
            flags: vec![],
            evaluated_domains: vec![],
        })
        .collect();
    aggregate_yield_report_for_lab(
        60,
        &records,
        &[],
        &[],
        TestedEnvelope {
            pdk: "sky130a".into(),
            corners: vec!["TT".into(), "FF".into(), "SS".into()],
            temp_min_c: -40.0,
            temp_max_c: 100.0,
            vdd_nominal_v: 1.8,
            supply_ripple_pct: 5.0,
            seed: 2026,
        },
        LabScope::Silicon,
    )
    .expect("baseline YieldReport")
}

fn build_record_payload(kind: HardwareRecordKind) -> String {
    let header_comment = match kind {
        HardwareRecordKind::CsvTable => "# BENCH_CSV_V1",
        HardwareRecordKind::OscilloscopeWaveform => "# OSC_CAPTURE Tektronix_MSO64B 2.5GHz",
        HardwareRecordKind::VnaTouchstone => "# VNA_TOUCHSTONE GHz S RI R 50",
        HardwareRecordKind::WaferLotPcm => "# WAFER_LOT SKY130A_LOT_2026W48 PCM_RING_OSC",
    };
    format!(
        "{header_comment}\n\
sample_id,parameter,predicted,measured,uncertainty,split\n\
s_cal_1,vth_nmos_v,0.420,0.432,0.004,cal\n\
s_cal_2,vth_nmos_v,0.425,0.436,0.004,cal\n\
s_cal_3,vth_nmos_v,0.430,0.443,0.004,cal\n\
s_cal_4,vth_nmos_v,0.435,0.447,0.004,cal\n\
s_hold_1,vth_nmos_v,0.422,0.434,0.004,holdout\n\
s_hold_2,vth_nmos_v,0.428,0.441,0.004,holdout\n\
s_hold_3,vth_nmos_v,0.433,0.445,0.004,holdout\n\
s_hold_4,vth_nmos_v,0.438,0.451,0.004,holdout\n"
    )
}

#[test]
fn hardware_ingestion_upgrades_all_four_sealed_record_kinds_to_hardware_calibrated() {
    let yr = baseline_yield_report();
    assert_eq!(
        yr.physics_build_success.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );

    for kind in [
        HardwareRecordKind::CsvTable,
        HardwareRecordKind::OscilloscopeWaveform,
        HardwareRecordKind::VnaTouchstone,
        HardwareRecordKind::WaferLotPcm,
    ] {
        let raw = build_record_payload(kind);
        let sha = sha256_hex(raw.as_bytes());
        let req = HardwareCalibrationRequest {
            design_id: "sky130_inv_ref".into(),
            yield_report: yr.clone(),
            dataset: SealedHardwareDataset {
                dataset_id: format!("ds_{kind:?}").to_ascii_lowercase(),
                source_origin: MeasurementOrigin::PhysicalBenchMeasurement,
                record_kind: kind,
                instrument_id: "KEYSIGHT-B1500A-01".into(),
                calibration_cert_id: "NIST-ISO17025-2026-0912".into(),
                raw_payload_utf8: raw,
                raw_sha256: sha.clone(),
                max_holdout_rmse_pct: 5.0,
                max_holdout_bias_pct: 3.0,
            },
        };

        let r1 = ingest_heldout_hardware_calibration(&req).expect("calibration succeeds");
        let r2 = ingest_heldout_hardware_calibration(&req).expect("deterministic replay");
        assert_eq!(r1.version, HARDWARE_CALIBRATION_VERSION);
        assert_eq!(r1.calibration_sha256, r2.calibration_sha256);
        assert!(r1.upgrade_granted);
        assert!(r1.leakage_checked);
        assert_eq!(r1.prior_tier, ValidationTier::ModelPredictedPreHardware);
        assert_eq!(r1.resulting_tier, ValidationTier::HardwareCalibrated);
        assert_eq!(
            r1.upgraded_yield_report
                .physics_build_success
                .validation_tier,
            ValidationTier::HardwareCalibrated
        );
        assert_eq!(
            r1.upgraded_yield_report
                .physical_hardware_qualification
                .authenticated_measurement_sha256
                .as_deref(),
            Some(sha.as_str())
        );
        assert_eq!(
            r1.upgraded_yield_report
                .physical_hardware_qualification
                .status,
            HardwareQualificationStatus::UnqualifiedNoGo
        );
        assert_eq!(r1.cal_sample_count, 4);
        assert_eq!(r1.holdout_sample_count, 4);
        assert!(r1.parameter_calibrations[0].passed_holdout_gate);
        assert!(r1.parameter_calibrations[0].holdout_rmse_pct < 1.0);
        verify_hardware_calibration_report(&r1).expect("report verifies");

        // 1-byte tamper on report must fail verification
        let mut tampered = r1.clone();
        tampered.parameter_calibrations[0].holdout_rmse_pct += 0.01;
        assert!(verify_hardware_calibration_report(&tampered).is_err());
    }
}

#[test]
fn hardware_ingestion_refuses_synthetic_tamper_leakage_missing_cert_and_holdout_mismatch() {
    let yr = baseline_yield_report();
    let raw = build_record_payload(HardwareRecordKind::WaferLotPcm);
    let sha = sha256_hex(raw.as_bytes());

    // 1. Synthetic origin MUST be refused (Law 5)
    let syn_req = HardwareCalibrationRequest {
        design_id: "sky130_ref".into(),
        yield_report: yr.clone(),
        dataset: SealedHardwareDataset {
            dataset_id: "syn_attempt".into(),
            source_origin: MeasurementOrigin::SyntheticSimulation,
            record_kind: HardwareRecordKind::WaferLotPcm,
            instrument_id: "SIM-01".into(),
            calibration_cert_id: "CERT-1".into(),
            raw_payload_utf8: raw.clone(),
            raw_sha256: sha.clone(),
            max_holdout_rmse_pct: 5.0,
            max_holdout_bias_pct: 3.0,
        },
    };
    assert!(ingest_heldout_hardware_calibration(&syn_req).is_err());

    // 2. 1-byte tamper against rawSha256 MUST be refused
    let tamper_req = HardwareCalibrationRequest {
        design_id: "sky130_ref".into(),
        yield_report: yr.clone(),
        dataset: SealedHardwareDataset {
            dataset_id: "tamper_attempt".into(),
            source_origin: MeasurementOrigin::PhysicalBenchMeasurement,
            record_kind: HardwareRecordKind::WaferLotPcm,
            instrument_id: "B1500A".into(),
            calibration_cert_id: "CERT-1".into(),
            raw_payload_utf8: format!("{raw}\n"),
            raw_sha256: sha.clone(),
            max_holdout_rmse_pct: 5.0,
            max_holdout_bias_pct: 3.0,
        },
    };
    assert!(ingest_heldout_hardware_calibration(&tamper_req).is_err());

    // 3. Missing calibration certificate MUST be refused
    let nocert_req = HardwareCalibrationRequest {
        design_id: "sky130_ref".into(),
        yield_report: yr.clone(),
        dataset: SealedHardwareDataset {
            dataset_id: "nocert".into(),
            source_origin: MeasurementOrigin::PhysicalBenchMeasurement,
            record_kind: HardwareRecordKind::WaferLotPcm,
            instrument_id: "B1500A".into(),
            calibration_cert_id: "   ".into(),
            raw_payload_utf8: raw,
            raw_sha256: sha,
            max_holdout_rmse_pct: 5.0,
            max_holdout_bias_pct: 3.0,
        },
    };
    assert!(ingest_heldout_hardware_calibration(&nocert_req).is_err());

    // 4. Calibration/holdout sample_id leakage MUST be refused
    let leaked_csv = "\
# BENCH_CSV_V1\n\
sample_id,parameter,predicted,measured,uncertainty,split\n\
leak_1,r_ohm,100.0,101.0,0.5,cal\n\
c_2,r_ohm,100.0,101.2,0.5,cal\n\
c_3,r_ohm,100.0,100.9,0.5,cal\n\
leak_1,r_ohm,100.0,101.0,0.5,holdout\n\
h_2,r_ohm,100.0,101.1,0.5,holdout\n\
h_3,r_ohm,100.0,101.0,0.5,holdout\n";
    let leak_req = HardwareCalibrationRequest {
        design_id: "sky130_ref".into(),
        yield_report: yr.clone(),
        dataset: SealedHardwareDataset {
            dataset_id: "leak_ds".into(),
            source_origin: MeasurementOrigin::PhysicalBenchMeasurement,
            record_kind: HardwareRecordKind::CsvTable,
            instrument_id: "DMM-1".into(),
            calibration_cert_id: "CERT-2".into(),
            raw_payload_utf8: leaked_csv.into(),
            raw_sha256: sha256_hex(leaked_csv.as_bytes()),
            max_holdout_rmse_pct: 5.0,
            max_holdout_bias_pct: 3.0,
        },
    };
    assert!(ingest_heldout_hardware_calibration(&leak_req)
        .unwrap_err()
        .contains("leakage"));

    // 5. Held-out disagreement keeps tier at MODEL_PREDICTED_PRE_HARDWARE (upgrade_granted = false)
    let mismatch_csv = "\
# OSC_CAPTURE\n\
sample_id,parameter,predicted,measured,uncertainty,split\n\
c_1,delay_ps,50.0,51.0,0.5,cal\n\
c_2,delay_ps,50.0,51.2,0.5,cal\n\
c_3,delay_ps,50.0,50.8,0.5,cal\n\
h_1,delay_ps,50.0,75.0,0.5,holdout\n\
h_2,delay_ps,50.0,82.0,0.5,holdout\n\
h_3,delay_ps,50.0,79.0,0.5,holdout\n";
    let mismatch_req = HardwareCalibrationRequest {
        design_id: "sky130_ref".into(),
        yield_report: yr,
        dataset: SealedHardwareDataset {
            dataset_id: "mismatch_ds".into(),
            source_origin: MeasurementOrigin::PhysicalBenchMeasurement,
            record_kind: HardwareRecordKind::OscilloscopeWaveform,
            instrument_id: "MSO64B".into(),
            calibration_cert_id: "CERT-3".into(),
            raw_payload_utf8: mismatch_csv.into(),
            raw_sha256: sha256_hex(mismatch_csv.as_bytes()),
            max_holdout_rmse_pct: 5.0,
            max_holdout_bias_pct: 3.0,
        },
    };
    let mismatch_report =
        ingest_heldout_hardware_calibration(&mismatch_req).expect("honest disagreement report");
    assert!(!mismatch_report.upgrade_granted);
    assert_eq!(
        mismatch_report.resulting_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert_eq!(
        mismatch_report
            .upgraded_yield_report
            .physics_build_success
            .validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    verify_hardware_calibration_report(&mismatch_report).unwrap();
}

#[test]
fn section9_end_to_end_live_ipc_yield_to_bench_protocol_to_hardware_calibrated() {
    // Step 1: Run live yieldReport -> MODEL_PREDICTED_PRE_HARDWARE
    let yr_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "sec9-step1-yield",
        "workspaceId": "silicon",
        "payload": {
            "kind": "yieldReport",
            "deviceFamily": "sky130a",
            "trials": 80,
            "seed": 2026,
            "nominalVddV": 1.80,
            "supplyRipple": "pct_5",
            "labScope": "silicon"
        }
    });
    let yr_resp: Value =
        serde_json::from_str(&dispatch_json(&yr_req.to_string(), "native-rust")).unwrap();
    assert_eq!(yr_resp["admitted"], true);
    assert_eq!(
        yr_resp["data"]["physicsBuildSuccess"]["validationTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );

    // Step 2: Generate minimum-cost bench protocol (TODO 9.1.1)
    let bp_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "sec9-step2-protocol",
        "workspaceId": "silicon",
        "payload": {
            "kind": "benchProtocol",
            "designId": "sec9_ref_chip",
            "yieldReport": yr_resp["data"],
            "budgetUsd": 250.0
        }
    });
    let bp_resp: Value =
        serde_json::from_str(&dispatch_json(&bp_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bp_resp["admitted"], true);

    // Step 3: Ingest SHA-256-sealed held-out physical measurements (TODO 9.1.2)
    let raw = build_record_payload(HardwareRecordKind::OscilloscopeWaveform);
    let sha = sha256_hex(raw.as_bytes());
    let cal_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "sec9-step3-calibrate",
        "workspaceId": "silicon",
        "payload": {
            "kind": "hardwareCalibrate",
            "designId": "sec9_ref_chip",
            "yieldReport": yr_resp["data"],
            "dataset": {
                "datasetId": "bench_scope_2026_12_23",
                "sourceOrigin": "physical_bench_measurement",
                "recordKind": "oscilloscope_waveform",
                "instrumentId": "TEK-MSO64B",
                "calibrationCertId": "ISO17025-CAL-2026",
                "rawPayloadUtf8": raw,
                "rawSha256": sha
            }
        }
    });
    let cal_raw = dispatch_json(&cal_req.to_string(), "native-rust");
    let cal_resp: Value = serde_json::from_str(&cal_raw).unwrap();
    assert_eq!(
        cal_resp["admitted"], true,
        "hardwareCalibrate refused: {cal_raw}"
    );
    let report: HardwareCalibrationReport =
        serde_json::from_value(cal_resp["data"].clone()).unwrap();
    verify_hardware_calibration_report(&report).unwrap();
    assert!(report.upgrade_granted);
    assert_eq!(report.resulting_tier, ValidationTier::HardwareCalibrated);
}
