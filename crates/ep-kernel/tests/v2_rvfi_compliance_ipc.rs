//! TODO V2-3.1 — Live IPC verification for `LivePayload::RvfiCompliance`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_rvfi_compliance_runs_full_suite_and_refuses_unknown_filter() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-31-all",
        "workspaceId": "chip",
        "payload": {
            "kind": "rvfiCompliance",
            "suite": "all"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true);
    assert_eq!(resp["data"]["allPassed"], true);
    assert_eq!(resp["data"]["suitesRun"], 7);
    assert_eq!(resp["data"]["suitesPassed"], 7);

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-31-bad",
        "workspaceId": "chip",
        "payload": {
            "kind": "rvfiCompliance",
            "suite": "nonexistent_suite"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
