//! TODO V3-076 Live IPC — `quantumTranspileSynth` routing & discrete synthesis dispatch.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_076_live_ipc_quantum_transpile_synth() {
    let req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_076_route",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTranspileSynth",
            "mode": "route_heavy_hex_20q",
            "trials": 8,
            "seed": 2026
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["all2qLegal"], true);
    assert!(resp["data"]["reductionPct"].as_f64().unwrap() >= 25.0);

    let rs_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_076_rs",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTranspileSynth",
            "mode": "ross_selinger",
            "theta": 0.73,
            "epsilon": 0.001
        }
    });
    let rs_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&rs_req.to_string(), "native-rust")).unwrap();
    assert_eq!(rs_resp["admitted"], true, "rs_resp={rs_resp}");
    assert!(rs_resp["data"]["frobeniusError"].as_f64().unwrap() <= 0.001);
    assert!(rs_resp["data"]["tCount"].as_u64().unwrap() < 120);

    // Fail-closed invalid epsilon
    let bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_076_bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTranspileSynth",
            "mode": "ross_selinger",
            "theta": 0.73,
            "epsilon": -0.01
        }
    });
    let br: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(br["admitted"], false);
}
