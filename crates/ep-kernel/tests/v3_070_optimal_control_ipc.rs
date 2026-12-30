//! TODO V3-070 Live IPC — `quantumOptimalControl` GRAPE/CRAB/CZ/iSWAP + OpenPulse QASM3 export.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_070_live_ipc_quantum_optimal_control() {
    for preset in [
        "transmon_xpi2_grape",
        "transmon_xpi2_crab",
        "coupled_cz",
        "coupled_iswap",
    ] {
        let req = json!({
            "version": "ep-kernel/live/1",
            "requestId": format!("v3_070_{preset}"),
            "workspaceId": "quantum",
            "payload": {
                "kind": "quantumOptimalControl",
                "preset": preset
            }
        });
        let resp: serde_json::Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "{preset} resp={resp}");
        assert!(resp["data"]["gateFidelity"].as_f64().unwrap() > 0.999);
        assert!(resp["data"]["openpulseQasm3"]
            .as_str()
            .unwrap()
            .contains("OPENQASM 3.0;"));
    }

    // Fail-closed invalid uMax and unknown preset.
    let bad_u = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_070_bad_u",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumOptimalControl",
            "preset": "transmon_xpi2_grape",
            "uMax": -0.1
        }
    });
    let bu: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_u.to_string(), "native-rust")).unwrap();
    assert_eq!(bu["admitted"], false);

    let bad_p = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_070_bad_p",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumOptimalControl",
            "preset": "unknown_gate"
        }
    });
    let bp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_p.to_string(), "native-rust")).unwrap();
    assert_eq!(bp["admitted"], false);
}
