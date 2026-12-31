//! TODO V3-078 Live IPC integration test for `LivePayload::QuantumTensorNetwork`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_078_live_ipc_quantum_tensor_network() {
    let req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-078-1",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTensorNetwork",
            "mode": "ghz_cluster_ising_64q",
            "numQubits": 64,
            "seed": 2026
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).expect("valid JSON");
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["numQubits"], 64);
    assert_eq!(resp["data"]["ghzExact"], true);
    assert!((resp["data"]["ghzZ0ZLast"].as_f64().unwrap() - 1.0).abs() < 1e-12);
    assert!((resp["data"]["clusterMidStab"].as_f64().unwrap() - 1.0).abs() < 1e-12);

    let req_mpdo = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-078-2",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTensorNetwork",
            "mode": "mpdo_noisy_4q",
            "gamma": 0.15,
            "depolarizing": 0.08
        }
    });
    let resp_m: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_mpdo.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp_m["admitted"], true, "resp_m={resp_m}");
    assert!((resp_m["data"]["trace"].as_f64().unwrap() - 1.0).abs() < 1e-11);
    let purity = resp_m["data"]["purity"].as_f64().unwrap();
    assert!(purity > 0.0 && purity < 1.0);

    // Fail-closed invalid gamma
    let req_bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-078-3",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTensorNetwork",
            "mode": "mpdo_noisy_4q",
            "gamma": 1.8
        }
    });
    let resp_b: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_bad.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp_b["admitted"], false, "resp_b={resp_b}");
}
