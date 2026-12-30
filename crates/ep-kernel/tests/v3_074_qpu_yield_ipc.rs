//! TODO V3-074 Live IPC — `qpuYieldSignoff` coupled cryogenic QPU yield & per-qubit attribution.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_074_live_ipc_qpu_yield_signoff() {
    let req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_074_nominal",
        "workspaceId": "quantum",
        "payload": {
            "kind": "qpuYieldSignoff",
            "sigmaRn": 0.015,
            "nTrials": 200,
            "seed": 7401
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    let pbs = &resp["data"]["physicsBuildSuccess"];
    assert_eq!(pbs["labScope"].as_str(), Some("quantum"));
    assert_eq!(
        pbs["validationTier"].as_str(),
        Some("MODEL_PREDICTED_PRE_HARDWARE")
    );
    let qattr = &pbs["quantumYieldAttribution"];
    assert_eq!(
        qattr["qualificationStatus"].as_str(),
        Some("MODEL_PREDICTED_PRE_HARDWARE")
    );
    assert_eq!(qattr["perQubitCollisions"].as_array().unwrap().len(), 9);

    // Fail-closed MXC quench -> 0% build success and 0% logical survival
    let qreq = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_074_quench",
        "workspaceId": "quantum",
        "payload": {
            "kind": "qpuYieldSignoff",
            "sigmaRn": 0.005,
            "nTrials": 50,
            "seed": 7402,
            "forceQuench": true
        }
    });
    let qr: serde_json::Value =
        serde_json::from_str(&dispatch_json(&qreq.to_string(), "native-rust")).unwrap();
    assert_eq!(qr["admitted"], true, "qr={qr}");
    assert_eq!(
        qr["data"]["physicsBuildSuccess"]["predictedBuildSuccessPct"].as_f64(),
        Some(0.0)
    );
    assert_eq!(
        qr["data"]["physicsBuildSuccess"]["quantumYieldAttribution"]["logicalSurvivalPct"].as_f64(),
        Some(0.0)
    );

    // Negative control: nTrials == 0 fails closed
    let bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_074_bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "qpuYieldSignoff",
            "nTrials": 0
        }
    });
    let br: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(br["admitted"], false);
}
