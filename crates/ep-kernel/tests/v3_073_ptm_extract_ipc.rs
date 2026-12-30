//! TODO V3-073 Live IPC — `quantumPtmExtract` Choi/PTM/twirling/leakage-hook extraction.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_073_live_ipc_quantum_ptm_extract() {
    let req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_073_hook",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumPtmExtract",
            "mode": "leakage_hook_qec",
            "gamma1": 0.002,
            "gammaPhi": 0.002,
            "gammaLeak": 0.060,
            "duration": 1.0
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert!(resp["data"]["hookDemMechanisms"].as_u64().unwrap() > 0);
    assert!(
        resp["data"]["leakyReport"]["logical_error_total"]
            .as_f64()
            .unwrap()
            > resp["data"]["pauliOnlyReport"]["logical_error_total"]
                .as_f64()
                .unwrap()
    );

    // Fail-closed negative rate
    let bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_073_bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumPtmExtract",
            "mode": "lindblad_d3",
            "gamma1": -0.05
        }
    });
    let br: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(br["admitted"], false);
}
