//! TODO V2-6.1 — Live IPC verification for `LivePayload::AcausalDaeCompile`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_acausal_dae_compile_runs_presets_and_refuses_unknown() {
    for preset in [
        "index3_pendulum",
        "index2_parallel_capacitors",
        "electro_thermal_loop_tearing",
    ] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-61-{preset}"),
            "workspaceId": "circuit",
            "payload": {
                "kind": "acausalDaeCompile",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-61-bad",
        "workspaceId": "circuit",
        "payload": {
            "kind": "acausalDaeCompile",
            "preset": "unknown_dae"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
