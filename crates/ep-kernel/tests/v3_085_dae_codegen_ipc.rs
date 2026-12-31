//! TODO V3-085 Live IPC integration test for `LivePayload::DaeSymbolicCompile`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_085_live_ipc_dae_symbolic_compile() {
    let req_pend = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-085-1",
        "workspaceId": "silicon",
        "payload": {
            "kind": "daeSymbolicCompile",
            "mode": "pendulum_360",
            "revolutions": 10
        }
    });
    let resp_p: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_pend.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_p["admitted"], true, "{resp_p}");
    assert!(resp_p["data"]["pivotSwitches"].as_u64().unwrap() >= 20);
    assert!(resp_p["data"]["maxRodDrift"].as_f64().unwrap() < 1e-10);
    assert!(resp_p["data"]["maxRelEnergyDrift"].as_f64().unwrap() < 1e-6);

    let req_lad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-085-2",
        "workspaceId": "silicon",
        "payload": {
            "kind": "daeSymbolicCompile",
            "mode": "ladder_sparse",
            "stages": 500
        }
    });
    let resp_l: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_lad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_l["admitted"], true, "{resp_l}");
    assert!(
        resp_l["data"]["aliasReport"]["shrinkagePct"]
            .as_f64()
            .unwrap()
            >= 30.0
    );
    assert!(resp_l["data"]["jacobianNnz"].as_u64().unwrap() > 0);
}
