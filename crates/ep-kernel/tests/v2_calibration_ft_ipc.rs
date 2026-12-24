//! TODO V2-5.4 — Live IPC verification for `LivePayload::QuantumCalibrationFt`
//! and Section 9 held-out hardware ingestion upgrade from quantum XEB/readout CSV.

use ep_core::yield_report::ValidationTier;
use ep_kernel::hardware_ingestion::{
    ingest_heldout_hardware_calibration, HardwareCalibrationRequest, HardwareRecordKind,
    MeasurementOrigin, SealedHardwareDataset,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use ep_quantum::{
    format_quantum_calibration_csv, run_quantum_calibration_ft_preset,
    QuantumCalibrationFtPresetReport,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[test]
fn live_ipc_quantum_calibration_ft_and_section9_hardware_ingestion_upgrade() {
    for preset in [
        "xeb_and_readout_mitigation",
        "ft_qrom_trotter_costing",
        "ft_build_success_report",
    ] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-54-{preset}"),
            "workspaceId": "quantum",
            "payload": {
                "kind": "quantumCalibrationFt",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    // Feed XEB & readout CSV directly into Section 9 held-out hardware ingestion
    let QuantumCalibrationFtPresetReport::FtBuildSuccess { report, .. } =
        run_quantum_calibration_ft_preset("ft_build_success_report").unwrap()
    else {
        panic!("expected FtBuildSuccess");
    };
    let csv = format_quantum_calibration_csv(
        0.985,
        &[0.983, 0.984, 0.985, 0.984, 0.983, 0.985],
        0.935,
        &[0.933, 0.934, 0.935, 0.934, 0.935, 0.933],
    );
    let sha = format!("{:x}", Sha256::digest(csv.as_bytes()));
    let cal_req = HardwareCalibrationRequest {
        design_id: "qpu-v2-54-bench".into(),
        yield_report: report.yield_report,
        dataset: SealedHardwareDataset {
            dataset_id: "xeb-ro-cooldown-01".into(),
            source_origin: MeasurementOrigin::PhysicalBenchMeasurement,
            record_kind: HardwareRecordKind::CsvTable,
            instrument_id: "EP-CRYO-DAQC-01".into(),
            calibration_cert_id: "CERT-2026-QPU-54".into(),
            raw_payload_utf8: csv,
            raw_sha256: sha,
            max_holdout_rmse_pct: 5.0,
            max_holdout_bias_pct: 3.0,
        },
    };
    let upgraded = ingest_heldout_hardware_calibration(&cal_req)
        .expect("Section 9 hardware ingestion must accept sealed XEB/readout CSV");
    assert!(upgraded.upgrade_granted);
    assert_eq!(upgraded.resulting_tier, ValidationTier::HardwareCalibrated);
}
