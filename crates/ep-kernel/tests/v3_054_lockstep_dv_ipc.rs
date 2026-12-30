//! TODO V3-054 — Live IPC `lockstepDvCampaign` over `dispatch_json`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_054_live_ipc_lockstep_dv_campaign() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-054-dv",
        "workspaceId": "chips",
        "payload": {
            "kind": "lockstepDvCampaign",
            "seed": 123456,
            "targetInstructions": 100000
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["campaign"]["retiredInstructions"], 100000);
    assert_eq!(resp["data"]["campaign"]["mismatches"], 0);
    assert!(
        resp["data"]["campaign"]["coverage"]["overallCoveragePct"]
            .as_f64()
            .unwrap()
            >= 95.0
    );
    assert_eq!(resp["data"]["mutants"]["killedMutants"], 6);

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-054-bad",
        "workspaceId": "chips",
        "payload": {
            "kind": "lockstepDvCampaign",
            "targetInstructions": 0
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
