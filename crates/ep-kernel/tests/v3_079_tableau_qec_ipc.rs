//! TODO V3-079 Live IPC integration test for `LivePayload::QuantumTableauQec`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_079_live_ipc_quantum_tableau_qec() {
    let req_d17 = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-079-1",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTableauQec",
            "mode": "surface_d17_throughput",
            "distance": 17,
            "rounds": 17,
            "shots": 2048,
            "pData": 0.002,
            "pMeas": 0.002,
            "seed": 7901
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_d17.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["numDetectors"], 288 * 17);
    assert_eq!(resp["data"]["detectorRoundSamples"], 2048 * 288 * 17);

    let req_dem = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-079-2",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTableauQec",
            "mode": "dem_mc_verify",
            "shots": 8192,
            "seed": 7902
        }
    });
    let resp_dem: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_dem.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp_dem["admitted"], true, "resp_dem={resp_dem}");
    assert_eq!(resp_dem["data"]["allDetectorsZero"], true);
    assert_eq!(resp_dem["data"]["allWithin3Sigma"], true);

    // Fail-closed non-deterministic detector
    let req_bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-079-3",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTableauQec",
            "mode": "circuit_text",
            "circuitText": "R 0\nH 0\nM 0\nDETECTOR(0,0,0) rec[-1]"
        }
    });
    let resp_bad: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_bad.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp_bad["admitted"], false, "resp_bad={resp_bad}");
}
