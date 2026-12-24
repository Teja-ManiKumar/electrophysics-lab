//! TODO V2-2.2 — Live IPC verification for `LivePayload::TechMap`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_techmap_maps_multi_hundred_gate_presets_and_refuses_bad_liberty() {
    for preset in ["mul8x8", "barrel_shifter8", "alu8", "fsm_controller"] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-22-{preset}"),
            "workspaceId": "logic",
            "payload": {
                "kind": "techMap",
                "preset": preset,
                "objective": "min_delay"
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
        if preset == "mul8x8" {
            assert!(resp["data"]["totalCells"].as_u64().unwrap() > 150);
        }
    }

    let bad_lib = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-22-badlib",
        "workspaceId": "logic",
        "payload": {
            "kind": "techMap",
            "preset": "alu8",
            "liberty": "not valid liberty syntax {"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad_lib.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
