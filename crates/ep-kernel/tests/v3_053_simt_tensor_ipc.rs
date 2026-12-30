//! TODO V3-053 — Live IPC `simtTensorRun` over `dispatch_json`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_053_live_ipc_simt_tensor_run() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-053-gemm",
        "workspaceId": "chips",
        "payload": {
            "kind": "simtTensorRun",
            "kernel": "tiled_gemm",
            "dtype": "fp16",
            "dim": 16
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert!(resp["data"]["totalCycles"].as_u64().unwrap() > 0);
    assert!(!resp["data"]["timeline"].as_array().unwrap().is_empty());

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-053-bad",
        "workspaceId": "chips",
        "payload": {
            "kind": "simtTensorRun",
            "kernel": "tiled_gemm",
            "dtype": "fp16",
            "dim": 0
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
