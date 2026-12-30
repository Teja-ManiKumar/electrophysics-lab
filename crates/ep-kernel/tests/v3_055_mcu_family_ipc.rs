//! TODO V3-055 — Live IPC `mcuPeripheralBench` over `dispatch_json`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_055_live_ipc_mcu_peripheral_bench() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-055-mcu",
        "workspaceId": "chips",
        "payload": {
            "kind": "mcuPeripheralBench",
            "deadTimeCycles": 4,
            "canPayloadBytes": 64
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["shootThroughEvents"], 0);
    assert_eq!(resp["data"]["canFdCrcBits"], 21);
    assert_eq!(resp["data"]["canFdRxOk"], true);
    assert!(resp["data"]["adcDacLsbError"].as_i64().unwrap() <= 1);

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-055-bad",
        "workspaceId": "chips",
        "payload": {
            "kind": "mcuPeripheralBench",
            "deadTimeCycles": 4,
            "canPayloadBytes": 128
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
