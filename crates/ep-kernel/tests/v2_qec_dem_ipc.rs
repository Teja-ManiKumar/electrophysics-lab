//! TODO V2-5.3 — Live IPC verification for `LivePayload::QecDemDecode`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_qec_dem_decode_runs_presets_including_d17_and_refuses_unknown() {
    for preset in [
        "repetition_dem_d5",
        "surface_dem_d5_blossom",
        "surface_dem_d17_blossom",
    ] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-53-{preset}"),
            "workspaceId": "quantum",
            "payload": {
                "kind": "qecDemDecode",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-53-bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "qecDemDecode",
            "preset": "nonexistent_dem"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
