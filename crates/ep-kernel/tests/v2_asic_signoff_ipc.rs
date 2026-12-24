//! TODO V2-2.3 — Live IPC verification for `LivePayload::AsicSignoff`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_asic_signoff_verifies_benchmarks_and_antenna_repair() {
    for preset in ["gcd8", "fsm_controller", "barrel_shifter8"] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-23-{preset}"),
            "workspaceId": "logic",
            "payload": {
                "kind": "asicSignoff",
                "preset": preset,
                "clock_period_ns": 15.0,
                "antenna_extra_route_um": 450.0,
                "auto_repair_antenna": true
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must be admitted");
        assert_eq!(resp["data"]["signoffPassed"], true);
        assert_eq!(resp["data"]["formalEquivalent"], true);
        assert!(resp["data"]["aigerHeader"]
            .as_str()
            .unwrap()
            .starts_with("aag "));
        assert!(resp["data"]["antenna"]["diodesInserted"].as_u64().unwrap() > 0);
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-23-bad",
        "workspaceId": "logic",
        "payload": {
            "kind": "asicSignoff",
            "preset": "gcd8",
            "clock_period_ns": -1.0
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
