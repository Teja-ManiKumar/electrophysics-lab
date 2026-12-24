//! TODO V2-3.2 — Live IPC verification for `LivePayload::AccelPipeline`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_accel_pipeline_runs_tpu_and_gpu_presets_and_refuses_unknown() {
    for preset in [
        "tpu_os_16x16",
        "tpu_ws_16x16",
        "gpu_div_lsu_atomic",
        "gpu_tensor_barrier",
    ] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-32-{preset}"),
            "workspaceId": "chip",
            "payload": {
                "kind": "accelPipeline",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-32-bad",
        "workspaceId": "chip",
        "payload": {
            "kind": "accelPipeline",
            "preset": "unknown_accel"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
