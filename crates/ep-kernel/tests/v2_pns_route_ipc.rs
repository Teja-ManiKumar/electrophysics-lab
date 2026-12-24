//! TODO V2-4.1 — Live IPC verification for `LivePayload::PnsRoute`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_pns_route_runs_presets_and_refuses_unknown() {
    for preset in [
        "push_and_shove_demo",
        "walkaround_via_demo",
        "diff_pair_phase_tune",
    ] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-41-{preset}"),
            "workspaceId": "pcb",
            "payload": {
                "kind": "pnsRoute",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-41-bad",
        "workspaceId": "pcb",
        "payload": {
            "kind": "pnsRoute",
            "preset": "nonexistent_pns"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
