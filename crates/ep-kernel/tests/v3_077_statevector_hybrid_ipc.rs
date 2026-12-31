//! TODO V3-077 Live IPC integration test for `LivePayload::QuantumStatevectorHybrid`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_077_live_ipc_quantum_statevector_hybrid() {
    let req_fused = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-077-1",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumStatevectorHybrid",
            "mode": "fused_porter_thomas",
            "numQubits": 12,
            "depth": 24,
            "maxFusionQubits": 4,
            "seed": 2026
        }
    });
    let resp_raw = dispatch_json(&req_fused.to_string(), "native-rust");
    let resp: serde_json::Value = serde_json::from_str(&resp_raw).expect("valid JSON");
    assert_eq!(resp["admitted"], true, "resp={resp}");
    let norm_drift = resp["data"]["normDrift"].as_f64().unwrap();
    assert!(norm_drift < 1e-12, "normDrift={norm_drift}");
    let purity = resp["data"]["porterThomas"]["specklePurity"]
        .as_f64()
        .unwrap();
    assert!((purity - 1.0).abs() < 0.08, "specklePurity={purity}");

    let req_feyn = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-077-2",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumStatevectorHybrid",
            "mode": "hybrid_feynman_32q",
            "seed": 77
        }
    });
    let resp_f_raw = dispatch_json(&req_feyn.to_string(), "native-rust");
    let resp_f: serde_json::Value = serde_json::from_str(&resp_f_raw).expect("valid JSON");
    assert_eq!(resp_f["admitted"], true, "resp_f={resp_f}");
    assert_eq!(resp_f["data"]["numQubits"], 32);
    assert!(resp_f["data"]["maxError"].as_f64().unwrap() < 1e-12);
    assert_eq!(resp_f["data"]["halfStateBytesEach"], 1024 * 1024);

    // Fail-closed invalid fusion width
    let req_bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-077-3",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumStatevectorHybrid",
            "mode": "fused_porter_thomas",
            "maxFusionQubits": 9
        }
    });
    let resp_b_raw = dispatch_json(&req_bad.to_string(), "native-rust");
    let resp_b: serde_json::Value = serde_json::from_str(&resp_b_raw).expect("valid JSON");
    assert_eq!(resp_b["admitted"], false, "resp_b={resp_b}");
}
