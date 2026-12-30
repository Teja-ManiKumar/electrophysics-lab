//! TODO V3-051 — Live IPC `riscvCoreBoot` over `dispatch_json`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_051_live_ipc_riscv_core_sv39_boot() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-051-boot",
        "workspaceId": "chips",
        "payload": {
            "kind": "riscvCoreBoot",
            "banner": "EP_RV64GC_LIVE_OK\n",
            "maxSteps": 5000
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["halted"], true);
    assert_eq!(resp["data"]["timerIrqHandled"], true);
    assert_eq!(resp["data"]["uartTxUtf8"], "EP_RV64GC_LIVE_OK\n");
    assert!(resp["data"]["ptwWalks"].as_u64().unwrap() >= 3);

    // Empty banner refuses fail-closed.
    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-051-bad",
        "workspaceId": "chips",
        "payload": {
            "kind": "riscvCoreBoot",
            "banner": ""
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
