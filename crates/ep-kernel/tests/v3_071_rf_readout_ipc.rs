//! TODO V3-071 Live IPC — `quantumRfReadoutDsp` 8-tone PFB, Caves quantum limit,
//! optimal readout duration & FPGA feedback latency.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_071_live_ipc_quantum_rf_readout_dsp() {
    let req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_071_full",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumRfReadoutDsp",
            "mode": "full_preset"
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["pfbNumChannels"].as_u64(), Some(8));
    assert!(resp["data"]["pfbMinIsolationDb"].as_f64().unwrap() > 50.0);
    assert!(
        resp["data"]["readoutSweep"]["optimalTRoNs"]
            .as_f64()
            .unwrap()
            > 100.0
    );
    assert!(
        resp["data"]["feedbackLatency"]["totalLatencyNs"]
            .as_f64()
            .unwrap()
            > 200.0
    );

    // Fail-closed Caves quantum limit violation (phase-insensitive n_add < 0.5).
    let bad_caves = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_071_caves_violation",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumRfReadoutDsp",
            "mode": "amp_cascade",
            "phaseSensitive": false,
            "paNAddPhotons": 0.2
        }
    });
    let bc: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_caves.to_string(), "native-rust")).unwrap();
    assert_eq!(bc["admitted"], false);

    // Fail-closed unknown mode.
    let bad_m = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_071_bad_mode",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumRfReadoutDsp",
            "mode": "bogus"
        }
    });
    let bm: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_m.to_string(), "native-rust")).unwrap();
    assert_eq!(bm["admitted"], false);
}
