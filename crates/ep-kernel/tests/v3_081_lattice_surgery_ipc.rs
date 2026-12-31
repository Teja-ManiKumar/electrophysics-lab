//! TODO V3-081 Live IPC + Track 4 `ep_logic::sat_cdcl` hypergraph distance cross-check test.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_081_live_ipc_and_track4_cdcl_hypergraph_distance() {
    // 1. Valid vs broken hook-error distance check over Live IPC
    let ok_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-081-ok",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumLatticeSurgery",
            "mode": "hook_distance_check",
            "distance": 5,
            "rounds": 5,
            "brokenHookSchedule": false
        }
    });
    let ok_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&ok_req.to_string(), "native-rust")).unwrap();
    assert_eq!(ok_resp["admitted"], true, "{ok_resp}");
    assert_eq!(ok_resp["data"]["effectiveDistance"], 5);
    assert_eq!(ok_resp["data"]["hookErrorDetected"], false);
    assert_eq!(ok_resp["data"]["admitted"], true);

    let bad_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-081-hook",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumLatticeSurgery",
            "mode": "hook_distance_check",
            "distance": 5,
            "rounds": 5,
            "brokenHookSchedule": true
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], true, "{bad_resp}");
    assert_eq!(bad_resp["data"]["effectiveDistance"], 4);
    assert_eq!(bad_resp["data"]["hookErrorDetected"], true);
    assert_eq!(bad_resp["data"]["admitted"], false);

    // 2. Track 4 ep_logic::sat_cdcl hypergraph distance cross-check!
    let cdcl_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-081-cdcl",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumLatticeSurgery",
            "mode": "hypergraph_cdcl_verify",
            "maxWeight": 5
        }
    });
    let cdcl_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&cdcl_req.to_string(), "native-rust")).unwrap();
    assert_eq!(cdcl_resp["admitted"], true, "{cdcl_resp}");
    assert_eq!(cdcl_resp["data"]["agreed"], true);
    assert_eq!(cdcl_resp["data"]["branchAndBoundDistance"], 3);
    assert_eq!(cdcl_resp["data"]["cdclDistance"], 3);

    // 3. Logical CNOT + T-injection lattice-surgery compilation
    let ls_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-081-ls",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumLatticeSurgery",
            "mode": "cnot_t_compile",
            "distance": 3
        }
    });
    let ls_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&ls_req.to_string(), "native-rust")).unwrap();
    assert_eq!(ls_resp["admitted"], true, "{ls_resp}");
    assert_eq!(ls_resp["data"]["stabilizerFlowValid"], true);
    assert_eq!(ls_resp["data"]["routingCollisions"], 0);
    assert!(
        ls_resp["data"]["spacetimeVolumePatchCycles"]
            .as_u64()
            .unwrap()
            > 0
    );

    // 4. Fail-closed target d == 0
    let zero_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-081-zero",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumLatticeSurgery",
            "mode": "hook_distance_check",
            "distance": 0
        }
    });
    let zero_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&zero_req.to_string(), "native-rust")).unwrap();
    assert_eq!(zero_resp["admitted"], false, "{zero_resp}");
}
