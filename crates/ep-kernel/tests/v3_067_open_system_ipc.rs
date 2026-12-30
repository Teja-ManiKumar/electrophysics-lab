//! TODO V3-067 Live IPC — `quantumOpenSystem` presets (JC vacuum Rabi & Mollow triplet) & fail-closed checks.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_067_live_ipc_quantum_open_system() {
    let jc_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_067_jc",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumOpenSystem",
            "preset": "jaynes_cummings_rabi",
            "g": 0.4,
            "kappa": 0.12,
            "gamma": 0.04,
            "probe": 0.005,
            "nCav": 4
        }
    });
    let jc_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&jc_req.to_string(), "native-rust")).unwrap();
    assert_eq!(jc_resp["admitted"], true, "jc resp={jc_resp}");
    assert!(jc_resp["data"]["liouvillianResidual"].as_f64().unwrap() < 1e-10);
    assert!(jc_resp["data"]["peakPlusOmega"].as_f64().unwrap() > 0.39);
    assert!(jc_resp["data"]["peakMinusOmega"].as_f64().unwrap() < -0.39);

    let mollow_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_067_mollow",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumOpenSystem",
            "preset": "mollow_triplet",
            "omegaRabi": 30.0,
            "gamma": 1.0
        }
    });
    let mr: serde_json::Value =
        serde_json::from_str(&dispatch_json(&mollow_req.to_string(), "native-rust")).unwrap();
    assert_eq!(mr["admitted"], true, "mollow resp={mr}");
    let ratio = mr["data"]["centerToSidebandRatio"].as_f64().unwrap();
    assert!((ratio - 3.0).abs() / 3.0 < 0.005, "ratio={ratio}");

    // Fail-closed negative decay rate and unknown preset.
    let bad_gamma = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_067_bad_gamma",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumOpenSystem",
            "preset": "mollow_triplet",
            "omegaRabi": 20.0,
            "gamma": -1.0
        }
    });
    let bg: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_gamma.to_string(), "native-rust")).unwrap();
    assert_eq!(bg["admitted"], false);

    let bad_preset = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_067_bad_preset",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumOpenSystem",
            "preset": "nonexistent_preset"
        }
    });
    let bp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_preset.to_string(), "native-rust")).unwrap();
    assert_eq!(bp["admitted"], false);
}
