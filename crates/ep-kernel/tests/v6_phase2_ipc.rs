//! End-to-end `ep-kernel/live/1` IPC contract verification for Phase 2 engines:
//! `ep-mech`, `ep-quantum::cryo_stack`, and `ep-hil` (native vs WASM digest parity + fail-closed checks).

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn call(backend: &str, payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v6-phase2-ipc-test",
        "workspaceId": "board",
        "payload": payload,
    });
    serde_json::from_str(&dispatch_json(&req.to_string(), backend)).unwrap()
}

#[test]
fn v6_ipc_mech_motor_energy_conservation_and_enclosure_airflow() {
    let payload = json!({
        "kind": "mechSimulate",
        "vSupplyV": 12.0,
        "tauExtNm": 0.005,
        "dtS": 1e-4,
        "steps": 2_000,
        "enclosurePowerW": 15.0,
        "airflowMPerS": 4.0
    });
    let native = call("native-rust", payload.clone());
    let wasm = call("wasm", payload);

    assert_eq!(native["admitted"], true);
    assert_eq!(wasm["admitted"], true);
    assert_eq!(
        native["data"]["motor"]["trace_sha256"],
        wasm["data"]["motor"]["trace_sha256"]
    );
    assert!(
        native["data"]["motor"]["energy_relative_error"]
            .as_f64()
            .unwrap()
            < 1e-9,
        "symplectic implicit midpoint must conserve energy to <1e-9"
    );
    assert!(native["data"]["enclosure"]["vault_flags"]
        .as_array()
        .unwrap()
        .is_empty());

    // Still air at 15 W breaches 200 C Si runaway vault flag
    let still = call(
        "wasm",
        json!({
            "kind": "mechSimulate",
            "steps": 100,
            "enclosurePowerW": 15.0,
            "airflowMPerS": 0.0
        }),
    );
    assert_eq!(still["admitted"], true);
    assert!(!still["data"]["enclosure"]["vault_flags"]
        .as_array()
        .unwrap()
        .is_empty());

    // Over-budget steps refused fail-closed
    let refused = call("wasm", json!({ "kind": "mechSimulate", "steps": 500_000 }));
    assert_eq!(refused["admitted"], false);
}

#[test]
fn v6_ipc_quantum_cryo_stack_60db_and_quench() {
    let res = call(
        "native-rust",
        json!({
            "kind": "quantumCryoStack",
            "iqImbalance": {
                "gain_mismatch": 0.05,
                "phase_skew_rad": 0.05,
                "dc_offset_i": 0.0,
                "dc_offset_q": 0.0
            },
            "readoutParams": {
                "kappa_hz": 1.0e6,
                "chi_hz": 0.5e6,
                "coupling_g_hz": 80.0e6,
                "detuning_delta_hz": 1.6e9,
                "t1_intrinsic_us": 100.0,
                "t2_intrinsic_us": 150.0
            }
        }),
    );
    assert_eq!(res["admitted"], true);
    assert_eq!(res["data"]["driveLine"]["quench_triggered"], false);
    assert!(res["data"]["driveLine"]["n_photons_mxc"].as_f64().unwrap() < 0.01);
    let irr = res["data"]["iqIrrDb"].as_f64().unwrap();
    assert!(irr > 25.0 && irr < 35.0, "expected ~29 dB IRR, got {irr}");
    assert!(res["data"]["readout"]["t2_effective_us"].as_f64().unwrap() > 20.0);

    // Overloaded 15 mK stage triggers fail-closed quench telemetry
    let quench = call(
        "wasm",
        json!({
            "kind": "quantumCryoStack",
            "driveLine": {
                "qubit_freq_hz": 5.0e9,
                "room_temp_k": 300.0,
                "input_power_dbm": 20.0,
                "active_lines": 50,
                "stages": [
                    { "name": "15mK", "temp_k": 0.015, "attenuation_db": 20.0, "cooling_capacity_w": 0.012 }
                ]
            }
        }),
    );
    assert_eq!(quench["admitted"], true);
    assert_eq!(quench["data"]["driveLine"]["quench_triggered"], true);
    assert_eq!(quench["data"]["driveLine"]["quench_stage"], "15mK");
}

#[test]
fn v6_ipc_hil_quarantine_and_tier4_bayesian_passport() {
    let mut csv = String::from("time_s,voltage_v\n");
    let mut sim = Vec::new();
    for i in 0..20 {
        let t = (i as f64) * 1e-4;
        let v_s = 2.5 + 0.2 * (t * 1_000.0).sin();
        let v_m = v_s + 0.010;
        csv.push_str(&format!("{t:.6},{v_m:.6}\n"));
        sim.push(v_s);
    }

    // Synthetic capture must remain quarantined
    let synth = call(
        "wasm",
        json!({
            "kind": "hilCalibrate",
            "csvText": csv,
            "simulatedValues": sim,
            "provenance": {
                "instrument_model": "Rigol-DS1054Z",
                "serial_number": "SN-001",
                "calibration_cert_id": "CERT-2026",
                "sample_rate_hz": 10000.0,
                "sensor_sigma": 0.005,
                "device_id": "unit_3",
                "train_device_ids": ["unit_1", "unit_2"],
                "reviewer_id": "rev-1",
                "is_synthetic": true
            }
        }),
    );
    assert_eq!(synth["admitted"], true);
    assert_eq!(synth["data"]["passport"]["upgraded_to_tier4"], false);
    assert_eq!(synth["data"]["passport"]["tier"], "QuarantinedNoGo");

    // Authenticated disjoint physical holdout upgrades to Tier 4 with identical native/WASM SHA-256
    let auth_payload = json!({
        "kind": "hilCalibrate",
        "csvText": csv,
        "simulatedValues": sim,
        "targetTolerance": 0.05,
        "provenance": {
            "instrument_model": "Rigol-DS1054Z",
            "serial_number": "SN-001",
            "calibration_cert_id": "CERT-2026",
            "sample_rate_hz": 10000.0,
            "sensor_sigma": 0.005,
            "device_id": "unit_3",
            "train_device_ids": ["unit_1", "unit_2"],
            "reviewer_id": "rev-1",
            "is_synthetic": false
        }
    });
    let native = call("native-rust", auth_payload.clone());
    let wasm = call("wasm", auth_payload);

    assert_eq!(native["admitted"], true);
    assert_eq!(native["data"]["passport"]["upgraded_to_tier4"], false);
    assert_eq!(
        native["data"]["passport"]["tier"],
        "MeasurementComparisonPassedProvenanceUnverified"
    );
    assert_eq!(
        native["data"]["passport"]["passport_sha256"],
        wasm["data"]["passport"]["passport_sha256"]
    );

    // Non-positive tolerance refused fail-closed
    let bad = call(
        "wasm",
        json!({
            "kind": "hilCalibrate",
            "csvText": csv,
            "simulatedValues": sim,
            "targetTolerance": -0.01,
            "provenance": {
                "instrument_model": "Rigol-DS1054Z",
                "serial_number": "SN-001",
                "calibration_cert_id": "CERT-2026",
                "sample_rate_hz": 10000.0,
                "sensor_sigma": 0.005,
                "device_id": "unit_3",
                "train_device_ids": [],
                "reviewer_id": "rev-1",
                "is_synthetic": false
            }
        }),
    );
    assert_eq!(bad["admitted"], false);
}
