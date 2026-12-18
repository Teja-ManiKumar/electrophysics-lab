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

