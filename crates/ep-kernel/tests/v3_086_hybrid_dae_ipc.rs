//! TODO V3-086 Live IPC integration test for `LivePayload::HybridDaeSolve`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_086_live_ipc_hybrid_dae_solve() {
    for mode in [
        "robertson_radau",
        "robertson_bdf",
        "pendulum_index3",
        "bouncing_ball",
        "switched_buck",
    ] {
        let req = json!({
            "version": "ep-kernel/live/1",
            "requestId": format!("v3-086-{mode}"),
            "workspaceId": "silicon",
            "payload": {
                "kind": "hybridDaeSolve",
                "mode": mode
            }
        });
        let resp: serde_json::Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "mode={mode}: {resp}");
    }

    let req_bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-086-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "hybridDaeSolve",
            "mode": "unknown_mode"
        }
    });
    let resp_bad: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_bad["admitted"], false, "{resp_bad}");
}
