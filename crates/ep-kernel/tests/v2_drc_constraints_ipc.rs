//! TODO V2-4.2 — Live IPC verification for `LivePayload::DrcConstraints`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_drc_constraints_runs_presets_and_refuses_unknown() {
    for preset in [
        "declarative_drc_clean",
        "declarative_drc_violations",
        "eda_library_roundtrip",
    ] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-42-{preset}"),
            "workspaceId": "pcb",
            "payload": {
                "kind": "drcConstraints",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-42-bad",
        "workspaceId": "pcb",
        "payload": {
            "kind": "drcConstraints",
            "preset": "bad_preset"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
