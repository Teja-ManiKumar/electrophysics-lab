//! TODO V2-1.1 — Live IPC & CLI verification for `LivePayload::FoundrySignoff`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_foundry_signoff_verifies_5metal_drc_antenna_and_diode_repair() {
    let clean_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-11-clean",
        "workspaceId": "silicon",
        "payload": {
            "kind": "foundrySignoff",
            "preset": "sky130a_5m_coupon",
            "met5TailLengthNm": 0,
            "includeAntennaDiode": false
        }
    });
    let clean_resp: Value =
        serde_json::from_str(&dispatch_json(&clean_req.to_string(), "native-rust")).unwrap();
    assert_eq!(clean_resp["admitted"], true);
    assert_eq!(clean_resp["data"]["signoffPass"], true);
    assert_eq!(clean_resp["data"]["processNode"], "SKY130A");
    assert_eq!(clean_resp["data"]["stackOption"], "S8P-5M");

    let ant_fail_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-11-ant-fail",
        "workspaceId": "silicon",
        "payload": {
            "kind": "foundrySignoff",
            "preset": "sky130a_5m_coupon",
            "met5TailLengthNm": 30000,
            "includeAntennaDiode": false
        }
    });
    let fail_resp: Value =
        serde_json::from_str(&dispatch_json(&ant_fail_req.to_string(), "native-rust")).unwrap();
    assert_eq!(fail_resp["admitted"], true);
    assert_eq!(fail_resp["data"]["signoffPass"], false);
    assert_eq!(fail_resp["data"]["antenna"]["clean"], false);

    let ant_repaired_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-11-ant-repaired",
        "workspaceId": "silicon",
        "payload": {
            "kind": "foundrySignoff",
            "preset": "sky130a_5m_coupon",
            "met5TailLengthNm": 30000,
            "includeAntennaDiode": true
        }
    });
    let rep_resp: Value =
        serde_json::from_str(&dispatch_json(&ant_repaired_req.to_string(), "native-rust")).unwrap();
    assert_eq!(rep_resp["admitted"], true);
    assert_eq!(rep_resp["data"]["signoffPass"], true);
    assert_eq!(rep_resp["data"]["antenna"]["clean"], true);
}
